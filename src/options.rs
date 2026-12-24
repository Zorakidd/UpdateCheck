//! Switches of Windows' own Settings the Privacy page offers. Each writes the values Settings writes itself, never
//! a policy, which would lock the switch there.

use crate::changes::{self, Journal, Set};
use crate::system::{self, Hive, RegData};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{applog, apps};

/// A value under HKEY_CURRENT_USER: what it is when the switch is off, and when it is on. `None` is no value.
struct Value {
    key: &'static str,
    value: &'static str,
    off: u32,
    on: Option<u32>,
}

const fn value(key: &'static str, value: &'static str, off: u32, on: Option<u32>) -> Value {
    Value { key, value, off, on }
}

/// Which of a switch's values say whether it is on.
#[derive(Clone, Copy)]
enum Decides {
    /// All of them: it is off once each has the value that turns it off.
    All,
    /// The first alone, whatever the others say.
    First,
    /// Any of them: one that turns it off is enough. For what Windows keeps in different places by version and
    /// country.
    Any,
}

struct Switch {
    id: &'static str,
    name: &'static str,
    about: &'static str,
    happens: &'static str,
    gain: &'static str,
    cost: &'static str,
    /// Where Windows' own Settings has it.
    place: &'static str,
    values: &'static [Value],
    decides: Decides,
    /// Whether Windows has it on where none of the values is there.
    on_by_default: bool,
}

const EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const TYPING: &str = r"Software\Microsoft\InputPersonalization";
const FEEDBACK: &str = r"Software\Microsoft\Siuf\Rules";
const SEARCH: &str = r"Software\Microsoft\Windows\CurrentVersion\SearchSettings";

const SWITCHES: [Switch; 6] = [
    // Microsoft names these values in "Manage connections from Windows operating system components".
    Switch {
        id: "typing",
        name: "Learning from what you type and write",
        about: "Windows collects words you type, write by hand and have among your contacts in a personal dictionary.",
        happens: "Windows stops collecting your words in the personal dictionary.",
        gain: "What you type stays between you and the app you type it in.",
        cost: "Suggestions while typing and handwriting recognition no longer know your own words, such as names.",
        place: "Privacy & security > Inking & typing personalization",
        values: &[
            value(TYPING, "RestrictImplicitTextCollection", 1, Some(0)),
            value(TYPING, "RestrictImplicitInkCollection", 1, Some(0)),
            value(r"Software\Microsoft\InputPersonalization\TrainedDataStore", "HarvestContacts", 0, Some(1)),
            value(r"Software\Microsoft\Personalization\Settings", "AcceptedPrivacyPolicy", 0, Some(1)),
        ],
        decides: Decides::All,
        on_by_default: false,
    },
    Switch {
        id: "launches",
        name: "Tracking which apps you open",
        about: "Windows counts the apps you open, for the most used apps in Start and to find them faster in search. The \
                list stays on this PC.",
        happens: "Windows stops counting which apps you open.",
        gain: "No list of the apps you use, and none of them put forward in Start.",
        cost: "Start no longer shows your most used apps, and the Run box (Windows key + R) forgets past entries.",
        place: "Privacy & security > General",
        values: &[value(EXPLORER, "Start_TrackProgs", 0, Some(1))],
        decides: Decides::All,
        on_by_default: true,
    },
    Switch {
        id: "feedback",
        name: "Requests for feedback",
        about: "Now and then Windows asks how you like it.",
        happens: "Windows never asks for feedback.",
        gain: "Fewer notifications that interrupt you.",
        cost: "Nothing. You can still send feedback in the Feedback Hub.",
        place: "Privacy & security > Diagnostics & feedback",
        values: &[value(FEEDBACK, "NumberOfSIUFInPeriod", 0, None), value(FEEDBACK, "PeriodInNanoSeconds", 0, None)],
        decides: Decides::First,
        on_by_default: true,
    },
    Switch {
        id: "highlights",
        name: "Search highlights",
        about: "Pictures and news of the day from Bing in the search box and when you open search.",
        happens: "Search shows only your own apps, files and past searches when it opens.",
        gain: "A calmer search that doesn't load pictures and news from the internet.",
        cost: "Only the pictures and news.",
        place: "Privacy & security > Search permissions",
        values: &[value(SEARCH, "IsDynamicSearchBoxEnabled", 0, Some(1))],
        decides: Decides::All,
        on_by_default: true,
    },
    Switch {
        id: "web-results",
        name: "Web results in search",
        about: "What you type in Start or the search box is sent to Bing, and websites show up among your own apps and \
                files.",
        happens: "Search in Start finds only what is on this PC and no longer asks Bing.",
        gain: "Your apps and files come up without websites in between, and what you type stays on this PC.",
        cost: "Start no longer finds websites or answers questions; use your browser for that. It can take until you \
               sign in again.",
        place: "Privacy & security > Search",
        values: &[
            // The switch Settings has since build 26300.8697, and the one it has in the European Economic Area.
            value(SEARCH, "IsWebSuggestionsEnabled", 0, Some(1)),
            value(SEARCH, "IsGlobalWebSearchProviderToggleEnabled", 0, Some(1)),
            // What search goes by where Settings has neither.
            value(r"Software\Microsoft\Windows\CurrentVersion\Search", "BingSearchEnabled", 0, Some(1)),
        ],
        decides: Decides::Any,
        on_by_default: true,
    },
    Switch {
        id: "speech",
        name: "Online speech recognition",
        about: "What you say to apps that use Microsoft's speech recognition is sent to Microsoft to be understood.",
        happens: "Windows no longer sends your voice to Microsoft's speech service.",
        gain: "Your voice stays on this PC.",
        cost: "Dictation with Windows key + H and apps that rely on the online service stop understanding you.",
        place: "Privacy & security > Speech",
        values: &[value(r"Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy", "HasAccepted", 0, Some(1))],
        decides: Decides::All,
        on_by_default: false,
    },
];

impl Switch {
    /// Whether it is on. A value that isn't there is what Windows takes it for.
    fn on(&self, read: impl Fn(&str, &str) -> Option<u32>) -> bool {
        let on = |value: &Value| match read(value.key, value.value) {
            Some(now) => now != value.off,
            None => self.on_by_default,
        };
        match self.decides {
            Decides::All => self.values.iter().any(on),
            Decides::First => self.values.first().is_some_and(on),
            Decides::Any => self.values.iter().all(on),
        }
    }

    fn item(&self) -> Item {
        Item {
            id: self.id.to_owned(),
            name: self.name.to_owned(),
            about: self.about.to_owned(),
            control: Control::Switch(self.on(|key, value| system::reg_dword(Hive::CurrentUser, key, value))),
            fact: String::new(),
            group: match self.id {
                "speech" => Group::Choice,
                "launches" => Group::Keep,
                _ => Group::Off,
            },
            preview: Preview {
                happens: self.happens.to_owned(),
                gain: self.gain.to_owned(),
                cost: self.cost.to_owned(),
                back: "The same switch here, or Undo under Settings > Changes. Nothing is deleted from your files."
                    .to_owned(),
                on: "Windows does this again.".to_owned(),
                lasting: false,
                admin: false,
            },
        }
    }

    fn sets(&self, on: bool) -> Vec<Set> {
        let set = |value: &Value| Set {
            key: value.key.to_owned(),
            value: value.value.to_owned(),
            to: if on { value.on } else { Some(value.off) }.map(RegData::dword),
        };
        self.values.iter().map(set).collect()
    }
}

pub fn items() -> Vec<Item> {
    SWITCHES.iter().map(Switch::item).collect()
}

/// Turns the switches on or off. Returns what to say about it.
pub fn run(items: &[Item], on: bool) -> Result<String, String> {
    turn(&changes::journal(), items, on)
}

fn turn(journal: &Journal, items: &[Item], on: bool) -> Result<String, String> {
    let word = if on { "on" } else { "off" };
    let (mut done, mut failed) = (Vec::new(), Vec::new());
    for switch in SWITCHES.iter().filter(|switch| items.iter().any(|item| item.id == switch.id)) {
        let detail = if on { switch.about } else { switch.happens };
        let title = format!("Turned {word}: {}", switch.name);
        match changes::all(journal.set(&title, detail, &switch.sets(on))) {
            Ok(()) => done.push(switch),
            Err(error) => {
                applog::warning("options", format!("Couldn't turn {word} {}: {error}", switch.name));
                failed.push(format!("{} ({error})", switch.name));
            }
        }
    }
    if !failed.is_empty() {
        return Err(format!("Windows didn't let Update Check turn {word} {}.", apps::and_list(&failed)));
    }
    Ok(match done.as_slice() {
        [one] => format!("Turned {word}: {}. In Settings it is under {}.", one.name, one.place),
        all => format!("Turned {word} {} things. Undo is under Settings > Changes.", all.len()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_is_on_as_windows_takes_its_values() {
        for switch in &SWITCHES {
            let name = switch.id;
            assert_eq!(switch.on(|_, _| None), switch.on_by_default, "{name} without values");
            let off = |key: &str, value: &str| {
                switch.values.iter().find(|set| (set.key, set.value) == (key, value)).map(|set| set.off)
            };
            assert!(!switch.on(off), "{name} with the values that turn it off");
            let on = |key: &str, value: &str| {
                switch.values.iter().find(|set| (set.key, set.value) == (key, value)).and_then(|set| set.on)
            };
            assert!(switch.on(on), "{name} with the values that turn it on");
        }
    }

    #[test]
    fn no_requests_for_feedback_is_off_however_often_they_would_come() {
        let feedback = SWITCHES.iter().find(|switch| switch.id == "feedback").unwrap();
        let on = |count: Option<u32>, period: Option<u32>| {
            feedback.on(|_, value| if value == "NumberOfSIUFInPeriod" { count } else { period })
        };
        assert!(!on(Some(0), None) && !on(Some(0), Some(0)));
        assert!(on(None, None) && on(Some(1), None) && on(None, Some(100_000_000)));
    }

    #[test]
    fn web_results_are_off_whichever_switch_turned_them_off() {
        let web = SWITCHES.iter().find(|switch| switch.id == "web-results").unwrap();
        for off in web.values {
            let set = |value: &str| if value == off.value { Some(0) } else { Some(1) };
            assert!(!web.on(|_, value| set(value)), "{} alone", off.value);
            assert!(!web.on(|_, value| set(value).filter(|&now| now == 0)), "{} without the others", off.value);
        }
    }

    #[test]
    fn none_is_a_policy_and_each_says_everything() {
        let mut ids: Vec<&str> = SWITCHES.iter().map(|switch| switch.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), SWITCHES.len());
        for switch in &SWITCHES {
            assert!(switch.values.iter().all(|value| !value.key.contains("Polic")), "{}", switch.id);
            let texts = [switch.about, switch.happens, switch.gain, switch.cost];
            assert!(texts.iter().all(|text| text.ends_with('.')), "{}", switch.id);
            assert!(!switch.place.is_empty());
        }
    }
}
