//! Every program that starts by itself when this account signs in, as Task Manager's Startup apps page lists
//! them: what it is, what it uses right now, and turning it off and on the way Task Manager does. The program
//! stays installed and opens when started.
//!
//! The entry itself stays where the program put it. Whether it may run is kept beside it, in `StartupApproved`,
//! for this account or, with entries for all accounts, for the whole PC, which takes an administrator. Store
//! apps have a startup task instead, whose state Windows keeps per account.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::changes::{self, Journal, Step};
use crate::programs::{self, Memory};
use crate::startup_apps::{TASK_OFF_BY_USER, TASK_ON, approval, approved, launches};
use crate::system::{self, Hive, RegData};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{apps, machine};

/// What is known of a program, and what to say of it.
struct Known {
    /// Its file's name in lower case.
    files: &'static [&'static str],
    /// Empty where several programs share what is said, so each goes by its entry's name.
    name: &'static str,
    about: &'static str,
    verdict: Verdict,
    /// What is missing while it doesn't start by itself.
    cost: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// Almost nobody misses it.
    Off,
    /// It depends on what it is used for.
    Choice,
    /// Something stops working.
    Keep,
    /// It protects the PC, so it is never offered to be turned off.
    Protection,
    /// Nor is what belongs to a driver or brings security updates.
    Fixed,
}

const fn known(
    files: &'static [&'static str],
    name: &'static str,
    about: &'static str,
    verdict: Verdict,
    cost: &'static str,
) -> Known {
    Known { files, name, about, verdict, cost }
}

const STORE: &str = "A game store. It keeps games up to date in the background.";
const STORE_COST: &str = "Games are updated only once you open it, so a game may make you wait.";
const VIRUS: &str = "Virus protection.";

const KNOWN: [Known; 38] = [
    known(&["steam.exe"], "Steam", STORE, Verdict::Off, STORE_COST),
    known(&["epicgameslauncher.exe"], "Epic Games Launcher", STORE, Verdict::Off, STORE_COST),
    known(&["ubisoftconnect.exe", "upc.exe"], "Ubisoft Connect", STORE, Verdict::Off, STORE_COST),
    known(&["eadesktop.exe", "ealauncher.exe", "origin.exe"], "EA app", STORE, Verdict::Off, STORE_COST),
    known(&["battle.net.exe"], "Battle.net", STORE, Verdict::Off, STORE_COST),
    known(&["galaxyclient.exe"], "GOG Galaxy", STORE, Verdict::Off, STORE_COST),
    known(&["riotclientservices.exe"], "Riot Client", STORE, Verdict::Off, STORE_COST),
    known(
        &["discord.exe", "discordptb.exe", "discordcanary.exe"],
        "Discord",
        "Chat and calls.",
        Verdict::Off,
        "Messages and calls reach this PC only once you open it.",
    ),
    known(&["spotify.exe"], "Spotify", "Music.", Verdict::Off, "Nothing. It opens a little slower the first time."),
    known(
        &["msedge.exe"],
        "Microsoft Edge",
        "The browser keeps itself ready in the background.",
        Verdict::Off,
        "Edge opens a little slower the first time.",
    ),
    known(
        &["opera.exe", "launcher.exe", "browser_assistant.exe"],
        "Opera",
        "The browser keeps itself ready in the background.",
        Verdict::Off,
        "Opera opens a little slower the first time.",
    ),
    known(
        &["teams.exe", "ms-teams.exe"],
        "Microsoft Teams",
        "Chat and meetings.",
        Verdict::Off,
        "Messages and calls reach this PC only once you open it. Leave it on if you work with it every day.",
    ),
    known(&["skype.exe"], "Skype", "Chat and calls.", Verdict::Off, "Calls reach this PC only once you open it."),
    known(
        &["ituneshelper.exe"],
        "iTunes Helper",
        "Opens iTunes when an iPhone is plugged in.",
        Verdict::Off,
        "iTunes no longer opens by itself.",
    ),
    known(
        &["ccleaner.exe", "ccleaner64.exe"],
        "CCleaner",
        "Watches for things to clean and shows offers.",
        Verdict::Off,
        "Its reminders and automatic cleaning.",
    ),
    known(
        &["nearby_share_launcher.exe", "nearby_share.exe"],
        "Google Quick Share",
        "Receives files from Android phones nearby.",
        Verdict::Choice,
        "Phones find this PC only while Quick Share is open.",
    ),
    known(
        &["creative cloud.exe", "adobegcinvoker-1.0.exe", "ccxprocess.exe", "adobecollabsync.exe"],
        "",
        "Keeps Adobe's apps, fonts and files up to date.",
        Verdict::Choice,
        "Adobe's fonts and files are up to date only once you open an Adobe app.",
    ),
    known(
        &["jusched.exe"],
        "Java updater",
        "Tells you about new versions of Java, which often close security holes.",
        Verdict::Fixed,
        "",
    ),
    known(&["slack.exe"], "Slack", "Chat for work.", Verdict::Choice, "Messages reach this PC only once you open it."),
    known(&["zoom.exe"], "Zoom", "Video meetings.", Verdict::Choice, "Calls reach this PC only once you open it."),
    known(
        &["whatsapp.exe", "telegram.exe", "signal.exe"],
        "",
        "Chat and calls.",
        Verdict::Choice,
        "Messages reach this PC only once you open it.",
    ),
    known(
        &["onedrive.exe"],
        "OneDrive",
        "Keeps your files the same here and in Microsoft's cloud.",
        Verdict::Keep,
        "New files aren't backed up, and files kept only online can't be opened, until you start OneDrive.",
    ),
    known(
        &["dropbox.exe", "googledrivefs.exe", "icloudservices.exe", "nextcloud.exe", "synologydrive.exe", "pcloud.exe"],
        "",
        "Keeps your files the same here and in the cloud.",
        Verdict::Keep,
        "New files aren't backed up until you start it.",
    ),
    known(
        &["keepassxc.exe", "1password.exe", "bitwarden.exe"],
        "",
        "Fills in your passwords.",
        Verdict::Choice,
        "You open it yourself the first time you need a password.",
    ),
    known(
        &["protonvpn.launcher.exe", "protonvpn.exe", "nordvpn.exe", "expressvpn.exe", "mullvad vpn.exe"],
        "",
        "Sends your internet traffic through another provider.",
        Verdict::Keep,
        "You are online without the VPN until you open it.",
    ),
    known(
        &[
            "razerappengine.exe",
            "razer synapse 3.exe",
            "lghub.exe",
            "lghub_system_tray.exe",
            "icue.exe",
            "steelseriesgg.exe",
        ],
        "",
        "Sets up buttons, lights and sound of your devices.",
        Verdict::Keep,
        "Buttons, lights and sound go back to what the device itself remembers.",
    ),
    known(
        &["rtkauduservice64.exe", "ravcpl64.exe", "ravbg64.exe", "rthdvcpl.exe", "waveslogic.exe", "nahimicsvc64.exe"],
        "",
        "Belongs to the sound driver and notices plugged-in headphones.",
        Verdict::Fixed,
        "",
    ),
    known(
        &[
            "igfxtray.exe",
            "hkcmd.exe",
            "igfxpers.exe",
            "nvbackend.exe",
            "nvcplui.exe",
            "radeonsoftware.exe",
            "cncmd.exe",
        ],
        "",
        "Belongs to the graphics driver.",
        Verdict::Fixed,
        "",
    ),
    known(
        &["vgtray.exe"],
        "Riot Vanguard",
        "The cheat protection of Valorant and League of Legends.",
        Verdict::Keep,
        "The games may ask for a restart before you can play.",
    ),
    known(&["securityhealthsystray.exe"], "Windows Security", VIRUS, Verdict::Protection, ""),
    known(&["mbamtray.exe", "mbam.exe"], "Malwarebytes", VIRUS, Verdict::Protection, ""),
    known(&["avastui.exe", "avlaunch.exe", "avgui.exe"], "", VIRUS, Verdict::Protection, ""),
    known(&["avp.exe", "avpui.exe"], "Kaspersky", VIRUS, Verdict::Protection, ""),
    known(&["bdagent.exe", "bdservicehost.exe"], "Bitdefender", VIRUS, Verdict::Protection, ""),
    known(&["egui.exe", "ecmds.exe", "eguiproxy.exe"], "ESET", VIRUS, Verdict::Protection, ""),
    known(&["avira.systray.exe", "avira.spotlight.systray.application.exe"], "Avira", VIRUS, Verdict::Protection, ""),
    known(&["mcuicnt.exe", "mcagent.exe"], "McAfee", VIRUS, Verdict::Protection, ""),
    known(&["norton.exe", "nortonui.exe", "ns.exe"], "Norton", VIRUS, Verdict::Protection, ""),
];

/// The Store apps known, by how their package family starts, and the program they are on the list by.
const FAMILIES: [(&str, &str); 6] = [
    ("spotifyab.spotifymusic_", "spotify.exe"),
    ("msteams_", "teams.exe"),
    ("microsoft.skypeapp_", "skype.exe"),
    ("5319275a.whatsappdesktop_", "whatsapp.exe"),
    ("telegrammessengerllp.telegramdesktop_", "telegram.exe"),
    ("appleinc.itunes_", "ituneshelper.exe"),
];

/// Where an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    User,
    Machine,
    /// For all accounts, from a 32-bit program.
    Machine32,
    UserFolder,
    MachineFolder,
    Store,
}

impl Source {
    fn for_all(self) -> bool {
        matches!(self, Source::Machine | Source::Machine32 | Source::MachineFolder)
    }
}

/// The places Windows keeps them in. The tests use some of their own.
struct Places {
    run: String,
    approved: String,
    tasks: String,
    user_folder: PathBuf,
    journal: Journal,
    /// Whether the entries for all accounts are looked at too.
    machine: bool,
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const STARTUP: &str = r"Microsoft\Windows\Start Menu\Programs\Startup";

fn windows() -> Places {
    Places {
        run: RUN.to_owned(),
        approved: APPROVED.to_owned(),
        tasks: r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData"
            .to_owned(),
        user_folder: std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join(STARTUP),
        journal: changes::journal(),
        machine: true,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    source: Source,
    /// The value's or the shortcut's name, or a Store app's family and task.
    name: String,
    /// The command, for telling what it is.
    command: String,
    program: Option<PathBuf>,
    on: bool,
}

impl Entry {
    fn id(&self) -> String {
        format!("{:?} {}", self.source, self.name)
    }

    /// The key that says whether it may run, and the value in it.
    fn approval_place(&self, places: &Places) -> (String, String) {
        let approved = &places.approved;
        let below = |name: &str| (format!(r"{approved}\{name}"), self.name.clone());
        // `machine` only writes to these, by exactly these names.
        let machine = |name: &str| {
            (format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\{name}"), self.name.clone())
        };
        match self.source {
            Source::User => below("Run"),
            Source::UserFolder => below("StartupFolder"),
            Source::Machine => machine("Run"),
            Source::Machine32 => machine("Run32"),
            Source::MachineFolder => machine("StartupFolder"),
            Source::Store => (format!(r"{}\{}", places.tasks, self.name), "State".to_owned()),
        }
    }

    /// The step that lets it start by itself, or stops that.
    fn step(&self, places: &Places, on: bool) -> Step {
        let (key, value) = self.approval_place(places);
        let after = Some(match self.source {
            Source::Store => RegData::dword(if on { TASK_ON } else { TASK_OFF_BY_USER }),
            _ => RegData::binary(&approval(on, SystemTime::now())),
        });
        if self.source.for_all() {
            let before = machine::value(&key, &value);
            Step::Machine { key, value, before, after }
        } else {
            let before = system::reg_data(Hive::CurrentUser, &key, &value);
            Step::Registry { key, value, before, after }
        }
    }

    fn known(&self) -> Option<&'static Known> {
        if self.source == Source::Store {
            let family = self.name.to_lowercase();
            let (_, file) = FAMILIES.iter().find(|(start, _)| family.starts_with(start))?;
            return KNOWN.iter().find(|known| known.files.contains(file));
        }
        let program = self.program.as_deref().and_then(Path::file_name);
        let program = program.map(|name| name.to_string_lossy().to_lowercase());
        // "launcher.exe" and the like are only what they are taken for in a folder that says so too.
        let sure = |known: &Known, file: &str| {
            file != "launcher.exe" || self.command.to_lowercase().contains(&known.name.to_lowercase())
        };
        KNOWN.iter().find(|known| {
            known
                .files
                .iter()
                .any(|file| (program.as_deref() == Some(file) || launches(&self.command, file)) && sure(known, file))
        })
    }
}

/// What is known about a program, by its file: its name, which may be empty, and what it is.
pub fn about(file: &Path) -> Option<(&'static str, &'static str)> {
    let name = file.file_name()?.to_string_lossy().to_lowercase();
    // Many programs have a launcher.
    let known = KNOWN.iter().filter(|_| name != "launcher.exe").find(|known| known.files.contains(&name.as_str()))?;
    Some((known.name, known.about))
}

/// The programs that open by themselves at the next sign-in.
pub fn programs_on() -> Vec<PathBuf> {
    entries(&windows()).into_iter().filter(|entry| entry.on).filter_map(|entry| entry.program).collect()
}

/// Whether the program is part of a known virus protection.
pub fn is_protection(file: &Path) -> bool {
    let name = file.file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut protection = KNOWN.iter().filter(|known| known.verdict == Verdict::Protection);
    protection.any(|known| known.files.contains(&name.as_str()))
}

/// What an entry is, by what is known of its program and else by its maker.
fn verdict(known: Option<&Known>, about: &programs::About) -> Verdict {
    match known {
        Some(known) => known.verdict,
        None if programs::is_protector(&about.maker) => Verdict::Protection,
        None if programs::is_driver_maker(&about.maker) => Verdict::Fixed,
        None => Verdict::Choice,
    }
}

/// What this app itself starts by, which is the reminder's own switch.
fn is_own(name: &str) -> bool {
    name.eq_ignore_ascii_case("UpdateCheck")
}

/// The files Windows starts from a startup folder.
fn in_folder(folder: &Path) -> Vec<(String, PathBuf)> {
    let Ok(files) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<(String, PathBuf)> = files
        .flatten()
        .filter(|file| file.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|file| (file.file_name().to_string_lossy().into_owned(), file.path()))
        .filter(|(name, _)| !name.eq_ignore_ascii_case("desktop.ini"))
        .collect();
    found.sort();
    found
}

fn entries(places: &Places) -> Vec<Entry> {
    let mut found = Vec::new();
    let mut add = |source: Source, name: String, command: String, program: Option<PathBuf>| {
        let mut entry = Entry { source, name, command, program, on: true };
        let (key, value) = entry.approval_place(places);
        let data = match source.for_all() {
            true => machine::value(&key, &value),
            false => system::reg_data(Hive::CurrentUser, &key, &value),
        };
        entry.on = approved(data.as_ref().map(|data| data.bytes.as_slice()));
        found.push(entry);
    };
    let mut runs = vec![(Source::User, Hive::CurrentUser, places.run.as_str())];
    if places.machine {
        runs.push((Source::Machine, Hive::LocalMachine, RUN));
        runs.push((Source::Machine32, Hive::LocalMachine, RUN_32));
    }
    for (source, hive, key) in runs {
        for name in system::reg_value_names(hive, key) {
            let Some(command) = system::reg_string(hive, key, &name) else { continue };
            if !name.is_empty() && !is_own(&name) {
                let program = programs::of_command(&command);
                add(source, name, command, program);
            }
        }
    }
    let mut folders = vec![(Source::UserFolder, places.user_folder.clone())];
    if places.machine {
        let all = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_default().join(STARTUP);
        folders.push((Source::MachineFolder, all));
    }
    for (source, folder) in folders {
        for (name, file) in in_folder(&folder) {
            let shortcut = file.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("lnk"));
            let program = if shortcut { programs::of_shortcut(&file) } else { Some(file.clone()) };
            let command = program.as_deref().unwrap_or(&file).to_string_lossy().into_owned();
            add(source, name, command, program);
        }
    }
    for family in system::reg_subkeys(Hive::CurrentUser, &places.tasks) {
        for task in system::reg_subkeys(Hive::CurrentUser, &format!(r"{}\{family}", places.tasks)) {
            let name = format!(r"{family}\{task}");
            let on = match system::reg_dword(Hive::CurrentUser, &format!(r"{}\{name}", places.tasks), "State") {
                Some(TASK_ON) => true,
                Some(TASK_OFF_BY_USER) => false,
                // Never turned on, or set by a policy.
                _ => continue,
            };
            found.push(Entry { source: Source::Store, name, command: family.clone(), program: None, on });
        }
    }
    found
}

/// The app's name in a Store package family, such as "Spotify Music" in "SpotifyAB.SpotifyMusic_zpdnekdrzrea0".
fn family_name(name: &str) -> String {
    let family = name.split(['\\', '_']).next().unwrap_or(name);
    let app = family.rsplit('.').next().unwrap_or(family);
    let mut spaced = String::new();
    let mut before = ' ';
    for char in app.chars() {
        if char.is_uppercase() && before.is_lowercase() {
            spaced.push(' ');
        }
        spaced.push(char);
        before = char;
    }
    spaced
}

fn item(entry: &Entry, memory: &Memory) -> Item {
    let known = entry.known();
    let missing = entry.program.as_deref().is_some_and(|program| !program.exists() && on_a_drive_there(program));
    let about = entry.program.as_deref().filter(|_| !missing).map(programs::about).unwrap_or_default();
    let own_name = match entry.source {
        Source::Store => family_name(&entry.name),
        _ => entry.name.trim_end_matches(".lnk").to_owned(),
    };
    let name = known.map(|known| known.name.to_owned()).filter(|name| !name.is_empty()).unwrap_or(own_name);
    let folder = entry.program.as_deref().and_then(Path::parent).map(|folder| folder.display().to_string());
    let said = match known {
        _ if missing => "Its program is gone, so this starts nothing anymore.".to_owned(),
        Some(known) => known.about.to_owned(),
        None => match (about.name.as_str(), about.maker.as_str()) {
            (what, "") if what.is_empty() || what.eq_ignore_ascii_case(&name) => match folder {
                Some(folder) => format!("Update Check doesn't know this program. It is in {folder}."),
                None => "Update Check doesn't know this program.".to_owned(),
            },
            ("", maker) => format!("A program by {maker}."),
            (what, "") => format!("{what}."),
            (what, maker) if what.eq_ignore_ascii_case(&name) => format!("A program by {maker}."),
            (what, maker) => format!("{what}, by {}.", maker.trim_end_matches('.')),
        },
    };
    let verdict = if missing { Verdict::Off } else { verdict(known, &about) };
    // One that was turned off, by whatever program, can be turned on again.
    let fixed = matches!(verdict, Verdict::Protection | Verdict::Fixed) && entry.on;
    let said = if fixed { format!("{said} It has no switch here.") } else { said };
    let used = entry.program.as_deref().map_or(0, |program| memory.of(program));
    let fact = if used > 0 { format!("Uses {} of memory right now.", system::size(used)) } else { String::new() };
    let gain = match (missing, used) {
        (true, _) => "Windows no longer looks for it at every start.".to_owned(),
        (_, 0) => "Signing in has one program less to start.".to_owned(),
        _ => format!("Signing in is quicker, and about {} of memory stay free until you open it.", system::size(used)),
    };
    let cost = match known {
        _ if missing => String::new(),
        Some(known) => known.cost.to_owned(),
        None => "What it does in the background waits until you open it. If you aren't sure, leave it on.".to_owned(),
    };
    Item {
        id: entry.id(),
        name,
        about: said,
        fact,
        control: if fixed { Control::Fixed } else { Control::Switch(entry.on) },
        group: match verdict {
            Verdict::Off => Group::Off,
            Verdict::Choice => Group::Choice,
            Verdict::Keep | Verdict::Protection | Verdict::Fixed => Group::Keep,
        },
        preview: Preview {
            happens:
                "No longer opens by itself when you sign in. It stays installed, and stays open if it is open now."
                    .to_owned(),
            gain,
            cost,
            back: "The same switch here, Undo under Changes, or Task Manager > Startup apps.".to_owned(),
            on: "It opens by itself again when you sign in.".to_owned(),
            lasting: false,
            admin: entry.source.for_all(),
        },
    }
}

/// Whether the drive is there: a program on one that isn't plugged in isn't gone.
fn on_a_drive_there(program: &Path) -> bool {
    program.ancestors().last().is_some_and(Path::exists)
}

/// The entries, the ones that use the most memory right now first.
pub fn items() -> Vec<Item> {
    let memory = Memory::now();
    let mut entries: Vec<(u64, Item)> = entries(&windows())
        .iter()
        .map(|entry| (entry.program.as_deref().map_or(0, |program| memory.of(program)), item(entry, &memory)))
        .collect();
    entries.sort_by_key(|(used, item)| (std::cmp::Reverse(*used), item.name.to_lowercase()));
    entries.into_iter().map(|(_, item)| item).collect()
}

/// Lets the entries start by themselves, or stops that. Returns what to say about it.
pub fn run(items: &[Item], on: bool) -> Result<String, String> {
    turn(&windows(), items, on)
}

fn turn(places: &Places, items: &[Item], on: bool) -> Result<String, String> {
    let steps: Vec<Step> = entries(places)
        .iter()
        .filter(|entry| entry.on != on && items.iter().any(|item| item.id == entry.id()))
        .filter(|entry| on || item(entry, &Memory::default()).control != Control::Fixed)
        .map(|entry| entry.step(places, on))
        .collect();
    let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
    let names = apps::and_list(&names);
    let (word, detail) = match on {
        true => ("on", "Opens again when you sign in."),
        false => ("off", "No longer opens by itself when you sign in."),
    };
    if steps.is_empty() {
        return Ok(format!("Nothing to do: {names} {word} at startup already."));
    }
    places.journal.apply(&format!("Turned {word} {names} at startup"), detail, steps)?;
    Ok(match items {
        [one] => format!("{} is now {word} at startup.", one.name),
        _ => format!("{} programs are now {word} at startup. Undo is under Changes.", items.len()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::{TestDir, temp_dir};

    const USER: Hive = Hive::CurrentUser;

    fn entry(source: Source, name: &str, command: &str) -> Entry {
        let program = programs::of_command(command);
        Entry { source, name: name.to_owned(), command: command.to_owned(), program, on: true }
    }

    #[test]
    fn known_programs_are_told_apart() {
        let verdict = |name: &str, command: &str| entry(Source::User, name, command).known().map(|known| known.name);
        let discord = r"C:\Users\A\AppData\Local\Discord\Update.exe --processStart Discord.exe";
        assert_eq!(verdict("Discord", discord), Some("Discord"));
        assert_eq!(verdict("x", r"C:\Windows\system32\SecurityHealthSystray.exe"), Some("Windows Security"));
        assert_eq!(verdict("Opera", r"C:\Users\A\AppData\Local\Programs\Opera\launcher.exe"), Some("Opera"));
        assert_eq!(verdict("x", r"C:\Other\launcher.exe"), None, "many programs have a launcher");
        let spotify = r"SpotifyAB.SpotifyMusic_zpdnekdrzrea0\Spotify";
        assert_eq!(entry(Source::Store, spotify, "").known().map(|known| known.name), Some("Spotify"));
        for known in &KNOWN {
            assert!(known.files.iter().all(|file| *file == file.to_lowercase()), "{:?}", known.files);
            let fixed = matches!(known.verdict, Verdict::Protection | Verdict::Fixed);
            assert_eq!(known.cost.is_empty(), fixed, "{:?}", known.files);
        }
        for (_, file) in FAMILIES {
            assert!(KNOWN.iter().any(|known| known.files.contains(&file)), "{file}");
        }
    }

    #[test]
    fn protection_is_never_offered() {
        let memory = Memory::now();
        let security =
            item(&entry(Source::Machine, "SecurityHealth", r"C:\Windows\system32\SecurityHealthSystray.exe"), &memory);
        assert_eq!((security.control, security.group), (Control::Fixed, Group::Keep));
        assert!(!security.on() && !security.recommended());
        assert_eq!(security.about, "Virus protection. It has no switch here.");
        for file in ["RtkAudUService64.exe", "RadeonSoftware.exe", "jusched.exe"] {
            let entry = entry(Source::Machine, "x", &format!(r"B:\Maker\{file}"));
            assert_eq!(item(&entry, &memory).control, Control::Fixed, "{file}");
            let off = item(&Entry { on: false, ..entry }, &memory);
            assert_eq!((off.control, off.group), (Control::Switch(false), Group::Keep), "it can come back");
            assert!(!off.about.contains("switch"), "{}", off.about);
        }
        let by = |maker: &str| verdict(None, &programs::About { maker: maker.to_owned(), ..Default::default() });
        assert_eq!(by("Sophos Limited"), Verdict::Protection);
        assert_eq!(by("Synaptics Incorporated"), Verdict::Fixed);
        assert_eq!(by("Maker"), Verdict::Choice);
        let vpn = item(&entry(Source::User, "Proton VPN", r"C:\Windows\explorer.exe ProtonVPN.exe"), &memory);
        assert_eq!((vpn.name.as_str(), vpn.group), ("Proton VPN", Group::Keep));
        let gone = item(&entry(Source::User, "Old", r"C:\No Such Folder\old.exe /tray"), &memory);
        assert!(gone.recommended() && gone.about.contains("gone"), "{gone:?}");
        let unplugged = item(&entry(Source::User, "Old", r"B:\No Such Folder\old.exe /tray"), &memory);
        assert_eq!(unplugged.group, Group::Choice, "the drive may be back tomorrow");
    }

    #[test]
    fn store_apps_get_a_readable_name() {
        assert_eq!(family_name(r"SpotifyAB.SpotifyMusic_zpdnekdrzrea0\Spotify"), "Spotify Music");
        assert_eq!(family_name(r"MSTeams_8wekyb3d8bbwe\TeamsStartupTask"), "MSTeams");
    }

    fn places(name: &str) -> (TestDir, String, Places) {
        let root = format!(r"Software\UpdateCheck-test\{name}");
        system::delete_reg_tree(USER, &root).unwrap();
        let dir = temp_dir(name);
        let places = Places {
            run: format!(r"{root}\Run"),
            approved: format!(r"{root}\Approved"),
            tasks: format!(r"{root}\Tasks"),
            user_folder: dir.join("Startup"),
            journal: Journal(dir.join("changes.json")),
            machine: false,
        };
        std::fs::create_dir(&places.user_folder).unwrap();
        (dir, root, places)
    }

    #[test]
    fn every_kind_of_entry_turns_off_and_back() {
        let (_dir, root, places) = places("autostart");
        system::create_reg_string(USER, &places.run, "App", r"C:\App\app.exe").unwrap();
        system::create_reg_string(USER, &places.run, "UpdateCheck", r"C:\U\UpdateCheck.exe").unwrap();
        std::fs::write(places.user_folder.join("Tool.lnk"), "not a shortcut").unwrap();
        std::fs::write(places.user_folder.join("desktop.ini"), "").unwrap();
        let task = format!(r"{}\Maker.SomeApp_abc\Task", places.tasks);
        system::create_reg_dword(USER, &task, "State", TASK_ON).unwrap();
        system::create_reg_dword(USER, &format!(r"{}\Maker.Other_abc\Task", places.tasks), "State", 0).unwrap();

        let found = entries(&places);
        let names: Vec<&str> = found.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["App", "Tool.lnk", r"Maker.SomeApp_abc\Task"], "not its own, nor one never turned on");
        assert!(found.iter().all(|entry| entry.on));
        let memory = Memory::now();
        let items: Vec<Item> = found.iter().map(|entry| item(entry, &memory)).collect();
        turn(&places, &items, false).unwrap();
        assert!(entries(&places).iter().all(|entry| !entry.on));
        assert_eq!(system::reg_dword(USER, &task, "State"), Some(TASK_OFF_BY_USER));
        assert!(system::reg_string(USER, &places.run, "App").is_some(), "the entry itself stays");
        assert!(turn(&places, &items, false).unwrap().starts_with("Nothing to do"));

        let changes = places.journal.list().unwrap();
        assert_eq!(changes.len(), 1);
        places.journal.undo(changes[0].id).unwrap();
        assert!(entries(&places).iter().all(|entry| entry.on));
        assert_eq!(system::reg_data(USER, &format!(r"{}\Run", places.approved), "App"), None);
        system::delete_reg_tree(USER, &root).unwrap();
        system::delete_empty_reg_key(r"Software\UpdateCheck-test");
    }
}
