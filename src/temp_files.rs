//! The temporary files Free up space offers to delete: those in the account's temp folder that nothing has
//! changed for a day, or opened, where Windows keeps track of that. Files an app still holds open can't be deleted
//! and are left, and so are links, which may lead out of the folder.

use std::fs::{self, File};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use windows_sys::Win32::Foundation::{ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FileDispositionInfo, FileDispositionInfoEx,
    SetFileInformationByHandle, VOLUME_NAME_DOS,
};

/// Files this new may belong to an installer that is still running, or one waiting for a restart, even when
/// nothing holds them open.
const IN_USE_FOR: Duration = Duration::from_secs(24 * 60 * 60);
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// What a look at the temp folder found, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// The files old enough to delete.
    pub found: u64,
    /// Those of them deleted.
    pub deleted: u64,
}

impl Tally {
    /// What was found and couldn't be deleted, mostly as an app still had it open.
    pub fn left(self) -> u64 {
        self.found - self.deleted
    }
}

/// The account's temp folder, from TMP or TEMP.
fn folder() -> Option<PathBuf> {
    temp_folder(std::env::temp_dir())
}

/// `folder` if it is a temp folder: one named Temp or Tmp, or one inside it, as when each signed-in session
/// has a folder of its own. TEMP set to a drive, or to a folder of the user's, leaves nothing to delete.
fn temp_folder(folder: PathBuf) -> Option<PathBuf> {
    let named = |path: &Path| {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        name.eq_ignore_ascii_case("temp") || name.eq_ignore_ascii_case("tmp")
    };
    (named(&folder) || folder.parent().is_some_and(named)).then_some(folder)
}

/// The size of the temporary files old enough to delete.
pub fn size() -> u64 {
    clean(folder(), SystemTime::now() - IN_USE_FOR, false).found
}

/// Deletes the temporary files old enough to, and the folders they leave empty.
pub fn delete() -> Tally {
    clean(folder(), SystemTime::now() - IN_USE_FOR, true)
}

/// Counts or deletes in a temp folder. One that is itself a link may lead anywhere, so where it leads must be a
/// temp folder too.
fn clean(folder: Option<PathBuf>, cutoff: SystemTime, delete: bool) -> Tally {
    let Some(folder) = folder else { return Tally::default() };
    let Some(inside) = fs::canonicalize(&folder).ok().and_then(temp_folder) else { return Tally::default() };
    walk(&folder, &inside, cutoff, Age::Used, delete)
}

/// What makes a file recent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Age {
    /// Changing or opening it.
    Used,
    /// Only changing it. A virus scan opens every file, and many PCs don't note down when a file was opened.
    Changed,
}

/// Counts the files under `root` last used or changed before `cutoff`, and deletes them with `delete`. It
/// keeps `root` itself, and doesn't go into links. `inside` is where the folder really is, which a file must
/// still be in when it is deleted.
pub fn walk(root: &Path, inside: &Path, cutoff: SystemTime, age: Age, delete: bool) -> Tally {
    let mut tally = Tally::default();
    let removed = |path: &Path| delete_inside(inside, path).is_ok();
    // Folders in the order they were found, each before the ones inside it, and whether it is old enough to go
    // once empty. A list rather than recursion, since folders can nest deeper than a thread's stack goes.
    let mut folders: Vec<(PathBuf, bool)> = vec![(root.to_owned(), false)];
    let mut next = 0;
    while let Some((folder, _)) = folders.get(next) {
        let Ok(entries) = fs::read_dir(folder) else {
            next += 1;
            continue;
        };
        let mut found = Vec::new();
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                continue;
            }
            if meta.is_dir() {
                // Listing a folder may count as opening it, so only its creation and changes say how old it is.
                found.push((entry.path(), [meta.created(), meta.modified()].iter().all(|time| before(time, cutoff))));
            } else if before(&meta.created(), cutoff)
                && before(&meta.modified(), cutoff)
                && (age == Age::Changed || before(&meta.accessed(), cutoff))
            {
                tally.found += meta.len();
                if delete && removed(&entry.path()) {
                    tally.deleted += meta.len();
                }
            }
        }
        folders.extend(found);
        next += 1;
    }
    if delete {
        // The ones inside first. A folder still holding a file isn't removed.
        for (folder, old) in folders.iter().rev() {
            if *old {
                removed(folder);
            }
        }
    }
    tally
}

/// Whether a time is known, and before `cutoff`.
fn before(time: &io::Result<SystemTime>, cutoff: SystemTime) -> bool {
    time.as_ref().is_ok_and(|time| *time < cutoff)
}

/// Deletes a file, read-only too, as Storage Sense does, or a folder if it is empty, as long as it is still in
/// `inside` and no link once it is open. A folder on the way may have become a link since it was looked at, and
/// the path would follow it out of the temp folder; what is open is what gets deleted. On a drive that only
/// knows the older way to delete, a read-only file stays. So does what any program has open, even one that would
/// let others delete it: it still needs the file.
fn delete_inside(inside: &Path, path: &Path) -> io::Result<()> {
    let file = File::options()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(0)
        // The link itself rather than where it leads, and a folder as well as a file.
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("a link"));
    }
    // In the form `fs::canonicalize` gives, as `inside` is.
    if !crate::system::final_path(&file, VOLUME_NAME_DOS)?.starts_with(inside) {
        return Err(io::Error::other("no longer in the temp folder"));
    }
    let handle = file.as_raw_handle();
    let flags = FILE_DISPOSITION_FLAG_DELETE
        | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
        | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE;
    let info = FILE_DISPOSITION_INFO_EX { Flags: flags };
    let size = size_of::<FILE_DISPOSITION_INFO_EX>() as u32;
    // SAFETY: `handle` belongs to `file`, which is open with DELETE access until the end of the function, and `size`
    // is that of the struct the class wants, which `info` is.
    if unsafe { SetFileInformationByHandle(handle, FileDispositionInfoEx, (&raw const info).cast(), size) } != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    // FAT drives, and Windows before 10 version 1809, know only the older way.
    let older = [ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, ERROR_INVALID_FUNCTION];
    if !error.raw_os_error().is_some_and(|code| older.contains(&(code as u32))) {
        return Err(error);
    }
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    let size = size_of::<FILE_DISPOSITION_INFO>() as u32;
    // SAFETY: As above, with the older struct and its own size.
    match unsafe { SetFileInformationByHandle(handle, FileDispositionInfo, (&raw const info).cast(), size) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(test)]
pub mod tests {
    use std::fs::{File, FileTimes};
    use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};

    use super::*;

    /// A file of `len` bytes last changed, opened and created `age` ago.
    pub fn file(path: &Path, len: usize, age: Duration) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'x'; len]).unwrap();
        set_age(path, age);
    }

    fn set_read_only(path: &Path, read_only: bool) {
        let mut permissions = fs::metadata(path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false, reason = "Windows has no other permission bits to widen")]
        permissions.set_readonly(read_only);
        fs::set_permissions(path, permissions).unwrap();
    }

    fn set_age(path: &Path, age: Duration) {
        let time = SystemTime::now() - age;
        let times = FileTimes::new().set_accessed(time).set_modified(time).set_created(time);
        let options = if path.is_dir() { open_folder(path) } else { File::options().write(true).open(path) };
        options.unwrap().set_times(times).unwrap();
    }

    const FILE_SHARE_READ: u32 = 1;

    fn open_folder(path: &Path) -> io::Result<File> {
        // FILE_FLAG_BACKUP_SEMANTICS opens a folder.
        File::options().write(true).custom_flags(0x0200_0000).open(path)
    }

    #[test]
    fn only_old_files_go_and_links_are_left() {
        let root = std::env::temp_dir().join(format!("update-check-test-temp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let day = Duration::from_secs(24 * 60 * 60);
        file(&root.join("old.tmp"), 100, 3 * day);
        file(&root.join("new.tmp"), 10, Duration::ZERO);
        file(&root.join("setup").join("old.cab"), 1000, 3 * day);
        file(&root.join("running").join("old.dll"), 5, 3 * day);
        file(&root.join("running").join("new.log"), 1, Duration::ZERO);
        // Read-only too, which it must stay as it can't be deleted.
        let open = root.join("open.tmp");
        file(&open, 20, 3 * day);
        set_read_only(&open, true);
        let read_only = root.join("read-only.tmp");
        file(&read_only, 3, 3 * day);
        set_read_only(&read_only, true);
        // A link to a folder outside, whose file must stay.
        let outside = root.with_extension("outside");
        file(&outside.join("keep.txt"), 7, 3 * day);
        std::os::windows::fs::symlink_dir(&outside, root.join("link"))
            .or_else(|_| junction(&outside, &root.join("link")))
            .unwrap();
        for folder in ["setup", "running"] {
            set_age(&root.join(folder), 3 * day);
        }

        let cutoff = SystemTime::now() - IN_USE_FOR;
        assert_eq!(clean(Some(root.clone()), cutoff, false), Tally { found: 1128, deleted: 0 });
        // As an app holds a file open: others may read it, not delete it.
        let held = File::options().read(true).share_mode(FILE_SHARE_READ).open(&open).unwrap();
        let tally = clean(Some(root.clone()), cutoff, true);
        drop(held);
        assert_eq!(tally, Tally { found: 1128, deleted: 1108 });
        assert_eq!(tally.left(), 20);

        let mut left: Vec<String> = Vec::new();
        for entry in fs::read_dir(&root).unwrap().flatten() {
            left.push(entry.file_name().to_string_lossy().into_owned());
        }
        left.sort();
        assert_eq!(left, ["link", "new.tmp", "open.tmp", "running"]);
        assert!(root.join("running").join("new.log").exists());
        assert!(!root.join("running").join("old.dll").exists());
        assert!(outside.join("keep.txt").exists());
        assert!(fs::metadata(&open).unwrap().permissions().readonly());
        assert!(root.exists());

        set_read_only(&open, false);

        fs::remove_dir(root.join("link")).unwrap();
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn what_a_program_has_open_stays() {
        let dir = crate::state::tests::temp_dir("temp-files-open");
        let path = dir.join("open.tmp");
        file(&path, 3, Duration::from_secs(60));
        let inside = fs::canonicalize(&*dir).unwrap();
        // Read, write and delete: whoever opened it wouldn't mind.
        let open = File::options().read(true).share_mode(7).open(&path).unwrap();
        assert!(delete_inside(&inside, &path).is_err());
        assert!(path.exists());
        drop(open);
        delete_inside(&inside, &path).unwrap();
        assert!(!path.exists());
    }

    /// A folder that became a link after the walk looked into it leads no deletion out of the temp folder.
    #[test]
    fn nothing_is_deleted_through_a_folder_that_became_a_link() {
        let root = std::env::temp_dir().join(format!("update-check-test-temp-swap-{}", std::process::id()));
        let outside = root.with_extension("outside");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
        let day = Duration::from_secs(24 * 60 * 60);
        file(&outside.join("keep.txt"), 7, 3 * day);
        fs::create_dir_all(outside.join("empty")).unwrap();
        file(&root.join("old.tmp"), 1, 3 * day);
        fs::create_dir_all(root.join("empty")).unwrap();
        // What the walk found in "folder" while it was a folder, deleted once it is a link.
        std::os::windows::fs::symlink_dir(&outside, root.join("folder"))
            .or_else(|_| junction(&outside, &root.join("folder")))
            .unwrap();
        let inside = fs::canonicalize(&root).unwrap();

        assert!(delete_inside(&inside, &root.join("folder").join("keep.txt")).is_err());
        assert!(delete_inside(&inside, &root.join("folder").join("empty")).is_err());
        assert!(delete_inside(&inside, &root.join("folder")).is_err());
        assert!(outside.join("keep.txt").exists());
        assert!(outside.join("empty").exists());
        assert!(fs::symlink_metadata(root.join("folder")).is_ok());
        // What is still inside goes.
        delete_inside(&inside, &root.join("old.tmp")).unwrap();
        delete_inside(&inside, &root.join("empty")).unwrap();
        assert!(!root.join("old.tmp").exists());
        assert!(!root.join("empty").exists());

        fs::remove_dir(root.join("folder")).unwrap();
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }

    /// A junction, for when making a symbolic link needs Developer Mode.
    pub fn junction(target: &Path, link: &Path) -> io::Result<()> {
        let status = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/j"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()?;
        if status.success() { Ok(()) } else { Err(io::Error::other("mklink /j failed")) }
    }

    #[test]
    fn only_a_temp_folder_is_cleaned() {
        let cleaned = |path: &str| temp_folder(PathBuf::from(path)).is_some();
        assert!(cleaned(r"C:\Users\someone\AppData\Local\Temp\"));
        assert!(cleaned(r"C:\Users\someone\AppData\Local\Temp\2"));
        assert!(cleaned(r"D:\TMP"));
        assert!(!cleaned(r"D:\"));
        assert!(!cleaned(r"C:\Users\someone"));
        assert!(!cleaned(r"C:\Temp\setup\files"));
        assert!(fs::canonicalize(folder().unwrap()).ok().and_then(temp_folder).is_some());
    }

    /// A temp folder that is a link counts only if it leads to a temp folder, as when Temp was moved to
    /// another drive.
    #[test]
    fn a_temp_folder_that_is_a_link_is_followed_only_to_a_temp_folder() {
        let test = std::env::temp_dir().join(format!("update-check-test-temp-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&test);
        let day = Duration::from_secs(24 * 60 * 60);
        let outside = test.join("documents");
        let moved = test.join("elsewhere").join("Temp");
        file(&outside.join("keep.txt"), 7, 3 * day);
        file(&moved.join("old.tmp"), 5, 3 * day);
        fs::create_dir_all(test.join("Temp")).unwrap();
        let (to_outside, to_moved) = (test.join("Temp").join("1"), test.join("Temp").join("2"));
        junction(&outside, &to_outside).unwrap();
        junction(&moved, &to_moved).unwrap();
        // Both pass by their name.
        assert!(temp_folder(to_outside.clone()).is_some() && temp_folder(to_moved.clone()).is_some());

        let cutoff = SystemTime::now() - IN_USE_FOR;
        assert_eq!(clean(Some(to_outside.clone()), cutoff, false), Tally::default());
        assert_eq!(clean(Some(to_outside.clone()), cutoff, true), Tally::default());
        assert!(outside.join("keep.txt").exists());
        assert_eq!(clean(Some(to_moved.clone()), cutoff, true), Tally { found: 5, deleted: 5 });
        assert!(!moved.join("old.tmp").exists());

        fs::remove_dir(&to_outside).unwrap();
        fs::remove_dir(&to_moved).unwrap();
        fs::remove_dir_all(&test).unwrap();
    }

    /// How much this PC has to delete, without deleting it.
    #[test]
    #[ignore = "reads this PC's temp folder"]
    fn print_this_pc() {
        println!("{:?}: {}", folder(), crate::system::size(size()));
    }
}
