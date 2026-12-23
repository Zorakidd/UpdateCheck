//! What piles up on a PC by itself and may be deleted: the checklist's Free up space. Only folders named here are
//! ever touched, and nothing through a link. All of it is gone for good, and every item says so before.
//!
//! The developer build also shows the big folders to look through. Nothing in those is ever deleted.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use windows_sys::Win32::UI::Shell::{
    FOLDERID_Downloads, FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_RoamingAppData,
};

use crate::temp_files::{self, Age, Tally};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{applog, changes, programs, sandbox, system};

/// Whether this is the build for developers, which has more to look through.
pub const DEVELOPER: bool = cfg!(feature = "developer");

/// Less than this isn't worth a button.
pub const WORTH_IT: u64 = 1024 * 1024;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// The item that isn't a folder of `PLACES`.
const TEMP: &str = "temp";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Base {
    Local,
    Roaming,
    Profile,
    Downloads,
    ProgramData,
}

/// Where this account's programs keep what they need, and which are running. A test and the sandbox have folders of
/// their own.
struct Roots {
    /// The files' names in lower case, such as "spotify.exe".
    running: Vec<String>,
    local: Option<PathBuf>,
    roaming: Option<PathBuf>,
    profile: Option<PathBuf>,
    downloads: Option<PathBuf>,
    program_data: Option<PathBuf>,
}

impl Roots {
    fn here() -> Roots {
        match sandbox::folder() {
            Some(folder) => Roots { running: running(), ..Roots::below(&folder.join("AppData")) },
            None => Roots {
                running: running(),
                local: system::known_folder(&FOLDERID_LocalAppData),
                roaming: system::known_folder(&FOLDERID_RoamingAppData),
                profile: system::known_folder(&FOLDERID_Profile),
                downloads: system::known_folder(&FOLDERID_Downloads),
                program_data: system::known_folder(&FOLDERID_ProgramData),
            },
        }
    }

    fn below(folder: &Path) -> Roots {
        let at = |name| Some(folder.join(name));
        Roots {
            running: Vec::new(),
            local: at("Local"),
            roaming: at("Roaming"),
            profile: at("Profile"),
            downloads: at("Downloads"),
            program_data: at("ProgramData"),
        }
    }

    fn folder(&self, base: Base, path: &str) -> Option<PathBuf> {
        let base = match base {
            Base::Local => &self.local,
            Base::Roaming => &self.roaming,
            Base::Profile => &self.profile,
            Base::Downloads => &self.downloads,
            Base::ProgramData => &self.program_data,
        };
        let base = base.as_ref()?;
        // Joining nothing would end the path with a backslash.
        Some(if path.is_empty() { base.clone() } else { base.join(path) })
    }
}

/// The files of the programs running now, by their names in lower case.
fn running() -> Vec<String> {
    match sandbox::on() {
        true => sandbox::pretended("running").into_iter().collect(),
        false => programs::running().into_iter().map(|name| name.to_lowercase()).collect(),
    }
}

/// Folders that hold the same kind of thing.
struct Place {
    id: &'static str,
    name: &'static str,
    about: &'static str,
    folders: &'static [(Base, &'static str)],
    /// How many days a file must have stayed unchanged.
    days: u32,
    /// The program that must be closed before, as it needs the files while it runs: what it is called, and its
    /// file's name in lower case.
    unless_open: Option<(&'static str, &'static str)>,
    happens: &'static str,
    gain: &'static str,
    cost: &'static str,
}

const PLACES: [Place; 3] = [
    Place {
        id: "crash-reports",
        name: "Crash reports",
        about: "Snapshots Windows and VS Code keep of programs that crashed, for their makers to look into.",
        folders: &[(Base::Local, "CrashDumps"), (Base::Roaming, r"Code\Crashpad\reports")],
        days: 7,
        unless_open: None,
        happens: "Deletes the ones that are older than a week.",
        gain: "Nothing uses them.",
        cost: "If you are in contact with support about a crash, they may still ask for its file.",
    },
    Place {
        id: "vs-code-downloads",
        name: "VS Code extension downloads",
        about: "The packages extensions were installed from. The extensions themselves are somewhere else.",
        folders: &[(Base::Roaming, r"Code\CachedExtensionVSIXs")],
        days: 7,
        unless_open: None,
        happens: "Deletes the ones that are older than a week.",
        gain: "Installed extensions stay as they are.",
        cost: "",
    },
    Place {
        id: "spotify",
        name: "Spotify's cache",
        about: "Songs and pictures Spotify kept after playing them, so that it needn't load them again.",
        // Downloaded songs are in a folder named Storage, which is never touched.
        folders: &[
            (Base::Local, r"Packages\SpotifyAB.SpotifyMusic_zpdnekdrzrea0\LocalCache\Spotify\Data"),
            (Base::Local, r"Spotify\Data"),
        ],
        days: 0,
        unless_open: Some(("Spotify", "spotify.exe")),
        happens: "Deletes what Spotify kept from playing. Your playlists and downloaded songs stay.",
        gain: "It fills up again over time, so this is worth repeating.",
        cost: "Spotify loads a song from the internet again the next time you play it.",
    },
];

/// A folder the developer build shows: what is in it is the user's, or its own program clears it out better.
struct Big {
    name: &'static str,
    about: &'static str,
    at: (Base, &'static str),
}

const BIG: [Big; 7] = [
    Big {
        name: "Downloads",
        about: "Everything you ever downloaded. Installers you already ran can go.",
        at: (Base::Downloads, ""),
    },
    Big {
        name: "CurseForge",
        about: "Mods and modpacks. Delete a modpack you no longer play in the CurseForge app. Its saved worlds go with \
                it, so copy those first.",
        at: (Base::Profile, "curseforge"),
    },
    Big {
        name: "AI models from Hugging Face",
        about: "Models that Python programs downloaded, one folder each. They download a deleted one again when they \
                need it.",
        at: (Base::Profile, r".cache\huggingface"),
    },
    Big {
        name: "AI models from PyTorch",
        about: "Models that Python programs downloaded. They download a deleted one again when they need it.",
        at: (Base::Profile, r".cache\torch"),
    },
    Big {
        name: "Python packages of uv",
        about: "Kept so that they needn't be downloaded again. uv cache prune deletes what no longer serves anything.",
        at: (Base::Local, r"uv\cache"),
    },
    Big {
        name: "Node packages of npm",
        about: "Kept so that they needn't be downloaded again. npm cache clean --force deletes them.",
        at: (Base::Local, "npm-cache"),
    },
    Big {
        name: "NVIDIA App downloads",
        about: "Installers of updates, also of those long installed. Leave what is newer than a week. Windows asks for \
                an administrator when you delete here.",
        at: (Base::ProgramData, r"NVIDIA Corporation\NVIDIA App\UpdateFramework\ota-artifacts"),
    },
];

/// A folder below this isn't worth looking through.
const BIG_ENOUGH: u64 = 500 << 20;

impl Big {
    fn item(&self, roots: &Roots) -> Option<Item> {
        let folder = roots.folder(self.at.0, self.at.1)?;
        let inside = fs::canonicalize(&folder).ok()?;
        // Everything up to now is older than tomorrow.
        let size = temp_files::walk(&folder, &inside, SystemTime::now() + DAY, Age::Changed, false).found;
        (size >= BIG_ENOUGH).then(|| Item {
            id: folder.display().to_string(),
            name: self.name.to_owned(),
            about: self.about.to_owned(),
            fact: system::size(size),
            control: Control::Open(size),
            group: Group::Choice,
            preview: Preview::default(),
        })
    }
}

/// The big folders in the developer build, the biggest first.
pub fn big_folders() -> Vec<Item> {
    if DEVELOPER { big(&Roots::here()) } else { Vec::new() }
}

/// Looked at side by side: some hold tens of thousands of files.
fn big(roots: &Roots) -> Vec<Item> {
    let mut found: Vec<Item> = std::thread::scope(|scope| {
        let looks: Vec<_> = BIG.iter().map(|big| scope.spawn(|| big.item(roots))).collect();
        looks.into_iter().filter_map(|look| look.join().ok().flatten()).collect()
    });
    found.sort_by_key(|item| match item.control {
        Control::Open(size) => std::cmp::Reverse(size),
        _ => std::cmp::Reverse(0),
    });
    found
}

impl Place {
    /// Counts what is old enough, and deletes it with `delete`.
    fn walk(&self, roots: &Roots, delete: bool) -> Tally {
        let cutoff = SystemTime::now() - self.days * DAY;
        let mut all = Tally::default();
        for folder in self.folders.iter().filter_map(|(base, path)| roots.folder(*base, path)) {
            let Some(inside) = own_folder(&folder) else { continue };
            let tally = temp_files::walk(&folder, &inside, cutoff, Age::Changed, delete);
            all.found += tally.found;
            all.deleted += tally.deleted;
        }
        all
    }

    fn there(&self, roots: &Roots) -> bool {
        self.folders.iter().filter_map(|(base, path)| roots.folder(*base, path)).any(|folder| folder.is_dir())
    }

    /// What the program that must be closed first is called, while it is open.
    fn open(&self, roots: &Roots) -> Option<&'static str> {
        let (name, file) = self.unless_open?;
        roots.running.iter().any(|running| running == file).then_some(name)
    }

    fn item(&self, roots: &Roots, size: u64) -> Item {
        let mut item = item(
            self.id,
            self.name,
            self.about,
            size,
            Preview {
                happens: self.happens.to_owned(),
                gain: self.gain.to_owned(),
                cost: self.cost.to_owned(),
                ..deleted_for_good()
            },
        );
        if let Some(name) = self.open(roots) {
            item.control = Control::Fixed;
            item.fact = match size {
                0..WORTH_IT => String::new(),
                _ => format!("{} takes {}. Close {name} to clean that up too.", self.name, system::size(size)),
            };
        }
        item
    }
}

/// Where a folder really is, if it is still the folder it says: one moved to another drive with a link keeps its
/// name, while a link to anything else, such as the user's documents, is left alone. "Data" may be anything's, so
/// there the folder around it has to be the same one too.
fn own_folder(folder: &Path) -> Option<PathBuf> {
    let real = fs::canonicalize(folder).ok()?;
    let same = |one: &Path, other: &Path| Some(one.file_name()?.eq_ignore_ascii_case(other.file_name()?));
    let own = same(&real, folder)? && (!folder.ends_with("Data") || same(real.parent()?, folder.parent()?)?);
    (own && real.is_dir()).then_some(real)
}

fn deleted_for_good() -> Preview {
    Preview {
        back: "The files are deleted for good. They don't go to the Recycle Bin.".to_owned(),
        lasting: true,
        ..Preview::default()
    }
}

fn item(id: &str, name: &str, about: &str, size: u64, mut preview: Preview) -> Item {
    preview.gain = format!("Frees {}. {}", system::size(size), preview.gain).trim_end().to_owned();
    Item {
        id: id.to_owned(),
        name: name.to_owned(),
        about: about.to_owned(),
        fact: if size < WORTH_IT { "Nothing to clean up.".to_owned() } else { system::size(size) },
        control: Control::Clean(size),
        group: Group::Off,
        preview,
    }
}

fn temp_item(size: u64) -> Item {
    item(
        TEMP,
        "Temporary files",
        "What programs and installers left in your account's Temp folder.",
        size,
        Preview {
            happens: "Deletes the temporary files that haven't changed for a day. Files a program still has open stay."
                .to_owned(),
            gain: "Programs make new ones when they need them.".to_owned(),
            ..deleted_for_good()
        },
    )
}

/// What there is to clean up, the most first.
pub fn items() -> Vec<Item> {
    let roots = Roots::here();
    let mut items = vec![temp_item(temp_files::size())];
    let there = PLACES.iter().filter(|place| place.there(&roots));
    items.extend(there.map(|place| place.item(&roots, place.walk(&roots, false).found)));
    items.sort_by_key(|item| std::cmp::Reverse(item.size()));
    items
}

/// Whether an item had to wait for a program that is closed by now, so that it can be cleaned up as well.
pub fn no_longer_waits(item: &Item) -> bool {
    waited_for(item).is_some_and(|file| !running().iter().any(|running| running == file))
}

/// The file of the program the item says to close first.
fn waited_for(item: &Item) -> Option<&'static str> {
    let waits = item.control == Control::Fixed && !item.fact.is_empty();
    let place = PLACES.iter().find(|place| waits && place.id == item.id)?;
    place.unless_open.map(|(_, file)| file)
}

/// Cleans the items up and says what that brought.
pub fn run(items: &[Item]) -> Result<String, String> {
    let roots = Roots::here();
    let tally = clean(&changes::journal(), &roots, items);
    let mut chosen = PLACES.iter().filter(|place| items.iter().any(|item| item.id == place.id));
    outcome(tally, chosen.find_map(|place| place.open(&roots)))
}

/// What cleaning up brought. `open` is a program opened since the question, whose files were left alone.
fn outcome(tally: Tally, open: Option<&str>) -> Result<String, String> {
    let left = system::size(tally.left());
    let freed = match (tally.deleted, tally.left()) {
        (0, 0) if open.is_none() => return Ok("There was nothing left to clean up.".to_owned()),
        (0, 0) => String::new(),
        (0, _) => return Err("Nothing could be deleted: programs still have the files open.".to_owned()),
        (deleted, left) if left < WORTH_IT => format!("Freed {}.", system::size(deleted)),
        (deleted, _) => format!("Freed {}. {left} is in use and stays.", system::size(deleted)),
    };
    match open {
        None => Ok(freed),
        Some(name) if freed.is_empty() => Err(format!("{name} is open. Close it, then clean up again.")),
        Some(name) => Ok(format!("{freed} {name} is open. Close it to clean that up too.")),
    }
}

fn clean(journal: &changes::Journal, roots: &Roots, items: &[Item]) -> Tally {
    let mut all = Tally::default();
    for item in items {
        let tally = match item.id.as_str() {
            TEMP => temp_files::delete(),
            id => match PLACES.iter().find(|place| place.id == id) {
                // It may have been opened since the question.
                Some(place) if place.open(roots).is_none() => place.walk(roots, true),
                _ => Tally::default(),
            },
        };
        applog::info("cleanup", format!("{}: deleted {} bytes, {} left", item.id, tally.deleted, tally.left()));
        // Each right away, so what is gone is written down even if the app is closed before the rest is done.
        if tally.deleted > 0 {
            let detail = format!("Freed {}.", system::size(tally.deleted));
            journal.note(&format!("Cleaned up: {}", item.name), &detail, "The files are deleted for good.");
        }
        all.found += tally.found;
        all.deleted += tally.deleted;
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::temp_dir;
    use crate::temp_files::tests::{file, junction};

    #[test]
    fn a_big_folder_is_only_shown() {
        let dir = crate::state::tests::temp_dir("cleanup-big");
        let roots = Roots::below(&dir);
        let folder = dir.join("Downloads");
        fs::create_dir_all(&folder).unwrap();
        assert!(big(&roots).is_empty(), "nothing in it");
        // It takes no room on the drive until something is written.
        fs::File::create(folder.join("setup.exe")).unwrap().set_len(BIG_ENOUGH).unwrap();
        let shown = big(&roots);
        assert_eq!(shown.len(), 1);
        assert_eq!(
            (shown[0].id.as_str(), shown[0].control),
            (&*folder.display().to_string(), Control::Open(BIG_ENOUGH))
        );
        assert!(!shown[0].on() && !shown[0].recommended() && shown[0].size() == 0, "never cleaned up from here");
        assert_eq!(clean(&changes::Journal(dir.join("changes.json")), &roots, &shown), Tally::default());
        assert!(folder.join("setup.exe").exists());
    }

    #[test]
    #[ignore = "prints what takes room on this PC"]
    fn print_big() {
        let began = std::time::Instant::now();
        for item in big(&Roots::here()) {
            println!("{} | {} | {}", item.name, item.fact, item.id);
        }
        println!("{:?}", began.elapsed());
    }

    fn place(id: &str) -> &'static Place {
        PLACES.iter().find(|place| place.id == id).unwrap()
    }

    #[test]
    fn only_what_is_old_enough_goes_and_it_is_written_down() {
        let dir = temp_dir("cleanup");
        let roots = Roots::below(&dir);
        let dumps = dir.join(r"Local\CrashDumps");
        file(&dumps.join("old.dmp"), 3 << 20, 8 * DAY);
        file(&dumps.join("new.dmp"), 10, DAY);
        file(&dir.join(r"Roaming\Code\Crashpad\reports\old.dmp"), 5, 8 * DAY);
        // Beside the reports, where VS Code keeps the list of them.
        file(&dir.join(r"Roaming\Code\Crashpad\metadata"), 7, 90 * DAY);
        let crashes = place("crash-reports");
        assert_eq!(crashes.walk(&roots, false), Tally { found: (3 << 20) + 5, deleted: 0 });

        let journal = changes::Journal(dir.join("changes.json"));
        let tally = clean(&journal, &roots, &[crashes.item(&roots, 0)]);
        assert_eq!(tally, Tally { found: (3 << 20) + 5, deleted: (3 << 20) + 5 });
        assert!(!dumps.join("old.dmp").exists());
        assert!(dumps.join("new.dmp").exists());
        assert!(dir.join(r"Roaming\Code\Crashpad\metadata").exists());
        let written = journal.list().unwrap();
        assert_eq!(written.len(), 1);
        assert_eq!(
            (written[0].title.as_str(), written[0].detail.as_str()),
            ("Cleaned up: Crash reports", "Freed 3 MB.")
        );
        assert_eq!(written[0].undo_state(), changes::Undo::Never);

        assert_eq!(clean(&journal, &roots, &[crashes.item(&roots, 0)]), Tally::default());
        assert_eq!(journal.list().unwrap().len(), 1, "nothing deleted, nothing to write down");

        // Only what really went is named, each for itself.
        file(&dumps.join("old.dmp"), 5, 8 * DAY);
        let other = PLACES.iter().find(|place| place.id != crashes.id).unwrap();
        assert_eq!(clean(&journal, &roots, &[other.item(&roots, 0), crashes.item(&roots, 0)]).deleted, 5);
        let titles: Vec<String> = journal.list().unwrap().into_iter().map(|change| change.title).collect();
        assert_eq!(titles, ["Cleaned up: Crash reports"; 2]);
    }

    #[test]
    fn a_program_opened_since_the_question_is_named() {
        let tally = |found, deleted| Tally { found, deleted };
        assert_eq!(outcome(tally(0, 0), None).unwrap(), "There was nothing left to clean up.");
        assert_eq!(
            outcome(tally(0, 0), Some("Spotify")).unwrap_err(),
            "Spotify is open. Close it, then clean up again."
        );
        assert_eq!(outcome(tally(3 << 20, 3 << 20), None).unwrap(), "Freed 3 MB.");
        assert_eq!(
            outcome(tally(3 << 20, 3 << 20), Some("Spotify")).unwrap(),
            "Freed 3 MB. Spotify is open. Close it to clean that up too."
        );
        assert!(outcome(tally(3 << 20, 0), Some("Spotify")).unwrap_err().starts_with("Nothing could be deleted"));
    }

    #[test]
    fn a_virus_scan_doesnt_make_a_file_new_again() {
        let dir = temp_dir("cleanup-scan");
        let roots = Roots::below(&dir);
        let dump = dir.join(r"Local\CrashDumps\old.dmp");
        file(&dump, 4, 8 * DAY);
        let opened = fs::FileTimes::new().set_accessed(SystemTime::now());
        fs::File::options().write(true).open(&dump).unwrap().set_times(opened).unwrap();
        assert_eq!(place("crash-reports").walk(&roots, false).found, 4);
    }

    #[test]
    fn a_folder_that_leads_elsewhere_is_left_alone() {
        let dir = temp_dir("cleanup-link");
        let roots = Roots::below(&dir);
        let documents = dir.join("Documents");
        let moved = dir.join(r"Other\CrashDumps");
        file(&documents.join("letter.txt"), 7, 400 * DAY);
        file(&moved.join("old.dmp"), 9, 400 * DAY);
        fs::create_dir_all(dir.join(r"Roaming\Code\Crashpad")).unwrap();
        fs::create_dir_all(dir.join("Local")).unwrap();
        let (elsewhere, same) = (dir.join(r"Roaming\Code\Crashpad\reports"), dir.join(r"Local\CrashDumps"));
        junction(&documents, &elsewhere).unwrap();
        junction(&moved, &same).unwrap();

        let tally = place("crash-reports").walk(&roots, true);
        fs::remove_dir(&elsewhere).unwrap();
        fs::remove_dir(&same).unwrap();
        assert_eq!(tally, Tally { found: 9, deleted: 9 }, "only the folder that was moved, by its name");
        assert!(documents.join("letter.txt").exists());
    }

    #[test]
    fn a_folder_named_data_has_to_be_spotifys() {
        let dir = temp_dir("cleanup-data");
        let roots = Roots::below(&dir);
        let link = dir.join(r"Local\Spotify\Data");
        fs::create_dir_all(dir.join(r"Local\Spotify")).unwrap();
        for (target, found) in [(r"Other\Data", 0), (r"Other\Spotify\Data", 5)] {
            file(&dir.join(target).join("song.file"), 5, DAY);
            junction(&dir.join(target), &link).unwrap();
            let tally = place("spotify").walk(&roots, false);
            fs::remove_dir(&link).unwrap();
            assert_eq!(tally.found, found, "{target}");
        }
    }

    #[test]
    fn spotify_loses_its_cache_only_while_closed_and_never_a_downloaded_song() {
        let dir = temp_dir("cleanup-spotify");
        let mut roots = Roots::below(&dir);
        let store = dir.join(r"Local\Packages\SpotifyAB.SpotifyMusic_zpdnekdrzrea0");
        let kept = [
            store.join(r"LocalState\Spotify\Storage\00\song.file"),
            store.join(r"LocalState\Spotify\prefs"),
            store.join(r"LocalCache\Spotify\Users\me"),
            dir.join(r"Local\Spotify\Storage\00\song.file"),
            dir.join(r"Roaming\Spotify\prefs"),
        ];
        let cached =
            [store.join(r"LocalCache\Spotify\Data\0a\song.file"), dir.join(r"Local\Spotify\Data\ff\song.file")];
        for path in kept.iter().chain(&cached) {
            file(path, 2 << 20, DAY);
        }
        let journal = changes::Journal(dir.join("changes.json"));
        let spotify = place("spotify");
        let size = spotify.walk(&roots, false).found;
        assert_eq!(size, 4 << 20);

        roots.running = vec!["spotify.exe".to_owned()];
        let open = spotify.item(&roots, size);
        assert!(!open.on(), "nothing to press while it is open");
        assert_eq!(open.fact, "Spotify's cache takes 4 MB. Close Spotify to clean that up too.");
        assert_eq!(waited_for(&open), Some("spotify.exe"));
        assert_eq!(waited_for(&spotify.item(&roots, 0)), None, "nothing in it to wait for");
        assert_eq!(clean(&journal, &roots, std::slice::from_ref(&open)), Tally::default(), "opened since the question");
        assert!(cached.iter().all(|path| path.exists()));

        roots.running.clear();
        let closed = spotify.item(&roots, size);
        assert!(closed.recommended() && waited_for(&closed).is_none());
        assert_eq!(clean(&journal, &roots, &[closed]).deleted, 4 << 20);
        assert!(cached.iter().all(|path| !path.exists()));
        assert!(kept.iter().all(|path| path.exists()));
    }

    #[test]
    fn everything_offered_says_it_is_gone_for_good() {
        let roots = Roots::below(Path::new("nowhere"));
        for item in PLACES.iter().map(|place| place.item(&roots, 1)).chain([temp_item(1)]) {
            assert!(item.preview.lasting, "{}", item.name);
            assert!(!item.preview.happens.is_empty() && !item.preview.gain.is_empty(), "{}", item.name);
            assert!(item.preview.back.contains("for good"), "{}", item.name);
        }
    }

    /// What this PC has to clean up, without deleting it.
    #[test]
    #[ignore = "reads this PC's folders"]
    fn print_this_pc() {
        for item in items() {
            println!("{}: {}", item.name, item.fact);
        }
    }
}
