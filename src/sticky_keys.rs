//! The keyboard shortcut for Sticky Keys: pressing Shift five times asks to turn them on, which gets in the way of
//! games and fast typing. Settings turns it off under Accessibility > Keyboard. Whoever uses Sticky Keys isn't
//! asked.

use windows_sys::Win32::UI::Accessibility::{SKF_HOTKEYACTIVE, SKF_STICKYKEYSON, STICKYKEYS};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETSTICKYKEYS, SPI_SETSTICKYKEYS, SYSTEM_PARAMETERS_INFO_ACTION, SystemParametersInfoW,
};

use crate::changes::Set;
use crate::system::{self, Hive, RegData};
use crate::{applog, sandbox};

pub const KEY: &str = r"Control Panel\Accessibility\StickyKeys";
/// All switches of Sticky Keys in one number, which Windows keeps as text.
const FLAGS: &str = "Flags";
/// What Windows takes a missing one for, and what new accounts get: the shortcut is on.
const DEFAULT: u32 = 510;

/// Whether the shortcut is off. None while Sticky Keys are on, and where the number can't be read.
pub fn shortcut_off() -> Option<bool> {
    shortcut_off_in(flags(KEY)?)
}

fn shortcut_off_in(flags: u32) -> Option<bool> {
    (flags & SKF_STICKYKEYSON == 0).then_some(flags & SKF_HOTKEYACTIVE == 0)
}

fn flags(key: &str) -> Option<u32> {
    system::reg_string(Hive::CurrentUser, key, FLAGS).map_or(Some(DEFAULT), |text| text.parse().ok())
}

/// What turns the shortcut off and leaves the other switches as they are.
pub fn without_shortcut() -> Option<Set> {
    without_shortcut_in(KEY)
}

fn without_shortcut_in(key: &str) -> Option<Set> {
    let flags = flags(key)? & !SKF_HOTKEYACTIVE;
    Some(Set { key: key.to_owned(), value: FLAGS.to_owned(), to: Some(RegData::text(&flags.to_string())) })
}

/// Has Windows go by the shortcut's switch now rather than from the next sign-in on. A sandbox has its own registry,
/// but no keyboard of its own, so there it does nothing.
pub fn apply() {
    let Some(wanted) = flags(KEY).filter(|_| !sandbox::on()) else { return };
    let mut now = STICKYKEYS { cbSize: size_of::<STICKYKEYS>() as u32, dwFlags: 0 };
    let done = parameters(SPI_GETSTICKYKEYS, &mut now) && {
        now.dwFlags = now.dwFlags & !SKF_HOTKEYACTIVE | wanted & SKF_HOTKEYACTIVE;
        parameters(SPI_SETSTICKYKEYS, &mut now)
    };
    if !done {
        let error = std::io::Error::last_os_error();
        applog::warning("setup", format!("The shortcut for Sticky Keys changes with the next sign-in: {error}"));
    }
}

fn parameters(action: SYSTEM_PARAMETERS_INFO_ACTION, keys: &mut STICKYKEYS) -> bool {
    // SAFETY: Both actions take a STICKYKEYS that says its own size, and `keys` is one that outlives the call.
    unsafe { SystemParametersInfoW(action, keys.cbSize, std::ptr::from_mut(keys).cast(), 0) != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::{self, Journal};

    #[test]
    fn only_the_shortcut_is_turned_off_and_comes_back() {
        let key = system::TestKey::new("sticky-keys");
        let journal = Journal(crate::state::tests::temp_dir("sticky-keys").join("changes.json"));
        // As on a new account, whose number is there, and on one without it.
        for before in [Some("510"), None, Some("62")] {
            if let Some(text) = before {
                system::create_reg_string(Hive::CurrentUser, &key, FLAGS, text).unwrap();
            }
            let was = system::reg_data(Hive::CurrentUser, &key, FLAGS);
            let on = flags(&key).unwrap();
            assert_eq!(shortcut_off_in(on), Some(false));
            changes::all(journal.set("", "", &[without_shortcut_in(&key).unwrap()])).unwrap();
            assert_eq!(flags(&key), Some(on - 4), "{before:?}");
            assert_eq!(shortcut_off_in(on - 4), Some(true));
            journal.undo(&journal.list().unwrap()[0]).unwrap();
            assert_eq!(system::reg_data(Hive::CurrentUser, &key, FLAGS), was);
            system::delete_reg_value(Hive::CurrentUser, &key, FLAGS).ok();
        }
        // Text as Windows writes it, the ending zero included.
        assert_eq!(RegData::text("506").bytes, b"5\x000\x006\x00\0\0");
        system::create_reg_string(Hive::CurrentUser, &key, FLAGS, "none").unwrap();
        assert!(flags(&key).is_none() && without_shortcut_in(&key).is_none());
    }

    #[test]
    fn sticky_keys_in_use_are_left_alone() {
        assert_eq!(shortcut_off_in(DEFAULT | SKF_STICKYKEYSON), None);
        assert_eq!(shortcut_off_in(506 | SKF_STICKYKEYSON), None);
        assert_eq!((shortcut_off_in(DEFAULT), shortcut_off_in(506)), (Some(false), Some(true)));
    }
}
