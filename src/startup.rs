//! Start-up before the window opens: one copy at a time, the self-update, starting with Windows, and whether a
//! background check reminds at all.
//!
//! A background check, which Windows runs at every sign-in and once a day, usually finds nothing due and ends
//! here without opening a window or touching the network.

use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use crate::applog;
use crate::autostart;
use crate::state::{self, Now, State};
use crate::system;
use crate::updater::{self, Outcome};

const MB_ICONERROR: u32 = 0x10;
const MB_ICONINFORMATION: u32 = 0x40;
/// How long a start by hand waits for the copy that is running to show its window or to end.
const PATIENCE: Duration = Duration::from_secs(5);

/// What start-up found to do.
pub enum Start {
    /// Nothing more: another copy is open and was brought to the front if wanted, or no reminder is due.
    Done,
    /// Another copy is running without a window to bring to the front: it is about to open or to end, or a
    /// background check is downloading a new version.
    NoWindow,
    /// A newer version was installed, to be started in this one's place.
    Restart,
    /// Open the window, as a reminder or because it was started by hand, and look for a newer version meanwhile
    /// if `update` says so.
    Window { state: Box<State>, reminder: bool, update: bool },
}

/// What start-up asks of Windows and GitHub, which the tests stand in for.
pub trait Host {
    /// Whether this is the build users run. Only that one registers with Windows and updates itself, so a
    /// development build never points Windows at itself.
    fn release(&self) -> bool {
        system::is_release()
    }

    /// Whether the app may update itself, which it may not where an organization rolls out its versions.
    fn self_update_allowed(&self) -> bool {
        system::self_update_allowed()
    }

    fn update_due(&mut self, data_dir: &Path, now: &Now) -> bool {
        updater::due(data_dir, now)
    }

    fn self_update(&mut self, data_dir: &Path) -> Outcome {
        updater::self_update(data_dir)
    }

    /// Makes starting with Windows match the checklist's setting. A window that is about to open doesn't wait for
    /// the few milliseconds Task Scheduler takes, as long as the switch in it shows the right thing already.
    fn sync_autostart(&mut self, enabled: bool, hour: u32, window: bool) {
        let sync = move || {
            if let Err(error) = autostart::sync(enabled, hour) {
                applog::error("startup", format!("Couldn't bring starting with Windows up to date: {error}"));
            }
        };
        if window && autostart::enabled() == enabled {
            std::thread::spawn(sync);
        } else {
            sync();
        }
    }

    fn user_is_busy(&self) -> bool {
        system::user_is_busy()
    }

    /// Whether there is a window of the copy that is running, which is then in front.
    fn focus_window(&mut self) -> bool {
        system::focus_window(system::TITLE)
    }
}

/// The real thing.
pub struct Windows;

impl Host for Windows {}

/// Start the app: open the checklist, or with `check_only` only when this week's check still needs a reminder.
/// `open` shows the window, given whether it is a reminder and whether to look for a newer version, and returns
/// when it is closed.
pub fn run(check_only: bool, open: impl FnOnce(State, PathBuf, bool, bool) -> Result<(), String>) -> ExitCode {
    if check_only {
        system::let_sign_in_go_on();
    }
    // Windows starts Resume at every sign-in, even when it is off, and this runs right after.
    crate::apps::end_resume_if_off();
    let path = state::data_file();
    let now = state::local_now();
    let patient_until = Instant::now() + PATIENCE;
    let mut waited = false;
    let (lock, start) = loop {
        let lock = system::claim_single_instance();
        // The copy waited for was updating the app. This one is the version before, so the new one opens instead.
        if waited && lock.is_some() && path.parent().is_some_and(updater::replaced) {
            break (lock, Ok(Start::Restart));
        }
        let start = prepare(&mut Windows, &path, &now, check_only, lock.is_some());
        if !matches!(start, Ok(Start::NoWindow)) || Instant::now() >= patient_until {
            break (lock, start);
        }
        waited = true;
        std::thread::sleep(Duration::from_millis(100));
    };
    match start {
        Ok(Start::Done) => ExitCode::SUCCESS,
        Ok(Start::NoWindow) => {
            applog::warning("startup", "Another copy is running without a window, so this one didn't open");
            if system::is_release() {
                system::message_box(
                    "Update Check is already running in the background, perhaps to download a new version.\n\
                     Try again in a few minutes.",
                    MB_ICONINFORMATION,
                );
            }
            ExitCode::SUCCESS
        }
        Ok(Start::Restart) => {
            // The new version must find the lock free, or it would take itself for a second copy.
            drop(lock);
            match updater::restart(std::env::args_os().skip(1)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => fail(check_only, &error),
            }
        }
        Ok(Start::Window { state, reminder, update }) => {
            let data_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
            let result = open(*state, path, reminder, update);
            // A newer version may be able to open the window that this one can't.
            let newer = result.is_err() && update && updater::self_update(&data_dir) == Outcome::Installed;
            updater::no_more_swaps();
            drop(lock);
            match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) if newer && updater::restart(std::iter::empty()).is_ok() => ExitCode::SUCCESS,
                Err(error) => fail(false, &format!("Couldn't open the window: {error}")),
            }
        }
        Err(error) => fail(check_only, &error.to_string()),
    }
}

/// Log an error that stopped the app and, where someone is waiting for the window, tell them about it.
/// A background check stays quiet: nobody started it.
pub fn fail(check_only: bool, error: &str) -> ExitCode {
    applog::error("startup", format!("Update Check stopped on an unexpected error: {error}"));
    if system::is_release() && !check_only {
        system::message_box(&fail_text(error, &applog::log_file()), MB_ICONERROR);
    }
    ExitCode::from(1)
}

/// The log is only named if it is there: what stopped the app may be that the folder it is in can't be reached.
/// If its whole drive can't be, the text says how to go on, as the app doesn't open until then.
fn fail_text(error: &str, log: &Path) -> String {
    if let Some(folder) = log.parent()
        && let Some(drive) = folder.ancestors().last().filter(|drive| drive.has_root())
        && !drive.exists()
    {
        return format!(
            "Update Check keeps its checklist in this folder, but Windows can't reach the drive:\n{}\n\n\
             Connect the drive, then start Update Check again.\n\n\
             If the drive is gone for good, right-click Downloads in File Explorer, choose Properties > Location \
             and set a folder on another drive. Update Check then starts with a new checklist.",
            folder.display()
        );
    }
    let mut text = format!("Update Check couldn't start because of an unexpected error:\n{error}");
    if log.is_file() {
        text += &format!("\n\nThe log may say more:\n{}", log.display());
    }
    text
}

/// Everything up to opening the window. `first_copy` is whether this copy holds the single-instance lock.
pub fn prepare(host: &mut impl Host, path: &Path, now: &Now, check_only: bool, first_copy: bool) -> io::Result<Start> {
    if !first_copy {
        if !check_only {
            return Ok(if host.focus_window() { Start::Done } else { Start::NoWindow });
        }
        // The open window saves its own checklist, so it is only read here, to see whether a reminder is due. That
        // goes for a damaged one too, which the window still has whole.
        let due = patiently(state::read, path).is_ok_and(|state| {
            state.is_some_and(|mut state| {
                state.roll_over(now);
                state.settings.autostart != Some(false) && state.should_remind(now)
            })
        });
        if due && !host.user_is_busy() {
            host.focus_window();
        }
        return Ok(Start::Done);
    }

    let data_dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(data_dir)?;
    // Holding the lock means no other copy runs from the .exe that an update replaces. Once a day is often
    // enough to ask. A background check doesn't download anything during a full-screen game, and asks again at
    // the next sign-in or daily check. Someone who started the app by hand gets the window first.
    let update = host.release()
        && host.self_update_allowed()
        && !(check_only && host.user_is_busy())
        && host.update_due(data_dir, now);
    if update && check_only && host.self_update(data_dir) == Outcome::Installed {
        return Ok(Start::Restart);
    }

    let mut state = patiently(state::load, path)?;
    // Nothing is registered before the first start has asked.
    if let Some(enabled) = state.settings.autostart.filter(|_| host.release()) {
        host.sync_autostart(enabled, state.settings.hour, !check_only);
    }
    // Left over from when the reminder was on, and just removed if Windows let it.
    if check_only && state.settings.autostart == Some(false) {
        return Ok(Start::Done);
    }
    state.roll_over(now);
    if check_only {
        // A full-screen game or a presentation isn't interrupted. Today's reminder then waits for the next
        // sign-in or daily check.
        if !state.should_remind(now) || host.user_is_busy() {
            save(&state, path);
            return Ok(Start::Done);
        }
        state.last_reminded = Some(now.date_naive());
    }
    save(&state, path);
    Ok(Start::Window { state: Box::new(state), reminder: check_only, update: update && !check_only })
}

/// The checklist, read again after a moment if another program has the file open, as a virus scanner or a
/// backup does for a moment.
fn patiently<T>(load: fn(&Path) -> io::Result<T>, path: &Path) -> io::Result<T> {
    for _ in 0..3 {
        match load(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(150)),
            result => return result,
        }
    }
    load(path)
}

/// Saved where it can be. A checklist that can't be saved now is saved by the window once something changes,
/// so this is no reason not to open it.
fn save(state: &State, path: &Path) {
    if let Err(error) = state::save(state, path) {
        applog::warning("startup", format!("Couldn't save the checklist: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Settings;
    use crate::state::tests::{missing_drive, temp_dir};
    use chrono::{TimeZone, Utc};

    /// A time in September 2026. The 14th is a Monday, on which a new week begins at 10:00 by default.
    fn at(day: u32, hour: u32) -> Now {
        Utc.with_ymd_and_hms(2026, 9, day, hour, 0, 0).unwrap().fixed_offset()
    }

    /// A Wednesday, with the week well under way.
    fn midweek() -> Now {
        at(16, 12)
    }

    #[derive(Default)]
    struct Fake {
        busy: bool,
        policy_forbids_updates: bool,
        update: Option<Outcome>,
        asked: usize,
        updated: usize,
        registered: Vec<bool>,
        focused: usize,
        no_window: bool,
    }

    impl Host for Fake {
        fn release(&self) -> bool {
            true
        }

        fn self_update_allowed(&self) -> bool {
            !self.policy_forbids_updates
        }

        fn update_due(&mut self, _: &Path, _: &Now) -> bool {
            self.asked += 1;
            self.update.is_some()
        }

        fn self_update(&mut self, _: &Path) -> Outcome {
            self.updated += 1;
            self.update.unwrap_or(Outcome::UpToDate)
        }

        fn sync_autostart(&mut self, enabled: bool, _: u32, _: bool) {
            self.registered.push(enabled);
        }

        fn user_is_busy(&self) -> bool {
            self.busy
        }

        fn focus_window(&mut self) -> bool {
            self.focused += 1;
            !self.no_window
        }
    }

    /// Whether the window opened looks for a newer version.
    fn updates(start: &Start) -> bool {
        matches!(start, Start::Window { update: true, .. })
    }

    fn opened(start: &Start) -> Option<bool> {
        match start {
            Start::Window { reminder, .. } => Some(*reminder),
            _ => None,
        }
    }

    fn saved(path: &Path, autostart: Option<bool>) {
        let settings = Settings { autostart, ..Settings::default() };
        state::save(&State::with_steps(state::default_steps(), settings), path).unwrap();
    }

    #[test]
    fn the_first_start_sets_nothing_up_before_asking() {
        let dir = temp_dir("first");
        let path = dir.join("data").join("state.json");
        let mut host = Fake::default();
        let start = prepare(&mut host, &path, &midweek(), false, true).unwrap();
        assert!(host.registered.is_empty());
        // The window asks; started by hand, not as a reminder.
        assert_eq!(opened(&start), Some(false));
        assert!(path.exists());
    }

    #[test]
    fn later_starts_apply_the_answer() {
        let dir = temp_dir("later");
        let path = dir.join("state.json");
        saved(&path, Some(false));
        let mut host = Fake::default();
        prepare(&mut host, &path, &midweek(), false, true).unwrap();
        assert_eq!(host.registered, [false]);
    }

    #[test]
    fn where_an_administrator_rolls_out_versions_github_isnt_asked() {
        let dir = temp_dir("policy");
        let path = dir.join("state.json");
        let mut host = Fake { policy_forbids_updates: true, ..Fake::default() };
        prepare(&mut host, &path, &midweek(), false, true).unwrap();
        assert_eq!(host.asked, 0);
    }

    #[test]
    fn an_installed_update_restarts_and_a_failed_one_carries_on() {
        let dir = temp_dir("update");
        let path = dir.join("state.json");
        let mut host = Fake { update: Some(Outcome::Installed), ..Fake::default() };
        assert!(matches!(prepare(&mut host, &path, &midweek(), true, true).unwrap(), Start::Restart));
        let mut host = Fake { update: Some(Outcome::Failed), ..Fake::default() };
        let start = prepare(&mut host, &path, &midweek(), true, true).unwrap();
        assert_eq!(opened(&start), Some(true));
        assert!(!updates(&start), "it was just tried");
    }

    #[test]
    fn a_start_by_hand_opens_the_window_first_and_updates_meanwhile() {
        let dir = temp_dir("by-hand");
        let path = dir.join("state.json");
        let mut host = Fake { update: Some(Outcome::Installed), ..Fake::default() };
        let start = prepare(&mut host, &path, &midweek(), false, true).unwrap();
        assert_eq!((opened(&start), updates(&start), host.asked, host.updated), (Some(false), true, 1, 0));
        // Asked not long ago.
        assert!(!updates(&prepare(&mut Fake::default(), &path, &midweek(), false, true).unwrap()));
    }

    #[test]
    fn with_the_reminder_off_a_background_check_only_cleans_up() {
        let dir = temp_dir("left-over");
        let path = dir.join("state.json");
        saved(&path, Some(false));
        let mut host = Fake::default();
        assert!(matches!(prepare(&mut host, &path, &midweek(), true, true).unwrap(), Start::Done));
        assert_eq!(host.registered, [false]);
        assert!(state::load(&path).unwrap().last_reminded.is_none());
        // Nor does it bring an open window to the front.
        prepare(&mut host, &path, &midweek(), true, false).unwrap();
        assert_eq!(host.focused, 0);
    }

    #[test]
    fn an_error_names_the_log_only_if_there_is_one() {
        let dir = temp_dir("fail-text");
        let log = dir.join("update-check.log");
        let without = fail_text("The device is not ready.", &log);
        assert!(without.ends_with("The device is not ready."));
        std::fs::write(&log, "x").unwrap();
        assert_eq!(
            fail_text("The device is not ready.", &log),
            format!("{without}\n\nThe log may say more:\n{}", log.display())
        );
    }

    #[test]
    fn without_its_drive_the_app_stops_and_says_what_to_do() {
        let folder = missing_drive().join(r"Downloads\UpdateCheck");
        for check_only in [false, true] {
            let mut host = Fake { update: Some(Outcome::Installed), ..Fake::default() };
            assert!(prepare(&mut host, &folder.join("state.json"), &midweek(), check_only, true).is_err());
            assert_eq!((host.asked, host.registered.len()), (0, 0));
        }
        let text = fail_text("The system cannot find the path specified.", &folder.join("update-check.log"));
        assert!(text.contains(&folder.display().to_string()) && text.contains("Connect the drive"), "{text}");
        assert!(text.contains("Properties > Location"), "{text}");
    }

    #[test]
    fn a_background_check_leaves_the_update_for_later_while_a_game_is_full_screen() {
        let dir = temp_dir("busy-update");
        let path = dir.join("state.json");
        let mut host = Fake { busy: true, update: Some(Outcome::Installed), ..Fake::default() };
        assert!(matches!(prepare(&mut host, &path, &midweek(), true, true).unwrap(), Start::Done));
        assert_eq!(host.asked, 0);
        // Started by hand, it updates all the same.
        assert!(updates(&prepare(&mut host, &path, &midweek(), false, true).unwrap()));
        assert_eq!(host.asked, 1);
    }

    #[test]
    fn a_reminder_waits_while_a_game_or_presentation_is_full_screen() {
        let dir = temp_dir("busy");
        let path = dir.join("state.json");
        saved(&path, Some(true));
        let mut host = Fake { busy: true, ..Fake::default() };
        assert!(matches!(prepare(&mut host, &path, &midweek(), true, true).unwrap(), Start::Done));
        // Still due, so the next check reminds, and the one after that doesn't again that day.
        let mut host = Fake::default();
        assert_eq!(opened(&prepare(&mut host, &path, &midweek(), true, true).unwrap()), Some(true));
        assert!(state::load(&path).unwrap().last_reminded.is_some());
        assert!(matches!(prepare(&mut host, &path, &midweek(), true, true).unwrap(), Start::Done));
    }

    #[test]
    fn a_background_check_before_the_new_week_leaves_the_reminder_to_it() {
        let dir = temp_dir("new-week");
        let path = dir.join("state.json");
        saved(&path, Some(true));
        let mut host = Fake::default();
        assert!(matches!(prepare(&mut host, &path, &at(14, 8), true, true).unwrap(), Start::Done));
        prepare(&mut host, &path, &at(14, 8), true, false).unwrap();
        assert_eq!(host.focused, 0);
        assert_eq!(opened(&prepare(&mut host, &path, &at(14, 10), true, true).unwrap()), Some(true));
    }

    #[test]
    fn a_start_by_hand_says_so_when_the_running_copy_has_no_window() {
        let dir = temp_dir("no-window");
        let path = dir.join("state.json");
        saved(&path, Some(true));
        let mut host = Fake { no_window: true, ..Fake::default() };
        assert!(matches!(prepare(&mut host, &path, &midweek(), false, false).unwrap(), Start::NoWindow));
        // Nobody waits for a background check.
        assert!(matches!(prepare(&mut host, &path, &midweek(), true, false).unwrap(), Start::Done));
    }

    #[test]
    fn a_second_copy_brings_the_first_to_the_front_only_when_asked_to() {
        let dir = temp_dir("second");
        let path = dir.join("state.json");
        saved(&path, Some(true));
        let mut host = Fake::default();
        assert!(matches!(prepare(&mut host, &path, &midweek(), false, false).unwrap(), Start::Done));
        assert_eq!(host.focused, 1);
        // A background check with a reminder due shows the open window too, and one without leaves it alone.
        prepare(&mut host, &path, &midweek(), true, false).unwrap();
        assert_eq!(host.focused, 2);
        let mut state = state::load(&path).unwrap();
        state.last_reminded = Some(midweek().date_naive());
        state::save(&state, &path).unwrap();
        prepare(&mut host, &path, &midweek(), true, false).unwrap();
        assert_eq!(host.focused, 2);
        // The second copy changes nothing, nor does it register anything.
        assert!(host.registered.is_empty());
        assert_eq!(host.asked, 0);
        // Not even a damaged checklist, which the open window replaces with its own.
        std::fs::write(&path, "{").unwrap();
        prepare(&mut host, &path, &midweek(), true, false).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
        assert_eq!(host.focused, 2);
    }

    #[test]
    fn a_damaged_checklist_a_silent_check_finds_is_kept_and_told_later() {
        let dir = temp_dir("damaged");
        let path = dir.join("state.json");
        std::fs::write(&path, "{").unwrap();
        let mut host = Fake { busy: true, ..Fake::default() };
        assert!(matches!(prepare(&mut host, &path, &midweek(), true, true).unwrap(), Start::Done));
        assert_eq!(std::fs::read_to_string(dir.join("state.json.bak")).unwrap(), "{");
        let Start::Window { state, .. } = prepare(&mut host, &path, &midweek(), false, true).unwrap() else {
            panic!("the window opens")
        };
        assert_eq!(state.damaged.as_deref(), Some("state.json.bak"));
    }
}
