//! Apps that start with Windows for this account and slow down signing in, such as Discord or Steam, and
//! turning them off and on at startup the way Task Manager does. They stay installed and still open when
//! started. Only the apps on the list below are ever offered.
//!
//! A sign-in entry stays in `Run`, which the app may write again at any time; Task Manager and Settings keep
//! whether it may run beside it, in `StartupApproved`. Store apps have a startup task instead, whose state
//! Windows keeps per account. The entries turned off here are written down, so turning on brings back only
//! those, not the ones turned off in Task Manager.

use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::applog;
use crate::system::{self, Hive};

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

/// Where Windows keeps the entries, under HKEY_CURRENT_USER, and the file with the ones turned off here. The
/// tests use places of their own.
struct Places {
    run: String,
    approved: String,
    tasks: String,
    record: PathBuf,
}

fn windows() -> Places {
    Places {
        run: r"Software\Microsoft\Windows\CurrentVersion\Run".to_owned(),
        approved: r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run".to_owned(),
        tasks: r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData"
            .to_owned(),
        record: crate::state::data_file().with_file_name("startup-apps.txt"),
    }
}

/// A startup task's states, as Windows keeps them. The ones a policy set can't be changed.
const TASK_OFF_BY_USER: u32 = 1;
const TASK_ON: u32 = 2;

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
fn launches(command: &str, file: &str) -> bool {
    command.to_lowercase().split(['"', '\'', '\\', '/', ' ']).any(|part| part == file)
}

/// Whether Task Manager lets a sign-in entry run, by its value in `StartupApproved`: the lowest bit of the
/// first byte is set for one turned off. Without a value, it runs.
fn approved(value: Option<&[u8]>) -> bool {
    value.and_then(<[u8]>::first).is_none_or(|first| first & 1 == 0)
}

/// What Task Manager writes for a sign-in entry: 3 and when it was turned off, or 2 and zeros.
fn approval(on: bool, now: SystemTime) -> [u8; 12] {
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

/// Whether OneDrive is signed in, so files may be in it that only it can open. Then it stays as it is.
fn onedrive_in_use() -> bool {
    let accounts = r"Software\Microsoft\OneDrive\Accounts";
    system::reg_subkeys(Hive::CurrentUser, accounts)
        .iter()
        .any(|account| system::reg_string(Hive::CurrentUser, &format!(r"{accounts}\{account}"), "UserFolder").is_some())
}

/// The listed apps' entries, in the list's order.
fn entries(places: &Places) -> Vec<Entry> {
    let mut found = Vec::new();
    for value in system::reg_value_names(Hive::CurrentUser, &places.run) {
        let Some(command) = system::reg_string(Hive::CurrentUser, &places.run, &value) else { continue };
        let Some(known) = KNOWN.iter().find(|known| known.files.iter().any(|file| launches(&command, file))) else {
            continue;
        };
        if known.name == ONEDRIVE && onedrive_in_use() {
            continue;
        }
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

/// The entries turned off here, by their keys.
fn record(places: &Places) -> BTreeSet<String> {
    let text = std::fs::read_to_string(&places.record).unwrap_or_default();
    text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect()
}

fn write_record(places: &Places, keys: &BTreeSet<String>) -> io::Result<()> {
    if keys.is_empty() {
        return match std::fs::remove_file(&places.record) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    if let Some(folder) = places.record.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let text: String = keys.iter().map(|key| format!("{key}\n")).collect();
    std::fs::write(&places.record, text)
}

fn set(places: &Places, entry: &Entry, on: bool) -> io::Result<()> {
    match &entry.launch {
        Launch::Run(value) => {
            system::create_reg_binary(Hive::CurrentUser, &places.approved, value, &approval(on, SystemTime::now()))
        }
        Launch::Task(family, task) => {
            let key = format!(r"{}\{family}\{task}", places.tasks);
            system::set_reg_dword(Hive::CurrentUser, &key, "State", if on { TASK_ON } else { TASK_OFF_BY_USER })
        }
    }
}

/// The names of the apps, each once, in the list's order.
fn names(entries: &[Entry]) -> Vec<&'static str> {
    let mut names: Vec<&'static str> = entries.iter().map(|entry| entry.name).collect();
    names.dedup();
    names
}

fn on_in(places: &Places) -> Vec<&'static str> {
    let on: Vec<Entry> = entries(places).into_iter().filter(|entry| entry.on).collect();
    names(&on)
}

fn turned_off_in(places: &Places) -> Vec<&'static str> {
    let record = record(places);
    let off: Vec<Entry> = entries(places).into_iter().filter(|entry| !entry.on && record.contains(&entry.key())).collect();
    names(&off)
}

/// Turns off the entries that are on, writes them down, and goes on past one that fails. The error is the
/// first one.
fn turn_off_in(places: &Places) -> io::Result<()> {
    let mut record = record(places);
    let mut result = Ok(());
    for entry in entries(places).into_iter().filter(|entry| entry.on) {
        match set(places, &entry, false) {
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

/// Turns on the entries turned off here that are still off, and forgets the ones that are on again.
fn turn_on_in(places: &Places) -> io::Result<()> {
    let mut record = record(places);
    let mut result = Ok(());
    let recorded: Vec<Entry> = entries(places).into_iter().filter(|entry| record.contains(&entry.key())).collect();
    for entry in recorded {
        if entry.on {
            record.remove(&entry.key());
            continue;
        }
        match set(places, &entry, true) {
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
    // What is gone, as when the app was uninstalled, is forgotten too.
    let left: BTreeSet<String> = entries(places).iter().map(Entry::key).collect();
    record.retain(|key| left.contains(key));
    result.and(write_record(places, &record))
}

/// The apps on the list that start with Windows, such as ["Discord", "Steam"].
pub fn on() -> Vec<&'static str> {
    on_in(&windows())
}

/// The apps turned off here that are still off.
pub fn turned_off() -> Vec<&'static str> {
    turned_off_in(&windows())
}

pub fn turn_off() -> io::Result<()> {
    turn_off_in(&windows())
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
    use super::*;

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

    /// Turns entries off and on in keys of its own, never in the real ones.
    #[test]
    fn entries_turn_off_and_on_again() {
        let root = r"Software\UpdateCheck-test\startup-apps";
        let places = Places {
            run: format!(r"{root}\Run"),
            approved: format!(r"{root}\Approved"),
            tasks: format!(r"{root}\Tasks"),
            record: std::env::temp_dir().join(format!("update-check-startup-apps-{}.txt", std::process::id())),
        };
        let user = Hive::CurrentUser;
        system::delete_reg_tree(user, root).unwrap();
        let _ = std::fs::remove_file(&places.record);
        system::create_reg_string(user, &places.run, "Discord", r"C:\Discord\Update.exe --processStart Discord.exe").unwrap();
        system::create_reg_string(user, &places.run, "Steam", r#""C:\Steam\steam.exe" -silent"#).unwrap();
        system::create_reg_string(user, &places.run, "Other", r"C:\Other\other.exe").unwrap();
        // Steam was turned off in Task Manager already, so turning on leaves it off.
        system::create_reg_binary(user, &places.approved, "Steam", &approval(false, SystemTime::now())).unwrap();
        let spotify = format!(r"{}\SpotifyAB.SpotifyMusic_zpdnekdrzrea0\Spotify", places.tasks);
        system::create_reg_dword(user, &spotify, "State", TASK_ON).unwrap();
        let never = format!(r"{}\MSTeams_8wekyb3d8bbwe\TeamsTfwStartupTask", places.tasks);
        system::create_reg_dword(user, &never, "State", 0).unwrap();

        assert_eq!(on_in(&places), ["Discord", "Spotify"]);
        assert!(turned_off_in(&places).is_empty());

        turn_off_in(&places).unwrap();
        assert!(on_in(&places).is_empty());
        assert_eq!(turned_off_in(&places), ["Discord", "Spotify"]);
        assert!(!approved(system::reg_binary(user, &places.approved, "Discord").as_deref()));
        assert_eq!(system::reg_dword(user, &spotify, "State"), Some(TASK_OFF_BY_USER));
        assert_eq!(system::reg_binary(user, &places.approved, "Other"), None);

        turn_on_in(&places).unwrap();
        assert_eq!(on_in(&places), ["Discord", "Spotify"]);
        assert!(turned_off_in(&places).is_empty());
        assert_eq!(system::reg_binary(user, &places.approved, "Discord"), Some(approval(true, SystemTime::now()).to_vec()));
        assert_eq!(system::reg_dword(user, &spotify, "State"), Some(TASK_ON));
        assert_eq!(system::reg_dword(user, &never, "State"), Some(0));
        assert!(!places.record.exists());

        // Only its own keys, as other tests may be using theirs beside it.
        system::delete_reg_tree(user, root).unwrap();
        system::delete_empty_reg_key(r"Software\UpdateCheck-test");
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
