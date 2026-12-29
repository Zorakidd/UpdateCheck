//! OneDrive installed for this account, which its own uninstaller removes, as Settings does it. While someone is
//! signed in to it, files may be in it that only it can open, so then the app leaves that to them.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_LocalAppData, FOLDERID_Pictures, KF_FLAG_DONT_VERIFY,
};

use crate::apps::Outcome;
use crate::system::{self, Hive};
use crate::temp_files::{self, Age};
use crate::{applog, changes, sandbox, setup, startup_apps, state};

/// What the apps call it. Ignore sets it aside under this too.
pub const NAME: &str = "Microsoft OneDrive";

const INSTALLED: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OneDriveSetup.exe";
/// How long its uninstaller gets. It takes a few seconds, but asks for administrator rights first, and Windows waits
/// two minutes for an answer.
const LIMIT: Duration = Duration::from_mins(3);
/// How long its entry among the installed apps may take to go after that.
const SETTLING: Duration = Duration::from_secs(20);
/// Where OneDrive notes for other programs which folder it keeps files in.
const VARIABLES: &str = "Environment";
const VARIABLE: &str = "OneDrive";
/// What a sandbox pretends: "here" while OneDrive is installed.
const PRETENDED: &str = "onedrive";

/// Whether the app can remove it: it is this account's own, and nobody is signed in to it.
pub fn is_removable() -> bool {
    if sandbox::on() {
        return sandbox::pretended(PRETENDED).is_some_and(|state| state == "here");
    }
    uninstaller().is_some() && !in_use()
}

/// OneDrive's own uninstaller, from its entry among the installed apps of this account.
fn uninstaller() -> Option<PathBuf> {
    let command = system::reg_string(Hive::CurrentUser, INSTALLED, "UninstallString")?;
    program(&command, &programs()?).filter(|program| program.is_file())
}

/// Where it is installed for this account.
fn programs() -> Option<PathBuf> {
    Some(system::known_folder(&FOLDERID_LocalAppData)?.join(r"Microsoft\OneDrive"))
}

/// The program of an uninstall command, if it is OneDrive's own in the folder it is installed to and nothing else
/// that was put there. Newer versions add /removeonedrive to it, and older ones, such as the one Windows 10 comes
/// with, leave the quotation marks out.
fn program(command: &str, programs: &Path) -> Option<PathBuf> {
    let command = command.trim();
    let (path, arguments) = match command.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?,
        // A path has no slash, so the first one begins the arguments.
        None => command.split_at(command.find('/')?),
    };
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    let path = PathBuf::from(path.trim_end());
    let own = Path::new(&lower(&path)).starts_with(lower(programs))
        && path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("OneDriveSetup.exe"))
        && !path.components().any(|part| part == Component::ParentDir);
    let arguments = arguments.to_lowercase();
    let arguments: Vec<&str> = arguments.split_whitespace().collect();
    (own && matches!(arguments[..], ["/uninstall"] | ["/uninstall", "/removeonedrive"])).then_some(path)
}

/// The folder it keeps files in, which stays noted after signing out.
fn own_folder() -> Option<PathBuf> {
    system::reg_string(Hive::CurrentUser, VARIABLES, VARIABLE).map(PathBuf::from)
}

/// Whether someone is signed in, files are left in its folder, or folders of this account are kept in it.
fn in_use() -> bool {
    // Where they are set to be, even if that can't be reached right now.
    let folders = [FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Pictures];
    let mut folders = folders.iter().filter_map(|id| system::known_folder_as(id, KF_FLAG_DONT_VERIFY));
    startup_apps::onedrive_signed_in()
        || own_folder().is_some_and(|folder| folder.is_absolute() && holds_files(&folder))
        || folders.any(|folder| is_kept_in_onedrive(&folder))
}

/// Whether a folder is in one of OneDrive's, which are called "OneDrive" or, at work, "OneDrive - " and the company.
pub fn is_kept_in_onedrive(folder: &Path) -> bool {
    folder.components().any(|part| {
        let part = part.as_os_str().to_string_lossy().to_lowercase();
        part == "onedrive" || part.starts_with("onedrive - ")
    })
}

/// Removes OneDrive for this account with its own uninstaller, and then what that leaves.
pub fn remove() -> Outcome {
    if sandbox::on() {
        sandbox::pretend(PRETENDED, "gone");
        note();
        return Outcome::Removed;
    }
    let Some(uninstaller) = uninstaller() else { return Outcome::AlreadyGone };
    if in_use() {
        return Outcome::NotRemoved("OneDrive is in use or has files in its folder, so it stays.".to_owned());
    }
    // Without /removeonedrive, which only takes the sync away and keeps OneDrive's Photos app and 740 MB of files.
    match system::run_hidden(&uninstaller, &["/uninstall"], LIMIT) {
        Ok(output) if output.code == Some(0) => {}
        Ok(output) => applog::warning("onedrive", format!("The uninstaller ended with {:?}", output.code)),
        Err(error) => applog::warning("onedrive", format!("The uninstaller didn't finish: {error}")),
    }
    // It goes on in a copy of itself, as it can't delete the file it runs from.
    let settled = Instant::now() + SETTLING;
    while system::reg_key_exists(Hive::CurrentUser, INSTALLED) {
        if Instant::now() >= settled {
            return Outcome::NotRemoved(
                "OneDrive's own uninstaller didn't finish, maybe because it didn't get administrator rights. Try it \
                 again, or remove OneDrive in Settings > Apps."
                    .to_owned(),
            );
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if let Some((programs, data)) = programs().zip(system::known_folder(&FOLDERID_LocalAppData)) {
        clear_programs(&programs, &data.join("Temp"));
    }
    if own_folder().is_some_and(|folder| clear_folder(&folder)) {
        match system::delete_reg_value(Hive::CurrentUser, VARIABLES, VARIABLE) {
            Ok(()) => setup::announce_variables(),
            Err(error) => applog::warning("onedrive", format!("The variable stays: {error}")),
        }
    }
    note();
    Outcome::Removed
}

/// Deletes what the uninstaller leaves of the program: itself, its logs, and what File Explorer still has loaded.
/// That can't be deleted before the next restart, but it can be moved on the same drive, so it goes to the temporary
/// files beside it, which aren't always where TEMP says.
fn clear_programs(programs: &Path, temp: &Path) {
    let is_folder = fs::symlink_metadata(programs).is_ok_and(|meta| meta.is_dir());
    let Some(inside) = is_folder.then(|| fs::canonicalize(programs).ok()).flatten() else { return };
    let all = SystemTime::now() + Duration::from_hours(24);
    temp_files::walk(programs, &inside, all, Age::Changed, true);
    set_aside(programs, temp, &mut 0);
    if let Err(error) = fs::remove_dir(programs) {
        applog::warning("onedrive", format!("Some of its program folder stays: {error}"));
    }
}

/// Moves the files left in a folder to `temp`, and removes the folders this empties. Links stay. Each gets a number,
/// as two versions leave files of the same name, and one that is loaded can't be replaced.
fn set_aside(folder: &Path, temp: &Path, moved: &mut u32) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            set_aside(&entry.path(), temp, moved);
            let _ = fs::remove_dir(entry.path());
        } else if kind.is_file() {
            *moved += 1;
            let name = format!("OneDrive-{}-{moved}-{}", std::process::id(), entry.file_name().display());
            let _ = fs::rename(entry.path(), temp.join(name));
        }
    }
}

/// The icon of its folder, which its setup puts there.
const ICON: &str = "desktop.ini";

/// Whether there is anything in a folder of OneDrive's but its icon, or no telling, as when its drive isn't there.
pub fn holds_files(folder: &Path) -> bool {
    match fs::read_dir(folder) {
        Ok(entries) => {
            entries.into_iter().any(|entry| entry.map_or(true, |entry| !entry.file_name().eq_ignore_ascii_case(ICON)))
        }
        Err(error) => !state::says_it_is_gone(&error, folder),
    }
}

/// Removes the folder OneDrive kept files in if there are none, and returns whether it is gone.
fn clear_folder(folder: &Path) -> bool {
    if !folder.is_absolute() || !is_kept_in_onedrive(folder) {
        return false;
    }
    match fs::symlink_metadata(folder) {
        Ok(meta) if meta.is_dir() && !holds_files(folder) => {
            let _ = fs::remove_file(folder.join(ICON));
            // File Explorer goes by this mark to look for the icon, and Windows deletes no folder that has it.
            let mut permissions = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false, reason = "Windows has no other permission bits to widen")]
            permissions.set_readonly(false);
            // Only an empty one goes, whatever came in the meantime.
            match fs::set_permissions(folder, permissions).and_then(|()| fs::remove_dir(folder)) {
                Ok(()) => true,
                Err(error) => {
                    applog::warning("onedrive", format!("Its empty folder stays: {error}"));
                    false
                }
            }
        }
        Ok(_) => false,
        Err(error) => state::says_it_is_gone(&error, folder),
    }
}

fn note() {
    changes::journal().note(
        &format!("Removed {NAME}"),
        "Its own uninstaller removed it for your account, with the Photos app newer versions bring along. Files in your \
         OneDrive folder stay.",
        "You can install it again from Microsoft's website.",
    );
}

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryExW;

    use super::*;
    use crate::temp_files::tests::file;

    #[test]
    fn only_onedrives_own_uninstaller_is_run() {
        let programs = Path::new(r"C:\Users\Someone\AppData\Local\Microsoft\OneDrive");
        let own = r"C:\Users\Someone\AppData\Local\Microsoft\OneDrive\25.1.2.3\OneDriveSetup.exe";
        let run = |arguments: &str| program(&format!(r#""{own}"{arguments}"#), programs);
        assert_eq!(run("  /uninstall "), Some(PathBuf::from(own)));
        assert_eq!(run("  /uninstall  /removeonedrive "), Some(PathBuf::from(own)));
        assert!(program(&format!(r#""{}" /uninstall"#, own.to_uppercase()), programs).is_some());
        assert_eq!(program(&format!("{own}  /uninstall "), programs), Some(PathBuf::from(own)));
        let spaced = r"C:\Users\Some One\AppData\Local\Microsoft\OneDrive";
        let own_there = format!(r"{spaced}\21.220.1024.0005\OneDriveSetup.exe");
        let run = program(&format!("{own_there}  /uninstall "), Path::new(spaced));
        assert_eq!(run, Some(PathBuf::from(own_there)));
        for other in [
            own.to_owned(),
            format!("{own} /uninstall /allusers"),
            format!("{own} --help /uninstall"),
            r"C:\Program Files\Microsoft OneDrive\25.1.2.3\OneDriveSetup.exe /uninstall".to_owned(),
            r"C:\Users\Someone\AppData\Local\Microsoft\OneDrive\..\Temp\OneDriveSetup.exe /uninstall".to_owned(),
            r"C:\Users\Someone\AppData\Local\Microsoft\OneDrive\25.1.2.3\Other.exe /uninstall".to_owned(),
            "/uninstall".to_owned(),
            format!(r#""{own}""#),
            format!(r#""{own}" /uninstall /allusers"#),
            format!(r#""{own}" /removeonedrive"#),
            r#""C:\Program Files\Microsoft OneDrive\25.1.2.3\OneDriveSetup.exe" /uninstall"#.to_owned(),
            r#""C:\Users\Someone\AppData\Local\Microsoft\OneDriveX\OneDriveSetup.exe" /uninstall"#.to_owned(),
            r#""C:\Users\Someone\AppData\Local\Microsoft\OneDrive\..\Temp\OneDriveSetup.exe" /uninstall"#.to_owned(),
            r#""C:\Users\Someone\AppData\Local\Microsoft\OneDrive\25.1.2.3\Other.exe" /uninstall"#.to_owned(),
            String::new(),
        ] {
            assert_eq!(program(&other, programs), None, "{other}");
        }
    }

    #[test]
    fn what_the_uninstaller_leaves_goes() {
        let root = std::env::temp_dir().join(format!("update-check-test-onedrive-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (programs, temp) = (root.join("programs"), root.join("temp"));
        fs::create_dir_all(&temp).unwrap();
        file(&programs.join(r"26.1\OneDriveSetup.exe"), 10, Duration::ZERO);
        file(&programs.join(r"setup\logs\Uninstall.log"), 10, Duration::ZERO);
        // As File Explorer has them loaded, which lets others move but not delete them: one of each version.
        let loaded = ["25.1", "26.1"].map(|version| {
            let library = programs.join(version).join("FileSyncShell64.dll");
            file(&library, 10, Duration::ZERO);
            fs::copy(system::system32("version.dll"), &library).unwrap();
            let path: Vec<u16> = library.as_os_str().encode_wide().chain([0]).collect();
            // SAFETY: The path ends with a zero, and the library is Windows' own.
            let loaded = unsafe { LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), 0) };
            assert!(!loaded.is_null());
            assert!(fs::remove_file(&library).is_err());
            loaded
        });
        clear_programs(&programs, &temp);
        assert!(!programs.exists());
        let moved: Vec<_> = fs::read_dir(&temp).unwrap().flatten().map(|entry| entry.file_name()).collect();
        assert_eq!(moved.len(), 2);
        assert!(moved.iter().all(|name| name.to_string_lossy().ends_with("-FileSyncShell64.dll")));
        for library in loaded {
            // SAFETY: Loaded above, and nothing from it is used.
            unsafe { FreeLibrary(library) };
        }
        // Nothing there any more.
        clear_programs(&programs, &temp);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_onedrive_folder_goes_only_without_files() {
        let root = std::env::temp_dir().join(format!("update-check-test-onedrive-folder-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let folder = root.join("OneDrive");
        file(&folder.join("desktop.ini"), 10, Duration::ZERO);
        file(&folder.join("Letter.docx"), 10, Duration::ZERO);
        assert!(!clear_folder(&folder));
        assert!(folder.join("desktop.ini").exists() && folder.join("Letter.docx").exists());
        fs::remove_file(folder.join("Letter.docx")).unwrap();
        fs::create_dir(folder.join("Pictures")).unwrap();
        assert!(!clear_folder(&folder), "a folder in it counts as well");
        fs::remove_dir(folder.join("Pictures")).unwrap();
        // As File Explorer marks a folder with an icon of its own.
        let mut marked = fs::metadata(&folder).unwrap().permissions();
        marked.set_readonly(true);
        fs::set_permissions(&folder, marked).unwrap();
        assert!(clear_folder(&folder));
        assert!(!folder.exists());
        assert!(clear_folder(&folder), "it is gone already");
        // A folder the variable shouldn't name.
        let other = root.join("Other");
        fs::create_dir(&other).unwrap();
        assert!(!clear_folder(&other) && !clear_folder(Path::new("OneDrive")));
        assert!(other.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_onedrive_folder_on_a_missing_drive_may_hold_files() {
        let gone = std::env::temp_dir().join("update-check-test-no-such-folder").join("OneDrive");
        assert!(!holds_files(&gone) && clear_folder(&gone));
        let away = state::tests::missing_drive().join("Someone").join("OneDrive");
        assert!(holds_files(&away) && !clear_folder(&away));
    }

    #[test]
    fn folders_kept_in_onedrive_are_recognized() {
        for kept in [r"C:\Users\Someone\OneDrive\Desktop", r"D:\OneDrive - Company\Documents", r"C:\onedrive"] {
            assert!(is_kept_in_onedrive(Path::new(kept)), "{kept}");
        }
        for own in [r"C:\Users\Someone\Desktop", r"D:\My OneDrive files\Pictures", r"C:\Users\OneDriver\Documents"] {
            assert!(!is_kept_in_onedrive(Path::new(own)), "{own}");
        }
    }
}
