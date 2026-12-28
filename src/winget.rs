//! Gets winget ready where Windows hasn't yet. winget comes with App Installer, which Microsoft Store only sets up for an
//! account some minutes after its first sign-in. Until then there is no winget to run, though its files are on the PC.
//! Asked for it, Windows does the same within a second or two, for this account alone and without administrator rights.
//! Microsoft describes it at https://learn.microsoft.com/windows/package-manager/winget/.
//!
//! Where there is no App Installer, or one from before winget as on a fresh Windows 10, `get` has Windows get it from
//! Microsoft Store.

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use windows::Management::Deployment::{DeploymentOptions, PackageManager, PackageTypes};
use windows::core::{Error, HRESULT, HSTRING, Result as WindowsResult};
use windows_sys::Win32::Foundation::ERROR_TIMEOUT;

use crate::app_installer::{self, End, Item, Look, Progress};
use crate::store::{self, Edition};
use crate::{applog, sandbox, system, update_services};

/// App Installer's package family, the same on every PC.
pub const APP_INSTALLER: &str = "Microsoft.DesktopAppInstaller_8wekyb3d8bbwe";

/// App Installer in Microsoft Store, for a PC that doesn't have it, or has one from before winget.
const STORE_PAGE: &str = "ms-windows-store://pdp/?ProductId=9NBLGGH4NNS1";

/// The page for updates in Microsoft Store. The old Store shows only here that it has to update itself; its page about
/// an app says that the browser is out of date. Once it has, App Installer can be updated on the same page.
const STORE_UPDATES: &str = "ms-windows-store://downloadsandupdates";

/// How long Windows gets to set App Installer up. It takes a second or two, but may have other apps to see to first.
const TIMEOUT: Duration = Duration::from_mins(2);

/// How long winget may take to turn up once Windows says that App Installer is there.
const TURNS_UP_WITHIN: Duration = Duration::from_secs(10);

/// What Windows says without a connection: a name that isn't found, a server that can't be reached or doesn't answer,
/// and a connection that was cut off or can't be made safely.
const OFFLINE_ERRORS: [u32; 5] = [0x8007_2EE7, 0x8007_2EFD, 0x8007_2EE2, 0x8007_2EFE, 0x8007_2F30];

/// What Windows says when a service it needs is turned off.
const SERVICE_DISABLED: u32 = 0x8007_0422;

/// Microsoft's page about winget, which also says how to get it without the Store.
const ABOUT: &str = "https://learn.microsoft.com/windows/package-manager/winget/";

/// The page of Settings closest to App execution aliases among those with an address Microsoft names, on Windows 10
/// and 11 alike.
const APPS_IN_SETTINGS: &str = "ms-settings:appsfeatures";

/// Under this name a sandbox pretends that winget is `MISSING`, or that Windows can't set it up or get it either, or
/// sets it up without there being a winget to run. With an `OLD` App Installer it has to be got, which fails when
/// `OFFLINE`.
const PRETENDED: &str = "winget";
const MISSING: &str = "missing";
const NOT_TO_BE_HAD: &str = "not to be had";
const SWITCHED_OFF: &str = "switched off";
const OLD: &str = "old";
const OFFLINE: &str = "offline";

/// Why there is no winget even after Windows was asked to set it up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// Windows couldn't, or App Installer is from before winget, and there is no Microsoft Store to get it from.
    NoStore,
    /// The same, but there is a Microsoft Store, though an old one that has to update itself first.
    OldStore,
    /// Windows couldn't, or App Installer is from before winget.
    NotSetUp,
    /// Windows did, yet there is none to run: it may be switched off under App execution aliases.
    SwitchedOff,
}

/// Why there is none, for the window, and what Windows said, for the log.
pub type Failure = (Missing, String);

impl Missing {
    /// What the dialog's buttons but the last open, from left to right.
    pub fn ways_on(self) -> &'static [&'static str] {
        match self {
            Missing::NoStore => &[ABOUT],
            Missing::OldStore => &[STORE_UPDATES, ABOUT],
            Missing::NotSetUp => &[STORE_PAGE, ABOUT],
            Missing::SwitchedOff => &[APPS_IN_SETTINGS, ABOUT],
        }
    }
}

/// Whether there is no winget to run yet. A sandbox never runs it, and only says it's missing where that is pretended.
pub fn missing() -> bool {
    if sandbox::on() {
        return sandbox::pretended(PRETENDED)
            .is_some_and(|text| [MISSING, NOT_TO_BE_HAD, SWITCHED_OFF, OLD, OFFLINE].contains(&text.as_str()));
    }
    system::winget().is_none()
}

/// Has Windows set winget up for this account, and waits until that is done, though not forever.
pub fn set_up() -> Result<(), Failure> {
    let registered = if sandbox::on() {
        // Long enough to see that the window says so meanwhile.
        std::thread::sleep(std::time::Duration::from_secs(2));
        match sandbox::pretended(PRETENDED).as_deref() {
            Some(NOT_TO_BE_HAD) => Err("it is pretended not to be had".to_owned()),
            Some(SWITCHED_OFF | OLD | OFFLINE) => Ok(()),
            _ => {
                sandbox::pretend(PRETENDED, "here");
                Ok(())
            }
        }
    } else {
        register().map_err(|error| said(&error))
    };
    outcome(registered, missing(), brings_winget, store::edition)
}

/// What came of having Windows set App Installer up. If there is a winget by now, nothing else matters. Whether App
/// Installer brings winget and which Microsoft Store there is are only looked up if they do.
fn outcome(
    registered: Result<(), String>,
    missing: bool,
    brings_winget: impl FnOnce() -> bool,
    store: impl FnOnce() -> Edition,
) -> Result<(), Failure> {
    let error = match registered {
        _ if !missing => return Ok(()),
        Ok(()) if brings_winget() => {
            return Err((Missing::SwitchedOff, "App Installer is set up, but there is no winget to run".to_owned()));
        }
        Ok(()) => "App Installer is set up, but is from before winget".to_owned(),
        Err(error) => error,
    };
    let missing = match store() {
        Edition::Missing => Missing::NoStore,
        Edition::Old => Missing::OldStore,
        Edition::Current => Missing::NotSetUp,
    };
    Err((missing, error))
}

/// Whether the App Installer set up for this account comes with winget, which the first ones didn't. Where that can't
/// be read, it is taken to.
fn brings_winget() -> bool {
    if sandbox::on() {
        return !matches!(sandbox::pretended(PRETENDED).as_deref(), Some(OLD | OFFLINE));
    }
    manifest().map_or_else(
        |error| {
            applog::warning("winget", format!("Couldn't look into App Installer: {error}"));
            true
        },
        |manifest| names_winget(&manifest),
    )
}

/// What App Installer says about itself to Windows.
fn manifest() -> io::Result<String> {
    let packages = PackageManager::new()?.FindPackagesByUserSecurityIdPackageFamilyNameWithPackageTypes(
        &HSTRING::new(),
        &HSTRING::from(APP_INSTALLER),
        PackageTypes::Main,
    )?;
    let package = packages.into_iter().next().ok_or(io::ErrorKind::NotFound)?;
    let folder = PathBuf::from(package.InstalledPath()?.to_os_string());
    std::fs::read_to_string(folder.join("AppxManifest.xml"))
}

/// Whether a manifest has the alias that winget is run by.
fn names_winget(manifest: &str) -> bool {
    manifest.to_ascii_lowercase().contains("alias=\"winget.exe\"")
}

fn register() -> WindowsResult<()> {
    let family = HSTRING::from(APP_INSTALLER);
    let operation = PackageManager::new()?.RegisterPackageByFamilyNameAndOptionalPackagesAsync(
        &family,
        None,
        DeploymentOptions::None,
        None,
        None,
    )?;
    let (sender, done) = channel();
    operation.when(move |result| {
        let _ = sender.send(result);
    })?;
    let result = wait(&done, TIMEOUT)?;
    operation.ErrorCode()?.ok()?;
    result.ExtendedErrorCode()?.ok()
}

/// What Windows sends within the time. It isn't stopped after that: winget is as welcome a little later.
pub fn wait<T>(done: &Receiver<WindowsResult<T>>, timeout: Duration) -> WindowsResult<T> {
    done.recv_timeout(timeout).unwrap_or_else(|_| Err(HRESULT::from_win32(ERROR_TIMEOUT).into()))
}

/// An error in Windows' words if it has any, with its code for whoever wants to look it up.
pub fn said(error: &Error) -> String {
    let code = error.code();
    let mut why = error.message();
    if code.is_ok() || why.trim().is_empty() {
        why = "Windows didn't say why.".to_owned();
    }
    if code.is_ok() { why } else { format!("{why} (error 0x{:08X})", code.0 as u32) }
}

/// What came of getting App Installer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Got {
    /// There is a winget to run now.
    Here,
    Cancelled,
    /// Nothing moved for so long that it is no longer waited for. Windows may still finish.
    StillAtIt,
    /// App Installer is there, yet there is no winget to run.
    SwitchedOff,
    Failed(Trouble),
}

/// Why App Installer isn't to be had just now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    Offline,
    /// The services Windows Update needs that are turned off, one at least.
    UpdatesOff(Vec<&'static str>),
    /// Anything else, as a sentence for the user.
    Other(String),
}

/// Has Windows get App Installer from Microsoft Store, and waits for it. `cancel` stops that, and `show` is told how
/// far it is.
pub fn get(cancel: &Receiver<()>, show: impl FnMut(Progress)) -> Got {
    // Windows may have come round to it by itself while the user was asked.
    if !missing() {
        return Got::Here;
    }
    // The Store gets its apps with Windows Update, and with that turned off Windows says so after two minutes at best.
    let off = update_services::off();
    if off.contains(&"wuauserv") {
        applog::warning("winget", "App Installer comes with Windows Update, which is turned off.");
        return Got::Failed(Trouble::UpdatesOff(off));
    }
    applog::info("winget", "Getting App Installer from Microsoft Store.");
    let started = Instant::now();
    let end = if sandbox::on() {
        let end = app_installer::follow(&Pretended(started), cancel, Duration::from_millis(500), show);
        if matches!(end, Ok(End::Completed)) {
            sandbox::pretend(PRETENDED, "here");
        }
        end
    } else {
        app_installer::get(cancel, show)
    };
    let error = end.as_ref().err().map(said);
    let within = if matches!(end, Ok(End::Completed)) { TURNS_UP_WITHIN } else { Duration::ZERO };
    let got = what_came(end, turns_up(missing, within), brings_winget, update_services::off);
    let after = format!("after {} seconds", started.elapsed().as_secs());
    match (&got, error) {
        (Got::Here, _) => applog::info("winget", format!("App Installer is there {after}, and so is winget.")),
        (Got::Cancelled, _) => applog::info("winget", format!("Getting App Installer was cancelled {after}.")),
        (Got::StillAtIt, _) => {
            applog::warning("winget", format!("No longer waiting for App Installer {after}. Nothing moved any more."));
        }
        (_, None) => applog::warning("winget", format!("App Installer is there {after}, but no winget to run.")),
        (_, Some(error)) => applog::warning("winget", format!("Couldn't get App Installer {after}: {error}")),
    }
    got
}

/// Whether there is a winget to run by the end of that time. It is looked for once at least.
fn turns_up(missing: impl Fn() -> bool, within: Duration) -> bool {
    let started = Instant::now();
    loop {
        if !missing() {
            return true;
        }
        if started.elapsed() >= within {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// What follows from how getting it ended. If there is a winget by now, it only matters that nobody cancelled it.
/// Whether App Installer brings winget and what is turned off are only looked up if they matter.
fn what_came(
    end: WindowsResult<End>,
    here: bool,
    brings_winget: impl FnOnce() -> bool,
    updates_off: impl FnOnce() -> Vec<&'static str>,
) -> Got {
    match end {
        Ok(End::Cancelled) => Got::Cancelled,
        _ if here => Got::Here,
        Ok(End::StillAtIt) => Got::StillAtIt,
        Ok(End::Completed) if brings_winget() => Got::SwitchedOff,
        Ok(End::Completed) => {
            Got::Failed(Trouble::Other("Windows got App Installer, but not one with winget.".to_owned()))
        }
        Err(error) => Got::Failed(trouble(&error, updates_off)),
    }
}

fn trouble(error: &Error, updates_off: impl FnOnce() -> Vec<&'static str>) -> Trouble {
    let code = error.code().0 as u32;
    if OFFLINE_ERRORS.contains(&code) {
        return Trouble::Offline;
    }
    let off = updates_off();
    if !off.is_empty() {
        Trouble::UpdatesOff(off)
    } else if code == SERVICE_DISABLED {
        // Another one than those the checklist can turn back on.
        Trouble::Other(format!("A service Windows needs to get App Installer is turned off. (error 0x{code:08X})"))
    } else {
        Trouble::Other(format!("Windows couldn't get App Installer. {}", said(error)))
    }
}

/// What a sandbox gets instead, since then.
struct Pretended(Instant);

impl Item for Pretended {
    fn look(&self) -> WindowsResult<Look> {
        Ok(pretended_look(sandbox::pretended(PRETENDED).as_deref(), self.0.elapsed()))
    }

    fn cancel(&self) -> WindowsResult<()> {
        Ok(())
    }
}

/// The way it went on a real PC, only faster. Windows doesn't count at first there either.
fn pretended_look(pretended: Option<&str>, after: Duration) -> Look {
    const TOTAL: u64 = 208 * 1024 * 1024;
    let seconds = after.as_secs();
    let failed = match pretended {
        Some(NOT_TO_BE_HAD) => 0x8007_0005,
        Some(OFFLINE) => OFFLINE_ERRORS[0],
        _ => 0,
    };
    let (state, done) = match seconds {
        0 => (app_installer::ACQUIRING_LICENSE, 0),
        _ if failed != 0 => (app_installer::ERROR, 0),
        1..4 => (app_installer::DOWNLOADING, 0),
        4..10 => (app_installer::DOWNLOADING, TOTAL * (seconds - 3) / 7),
        10..13 => (app_installer::INSTALLING, TOTAL),
        _ => (app_installer::COMPLETED, TOTAL),
    };
    Look { state, done, total: if done > 0 { TOTAL } else { 0 }, error: HRESULT(failed as i32) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_is_waited_for_but_not_forever() {
        let (sender, done) = channel::<WindowsResult<u8>>();
        let started = std::time::Instant::now();
        let late = wait(&done, Duration::from_millis(20)).unwrap_err();
        assert_eq!(late.code(), HRESULT::from_win32(ERROR_TIMEOUT));

        let long = Duration::from_mins(1);
        sender.send(Ok(1)).unwrap();
        assert_eq!(wait(&done, long).unwrap(), 1);
        let not_found = HRESULT(0x8007_3CF1_u32 as i32);
        sender.send(Err(not_found.into())).unwrap();
        assert_eq!(wait(&done, long).unwrap_err().code(), not_found);
        // Windows letting go of it without a word ends the wait as well.
        drop(sender);
        assert!(wait(&done, long).is_err());
        assert!(started.elapsed() < long);
    }

    #[test]
    fn an_app_installer_from_before_winget_is_told_from_later_ones() {
        assert!(names_winget(r#"<desktop:ExecutionAlias Alias="winget.exe"/>"#));
        assert!(names_winget(r#"<desktop:ExecutionAlias Alias="WinGet.exe" />"#));
        assert!(!names_winget(r#"<Application Id="App" Executable="AppInstaller.exe" EntryPoint="App">"#));
    }

    #[test]
    fn what_is_in_the_way_decides_where_to_go_on() {
        use Edition::{Current, Old};
        let failed = || Err("not found".to_owned());
        for (registered, missing, brings_winget, store, expected) in [
            (Ok(()), false, true, Current, None),
            // Windows set it up otherwise meanwhile, or just after the time was up.
            (failed(), false, true, Current, None),
            // The Store has nothing to do with it once an App Installer with winget is set up.
            (Ok(()), true, true, Current, Some((Missing::SwitchedOff, "ms-settings:"))),
            (Ok(()), true, true, Edition::Missing, Some((Missing::SwitchedOff, "ms-settings:"))),
            // One from before winget has to be updated.
            (Ok(()), true, false, Current, Some((Missing::NotSetUp, "ms-windows-store://pdp"))),
            (Ok(()), true, false, Old, Some((Missing::OldStore, "ms-windows-store://downloadsandupdates"))),
            (Ok(()), true, false, Edition::Missing, Some((Missing::NoStore, "https://learn.microsoft.com/"))),
            (failed(), true, true, Current, Some((Missing::NotSetUp, "ms-windows-store://pdp"))),
            (failed(), true, true, Old, Some((Missing::OldStore, "ms-windows-store://downloadsandupdates"))),
            (failed(), true, true, Edition::Missing, Some((Missing::NoStore, "https://learn.microsoft.com/"))),
        ] {
            let why = outcome(registered, missing, || brings_winget, || store).err().map(|(why, _)| why);
            assert_eq!(why, expected.map(|(why, _)| why));
            if let Some((why, first)) = expected {
                assert!(why.ways_on()[0].starts_with(first), "{why:?}");
                // Whatever stands in the way of the first, Microsoft's page is there too.
                assert_eq!(why.ways_on().last(), Some(&ABOUT), "{why:?}");
            }
        }
    }

    #[test]
    fn what_came_of_getting_it_says_what_to_do_next() {
        let failed = |code: u32| Err(HRESULT(code as i32).into());
        let none = Vec::new;
        let other = |got| matches!(got, Got::Failed(Trouble::Other(_)));
        // There is a winget: that counts, however it came.
        for end in [Ok(End::Completed), Ok(End::StillAtIt), failed(0x8007_2EE7)] {
            assert_eq!(what_came(end, true, || true, none), Got::Here);
        }
        // Going on would surprise whoever cancelled it.
        assert_eq!(what_came(Ok(End::Cancelled), true, || true, none), Got::Cancelled);
        assert_eq!(what_came(Ok(End::Cancelled), false, || true, none), Got::Cancelled);
        assert_eq!(what_came(Ok(End::StillAtIt), false, || true, none), Got::StillAtIt);
        assert_eq!(what_came(Ok(End::Completed), false, || true, none), Got::SwitchedOff);
        assert!(other(what_came(Ok(End::Completed), false, || false, none)));

        for code in [0x8007_2EE7, 0x8007_2EFD, 0x8007_2EE2, 0x8007_2EFE, 0x8007_2F30] {
            // Whatever else is wrong, nothing works without a connection.
            for off in [vec![], vec!["wuauserv"]] {
                assert_eq!(what_came(failed(code), false, || true, || off), Got::Failed(Trouble::Offline), "{code:X}");
            }
        }
        for code in [0x8007_0422, 0x8024_0438] {
            let off = Got::Failed(Trouble::UpdatesOff(vec!["BITS"]));
            assert_eq!(what_came(failed(code), false, || true, || vec!["BITS"]), off, "{code:X}");
            assert!(other(what_came(failed(code), false, || true, none)), "{code:X}");
        }
    }

    #[test]
    fn a_failure_is_told_with_its_code() {
        for code in [0x8007_0422_u32, 0x8007_0005, 0x8024_0438] {
            let Trouble::Other(text) = trouble(&HRESULT(code as i32).into(), Vec::new) else { panic!("{code:X}") };
            assert!(text.ends_with(&format!("(error 0x{code:08X})")), "{text}");
        }
        // Windows has no words for many codes of its Store and its updates, nor for one that isn't its own.
        assert_eq!(said(&HRESULT(0xA000_0001_u32 as i32).into()), "Windows didn't say why. (error 0xA0000001)");
        // Without a code there is none to tell.
        assert_eq!(said(&Error::empty()), "Windows didn't say why.");
    }

    #[test]
    fn winget_may_turn_up_a_little_later() {
        let tries = std::cell::Cell::new(0);
        let third = || {
            tries.set(tries.get() + 1);
            tries.get() < 3
        };
        assert!(turns_up(third, Duration::from_mins(1)));
        assert_eq!(tries.get(), 3);
        assert!(turns_up(|| false, Duration::ZERO));
        assert!(!turns_up(|| true, Duration::ZERO));
    }

    #[test]
    fn a_sandbox_gets_it_the_way_a_pc_does() {
        let states = |pretended| -> Vec<i32> {
            let mut states: Vec<i32> =
                (0..20).map(|after| pretended_look(Some(pretended), Duration::from_secs(after)).state).collect();
            states.dedup();
            states
        };
        use app_installer::{ACQUIRING_LICENSE, COMPLETED, DOWNLOADING, ERROR, INSTALLING};
        assert_eq!(states(OLD), [ACQUIRING_LICENSE, DOWNLOADING, INSTALLING, COMPLETED]);
        assert_eq!(states(OFFLINE), [ACQUIRING_LICENSE, ERROR]);
        assert_eq!(states(NOT_TO_BE_HAD), [ACQUIRING_LICENSE, ERROR]);
        let error = pretended_look(Some(OFFLINE), Duration::from_secs(5)).error.into();
        assert_eq!(trouble(&error, Vec::new), Trouble::Offline);
        assert!(pretended_look(Some(OLD), Duration::from_secs(5)).done > 0);
    }
}
