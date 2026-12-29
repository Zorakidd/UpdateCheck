//! Apps that start with Windows for this account and slow down signing in, such as Discord or Steam, and
//! turning them off and on at startup the way Task Manager does. They stay installed and still open when
//! started. Only the apps on the list below are ever offered.
//!
//! A sign-in entry stays in `Run`, which the app may write again at any time; Task Manager and Settings keep
//! whether it may run beside it, in `StartupApproved`. Store apps have a startup task instead, whose state
//! Windows keeps per account. The entries turned off here are written down, so turning on brings back only
//! those, not the ones turned off in Task Manager. One found on again is forgotten, as it may be turned off
//! there next.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::applog;
use crate::changes::{self, Journal, Set};
use crate::system::{self, Hive, RegData};

/// An app on the list, by the programs its sign-in entry starts and its Store package's family.
struct Known {
    name: &'static str,
    files: &'static [&'static str],
    families: &'static [&'static str],
}

const ONEDRIVE: &str = "OneDrive";

const KNOWN: [Known; 7] = [
    Known { name: "Discord", files: &["discord.exe", "discordptb.exe", "discordcanary.exe"], families: &[] },
    Known { name: "Steam", files: &["steam.exe"], families: &[] },
    Known { name: "Spotify", files: &["spotify.exe"], families: &["SpotifyAB.SpotifyMusic_"] },
    Known { name: "Ubisoft Connect", files: &["ubisoftconnect.exe", "upc.exe"], families: &[] },
    Known { name: ONEDRIVE, files: &["onedrive.exe"], families: &[] },
    Known { name: "Microsoft Teams", files: &["teams.exe", "ms-teams.exe"], families: &["MSTeams_"] },
    Known { name: "Microsoft Edge", files: &["msedge.exe"], families: &[] },
];

/// Where Windows keeps the entries and OneDrive its accounts, under HKEY_CURRENT_USER, and the file with the
/// entries turned off here. The tests use places of their own.
struct Places {
    run: String,
    approved: String,
    tasks: String,
    accounts: String,
    record: PathBuf,
    journal: Journal,
}

fn windows() -> Places {
    Places {
        run: r"Software\Microsoft\Windows\CurrentVersion\Run".to_owned(),
        approved: r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run".to_owned(),
        tasks: r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData"
            .to_owned(),
        accounts: r"Software\Microsoft\OneDrive\Accounts".to_owned(),
        record: crate::state::data_file().with_file_name("startup-apps.txt"),
        journal: changes::journal(),
    }
}

/// Held while the file of entries turned off here is read and written, as a scan writes it too and may run
/// while the entries are turned off or on.
static RECORD: Mutex<()> = Mutex::new(());

fn hold_record() -> MutexGuard<'static, ()> {
    RECORD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A startup task's states, as Windows keeps them. The ones a policy set can't be changed.
pub const TASK_OFF_BY_USER: u32 = 1;
pub const TASK_ON: u32 = 2;

/// One app's way of starting with Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    name: &'static str,
    launch: Launch,
    on: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Launch {
    /// A sign-in entry in `Run`, by its value's name.
    Run(String),
    /// A Store app's startup task, by its package family's key and its own.
    Task(String, String),
}

impl Entry {
    /// What the file of entries turned off here keeps for it.
    fn key(&self) -> String {
        match &self.launch {
            Launch::Run(value) => format!(r"Run\{value}"),
            Launch::Task(family, task) => format!(r"Task\{family}\{task}"),
        }
    }
}

/// Whether the command starts `file`, a program's file name in lower case.
pub fn launches(command: &str, file: &str) -> bool {
    command.to_lowercase().split(['"', '\'', '\\', '/', ' ']).any(|part| part == file)
}

/// Whether Task Manager lets a sign-in entry run, by its value in `StartupApproved`: the lowest bit of the
/// first byte is set for one turned off. Without a value, it runs.
pub fn approved(value: Option<&[u8]>) -> bool {
    value.and_then(<[u8]>::first).is_none_or(|first| first & 1 == 0)
}

/// What Task Manager writes for a sign-in entry: 3 and when it was turned off, or 2 and zeros.
pub fn approval(on: bool, now: SystemTime) -> [u8; 12] {
    let mut bytes = [0u8; 12];
    if on {
        bytes[0] = 2;
    } else {
        bytes[0] = 3;
        // A FILETIME: hundreds of nanoseconds since 1601.
        let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
        let filetime = 116_444_736_000_000_000 + (since.as_nanos() / 100) as u64;
        bytes[4..].copy_from_slice(&filetime.to_le_bytes());
    }
    bytes
}

/// Whether someone of this account is signed in to OneDrive.
pub fn onedrive_signed_in() -> bool {
    onedrive_in_use(&windows())
}

/// What OneDrive notes about an account only once someone signed in to it. Its setup already names the folder.
const SIGNED_IN: [&str; 4] = ["UserEmail", "cid", "UserCid", "ClientEverSignedIn"];

/// Whether OneDrive is signed in or its folder holds files, some of which only it may be able to open. Then it
/// stays as it is.
fn onedrive_in_use(places: &Places) -> bool {
    let signed_in = |value: &String| SIGNED_IN.iter().any(|known| value.eq_ignore_ascii_case(known));
    system::reg_subkeys(Hive::CurrentUser, &places.accounts).iter().any(|account| {
        let account = format!(r"{}\{account}", places.accounts);
        // It takes this away when signing out.
        system::reg_string(Hive::CurrentUser, &account, "UserFolder").is_some_and(|folder| {
            system::reg_value_names(Hive::CurrentUser, &account).iter().any(signed_in)
                || crate::onedrive::holds_files(Path::new(&folder))
        })
    })
}

/// The listed apps' entries, in the list's order.
fn entries(places: &Places) -> Vec<Entry> {
    let mut found = Vec::new();
    for value in system::reg_value_names(Hive::CurrentUser, &places.run) {
        let Some(command) = system::reg_string(Hive::CurrentUser, &places.run, &value) else { continue };
        let Some(known) = KNOWN.iter().find(|known| known.files.iter().any(|file| launches(&command, file))) else {
            continue;
        };
        let on = approved(system::reg_binary(Hive::CurrentUser, &places.approved, &value).as_deref());
        found.push(Entry { name: known.name, launch: Launch::Run(value), on });
    }
    for family in system::reg_subkeys(Hive::CurrentUser, &places.tasks) {
        let lower = family.to_lowercase();
        let Some(known) =
            KNOWN.iter().find(|known| known.families.iter().any(|prefix| lower.starts_with(&prefix.to_lowercase())))
        else {
            continue;
        };
        let family_key = format!(r"{}\{family}", places.tasks);
        for task in system::reg_subkeys(Hive::CurrentUser, &family_key) {
            let on = match system::reg_dword(Hive::CurrentUser, &format!(r"{family_key}\{task}"), "State") {
                Some(TASK_ON) => true,
                Some(TASK_OFF_BY_USER) => false,
                // Never turned on, or set by a policy.
                _ => continue,
            };
            found.push(Entry { name: known.name, launch: Launch::Task(family.clone(), task), on });
        }
    }
    found.sort_by_key(|entry| KNOWN.iter().position(|known| known.name == entry.name));
    found
}

/// The entries turned off here, by their keys. If another program has the file locked, or its drive isn't there, that
/// is an error: taken for an empty one, it would be written again without what is on it.
fn record(places: &Places) -> io::Result<BTreeSet<String>> {
    let text = match std::fs::read(&places.record) {
        Ok(text) => String::from_utf8_lossy(&text).into_owned(),
        Err(error) if crate::state::says_it_is_gone(&error, &places.record) => String::new(),
        Err(error) => {
            let message = format!("can't read which apps were turned off here: {error}");
            return Err(io::Error::new(error.kind(), message));
        }
    };
    Ok(text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect())
}

fn write_record(places: &Places, keys: &BTreeSet<String>) -> io::Result<()> {
    if keys.is_empty() {
        return match std::fs::remove_file(&places.record) {
            Err(error) if !crate::state::says_it_is_gone(&error, &places.record) => Err(error),
            _ => Ok(()),
        };
    }
    if let Some(folder) = places.record.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let text: String = keys.iter().map(|key| format!("{key}\n")).collect();
    // Lost, the apps turned off here couldn't be turned on again.
    crate::state::replace_file(&places.record, text.as_bytes())
}

fn set(places: &Places, entry: &Entry, on: bool) -> Set {
    match &entry.launch {
        Launch::Run(value) => Set {
            key: places.approved.clone(),
            value: value.clone(),
            to: Some(RegData::binary(&approval(on, SystemTime::now()))),
        },
        Launch::Task(family, task) => {
            let key = format!(r"{}\{family}\{task}", places.tasks);
            Set::dword(&key, "State", if on { TASK_ON } else { TASK_OFF_BY_USER })
        }
    }
}

/// Turns the entries on or off as one change on the list of changes, and says for each how it went.
fn set_all(places: &Places, entries: &[&Entry], on: bool) -> Vec<io::Result<()>> {
    let sets: Vec<Set> = entries.iter().map(|entry| set(places, entry, on)).collect();
    let names = crate::apps::and_list(&names(entries.iter().copied()));
    let (title, detail) = match on {
        true => (format!("Turned on {names} at startup"), "Opens again when you sign in."),
        false => (format!("Turned off {names} at startup"), "No longer opens by itself when you sign in."),
    };
    places.journal.set(&title, detail, &sets)
}

/// The names of the apps, each once, in the list's order.
fn names<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Vec<&'static str> {
    let mut names: Vec<&'static str> = entries.into_iter().map(|entry| entry.name).collect();
    names.dedup();
    names
}

/// The keys of the entries turned off here. One that is on again, as turned on in Task Manager, is forgotten, so that
/// turned off there later it counts as turned off there; the file is written again then.
fn read(places: &Places, entries: &[Entry]) -> io::Result<BTreeSet<String>> {
    let mut record = record(places)?;
    let before = record.len();
    for entry in entries.iter().filter(|entry| entry.on) {
        record.remove(&entry.key());
    }
    if record.len() != before
        && let Err(error) = write_record(places, &record)
    {
        applog::warning("apps", format!("Couldn't write down the apps turned off at startup: {error}"));
    }
    Ok(record)
}

/// The entries that are on and may be turned off. OneDrive's stays on while it is signed in, as files may be in
/// it that only it can open. Turned off here before, it can still be turned on.
fn to_turn_off<'a>(places: &Places, entries: &'a [Entry]) -> Vec<&'a Entry> {
    let onedrive_kept = entries.iter().any(|entry| entry.on && entry.name == ONEDRIVE) && onedrive_in_use(places);
    entries.iter().filter(|entry| entry.on && !(onedrive_kept && entry.name == ONEDRIVE)).collect()
}

/// The apps on the list that start with Windows and may be turned off, such as ["Discord", "Steam"], and those
/// turned off here that are still off.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub on: Vec<&'static str>,
    pub turned_off: Vec<&'static str>,
}

fn status_in(places: &Places) -> Status {
    let _record = hold_record();
    let entries = entries(places);
    let record = read(places, &entries).unwrap_or_else(|error| {
        applog::warning("apps", format!("The apps turned off at startup are missing on the list: {error}"));
        BTreeSet::new()
    });
    let turned_off = entries.iter().filter(|entry| !entry.on && record.contains(&entry.key()));
    Status { on: names(to_turn_off(places, &entries)), turned_off: names(turned_off) }
}

/// Turns off the entries of the apps `named` that are on, writes them down, and goes on past one that fails.
/// The error is the first one. An app not named, such as one that began to start with Windows after the Apps
/// tab showed the others, stays on.
fn turn_off_in(places: &Places, named: &[&str]) -> io::Result<()> {
    let _record = hold_record();
    let entries = entries(places);
    let mut record = read(places, &entries)?;
    let mut result = Ok(());
    let chosen: Vec<&Entry> =
        to_turn_off(places, &entries).into_iter().filter(|entry| named.contains(&entry.name)).collect();
    for (entry, done) in chosen.iter().zip(set_all(places, &chosen, false)) {
        match done {
            Ok(()) => {
                applog::info("apps", format!("Turned off {} at startup ({})", entry.name, entry.key()));
                record.insert(entry.key());
            }
            Err(error) => {
                applog::warning("apps", format!("Couldn't turn off {} at startup: {error}", entry.name));
                result = result.and(Err(error));
            }
        }
    }
    result.and(write_record(places, &record))
}

/// Turns on the entries turned off here that are still off, and forgets the ones that are gone.
fn turn_on_in(places: &Places) -> io::Result<()> {
    let _record = hold_record();
    let entries = entries(places);
    let mut record = read(places, &entries)?;
    let mut result = Ok(());
    let recorded: Vec<&Entry> = entries.iter().filter(|entry| !entry.on && record.contains(&entry.key())).collect();
    for (entry, done) in recorded.iter().zip(set_all(places, &recorded, true)) {
        match done {
            Ok(()) => {
                applog::info("apps", format!("Turned on {} at startup ({})", entry.name, entry.key()));
                record.remove(&entry.key());
            }
            Err(error) => {
                applog::warning("apps", format!("Couldn't turn on {} at startup: {error}", entry.name));
                result = result.and(Err(error));
            }
        }
    }
    // What is gone, as when the app was uninstalled, is forgotten too. Turning on adds and removes no entry.
    let left: BTreeSet<String> = entries.iter().map(Entry::key).collect();
    record.retain(|key| left.contains(key));
    result.and(write_record(places, &record))
}

pub fn status() -> Status {
    status_in(&windows())
}

pub fn turn_off(named: &[&str]) -> io::Result<()> {
    turn_off_in(&windows(), named)
}

pub fn turn_on() -> io::Result<()> {
    turn_on_in(&windows())
}

/// What the Apps tab says about the apps that start with Windows.
pub fn note(names: &[&str]) -> String {
    let list = crate::apps::and_list(names);
    match names.len() {
        1 => format!(
            "{list} starts with Windows and makes signing in slower. Turned off at startup, as in Task Manager, it \
             still opens when you start it."
        ),
        _ => format!(
            "{list} start with Windows and make signing in slower. Turned off at startup, as in Task Manager, they \
             still open when you start them."
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;

    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE;

    use super::*;
    use crate::system::TestKey;

    #[test]
    fn programs_are_found_in_their_commands() {
        let discord = r"C:\Users\Someone\AppData\Local\Discord\Update.exe --processStart Discord.exe";
        assert!(launches(discord, "discord.exe"));
        let steam = r#""C:\Program Files (x86)\Steam\steam.exe" -silent"#;
        assert!(launches(steam, "steam.exe"));
        let teams = r#"C:\Users\Someone\AppData\Local\Microsoft\Teams\Update.exe --processStart "Teams.exe" --process-start-args "--system-initiated""#;
        assert!(launches(teams, "teams.exe"));
        // Another program in the same folder, or one whose name only ends the same, is something else.
        assert!(!launches(r#""C:\Program Files (x86)\Steam\steamwebhelper.exe""#, "steam.exe"));
        assert!(!launches(r"C:\Tools\notsteam.exe", "steam.exe"));
        assert!(KNOWN.iter().all(|known| known.files.iter().all(|file| *file == file.to_lowercase())));
    }

    #[test]
    fn task_managers_values_are_read_and_written() {
        assert!(approved(None));
        assert!(approved(Some(&[])));
        assert!(approved(Some(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])));
        assert!(approved(Some(&[6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])));
        assert!(!approved(Some(&[3, 0, 0, 0, 0x9C, 0x12, 0x50, 0xF6, 0xDC, 0xEB, 0xDC, 0x01])));
        assert_eq!(approval(true, SystemTime::now()), [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        // 2026-01-01 00:00 UTC.
        let new_year = UNIX_EPOCH + std::time::Duration::from_secs(1_767_225_600);
        let off = approval(false, new_year);
        assert_eq!(off[..4], [3, 0, 0, 0]);
        assert_eq!(u64::from_le_bytes(off[4..].try_into().unwrap()), 134_116_992_000_000_000);
        assert!(!approved(Some(&off)));
    }

    #[test]
    fn the_note_agrees_with_the_count() {
        assert!(note(&["Steam"]).starts_with("Steam starts with Windows and makes"));
        assert!(note(&["Discord", "Steam"]).starts_with("Discord and Steam start with Windows and make"));
    }

    const USER: Hive = Hive::CurrentUser;
    const DISCORD: &str = r"C:\Discord\Update.exe --processStart Discord.exe";

    /// Keys and a file of the test's own, never the real ones, and empty.
    fn places(name: &str) -> (TestKey, Places) {
        let key = TestKey::new(name);
        let root = &*key;
        let places = Places {
            run: format!(r"{root}\Run"),
            approved: format!(r"{root}\Approved"),
            tasks: format!(r"{root}\Tasks"),
            accounts: format!(r"{root}\Accounts"),
            record: std::env::temp_dir().join(format!("update-check-{name}-{}.txt", std::process::id())),
            journal: Journal(std::env::temp_dir().join(format!("update-check-{name}-{}.json", std::process::id()))),
        };
        let _ = std::fs::remove_file(&places.record);
        let _ = std::fs::remove_file(&places.journal.0);
        (key, places)
    }

    fn clean_up(places: &Places) {
        let _ = std::fs::remove_file(&places.record);
        let _ = std::fs::remove_file(&places.journal.0);
    }

    fn status(on: &[&'static str], turned_off: &[&'static str]) -> Status {
        Status { on: on.to_vec(), turned_off: turned_off.to_vec() }
    }

    fn set_approved(places: &Places, value: &str, on: bool) {
        system::create_reg_binary(USER, &places.approved, value, &approval(on, SystemTime::now())).unwrap();
    }

    #[test]
    fn entries_turn_off_and_on_again() {
        let (_key, places) = places("startup-apps");
        let user = USER;
        system::create_reg_string(user, &places.run, "Discord", DISCORD).unwrap();
        system::create_reg_string(user, &places.run, "Steam", r#""C:\Steam\steam.exe" -silent"#).unwrap();
        system::create_reg_string(user, &places.run, "Other", r"C:\Other\other.exe").unwrap();
        // Steam was turned off in Task Manager already, so turning on leaves it off.
        set_approved(&places, "Steam", false);
        let spotify = format!(r"{}\SpotifyAB.SpotifyMusic_zpdnekdrzrea0\Spotify", places.tasks);
        system::create_reg_dword(user, &spotify, "State", TASK_ON).unwrap();
        let never = format!(r"{}\MSTeams_8wekyb3d8bbwe\TeamsTfwStartupTask", places.tasks);
        system::create_reg_dword(user, &never, "State", 0).unwrap();

        assert_eq!(status_in(&places), status(&["Discord", "Spotify"], &[]));

        turn_off_in(&places, &["Discord", "Spotify"]).unwrap();
        assert_eq!(status_in(&places), status(&[], &["Discord", "Spotify"]));
        assert!(!approved(system::reg_binary(user, &places.approved, "Discord").as_deref()));
        assert_eq!(system::reg_dword(user, &spotify, "State"), Some(TASK_OFF_BY_USER));
        assert_eq!(system::reg_binary(user, &places.approved, "Other"), None);

        turn_on_in(&places).unwrap();
        assert_eq!(status_in(&places), status(&["Discord", "Spotify"], &[]));
        assert_eq!(
            system::reg_binary(user, &places.approved, "Discord"),
            Some(approval(true, SystemTime::now()).to_vec())
        );
        assert_eq!(system::reg_dword(user, &spotify, "State"), Some(TASK_ON));
        assert_eq!(system::reg_dword(user, &never, "State"), Some(0));
        assert!(!places.record.exists());

        clean_up(&places);
    }

    #[test]
    fn a_locked_list_is_not_replaced() {
        let (_key, places) = places("startup-apps-locked");
        system::create_reg_string(USER, &places.run, "Discord", DISCORD).unwrap();
        system::create_reg_string(USER, &places.run, "Steam", r#""C:\Steam\steam.exe" -silent"#).unwrap();
        turn_off_in(&places, &["Discord"]).unwrap();

        // Nobody else can read it, but replace it. A virus scanner may still be looking at it.
        let lock = || fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_DELETE).open(&places.record);
        let locked = crate::state::once_free(8, lock).unwrap();
        assert!(turn_off_in(&places, &["Steam"]).is_err());
        assert!(turn_on_in(&places).is_err());
        assert_eq!(status_in(&places), status(&["Steam"], &[]));
        drop(locked);
        assert_eq!(status_in(&places), status(&["Steam"], &["Discord"]));

        clean_up(&places);
    }

    #[test]
    fn a_list_on_a_missing_drive_isnt_an_empty_one() {
        let (_key, mut places) = places("startup-apps-away");
        assert!(record(&places).unwrap().is_empty());
        write_record(&places, &BTreeSet::new()).unwrap();
        places.record = crate::state::tests::missing_drive().join("UpdateCheck").join("startup-apps.txt");
        assert!(record(&places).is_err());
        assert!(write_record(&places, &BTreeSet::new()).is_err());
    }

    /// One turned on in Task Manager and off there again was turned off there, and one gone is forgotten.
    #[test]
    fn entries_changed_elsewhere_are_forgotten() {
        let (_key, places) = places("startup-apps-elsewhere");
        system::create_reg_string(USER, &places.run, "Discord", DISCORD).unwrap();
        let family = format!(r"{}\SpotifyAB.SpotifyMusic_zpdnekdrzrea0", places.tasks);
        system::create_reg_dword(USER, &format!(r"{family}\Spotify"), "State", TASK_ON).unwrap();
        turn_off_in(&places, &["Discord", "Spotify"]).unwrap();

        set_approved(&places, "Discord", true);
        assert_eq!(status_in(&places), status(&["Discord"], &["Spotify"]));
        set_approved(&places, "Discord", false);
        assert_eq!(status_in(&places), status(&[], &["Spotify"]));

        // Spotify uninstalled.
        system::delete_reg_tree(USER, &family).unwrap();
        turn_on_in(&places).unwrap();
        assert!(!approved(system::reg_binary(USER, &places.approved, "Discord").as_deref()));
        assert_eq!(status_in(&places), status(&[], &[]));
        assert!(!places.record.exists());

        clean_up(&places);
    }

    /// OneDrive stays on while signed in, but once turned off here it can be turned on again after signing in.
    #[test]
    fn onedrive_signed_in_stays_on() {
        let (_key, places) = places("startup-apps-onedrive");
        let onedrive = r#""C:\Users\Someone\AppData\Local\Microsoft\OneDrive\OneDrive.exe" /background"#;
        system::create_reg_string(USER, &places.run, "OneDrive", onedrive).unwrap();
        system::create_reg_string(USER, &places.run, "Discord", DISCORD).unwrap();
        assert_eq!(status_in(&places), status(&["Discord", "OneDrive"], &[]));
        turn_off_in(&places, &["Discord", "OneDrive"]).unwrap();
        assert_eq!(status_in(&places), status(&[], &["Discord", "OneDrive"]));

        let account = format!(r"{}\Personal", places.accounts);
        let folder = std::env::temp_dir().join(format!("update-check-test-onedrive-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        system::create_reg_string(USER, &account, "UserFolder", folder.to_str().unwrap()).unwrap();
        system::create_reg_string(USER, &account, "OneDriveDeviceId", "1").unwrap();
        system::create_reg_string(USER, &account, "ClientNotSignedInBalloonState", "1").unwrap();
        assert!(!onedrive_in_use(&places), "that much is there before anyone signs in");
        fs::write(folder.join("Letter.docx"), "").unwrap();
        assert!(onedrive_in_use(&places), "whatever it notes, there are files in it");
        fs::remove_dir_all(&folder).unwrap();
        assert!(!onedrive_in_use(&places));
        system::create_reg_string(USER, &account, "UserEmail", "someone@example.com").unwrap();
        assert!(onedrive_in_use(&places));
        assert_eq!(status_in(&places), status(&[], &["Discord", "OneDrive"]));
        turn_on_in(&places).unwrap();
        assert_eq!(status_in(&places), status(&["Discord"], &[]));
        assert!(approved(system::reg_binary(USER, &places.approved, "OneDrive").as_deref()));

        // Even named, as from a list shown before signing in.
        turn_off_in(&places, &["Discord", "OneDrive"]).unwrap();
        assert_eq!(status_in(&places), status(&[], &["Discord"]));
        assert!(approved(system::reg_binary(USER, &places.approved, "OneDrive").as_deref()));

        clean_up(&places);
    }

    /// Steam began to start with Windows after the tab showed only Discord, so it stays on.
    #[test]
    fn only_the_apps_shown_are_turned_off() {
        let (_key, places) = places("startup-apps-shown");
        system::create_reg_string(USER, &places.run, "Discord", DISCORD).unwrap();
        system::create_reg_string(USER, &places.run, "Steam", r#""C:\Steam\steam.exe" -silent"#).unwrap();
        turn_off_in(&places, &["Discord"]).unwrap();
        assert_eq!(status_in(&places), status(&["Steam"], &["Discord"]));
        assert_eq!(system::reg_binary(USER, &places.approved, "Steam"), None);

        clean_up(&places);
    }

    /// What starts with Windows here, read only.
    #[test]
    #[ignore = "prints what starts with Windows on this PC"]
    fn print_this_pc() {
        for entry in entries(&windows()) {
            println!("{} {:?} on={}", entry.name, entry.launch, entry.on);
        }
    }
}
