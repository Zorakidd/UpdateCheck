//! The Steam settings that every new PC, and every account new to one, starts without: whether it starts with
//! Windows, which is the sign-in entry in `Run`, smooth scrolling, which is in Steam's own registry key, and the rest
//! in two files in each account's folder. One is for this PC alone and has Remote Play, Broadcasting, the library's
//! modes and the news about games. The other has the page Steam opens with and the chat's clock. Steam copies that
//! one to its cloud, and yet the two don't reliably come along to a new PC. Steam writes both files again when it
//! closes, so they are changed while it is closed.
//!
//! Drawing web views and decoding videos on the graphics card stay on: without them the processor does that work.
//! Nothing here touches downloads.

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::system::{self, Hive};
use crate::{applog, startup_apps};

/// One of the files with an account's settings.
struct Store {
    /// Where it is in the account's folder.
    file: &'static str,
    /// The block around everything in it.
    root: &'static str,
    /// Each setting by where it is in the block, and what it is to be.
    settings: &'static [(&'static [&'static str], Wanted)],
}

#[derive(Clone, Copy)]
enum Wanted {
    /// The value Steam writes for it.
    Text(&'static str),
    /// A value that holds an object in JSON, with this member true.
    True(&'static str),
}

/// How long Steam gets to close, which takes it some seconds.
const CLOSING: Duration = Duration::from_secs(60);

/// What is for this PC alone. Every account that signed in here has this file.
const LOCAL: Store = Store {
    file: r"config\localconfig.vdf",
    root: "UserLocalConfigStore",
    settings: &[
        // Broadcasting: disabled.
        (&["Broadcast", "Permissions"], Wanted::Text("0")),
        // Remote Play: off.
        (&["streaming_v2", "EnableStreaming"], Wanted::Text("0")),
        // Library: Low bandwidth mode, Low performance mode and Disable community content.
        (&["LibraryLowBandwidthMode"], Wanted::Text("1")),
        (&["LibraryLowPerfMode"], Wanted::Text("1")),
        (&["LibraryDisableCommunityContent"], Wanted::Text("1")),
        // Interface: no windows about new and upcoming releases.
        (&["news", "NotifyAvailableGames"], Wanted::Text("0")),
    ],
};
/// What Steam copies to its cloud.
const SHARED: Store = Store {
    file: r"7\remote\sharedconfig.vdf",
    root: "UserRoamingConfigStore",
    settings: &[
        // Interface: Start Up Location, the Library.
        (&["Software", "Valve", "Steam", "SteamDefaultDialog"], Wanted::Text("#app_games")),
        // Friends & Chat: 24-hour clock.
        (&["Software", "Valve", "Steam", "FriendsUI", "FriendsUIJSON"], Wanted::True("b24HourClock")),
    ],
};
const STORES: [&Store; 2] = [&LOCAL, &SHARED];
/// Interface: smooth scrolling in web views, which is on unless this is 0.
const SMOOTH_SCROLLING: &str = "SmoothScrollWebViews";

/// Where Steam is, and where it keeps its settings and Windows the sign-in entries, under HKEY_CURRENT_USER. The
/// tests use places of their own.
struct Places {
    steam: Option<PathBuf>,
    settings: String,
    run: String,
    approved: String,
}

fn windows() -> Places {
    let settings = r"Software\Valve\Steam".to_owned();
    // Steam writes its folder with forward slashes, such as c:/program files (x86)/steam.
    let steam = system::reg_string(Hive::CurrentUser, &settings, "SteamPath")
        .map(|path| PathBuf::from(path.replace('/', r"\")))
        .filter(|folder| folder.is_dir());
    Places {
        steam,
        settings,
        run: r"Software\Microsoft\Windows\CurrentVersion\Run".to_owned(),
        approved: r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run".to_owned(),
    }
}

/// The folders of the accounts that signed in to Steam on this PC, which are named by number.
fn accounts(steam: &Path) -> Vec<PathBuf> {
    let Ok(folders) = std::fs::read_dir(steam.join("userdata")) else { return Vec::new() };
    let mut accounts: Vec<PathBuf> = folders
        .filter_map(Result::ok)
        .filter(|folder| folder.file_name().to_str().is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit())))
        .map(|folder| folder.path())
        .filter(|folder| folder.join(LOCAL.file).is_file())
        .collect();
    accounts.sort();
    accounts
}

/// The accounts' settings files, each with what it is.
fn files(steam: &Path) -> Vec<(PathBuf, &'static Store)> {
    accounts(steam).iter().flat_map(|account| STORES.map(|store| (account.join(store.file), store))).collect()
}

/// The sign-in entries that start Steam, by their names in `Run`, and whether Task Manager lets each one run.
fn startup_entries(places: &Places) -> Vec<(String, bool)> {
    system::reg_value_names(Hive::CurrentUser, &places.run)
        .into_iter()
        .filter(|value| {
            system::reg_string(Hive::CurrentUser, &places.run, value)
                .is_some_and(|command| startup_apps::launches(&command, "steam.exe"))
        })
        .map(|value| {
            let on = startup_apps::approved(system::reg_binary(Hive::CurrentUser, &places.approved, &value).as_deref());
            (value, on)
        })
        .collect()
}

fn scrolls_plainly(places: &Places) -> bool {
    system::reg_dword(Hive::CurrentUser, &places.settings, SMOOTH_SCROLLING) == Some(0)
}

fn is_set_in(places: &Places) -> bool {
    let Some(steam) = &places.steam else { return false };
    let files = files(steam);
    !files.is_empty()
        && scrolls_plainly(places)
        && files.iter().all(|(file, store)| std::fs::read(file).is_ok_and(|text| store.is_set(&text)))
        && startup_entries(places).iter().all(|(_, on)| !on)
}

/// Gives every account its settings and takes away the sign-in entries, as Steam does when its box is unticked,
/// together with what Task Manager noted for them, which would keep the entry off once Steam wrote it again. It goes
/// on past what fails, and returns that if something else was changed. An error means that nothing was.
fn set_in(places: &Places) -> Result<Option<String>, String> {
    let steam = places.steam.as_ref().ok_or("Steam isn't installed for this account.")?;
    let files = files(steam);
    if files.is_empty() {
        return Err("Sign in to Steam once first, so that there are settings to change.".to_owned());
    }
    let (mut changed, mut failed) = (false, Vec::new());
    for (file, store) in &files {
        match write_settings(file, store) {
            Ok(written) => changed |= written,
            Err(error) => failed.push(format!("Couldn't change {}: {error}", file.display())),
        }
    }
    if !scrolls_plainly(places) {
        match system::create_reg_dword(Hive::CurrentUser, &places.settings, SMOOTH_SCROLLING, 0) {
            Ok(()) => changed = true,
            Err(error) => failed.push(format!("Couldn't turn off smooth scrolling: {error}")),
        }
    }
    for (value, _) in startup_entries(places) {
        let removed = system::delete_reg_value(Hive::CurrentUser, &places.run, &value).and_then(|()| {
            changed = true;
            system::delete_reg_value(Hive::CurrentUser, &places.approved, &value)
        });
        if let Err(error) = removed {
            failed.push(format!("Couldn't stop Steam from starting with Windows: {error}"));
        }
    }
    match failed.is_empty() {
        true => Ok(None),
        false if changed => Ok(Some(format!("{}\n\nThe rest is changed.", failed.join("\n")))),
        false => Err(failed.join("\n")),
    }
}

pub fn is_set() -> bool {
    is_set_in(&windows())
}

/// Closes Steam if it is open, the way its Exit does, changes the settings, and opens it again in the
/// notification area, where it starts.
pub fn set() -> Result<Option<String>, String> {
    let places = windows();
    let steam = places.steam.clone().ok_or("Steam isn't installed for this account.")?;
    let exe = steam.join("steam.exe").display().to_string();
    let open = system::processes_named("steam.exe").map_err(|error| error.to_string())?;
    if !open.is_empty() {
        applog::info("setup", "Closing Steam to change its settings.");
        // The Steam started for this hands -shutdown to the one open and ends.
        system::shell_execute("open", &exe, Some("-shutdown")).map_err(system::error_text)?;
        if !system::wait_for_processes(&open, CLOSING) {
            return Err("Steam didn't close within a minute. Close it, then try again.".to_owned());
        }
    }
    let result = set_in(&places);
    if !open.is_empty()
        && let Err(code) = system::shell_execute("open", &exe, Some("-silent"))
    {
        applog::warning("setup", format!("Couldn't open Steam again: {}", system::error_text(code)));
    }
    result
}

/// Gives the file every setting's value, and returns whether it had others. One that isn't there yet is left to
/// Steam, as a nearly empty one could take the place of the full one in Steam's cloud.
fn write_settings(file: &Path, store: &Store) -> io::Result<bool> {
    let text = std::fs::read(file).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => {
            io::Error::new(error.kind(), "Steam hasn't made it yet. Open Steam, sign in to this account and try again.")
        }
        _ => error,
    })?;
    let changed = store.set(&text).map_err(|Unexpected| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "the file isn't laid out the way Steam writes it, so it stays as it is",
        )
    })?;
    if changed == text {
        return Ok(false);
    }
    crate::state::replace_file(file, &changed)?;
    Ok(true)
}

// --- The file -------------------------------------------------------------------------------------------------

/// A text that isn't laid out the way Steam writes it.
#[derive(Debug, PartialEq, Eq)]
struct Unexpected;

/// A block of Steam's KeyValues text, by where its parts are in the text: keys and values in quotes, and blocks
/// in braces.
struct Block {
    entries: Vec<(Range<usize>, Value)>,
    /// Where its closing brace is, or the end of the text for the text itself.
    end: usize,
    /// How many blocks it is inside, plus one: what is in it is indented with as many tabs.
    depth: usize,
}

enum Value {
    /// What is between the quotes.
    Text(Range<usize>),
    Block(Block),
}

impl Block {
    /// The value of the first key that is `key`, its letters in either case, as Steam reads keys.
    fn get(&self, text: &[u8], key: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(name, _)| text[name.clone()].eq_ignore_ascii_case(key.as_bytes()))
            .map(|(_, value)| value)
    }
}

enum Token {
    Text(Range<usize>),
    Open,
    /// A closing brace, by where it is.
    Close(usize),
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    /// The next key, value or brace, past spaces and comments. None at the end of the text.
    fn token(&mut self) -> Result<Option<Token>, Unexpected> {
        let text = self.text;
        loop {
            let Some(&byte) = text.get(self.at) else { return Ok(None) };
            match byte {
                _ if byte.is_ascii_whitespace() => self.at += 1,
                b'/' if text.get(self.at + 1) == Some(&b'/') => {
                    self.at =
                        text[self.at..].iter().position(|&byte| byte == b'\n').map_or(text.len(), |end| self.at + end);
                }
                b'{' => {
                    self.at += 1;
                    return Ok(Some(Token::Open));
                }
                b'}' => {
                    self.at += 1;
                    return Ok(Some(Token::Close(self.at - 1)));
                }
                b'"' => {
                    let start = self.at + 1;
                    let mut at = start;
                    loop {
                        match text.get(at) {
                            None => return Err(Unexpected),
                            // A quote or backslash written as \" or \\.
                            Some(b'\\') => at += 2,
                            Some(b'"') => break,
                            Some(_) => at += 1,
                        }
                    }
                    self.at = at + 1;
                    return Ok(Some(Token::Text(start..at)));
                }
                _ => {
                    // A word without quotes, which ends at a space, a quote or a brace.
                    let start = self.at;
                    let word = text[start..]
                        .iter()
                        .position(|&byte| byte.is_ascii_whitespace() || matches!(byte, b'"' | b'{' | b'}'));
                    self.at = word.map_or(text.len(), |end| start + end);
                    return Ok(Some(Token::Text(start..self.at)));
                }
            }
        }
    }

    /// The entries up to the brace that closes the block, or for the text itself up to its end.
    fn block(&mut self, depth: usize) -> Result<Block, Unexpected> {
        let mut entries = Vec::new();
        loop {
            let key = match self.token()? {
                Some(Token::Text(key)) => key,
                Some(Token::Close(end)) if depth > 0 => return Ok(Block { entries, end, depth }),
                None if depth == 0 => return Ok(Block { entries, end: self.text.len(), depth }),
                _ => return Err(Unexpected),
            };
            let value = match self.token()? {
                Some(Token::Text(value)) => Value::Text(value),
                Some(Token::Open) => Value::Block(self.block(depth + 1)?),
                _ => return Err(Unexpected),
            };
            entries.push((key, value));
        }
    }
}

fn parse(text: &[u8]) -> Result<Block, Unexpected> {
    Parser { text, at: 0 }.block(0)
}

impl Wanted {
    /// What to write in place of `now`, a value as it is in the file or None where there is none. None where nothing
    /// has to change.
    fn instead_of(self, now: Option<&[u8]>) -> Result<Option<String>, Unexpected> {
        match self {
            Wanted::Text(wanted) => Ok((now != Some(wanted.as_bytes())).then(|| wanted.to_owned())),
            Wanted::True(member) => {
                // Steam takes its defaults for what the object doesn't have, so one with this alone will do.
                let mut object = match now {
                    Some(now) => serde_json::from_slice(&unescape(now)?).map_err(|_| Unexpected)?,
                    None => serde_json::Map::new(),
                };
                // Steam reads any number but 0 as true here.
                let is_true = |value: &serde_json::Value| {
                    value.as_bool().unwrap_or_else(|| value.as_f64().is_some_and(|number| number != 0.0))
                };
                if object.get(member).is_some_and(is_true) {
                    return Ok(None);
                }
                object.insert(member.to_owned(), true.into());
                Ok(Some(escape(&serde_json::Value::Object(object).to_string())))
            }
        }
    }
}

/// What a value stands for, with \" for a quote and \\ for a backslash.
fn unescape(value: &[u8]) -> Result<Vec<u8>, Unexpected> {
    let mut plain = Vec::with_capacity(value.len());
    let mut bytes = value.iter();
    while let Some(&byte) = bytes.next() {
        plain.push(match byte {
            b'\\' => match bytes.next() {
                Some(b'n') => b'\n',
                Some(b't') => b'\t',
                Some(&byte @ (b'"' | b'\\')) => byte,
                _ => return Err(Unexpected),
            },
            _ => byte,
        });
    }
    Ok(plain)
}

/// JSON as Steam writes it in quotes. It has no line breaks or tabs of its own.
fn escape(json: &str) -> String {
    json.replace('\\', r"\\").replace('"', "\\\"")
}

/// What to change in the text so that a setting is as wanted: the part to replace, and what with. None where it is
/// already.
fn edit(
    text: &[u8],
    top: &Block,
    root: &str,
    path: &[&str],
    wanted: Wanted,
) -> Result<Option<(Range<usize>, String)>, Unexpected> {
    let Some(Value::Block(root)) = top.get(text, root) else { return Err(Unexpected) };
    let mut block = root;
    for (index, key) in path.iter().enumerate() {
        let last = index + 1 == path.len();
        match block.get(text, key) {
            Some(Value::Block(inner)) if !last => block = inner,
            Some(Value::Text(value)) if last => {
                let new = wanted.instead_of(Some(&text[value.clone()]))?;
                return Ok(new.map(|new| (value.clone(), new)));
            }
            Some(_) => return Err(Unexpected),
            None => return Ok(wanted.instead_of(None)?.map(|new| insertion(text, block, &path[index..], &new))),
        }
    }
    Err(Unexpected)
}

/// Where and what to add to `block` for `keys`: the last with the value, inside blocks for the others, indented
/// with tabs as Steam does it.
fn insertion(text: &[u8], block: &Block, keys: &[&str], wanted: &str) -> (Range<usize>, String) {
    let newline = if text.windows(2).any(|pair| pair == b"\r\n") { "\r\n" } else { "\n" };
    let tabs = |level: usize| "\t".repeat(block.depth + level);
    let mut added = String::new();
    for (level, key) in keys.iter().enumerate() {
        if level + 1 == keys.len() {
            added += &format!("{}\"{key}\"\t\t\"{wanted}\"{newline}", tabs(level));
        } else {
            added += &format!("{0}\"{key}\"{newline}{0}{{{newline}", tabs(level));
        }
    }
    for level in (0..keys.len() - 1).rev() {
        added += &format!("{}}}{newline}", tabs(level));
    }
    // On the lines before the closing brace, where only its tabs are before it on its line.
    let line = text[..block.end].iter().rposition(|&byte| byte == b'\n').map_or(0, |newline| newline + 1);
    if text[line..block.end].iter().all(|&byte| byte == b'\t' || byte == b' ') {
        (line..line, added)
    } else {
        (block.end..block.end, format!("{newline}{added}"))
    }
}

impl Store {
    /// Whether the text has every setting as wanted.
    fn is_set(&self, text: &[u8]) -> bool {
        let is_set = |top: &Block, path: &[&str], wanted| matches!(edit(text, top, self.root, path, wanted), Ok(None));
        parse(text).is_ok_and(|top| self.settings.iter().all(|&(path, wanted)| is_set(&top, path, wanted)))
    }

    /// The text with every setting as wanted, and the rest as it was.
    fn set(&self, text: &[u8]) -> Result<Vec<u8>, Unexpected> {
        let mut text = text.to_vec();
        for &(path, wanted) in self.settings {
            // Read again after each change, which moves what comes after it.
            let top = parse(&text)?;
            if let Some((range, with)) = edit(&text, &top, self.root, path, wanted)? {
                text.splice(range, with.bytes());
            }
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Steam writes it, cut short, with a value that holds quotes and braces.
    const STEAM_DEFAULTS: &str = "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\n\t{\n\t\t\"Permissions\"\t\t\"1\"\n\t}\n\
        \t\"streaming_v2\"\n\t{\n\t\t\"EnableStreaming\"\t\t\"1\"\n\t}\n\
        \t\"WebStorage\"\n\t{\n\t\t\"Tabs\"\t\t\"{\\\"open\\\":\\\"}\\\\\\\"}\"\n\t}\n\
        \t\"CloudKeyCRC\"\t\t\"-12345\"\n}\n";

    const SET: &str = "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\n\t{\n\t\t\"Permissions\"\t\t\"0\"\n\t}\n\
        \t\"streaming_v2\"\n\t{\n\t\t\"EnableStreaming\"\t\t\"0\"\n\t}\n\
        \t\"WebStorage\"\n\t{\n\t\t\"Tabs\"\t\t\"{\\\"open\\\":\\\"}\\\\\\\"}\"\n\t}\n\
        \t\"CloudKeyCRC\"\t\t\"-12345\"\n\t\"LibraryLowBandwidthMode\"\t\t\"1\"\n\
        \t\"LibraryLowPerfMode\"\t\t\"1\"\n\t\"LibraryDisableCommunityContent\"\t\t\"1\"\n\
        \t\"news\"\n\t{\n\t\t\"NotifyAvailableGames\"\t\t\"0\"\n\t}\n}\n";

    /// The other file, with a JSON object that holds a quote and a backslash.
    const SHARED_DEFAULTS: &str = r##""UserRoamingConfigStore"
{
	"Software"
	{
		"Valve"
		{
			"Steam"
			{
				"friendsui"
				{
					"FriendsUIJSON"		"{\"sName\":\"a \\\"b\\\\\",\"b24HourClock\":false,\"nZoom\":1.5}"
				}
			}
		}
	}
}
"##;

    const SHARED_SET: &str = r##""UserRoamingConfigStore"
{
	"Software"
	{
		"Valve"
		{
			"Steam"
			{
				"friendsui"
				{
					"FriendsUIJSON"		"{\"sName\":\"a \\\"b\\\\\",\"b24HourClock\":true,\"nZoom\":1.5}"
				}
				"SteamDefaultDialog"		"#app_games"
			}
		}
	}
}
"##;

    /// Reads this PC's Steam files and shows the lines a change would make, without writing anything.
    #[test]
    #[ignore]
    fn look_at_this_pcs_steam() {
        let places = windows();
        println!("steam: {:?}, set: {}", places.steam, is_set_in(&places));
        println!("smooth scrolling off: {}", scrolls_plainly(&places));
        println!("starts with Windows: {:?}", startup_entries(&places));
        for (file, store) in files(places.steam.as_deref().unwrap_or(Path::new(""))) {
            let text = std::fs::read(&file).unwrap();
            let changed = store.set(&text).unwrap();
            assert_eq!(store.set(&changed).unwrap(), changed);
            let lines = |text: &[u8]| String::from_utf8_lossy(text).lines().map(str::to_owned).collect::<Vec<_>>();
            let (before, after) = (lines(&text), lines(&changed));
            println!("{}: set {}, {} to {} bytes", file.display(), store.is_set(&text), text.len(), changed.len());
            for line in before.iter().filter(|line| !after.contains(line)) {
                println!("  - {line}");
            }
            for line in after.iter().filter(|line| !before.contains(line)) {
                println!("  + {line}");
            }
        }
    }

    #[test]
    fn settings_are_changed_where_they_are_and_added_where_missing() {
        for (store, before, after) in [(&LOCAL, STEAM_DEFAULTS, SET), (&SHARED, SHARED_DEFAULTS, SHARED_SET)] {
            let changed = store.set(before.as_bytes()).unwrap();
            assert_eq!(String::from_utf8(changed.clone()).unwrap(), after);
            assert!(!store.is_set(before.as_bytes()));
            assert!(store.is_set(&changed));
            // Set once is set: nothing changes the second time.
            assert_eq!(store.set(&changed).unwrap(), changed);
        }
    }

    #[test]
    fn the_clock_is_one_member_of_an_object() {
        let clock = Wanted::True("b24HourClock");
        let new = |now: &str| clock.instead_of(Some(now.as_bytes()));
        assert_eq!(clock.instead_of(None), Ok(Some(r#"{\"b24HourClock\":true}"#.to_owned())));
        assert_eq!(new("{}"), Ok(Some(r#"{\"b24HourClock\":true}"#.to_owned())));
        assert_eq!(
            new(r#"{\"b24HourClock\":0,\"a\":[1]}"#),
            Ok(Some(r#"{\"b24HourClock\":true,\"a\":[1]}"#.to_owned()))
        );
        // As Steam reads it, a 1 is as good as true.
        for set in [r#"{\"b24HourClock\":true}"#, r#"{\"b24HourClock\":1}"#] {
            assert_eq!(new(set), Ok(None));
        }
        for unknown in ["", "[]", "1", r#"{\"b24HourClock\":"#, r#"{\q}"#, r"{\"] {
            assert_eq!(new(unknown), Err(Unexpected), "{unknown}");
        }
    }

    #[test]
    fn missing_blocks_are_added_as_steam_indents_them() {
        let text =
            "\"UserLocalConfigStore\"\r\n{\r\n\t\"friends\"\r\n\t{\r\n\t\t\"SignIntoFriends\"\t\t\"1\"\r\n\t}\r\n}\r\n";
        let changed = String::from_utf8(LOCAL.set(text.as_bytes()).unwrap()).unwrap();
        let expected = "\"UserLocalConfigStore\"\r\n{\r\n\t\"friends\"\r\n\t{\r\n\t\t\"SignIntoFriends\"\t\t\"1\"\r\n\t}\r\n\
            \t\"Broadcast\"\r\n\t{\r\n\t\t\"Permissions\"\t\t\"0\"\r\n\t}\r\n\
            \t\"streaming_v2\"\r\n\t{\r\n\t\t\"EnableStreaming\"\t\t\"0\"\r\n\t}\r\n\
            \t\"LibraryLowBandwidthMode\"\t\t\"1\"\r\n\t\"LibraryLowPerfMode\"\t\t\"1\"\r\n\
            \t\"LibraryDisableCommunityContent\"\t\t\"1\"\r\n\
            \t\"news\"\r\n\t{\r\n\t\t\"NotifyAvailableGames\"\t\t\"0\"\r\n\t}\r\n}\r\n";
        assert_eq!(changed, expected);
        let text = "\"UserRoamingConfigStore\"\n{\n}\n";
        let changed = String::from_utf8(SHARED.set(text.as_bytes()).unwrap()).unwrap();
        let expected = "\"UserRoamingConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\
            \t\t\t\t\"SteamDefaultDialog\"\t\t\"#app_games\"\n\
            \t\t\t\t\"FriendsUI\"\n\t\t\t\t{\n\t\t\t\t\t\"FriendsUIJSON\"\t\t\"{\\\"b24HourClock\\\":true}\"\n\t\t\t\t}\n\
            \t\t\t}\n\t\t}\n\t}\n}\n";
        assert_eq!(changed, expected);
        // Keys are read in either case, and a block on one line gets its lines after the brace.
        let text = "// Steam\n\"userlocalconfigstore\" { \"broadcast\" { \"permissions\" \"1\" } }";
        let changed = String::from_utf8(LOCAL.set(text.as_bytes()).unwrap()).unwrap();
        assert!(changed.starts_with("// Steam\n\"userlocalconfigstore\" { \"broadcast\" { \"permissions\" \"0\" } \n"));
        assert!(LOCAL.is_set(changed.as_bytes()));
    }

    #[test]
    fn a_text_laid_out_otherwise_stays_as_it_is() {
        for text in [
            "",
            "\"Other\"\n{\n}\n",
            "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\t\t\"1\"\n}\n",
            "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\n\t{\n\t\t\"Permissions\"\n\t\t{\n\t\t}\n\t}\n}\n",
            "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\n\t{\n",
            "\"UserLocalConfigStore\"\n{\n\t\"Tabs\"\t\t\"{\\\"open\n}\n",
            "\"UserLocalConfigStore\"\n{\n}\n}\n",
        ] {
            assert_eq!(LOCAL.set(text.as_bytes()), Err(Unexpected), "{text:?}");
            assert!(!LOCAL.is_set(text.as_bytes()));
        }
    }

    const USER: Hive = Hive::CurrentUser;
    const STEAM_ENTRY: &str = r#""C:\Program Files (x86)\Steam\steam.exe" -silent"#;

    #[test]
    fn every_account_and_the_sign_in_entry_are_set() {
        let key = system::TestKey::new("steam");
        let root = &*key;
        let steam = std::env::temp_dir().join(format!("update-check-test-steam-{}", crate::state::new_id()));
        let places = Places {
            steam: Some(steam.clone()),
            settings: format!(r"{root}\Steam"),
            run: format!(r"{root}\Run"),
            approved: format!(r"{root}\Approved"),
        };
        assert!(!is_set_in(&places));
        assert_eq!(
            set_in(&places),
            Err("Sign in to Steam once first, so that there are settings to change.".to_owned())
        );

        let write = |account: &Path, store: &Store, text: &str| {
            let file = account.join(store.file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        let read = |account: &Path, store: &Store| std::fs::read_to_string(account.join(store.file)).unwrap();
        let accounts = [steam.join(r"userdata\345"), steam.join(r"userdata\12")];
        for account in &accounts {
            write(account, &LOCAL, STEAM_DEFAULTS);
            write(account, &SHARED, SHARED_DEFAULTS);
        }
        // Neither the folder of no account nor one not named by number is an account's.
        std::fs::create_dir_all(steam.join(r"userdata\0")).unwrap();
        write(&steam.join(r"userdata\ac"), &LOCAL, "not Steam's");
        system::create_reg_string(USER, &places.run, "Steam", STEAM_ENTRY).unwrap();
        system::create_reg_string(USER, &places.run, "Discord", r"C:\Discord\Update.exe --processStart Discord.exe")
            .unwrap();
        system::create_reg_binary(USER, &places.approved, "Steam", &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert!(!is_set_in(&places));

        assert_eq!(set_in(&places), Ok(None));
        assert!(is_set_in(&places));
        for account in &accounts {
            assert_eq!((read(account, &LOCAL), read(account, &SHARED)), (SET.to_owned(), SHARED_SET.to_owned()));
            assert!(!account.join(r"config\localconfig.vdf.tmp").exists());
        }
        assert_eq!(read(&steam.join(r"userdata\ac"), &LOCAL), "not Steam's");
        assert_eq!(system::reg_string(USER, &places.run, "Steam"), None);
        assert_eq!(system::reg_binary(USER, &places.approved, "Steam"), None);
        assert!(system::reg_string(USER, &places.run, "Discord").is_some());
        assert_eq!(system::reg_dword(USER, &places.settings, SMOOTH_SCROLLING), Some(0));

        // Smooth scrolling turned on again in Steam, or never turned off, is told from the rest.
        system::create_reg_dword(USER, &places.settings, SMOOTH_SCROLLING, 1).unwrap();
        assert!(!is_set_in(&places));
        assert_eq!(set_in(&places), Ok(None));
        assert!(is_set_in(&places));

        // An entry turned off in Task Manager doesn't start Steam either.
        system::create_reg_string(USER, &places.run, "Steam", STEAM_ENTRY).unwrap();
        system::create_reg_binary(USER, &places.approved, "Steam", &[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert!(is_set_in(&places));
        // An account that signed in since, with Steam's defaults, is not set yet.
        let new = steam.join(r"userdata\99");
        write(&new, &LOCAL, STEAM_DEFAULTS);
        assert!(!is_set_in(&places));
        // A file Steam hasn't made yet is left to Steam, and isn't taken for set.
        let missing = set_in(&places).unwrap().unwrap();
        assert!(missing.contains("sharedconfig.vdf: Steam hasn't made it yet."), "{missing}");
        assert!(!new.join(SHARED.file).exists() && !is_set_in(&places));
        write(&new, &SHARED, SHARED_SET);
        assert!(is_set_in(&places));
        write(&new, &LOCAL, STEAM_DEFAULTS);

        // One account's file that can't be changed doesn't keep the others from it, and is told apart from nothing
        // having been changed.
        write(&accounts[0], &LOCAL, "not Steam's");
        let failed = set_in(&places).unwrap().unwrap();
        assert!(failed.contains(r"userdata\345") && failed.ends_with("The rest is changed."), "{failed}");
        assert_eq!(read(&new, &LOCAL), SET);
        assert!(set_in(&places).unwrap_err().contains(r"userdata\345"));

        std::fs::remove_dir_all(&steam).unwrap();
        system::delete_reg_tree(USER, root).unwrap();
        assert!(!is_set_in(&Places { steam: None, ..places }));
    }
}
