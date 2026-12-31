//! The scheduled tasks behind Windows' tips. One looks for new tips every day, and a tip can get its own, which run as
//! often as every minute to see whether its time has come. Turning tips off in Settings leaves them on. They belong to
//! the account, so switching them takes no administrator rights.

use std::io;
use std::sync::OnceLock;

use windows::Win32::Foundation::VARIANT_BOOL;
use windows::Win32::System::TaskScheduler::{ITaskService, TASK_ENUM_HIDDEN};

use crate::{applog, sandbox, system};

/// This account's folder of them: none if Windows doesn't say which account this is.
fn folder() -> Option<&'static str> {
    static FOLDER: OnceLock<Option<String>> = OnceLock::new();
    FOLDER.get_or_init(|| system::account_sid().map(|sid| format!(r"\SoftLanding\{sid}"))).as_deref()
}

/// Whether the task at this path is one of this account's.
pub fn has(path: &str) -> bool {
    folder().is_some_and(|folder| is_in(path, folder))
}

fn is_in(path: &str, folder: &str) -> bool {
    let name = path.strip_prefix(folder).and_then(|rest| rest.strip_prefix('\\'));
    name.is_some_and(|name| !name.is_empty() && !name.contains('\\'))
}

/// The paths of the ones that are on: none where Windows has no such tasks.
pub fn on() -> Vec<String> {
    let Some(folder) = folder() else { return Vec::new() };
    let listed = system::with_scheduler(|scheduler| match all(scheduler, folder) {
        Err(error) if system::is_no_task(error.code()) => Ok(Vec::new()),
        listed => listed,
    });
    let tasks = listed.unwrap_or_else(|error| {
        applog::warning("tips", error);
        Vec::new()
    });
    let is_on = |(path, enabled): &(String, bool)| match sandbox::pretended(&format!("task {path}")) {
        Some(pretended) => pretended == "on",
        None => *enabled,
    };
    tasks.into_iter().filter(is_on).map(|(path, _)| path).collect()
}

/// The path of each task in the folder, and whether it is on.
fn all(scheduler: &ITaskService, folder: &str) -> windows::core::Result<Vec<(String, bool)>> {
    // SAFETY: COM runs on this thread for as long as the scheduler is lent.
    unsafe {
        let tasks = scheduler.GetFolder(&folder.into())?.GetTasks(TASK_ENUM_HIDDEN.0)?;
        let mut all = Vec::new();
        for index in 1..=tasks.Count()? {
            let task = tasks.get_Item(&index.into())?;
            all.push((task.Path()?.to_string(), task.Enabled()?.as_bool()));
        }
        Ok(all)
    }
}

/// Turns one of this account's tasks on or off.
pub fn switch(path: &str, on: bool) -> io::Result<()> {
    if !has(path) {
        return Err(io::Error::other("The list of changes names a task this app never changes."));
    }
    if sandbox::on() {
        sandbox::pretend(&format!("task {path}"), if on { "on" } else { "off" });
        return Ok(());
    }
    if cfg!(test) {
        return Err(io::Error::other("not in a test"));
    }
    system::with_scheduler(|scheduler| {
        // SAFETY: COM runs on this thread for as long as the scheduler is lent.
        unsafe { scheduler.GetFolder(&r"\".into())?.GetTask(&path.into())?.SetEnabled(VARIANT_BOOL::from(on)) }
    })
    .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tasks_in_the_accounts_own_folder_are_its_own() {
        let folder = r"\SoftLanding\S-1-5-21-1-2-3-1001";
        assert!(is_in(r"\SoftLanding\S-1-5-21-1-2-3-1001\SoftLandingCreativeManagementTask", folder));
        for other in [
            // Another account's, whose identifier begins the same.
            r"\SoftLanding\S-1-5-21-1-2-3-10012\SoftLandingCreativeManagementTask",
            r"\SoftLanding\S-1-5-21-1-2-3-1001\Folder\Task",
            r"\SoftLanding\S-1-5-21-1-2-3-1001\",
            r"\SoftLanding\S-1-5-21-1-2-3-1001",
            r"\Microsoft\Windows\Defrag\ScheduledDefrag",
            "",
        ] {
            assert!(!is_in(other, folder), "{other}");
        }
        assert!(switch(r"\Microsoft\Windows\Defrag\ScheduledDefrag", false).is_err());
    }

    /// Only reads.
    #[test]
    #[ignore = "reads this PC's scheduled tasks"]
    fn look_at_this_pc() {
        for path in on() {
            println!("on: {}", path.rsplit('\\').next().unwrap_or_default());
        }
    }
}
