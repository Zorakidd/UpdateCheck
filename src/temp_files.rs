//! The temporary files Free up space offers to delete: those in the account's temp folder that nothing has
//! changed or opened for a day. Files an app still holds open can't be deleted and are left, and so are links,
//! which may lead out of the folder.

use std::fs::{self, Metadata};
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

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
    folder().map_or(0, |folder| walk(&folder, SystemTime::now() - IN_USE_FOR, false).found)
}

/// Deletes the temporary files old enough to, and the folders they leave empty.
pub fn delete() -> Tally {
    folder().map_or_else(Tally::default, |folder| walk(&folder, SystemTime::now() - IN_USE_FOR, true))
}

/// Counts the files under `root` last changed or opened before `cutoff`, and deletes them with `delete`. It
/// keeps `root` itself, and doesn't go into links.
fn walk(root: &Path, cutoff: SystemTime, delete: bool) -> Tally {
    let mut tally = Tally::default();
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
            } else if [meta.created(), meta.modified(), meta.accessed()].iter().all(|time| before(time, cutoff)) {
                tally.found += meta.len();
                if delete && remove_file(&entry.path(), &meta).is_ok() {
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
                let _ = fs::remove_dir(folder);
            }
        }
    }
    tally
}

/// Whether a time is known, and before `cutoff`.
fn before(time: &io::Result<SystemTime>, cutoff: SystemTime) -> bool {
    time.as_ref().is_ok_and(|time| *time < cutoff)
}

/// Deletes a file, read-only too, as Storage Sense does. One that can't be deleted stays read-only.
fn remove_file(path: &Path, meta: &Metadata) -> io::Result<()> {
    let read_only = meta.permissions();
    if !read_only.readonly() {
        return fs::remove_file(path);
    }
    let mut writable = read_only.clone();
    #[allow(clippy::permissions_set_readonly_false, reason = "Windows has no other permission bits to widen")]
    writable.set_readonly(false);
    fs::set_permissions(path, writable)?;
    fs::remove_file(path).inspect_err(|_| {
        let _ = fs::set_permissions(path, read_only);
    })
}

#[cfg(test)]
mod tests {
    use std::fs::{File, FileTimes};
    use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};

    use super::*;

    /// A file of `len` bytes last changed, opened and created `age` ago.
    fn file(path: &Path, len: usize, age: Duration) {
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
        assert_eq!(walk(&root, cutoff, false), Tally { found: 1128, deleted: 0 });
        // As an app holds a file open: others may read it, not delete it.
        let held = File::options().read(true).share_mode(FILE_SHARE_READ).open(&open).unwrap();
        let tally = walk(&root, cutoff, true);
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

    /// A junction, for when making a symbolic link needs Developer Mode.
    fn junction(target: &Path, link: &Path) -> io::Result<()> {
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
        assert!(folder().is_some());
    }

    /// How much this PC has to delete, without deleting it.
    #[test]
    #[ignore = "reads this PC's temp folder"]
    fn print_this_pc() {
        println!("{:?}: {}", folder(), crate::system::size(size()));
    }
}
