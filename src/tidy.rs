//! What the Tidy up tab offers, by area: things to turn off, remove or clean up, each with what happens, what it
//! brings, what it costs and the way back, so the window can say all of it before anything is done.

use crate::{autostart, cleanup, firewall, memory, options, power, schedule, system};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Area {
    Space,
    Memory,
    Startup,
    Schedule,
    Power,
    Privacy,
    Firewall,
}

impl Area {
    pub const ALL: [Area; 7] =
        [Area::Space, Area::Memory, Area::Startup, Area::Schedule, Area::Power, Area::Privacy, Area::Firewall];

    pub fn title(self) -> &'static str {
        match self {
            Area::Space => "Space",
            Area::Memory => "Memory",
            Area::Startup => "Startup",
            Area::Schedule => "Schedule",
            Area::Power => "Power",
            Area::Privacy => "Privacy",
            Area::Firewall => "Firewall",
        }
    }

    /// What the area's page says at the top.
    pub fn intro(self) -> &'static str {
        match self {
            Area::Space => {
                "What piles up by itself and may go, with the room it takes. Files in use and recent ones stay."
            }
            Area::Memory => {
                "What is running right now and how much memory it keeps for itself. This page only shows it: close a \
                 program you don't need, and its memory is free again."
            }
            Area::Startup => {
                "Programs that open by themselves when you sign in. The fewer, the sooner the PC is ready and the more \
                 memory stays free. These are the same switches as in Task Manager."
            }
            Area::Schedule => {
                "Programs that Windows starts by itself at certain times, even if you never open them. Windows' own \
                 tasks aren't listed: they keep it working."
            }
            Area::Power => "How the PC shuts down, starts and saves electricity. Nothing here has to change.",
            Area::Privacy => {
                "What Windows notes down about you or shows you unasked. These are the same switches as in Windows' \
                 Settings, for your account only."
            }
            Area::Firewall => {
                "A program allowed through the firewall keeps its rules there even after it is gone. Those can go. The \
                 firewall itself stays on, and no other rule is touched."
            }
        }
    }
}

/// What is said before something is done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub happens: String,
    pub gain: String,
    pub cost: String,
    pub back: String,
    /// What happens when it is turned on again.
    pub on: String,
    /// It can't be undone.
    pub lasting: bool,
    /// Windows asks for administrator rights.
    pub admin: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// On or off right now.
    Switch(bool),
    /// Something to clean up, with its size in bytes.
    Clean(u64),
    /// Something left behind, to remove.
    Remove,
    /// A folder with its size in bytes, for the user to look through. The item's id is its path.
    Open(u64),
    /// Only shown, with the memory it uses in bytes.
    Uses(u64),
    /// Shown, but never offered to be changed.
    Fixed,
}

/// The advice on an item, which is also the heading it is under. It doesn't depend on whether it is on, so nothing
/// jumps to another place when it is turned off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Off,
    Choice,
    Keep,
    Yourself,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Off, Group::Choice, Group::Keep, Group::Yourself];

    pub fn title(self, area: Area) -> &'static str {
        match self {
            Group::Off if area == Area::Space => "Safe to delete",
            Group::Off if area == Area::Firewall => "Safe to remove",
            Group::Off => "Best turned off",
            Group::Choice if area == Area::Memory => "Programs",
            Group::Keep if area == Area::Memory => "Windows and virus protection",
            Group::Choice => "Your choice",
            Group::Keep => "Better left on",
            Group::Yourself => "Look through it yourself",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub name: String,
    /// What it is, in a sentence or two.
    pub about: String,
    /// What was measured on this PC just now, or empty.
    pub fact: String,
    pub control: Control,
    pub group: Group,
    pub preview: Preview,
}

impl Item {
    pub fn on(&self) -> bool {
        match self.control {
            Control::Switch(on) => on,
            Control::Clean(size) => size >= cleanup::WORTH_IT,
            Control::Remove => true,
            Control::Open(_) | Control::Uses(_) | Control::Fixed => false,
        }
    }

    pub fn size(&self) -> u64 {
        if let Control::Clean(size) = self.control { size } else { 0 }
    }

    /// On or worth cleaning up, and turning it off suits almost everyone, so it is among those turned off together.
    pub fn recommended(&self) -> bool {
        self.on() && self.group == Group::Off
    }
}

/// What there is in an area right now. It may take a while, so not on the window's thread.
pub fn look(area: Area) -> Result<Vec<Item>, String> {
    match area {
        Area::Space => Ok(cleanup::items()),
        Area::Memory => Ok(memory::items()),
        Area::Startup => Ok(autostart::items()),
        Area::Schedule => schedule::items(),
        Area::Power => Ok(power::items()),
        Area::Privacy => Ok(options::items(area)),
        Area::Firewall => Ok(firewall::items()),
    }
}

/// The area in a line on the overview.
pub fn headline(area: Area, items: &[Item]) -> String {
    let on = items.iter().filter(|item| item.on()).count();
    let recommended = items.iter().filter(|item| item.recommended()).count();
    match (area, on) {
        (Area::Space, _) => {
            let safe: u64 = items.iter().filter(|item| item.recommended()).map(Item::size).sum();
            let more = items.iter().filter(|item| item.on()).map(Item::size).sum::<u64>() - safe;
            match (safe, more) {
                (0, 0) => "Nothing worth cleaning up.".to_owned(),
                (_, 0) => format!("{} is safe to delete.", system::size(safe)),
                (0, _) => format!("{} could go if you like.", system::size(more)),
                _ => format!("{} is safe to delete, {} more is your choice.", system::size(safe), system::size(more)),
            }
        }
        (Area::Memory, _) => {
            let most = items.iter().find(|item| item.group == Group::Choice);
            let most = most.and_then(|item| match item.control {
                Control::Uses(size) => Some(format!("{} uses {}.", item.name, system::size(size))),
                _ => None,
            });
            let most = most.unwrap_or_default();
            match memory::free() {
                Some((all, free)) => format!("{} of {} free. {most}", system::size(free), system::size(all)),
                None => most,
            }
        }
        (Area::Startup, 0) => "Nothing you could turn off starts with Windows.".to_owned(),
        (Area::Startup, _) => {
            let programs = if on == 1 { "1 program starts".to_owned() } else { format!("{on} programs start") };
            match recommended {
                0 => format!("{programs} with Windows."),
                1 => format!("{programs} with Windows, 1 is best turned off."),
                _ => format!("{programs} with Windows, {recommended} are best turned off."),
            }
        }
        (Area::Schedule, 0) => "Nothing you could turn off runs on a schedule.".to_owned(),
        (Area::Schedule, _) => {
            let programs = if on == 1 { "1 program runs".to_owned() } else { format!("{on} programs run") };
            match recommended {
                0 => format!("{programs} on a schedule."),
                1 => format!("{programs} on a schedule, 1 is best turned off."),
                _ => format!("{programs} on a schedule, {recommended} are best turned off."),
            }
        }
        (Area::Power, _) => match items.iter().map(|item| item.fact.as_str()).find(|fact| !fact.is_empty()) {
            Some(fact) => format!("Hibernation is on. {fact}"),
            None => "Fast startup, hibernation and the power plan.".to_owned(),
        },
        (Area::Privacy, 0) => "Everything listed here is off.".to_owned(),
        (Area::Privacy, 1) => "1 thing is on that you can turn off.".to_owned(),
        (Area::Privacy, _) => format!("{on} things are on that you can turn off."),
        (Area::Firewall, 0) => "No rules left behind by removed programs.".to_owned(),
        (Area::Firewall, 1) => "1 removed program is still allowed through.".to_owned(),
        (Area::Firewall, _) => format!("{on} removed programs are still allowed through."),
    }
}

/// Does it: turns the items on or off. Returns what to say about it.
pub fn run(area: Area, items: &[Item], on: bool) -> Result<String, String> {
    match area {
        Area::Space => cleanup::run(items),
        // It has nothing to switch.
        Area::Memory => Ok(String::new()),
        Area::Startup => autostart::run(items, on),
        Area::Schedule => schedule::run(items, on),
        Area::Power => power::run(items, on),
        Area::Privacy => options::run(items, on),
        Area::Firewall => firewall::run(items),
    }
}

/// A part of what is said before something is done: a heading and its text. `warn` marks what can't be undone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point {
    pub label: String,
    pub text: String,
    pub warn: bool,
}

/// What to say before turning the items on or off.
pub fn points(items: &[Item], on: bool) -> Vec<Point> {
    let point = |label: &str, text: String| Point { label: label.to_owned(), text, warn: false };
    let mut points = Vec::new();
    if on {
        points.push(point("What happens", joined(items, |item| &item.preview.on)));
        points.push(point("What it is", joined(items, |item| &item.about)));
        points.push(point("Way back", "Turn it off here again at any time.".to_owned()));
    } else {
        match items {
            [Item { preview, .. }, others @ ..] if others.iter().all(|item| item.preview == *preview) => {
                if !others.is_empty() {
                    let names: Vec<String> = items.iter().map(|item| format!("\u{2022} {}", item.name)).collect();
                    points.push(point("What goes", names.join("\n")));
                }
                points.push(point("What happens", preview.happens.clone()));
                points.push(point("What it brings", preview.gain.clone()));
                points.push(point("What you lose", preview.cost.clone()));
            }
            // Several are told apart by their names. What happens to all of them alike is said once.
            [first, others @ ..] => {
                let alike = others.iter().all(|item| item.preview.happens == first.preview.happens);
                if alike {
                    points.push(point("What happens", first.preview.happens.clone()));
                }
                points.extend(items.iter().map(|Item { name, preview, .. }| {
                    let mut text = match alike {
                        true => preview.gain.clone(),
                        false => format!("{} {}", preview.happens, preview.gain),
                    };
                    if !preview.cost.is_empty() {
                        text.push_str(&format!("\nWhat you lose: {}", preview.cost));
                    }
                    point(name, text)
                }));
            }
            [] => {}
        }
        if items.iter().any(|item| item.preview.lasting) {
            let lasting: Vec<Item> = items.iter().filter(|item| item.preview.lasting).cloned().collect();
            let text = joined(&lasting, |item| &item.preview.back);
            points.push(Point { label: "Can't be undone".to_owned(), text, warn: true });
        }
        let back: Vec<Item> = items.iter().filter(|item| !item.preview.lasting).cloned().collect();
        points.push(point("Way back", joined(&back, |item| &item.preview.back)));
    }
    if items.iter().any(|item| item.preview.admin) {
        points.push(point("Administrator", "Windows asks for your permission next.".to_owned()));
    }
    points.retain(|point| !point.text.is_empty());
    points
}

/// What the items say about one point. What several have in common is said once, anything else by name.
fn joined(items: &[Item], what: impl Fn(&Item) -> &String) -> String {
    let mut said: Vec<(Vec<&str>, &String)> = Vec::new();
    for item in items.iter().filter(|item| !what(item).is_empty()) {
        match said.iter_mut().find(|(_, text)| *text == what(item)) {
            Some((names, _)) => names.push(&item.name),
            None => said.push((vec![&item.name], what(item))),
        }
    }
    match said.as_slice() {
        [(_, text)] => (*text).clone(),
        _ => {
            let lines = said.iter().map(|(names, text)| format!("\u{2022} {}: {text}", names.join(", ")));
            lines.collect::<Vec<_>>().join("\n")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, lasting: bool) -> Item {
        Item {
            id: name.to_owned(),
            name: name.to_owned(),
            about: format!("About {name}."),
            control: Control::Switch(true),
            fact: String::new(),
            group: Group::Off,
            preview: Preview {
                happens: format!("{name} stops."),
                gain: "Quiet.".to_owned(),
                cost: String::new(),
                back: if lasting { "It is gone." } else { "Turn it on again." }.to_owned(),
                on: format!("{name} starts."),
                lasting,
                admin: false,
            },
        }
    }

    #[test]
    fn what_is_said_before_names_each_and_repeats_nothing() {
        let said = points(&[item("Alpha", false), item("Beta", false)], false);
        let text = |label| said.iter().find(|point| point.label == label).map(|point| point.text.as_str());
        assert_eq!(text("Alpha"), Some("Alpha stops. Quiet."));
        assert_eq!(text("Beta"), Some("Beta stops. Quiet."));
        assert_eq!(text("Way back"), Some("Turn it on again."), "once for both");
        let said = points(&[item("Alpha", false)], false);
        let labels: Vec<&str> = said.iter().map(|point| point.label.as_str()).collect();
        assert_eq!(labels, ["What happens", "What it brings", "Way back"], "nothing is lost, so no heading");
        assert!(said.iter().all(|point| !point.warn));
    }

    #[test]
    fn what_is_the_same_for_all_is_said_once() {
        let same = |name: &str| Item { preview: item("It", false).preview, ..item(name, false) };
        let said = points(&[same("Alpha"), same("Beta")], false);
        let labels: Vec<&str> = said.iter().map(|point| point.label.as_str()).collect();
        assert_eq!(labels, ["What goes", "What happens", "What it brings", "Way back"]);
        assert_eq!(said[0].text, "\u{2022} Alpha\n\u{2022} Beta");
    }

    #[test]
    fn what_cant_be_undone_is_marked() {
        let said = points(&[item("Alpha", true)], false);
        let lasting: Vec<_> = said.iter().filter(|point| point.warn).collect();
        assert_eq!(lasting.len(), 1);
        assert_eq!((lasting[0].label.as_str(), lasting[0].text.as_str()), ("Can't be undone", "It is gone."));
        assert!(said.iter().all(|point| point.label != "Way back"));
    }
}
