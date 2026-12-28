//! How much is actually waiting: pending Windows updates, driver updates and winget package upgrades.
//!
//! Neither tool offers a machine-readable count. winget prints a table in whatever language Windows is set to,
//! and Windows Update answers only through COM, so both are read defensively: anything that doesn't look like
//! an answer is reported as unknown rather than guessed at. Both cost seconds and a network round trip, so they
//! run in background threads and the checklist shows whatever has come back.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDate, TimeZone, Utc};

use crate::system::Output;
use crate::{applog, pcinfo, system};

pub const WINDOWS_UPDATE: &str = "windows-update";
pub const DRIVERS: &str = "drivers";
pub const WINGET: &str = "winget";

/// Windows Update's search regularly takes 15 seconds; winget has to reach its sources.
const WINDOWS_UPDATE_TIMEOUT: Duration = Duration::from_secs(120);
const WINGET_TIMEOUT: Duration = Duration::from_secs(90);
/// What winget gets once that wasn't enough, as on an old hard disk, where each try would otherwise end the same way.
const SLOW_WINGET_TIMEOUT: Duration = Duration::from_mins(5);
/// Counts this large mean the output was misread, not that the PC is that far behind.
const IMPLAUSIBLE: usize = 1000;
/// How much shorter than the table a row may end: by as much as its source's name, such as "winget", is
/// shorter than the last column, which is as wide as the longest source name or the column's translated heading.
const SOURCE_SLACK: usize = 12;
/// How long a failed lookup, or one whose answer couldn't be read, waits before it is tried again, for example
/// once the PC is back online. Each failure in a row doubles the wait, up to `RETRY_AT_MOST_EVERY`, so a PC that
/// stays offline doesn't run winget every minute.
const RETRY_AFTER: Duration = Duration::from_secs(60);
const RETRY_AT_MOST_EVERY: Duration = Duration::from_secs(16 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Checking,
    NothingPending,
    Pending(usize),
    /// Nothing waiting to be installed, but Windows waits for a restart to finish changes.
    RestartPending,
    CheckFailed,
}

/// How much a lookup found waiting, what it is where that can be told, and, for Windows Update, the day it
/// last installed updates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub count: usize,
    pub last_installed: Option<NaiveDate>,
    /// What is waiting, such as "Mozilla Firefox 145.0.1 → 146.0", if the lookup can name it.
    pub items: Vec<String>,
    /// Whether Windows waits for a restart to finish changes, which only Windows Update tells.
    pub restart: bool,
}

impl Found {
    pub fn count(count: usize) -> Self {
        Found { count, last_installed: None, items: Vec::new(), restart: false }
    }
}

/// Lines as Python's `str.splitlines` splits them, which is what the first versions read winget with.
fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, char)) = chars.next() {
        let breaks = matches!(
            char,
            '\n' | '\r' | '\u{0b}' | '\u{0c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        );
        if !breaks {
            continue;
        }
        lines.push(&text[start..index]);
        let mut end = index + char.len_utf8();
        if char == '\r' && chars.peek().is_some_and(|(_, next)| *next == '\n') {
            chars.next();
            end += 1;
        }
        start = end;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Whether a console gives the character two columns, as it does in Chinese, Japanese and Korean.
fn is_wide(char: char) -> bool {
    matches!(char as u32,
        0x1100..=0x115F | 0x231A..=0x231B | 0x2329..=0x232A | 0x23E9..=0x23EC | 0x23F0 | 0x23F3
        | 0x25FD..=0x25FE | 0x2614..=0x2615 | 0x2648..=0x2653 | 0x267F | 0x2693 | 0x26A1 | 0x26AA..=0x26AB
        | 0x26BD..=0x26BE | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA | 0x26F2..=0x26F3 | 0x26F5 | 0x26FA
        | 0x26FD | 0x2705 | 0x270A..=0x270B | 0x2728 | 0x274C | 0x274E | 0x2753..=0x2755 | 0x2757
        | 0x2795..=0x2797 | 0x27B0 | 0x27BF | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55
        | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xA000..=0xA4CF
        | 0xA960..=0xA97F | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE10..=0xFE19 | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F004 | 0x1F0CF | 0x1F18E | 0x1F191..=0x1F19A
        | 0x1F200..=0x1F202 | 0x1F210..=0x1F23B | 0x1F240..=0x1F248 | 0x1F250..=0x1F251
        | 0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F7E0..=0x1F7EB | 0x1F900..=0x1F9FF | 0x1FA70..=0x1FAFF
        | 0x20000..=0x2FFFD | 0x30000..=0x3FFFD)
}

/// How many columns a console gives the text.
fn width(text: &str) -> usize {
    text.chars().map(|char| if is_wide(char) { 2 } else { 1 }).sum()
}

/// Count the rows of winget's upgrade table.
///
/// The table is found by shape rather than by its words, which are translated: a rule of dashes as wide as the
/// table, then one row per package, then a summary sentence. winget pads every column but the last, so a
/// package's row runs as wide as the rule, or nearly: only the source's name in the last column can fall short
/// of it. The sentence underneath is shorter, or ends in a full stop rather than a source's name.
///
/// Spaces don't tell them apart: where a package has the widest entry in every column, its row has nothing but
/// single spaces, just like a sentence.
///
/// Without a table, only the exit code tells "nothing to upgrade" from an error: winget explains both in a
/// single translated sentence.
pub fn count_winget_table(output: &str, exit_code: i64) -> Option<usize> {
    match find_table(output) {
        Some(table) => (table.rows.len() < IMPLAUSIBLE).then_some(table.rows.len()),
        // No rule at all means winget said something else: that everything is up to date if it exited
        // cleanly, or why it failed.
        None => (!split_lines(output).is_empty() && exit_code == 0).then_some(0),
    }
}

/// The first table in winget's output: the line above its rule, which holds the column headings, and its rows.
struct Table<'a> {
    header: Option<&'a str>,
    rows: Vec<&'a str>,
}

fn find_table(output: &str) -> Option<Table<'_>> {
    let lines = split_lines(output);
    for (index, line) in lines.iter().enumerate() {
        let stripped = line.trim();
        if stripped.chars().count() > 10 && stripped.chars().all(|char| char == '-') {
            let rule = width(line.trim_end());
            let mut rows = Vec::new();
            for row in &lines[index + 1..] {
                let text = row.trim_end();
                let row_width = width(text);
                let fits = rule.saturating_sub(SOURCE_SLACK) <= row_width && row_width <= rule + 1;
                if !(fits && text.chars().last().is_some_and(char::is_alphanumeric)) {
                    break;
                }
                rows.push(*row);
            }
            let header = index.checked_sub(1).map(|above| lines[above]);
            return Some(Table { header, rows });
        }
    }
    None
}

/// The packages in winget's upgrade table, as "Mozilla Firefox 145.0.1 → 146.0".
///
/// The headings are translated, but they stand where their columns begin: the name runs up to the second
/// heading, the installed version from the third to the fourth and the new one from the fourth to the fifth.
/// A table whose headings can't be told apart gives no names, and the count alone is shown.
pub fn winget_table_items(output: &str) -> Vec<String> {
    let Some(Table { header: Some(header), rows }) = find_table(output) else { return Vec::new() };
    if rows.len() >= IMPLAUSIBLE {
        return Vec::new();
    }
    let Some(starts) = column_starts(header, &rows) else { return Vec::new() };
    let end = starts.get(4).copied().unwrap_or(usize::MAX);
    rows.iter()
        .map(|row| {
            let id = columns(row, starts[1], starts[2]);
            let name = terminal(&id).map_or_else(|| columns(row, 0, starts[1]), str::to_owned);
            let installed = columns(row, starts[2], starts[3]);
            let available = columns(row, starts[3], end);
            // winget writes "< 2.0" where it can't tell which older version is installed.
            if available.is_empty() {
                name
            } else if installed.is_empty() || installed.starts_with('<') {
                format!("{name} → {available}")
            } else {
                format!("{name} {installed} → {available}")
            }
        })
        .filter(|item| !item.is_empty())
        .collect()
}

/// Windows Terminal's English name, told by its ID, as the name winget lists is translated. winget may cut off the end of
/// a long ID.
fn terminal(id: &str) -> Option<&'static str> {
    let rest = id.strip_prefix("Microsoft.WindowsTerminal")?;
    Some(if rest.starts_with(".P") { "Windows Terminal Preview" } else { "Windows Terminal" })
}

/// Where winget's four or five columns begin, or None where the headings don't tell.
///
/// A heading can be two words, as two of them are in Korean, so there may be more words than columns. winget leaves a
/// space in front of every column, so a word below which a row has text right in front begins none.
fn column_starts(header: &str, rows: &[&str]) -> Option<Vec<usize>> {
    let mut starts = word_starts(header);
    if starts.len() > 5 {
        starts.retain(|start| start.checked_sub(1).is_none_or(|before| !rows.iter().any(|row| has_text(row, before))));
    }
    (4..=5).contains(&starts.len()).then_some(starts)
}

/// Whether the line has anything but a space at column `at`, where a wide character takes up two.
fn has_text(line: &str, at: usize) -> bool {
    let mut end = 0;
    line.chars()
        .find(|char| {
            end += if is_wide(*char) { 2 } else { 1 };
            at < end
        })
        .is_some_and(|char| !char.is_whitespace())
}

/// The columns at which the words of a line begin.
fn word_starts(line: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut column = 0;
    let mut after_space = true;
    for char in line.chars() {
        let space = char.is_whitespace();
        if !space && after_space {
            starts.push(column);
        }
        after_space = space;
        column += if is_wide(char) { 2 } else { 1 };
    }
    starts
}

/// The text of a line from column `from` up to column `to`, trimmed.
fn columns(line: &str, from: usize, to: usize) -> String {
    let mut column = 0;
    let mut text = String::new();
    for char in line.chars() {
        if (from..to).contains(&column) {
            text.push(char);
        }
        column += if is_wide(char) { 2 } else { 1 };
    }
    text.trim().to_owned()
}

/// What winget ends with where nobody has agreed to the Store's terms yet, as on a new account.
const TERMS_NOT_AGREED_TO: i32 = 0x8A15_0046_u32 as i32;

/// What winget ends with where it doesn't know an option, or can't make sense of what it is asked.
const NOT_UNDERSTOOD: i32 = 0x8A15_0002_u32 as i32;

/// What it ends with where it asks something and gets no answer, as it gets no input here.
const NO_ANSWER: i32 = 0x8A15_0042_u32 as i32;

/// Has winget list what it can upgrade. It looks in the Store as well, and lists nothing at all until someone has agreed
/// to the Store's terms. That is up to the user, so until then only winget's own source is asked, which has no terms.
fn list_upgrades(run: impl Fn(&[&str]) -> io::Result<Output>) -> io::Result<Output> {
    let ask = |args: &[&str]| {
        let output = run(&[args, &["--disable-interactivity"]].concat())?;
        // Before version 1.4 winget has no such option. It asks for the terms then, but doesn't wait for an answer.
        if output.code == Some(NOT_UNDERSTOOD) { run(args) } else { Ok(output) }
    };
    let output = ask(&["upgrade"])?;
    if !matches!(output.code, Some(TERMS_NOT_AGREED_TO | NO_ANSWER)) {
        return Ok(output);
    }
    ask(&["upgrade", "--source", "winget"])
}

/// Whether winget was given up on since the app started. It keeps the longer time even after an answer: a PC that slow
/// needs it the next time too.
static WINGET_IS_SLOW: AtomicBool = AtomicBool::new(false);

/// Runs winget with the time it gets, and remembers in `slow` if that wasn't enough.
fn in_its_time(slow: &AtomicBool, run: impl FnOnce(Duration) -> io::Result<Output>) -> io::Result<Output> {
    let result = run(if slow.load(Ordering::Relaxed) { SLOW_WINGET_TIMEOUT } else { WINGET_TIMEOUT });
    if result.as_ref().is_err_and(|error| error.kind() == io::ErrorKind::TimedOut) {
        slow.store(true, Ordering::Relaxed);
    }
    result
}

/// How many packages winget can upgrade and which, or None if its answer couldn't be read.
pub fn winget_upgrades() -> Result<Option<Found>, String> {
    // The checklist says so itself, and the log needn't say it again at every look.
    let Some(winget) = system::winget() else { return Ok(None) };
    let run = |args: &[&str]| in_its_time(&WINGET_IS_SLOW, |timeout| system::run_hidden(&winget, args, timeout));
    let output = list_upgrades(run).map_err(|error| format!("winget couldn't be run: {error}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    // winget's own error codes, such as 0x8A15000F, are negative as the 32-bit numbers they are.
    let code = output.code.map_or(-1, |code| i64::from(code as u32));
    Ok(count_winget_table(&text, code).map(|count| {
        let mut items = winget_table_items(&text);
        // Names only when they match the count, so the list never says something different from the number.
        if items.len() != count {
            items.clear();
        }
        Found { items, ..Found::count(count) }
    }))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowsUpdateSearch {
    pub software: usize,
    pub drivers: usize,
    /// What the counts are made of, by name. Empty if the search only counted, as PowerShell's does.
    pub software_names: Vec<String>,
    pub driver_names: Vec<String>,
    pub last_installed: Option<NaiveDate>,
}

/// The names of what waits, in the order to look at them: first what Windows installs by itself, then what it
/// offers under "Optional updates" and leaves to the user.
fn in_order(mut waiting: Vec<(String, bool)>) -> Vec<String> {
    waiting.sort_by_key(|(_, optional)| *optional);
    let name = |(title, optional): (String, bool)| {
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        if optional { format!("{title} (optional)") } else { title }
    };
    waiting.into_iter().map(name).collect()
}

/// Read the PowerShell search's answer, such as "3 1 2026-11-03", or None if it isn't one.
pub fn parse_search(output: &str) -> Option<WindowsUpdateSearch> {
    let parts: Vec<&str> = output.split_whitespace().collect();
    let [software, drivers, day] = parts[..] else { return None };
    let number = |text: &str| -> Option<usize> {
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        text.parse().ok().filter(|count| *count < IMPLAUSIBLE)
    };
    Some(WindowsUpdateSearch {
        software: number(software)?,
        drivers: number(drivers)?,
        last_installed: NaiveDate::parse_from_str(day, "%Y-%m-%d").ok(),
        ..WindowsUpdateSearch::default()
    })
}

/// One search for both Windows Update steps: type 1 is software, Windows itself included, and type 2 drivers
/// and firmware. The day updates were last installed comes along, which tells how current Windows is. The day is
/// written the same way in every region, as the calendar in use there may count other years: 2026 is 2569 in Thailand.
const SEARCH_SCRIPT: &str = "$ErrorActionPreference='Stop';\
$updates = (New-Object -ComObject Microsoft.Update.Session).CreateUpdateSearcher().Search('IsInstalled=0 and IsHidden=0').Updates;\
$software = @($updates | Where-Object { $_.Type -eq 1 }).Count;\
$drivers = @($updates | Where-Object { $_.Type -eq 2 }).Count;\
$installed = (New-Object -ComObject Microsoft.Update.AutoUpdate).Results.LastInstallationSuccessDate;\
$day = if ($installed -and $installed.Year -gt 2000) { $installed.ToString('yyyy-MM-dd', [cultureinfo]::InvariantCulture) } else { '-' };\
($software, $drivers, $day) -join ' '";

/// The day an OLE date falls on, in local time: days since the end of 1899, in UTC as Windows Update keeps it.
fn ole_date(value: f64) -> Option<NaiveDate> {
    if !value.is_finite() || value < 1.0 {
        return None;
    }
    let seconds = ((value - 25569.0) * 86400.0).round() as i64;
    let when = Utc.timestamp_opt(seconds, 0).single()?;
    let day = when.with_timezone(&Local).date_naive();
    (day > NaiveDate::from_ymd_opt(2000, 12, 31)?).then_some(day)
}

/// Why the COM search failed. It is taken out of COM's error while COM still runs, since that error may hold one of
/// COM's objects, which mustn't be let go of once COM has stopped.
struct ComFailure {
    code: windows::core::HRESULT,
    text: String,
}

impl From<windows::core::Error> for ComFailure {
    fn from(error: windows::core::Error) -> Self {
        ComFailure { code: error.code(), text: error.to_string() }
    }
}

/// Ask the Windows Update Agent directly, as a standard user can.
fn search_with_com() -> Result<WindowsUpdateSearch, ComFailure> {
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::System::UpdateAgent::{
        AutomaticUpdates, IAutomaticUpdates2, IUpdate3, IUpdateSession, UpdateSession,
    };
    use windows::Win32::System::Variant::VT_DATE;
    use windows::core::{BSTR, Interface};

    // SAFETY: COM is started on this thread of its own and stopped only if it started, after the last interface and
    // the last error, which may hold an object of COM's, were dropped. The date is read only from a VARIANT that
    // says it holds one.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().map_err(ComFailure::from)?;
        let result = (|| -> windows::core::Result<WindowsUpdateSearch> {
            let session: IUpdateSession = CoCreateInstance(&UpdateSession, None, CLSCTX_ALL)?;
            let updates =
                session.CreateUpdateSearcher()?.Search(&BSTR::from("IsInstalled=0 and IsHidden=0"))?.Updates()?;
            let (mut software, mut drivers) = (Vec::new(), Vec::new());
            for index in 0..updates.Count()? {
                let update = updates.get_Item(index)?;
                let list = match update.Type()?.0 {
                    1 => &mut software,
                    2 => &mut drivers,
                    _ => continue,
                };
                let optional = update.cast::<IUpdate3>().and_then(|update| update.BrowseOnly());
                list.push((update.Title()?.to_string(), optional.is_ok_and(|optional| optional.as_bool())));
            }
            let last_installed = (|| -> windows::core::Result<Option<NaiveDate>> {
                let automatic: IAutomaticUpdates2 = CoCreateInstance(&AutomaticUpdates, None, CLSCTX_ALL)?;
                let value = automatic.Results()?.LastInstallationSuccessDate()?;
                let inner = &value.Anonymous.Anonymous;
                Ok(if inner.vt == VT_DATE { ole_date(inner.Anonymous.date) } else { None })
            })()
            .ok()
            .flatten();
            Ok(WindowsUpdateSearch {
                software: software.len(),
                drivers: drivers.len(),
                software_names: in_order(software),
                driver_names: in_order(drivers),
                last_installed,
            })
        })()
        .map_err(ComFailure::from);
        CoUninitialize();
        result
    }
}

/// Whether COM refused the search for something about this process, such as how COM is set up in it or an
/// interface it can't reach the way it asks, which PowerShell, a process of its own that goes through
/// IDispatch, might not run into. Windows Update's own errors, such as no network or its service turned off,
/// would only come again there, and the checklist tries a failed search again by itself, a minute later at first.
fn refused_here(code: windows::core::HRESULT) -> bool {
    use windows::Win32::Foundation::{
        CO_E_NOTINITIALIZED, E_ACCESSDENIED, E_NOINTERFACE, REGDB_E_IIDNOTREG, RPC_E_CHANGED_MODE,
    };
    [E_ACCESSDENIED, E_NOINTERFACE, REGDB_E_IIDNOTREG, CO_E_NOTINITIALIZED, RPC_E_CHANGED_MODE].contains(&code)
}

/// The same search through PowerShell, given as long as is left of the time for the whole search.
fn search_with_powershell(timeout: Duration) -> Option<WindowsUpdateSearch> {
    let output = system::run_hidden(
        &system::powershell(),
        &["-NoProfile", "-NonInteractive", "-Command", SEARCH_SCRIPT],
        timeout,
    )
    .ok()?;
    if output.code != Some(0) {
        return None;
    }
    parse_search(&String::from_utf8_lossy(&output.stdout))
}

/// A search's answer, with when it came.
type Answer<T> = (Instant, T);

/// A search that ran past its time, with the generation it was started for and where its answer will come.
type Unfinished<T> = Mutex<Option<(u64, Receiver<Answer<T>>)>>;

/// The Windows Update search that is still running: COM has no way to call it off.
static UNFINISHED_SEARCH: Unfinished<Option<WindowsUpdateSearch>> = Mutex::new(None);

/// What Windows Update has waiting. A search that hangs is given up on after two minutes. A higher `generation` than
/// before means that something was installed since, as far as the caller knows.
pub fn search_windows_update(generation: u64) -> Option<WindowsUpdateSearch> {
    let started = Instant::now();
    let search = move || match search_with_com() {
        Ok(result) => Some(result),
        Err(error) if refused_here(error.code) => {
            applog::info(
                "pending",
                format!("Windows Update's COM search was refused ({}); trying PowerShell", error.text),
            );
            search_with_powershell(WINDOWS_UPDATE_TIMEOUT.saturating_sub(started.elapsed()))
        }
        Err(error) => {
            applog::info("pending", format!("Windows Update's search failed: {}", error.text));
            None
        }
    };
    search_in_time(&UNFINISHED_SEARCH, "windows-update", WINDOWS_UPDATE_TIMEOUT, generation, search).flatten()
}

/// The answer of `search`, run on a thread of its own and given up on after `timeout`. A search that runs past
/// its time is kept in `unfinished` and waited for by the next call, rather than started a second time beside
/// it, where it would only hang the same way. The answer of one from an earlier `generation` no longer counts.
fn search_in_time<T: Send + 'static>(
    unfinished: &Unfinished<T>,
    name: &str,
    timeout: Duration,
    generation: u64,
    search: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let started = Instant::now();
    let mut unfinished = unfinished.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((of, earlier)) = unfinished.take() {
        match earlier.recv_timeout(timeout) {
            // Where searches take longer than `timeout`, a new one could never answer in time, so an answer that
            // came less than that long ago is the newest there can be. An older one is searched again.
            Ok((came, answer)) if of == generation && came.elapsed() < timeout => return Some(answer),
            Ok(_) | Err(RecvTimeoutError::Disconnected) => {}
            Err(RecvTimeoutError::Timeout) => {
                *unfinished = Some((of, earlier));
                return None;
            }
        }
    }
    let (sender, receiver) = channel();
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let answer = search();
            let _ = sender.send((Instant::now(), answer));
        })
        .ok()?;
    match receiver.recv_timeout(timeout.saturating_sub(started.elapsed())) {
        Ok((_, answer)) => Some(answer),
        Err(RecvTimeoutError::Timeout) => {
            *unfinished = Some((generation, receiver));
            None
        }
        Err(RecvTimeoutError::Disconnected) => None,
    }
}

/// Given the generation it is for.
type Search = Box<dyn Fn(u64) -> Option<WindowsUpdateSearch> + Send + Sync>;

/// Windows Update searched once for every lookup that asks within a minute. A search takes a while, and a
/// second one started alongside would only wait for the first.
pub struct SharedSearch {
    search: Search,
    fresh_for: Duration,
    /// Raised by `forget`, so a search cached or still running from before then no longer counts as fresh.
    generation: AtomicU64,
    last: Mutex<Option<(Instant, u64, Option<WindowsUpdateSearch>)>>,
}

impl SharedSearch {
    pub fn new(search: Search) -> Self {
        SharedSearch {
            search,
            fresh_for: Duration::from_secs(60),
            generation: AtomicU64::new(0),
            last: Mutex::new(None),
        }
    }

    pub fn get(&self) -> Option<WindowsUpdateSearch> {
        let mut last = self.last.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let generation = self.generation.load(Ordering::SeqCst);
        if let Some((when, of, result)) = &*last
            && *of == generation
            && when.elapsed() < self.fresh_for
        {
            return result.clone();
        }
        let result = (self.search)(generation);
        *last = Some((Instant::now(), generation, result.clone()));
        result
    }

    /// Forget the last search, so the next lookup asks Windows Update again, such as after the user installed
    /// updates. Doesn't wait for a search that is running.
    pub fn forget(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }
}

pub type LookupFn = Arc<dyn Fn() -> Result<Option<Found>, String> + Send + Sync>;

/// The lookups for the steps whose counts can be told, by step id, sharing one Windows Update search with
/// whatever else asks, such as the PC info tab.
pub fn standard_lookups(search: Arc<SharedSearch>) -> HashMap<&'static str, LookupFn> {
    let mut lookups: HashMap<&'static str, LookupFn> = HashMap::new();
    lookups.insert(WINGET, Arc::new(winget_upgrades));
    let shared = search.clone();
    lookups.insert(
        WINDOWS_UPDATE,
        Arc::new(move || {
            // Whether a restart is pending is asked each time: it takes microseconds, and a restart may have
            // become due since the search.
            Ok(shared.get().map(|found| Found {
                last_installed: found.last_installed,
                restart: pcinfo::restart_pending(),
                items: found.software_names,
                ..Found::count(found.software)
            }))
        }),
    );
    lookups.insert(
        DRIVERS,
        Arc::new(move || {
            Ok(search.get().map(|found| Found { items: found.driver_names, ..Found::count(found.drivers) }))
        }),
    );
    lookups
}

/// Whether one of the packages winget lists is Windows Terminal, which has the same name here in every language.
pub fn has_terminal(items: &[&str]) -> bool {
    items.iter().any(|item| item.starts_with("Windows Terminal "))
}

/// '12 upgrades waiting', in the words that suit the step, and how many of them are new since it was ticked.
pub fn describe(step_id: &str, count: usize, new: usize) -> String {
    let (one, many) = match step_id {
        WINGET => ("upgrade", "upgrades"),
        WINDOWS_UPDATE => ("update", "updates"),
        DRIVERS => ("driver update", "driver updates"),
        _ => ("item", "items"),
    };
    let what = if count == 1 { one } else { many };
    match new {
        0 => format!("{count} {what} waiting"),
        _ if new == count => format!("{count} new {what} since"),
        _ => format!("{count} {what} waiting, {new} new since"),
    }
}

#[derive(Clone)]
enum Lookup {
    /// What the tool answered, or None if its answer couldn't be read, such as from a search that failed.
    Found(Option<Found>),
    Failed,
}

impl Lookup {
    /// Whether the count is still unknown, so the lookup is tried again a while later.
    fn failed(&self) -> bool {
        matches!(self, Lookup::Failed | Lookup::Found(None))
    }
}

/// Counts of what each step has waiting, looked up in background threads.
///
/// `refresh()` starts the lookups for the steps a checklist actually has; `collect()`, called from the
/// window's thread, takes in the finished ones.
pub struct PendingChecks {
    lookups: HashMap<&'static str, LookupFn>,
    results: HashMap<String, Lookup>,
    /// When a step's lookup last failed, and how many times in a row it has.
    failed: HashMap<String, (Instant, u32)>,
    running: HashSet<String>,
    /// The running lookups asked for again since they started, such as after the user installed what they look
    /// for: each starts once more when it is done, as what it finds may be from before.
    recheck_after: HashSet<String>,
    /// What a step's Open button left waiting, such as the packages `winget upgrade --all` skips: still named
    /// under the step, but no longer counted. A newer version makes a package a different entry, which counts.
    skipped: HashMap<String, BTreeSet<String>>,
    /// What a step had waiting before its Open button's command ran, for the next lookup to start to compare with, or
    /// None where that wasn't known.
    compare: HashMap<String, Option<BTreeSet<String>>>,
    /// The same, for the lookups that have started since.
    before: HashMap<String, Option<BTreeSet<String>>>,
    sender: Sender<(String, Lookup)>,
    receiver: Receiver<(String, Lookup)>,
    notify: Arc<dyn Fn() + Send + Sync>,
}

impl PendingChecks {
    pub fn new(lookups: HashMap<&'static str, LookupFn>, notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (sender, receiver) = channel();
        PendingChecks {
            lookups,
            results: HashMap::new(),
            failed: HashMap::new(),
            running: HashSet::new(),
            recheck_after: HashSet::new(),
            skipped: HashMap::new(),
            compare: HashMap::new(),
            before: HashMap::new(),
            sender,
            receiver,
            notify,
        }
    }

    #[cfg(test)]
    pub fn busy(&self) -> bool {
        !self.running.is_empty()
    }

    pub fn handles(&self, step_id: &str) -> bool {
        self.lookups.contains_key(step_id)
    }

    /// Look up the counts for the steps in `step_ids` that haven't been counted, whose lookup failed a while
    /// ago, or all of them with `recheck`. Returns true if anything shown changed.
    pub fn refresh<'a>(&mut self, step_ids: impl IntoIterator<Item = &'a str>, recheck: bool) -> bool {
        let mut changed = false;
        for step_id in step_ids {
            let Some(lookup) = self.lookups.get(step_id).cloned() else { continue };
            if self.running.contains(step_id) {
                if recheck {
                    self.recheck_after.insert(step_id.to_owned());
                }
                continue;
            }
            let retry = self.results.get(step_id).is_some_and(Lookup::failed)
                && self.failed.get(step_id).is_some_and(|(when, times)| when.elapsed() >= retry_after(*times));
            if !(recheck || !self.results.contains_key(step_id) || retry) {
                continue;
            }
            self.results.remove(step_id);
            self.running.insert(step_id.to_owned());
            if let Some(items) = self.compare.remove(step_id) {
                self.before.insert(step_id.to_owned(), items);
            }
            let sender = self.sender.clone();
            let notify = self.notify.clone();
            let id = step_id.to_owned();
            let started = std::thread::Builder::new().name(format!("pending-{id}")).spawn(move || {
                let result = match lookup() {
                    Ok(found) => Lookup::Found(found),
                    Err(error) => {
                        // These are other people's command line tools: whatever goes wrong, the count is unknown.
                        applog::warning("pending", format!("Couldn't count what {id} has waiting: {error}"));
                        Lookup::Failed
                    }
                };
                let _ = sender.send((id, result));
                notify();
            });
            if started.is_err() {
                self.running.remove(step_id);
                self.results.insert(step_id.to_owned(), Lookup::Failed);
                self.note_failure(step_id);
            }
            changed = true;
        }
        changed
    }

    /// Take in finished lookups, and start again those asked for again while they ran. Returns true if there
    /// were any.
    pub fn collect(&mut self) -> bool {
        let mut collected = false;
        let mut again = Vec::new();
        while let Ok((step_id, result)) = self.receiver.try_recv() {
            self.running.remove(&step_id);
            if self.recheck_after.remove(&step_id) {
                again.push(step_id.clone());
            }
            match &result {
                Lookup::Failed | Lookup::Found(None) => self.note_failure(&step_id),
                Lookup::Found(Some(found)) => {
                    self.failed.remove(&step_id);
                    if names_all(found) {
                        // Kept until a lookup can tell, not only until one fails.
                        let before = self.before.remove(&step_id);
                        let skipped = self.skipped.entry(step_id.clone()).or_default();
                        match before {
                            Some(Some(before)) => skipped.extend(before),
                            Some(None) => skipped.extend(found.items.iter().cloned()),
                            None => {}
                        }
                        // Whatever is no longer waiting, or now waits with a newer version, needn't be remembered.
                        skipped.retain(|item| found.items.contains(item));
                    }
                }
            }
            self.results.insert(step_id, result);
            collected = true;
        }
        self.refresh(again.iter().map(String::as_str), true);
        collected
    }

    fn note_failure(&mut self, step_id: &str) {
        let times = self.failed.get(step_id).map_or(0, |(_, times)| *times);
        self.failed.insert(step_id.to_owned(), (Instant::now(), times.saturating_add(1)));
    }

    pub fn status(&self, step_id: &str) -> Status {
        if !self.lookups.contains_key(step_id) {
            return Status::CheckFailed;
        }
        match self.results.get(step_id) {
            None => Status::Checking,
            Some(Lookup::Failed | Lookup::Found(None)) => Status::CheckFailed,
            Some(Lookup::Found(Some(found))) => {
                let count = if names_all(found) { self.items(step_id).len() } else { found.count };
                if count > 0 {
                    Status::Pending(count)
                } else if found.restart {
                    Status::RestartPending
                } else {
                    Status::NothingPending
                }
            }
        }
    }

    /// The day Windows last installed updates, once the step's lookup has found out.
    pub fn last_installed(&self, step_id: &str) -> Option<NaiveDate> {
        match self.results.get(step_id) {
            Some(Lookup::Found(Some(found))) => found.last_installed,
            _ => None,
        }
    }

    /// What the step has waiting, by name, where its lookup can tell.
    pub fn items(&self, step_id: &str) -> Vec<&str> {
        self.found_items(step_id, false)
    }

    /// What the step still has waiting after its Open button's command, which isn't counted.
    pub fn skipped(&self, step_id: &str) -> Vec<&str> {
        self.found_items(step_id, true)
    }

    fn found_items(&self, step_id: &str, skipped: bool) -> Vec<&str> {
        let Some(Lookup::Found(Some(found))) = self.results.get(step_id) else { return Vec::new() };
        let remembered = self.skipped.get(step_id);
        found
            .items
            .iter()
            .filter(|item| remembered.is_some_and(|remembered| remembered.contains(*item)) == skipped)
            .map(String::as_str)
            .collect()
    }

    /// Everything the step's lookup found, by name, or None while it can't tell.
    pub fn found(&self, step_id: &str) -> Option<BTreeSet<String>> {
        match self.results.get(step_id) {
            Some(Lookup::Found(Some(found))) if names_all(found) => Some(found.items.iter().cloned().collect()),
            _ => None,
        }
    }

    /// How much of what the step has waiting isn't in `known`. A lookup that only counts can tell just when
    /// nothing was known.
    pub fn new_since(&self, step_id: &str, known: &BTreeSet<String>) -> usize {
        match self.results.get(step_id) {
            Some(Lookup::Found(Some(found))) if names_all(found) => {
                self.items(step_id).into_iter().filter(|item| !known.contains(*item)).count()
            }
            Some(Lookup::Found(Some(found))) if known.is_empty() => found.count,
            _ => 0,
        }
    }

    /// What earlier runs of the step's Open button left, as saved with the checklist.
    pub fn remembered_skips(&self, step_id: &str) -> BTreeSet<String> {
        self.skipped.get(step_id).cloned().unwrap_or_default()
    }

    pub fn remember_skips(&mut self, step_id: &str, items: BTreeSet<String>) {
        self.skipped.insert(step_id.to_owned(), items);
    }

    /// Once the step's next lookup is in, what it still finds of `items`, what the step had waiting before its
    /// Open button's command ran, is taken as what the command can't do anything about. Where that wasn't known, as
    /// when the command had to set winget up first, that is all it still finds.
    pub fn compare_next_lookup(&mut self, step_id: &str, items: Option<BTreeSet<String>>) {
        self.compare.insert(step_id.to_owned(), items);
    }
}

/// How long a lookup that failed `times` in a row waits before it is tried again.
fn retry_after(times: u32) -> Duration {
    let doubled = RETRY_AFTER.saturating_mul(2u32.saturating_pow(times.saturating_sub(1)));
    doubled.min(RETRY_AT_MOST_EVERY)
}

/// Whether a lookup named everything it counted, so that what it names can be left out of the count.
fn names_all(found: &Found) -> bool {
    found.items.len() == found.count
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "Name                                ID                         Version Verfügbar Quelle\n\
---------------------------------------------------------------------------------------\n\
Mozilla Firefox                     Mozilla.Firefox            145.0.1 146.0     winget\n\
GitHub CLI                          GitHub.cli                 2.100.0 2.101.0   winget\n\
Microsoft GameInput                 Microsoft.GameInput        3.4.218 3.5.270   winget\n\
Microsoft Visual Studio Code (User) Microsoft.VisualStudioCode 1.137.0 1.138.0   winget\n\
4 Aktualisierungen verfügbar.\n";

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    fn checks(
        step: &'static str,
        lookup: impl Fn() -> Result<Option<Found>, String> + Send + Sync + 'static,
    ) -> PendingChecks {
        let mut lookups: HashMap<&'static str, LookupFn> = HashMap::new();
        lookups.insert(step, Arc::new(lookup));
        PendingChecks::new(lookups, Arc::new(|| {}))
    }

    fn wait_for(checks: &mut PendingChecks) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while checks.busy() && Instant::now() < deadline {
            checks.collect();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn rows_are_counted_whatever_language_winget_speaks() {
        assert_eq!(count_winget_table(TABLE, 0), Some(4));
    }

    #[test]
    fn a_row_with_the_widest_entry_in_every_column_still_counts() {
        // What winget said on 2026-11-03: Audacity fills every column, so its row has only single spaces.
        let output = "Name         ID                Version         Verfügbar       Quelle\n\
---------------------------------------------------------------------\n\
Audacity 4.0 Audacity.Audacity 4.0.1.262721353 4.0.2.263060742 winget\n\
Obsidian     Obsidian.Obsidian 1.14.5          1.15.0          winget\n\
2 Aktualisierungen verfügbar.\n";
        assert_eq!(count_winget_table(output, 0), Some(2));
    }

    #[test]
    fn rows_from_different_sources_count() {
        let output = "Name      Id                Version   Available Source\n\
------------------------------------------------------\n\
Notepad++ Notepad++.Notepad++ 8.6     8.7       winget\n\
Spotify   9NCBCSZSJRSB      1.2.40    1.2.45    msstore\n\
2 upgrades available.\n";
        assert_eq!(count_winget_table(output, 0), Some(2));
    }

    #[test]
    fn wide_characters_take_two_columns() {
        // A long Japanese name: 15 characters taking 30 columns, so the row is as wide as the rule in the
        // console although it has far fewer characters.
        let name = "日本語の長いアプリケーション名";
        let row = format!("{name}{}winget", " ".repeat(24));
        let output = format!("名前\n{}\n{row}\n1 個のアップグレードが利用可能です。\n", "-".repeat(60));
        assert!(row.chars().count() < 60 - 12);
        assert_eq!(count_winget_table(&output, 0), Some(1));
    }

    #[test]
    fn a_wordier_summary_is_still_not_counted_as_a_row() {
        let wordy = TABLE.replace(
            "4 Aktualisierungen verfügbar.",
            "4 Aktualisierungen sind verfügbar und können jetzt installiert werden.",
        );
        assert_eq!(count_winget_table(&wordy, 0), Some(4));
    }

    #[test]
    fn no_table_means_nothing_to_upgrade() {
        assert_eq!(count_winget_table("Keine installierten Pakete gefunden.\n", 0), Some(0));
    }

    #[test]
    fn no_output_at_all_is_not_an_answer() {
        assert_eq!(count_winget_table("", 0), None);
    }

    #[test]
    fn a_failing_winget_is_not_taken_for_nothing_to_upgrade() {
        // What winget said, and the code it exited with, when asked to search a source that doesn't exist.
        let output =
            "Keine Quellen entsprechen dem angegebenen Wert: gibtsnicht\nDie konfigurierten Quellen sind:\n  winget\n";
        assert_eq!(count_winget_table(output, 0x8A15_0012), None);
    }

    #[test]
    fn the_rows_of_a_table_count_whatever_the_exit_code() {
        // Packages winget did list are waiting, whatever else went wrong.
        assert_eq!(count_winget_table(TABLE, 0x8A15_000F), Some(4));
    }

    #[test]
    fn an_absurd_number_of_rows_is_not_an_answer() {
        let rows: String =
            (0..1200).map(|index| format!("Package{index}   Id{index}   1.0   2.0   winget\n")).collect();
        assert_eq!(count_winget_table(&format!("{}\n{rows}", "-".repeat(40)), 0), None);
    }

    #[test]
    fn winget_leaves_the_store_out_until_its_terms_are_agreed_to() {
        let answer = |code: i32| Output { code: Some(code), stdout: TABLE.into(), stderr: Vec::new() };
        // What it is asked, if it ends with this code while the Store is among what it looks in.
        let asked = |code: i32| {
            let asked = Mutex::new(Vec::new());
            let run = |args: &[&str]| {
                asked.lock().unwrap().push(args.join(" "));
                Ok(answer(if args.contains(&"--source") { 0 } else { code }))
            };
            let ended = list_upgrades(run).unwrap().code;
            (asked.into_inner().unwrap(), ended)
        };
        let (all, own) = ("upgrade --disable-interactivity", "upgrade --source winget --disable-interactivity");
        assert_eq!(asked(TERMS_NOT_AGREED_TO), (vec![all.to_owned(), own.to_owned()], Some(0)));
        for code in [0, 0x8A15_0012_u32 as i32] {
            assert_eq!(asked(code), (vec![all.to_owned()], Some(code)));
        }
    }

    #[test]
    fn a_winget_from_before_the_option_is_asked_without_it() {
        // What an old winget is asked, and what it ends with, where the Store's terms are agreed to and where not.
        for (agreed, expected) in [
            (true, vec!["upgrade --disable-interactivity", "upgrade"]),
            (
                false,
                vec![
                    "upgrade --disable-interactivity",
                    "upgrade",
                    "upgrade --source winget --disable-interactivity",
                    "upgrade --source winget",
                ],
            ),
        ] {
            let asked = Mutex::new(Vec::new());
            let run = |args: &[&str]| {
                asked.lock().unwrap().push(args.join(" "));
                let (code, said) = if args.contains(&"--disable-interactivity") {
                    (NOT_UNDERSTOOD, "Argument name was not recognized for the current command\n")
                } else if agreed || args.contains(&"--source") {
                    (0, TABLE)
                } else {
                    (NO_ANSWER, "")
                };
                Ok(Output { code: Some(code), stdout: said.into(), stderr: Vec::new() })
            };
            let output = list_upgrades(run).unwrap();
            assert_eq!((output.code, output.stdout), (Some(0), TABLE.into()), "{agreed}");
            assert_eq!(asked.into_inner().unwrap(), expected);
        }
    }

    #[test]
    fn winget_gets_more_time_once_it_ran_out_of_it() {
        use io::ErrorKind::{NotFound, TimedOut};
        let slow = AtomicBool::new(false);
        // How each run ends, and the time it was given.
        for (error, expected) in [
            (None, WINGET_TIMEOUT),
            (Some(NotFound), WINGET_TIMEOUT),
            (Some(TimedOut), WINGET_TIMEOUT),
            (Some(TimedOut), SLOW_WINGET_TIMEOUT),
            (None, SLOW_WINGET_TIMEOUT),
            (None, SLOW_WINGET_TIMEOUT),
        ] {
            let mut given = None;
            let result = in_its_time(&slow, |timeout| {
                given = Some(timeout);
                match error {
                    Some(kind) => Err(kind.into()),
                    None => Ok(Output { code: Some(0), stdout: Vec::new(), stderr: Vec::new() }),
                }
            });
            assert_eq!(result.err().map(|error| error.kind()), error);
            assert_eq!(given, Some(expected), "{error:?}");
        }
    }

    #[test]
    fn winget_progress_spinners_do_not_hide_the_table() {
        let output = format!("\r-\r\\\r|\r/\r{TABLE}");
        assert_eq!(count_winget_table(&output, 0), Some(4));
        assert_eq!(count_winget_table(&TABLE.replace('\n', "\r\n"), 0), Some(4));
    }

    #[test]
    fn winget_names_the_packages_it_can_upgrade() {
        let items = winget_table_items(&format!("\r-\r\\\r{TABLE}"));
        assert_eq!(items.len(), 4);
        assert_eq!(items[0], "Mozilla Firefox 145.0.1 → 146.0");
        assert_eq!(items[3], "Microsoft Visual Studio Code (User) 1.137.0 → 1.138.0");
        let unsure = "Name            ID              Version          Available      Source
            ---------------------------------------------------------------------
            Ubisoft Connect Ubisoft.Connect < 175.1.0.13416  175.1.0.13416  winget
";
        let unsure: String = unsure
            .lines()
            .map(|line| {
                format!(
                    "{}
",
                    line.trim_start()
                )
            })
            .collect();
        assert_eq!(winget_table_items(&unsure), ["Ubisoft Connect → 175.1.0.13416"]);
        // Without headings to go by, there are no names, only the count.
        assert!(winget_table_items(&TABLE.lines().skip(1).collect::<Vec<_>>().join("\n")).is_empty());
    }

    /// winget's table as it pads it: each column as wide as its widest entry or its heading, with a space behind it.
    fn table(headings: [&str; 5], rows: &[[&str; 5]]) -> String {
        let widest = |column: usize| rows.iter().map(|row| width(row[column])).max().unwrap_or(0);
        let widths: Vec<usize> = (0..5).map(|column| widest(column).max(width(headings[column]))).collect();
        let line = |cells: &[&str; 5]| {
            let pad = |(cell, wide): (&&str, &usize)| format!("{cell}{}", " ".repeat(wide - width(cell)));
            cells.iter().zip(&widths).map(pad).collect::<Vec<_>>().join(" ").trim_end().to_owned()
        };
        let rule = "-".repeat(widths.iter().sum::<usize>() + 4);
        let rows: Vec<String> = rows.iter().map(line).collect();
        format!("{}\n{rule}\n{}\n", line(&headings), rows.join("\n"))
    }

    /// The headings in Korean, two of which are two words.
    const KOREAN: [&str; 5] = ["이름", "장치 ID", "버전", "사용 가능", "원본"];

    #[test]
    fn headings_of_two_words_don_t_shift_the_columns() {
        let output = table(
            KOREAN,
            &[
                ["Mozilla Firefox", "Mozilla.Firefox", "145.0.1", "146.0", "winget"],
                ["카카오톡", "Kakao.KakaoTalk", "4.5.0", "4.6.10", "winget"],
                ["7-Zip", "7zip.7zip", "< 24.09", "25.01", "winget"],
            ],
        );
        assert_eq!(count_winget_table(&output, 0), Some(3));
        let expected = ["Mozilla Firefox 145.0.1 → 146.0", "카카오톡 4.5.0 → 4.6.10", "7-Zip → 25.01"];
        assert_eq!(winget_table_items(&output), expected);
    }

    #[test]
    fn a_wide_character_in_front_of_a_word_counts_as_text_there() {
        assert!(has_text("앱 1", 0) && has_text("앱 1", 1) && has_text("앱 1", 3));
        assert!(!has_text("앱 1", 2) && !has_text("앱 1", 4));
    }

    #[test]
    fn versions_too_short_to_tell_the_columns_give_no_names() {
        // No version reaches the second word of its heading, so that one could begin a column too.
        let output = table(KOREAN, &[["Paint.NET", "dotPDN.PaintDotNet", "5.0", "5.1", "winget"]]);
        assert_eq!(count_winget_table(&output, 0), Some(1));
        assert!(winget_table_items(&output).is_empty());
    }

    #[test]
    fn windows_terminal_is_known_by_its_id_in_every_language() {
        let german = ["Name", "ID", "Version", "Verfügbar", "Quelle"];
        let french = ["Nom", "ID", "Version", "Disponible", "Source"];
        let japanese = ["名前", "ID", "バージョン", "利用可能", "ソース"];
        let (stable, preview) = ("Microsoft.WindowsTerminal", "Microsoft.WindowsTerminal.Preview");
        for (headings, name, id, expected) in [
            (german, "Windows-Terminal", stable, "Windows Terminal 1.21 → 1.22"),
            (french, "Terminal Windows", stable, "Windows Terminal 1.21 → 1.22"),
            (french, "Terminal Windows (préversion)", preview, "Windows Terminal Preview 1.21 → 1.22"),
            (japanese, "Windows ターミナル", stable, "Windows Terminal 1.21 → 1.22"),
            (japanese, "Windows ターミナル", "Microsoft.WindowsTerminal.Pre…", "Windows Terminal Preview 1.21 → 1.22"),
        ] {
            let items = winget_table_items(&table(headings, &[[name, id, "1.21", "1.22", "winget"]]));
            assert_eq!(items, [expected]);
            assert!(has_terminal(&[&items[0]]), "{name}");
        }
        let tabby = ["Tabby Terminal", "Eugeny.Tabby", "1.0.2", "1.0.3", "winget"];
        let other = winget_table_items(&table(french, &[tabby]));
        assert_eq!(other, ["Tabby Terminal 1.0.2 → 1.0.3"]);
        assert!(!has_terminal(&[&other[0]]));
    }

    #[test]
    fn counts_are_described_in_the_words_of_the_step() {
        assert_eq!(describe("winget", 1, 0), "1 upgrade waiting");
        assert_eq!(describe("winget", 4, 0), "4 upgrades waiting");
        assert_eq!(describe("windows-update", 1, 0), "1 update waiting");
        assert_eq!(describe("windows-update", 0, 0), "0 updates waiting");
        assert_eq!(describe("drivers", 2, 0), "2 driver updates waiting");

        assert_eq!(describe("winget", 1, 1), "1 new upgrade since");
        assert_eq!(describe("drivers", 2, 2), "2 new driver updates since");
        assert_eq!(describe("winget", 4, 1), "4 upgrades waiting, 1 new since");
    }

    #[test]
    fn the_windows_update_search_is_read_strictly() {
        assert_eq!(
            parse_search("3 1 2026-11-03\n"),
            Some(WindowsUpdateSearch {
                software: 3,
                drivers: 1,
                last_installed: Some(date(2026, 11, 3)),
                ..WindowsUpdateSearch::default()
            })
        );
        // Windows can't tell when it last installed updates.
        assert_eq!(parse_search("0 0 -"), Some(WindowsUpdateSearch::default()));
        for output in ["", "Zugriff verweigert", "3 1", "5000 0 2026-11-03", "-1 0 -"] {
            assert_eq!(parse_search(output), None, "{output:?}");
        }
    }

    #[test]
    fn powershell_writes_the_day_the_same_way_in_every_region() {
        let formats: Vec<&str> = SEARCH_SCRIPT.split(".ToString(").skip(1).collect();
        assert_eq!(formats.len(), 1);
        assert!(formats[0].starts_with("'yyyy-MM-dd', [cultureinfo]::InvariantCulture)"), "{}", formats[0]);
    }

    #[test]
    fn powershell_searches_again_only_when_com_refused_this_process() {
        use windows::Win32::Foundation::{E_ACCESSDENIED, RPC_E_CHANGED_MODE};
        use windows::core::HRESULT;
        assert!(refused_here(E_ACCESSDENIED));
        assert!(refused_here(RPC_E_CHANGED_MODE));
        // Its service turned off, no network, a search Windows Update itself gave up on.
        for code in [0x8007_0422_u32, 0x8024_402C, 0x8024_0FFF] {
            assert!(!refused_here(HRESULT(code as i32)), "{code:#x}");
        }
    }

    #[test]
    #[ignore = "asks this PC's Windows Update, which takes a while"]
    fn search_this_pc() {
        match search_with_com() {
            Ok(search) => println!("{search:?}"),
            Err(failure) => println!("{:#x}: {}", failure.code.0, failure.text),
        }
    }

    #[test]
    fn ole_dates_are_read_as_days() {
        // 2026-11-03 12:00 UTC.
        let near_utc = Local::now().offset().local_minus_utc().abs() < 12 * 3600;
        assert_eq!(ole_date(46329.5), near_utc.then_some(date(2026, 11, 3)));
        assert_eq!(ole_date(0.0), None);
        assert_eq!(ole_date(f64::NAN), None);
    }

    #[test]
    fn both_windows_update_steps_share_one_search() {
        let searches = Arc::new(Mutex::new(0));
        let counter = searches.clone();
        let shared = Arc::new(SharedSearch::new(Box::new(move |_| {
            *counter.lock().unwrap() += 1;
            std::thread::sleep(Duration::from_millis(100));
            Some(WindowsUpdateSearch { software: 2, drivers: 1, ..WindowsUpdateSearch::default() })
        })));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let shared = shared.clone();
                std::thread::spawn(move || shared.get())
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|thread| thread.join().unwrap()).collect();
        assert_eq!(*searches.lock().unwrap(), 1);
        assert!(results.iter().all(|result| result.as_ref().is_some_and(|found| found.software == 2)));
    }

    #[test]
    fn windows_updates_are_named_with_the_optional_ones_last() {
        let search = |_| {
            Some(WindowsUpdateSearch {
                software: 2,
                drivers: 1,
                software_names: in_order(vec![
                    ("2026-12 Preview".to_owned(), true),
                    ("Security  Intelligence\r\nUpdate".to_owned(), false),
                ]),
                driver_names: in_order(vec![("Realtek - MEDIA".to_owned(), true)]),
                last_installed: None,
            })
        };
        let lookups = standard_lookups(Arc::new(SharedSearch::new(Box::new(search))));
        let items = |id: &str| lookups[id]().unwrap().unwrap().items;
        assert_eq!(items(WINDOWS_UPDATE), ["Security Intelligence Update", "2026-12 Preview (optional)"]);
        assert_eq!(items(DRIVERS), ["Realtek - MEDIA (optional)"]);
    }

    #[test]
    fn a_while_later_windows_update_is_searched_again() {
        let searches = Arc::new(Mutex::new(0));
        let counter = searches.clone();
        let mut shared = SharedSearch::new(Box::new(move |_| {
            *counter.lock().unwrap() += 1;
            None
        }));
        shared.get();
        shared.fresh_for = Duration::ZERO;
        shared.get();
        assert_eq!(*searches.lock().unwrap(), 2);
    }

    #[test]
    fn a_forgotten_search_is_made_again_at_once() {
        let searches = Arc::new(Mutex::new(Vec::new()));
        let counter = searches.clone();
        let shared = SharedSearch::new(Box::new(move |generation| {
            counter.lock().unwrap().push(generation);
            None
        }));
        shared.get();
        shared.get();
        shared.forget();
        shared.get();
        assert_eq!(*searches.lock().unwrap(), [0, 1]);
    }

    #[test]
    fn the_day_windows_last_installed_updates_comes_with_the_count() {
        let mut checks =
            checks(WINDOWS_UPDATE, || Ok(Some(Found { last_installed: Some(date(2026, 11, 3)), ..Found::count(2) })));
        assert_eq!(checks.last_installed(WINDOWS_UPDATE), None);
        checks.refresh([WINDOWS_UPDATE], false);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINDOWS_UPDATE), Status::Pending(2));
        assert_eq!(checks.last_installed(WINDOWS_UPDATE), Some(date(2026, 11, 3)));
    }

    #[test]
    fn a_restart_still_to_make_is_waiting_too() {
        let mut restart_only = checks(WINDOWS_UPDATE, || Ok(Some(Found { restart: true, ..Found::count(0) })));
        restart_only.refresh([WINDOWS_UPDATE], false);
        wait_for(&mut restart_only);
        assert_eq!(restart_only.status(WINDOWS_UPDATE), Status::RestartPending);
        // Updates still to install say more than the restart, which they will likely ask for again.
        let mut with_updates = checks(WINDOWS_UPDATE, || Ok(Some(Found { restart: true, ..Found::count(2) })));
        with_updates.refresh([WINDOWS_UPDATE], false);
        wait_for(&mut with_updates);
        assert_eq!(with_updates.status(WINDOWS_UPDATE), Status::Pending(2));
    }

    #[test]
    fn a_count_is_looked_up_in_the_background() {
        let mut checks = checks(WINGET, || Ok(Some(Found::count(4))));
        assert!(checks.refresh([WINGET], false));
        assert_eq!(checks.status(WINGET), Status::Checking);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::Pending(4));
        // Already counted: nothing to do until a recheck.
        assert!(!checks.refresh([WINGET], false));
        assert!(checks.refresh([WINGET], true));
    }

    #[test]
    fn nothing_waiting_is_its_own_answer() {
        let mut checks = checks(WINGET, || Ok(Some(Found::count(0))));
        checks.refresh([WINGET], false);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::NothingPending);
    }

    #[test]
    fn an_unreadable_answer_counts_as_a_failed_check() {
        let mut checks = checks(WINGET, || Ok(None));
        checks.refresh([WINGET], false);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::CheckFailed);
    }

    #[test]
    fn a_tool_that_blows_up_counts_as_a_failed_check() {
        let mut checks = checks(WINGET, || Err("winget is not installed".to_owned()));
        checks.refresh([WINGET], false);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::CheckFailed);
    }

    #[test]
    fn a_step_the_checklist_no_longer_has_is_not_looked_up() {
        let mut checks = checks(WINGET, || Ok(Some(Found::count(1))));
        assert!(!checks.refresh(["defender"], false));
        assert!(!checks.busy());
        assert_eq!(checks.status("defender"), Status::CheckFailed);
    }

    const EPIC: &str = "Epic Online Services 4.0.1 → 4.3.1";
    const TEAMSPEAK: &str = "TeamSpeak 5.0.0 → 6.0.0-beta4.1";
    const FIREFOX: &str = "Mozilla Firefox 145.0.1 → 146.0";

    fn upgrades(items: &[&str]) -> Found {
        Found { items: items.iter().map(|item| (*item).to_owned()).collect(), ..Found::count(items.len()) }
    }

    /// Checks whose winget answers with whatever `answer` holds at the time.
    fn changing(answer: &Arc<Mutex<Found>>) -> PendingChecks {
        let answer = answer.clone();
        checks(WINGET, move || Ok(Some(answer.lock().unwrap().clone())))
    }

    #[test]
    fn what_the_open_button_s_command_leaves_is_named_but_no_longer_counted() {
        // What a user's winget listed on 2026-11-28, with Firefox added, and `winget upgrade --all` upgraded
        // only Firefox.
        let answer = Arc::new(Mutex::new(upgrades(&[EPIC, FIREFOX, TEAMSPEAK])));
        let mut checks = changing(&answer);
        checks.refresh([WINGET], false);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::Pending(3));

        checks.compare_next_lookup(WINGET, checks.found(WINGET));
        *answer.lock().unwrap() = upgrades(&[EPIC, TEAMSPEAK]);
        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::NothingPending);
        assert!(checks.items(WINGET).is_empty());
        assert_eq!(checks.skipped(WINGET), [EPIC, TEAMSPEAK]);

        // A newer version counts again. The lookups after that one don't compare once more.
        let newer_epic = "Epic Online Services 4.0.1 → 4.4.0";
        let newer_firefox = "Mozilla Firefox 146.0 → 147.0";
        *answer.lock().unwrap() = upgrades(&[newer_epic, TEAMSPEAK, newer_firefox]);
        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::Pending(2));
        assert_eq!(checks.items(WINGET), [newer_epic, newer_firefox]);
        assert_eq!(checks.skipped(WINGET), [TEAMSPEAK]);
        assert_eq!(checks.remembered_skips(WINGET), BTreeSet::from([TEAMSPEAK.to_owned()]));
    }

    #[test]
    fn a_skipped_package_counts_again_with_a_newer_version_whatever_the_headings() {
        let listed = |available: &str| {
            let row = ["Epic Online Services", "EpicGames.EpicOnlineServices", "4.0.1", available, "winget"];
            let items = winget_table_items(&table(KOREAN, &[row]));
            Found { items, ..Found::count(1) }
        };
        let answer = Arc::new(Mutex::new(listed("4.3.1")));
        let mut checks = changing(&answer);
        checks.remember_skips(WINGET, BTreeSet::from([EPIC.to_owned()]));
        checks.refresh([WINGET], false);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::NothingPending);

        *answer.lock().unwrap() = listed("4.4.0");
        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::Pending(1));
    }

    #[test]
    fn a_lookup_that_fails_doesn_t_forget_what_the_command_was_to_upgrade() {
        let answer = Arc::new(Mutex::new(Some(upgrades(&[EPIC, FIREFOX]))));
        let shown = answer.clone();
        let mut checks = checks(WINGET, move || Ok(shown.lock().unwrap().clone()));
        let mut answers = |found: Option<Found>| {
            *answer.lock().unwrap() = found;
            checks.refresh([WINGET], true);
            wait_for(&mut checks);
            if checks.status(WINGET) == Status::Pending(2) {
                checks.compare_next_lookup(WINGET, checks.found(WINGET));
            }
            (checks.status(WINGET), checks.skipped(WINGET).into_iter().map(str::to_owned).collect::<Vec<_>>())
        };
        assert_eq!(answers(Some(upgrades(&[EPIC, FIREFOX]))), (Status::Pending(2), vec![]));
        assert_eq!(answers(None), (Status::CheckFailed, vec![]));
        assert_eq!(answers(Some(upgrades(&[EPIC]))), (Status::NothingPending, vec![EPIC.to_owned()]));
    }

    #[test]
    fn what_a_command_leaves_is_taken_as_skipped_even_if_nothing_was_known_before_it() {
        // There was no winget to ask until the Open button had Windows set it up.
        let answer = Arc::new(Mutex::new(None));
        let given = answer.clone();
        let mut checks = checks(WINGET, move || Ok(given.lock().unwrap().clone()));
        checks.refresh([WINGET], false);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::CheckFailed);

        checks.compare_next_lookup(WINGET, checks.found(WINGET));
        *answer.lock().unwrap() = Some(upgrades(&[EPIC, TEAMSPEAK]));
        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::NothingPending);
        assert_eq!(checks.skipped(WINGET), [EPIC, TEAMSPEAK]);

        // Only the first lookup after the command does that.
        *answer.lock().unwrap() = Some(upgrades(&[EPIC, FIREFOX]));
        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        assert_eq!(checks.items(WINGET), [FIREFOX]);
    }

    #[test]
    fn what_came_after_a_tick_is_told_from_what_was_there() {
        let answer = Arc::new(Mutex::new(upgrades(&[EPIC, TEAMSPEAK])));
        let mut checks = changing(&answer);
        assert_eq!(checks.found(WINGET), None, "no answer yet");
        checks.remember_skips(WINGET, BTreeSet::from([EPIC.to_owned()]));
        checks.refresh([WINGET], false);
        wait_for(&mut checks);
        let known = checks.found(WINGET).unwrap();
        assert_eq!(known, BTreeSet::from([EPIC.to_owned(), TEAMSPEAK.to_owned()]), "skipped ones are known too");
        assert_eq!(checks.new_since(WINGET, &known), 0);

        *answer.lock().unwrap() = upgrades(&[EPIC, FIREFOX, TEAMSPEAK]);
        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::Pending(2));
        assert_eq!(checks.new_since(WINGET, &known), 1);

        // A mere count says something only when nothing at all was waiting.
        *answer.lock().unwrap() = Found::count(3);
        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        assert_eq!(checks.found(WINGET), None);
        assert_eq!(checks.new_since(WINGET, &known), 0);
        assert_eq!(checks.new_since(WINGET, &BTreeSet::new()), 3);

        *answer.lock().unwrap() = Found::count(0);
        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        assert_eq!(checks.found(WINGET), Some(BTreeSet::new()));
        assert_eq!(checks.new_since(WINGET, &known), 0);
    }

    #[test]
    fn only_a_lookup_started_after_the_command_compares() {
        let answer = Arc::new(Mutex::new(upgrades(&[EPIC])));
        let mut checks = changing(&answer);
        // This one may have started while winget was still upgrading.
        checks.refresh([WINGET], false);
        checks.compare_next_lookup(WINGET, Some(BTreeSet::from([EPIC.to_owned()])));
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::Pending(1));

        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::NothingPending);
        assert_eq!(checks.skipped(WINGET), [EPIC]);
    }

    #[test]
    fn skips_saved_from_an_earlier_run_apply_only_where_the_lookup_names_everything() {
        let answer = Arc::new(Mutex::new(upgrades(&[EPIC, FIREFOX])));
        let mut checks = changing(&answer);
        checks.remember_skips(WINGET, BTreeSet::from([EPIC.to_owned()]));
        checks.refresh([WINGET], false);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::Pending(1));
        assert_eq!(checks.items(WINGET), [FIREFOX]);

        // Without names, the count can't tell which packages it holds.
        *answer.lock().unwrap() = Found::count(2);
        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::Pending(2));
        assert!(checks.skipped(WINGET).is_empty());
        assert_eq!(checks.remembered_skips(WINGET), BTreeSet::from([EPIC.to_owned()]));

        // Nothing waiting at all leaves nothing to remember.
        *answer.lock().unwrap() = Found::count(0);
        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::NothingPending);
        assert!(checks.remembered_skips(WINGET).is_empty());
    }

    /// Lets the step's last failure have happened `ago`.
    fn failed_ago(checks: &mut PendingChecks, step: &str, ago: Duration) {
        let (when, _) = checks.failed.get_mut(step).unwrap();
        *when = Instant::now() - ago;
    }

    #[test]
    fn failed_lookup_is_retried_after_a_while() {
        let mut checks = checks(WINGET, || Err("offline".to_owned()));
        checks.refresh([WINGET], false);
        wait_for(&mut checks);
        assert!(!checks.refresh([WINGET], false));
        failed_ago(&mut checks, WINGET, RETRY_AFTER);
        assert!(checks.refresh([WINGET], false));
    }

    #[test]
    fn an_answer_that_couldn_t_be_read_is_asked_for_again_after_a_while() {
        // Such as Windows Update's search at sign-in, before the PC is online.
        let mut checks = checks(WINDOWS_UPDATE, || Ok(None));
        checks.refresh([WINDOWS_UPDATE], false);
        wait_for(&mut checks);
        assert_eq!(checks.status(WINDOWS_UPDATE), Status::CheckFailed);
        assert!(!checks.refresh([WINDOWS_UPDATE], false));
        failed_ago(&mut checks, WINDOWS_UPDATE, RETRY_AFTER);
        assert!(checks.refresh([WINDOWS_UPDATE], false));
    }

    #[test]
    fn each_failure_in_a_row_waits_longer_and_an_answer_starts_over() {
        let answer = Arc::new(Mutex::new(None));
        let given = answer.clone();
        let mut checks = checks(WINGET, move || Ok(given.lock().unwrap().clone()));
        checks.refresh([WINGET], false);
        wait_for(&mut checks);
        failed_ago(&mut checks, WINGET, RETRY_AFTER);
        assert!(checks.refresh([WINGET], false));
        wait_for(&mut checks);
        // Failed twice now: a minute isn't long enough.
        failed_ago(&mut checks, WINGET, RETRY_AFTER);
        assert!(!checks.refresh([WINGET], false));
        failed_ago(&mut checks, WINGET, 2 * RETRY_AFTER);
        *answer.lock().unwrap() = Some(Found::count(3));
        assert!(checks.refresh([WINGET], false));
        wait_for(&mut checks);
        assert_eq!(checks.status(WINGET), Status::Pending(3));
        assert!(!checks.failed.contains_key(WINGET));

        // The next failure waits a minute again, not four.
        *answer.lock().unwrap() = None;
        checks.refresh([WINGET], true);
        wait_for(&mut checks);
        failed_ago(&mut checks, WINGET, RETRY_AFTER);
        assert!(checks.refresh([WINGET], false));
    }

    #[test]
    fn a_recheck_while_the_lookup_runs_looks_again_once_it_is_done() {
        let calls = Arc::new(AtomicU64::new(0));
        let counter = calls.clone();
        let (release, gate) = channel::<()>();
        let gate = Mutex::new(gate);
        let mut checks = checks(WINGET, move || {
            let first = counter.fetch_add(1, Ordering::SeqCst) == 0;
            gate.lock().unwrap().recv().map_err(|error| error.to_string())?;
            Ok(Some(if first { upgrades(&[EPIC, FIREFOX]) } else { upgrades(&[EPIC]) }))
        });
        checks.refresh([WINGET], false);
        // `winget upgrade --all` ends before the lookup that started with the window is done.
        checks.compare_next_lookup(WINGET, Some(BTreeSet::from([EPIC.to_owned(), FIREFOX.to_owned()])));
        assert!(!checks.refresh([WINGET], true));
        release.send(()).unwrap();
        release.send(()).unwrap();
        wait_for(&mut checks);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(checks.status(WINGET), Status::NothingPending);
        assert_eq!(checks.skipped(WINGET), [EPIC]);
        // Asked for once, looked again once.
        assert!(!checks.refresh([WINGET], false));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn retries_slow_down_to_a_limit() {
        assert_eq!(retry_after(1), RETRY_AFTER);
        assert_eq!(retry_after(2), 2 * RETRY_AFTER);
        assert_eq!(retry_after(3), 4 * RETRY_AFTER);
        assert_eq!(retry_after(5), RETRY_AT_MOST_EVERY);
        assert_eq!(retry_after(6), RETRY_AT_MOST_EVERY);
        assert_eq!(retry_after(u32::MAX), RETRY_AT_MOST_EVERY);
    }

    /// A search that counts its starts and answers `answer` once `gate` lets it.
    fn gated_search(starts: &Arc<AtomicU64>, gate: Receiver<()>, answer: u32) -> impl FnOnce() -> u32 + Send + 'static {
        let starts = starts.clone();
        move || {
            starts.fetch_add(1, Ordering::SeqCst);
            let _ = gate.recv();
            answer
        }
    }

    /// Waits until a `gated_search` has begun. On a busy PC its thread can take longer for that than the search is given.
    fn wait_for_start(starts: &AtomicU64) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while starts.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < deadline, "the search's thread hasn't begun after 5 seconds");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_search_that_runs_past_its_time_is_waited_for_and_not_started_again() {
        let unfinished = Mutex::new(None);
        let starts = Arc::new(AtomicU64::new(0));
        let (open, gate) = channel();
        let short = Duration::from_millis(50);
        assert_eq!(search_in_time(&unfinished, "test-search", short, 0, gated_search(&starts, gate, 1)), None);
        // Still running: asking again waits for that one.
        let (_never, never_opens) = channel();
        assert_eq!(search_in_time(&unfinished, "test-search", short, 0, gated_search(&starts, never_opens, 2)), None);
        wait_for_start(&starts);
        assert_eq!(starts.load(Ordering::SeqCst), 1);

        open.send(()).unwrap();
        let (_never, never_opens) = channel();
        let long = Duration::from_secs(5);
        assert_eq!(search_in_time(&unfinished, "test-search", long, 0, gated_search(&starts, never_opens, 3)), Some(1));
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert!(unfinished.lock().unwrap().is_none());

        // Once that answer is in, the next call searches anew.
        let (open, gate) = channel();
        open.send(()).unwrap();
        assert_eq!(search_in_time(&unfinished, "test-search", long, 0, gated_search(&starts, gate, 4)), Some(4));
        assert_eq!(starts.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn an_old_answer_of_a_search_that_ran_past_its_time_is_searched_again() {
        let starts = Arc::new(AtomicU64::new(0));
        let timeout = Duration::from_secs(5);
        // The answer came longer ago than a search may take.
        let (sender, earlier) = channel();
        sender.send((Instant::now() - 2 * timeout, 1)).unwrap();
        let unfinished = Mutex::new(Some((0, earlier)));
        let (open, gate) = channel();
        open.send(()).unwrap();
        assert_eq!(search_in_time(&unfinished, "test-search", timeout, 0, gated_search(&starts, gate, 2)), Some(2));
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_search_from_before_an_installation_is_waited_for_but_not_believed() {
        let unfinished = Mutex::new(None);
        let starts = Arc::new(AtomicU64::new(0));
        let short = Duration::from_millis(50);
        let (open, gate) = channel();
        assert_eq!(search_in_time(&unfinished, "test-search", short, 0, gated_search(&starts, gate, 1)), None);
        // Still running, so no second one beside it.
        let (_never, never_opens) = channel();
        assert_eq!(search_in_time(&unfinished, "test-search", short, 1, gated_search(&starts, never_opens, 2)), None);
        wait_for_start(&starts);
        assert_eq!(starts.load(Ordering::SeqCst), 1);

        open.send(()).unwrap();
        let (open, gate) = channel();
        open.send(()).unwrap();
        let long = Duration::from_secs(5);
        assert_eq!(search_in_time(&unfinished, "test-search", long, 1, gated_search(&starts, gate, 3)), Some(3));
        assert_eq!(starts.load(Ordering::SeqCst), 2);
    }
}
