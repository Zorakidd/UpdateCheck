//! The keyboard shortcuts for Sticky Keys, Filter Keys and Toggle Keys: pressing Shift five times, or holding the
//! right Shift or Num Lock for a few seconds, asks to turn them on, which gets in the way of games and fast typing.
//! Settings turns them off under Accessibility > Keyboard. Whoever uses one of the three keeps its shortcut.

use windows_sys::Win32::UI::Accessibility::{FILTERKEYS, SKF_HOTKEYACTIVE, SKF_STICKYKEYSON, STICKYKEYS, TOGGLEKEYS};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETFILTERKEYS, SPI_GETSTICKYKEYS, SPI_GETTOGGLEKEYS, SPI_SETFILTERKEYS, SPI_SETSTICKYKEYS, SPI_SETTOGGLEKEYS,
    SYSTEM_PARAMETERS_INFO_ACTION, SystemParametersInfoW,
};

use crate::changes::Set;
use crate::system::{self, Hive, RegData};
use crate::{applog, sandbox};

/// One of the three.
struct Aid {
    name: &'static str,
    key: &'static str,
    /// What Windows takes missing flags for, and what new accounts get: the shortcut is on.
    default: u32,
    get: SYSTEM_PARAMETERS_INFO_ACTION,
    set: SYSTEM_PARAMETERS_INFO_ACTION,
    /// Of the structure both actions take.
    size: usize,
}

pub const KEYS: [&str; 3] = [
    r"Control Panel\Accessibility\StickyKeys",
    r"Control Panel\Accessibility\Keyboard Response",
    r"Control Panel\Accessibility\ToggleKeys",
];

const AIDS: [Aid; 3] = [
    Aid {
        name: "Sticky Keys",
        key: KEYS[0],
        default: 510,
        get: SPI_GETSTICKYKEYS,
        set: SPI_SETSTICKYKEYS,
        size: size_of::<STICKYKEYS>(),
    },
    Aid {
        name: "Filter Keys",
        key: KEYS[1],
        default: 126,
        get: SPI_GETFILTERKEYS,
        set: SPI_SETFILTERKEYS,
        size: size_of::<FILTERKEYS>(),
    },
    Aid {
        name: "Toggle Keys",
        key: KEYS[2],
        default: 62,
        get: SPI_GETTOGGLEKEYS,
        set: SPI_SETTOGGLEKEYS,
        size: size_of::<TOGGLEKEYS>(),
    },
];

/// All switches of one of them in one number, which Windows keeps as text.
const FLAGS: &str = "Flags";
/// These two mean the same for all three.
const IN_USE: u32 = SKF_STICKYKEYSON;
const SHORTCUT: u32 = SKF_HOTKEYACTIVE;

/// Whether the shortcuts are off. None while all three are in use, or where the numbers can't be read.
pub fn shortcuts_off() -> Option<bool> {
    all_off(AIDS.iter().map(|aid| shortcut_off(flags(aid.key, aid.default)?)))
}

fn all_off(each: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    each.flatten().reduce(|all, off| all && off)
}

fn shortcut_off(flags: u32) -> Option<bool> {
    (flags & IN_USE == 0).then_some(flags & SHORTCUT == 0)
}

fn flags(key: &str, default: u32) -> Option<u32> {
    system::reg_string(Hive::CurrentUser, key, FLAGS).map_or(Some(default), |text| text.parse().ok())
}

/// What turns off the shortcuts that are on, and leaves the other switches as they are.
pub fn without_shortcuts() -> Vec<Set> {
    AIDS.iter().filter_map(|aid| without_shortcut(aid.key, aid.default)).collect()
}

fn without_shortcut(key: &str, default: u32) -> Option<Set> {
    let flags = flags(key, default).filter(|flags| shortcut_off(*flags) == Some(false))? & !SHORTCUT;
    Some(Set { key: key.to_owned(), value: FLAGS.to_owned(), to: Some(RegData::text(&flags.to_string())) })
}

/// Has Windows go by the shortcuts' switches now rather than from the next sign-in on. A sandbox has its own registry,
/// but no keyboard of its own, so there it does nothing.
pub fn apply() {
    if sandbox::on() {
        return;
    }
    for aid in &AIDS {
        let Some(wanted) = flags(aid.key, aid.default) else { continue };
        let mut now = [0; WORDS];
        let done = parameters(aid.get, aid.size, &mut now) && {
            now[1] = now[1] & !SHORTCUT | wanted & SHORTCUT;
            parameters(aid.set, aid.size, &mut now)
        };
        if !done {
            let error = std::io::Error::last_os_error();
            applog::warning("setup", format!("The shortcut for {} changes with the next sign-in: {error}", aid.name));
        }
    }
}

/// What the largest of the three structures takes. All are made of 32-bit numbers alone, first their own size and
/// then the flags.
const WORDS: usize = size_of::<FILTERKEYS>() / size_of::<u32>();
const _: () = assert!(size_of::<STICKYKEYS>() <= WORDS * 4 && size_of::<TOGGLEKEYS>() <= WORDS * 4);

fn parameters(action: SYSTEM_PARAMETERS_INFO_ACTION, size: usize, keys: &mut [u32; WORDS]) -> bool {
    let size = size as u32;
    keys[0] = size;
    // SAFETY: Each action takes the structure whose size `AIDS` gives with it. `keys` has room for the largest one,
    // is aligned as they are, says the size at its start, and outlives the call.
    unsafe { SystemParametersInfoW(action, size, keys.as_mut_ptr().cast(), 0) != 0 }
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
        for (before, default) in [(Some("510"), 510), (None, 510), (None, 126), (Some("62"), 62)] {
            if let Some(text) = before {
                system::create_reg_string(Hive::CurrentUser, &key, FLAGS, text).unwrap();
            }
            let was = system::reg_data(Hive::CurrentUser, &key, FLAGS);
            assert_eq!(flags(&key, default), Some(default));
            changes::all(journal.set("", "", &[without_shortcut(&key, default).unwrap()])).unwrap();
            assert_eq!(flags(&key, default), Some(default - 4), "{before:?}");
            // Once off, there is nothing left to change.
            assert!(without_shortcut(&key, default).is_none());
            journal.undo(&journal.list().unwrap()[0]).unwrap();
            assert_eq!(system::reg_data(Hive::CurrentUser, &key, FLAGS), was);
            system::delete_reg_value(Hive::CurrentUser, &key, FLAGS).ok();
        }
        // Text as Windows writes it, the ending zero included.
        assert_eq!(RegData::text("506").bytes, b"5\x000\x006\x00\0\0");
        system::create_reg_string(Hive::CurrentUser, &key, FLAGS, "none").unwrap();
        assert!(flags(&key, 510).is_none() && without_shortcut(&key, 510).is_none());
    }

    #[test]
    fn what_is_in_use_keeps_its_shortcut() {
        for aid in &AIDS {
            assert_eq!(shortcut_off(aid.default), Some(false), "{}", aid.name);
            assert_eq!(shortcut_off(aid.default & !SHORTCUT), Some(true), "{}", aid.name);
            assert_eq!(shortcut_off(aid.default | IN_USE), None, "{}", aid.name);
        }
        let key = system::TestKey::new("sticky-keys-in-use");
        system::create_reg_string(Hive::CurrentUser, &key, FLAGS, "511").unwrap();
        assert!(without_shortcut(&key, 510).is_none());
        // The others decide whether anything is left to turn off.
        assert_eq!(all_off([None, Some(true), Some(true)].into_iter()), Some(true));
        assert_eq!(all_off([None, Some(true), Some(false)].into_iter()), Some(false));
        assert_eq!(all_off([None, None, None].into_iter()), None);
    }

    /// Asks only how it is now. Windows refuses a structure of the wrong size.
    #[test]
    fn windows_takes_each_structure() {
        for aid in &AIDS {
            let mut now = [0; WORDS];
            assert!(parameters(aid.get, aid.size, &mut now), "{}", aid.name);
            assert_ne!(now[1], 0, "{}", aid.name);
        }
    }
}
