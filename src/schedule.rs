//! Programs that Windows' Task Scheduler starts by itself, for other makers' programs: what each is, when it runs,
//! and turning it off and on. Windows' own tasks are never listed here. Reading them needs no administrator;
//! turning one off does.
//!
//! What protects the PC, brings security updates or belongs to a driver is listed but has no switch.

use std::path::{Path, PathBuf};

use chrono::{Local, NaiveDate, NaiveDateTime};
use windows::Win32::System::TaskScheduler::ITaskFolder;

use crate::changes::{self, Step};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{apps, autostart, programs, sandbox, services, system};

/// What there is to say about a program's task.
struct Known {
    /// Its file's name in lower case.
    files: &'static [&'static str],
    name: &'static str,
    about: &'static str,
    verdict: Verdict,
    cost: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// Its program is gone.
    Gone,
    Choice,
    /// Something stops working.
    Keep,
    /// It brings security updates or drivers, or protects the PC.
    Fixed,
}

const BROWSER: &str = "Brings the browser's security updates.";
const DRIVER: &str = "Belongs to a driver and its updates.";
const PROTECTS: &str = "Virus protection.";

const KNOWN: [Known; 10] = [
    Known {
        files: &["nearby_share_launcher.exe", "nearby_share.exe"],
        name: "Google Quick Share",
        about: "Opens Quick Share again if it crashed.",
        verdict: Verdict::Choice,
        cost: "If Quick Share crashes, you open it again yourself.",
    },
    Known {
        files: &["upc.exe", "ubisoftconnect.exe"],
        name: "Ubisoft Connect",
        about: "Updates Ubisoft Connect in the background.",
        verdict: Verdict::Choice,
        cost: "It updates when you open it, so you may have to wait a moment then.",
    },
    Known {
        files: &["razerappengine.exe"],
        name: "Razer Synapse",
        about: "Opens Synapse, which sets up buttons, lights and sound of Razer devices.",
        verdict: Verdict::Keep,
        cost: "Buttons, lights and sound go back to what the device itself remembers, until you open Synapse.",
    },
    Known {
        files: &["onedrivestandaloneupdater.exe", "onedrivelauncher.exe"],
        name: "OneDrive",
        about: "Keeps OneDrive itself up to date.",
        verdict: Verdict::Keep,
        cost: "OneDrive gets old, and one day stops syncing.",
    },
    Known {
        files: &["ccleaner.exe", "ccleaner64.exe", "ccupdate.exe"],
        name: "CCleaner",
        about: "Updates CCleaner, or starts it without asking Windows for permission.",
        verdict: Verdict::Choice,
        cost: "CCleaner updates only when you do it yourself.",
    },
    Known {
        files: &["adobearm.exe"],
        name: "Adobe Acrobat updater",
        about: "Brings Acrobat's security updates.",
        verdict: Verdict::Fixed,
        cost: "",
    },
    Known {
        files: &["googleupdate.exe", "googleupdater.exe", "microsoftedgeupdate.exe", "braveupdate.exe"],
        name: "",
        about: BROWSER,
        verdict: Verdict::Fixed,
        cost: "",
    },
    Known {
        files: &["firefox.exe", "default-browser-agent.exe", "opera.exe", "opera_autoupdate.exe", "vivaldi.exe"],
        name: "",
        about: BROWSER,
        verdict: Verdict::Fixed,
        cost: "",
    },
    Known {
        files: &["nvcontainer.exe", "nvidia app.exe", "nvprofileupdater64.exe", "nvnodelauncher.exe"],
        name: "NVIDIA App",
        about: DRIVER,
        verdict: Verdict::Fixed,
        cost: "",
    },
    Known {
        files: &["amdrsserv.exe", "radeonsoftware.exe", "cncmd.exe", "dsatray.exe", "dsaupdate.exe"],
        name: "",
        about: DRIVER,
        verdict: Verdict::Fixed,
        cost: "",
    },
];

/// Programs that only run what they are given, so what is said is about that.
const HOSTS: [&str; 9] = [
    "powershell.exe",
    "pwsh.exe",
    "cmd.exe",
    "wscript.exe",
    "cscript.exe",
    "rundll32.exe",
    "mshta.exe",
    "conhost.exe",
    "explorer.exe",
];

#[derive(Clone, Debug, PartialEq, Eq)]
enum When {
    SignIn,
    Start,
    /// Again and again, with the minutes between.
    Every(u32),
    Days(i16),
    Weekly,
    Monthly,
    /// Idle time, an entry in a log, a lock, something the program itself sets off, or a single time.
    Other,
}

impl When {
    fn words(&self) -> String {
        let every = |count: u32, one: &str| match count {
            1 => format!("every {one}"),
            _ => format!("every {count} {one}s"),
        };
        match self {
            When::SignIn => "when you sign in".to_owned(),
            When::Start => "when Windows starts".to_owned(),
            When::Every(minutes) if minutes % (24 * 60) == 0 => every(minutes / (24 * 60), "day"),
            When::Every(minutes) if minutes % 60 == 0 => every(minutes / 60, "hour"),
            When::Every(minutes) => every(*minutes, "minute"),
            When::Days(days) => every(u32::try_from(*days).unwrap_or(1).max(1), "day"),
            When::Weekly => "every week".to_owned(),
            When::Monthly => "every month".to_owned(),
            When::Other => "at certain times or events".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Task {
    /// Its full path in Task Scheduler.
    path: String,
    enabled: bool,
    when: Vec<When>,
    program: String,
    arguments: String,
    /// Further programs it starts, which few tasks do.
    more: Vec<String>,
    /// Whether it also does something other than starting programs.
    does_more: bool,
    last: Option<NaiveDateTime>,
}

/// The file of a program as a task names it.
fn file_of(program: &str) -> PathBuf {
    PathBuf::from(system::expand(program.trim().trim_matches('"')).replace('/', r"\"))
}

/// Whether the program is gone. A folder named by a variable is another one for each account, and the task may run
/// for one this app can't look into.
fn is_gone(program: &str) -> bool {
    const PER_ACCOUNT: [&str; 7] =
        ["%localappdata%", "%appdata%", "%userprofile%", "%homepath%", "%username%", "%temp%", "%tmp%"];
    let lower = program.to_lowercase();
    !PER_ACCOUNT.iter().any(|variable| lower.contains(variable)) && programs::is_gone(&file_of(program))
}

impl Task {
    fn file(&self) -> PathBuf {
        file_of(&self.program)
    }

    fn file_name(&self) -> String {
        self.file().file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default()
    }

    /// Whether it is one to list: another maker's, which has run by itself before. One that something else sets off
    /// each time has no times of its own and costs nothing.
    fn listed(&self) -> bool {
        listable(&self.path) && !self.when.is_empty() && !self.program.trim().is_empty() && self.last.is_some()
    }

    /// Its name without what makers put behind it to tell accounts and versions apart.
    fn name(&self) -> String {
        let name = self.path.rsplit('\\').next().unwrap_or(&self.path);
        let end = ["{", "S-1-5-"].iter().filter_map(|mark| name.find(mark)).min().unwrap_or(name.len());
        let short = name[..end].trim_end_matches([' ', '_', '-']);
        if short.is_empty() { name.to_owned() } else { short.to_owned() }
    }
}

/// Windows' own tasks and this app's reminder aren't listed, nor what Windows' tips make anew all the time.
fn listable(path: &str) -> bool {
    let path = path.to_lowercase();
    path.starts_with('\\')
        && ![r"\microsoft\", r"\softlanding\", r"\updatecheck"].iter().any(|start| path.starts_with(start))
}

/// Browsers' updaters with a name many other programs share: what else is in the path, and a file of theirs that is
/// known.
const SHARED_NAMES: [(&str, &str, &str); 4] = [
    ("updater.exe", r"\google\googleupdater\", "googleupdater.exe"),
    ("update_notifier.exe", r"\vivaldi\", "vivaldi.exe"),
    ("launcher.exe", r"\opera\", "opera.exe"),
    ("launcher.exe", r"\opera gx\", "opera.exe"),
];

fn known(file: &Path) -> Option<&'static Known> {
    let path = file.to_string_lossy().to_lowercase();
    let name = path.rsplit('\\').next().unwrap_or_default();
    let shared = SHARED_NAMES.iter().find(|(shared, folder, _)| *shared == name && path.contains(folder));
    let name = shared.map_or(name, |(_, _, known)| known);
    KNOWN.iter().find(|known| known.files.contains(&name))
}

/// Whether the program protects the PC, brings security updates or belongs to a driver, and what to say of it.
fn fixed(file: &Path, about: &programs::About) -> Option<&'static str> {
    if programs::is_protector(&about.maker) || autostart::is_protection(file) {
        return Some(PROTECTS);
    }
    match known(file) {
        Some(known) => (known.verdict == Verdict::Fixed).then_some(known.about),
        None => programs::is_driver_maker(&about.maker).then_some(DRIVER),
    }
}

struct Judged {
    name: String,
    about: String,
    verdict: Verdict,
    cost: String,
}

fn judge(task: &Task, about: &programs::About) -> Judged {
    let file = task.file();
    let more = || task.more.iter().map(|program| file_of(program));
    if let Some(why) = fixed(&file, about).or_else(|| more().find_map(|file| fixed(&file, &programs::about(&file)))) {
        let name = known(&file).map(|known| known.name).filter(|name| !name.is_empty());
        return Judged {
            name: name.map_or_else(|| task.name(), str::to_owned),
            about: if task.enabled { format!("{why} It has no switch here.") } else { why.to_owned() },
            verdict: Verdict::Fixed,
            cost: String::new(),
        };
    }
    if !task.does_more && is_gone(&task.program) && task.more.iter().all(|program| is_gone(program)) {
        return Judged {
            name: task.name(),
            about: format!("Its program is gone, so this starts nothing anymore. It was {}.", file.display()),
            verdict: Verdict::Gone,
            cost: String::new(),
        };
    }
    if let Some(known) = known(&file) {
        return Judged {
            name: if known.name.is_empty() { task.name() } else { known.name.to_owned() },
            about: known.about.to_owned(),
            verdict: known.verdict,
            cost: known.cost.to_owned(),
        };
    }
    let said = if HOSTS.contains(&task.file_name().as_str()) {
        let command = format!("{} {}", task.file_name(), task.arguments.trim());
        let short: String = command.chars().take(140).collect();
        let more = if short.len() < command.len() { "\u{2026}" } else { "" };
        format!("Runs a command: {short}{more}")
    } else {
        match (about.name.as_str(), about.maker.trim_end_matches('.')) {
            ("", "") => format!("Update Check doesn't know this program. It is {}.", file.display()),
            ("", maker) => format!("Starts a program by {maker}."),
            (what, "") => format!("Starts {what}."),
            (what, maker) => format!("Starts {what}, by {maker}."),
        }
    };
    Judged {
        name: task.name(),
        about: said,
        verdict: Verdict::Choice,
        cost: "What it does in the background stops, which may be the program's updates. If you aren't sure, leave it \
               on."
        .to_owned(),
    }
}

fn item(task: &Task, now: NaiveDateTime) -> Item {
    let Judged { name, about, verdict, cost } = judge(task, &programs::about(&task.file()));
    let mut when: Vec<String> = task.when.iter().map(When::words).collect();
    when.dedup();
    let when: Vec<&str> = when.iter().map(String::as_str).collect();
    let when = apps::and_list(&when);
    let last = task.last.map(|last| match (now.date() - last.date()).num_days() {
        0 => format!(" Last ran today at {}.", last.format("%H:%M")),
        1 => format!(" Last ran yesterday at {}.", last.format("%H:%M")),
        days => format!(" Last ran {days} days ago."),
    });
    Item {
        id: task.path.clone(),
        name,
        about,
        fact: format!("Runs {when}.{}", last.unwrap_or_default()),
        // One that was turned off, by whatever program, can be turned on again.
        control: if verdict == Verdict::Fixed && task.enabled { Control::Fixed } else { Control::Switch(task.enabled) },
        group: match verdict {
            Verdict::Gone => Group::Off,
            Verdict::Choice => Group::Choice,
            Verdict::Keep | Verdict::Fixed => Group::Keep,
        },
        preview: Preview {
            happens: "Windows no longer starts it by itself. The program stays installed and opens when you start it."
                .to_owned(),
            gain: match verdict {
                Verdict::Gone => "Windows no longer tries to start something that isn't there.".to_owned(),
                _ => format!("One program less that starts {when} without being asked."),
            },
            cost,
            back:
                "The same switch here, or Undo under Settings > Changes. An update of the program may turn it on again \
                   too."
                    .to_owned(),
            on: format!("Windows starts it by itself again, {when}."),
            lasting: false,
            admin: true,
        },
    }
}

/// The tasks of other makers' programs.
pub fn items() -> Result<Vec<Item>, String> {
    let mut tasks = with_scheduler(|root| {
        let mut found = Vec::new();
        collect(root, 0, &mut found);
        Ok(found)
    })?;
    tasks.retain(Task::listed);
    for task in &mut tasks {
        if let Some(state) = sandbox::pretended(&format!("task {}", task.path)) {
            task.enabled = state == "on";
        }
    }
    let now = Local::now().naive_local();
    let mut items: Vec<Item> = tasks.iter().map(|task| item(task, now)).collect();
    items.sort_by_key(|item| item.name.to_lowercase());
    Ok(items)
}

/// Lets Windows start them by itself, or stops that. Returns what to say about it.
pub fn run(items: &[Item], on: bool) -> Result<String, String> {
    let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
    let names = apps::and_list(&names);
    let word = if on { "on" } else { "off" };
    let steps: Vec<Step> = items
        .iter()
        .filter(|item| matches!(item.control, Control::Switch(_)))
        .filter(|item| services::task_enabled(&item.id) == Some(!on))
        .map(|item| Step::Task { path: item.id.clone(), before: !on, after: on })
        .collect();
    if steps.is_empty() {
        return Ok(format!("Nothing to do: {names} {word} already."));
    }
    let detail = if on { "Windows starts this by itself again." } else { "Windows no longer starts this by itself." };
    changes::journal().apply(&format!("Turned {word} the scheduled task of {names}"), detail, steps)?;
    Ok(format!("Turned {word} the schedule of {names}. Undo is under Settings > Changes."))
}

/// Whether it is the id of a scheduled task, which is its full path, and not one of `autostart`.
pub fn is_task(id: &str) -> bool {
    id.starts_with('\\')
}

/// Whether the app ever turns the task, by its full path, on or off. The list of changes is a file any program of
/// this account can write, so this looks at the task itself. Turning one on is always fine: it may be what undoes a
/// change made before its program was known to protect the PC.
pub fn changes_task(path: &str, on: bool) -> bool {
    if !listable(path) {
        return false;
    }
    let task = with_scheduler(|root| {
        // SAFETY: COM runs on this thread for as long as `with_scheduler` lends the folder.
        unsafe { root.GetTask(&path.into()).map(|task| read(&task)) }
    });
    let task = task.ok().flatten();
    task.is_some_and(|task| {
        on || (task.listed() && judge(&task, &programs::about(&task.file())).verdict != Verdict::Fixed)
    })
}

// Task Scheduler.

/// Lends Task Scheduler's root folder to `work`.
pub fn with_scheduler<T>(work: impl FnOnce(&ITaskFolder) -> windows::core::Result<T>) -> Result<T, String> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::System::TaskScheduler::{ITaskService, TaskScheduler};
    use windows::Win32::System::Variant::VARIANT;
    use windows::core::BSTR;

    // SAFETY: COM is started on this thread and stopped only if it started here, after the last interface and the
    // last error, which may hold an object of COM's, were dropped. A thread that already has COM keeps it.
    unsafe {
        let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| {
            let scheduler: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            let local = VARIANT::default();
            scheduler.Connect(&local, &local, &local, &local)?;
            work(&scheduler.GetFolder(&BSTR::from(r"\"))?)
        })()
        .map_err(|error: windows::core::Error| format!("Couldn't ask Task Scheduler: {}", error.message()));
        if started {
            CoUninitialize();
        }
        result
    }
}

/// Adds the tasks of the folder and those in it, but for the folders that are never listed.
fn collect(folder: &ITaskFolder, depth: u32, found: &mut Vec<Task>) {
    use windows::Win32::System::TaskScheduler::TASK_ENUM_HIDDEN;
    // SAFETY: COM runs on this thread for as long as the folder is lent. Every index is within the count.
    unsafe {
        if let Ok(tasks) = folder.GetTasks(TASK_ENUM_HIDDEN.0) {
            for index in 1..=tasks.Count().unwrap_or(0) {
                found.extend(tasks.get_Item(&index.into()).ok().and_then(|task| read(&task)));
            }
        }
        let Ok(folders) = folder.GetFolders(0) else { return };
        for index in 1..=folders.Count().unwrap_or(0) {
            let Ok(folder) = folders.get_Item(&index.into()) else { continue };
            if depth < 8 && folder.Path().is_ok_and(|path| listable(&format!(r"{path}\"))) {
                collect(&folder, depth + 1, found);
            }
        }
    }
}

/// What the task is, with the programs it starts.
fn read(task: &windows::Win32::System::TaskScheduler::IRegisteredTask) -> Option<Task> {
    use windows::Win32::System::TaskScheduler::IExecAction;
    use windows::core::{BSTR, Interface};
    // SAFETY: COM runs on this thread for as long as the task is lent, and all out-parameters are locals.
    unsafe {
        let definition = task.Definition().ok()?;
        let actions = definition.Actions().ok()?;
        let mut count = 0;
        actions.Count(&mut count).ok()?;
        let starts = |index| -> Option<(String, String)> {
            let action = actions.get_Item(index).ok()?.cast::<IExecAction>().ok()?;
            let (mut program, mut arguments) = (BSTR::new(), BSTR::new());
            action.Path(&mut program).ok()?;
            // A task without arguments says so with an error.
            let _ = action.Arguments(&mut arguments);
            Some((program.to_string(), arguments.to_string()))
        };
        let mut starts: Vec<(String, String)> = (1..=count).filter_map(starts).collect();
        let does_more = starts.len() < usize::try_from(count).unwrap_or(0);
        let (program, arguments) = if starts.is_empty() { Default::default() } else { starts.remove(0) };
        Some(Task {
            path: task.Path().ok()?.to_string(),
            enabled: task.Enabled().ok()?.as_bool(),
            when: definition.Triggers().map(|triggers| times(&triggers)).unwrap_or_default(),
            program,
            arguments,
            more: starts.into_iter().map(|(program, _)| program).collect(),
            does_more,
            last: task.LastRunTime().ok().and_then(date_time),
        })
    }
}

fn times(triggers: &windows::Win32::System::TaskScheduler::ITriggerCollection) -> Vec<When> {
    use windows::Win32::Foundation::VARIANT_BOOL;
    use windows::Win32::System::TaskScheduler::{
        IDailyTrigger, ITrigger, TASK_TRIGGER_BOOT, TASK_TRIGGER_DAILY, TASK_TRIGGER_LOGON, TASK_TRIGGER_MONTHLY,
        TASK_TRIGGER_MONTHLYDOW, TASK_TRIGGER_WEEKLY,
    };
    use windows::core::{BSTR, Interface};
    let time = |trigger: &ITrigger| -> windows::core::Result<Option<When>> {
        // SAFETY: COM runs on this thread for as long as the trigger is lent, and all out-parameters are locals.
        unsafe {
            let mut enabled = VARIANT_BOOL::default();
            trigger.Enabled(&mut enabled)?;
            if !enabled.as_bool() {
                return Ok(None);
            }
            let mut every = BSTR::new();
            if trigger.Repetition().and_then(|again| again.Interval(&mut every)).is_ok()
                && let Some(minutes) = minutes(&every.to_string())
            {
                return Ok(Some(When::Every(minutes)));
            }
            let mut kind = Default::default();
            trigger.Type(&mut kind)?;
            Ok(Some(match kind {
                TASK_TRIGGER_LOGON => When::SignIn,
                TASK_TRIGGER_BOOT => When::Start,
                TASK_TRIGGER_DAILY => {
                    let mut days = 1;
                    trigger.cast::<IDailyTrigger>()?.DaysInterval(&mut days)?;
                    When::Days(days)
                }
                TASK_TRIGGER_WEEKLY => When::Weekly,
                TASK_TRIGGER_MONTHLY | TASK_TRIGGER_MONTHLYDOW => When::Monthly,
                _ => When::Other,
            }))
        }
    };
    let mut count = 0;
    // SAFETY: As above.
    if unsafe { triggers.Count(&mut count) }.is_err() {
        return Vec::new();
    }
    // SAFETY: As above, and every index is within the count.
    (1..=count).filter_map(|index| time(&unsafe { triggers.get_Item(index) }.ok()?).ok()?).collect()
}

/// The minutes in a duration such as "PT15M", "PT1H" or "P1D". None for none, or less than one.
fn minutes(duration: &str) -> Option<u32> {
    let (mut total, mut number, mut time) = (0u32, 0u32, false);
    for char in duration.strip_prefix('P')?.chars() {
        match char {
            'T' => time = true,
            '0'..='9' => number = number.checked_mul(10)?.checked_add(char.to_digit(10)?)?,
            _ => {
                let unit = match (char, time) {
                    ('D', false) => 24 * 60,
                    ('H', true) => 60,
                    ('M', true) => 1,
                    ('S', true) => 0,
                    _ => return None,
                };
                total = total.checked_add(number.checked_mul(unit)?)?;
                number = 0;
            }
        }
    }
    (total > 0).then_some(total)
}

/// COM's days since 30 December 1899. Task Scheduler gives a day in 1999 for "never".
fn date_time(days: f64) -> Option<NaiveDateTime> {
    if !(36_526.0..100_000.0).contains(&days) {
        return None;
    }
    let start = NaiveDate::from_ymd_opt(1899, 12, 30)?.and_hms_opt(0, 0, 0)?;
    start.checked_add_signed(chrono::TimeDelta::seconds((days * 86_400.0).round() as i64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 22).unwrap().and_hms_opt(6, 0, 0).unwrap()
    }

    fn task(path: &str, program: &str) -> Task {
        Task {
            path: path.to_owned(),
            enabled: true,
            when: vec![When::Every(15)],
            program: program.to_owned(),
            arguments: String::new(),
            more: Vec::new(),
            does_more: false,
            last: Some(now() - chrono::TimeDelta::minutes(5)),
        }
    }

    #[test]
    fn only_other_makers_tasks_that_ran_by_themselves_are_listed() {
        let program = r"C:\Program Files\Maker\update.exe";
        assert!(task(r"\Maker\Updater", program).listed());
        for path in [
            r"\Microsoft\Windows\Defrag\ScheduledDefrag",
            r"\microsoft\Office\Update",
            r"\SoftLanding\S-1-5-21-1\Tips",
            r"\UpdateCheck (A)",
            "Updater",
        ] {
            assert!(!task(path, program).listed(), "{path}");
        }
        assert!(!Task { when: Vec::new(), ..task(r"\Maker\On demand", program) }.listed());
        assert!(!Task { last: None, ..task(r"\Maker\Never ran", program) }.listed());
        assert!(!task(r"\Maker\No program", "").listed());
    }

    #[test]
    fn what_protects_the_pc_has_no_switch() {
        let judged = |program: &str, maker: &str| {
            let about = programs::About { name: String::new(), maker: maker.to_owned() };
            // On a drive that isn't there, which doesn't count as gone.
            judge(&task(r"\Maker\Task", &format!(r"B:\Maker\{program}")), &about).verdict
        };
        assert_eq!(judged("anything.exe", "Avast Software"), Verdict::Fixed);
        assert_eq!(judged("anything.exe", "AVG Technologies"), Verdict::Fixed);
        assert_eq!(judged("mbam.exe", ""), Verdict::Fixed);
        assert_eq!(judged("MicrosoftEdgeUpdate.exe", "Microsoft Corporation"), Verdict::Fixed);
        assert_eq!(judged("nvcontainer.exe", "NVIDIA Corporation"), Verdict::Fixed);
        assert_eq!(judged("upc.exe", "Ubisoft"), Verdict::Choice);
        assert_eq!(judged("other.exe", "Reset Software"), Verdict::Choice);
        assert_eq!(judged("other.exe", "Realtek Semiconductor"), Verdict::Fixed);
        assert_eq!(judged(r"Vivaldi\Application\update_notifier.exe", "Vivaldi"), Verdict::Fixed);
        assert_eq!(judged(r"Opera GX\launcher.exe", "Opera Software"), Verdict::Fixed);
        assert_eq!(judged("launcher.exe", "Maker"), Verdict::Choice, "many programs have a launcher");
        for known in &KNOWN {
            assert!(known.files.iter().all(|file| *file == file.to_lowercase()), "{:?}", known.files);
            assert_eq!(known.cost.is_empty(), known.verdict == Verdict::Fixed, "{:?}", known.files);
        }
    }

    #[test]
    fn one_that_is_off_can_be_turned_on_again() {
        let update = task(r"\Maker\Update", r"B:\Maker\MicrosoftEdgeUpdate.exe");
        let on = item(&update, now());
        assert_eq!((on.control, on.group), (Control::Fixed, Group::Keep));
        assert!(on.about.ends_with("It has no switch here."), "{}", on.about);
        let off = item(&Task { enabled: false, ..update }, now());
        assert_eq!((off.control, off.group), (Control::Switch(false), Group::Keep));
        assert!(!off.about.contains("switch"), "{}", off.about);
    }

    #[test]
    fn everything_a_task_starts_counts() {
        let gone = r"C:\No Such Folder\old.exe";
        let judged = |program: &str, more: &[&str], does_more: bool| {
            let more = more.iter().map(|program| (*program).to_owned()).collect();
            let task = Task { more, does_more, ..task(r"\Maker\Task", program) };
            judge(&task, &programs::About::default()).verdict
        };
        assert_eq!(judged(gone, &[], false), Verdict::Gone);
        assert_eq!(judged(gone, &[gone], false), Verdict::Gone);
        assert_eq!(judged(gone, &[r"C:\Windows\System32\cmd.exe"], false), Verdict::Choice);
        assert_eq!(judged(gone, &[], true), Verdict::Choice, "it does something else too");
        assert_eq!(judged("cmd.exe", &[r"B:\Maker\mbam.exe"], false), Verdict::Fixed);
        // Another account's folder, seen from this one.
        assert_eq!(judged(r"%LocalAppData%\No Such Folder\old.exe", &[], false), Verdict::Choice);
    }

    #[test]
    fn an_item_says_when_it_runs() {
        let share = item(&task(r"\Google\Quick Share Relaunch", "B:/Google/nearby_share_launcher.exe"), now());
        assert_eq!((share.name.as_str(), share.group), ("Google Quick Share", Group::Choice));
        assert_eq!(share.fact, "Runs every 15 minutes. Last ran today at 05:55.");
        assert_eq!(share.control, Control::Switch(true));
        let gone = item(&task(r"\Old\Updater", r"C:\No Such Folder\old.exe"), now());
        assert!(gone.recommended() && gone.about.contains("gone"), "{gone:?}");
        let words = |when: When| when.words();
        assert_eq!(words(When::Every(60)), "every hour");
        assert_eq!(words(When::Every(2880)), "every 2 days");
        assert_eq!(words(When::Days(1)), "every day");
    }

    #[test]
    fn names_lose_what_tells_accounts_apart() {
        let name = |path: &str| task(path, "x").name();
        assert_eq!(name(r"\DriverCheckDaily_{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}"), "DriverCheckDaily");
        assert_eq!(name(r"\OneDrive Reporting Task-S-1-5-21-1-2-3-1001"), "OneDrive Reporting Task");
        assert_eq!(name(r"\Maker\{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}"), "{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}");
    }

    #[test]
    fn durations_and_dates_are_read() {
        assert_eq!(minutes("PT15M"), Some(15));
        assert_eq!(minutes("P1DT2H"), Some(26 * 60));
        assert_eq!((minutes(""), minutes("PT30S"), minutes("P1M")), (None, None, None));
        assert_eq!(date_time(46_378.25), Some(now()));
        assert_eq!(date_time(36_494.0), None, "Task Scheduler's never");
    }

    #[test]
    fn windows_own_tasks_are_never_changed_from_here() {
        for on in [false, true] {
            assert!(!changes_task(r"\Microsoft\Windows\Defrag\ScheduledDefrag", on));
            assert!(!changes_task(r"\Maker\No such task", on));
        }
    }

    #[test]
    #[ignore = "prints the tasks of this PC"]
    fn print_schedule() {
        let started = std::time::Instant::now();
        let items = items().unwrap();
        println!("{} in {:?}", items.len(), started.elapsed());
        for item in items {
            println!("{:?} {:?} {}\n  {}\n  {}", item.group, item.control, item.name, item.about, item.fact);
        }
    }
}
