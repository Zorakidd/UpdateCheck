//! What the Tidy up tab offers, by area: things to turn off, remove or clean up, each with what happens, what it
//! brings, what it costs and the way back, so the window can say all of it before anything is done.

use crate::options;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Area {
    Privacy,
}

impl Area {
    pub const ALL: [Area; 1] = [Area::Privacy];

    pub fn title(self) -> &'static str {
        match self {
            Area::Privacy => "Privacy",
        }
    }

    /// What the area's page says at the top.
    pub fn intro(self) -> &'static str {
        match self {
            Area::Privacy => {
                "What Windows notes down about you or shows you unasked. These are the same switches as in Windows' \
                 Settings, for your account only."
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
    /// It can't be undone.
    pub lasting: bool,
    /// Windows asks for administrator rights.
    pub admin: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// On or off right now.
    Switch(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub name: String,
    /// What it is, in a sentence or two.
    pub about: String,
    pub control: Control,
    /// Turning it off suits almost everyone, so it is among those turned off together.
    pub recommended: bool,
    pub preview: Preview,
}

impl Item {
    pub fn on(&self) -> bool {
        self.control == Control::Switch(true)
    }
}

/// What there is in an area right now. It may take a while, so not on the window's thread.
pub fn look(area: Area) -> Result<Vec<Item>, String> {
    match area {
        Area::Privacy => Ok(options::items(area)),
    }
}

/// The area in a line on the overview.
pub fn headline(area: Area, items: &[Item]) -> String {
    let on = items.iter().filter(|item| item.on()).count();
    match (area, on) {
        (Area::Privacy, 0) => "Everything listed here is off.".to_owned(),
        (Area::Privacy, 1) => "1 thing is on that you can turn off.".to_owned(),
        (Area::Privacy, _) => format!("{on} things are on that you can turn off."),
    }
}

/// Does it: turns the items on or off. Returns what to say about it.
pub fn run(area: Area, items: &[Item], on: bool) -> Result<String, String> {
    match area {
        Area::Privacy => options::run(items, on),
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
        points.push(point("What happens", "Windows does this again.".to_owned()));
        points.push(point("What it is", joined(items, |item| &item.about)));
        points.push(point("Way back", "Turn it off here again at any time.".to_owned()));
    } else {
        match items {
            [Item { preview, .. }] => {
                points.push(point("What happens", preview.happens.clone()));
                points.push(point("What it brings", preview.gain.clone()));
                points.push(point("What you lose", preview.cost.clone()));
            }
            // Several are told apart by their names.
            _ => points.extend(items.iter().map(|Item { name, preview, .. }| {
                let mut text = format!("{} {}", preview.happens, preview.gain);
                if !preview.cost.is_empty() {
                    text.push_str(&format!("\nWhat you lose: {}", preview.cost));
                }
                point(name, text)
            })),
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
            recommended: true,
            preview: Preview {
                happens: format!("{name} stops."),
                gain: "Quiet.".to_owned(),
                cost: String::new(),
                back: if lasting { "It is gone." } else { "Turn it on again." }.to_owned(),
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
    fn what_cant_be_undone_is_marked() {
        let said = points(&[item("Alpha", true)], false);
        let lasting: Vec<_> = said.iter().filter(|point| point.warn).collect();
        assert_eq!(lasting.len(), 1);
        assert_eq!((lasting[0].label.as_str(), lasting[0].text.as_str()), ("Can't be undone", "It is gone."));
        assert!(said.iter().all(|point| point.label != "Way back"));
    }
}
