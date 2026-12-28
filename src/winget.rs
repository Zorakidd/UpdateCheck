//! Gets winget ready where Windows hasn't yet. winget comes with App Installer, which Microsoft Store only sets up for an
//! account some minutes after its first sign-in. Until then there is no winget to run, though its files are on the PC.
//! Asked for it, Windows does the same within a second or two, for this account alone and without administrator rights.
//! Microsoft describes it at https://learn.microsoft.com/windows/package-manager/winget/.

use windows::Management::Deployment::{DeploymentOptions, PackageManager};
use windows::core::HSTRING;

use crate::{sandbox, system};

/// App Installer's package family, the same on every PC.
const APP_INSTALLER: &str = "Microsoft.DesktopAppInstaller_8wekyb3d8bbwe";

/// App Installer in Microsoft Store, for a PC that doesn't have it, or has one from before winget.
pub const STORE_PAGE: &str = "ms-windows-store://pdp/?ProductId=9NBLGGH4NNS1";

/// Under this name a sandbox pretends that winget is `MISSING`, or that Windows can't set it up either.
const PRETENDED: &str = "winget";
const MISSING: &str = "missing";
const NOT_TO_BE_HAD: &str = "not to be had";

/// Whether there is no winget to run yet. A sandbox never runs it, and only says it's missing where that is pretended.
pub fn missing() -> bool {
    if sandbox::on() {
        return sandbox::pretended(PRETENDED).is_some_and(|text| text == MISSING || text == NOT_TO_BE_HAD);
    }
    system::winget().is_none()
}

/// Has Windows set winget up for this account, and waits until that is done.
pub fn set_up() -> Result<(), String> {
    if sandbox::on() {
        // Long enough to see that the window says so meanwhile.
        std::thread::sleep(std::time::Duration::from_secs(2));
        if sandbox::pretended(PRETENDED).is_some_and(|text| text == NOT_TO_BE_HAD) {
            return Err("it is pretended not to be had".to_owned());
        }
        sandbox::pretend(PRETENDED, "here");
        return Ok(());
    }
    register().map_err(|error| format!("{} (error 0x{:08X})", error.message(), error.code().0 as u32))?;
    if missing() { Err("App Installer is set up, but has no winget".to_owned()) } else { Ok(()) }
}

fn register() -> windows::core::Result<()> {
    let family = HSTRING::from(APP_INSTALLER);
    let operation = PackageManager::new()?.RegisterPackageByFamilyNameAndOptionalPackagesAsync(
        &family,
        None,
        DeploymentOptions::None,
        None,
        None,
    )?;
    let result = operation.join()?;
    operation.ErrorCode()?.ok()?;
    result.ExtendedErrorCode()?.ok()
}
