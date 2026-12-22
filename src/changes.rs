//! What the app changed on this PC, and how each change is undone. Every change is written down before it is made,
//! with what was there before, so even one cut short by a crash or a power cut can be put back exactly as it was.
//! What can't be brought back, such as a deleted file, is written down too, and says so.
//!
//! The list is `changes.json` beside the checklist.

use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value, json};

use crate::applog;
use crate::firewall;
use crate::machine;
use crate::power::{self, Hibernation, Plan};
use crate::services::{self, Start};
use crate::state::{self, Now};
use crate::system::{self, Hive, RegData};

/// How many changes the list keeps. The oldest that can't be undone go first.
const KEPT: usize = 300;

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
    /// A value under HKEY_LOCAL_MACHINE, one of the few `machine` may set.
    Machine { key: String, value: String, before: Option<RegData>, after: Option<RegData> },
    /// How a service starts.
    Service { name: String, before: Start, after: Start },
    /// Whether a scheduled task, by its full path, is enabled.
    Task { path: String, before: bool, after: bool },
    /// The room Windows keeps on the drive for hibernating.
    Hibernation { before: Hibernation, after: Hibernation },
    /// The power plan in use.
    PowerPlan { before: Plan, after: Plan },
    /// A firewall rule that was removed: its id and all it said.
    Firewall { id: String, rule: String },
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
    /// Undone here already.
    Done,
    /// Nothing it did is still there, as when Settings changed it back.
    Over,
    Never,
}

fn now_of(step: &Step) -> Option<Step> {
    match step {
        Step::Registry { key, value, before, .. } => Some(Step::Registry {
            key: key.clone(),
            value: value.clone(),
            before: before.clone(),
            after: system::reg_data(Hive::CurrentUser, key, value),
        }),
        Step::Machine { key, value, before, .. } => Some(Step::Machine {
            key: key.clone(),
            value: value.clone(),
            before: before.clone(),
            after: machine::value(key, value),
        }),
        Step::Service { name, before, .. } => {
            let after = services::start_of(name)?;
            Some(Step::Service { name: name.clone(), before: *before, after })
        }
        Step::Task { path, before, .. } => {
            let after = services::task_enabled(path)?;
            Some(Step::Task { path: path.clone(), before: *before, after })
        }
        Step::Hibernation { before, .. } => Some(Step::Hibernation { before: *before, after: power::hibernation()? }),
        Step::PowerPlan { before, .. } => Some(Step::PowerPlan { before: *before, after: power::plan()? }),
        // None once it is removed.
        Step::Firewall { id, .. } => Some(Step::Firewall { id: id.clone(), rule: firewall::rule(id)? }),
    }
}

impl Step {
    /// Whether what the step left is still there. Something else set since then is left as it is.
    fn stands(&self) -> bool {
        match self {
            Step::Firewall { .. } => now_of(self).is_none(),
            _ => now_of(self).as_ref() == Some(self),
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
            Step::Machine { key, value, before, after } => {
                json!({ "machine": key, "value": value, "before": data(before), "after": data(after) })
            }
            Step::Service { name, before, after } => {
                json!({ "service": name, "before": before.sc(), "after": after.sc() })
            }
            Step::Task { path, before, after } => json!({ "task": path, "before": before, "after": after }),
            Step::Hibernation { before, after } => {
                json!({ "power": "hibernation", "before": before.word(), "after": after.word() })
            }
            Step::PowerPlan { before, after } => {
                json!({ "power": "plan", "before": before.word(), "after": after.word() })
            }
            Step::Firewall { id, rule } => json!({ "firewall": id, "rule": rule }),
        }
    }

    fn from_json(step: &Value) -> Option<Step> {
        let text = |name: &str| step.get(name)?.as_str().map(str::to_owned);
        if let Some((key, machine)) =
            text("registry").map(|key| (key, false)).or_else(|| text("machine").map(|key| (key, true)))
        {
            // A value that can't be read must not pass for none, which undoing would delete.
            let data = |name: &str| match step.get(name)? {
                Value::Null => Some(None),
                data => Some(Some(RegData {
                    kind: data.get("type")?.as_u64()?.try_into().ok()?,
                    bytes: from_hex(data.get("bytes")?.as_str()?)?,
                })),
            };
            let (value, before, after) = (text("value")?, data("before")?, data("after")?);
            return Some(match machine {
                true => Step::Machine { key, value, before, after },
                false => Step::Registry { key, value, before, after },
            });
        }
        if let Some(name) = text("service") {
            let start = |name: &str| Start::from_sc(step.get(name)?.as_str()?);
            return Some(Step::Service { name, before: start("before")?, after: start("after")? });
        }
        if let Some(id) = text("firewall") {
            return Some(Step::Firewall { id, rule: text("rule")? });
        }
        if let Some(what) = text("power") {
            let (before, after) = (text("before")?, text("after")?);
            return match what.as_str() {
                "hibernation" => Some(Step::Hibernation {
                    before: Hibernation::from_word(&before)?,
                    after: Hibernation::from_word(&after)?,
                }),
                "plan" => Some(Step::PowerPlan { before: Plan::from_word(&before)?, after: Plan::from_word(&after)? }),
                _ => None,
            };
        }
        let enabled = |name: &str| step.get(name)?.as_bool();
        Some(Step::Task { path: text("task")?, before: enabled("before")?, after: enabled("after")? })
    }
}

impl Change {
    /// Whether it can be undone, which asks Windows for what is there now.
    pub fn undo_state(&self) -> Undo {
        if self.undone.is_some() {
            Undo::Done
        } else if self.steps.is_empty() {
            Undo::Never
        } else if self.steps.iter().any(Step::stands) {
            Undo::Possible
        } else {
            Undo::Over
        }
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

impl Journal {
    fn read(&self) -> io::Result<Vec<Change>> {
        let bytes = match std::fs::read(&self.0) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let saved: Option<Map<String, Value>> = serde_json::from_slice(&bytes).ok();
        let changes = saved.as_ref().and_then(|saved| saved.get("changes")).and_then(Value::as_array);
        match changes {
            // One a newer version wrote in a way this one can't read is left out, not guessed at.
            Some(changes) => Ok(changes.iter().filter_map(Change::from_json).collect()),
            None => {
                // Damaged. It is kept beside the new one, for whoever can read more from it.
                std::fs::rename(&self.0, self.0.with_extension("json.bak"))?;
                Ok(Vec::new())
            }
        }
    }

    fn write(&self, mut changes: Vec<Change>) -> io::Result<()> {
        while changes.len() > KEPT {
            let spent = changes.iter().position(|change| change.steps.is_empty() || change.undone.is_some());
            changes.remove(spent.unwrap_or(0));
        }
        let changes: Vec<Value> = changes.iter().map(Change::to_json).collect();
        state::save_json(&json!({ "changes": changes }), &self.0)
    }

    /// The changes, newest first.
    pub fn list(&self) -> io::Result<Vec<Change>> {
        let _hold = hold();
        let mut changes = self.read()?;
        changes.reverse();
        Ok(changes)
    }

    /// Writes a change down before it is made, and returns its id.
    pub fn begin(&self, title: &str, detail: &str, steps: Vec<Step>, lasting: Option<&str>) -> io::Result<u64> {
        let _hold = hold();
        let mut changes = self.read()?;
        let at = state::local_now();
        let id = changes.iter().map(|change| change.id + 1).max().unwrap_or(1);
        changes.push(Change {
            id,
            at,
            title: title.to_owned(),
            detail: detail.to_owned(),
            steps,
            lasting: lasting.map(str::to_owned),
            undone: None,
        });
        self.write(changes)?;
        Ok(id)
    }

    /// Whether anything the change was to do is there now.
    pub fn stands(&self, id: u64) -> bool {
        let change = self.list().ok().and_then(|changes| changes.into_iter().find(|change| change.id == id));
        change.is_some_and(|change| change.undo_state() == Undo::Possible)
    }

    /// Takes a change off the list that wasn't made after all.
    pub fn forget(&self, id: u64) {
        self.update(|changes| changes.retain(|change| change.id != id));
    }

    /// Writes down what can't be undone. `lasting` says how to get it back, if there is a way.
    pub fn note(&self, title: &str, detail: &str, lasting: &str) {
        if let Err(error) = self.begin(title, detail, Vec::new(), Some(lasting)) {
            applog::warning("changes", format!("Couldn't write down {title:?}: {error}"));
        }
    }

    fn update(&self, change: impl FnOnce(&mut Vec<Change>)) {
        let _hold = hold();
        let updated = self.read().and_then(|mut changes| {
            change(&mut changes);
            self.write(changes)
        });
        if let Err(error) = updated {
            applog::warning("changes", format!("Couldn't write the list of changes: {error}"));
        }
    }

    /// Sets the values, going on past one that fails, and says for each how it went. What was there before is
    /// written down first; without that, nothing is changed. Values that are already as wanted stay out of it.
    pub fn set(&self, title: &str, detail: &str, sets: &[Set]) -> Vec<io::Result<()>> {
        let before: Vec<Option<RegData>> =
            sets.iter().map(|set| system::reg_data(Hive::CurrentUser, &set.key, &set.value)).collect();
        let steps: Vec<Step> = sets
            .iter()
            .zip(&before)
            .filter(|(set, before)| set.to != **before)
            .map(|(set, before)| Step::Registry {
                key: set.key.clone(),
                value: set.value.clone(),
                before: before.clone(),
                after: set.to.clone(),
            })
            .collect();
        if steps.is_empty() {
            return sets.iter().map(|_| Ok(())).collect();
        }
        let id = match self.begin(title, detail, steps, None) {
            Ok(id) => id,
            Err(error) => {
                let failed = || io::Error::new(error.kind(), format!("can't write down how to undo it: {error}"));
                return sets.iter().map(|_| Err(failed())).collect();
            }
        };
        let results: Vec<io::Result<()>> = sets
            .iter()
            .zip(&before)
            .map(|(set, before)| if set.to == *before { Ok(()) } else { put(&set.key, &set.value, set.to.as_ref()) })
            .collect();
        for (set, result) in sets.iter().zip(&results) {
            if let Err(error) = result {
                applog::warning("changes", format!("Couldn't set {} in {}: {error}", set.value, set.key));
            }
        }
        let changed =
            sets.iter().zip(&before).zip(&results).any(|((set, before), result)| set.to != *before && result.is_ok());
        if !changed {
            self.forget(id);
        }
        results
    }

    /// Brings the steps about as one change, of this account and of the whole PC. What takes an administrator comes
    /// first, so a "no" there changes nothing. The error is for the user.
    pub fn apply(&self, title: &str, detail: &str, steps: Vec<Step>) -> Result<(), String> {
        let id = self
            .begin(title, detail, steps.clone(), None)
            .map_err(|error| format!("Nothing changed: the way back can't be written down. ({error})"))?;
        let admin: Vec<&Step> = steps.iter().filter(|step| machine::needs_admin(step)).collect();
        let mut result = machine::apply(&admin, false);
        if result.is_ok() {
            for step in &steps {
                if let Err(error) = make(step, false) {
                    applog::warning("changes", format!("Couldn't do {step:?}: {error}"));
                    result = Err(format!("Windows didn't let Update Check change everything: {error}"));
                }
            }
        }
        let Err(error) = result else { return Ok(()) };
        applog::warning("changes", format!("{title}: {error}"));
        // One Windows is still working on may yet be made.
        if error == machine::STILL_RUNNING {
            return Err(error);
        }
        let changed = what_changed(&steps);
        if changed.is_empty() {
            self.forget(id);
            return Err(error);
        }
        self.update(|changes| {
            if let Some(change) = changes.iter_mut().find(|change| change.id == id) {
                change.steps = changed;
            }
        });
        Err(format!("{error} What did change is under Changes, where you can undo it."))
    }

    /// Puts back what was there before a change, and says how that went. What was changed again since then stays
    /// as it is.
    pub fn undo(&self, id: u64) -> Result<String, String> {
        let changes = self.list().map_err(|error| format!("The list of changes can't be read: {error}"))?;
        let Some(change) = changes.into_iter().find(|change| change.id == id) else {
            return Err("It isn't on the list anymore.".to_owned());
        };
        if change.undone.is_some() {
            return Err("It is undone already.".to_owned());
        }
        let (standing, other): (Vec<&Step>, Vec<&Step>) = change.steps.iter().partition(|step| step.stands());
        if standing.is_empty() {
            return Err("There is nothing to undo: it was changed again since.".to_owned());
        }
        // First what Windows may refuse, so a "no" there leaves the whole change as it was.
        let admin: Vec<&Step> = standing.iter().copied().filter(|step| machine::needs_admin(step)).collect();
        machine::apply(&admin, true)?;
        let mut failed = None;
        for step in &standing {
            if let Err(error) = make(step, true) {
                applog::warning("changes", format!("Couldn't undo {step:?}: {error}"));
                failed = Some(error);
            }
        }
        if let Some(error) = failed {
            return Err(format!("Windows couldn't put everything back: {error}"));
        }
        applog::info("changes", format!("Undid {:?} of {}", change.title, change.at.format("%Y-%m-%d %H:%M")));
        self.update(|changes| {
            if let Some(change) = changes.iter_mut().find(|change| change.id == id) {
                change.undone = Some(state::local_now());
            }
        });
        // Steps back at what they were before count as undone; others were changed to something new.
        let changed = other.iter().filter(|step| !is_back(step)).count();
        Ok(match changed {
            0 => "Undone. Everything is as it was before.".to_owned(),
            1 => "Undone, except for 1 setting that was changed again since.".to_owned(),
            _ => format!("Undone, except for {changed} settings that were changed again since."),
        })
    }
}

/// What is there now instead of what the steps were to bring about, without the places that hold what they held
/// before. A step can end halfway, as when Windows makes the hibernation file but not in the size asked for.
fn what_changed(steps: &[Step]) -> Vec<Step> {
    let changed = |step: &Step| match step {
        // Removed or not, there is nothing between.
        Step::Firewall { .. } => step.stands().then(|| step.clone()),
        _ if is_back(step) => None,
        _ => now_of(step),
    };
    steps.iter().filter_map(changed).collect()
}

/// Whether the step's place holds again what it held before the change.
fn is_back(step: &Step) -> bool {
    match now_of(step) {
        Some(Step::Registry { before, after, .. }) => before == after,
        Some(Step::Machine { before, after, .. }) => before == after,
        Some(Step::Service { before, after, .. }) => before == after,
        Some(Step::Task { before, after, .. }) => before == after,
        Some(Step::Hibernation { before, after }) => before == after,
        Some(Step::PowerPlan { before, after }) => before == after,
        Some(now @ Step::Firewall { .. }) => now == *step,
        None => false,
    }
}

/// Does a step that needs no administrator, or with `back` undoes it. The others are up to `machine`.
fn make(step: &Step, back: bool) -> io::Result<()> {
    match step {
        Step::Registry { key, value, before, after } => put(key, value, if back { before } else { after }.as_ref()),
        Step::PowerPlan { before, after } => power::set_plan(if back { *before } else { *after }),
        Step::Machine { .. }
        | Step::Service { .. }
        | Step::Task { .. }
        | Step::Hibernation { .. }
        | Step::Firewall { .. } => Ok(()),
    }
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
    use crate::state::tests::{TestDir, temp_dir};

    /// A key of the test's own, deleted once the test is done.
    struct TestKey(String);

    impl TestKey {
        fn new(name: &str) -> TestKey {
            let key = format!(r"Software\UpdateCheck-test\{name}");
            system::delete_reg_tree(Hive::CurrentUser, &key).unwrap();
            TestKey(key)
        }

        fn dword(&self, value: &str) -> Option<u32> {
            system::reg_dword(Hive::CurrentUser, &self.0, value)
        }
    }

    impl Drop for TestKey {
        fn drop(&mut self) {
            let _ = system::delete_reg_tree(Hive::CurrentUser, &self.0);
            system::delete_empty_reg_key(r"Software\UpdateCheck-test");
        }
    }

    fn journal_in(dir: &TestDir) -> Journal {
        Journal(dir.join("changes.json"))
    }

    #[test]
    fn undoing_puts_every_value_back_as_it_was() {
        let (key, dir) = (TestKey::new("changes-undo"), temp_dir("changes-undo"));
        let journal = journal_in(&dir);
        system::create_reg_dword(Hive::CurrentUser, &key.0, "Was", 7).unwrap();
        // Not a DWORD before, and text nothing may expand on the way.
        let text = RegData { kind: 2, bytes: "%TEMP%\\x\0".encode_utf16().flat_map(u16::to_le_bytes).collect() };
        system::create_reg_data(Hive::CurrentUser, &key.0, "Text", &text).unwrap();
        let sets = [
            Set::dword(&key.0, "Was", 0),
            Set::dword(&key.0, "Text", 0),
            Set::dword(&key.0, "New", 0),
            Set { key: key.0.clone(), value: "Gone".to_owned(), to: None },
        ];
        assert!(all(journal.set("Turned off a test", "Nothing real.", &sets)).is_ok());
        assert_eq!([key.dword("Was"), key.dword("Text"), key.dword("New")], [Some(0); 3]);

        let list = journal.list().unwrap();
        assert_eq!(list.len(), 1);
        // The value that wasn't there, and still isn't, is no change.
        assert_eq!(list[0].steps.len(), 3);
        assert_eq!(list[0].undo_state(), Undo::Possible);
        assert!(!list[0].needs_admin());

        assert_eq!(journal.undo(list[0].id).unwrap(), "Undone. Everything is as it was before.");
        assert_eq!(key.dword("Was"), Some(7));
        assert_eq!(system::reg_data(Hive::CurrentUser, &key.0, "Text"), Some(text));
        assert_eq!(system::reg_data(Hive::CurrentUser, &key.0, "New"), None);
        let list = journal.list().unwrap();
        assert_eq!(list[0].undo_state(), Undo::Done);
        assert!(journal.undo(list[0].id).is_err());
    }

    #[test]
    fn what_was_changed_since_is_left_alone() {
        let (key, dir) = (TestKey::new("changes-since"), temp_dir("changes-since"));
        let journal = journal_in(&dir);
        let sets = [Set::dword(&key.0, "A", 0), Set::dword(&key.0, "B", 0)];
        assert!(all(journal.set("Test", "", &sets)).is_ok());
        system::create_reg_dword(Hive::CurrentUser, &key.0, "A", 5).unwrap();
        let id = journal.list().unwrap()[0].id;
        assert_eq!(journal.undo(id).unwrap(), "Undone, except for 1 setting that was changed again since.");
        assert_eq!([key.dword("A"), key.dword("B")], [Some(5), None]);

        assert!(all(journal.set("Test", "", &sets)).is_ok());
        for value in ["A", "B"] {
            system::create_reg_dword(Hive::CurrentUser, &key.0, value, 1).unwrap();
        }
        let list = journal.list().unwrap();
        assert_eq!(list[0].undo_state(), Undo::Over);
        assert!(journal.undo(list[0].id).unwrap_err().contains("changed again"));
        assert_eq!([key.dword("A"), key.dword("B")], [Some(1); 2]);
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
        let never = step(&format!(r"{}\{}", key.0, "x".repeat(300)), None, 1);
        let error = journal.apply("Test", "", vec![step(&key.0, None, 1), never.clone()]).unwrap_err();
        assert!(error.ends_with("where you can undo it."), "{error}");
        let list = journal.list().unwrap();
        assert_eq!(list[0].steps, [step(&key.0, None, 1)]);
        assert_eq!(journal.undo(list[0].id).unwrap(), "Undone. Everything is as it was before.");
        assert_eq!(key.dword("A"), None);

        let error = journal.apply("Test", "", vec![never]).unwrap_err();
        assert!(!error.contains("undo"), "{error}");
        assert_eq!(journal.list().unwrap().len(), 1, "nothing changed, nothing to undo");

        // Neither what it was nor what it was to be, as with a hibernation file that came out small.
        system::create_reg_dword(Hive::CurrentUser, &key.0, "A", 3).unwrap();
        let was = Some(RegData::dword(1));
        assert_eq!(what_changed(&[step(&key.0, was.clone(), 2)]), [step(&key.0, was, 3)]);
    }

    #[test]
    fn nothing_changes_unless_it_can_be_written_down() {
        let (key, dir) = (TestKey::new("changes-first"), temp_dir("changes-first"));
        // A folder where the file belongs: it can be neither read nor written.
        let journal = Journal(dir.to_path_buf());
        let results = journal.set("Test", "", &[Set::dword(&key.0, "A", 0)]);
        assert!(results[0].as_ref().unwrap_err().to_string().contains("undo"));
        assert_eq!(key.dword("A"), None);
    }

    #[test]
    fn a_value_that_is_as_wanted_already_is_no_change() {
        let (key, dir) = (TestKey::new("changes-same"), temp_dir("changes-same"));
        let journal = journal_in(&dir);
        system::create_reg_dword(Hive::CurrentUser, &key.0, "A", 0).unwrap();
        assert!(all(journal.set("Test", "", &[Set::dword(&key.0, "A", 0)])).is_ok());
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

        // A damaged list is kept, and a new one begins.
        std::fs::write(&journal.0, "{").unwrap();
        assert!(journal.list().unwrap().is_empty());
        assert!(dir.join("changes.json.bak").exists());
    }

    #[test]
    fn a_step_that_cant_be_read_is_never_guessed() {
        let step = json!({ "registry": "K", "value": "V", "before": { "type": 4 }, "after": null });
        assert_eq!(Step::from_json(&step), None);
        assert_eq!(Step::from_json(&json!({ "registry": "K", "value": "V", "after": null })), None);
        assert_eq!(Step::from_json(&json!({ "service": "S", "before": "boot", "after": "disabled" })), None);
        assert_eq!(from_hex("0fF0"), Some(vec![0x0F, 0xF0]));
        assert_eq!(from_hex("0f0"), None);
        assert_eq!(from_hex("zz"), None);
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
        journal.write(changes).unwrap();
        let kept: Vec<u64> = journal.read().unwrap().iter().map(|change| change.id).collect();
        assert_eq!((kept.len(), kept[0], kept[1]), (KEPT, 1, 3));
    }
}
