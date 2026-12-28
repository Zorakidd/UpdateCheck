//! Gets winget ready where Windows hasn't yet. winget comes with App Installer, which Microsoft Store only sets up for an
//! account some minutes after its first sign-in. Until then there is no winget to run, though its files are on the PC.
//! Asked for it, Windows does the same within a second or two, for this account alone and without administrator rights.
//! Microsoft describes it at https://learn.microsoft.com/windows/package-manager/winget/.

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use windows::Management::Deployment::{DeploymentOptions, PackageManager, PackageTypes};
use windows::core::{HRESULT, HSTRING, Result as WindowsResult};
use windows_sys::Win32::Foundation::ERROR_TIMEOUT;

use crate::{applog, sandbox, store, system};

/// App Installer's package family, the same on every PC.
const APP_INSTALLER: &str = "Microsoft.DesktopAppInstaller_8wekyb3d8bbwe";

/// App Installer in Microsoft Store, for a PC that doesn't have it, or has one from before winget.
pub const STORE_PAGE: &str = "ms-windows-store://pdp/?ProductId=9NBLGGH4NNS1";

/// How long Windows gets to set App Installer up. It takes a second or two, but may have other apps to see to first.
const TIMEOUT: Duration = Duration::from_mins(2);

/// Microsoft's page about winget, which also says how to get it without the Store.
const ABOUT: &str = "https://learn.microsoft.com/windows/package-manager/winget/";

/// The page of Settings closest to App execution aliases among those with an address Microsoft names, on Windows 10
/// and 11 alike.
const APPS_IN_SETTINGS: &str = "ms-settings:appsfeatures";

/// Under this name a sandbox pretends that winget is `MISSING`, or that Windows can't set it up either, or sets it up
/// without there being a winget to run.
const PRETENDED: &str = "winget";
const MISSING: &str = "missing";
const NOT_TO_BE_HAD: &str = "not to be had";
const SWITCHED_OFF: &str = "switched off";

/// Why there is no winget even after Windows was asked to set it up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// Windows couldn't, or App Installer is from before winget, and there is no Microsoft Store to get it from.
    NoStore,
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
            Missing::NotSetUp => &[STORE_PAGE, ABOUT],
            Missing::SwitchedOff => &[APPS_IN_SETTINGS, ABOUT],
        }
    }
}

/// Whether there is no winget to run yet. A sandbox never runs it, and only says it's missing where that is pretended.
pub fn missing() -> bool {
    if sandbox::on() {
        return sandbox::pretended(PRETENDED)
            .is_some_and(|text| [MISSING, NOT_TO_BE_HAD, SWITCHED_OFF].contains(&text.as_str()));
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
            Some(SWITCHED_OFF) => Ok(()),
            _ => {
                sandbox::pretend(PRETENDED, "here");
                Ok(())
            }
        }
    } else {
        register().map_err(|error| format!("{} (error 0x{:08X})", error.message(), error.code().0 as u32))
    };
    outcome(registered, missing(), brings_winget, store::missing)
}

/// What came of having Windows set App Installer up. If there is a winget by now, nothing else matters. Whether App
/// Installer brings winget and whether there is a Microsoft Store are only looked up if they do.
fn outcome(
    registered: Result<(), String>,
    missing: bool,
    brings_winget: impl FnOnce() -> bool,
    no_store: impl FnOnce() -> bool,
) -> Result<(), Failure> {
    let error = match registered {
        _ if !missing => return Ok(()),
        Ok(()) if brings_winget() => {
            return Err((Missing::SwitchedOff, "App Installer is set up, but there is no winget to run".to_owned()));
        }
        Ok(()) => "App Installer is set up, but is from before winget".to_owned(),
        Err(error) => error,
    };
    Err((if no_store() { Missing::NoStore } else { Missing::NotSetUp }, error))
}

/// Whether the App Installer set up for this account comes with winget, which the first ones didn't. Where that can't
/// be read, it is taken to.
fn brings_winget() -> bool {
    if sandbox::on() {
        return true;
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
fn wait<T>(done: &Receiver<WindowsResult<T>>, timeout: Duration) -> WindowsResult<T> {
    done.recv_timeout(timeout).unwrap_or_else(|_| Err(HRESULT::from_win32(ERROR_TIMEOUT).into()))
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
        let failed = || Err("not found".to_owned());
        for (registered, missing, brings_winget, no_store, expected) in [
            (Ok(()), false, true, false, None),
            // Windows set it up otherwise meanwhile, or just after the time was up.
            (failed(), false, true, false, None),
            // The Store has nothing to do with it once an App Installer with winget is set up.
            (Ok(()), true, true, false, Some((Missing::SwitchedOff, "ms-settings:"))),
            (Ok(()), true, true, true, Some((Missing::SwitchedOff, "ms-settings:"))),
            // One from before winget has to be updated.
            (Ok(()), true, false, false, Some((Missing::NotSetUp, "ms-windows-store:"))),
            (Ok(()), true, false, true, Some((Missing::NoStore, "https://learn.microsoft.com/"))),
            (failed(), true, true, false, Some((Missing::NotSetUp, "ms-windows-store:"))),
            (failed(), true, true, true, Some((Missing::NoStore, "https://learn.microsoft.com/"))),
        ] {
            let why = outcome(registered, missing, || brings_winget, || no_store).err().map(|(why, _)| why);
            assert_eq!(why, expected.map(|(why, _)| why));
            if let Some((why, first)) = expected {
                assert!(why.ways_on()[0].starts_with(first), "{why:?}");
                // Whatever stands in the way of the first, Microsoft's page is there too.
                assert_eq!(why.ways_on().last(), Some(&ABOUT), "{why:?}");
            }
        }
    }
}
