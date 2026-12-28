//! Whether Microsoft still brings out updates for the version of Windows on this PC. Nothing on the PC says so,
//! which is why the days are written down here, from Microsoft's lifecycle pages:
//! <https://learn.microsoft.com/en-us/lifecycle/products/windows-11-home-and-pro> and
//! <https://learn.microsoft.com/en-us/lifecycle/products/windows-10-home-and-pro>.
//!
//! They hold for Home and Pro. The app says nothing about the other editions, some of which get updates for much
//! longer, nor about versions it doesn't know, such as those newer than itself.

use std::collections::BTreeSet;

use chrono::{DateTime, NaiveDate};

use crate::system::{self, Hive};
use crate::{pcinfo, sandbox};

/// The page of Settings that brings a newer version.
pub const WINDOWS_UPDATE: &str = "ms-settings:windowsupdate";
const WINDOWS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
/// Home and Pro as the registry names them, with those for one language or country, for workstations and for
/// education that go by the same days. Any of them may end in N, which comes without media apps.
const EDITIONS: [&str; 6] = [
    "Core",
    "CoreSingleLanguage",
    "CoreCountrySpecific",
    "Professional",
    "ProfessionalWorkstation",
    "ProfessionalEducation",
];
/// The versions of Windows 11 by build, with the last day each gets updates.
const WINDOWS_11: [(u32, &str, (i32, u32, u32)); 7] = [
    (22000, "21H2", (2023, 10, 10)),
    (22621, "22H2", (2024, 10, 8)),
    (22631, "23H2", (2025, 11, 11)),
    (26100, "24H2", (2026, 10, 13)),
    (26200, "25H2", (2027, 10, 12)),
    (28000, "26H1", (2028, 3, 14)),
    (26300, "26H2", (2028, 10, 10)),
];
/// The first and the last version of Windows 10.
const WINDOWS_10_FIRST: u32 = 10240;
const WINDOWS_10_LAST: u32 = 19045;
const WINDOWS_10_END: (i32, u32, u32) = (2025, 10, 14);
/// The last update of Windows 10 for everyone. A PC with a later one is enrolled for the extended updates.
const WINDOWS_10_LAST_UPDATE: u32 = 6466;
const EXTENDED_END: (i32, u32, u32) = (2027, 10, 12);
/// One of the extended updates from about three months ago, and when it came. An enrolled PC without it no longer
/// gets them, or hasn't been on for as long. Raised from time to time by the list on
/// <https://learn.microsoft.com/en-us/windows/release-health/release-information>.
const EXTENDED_RECENT: (u32, &str) = (7807, "October 2026");
/// They come every month, so an enrolled PC that got its newest one more days ago no longer gets them either, or hasn't
/// been on for as long. This also holds once the update above is an old one.
const EXTENDED_GAP: i64 = 100;
/// The packages Windows' updates come in. Anyone may read them.
const PACKAGES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\Packages";
/// How the names of the monthly updates begin.
const MONTHLY: &str = "Package_for_RollupFix~";
/// The state of a package that is installed. One a newer update replaced has another, and no time.
const INSTALLED: u32 = 112;
/// What a sandbox files another version under, as "Professional 26100 1", to see what the app says then.
const PRETENDED: &str = "windows version";
/// The day it got its newest update, as "2026-09-10".
const PRETENDED_DAY: &str = "last update";

/// A version of Windows that no longer gets updates, or a Windows 10 whose extended ones seem to have stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    build: u32,
    /// Such as "Windows 11, version 24H2".
    pub version: String,
    /// The last day it got them. None for the versions of Windows 10 before the last, which ended earlier, and for the
    /// last while the extended updates are only missing here.
    on: Option<NaiveDate>,
    /// The day the extended updates for Windows 10 end, while the PC can still have them.
    extended: Option<NaiveDate>,
    /// Which of them are missing while they seem to have stopped, such as "from October 2026 or later".
    missing: String,
}

impl Ended {
    /// What the app remembers once the user has seen the notice. Another version that ends gets one of its own.
    pub fn key(&self) -> String {
        key(self.build, self.on)
    }

    /// Whether the PC was enrolled for the extended updates, but has none of the last months.
    fn lapsed(&self) -> bool {
        self.build == WINDOWS_10_LAST && self.on.is_none()
    }

    /// For the PC info tab.
    pub fn row(&self) -> String {
        if self.lapsed() {
            return format!("No security update {}, although this PC was enrolled.", self.missing);
        }
        let since = self.on.map(|on| format!("Ended {}. ", pcinfo::date_text(on))).unwrap_or_default();
        format!("{since}This version of Windows no longer gets security updates.")
    }

    pub fn title(&self) -> String {
        if self.lapsed() {
            return format!("{} hasn't been updated for months", self.version);
        }
        format!("{} no longer gets updates", self.version)
    }

    /// What that means and what to do, in a few sentences.
    pub fn text(&self) -> String {
        const ONCE: &str = "Update Check tells you this only once. PC info keeps showing it in red.";
        if self.lapsed() {
            let until = self.extended.map(|until| format!(" until {}", pcinfo::date_text(until))).unwrap_or_default();
            return format!(
                "This PC was enrolled for the extended security updates, but has none {}. Microsoft can stop them once \
                 nobody signs in with the Microsoft account used to enroll.\n\nLet Windows Update look for updates. If \
                 the page says Enroll now, enrolling again brings them{until}.\n\n{ONCE}",
                self.missing
            );
        }
        let since = match self.on {
            Some(on) => format!("Microsoft ended them on {}.", pcinfo::date_text(on)),
            None => "Microsoft has ended them.".to_owned(),
        };
        let extended = self.extended.map(pcinfo::date_text);
        let way = match (self.build, extended) {
            (22000.., _) => {
                "Windows Update has a newer version for free if this PC can run it. Your files and apps stay."
                    .to_owned()
            }
            (WINDOWS_10_LAST, Some(until)) => format!(
                "Windows Update has Windows 11 for free if this PC can run it. If it can't, Enroll now on the same \
                 page brings security updates until {until}."
            ),
            (_, Some(until)) => format!(
                "Windows Update has Windows 11 for free if this PC can run it, or else the last version of \
                 Windows 10, which can still get security updates until {until}."
            ),
            (_, None) => "Windows Update has Windows 11 for free if this PC can run it.".to_owned(),
        };
        format!("{since} Security holes found since then stay open on this PC.\n\n{way}\n\n{ONCE}")
    }
}

/// Forgets that the user was told of extended updates that had stopped once the PC gets them again, so it can say so
/// if they stop another time. An end stays told of, as it is for good. Returns whether there was something to forget.
pub fn forget_lapse(ended: Option<&Ended>, seen: &mut BTreeSet<String>) -> bool {
    ended.is_none() && seen.remove(&key(WINDOWS_10_LAST, None))
}

fn key(build: u32, on: Option<NaiveDate>) -> String {
    match on {
        Some(on) => format!("windows-{build}-{on}"),
        None => format!("windows-{build}"),
    }
}

/// The version on this PC if it no longer gets updates by `today`. Quick unless the PC is `enrolled`.
pub fn ended(today: NaiveDate) -> Option<Ended> {
    let (edition, build, update) = version()?;
    let last = if is_judged(&edition) && is_extended(build, update) { last_update() } else { None };
    judge(&edition, build, update, last, today)
}

/// Whether this is a Windows 10 with extended updates. The day of the last one is looked up among thousands of keys,
/// so not on the window's thread.
pub fn enrolled() -> bool {
    version().is_some_and(|(edition, build, update)| is_judged(&edition) && is_extended(build, update))
}

fn is_extended(build: u32, update: u32) -> bool {
    build == WINDOWS_10_LAST && update > WINDOWS_10_LAST_UPDATE
}

/// The edition, the build and the update of the Windows on this PC. None for one for servers.
fn version() -> Option<(String, u32, u32)> {
    if let Some(text) = sandbox::pretended(PRETENDED) {
        let mut parts = text.split(' ');
        return Some((parts.next()?.to_owned(), parts.next()?.parse().ok()?, parts.next()?.parse().ok()?));
    }
    if system::is_server() {
        return None;
    }
    let text = |name| system::reg_string(Hive::LocalMachine, WINDOWS, name);
    let update = system::reg_dword(Hive::LocalMachine, WINDOWS, "UBR").unwrap_or(0);
    Some((text("EditionID")?, text("CurrentBuild")?.parse().ok()?, update))
}

/// The day Windows got its newest monthly update.
fn last_update() -> Option<NaiveDate> {
    if sandbox::on() {
        return sandbox::pretended(PRETENDED_DAY)?.parse().ok();
    }
    let packages = system::reg_subkeys(Hive::LocalMachine, PACKAGES);
    newest(packages.iter().filter(|name| name.starts_with(MONTHLY)).map(|name| {
        let key = format!(r"{PACKAGES}\{name}");
        ["CurrentState", "InstallTimeHigh", "InstallTimeLow"]
            .map(|value| system::reg_dword(Hive::LocalMachine, &key, value))
    }))
}

/// The day the newest of the packages installed came, by the state of each and the halves of its time.
fn newest(packages: impl Iterator<Item = [Option<u32>; 3]>) -> Option<NaiveDate> {
    let time = packages
        .filter(|[state, ..]| *state == Some(INSTALLED))
        .filter_map(|[_, high, low]| Some((u64::from(high?) << 32) | u64::from(low?)))
        .max()?;
    // Hundreds of nanoseconds since 1601.
    let seconds = i64::try_from(time / 10_000_000).ok()? - 11_644_473_600;
    Some(DateTime::from_timestamp(seconds, 0)?.date_naive())
}

/// Whether the days known here go for this edition.
fn is_judged(edition: &str) -> bool {
    EDITIONS.iter().any(|name| edition.strip_prefix(name).is_some_and(|rest| ["", "N"].contains(&rest)))
}

fn judge(edition: &str, build: u32, update: u32, last: Option<NaiveDate>, today: NaiveDate) -> Option<Ended> {
    if !is_judged(edition) {
        return None;
    }
    let extended = day(EXTENDED_END).filter(|end| today <= *end);
    let missing = String::new();
    let ended = match build {
        WINDOWS_10_LAST if is_extended(build, update) => {
            let missing = missing_updates(update, last, today);
            let extended = extended.filter(|_| missing.is_some());
            let on = if extended.is_none() { Some(day(EXTENDED_END)?) } else { None };
            let missing = missing.unwrap_or_default();
            Ended { build, version: "Windows 10".to_owned(), on, extended, missing }
        }
        WINDOWS_10_LAST => {
            Ended { build, version: "Windows 10".to_owned(), on: Some(day(WINDOWS_10_END)?), extended, missing }
        }
        WINDOWS_10_FIRST..WINDOWS_10_LAST => {
            Ended { build, version: "This version of Windows 10".to_owned(), on: None, extended, missing }
        }
        _ => {
            let (_, name, end) = WINDOWS_11.iter().find(|(known, ..)| *known == build)?;
            let version = format!("Windows 11, version {name}");
            Ended { build, version, on: Some(day(*end)?), extended: None, missing }
        }
    };
    ended.on.is_none_or(|on| today > on).then_some(ended)
}

/// Which extended updates a PC with this one, which came on the day `last`, should have by now.
fn missing_updates(update: u32, last: Option<NaiveDate>, today: NaiveDate) -> Option<String> {
    if update < EXTENDED_RECENT.0 {
        return Some(format!("from {} or later", EXTENDED_RECENT.1));
    }
    let last = last.filter(|last| (today - *last).num_days() > EXTENDED_GAP)?;
    Some(format!("since {}", pcinfo::date_text(last)))
}

fn day((year, month, day): (i32, u32, u32)) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    #[test]
    fn a_version_ends_after_its_last_day_of_updates() {
        assert_eq!(judge("Professional", 26100, 9000, None, on("2026-10-13")), None);
        let ended = judge("Professional", 26100, 9000, None, on("2026-10-14")).unwrap();
        assert_eq!(ended.title(), "Windows 11, version 24H2 no longer gets updates");
        assert_eq!(ended.row(), "Ended Oct 13, 2026. This version of Windows no longer gets security updates.");
        assert!(ended.text().contains("newer version for free") && !ended.text().contains("Windows 11 for free"));
        assert!(judge("CoreN", 22631, 1, None, on("2026-12-26")).is_some());
        assert_eq!(judge("Core", 26300, 1, None, on("2026-12-26")), None);
        // Every day is a real one.
        assert!(WINDOWS_11.iter().all(|(.., end)| day(*end).is_some()));
        assert!(day(WINDOWS_10_END).is_some() && day(EXTENDED_END).is_some());
    }

    #[test]
    fn windows_10_goes_on_only_with_the_extended_updates() {
        let today = on("2026-12-26");
        let ended = judge("Core", 19045, 6466, None, today).unwrap();
        assert_eq!(ended.title(), "Windows 10 no longer gets updates");
        assert!(ended.text().contains("Oct 14, 2025") && ended.text().contains("Enroll now"));
        assert_eq!(judge("Core", 19045, 7943, None, today), None);
        let later = judge("Core", 19045, 7000, None, on("2027-10-13")).unwrap();
        assert!(later.row().starts_with("Ended Oct 12, 2027.") && !later.text().contains("Enroll"));
        // It tells of the second end too, although it told of the first.
        assert_ne!(ended.key(), later.key());
        let old = judge("Professional", 18363, 1, None, today).unwrap();
        assert!(old.row().starts_with("This version") && old.text().contains("the last version of Windows 10"));
    }

    #[test]
    fn extended_updates_that_stopped_are_noticed() {
        let today = on("2026-12-28");
        let lapsed = judge("Professional", 19045, 6575, None, today).unwrap();
        assert_eq!(lapsed.title(), "Windows 10 hasn't been updated for months");
        assert!(lapsed.row().contains("October 2026") && lapsed.text().contains("brings them until Oct 12, 2027"));
        assert_eq!(judge("Professional", 19045, EXTENDED_RECENT.0, None, today), None);
        // It is told of apart from both ends, and gives way to the second.
        let never = judge("Professional", 19045, 6466, None, today).unwrap();
        let over = judge("Professional", 19045, 6575, None, on("2027-10-13")).unwrap();
        assert!(!never.lapsed() && !over.lapsed());
        assert!(lapsed.key() != never.key() && lapsed.key() != over.key());
    }

    #[test]
    fn extended_updates_that_stop_later_are_noticed_by_the_day_of_the_last() {
        let last = Some(on("2026-11-12"));
        let judge = |last, today| judge("Professional", 19045, 7846, last, on(today));
        assert_eq!(judge(last, "2027-02-20"), None);
        let lapsed = judge(last, "2027-02-21").unwrap();
        assert_eq!(lapsed.title(), "Windows 10 hasn't been updated for months");
        assert_eq!(lapsed.row(), "No security update since Nov 12, 2026, although this PC was enrolled.");
        assert!(lapsed.text().contains("but has none since Nov 12, 2026.") && lapsed.lapsed());
        // The end for everyone goes before it, and a day that can't be read or lies ahead says nothing.
        assert!(judge(last, "2027-10-13").unwrap().row().starts_with("Ended Oct 12, 2027."));
        assert_eq!(judge(None, "2027-10-12"), None);
        assert_eq!(judge(Some(on("2030-01-01")), "2027-02-21"), None);
        // Only the extended updates are missed this way.
        assert_eq!(super::judge("Professional", 26200, 1, last, on("2027-09-01")), None);
        assert!(is_extended(19045, 6467) && !is_extended(19045, 6466) && !is_extended(26200, 9000));
    }

    #[test]
    fn the_newest_update_installed_is_the_one_that_counts() {
        let time = |day: &str| {
            let since = on(day).and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp() + 11_644_473_600;
            let time = since as u64 * 10_000_000;
            [Some((time >> 32) as u32), Some(time as u32)]
        };
        let package = |state, [high, low]: [Option<u32>; 2]| [state, high, low];
        let (old, new) = (time("2026-09-09"), time("2026-11-12"));
        for (packages, expected) in [
            (vec![package(Some(112), old), package(Some(112), new)], Some("2026-11-12")),
            (vec![package(Some(112), new), package(Some(112), old)], Some("2026-11-12")),
            // Replaced by a newer one, or waiting for a restart.
            (vec![package(Some(64), [None, None]), package(Some(112), old)], Some("2026-09-09")),
            (vec![package(Some(96), new), package(Some(112), old)], Some("2026-09-09")),
            (vec![package(None, new)], None),
            (vec![package(Some(112), [None, None])], None),
            (vec![], None),
        ] {
            assert_eq!(newest(packages.clone().into_iter()), expected.map(on), "{packages:?}");
        }
    }

    #[test]
    fn a_pc_that_caught_up_can_be_told_again() {
        let today = on("2026-12-28");
        let lapsed = judge("Professional", 19045, 6575, None, today).unwrap();
        let ends = ["windows-18363", "windows-19045-2025-10-14", "windows-26100-2026-10-13"].map(str::to_owned);
        let mut seen: BTreeSet<String> = ends.clone().into();
        assert!(!forget_lapse(None, &mut seen));
        seen.insert(lapsed.key());
        assert!(!forget_lapse(Some(&lapsed), &mut seen) && seen.contains(&lapsed.key()));
        assert!(forget_lapse(judge("Professional", 19045, EXTENDED_RECENT.0, None, today).as_ref(), &mut seen));
        assert_eq!(seen, ends.into());
    }

    #[test]
    fn nothing_is_said_about_what_it_doesnt_know() {
        let today = on("2040-01-01");
        // Editions with longer support, builds being tested, and versions newer than the app.
        for edition in ["Enterprise", "EnterpriseS", "IoTEnterpriseS", "Education", "ServerStandard", "CoreX", ""] {
            assert_eq!(judge(edition, 19045, 1, None, today), None, "{edition}");
        }
        for build in [0, 9600, 19046, 22610, 26120, 26220, 30000] {
            assert_eq!(judge("Professional", build, 1, None, today), None, "{build}");
        }
    }
}
