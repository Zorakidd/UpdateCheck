//! Whether there is a Microsoft Store, which some versions of Windows come without, and its own settings. It keeps them
//! in its app data, which Windows lets the user's other programs read and write. A setting that isn't there is as the
//! Store comes, turned on.

use std::io;

use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Management::Core::ApplicationDataManager;
use windows::Management::Deployment::{PackageManager, PackageTypes};
use windows::Storage::{ApplicationData, ApplicationDataContainer, ApplicationDataCreateDisposition};
use windows::core::{HRESULT, HSTRING, Interface};
use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;

use crate::{applog, sandbox};

const FAMILY: &str = "Microsoft.WindowsStore_8wekyb3d8bbwe";

/// The first version, by its first number, of the Store that Windows 11 came with and Windows 10 gets as an update.
const CURRENT: u16 = 22000;

/// Which Microsoft Store an account has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edition {
    Missing,
    /// The one Windows 10 comes with. It has to update itself before it shows any app.
    Old,
    Current,
}

/// Which one this account has. It is only `Missing` for sure: where Windows can't say, it is taken to be there. A
/// sandbox can pretend that "store" is "missing" or "old". Asks Windows, so not for the window's thread.
pub fn edition() -> Edition {
    match sandbox::pretended("store").as_deref() {
        Some("missing") => return Edition::Missing,
        Some("old") => return Edition::Old,
        _ => {}
    }
    match version() {
        Ok(None) => Edition::Missing,
        Ok(Some(..CURRENT)) => Edition::Old,
        Ok(Some(_)) => Edition::Current,
        Err(error) => {
            applog::warning("store", format!("Couldn't find out whether there is a Microsoft Store: {error}"));
            Edition::Current
        }
    }
}

/// Whether this account has no Microsoft Store, as `edition` finds it.
pub fn missing() -> bool {
    edition() == Edition::Missing
}

/// Whether a step's action opens a page of the Microsoft Store.
pub fn opened_by(action: &str) -> bool {
    action.trim().trim_matches('"').to_ascii_lowercase().starts_with("ms-windows-store:")
}

/// The first number of the version of the Store this account has, None without one.
fn version() -> windows::core::Result<Option<u16>> {
    let packages = PackageManager::new()?.FindPackagesByUserSecurityIdPackageFamilyNameWithPackageTypes(
        &HSTRING::new(),
        &HSTRING::from(FAMILY),
        PackageTypes::Main,
    )?;
    packages.into_iter().next().map(|package| Ok(package.Id()?.Version()?.Major)).transpose()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    /// Video autoplay.
    Autoplay,
    /// Personalized experiences.
    Personalization,
}

impl Setting {
    pub const ALL: [Setting; 2] = [Setting::Autoplay, Setting::Personalization];

    /// What the Store calls it, and so do the list of changes and a sandbox.
    pub fn name(self) -> &'static str {
        match self {
            Setting::Autoplay => "VideoAutoplay",
            Setting::Personalization => "PersonalizationEnabled",
        }
    }

    pub fn from_name(name: &str) -> Option<Setting> {
        Setting::ALL.into_iter().find(|setting| setting.name() == name)
    }

    /// The group the Store files it in, None for the ones it keeps outside of any.
    fn container(self) -> Option<&'static str> {
        match self {
            Setting::Autoplay => None,
            Setting::Personalization => Some("PersistentSettings"),
        }
    }
}

/// Whether both are off. None without the Store, or where its app data can't be read.
pub fn all_off() -> Option<bool> {
    let mut off = true;
    for setting in Setting::ALL {
        off &= value(setting).ok()? == Some(false);
    }
    Some(off)
}

/// What the setting is now, with None inside where the Store has written none.
pub fn value(setting: Setting) -> io::Result<Option<bool>> {
    if let Some(text) = sandbox::pretended(setting.name()) {
        return Ok(text.parse().ok());
    }
    read(setting).map_err(|error| {
        // Without the Store there is nothing to read, which is no fault.
        if error.code() != HRESULT::from_win32(ERROR_FILE_NOT_FOUND) {
            applog::warning("store", format!("Couldn't read {}: {error}", setting.name()));
        }
        error.into()
    })
}

/// Sets it, or with None takes away what is there, and looks whether that is how it is now.
pub fn set(setting: Setting, to: Option<bool>) -> io::Result<()> {
    if sandbox::on() {
        sandbox::pretend(setting.name(), &to.map_or_else(|| "none".to_owned(), |on| on.to_string()));
        return Ok(());
    }
    // No test may change this PC's Store.
    if cfg!(test) {
        return Err(io::Error::other("not in a test"));
    }
    write(setting, to)?;
    if read(setting)? == to { Ok(()) } else { Err(io::Error::other("the Microsoft Store kept its setting")) }
}

fn read(setting: Setting) -> windows::core::Result<Option<bool>> {
    let data = store_data()?;
    let mut place = data.LocalSettings()?;
    if let Some(name) = setting.container().map(HSTRING::from) {
        let groups = place.Containers()?;
        if !groups.HasKey(&name)? {
            return Ok(None);
        }
        place = groups.Lookup(&name)?;
    }
    let (values, name) = (place.Values()?, HSTRING::from(setting.name()));
    if !values.HasKey(&name)? {
        return Ok(None);
    }
    values.Lookup(&name)?.cast::<IPropertyValue>()?.GetBoolean().map(Some)
}

fn write(setting: Setting, to: Option<bool>) -> windows::core::Result<()> {
    let data = store_data()?;
    let mut place: ApplicationDataContainer = data.LocalSettings()?;
    if let Some(name) = setting.container() {
        place = place.CreateContainer(&HSTRING::from(name), ApplicationDataCreateDisposition::Always)?;
    }
    let (values, name) = (place.Values()?, HSTRING::from(setting.name()));
    match to {
        Some(on) => values.Insert(&name, &PropertyValue::CreateBoolean(on)?).map(|_| ()),
        None if values.HasKey(&name)? => values.Remove(&name),
        None => Ok(()),
    }
}

fn store_data() -> windows::core::Result<ApplicationData> {
    ApplicationDataManager::CreateForPackageFamily(&HSTRING::from(FAMILY))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_is_found_again_by_its_name() {
        for setting in Setting::ALL {
            assert_eq!(Setting::from_name(setting.name()), Some(setting));
        }
        assert_eq!(Setting::from_name("Others"), None);
    }

    #[test]
    fn steps_that_open_the_store_are_told_from_others() {
        for action in ["ms-windows-store://downloadsandupdates", " \"MS-Windows-Store://home\" "] {
            assert!(opened_by(action), "{action}");
        }
        for action in ["", "winget upgrade --all", "ms-settings:windowsupdate", "https://apps.microsoft.com"] {
            assert!(!opened_by(action), "{action}");
        }
    }

    /// Reads this PC's, which changes nothing: cargo nextest run --run-ignored only look_at_this_pcs_store --no-capture
    #[test]
    #[ignore]
    fn look_at_this_pcs_store() {
        let started = std::time::Instant::now();
        println!("{:?}, version {:?} in {:?}", edition(), version(), started.elapsed());
        for setting in Setting::ALL {
            let started = std::time::Instant::now();
            println!("{} {:?} in {:?}", setting.name(), read(setting), started.elapsed());
        }
    }
}
