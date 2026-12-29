//! The checklist, its settings and its progress, and how they are stored.

use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{
    DateTime, Datelike, Duration, FixedOffset, Local, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone, Timelike,
};
use serde_json::{Map, Value, json};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION,
};

use crate::applog;

/// A point in time with the UTC offset it was taken in. The week is worked out in local wall-clock time, so a
/// change to or from daylight saving time doesn't move it.
pub type Now = DateTime<FixedOffset>;

/// The app was written after this day, so a clock that says an earlier one is wrong.
const WRITTEN: NaiveDate = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();

pub fn local_now() -> Now {
    Local::now().fixed_offset()
}

pub const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
pub const APPEARANCES: [&str; 3] = ["System", "Light", "Dark"];

pub const WINDOWS_UPDATE_STEP: &str = "windows-update";
pub const DRIVERS_STEP: &str = "drivers";
pub const GRAPHICS_STEP: &str = "graphics";
pub const WINGET_STEP: &str = "winget";
pub const STORAGE_STEP: &str = "storage";
pub const APPS_STEP: &str = "apps";
pub const DEFENDER_STEP: &str = "defender";
pub const FIREWALL_STEP: &str = "firewall";

/// The default steps of the first version, which every checklist saved without `offered_steps` was offered.
const ORIGINAL_DEFAULT_STEPS: [&str; 6] = ["windows-update", "drivers", "store", "winget", "defender", "backup"];
/// How many finished weeks are remembered for the streak: five years.
const WEEKS_KEPT: usize = 260;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub title: String,
    pub detail: String,
    pub action: String,
    pub id: String,
}

impl Step {
    pub fn new(title: &str, detail: &str, action: &str) -> Self {
        Step { title: title.to_owned(), detail: detail.to_owned(), action: action.to_owned(), id: new_id() }
    }

    fn with_id(title: &str, detail: &str, action: &str, id: &str) -> Self {
        Step { title: title.to_owned(), detail: detail.to_owned(), action: action.to_owned(), id: id.to_owned() }
    }
}

/// A short random id for a step added by hand.
pub fn new_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.write_i64(Local::now().timestamp_nanos_opt().unwrap_or_default());
    format!("{:08x}", hasher.finish() as u32)
}

pub fn default_steps() -> Vec<Step> {
    vec![
        Step::with_id(
            "Windows Update",
            "Install pending updates, then restart if asked.",
            "ms-settings:windowsupdate",
            WINDOWS_UPDATE_STEP,
        ),
        Step::with_id(
            "Optional driver updates",
            "Review optional updates for drivers and firmware.",
            "ms-settings:windowsupdate-optionalupdates",
            DRIVERS_STEP,
        ),
        Step::with_id("Graphics drivers", "", "", GRAPHICS_STEP),
        Step::with_id(
            "Microsoft Store apps",
            "Click \u{201c}Check for updates\u{201d}.",
            "ms-windows-store://downloadsandupdates",
            "store",
        ),
        Step::with_id("Desktop apps", "Upgrade everything winget manages.", "winget upgrade --all", WINGET_STEP),
        Step::with_id(
            "Microsoft Defender",
            "Check for new protection updates.",
            "windowsdefender://threat",
            "defender",
        ),
        Step::with_id(
            "Free up space",
            "Delete what piles up by itself, or turn on Storage Sense to do it automatically.",
            "ms-settings:storagesense",
            STORAGE_STEP,
        ),
        Step::with_id("Preinstalled apps", "Remove trial software and apps you don't use.", "", APPS_STEP),
        Step::with_id("Firewall", "Remove rules left behind by programs that are gone.", "", FIREWALL_STEP),
        Step::with_id("Backups", "Make sure the latest backup finished without errors.", "", "backup"),
    ]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// 0 is Monday.
    pub weekday: u32,
    pub hour: u32,
    pub appearance: String,
    /// Whether to start with Windows and remind, or None while the first start hasn't asked yet.
    pub autostart: Option<bool>,
    /// Whether the Set up tab shows, which is in beta and off unless turned on in Settings.
    pub setup_tab: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { weekday: 0, hour: 10, appearance: "System".to_owned(), autostart: None, setup_tab: false }
    }
}

/// What counting a week as finished changed, to take it back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Credit {
    week: NaiveDate,
    last_completed: Option<Now>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub steps: Vec<Step>,
    pub settings: Settings,
    /// The first day of the week the ticks in `done` belong to.
    pub cycle_start: Option<NaiveDate>,
    pub done: BTreeSet<String>,
    /// The steps unticked by hand this week, which don't tick themselves off again before the next.
    pub unticked: BTreeSet<String>,
    /// What each ticked step had waiting then, by name, to tell what came later from it. A step ticked before
    /// its lookup answered has what the next answer named.
    pub waiting_at_tick: BTreeMap<String, BTreeSet<String>>,
    pub last_completed: Option<Now>,
    pub last_reminded: Option<NaiveDate>,
    /// The default steps this checklist has been given, so a default step the user removed doesn't come back.
    pub offered_steps: BTreeSet<String>,
    pub last_done: BTreeMap<String, NaiveDate>,
    /// The first day of each week whose checklist was finished, oldest first.
    pub completed_weeks: Vec<NaiveDate>,
    /// What counting the latest of them changed. Not saved, so only known until the app closes.
    credit: Option<Credit>,
    /// The apps the Apps tab no longer offers or counts, by package, or by name for one only Settings removes.
    pub ignored_apps: BTreeSet<String>,
    /// The packages `winget upgrade --all` left alone, as "name installed → available", which Desktop apps names
    /// but doesn't count.
    pub winget_skipped: BTreeSet<String>,
    /// What the Set up page lists that the user ticked off by hand, by key.
    pub setup_done: BTreeSet<String>,
    /// The notices shown only once that the user has seen, by key.
    pub notices_seen: BTreeSet<String>,
    /// What the damaged checklist this one began in place of is called now, until the window has said so. Saved, as a
    /// background check may be the one to find it.
    pub damaged: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        let steps = default_steps();
        let offered_steps = steps.iter().map(|step| step.id.clone()).collect();
        State {
            steps,
            settings: Settings::default(),
            cycle_start: None,
            done: BTreeSet::new(),
            unticked: BTreeSet::new(),
            waiting_at_tick: BTreeMap::new(),
            last_completed: None,
            last_reminded: None,
            offered_steps,
            last_done: BTreeMap::new(),
            completed_weeks: Vec::new(),
            credit: None,
            ignored_apps: BTreeSet::new(),
            winget_skipped: BTreeSet::new(),
            setup_done: BTreeSet::new(),
            notices_seen: BTreeSet::new(),
            damaged: None,
        }
    }
}

/// Whether a day that was written down is still to come, so the clock was wrong then or is now. A day ahead is only
/// another time zone.
fn is_to_come(day: NaiveDate, today: NaiveDate) -> bool {
    day > today + Duration::days(1)
}

impl State {
    #[cfg(test)]
    pub fn with_steps(steps: Vec<Step>, settings: Settings) -> Self {
        State { steps, settings, ..State::default() }
    }

    pub fn is_complete(&self) -> bool {
        !self.steps.is_empty() && self.steps.iter().all(|step| self.done.contains(&step.id))
    }

    pub fn done_count(&self) -> usize {
        self.steps.iter().filter(|step| self.done.contains(&step.id)).count()
    }

    /// The day the current week began: the latest reminder day whose reminder hour has passed.
    pub fn current_cycle_start(&self, now: &Now) -> NaiveDate {
        let back = match (now.weekday().num_days_from_monday() + 7 - self.settings.weekday % 7) % 7 {
            0 if self.begins_later_today(now) => 7,
            back => back,
        };
        now.date_naive() - Duration::days(i64::from(back))
    }

    /// Whether today is the reminder day and its hour is still to come.
    fn begins_later_today(&self, now: &Now) -> bool {
        now.weekday().num_days_from_monday() == self.settings.weekday % 7 && now.hour() < self.settings.hour
    }

    /// The day the week of this checklist began. That is later than by the schedule once the reminder moved to
    /// today at an hour still to come after the checklist already counted for today.
    fn this_week(&self, now: &Now) -> NaiveDate {
        let start = self.current_cycle_start(now);
        self.cycle_start.filter(|begun| *begun <= now.date_naive()).map_or(start, |begun| begun.max(start))
    }

    /// The day the next week begins, at the reminder hour.
    pub fn next_reminder(&self, now: &Now) -> NaiveDate {
        let next = self.current_cycle_start(now) + Duration::days(7);
        if self.this_week(now) < next { next } else { next + Duration::days(7) }
    }

    /// Moves the reminder. This week's ticks stay until the new day and hour come around next, so choosing the
    /// day first and then the hour doesn't start the checklist over in between.
    pub fn reschedule(&mut self, weekday: u32, hour: u32, now: &Now) {
        self.settings.weekday = weekday;
        self.settings.hour = hour;
        let start = self.current_cycle_start(now);
        let Some(week) = self.cycle_start.filter(|week| *week < start) else { return };
        self.cycle_start = Some(start);
        // The finished weeks move along, so that none seems to be missing in between.
        let moved = start - week;
        self.completed_weeks.iter_mut().for_each(|week| *week += moved);
        if let Some(credit) = &mut self.credit {
            credit.week += moved;
        }
    }

    /// Start a new week if one has begun. Returns whether it did.
    pub fn roll_over(&mut self, now: &Now) -> bool {
        let start = self.current_cycle_start(now);
        if let Some(current) = self.cycle_start {
            if is_to_come(current, now.date_naive()) {
                // The clock is wrong, as it can be after a flat battery until Windows has asked for the time.
                if now.date_naive() < WRITTEN {
                    return false;
                }
                // That week began while it was wrong, and would hold back every new one until then.
                self.completed_weeks.retain(|week| *week != current);
            } else if start <= current {
                return false;
            }
        }
        self.cycle_start = Some(start);
        self.done.clear();
        self.unticked.clear();
        self.waiting_at_tick.clear();
        true
    }

    pub fn set_done(&mut self, step_id: &str, done: bool, now: &Now) {
        if done {
            self.done.insert(step_id.to_owned());
            self.unticked.remove(step_id);
            self.last_done.insert(step_id.to_owned(), now.date_naive());
        } else {
            // A correction to this week, not a claim that it was never done: last_done stays.
            self.done.remove(step_id);
            self.unticked.insert(step_id.to_owned());
        }
        self.waiting_at_tick.remove(step_id);
        if self.is_complete() {
            self.count_week(now);
            self.last_completed = Some(*now);
        } else if let Some(start) = self.cycle_start {
            match self.credit.filter(|credit| !done && credit.week == start) {
                Some(credit) => self.take_back(credit),
                None => self.completed_weeks.retain(|week| *week != start),
            }
        }
    }

    /// What to take back should this week be counted as finished from here on, or None if it is already.
    pub fn credit_to_come(&self) -> Option<Credit> {
        let week = self.cycle_start.filter(|start| !self.completed_weeks.contains(start))?;
        Some(Credit { week, last_completed: self.last_completed })
    }

    /// Count this week as finished if every step is ticked, as it can be once the last open one is removed.
    pub fn count_week(&mut self, now: &Now) {
        let Some(credit) = self.credit_to_come().filter(|_| self.is_complete()) else { return };
        self.credit = Some(credit);
        self.last_completed = Some(*now);
        self.completed_weeks.push(credit.week);
        let excess = self.completed_weeks.len().saturating_sub(WEEKS_KEPT);
        self.completed_weeks.drain(..excess);
    }

    /// Only for a week that is open again. The reminder may have moved since, and the week along with it.
    pub fn take_back(&mut self, credit: Credit) {
        self.completed_weeks.retain(|week| *week != credit.week && Some(*week) != self.cycle_start);
        self.last_completed = credit.last_completed;
        self.credit = None;
    }

    /// Keep what `found` says each ticked step has waiting, once for each tick. Returns whether there was
    /// anything to keep.
    pub fn remember_waiting(&mut self, found: impl Fn(&str) -> Option<BTreeSet<String>>) -> bool {
        let new: Vec<_> = self
            .done
            .iter()
            .filter(|id| !self.waiting_at_tick.contains_key(*id))
            .filter_map(|id| Some((id.clone(), found(id)?)))
            .collect();
        let any = !new.is_empty();
        self.waiting_at_tick.extend(new);
        any
    }

    /// The day the step was last done.
    pub fn done_on(&self, step_id: &str, today: NaiveDate) -> Option<NaiveDate> {
        self.last_done.get(step_id).copied().filter(|day| !is_to_come(*day, today))
    }

    /// The day the whole checklist was last done.
    pub fn completed_on(&self, today: NaiveDate) -> Option<NaiveDate> {
        self.last_completed.map(|when| when.date_naive()).filter(|day| !is_to_come(*day, today))
    }

    /// How many weeks in a row were finished, counting this one once it is. Weeks are matched by the days
    /// they span rather than their first day, so moving the reminder day keeps the streak.
    pub fn streak(&self, now: &Now) -> u32 {
        let finished = |start: NaiveDate| {
            self.completed_weeks.iter().any(|week| start <= *week && *week < start + Duration::days(7))
        };
        let mut start = self.this_week(now);
        if !finished(start) {
            start -= Duration::days(7);
        }
        let mut count = 0;
        while finished(start) {
            count += 1;
            start -= Duration::days(7);
        }
        count
    }

    /// Whether to open the window for this week's checklist: at most once a day, until it is finished. On the day a
    /// new week begins, that reminder is kept for the new checklist. What is ticked before would be gone with the old.
    pub fn should_remind(&self, now: &Now) -> bool {
        !self.steps.is_empty()
            && !self.is_complete()
            && !self.begins_later_today(now)
            && self.last_reminded != Some(now.date_naive())
    }

    /// Give the checklist the default steps added since it was saved, each once, next to the default steps
    /// that come before it.
    pub fn add_new_default_steps(&mut self) {
        let defaults = default_steps();
        for (index, step) in defaults.iter().enumerate() {
            if !self.offered_steps.insert(step.id.clone()) || self.steps.iter().any(|own| own.id == step.id) {
                continue;
            }
            let earlier: Vec<&str> = defaults[..index].iter().map(|default| default.id.as_str()).collect();
            let at = self
                .steps
                .iter()
                .rposition(|own| earlier.contains(&own.id.as_str()))
                .map_or(self.steps.len(), |position| position + 1);
            self.steps.insert(at, step.clone());
        }
    }

    pub fn to_json(&self) -> Value {
        let steps: Vec<Value> = self
            .steps
            .iter()
            .map(|step| json!({"title": step.title, "detail": step.detail, "action": step.action, "id": step.id}))
            .collect();
        let date = |day: &Option<NaiveDate>| day.map_or(Value::Null, |day| Value::String(day.to_string()));
        let mut last_done = Map::new();
        for (id, day) in &self.last_done {
            last_done.insert(id.clone(), Value::String(day.to_string()));
        }
        let mut data = json!({
            "steps": steps,
            "settings": {
                "weekday": self.settings.weekday,
                "hour": self.settings.hour,
                "appearance": self.settings.appearance,
                "autostart": self.settings.autostart,
                "setup_tab": self.settings.setup_tab,
            },
            "cycle_start": date(&self.cycle_start),
            "done": self.done.iter().collect::<Vec<_>>(),
            "unticked": self.unticked.iter().collect::<Vec<_>>(),
            "waiting_at_tick": self.waiting_at_tick,
            "last_completed": self
                .last_completed
                .map_or(Value::Null, |when| Value::String(when.to_rfc3339_opts(SecondsFormat::Micros, false))),
            "last_reminded": date(&self.last_reminded),
            "offered_steps": self.offered_steps.iter().collect::<Vec<_>>(),
            "last_done": last_done,
            "completed_weeks": self.completed_weeks.iter().map(|day| day.to_string()).collect::<Vec<_>>(),
            "ignored_apps": self.ignored_apps.iter().collect::<Vec<_>>(),
            "winget_skipped": self.winget_skipped.iter().collect::<Vec<_>>(),
            "setup_done": self.setup_done.iter().collect::<Vec<_>>(),
            "notices_seen": self.notices_seen.iter().collect::<Vec<_>>(),
        });
        if let Some(kept) = &self.damaged {
            data["damaged"] = json!(kept);
        }
        data
    }

    /// Read a saved checklist. Whatever is missing or doesn't make sense falls back to its default, so one odd
    /// value doesn't cost the whole checklist.
    pub fn from_json(data: &Map<String, Value>) -> State {
        let text = |value: Option<&Value>| value.and_then(Value::as_str).unwrap_or_default().to_owned();
        // Windows gives its pages and buttons new names, and nobody can change these steps in the app. So they say
        // what this version says, whatever an older one saved.
        let own = default_steps();
        let steps = data
            .get("steps")
            .and_then(Value::as_array)
            .map(|steps| {
                steps
                    .iter()
                    .filter_map(Value::as_object)
                    .filter_map(|step| {
                        let title = step.get("title")?.as_str()?.trim();
                        if title.is_empty() {
                            return None;
                        }
                        let id = text(step.get("id"));
                        if let Some(own) = own.iter().find(|own| own.id == id) {
                            return Some(own.clone());
                        }
                        Some(Step {
                            title: title.to_owned(),
                            detail: text(step.get("detail")),
                            action: text(step.get("action")),
                            id: if id.is_empty() { new_id() } else { id },
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let defaults = Settings::default();
        let settings = data.get("settings").and_then(Value::as_object);
        let number = |name: &str, below: u64, default: u32| {
            settings
                .and_then(|settings| settings.get(name))
                .and_then(Value::as_u64)
                .filter(|value| *value < below)
                .map_or(default, |value| value as u32)
        };
        let appearance = settings
            .and_then(|settings| settings.get("appearance"))
            .and_then(Value::as_str)
            .filter(|appearance| APPEARANCES.contains(appearance))
            .unwrap_or(&defaults.appearance)
            .to_owned();
        let autostart = settings.and_then(|settings| settings.get("autostart")).and_then(Value::as_bool);
        let setup_tab =
            settings.and_then(|settings| settings.get("setup_tab")).and_then(Value::as_bool).unwrap_or_default();
        let settings = Settings {
            weekday: number("weekday", 7, defaults.weekday),
            hour: number("hour", 24, defaults.hour),
            appearance,
            autostart,
            setup_tab,
        };

        let strings = |name: &str| -> Option<Vec<String>> {
            data.get(name)?.as_array().map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        };
        let offered_steps = strings("offered_steps")
            .unwrap_or_else(|| ORIGINAL_DEFAULT_STEPS.iter().map(|id| (*id).to_owned()).collect())
            .into_iter()
            .collect();
        let last_done = data
            .get("last_done")
            .and_then(Value::as_object)
            .map(|days| days.iter().filter_map(|(id, day)| Some((id.clone(), parse_date(day.as_str()?)?))).collect())
            .unwrap_or_default();
        let names = |items: &Value| -> Option<BTreeSet<String>> {
            Some(items.as_array()?.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        };
        let waiting_at_tick = data
            .get("waiting_at_tick")
            .and_then(Value::as_object)
            .map(|steps| steps.iter().filter_map(|(id, items)| Some((id.clone(), names(items)?))).collect())
            .unwrap_or_default();
        let mut completed_weeks: Vec<NaiveDate> =
            strings("completed_weeks").unwrap_or_default().iter().filter_map(|day| parse_date(day)).collect();
        completed_weeks.sort();
        completed_weeks.dedup();

        let mut state = State {
            steps,
            settings,
            cycle_start: data.get("cycle_start").and_then(Value::as_str).and_then(parse_date),
            done: strings("done").unwrap_or_default().into_iter().collect(),
            unticked: strings("unticked").unwrap_or_default().into_iter().collect(),
            waiting_at_tick,
            last_completed: data.get("last_completed").and_then(Value::as_str).and_then(parse_time),
            last_reminded: data.get("last_reminded").and_then(Value::as_str).and_then(parse_date),
            offered_steps,
            last_done,
            completed_weeks,
            credit: None,
            ignored_apps: strings("ignored_apps").unwrap_or_default().into_iter().collect(),
            winget_skipped: strings("winget_skipped").unwrap_or_default().into_iter().collect(),
            setup_done: strings("setup_done").unwrap_or_default().into_iter().collect(),
            notices_seen: strings("notices_seen").unwrap_or_default().into_iter().collect(),
            damaged: data.get("damaged").and_then(Value::as_str).map(str::to_owned),
        };
        state.add_new_default_steps();
        state
    }
}

/// A day saved as "2026-09-14", or as the start of a timestamp.
fn parse_date(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text.get(..10)?, "%Y-%m-%d").ok()
}

pub fn parse_time(text: &str) -> Option<Now> {
    DateTime::parse_from_rfc3339(text).ok().or_else(|| {
        let naive = NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").ok()?;
        Local.from_local_datetime(&naive).earliest().map(|when| when.fixed_offset())
    })
}

/// Where the checklist is kept: `UpdateCheck\state.json` in the Downloads folder, or the file
/// `UPDATE_CHECK_DATA` names. The logs go beside it.
pub fn data_file() -> PathBuf {
    if let Some(path) = std::env::var_os("UPDATE_CHECK_DATA").filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    if let Some(folder) = crate::sandbox::folder() {
        return folder.join("state.json");
    }
    in_use()
        .get_or_insert_with(|| {
            let profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
            default_file(profile.as_deref(), crate::system::downloads_dir)
        })
        .clone()
}

/// The default file once it was looked for, so that all the app keeps stays together while it runs.
fn in_use() -> MutexGuard<'static, Option<PathBuf>> {
    static IN_USE: Mutex<Option<PathBuf>> = Mutex::new(None);
    IN_USE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Goes on with `copy` in place of `original`, as the next start will. A file `UPDATE_CHECK_DATA` names stays.
pub fn go_on_with(copy: &Path, original: &Path) {
    replace_in_use(&mut in_use(), copy, original);
}

fn replace_in_use(in_use: &mut Option<PathBuf>, copy: &Path, original: &Path) {
    if in_use.as_deref() == Some(original) {
        *in_use = Some(copy.to_owned());
    }
}

/// The file in the account's own Downloads folder if it is there, as it stays there when the folder moves to
/// another drive. Otherwise the one in the Downloads folder as it is set, even if that can't be reached right now:
/// a new file in the account's own folder would be used for good.
fn default_file(profile: Option<&Path>, downloads: impl FnOnce() -> Option<PathBuf>) -> PathBuf {
    let file = |downloads: PathBuf| downloads.join("UpdateCheck").join("state.json");
    profile
        .map(|profile| file(profile.join("Downloads")))
        .filter(|file| file.exists())
        .unwrap_or_else(|| file(downloads().unwrap_or_else(|| PathBuf::from("."))))
}

/// The checklist saved at `path`, or the default one if there is none. A file that can't be read as a
/// checklist is kept beside it, as state.json.bak if that is free. Any other error, such as a file locked by another
/// program, is returned, so a checklist that is there is never overwritten with the default one.
pub fn load(path: &Path) -> io::Result<State> {
    if let Some(state) = read(path)? {
        return Ok(state);
    }
    let backup = free_backup(path);
    std::fs::rename(path, &backup)?;
    applog::warning("state", format!("The checklist was damaged. It is kept as {}", backup.display()));
    Ok(State { damaged: Some(file_name(&backup)), ..State::default() })
}

/// The checklist saved at `path`, or the default one if there is none. None if the file can't be read as a
/// checklist, which is left as it is.
pub fn read(path: &Path) -> io::Result<Option<State>> {
    let text = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if says_it_is_gone(&error, path) => return Ok(Some(State::default())),
        Err(error) => return Err(error),
    };
    let parsed = std::str::from_utf8(text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&text))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    Ok(match parsed {
        Some(Value::Object(data)) => Some(State::from_json(&data)),
        _ => None,
    })
}

/// Whether the error of looking at `path` says that nothing is there. Rust's `NotFound` says so of a drive or a network
/// too that can't be reached right now. What is there isn't gone, so it must not be taken for empty and replaced.
pub fn says_it_is_gone(error: &io::Error, path: &Path) -> bool {
    match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_FILE_NOT_FOUND) => true,
        // Windows says this of a missing folder, but of a missing drive as well.
        Some(ERROR_PATH_NOT_FOUND) => path.ancestors().last().is_none_or(|root| !root.has_root() || root.exists()),
        _ => false,
    }
}

/// Where a damaged file is kept: beside the new one, under the first name not taken. One kept earlier may be the only
/// way back for what was in it.
pub fn free_backup(path: &Path) -> PathBuf {
    let kept = |count: u32| match count {
        1 => path.with_file_name(format!("{}.bak", file_name(path))),
        _ => path.with_file_name(format!("{}.bak{count}", file_name(path))),
    };
    (1..).map(kept).find(|path| !path.exists()).unwrap_or_else(|| kept(1))
}

/// Saves the checklist as `save_json` does.
pub fn save(state: &State, path: &Path) -> io::Result<()> {
    save_json(&state.to_json(), path)
}

/// Save atomically: a crash, a power cut or a full disk midway leaves the previous file as it was. A file that
/// already says the same is left alone.
pub fn save_json(value: &Value, path: &Path) -> io::Result<()> {
    let mut text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    text.push('\n');
    if std::fs::read(path).is_ok_and(|saved| saved == text.as_bytes()) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    replace_file(path, text.as_bytes())
}

/// Replace the file whole: a crash, a power cut or a full disk midway leaves the previous one as it was.
pub fn replace_file(path: &Path, content: &[u8]) -> io::Result<()> {
    let new = path.with_file_name(format!("{}.tmp", file_name(path)));
    // A full disk leaves half a file behind.
    write_to_disk(&new, content).and_then(|()| put_in_place(&new, path, 6)).inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })
}

/// Puts `new` in the place of `path`, which Windows refuses while another program has one of the two open.
pub fn put_in_place(new: &Path, path: &Path, tries: u32) -> io::Result<()> {
    once_free(tries, || std::fs::rename(new, path))
}

/// Does something with a file that another program, such as a virus scanner or a backup, may have open. That is mostly
/// over in milliseconds, so it is tried up to `tries` times, each wait twice as long as the one before: with 6 it gives
/// up after 0.16 seconds, with 8 after 0.64.
pub fn once_free<T>(tries: u32, work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    try_again(tries, |millis| std::thread::sleep(std::time::Duration::from_millis(millis)), work)
}

/// `wait` gets the milliseconds to wait.
fn try_again<T>(tries: u32, mut wait: impl FnMut(u64), mut work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let in_use = |error: &io::Error| {
        let code = error.raw_os_error().map(|code| code as u32);
        matches!(code, Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION))
    };
    let mut pause = 5;
    for _ in 1..tries {
        match work() {
            Err(error) if in_use(&error) => wait(pause),
            done => return done,
        }
        pause *= 2;
    }
    work()
}

/// Write `content` to `path` and return only once it is on the disk. NTFS keeps a rename that follows safe across
/// a power cut, but not what was written before it.
pub fn write_to_disk(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(content)?;
    file.sync_all()
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "state.json".to_owned())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use chrono::NaiveTime;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    fn utc() -> FixedOffset {
        FixedOffset::east_opt(0).unwrap()
    }

    /// A time in September 2026. The 14th is a Monday.
    fn at(day: u32, hour: u32, minute: u32) -> Now {
        utc().with_ymd_and_hms(2026, 9, day, hour, minute, 0).unwrap()
    }

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    fn make_state(weekday: u32, hour: u32) -> State {
        State::with_steps(
            vec![Step::with_id("A", "", "", "a"), Step::with_id("B", "", "", "b")],
            Settings { weekday, hour, ..Settings::default() },
        )
    }

    /// A folder of the test's own in the temporary folder, removed with all in it once the test is done.
    pub struct TestDir(PathBuf);

    impl std::ops::Deref for TestDir {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn temp_dir(name: &str) -> TestDir {
        let dir = std::env::temp_dir().join(format!("update-check-test-{name}-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        TestDir(dir)
    }

    #[test]
    fn cycle_starts_on_most_recent_reminder_day_after_its_hour() {
        let state = make_state(0, 10);
        assert_eq!(state.current_cycle_start(&at(14, 10, 0)), date(2026, 9, 14));
        assert_eq!(state.current_cycle_start(&at(16, 8, 30)), date(2026, 9, 14));
        assert_eq!(state.current_cycle_start(&at(14, 9, 59)), date(2026, 9, 7));
        assert_eq!(state.next_reminder(&at(16, 0, 0)), date(2026, 9, 21));
    }

    #[test]
    fn new_cycle_clears_checks_but_keeps_history() {
        let mut state = make_state(0, 10);
        state.roll_over(&at(14, 11, 0));
        state.set_done("a", true, &at(14, 12, 0));
        state.set_done("b", true, &at(14, 12, 0));
        assert!(state.is_complete());

        assert!(!state.roll_over(&at(21, 9, 59)));
        assert!(state.roll_over(&at(21, 10, 0)));
        assert!(state.done.is_empty());
        assert!(!state.is_complete());
        assert_eq!(state.last_completed, Some(at(14, 12, 0)));
    }

    #[test]
    fn daylight_saving_change_does_not_restart_the_week() {
        let summer = FixedOffset::east_opt(2 * 3600).unwrap();
        let winter = FixedOffset::east_opt(3600).unwrap();
        let mut state = make_state(0, 10);
        state.roll_over(&summer.with_ymd_and_hms(2026, 10, 19, 11, 0, 0).unwrap());
        state.set_done("a", true, &summer.with_ymd_and_hms(2026, 10, 19, 11, 0, 0).unwrap());

        assert!(!state.roll_over(&winter.with_ymd_and_hms(2026, 10, 26, 9, 30, 0).unwrap()));
        assert_eq!(state.done, BTreeSet::from(["a".to_owned()]));
    }

    #[test]
    fn a_week_begun_by_a_wrong_clock_ends_once_the_clock_is_right() {
        let clock = |year| utc().with_ymd_and_hms(year, 1, 9, 12, 0, 0).unwrap();
        let (wrong, right) = (clock(2040), clock(2030));
        let today = right.date_naive();
        let mut state = make_state(0, 10);
        state.completed_weeks = vec![date(2029, 12, 31)];
        state.last_done.insert("c".to_owned(), date(2030, 1, 1));
        // The clock says 2040, and the whole checklist is ticked off.
        state.roll_over(&wrong);
        state.set_done("a", true, &wrong);
        state.set_done("b", true, &wrong);
        assert_eq!(state.completed_weeks.len(), 2);

        assert!(state.roll_over(&right));
        assert_eq!(state.cycle_start, Some(date(2030, 1, 7)));
        assert!(state.done.is_empty());
        assert_eq!(state.completed_weeks, [date(2029, 12, 31)]);
        assert_eq!((state.done_on("a", today), state.completed_on(today)), (None, None));
        assert_eq!(state.done_on("c", today), Some(date(2030, 1, 1)));
        assert!(!state.roll_over(&right));
    }

    #[test]
    fn a_clock_that_is_behind_costs_nothing() {
        let mut state = make_state(0, 10);
        state.roll_over(&at(16, 9, 0));
        state.set_done("a", true, &at(16, 9, 0));
        state.set_done("b", true, &at(16, 9, 0));
        let before = state.clone();
        assert!(!state.roll_over(&utc().with_ymd_and_hms(2020, 1, 1, 0, 5, 0).unwrap()));
        assert_eq!(state, before);
        assert!(!state.roll_over(&at(16, 9, 30)));
        assert_eq!((state.is_complete(), state.streak(&at(16, 9, 30))), (true, 1));
    }

    #[test]
    fn moving_reminder_to_earlier_day_keeps_progress() {
        let mut state = make_state(0, 10);
        state.roll_over(&at(14, 11, 0));
        state.set_done("a", true, &at(14, 11, 0));
        state.settings.weekday = 6;
        assert!(!state.roll_over(&at(15, 9, 0)));
        assert_eq!(state.done, BTreeSet::from(["a".to_owned()]));
    }

    #[test]
    fn moving_the_reminder_keeps_this_weeks_ticks() {
        let mut finished = make_state(0, 10);
        finished.completed_weeks = vec![date(2026, 8, 31), date(2026, 9, 7)];
        finished.roll_over(&at(14, 10, 0));
        finished.set_done("a", true, &at(14, 11, 0));
        finished.set_done("b", true, &at(14, 11, 0));

        // To Wednesday at 18:00, the day first. By the hour from before, a week would have begun that morning.
        let now = at(16, 14, 0);
        let mut state = finished.clone();
        for hour in [10, 18] {
            state.reschedule(2, hour, &now);
            assert!(!state.roll_over(&at(16, 14, 1)));
            assert_eq!((state.is_complete(), state.streak(&now)), (true, 3), "{hour}");
            assert_eq!(state.next_reminder(&now), date(2026, 9, 23), "{hour}");
        }
        assert_eq!(state.last_completed, Some(at(14, 11, 0)));
        // Nor does it begin that evening.
        assert!(!state.roll_over(&at(16, 18, 0)));
        // And back again.
        let mut back = state.clone();
        back.reschedule(0, 10, &now);
        assert!(!back.roll_over(&at(20, 14, 0)) && back.is_complete());
        assert_eq!((back.next_reminder(&now), back.streak(&now)), (date(2026, 9, 21), 3));
        assert!(back.roll_over(&at(21, 10, 0)));

        // Taking a tick back and setting it again counts the week once.
        state.set_done("b", false, &now);
        assert_eq!(state.streak(&now), 2);
        state.set_done("b", true, &now);
        assert_eq!(state.streak(&now), 3);
        assert!(state.roll_over(&at(23, 18, 0)));
        assert_eq!((state.done.len(), state.streak(&at(23, 18, 0))), (0, 3));

        // An open list goes on too, and finishing it after the move still counts for this week.
        let mut open = make_state(0, 10);
        open.completed_weeks = vec![date(2026, 9, 7)];
        open.roll_over(&at(14, 10, 0));
        open.set_done("a", true, &at(14, 11, 0));
        open.reschedule(2, 10, &now);
        assert!(!open.roll_over(&now) && open.done_count() == 1);
        open.set_done("b", true, &now);
        assert_eq!(open.streak(&now), 2);
    }

    #[test]
    fn unchecking_a_step_reopens_the_week() {
        let mut state = make_state(0, 10);
        state.roll_over(&at(14, 11, 0));
        state.set_done("a", true, &at(14, 11, 0));
        state.set_done("b", true, &at(14, 11, 0));
        state.set_done("b", false, &at(14, 12, 0));
        assert!(!state.is_complete());
    }

    #[test]
    fn reminds_at_most_once_a_day_until_complete() {
        let mut state = make_state(0, 10);
        let now = at(14, 10, 0);
        state.roll_over(&now);
        assert!(state.should_remind(&now));

        state.last_reminded = Some(now.date_naive());
        assert!(!state.should_remind(&at(14, 18, 0)));
        assert!(state.should_remind(&at(15, 10, 0)));

        state.set_done("a", true, &now);
        state.set_done("b", true, &now);
        assert!(!state.should_remind(&at(16, 10, 0)));
    }

    #[test]
    fn on_the_reminder_day_the_reminder_waits_for_the_new_week() {
        let mut state = make_state(0, 10);
        state.roll_over(&at(8, 11, 0));
        assert!(state.should_remind(&at(13, 23, 0)));
        assert!(!state.should_remind(&at(14, 0, 0)));
        assert!(!state.should_remind(&at(14, 9, 59)));
        assert!(state.roll_over(&at(14, 10, 0)));
        assert!(state.should_remind(&at(14, 10, 0)));
        // A week that begins at midnight leaves nothing to wait for.
        assert!(make_state(0, 0).should_remind(&at(14, 0, 0)));
    }

    #[test]
    fn no_reminder_without_steps() {
        let mut state = State::with_steps(Vec::new(), Settings::default());
        state.roll_over(&at(14, 10, 0));
        assert!(!state.should_remind(&at(14, 10, 0)));
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = temp_dir("round-trip");
        let path = dir.join("nested").join("state.json");
        let mut state = make_state(4, 18);
        state.settings.appearance = "Dark".to_owned();
        state.settings.autostart = Some(false);
        state.settings.setup_tab = true;
        state.roll_over(&at(18, 19, 0));
        state.set_done("a", true, &at(18, 19, 0));
        state.set_done("b", false, &at(18, 19, 0));
        state.last_reminded = Some(date(2026, 9, 18));
        state.ignored_apps = ["Microsoft.BingWeather".to_owned(), "Microsoft OneDrive".to_owned()].into();
        state.winget_skipped = ["Epic Online Services 4.0.1 → 4.3.1".to_owned()].into();
        state.setup_done = ["night-light".to_owned(), "steam-settings".to_owned()].into();
        state.notices_seen = ["windows-26100-2026-10-13".to_owned()].into();
        assert!(state.remember_waiting(|_| Some(["Mozilla Firefox 145.0.1 → 146.0".to_owned()].into())));

        save(&state, &path).unwrap();
        assert_eq!(load(&path).unwrap(), state);
    }

    #[test]
    fn a_checklist_saved_as_it_already_is_leaves_the_file_alone() {
        let dir = temp_dir("unchanged");
        let path = dir.join("state.json");
        let mut state = make_state(0, 10);
        save(&state, &path).unwrap();
        let long_ago = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(long_ago).unwrap();

        save(&state, &path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), long_ago);

        state.set_done("a", true, &at(14, 11, 0));
        save(&state, &path).unwrap();
        assert_ne!(std::fs::metadata(&path).unwrap().modified().unwrap(), long_ago);
        assert_eq!(load(&path).unwrap(), state);
    }

    #[test]
    fn a_file_that_cannot_be_replaced_stays_as_it_was() {
        let dir = temp_dir("replace");
        let (path, new) = (dir.join("list.txt"), dir.join("list.txt.tmp"));
        replace_file(&path, b"before").unwrap();
        // The new text can't be written, as on a full disk.
        std::fs::create_dir(&new).unwrap();
        assert!(replace_file(&path, b"after").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"before");
        std::fs::remove_dir(&new).unwrap();
        replace_file(&path, b"after").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"after");
        assert!(!new.exists());

        // Written, but it can't take the other one's place: nothing is left lying around.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(replace_file(&path, b"after").is_err());
        assert!(path.is_dir() && !new.exists());
    }

    /// Opens the file as most programs read one: until it is closed, nobody can delete or replace it.
    fn read_by_another_program(path: &Path) -> std::fs::File {
        std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path).unwrap()
    }

    #[test]
    fn a_file_open_elsewhere_for_a_moment_is_replaced_all_the_same() {
        let dir = temp_dir("in-use");
        let (path, new) = (dir.join("list.txt"), dir.join("list.txt.tmp"));
        for open in [&path, &new] {
            std::fs::write(&path, "before").unwrap();
            std::fs::write(&new, "after").unwrap();
            let mut reader = Some(read_by_another_program(open));
            let mut waits = Vec::new();
            let wait = |pause| {
                waits.push(pause);
                if waits.len() == 2 {
                    reader = None;
                }
            };
            try_again(6, wait, || std::fs::rename(&new, &path)).unwrap();
            // More waits if a real virus scanner looks at it too.
            assert!(waits.starts_with(&[5, 10]), "{waits:?}");
            assert_eq!(std::fs::read(&path).unwrap(), b"after");
            assert!(!new.exists());
        }
    }

    #[test]
    fn a_file_that_stays_open_elsewhere_is_an_error_in_the_end() {
        let dir = temp_dir("stays-in-use");
        let (path, new) = (dir.join("list.txt"), dir.join("list.txt.tmp"));
        std::fs::write(&path, "before").unwrap();
        let reader = read_by_another_program(&path);
        let start = std::time::Instant::now();
        assert!(replace_file(&path, b"after").is_err());
        // It didn't give up at once.
        assert!(start.elapsed().as_millis() >= 5 + 10 + 20 + 40 + 80);
        assert!(!new.exists());
        drop(reader);
        assert_eq!(std::fs::read(&path).unwrap(), b"before");

        // What waiting can't help with fails at once.
        let wait = |_| panic!("waited for a file that isn't there");
        let gone = try_again(6, wait, || std::fs::rename(&new, &path));
        assert_eq!(gone.unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn loads_cycle_start_saved_as_timestamp() {
        let dir = temp_dir("timestamp");
        let path = dir.join("state.json");
        save(&make_state(0, 10), &path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("\"cycle_start\": null", "\"cycle_start\": \"2026-09-14T10:00:00\""))
            .unwrap();
        assert_eq!(load(&path).unwrap().cycle_start, Some(date(2026, 9, 14)));
    }

    #[test]
    fn missing_file_gives_default_checklist() {
        let state = load(&temp_dir("missing").join("state.json")).unwrap();
        assert_eq!(state, State::default());
        assert!(!state.steps.is_empty());
        // Not asked yet: the first start asks before setting anything up.
        assert_eq!(state.settings.autostart, None);
    }

    #[test]
    fn an_answer_about_the_reminder_is_kept() {
        let dir = temp_dir("answer");
        let path = dir.join("state.json");
        let mut state = make_state(0, 10);
        state.settings.autostart = Some(true);
        save(&state, &path).unwrap();
        assert_eq!(load(&path).unwrap().settings.autostart, Some(true));
    }

    /// A drive that isn't there.
    pub fn missing_drive() -> PathBuf {
        ('D'..='Z').rev().map(|letter| PathBuf::from(format!(r"{letter}:\"))).find(|drive| !drive.exists()).unwrap()
    }

    #[test]
    fn what_cant_be_reached_isnt_gone() {
        use windows_sys::Win32::Foundation::{ERROR_BAD_NET_NAME, ERROR_BAD_NETPATH};

        let dir = temp_dir("gone");
        let error = |path: &Path| std::fs::read(path).unwrap_err();
        for path in [dir.join("state.json"), dir.join("UpdateCheck").join("state.json")] {
            assert!(says_it_is_gone(&error(&path), &path));
            assert_eq!(read(&path).unwrap(), Some(State::default()));
        }
        let away = missing_drive().join("UpdateCheck").join("state.json");
        assert_eq!(error(&away).kind(), io::ErrorKind::NotFound);
        assert!(!says_it_is_gone(&error(&away), &away));
        assert!(read(&away).is_err() && load(&away).is_err());
        for code in [ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME] {
            let error = io::Error::from_raw_os_error(code as i32);
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            assert!(!says_it_is_gone(&error, Path::new(r"\\nas\share\state.json")));
        }
    }

    #[test]
    fn a_downloads_folder_that_cant_be_reached_isnt_replaced_by_the_accounts_own() {
        let profile = temp_dir("default-file");
        let own = profile.join(r"Downloads\UpdateCheck\state.json");
        let moved = missing_drive().join("Downloads");
        let default_file = || default_file(Some(&profile), || Some(moved.clone()));
        assert_eq!(default_file(), moved.join(r"UpdateCheck\state.json"));
        assert!(!profile.join("Downloads").exists());
        // Kept there from before the folder was moved.
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "{}").unwrap();
        assert_eq!(default_file(), own);
    }

    #[test]
    fn only_the_default_file_moves_along() {
        let (original, copy) = (Path::new(r"D:\a\state.json"), Path::new(r"E:\a\state.json"));
        let after = |mut in_use: Option<PathBuf>| {
            replace_in_use(&mut in_use, copy, original);
            in_use
        };
        assert_eq!(after(Some(original.to_owned())), Some(copy.to_owned()));
        // Never looked for, as the file in use is one that was named.
        assert_eq!(after(None), None);
    }

    #[test]
    fn unreadable_file_is_backed_up() {
        let dir = temp_dir("unreadable");
        let path = dir.join("state.json");
        for (damaged, kept) in [("{not json", "state.json.bak"), ("{other", "state.json.bak2")] {
            std::fs::write(&path, damaged).unwrap();
            assert_eq!(read(&path).unwrap(), None);
            let state = load(&path).unwrap();
            assert_eq!(state, State { damaged: Some(kept.to_owned()), ..State::default() });
            // Whoever opens the window next still learns of it.
            save(&state, &path).unwrap();
            assert_eq!(load(&path).unwrap(), state);
        }
        assert_eq!(std::fs::read_to_string(dir.join("state.json.bak")).unwrap(), "{not json");
        assert_eq!(std::fs::read_to_string(dir.join("state.json.bak2")).unwrap(), "{other");
    }

    #[test]
    fn checklist_saved_before_a_new_default_step_gets_it_once() {
        let dir = temp_dir("new-default");
        let path = dir.join("state.json");
        let mut state = State::default();
        state.steps.retain(|step| step.id != GRAPHICS_STEP);
        save(&state, &path).unwrap();
        let mut data: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        data.as_object_mut().unwrap().remove("offered_steps");
        std::fs::write(&path, data.to_string()).unwrap();

        let mut loaded = load(&path).unwrap();
        let ids: Vec<&str> = loaded.steps.iter().map(|step| step.id.as_str()).collect();
        let position = |id: &str| ids.iter().position(|own| *own == id).unwrap();
        assert_eq!(position(GRAPHICS_STEP), position("drivers") + 1);

        loaded.steps.retain(|step| step.id != GRAPHICS_STEP);
        save(&loaded, &path).unwrap();
        assert!(load(&path).unwrap().steps.iter().all(|step| step.id != GRAPHICS_STEP));
    }

    #[test]
    fn new_default_step_goes_after_the_last_earlier_default_step_or_at_the_end() {
        let offered: BTreeSet<String> = ORIGINAL_DEFAULT_STEPS.iter().map(|id| (*id).to_owned()).collect();
        let mut after_windows_update = State::with_steps(
            vec![Step::with_id("Windows Update", "", "", "windows-update"), Step::with_id("Mine", "", "", "mine")],
            Settings::default(),
        );
        let mut only_custom = State::with_steps(vec![Step::with_id("Mine", "", "", "mine")], Settings::default());
        for state in [&mut after_windows_update, &mut only_custom] {
            state.offered_steps = offered.clone();
            state.add_new_default_steps();
        }
        let ids = |state: &State| state.steps.iter().map(|step| step.id.clone()).collect::<Vec<_>>();
        assert_eq!(
            ids(&after_windows_update),
            ["windows-update", GRAPHICS_STEP, STORAGE_STEP, APPS_STEP, FIREWALL_STEP, "mine"]
        );
        assert_eq!(ids(&only_custom), ["mine", GRAPHICS_STEP, STORAGE_STEP, APPS_STEP, FIREWALL_STEP]);
    }

    #[test]
    fn ticking_a_step_records_the_day_it_was_done() {
        let mut state = make_state(0, 10);
        state.roll_over(&at(14, 10, 0));
        state.set_done("a", true, &at(16, 9, 0));
        assert_eq!(state.last_done, BTreeMap::from([("a".to_owned(), date(2026, 9, 16))]));

        // Un-ticking is a correction to this week, not a claim that it was never done.
        state.set_done("a", false, &at(16, 9, 0));
        assert_eq!(state.last_done, BTreeMap::from([("a".to_owned(), date(2026, 9, 16))]));
    }

    #[test]
    fn last_done_and_the_streak_survive_a_round_trip() {
        let mut state = make_state(0, 10);
        state.roll_over(&at(14, 10, 0));
        state.set_done("a", true, &at(14, 11, 0));
        state.set_done("b", true, &at(14, 11, 0));
        let dir = temp_dir("streak-trip");
        let path = dir.join("state.json");
        save(&state, &path).unwrap();

        let loaded = load(&path).unwrap();
        assert_eq!(
            loaded.last_done,
            BTreeMap::from([("a".to_owned(), date(2026, 9, 14)), ("b".to_owned(), date(2026, 9, 14))])
        );
        assert_eq!(loaded.completed_weeks, [date(2026, 9, 14)]);
    }

    #[test]
    fn a_checklist_from_before_these_were_recorded_still_loads() {
        let dir = temp_dir("old");
        let path = dir.join("state.json");
        std::fs::write(&path, r#"{"steps": [], "settings": {}}"#).unwrap();
        let state = load(&path).unwrap();
        assert!(state.last_done.is_empty());
        assert!(state.completed_weeks.is_empty());
    }

    #[test]
    fn a_checklist_the_python_version_saved_loads_and_saves_alike() {
        // As the first versions, written in Python, saved it.
        let text = r#"{
  "steps": [
    {"title": "Windows Update", "detail": "Install pending updates, then restart if asked.", "action": "ms-settings:windowsupdate", "id": "windows-update"},
    {"title": "Optional driver updates", "detail": "Review optional updates for drivers and firmware.", "action": "ms-settings:windowsupdate-optionalupdates", "id": "drivers"},
    {"title": "Graphics drivers", "detail": "", "action": "", "id": "graphics"},
    {"title": "Microsoft Store apps", "detail": "Open the Library and click “Get updates”.", "action": "ms-windows-store://downloadsandupdates", "id": "store"},
    {"title": "Desktop apps", "detail": "Upgrade everything winget manages.", "action": "winget upgrade --all", "id": "winget"}
  ],
  "settings": {"weekday": 0, "hour": 10, "appearance": "System", "autostart": true},
  "cycle_start": "2026-11-02",
  "done": ["drivers", "graphics", "store", "windows-update", "winget"],
  "last_completed": "2026-11-03T22:20:29.068829+01:00",
  "last_reminded": "2026-11-02",
  "offered_steps": ["backup", "defender", "drivers", "graphics", "storage", "store", "windows-update", "winget"],
  "last_done": {"backup": "2026-10-01", "winget": "2026-11-03"},
  "completed_weeks": ["2026-10-26", "2026-11-02"]
}"#;
        let dir = temp_dir("python");
        let path = dir.join("state.json");
        std::fs::write(&path, text).unwrap();
        let state = load(&path).unwrap();
        let ids: Vec<&str> = state.steps.iter().map(|step| step.id.as_str()).collect();
        // The step added since comes after the last of the earlier default steps the checklist kept.
        assert_eq!(ids, ["windows-update", "drivers", "graphics", "store", "winget", APPS_STEP, FIREWALL_STEP]);
        // The Store's button has another name by now.
        assert_eq!(state.steps[3].detail, "Click “Check for updates”.");
        assert_eq!(state.steps[..5], default_steps()[..5]);
        assert_eq!(state.settings, Settings { autostart: Some(true), ..Settings::default() });
        assert_eq!(state.cycle_start, Some(date(2026, 11, 2)));
        assert_eq!(state.done.len(), 5);
        assert_eq!(
            state.last_completed.map(|time| time.to_rfc3339()).as_deref(),
            Some("2026-11-03T22:20:29.068829+01:00")
        );
        assert_eq!(state.last_reminded, Some(date(2026, 11, 2)));
        assert_eq!(state.last_done.get("winget"), Some(&date(2026, 11, 3)));
        assert_eq!(state.completed_weeks, [date(2026, 10, 26), date(2026, 11, 2)]);
        // Saved again, it reads back the same.
        save(&state, &path).unwrap();
        assert_eq!(load(&path).unwrap(), state);
    }

    #[test]
    fn odd_values_fall_back_to_their_defaults() {
        let dir = temp_dir("odd");
        let path = dir.join("state.json");
        std::fs::write(
            &path,
            r#"{"steps": [{"title": "Kept"}, {"detail": "no title"}, 5], "settings": {"weekday": 9, "hour": "ten", "appearance": "Neon"}}"#,
        )
        .unwrap();
        let state = load(&path).unwrap();
        assert_eq!(state.steps[0].title, "Kept");
        assert_eq!(state.steps[0].id.len(), 8);
        assert_eq!(state.settings, Settings::default());
    }

    #[test]
    fn finishing_a_week_adds_it_to_the_streak() {
        let mut state = make_state(0, 10);
        state.completed_weeks = vec![date(2026, 8, 31), date(2026, 9, 7)];
        state.roll_over(&at(14, 10, 0));
        // This week isn't finished yet, which doesn't break the run behind it.
        assert_eq!(state.streak(&at(14, 10, 0)), 2);

        state.set_done("a", true, &at(14, 11, 0));
        state.set_done("b", true, &at(14, 11, 0));
        assert_eq!(state.streak(&at(14, 11, 0)), 3);
    }

    #[test]
    fn a_missed_week_ends_the_streak() {
        let mut state = make_state(0, 10);
        state.completed_weeks = vec![date(2026, 8, 24), date(2026, 9, 7)];
        state.roll_over(&at(14, 10, 0));
        assert_eq!(state.streak(&at(14, 10, 0)), 1);
    }

    #[test]
    fn un_ticking_takes_this_week_back_off_the_streak() {
        let mut state = make_state(0, 10);
        state.last_completed = Some(at(8, 9, 0));
        state.roll_over(&at(14, 10, 0));
        state.set_done("a", true, &at(14, 11, 0));
        state.set_done("b", true, &at(14, 11, 0));
        assert_eq!(state.completed_weeks, [date(2026, 9, 14)]);

        state.set_done("b", false, &at(14, 12, 0));
        assert!(state.completed_weeks.is_empty());
        assert_eq!(state.last_completed, Some(at(8, 9, 0)), "the checklist wasn't finished today after all");

        // Next week's ticks have nothing to do with this one's.
        state.set_done("b", true, &at(14, 13, 0));
        state.roll_over(&at(21, 10, 0));
        state.set_done("a", true, &at(21, 11, 0));
        state.set_done("a", false, &at(21, 11, 0));
        assert_eq!(state.completed_weeks, [date(2026, 9, 14)]);
        assert_eq!(state.last_completed, Some(at(14, 13, 0)));
    }

    #[test]
    fn removing_the_last_open_step_finishes_the_week_until_it_is_back() {
        let mut state = make_state(0, 10);
        state.last_completed = Some(at(8, 9, 0));
        state.roll_over(&at(14, 10, 0));
        state.set_done("a", true, &at(14, 11, 0));
        state.count_week(&at(14, 11, 0));
        assert!(state.completed_weeks.is_empty(), "one step is still open");

        let credit = state.credit_to_come().unwrap();
        let removed = state.steps.pop().unwrap();
        state.count_week(&at(14, 12, 0));
        assert_eq!(state.completed_weeks, [date(2026, 9, 14)]);
        assert_eq!(state.last_completed, Some(at(14, 12, 0)));
        assert_eq!(state.credit_to_come(), None, "it counts once");
        state.count_week(&at(14, 13, 0));
        assert_eq!(state.last_completed, Some(at(14, 12, 0)));

        state.steps.push(removed);
        state.take_back(credit);
        assert!(state.completed_weeks.is_empty());
        assert_eq!(state.last_completed, Some(at(8, 9, 0)));

        // The same if the last open one was ticked after another was removed.
        state.set_done("a", false, &at(14, 14, 0));
        let credit = state.credit_to_come().unwrap();
        let removed = state.steps.pop().unwrap();
        state.set_done("a", true, &at(14, 14, 0));
        assert_eq!(state.completed_weeks, [date(2026, 9, 14)]);
        state.steps.push(removed);
        assert!(!state.is_complete());
        state.take_back(credit);
        assert!(state.completed_weeks.is_empty());
        assert_eq!(state.last_completed, Some(at(8, 9, 0)));

        // The same if the reminder moved to another day in between.
        let credit = state.credit_to_come().unwrap();
        let removed = state.steps.pop().unwrap();
        state.count_week(&at(16, 12, 0));
        state.reschedule(1, 10, &at(16, 12, 0));
        assert_eq!(state.completed_weeks, [date(2026, 9, 15)]);
        state.steps.push(removed);
        state.take_back(credit);
        assert!(state.completed_weeks.is_empty());
        assert_eq!(state.last_completed, Some(at(8, 9, 0)));

        state.steps.clear();
        state.count_week(&at(14, 15, 0));
        assert!(state.completed_weeks.is_empty(), "no steps, nothing finished");
    }

    #[test]
    fn what_a_step_had_waiting_is_kept_once_for_each_tick() {
        let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<BTreeSet<_>>();
        let mut state = make_state(0, 10);
        state.roll_over(&at(14, 10, 0));
        state.set_done("a", true, &at(14, 11, 0));
        // Its lookup hasn't answered yet.
        assert!(!state.remember_waiting(|_| None));
        assert!(state.remember_waiting(|_| Some(names(&["one"]))));
        assert_eq!(state.waiting_at_tick, BTreeMap::from([("a".to_owned(), names(&["one"]))]));
        assert!(!state.remember_waiting(|_| Some(names(&["one", "two"]))), "what comes later isn't added");
        assert_eq!(state.waiting_at_tick["a"], names(&["one"]));

        // Ticked anew, it starts anew.
        state.set_done("a", false, &at(14, 12, 0));
        assert!(state.waiting_at_tick.is_empty());
        state.set_done("a", true, &at(14, 12, 0));
        assert!(state.remember_waiting(|_| Some(names(&["one", "two"]))));
        assert_eq!(state.waiting_at_tick["a"], names(&["one", "two"]));

        assert!(state.roll_over(&at(21, 10, 0)));
        assert!(state.waiting_at_tick.is_empty());
    }

    #[test]
    fn moving_the_reminder_day_keeps_the_streak() {
        let mut state = make_state(0, 10);
        // Three Mondays finished in a row.
        state.completed_weeks = vec![date(2026, 8, 31), date(2026, 9, 7), date(2026, 9, 14)];
        // The reminder moves to Wednesdays, so this week starts on the 16th and the weeks behind it no longer
        // line up with the days they were recorded on.
        state.settings.weekday = 2;
        assert_eq!(state.current_cycle_start(&at(17, 10, 0)), date(2026, 9, 16));
        assert_eq!(state.streak(&at(17, 10, 0)), 3);
    }

    #[test]
    fn last_completed_keeps_its_offset() {
        let mut state = make_state(0, 10);
        let when = FixedOffset::east_opt(3600).unwrap().from_utc_datetime(
            &NaiveDate::from_ymd_opt(2026, 9, 14).unwrap().and_time(NaiveTime::from_hms_opt(9, 30, 0).unwrap()),
        );
        state.last_completed = Some(when);
        let data = state.to_json();
        assert_eq!(data["last_completed"], "2026-09-14T10:30:00.000000+01:00");
        let loaded = State::from_json(data.as_object().unwrap());
        assert_eq!(loaded.last_completed.unwrap().offset(), when.offset());
    }
}
