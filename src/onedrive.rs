//! OneDrive installed for this account, which its own uninstaller removes, as Settings does it. While someone is
//! signed in to it, files may be in it that only it can open, so then the app leaves that to them.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_LocalAppData, FOLDERID_Pictures};

use crate::apps::Outcome;
use crate::system::{self, Hive};
use crate::{applog, changes, sandbox, startup_apps};

/// What the apps call it. Ignore sets it aside under this too.
pub const NAME: &str = "Microsoft OneDrive";

const INSTALLED: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OneDriveSetup.exe";
/// How long its uninstaller gets. It takes a few seconds.
const LIMIT: Duration = Duration::from_mins(3);
/// How long its entry among the installed apps may take to go after that.
const SETTLING: Duration = Duration::from_secs(20);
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
    let programs = system::known_folder(&FOLDERID_LocalAppData)?.join(r"Microsoft\OneDrive");
    program(&command, &programs).filter(|program| program.is_file())
}

/// The program of an uninstall command, if it is OneDrive's own in the folder it is installed to and nothing else
/// that was put there.
fn program(command: &str, programs: &Path) -> Option<PathBuf> {
    let (path, arguments) = command.trim().strip_prefix('"')?.split_once('"')?;
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    let path = PathBuf::from(path);
    let own = Path::new(&lower(&path)).starts_with(lower(programs))
        && path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("OneDriveSetup.exe"))
        && !path.components().any(|part| part == Component::ParentDir);
    (own && arguments.trim().eq_ignore_ascii_case("/uninstall")).then_some(path)
}

/// Whether someone is signed in, or folders of this account are kept in it.
fn in_use() -> bool {
    let folders = [FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Pictures];
    startup_apps::onedrive_signed_in()
        || folders.iter().filter_map(system::known_folder).any(|folder| is_kept_in_onedrive(&folder))
}

/// Whether a folder is in one of OneDrive's, which are called "OneDrive" or, at work, "OneDrive - " and the company.
fn is_kept_in_onedrive(folder: &Path) -> bool {
    folder.components().any(|part| {
        let part = part.as_os_str().to_string_lossy().to_lowercase();
        part == "onedrive" || part.starts_with("onedrive - ")
    })
}

/// Removes OneDrive for this account. Nothing but its own uninstaller touches its files.
pub fn remove() -> Outcome {
    if sandbox::on() {
        sandbox::pretend(PRETENDED, "gone");
        note();
        return Outcome::Removed;
    }
    let Some(uninstaller) = uninstaller() else { return Outcome::AlreadyGone };
    if in_use() {
        return Outcome::NotRemoved("Someone signed in to OneDrive in the meantime, so it stays.".to_owned());
    }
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
                "OneDrive's own uninstaller didn't finish. Try it in Settings > Apps > Installed apps.".to_owned(),
            );
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    note();
    Outcome::Removed
}

fn note() {
    changes::journal().note(
        &format!("Removed {NAME}"),
        "Its own uninstaller removed it for your account. Files in your OneDrive folder stay.",
        "You can install it again from Microsoft's website.",
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_onedrives_own_uninstaller_is_run() {
        let programs = Path::new(r"C:\Users\Someone\AppData\Local\Microsoft\OneDrive");
        let own = r"C:\Users\Someone\AppData\Local\Microsoft\OneDrive\25.1.2.3\OneDriveSetup.exe";
        assert_eq!(program(&format!(r#""{own}"  /uninstall "#), programs), Some(PathBuf::from(own)));
        assert!(program(&format!(r#""{}" /uninstall"#, own.to_uppercase()), programs).is_some());
        for other in [
            own.to_owned(),
            format!("{own} /uninstall"),
            format!(r#""{own}""#),
            format!(r#""{own}" /uninstall /allusers"#),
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
    fn folders_kept_in_onedrive_are_recognized() {
        for kept in [r"C:\Users\Someone\OneDrive\Desktop", r"D:\OneDrive - Company\Documents", r"C:\onedrive"] {
            assert!(is_kept_in_onedrive(Path::new(kept)), "{kept}");
        }
        for own in [r"C:\Users\Someone\Desktop", r"D:\My OneDrive files\Pictures", r"C:\Users\OneDriver\Documents"] {
            assert!(!is_kept_in_onedrive(Path::new(own)), "{own}");
        }
    }
}
