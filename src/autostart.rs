//! Starting with Windows: a sign-in entry, and a task that reminds every day in case the PC stays on. Both are the
//! user's own, so neither needs administrator rights.

use chrono::{NaiveDateTime, TimeDelta, Timelike};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::TaskScheduler::{
    ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::BSTR;

use crate::applog;
use crate::startup_apps;
use crate::system::{self, APP_NAME, Hive};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager and Settings note which of those entries the user turned off there.
const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// What Task Scheduler is told beyond its usual. By itself it doesn't start a task on battery, ends one when the PC
/// is unplugged or after three days, with the window it opened, never makes up for a time the PC slept through, and
/// lets programs run at low priority. While the window of one day is still open, the next day's check runs too and
/// brings it to the front.
const SETTINGS: [&str; 6] = [
    "<MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>",
    "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
    "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
    "<StartWhenAvailable>true</StartWhenAvailable>",
    "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
    "<Priority>5</Priority>",
];

/// Whether the app starts with Windows, which is what the switch in the window shows.
pub fn enabled() -> bool {
    entry().is_some()
}

/// Whether the entry is turned off in Task Manager or Settings. The task reminds all the same.
pub fn held_back() -> bool {
    let note = system::reg_binary(Hive::CurrentUser, APPROVED_KEY, APP_NAME);
    enabled() && !startup_apps::approved(note.as_deref())
}

/// Make starting with Windows match `enabled`, point it at this .exe if it has moved, and bring a task from an
/// earlier version up to date.
pub fn sync(enabled: bool, hour: u32) -> Result<(), String> {
    if !enabled {
        return disable();
    }
    let current = entry().as_deref() == Some(command().as_str())
        && task().is_ok_and(|task| task.is_some_and(|task| is_current(&task, &exe(), hour)));
    if current { Ok(()) } else { enable(hour) }
}

/// Start with Windows, and remind every day at `hour`.
pub fn enable(hour: u32) -> Result<(), String> {
    let task = task_xml(&exe(), hour, chrono::Local::now().naive_local());
    system::with_scheduler(|scheduler| register(scheduler, &task, TASK_CREATE_OR_UPDATE.0))?;
    let was_enabled = enabled();
    system::set_reg_string(Hive::CurrentUser, RUN_KEY, APP_NAME, &command()).map_err(|error| {
        // The switch goes by the entry. Without one, the task would go on reminding with the switch off.
        if !was_enabled {
            let _ = remove_task();
        }
        error.to_string()
    })
}

/// The task goes first: if it can't be removed, the entry and with it the switch stay on.
pub fn disable() -> Result<(), String> {
    remove_task()?;
    if !enabled() {
        return Ok(());
    }
    system::delete_reg_value(Hive::CurrentUser, RUN_KEY, APP_NAME).map_err(|error| error.to_string())?;
    // Otherwise the entry would come back turned off when the switch is turned on again.
    if let Err(error) = system::delete_reg_value(Hive::CurrentUser, APPROVED_KEY, APP_NAME) {
        applog::warning("autostart", format!("Task Manager's note stays: {error}"));
    }
    Ok(())
}

fn exe() -> String {
    system::exe_path().to_string_lossy().into_owned()
}

/// The command the sign-in entry is to run. The task runs the same one.
fn command() -> String {
    system::command_line(&[&exe(), "--check"])
}

/// The command the sign-in entry runs, if there is one.
fn entry() -> Option<String> {
    system::reg_string(Hive::CurrentUser, RUN_KEY, APP_NAME)
}

/// The user's own task: Task Scheduler's names are machine-wide, and every user gets one.
fn task_name() -> String {
    task_name_for(&std::env::var("USERNAME").unwrap_or_default())
}

fn task_name_for(user: &str) -> String {
    let user: String = user.chars().map(|char| if r#"\/:*?"<>|"#.contains(char) { '_' } else { char }).collect();
    let user = user.trim();
    format!("{APP_NAME} ({})", if user.is_empty() { "user" } else { user })
}

fn root(scheduler: &ITaskService) -> windows::core::Result<ITaskFolder> {
    // SAFETY: COM runs on this thread for as long as the scheduler is lent.
    unsafe { scheduler.GetFolder(&BSTR::from(r"\")) }
}

fn is_missing(error: &windows::core::Error) -> bool {
    error.code() == ERROR_FILE_NOT_FOUND.to_hresult()
}

/// How the task is set up, in Task Scheduler's own words, or None if there is no task.
fn task() -> Result<Option<String>, String> {
    system::with_scheduler(|scheduler| {
        let mut text = BSTR::new();
        // SAFETY: As in `root`, and `text` is a local out-parameter.
        let found = unsafe {
            root(scheduler)?.GetTask(&task_name().into()).and_then(|task| task.Definition()?.XmlText(&mut text))
        };
        match found {
            Ok(()) => Ok(Some(text.to_string())),
            Err(error) if is_missing(&error) => Ok(None),
            Err(error) => Err(error),
        }
    })
}

fn remove_task() -> Result<(), String> {
    system::with_scheduler(|scheduler| {
        // SAFETY: As in `root`.
        match unsafe { root(scheduler)?.DeleteTask(&task_name().into(), 0) } {
            Err(error) if !is_missing(&error) => Err(error),
            _ => Ok(()),
        }
    })
}

fn register(scheduler: &ITaskService, xml: &str, flags: i32) -> windows::core::Result<()> {
    let nothing = VARIANT::default();
    // SAFETY: As in `root`. Empty values stand for the user who is signed in and the usual permissions.
    unsafe {
        root(scheduler)?.RegisterTask(
            &task_name().into(),
            &xml.into(),
            flags,
            &nothing,
            &nothing,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &nothing,
        )
    }
    .map(drop)
}

/// Text inside an XML element. Quotes need nothing there.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn run_element(exe: &str) -> String {
    format!("<Command>{}</Command>", escaped(exe))
}

/// The end of the time of day the task starts at, whatever the day it first did.
fn start_time(hour: u32) -> String {
    format!("T{:02}:00:00</StartBoundary>", hour % 24)
}

/// The task that runs `exe --check` every day at `hour`. It begins with the next time that is still to come, as Task
/// Scheduler would make up for one in the past right away.
fn task_xml(exe: &str, hour: u32, now: NaiveDateTime) -> String {
    let first = if now.hour() < hour % 24 { now.date() } else { now.date() + TimeDelta::days(1) };
    format!(
        "<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\
         <RegistrationInfo><Description>Reminds you of the weekly checks in Update Check.</Description>\
         </RegistrationInfo>\
         <Triggers><CalendarTrigger><StartBoundary>{first}{}\
         <ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay></CalendarTrigger></Triggers>\
         <Principals><Principal id=\"Author\"><LogonType>InteractiveToken</LogonType>\
         <RunLevel>LeastPrivilege</RunLevel></Principal></Principals>\
         <Settings>{}</Settings>\
         <Actions Context=\"Author\"><Exec>{}<Arguments>--check</Arguments></Exec></Actions></Task>",
        start_time(hour),
        SETTINGS.concat(),
        run_element(exe),
    )
}

/// Whether a task is set up the way this version does it.
fn is_current(xml: &str, exe: &str, hour: u32) -> bool {
    SETTINGS.iter().all(|setting| xml.contains(setting))
        && xml.contains(&run_element(exe))
        && xml.contains(&start_time(hour))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use windows::Win32::System::TaskScheduler::TASK_VALIDATE_ONLY;

    const EXE: &str = r"C:\Users\Zoë & Co\it's here\UpdateCheck.exe";

    fn at(hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 31).unwrap().and_hms_opt(hour, minute, 0).unwrap()
    }

    /// The text as Task Scheduler gives it back. Nothing is registered.
    fn read_back(xml: &str) -> String {
        system::with_scheduler(|scheduler| {
            let mut text = BSTR::new();
            // SAFETY: COM runs on this thread for as long as the scheduler is lent, and `text` is a local
            // out-parameter.
            unsafe {
                let definition = scheduler.NewTask(0)?;
                definition.SetXmlText(&xml.into())?;
                definition.XmlText(&mut text)?;
            }
            Ok(text.to_string())
        })
        .unwrap()
    }

    #[test]
    fn task_name_is_the_users_own() {
        assert_eq!(task_name_for("Zoë Müller"), "UpdateCheck (Zoë Müller)");
        assert_eq!(task_name_for(r"DOMAIN\user:1"), "UpdateCheck (DOMAIN_user_1)");
        assert_eq!(task_name_for(""), "UpdateCheck (user)");
    }

    #[test]
    fn the_task_begins_with_the_next_time_to_come() {
        assert!(task_xml(EXE, 10, at(9, 59)).contains("<StartBoundary>2026-12-31T10:00:00</StartBoundary>"));
        assert!(task_xml(EXE, 10, at(10, 0)).contains("<StartBoundary>2027-01-01T10:00:00</StartBoundary>"));
        assert!(task_xml(EXE, 0, at(0, 0)).contains("<StartBoundary>2027-01-01T00:00:00</StartBoundary>"));
    }

    #[test]
    fn task_scheduler_takes_the_task_and_gives_it_back_as_it_was() {
        let xml = task_xml(EXE, 9, at(9, 0));
        let checked = system::with_scheduler(|scheduler| {
            Ok(match register(scheduler, &xml, TASK_VALIDATE_ONLY.0) {
                // Only checked, so there is no task to hand out, which counts as an error without a code.
                Err(error) if error.code().is_err() => Some(error.to_string()),
                _ => None,
            })
        });
        assert_eq!(checked, Ok(None));
        let text = read_back(&xml);
        assert!(is_current(&text, EXE, 9), "{text}");
        assert!(!is_current(&text, EXE, 10) && !is_current(&text, r"C:\UpdateCheck.exe", 9));
    }

    #[test]
    fn a_task_from_an_earlier_version_is_set_up_again() {
        // What `schtasks /Create /SC DAILY` made of it.
        let mut xml = task_xml(EXE, 9, at(9, 0));
        for setting in SETTINGS {
            xml = xml.replace(setting, "");
        }
        let text = read_back(&xml);
        assert!(text.contains(&run_element(EXE)) && text.contains(&start_time(9)));
        assert!(!is_current(&text, EXE, 9), "{text}");
    }
}
