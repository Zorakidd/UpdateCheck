//! The services Windows Update can't do without. Old tuning guides and programs that block updates turn them off, and
//! the PC gets no security updates any more without a word from Windows.

use std::time::Duration;

use serde_json::Value;

use crate::services::{self, Start};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{applog, changes, machine, sandbox};

/// Each with how Windows ships it, and what `sc` does with it then. Windows starts the other two when it needs them.
const SERVICES: [(&str, Start, &str); 3] =
    [("wuauserv", Start::Manual, ""), ("BITS", Start::Manual, ""), ("UsoSvc", Start::DelayedAuto, "start")];
/// How long the change may take.
const LIMIT: Duration = Duration::from_secs(120);
const DONE: &str = "Windows Update is on again.";
const NO_UNDO: &str = "Update Check has no button to turn updates off again.";
const BLOCKER: &str = "If a program that blocks updates turned them off, turn them back on there.";

/// Those that are turned off. Only reads the registry.
pub fn off() -> Vec<&'static str> {
    SERVICES.iter().map(|(name, ..)| *name).filter(|name| services::start_of(name) == Some(Start::Disabled)).collect()
}

/// What the checklist says while `off` are turned off.
pub fn said(off: &[&str]) -> &'static str {
    if off.contains(&"wuauserv") {
        "Windows Update is turned off on this PC"
    } else {
        "part of Windows Update is turned off on this PC"
    }
}

/// What there is to turn back on: one thing, or nothing.
pub fn items() -> Vec<Item> {
    if off().is_empty() { Vec::new() } else { vec![item()] }
}

fn item() -> Item {
    Item {
        id: "windows-update".to_owned(),
        name: "Windows Update".to_owned(),
        about: "It brings Windows its security updates. A tuning guide or a program that blocks updates turned off \
                services it needs."
            .to_owned(),
        fact: String::new(),
        control: Control::Switch(false),
        group: Group::Keep,
        preview: Preview {
            on: "The services it needs are set back to how Windows ships them, and the PC gets updates again. If a \
                 program that blocks updates turned them off, it may do so again."
                .to_owned(),
            back: NO_UNDO.to_owned(),
            lasting: true,
            admin: true,
            ..Preview::default()
        },
    }
}

/// The calls that set those back.
fn calls(off: &[&str]) -> Vec<Value> {
    SERVICES
        .iter()
        .filter(|(name, ..)| off.contains(name))
        .map(|(name, start, verb)| machine::service(name, *start, verb))
        .collect()
}

/// Turns them back on. Returns what to say about it.
pub fn run() -> Result<String, String> {
    let off = off();
    if off.is_empty() {
        return Ok(DONE.to_owned());
    }
    if sandbox::on() {
        for (name, start, _) in SERVICES.iter().filter(|(name, ..)| off.contains(name)) {
            sandbox::pretend(&format!("service {name}"), start.sc());
        }
    } else {
        let calls = calls(&off);
        let count = calls.len();
        machine::finished(machine::run("updates", LIMIT, calls), count).map_err(|error| match error.as_str() {
            machine::NO_RIGHTS | machine::NOT_ALLOWED | machine::STILL_RUNNING => error,
            _ => format!("{error} {BLOCKER}"),
        })?;
    }
    applog::info("updates", format!("Turned {} back on.", off.join(", ")));
    changes::journal().note("Turned on Windows Update", "The PC gets updates again.", NO_UNDO);
    Ok(DONE.to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_what_is_turned_off_is_set_back() {
        assert_eq!(calls(&["wuauserv"]), [json!({ "do": "S", "with": ["wuauserv", "demand", ""] })]);
        assert_eq!(
            calls(&["wuauserv", "UsoSvc"]),
            [
                json!({ "do": "S", "with": ["wuauserv", "demand", ""] }),
                json!({ "do": "S", "with": ["UsoSvc", "delayed-auto", "start"] }),
            ]
        );
        assert!(calls(&[]).is_empty());
    }

    #[test]
    fn the_checklist_says_how_much_is_turned_off() {
        assert_eq!(said(&["wuauserv", "BITS"]), "Windows Update is turned off on this PC");
        assert_eq!(said(&["UsoSvc"]), "part of Windows Update is turned off on this PC");
    }

    #[test]
    fn the_question_says_it_has_no_way_back() {
        let points = crate::tidy::points(&[item()], true);
        let labels: Vec<&str> = points.iter().map(|point| point.label.as_str()).collect();
        assert_eq!(labels, ["What happens", "What it is", "Can't be undone", "Administrator"]);
    }
}
