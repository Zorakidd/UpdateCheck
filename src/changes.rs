//! What the app changed on this PC, and how each change is undone. Every change is written down before it is made,
//! with what was there before, so even one cut short by a crash or a power cut can be put back exactly as it was.
//! What can't be brought back, such as a deleted file, is written down too, and says so.
//!
//! The list is `changes.json` beside the checklist.

use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value, json};

use crate::folders::{Folder, Place};
use crate::services::{self, Start, TaskState};
use crate::state::{self, Now};
use crate::system::{self, Hive, RegData};
use crate::{
    applog, delivery, display, firewall, folders, machine, network_driver, night_light, power, setup, sound, store,
    tips, tweaks,
};

/// How many changes the list keeps. The oldest that can't be undone go first.
const KEPT: usize = 300;

/// What the list calls the settings that are neither a value nor a service.
const NIGHT_LIGHT: &str = "night light schedule";
const NIGHT_COLOR: &str = "night light color";
const DOWNLOADS: &str = "delivery optimization";

/// Held while the list is read and written, as changes are made on threads of their own.
static HOLD: Mutex<()> = Mutex::new(());

fn hold() -> MutexGuard<'static, ()> {
    HOLD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One thing a change did, with what was there before and what it left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// A value under HKEY_CURRENT_USER. None where there is no value.
    Registry { key: String, value: String, before: Option<RegData>, after: Option<RegData> },
    /// How a service starts.
    Service { name: String, before: Start, after: Start },
    /// Whether a scheduled task, by its full path, is enabled.
    Task { path: String, before: bool, after: bool },
    /// A firewall rule that was removed: its id and all it said.
    Firewall { id: String, rule: String },
    /// Whether Night light has a schedule.
    NightLight { before: bool, after: bool },
    /// Night light's color in kelvin. None for the one Windows begins with.
    NightColor { before: Option<u16>, after: Option<u16> },
    /// Where Windows gets its updates from, as one of Delivery Optimization's modes.
    Downloads { before: u8, after: u8 },
    /// The device that is the default for sound or for calls, by its id.
    Sound { kind: sound::Kind, used: sound::Use, before: String, after: String },
    /// The rate of the monitor Windows calls `display`, in Hz.
    RefreshRate { display: String, before: u32, after: u32 },
    /// A setting of the Microsoft Store. None where it has written none.
    Store { setting: store::Setting, before: Option<bool>, after: Option<bool> },
    /// How Windows saves power, as `power` tells it.
    Power { part: power::Part, before: String, after: String },
    /// Where the user's folders are, with everything in them. One step, as they move together or not at all.
    Folders { before: Vec<Place>, after: Vec<Place> },
    /// The driver of the network card `network_driver` has one for, by its version.
    Driver { before: String, after: String },
    /// A setting for the whole PC, as `tweaks` tells it. `at` is when it was changed, as some show only after the
    /// next restart.
    Tweak { place: tweaks::Place, before: String, after: String, at: Now },
}

/// A value to set under HKEY_CURRENT_USER, or to delete with None.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Set {
    pub key: String,
    pub value: String,
    pub to: Option<RegData>,
}

impl Set {
    pub fn dword(key: &str, value: &str, data: u32) -> Set {
        Set { key: key.to_owned(), value: value.to_owned(), to: Some(RegData::dword(data)) }
    }

    /// The step that brings it about: none where it is so already.
    pub fn step(&self) -> Option<Step> {
        let before = system::reg_data(Hive::CurrentUser, &self.key, &self.value);
        (before != self.to).then(|| Step::Registry {
            key: self.key.clone(),
            value: self.value.clone(),
            before,
            after: self.to.clone(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub id: u64,
    pub at: Now,
    /// What was done, such as "Turned off Windows ads".
    pub title: String,
    /// What that means, in a sentence.
    pub detail: String,
    pub steps: Vec<Step>,
    /// Why it can't be undone, and how to get back what is gone.
    pub lasting: Option<String>,
    pub undone: Option<Now>,
}

/// Whether a change can still be undone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Undo {
    Possible,
    /// Undone here, or everything is back as it was some other way, as when Settings changed it back.
    Done,
    /// Nothing it did is still there, and something else is in its place.
    Over,
    /// What it changed can't be read right now, as the rate of a monitor that isn't connected.
    Unread,
    Never,
}

/// Whether each change can be undone, which asks Windows for what is there now.
pub fn undo_states(changes: &[Change]) -> Vec<Undo> {
    let open = |change: &&Change| change.undone.is_none();
    let steps: Vec<&Step> = changes.iter().filter(open).flat_map(|change| &change.steps).collect();
    let mut now = now_of(&steps).into_iter();
    let state = |change: &Change| {
        if change.undone.is_some() {
            return Undo::Done;
        }
        let now: Vec<Found> = now.by_ref().take(change.steps.len()).collect();
        let mut steps = change.steps.iter().zip(&now);
        if change.steps.is_empty() {
            Undo::Never
        } else if steps.clone().any(|(step, now)| step.stands(now)) {
            Undo::Possible
        } else if now.contains(&Found::Unread) {
            Undo::Unread
        } else if steps.all(|(step, now)| step.is_back(now)) {
            Undo::Done
        } else {
            Undo::Over
        }
    };
    changes.iter().map(state).collect()
}

/// What there is now in the place of a step.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Found {
    /// The step as it would be had it brought about what is there.
    There(Step),
    /// Nothing like it anymore.
    Gone,
    /// It can't be read, which says nothing about what became of the step.
    Unread,
}

/// What there is now in the place of each step. Task Scheduler is asked once for all the tasks.
fn now_of(steps: &[&Step]) -> Vec<Found> {
    let paths: Vec<String> = steps
        .iter()
        .filter_map(|step| match step {
            Step::Task { path, .. } => Some(path.clone()),
            _ => None,
        })
        .collect();
    let mut tasks = services::task_states(&paths).into_iter();
    let found = |step: &&Step| {
        let task = if matches!(step, Step::Task { .. }) { tasks.next() } else { None };
        let missing = match (step, task) {
            (Step::Service { .. } | Step::Firewall { .. }, _) | (_, Some(TaskState::Gone)) => Found::Gone,
            // The other settings always have a value.
            _ => Found::Unread,
        };
        there_now(step, task.and_then(TaskState::enabled)).map_or(missing, Found::There)
    };
    steps.iter().map(found).collect()
}

/// `task` says whether the step's task is enabled now.
fn there_now(step: &Step, task: Option<bool>) -> Option<Step> {
    match step {
        Step::Registry { key, value, before, .. } => Some(Step::Registry {
            key: key.clone(),
            value: value.clone(),
            before: before.clone(),
            after: system::reg_data(Hive::CurrentUser, key, value),
        }),
        Step::Service { name, before, .. } => {
            let after = services::start_of(name)?;
            Some(Step::Service { name: name.clone(), before: *before, after })
        }
        Step::Task { path, before, .. } => Some(Step::Task { path: path.clone(), before: *before, after: task? }),
        // None once it is removed.
        Step::Firewall { id, .. } => Some(Step::Firewall { id: id.clone(), rule: firewall::rule(id)? }),
        Step::NightLight { before, .. } => Some(Step::NightLight { before: *before, after: night_light::scheduled()? }),
        Step::NightColor { before, .. } => Some(Step::NightColor { before: *before, after: night_light::color()? }),
        Step::Downloads { before, .. } => Some(Step::Downloads { before: *before, after: delivery::mode()? }),
        Step::Sound { kind, used, before, .. } => {
            let after = sound::default_of(*kind, *used)?;
            Some(Step::Sound { kind: *kind, used: *used, before: before.clone(), after })
        }
        Step::RefreshRate { display, before, .. } => {
            let after = display::rate_of(display)?;
            Some(Step::RefreshRate { display: display.clone(), before: *before, after })
        }
        Step::Store { setting, before, .. } => {
            Some(Step::Store { setting: *setting, before: *before, after: store::value(*setting).ok()? })
        }
        Step::Power { part, before, .. } => {
            Some(Step::Power { part: *part, before: before.clone(), after: power::read(*part)? })
        }
        Step::Folders { before, .. } => {
            let now = |place: &Place| Some(Place { path: place.folder.path()?, ..*place });
            Some(Step::Folders { before: before.clone(), after: before.iter().map(now).collect::<Option<_>>()? })
        }
        Step::Driver { before, .. } => Some(Step::Driver { before: before.clone(), after: network_driver::version()? }),
        Step::Tweak { place, before, after, at } => {
            let after = place.now(at, after)?;
            Some(Step::Tweak { place: place.clone(), before: before.clone(), after, at: *at })
        }
    }
}

impl Step {
    /// Whether what the step left is still there, by what is there `now`. Something else set since then is left as
    /// it is.
    fn stands(&self, now: &Found) -> bool {
        match (self, now) {
            // It removed the rule.
            (Step::Firewall { .. }, now) => *now == Found::Gone,
            (_, Found::There(now)) => now == self,
            _ => false,
        }
    }

    /// Whether the step's place holds again what it held before the change.
    fn is_back(&self, now: &Found) -> bool {
        let Found::There(now) = now else { return false };
        match now {
            Step::Registry { before, after, .. } => before == after,
            Step::Service { before, after, .. } => before == after,
            Step::Task { before, after, .. } | Step::NightLight { before, after } => before == after,
            Step::NightColor { before, after } => before == after,
            Step::Downloads { before, after } => before == after,
            Step::Sound { before, after, .. } => before == after,
            Step::RefreshRate { before, after, .. } => before == after,
            Step::Store { before, after, .. } => before == after,
            Step::Power { before, after, .. } => before == after,
            Step::Folders { before, after } => before == after,
            Step::Driver { before, after } => before == after,
            Step::Tweak { before, after, .. } => before == after,
            Step::Firewall { .. } => now == self,
        }
    }

    fn to_json(&self) -> Value {
        let data = |data: &Option<RegData>| match data {
            Some(data) => json!({ "type": data.kind, "bytes": hex(&data.bytes) }),
            None => Value::Null,
        };
        match self {
            Step::Registry { key, value, before, after } => {
                json!({ "registry": key, "value": value, "before": data(before), "after": data(after) })
            }
            Step::Service { name, before, after } => {
                json!({ "service": name, "before": before.sc(), "after": after.sc() })
            }
            Step::Task { path, before, after } => json!({ "task": path, "before": before, "after": after }),
            Step::Firewall { id, rule } => json!({ "firewall": id, "rule": rule }),
            Step::NightLight { before, after } => json!({ "setting": NIGHT_LIGHT, "before": before, "after": after }),
            Step::NightColor { before, after } => json!({ "setting": NIGHT_COLOR, "before": before, "after": after }),
            Step::Downloads { before, after } => json!({ "setting": DOWNLOADS, "before": before, "after": after }),
            Step::Sound { kind, used, before, after } => {
                json!({ "sound": kind.name(), "for": used.name(), "before": before, "after": after })
            }
            Step::RefreshRate { display, before, after } => {
                json!({ "refresh rate of": display, "before": before, "after": after })
            }
            Step::Store { setting, before, after } => {
                json!({ "store": setting.name(), "before": before, "after": after })
            }
            Step::Power { part, before, after } => json!({ "power": part.name(), "before": before, "after": after }),
            Step::Folders { before, after } => {
                let paths = |places: &[Place]| -> Map<String, Value> {
                    let path = |place: &Place| json!(place.path.to_string_lossy());
                    places.iter().map(|place| (place.folder.name().to_owned(), path(place))).collect()
                };
                json!({ "folders": "moved", "before": paths(before), "after": paths(after) })
            }
            Step::Driver { before, after } => {
                json!({ "driver": network_driver::CARD, "before": before, "after": after })
            }
            Step::Tweak { place, before, after, at } => {
                json!({ "tweak": place.name(), "before": before, "after": after, "at": at.to_rfc3339() })
            }
        }
    }

    fn from_json(step: &Value) -> Option<Step> {
        let text = |name: &str| step.get(name)?.as_str().map(str::to_owned);
        if let Some(key) = text("registry") {
            // A value that can't be read must not pass for none, which undoing would delete.
            let data = |name: &str| match step.get(name)? {
                Value::Null => Some(None),
                data => Some(Some(RegData {
                    kind: data.get("type")?.as_u64()?.try_into().ok()?,
                    bytes: from_hex(data.get("bytes")?.as_str()?)?,
                })),
            };
            return Some(Step::Registry { key, value: text("value")?, before: data("before")?, after: data("after")? });
        }
        if let Some(name) = text("service") {
            let start = |name: &str| Start::from_sc(step.get(name)?.as_str()?);
            return Some(Step::Service { name, before: start("before")?, after: start("after")? });
        }
        if let Some(id) = text("firewall") {
            return Some(Step::Firewall { id, rule: text("rule")? });
        }
        if let Some(kind) = text("sound") {
            let (kind, used) = (sound::Kind::from_name(&kind)?, sound::Use::from_name(&text("for")?)?);
            return Some(Step::Sound { kind, used, before: text("before")?, after: text("after")? });
        }
        if let Some(display) = text("refresh rate of") {
            let rate = |name: &str| u32::try_from(step.get(name)?.as_u64()?).ok();
            return Some(Step::RefreshRate { display, before: rate("before")?, after: rate("after")? });
        }
        if let Some(part) = text("power") {
            let part = power::Part::from_name(&part)?;
            return Some(Step::Power { part, before: text("before")?, after: text("after")? });
        }
        if let Some(name) = text("store") {
            let on = |name: &str| match step.get(name)? {
                Value::Null => Some(None),
                on => on.as_bool().map(Some),
            };
            let setting = store::Setting::from_name(&name)?;
            return Some(Step::Store { setting, before: on("before")?, after: on("after")? });
        }
        if let Some(name) = text("tweak") {
            let (place, at) = (tweaks::Place::from_name(&name)?, state::parse_time(&text("at")?)?);
            return Some(Step::Tweak { place, before: text("before")?, after: text("after")?, at });
        }
        if let Some(card) = text("driver") {
            let (before, after) = (text("before")?, text("after")?);
            return (card == network_driver::CARD).then_some(Step::Driver { before, after });
        }
        if step.get("folders").is_some() {
            let places = |name: &str| -> Option<Vec<Place>> {
                let place = |(folder, path): (&String, &Value)| {
                    Some(Place { folder: Folder::from_name(folder)?, path: PathBuf::from(path.as_str()?) })
                };
                step.get(name)?.as_object()?.iter().map(place).collect()
            };
            let (before, after) = (places("before")?, places("after")?);
            // Each one's old place goes with its new one.
            let folders = |places: &[Place]| places.iter().map(|place| place.folder).collect::<Vec<_>>();
            return (folders(&before) == folders(&after)).then_some(Step::Folders { before, after });
        }
        let enabled = |name: &str| step.get(name)?.as_bool();
        let mode = |name: &str| step.get(name)?.as_u64()?.try_into().ok();
        let kelvin = |name: &str| match step.get(name)? {
            Value::Null => Some(None),
            kelvin => kelvin.as_u64()?.try_into().ok().map(Some),
        };
        match text("setting").as_deref() {
            Some(NIGHT_LIGHT) => Some(Step::NightLight { before: enabled("before")?, after: enabled("after")? }),
            Some(NIGHT_COLOR) => Some(Step::NightColor { before: kelvin("before")?, after: kelvin("after")? }),
            Some(DOWNLOADS) => Some(Step::Downloads { before: mode("before")?, after: mode("after")? }),
            Some(_) => None,
            None => Some(Step::Task { path: text("task")?, before: enabled("before")?, after: enabled("after")? }),
        }
    }
}

impl Change {
    /// Whether it can be undone, as `undo_states` says of several.
    #[cfg(test)]
    pub fn undo_state(&self) -> Undo {
        undo_states(std::slice::from_ref(self)).pop().unwrap_or(Undo::Never)
    }

    /// Whether undoing it takes administrator rights.
    pub fn needs_admin(&self) -> bool {
        self.steps.iter().any(machine::needs_admin)
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "at": self.at.to_rfc3339(),
            "title": self.title,
            "detail": self.detail,
            "steps": self.steps.iter().map(Step::to_json).collect::<Vec<_>>(),
            "lasting": self.lasting,
            "undone": self.undone.map(|when| when.to_rfc3339()),
        })
    }

    fn from_json(change: &Value) -> Option<Change> {
        let text = |name: &str| change.get(name)?.as_str().map(str::to_owned);
        let steps = change.get("steps")?.as_array()?;
        Some(Change {
            id: change.get("id")?.as_u64()?,
            at: state::parse_time(&text("at")?)?,
            title: text("title")?,
            detail: text("detail").unwrap_or_default(),
            steps: steps.iter().map(Step::from_json).collect::<Option<_>>()?,
            lasting: text("lasting"),
            undone: text("undone").and_then(|when| state::parse_time(&when)),
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> =
        text.chars().map(|digit| digit.to_digit(16).map(|digit| digit as u8)).collect::<Option<_>>()?;
    let (pairs, []) = digits.as_chunks::<2>() else { return None };
    Some(pairs.iter().map(|[high, low]| high << 4 | low).collect())
}

/// The list of changes, by its file.
#[derive(Clone, Debug)]
pub struct Journal(pub PathBuf);

/// The list of this PC. A test gets one of its own.
pub fn journal() -> Journal {
    if cfg!(test) {
        return Journal(std::env::temp_dir().join(format!("update-check-test-changes-{}.json", std::process::id())));
    }
    Journal(state::data_file().with_file_name("changes.json"))
}

/// What the file holds, oldest first.
#[derive(Clone, Default)]
struct Saved {
    changes: Vec<Change>,
    /// Entries another version wrote in a way this one can't read. They are not shown or guessed at, but stay in the
    /// file, as they may be the only way back for that version.
    unread: Vec<Value>,
}

fn id_of(entry: &Value) -> u64 {
    entry.get("id").and_then(Value::as_u64).unwrap_or(0)
}

impl Saved {
    fn next_id(&self) -> u64 {
        let ids = self.changes.iter().map(|change| change.id).chain(self.unread.iter().map(id_of));
        ids.max().unwrap_or(0).saturating_add(1)
    }
}

impl Journal {
    fn read(&self) -> io::Result<Saved> {
        let bytes = match std::fs::read(&self.0) {
            Ok(bytes) => bytes,
            Err(error) if state::says_it_is_gone(&error, &self.0) => return Ok(Saved::default()),
            Err(error) => return Err(error),
        };
        let file: Option<Map<String, Value>> = serde_json::from_slice(&bytes).ok();
        let Some(Value::Array(entries)) = file.and_then(|mut file| file.remove("changes")) else {
            return self.start_again();
        };
        let mut saved = Saved::default();
        for entry in entries {
            match Change::from_json(&entry) {
                Some(change) => saved.changes.push(change),
                None => saved.unread.push(entry),
            }
        }
        Ok(saved)
    }

    /// Begins a new list in place of a damaged one, which is kept beside it for whoever can read more from it. The
    /// new one says so, as what was on the old one can't be undone here anymore.
    fn start_again(&self) -> io::Result<Saved> {
        let kept = state::free_backup(&self.0);
        let name = kept.file_name().unwrap_or_default().to_string_lossy();
        let note = Change {
            id: 1,
            at: state::local_now(),
            title: "Started a new list".to_owned(),
            detail: "The list of changes before this one was damaged and couldn't be read.".to_owned(),
            steps: Vec::new(),
            lasting: Some(format!("What was on it can't be undone here. It is kept as {name} beside the checklist.")),
            undone: None,
        };
        let saved = Saved { changes: vec![note], unread: Vec::new() };
        // The damaged one stays in its place until the new one is there. Without either, nothing would seem to have
        // been changed.
        if let Err(error) = std::fs::copy(&self.0, &kept).and_then(|_| self.write(saved.clone())) {
            let _ = std::fs::remove_file(&kept);
            return Err(error);
        }
        applog::warning("changes", format!("The list of changes was damaged. It is kept as {}", kept.display()));
        Ok(saved)
    }

    fn write(&self, Saved { mut changes, unread }: Saved) -> io::Result<()> {
        while changes.len() > KEPT {
            // Not the newest, which may just have been added.
            let older = &changes[..changes.len() - 1];
            let spent = older.iter().position(|change| change.steps.is_empty() || change.undone.is_some());
            changes.remove(spent.unwrap_or(0));
        }
        let mut entries: Vec<Value> = changes.iter().map(Change::to_json).chain(unread).collect();
        entries.sort_by_key(id_of);
        state::save_json(&json!({ "changes": entries }), &self.0)
    }

    /// The changes, newest first.
    pub fn list(&self) -> io::Result<Vec<Change>> {
        let _hold = hold();
        let mut changes = self.read()?.changes;
        changes.reverse();
        Ok(changes)
    }

    /// Where this app has put the user's folders so far.
    pub fn folder_places(&self) -> Vec<Place> {
        let steps = self.list().unwrap_or_default().into_iter().flat_map(|change| change.steps);
        let after = |step| if let Step::Folders { after, .. } = step { after } else { Vec::new() };
        steps.flat_map(after).collect()
    }

    /// Writes a change down before it is made, and returns its id.
    pub fn begin(&self, title: &str, detail: &str, steps: Vec<Step>, lasting: Option<&str>) -> io::Result<u64> {
        let _hold = hold();
        let mut saved = self.read()?;
        let at = state::local_now();
        let id = saved.next_id();
        saved.changes.push(Change {
            id,
            at,
            title: title.to_owned(),
            detail: detail.to_owned(),
            steps,
            lasting: lasting.map(str::to_owned),
            undone: None,
        });
        self.write(saved)?;
        Ok(id)
    }

    /// Cuts a change that only half worked down to what it did, with the title and detail `says` has for that. One
    /// that did nothing is taken off the list. Returns the steps that are left.
    pub fn keep_what_changed(&self, id: u64, steps: &[Step], says: impl Fn(&[Step]) -> (String, String)) -> Vec<Step> {
        let changed = what_changed(steps);
        if changed.is_empty() {
            self.forget(id);
            return changed;
        }
        self.update(|changes| {
            if let Some(change) = changes.iter_mut().find(|change| change.id == id) {
                (change.title, change.detail) = says(&changed);
                change.steps.clone_from(&changed);
            }
        });
        changed
    }

    /// Takes a change off the list that wasn't made after all.
    pub fn forget(&self, id: u64) {
        self.update(|changes| changes.retain(|change| change.id != id));
    }

    /// Gives a change the title it has once it is made.
    pub fn retitle(&self, id: u64, title: &str) {
        self.update(|changes| {
            if let Some(change) = changes.iter_mut().find(|change| change.id == id) {
                change.title = title.to_owned();
            }
        });
    }

    /// Writes down what can't be undone. `lasting` says how to get it back, if there is a way.
    pub fn note(&self, title: &str, detail: &str, lasting: &str) {
        if let Err(error) = self.begin(title, detail, Vec::new(), Some(lasting)) {
            applog::warning("changes", format!("Couldn't write down {title:?}: {error}"));
        }
    }

    fn update(&self, change: impl FnOnce(&mut Vec<Change>)) {
        let _hold = hold();
        let updated = self.read().and_then(|mut saved| {
            change(&mut saved.changes);
            self.write(saved)
        });
        if let Err(error) = updated {
            applog::warning("changes", format!("Couldn't write the list of changes: {error}"));
        }
    }

    /// Sets the values, going on past one that fails, and says for each how it went. What was there before is
    /// written down first; without that, nothing is changed. Values that are already as wanted stay out of it.
    pub fn set(&self, title: &str, detail: &str, sets: &[Set]) -> Vec<io::Result<()>> {
        let steps: Vec<Option<Step>> = sets.iter().map(Set::step).collect();
        if steps.iter().all(Option::is_none) {
            return sets.iter().map(|_| Ok(())).collect();
        }
        let id = match self.begin(title, detail, steps.iter().flatten().cloned().collect(), None) {
            Ok(id) => id,
            Err(error) => {
                let failed = || io::Error::new(error.kind(), format!("can't write down how to undo it: {error}"));
                return sets.iter().map(|_| Err(failed())).collect();
            }
        };
        let results: Vec<io::Result<()>> = sets
            .iter()
            .zip(&steps)
            .map(|(set, step)| if step.is_none() { Ok(()) } else { put(&set.key, &set.value, set.to.as_ref()) })
            .collect();
        for (set, result) in sets.iter().zip(&results) {
            if let Err(error) = result {
                applog::warning("changes", format!("Couldn't set {} in {}: {error}", set.value, set.key));
            }
        }
        if !steps.iter().zip(&results).any(|(step, result)| step.is_some() && result.is_ok()) {
            self.forget(id);
        }
        results
    }

    /// Brings the steps about as one change, of this account and of the whole PC. What takes an administrator comes
    /// first, so a "no" there changes nothing. `says` is the change's title and detail for the steps it is of, which
    /// are fewer once it only half worked. The error is for the user.
    pub fn apply(&self, steps: Vec<Step>, says: impl Fn(&[Step]) -> (String, String)) -> Result<(), String> {
        self.apply_each(vec![(steps, says)]).pop().unwrap_or(Ok(()))
    }

    /// Does the same for several changes, with a single question from Windows for them all. Each is on the list by
    /// itself, and is made whatever becomes of the others.
    pub fn apply_each<S>(&self, changes: Vec<(Vec<Step>, S)>) -> Vec<Result<(), String>>
    where
        S: Fn(&[Step]) -> (String, String),
    {
        let write_down = |(steps, says): &(Vec<Step>, S)| {
            let (title, detail) = says(steps);
            self.begin(&title, &detail, steps.clone(), None)
                .map_err(|error| format!("Nothing changed: the way back can't be written down. ({error})"))
        };
        let entries: Vec<Result<u64, String>> = changes.iter().map(write_down).collect();
        let mut admin: Vec<Vec<&Step>> = Vec::new();
        for ((steps, _), entry) in changes.iter().zip(&entries) {
            // Of one that isn't written down, none.
            admin.push(steps.iter().filter(|step| entry.is_ok() && machine::needs_admin(step)).collect());
        }
        let admin: Vec<&[&Step]> = admin.iter().map(Vec::as_slice).collect();
        let results = machine::apply_each(&admin, false);
        let changes = changes.into_iter().zip(entries).zip(results);
        changes.map(|(((steps, says), entry), result)| self.finish(entry?, steps, result, says)).collect()
    }

    /// Makes what is left of a change once what takes an administrator is through with this `result`.
    fn finish(
        &self,
        id: u64,
        mut steps: Vec<Step>,
        result: Result<(), machine::Failed>,
        says: impl Fn(&[Step]) -> (String, String),
    ) -> Result<(), String> {
        let (mut result, refused) = match result {
            Ok(()) => (Ok(()), Vec::new()),
            Err(failed) => (Err(failed.error), failed.refused),
        };
        if result.is_ok() {
            for step in &steps {
                if let Err(error) = make(step, false) {
                    applog::warning("changes", format!("Couldn't do {step:?}: {error}"));
                    result = Err(format!("Windows didn't let Update Check change everything: {error}"));
                }
            }
        }
        let Err(error) = result else { return Ok(()) };
        applog::warning("changes", format!("{}: {error}", says(&steps).0));
        // One Windows is still working on may yet be made.
        if error == machine::STILL_RUNNING {
            return Err(error);
        }
        // Some don't show before a restart, so what is there now doesn't tell that these weren't made.
        steps.retain(|step| !refused.contains(step));
        let made = self.keep_what_changed(id, &steps, says);
        if made.is_empty() {
            return Err(error);
        }
        let notes = notes(made.iter()).iter().map(|note| format!(" {note}")).collect::<String>();
        Err(format!("{error} What did change is under Settings > Changes, where you can undo it.{notes}"))
    }

    /// Moves the user's folders as one change. Returns what the user should know about it, if anything. The error is
    /// for them too, and nothing has moved then.
    pub fn move_folders(
        &self,
        title: &str,
        detail: &str,
        before: Vec<Place>,
        after: Vec<Place>,
    ) -> io::Result<Option<String>> {
        let step = Step::Folders { before, after };
        let id = self.begin(title, detail, vec![step.clone()], None).map_err(|error| {
            io::Error::other(format!("Nothing was moved: the way back can't be written down. ({error})"))
        })?;
        let result = make(&step, false);
        if result.is_err() {
            self.keep_what_changed(id, &[step], |_| (title.to_owned(), detail.to_owned()));
        }
        result
    }

    /// Puts back what was there before a change, and says how that went. What was changed again since then stays
    /// as it is, and what can't be read right now stays on the list for another time. `confirmed` is the change as
    /// the user saw it: a list that was replaced meanwhile, as when the file was damaged and began anew, can hold
    /// another one under the same number.
    pub fn undo(&self, confirmed: &Change) -> Result<String, String> {
        let id = confirmed.id;
        let changes = self.list().map_err(|error| format!("The list of changes can't be read: {error}"))?;
        let Some(change) = changes.into_iter().find(|change| change.id == id) else {
            return Err("It isn't on the list anymore.".to_owned());
        };
        if (change.at, &change.steps) != (confirmed.at, &confirmed.steps) {
            return Err("The list changed in the meantime. Look at it again.".to_owned());
        }
        if change.undone.is_some() {
            return Err("It is undone already.".to_owned());
        }
        let is_in_use = self.0 == journal().0;
        let now = now_of(&change.steps.iter().collect::<Vec<_>>());
        // Steps back at what they were before count as undone; others were changed to something new.
        let (mut standing, mut unread, mut changed) = (Vec::new(), Vec::new(), 0);
        for (step, now) in change.steps.iter().zip(&now) {
            if step.stands(now) {
                standing.push(step);
            } else if *now == Found::Unread {
                unread.push(step.clone());
            } else if !step.is_back(now) {
                changed += 1;
            }
        }
        if standing.is_empty() {
            return Err(match changed {
                _ if !unread.is_empty() => "What it changed can't be read right now. If it is about a monitor or a \
                                            sound device, connect that first, then try again."
                    .to_owned(),
                0 => "There is nothing to undo: everything is as it was before.".to_owned(),
                _ => "There is nothing to undo: it was changed again since.".to_owned(),
            });
        }
        // First what Windows may refuse, so a "no" there leaves the whole change as it was.
        let admin: Vec<&Step> = standing.iter().copied().filter(|step| machine::needs_admin(step)).collect();
        machine::apply(&admin, true).map_err(|failed| {
            let maybe: Vec<&Step> = admin.iter().copied().filter(|step| !failed.refused.contains(step)).collect();
            undone_partly(failed.error, &maybe, &now_of(&maybe))
        })?;
        let (mut back, mut failed, mut notes) = (Vec::new(), None, Vec::new());
        for step in standing {
            match make(step, true) {
                Ok(note) => {
                    back.push(step);
                    notes.extend(note.filter(|note| !notes.contains(note)));
                }
                Err(error) if folders::was_stopped(&error) => return Ok(error.to_string()),
                // It says itself that nothing was moved, and why.
                Err(error) if matches!(step, Step::Folders { .. }) => return Err(error.to_string()),
                Err(error) => {
                    applog::warning("changes", format!("Couldn't undo {step:?}: {error}"));
                    failed = Some(error);
                }
            }
        }
        // Whatever failed, the windows go by what is back.
        setup::announce_values(back.into_iter().filter_map(|step| match step {
            Step::Registry { key, value, .. } => Some((key.as_str(), value.as_str())),
            _ => None,
        }));
        if let Some(error) = failed {
            return Err(format!("Windows couldn't put everything back: {error}"));
        }
        applog::info("changes", format!("Undid {:?} of {}", change.title, change.at.format("%Y-%m-%d %H:%M")));
        let text = undone(changed, &notes, unread.len());
        // The user's folders can have taken the list along.
        let list = if is_in_use { journal() } else { self.clone() };
        list.update(|changes| {
            if let Some(change) = changes.iter_mut().find(|change| change.id == id) {
                if unread.is_empty() {
                    change.undone = Some(state::local_now());
                } else {
                    change.steps = unread;
                }
            }
        });
        Ok(text)
    }
}

/// What the user should know about these steps of an administrator, each thing once.
fn notes<'a>(steps: impl Iterator<Item = &'a Step>) -> Vec<String> {
    let mut notes = Vec::new();
    for note in steps.filter_map(tweaks::note) {
        if !notes.contains(&note) {
            notes.push(note);
        }
    }
    notes
}

/// What to say when Windows didn't undo everything: the error, and what the user should know about those of the
/// `steps` that are back even so, by what is there `now`.
fn undone_partly(error: String, steps: &[&Step], now: &[Found]) -> String {
    let back = steps.iter().zip(now).filter(|(step, now)| step.is_back(now)).map(|(step, _)| *step);
    let notes = notes(back);
    if error == machine::STILL_RUNNING || notes.is_empty() {
        return error;
    }
    format!("{error} Part of it is back as it was. {}", notes.join(" "))
}

/// What to say once a change is undone: how many settings were left alone because they were changed again since, what
/// the user should know, and how many couldn't be read.
fn undone(changed: usize, notes: &[String], unread: usize) -> String {
    let mut text = match changed {
        0 if notes.is_empty() && unread == 0 => "Undone. Everything is as it was before.".to_owned(),
        0 => "Undone.".to_owned(),
        1 => "Undone, except for 1 setting that was changed again since.".to_owned(),
        _ => format!("Undone, except for {changed} settings that were changed again since."),
    };
    for note in notes {
        text.push_str(&format!(" {note}"));
    }
    match unread {
        0 => {}
        1 => text.push_str(" 1 setting can't be read right now and stays on the list."),
        _ => text.push_str(&format!(" {unread} settings can't be read right now and stay on the list.")),
    }
    text
}

/// What is there now instead of what the steps were to bring about, without the places that hold what they held
/// before. A place can also hold something else by now, set by Windows or another program in the meantime. Then the
/// step gets that, except for one of `tweaks`, which only undoes what this app sets itself. A step whose place can't be
/// read may have been made, so it stays as it was written down.
fn what_changed(steps: &[Step]) -> Vec<Step> {
    let changed = |(step, now): (&Step, Found)| match (step, now) {
        // Removed or not, there is nothing between.
        (Step::Firewall { .. }, now) => step.stands(&now).then(|| step.clone()),
        (_, now) if step.is_back(&now) => None,
        (_, Found::Unread) => Some(step.clone()),
        (Step::Tweak { .. }, now) => step.stands(&now).then(|| step.clone()),
        (_, Found::There(now)) => Some(now),
        (_, Found::Gone) => None,
    };
    steps.iter().zip(now_of(&steps.iter().collect::<Vec<_>>())).filter_map(changed).collect()
}

/// Does a step that needs no administrator, or with `back` undoes it. The others are up to `machine`. Returns what
/// the user should know about it, if anything.
fn make(step: &Step, back: bool) -> io::Result<Option<String>> {
    let made = match step {
        Step::Folders { before, after } if back => {
            // Not just as it was before: files that were at the other place all along come too.
            let now = || format!("Your files are on {} now.", folders::drives(before));
            return Ok(Some(folders::relocate(after, before)?.unwrap_or_else(now)));
        }
        Step::Folders { before, after } => return folders::relocate(before, after),
        Step::Registry { key, value, before, after } => put(key, value, if back { before } else { after }.as_ref()),
        Step::NightLight { before, after } => night_light::schedule(if back { *before } else { *after }),
        Step::NightColor { before, after } => night_light::set_color(if back { *before } else { *after }),
        Step::Sound { kind, used, before, after } => {
            sound::make_default(*kind, *used, if back { before } else { after })
        }
        Step::RefreshRate { display, before, after } => {
            display::set_rate(display, if back { *before } else { *after }, true)
        }
        Step::Store { setting, before, after } => store::set(*setting, if back { *before } else { *after }),
        Step::Power { part, before, after } => power::set(*part, if back { before } else { after }),
        Step::Task { path, before, after } if tips::has(path) => {
            tips::switch(path, if back { *before } else { *after })
        }
        Step::Service { .. }
        | Step::Task { .. }
        | Step::Firewall { .. }
        | Step::Downloads { .. }
        | Step::Driver { .. } => Ok(()),
        Step::Tweak { place, .. } => {
            if tweaks::is_shortcut_arrow(place) {
                setup::announce_file_types();
            }
            return Ok(tweaks::note(step));
        }
    };
    made.map(|()| None)
}

fn put(key: &str, value: &str, data: Option<&RegData>) -> io::Result<()> {
    match data {
        Some(data) => system::create_reg_data(Hive::CurrentUser, key, value, data),
        None => system::delete_reg_value(Hive::CurrentUser, key, value),
    }
}

/// The first error, if one of the values couldn't be set.
pub fn all(results: Vec<io::Result<()>>) -> io::Result<()> {
    results.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::{TestDir, missing_drive, temp_dir};
    use crate::system::TestKey;

    fn dword(key: &TestKey, value: &str) -> Option<u32> {
        system::reg_dword(Hive::CurrentUser, key, value)
    }

    fn journal_in(dir: &TestDir) -> Journal {
        Journal(dir.join("changes.json"))
    }

    #[test]
    fn undoing_puts_every_value_back_as_it_was() {
        let (key, dir) = (TestKey::new("changes-undo"), temp_dir("changes-undo"));
        let journal = journal_in(&dir);
        system::create_reg_dword(Hive::CurrentUser, &key, "Was", 7).unwrap();
        // Not a DWORD before, and text nothing may expand on the way.
        let text = RegData { kind: 2, bytes: "%TEMP%\\x\0".encode_utf16().flat_map(u16::to_le_bytes).collect() };
        system::create_reg_data(Hive::CurrentUser, &key, "Text", &text).unwrap();
        let sets = [
            Set::dword(&key, "Was", 0),
            Set::dword(&key, "Text", 0),
            Set::dword(&key, "New", 0),
            Set { key: key.to_string(), value: "Gone".to_owned(), to: None },
        ];
        assert!(all(journal.set("Turned off a test", "Nothing real.", &sets)).is_ok());
        assert_eq!([dword(&key, "Was"), dword(&key, "Text"), dword(&key, "New")], [Some(0); 3]);

        let list = journal.list().unwrap();
        assert_eq!(list.len(), 1);
        // The value that wasn't there, and still isn't, is no change.
        assert_eq!(list[0].steps.len(), 3);
        assert_eq!(list[0].undo_state(), Undo::Possible);
        assert!(!list[0].needs_admin());

        assert_eq!(journal.undo(&list[0]).unwrap(), "Undone. Everything is as it was before.");
        assert_eq!(dword(&key, "Was"), Some(7));
        assert_eq!(system::reg_data(Hive::CurrentUser, &key, "Text"), Some(text));
        assert_eq!(system::reg_data(Hive::CurrentUser, &key, "New"), None);
        let list = journal.list().unwrap();
        assert_eq!(list[0].undo_state(), Undo::Done);
        assert!(journal.undo(&list[0]).is_err());
    }

    #[test]
    fn what_cant_be_read_stays_on_the_list() {
        let (key, dir) = (TestKey::new("changes-unread"), temp_dir("changes-unplugged"));
        let journal = journal_in(&dir);
        let value = Step::Registry {
            key: key.to_string(),
            value: "A".to_owned(),
            before: None,
            after: Some(RegData::dword(0)),
        };
        let unplugged = Step::RefreshRate { display: "No such monitor".to_owned(), before: 60, after: 144 };
        system::create_reg_dword(Hive::CurrentUser, &key, "A", 0).unwrap();
        journal.begin("Test", "", vec![value, unplugged.clone()], None).unwrap();
        let list = journal.list().unwrap();
        assert_eq!(list[0].undo_state(), Undo::Possible);
        assert_eq!(journal.undo(&list[0]).unwrap(), "Undone. 1 setting can't be read right now and stays on the list.");
        assert_eq!(dword(&key, "A"), None);

        let list = journal.list().unwrap();
        assert_eq!((&list[0].steps, list[0].undone.is_none()), (&vec![unplugged], true));
        assert_eq!(list[0].undo_state(), Undo::Unread);
        assert!(journal.undo(&list[0]).unwrap_err().contains("connect that first"));
        assert_eq!(journal.list().unwrap(), list);
    }

    #[test]
    fn a_task_that_cant_be_read_is_not_taken_for_a_gone_one() {
        let (key, dir) = (TestKey::new("changes-tasks"), temp_dir("changes-tasks"));
        let journal = journal_in(&dir);
        let value = Step::Registry {
            key: key.to_string(),
            value: "A".to_owned(),
            before: None,
            after: Some(RegData::dword(0)),
        };
        let task = |path: &str| Step::Task { path: path.to_owned(), before: true, after: false };
        // Task Scheduler refuses to look for a name with a colon.
        let (unread, gone) = (task(r"\Not:a name"), task(r"\No such task"));
        assert_eq!(now_of(&[&gone, &unread]), [Found::Gone, Found::Unread]);
        assert_eq!(what_changed(&[gone.clone(), unread.clone()]), std::slice::from_ref(&unread));

        system::create_reg_dword(Hive::CurrentUser, &key, "A", 0).unwrap();
        journal.begin("Test", "", vec![unread.clone(), value, gone], None).unwrap();
        let list = journal.list().unwrap();
        assert_eq!(list[0].undo_state(), Undo::Possible);
        assert_eq!(
            journal.undo(&list[0]).unwrap(),
            "Undone, except for 1 setting that was changed again since. 1 setting can't be read right now and stays on \
             the list."
        );
        assert_eq!(dword(&key, "A"), None);
        let list = journal.list().unwrap();
        assert_eq!((&list[0].steps, list[0].undone.is_none()), (&vec![unread], true));
        assert_eq!(list[0].undo_state(), Undo::Unread);
    }

    #[test]
    fn what_the_user_should_know_is_said_in_every_case() {
        let restart = ["Restart the PC for it to take effect.".to_owned()];
        assert_eq!(undone(0, &restart, 0), "Undone. Restart the PC for it to take effect.");
        assert_eq!(
            undone(1, &restart, 2),
            "Undone, except for 1 setting that was changed again since. Restart the PC for it to take effect. 2 settings \
             can't be read right now and stay on the list."
        );
        assert_eq!(undone(2, &[], 0), "Undone, except for 2 settings that were changed again since.");
    }

    #[test]
    fn a_restart_is_asked_for_also_when_only_part_of_it_worked() {
        let tweak = |name: &str, before: &str, after: &str| Step::Tweak {
            place: tweaks::Place::from_name(name).unwrap(),
            before: before.to_owned(),
            after: after.to_owned(),
            at: state::local_now(),
        };
        let (queue, tick) = (r"SYSTEM\A\MouseDataQueueSize", "boot useplatformtick");
        let steps = [tweak(queue, "dword 20", "dword 100"), tweak(tick, "yes", "none")];
        let service = Step::Service { name: "PcaSvc".to_owned(), before: Start::Manual, after: Start::Disabled };
        let window = tweak("tcp receive window", "disabled", "normal");
        let restart = "Restart the PC for it to take effect.";
        assert_eq!(notes([&steps[0], &service, &steps[1], &window].into_iter()), [restart], "only once");
        assert!(notes([&service, &window].into_iter()).is_empty(), "they work at once");

        let error = "Windows couldn't change it. (error 1)";
        let is_back = [tweak(queue, "dword 20", "dword 20"), tweak(tick, "yes", "yes")].map(Found::There);
        let stands = steps.clone().map(Found::There);
        let said = |error: &str, steps: &[&Step], now: &[Found]| undone_partly(error.to_owned(), steps, now);
        let both = [&steps[0], &steps[1]];
        let partly = format!("{error} Part of it is back as it was. {restart}");
        assert_eq!(said(error, &both, &is_back), partly);
        assert_eq!(said(error, &both, &[is_back[0].clone(), stands[1].clone()]), partly);
        assert_eq!(said(error, &both, &stands), error, "nothing seems to be back");
        assert_eq!(said(error, &both, &[Found::Unread, Found::Unread]), error);
        assert_eq!(said(error, &[], &[]), error, "Windows refused all of it");
        let window_is_back = Found::There(tweak("tcp receive window", "disabled", "disabled"));
        assert_eq!(said(error, &[&window], &[window_is_back]), error);
        assert_eq!(said(machine::STILL_RUNNING, &both, &is_back), machine::STILL_RUNNING);
    }

    #[test]
    fn what_was_changed_since_is_left_alone() {
        let (key, dir) = (TestKey::new("changes-since"), temp_dir("changes-since"));
        let journal = journal_in(&dir);
        let sets = [Set::dword(&key, "A", 0), Set::dword(&key, "B", 0)];
        assert!(all(journal.set("Test", "", &sets)).is_ok());
        system::create_reg_dword(Hive::CurrentUser, &key, "A", 5).unwrap();
        let list = journal.list().unwrap();
        assert_eq!(journal.undo(&list[0]).unwrap(), "Undone, except for 1 setting that was changed again since.");
        assert_eq!([dword(&key, "A"), dword(&key, "B")], [Some(5), None]);

        assert!(all(journal.set("Test", "", &sets)).is_ok());
        for value in ["A", "B"] {
            system::create_reg_dword(Hive::CurrentUser, &key, value, 1).unwrap();
        }
        let list = journal.list().unwrap();
        assert_eq!(list[0].undo_state(), Undo::Over);
        assert!(journal.undo(&list[0]).unwrap_err().contains("changed again"));
        assert_eq!([dword(&key, "A"), dword(&key, "B")], [Some(1); 2]);
    }

    #[test]
    fn only_the_change_the_user_saw_is_undone() {
        let (key, dir) = (TestKey::new("changes-other"), temp_dir("changes-other"));
        let journal = journal_in(&dir);
        assert!(all(journal.set("Seen", "", &[Set::dword(&key, "A", 1)])).is_ok());
        let seen = journal.list().unwrap().remove(0);
        // The list begins anew, and its first change gets the number the other one had.
        std::fs::remove_file(dir.join("changes.json")).unwrap();
        assert!(all(journal.set("Other", "", &[Set::dword(&key, "B", 1)])).is_ok());
        let other = journal.list().unwrap().remove(0);
        assert_eq!(other.id, seen.id);

        assert!(journal.undo(&seen).unwrap_err().contains("in the meantime"));
        assert_eq!([dword(&key, "A"), dword(&key, "B")], [Some(1); 2]);
        assert!(journal.undo(&other).is_ok());
        assert_eq!([dword(&key, "A"), dword(&key, "B")], [Some(1), None]);
    }

    #[test]
    fn a_change_something_else_put_back_counts_as_undone() {
        let (key, dir) = (TestKey::new("changes-back"), temp_dir("changes-back"));
        let journal = journal_in(&dir);
        system::create_reg_dword(Hive::CurrentUser, &key, "A", 1).unwrap();
        assert!(all(journal.set("One", "", &[Set::dword(&key, "A", 0), Set::dword(&key, "B", 0)])).is_ok());
        journal.note("Two", "", "Gone.");
        assert!(all(journal.set("Three", "", &[Set::dword(&key, "C", 0)])).is_ok());
        system::create_reg_dword(Hive::CurrentUser, &key, "A", 1).unwrap();
        // One of two is back, and the other still stands.
        let states = |journal: &Journal| undo_states(&journal.list().unwrap());
        assert_eq!(states(&journal), [Undo::Possible, Undo::Never, Undo::Possible]);
        system::delete_reg_value(Hive::CurrentUser, &key, "B").unwrap();
        assert_eq!(states(&journal), [Undo::Possible, Undo::Never, Undo::Done]);
        let list = journal.list().unwrap();
        assert!(journal.undo(&list[2]).unwrap_err().contains("as it was before"));
    }

    #[test]
    fn a_change_that_ends_halfway_can_be_undone() {
        let (key, dir) = (TestKey::new("changes-halfway"), temp_dir("changes-halfway"));
        let journal = journal_in(&dir);
        let step = |key: &str, before, after| Step::Registry {
            key: key.to_owned(),
            value: "A".to_owned(),
            before,
            after: Some(RegData::dword(after)),
        };
        // Longer than Windows lets a key's name be, so it can't be set.
        let never = step(&format!(r"{}\{}", &*key, "x".repeat(300)), None, 1);
        let says = |steps: &[Step]| (format!("Changed {}", steps.len()), String::new());
        let error = journal.apply(vec![step(&key, None, 1), never.clone()], says).unwrap_err();
        assert!(error.ends_with("where you can undo it."), "{error}");
        let list = journal.list().unwrap();
        assert_eq!(list[0].steps, [step(&key, None, 1)]);
        assert_eq!(list[0].title, "Changed 1", "not what was meant to change");
        assert_eq!(journal.undo(&list[0]).unwrap(), "Undone. Everything is as it was before.");
        assert_eq!(dword(&key, "A"), None);

        let error = journal.apply(vec![never], says).unwrap_err();
        assert!(!error.contains("undo"), "{error}");
        assert_eq!(journal.list().unwrap().len(), 1, "nothing changed, nothing to undo");

        // Neither what it was nor what it was to be, as when another program set it in the meantime.
        system::create_reg_dword(Hive::CurrentUser, &key, "A", 3).unwrap();
        let was = Some(RegData::dword(1));
        assert_eq!(what_changed(&[step(&key, was.clone(), 2)]), [step(&key, was, 3)]);

        // Whether this one was made can't be told, unlike a service that isn't there.
        let unplugged = Step::RefreshRate { display: "No such monitor".to_owned(), before: 60, after: 144 };
        let gone = Step::Service { name: "NoSuchService".to_owned(), before: Start::Manual, after: Start::Disabled };
        let id = journal.begin("Test", "", vec![unplugged.clone(), gone.clone()], None).unwrap();
        let left = journal.keep_what_changed(id, &[unplugged.clone(), gone], says);
        assert_eq!(left, std::slice::from_ref(&unplugged));
        assert_eq!(journal.list().unwrap()[0].steps, [unplugged]);
    }

    #[test]
    fn several_changes_at_once_are_each_on_the_list() {
        let (key, dir) = (TestKey::new("changes-several"), temp_dir("changes-several"));
        let journal = journal_in(&dir);
        let step = |value: &str| Step::Registry {
            key: key.to_string(),
            value: value.to_owned(),
            before: None,
            after: Some(RegData::dword(1)),
        };
        // Not the app's to change, so it is refused before Windows is asked.
        let never = Step::Service { name: "WinDefend".to_owned(), before: Start::Auto, after: Start::Disabled };
        let says = |title: &'static str| move |_: &[Step]| (title.to_owned(), String::new());
        let changes = vec![
            (vec![step("A")], says("First")),
            (vec![never, step("B")], says("Second")),
            (vec![step("C")], says("Third")),
        ];
        let results = journal.apply_each(changes);
        assert!(results[0].is_ok() && results[1].is_err() && results[2].is_ok(), "{results:?}");
        let titles: Vec<String> = journal.list().unwrap().into_iter().map(|change| change.title).collect();
        assert_eq!(titles.len(), 2, "{titles:?}");
        assert!(titles.contains(&"First".to_owned()) && titles.contains(&"Third".to_owned()));
        assert_eq!(["A", "B", "C"].map(|value| dword(&key, value)), [Some(1), None, Some(1)]);
    }

    #[test]
    fn nothing_changes_unless_it_can_be_written_down() {
        let (key, dir) = (TestKey::new("changes-first"), temp_dir("changes-first"));
        // A folder where the file belongs: it can be neither read nor written.
        let journal = Journal(dir.to_path_buf());
        let results = journal.set("Test", "", &[Set::dword(&key, "A", 0)]);
        assert!(results[0].as_ref().unwrap_err().to_string().contains("undo"));
        assert_eq!(dword(&key, "A"), None);
    }

    /// Taken for an empty one, it would be replaced as soon as its drive is back.
    #[test]
    fn a_list_that_cant_be_reached_isnt_an_empty_one() {
        let dir = temp_dir("changes-away");
        assert!(journal_in(&dir).list().unwrap().is_empty());
        assert!(Journal(missing_drive().join("UpdateCheck").join("changes.json")).list().is_err());
    }

    #[test]
    fn a_value_that_is_as_wanted_already_is_no_change() {
        let (key, dir) = (TestKey::new("changes-same"), temp_dir("changes-same"));
        let journal = journal_in(&dir);
        system::create_reg_dword(Hive::CurrentUser, &key, "A", 0).unwrap();
        assert!(all(journal.set("Test", "", &[Set::dword(&key, "A", 0)])).is_ok());
        assert!(journal.list().unwrap().is_empty());
        assert!(!journal.0.exists());
    }

    #[test]
    fn the_list_survives_the_file() {
        let dir = temp_dir("changes-file");
        let journal = journal_in(&dir);
        let steps = vec![
            Step::Registry {
                key: r"Software\Some\Key".to_owned(),
                value: "Value".to_owned(),
                before: Some(RegData::binary(&[3, 0, 255])),
                after: None,
            },
            Step::Service { name: "DiagTrack".to_owned(), before: Start::DelayedAuto, after: Start::Disabled },
            Step::Task { path: r"\Microsoft\Windows\A\B".to_owned(), before: true, after: false },
            Step::NightLight { before: false, after: true },
            Step::NightColor { before: None, after: Some(3691) },
            Step::Downloads { before: 3, after: 0 },
            Step::Driver { before: "9.1.412.2015".to_owned(), after: "10.75.324.2025".to_owned() },
        ];
        let first = journal.begin("One", "Detail.", steps.clone(), None).unwrap();
        journal.note("Two", "", "Gone for good.");
        let list = journal.list().unwrap();
        assert_eq!(list.iter().map(|change| change.title.as_str()).collect::<Vec<_>>(), ["Two", "One"]);
        assert_eq!(list[0].undo_state(), Undo::Never);
        assert_eq!(list[0].lasting.as_deref(), Some("Gone for good."));
        assert_eq!((list[1].id, &list[1].steps), (first, &steps));
        assert!(list[1].needs_admin());
        journal.forget(first);
        assert_eq!(journal.list().unwrap().len(), 1);

        // A damaged list is kept, and a new one begins and says so. One kept earlier isn't lost for it.
        for (damaged, kept) in [("{", "changes.json.bak"), ("[]", "changes.json.bak2")] {
            std::fs::write(&journal.0, damaged).unwrap();
            let list = journal.list().unwrap();
            assert_eq!(list.len(), 1);
            assert!(list[0].lasting.as_ref().unwrap().contains(&format!("{kept} ")), "{:?}", list[0].lasting);
            assert_eq!(std::fs::read_to_string(dir.join(kept)).unwrap(), damaged);
        }
        assert_eq!(std::fs::read_to_string(dir.join("changes.json.bak")).unwrap(), "{");
        assert_eq!(journal.begin("Next", "", Vec::new(), None).unwrap(), 2);
        journal.retitle(2, "Done");
        assert_eq!(journal.list().unwrap()[0].title, "Done");
    }

    #[test]
    fn a_damaged_list_stays_until_there_is_a_new_one() {
        let dir = temp_dir("changes-damaged");
        let journal = journal_in(&dir);
        std::fs::write(&journal.0, "{").unwrap();
        // A folder where the new list is written first, so that it can't be.
        let in_the_way = dir.join("changes.json.tmp");
        std::fs::create_dir(&in_the_way).unwrap();
        for _ in 0..2 {
            assert!(journal.list().is_err());
            assert_eq!(std::fs::read_to_string(&journal.0).unwrap(), "{");
            assert!(!dir.join("changes.json.bak").exists());
        }
        std::fs::remove_dir(&in_the_way).unwrap();
        assert_eq!(journal.list().unwrap()[0].title, "Started a new list");
        assert_eq!(std::fs::read_to_string(dir.join("changes.json.bak")).unwrap(), "{");
    }

    #[test]
    fn a_step_that_cant_be_read_is_never_guessed() {
        let step = json!({ "registry": "K", "value": "V", "before": { "type": 4 }, "after": null });
        assert_eq!(Step::from_json(&step), None);
        assert_eq!(Step::from_json(&json!({ "registry": "K", "value": "V", "after": null })), None);
        assert_eq!(Step::from_json(&json!({ "service": "S", "before": "boot", "after": "disabled" })), None);
        assert_eq!(Step::from_json(&json!({ "setting": DOWNLOADS, "before": 300, "after": 0 })), None);
        assert_eq!(Step::from_json(&json!({ "setting": NIGHT_COLOR, "before": 70000, "after": 3691 })), None);
        assert_eq!(Step::from_json(&json!({ "setting": NIGHT_COLOR, "after": 3691 })), None);
        assert_eq!(Step::from_json(&json!({ "setting": "?", "task": "T", "before": true, "after": false })), None);
        let sound = Step::Sound {
            kind: sound::Kind::Microphones,
            used: sound::Use::Calls,
            before: "{old}".to_owned(),
            after: "{new}".to_owned(),
        };
        assert_eq!(Step::from_json(&sound.to_json()), Some(sound));
        let unknown = json!({ "sound": "microphones", "for": "games", "before": "{old}", "after": "{new}" });
        assert_eq!(Step::from_json(&unknown), None);
        let rate = Step::RefreshRate { display: r"\\?\DISPLAY#GSM5B7F#1".to_owned(), before: 60, after: 144 };
        assert_eq!(Step::from_json(&rate.to_json()), Some(rate));
        assert_eq!(Step::from_json(&json!({ "refresh rate of": "1", "before": -1, "after": 144 })), None);
        let store = Step::Store { setting: store::Setting::Autoplay, before: None, after: Some(false) };
        assert_eq!(Step::from_json(&store.to_json()), Some(store));
        assert_eq!(Step::from_json(&json!({ "store": "VideoAutoplay", "after": false })), None);
        let sleep = Step::Power { part: power::Part::Sleep, before: "1800".to_owned(), after: "0".to_owned() };
        assert_eq!(Step::from_json(&sleep.to_json()), Some(sleep));
        assert_eq!(Step::from_json(&json!({ "power": "lid", "before": "1", "after": "0" })), None);
        let at = |drive: &str| {
            let place =
                |folder: Folder| Place { folder, path: PathBuf::from(format!(r"{drive}\Zoe\{}", folder.name())) };
            vec![place(Folder::Videos), place(Folder::Documents)]
        };
        let moved = Step::Folders { before: at(r"C:\Users"), after: at("D:") };
        assert_eq!(Step::from_json(&moved.to_json()), Some(moved));
        let one = json!({ "folders": "moved", "before": { "Music": r"C:\a" }, "after": { "Videos": r"D:\a" } });
        assert_eq!(Step::from_json(&one), None);
        assert_eq!(Step::from_json(&json!({ "store": "VideoAutoplay", "before": 1, "after": false })), None);
        let tweak = Step::Tweak {
            place: tweaks::Place::Boot("useplatformclock".to_owned()),
            before: "yes".to_owned(),
            after: "none".to_owned(),
            at: state::local_now(),
        };
        assert_eq!(Step::from_json(&tweak.to_json()), Some(tweak));
        assert_eq!(Step::from_json(&json!({ "tweak": "boot a", "before": "yes", "after": "none" })), None);
        assert_eq!(from_hex("0fF0"), Some(vec![0x0F, 0xF0]));
        assert_eq!(from_hex("0f0"), None);
        assert_eq!(from_hex("zz"), None);
    }

    #[test]
    fn a_tweak_that_was_changed_meanwhile_isnt_on_the_list() {
        let tweak = |key: &str, name: &str, before: &str, after: &str| Step::Tweak {
            place: tweaks::Place::Value { key: key.to_owned(), name: name.to_owned() },
            before: before.to_owned(),
            after: after.to_owned(),
            at: state::local_now(),
        };
        let clock = r"SYSTEM\CurrentControlSet\Control\TimeZoneInformation";
        // One was made, one is as it was, and two hold something else: another number, and one this app can't tell.
        let made = tweak(clock, "not there", "dword 1", "none");
        let back = tweak(clock, "not there", "none", "dword 1");
        let number = tweak(clock, "Bias", "text a", "text b");
        let bytes = tweak(clock, "StandardStart", "dword 1", "none");
        let gone = tweak(r"SYSTEM\CurrentControlSet\Control\No such key", "a", "dword 1", "none");
        assert_eq!(what_changed(&[made.clone(), back, number, bytes, gone]), [made]);
    }

    #[test]
    fn a_boot_option_that_wasnt_changed_isnt_on_the_list() {
        let dir = temp_dir("changes-refused");
        let journal = journal_in(&dir);
        // One the app never changes, so it stops before Windows asks.
        let step = Step::Tweak {
            place: tweaks::Place::Boot("testsigning".to_owned()),
            before: "yes".to_owned(),
            after: "none".to_owned(),
            at: state::local_now(),
        };
        assert!(journal.apply(vec![step], |_| (String::new(), String::new())).is_err());
        assert!(journal.list().unwrap().is_empty());
    }

    #[test]
    fn the_oldest_that_cant_be_undone_make_room_first() {
        let dir = temp_dir("changes-limit");
        let journal = journal_in(&dir);
        let step = Step::Task { path: "T".to_owned(), before: true, after: false };
        let change = |id: u64, steps: Vec<Step>| Change {
            id,
            at: state::local_now(),
            title: String::new(),
            detail: String::new(),
            steps,
            lasting: None,
            undone: None,
        };
        let mut changes = vec![change(1, vec![step.clone()]), change(2, Vec::new())];
        changes.extend((3..=KEPT as u64 + 1).map(|id| change(id, vec![step.clone()])));
        journal.write(Saved { changes, unread: Vec::new() }).unwrap();
        let kept: Vec<u64> = journal.read().unwrap().changes.iter().map(|change| change.id).collect();
        assert_eq!((kept.len(), kept[0], kept[1]), (KEPT, 1, 3));

        // With nothing but changes that can be undone, the oldest goes, not a note that was just added.
        let id = journal.begin("Removed", "", Vec::new(), Some("For good.")).unwrap();
        let kept: Vec<u64> = journal.read().unwrap().changes.iter().map(|change| change.id).collect();
        assert_eq!((kept.len(), kept[0], kept.last()), (KEPT, 3, Some(&id)));
    }

    #[test]
    fn what_another_version_wrote_stays_in_the_file() {
        let dir = temp_dir("changes-unread");
        let journal = journal_in(&dir);
        let first = journal.begin("One", "", Vec::new(), None).unwrap();
        let newer = json!({
            "id": first + 1,
            "at": "2026-01-02T03:04:05+01:00",
            "title": "Turned off something new",
            "steps": [{ "something new": 1, "before": true, "after": false }],
        });
        let mut file: Value = serde_json::from_slice(&std::fs::read(&journal.0).unwrap()).unwrap();
        file["changes"].as_array_mut().unwrap().push(newer.clone());
        std::fs::write(&journal.0, file.to_string()).unwrap();

        assert_eq!(journal.list().unwrap().len(), 1, "it isn't shown");
        // Its id isn't given away again, and writing the list doesn't lose it.
        assert_eq!(journal.begin("Three", "", Vec::new(), None).unwrap(), first + 2);
        journal.forget(first);
        let file: Value = serde_json::from_slice(&std::fs::read(&journal.0).unwrap()).unwrap();
        assert_eq!(file["changes"][0], newer);
        assert_eq!(file["changes"][1]["title"], "Three");
    }
}
