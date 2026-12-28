//! Switches of Windows' own Settings the Privacy page offers. Each writes the values Settings writes itself, never
//! a policy, which would lock the switch there. Where a policy is set already, it goes before those values, so there is
//! no switch here either.

use crate::changes::{self, Journal, Set};
use crate::system::{self, Hive, RegData};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{applog, apps};

/// A value under HKEY_CURRENT_USER, or wherever `policy_value` looks for a policy: what it is when the switch is off,
/// and when it is on. `None` is no value.
struct Value {
    key: &'static str,
    value: &'static str,
    off: u32,
    on: Option<u32>,
    /// Whether only Windows 10 goes by it.
    only_10: bool,
}

const fn value(key: &'static str, value: &'static str, off: u32, on: Option<u32>) -> Value {
    Value { key, value, off, on, only_10: false }
}

const fn value_10(key: &'static str, name: &'static str, off: u32, on: Option<u32>) -> Value {
    Value { only_10: true, ..value(key, name, off, on) }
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
    /// Where Settings has it on Windows 11.
    place: &'static str,
    values: &'static [Value],
    /// What a policy sets to keep it off or on, whatever the values above say. Only ever read.
    policy: &'static [Value],
    decides: Decides,
    /// Whether Windows has it on where none of the values is there.
    on_by_default: bool,
}

const EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const TYPING: &str = r"Software\Microsoft\InputPersonalization";
const FEEDBACK: &str = r"Software\Microsoft\Siuf\Rules";
const SEARCH: &str = r"Software\Microsoft\Windows\CurrentVersion\SearchSettings";
/// Named the same below HKEY_LOCAL_MACHINE.
const SPEECH: &str = r"Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy";
const TYPING_POLICY: &str = r"SOFTWARE\Policies\Microsoft\InputPersonalization";
const SEARCH_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\Windows Search";
const WEB_POLICY: &str = "ConnectedSearchUseWeb";
/// The policies an organization can set for a user as well as for the PC.
const USER_POLICIES: [&str; 2] = ["RestrictImplicitTextCollection", "RestrictImplicitInkCollection"];
const FEEDBACK_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\DataCollection";

/// What web results cost on Windows 11 besides, as long as they are off.
const MANAGED: &str = "Until you turn this back on, Settings says under Privacy & security > Search that some \
                       settings are managed by your organization, even if you have none, and keeps Search highlights \
                       off.";

/// What is said beside a switch a policy sets. The PC needn't be an organization's: some guides set policies too.
const KEPT_OFF: &str = "A policy on this PC keeps this off.";
pub const KEPT_ON: &str = "A policy on this PC keeps this on.";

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
        policy: &[
            value(TYPING_POLICY, "RestrictImplicitTextCollection", 1, Some(0)),
            value(TYPING_POLICY, "RestrictImplicitInkCollection", 1, Some(0)),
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
        place: "Privacy & security > Recommendations & offers",
        values: &[value(EXPLORER, "Start_TrackProgs", 0, Some(1))],
        policy: &[],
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
        policy: &[value(FEEDBACK_POLICY, "DoNotShowFeedbackNotifications", 1, None)],
        decides: Decides::First,
        on_by_default: true,
    },
    Switch {
        id: "highlights",
        name: "Search highlights",
        about: "Pictures and news of the day from Bing in the search box and when you open search.",
        happens: "Search no longer shows the pictures and news of the day when it opens.",
        gain: "A calmer search that doesn't load pictures and news from the internet.",
        cost: "Only the pictures and news.",
        place: "Privacy & security > Search",
        values: &[
            value(SEARCH, "IsDynamicSearchBoxEnabled", 0, Some(1)),
            // The picture in the search box of the taskbar. The taskbar's menu writes both.
            value_10(r"Software\Microsoft\Windows\CurrentVersion\Feeds\DSB", "ShowDynamicContent", 0, Some(1)),
        ],
        policy: &[value(SEARCH_POLICY, "EnableDynamicContentInWSB", 0, None)],
        decides: Decides::All,
        on_by_default: true,
    },
    Switch {
        id: "web-results",
        name: "Web results in search",
        about: "What you type in Start or the search box is sent to Bing, and websites show up among your own apps and \
                files.",
        happens: "Search in Start finds only what is on this PC, without results from Bing.",
        gain: "Your apps and files come up without websites in between.",
        cost: "Start no longer finds websites or answers questions; use your browser for that. It can take until you \
               sign in again.",
        place: "Privacy & security > Search",
        values: &[
            // The switch Settings has been getting since the summer of 2026, a few PCs at a time, and the one it has in
            // the European Economic Area. Where Settings has neither, search doesn't go by them.
            value(SEARCH, "IsWebSuggestionsEnabled", 0, Some(1)),
            value(SEARCH, "IsGlobalWebSearchProviderToggleEnabled", 0, Some(1)),
            // What search goes by there. It is no policy, but on Windows 11 Settings takes a 0 for one.
            value(r"Software\Microsoft\Windows\CurrentVersion\Search", "BingSearchEnabled", 0, None),
        ],
        policy: &[value(SEARCH_POLICY, WEB_POLICY, 0, Some(1))],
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
        values: &[value(SPEECH, "HasAccepted", 0, Some(1))],
        policy: &[value(TYPING_POLICY, "AllowInputPersonalization", 0, None)],
        decides: Decides::All,
        on_by_default: false,
    },
];

impl Switch {
    /// The values this Windows goes by.
    fn values(&self, windows_10: bool) -> impl Iterator<Item = &'static Value> {
        self.values.iter().filter(move |value| windows_10 || !value.only_10)
    }

    /// Whether it is on. A value that isn't there is what Windows takes it for.
    fn on(&self, windows_10: bool, read: impl Fn(&str, &str) -> Option<u32>) -> bool {
        let on = |value: &Value| match read(value.key, value.value) {
            Some(now) => now != value.off,
            None => self.on_by_default,
        };
        let mut values = self.values(windows_10);
        match self.decides {
            Decides::All => values.any(on),
            Decides::First => values.next().is_some_and(on),
            Decides::Any => values.all(on),
        }
    }

    /// Whether a policy keeps it off or on. None where the user decides.
    fn kept(&self, read: impl Fn(&str, &str) -> Option<u32>) -> Option<bool> {
        let all = |to: fn(&Value) -> Option<u32>| {
            let set = |value: &Value| to(value).is_some_and(|to| read(value.key, value.value) == Some(to));
            !self.policy.is_empty() && self.policy.iter().all(set)
        };
        if all(|value| Some(value.off)) {
            Some(false)
        } else if all(|value| value.on) {
            Some(true)
        } else {
            None
        }
    }

    fn item(&self, windows_10: bool) -> Item {
        let read = |key: &str, value: &str| setting(key, |hive| system::reg_dword(hive, key, value));
        self.shown(self.kept(read_policy), self.on(windows_10, read), windows_10)
    }

    fn shown(&self, kept: Option<bool>, on: bool, windows_10: bool) -> Item {
        let (control, fact) = match kept {
            Some(on) => (Control::Fixed, if on { KEPT_ON } else { KEPT_OFF }),
            None => (Control::Switch(on), ""),
        };
        Item {
            id: self.id.to_owned(),
            name: self.name.to_owned(),
            about: self.about.to_owned(),
            control,
            fact: fact.to_owned(),
            group: match self.id {
                "speech" => Group::Choice,
                "web-results" if !windows_10 => Group::Choice,
                "launches" => Group::Keep,
                _ => Group::Off,
            },
            preview: Preview {
                happens: self.happens.to_owned(),
                gain: self.gain.to_owned(),
                cost: self.cost(windows_10),
                back: "The same switch here, or Undo under Settings > Changes. Nothing is deleted from your files."
                    .to_owned(),
                on: "Windows does this again.".to_owned(),
                lasting: false,
                admin: false,
            },
        }
    }

    fn cost(&self, windows_10: bool) -> String {
        match self.id {
            "web-results" if !windows_10 => format!("{} {MANAGED}", self.cost),
            _ => self.cost.to_owned(),
        }
    }

    /// Where to find it in Windows. Settings calls the group Privacy on Windows 10, and has none of the two for search.
    fn found_at(&self, windows_10: bool) -> String {
        match self.id {
            "highlights" if windows_10 => "Right-click the taskbar to find it under Search.".to_owned(),
            "web-results" if windows_10 => "Windows 10 has no switch of its own for it.".to_owned(),
            "web-results" => "Not every Windows 11 has a switch of its own for it yet.".to_owned(),
            // Windows 11 has given the page another name.
            "launches" if windows_10 => "In Settings it is under Privacy > General.".to_owned(),
            _ if windows_10 => {
                format!("In Settings it is under {}.", self.place.replace("Privacy & security", "Privacy"))
            }
            _ => format!("In Settings it is under {}.", self.place),
        }
    }

    fn sets(&self, on: bool, windows_10: bool) -> Vec<Set> {
        let set = |value: &Value| Set {
            key: value.key.to_owned(),
            value: value.value.to_owned(),
            to: if on { value.on } else { Some(value.off) }.map(RegData::dword),
        };
        self.values(windows_10).map(set).collect()
    }
}

/// A value of the user's. Setting up Windows answers the question about online speech recognition for the whole PC,
/// which counts until the user changes it.
fn setting(key: &str, read: impl Fn(Hive) -> Option<u32>) -> Option<u32> {
    read(Hive::CurrentUser).or_else(|| if key == SPEECH { read(Hive::LocalMachine) } else { None })
}

/// A value of a policy: the PC's, or else the user's where there is one.
fn policy_value(value: &str, read: impl Fn(Hive) -> Option<u32>) -> Option<u32> {
    read(Hive::LocalMachine).or_else(|| if USER_POLICIES.contains(&value) { read(Hive::CurrentUser) } else { None })
}

/// A value of a policy, if this edition of Windows goes by it.
fn read_policy(key: &str, value: &str) -> Option<u32> {
    let now = policy_value(value, |hive| system::reg_dword(hive, key, value))?;
    let edition =
        || system::reg_string(Hive::LocalMachine, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "EditionID");
    (value != WEB_POLICY || edition().is_some_and(|edition| has_web_policy(&edition))).then_some(now)
}

/// Whether the edition goes by the policy for web results. Microsoft names Enterprise and Education, and not Pro.
fn has_web_policy(edition: &str) -> bool {
    ["Enterprise", "Education", "IoTEnterprise"].iter().any(|name| edition.starts_with(name))
}

pub fn items() -> Vec<Item> {
    let windows_10 = system::is_windows_10();
    SWITCHES.iter().map(|switch| switch.item(windows_10)).collect()
}

/// Turns the switches on or off. Returns what to say about it.
pub fn run(items: &[Item], on: bool) -> Result<String, String> {
    turn(&changes::journal(), items, on, system::is_windows_10())
}

fn turn(journal: &Journal, items: &[Item], on: bool, windows_10: bool) -> Result<String, String> {
    let word = if on { "on" } else { "off" };
    let (mut done, mut failed) = (Vec::new(), Vec::new());
    for switch in SWITCHES.iter().filter(|switch| items.iter().any(|item| item.id == switch.id)) {
        let detail = if on { switch.about } else { switch.happens };
        let title = format!("Turned {word}: {}", switch.name);
        match changes::all(journal.set(&title, detail, &switch.sets(on, windows_10))) {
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
        [one] => format!("Turned {word}: {}. {}", one.name, one.found_at(windows_10)),
        all => format!("Turned {word} {} things. Undo is under Settings > Changes.", all.len()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_is_on_as_windows_takes_its_values() {
        for (switch, windows_10) in SWITCHES.iter().flat_map(|switch| [(switch, true), (switch, false)]) {
            let name = switch.id;
            assert_eq!(switch.on(windows_10, |_, _| None), switch.on_by_default, "{name} without values");
            let set = |key: &str, value: &str| {
                switch.values(windows_10).find(|set| (set.key, set.value) == (key, value)).unwrap()
            };
            assert!(!switch.on(windows_10, |key, value| Some(set(key, value).off)), "{name} turned off");
            assert!(switch.on(windows_10, |key, value| set(key, value).on), "{name} turned on");
        }
    }

    #[test]
    fn the_picture_in_the_search_box_goes_only_on_windows_10() {
        let highlights = SWITCHES.iter().find(|switch| switch.id == "highlights").unwrap();
        let written = |on, windows_10| {
            let sets = highlights.sets(on, windows_10);
            sets.into_iter().map(|set| (set.value, set.to)).collect::<Vec<_>>()
        };
        let box_set = |number| ("IsDynamicSearchBoxEnabled".to_owned(), Some(RegData::dword(number)));
        let picture = |number| ("ShowDynamicContent".to_owned(), Some(RegData::dword(number)));
        assert_eq!(written(false, true), [box_set(0), picture(0)]);
        assert_eq!(written(true, true), [box_set(1), picture(1)]);
        assert_eq!(written(false, false), [box_set(0)]);
        // Off in Settings, but the picture is still there.
        let left = |_: &str, value: &str| (value == "IsDynamicSearchBoxEnabled").then_some(0);
        assert!(highlights.on(true, left) && !highlights.on(false, left));
    }

    #[test]
    fn online_speech_recognition_goes_by_the_pc_until_the_user_chooses() {
        let read =
            |user: Option<u32>, pc: Option<u32>| move |hive| if matches!(hive, Hive::CurrentUser) { user } else { pc };
        assert_eq!(setting(SPEECH, read(None, Some(1))), Some(1));
        assert_eq!(setting(SPEECH, read(Some(0), Some(1))), Some(0));
        assert_eq!(setting(SPEECH, read(Some(1), Some(0))), Some(1));
        assert_eq!(setting(SPEECH, read(None, None)), None);
        assert_eq!(setting(SEARCH, read(None, Some(1))), None);
    }

    #[test]
    fn no_requests_for_feedback_is_off_however_often_they_would_come() {
        let feedback = SWITCHES.iter().find(|switch| switch.id == "feedback").unwrap();
        let on = |count: Option<u32>, period: Option<u32>| {
            feedback.on(false, |_, value| if value == "NumberOfSIUFInPeriod" { count } else { period })
        };
        assert!(!on(Some(0), None) && !on(Some(0), Some(0)));
        assert!(on(None, None) && on(Some(1), None) && on(None, Some(100_000_000)));
    }

    #[test]
    fn web_results_are_off_whichever_switch_turned_them_off() {
        let web = SWITCHES.iter().find(|switch| switch.id == "web-results").unwrap();
        for off in web.values {
            let set = |value: &str| if value == off.value { Some(0) } else { Some(1) };
            assert!(!web.on(false, |_, value| set(value)), "{} alone", off.value);
            assert!(!web.on(false, |_, value| set(value).filter(|&now| now == 0)), "{} without the others", off.value);
        }
    }

    #[test]
    fn where_a_switch_is_goes_by_the_windows() {
        let found_at = |windows_10| SWITCHES.iter().map(|switch| switch.found_at(windows_10)).collect::<Vec<_>>();
        assert_eq!(
            found_at(true),
            [
                "In Settings it is under Privacy > Inking & typing personalization.",
                "In Settings it is under Privacy > General.",
                "In Settings it is under Privacy > Diagnostics & feedback.",
                "Right-click the taskbar to find it under Search.",
                "Windows 10 has no switch of its own for it.",
                "In Settings it is under Privacy > Speech.",
            ]
        );
        assert_eq!(
            found_at(false),
            [
                "In Settings it is under Privacy & security > Inking & typing personalization.",
                "In Settings it is under Privacy & security > Recommendations & offers.",
                "In Settings it is under Privacy & security > Diagnostics & feedback.",
                "In Settings it is under Privacy & security > Search.",
                "Not every Windows 11 has a switch of its own for it yet.",
                "In Settings it is under Privacy & security > Speech.",
            ]
        );
    }

    #[test]
    fn web_results_lock_a_page_of_settings_only_on_windows_11() {
        let web = SWITCHES.iter().find(|switch| switch.id == "web-results").unwrap();
        let [ten, eleven] = [true, false].map(|windows_10| web.shown(None, true, windows_10));
        assert!(ten.recommended() && !ten.preview.cost.contains("your organization"));
        assert!(!eleven.recommended() && eleven.preview.cost.contains("your organization"));
        // Back on, nothing is left of the value that locks it.
        let bing = web.sets(true, false).into_iter().find(|set| set.value == "BingSearchEnabled").unwrap();
        assert_eq!(bing.to, None);
    }

    #[test]
    fn a_policy_goes_before_the_switch() {
        let kept = |id: &str, set: &[(&str, u32)]| {
            let switch = SWITCHES.iter().find(|switch| switch.id == id).unwrap();
            switch.kept(|key, value| {
                assert!(key.starts_with(r"SOFTWARE\Policies\"), "{key}");
                set.iter().find(|(name, _)| *name == value).map(|(_, now)| *now)
            })
        };
        for switch in &SWITCHES {
            assert_eq!(kept(switch.id, &[]), None, "{} without a policy", switch.id);
        }
        for (id, set, expected) in [
            ("speech", &[("AllowInputPersonalization", 0)][..], Some(false)),
            // Allowed, so the user decides.
            ("speech", &[("AllowInputPersonalization", 1)], None),
            ("highlights", &[("EnableDynamicContentInWSB", 0)], Some(false)),
            ("highlights", &[("EnableDynamicContentInWSB", 1)], None),
            ("web-results", &[("ConnectedSearchUseWeb", 0)], Some(false)),
            ("web-results", &[("ConnectedSearchUseWeb", 1)], Some(true)),
            // Another switch's.
            ("web-results", &[("EnableDynamicContentInWSB", 0)], None),
            ("feedback", &[("DoNotShowFeedbackNotifications", 1)], Some(false)),
            ("feedback", &[("DoNotShowFeedbackNotifications", 0)], None),
            ("typing", &[("RestrictImplicitTextCollection", 1), ("RestrictImplicitInkCollection", 1)], Some(false)),
            ("typing", &[("RestrictImplicitTextCollection", 0), ("RestrictImplicitInkCollection", 0)], Some(true)),
            // The other half is still up to the user.
            ("typing", &[("RestrictImplicitTextCollection", 1)], None),
        ] {
            assert_eq!(kept(id, set), expected, "{id} with {set:?}");
        }
    }

    #[test]
    fn the_policy_for_typing_may_be_the_users() {
        for (id, pc, user, expected) in [
            ("typing", None, Some(1), Some(false)),
            ("typing", None, Some(0), Some(true)),
            ("typing", Some(1), Some(0), Some(false)),
            ("typing", Some(1), None, Some(false)),
            // Windows has these for the whole PC only.
            ("speech", None, Some(0), None),
            ("highlights", None, Some(0), None),
            ("web-results", None, Some(0), None),
            ("feedback", None, Some(1), None),
        ] {
            let switch = SWITCHES.iter().find(|switch| switch.id == id).unwrap();
            let read = |hive| if matches!(hive, Hive::CurrentUser) { user } else { pc };
            let kept = switch.kept(|_, value| policy_value(value, read));
            assert_eq!(kept, expected, "{id} with {pc:?} for the PC and {user:?} for the user");
        }
    }

    #[test]
    fn only_some_editions_go_by_the_policy_for_web_results() {
        for (edition, goes) in [
            ("Enterprise", true),
            ("EnterpriseS", true),
            ("Education", true),
            ("IoTEnterprise", true),
            ("Core", false),
            ("Professional", false),
            ("ProfessionalEducation", false),
        ] {
            assert_eq!(has_web_policy(edition), goes, "{edition}");
        }
    }

    #[test]
    fn what_a_policy_keeps_has_no_switch() {
        let shown = |kept| SWITCHES[3].shown(kept, true, false);
        let item = shown(Some(false));
        assert!(item.control == Control::Fixed && !item.on() && !item.recommended());
        assert_eq!(item.fact, KEPT_OFF);
        assert_eq!(shown(Some(true)).fact, KEPT_ON);
        let own = shown(None);
        assert!(own.control == Control::Switch(true) && own.recommended() && own.fact.is_empty());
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
