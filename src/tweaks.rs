//! What old tuning guides leave behind: settings for the whole PC that were said to make games faster and that slow
//! Windows down, or do nothing. Each goes back to what Windows ships with, and can be undone.
//!
//! Only settings whose own value is known for certain are here, and only those Windows still reads. Where each comes
//! from is in docs/tuning-leftovers.md. `TOPICS`, `FAST_STARTUP` and `SHORTCUT_ARROW` are also all that may be changed
//! as administrator.

use std::time::Duration;

use serde_json::Value;

use crate::changes::{self, Step};
use crate::system::{self, Hive, RegData};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{applog, machine, power, sandbox, services, state};

/// What Windows is started with, from the boot options. Anyone may read it, while bcdedit takes an administrator.
const START_OPTIONS: &str = r"SYSTEM\CurrentControlSet\Control";
const NONE: &str = "none";
/// The memory in KB from which on Windows runs each service in a process of its own, and what it ships with.
const SPLIT_THRESHOLD: &str = r"SYSTEM\CurrentControlSet\Control\SvcHostSplitThresholdInKB";
const SPLITS_FROM: u32 = 3_670_016;
/// The words netsh has for a receive window this app sets back, and for the one it sets.
const RECEIVE_WINDOWS: [&str; 4] = ["disabled", "highlyrestricted", "restricted", "normal"];
/// What the Apps tab says where something was found.
pub const FOUND: &str = "Some settings aren't as Windows ships them. Old tuning guides change these.";
const RESTART: &str = "Restart the PC for it to take effect.";
const SIGN_IN: &str = "Sign out and in again for it to show everywhere.";

/// Where a setting is. The settings themselves are told as text: "dword 10", "text Medium", "yes", or `NONE` where
/// there is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A value under HKEY_LOCAL_MACHINE.
    Value { key: String, name: String },
    /// An option Windows is started with. A change shows only after the next start.
    Boot(String),
    /// How much a download may have under way, for all connections.
    ReceiveWindow,
}

impl Place {
    /// As it is written down, and as it is called in `TOPICS`.
    pub fn name(&self) -> String {
        match self {
            Place::Value { key, name } => format!(r"{key}\{name}"),
            Place::Boot(option) => format!("boot {option}"),
            Place::ReceiveWindow => "tcp receive window".to_owned(),
        }
    }

    pub fn from_name(text: &str) -> Option<Place> {
        if let Some(option) = text.strip_prefix("boot ") {
            return Some(Place::Boot(option.to_owned()));
        }
        if text == Place::ReceiveWindow.name() {
            return Some(Place::ReceiveWindow);
        }
        let (key, name) = text.rsplit_once('\\')?;
        Some(Place::Value { key: key.to_owned(), name: name.to_owned() })
    }

    /// What is set there, or none if that can't be read or is of a kind this app couldn't put back.
    fn read(&self) -> Option<String> {
        if let Some(pretended) = sandbox::pretended(&self.name()) {
            return Some(pretended);
        }
        match self {
            Place::Value { key, name } => match system::reg_data(Hive::LocalMachine, key, name) {
                Some(data) => told(&data),
                None => Some(NONE.to_owned()),
            },
            Place::Boot(option) => {
                let options = system::reg_string(Hive::LocalMachine, START_OPTIONS, "SystemStartOptions")?;
                Some(if is_among(option, &options) { "yes" } else { NONE }.to_owned())
            }
            Place::ReceiveWindow => {
                let args = ["interface", "tcp", "dump"];
                let output = system::run_hidden(&system::system32("netsh.exe"), &args, Duration::from_secs(10)).ok()?;
                receive_window(&String::from_utf8_lossy(&output.stdout))
            }
        }
    }

    /// What is set there since a change made at `at` left it at `left`.
    pub fn now(&self, at: &state::Now, left: &str) -> Option<String> {
        if self.shows_later(at) {
            return Some(left.to_owned());
        }
        // This app deletes no keys, so what is gone with its key, as with a network adapter, wasn't its doing.
        if let Place::Value { key, .. } = self
            && sandbox::pretended(&self.name()).is_none()
            && !system::reg_key_exists(Hive::LocalMachine, key)
        {
            return Some("another".to_owned());
        }
        // This app never leaves a value it couldn't tell, so someone else set that one.
        let another = || match self {
            Place::Value { key, name } => system::reg_data(Hive::LocalMachine, key, name).map(|_| "another".to_owned()),
            Place::Boot(_) | Place::ReceiveWindow => None,
        };
        self.read().or_else(another)
    }

    /// Whether a change made then can't be seen before the next start.
    fn shows_later(&self, at: &state::Now) -> bool {
        matches!(self, Place::Boot(_)) && *at > services::last_restart()
    }
}

/// The value as text, if it can be written again from that.
fn told(data: &RegData) -> Option<String> {
    let text = || {
        let (units, []) = data.bytes.as_chunks::<2>() else { return None };
        let units: Vec<u16> = units.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
        let text = String::from_utf16(&units).ok()?.trim_end_matches('\0').to_owned();
        // More than one text.
        (!text.contains('\0')).then_some(text)
    };
    match data.kind {
        1 => Some(format!("text {}", text()?)),
        4 => Some(format!("dword {}", u32::from_le_bytes(data.bytes.as_slice().try_into().ok()?))),
        7 => Some(format!("texts {}", text()?)),
        _ => None,
    }
}

fn is_among(option: &str, options: &str) -> bool {
    options.split_whitespace().any(|one| one.split('=').next().unwrap_or(one).eq_ignore_ascii_case(option))
}

/// The word for the receive window in what netsh says to bring its settings about, which is in no language.
fn receive_window(dump: &str) -> Option<String> {
    let level = dump.split_whitespace().find_map(|word| word.strip_prefix("autotuninglevel="))?;
    Some(level.to_owned())
}

/// What a setting should be.
enum Right {
    /// One of these. The first is what Windows ships with, and none at all is fine as well.
    Among(&'static [&'static str]),
    /// The second instead of the first. Anything else is someone's choice.
    InsteadOf(&'static str, &'static str),
    /// This, which Windows ships with, instead of a number that does harm. Anything else is fine.
    Unless(&'static str, fn(u32) -> bool),
}

impl Right {
    /// What to set instead of `now`, or none if that is fine.
    fn instead_of(&self, now: &str) -> Option<&'static str> {
        match self {
            Right::Among(fine) => (now != NONE && !fine.contains(&now)).then(|| fine[0]),
            Right::InsteadOf(wrong, right) => (now == *wrong).then_some(*right),
            Right::Unless(right, harms) => {
                let number = now.strip_prefix("dword ")?.parse().ok()?;
                harms(number).then_some(*right)
            }
        }
    }
}

/// Settings that go together, by their places. A `*` stands for every key there.
struct Topic {
    id: &'static str,
    name: &'static str,
    gain: &'static str,
    cost: &'static str,
    settings: &'static [(&'static str, Right)],
}

const TOPICS: [Topic; 11] = [
    Topic {
        id: "clock",
        name: "Forced system clock",
        gain: "Programs can read the time quickly again. Games do so all the time, and the slow clock costs them frames.",
        cost: "",
        settings: &[("boot useplatformclock", Right::Among(&[NONE]))],
    },
    Topic {
        id: "tick",
        name: "Clock that never rests",
        gain: "The processor can rest between two ticks of the clock again, which saves power.",
        cost: "",
        settings: &[
            ("boot disabledynamictick", Right::Among(&[NONE])),
            ("boot useplatformtick", Right::Among(&[NONE])),
        ],
    },
    Topic {
        id: "receive-window",
        name: "Limited downloads",
        gain: "Downloads can use the whole connection again, also from servers far away.",
        cost: "",
        // The other one allows even more.
        settings: &[("tcp receive window", Right::Among(&["normal", "experimental"]))],
    },
    Topic {
        id: "page-file",
        name: "Page file turned off",
        gain: "Programs no longer crash once the memory is full. Windows chooses the file's size itself.",
        cost: "Some room on the drive.",
        settings: &[(
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management\PagingFiles",
            Right::InsteadOf("texts ", r"texts ?:\pagefile.sys"),
        )],
    },
    Topic {
        id: "media",
        name: "Priority of games over sound",
        gain: "Sound and video are sure of their share of the processor and the network again.",
        cost: "",
        settings: &[
            (
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\NetworkThrottlingIndex",
                Right::Among(&["dword 10"]),
            ),
            (
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\SystemResponsiveness",
                // Windows rounds down to tens, and takes 20 for what is below 10 or above 100.
                Right::Unless("dword 20", |share| (10..=100).contains(&share) && share / 10 != 2),
            ),
            (
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\Tasks\Games\Priority",
                Right::Among(&["dword 2"]),
            ),
            (
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\Tasks\Games\Scheduling Category",
                Right::Among(&["text Medium"]),
            ),
        ],
    },
    Topic {
        id: "acknowledgments",
        name: "A reply to every network packet",
        gain: "Windows answers several packets at once again, which is less work. Most online games never used this.",
        cost: "",
        settings: &[
            (
                r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\*\TcpAckFrequency",
                // Windows' own number is 2, and it takes 0 for that.
                Right::Among(&[NONE, "dword 2", "dword 0"]),
            ),
            (r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\*\TcpDelAckTicks", Right::Among(&[NONE])),
        ],
    },
    Topic {
        id: "timer",
        name: "Fast timer for all programs",
        gain: "A program that asks for a fast timer gets it for itself only, which saves power.",
        cost: "",
        settings: &[(
            r"SYSTEM\CurrentControlSet\Control\Session Manager\kernel\GlobalTimerResolutionRequests",
            // The other one is off as well.
            Right::Among(&[NONE, "dword 0"]),
        )],
    },
    Topic {
        id: "processor",
        name: "How programs share the processor",
        gain: "The window in front is preferred the way Windows does it. No test was found where another value helps games.",
        cost: "",
        settings: &[(
            r"SYSTEM\CurrentControlSet\Control\PriorityControl\Win32PrioritySeparation",
            // The other two are what Windows writes for programs and for background services in its own window.
            Right::Among(&["dword 2", "dword 24", "dword 38"]),
        )],
    },
    Topic {
        id: "kernel-memory",
        name: "Windows' core kept in memory",
        gain: "Windows can free memory that its core and the drivers don't need right now.",
        cost: "",
        settings: &[(
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management\DisablePagingExecutive",
            Right::Among(&["dword 0"]),
        )],
    },
    Topic {
        id: "service-groups",
        name: "Services packed together",
        gain: "Services run by themselves again, so one that crashes doesn't take others with it.",
        cost: "Some memory, as there are more processes.",
        // 0 packs them together as well.
        settings: &[(SPLIT_THRESHOLD, Right::Unless("dword 3670016", |memory| memory == 0 || memory > SPLITS_FROM))],
    },
    Topic {
        id: "input-queues",
        name: "Short queue for mouse and keyboard",
        gain: "Windows can hold as much input as it was built for, so none gets lost when the PC is busy.",
        cost: "",
        settings: &[
            (
                r"SYSTEM\CurrentControlSet\Services\mouclass\Parameters\MouseDataQueueSize",
                Right::Unless("dword 100", |inputs| inputs < 100),
            ),
            (
                r"SYSTEM\CurrentControlSet\Services\kbdclass\Parameters\KeyboardDataQueueSize",
                Right::Unless("dword 100", |inputs| inputs < 100),
            ),
        ],
    },
];

/// What shuts Windows down only halfway, so that it starts faster. Windows ships with it, and Set up turns it off.
const FAST_STARTUP: (&str, Right) = (
    r"SYSTEM\CurrentControlSet\Control\Session Manager\Power\HiberbootEnabled",
    Right::InsteadOf("dword 1", "dword 0"),
);

/// Where fast startup is set and how, or none where Windows has no file for it or an organization sets it.
fn fast_startup() -> Option<(Place, String)> {
    let policies = r"SOFTWARE\Policies\Microsoft\Windows\System";
    let free = system::reg_dword(Hive::LocalMachine, policies, "HiberbootEnabled").is_none();
    let place = Place::from_name(FAST_STARTUP.0).filter(|_| free && power::has_hibernation())?;
    let now = place.read()?;
    Some((place, now))
}

/// Whether fast startup is off, or none if it can't be set here.
pub fn fast_startup_is_off() -> Option<bool> {
    match fast_startup()?.1.as_str() {
        "dword 0" => Some(true),
        "dword 1" => Some(false),
        _ => None,
    }
}

/// The step that turns fast startup off, or none if it isn't on.
pub fn turn_off_fast_startup() -> Option<Step> {
    let (place, before) = fast_startup()?;
    let after = FAST_STARTUP.1.instead_of(&before)?.to_owned();
    Some(Step::Tweak { place, before, after, at: state::local_now() })
}

/// Where Explorer looks for an icon to draw over those of shortcuts in place of its arrow, for every account.
const SHORTCUT_ARROW: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\Shell Icons\29";

/// An icon with nothing to see in it. Icon 50 of shell32.dll is empty at every size, and stays that number from one
/// Windows to the next, while the 197th icon of imageres.dll that many guides give leaves a shadow on Windows 11.
fn empty_icon() -> String {
    // ",50" would be the 51st icon in the file.
    format!("text {},-50", system::system32("shell32.dll").display())
}

/// The step that hides the arrows on shortcuts, or none if there is another icon in their place already.
pub fn hide_shortcut_arrows() -> Option<Step> {
    let place = Place::from_name(SHORTCUT_ARROW)?;
    let before = place.read().filter(|now| now == NONE)?;
    Some(Step::Tweak { place, before, after: empty_icon(), at: state::local_now() })
}

/// Whether it is about the arrows on shortcuts, which Explorer only draws again once it is told to.
pub fn is_shortcut_arrow(place: &Place) -> bool {
    is_at(place, SHORTCUT_ARROW)
}

/// One setting to change: where, what it is now and what it should be.
type Wrong = (Place, String, &'static str);

/// The settings of the topic that aren't as they should be, as `read` finds them. `below` lists the keys in a key.
/// One this app couldn't put back is left out.
fn wrong(topic: &Topic, below: impl Fn(&str) -> Vec<String>, read: impl Fn(&Place) -> Option<String>) -> Vec<Wrong> {
    let places = |name: &str| match name.split_once(r"\*\") {
        Some((key, value)) => below(key).iter().map(|one| format!(r"{key}\{one}\{value}")).collect(),
        None => vec![name.to_owned()],
    };
    let found = |(name, right): &(&str, Right)| {
        let of_one = |name: String| {
            let place = Place::from_name(&name)?;
            let now = read(&place)?;
            let to = right.instead_of(&now)?;
            call(&place, &now, to, true).ok()?;
            Some((place, now, to))
        };
        places(name).into_iter().filter_map(of_one).collect::<Vec<_>>()
    };
    topic.settings.iter().flat_map(found).collect()
}

/// The topics with something wrong on this PC, without what was set back already and only waits for a restart.
/// None on a server: a new Windows Server has 1 for the timer, and what else is its own isn't known.
fn wrong_here() -> Vec<(&'static Topic, Vec<Wrong>)> {
    if system::is_server() {
        return Vec::new();
    }
    let waiting: Vec<Place> = changes::journal()
        .list()
        .unwrap_or_default()
        .into_iter()
        .filter(|change| change.undone.is_none())
        .flat_map(|change| change.steps)
        .filter_map(|step| match step {
            Step::Tweak { place, at, .. } if place.shows_later(&at) => Some(place),
            _ => None,
        })
        .collect();
    let memory = system::usable_memory();
    let read = |place: &Place| {
        let now = if waiting.contains(place) { None } else { place.read() }?;
        (!splits_the_same(place, &now, memory)).then_some(now)
    };
    let below = |key: &str| system::reg_subkeys(Hive::LocalMachine, key);
    TOPICS.iter().map(|topic| (topic, wrong(topic, below, read))).filter(|(_, wrong)| !wrong.is_empty()).collect()
}

/// Whether it is a number for the services that changes nothing here, as the PC has more memory than that, or too
/// little even for Windows' own. With 0 they share a process however much memory there is.
fn splits_the_same(place: &Place, now: &str, memory: Option<u64>) -> bool {
    let number = now.strip_prefix("dword ").and_then(|number| number.parse::<u64>().ok());
    let same = |(memory, number)| (number != 0 && memory > number) || memory <= u64::from(SPLITS_FROM);
    place.name() == SPLIT_THRESHOLD && memory.map(|bytes| bytes / 1024).zip(number).is_some_and(same)
}

/// The topics with something to set back.
pub fn items() -> Vec<Item> {
    wrong_here().into_iter().map(|(topic, _)| item(topic)).collect()
}

fn item(topic: &Topic) -> Item {
    Item {
        id: topic.id.to_owned(),
        name: topic.name.to_owned(),
        about: String::new(),
        fact: String::new(),
        control: Control::Remove,
        group: Group::Off,
        preview: Preview {
            happens: "Update Check puts back what Windows ships with. Most of it takes a restart to show.".to_owned(),
            gain: topic.gain.to_owned(),
            cost: topic.cost.to_owned(),
            back: "Settings > Changes in this account puts the old value back.".to_owned(),
            on: String::new(),
            lasting: false,
            admin: true,
        },
    }
}

/// Sets the topics of the items back, as one change.
pub fn run(items: &[Item]) -> Result<String, String> {
    let at = state::local_now();
    let steps: Vec<Step> = wrong_here()
        .into_iter()
        .filter(|(topic, _)| items.iter().any(|item| item.id == topic.id))
        .flat_map(|(_, wrong)| wrong)
        .map(|(place, before, after)| Step::Tweak { place, before, after: after.to_owned(), at })
        .collect();
    if steps.is_empty() {
        return Ok("Nothing to do: everything is as Windows ships it.".to_owned());
    }
    let restart = steps.iter().any(|step| note(step).is_some());
    changes::journal().apply(steps, set_back)?;
    applog::info("tweaks", "Set back what tuning guides changed");
    Ok(if restart { format!("Set back. {RESTART}") } else { "Set back.".to_owned() })
}

/// What the list of changes says about these steps.
fn set_back(steps: &[Step]) -> (String, String) {
    let places: Vec<&Place> =
        steps.iter().filter_map(|step| if let Step::Tweak { place, .. } = step { Some(place) } else { None }).collect();
    let of = |topic: &&Topic| places.iter().any(|place| topic.settings.iter().any(|(name, _)| is_at(place, name)));
    let names: Vec<&str> = TOPICS.iter().filter(of).map(|topic| topic.name).collect();
    ("Set back what tuning guides changed".to_owned(), format!("{}.", names.join(", ")))
}

/// Whether the place is the one of that name in `TOPICS`.
fn is_at(place: &Place, name: &str) -> bool {
    let place = place.name();
    match name.split_once('*') {
        Some((start, end)) => {
            let one = place.strip_prefix(start).and_then(|rest| rest.strip_suffix(end));
            let id = one.and_then(|one| one.strip_prefix('{')?.strip_suffix('}'));
            id.is_some_and(|id| id.chars().all(|one| one.is_ascii_alphanumeric() || one == '-'))
        }
        None => place == name,
    }
}

/// What the user should know about a step that was made or undone.
pub fn note(step: &Step) -> Option<String> {
    let Step::Tweak { place, .. } = step else { return None };
    if is_shortcut_arrow(place) {
        return Some(SIGN_IN.to_owned());
    }
    // Windows looks at the one only when it shuts down.
    let at_once = *place == Place::ReceiveWindow || is_at(place, FAST_STARTUP.0);
    (!at_once).then(|| RESTART.to_owned())
}

/// The call for `machine` that sets the place to `after`, or with `back` to `before` again. The list of changes is a
/// file anyone could write to, so only what this app would do itself is done as administrator.
pub fn call(place: &Place, before: &str, after: &str, back: bool) -> Result<Value, String> {
    let known = |(name, right): &(&str, Right)| is_at(place, name) && right.instead_of(before) == Some(after);
    let arrows = is_shortcut_arrow(place) && before == NONE && after.eq_ignore_ascii_case(&empty_icon());
    if !arrows && !TOPICS.iter().flat_map(|topic| topic.settings).chain([&FAST_STARTUP]).any(known) {
        return Err(format!("The list of changes names a setting this app never changes: {}", place.name()));
    }
    let to = if back { before } else { after };
    let is_plain = |data: &str| arrows || data.chars().all(|one| one.is_ascii_alphanumeric());
    let call = match (place, to.split_once(' ')) {
        (Place::Value { key, name }, None) if to == NONE => Some(machine::value(key, name, "", "")),
        (Place::Value { key, name }, Some(("dword", data))) if data.parse::<u32>().is_ok() => {
            Some(machine::value(key, name, "REG_DWORD", data))
        }
        (Place::Value { key, name }, Some(("text", data))) if is_plain(data) => {
            Some(machine::value(key, name, "REG_SZ", data))
        }
        (Place::Value { key, name }, Some(("texts", data))) if data.is_empty() || !back => {
            Some(machine::value(key, name, "REG_MULTI_SZ", data))
        }
        (Place::Boot(option), None) if to == NONE => Some(machine::boot_option(option, "")),
        (Place::Boot(option), None) if to == "yes" => Some(machine::boot_option(option, to)),
        (Place::ReceiveWindow, None) if RECEIVE_WINDOWS.contains(&to) => Some(machine::receive_window(to)),
        _ => None,
    };
    call.ok_or_else(|| format!("The list of changes has a value this app can't set: {to}"))
}

/// What the sandbox writes down instead of changing it.
pub fn pretend(place: &Place, to: &str) {
    sandbox::pretend(&place.name(), to);
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::*;

    const INTERFACE: &str = r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\{0-1}\TcpAckFrequency";
    const PAGE_FILE: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management\PagingFiles";

    /// The names of the topics with something wrong on a PC where these are set, and nothing else is.
    fn found(set: &[(&str, &str)]) -> Vec<&'static str> {
        let set: HashMap<&str, &str> = set.iter().copied().collect();
        let read = |place: &Place| Some((*set.get(place.name().as_str()).unwrap_or(&NONE)).to_owned());
        let below = |_: &str| vec!["{0-1}".to_owned(), "{0-2}".to_owned()];
        TOPICS.iter().filter(|topic| !wrong(topic, below, read).is_empty()).map(|topic| topic.id).collect()
    }

    #[test]
    fn windows_own_values_are_left_alone() {
        assert!(found(&[]).is_empty());
        let shipped: Vec<(&str, &str)> = TOPICS
            .iter()
            .flat_map(|topic| topic.settings)
            .map(|(name, right)| match right {
                Right::Among(fine) => (*name, fine[0]),
                Right::InsteadOf(_, right) | Right::Unless(right, _) => (*name, *right),
            })
            .collect();
        assert!(found(&shipped).is_empty());
        let priority = r"SYSTEM\CurrentControlSet\Control\PriorityControl\Win32PrioritySeparation";
        assert!(found(&[(priority, "dword 38")]).is_empty(), "Windows' own window writes it");
        assert!(found(&[(PAGE_FILE, r"texts C:\pagefile.sys 8192 8192")]).is_empty(), "someone's own size");
    }

    #[test]
    fn what_guides_set_is_found() {
        let media = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\NetworkThrottlingIndex";
        let set = [
            (media, "dword 4294967295"),
            (INTERFACE, "dword 1"),
            (PAGE_FILE, "texts "),
            ("boot disabledynamictick", "yes"),
            ("tcp receive window", "disabled"),
        ];
        assert_eq!(found(&set), ["tick", "receive-window", "page-file", "media", "acknowledgments"]);
        assert!(found(&[(INTERFACE, "binary")]).is_empty(), "it couldn't be put back");
    }

    #[test]
    fn a_number_that_does_no_harm_is_left_alone() {
        let named = |end: &str| {
            let mut names = TOPICS.iter().flat_map(|topic| topic.settings).map(|(name, _)| *name);
            names.find(|name| name.ends_with(end)).unwrap()
        };
        let share = named("SystemResponsiveness");
        let services = named("SvcHostSplitThresholdInKB");
        let (mouse, keyboard) = (named("MouseDataQueueSize"), named("KeyboardDataQueueSize"));
        for (name, value) in [
            // Windows does the same with these as with its own.
            (share, "dword 0"),
            (share, "dword 9"),
            (share, "dword 29"),
            (share, "dword 101"),
            (INTERFACE, "dword 2"),
            (named("GlobalTimerResolutionRequests"), "dword 0"),
            // Not what the topic is about.
            (services, "dword 380000"),
            (mouse, "dword 200"),
            (keyboard, "text 20"),
            ("tcp receive window", "experimental"),
        ] {
            assert!(found(&[(name, value)]).is_empty(), "{name}: {value}");
        }
        for (name, value, topic) in [
            (share, "dword 10", "media"),
            (share, "dword 30", "media"),
            (share, "dword 100", "media"),
            (services, "dword 67108864", "service-groups"),
            (services, "dword 0", "service-groups"),
            (mouse, "dword 20", "input-queues"),
            (keyboard, "dword 99", "input-queues"),
        ] {
            assert_eq!(found(&[(name, value)]), [topic], "{name}: {value}");
        }
    }

    #[test]
    fn services_only_share_a_process_where_the_number_is_above_the_memory() {
        let threshold = Place::from_name(SPLIT_THRESHOLD).unwrap();
        let same = |number: u32, gigabytes: f64| {
            let memory = (gigabytes * f64::from(1 << 30)) as u64;
            splits_the_same(&threshold, &format!("dword {number}"), Some(memory))
        };
        // The 32 GB built in, of which Windows can use a little less.
        assert!(!same(33_554_432, 31.8) && same(33_554_432, 63.8) && same(8_388_608, 31.8));
        assert!(!same(0, 31.8), "never by themselves");
        assert!(same(33_554_432, 3.4) && same(0, 3.4), "too little memory either way");
        assert!(!splits_the_same(&threshold, "dword 8388608", None), "nothing known about the memory");
        let other =
            Place::from_name(r"SYSTEM\CurrentControlSet\Services\mouclass\Parameters\MouseDataQueueSize").unwrap();
        assert!(!splits_the_same(&other, "dword 20", Some(1 << 35)));
        assert!(system::usable_memory().is_some_and(|bytes| bytes > 1 << 30));
    }

    #[test]
    fn a_value_is_told_so_that_it_can_be_set_again() {
        let texts = |text: &str| RegData { kind: 7, ..RegData::text(text) };
        assert_eq!(told(&RegData::dword(u32::MAX)).as_deref(), Some("dword 4294967295"));
        assert_eq!(told(&RegData::text("High")).as_deref(), Some("text High"));
        assert_eq!(told(&texts("")).as_deref(), Some("texts "));
        assert_eq!(told(&RegData { kind: 7, bytes: Vec::new() }).as_deref(), Some("texts "));
        assert_eq!(told(&texts("C:\\a 0 0\0D:\\b 0 0\0")), None, "two of them");
        assert_eq!(told(&RegData::binary(&[1])), None);
        assert_eq!(told(&RegData { kind: 4, bytes: vec![1] }), None);
    }

    #[test]
    fn a_place_survives_its_name() {
        for name in [INTERFACE, "boot useplatformclock", "tcp receive window"] {
            assert_eq!(Place::from_name(name).unwrap().name(), name);
        }
        assert_eq!(Place::from_name("nothing"), None);
    }

    #[test]
    fn only_what_the_app_would_do_becomes_a_call() {
        let call = |name: &str, before: &str, after: &str, back: bool| {
            call(&Place::from_name(name).unwrap(), before, after, back).map(|call| call["with"].clone())
        };
        let (key, value) = INTERFACE.rsplit_once('\\').unwrap();
        let key = format!(r"HKLM\{key}");
        assert_eq!(call(INTERFACE, "dword 1", NONE, false), Ok(json!([key, value, "", ""])));
        assert_eq!(call(INTERFACE, "dword 1", NONE, true), Ok(json!([key, value, "REG_DWORD", "1"])));
        assert_eq!(call("boot useplatformclock", "yes", NONE, false), Ok(json!(["useplatformclock", ""])));
        assert_eq!(call("boot useplatformclock", "yes", NONE, true), Ok(json!(["useplatformclock", "yes"])));
        assert_eq!(call("tcp receive window", "restricted", "normal", true), Ok(json!(["restricted"])));
        let (power, fast) = (r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Power", "HiberbootEnabled");
        let set = |data: &str| Ok(json!([power, fast, "REG_DWORD", data]));
        assert_eq!(call(FAST_STARTUP.0, "dword 1", "dword 0", false), set("0"));
        assert_eq!(call(FAST_STARTUP.0, "dword 1", "dword 0", true), set("1"));
        let icons = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\Shell Icons";
        let empty = system::system32("shell32.dll").display().to_string() + ",-50";
        assert_eq!(call(SHORTCUT_ARROW, NONE, &empty_icon(), false), Ok(json!([icons, "29", "REG_SZ", empty])));
        assert_eq!(call(SHORTCUT_ARROW, NONE, &empty_icon(), true), Ok(json!([icons, "29", "", ""])));

        // Another place, a deeper key, a value the app never sets, and one Windows ships with.
        assert!(call(r"SYSTEM\CurrentControlSet\Services\WinDefend\Start", "dword 4", "dword 2", true).is_err());
        assert!(call(&INTERFACE.replace("{0-1}", r"{0-1}\{2}"), "dword 1", NONE, true).is_err());
        assert!(call(INTERFACE, "dword 1", "dword 2", false).is_err());
        assert!(call(INTERFACE, NONE, NONE, true).is_err());
        assert!(call(FAST_STARTUP.0, "dword 0", "dword 1", false).is_err());
        assert!(call(SHORTCUT_ARROW, NONE, r"text D:\other.dll,-50", false).is_err());
        assert!(call(SHORTCUT_ARROW, r"text D:\other.dll,0", &empty_icon(), true).is_err());
        assert!(call(&SHORTCUT_ARROW.replace("29", "3"), NONE, &empty_icon(), false).is_err());
        assert!(call("boot testsigning", "yes", NONE, true).is_err());
        assert!(call("tcp receive window", "normal&calc", "normal", true).is_err());
        assert!(call(INTERFACE, "binary 00", NONE, true).is_err());
        assert!(call(INTERFACE, "text a\" /f", NONE, true).is_err());
        assert!(call(PAGE_FILE, r"texts D:\other", r"texts ?:\pagefile.sys", true).is_err());
        let page_file = call(PAGE_FILE, "texts ", r"texts ?:\pagefile.sys", true).unwrap();
        assert_eq!((&page_file[2], &page_file[3]), (&json!("REG_MULTI_SZ"), &json!("")));
    }

    #[test]
    fn the_options_windows_started_with_are_told_apart() {
        let options = " NOEXECUTE=OPTIN  FVEBOOT=2666496  USEPLATFORMCLOCK  NOVGA";
        assert!(is_among("useplatformclock", options) && is_among("noexecute", options));
        assert!(!is_among("useplatformtick", options) && !is_among("useplatform", options));
    }

    #[test]
    fn a_boot_option_counts_as_set_back_until_the_next_start() {
        let place = Place::Boot("useplatformclock".to_owned());
        assert_eq!(place.now(&state::local_now(), NONE).as_deref(), Some(NONE));
        assert!(!place.shows_later(&(services::last_restart() - chrono::Duration::days(1))));
        assert!(!Place::ReceiveWindow.shows_later(&state::local_now()));
    }

    #[test]
    fn a_value_of_another_kind_was_changed_since() {
        let at = state::local_now();
        let clock = |name: &str| Place::Value {
            key: r"SYSTEM\CurrentControlSet\Control\TimeZoneInformation".to_owned(),
            name: name.to_owned(),
        };
        // The day winter time starts is in bytes.
        assert_eq!(clock("StandardStart").read(), None);
        assert_eq!(clock("StandardStart").now(&at, NONE).as_deref(), Some("another"));
        assert_eq!(clock("not there").now(&at, "dword 1").as_deref(), Some(NONE));
        let gone =
            Place::Value { key: r"SYSTEM\CurrentControlSet\Control\No such key".to_owned(), name: "a".to_owned() };
        assert_eq!(gone.read().as_deref(), Some(NONE));
        assert_eq!(gone.now(&at, NONE).as_deref(), Some("another"));
    }

    #[test]
    fn the_receive_window_is_read_in_every_language() {
        let dump =
            "pushd interface tcp\r\n\r\nreset\r\nset global rss=enabled autotuninglevel=highlyrestricted ecn=x\r\n";
        assert_eq!(receive_window(dump).as_deref(), Some("highlyrestricted"));
        assert_eq!(receive_window(""), None);
        // The real one: every Windows has a word for it.
        assert!(Place::ReceiveWindow.read().is_some());
    }

    #[test]
    fn only_what_takes_a_restart_asks_for_one() {
        let note = |name: &str| {
            let place = Place::from_name(name).unwrap();
            note(&Step::Tweak { place, before: String::new(), after: String::new(), at: state::local_now() })
        };
        assert_eq!(note("boot useplatformclock").as_deref(), Some(RESTART));
        assert_eq!(note(INTERFACE).as_deref(), Some(RESTART));
        assert_eq!((note("tcp receive window"), note(FAST_STARTUP.0)), (None, None));
        assert_eq!(note(SHORTCUT_ARROW).as_deref(), Some(SIGN_IN));
    }

    #[test]
    fn the_change_names_what_was_set_back() {
        let step = |name: &str| Step::Tweak {
            place: Place::from_name(name).unwrap(),
            before: "dword 1".to_owned(),
            after: NONE.to_owned(),
            at: state::local_now(),
        };
        let (title, detail) = set_back(&[step(INTERFACE), step(&INTERFACE.replace("{0-1}", "{0-2}"))]);
        assert_eq!(title, "Set back what tuning guides changed");
        assert_eq!(detail, "A reply to every network packet.");
        let (title, detail) = set_back(&[step(INTERFACE), step("boot useplatformtick")]);
        assert_eq!(title, "Set back what tuning guides changed");
        assert_eq!(detail, "Clock that never rests, A reply to every network packet.");
    }

    #[test]
    #[ignore = "what tuning guides left on this PC"]
    fn this_pc() {
        let start = std::time::Instant::now();
        let names: Vec<String> = items().into_iter().map(|item| item.name).collect();
        println!("{names:?} in {:?}", start.elapsed());
        for (name, _) in TOPICS.iter().flat_map(|topic| topic.settings).filter(|(name, _)| !name.contains('*')) {
            println!("{name}: {:?}", Place::from_name(name).unwrap().read());
        }
    }
}
