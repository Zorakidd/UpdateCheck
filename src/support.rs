//! Whether Microsoft still brings out updates for the version of Windows on this PC. Nothing on the PC says so,
//! which is why the days are written down here, from Microsoft's lifecycle pages:
//! <https://learn.microsoft.com/en-us/lifecycle/products/windows-11-home-and-pro> and
//! <https://learn.microsoft.com/en-us/lifecycle/products/windows-10-home-and-pro>.
//!
//! They hold for Home and Pro. The app says nothing about the other editions, some of which get updates for much
//! longer, nor about versions it doesn't know, such as those newer than itself.

use chrono::NaiveDate;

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
/// What a sandbox files another version under, as "Professional 26100 1", to see what the app says then.
const PRETENDED: &str = "windows version";

/// A version of Windows that no longer gets updates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    build: u32,
    /// Such as "Windows 11, version 24H2".
    pub version: String,
    /// The last day it got them. None for the versions of Windows 10 before the last, which ended earlier.
    on: Option<NaiveDate>,
    /// The day the extended updates for Windows 10 end, while the PC can still have them.
    extended: Option<NaiveDate>,
}

impl Ended {
    /// What the app remembers once the user has seen the notice. Another version that ends gets one of its own.
    pub fn key(&self) -> String {
        match self.on {
            Some(on) => format!("windows-{}-{on}", self.build),
            None => format!("windows-{}", self.build),
        }
    }

    /// For the PC info tab.
    pub fn row(&self) -> String {
        let since = self.on.map(|on| format!("Ended {}. ", pcinfo::date_text(on))).unwrap_or_default();
        format!("{since}This version of Windows no longer gets security updates.")
    }

    pub fn title(&self) -> String {
        format!("{} no longer gets updates", self.version)
    }

    /// What that means and what to do, in a few sentences.
    pub fn text(&self) -> String {
        let since = match self.on {
            Some(on) => format!("Microsoft ended them on {}.", pcinfo::date_text(on)),
            None => "Microsoft has ended them.".to_owned(),
        };
        let extended = self.extended.map(pcinfo::date_text);
        let way = match (self.build, extended) {
            (22000.., _) => "Windows Update has a newer version for free. Your files and apps stay.".to_owned(),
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
        format!(
            "{since} Security holes found since then stay open on this PC.\n\n{way}\n\nUpdate Check tells you this \
             only once. PC info keeps showing it in red."
        )
    }
}

/// The version on this PC if it no longer gets updates by `today`.
pub fn ended(today: NaiveDate) -> Option<Ended> {
    if let Some(text) = sandbox::pretended(PRETENDED) {
        let mut parts = text.split(' ');
        let (edition, build, update) = (parts.next()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        return judge(edition, build, update, today);
    }
    let text = |name| system::reg_string(Hive::LocalMachine, WINDOWS, name);
    if text("InstallationType").is_some_and(|kind| kind != "Client") {
        return None;
    }
    let update = system::reg_dword(Hive::LocalMachine, WINDOWS, "UBR").unwrap_or(0);
    judge(&text("EditionID")?, text("CurrentBuild")?.parse().ok()?, update, today)
}

fn judge(edition: &str, build: u32, update: u32, today: NaiveDate) -> Option<Ended> {
    if !EDITIONS.iter().any(|name| edition.strip_prefix(name).is_some_and(|rest| ["", "N"].contains(&rest))) {
        return None;
    }
    let extended = day(EXTENDED_END).filter(|end| today <= *end);
    let ended = match build {
        WINDOWS_10_LAST if update > WINDOWS_10_LAST_UPDATE => {
            Ended { build, version: "Windows 10".to_owned(), on: Some(day(EXTENDED_END)?), extended: None }
        }
        WINDOWS_10_LAST => Ended { build, version: "Windows 10".to_owned(), on: Some(day(WINDOWS_10_END)?), extended },
        WINDOWS_10_FIRST..WINDOWS_10_LAST => {
            Ended { build, version: "This version of Windows 10".to_owned(), on: None, extended }
        }
        _ => {
            let (_, name, end) = WINDOWS_11.iter().find(|(known, ..)| *known == build)?;
            Ended { build, version: format!("Windows 11, version {name}"), on: Some(day(*end)?), extended: None }
        }
    };
    ended.on.is_none_or(|on| today > on).then_some(ended)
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
        assert_eq!(judge("Professional", 26100, 9000, on("2026-10-13")), None);
        let ended = judge("Professional", 26100, 9000, on("2026-10-14")).unwrap();
        assert_eq!(ended.title(), "Windows 11, version 24H2 no longer gets updates");
        assert_eq!(ended.row(), "Ended Oct 13, 2026. This version of Windows no longer gets security updates.");
        assert!(ended.text().contains("newer version for free") && !ended.text().contains("Windows 11 for free"));
        assert!(judge("CoreN", 22631, 1, on("2026-12-26")).is_some());
        assert_eq!(judge("Core", 26300, 1, on("2026-12-26")), None);
        // Every day is a real one.
        assert!(WINDOWS_11.iter().all(|(.., end)| day(*end).is_some()));
        assert!(day(WINDOWS_10_END).is_some() && day(EXTENDED_END).is_some());
    }

    #[test]
    fn windows_10_goes_on_only_with_the_extended_updates() {
        let today = on("2026-12-26");
        let ended = judge("Core", 19045, 6466, today).unwrap();
        assert_eq!(ended.title(), "Windows 10 no longer gets updates");
        assert!(ended.text().contains("Oct 14, 2025") && ended.text().contains("Enroll now"));
        assert_eq!(judge("Core", 19045, 6575, today), None);
        let later = judge("Core", 19045, 7000, on("2027-10-13")).unwrap();
        assert!(later.row().starts_with("Ended Oct 12, 2027.") && !later.text().contains("Enroll"));
        // It tells of the second end too, although it told of the first.
        assert_ne!(ended.key(), later.key());
        let old = judge("Professional", 18363, 1, today).unwrap();
        assert!(old.row().starts_with("This version") && old.text().contains("the last version of Windows 10"));
    }

    #[test]
    fn nothing_is_said_about_what_it_doesnt_know() {
        let today = on("2040-01-01");
        // Editions with longer support, builds being tested, and versions newer than the app.
        for edition in ["Enterprise", "EnterpriseS", "IoTEnterpriseS", "Education", "ServerStandard", "CoreX", ""] {
            assert_eq!(judge(edition, 19045, 1, today), None, "{edition}");
        }
        for build in [0, 9600, 19046, 22610, 26120, 26220, 30000] {
            assert_eq!(judge("Professional", build, 1, today), None, "{build}");
        }
    }
}
