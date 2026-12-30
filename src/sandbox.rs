//! Trying the window out without touching the PC, in debug builds only. With `UPDATE_CHECK_SANDBOX` naming a
//! folder, everything the app writes under HKEY_CURRENT_USER goes into a registry file of that folder's own,
//! nothing runs as administrator or opens another window, no app is updated or removed, and the temp folder is the
//! sandbox's own. A release build never looks at the variable.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_OPTION_NON_VOLATILE, RegCloseKey, RegCreateKeyExW, RegLoadAppKeyW,
    RegOverridePredefKey, RegSetValueExW,
};

use crate::system;

static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// What the app reads and may change, copied into a new sandbox so the window shows what it would on this PC.
const COPIED: [&str; 23] = [
    r"Software\Microsoft\Windows\CurrentVersion\Run",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize",
    r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
    r"Software\Microsoft\Windows\CurrentVersion\SearchSettings",
    r"Software\Microsoft\Windows\CurrentVersion\Search",
    r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo",
    r"Software\Microsoft\Windows\CurrentVersion\Privacy",
    r"Software\Microsoft\Windows\CurrentVersion\CDP",
    r"Software\Microsoft\Windows\CurrentVersion\CrossDeviceResume",
    r"Software\Microsoft\Windows\CurrentVersion\Feeds",
    r"Software\Microsoft\InputPersonalization",
    r"Software\Microsoft\Personalization\Settings",
    r"Software\Microsoft\Siuf",
    r"Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy",
    r"Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement",
    r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\Windows.SystemToast.Suggested",
    r"Control Panel\International\User Profile",
    crate::night_light::KEY,
    crate::sticky_keys::KEYS[0],
    crate::sticky_keys::KEYS[1],
    crate::sticky_keys::KEYS[2],
];

/// The sandbox's folder while there is one.
pub fn folder() -> Option<&'static Path> {
    if system::is_release() { None } else { FOLDER.get().map(PathBuf::as_path) }
}

/// Whether nothing on the PC may be changed.
pub fn on() -> bool {
    folder().is_some()
}

/// Where a sandbox keeps what would have been set for the whole PC.
const PRETENDED: &str = r"Software\UpdateCheck-sandbox";

/// What something of the whole PC would be set to by now, if it was changed in this sandbox.
pub fn pretended(name: &str) -> Option<String> {
    on().then(|| system::reg_string(system::Hive::CurrentUser, PRETENDED, name)).flatten()
}

/// Writes down what something of the whole PC would have been set to.
pub fn pretend(name: &str, text: &str) {
    let _ = system::create_reg_string(system::Hive::CurrentUser, PRETENDED, name, text);
}

/// Moves into the sandbox if one is asked for, before anything reads the registry. Without its own registry the
/// app stops here rather than going on with the real one.
pub fn enter() {
    if system::is_release() {
        return;
    }
    let Some(folder) = std::env::var_os("UPDATE_CHECK_SANDBOX").filter(|folder| !folder.is_empty()) else { return };
    let folder = PathBuf::from(folder);
    std::fs::create_dir_all(&folder).expect("the sandbox's folder");
    override_registry(&folder.join("registry.dat"));
    let temp = folder.join("Temp");
    std::fs::create_dir_all(&temp).expect("the sandbox's temp folder");
    for name in ["TEMP", "TMP"] {
        // SAFETY: `main` calls this first, before there is another thread that could read the environment.
        unsafe { std::env::set_var(name, &temp) };
    }
    FOLDER.set(folder).expect("only one sandbox");
}

fn override_registry(file: &Path) {
    let new = !file.exists();
    let mut root: HKEY = std::ptr::null_mut();
    // SAFETY: The file's name ends with a zero and outlives the call, and `root` is a local out-parameter.
    let status = unsafe { RegLoadAppKeyW(system::wide(file).as_ptr(), &mut root, KEY_ALL_ACCESS, 0, 0) };
    assert!(status == 0, "the sandbox's registry: {}", system::error_text(status));
    if new {
        COPIED.iter().for_each(|key| copy(key, root));
    }
    // SAFETY: `root` is an open key, which stays open for as long as the app runs.
    let status = unsafe { RegOverridePredefKey(HKEY_CURRENT_USER, root) };
    assert!(status == 0, "the sandbox's registry: {}", system::error_text(status));
}

/// Copies a key of the real HKEY_CURRENT_USER below `root`, value by value: RegCopyTreeW also copies who may
/// change a key, which such a registry file doesn't take. One that isn't there is left out.
fn copy(key: &str, root: HKEY) {
    let name = system::wide(key);
    let mut to: HKEY = std::ptr::null_mut();
    let values = system::reg_value_names(system::Hive::CurrentUser, key);
    let keys = system::reg_subkeys(system::Hive::CurrentUser, key);
    if values.is_empty() && keys.is_empty() {
        return;
    }
    // SAFETY: The name ends with a zero and outlives the call, `root` is open, and `to` is a local out-parameter.
    let status = unsafe {
        RegCreateKeyExW(
            root,
            name.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_ALL_ACCESS,
            std::ptr::null(),
            &mut to,
            std::ptr::null_mut(),
        )
    };
    assert!(status == 0, "copying {key} into the sandbox: {}", system::error_text(status));
    for value in values {
        let Some(data) = system::reg_data(system::Hive::CurrentUser, key, &value) else { continue };
        let name = system::wide(&value);
        // SAFETY: `to` is open, and the name, which ends with a zero, and the data outlive the call.
        unsafe { RegSetValueExW(to, name.as_ptr(), 0, data.kind, data.bytes.as_ptr(), data.bytes.len() as u32) };
    }
    // SAFETY: `to` was opened above and isn't used after this.
    unsafe { RegCloseKey(to) };
    keys.iter().for_each(|below| copy(&format!(r"{key}\{below}"), root));
}
