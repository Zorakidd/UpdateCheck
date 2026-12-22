//! What piles up on a PC by itself and may be deleted: the Space area of the Tidy up tab. Only folders named here
//! are ever touched, only files that are no longer new, and nothing through a link. All of it is gone for
//! good, and every item says so before.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use windows_sys::Win32::UI::Shell::{
    FOLDERID_Downloads, FOLDERID_LocalAppData, FOLDERID_LocalAppDataLow, FOLDERID_Profile, FOLDERID_ProgramData,
    FOLDERID_RoamingAppData, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW,
    SHQUERYRBINFO, SHQueryRecycleBinW,
};

use crate::temp_files::{self, Age, Tally};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{applog, changes, sandbox, system};

/// Less than this isn't worth a button.
pub const WORTH_IT: u64 = 1024 * 1024;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// The items that aren't folders of `PLACES`.
const TEMP: &str = "temp";
const RECYCLE_BIN: &str = "recycle-bin";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Base {
    Local,
    LocalLow,
    Roaming,
    Profile,
    Downloads,
    ProgramData,
}

/// Where this account's programs keep what they need. A test and the sandbox have folders of their own.
struct Roots {
    local: Option<PathBuf>,
    local_low: Option<PathBuf>,
    roaming: Option<PathBuf>,
    profile: Option<PathBuf>,
    downloads: Option<PathBuf>,
    program_data: Option<PathBuf>,
}

impl Roots {
    fn here() -> Roots {
        match sandbox::folder() {
            Some(folder) => Roots::below(&folder.join("AppData")),
            None => Roots {
                local: system::known_folder(&FOLDERID_LocalAppData),
                local_low: system::known_folder(&FOLDERID_LocalAppDataLow),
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
            local: at("Local"),
            local_low: at("LocalLow"),
            roaming: at("Roaming"),
            profile: at("Profile"),
            downloads: at("Downloads"),
            program_data: at("ProgramData"),
        }
    }

    fn folder(&self, base: Base, path: &str) -> Option<PathBuf> {
        let base = match base {
            Base::Local => &self.local,
            Base::LocalLow => &self.local_low,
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

/// Folders that hold the same kind of thing.
struct Place {
    id: &'static str,
    name: &'static str,
    about: &'static str,
    folders: &'static [(Base, &'static str)],
    /// How many days a file must have stayed unchanged.
    days: u32,
    group: Group,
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
        group: Group::Off,
        gain: "Nothing uses them.",
        cost: "If you are in contact with support about a crash, they may still ask for its file.",
    },
    Place {
        id: "vs-code-downloads",
        name: "VS Code extension downloads",
        about: "The packages extensions were installed from. The extensions themselves are somewhere else.",
        folders: &[(Base::Roaming, r"Code\CachedExtensionVSIXs")],
        days: 7,
        group: Group::Off,
        gain: "Installed extensions stay as they are.",
        cost: "",
    },
    Place {
        id: "shader-caches",
        name: "Prepared graphics of games",
        about: "Games and the graphics driver prepare effects once and keep them, so the next start is quick and \
                nothing stutters.",
        folders: &[
            (Base::Local, r"NVIDIA\DXCache"),
            (Base::Local, r"NVIDIA\GLCache"),
            (Base::LocalLow, r"NVIDIA\DXCache"),
            (Base::Roaming, r"NVIDIA\ComputeCache"),
            (Base::Local, r"AMD\DxCache"),
            (Base::Local, r"AMD\DxcCache"),
            (Base::Local, r"AMD\VkCache"),
            (Base::Local, r"AMD\GLCache"),
            (Base::LocalLow, r"Intel\ShaderCache"),
            (Base::Local, "D3DSCache"),
        ],
        days: 30,
        group: Group::Choice,
        gain: "Part of it is from games you no longer play. It makes nothing faster.",
        cost: "Games you still play prepare them again: the next start takes longer, and they may stutter for a while.",
    },
];

/// A folder that is only ever shown: what is in it is the user's, or its own program clears it out better.
struct Big {
    name: &'static str,
    about: &'static str,
    at: (Base, &'static str),
}

const BIG: [Big; 9] = [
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
        name: "Spotify",
        about: "Music kept for playing without the internet. Spotify deletes it itself: Settings > Storage > Clear \
                cache. Songs you downloaded stay.",
        at: (Base::Local, r"Packages\SpotifyAB.SpotifyMusic_zpdnekdrzrea0\LocalCache"),
    },
    Big {
        name: "Spotify",
        about: "Music kept for playing without the internet. Spotify deletes it itself: Settings > Storage > Clear \
                cache. Songs you downloaded stay.",
        at: (Base::Local, "Spotify"),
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
            group: Group::Yourself,
            preview: Preview::default(),
        })
    }
}

/// The big folders, looked at side by side: some hold tens of thousands of files.
fn big(roots: &Roots) -> Vec<Item> {
    std::thread::scope(|scope| {
        let looks: Vec<_> = BIG.iter().map(|big| scope.spawn(|| big.item(roots))).collect();
        looks.into_iter().filter_map(|look| look.join().ok().flatten()).collect()
    })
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

    fn item(&self, size: u64) -> Item {
        let happens = match self.days {
            7 => "Deletes the files that are older than a week.",
            _ => "Deletes the files that haven't changed for a month. Those a program has open stay.",
        };
        item(
            self.id,
            self.name,
            self.about,
            size,
            self.group,
            Preview {
                happens: happens.to_owned(),
                gain: self.gain.to_owned(),
                cost: self.cost.to_owned(),
                ..deleted_for_good()
            },
        )
    }
}

/// Where a folder really is, if it is still the folder it says: one moved to another drive with a link keeps its
/// name, while a link to anything else, such as the user's documents, is left alone.
fn own_folder(folder: &Path) -> Option<PathBuf> {
    let real = fs::canonicalize(folder).ok()?;
    let same = real.file_name()?.eq_ignore_ascii_case(folder.file_name()?);
    (same && real.is_dir()).then_some(real)
}

fn deleted_for_good() -> Preview {
    Preview {
        back: "The files are deleted for good. They don't go to the Recycle Bin.".to_owned(),
        lasting: true,
        ..Preview::default()
    }
}

fn item(id: &str, name: &str, about: &str, size: u64, group: Group, mut preview: Preview) -> Item {
    preview.gain = format!("Frees {}. {}", system::size(size), preview.gain).trim_end().to_owned();
    Item {
        id: id.to_owned(),
        name: name.to_owned(),
        about: about.to_owned(),
        fact: if size < WORTH_IT { "Nothing to clean up.".to_owned() } else { system::size(size) },
        control: Control::Clean(size),
        group,
        preview,
    }
}

/// The temporary files, which the checklist offers too.
pub fn temp_item(size: u64) -> Item {
    item(
        TEMP,
        "Temporary files",
        "What programs and installers left in your account's Temp folder.",
        size,
        Group::Off,
        Preview {
            happens: "Deletes the temporary files nothing has used for a day. Files a program still has open stay."
                .to_owned(),
            gain: "Programs make new ones when they need them.".to_owned(),
            ..deleted_for_good()
        },
    )
}

fn recycle_bin_item(size: u64) -> Item {
    item(
        RECYCLE_BIN,
        "Recycle Bin",
        "What you deleted, on all drives.",
        size,
        Group::Choice,
        Preview {
            happens: "Empties the Recycle Bin of every drive.".to_owned(),
            cost: "You can't restore anything from it anymore. Have a look into it first.".to_owned(),
            back: "What is in the Recycle Bin is deleted for good.".to_owned(),
            lasting: true,
            ..Preview::default()
        },
    )
}

/// What there is to clean up, the most first within each group.
pub fn items() -> Vec<Item> {
    let roots = Roots::here();
    let mut items = vec![temp_item(temp_files::size()), recycle_bin_item(recycle_bin())];
    items.extend(
        PLACES.iter().filter(|place| place.there(&roots)).map(|place| place.item(place.walk(&roots, false).found)),
    );
    items.extend(big(&roots));
    items.sort_by_key(|item| match item.control {
        Control::Open(size) => std::cmp::Reverse(size),
        _ => std::cmp::Reverse(item.size()),
    });
    items
}

/// How much is in the Recycle Bin of all drives.
fn recycle_bin() -> u64 {
    if sandbox::on() {
        return sandbox::pretended(RECYCLE_BIN).map_or(3 << 30, |size| size.parse().unwrap_or(0));
    }
    let mut info = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    // SAFETY: A null path asks about all drives, and `info` is a local struct that says its own size.
    let result = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
    if result == 0 { info.i64Size.try_into().unwrap_or(0) } else { 0 }
}

fn empty_recycle_bin() -> Tally {
    let found = recycle_bin();
    if sandbox::on() {
        sandbox::pretend(RECYCLE_BIN, "0");
    } else if !cfg!(test) {
        let quiet = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;
        // SAFETY: No window and a null path, which means all drives. The user has said yes in this app's own window.
        unsafe { SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), quiet) };
    }
    Tally { found, deleted: found.saturating_sub(recycle_bin()) }
}

/// Deletes the temporary files and writes that down, for the checklist's button.
pub fn delete_temp_files() -> Tally {
    clean(&changes::journal(), &Roots::here(), &[temp_item(0)])
}

/// Cleans the items up and says what that brought.
pub fn run(items: &[Item]) -> Result<String, String> {
    let tally = clean(&changes::journal(), &Roots::here(), items);
    let left = system::size(tally.left());
    match (tally.deleted, tally.left()) {
        (0, 0) => Ok("There was nothing left to clean up.".to_owned()),
        (0, _) => Err("Nothing could be deleted: programs still have the files open.".to_owned()),
        (deleted, left) if left < WORTH_IT => Ok(format!("Freed {}.", system::size(deleted))),
        (deleted, _) => Ok(format!("Freed {}. {left} is in use and stays.", system::size(deleted))),
    }
}

fn clean(journal: &changes::Journal, roots: &Roots, items: &[Item]) -> Tally {
    let mut all = Tally::default();
    for item in items {
        let tally = match item.id.as_str() {
            TEMP => temp_files::delete(),
            RECYCLE_BIN => empty_recycle_bin(),
            id => {
                PLACES.iter().find(|place| place.id == id).map_or_else(Tally::default, |place| place.walk(roots, true))
            }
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
    use crate::state::tests::temp_dir;
    use crate::temp_files::tests::{file, junction};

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
        let tally = clean(&journal, &roots, &[crashes.item(0)]);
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

        assert_eq!(clean(&journal, &roots, &[crashes.item(0)]), Tally::default());
        assert_eq!(journal.list().unwrap().len(), 1, "nothing deleted, nothing to write down");

        // Only what really went is named, each for itself.
        file(&dumps.join("old.dmp"), 5, 8 * DAY);
        let other = PLACES.iter().find(|place| place.id != crashes.id).unwrap();
        assert_eq!(clean(&journal, &roots, &[other.item(0), crashes.item(0)]).deleted, 5);
        let titles: Vec<String> = journal.list().unwrap().into_iter().map(|change| change.title).collect();
        assert_eq!(titles, ["Cleaned up: Crash reports"; 2]);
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
        let moved = dir.join(r"Other\D3DSCache");
        file(&documents.join("letter.txt"), 7, 400 * DAY);
        file(&moved.join("old.idx"), 9, 400 * DAY);
        fs::create_dir_all(dir.join(r"Local\NVIDIA")).unwrap();
        let (elsewhere, same) = (dir.join(r"Local\NVIDIA\DXCache"), dir.join(r"Local\D3DSCache"));
        junction(&documents, &elsewhere).unwrap();
        junction(&moved, &same).unwrap();

        let tally = place("shader-caches").walk(&roots, true);
        fs::remove_dir(&elsewhere).unwrap();
        fs::remove_dir(&same).unwrap();
        assert_eq!(tally, Tally { found: 9, deleted: 9 }, "only the cache that was moved, by its name");
        assert!(documents.join("letter.txt").exists());
    }

    #[test]
    fn everything_offered_says_it_is_gone_for_good() {
        let items: Vec<Item> =
            PLACES.iter().map(|place| place.item(1)).chain([temp_item(1), recycle_bin_item(1)]).collect();
        for item in &items {
            assert!(item.preview.lasting, "{}", item.name);
            assert!(!item.preview.happens.is_empty() && !item.preview.gain.is_empty(), "{}", item.name);
            assert!(item.preview.back.contains("for good"), "{}", item.name);
        }
        // What the user put there, or would miss, is never among what goes together.
        assert_eq!(recycle_bin_item(1).group, Group::Choice);
        assert_eq!(place("shader-caches").group, Group::Choice);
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
