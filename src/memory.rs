//! What uses the PC's memory right now: the Memory area of the Tidy up tab. It only looks. Each program is listed
//! once with everything it started from its own folder, what it is, and where to turn it off.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::programs::{self, Running};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{apps, autostart, system};

/// How long the processor is watched.
const WATCH: Duration = Duration::from_secs(1);
/// Programs below this are counted together, and so are those after the first `MOST`.
const WORTH_NAMING: u64 = 50 << 20;
const MOST: usize = 12;

/// Programs that run others' scripts, so that who started them says more than their name.
const HOSTS: [&str; 9] = [
    "python.exe",
    "pythonw.exe",
    "node.exe",
    "java.exe",
    "javaw.exe",
    "powershell.exe",
    "pwsh.exe",
    "msedgewebview2.exe",
    "bash.exe",
];
/// Passed over on the way up to who started a script.
const BETWEEN: [&str; 5] = ["cmd.exe", "conhost.exe", "uv.exe", "uvx.exe", "npx.exe"];

/// Folders of a maker that hold several programs.
const MAKERS: [&str; 9] =
    ["microsoft", "google", "nvidia corporation", "razer", "adobe", "common files", "packages", "programs", "intel"];

/// What the programs next to each other in `C:\Program Files` and the like have in common: their own folder there.
/// None for a program somewhere else, which is counted by its file.
fn home(file: &Path, bases: &[PathBuf]) -> Option<PathBuf> {
    // The innermost one, as AppData\Local\Programs is in AppData\Local.
    let inside = |base: &PathBuf| programs::below(file, base);
    let base = bases.iter().filter(|base| inside(base)).max_by_key(|base| base.components().count())?;
    let mut home = base.clone();
    for part in file.components().skip(base.components().count()) {
        home.push(part);
        let name = part.as_os_str().to_string_lossy().to_lowercase();
        if !MAKERS.contains(&name.as_str()) {
            break;
        }
    }
    (home != file).then_some(home)
}

/// What tells a program from others: its folder, or its file if it has none of its own.
fn place(file: &Path, bases: &[PathBuf]) -> String {
    programs::lower(&home(file, bases).unwrap_or_else(|| file.to_owned()))
}

fn bases() -> Vec<PathBuf> {
    let variables = ["ProgramFiles", "ProgramFiles(x86)", "ProgramData", "LOCALAPPDATA", "APPDATA"];
    let mut bases: Vec<PathBuf> = variables.iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
    let store: Vec<PathBuf> = bases.iter().map(|base| base.join("WindowsApps")).collect();
    bases.extend(store);
    bases
}

/// A program with everything that belongs to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Program {
    /// Its folder, or its file if it has none of its own, in lower case.
    place: String,
    /// The file of the one that uses the most. None for Windows and what it keeps to itself.
    file: Option<PathBuf>,
    memory: u64,
    /// Hundreds of nanoseconds of processor time while it was watched.
    busy: u64,
    count: usize,
    /// Who started it, for one that runs others' scripts.
    starters: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Windows,
    Home(String),
    /// A script's host, by its file and who started it.
    Script(String, String),
}

fn file_name(name: &str) -> String {
    name.to_lowercase()
}

/// The program that had a script started: the first one above it that is neither a host nor in between.
fn starter<'a>(of: &Running, all: &HashMap<u32, &'a Running>) -> Option<&'a Running> {
    let mut at = all.get(&of.id)?;
    // More steps than any real chain has, so that a circle of reused numbers ends.
    for _ in 0..16 {
        // Numbers are used again: a parent younger than its child is somebody else.
        let parent = all.get(&at.parent).filter(|parent| parent.started <= at.started)?;
        let name = file_name(&parent.name);
        if !HOSTS.contains(&name.as_str()) && !BETWEEN.contains(&name.as_str()) {
            return Some(parent);
        }
        at = parent;
    }
    None
}

/// Puts together what belongs together, the most memory first.
fn grouped(now: &[Running], before: &[Running], files: &HashMap<u32, PathBuf>, bases: &[PathBuf]) -> Vec<Program> {
    let windows = system::windows_dir();
    let all: HashMap<u32, &Running> = now.iter().map(|one| (one.id, one)).collect();
    let earlier: HashMap<(u32, u64), u64> = before.iter().map(|one| ((one.id, one.started), one.busy)).collect();
    let mut found: HashMap<Key, (Program, u64)> = HashMap::new();
    // Number 0 is what the processor does when there is nothing to do.
    for one in now.iter().filter(|one| one.id != 0) {
        let file = files.get(&one.id);
        let name = file_name(&one.name);
        let host = HOSTS.contains(&name.as_str());
        let started_by = if host { starter(one, &all) } else { None };
        // Windows starts scripts too, and Explorer whatever the user opens.
        let started_by = started_by.filter(|by| files.get(&by.id).is_some_and(|file| !programs::below(file, &windows)));
        let key = match file {
            Some(file) if host => {
                let by = started_by.and_then(|by| files.get(&by.id)).map(|file| programs::lower(file));
                Key::Script(programs::lower(file), by.unwrap_or_default())
            }
            Some(file) if !programs::below(file, &windows) => Key::Home(place(file, bases)),
            _ if autostart::is_protection(Path::new(&name)) => Key::Home(name),
            _ => Key::Windows,
        };
        let (program, most) = found.entry(key.clone()).or_default();
        if let Key::Home(place) = &key {
            program.place.clone_from(place);
        }
        if key != Key::Windows && (program.file.is_none() || one.memory > *most) {
            program.file = Some(file.cloned().unwrap_or_else(|| PathBuf::from(&one.name)));
            *most = one.memory;
        }
        program.memory += one.memory;
        program.busy += earlier.get(&(one.id, one.started)).map_or(0, |busy| one.busy.saturating_sub(*busy));
        program.count += 1;
        if let Some(file) = started_by.and_then(|by| files.get(&by.id)) {
            let name = named(file).0;
            if !program.starters.contains(&name) {
                program.starters.push(name);
            }
        }
    }
    let mut programs: Vec<Program> = found.into_values().map(|(program, _)| program).collect();
    programs.sort_by(|one, other| other.memory.cmp(&one.memory).then_with(|| one.file.cmp(&other.file)));
    programs
}

/// A program's name and what to say about it.
fn named(file: &Path) -> (String, String) {
    let about = programs::about(file);
    let own = file.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some((name, text)) = autostart::about(file) {
        return (if name.is_empty() { own } else { name.to_owned() }, text.to_owned());
    }
    if own.eq_ignore_ascii_case("msedgewebview2") {
        return (about.name, "Shows web pages inside Windows and other programs.".to_owned());
    }
    // "obs64" says less than the folder it is installed in.
    let folder = || home(file, &bases())?.file_name().map(|name| name.to_string_lossy().into_owned());
    let name = match about.name {
        name if name.is_empty() || !name.contains(char::is_uppercase) => folder().unwrap_or(own),
        name => name,
    };
    let text = match about.maker.trim_end_matches('.') {
        "" => match file.parent().filter(|folder| folder.is_absolute()) {
            Some(folder) => format!("It is in {}.", folder.display()),
            None => String::new(),
        },
        maker => format!("A program by {maker}."),
    };
    (name, text)
}

/// The share of all processor cores together, in whole percent.
fn percent(busy: u64, watched: Duration, cores: usize) -> u64 {
    let all = (watched.as_nanos() as u64 / 100).saturating_mul(cores as u64).max(1);
    (busy * 100 + all / 2) / all
}

fn fact(program: &Program, watched: Duration, cores: usize) -> String {
    let busy = match percent(program.busy, watched, cores) {
        0 => String::new(),
        percent => format!("{percent}% of the processor"),
    };
    match program.count {
        0 | 1 => busy,
        count if busy.is_empty() => format!("{count} parts"),
        count => format!("{count} parts, {busy}"),
    }
}

fn row(id: String, name: String, about: String, program: &Program, fact: String, group: Group) -> Item {
    Item { id, name, about, fact, control: Control::Uses(program.memory), group, preview: Preview::default() }
}

fn rows(programs: &[Program], at_startup: &HashSet<String>, watched: Duration, cores: usize) -> Vec<Item> {
    let mut rows = Vec::new();
    let mut rest = Program::default();
    for program in programs {
        let Some(file) = &program.file else {
            let about = "Windows itself with its services and the desktop. It takes more on a PC with more memory, and \
                         gives it back when a program needs it.";
            let fact = fact(program, watched, cores);
            rows.push(row("windows".into(), "Windows".into(), about.into(), program, fact, Group::Keep));
            continue;
        };
        if program.memory < WORTH_NAMING || rows.len() >= MOST {
            rest.memory += program.memory;
            rest.busy += program.busy;
            rest.count += 1;
            continue;
        }
        let (name, mut about) = named(file);
        if !program.starters.is_empty() {
            let starters: Vec<&str> = program.starters.iter().map(String::as_str).collect();
            about = format!("Started by {}, and closes with it.", apps::and_list(&starters));
        }
        if at_startup.contains(&program.place) {
            about.push_str(" Opens when you sign in: you can turn that off under Startup.");
        }
        let protects = autostart::is_protection(file);
        let id = format!("{} {}", file.display(), program.starters.join(" "));
        let group = if protects { Group::Keep } else { Group::Choice };
        rows.push(row(id, name, about.trim().to_owned(), program, fact(program, watched, cores), group));
    }
    if rest.count > 0 {
        let about = match rest.count {
            1 => "1 smaller program.".to_owned(),
            count => format!("{count} smaller programs."),
        };
        let rest = Program { count: 1, ..rest };
        let fact = fact(&rest, watched, cores);
        rows.push(row("rest".into(), "Everything else".into(), about, &rest, fact, Group::Choice));
    }
    rows
}

/// How much memory the PC has and how much of it is free, in bytes.
pub fn free() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `status` is a local struct that says its own size.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some((status.ullTotalPhys, status.ullAvailPhys))
}

/// What runs now, the most memory first. Takes a little over a second, in which it waits.
pub fn items() -> Vec<Item> {
    let before = programs::running();
    let began = std::time::Instant::now();
    std::thread::sleep(WATCH);
    let now = programs::running();
    let watched = began.elapsed();
    let files = now.iter().filter_map(|one| Some((one.id, programs::file_of(one.id)?))).collect();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let bases = bases();
    let at_startup = autostart::programs_on().iter().map(|file| place(file, &bases)).collect();
    rows(&grouped(&now, &before, &files, &bases), &at_startup, watched, cores)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(id: u32, parent: u32, name: &str, memory: u64) -> Running {
        Running { id, name: name.into(), memory: memory << 20, busy: 0, session: 1, parent, started: u64::from(id) }
    }

    fn files(list: &[(u32, &str)]) -> HashMap<u32, PathBuf> {
        list.iter().map(|(id, file)| (*id, PathBuf::from(file))).collect()
    }

    #[test]
    fn a_program_is_counted_with_what_is_in_its_own_folder() {
        let bases = [PathBuf::from(r"C:\Program Files"), PathBuf::from(r"C:\Program Files\WindowsApps")];
        let home = |file: &str| home(Path::new(file), &bases).map(|home| home.display().to_string());
        assert_eq!(home(r"C:\Program Files\Chat\bin\chat.exe").as_deref(), Some(r"C:\Program Files\Chat"));
        assert_eq!(home(r"C:\Program Files\Google\Chrome\a.exe").as_deref(), Some(r"C:\Program Files\Google\Chrome"));
        assert_eq!(
            home(r"c:\program files\WindowsApps\Chat_1.0\VFS\chat.exe").as_deref(),
            Some(r"C:\Program Files\WindowsApps\Chat_1.0")
        );
        assert_eq!(home(r"C:\Program Files\alone.exe"), None);
        assert_eq!(home(r"D:\Games\game.exe"), None);

        let now = [one(0, 0, "", 0), one(4, 0, "System", 1), one(8, 4, "chat.exe", 100), one(12, 8, "helper.exe", 60)];
        let files = files(&[(8, r"C:\Program Files\Chat\chat.exe"), (12, r"C:\Program Files\Chat\bin\helper.exe")]);
        let found = grouped(&now, &[], &files, &bases);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].memory >> 20, found[0].count), (160, 2));
        assert_eq!(found[0].file.as_deref(), files.get(&8).map(PathBuf::as_path), "named after the biggest");
        assert_eq!((found[1].file.clone(), found[1].count), (None, 1), "Windows, without the idle one");
    }

    #[test]
    fn a_script_belongs_to_who_started_it() {
        let now = [
            one(8, 4, "chat.exe", 10),
            one(12, 8, "cmd.exe", 1),
            one(16, 12, "python.exe", 1),
            one(20, 16, "python.exe", 700),
        ];
        let files = files(&[(8, r"C:\Apps\chat.exe"), (16, r"C:\Python\python.exe"), (20, r"C:\Python\python.exe")]);
        let found = grouped(&now, &[], &files, &[]);
        assert_eq!(found[0].starters, ["chat"]);
        assert_eq!((found[0].count, found[0].memory >> 20), (2, 701));
        // One that began after its supposed child only has the number of the real one.
        let mut reused = now.clone();
        reused[0].started = 99;
        assert!(grouped(&reused, &[], &files, &[])[0].starters.is_empty());
    }

    #[test]
    fn the_processor_is_measured_across_all_cores_and_only_for_the_same_program() {
        let before = [Running { busy: 5_000_000, ..one(8, 4, "chat.exe", 100) }];
        let now = [Running { busy: 25_000_000, ..one(8, 4, "chat.exe", 100) }];
        let files = files(&[(8, r"C:\Apps\chat.exe")]);
        let second = Duration::from_secs(1);
        let found = grouped(&now, &before, &files, &[]);
        assert_eq!(fact(&found[0], second, 4), "50% of the processor");
        let other = [Running { started: 1, ..before[0].clone() }];
        assert_eq!(fact(&grouped(&now, &other, &files, &[])[0], second, 4), "");
    }

    #[test]
    fn small_ones_are_counted_together_and_startup_is_pointed_out() {
        let program = |file: &str, memory: u64| Program {
            place: file.to_lowercase(),
            file: Some(PathBuf::from(file)),
            memory: memory << 20,
            count: 1,
            ..Program::default()
        };
        let programs = [
            program(r"C:\Apps\Chat\chat.exe", 200),
            Program { memory: 150 << 20, count: 90, ..Program::default() },
            program(r"C:\Apps\a.exe", 20),
            program(r"C:\Apps\b.exe", 10),
        ];
        let at_startup = HashSet::from([r"c:\apps\chat\chat.exe".to_owned()]);
        let rows = rows(&programs, &at_startup, Duration::from_secs(1), 4);
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["chat", "Windows", "Everything else"]);
        assert!(rows[0].about.ends_with("under Startup."), "{}", rows[0].about);
        assert_eq!((rows[2].about.as_str(), rows[2].control), ("2 smaller programs.", Control::Uses(30 << 20)));
        assert!(rows.iter().all(|row| !row.on()), "nothing to turn off here");
    }

    #[test]
    #[ignore = "prints what runs on this PC"]
    fn print_memory() {
        let began = std::time::Instant::now();
        for item in items() {
            println!(
                "{:?} {} | {:?} | {} | {} | {}",
                item.group, item.name, item.control, item.fact, item.about, item.id
            );
        }
        for program in autostart::programs_on() {
            println!("At startup: {}", place(&program, &bases()));
        }
        println!("{:?}, {:?}", began.elapsed(), free());
    }
}
