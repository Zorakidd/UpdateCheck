//! Where Windows keeps the user's own files: Documents, Downloads, Music, Pictures and Videos. They move to another
//! drive together, with everything in them: first all is copied, then Windows is told the new places, and only then
//! is anything deleted at the old ones. Whatever goes wrong before that leaves everything where it was.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs::{self, File, FileTimes, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::Storage::FileSystem::{
    CopyFileExW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_SYSTEM,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES, GetDriveTypeW, GetLogicalDrives, MoveFileExW,
    SetFileAttributesW,
};
use windows_sys::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalDocuments, FOLDERID_LocalDownloads,
    FOLDERID_LocalMusic, FOLDERID_LocalPictures, FOLDERID_LocalVideos, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Profile, FOLDERID_Videos, KF_FLAG_CREATE, KF_FLAG_DONT_VERIFY, KF_FLAG_INIT, RemoveWindowSubclass,
    SHSetKnownFolderPath, SetWindowSubclass,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{WM_NCDESTROY, WM_QUERYENDSESSION};
use windows_sys::core::GUID;

use crate::system::{self, Hive, wide};
use crate::{applog, changes, hardware, onedrive, sandbox, state};

/// In which Windows keeps how File Explorer shows a folder.
const LOOK: &str = "desktop.ini";
/// What a file is called at the new place until all of it is there.
const PART: &str = "UpdateCheck.part";
/// What the new drive keeps free beside the files, so that Windows and programs still have room there.
const SPARE: u64 = 5 << 30;
const ERROR_REQUEST_ABORTED: i32 = 1235;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    Documents,
    Downloads,
    Music,
    Pictures,
    Videos,
}

impl Folder {
    pub const ALL: [Self; 5] = [Self::Documents, Self::Downloads, Self::Music, Self::Pictures, Self::Videos];

    /// What it is called on the disk, whatever language Windows shows it in.
    pub fn name(self) -> &'static str {
        match self {
            Self::Documents => "Documents",
            Self::Downloads => "Downloads",
            Self::Music => "Music",
            Self::Pictures => "Pictures",
            Self::Videos => "Videos",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|folder| folder.name() == name)
    }

    /// Windows' IDs for it. The second is the folder on this PC while the first is redirected elsewhere, such as to
    /// OneDrive. Without that they are the same folder, so they move together.
    fn ids(self) -> [GUID; 2] {
        match self {
            Self::Documents => [FOLDERID_Documents, FOLDERID_LocalDocuments],
            Self::Downloads => [FOLDERID_Downloads, FOLDERID_LocalDownloads],
            Self::Music => [FOLDERID_Music, FOLDERID_LocalMusic],
            Self::Pictures => [FOLDERID_Pictures, FOLDERID_LocalPictures],
            Self::Videos => [FOLDERID_Videos, FOLDERID_LocalVideos],
        }
    }

    /// What a sandbox writes its place under.
    fn pretended(self) -> String {
        format!("folder {}", self.name())
    }

    /// Where it is now, even if it isn't there anymore.
    pub fn path(self) -> Option<PathBuf> {
        if sandbox::on() {
            return sandbox::pretended(&self.pretended())
                .map(PathBuf::from)
                .or_else(|| Some(home()?.join(self.name())));
        }
        system::known_folder_as(&self.ids()[0], KF_FLAG_DONT_VERIFY)
    }

    /// The number of its name among Windows' texts.
    fn name_id(self) -> u32 {
        match self {
            Self::Documents => 21770,
            Self::Downloads => 21798,
            Self::Music => 21790,
            Self::Pictures => 21779,
            Self::Videos => 21791,
        }
    }

    /// Whether Windows made this one for an account. It leaves a file in it then, by which File Explorer shows the
    /// name in the user's language.
    fn is_windows_own(self, at: &Path) -> bool {
        let mut ini = Vec::new();
        if File::open(at.join(LOOK)).and_then(|file| file.take(4096).read_to_end(&mut ini)).is_err() {
            return false;
        }
        // Its text has two bytes for each letter, or one.
        let text: String = ini.into_iter().filter(|byte| *byte != 0).map(char::from).collect();
        text.contains(&format!(",-{}", self.name_id()))
    }
}

/// Where a folder is, or is to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub folder: Folder,
    pub path: PathBuf,
}

/// Where the folders are that can move, and the other drives built into the PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Whereabouts {
    pub places: Vec<Place>,
    pub drives: Vec<char>,
}

impl Whereabouts {
    /// Whether none of them is on the drive with Windows.
    pub fn is_off_system_drive(&self) -> bool {
        let system = system_letter();
        self.places.iter().all(|place| letter_of(&place.path) != Some(system))
    }
}

/// The drives the folders are on, such as "C:" or "C: and D:".
pub fn drives(places: &[Place]) -> String {
    let mut letters: Vec<char> = places.iter().filter_map(|place| letter_of(&place.path)).collect();
    letters.sort_unstable();
    letters.dedup();
    crate::apps::and_list(&letters.iter().map(|letter| format!("{letter}:")).collect::<Vec<_>>())
}

/// The folders by name, such as "Music and Videos".
pub fn names(places: &[Place]) -> String {
    crate::apps::and_list(&places.iter().map(|place| place.folder.name()).collect::<Vec<_>>())
}

/// A drive the folders can be on, and the folder there that they go in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub letter: char,
    pub label: String,
    pub free: u64,
    /// Whether all of them are there already.
    pub used: bool,
    pub home: PathBuf,
    /// Whether that one has such folders with files in them, as after Windows was reinstalled.
    pub used_before: bool,
}

impl Choice {
    pub fn is_with_windows(&self) -> bool {
        self.letter == system_letter()
    }

    /// As File Explorer calls it, such as "Data (D:)". One used before goes by its folder, such as "D:\Zoe", as a
    /// drive can have several.
    pub fn name(&self) -> String {
        if self.used_before {
            return format!(r"{}:\{}", self.letter, self.home.file_name().unwrap_or_default().display());
        }
        match self.label.as_str() {
            "" => format!("Drive {}:", self.letter),
            label => format!("{label} ({}:)", self.letter),
        }
    }
}

/// What to ask before the folders move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub places: Vec<Place>,
    /// The ones used before first, then the ones with the most room, and the one with Windows last.
    pub choices: Vec<Choice>,
    /// How much is in the folders.
    pub size: u64,
    /// Whether there are other accounts, which can open files outside the account's own folder.
    pub shared: bool,
    /// The drives among those the folders are on that aren't there right now.
    pub missing: Option<String>,
}

impl Offer {
    /// The folders that aren't on that drive yet: where they are, and where they would be.
    pub fn moves_to(&self, choice: &Choice) -> (Vec<Place>, Vec<Place>) {
        self.places
            .iter()
            .filter(|place| letter_of(&place.path) != Some(choice.letter))
            .map(|place| (place.clone(), Place { path: choice.home.join(place.folder.name()), ..*place }))
            .unzip()
    }
}

/// The folders and drives, or None where there is only one drive or nothing that can move. Takes about a millisecond
/// and wakes no drive.
pub fn look() -> Option<Whereabouts> {
    let drives = other_drives();
    if drives.is_empty() {
        return None;
    }
    let mut places: Vec<Place> = Folder::ALL
        .into_iter()
        .filter_map(|folder| Some(Place { folder, path: folder.path()? }))
        .filter(|place| !onedrive::is_kept_in_onedrive(&place.path))
        .collect();
    if !places.iter().all(is_usual) {
        let moved = changes::journal().folder_places();
        places.retain(|place| is_usual(place) || is_among(place, &moved));
    }
    (!places.is_empty()).then_some(Whereabouts { places, drives })
}

/// Whether the folder is where Windows or this app puts it, unless it moved into ones used before. One that was put
/// anywhere else by hand is left alone, and so is one that OneDrive keeps.
fn is_usual(place: &Place) -> bool {
    let home = letter_of(&place.path).and_then(home_on);
    home.is_some_and(|home| is_same(&home.join(place.folder.name()), &place.path))
}

fn is_among(place: &Place, places: &[Place]) -> bool {
    places.iter().any(|other| other.folder == place.folder && is_same(&other.path, &place.path))
}

/// Looks into the folders and at the drives. The error is for the user.
pub fn offer(found: &Whereabouts) -> Result<Offer, String> {
    let mut size = 0;
    let stays = what_stays();
    for place in &found.places {
        let tree = tree(&long(&place.path), &stays).map_err(|error| error.to_string())?;
        size += tree.files.iter().map(|file| file.size).sum::<u64>();
    }
    let accounts = accounts();
    let choices_on = |letter: char| choices_on(letter, &found.places, &accounts);
    let mut choices: Vec<Choice> = found.drives.iter().copied().flat_map(choices_on).collect();
    choices.sort_by_key(|choice| (!choice.used_before, std::cmp::Reverse(choice.free)));
    choices.extend(choices_on(system_letter()));
    if choices.iter().all(|choice| choice.used) {
        return Err("Windows can't save files on any other drive of this PC right now.".to_owned());
    }
    let (places, missing) = (found.places.clone(), missing_drives(&found.places));
    Ok(Offer { places, choices, size, shared: accounts.len() > 1, missing })
}

/// What there is to pick on a drive. Nothing if it can't take the folders.
fn choices_on(letter: char, places: &[Place], accounts: &[String]) -> Vec<Choice> {
    let volume = hardware::volume(&format!(r"{letter}:\"));
    let Some((free, _)) = volume.space else { return Vec::new() };
    // Others, such as FAT32, can't hold big files or who may open one.
    if letter != system_letter() && !["NTFS", "ReFS"].contains(&volume.file_system.as_str()) {
        return Vec::new();
    }
    let Some(usual) = home_on(letter) else { return Vec::new() };
    let here = |place: &&Place| letter_of(&place.path) == Some(letter);
    let used = places.iter().all(|place| here(&place));
    // Where some of them are already, the others go too.
    let homes = match places.iter().find(here).and_then(|place| place.path.parent()) {
        Some(home) => vec![(home.to_owned(), false)],
        None if letter == system_letter() => vec![(usual, false)],
        None => homes_in(&root(letter), usual, accounts),
    };
    let choice = |(home, used_before)| Choice { letter, label: volume.label.clone(), free, used, home, used_before };
    homes.into_iter().map(choice).collect()
}

/// The folders at the top of a drive that these can go in, and whether each was used before: the one named like the
/// account's own, and unless that has files, any from before Windows was reinstalled, when the account may have had
/// another name. The ones with the most of the folders come first. One of another account on this PC isn't offered.
fn homes_in(top: &Path, usual: PathBuf, accounts: &[String]) -> Vec<(PathBuf, bool)> {
    if folders_with_files(&usual) > 0 {
        return vec![(usual, true)];
    }
    let is_an_accounts = |name: &str| accounts.iter().any(|account| account.to_lowercase() == name.to_lowercase());
    let mut homes: Vec<(usize, PathBuf)> = fs::read_dir(top)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| !is_an_accounts(&entry.file_name().to_string_lossy()))
        .map(|entry| (folders_with_files(&entry.path()), entry.path()))
        .filter(|(count, _)| *count > 0)
        .collect();
    homes.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
    homes.into_iter().map(|(_, home)| (home, true)).chain([(usual, false)]).collect()
}

/// How many of the folders are in this one, made by Windows and with files in them.
fn folders_with_files(home: &Path) -> usize {
    let is_kept = |folder: &Folder| {
        let at = home.join(folder.name());
        folder.is_windows_own(&at) && has_files(&at)
    };
    if onedrive::is_kept_in_onedrive(home) { 0 } else { Folder::ALL.iter().filter(|folder| is_kept(folder)).count() }
}

/// Whether there is a file in a folder, at any depth, other than what Windows puts there itself.
fn has_files(folder: &Path) -> bool {
    let mut folders = vec![long(folder)];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(entry.path()),
                Ok(kind) if kind.is_file() && !entry.file_name().eq_ignore_ascii_case(LOOK) => return true,
                _ => {}
            }
        }
    }
    false
}

/// What the folders of the accounts on this PC are called, without Windows' own accounts.
fn accounts() -> Vec<String> {
    const ACCOUNTS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
    let name = |sid: String| {
        let home = system::reg_string(Hive::LocalMachine, &format!(r"{ACCOUNTS}\{sid}"), "ProfileImagePath");
        let home = PathBuf::from(home.unwrap_or_default());
        home.file_name().unwrap_or_default().to_string_lossy().into_owned()
    };
    let sids = system::reg_subkeys(Hive::LocalMachine, ACCOUNTS).into_iter();
    sids.filter(|sid| sid.starts_with("S-1-5-21-") || sid.starts_with("S-1-12-1-")).map(name).collect()
}

// --- Drives ---------------------------------------------------------------------------------------------

fn system_letter() -> char {
    system::system_drive().chars().next().map_or('C', |letter| letter.to_ascii_uppercase())
}

/// The top of a drive. A sandbox has a folder for each.
fn root(letter: char) -> PathBuf {
    match sandbox::folder() {
        Some(folder) => folder.join("Drives").join(letter.to_string()),
        None => PathBuf::from(format!(r"{letter}:\")),
    }
}

/// The drive a folder is on.
fn letter_of(path: &Path) -> Option<char> {
    if let Some(folder) = sandbox::folder() {
        let Ok(inside) = path.strip_prefix(folder.join("Drives")) else { return Some(system_letter()) };
        return inside.to_str()?.chars().next();
    }
    let mut start = path.to_str()?.chars();
    let letter = start.next().filter(char::is_ascii_alphabetic)?;
    (start.next() == Some(':')).then(|| letter.to_ascii_uppercase())
}

/// The drives of the places that aren't there right now, such as one that isn't connected. A folder there looks like
/// one that is empty, and nothing in it can move along. Asked without waking a drive.
pub fn missing_drives(places: &[Place]) -> Option<String> {
    let missing: Vec<Place> = places.iter().filter(|place| is_out_of_reach(place)).cloned().collect();
    (!missing.is_empty()).then(|| drives(&missing))
}

/// The folders that aren't where they should be though the drive is there, as when another one has its letter by now.
/// Nothing can come from them either.
fn missing_folders(places: &[Place]) -> Vec<Place> {
    let is_missing = |place: &&Place| {
        !is_out_of_reach(place)
            && fs::symlink_metadata(long(&place.path)).is_err_and(|error| says_it_isnt_there(&error))
    };
    places.iter().filter(is_missing).cloned().collect()
}

/// Whether a place is on a drive that isn't there.
fn is_out_of_reach(place: &Place) -> bool {
    letter_of(&place.path).is_some_and(|letter| !is_there(letter))
}

fn is_there(letter: char) -> bool {
    if sandbox::on() {
        return letter == system_letter() || root(letter).exists();
    }
    ('A'..='Z').zip(0..).any(|(other, bit)| other == letter && letters_in_use() & (1 << bit) != 0)
}

/// A bit for each letter that is a drive, from A on.
fn letters_in_use() -> u32 {
    // SAFETY: The call only returns a value.
    unsafe { GetLogicalDrives() }
}

/// The account's own folder.
fn home() -> Option<PathBuf> {
    match sandbox::folder() {
        Some(folder) => Some(folder.join("Profile")),
        None => system::known_folder(&FOLDERID_Profile),
    }
}

/// The folder the folders are in on a drive: the account's own on the one with Windows, and one named like that on any
/// other.
fn home_on(letter: char) -> Option<PathBuf> {
    let home = home()?;
    if letter == system_letter() { Some(home) } else { Some(root(letter).join(home.file_name()?)) }
}

/// The drives built into the PC other than the one with Windows. What can be unplugged isn't offered, as Windows
/// would find none of the folders without it. Asked without waking a drive.
fn other_drives() -> Vec<char> {
    const DRIVE_FIXED: u32 = 3;
    let system = system_letter();
    let there = letters_in_use();
    let is_fixed = |letter: char| {
        let root = wide(format!(r"{letter}:\"));
        // SAFETY: The path ends with a zero and outlives the call.
        unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
    };
    ('A'..='Z')
        .enumerate()
        .filter(|(bit, letter)| there & (1 << bit) != 0 && *letter != system)
        .map(|(_, letter)| letter)
        .filter(|letter| is_fixed(*letter) && hardware::is_built_in(*letter))
        .collect()
}

// --- Telling Windows ------------------------------------------------------------------------------------

fn tell_windows(place: &Place) -> io::Result<()> {
    if sandbox::on() {
        sandbox::pretend(&place.folder.pretended(), &place.path.to_string_lossy());
        return Ok(());
    }
    let path = wide(&place.path);
    for id in place.folder.ids() {
        // SAFETY: The ID is a live GUID, a null token means the current user, and the path ends with a zero and
        // outlives the call.
        let result = unsafe { SHSetKnownFolderPath(&id, 0, std::ptr::null_mut(), path.as_ptr()) };
        if result < 0 {
            return Err(io::Error::other(system::error_text(result as u32)));
        }
    }
    Ok(())
}

/// Tells Windows the new places: all of them, or none.
fn redirect(from: &[Place], to: &[Place], tell: impl Fn(&Place) -> io::Result<()>) -> io::Result<()> {
    for (index, place) in to.iter().enumerate() {
        let Err(error) = tell(place) else { continue };
        for place in &from[..=index] {
            if let Err(error) = tell(place) {
                applog::error("folders", format!("Couldn't put {} back: {error}", place.folder.name()));
            }
        }
        let name = place.folder.name();
        return Err(io::Error::other(format!(
            "Nothing was moved: Windows didn't take the new place of {name}. ({error})"
        )));
    }
    Ok(())
}

// --- Moving ---------------------------------------------------------------------------------------------

/// How far a move is, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    /// Whether it can still be stopped, which it can until Windows is told.
    pub stoppable: bool,
}

static PROGRESS: Mutex<Option<Progress>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);

fn running() -> MutexGuard<'static, Option<Progress>> {
    PROGRESS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How far the move is that runs now, if one does.
pub fn progress() -> Option<Progress> {
    *running()
}

/// Asks the move that runs now to stop and leave everything as it was.
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
}

/// Shown as running for as long as this lives.
struct Running;

impl Running {
    /// None while another one runs.
    fn start() -> Option<Self> {
        let mut progress = running();
        if progress.is_some() {
            return None;
        }
        STOP.store(false, Ordering::Relaxed);
        *progress = Some(Progress { done: 0, total: 0, stoppable: true });
        Some(Self)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        *running() = None;
    }
}

/// Has Windows ask before it restarts or shuts down, for as long as this lives. It names the app and says that files
/// are being moved, and the user can wait or go on anyway.
pub struct HoldUp {
    window: HWND,
}

impl HoldUp {
    /// Windows takes this only from the thread that made the window. Without it, a restart cuts the move off.
    pub fn new(window: HWND) -> Self {
        let reason = wide("Your files are still being moved.");
        // SAFETY: both calls only take a window, and refuse one that is gone or another thread's. The reason ends with
        // a zero and is copied, and `answer` lives as long as the program.
        unsafe {
            ShutdownBlockReasonCreate(window, reason.as_ptr());
            SetWindowSubclass(window, Some(answer), 0, 0);
        }
        Self { window }
    }
}

impl Drop for HoldUp {
    fn drop(&mut self) {
        // SAFETY: as in `new`. A window that is gone has taken both with it.
        unsafe {
            RemoveWindowSubclass(self.window, Some(answer), 0);
            ShutdownBlockReasonDestroy(self.window);
        }
    }
}

/// Gets the window's messages first: says no to the end of the session while files are being moved, and passes on
/// everything else.
unsafe extern "system" fn answer(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_QUERYENDSESSION && progress().is_some() {
        return 0;
    }
    // SAFETY: the arguments are the ones Windows called this with, for a window of this thread.
    unsafe {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(window, Some(answer), id);
        }
        DefSubclassProc(window, message, wparam, lparam)
    }
}

/// Whether an error only says that the user stopped the move.
pub fn was_stopped(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Interrupted
}

/// Moves the folders with everything in them, and tells Windows. All of them move or none does. Returns what the user
/// should know about it, if anything; the error is for the user too.
pub fn relocate(from: &[Place], to: &[Place]) -> io::Result<Option<String>> {
    let Some(_running) = Running::start() else {
        return Err(io::Error::other("The folders are being moved already."));
    };
    if let Some(why) = cant_move_to(to) {
        return Err(io::Error::other(why));
    }
    let moves: Vec<(PathBuf, PathBuf)> =
        from.iter().zip(to).map(|(from, to)| (long(&from.path), long(&to.path))).collect();
    let watch = |done, total| {
        *running() = Some(Progress { done, total, stoppable: true });
        !STOP.load(Ordering::Relaxed)
    };
    let tell = || {
        if let Some(progress) = running().as_mut() {
            progress.stoppable = false;
        }
        redirect(from, to, tell_windows)
    };
    // Looked at before, as the old folders go, and as a drive can also go missing later, which is an error then.
    let (gone, missing) = (missing_folders(from), missing_drives(from));
    let left = carry(&moves, &what_stays(), &watch, tell)?;
    if let Some(home) = home() {
        clear_account_folder(from, &home);
    }
    if !sandbox::on() {
        for place in to {
            // Gives the folder its icon and its name in the language of Windows.
            for id in place.folder.ids() {
                system::known_folder_as(&id, KF_FLAG_CREATE | KF_FLAG_INIT);
            }
        }
    }
    let own_files = take_own_files_along(from, to);
    let places = to.iter().map(|place| place.path.display().to_string()).collect::<Vec<_>>().join(", ");
    applog::info("folders", format!("Moved to {places}; {left} files stay at the old place."));
    if let Some(missing) = &missing {
        applog::warning("folders", format!("{missing} wasn't there, so what is on it stays."));
    }
    for place in &gone {
        applog::warning("folders", format!("{} wasn't there, so nothing came from it.", place.path.display()));
    }
    Ok(what_to_know(missing.as_deref(), &gone, left, own_files))
}

/// Why nothing can move to these places right now, if so.
fn cant_move_to(places: &[Place]) -> Option<String> {
    missing_drives(places).map(|drives| {
        format!("Nothing was moved: Windows can't reach {drives} right now. Connect {drives} first, then try again.")
    })
}

/// What the user should know about a move that worked, if anything: which drives were `missing`, which folders were
/// `gone` from theirs, how many files are `left` at the old places, and why the app's `own_files` couldn't come along.
fn what_to_know(missing: Option<&str>, gone: &[Place], left: usize, own_files: Option<String>) -> Option<String> {
    let missing =
        missing.map(|drives| format!("What was on {drives} stayed there, as Windows can't reach it right now."));
    let gone = match gone {
        [] => None,
        [_] => Some(format!("The folder {} wasn't on {}, so no files came from it.", names(gone), drives(gone))),
        _ => Some(format!("The folders {} weren't on {}, so no files came from them.", names(gone), drives(gone))),
    };
    let left = match left {
        0 => None,
        1 => Some("1 file is still at the old place, as Windows didn't let go of it.".to_owned()),
        _ => Some(format!("{left} files are still at the old place, as Windows didn't let go of them.")),
    };
    let notes: Vec<String> = [missing, gone, left, own_files].into_iter().flatten().collect();
    (!notes.is_empty()).then(|| notes.join(" "))
}

/// On another drive the folders are in one named like the account, which a move there makes. It goes once nothing is in
/// it anymore.
fn clear_account_folder(from: &[Place], home: &Path) {
    for folder in from.iter().filter_map(|place| place.path.parent()) {
        if !is_same(folder, home) {
            let _ = delete_empty(folder);
        }
    }
}

/// What stays in Downloads: this app, which Windows may start from there, and what it writes down.
fn what_stays() -> Vec<PathBuf> {
    let data = state::data_file();
    data.parent().into_iter().map(long).chain([long(&system::exe_path())]).collect()
}

/// The app looks for its own files in the Downloads folder of the account's own folder first, and then where Downloads
/// is. If they are at neither place after a move, they are copied to the new one, which it uses from then on. Returns
/// what the user should do if that fails.
fn take_own_files_along(from: &[Place], to: &[Place]) -> Option<String> {
    let data = state::data_file();
    let folder = data.parent()?;
    let mut failed = None;
    for (from, to) in from.iter().zip(to) {
        let Ok(inside) = folder.strip_prefix(&from.path) else { continue };
        if home().is_none_or(|home| from.path.starts_with(home)) {
            continue;
        }
        let new = to.path.join(inside);
        match copy_own_files(folder, &new) {
            Ok(()) => {
                state::go_on_with(&new.join(data.file_name().unwrap_or_default()), &data);
                applog::begin_again();
            }
            Err(error) => {
                applog::warning("folders", format!("Couldn't copy the app's own files: {error}"));
                failed = Some(format!(
                    "Update Check couldn't copy its own files from {} to {}. Close it, then copy them there \
                     yourself, or it starts without your checklist and the list of changes next time. ({error})",
                    folder.display(),
                    new.display()
                ));
            }
        }
    }
    failed
}

fn copy_own_files(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            let new = to.join(entry.file_name());
            state::once_free(6, || fs::copy(entry.path(), &new))?;
        }
    }
    Ok(())
}

/// A path that Windows takes at any length.
fn long(path: &Path) -> PathBuf {
    let text = path.as_os_str().to_string_lossy();
    if text.as_bytes().get(1) != Some(&b':') {
        return path.to_owned();
    }
    let mut long = std::ffi::OsString::from(r"\\?\");
    // Put together anew, as only backslashes work in such a path.
    long.push(path.components().collect::<PathBuf>());
    PathBuf::from(long)
}

fn is_same(one: &Path, other: &Path) -> bool {
    one.to_string_lossy().to_lowercase() == other.to_string_lossy().to_lowercase()
}

/// A file or folder, as it was when it was looked at. `at` is its path within the folder that moves.
struct Item {
    at: PathBuf,
    size: u64,
    modified: SystemTime,
    created: SystemTime,
    attributes: u32,
}

impl Item {
    fn new(at: PathBuf, about: &Metadata) -> io::Result<Self> {
        let (modified, created) = (about.modified()?, about.created()?);
        Ok(Self { at, size: about.len(), modified, created, attributes: about.file_attributes() })
    }

    /// Whether a file at the new place is this one, from a move that was cut short or from before Windows was reset.
    fn is(&self, there: &Metadata) -> bool {
        there.is_file() && there.len() == self.size && there.modified().is_ok_and(|modified| modified == self.modified)
    }

    /// Gives a copy the times of the original. Without them it is still the same file.
    fn keep_times(&self, copy: &Path) {
        let times = FileTimes::new().set_created(self.created).set_modified(self.modified);
        let mut options = OpenOptions::new();
        options.access_mode(FILE_WRITE_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        if let Err(error) = options.open(copy).and_then(|file| file.set_times(times)) {
            applog::warning("folders", format!("{} doesn't keep its dates: {error}", copy.display()));
        }
    }
}

/// What is in a folder: each folder in it, itself first and each before what is in it, and all files.
#[derive(Default)]
struct Tree {
    folders: Vec<Item>,
    files: Vec<Item>,
}

/// Looks through a folder without what `stays`. Fails if something in it is only a link to another place, or online
/// only, as it can't move along. Without the folder there is nothing in it.
fn tree(root: &Path, stays: &[PathBuf]) -> io::Result<Tree> {
    /// Windows' own links to where the folders were in Windows XP, which every account has in Documents.
    const WINDOWS_LINK: u32 = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;
    const ONLINE: u32 = FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    let elsewhere = |at: &Path| {
        let name = name_in(root, at);
        io::Error::other(format!(
            "Nothing was moved: \u{201c}{name}\u{201d} is a link to another place, or online only. Take it out of the \
             folder first, then try again."
        ))
    };
    let unread = |at: &Path, error: io::Error| {
        io::Error::other(format!("Nothing was moved: \u{201c}{}\u{201d} can't be read. ({error})", name_in(root, at)))
    };
    let mut found = Tree::default();
    let top = match fs::symlink_metadata(root) {
        Err(error) if says_it_isnt_there(&error) => return Ok(found),
        top => top.map_err(|error| unread(Path::new(""), error))?,
    };
    if top.is_symlink() || top.file_attributes() & ONLINE != 0 {
        return Err(elsewhere(Path::new("")));
    }
    found.folders.push(Item::new(PathBuf::new(), &top)?);
    let mut next = 0;
    while let Some(folder) = found.folders.get(next) {
        let folder = folder.at.clone();
        next += 1;
        for entry in fs::read_dir(under(root, &folder)).map_err(|error| unread(&folder, error))? {
            let entry = entry.map_err(|error| unread(&folder, error))?;
            if stays.iter().any(|stay| is_same(stay, &entry.path())) {
                continue;
            }
            let at = folder.join(entry.file_name());
            // Comes with the entry, without a look at the file itself.
            let about = entry.metadata().map_err(|error| unread(&at, error))?;
            if about.is_symlink() && about.file_attributes() & WINDOWS_LINK == WINDOWS_LINK {
                continue;
            }
            if about.is_symlink() || about.file_attributes() & ONLINE != 0 {
                return Err(elsewhere(&at));
            }
            let item = Item::new(at, &about)?;
            if about.is_dir() { found.folders.push(item) } else { found.files.push(item) }
        }
    }
    Ok(found)
}

/// Not `NotFound`, which Rust also makes of a network that doesn't answer.
fn says_it_isnt_there(error: &io::Error) -> bool {
    let code = error.raw_os_error().map(|code| code as u32);
    matches!(code, Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND))
}

/// Without the backslash at the end that joining nothing would leave.
fn under(root: &Path, at: &Path) -> PathBuf {
    if at.as_os_str().is_empty() { root.to_owned() } else { root.join(at) }
}

/// What the user knows a file by, such as "Pictures\2024\a.jpg".
fn name_in(root: &Path, at: &Path) -> String {
    under(Path::new(root.file_name().unwrap_or_default()), at).display().to_string()
}

/// What a move put at the new place so far, to take away again if it doesn't work out.
#[derive(Default)]
struct Made {
    /// In the order they were made.
    folders: Vec<PathBuf>,
    files: HashSet<PathBuf>,
}

impl Made {
    fn folder(&mut self, path: &Path) -> io::Result<()> {
        if path.is_dir() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            self.folder(parent)?;
        }
        fs::create_dir(path)?;
        self.folders.push(path.to_owned());
        Ok(())
    }

    fn take_away(&self) {
        for file in &self.files {
            if let Err(error) = delete(file) {
                applog::warning("folders", format!("Couldn't delete the copy {}: {error}", file.display()));
            }
        }
        // The innermost first. One that isn't empty has something of someone else's in it by now.
        for folder in self.folders.iter().rev() {
            let _ = delete_empty(folder);
        }
    }
}

/// A file that was copied: where to, as it was then, and whether the copy is of this move.
struct Copied {
    to: PathBuf,
    size: u64,
    modified: SystemTime,
    ours: bool,
}

/// Copies all folders, then tells Windows with `tell`, then clears the old places. `watch` hears how many bytes of
/// how many are copied, and says whether to go on. Returns how many files stay at the old places after all.
fn carry(
    moves: &[(PathBuf, PathBuf)],
    stays: &[PathBuf],
    watch: &dyn Fn(u64, u64) -> bool,
    tell: impl FnOnce() -> io::Result<()>,
) -> io::Result<usize> {
    let mut made = Made::default();
    let copied = copy_all(moves, stays, watch, &mut made).and_then(|copied| tell().map(|()| copied));
    match copied {
        Ok(copied) => Ok(moves.iter().map(|(from, to)| clear(from, to, stays, &copied, &mut made)).sum()),
        Err(error) => {
            made.take_away();
            Err(error)
        }
    }
}

/// Why there is too little room for as many bytes, if so. Without any to copy there is always enough, as for leaving a
/// broken drive.
fn lacks_room(bytes: u64, room: u64) -> Option<String> {
    let needed = bytes.saturating_add(SPARE);
    (bytes > 0 && room < needed).then(|| {
        let (needed, room) = (system::size(needed), system::size(room));
        format!("Nothing was moved: {needed} have to be free there, but only {room} are.")
    })
}

fn copy_all(
    moves: &[(PathBuf, PathBuf)],
    stays: &[PathBuf],
    watch: &dyn Fn(u64, u64) -> bool,
    made: &mut Made,
) -> io::Result<HashMap<PathBuf, Copied>> {
    let trees = moves.iter().map(|(from, _)| tree(from, stays)).collect::<io::Result<Vec<_>>>()?;
    for (from, to) in moves {
        made.folder(to).map_err(|error| cant("made", to, Path::new(""), &error))?;
        // One could be a link to the other.
        if let (Ok(from), Ok(to)) = (fs::canonicalize(from), fs::canonicalize(to))
            && (from.starts_with(&to) || to.starts_with(&from))
        {
            return Err(io::Error::other("Nothing was moved: the old and the new place are the same."));
        }
    }
    let to_copy = |(to, tree): (&Path, &Tree)| -> u64 {
        let new = tree.files.iter().filter(|file| free_place(&to.join(&file.at), file, &HashSet::new()).is_some());
        new.map(|file| file.size).sum()
    };
    let total = moves.iter().zip(&trees).map(|((_, to), tree)| to_copy((to, tree))).sum::<u64>();
    if let Some((_, to)) = moves.first()
        && let Some((room, _)) = system::disk_space(&to.to_string_lossy())
        && let Some(why) = lacks_room(total, room)
    {
        return Err(io::Error::other(why));
    }

    let mut done = 0;
    let mut copied = HashMap::new();
    for ((from, to), tree) in moves.iter().zip(&trees) {
        for folder in &tree.folders {
            made.folder(&under(to, &folder.at)).map_err(|error| cant("made", to, &folder.at, &error))?;
        }
        for file in &tree.files {
            if !watch(done, total) {
                return Err(stopped());
            }
            let source = from.join(&file.at);
            // Asked only now, as a file copied before may have been given the name of this one.
            let place = free_place(&to.join(&file.at), file, &made.files);
            let ours = place.is_some();
            if let Some(place) = &place {
                copy_as(&source, to, file, &|bytes| watch(done + bytes, total), |part| move_new(part, place)).map_err(
                    |error| if was_stopped(&error) { error } else { cant("copied", from, &file.at, &error) },
                )?;
                made.files.insert(place.clone());
                done += file.size;
            }
            let to = place.unwrap_or_else(|| to.join(&file.at));
            copied.insert(source, Copied { to, size: file.size, modified: file.modified, ours });
        }
    }
    // After what is in them, which changes their dates. Folders that were there keep what they had.
    let new: HashSet<&PathBuf> = made.folders.iter().collect();
    for ((_, to), tree) in moves.iter().zip(&trees) {
        for folder in tree.folders.iter().rev() {
            let copy = under(to, &folder.at);
            if new.contains(&copy) {
                look_like(folder, &copy);
            }
        }
    }
    if watch(total, total) { Ok(copied) } else { Err(stopped()) }
}

/// Clears an old place of what is at the new one. What was saved there in the meantime moves along. Returns how many
/// files stay.
fn clear(from: &Path, to: &Path, stays: &[PathBuf], copied: &HashMap<PathBuf, Copied>, made: &mut Made) -> usize {
    let tree = match tree(from, stays) {
        Ok(tree) => tree,
        Err(error) => {
            applog::warning("folders", format!("{} stays: {error}", from.display()));
            return copied.keys().filter(|file| file.starts_with(from)).count().max(1);
        }
    };
    let mut bring = |file: &Item, source: &Path| -> io::Result<()> {
        let copy = copied.get(source);
        if copy.is_some_and(|copy| copy.size == file.size && copy.modified == file.modified) {
            return Ok(());
        }
        // Changed since it was copied, or new.
        if let Some(copy) = copy.filter(|copy| copy.ours) {
            return copy_as(source, to, file, &|_| true, |part| {
                delete(&copy.to)?;
                move_new(part, &copy.to)
            });
        }
        let wanted = to.join(&file.at);
        let Some(place) = free_place(&wanted, file, &made.files) else { return Ok(()) };
        if let Some(folder) = place.parent() {
            made.folder(folder)?;
        }
        copy_as(source, to, file, &|_| true, |part| move_new(part, &place))?;
        made.files.insert(place);
        Ok(())
    };
    let mut left = 0;
    for file in &tree.files {
        let source = from.join(&file.at);
        if let Err(error) = bring(file, &source).and_then(|()| delete(&source)) {
            applog::warning("folders", format!("{} stays: {error}", source.display()));
            left += 1;
        }
    }
    // The innermost first. One with something left in it stays, and so does one a program has open.
    for folder in tree.folders.iter().rev() {
        let _ = delete_empty(&under(from, &folder.at));
    }
    left
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Stopped. Everything is where it was.")
}

fn cant(what: &str, root: &Path, at: &Path, error: &io::Error) -> io::Error {
    let name = name_in(root, at);
    io::Error::other(format!(
        "Nothing was moved: \u{201c}{name}\u{201d} can't be {what}. If a program has it open, close that and try again. \
         ({error})"
    ))
}

/// The place for a file: the one wanted, or a numbered one beside it if another file has that. None if it is there
/// already, or if the folder there has its own `desktop.ini`, which only says how the folder looks. One of `others`,
/// the files this move made, is never this one, however alike they are.
fn free_place(wanted: &Path, file: &Item, others: &HashSet<PathBuf>) -> Option<PathBuf> {
    let mut place = wanted.to_owned();
    for number in 2.. {
        // Anything else that is wrong with the place shows on copying.
        let Ok(there) = fs::symlink_metadata(&place) else { break };
        let is_this = file.is(&there) && !others.contains(&place);
        if is_this || wanted.file_name().is_some_and(|name| name.eq_ignore_ascii_case("desktop.ini")) {
            return None;
        }
        let mut name = wanted.file_stem().unwrap_or_default().to_owned();
        name.push(format!(" ({number})"));
        if let Some(extension) = wanted.extension() {
            name.push(".");
            name.push(extension);
        }
        place.set_file_name(name);
    }
    Some(place)
}

/// Copies a file into `folder` under a name of its own, which `put` changes once all of it is there. So what has the
/// file's name is never half a file.
fn copy_as(
    source: &Path,
    folder: &Path,
    file: &Item,
    watch: &dyn Fn(u64) -> bool,
    put: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let part = folder.join(PART);
    // One a power cut left could be read-only, which can't be written over.
    let _ = delete(&part);
    let copied = copy(source, &part, watch).and_then(|()| {
        file.keep_times(&part);
        put(&part)
    });
    if copied.is_err() {
        let _ = delete(&part);
    }
    copied
}

/// Copies a file with its attributes and everything Windows keeps beside it, such as that it is from the internet.
/// `watch` hears how many bytes are copied, and says whether to go on.
fn copy(from: &Path, to: &Path, watch: &dyn Fn(u64) -> bool) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    let mut cancel = 0;
    // SAFETY: Both paths end with a zero. They, the flag and the reference `copied` gets a pointer to outlive the
    // call, which is over with `copied` before it returns.
    let ok =
        unsafe { CopyFileExW(from.as_ptr(), to.as_ptr(), Some(copied), (&raw const watch).cast(), &mut cancel, 0) };
    if ok != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    Err(if error.raw_os_error() == Some(ERROR_REQUEST_ABORTED) { stopped() } else { error })
}

/// Hears from Windows how far `copy` is.
unsafe extern "system" fn copied(
    _size: i64,
    done: i64,
    _stream_size: i64,
    _stream_done: i64,
    _stream: u32,
    _reason: u32,
    _from: HANDLE,
    _to: HANDLE,
    watch: *const c_void,
) -> u32 {
    const PROGRESS_CONTINUE: u32 = 0;
    const PROGRESS_CANCEL: u32 = 1;
    // SAFETY: `copy` passes a pointer to its own `watch`, which lives until the copying is over.
    let watch = unsafe { *watch.cast::<&dyn Fn(u64) -> bool>() };
    if watch(done.max(0) as u64) { PROGRESS_CONTINUE } else { PROGRESS_CANCEL }
}

/// Renames a file, but never over another one.
fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    // SAFETY: Both paths end with a zero and outlive the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn set_attributes(path: &Path, attributes: u32) -> io::Result<()> {
    let path = wide(path);
    // SAFETY: The path ends with a zero and outlives the call.
    if unsafe { SetFileAttributesW(path.as_ptr(), attributes) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Gives a new folder the dates of the old one, and the marks that File Explorer needs to show its own icon.
fn look_like(folder: &Item, copy: &Path) {
    const MARKS: u32 =
        FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
    folder.keep_times(copy);
    if folder.attributes & MARKS != 0
        && let Err(error) = set_attributes(copy, folder.attributes & MARKS)
    {
        applog::warning("folders", format!("{} doesn't keep its look: {error}", copy.display()));
    }
}

/// Deletes a file, or with `remove_dir` an empty folder, that may be read-only. If that doesn't work, it stays as it
/// was.
fn delete_with(path: &Path, remove: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    let Err(error) = remove(path) else { return Ok(()) };
    let attributes = fs::symlink_metadata(path)?.file_attributes();
    if attributes & FILE_ATTRIBUTE_READONLY == 0 {
        return Err(error);
    }
    set_attributes(path, attributes & !FILE_ATTRIBUTE_READONLY)?;
    remove(path).inspect_err(|_| {
        let _ = set_attributes(path, attributes);
    })
}

fn delete(file: &Path) -> io::Result<()> {
    delete_with(file, |file| fs::remove_file(file))
}

fn delete_empty(folder: &Path) -> io::Result<()> {
    delete_with(folder, |folder| fs::remove_dir(folder))
}

#[cfg(test)]
pub mod tests {
    use std::cell::Cell;
    use std::ptr::{null, null_mut};
    use std::time::Duration;

    use windows_sys::Win32::System::Shutdown::ShutdownBlockReasonQuery;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, SendMessageW};

    use super::*;
    use crate::state::tests::{TestDir, temp_dir};

    /// A folder with files in it, by path and content.
    fn fill(root: &Path, files: &[(&str, &str)]) {
        for (at, text) in files {
            let file = root.join(at);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
    }

    fn read(root: &Path, at: &str) -> String {
        fs::read_to_string(root.join(at)).unwrap()
    }

    #[test]
    fn a_restart_waits_only_while_files_are_moved() {
        // Never shown.
        // SAFETY: the class is one of Windows' own, the strings end with a zero, and nothing else is pointed to.
        let window = unsafe {
            CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("").as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!window.is_null());
        // SAFETY: the window is this thread's, and the message has nothing to point to.
        let may_end = || unsafe { SendMessageW(window, WM_QUERYENDSESSION, 0, 0) } != 0;
        let reason = || {
            let mut text = [0; 100];
            let mut length = 100;
            // SAFETY: `length` says how much room `text` has.
            let given = unsafe { ShutdownBlockReasonQuery(window, text.as_mut_ptr(), &raw mut length) } != 0;
            given.then(|| String::from_utf16_lossy(&text[..length as usize]).trim_end_matches('\0').to_owned())
        };
        assert!(may_end());

        let move_ = Running::start().unwrap();
        let hold_up = HoldUp::new(window);
        assert!(!may_end());
        assert_eq!(reason().as_deref(), Some("Your files are still being moved."));
        // The move is over a moment before the window takes that in.
        drop(move_);
        assert!(may_end());

        let move_ = Running::start().unwrap();
        assert!(!may_end());
        drop(hold_up);
        assert!(may_end());
        assert_eq!(reason(), None);

        // The window going away first does no harm.
        let hold_up = HoldUp::new(window);
        // SAFETY: the window is this thread's and isn't used afterwards.
        assert!(unsafe { DestroyWindow(window) } != 0);
        drop((hold_up, move_));
    }

    /// Everything in a folder, sorted, folders with a backslash at the end.
    fn list(root: &Path) -> Vec<String> {
        let tree = tree(root, &[]).unwrap();
        let folders = tree.folders.iter().skip(1).map(|folder| format!(r"{}\", folder.at.display()));
        let mut all: Vec<String> = folders.chain(tree.files.iter().map(|file| file.at.display().to_string())).collect();
        all.sort();
        all
    }

    fn places(dir: &TestDir) -> (PathBuf, PathBuf) {
        (long(&dir.join("old").join("Pictures")), long(&dir.join("new").join("Zoe").join("Pictures")))
    }

    fn go_on(_: u64, _: u64) -> bool {
        true
    }

    #[test]
    fn the_account_folder_on_another_drive_goes_once_it_is_empty() {
        let dir = temp_dir("account-folder");
        let [home, empty, kept] = ["Home", "Empty", "Kept"].map(|name| dir.join(name));
        for folder in [&home, &empty, &kept] {
            fs::create_dir(folder).unwrap();
        }
        fs::write(kept.join("a.txt"), "a").unwrap();
        for folder in [&home, &empty, &kept] {
            clear_account_folder(&[Place { folder: Folder::Music, path: folder.join("Music") }], &home);
        }
        assert!(home.is_dir() && !empty.exists() && kept.join("a.txt").is_file());
    }

    #[test]
    fn a_folder_moves_with_everything_in_it() {
        let dir = temp_dir("folders-move");
        let (old, new) = places(&dir);
        fill(
            &old,
            &[("a.jpg", "one"), (r"2024\Summer\b.jpg", "two"), (r"2024\locked.txt", "three"), ("empty.txt", "")],
        );
        fs::create_dir(old.join("Nothing")).unwrap();
        set_attributes(&old.join(r"2024\locked.txt"), FILE_ATTRIBUTE_READONLY).unwrap();
        set_attributes(&old.join("2024"), FILE_ATTRIBUTE_READONLY).unwrap();
        fill(&old, &[(r"stays\state.json", "{}")]);
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
        let old_file = Item { modified: then, created: then, ..item(&old.join("a.jpg")) };
        old_file.keep_times(&old.join("a.jpg"));
        old_file.keep_times(&old.join("2024"));

        let told = Cell::new(false);
        let seen = Cell::new((0, 0));
        let watch = |done, total| {
            assert!(!told.get(), "nothing is copied once Windows knows");
            seen.set((done, total));
            true
        };
        let tell = || {
            assert_eq!(read(&old, "a.jpg"), "one", "nothing is deleted before");
            assert_eq!(read(&new, "a.jpg"), "one");
            told.set(true);
            Ok(())
        };
        let stays = [long(&dir.join("old").join("Pictures").join("STAYS"))];
        assert_eq!(carry(&[(old.clone(), new.clone())], &stays, &watch, tell).unwrap(), 0);
        assert_eq!(seen.get(), (11, 11));
        let all =
            [r"2024\", r"2024\Summer\", r"2024\Summer\b.jpg", r"2024\locked.txt", r"Nothing\", "a.jpg", "empty.txt"];
        assert_eq!(list(&new), all);
        assert_eq!(list(&old), [r"stays\", r"stays\state.json"]);
        assert_eq!(read(&new, r"2024\Summer\b.jpg"), "two");
        for at in ["a.jpg", "2024"] {
            let about = fs::metadata(new.join(at)).unwrap();
            assert_eq!((about.modified().unwrap(), about.created().unwrap()), (then, then), "{at}");
        }
        for at in ["2024", r"2024\locked.txt"] {
            assert_ne!(fs::metadata(new.join(at)).unwrap().file_attributes() & FILE_ATTRIBUTE_READONLY, 0, "{at}");
        }

        // And back, where the old folder still is.
        assert_eq!(carry(&[(new.clone(), old.clone())], &[], &go_on, || Ok(())).unwrap(), 0);
        assert_eq!(read(&old, r"2024\locked.txt"), "three");
        assert!(!new.exists());
        // So that the test's folder can be deleted.
        set_attributes(&old.join(r"2024\locked.txt"), FILE_ATTRIBUTE_NOT_CONTENT_INDEXED).unwrap();
        set_attributes(&old.join("2024"), FILE_ATTRIBUTE_NOT_CONTENT_INDEXED).unwrap();
    }

    fn item(file: &Path) -> Item {
        Item::new(PathBuf::new(), &fs::symlink_metadata(file).unwrap()).unwrap()
    }

    #[test]
    fn what_doesnt_work_out_leaves_everything_as_it_was() {
        let dir = temp_dir("folders-fail");
        let (old, new) = places(&dir);
        fill(&old, &[("a.jpg", "one"), (r"2024\b.jpg", "two")]);
        fill(&new, &[("mine.txt", "here before")]);
        let moves = [(old.clone(), new.clone())];
        let as_before = || {
            assert_eq!(list(&old), [r"2024\", r"2024\b.jpg", "a.jpg"]);
            assert_eq!(list(&new), ["mine.txt"]);
        };

        let stop = |done, _| done == 0;
        let error = carry(&moves, &[], &stop, || panic!("Windows must not hear of it")).unwrap_err();
        assert!(was_stopped(&error));
        as_before();

        let error = carry(&moves, &[], &go_on, || Err(io::Error::other("no"))).unwrap_err();
        assert_eq!(error.to_string(), "no");
        as_before();

        // Open in a program that lets nobody read it.
        let open = OpenOptions::new().read(true).share_mode(0).open(old.join("a.jpg")).unwrap();
        let error = carry(&moves, &[], &go_on, || panic!("Windows must not hear of it")).unwrap_err();
        assert!(error.to_string().starts_with("Nothing was moved: \u{201c}Pictures\\a.jpg\u{201d} can't be copied."));
        drop(open);
        as_before();

        let inside = [(old.clone(), old.join("2024"))];
        let error = carry(&inside, &[], &go_on, || panic!("Windows must not hear of it")).unwrap_err();
        assert_eq!(error.to_string(), "Nothing was moved: the old and the new place are the same.");
        as_before();
    }

    #[test]
    fn files_at_the_new_place_are_never_lost() {
        let dir = temp_dir("folders-merge");
        let (old, new) = places(&dir);
        fill(&old, &[("a.jpg", "one"), ("b.jpg", "two"), ("none", "x"), ("desktop.ini", "old look")]);
        fill(&new, &[("a.jpg", "another"), ("a (2).jpg", "and another"), ("none", "y!"), ("Desktop.ini", "its look")]);
        // The same file, from a move that was cut short.
        copy(&old.join("b.jpg"), &new.join("b.jpg"), &|_| true).unwrap();
        let total = Cell::new(0);
        let watch = |_, all| {
            total.set(all);
            true
        };
        assert_eq!(carry(&[(old.clone(), new.clone())], &[], &watch, || Ok(())).unwrap(), 0);
        assert_eq!(total.get(), 4);
        assert_eq!(
            list(&new),
            ["Desktop.ini", "a (2).jpg", "a (3).jpg", "a.jpg", "b.jpg", "none", "none (2)"].map(str::to_owned)
        );
        assert_eq!((read(&new, "a.jpg"), read(&new, "a (3).jpg")), ("another".to_owned(), "one".to_owned()));
        assert_eq!((read(&new, "none"), read(&new, "none (2)")), ("y!".to_owned(), "x".to_owned()));
        assert_eq!(read(&new, "Desktop.ini"), "its look");
        assert!(!old.exists());

        // A file that gets a number may take the name of the next, even one as old and as long.
        fill(&old, &[("a.jpg", "1st"), ("a (4).jpg", "2nd")]);
        let then = item(&old.join("a.jpg"));
        then.keep_times(&old.join("a (4).jpg"));
        assert_eq!(carry(&[(old.clone(), new.clone())], &[], &watch, || Ok(())).unwrap(), 0);
        let mut both = ["a (4).jpg", "a (5).jpg", "a (4) (2).jpg"].map(|at| fs::read_to_string(new.join(at)).ok());
        both.sort();
        assert_eq!(both, [None, Some("1st".to_owned()), Some("2nd".to_owned())]);
    }

    #[test]
    fn what_is_saved_during_the_move_comes_along() {
        let dir = temp_dir("folders-late");
        let (old, new) = places(&dir);
        fill(&old, &[("a.txt", "one"), ("open.txt", "two"), ("same.txt", "three")]);
        let open = Cell::new(None);
        let tell = || {
            fill(&old, &[("a.txt", "one, and more"), (r"New\late.txt", "late")]);
            open.set(Some(OpenOptions::new().read(true).share_mode(1).open(old.join("open.txt")).unwrap()));
            Ok(())
        };
        assert_eq!(carry(&[(old.clone(), new.clone())], &[], &go_on, tell).unwrap(), 1);
        assert_eq!(list(&new), [r"New\", r"New\late.txt", "a.txt", "open.txt", "same.txt"]);
        assert_eq!(read(&new, "a.txt"), "one, and more");
        assert_eq!(list(&old), ["open.txt"]);
        drop(open);
    }

    /// Where the music would be on a drive that this PC doesn't have, None if every letter is in use.
    pub fn on_a_missing_drive() -> Option<Place> {
        let letter = ('D'..='Z').rev().find(|letter| !is_there(*letter))?;
        Some(Place { folder: Folder::Music, path: format!(r"{letter}:\Someone\Music").into() })
    }

    #[test]
    fn a_missing_drive_is_not_an_empty_folder() {
        let here = || Place { folder: Folder::Videos, path: format!(r"{}:\Someone\Videos", system_letter()).into() };
        assert_eq!(missing_drives(&[here()]), None);
        let Some(gone) = on_a_missing_drive() else { return };
        let drive = drives(std::slice::from_ref(&gone));
        assert_eq!(missing_drives(&[here(), gone.clone()]), Some(drive.clone()));
        // It looks like one, and the move goes on, so that a broken drive can be left. The user has to hear of it.
        assert!(tree(&long(&gone.path), &[]).unwrap().folders.is_empty());
        let stayed = format!("What was on {drive} stayed there, as Windows can't reach it right now.");
        assert_eq!(what_to_know(Some(&drive), &[], 0, None), Some(stayed.clone()));
        let left = "1 file is still at the old place, as Windows didn't let go of it.";
        let own = || Some("Copy them.".to_owned());
        assert_eq!(what_to_know(Some(&drive), &[], 1, own()), Some(format!("{stayed} {left} Copy them.")));
        assert_eq!(what_to_know(None, &[], 1, None).as_deref(), Some(left));
        assert_eq!(what_to_know(None, &[], 0, None), None);
        // The way back to it isn't open either.
        assert_eq!(cant_move_to(&[here()]), None);
        let why = cant_move_to(&[here(), gone]).unwrap();
        assert!(
            why.ends_with(&format!("can't reach {drive} right now. Connect {drive} first, then try again.")),
            "{why}"
        );
    }

    /// As when a drive broke and another one has its letter by now.
    #[test]
    fn folders_that_arent_on_their_drive_anymore_are_named() {
        let dir = temp_dir("folders-gone");
        let folders = [Folder::Music, Folder::Videos, Folder::Pictures];
        let places = folders.map(|folder| Place { folder, path: dir.join(folder.name()) });
        fs::create_dir(&places[0].path).unwrap();
        let drive = drives(&places);
        let gone = missing_folders(&places);
        assert_eq!(gone, places[1..]);
        let note = |gone: &[Place]| what_to_know(None, gone, 0, None).unwrap();
        assert_eq!(note(&gone[..1]), format!("The folder Videos wasn't on {drive}, so no files came from it."));
        let both = format!("The folders Videos and Pictures weren't on {drive}, so no files came from them.");
        assert_eq!(note(&gone), both);
        // Of those on a drive that isn't there, nobody knows.
        assert!(on_a_missing_drive().is_none_or(|away| missing_folders(&[away]).is_empty()));
    }

    #[test]
    fn only_files_need_room() {
        const ONE: u64 = 1 << 30;
        assert_eq!(lacks_room(0, 0), None);
        assert_eq!(lacks_room(ONE, ONE + SPARE), None);
        let (needed, room) = (system::size(ONE + SPARE), system::size(ONE));
        let why = format!("Nothing was moved: {needed} have to be free there, but only {room} are.");
        assert_eq!(lacks_room(ONE, ONE), Some(why));
    }

    #[test]
    fn the_apps_own_files_come_along_once_nobody_has_them_open() {
        let dir = temp_dir("folders-own");
        let (old, new) = (dir.join("old"), dir.join("new").join("UpdateCheck"));
        fill(&old, &[("state.json", "checklist"), ("changes.json", "changes"), (r"inside\other.txt", "stays")]);
        let open = || OpenOptions::new().read(true).share_mode(0).open(old.join("state.json"));
        let open = state::once_free(8, open).unwrap();
        let start = std::time::Instant::now();
        assert!(copy_own_files(&old, &new).is_err());
        // It didn't give up at once.
        assert!(start.elapsed() >= Duration::from_millis(5 + 10 + 20 + 40 + 80));
        drop(open);
        // A virus scanner may still be looking at them.
        state::once_free(8, || copy_own_files(&old, &new)).unwrap();
        assert_eq!(list(&new), ["changes.json", "state.json"]);
        assert_eq!(read(&new, "state.json"), "checklist");
    }

    #[test]
    fn a_network_that_doesnt_answer_is_not_an_empty_folder() {
        use windows_sys::Win32::Foundation::{ERROR_BAD_NET_NAME, ERROR_BAD_NETPATH};

        let error = |code: u32| io::Error::from_raw_os_error(code as i32);
        assert!([ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].iter().all(|code| says_it_isnt_there(&error(*code))));
        for code in [ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME] {
            assert_eq!(error(code).kind(), io::ErrorKind::NotFound);
            assert!(!says_it_isnt_there(&error(code)));
        }
    }

    #[test]
    fn a_link_stops_the_move_before_it_begins() {
        let dir = temp_dir("folders-link");
        let (old, new) = places(&dir);
        fill(&old, &[("a.txt", "one")]);
        fill(&dir.join("other"), &[("b.txt", "two")]);
        let link = |name: &str| {
            let made = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/j"])
                .arg(dir.join("old").join("Pictures").join(name))
                .arg(dir.join("other"))
                .output()
                .unwrap();
            assert!(made.status.success());
            old.join(name)
        };
        // As Windows' own in Documents.
        let windows = link("My Music");
        let system = wide(&windows);
        // SAFETY: The path ends with a zero and outlives the call.
        assert_ne!(unsafe { SetFileAttributesW(system.as_ptr(), FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) }, 0);
        assert_eq!(list(&old), ["a.txt"]);

        let other = link("Elsewhere");
        let moves = [(old.clone(), new.clone())];
        let error = carry(&moves, &[], &go_on, || panic!("Windows must not hear of it")).unwrap_err();
        assert!(error.to_string().contains("Pictures\\Elsewhere\u{201d} is a link to another place"));
        assert!(!new.exists() && !new.parent().unwrap().exists());

        fs::remove_dir(other).unwrap();
        assert_eq!(carry(&moves, &[], &go_on, || Ok(())).unwrap(), 0);
        assert_eq!(list(&new), ["a.txt"]);
        assert!(fs::symlink_metadata(&windows).is_ok(), "Windows' link stays");
        assert_eq!(read(&dir.join("other"), "b.txt"), "two");
        fs::remove_dir(windows).unwrap();
    }

    #[test]
    fn windows_hears_of_all_places_or_none() {
        let at = |folder: Folder, drive: &str| Place { folder, path: Path::new(drive).join(folder.name()) };
        let from = [at(Folder::Music, r"C:\Users\Zoe"), at(Folder::Videos, r"C:\Users\Zoe")];
        let to = [at(Folder::Music, r"D:\Zoe"), at(Folder::Videos, r"D:\Zoe")];
        let told = std::cell::RefCell::new(Vec::new());
        let tell = |place: &Place| {
            told.borrow_mut().push(place.path.display().to_string());
            if place.path.starts_with(r"D:\Zoe\Videos") { Err(io::Error::other("no")) } else { Ok(()) }
        };
        assert!(redirect(&from, &to, tell).unwrap_err().to_string().contains("the new place of Videos. (no)"));
        let all = [r"D:\Zoe\Music", r"D:\Zoe\Videos", r"C:\Users\Zoe\Music", r"C:\Users\Zoe\Videos"];
        assert_eq!(*told.borrow(), all);
        assert!(Folder::ALL.into_iter().all(|folder| Folder::from_name(folder.name()) == Some(folder)));
        assert_eq!((letter_of(Path::new(r"d:\Zoe")), letter_of(Path::new(r"\\server\Zoe"))), (Some('D'), None));
    }

    /// Makes folders as Windows does, with what it writes into them.
    fn made_by_windows(home: &Path, folders: &[Folder]) {
        for folder in folders {
            let name = format!(r"LocalizedResourceName=@%SystemRoot%\system32\shell32.dll,-{}", folder.name_id());
            let ini: Vec<u8> = format!("\u{feff}\r\n[.ShellClassInfo]\r\n{name}\r\n")
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            fs::create_dir_all(home.join(folder.name())).unwrap();
            fs::write(home.join(folder.name()).join(LOOK), ini).unwrap();
        }
    }

    #[test]
    fn folders_from_before_a_reinstall_are_found() {
        let dir = temp_dir("folders-before");
        let homes = |accounts: &[&str]| {
            let accounts: Vec<String> = accounts.iter().map(|name| (*name).to_owned()).collect();
            let homes = homes_in(&dir, dir.join("new"), &accounts).into_iter();
            let name = |home: PathBuf| home.strip_prefix(&*dir).unwrap().display().to_string();
            homes.map(|(home, used_before)| (name(home), used_before)).collect::<Vec<_>>()
        };
        let home = |name: &str, used_before| (name.to_owned(), used_before);
        assert_eq!(homes(&["new"]), [home("new", false)]);

        // Not Windows' folders, or with nothing in them but what Windows wrote.
        fill(
            &dir,
            &[(r"Games\Music\theme.ogg", "x"), (r"Games\Music\desktop.ini", "[.ShellClassInfo]"), ("a.txt", "x")],
        );
        made_by_windows(&dir.join("Empty"), &Folder::ALL);
        fill(&dir, &[(r"Empty\Pictures\Camera Roll\Desktop.ini", "x")]);
        // Going up to OneDrive.
        made_by_windows(&dir.join("OneDrive"), &[Folder::Documents]);
        fill(&dir, &[(r"OneDrive\Documents\a.txt", "x")]);
        assert_eq!(homes(&["new"]), [home("new", false)]);

        made_by_windows(&dir.join("Copy"), &[Folder::Documents]);
        fill(&dir, &[(r"Copy\Documents\a.txt", "x")]);
        made_by_windows(&dir.join("Zoe"), &Folder::ALL);
        fill(&dir, &[(r"Zoe\Pictures\2024\Summer\a.jpg", "x"), (r"Zoe\Videos\a.mp4", "x")]);
        assert_eq!(homes(&["new"]), [home("Zoe", true), home("Copy", true), home("new", false)]);
        // Someone else's on this PC.
        assert_eq!(homes(&["new", "ZOE"]), [home("Copy", true), home("new", false)]);

        // Under the same name as now there is nothing to pick.
        made_by_windows(&dir.join("new"), &[Folder::Music]);
        fill(&dir, &[(r"new\Music\a.mp3", "x")]);
        assert_eq!(homes(&["new"]), [home("new", true)]);
    }

    #[test]
    fn folders_go_where_they_were_before() {
        let at = |home: &str, folder: Folder| Place { folder, path: Path::new(home).join(folder.name()) };
        let home = home_on(system_letter()).unwrap();
        let home = home.to_str().unwrap();
        let mut offer = Offer {
            places: vec![at(home, Folder::Music), at(home, Folder::Videos)],
            choices: Vec::new(),
            size: 0,
            shared: false,
            missing: None,
        };
        let (letter, label) = (if system_letter() == 'D' { 'E' } else { 'D' }, String::new());
        let old = format!(r"{letter}:\Zoe");
        let choice = Choice { letter, label, free: 0, used: false, home: PathBuf::from(&old), used_before: true };
        let after = vec![at(&old, Folder::Music), at(&old, Folder::Videos)];
        assert_eq!(offer.moves_to(&choice), (offer.places.clone(), after.clone()));
        // What is on that drive already stays where it is.
        offer.places[1] = after[1].clone();
        assert_eq!(offer.moves_to(&choice), (vec![at(home, Folder::Music)], vec![after[0].clone()]));

        // They can move again from there, unlike ones put there by hand.
        assert!(
            is_usual(&at(home, Folder::Music))
                && !is_usual(&Place { folder: Folder::Videos, ..at(home, Folder::Music) })
        );
        assert!(!is_usual(&after[0]) && is_among(&after[0], &after));
        assert!(!is_among(&at(&format!(r"{letter}:\Max"), Folder::Music), &after));
    }

    /// Reads where this PC's folders are and what could be offered. Changes nothing.
    #[test]
    #[ignore = "reads this PC"]
    fn this_pcs_folders() {
        let found = look();
        println!("{found:#?}");
        if let Some(found) = found {
            println!("{} (off the system drive: {})", drives(&found.places), found.is_off_system_drive());
            println!("{:#?}", offer(&found));
            // As after a reinstall, with an account of another name.
            for top in found.drives.iter().copied().map(root) {
                let began = std::time::Instant::now();
                println!("{:?} in {:?}", homes_in(&top, top.join("Zoe"), &[]), began.elapsed());
            }
        }
    }
}
