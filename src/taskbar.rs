//! How the taskbar of Windows 11 behaves, which is a matter of taste: what Settings has under Personalization >
//! Taskbar, and End task under System > Advanced. Each is made with the values Settings writes, never a policy.
//! Widgets are left out, as Windows keeps their value from other programs, and so are the place and size of the
//! taskbar, which not every PC of the same version can change yet.

use crate::changes::{self, Set};
use crate::system::{self, Hive};

const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
/// Where Settings files End task.
pub const DEVELOPER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\TaskbarDeveloperSettings";
/// The first build that has a button for each window, and End task: Windows 11, version 23H2.
const VERSION_23H2: u32 = 22631;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behavior {
    Left,
    Names,
    Displays,
    Badges,
    Flashing,
    EndTask,
}

/// What Windows files a behavior under.
struct Filed {
    key: &'static str,
    /// The first one says how it is.
    values: &'static [&'static str],
    on: u32,
    off: u32,
    /// Whether it is on where there is no value yet.
    at_first: bool,
}

impl Behavior {
    const ALL: [Behavior; 6] =
        [Behavior::Left, Behavior::Names, Behavior::Displays, Behavior::Badges, Behavior::Flashing, Behavior::EndTask];

    pub fn name(self) -> &'static str {
        match self {
            Behavior::Left => "Icons on the left",
            Behavior::Names => "A button for each window",
            Behavior::Displays => "Taskbar on every display",
            Behavior::Badges => "Numbers on icons",
            Behavior::Flashing => "Flashing icons",
            Behavior::EndTask => "End task on right-click",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Behavior::Left => "Instead of in the middle.",
            Behavior::Names => "With its name, instead of one icon for each app.",
            Behavior::Displays => "Instead of only on the main one.",
            Behavior::Badges => "Such as how many messages you haven't read.",
            Behavior::Flashing => "When an app wants your attention.",
            Behavior::EndTask => "Ends an app that hangs. What you haven't saved in it is lost.",
        }
    }

    fn filed(self) -> Filed {
        let filed = |values, on, off, at_first| Filed { key: ADVANCED, values, on, off, at_first };
        match self {
            // 0 is left, 1 the middle.
            Behavior::Left => filed(&["TaskbarAl"], 0, 1, false),
            // 0 always combines the windows of an app, 1 does once the taskbar is full, and 2 never does. The second
            // value is for the other displays.
            Behavior::Names => filed(&["TaskbarGlomLevel", "MMTaskbarGlomLevel"], 2, 0, false),
            Behavior::Displays => filed(&["MMTaskbarEnabled"], 1, 0, true),
            Behavior::Badges => filed(&["TaskbarBadges"], 1, 0, true),
            Behavior::Flashing => filed(&["TaskbarFlashing"], 1, 0, true),
            Behavior::EndTask => Filed { key: DEVELOPER, ..filed(&["TaskbarEndTask"], 1, 0, false) },
        }
    }

    fn is_on(self, read: impl Fn(&str, &str) -> Option<u32>) -> bool {
        let filed = self.filed();
        filed.values.first().and_then(|name| read(filed.key, name)).map_or(filed.at_first, |data| data == filed.on)
    }

    /// Whether this PC's taskbar does it now.
    pub fn now(self) -> bool {
        self.is_on(|key, name| system::reg_dword(Hive::CurrentUser, key, name))
    }

    fn sets(self, on: bool) -> impl Iterator<Item = Set> {
        let filed = self.filed();
        filed.values.iter().map(move |name| Set::dword(filed.key, name, if on { filed.on } else { filed.off }))
    }
}

/// What this PC's taskbar can do, and whether it does now. Nothing before Windows 11, whose Settings has other choices.
pub fn look(displays: usize) -> Vec<(Behavior, bool)> {
    let build = system::windows_build().unwrap_or(0);
    offered(build, displays).map(|behavior| (behavior, behavior.now())).collect()
}

fn offered(build: u32, displays: usize) -> impl Iterator<Item = Behavior> {
    Behavior::ALL.into_iter().filter(move |behavior| match behavior {
        Behavior::Names | Behavior::EndTask => build >= VERSION_23H2,
        Behavior::Displays => build >= system::WINDOWS_11 && displays > 1,
        Behavior::Left | Behavior::Badges | Behavior::Flashing => build >= system::WINDOWS_11,
    })
}

/// Has the taskbar behave as `wanted`, given how it was. What stays the same isn't touched, so that a choice only
/// Settings has, such as combining once the taskbar is full, stays too.
pub fn set(before: &[(Behavior, bool)], wanted: &[bool]) -> Result<(), String> {
    let (sets, detail) = plan(before, wanted);
    if sets.is_empty() {
        return Ok(());
    }
    changes::all(changes::journal().set("Changed the taskbar", &detail, &sets)).map_err(|error| error.to_string())?;
    crate::setup::announce_values(sets.iter().map(|set| (set.key.as_str(), set.value.as_str())));
    Ok(())
}

/// The values to write, and what that does, in words.
fn plan(before: &[(Behavior, bool)], wanted: &[bool]) -> (Vec<Set>, String) {
    let changed = || before.iter().zip(wanted).filter(|((_, was), on)| was != *on).map(|((what, _), on)| (*what, *on));
    let words: Vec<String> =
        changed().map(|(what, on)| format!("{}: {}.", what.name(), if on { "on" } else { "off" })).collect();
    (changed().flat_map(|(what, on)| what.sets(on)).collect(), words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::RegData;

    #[test]
    fn a_missing_value_is_what_windows_starts_with() {
        let on: Vec<Behavior> = Behavior::ALL.into_iter().filter(|what| what.is_on(|_, _| None)).collect();
        assert_eq!(on, [Behavior::Displays, Behavior::Badges, Behavior::Flashing]);
        // Combining once the taskbar is full isn't a button for each window.
        assert!(!Behavior::Names.is_on(|_, _| Some(1)) && Behavior::Names.is_on(|_, _| Some(2)));
        assert!(Behavior::Left.is_on(|_, _| Some(0)) && !Behavior::Left.is_on(|_, _| Some(1)));
    }

    #[test]
    fn what_is_written_reads_back() {
        for what in Behavior::ALL {
            for on in [true, false] {
                let sets: Vec<Set> = what.sets(on).collect();
                let read = |key: &str, name: &str| {
                    let set = sets.iter().find(|set| set.key == key && set.value == name)?;
                    (0..=2).find(|data| set.to == Some(RegData::dword(*data)))
                };
                assert_eq!(what.is_on(read), on, "{what:?}");
            }
        }
    }

    #[test]
    fn only_what_changes_is_written() {
        let before = [(Behavior::Left, false), (Behavior::Names, false), (Behavior::Badges, true)];
        assert!(plan(&before, &[false, false, true]).0.is_empty());
        let (sets, words) = plan(&before, &[false, true, false]);
        let names: Vec<&str> = sets.iter().map(|set| set.value.as_str()).collect();
        assert_eq!(names, ["TaskbarGlomLevel", "MMTaskbarGlomLevel", "TaskbarBadges"]);
        assert_eq!(words, "A button for each window: on. Numbers on icons: off.");
    }

    #[test]
    fn a_pc_is_offered_what_its_windows_can_do() {
        assert_eq!(offered(19045, 2).count(), 0);
        assert!(!offered(22621, 2).any(|what| matches!(what, Behavior::Names | Behavior::EndTask)));
        assert!(!offered(26300, 1).any(|what| what == Behavior::Displays));
        assert_eq!(offered(26300, 2).count(), Behavior::ALL.len());
    }
}
