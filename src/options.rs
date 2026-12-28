//! Switches of Windows' own Settings the Privacy page offers. Each writes the values Settings writes itself, never
//! a policy, which would lock the switch there. Where a policy is set already, it goes before those values, so there is
//! no switch here either.

use crate::changes::{self, Journal, Set};
use crate::system::{self, Hive, RegData};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{applog, apps};

/// What the switches differ by. "In Europe" the PC was set up where `has_web_switch` says so: there Settings has a
/// switch for web results, search goes by it, and it shows no highlights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Windows {
    Ten,
    TenInEurope,
    Eleven,
    ElevenInEurope,
}

/// Says what differs by region. Updates brought it, and that switch with it: without them, Windows 10 has neither.
const REGIONS: &str = "IntegratedServicesRegionPolicySet.json";

impl Windows {
    const ALL: [Windows; 4] = [Windows::Ten, Windows::TenInEurope, Windows::Eleven, Windows::ElevenInEurope];

    fn here() -> Self {
        let region = if system::system32(REGIONS).is_file() { apps::device_region() } else { None };
        Self::of(system::is_windows_10(), region.as_deref())
    }

    /// The region is `None` where nothing differs by it yet.
    fn of(windows_10: bool, region: Option<&str>) -> Self {
        match (windows_10, region.is_some_and(has_web_switch)) {
            (true, false) => Self::Ten,
            (true, true) => Self::TenInEurope,
            (false, false) => Self::Eleven,
            (false, true) => Self::ElevenInEurope,
        }
    }

    fn in_europe(self) -> bool {
        matches!(self, Self::TenInEurope | Self::ElevenInEurope)
    }
}

/// Whether search goes by Windows' own switch for web results there: in the European Economic Area, Switzerland and
/// the overseas regions of France, as listed in `REGIONS`.
fn has_web_switch(region: &str) -> bool {
    let others = ["CH", "GF", "GP", "MQ", "RE", "YT"];
    apps::in_eea(region) || others.iter().any(|other| other.eq_ignore_ascii_case(region.trim()))
}

/// A value under HKEY_CURRENT_USER, or wherever `policy_value` looks for a policy: what it is when the switch is off,
/// and when it is on. `None` is no value.
struct Value {
    key: &'static str,
    value: &'static str,
    off: u32,
    on: Option<u32>,
    /// Which Windows goes by it.
    windows: &'static [Windows],
}

const fn value(key: &'static str, value: &'static str, off: u32, on: Option<u32>) -> Value {
    Value { key, value, off, on, windows: &Windows::ALL }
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
const WEB_SEARCH: &str = r"Software\Microsoft\Windows\CurrentVersion\Search";
const WEB_SEARCH_ON: &str = "BingSearchEnabled";
/// Beside it, the answer Cortana once asked for. With a 1 left there, search goes on the web whatever the other says.
const CORTANA: &str = "CortanaConsent";
/// Named the same below HKEY_LOCAL_MACHINE.
const SPEECH: &str = r"Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy";
const TYPING_POLICY: &str = r"SOFTWARE\Policies\Microsoft\InputPersonalization";
const SEARCH_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\Windows Search";
const WEB_POLICY: &str = "ConnectedSearchUseWeb";
const EXPLORER_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\Explorer";
const SUGGESTIONS_POLICY: &str = "DisableSearchBoxSuggestions";
/// The policies an organization can set for a user as well as for the PC.
const USER_POLICIES: [&str; 3] =
    ["RestrictImplicitTextCollection", "RestrictImplicitInkCollection", SUGGESTIONS_POLICY];
const FEEDBACK_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\DataCollection";

/// What web results cost on Windows 11 outside Europe besides, as long as they are off.
const MANAGED: &str = "Until you turn this back on, Settings says under Privacy & security > Search that some \
                       settings are managed by your organization, even if you have none, and keeps Search highlights \
                       off.";

/// What is said beside a switch a policy sets. The PC needn't be an organization's: some guides set policies too.
const KEPT_OFF: &str = "A policy on this PC keeps this off.";
pub const KEPT_ON: &str = "A policy on this PC keeps this on.";
/// The same for the highlights of search.
const NO_WEB: &str = "Off as long as web results in search are off.";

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
        cost: "Nothing.",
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
            // In Europe search shows none, whatever this says.
            Value {
                windows: &[Windows::Ten, Windows::Eleven],
                ..value(SEARCH, "IsDynamicSearchBoxEnabled", 0, Some(1))
            },
            // The picture in the search box of the taskbar. The taskbar's menu writes both.
            Value {
                windows: &[Windows::Ten],
                ..value(r"Software\Microsoft\Windows\CurrentVersion\Feeds\DSB", "ShowDynamicContent", 0, Some(1))
            },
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
            // The switch Settings has been getting outside Europe since the summer of 2026, a few PCs at a time.
            Value { windows: &[Windows::Eleven], ..value(SEARCH, "IsWebSuggestionsEnabled", 0, Some(1)) },
            // The one it has in Europe. Elsewhere search doesn't go by it.
            Value {
                windows: &[Windows::TenInEurope, Windows::ElevenInEurope],
                ..value(SEARCH, "IsGlobalWebSearchProviderToggleEnabled", 0, Some(1))
            },
            // What search goes by everywhere. It is no policy, but Windows 11 may take a 0 for one and lock a page of
            // Settings.
            value(WEB_SEARCH, WEB_SEARCH_ON, 0, None),
        ],
        // Allowed, it leaves the matter to the user.
        policy: &[value(SEARCH_POLICY, WEB_POLICY, 0, None)],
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
    fn values(&self, windows: Windows) -> impl Iterator<Item = &'static Value> {
        self.values.iter().filter(move |value| value.windows.contains(&windows))
    }

    /// Whether this Windows has it at all.
    fn is_in(&self, windows: Windows) -> bool {
        self.values(windows).next().is_some()
    }

    /// Whether it is on. A value that isn't there is what Windows takes it for.
    fn on(&self, windows: Windows, read: impl Fn(&str, &str) -> Option<u32>) -> bool {
        let on = |value: &Value| match read(value.key, value.value) {
            Some(now) => now != value.off,
            None => self.on_by_default,
        };
        let mut values = self.values(windows);
        match self.decides {
            Decides::All => values.any(on),
            Decides::First => values.next().is_some_and(on),
            Decides::Any => values.all(on),
        }
    }

    /// Whether a policy keeps it off or on. None where the user decides.
    fn kept(&self, read: impl Fn(&str, &str) -> Option<u32>) -> Option<bool> {
        if self.id == "web-results" && read(EXPLORER_POLICY, SUGGESTIONS_POLICY).is_some_and(|now| now != 0) {
            // The one most guides set. It is enough by itself.
            return Some(false);
        }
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

    /// `kept` says what keeps it the way it is, if not the user.
    fn item(&self, kept: Option<&str>, on: bool, windows: Windows) -> Item {
        Item {
            id: self.id.to_owned(),
            name: self.name.to_owned(),
            about: self.about.to_owned(),
            control: if kept.is_some() { Control::Fixed } else { Control::Switch(on) },
            fact: kept.unwrap_or_default().to_owned(),
            group: match self.id {
                "speech" => Group::Choice,
                "web-results" if windows == Windows::Eleven => Group::Choice,
                "launches" => Group::Keep,
                _ => Group::Off,
            },
            preview: Preview {
                happens: self.happens.to_owned(),
                gain: self.gain.to_owned(),
                cost: self.cost(windows),
                back: "The same switch here, or Undo under Settings > Changes. Nothing is deleted from your files."
                    .to_owned(),
                on: "Windows does this again.".to_owned(),
                lasting: false,
                admin: false,
            },
        }
    }

    fn cost(&self, windows: Windows) -> String {
        match self.id {
            "web-results" if windows == Windows::Eleven => format!("{} {MANAGED}", self.cost),
            _ => self.cost.to_owned(),
        }
    }

    /// Where to find it in Windows. Settings calls the group Privacy on Windows 10, and has search outside of it.
    fn found_at(&self, windows: Windows) -> String {
        let windows_10 = matches!(windows, Windows::Ten | Windows::TenInEurope);
        match self.id {
            "highlights" if windows_10 => "Right-click the taskbar to find it under Search.".to_owned(),
            "web-results" if windows == Windows::Ten => "Windows 10 has no switch of its own for it.".to_owned(),
            "web-results" if windows_10 => "In Settings it is under Search > Permissions & History.".to_owned(),
            "web-results" if windows == Windows::Eleven => {
                "Not every Windows 11 has a switch of its own for it yet.".to_owned()
            }
            // Windows 11 has given the page another name.
            "launches" if windows_10 => "In Settings it is under Privacy > General.".to_owned(),
            _ if windows_10 => {
                format!("In Settings it is under {}.", self.place.replace("Privacy & security", "Privacy"))
            }
            _ => format!("In Settings it is under {}.", self.place),
        }
    }

    /// What to write. `read` says what is there now.
    fn sets(&self, on: bool, windows: Windows, read: impl Fn(&str, &str) -> Option<u32>) -> Vec<Set> {
        let set = |key: &str, value: &str, to: Option<u32>| Set {
            key: key.to_owned(),
            value: value.to_owned(),
            to: to.map(RegData::dword),
        };
        // In Europe the switch Settings has is enough, whatever the other two say. With a 0 here and no consent to
        // Cortana, it could no longer bring web results back.
        let needless = |value: &Value| !on && windows.in_europe() && value.value == WEB_SEARCH_ON;
        let mut sets: Vec<Set> = self
            .values(windows)
            .filter(|value| !needless(value))
            .map(|value| set(value.key, value.value, if on { value.on } else { Some(value.off) }))
            .collect();
        if self.id == "web-results" && !on && !windows.in_europe() && read(WEB_SEARCH, CORTANA) == Some(1) {
            sets.push(set(WEB_SEARCH, CORTANA, Some(0)));
        }
        sets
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

/// The value now, the way Windows takes it.
fn read_setting(key: &str, value: &str) -> Option<u32> {
    setting(key, |hive| system::reg_dword(hive, key, value))
}

pub fn items() -> Vec<Item> {
    items_by(Windows::here(), read_setting, read_policy)
}

/// The switches with these values and policies.
fn items_by(
    windows: Windows,
    value: impl Fn(&str, &str) -> Option<u32>,
    policy: impl Fn(&str, &str) -> Option<u32>,
) -> Vec<Item> {
    let consent = value(WEB_SEARCH, CORTANA) == Some(1);
    // Search then ignores the 0 here, whatever else is off. Only in Europe the switch of Settings is enough by itself.
    let asks_anyway = consent && !windows.in_europe() && value(WEB_SEARCH, WEB_SEARCH_ON) == Some(0);
    let value = |key: &str, name: &str| if consent && name == WEB_SEARCH_ON { None } else { value(key, name) };
    let without_web = windows == Windows::Eleven && without_web(value, &policy);
    let item = |switch: &Switch| {
        let kept = match switch.kept(&policy) {
            Some(on) => Some(if on { KEPT_ON } else { KEPT_OFF }),
            None if switch.id == "highlights" && without_web => Some(NO_WEB),
            None => None,
        };
        let on = switch.id == "web-results" && asks_anyway || switch.on(windows, value);
        switch.item(kept, on, windows)
    };
    SWITCHES.iter().filter(|switch| switch.is_in(windows)).map(item).collect()
}

/// Whether search stays off the web altogether. Windows 11 then shows no highlights either and locks their switch.
/// Windows 10 leaves it alone, and without its later updates the picture stays in the search box all the same.
fn without_web(value: impl Fn(&str, &str) -> Option<u32>, policy: impl Fn(&str, &str) -> Option<u32>) -> bool {
    value(WEB_SEARCH, WEB_SEARCH_ON) == Some(0)
        || SWITCHES.iter().any(|switch| switch.id == "web-results" && switch.kept(&policy) == Some(false))
}

/// Turns the switches on or off. Returns what to say about it.
pub fn run(items: &[Item], on: bool) -> Result<String, String> {
    turn(&changes::journal(), items, on, Windows::here())
}

fn turn(journal: &Journal, items: &[Item], on: bool, windows: Windows) -> Result<String, String> {
    let word = if on { "on" } else { "off" };
    let (mut done, mut failed) = (Vec::new(), Vec::new());
    for switch in SWITCHES.iter().filter(|switch| items.iter().any(|item| item.id == switch.id)) {
        let detail = if on { switch.about } else { switch.happens };
        let title = format!("Turned {word}: {}", switch.name);
        match changes::all(journal.set(&title, detail, &switch.sets(on, windows, read_setting))) {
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
        [one] => format!("Turned {word}: {}. {}", one.name, one.found_at(windows)),
        all => format!("Turned {word} {} things. Undo is under Settings > Changes.", all.len()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_is_on_as_windows_takes_its_values() {
        let all = SWITCHES.iter().flat_map(|switch| Windows::ALL.map(|windows| (switch, windows)));
        for (switch, windows) in all.filter(|(switch, windows)| switch.is_in(*windows)) {
            let name = switch.id;
            assert_eq!(switch.on(windows, |_, _| None), switch.on_by_default, "{name} without values");
            let set = |key: &str, value: &str| {
                switch.values(windows).find(|set| (set.key, set.value) == (key, value)).unwrap()
            };
            assert!(!switch.on(windows, |key, value| Some(set(key, value).off)), "{name} turned off");
            assert!(switch.on(windows, |key, value| set(key, value).on), "{name} turned on");
        }
    }

    #[test]
    fn the_picture_in_the_search_box_goes_only_on_windows_10() {
        let highlights = SWITCHES.iter().find(|switch| switch.id == "highlights").unwrap();
        let written = |on, windows| {
            let sets = highlights.sets(on, windows, |_, _| None);
            sets.into_iter().map(|set| (set.value, set.to)).collect::<Vec<_>>()
        };
        let box_set = |number| ("IsDynamicSearchBoxEnabled".to_owned(), Some(RegData::dword(number)));
        let picture = |number| ("ShowDynamicContent".to_owned(), Some(RegData::dword(number)));
        assert_eq!(written(false, Windows::Ten), [box_set(0), picture(0)]);
        assert_eq!(written(true, Windows::Ten), [box_set(1), picture(1)]);
        assert_eq!(written(false, Windows::Eleven), [box_set(0)]);
        // Off in Settings, but the picture is still there.
        let left = |_: &str, value: &str| (value == "IsDynamicSearchBoxEnabled").then_some(0);
        assert!(highlights.on(Windows::Ten, left) && !highlights.on(Windows::Eleven, left));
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
            feedback.on(Windows::Eleven, |_, value| if value == "NumberOfSIUFInPeriod" { count } else { period })
        };
        assert!(!on(Some(0), None) && !on(Some(0), Some(0)));
        assert!(on(None, None) && on(Some(1), None) && on(None, Some(100_000_000)));
    }

    #[test]
    fn web_results_are_off_whichever_switch_turned_them_off() {
        let web = SWITCHES.iter().find(|switch| switch.id == "web-results").unwrap();
        for windows in Windows::ALL {
            for off in web.values(windows) {
                let set = |value: &str| if value == off.value { Some(0) } else { Some(1) };
                assert!(!web.on(windows, |_, value| set(value)), "{} alone", off.value);
                let others_missing = |value: &str| set(value).filter(|&now| now == 0);
                assert!(!web.on(windows, |_, value| others_missing(value)), "{} without the others", off.value);
            }
        }
        // Search still finds websites with the switch of the other region off, so it is neither read nor written.
        let (elsewhere, europe) = ("IsWebSuggestionsEnabled", "IsGlobalWebSearchProviderToggleEnabled");
        for (windows, switch, counts) in [
            (Windows::Ten, elsewhere, false),
            (Windows::Ten, europe, false),
            (Windows::TenInEurope, elsewhere, false),
            (Windows::TenInEurope, europe, true),
            (Windows::Eleven, elsewhere, true),
            (Windows::Eleven, europe, false),
            (Windows::ElevenInEurope, elsewhere, false),
            (Windows::ElevenInEurope, europe, true),
        ] {
            assert_eq!(web.on(windows, |_, value| (value == switch).then_some(0)), !counts, "{windows:?} {switch}");
            let sets = web.sets(false, windows, |_, _| None);
            assert_eq!(sets.iter().any(|set| set.value == switch), counts, "{windows:?} {switch}");
        }
    }

    #[test]
    fn search_has_a_switch_for_web_results_in_europe() {
        for region in ["DE", "at", "IS", "LI", "NO", "CH", "ch ", "GF", "GP", "MQ", "RE", "YT"] {
            assert!(has_web_switch(region), "{region}");
        }
        for region in ["US", "GB", "TR", "PF", "NC", "", "D"] {
            assert!(!has_web_switch(region), "{region}");
        }
        for (region, ten, eleven) in [
            (Some("DE"), Windows::TenInEurope, Windows::ElevenInEurope),
            (Some("US"), Windows::Ten, Windows::Eleven),
            (None, Windows::Ten, Windows::Eleven),
        ] {
            assert_eq!([Windows::of(true, region), Windows::of(false, region)], [ten, eleven], "{region:?}");
        }
    }

    #[test]
    fn windows_11_has_no_highlights_while_search_stays_off_the_web() {
        let highlights = |windows, now: Option<u32>, off: &str, policy: &str| {
            let value = |_: &str, value: &str| match value {
                "IsDynamicSearchBoxEnabled" => now,
                _ => (value == off).then_some(0),
            };
            let set =
                |_: &str, value: &str| (value == policy).then_some(if value == SUGGESTIONS_POLICY { 1 } else { 0 });
            items_by(windows, value, set).into_iter().find(|item| item.id == "highlights").unwrap()
        };
        for now in [None, Some(0), Some(1)] {
            let own = Control::Switch(now != Some(0));
            for (off, policy) in [(WEB_SEARCH_ON, ""), ("", WEB_POLICY), ("", SUGGESTIONS_POLICY)] {
                let item = highlights(Windows::Eleven, now, off, policy);
                assert!(item.control == Control::Fixed && item.fact == NO_WEB, "{now:?} {off}{policy}");
                assert!(!item.recommended(), "{now:?} {off}{policy}");
                // Windows 10 keeps its switch, as the picture in the search box can outlast web results.
                assert_eq!(highlights(Windows::Ten, Some(1), off, policy).control, Control::Switch(true));
            }
            let item = highlights(Windows::Eleven, now, "", "");
            assert!(item.control == own && item.fact.is_empty() && item.recommended() == (now != Some(0)), "{now:?}");
            // Their own policy says more.
            assert_eq!(highlights(Windows::Eleven, now, WEB_SEARCH_ON, "EnableDynamicContentInWSB").fact, KEPT_OFF);
        }
    }

    #[test]
    fn search_has_no_highlights_in_europe() {
        for now in [None, Some(0), Some(1)] {
            let value = |_: &str, value: &str| now.filter(|_| value == "IsDynamicSearchBoxEnabled");
            for windows in Windows::ALL {
                let listed = items_by(windows, value, |_, _| None).into_iter().map(|item| item.id);
                let ids = SWITCHES.iter().map(|switch| switch.id);
                assert!(listed.eq(ids.filter(|id| *id != "highlights" || !windows.in_europe())), "{windows:?} {now:?}");
            }
        }
    }

    #[test]
    fn where_a_switch_is_goes_by_the_windows() {
        let found_at = |windows| SWITCHES.iter().map(|switch| switch.found_at(windows)).collect::<Vec<_>>();
        assert_eq!(
            found_at(Windows::Ten),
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
            found_at(Windows::Eleven),
            [
                "In Settings it is under Privacy & security > Inking & typing personalization.",
                "In Settings it is under Privacy & security > Recommendations & offers.",
                "In Settings it is under Privacy & security > Diagnostics & feedback.",
                "In Settings it is under Privacy & security > Search.",
                "Not every Windows 11 has a switch of its own for it yet.",
                "In Settings it is under Privacy & security > Speech.",
            ]
        );
        let web = SWITCHES.iter().find(|switch| switch.id == "web-results").unwrap();
        assert_eq!(web.found_at(Windows::TenInEurope), "In Settings it is under Search > Permissions & History.");
        assert_eq!(web.found_at(Windows::ElevenInEurope), "In Settings it is under Privacy & security > Search.");
    }

    #[test]
    fn web_results_lock_a_page_of_settings_only_on_windows_11_outside_europe() {
        let web = SWITCHES.iter().find(|switch| switch.id == "web-results").unwrap();
        for windows in Windows::ALL {
            let (item, locks) = (web.item(None, true, windows), windows == Windows::Eleven);
            assert_eq!(item.preview.cost.contains("your organization"), locks, "{windows:?}");
            assert_eq!(item.recommended(), !locks, "{windows:?}");
            let locking = |on| {
                let sets = web.sets(on, windows, |_, _| None);
                sets.into_iter().find(|set| set.value == WEB_SEARCH_ON).map(|set| set.to)
            };
            let off = (!windows.in_europe()).then(|| Some(RegData::dword(0)));
            assert_eq!(locking(false), off, "{windows:?}");
            // Back on, nothing is left of it, whoever wrote it.
            assert_eq!(locking(true), Some(None), "{windows:?}");
        }
    }

    #[test]
    fn an_old_consent_to_cortana_goes_with_the_web_results() {
        let web = SWITCHES.iter().find(|switch| switch.id == "web-results").unwrap();
        let left = |consent: Option<u32>| {
            move |_: &str, value: &str| match value {
                WEB_SEARCH_ON => Some(0),
                CORTANA => consent,
                _ => None,
            }
        };
        for windows in Windows::ALL {
            let shown = |id: &str, consent| {
                items_by(windows, left(consent), |_, _| None).into_iter().find(|item| item.id == id).unwrap()
            };
            let written = |on, consent| {
                let sets = web.sets(on, windows, left(consent));
                sets.into_iter().find(|set| set.value == CORTANA).map(|set| set.to)
            };
            // Search is still on the web, and so are its highlights, where there are any.
            assert!(shown("web-results", Some(1)).on(), "{windows:?}");
            if !windows.in_europe() {
                assert_eq!(shown("highlights", Some(1)).control, Control::Switch(true), "{windows:?}");
            }
            // In Europe the switch of Settings goes before it.
            let taken_back = (!windows.in_europe()).then_some(Some(RegData::dword(0)));
            assert_eq!(written(false, Some(1)), taken_back, "{windows:?}");
            assert_eq!(written(true, Some(1)), None);
            for consent in [None, Some(0)] {
                assert!(!shown("web-results", consent).on(), "{windows:?}");
                assert_eq!(written(false, consent), None);
            }
            // With all the other values at 0 as well.
            for (consent, on) in [(Some(1), !windows.in_europe()), (Some(0), false), (None, false)] {
                let all_off = |_: &str, value: &str| if value == CORTANA { consent } else { Some(0) };
                let items = items_by(windows, all_off, |_, _| None);
                let shown = items.iter().find(|item| item.id == "web-results").unwrap();
                assert_eq!(shown.on(), on, "{windows:?} {consent:?}");
            }
        }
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
            ("web-results", &[("ConnectedSearchUseWeb", 1)], None),
            ("web-results", &[("DisableSearchBoxSuggestions", 1)], Some(false)),
            ("web-results", &[("DisableSearchBoxSuggestions", 2)], Some(false)),
            ("web-results", &[("DisableSearchBoxSuggestions", 0)], None),
            ("web-results", &[("DisableSearchBoxSuggestions", 1), ("ConnectedSearchUseWeb", 1)], Some(false)),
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
    fn some_policies_may_be_the_users() {
        for (id, pc, user, expected) in [
            ("typing", None, Some(1), Some(false)),
            ("typing", None, Some(0), Some(true)),
            ("typing", Some(1), Some(0), Some(false)),
            ("typing", Some(1), None, Some(false)),
            ("web-results", None, Some(1), Some(false)),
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
        let highlights = |policy: Option<u32>| {
            let set = |_: &str, value: &str| policy.filter(|_| value == "EnableDynamicContentInWSB");
            items_by(Windows::Eleven, |_, _| None, set).swap_remove(3)
        };
        let item = highlights(Some(0));
        assert!(item.control == Control::Fixed && !item.on() && !item.recommended());
        assert_eq!(item.fact, KEPT_OFF);
        let own = highlights(None);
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
