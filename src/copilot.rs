//! Microsoft's Copilot app, which the Microsoft 365 (Office) app has turned into. Windows lists it as a package, but
//! that only gives a normal program its name: removing the package alone leaves the program behind, with nothing in
//! Start that opens it. The program's own uninstaller takes both away, for every account and for new ones.

use std::path::{Component, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use windows_sys::Win32::UI::Shell::FOLDERID_ProgramFilesX86;

use crate::apps::Outcome;
use crate::system::{self, Hive};
use crate::{applog, changes, machine, sandbox};

pub const NAME: &str = "Copilot";
pub const NOTE: &str = "Microsoft's AI assistant, once the Microsoft 365 (Office) app. Installed Office apps stay.";
/// The package that gives it its name.
pub const PACKAGE: &str = "Microsoft.MicrosoftOfficeHub";
/// What Ignore sets it aside under.
pub const KEY: &str = "Microsoft Copilot";

/// The lists of installed programs, of 32-bit and of 64-bit ones.
const LISTS: [&str; 2] = [
    r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
];
/// Its entry there, with its own uninstaller. A Copilot from Microsoft's MSI has only the MSI's, or none at all: the
/// MSI can end with an error and yet leave all of Copilot on the PC.
const ENTRIES: [&str; 2] = [
    r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Microsoft Copilot",
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Microsoft Copilot",
];
/// Where its updater keeps the version that is installed, whichever way Copilot came.
const UPDATER: &str = r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{C50565E9-CCCF-44B4-BA15-5AC5C6569197}";
/// What its uninstaller is given where no entry says it. Its own entry says the same.
const UNLISTED: [&str; 5] = ["--uninstall", "--mscopilot", "--channel=stable", "--system-level", "--verbose-logging"];
/// How long its entry may take to go once its uninstaller has ended.
const SETTLING: Duration = Duration::from_secs(20);
/// What its uninstaller ends with once it is gone, and if the last files only go when the PC restarts.
const GONE: i64 = 19;
const RESTART: i64 = 29;
/// What a sandbox pretends: "here" while it is installed, and "msi" if it came from Microsoft's MSI.
const PRETENDED: &str = "copilot";

/// Its own uninstaller, and what that is to be given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uninstaller {
    program: PathBuf,
    arguments: Vec<String>,
}

impl Uninstaller {
    /// From the command of its entry, if that is Copilot's own in one of these folders, where only an administrator
    /// puts anything.
    fn new(command: &str, folders: &[PathBuf]) -> Option<Uninstaller> {
        let (program, arguments) = command.trim().strip_prefix('"')?.split_once('"')?;
        let lower = PathBuf::from(program.to_lowercase());
        let own = folders.iter().any(|folder| lower.starts_with(folder.to_string_lossy().to_lowercase()))
            && lower.file_name().is_some_and(|name| name.to_string_lossy().ends_with("setup.exe"))
            && !lower.components().any(|part| part == Component::ParentDir);
        let arguments: Vec<String> = arguments.split_whitespace().map(str::to_owned).collect();
        // The same program also installs it.
        let removes = arguments.iter().any(|argument| argument == "--uninstall")
            && arguments.iter().all(|argument| argument.starts_with("--") && !argument.contains('"'));
        (own && removes).then(|| Uninstaller { program: PathBuf::from(program), arguments })
    }

    /// The one that lies with the program of this version, for a Copilot that nothing lists.
    fn unlisted(version: &str, folders: &[PathBuf]) -> Option<Uninstaller> {
        let inside = format!(r"Application\{version}\Installer\copilot_setup.exe");
        let program = folders.iter().map(|folder| folder.join(&inside)).find(|program| program.is_file())?;
        Some(Uninstaller { program, arguments: UNLISTED.map(str::to_owned).to_vec() })
    }

    /// The call that runs it as administrator.
    pub fn call(&self) -> Value {
        machine::uninstaller(&self.program, &self.arguments)
    }
}

/// Whether the program is installed, even if this account no longer has the package.
pub fn is_installed() -> bool {
    has_entry() || is_kept_updated()
}

/// Whether it is among the installed programs with its own uninstaller.
fn has_entry() -> bool {
    if sandbox::on() {
        return is_pretended("here");
    }
    ENTRIES.iter().any(|key| system::reg_key_exists(Hive::LocalMachine, key))
}

/// Whether its updater looks after it and its program is there. A clean-up script may leave the updater's note behind.
fn is_kept_updated() -> bool {
    if sandbox::on() {
        return is_pretended("msi");
    }
    version().is_some() && folders().iter().any(|folder| folder.join("Application").is_dir())
}

/// The version its updater has noted.
fn version() -> Option<String> {
    system::reg_string(Hive::LocalMachine, UPDATER, "pv").filter(|version| is_version(version))
}

/// Whether an updater's note says that something is installed. Microsoft tells it that way for WebView2, which the same
/// updater looks after. It becomes part of a path, so nothing but a version counts.
fn is_version(text: &str) -> bool {
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    text != "0.0.0.0" && text.split('.').all(is_number)
}

/// Where its program can be. Only an administrator puts anything there.
fn folders() -> Vec<PathBuf> {
    let programs = [system::known_folder(&FOLDERID_ProgramFilesX86), Some(system::program_files_dir())];
    programs.into_iter().flatten().map(|programs| programs.join(r"Microsoft\Copilot")).collect()
}

/// The folder some of its program is still in, although it is no longer installed.
fn left_in() -> Option<PathBuf> {
    if sandbox::on() {
        return None;
    }
    let has_version = |folder: &PathBuf| {
        std::fs::read_dir(folder.join("Application"))
            .is_ok_and(|entries| entries.flatten().any(|entry| entry.file_name().to_str().is_some_and(is_version)))
    };
    folders().into_iter().find(has_version)
}

/// Whether it is in Settings > Apps, where it could be removed too.
pub fn is_listed() -> bool {
    has_entry() || is_listed_by_msi()
}

/// Whether Windows Installer lists it, under a code of its own, and so is what removes it.
fn is_listed_by_msi() -> bool {
    if sandbox::on() {
        return is_pretended("msi");
    }
    LISTS.iter().any(|list| {
        system::reg_subkeys(Hive::LocalMachine, list).iter().filter(|code| code.starts_with('{')).any(|code| {
            system::reg_string(Hive::LocalMachine, &format!(r"{list}\{code}"), "DisplayName")
                .is_some_and(|name| matches!(name.trim(), "Copilot" | "Microsoft Copilot"))
        })
    })
}

fn is_pretended(state: &str) -> bool {
    sandbox::pretended(PRETENDED).is_some_and(|pretended| pretended == state)
}

/// Its own uninstaller. None if it isn't installed, if Windows Installer is to remove it, or if its entry names anything
/// else, which is left to Settings.
pub fn uninstaller() -> Option<Uninstaller> {
    if sandbox::on() {
        let program = PathBuf::from("copilot_setup.exe");
        return has_entry().then(|| Uninstaller { program, arguments: vec!["--uninstall".to_owned()] });
    }
    let folders = folders();
    if has_entry() {
        return ENTRIES.iter().find_map(|key| {
            let command = system::reg_string(Hive::LocalMachine, key, "UninstallString")?;
            Uninstaller::new(&command, &folders).filter(|own| own.program.is_file())
        });
    }
    let version = version().filter(|_| !is_listed_by_msi())?;
    Uninstaller::unlisted(&version, &folders)
}

/// What to say when there turns out to be no uninstaller to run.
pub fn without_uninstaller() -> Outcome {
    if !is_installed() {
        return Outcome::AlreadyGone;
    }
    let elsewhere = if is_listed() { " Try Settings > Apps." } else { "" };
    Outcome::NotRemoved(format!("Its own uninstaller is missing.{elsewhere}"))
}

/// In a sandbox, takes it off the installed programs. Returns what its uninstaller would end with.
pub fn pretend_removed() -> i64 {
    sandbox::pretend(PRETENDED, "gone");
    GONE
}

/// What came of running its uninstaller, from the code that ended with. Without one, `unfinished` says why.
pub fn outcome(code: Option<i64>, unfinished: &str) -> Outcome {
    outcome_while(is_installed, left_in, is_listed, code, unfinished, SETTLING)
}

/// The same, going by whether it is still `installed`. That counts more than the code: the entry goes a moment after
/// the uninstaller has ended. The code counts for what it is `left_in`, as nothing else then leads there anymore.
fn outcome_while(
    installed: impl Fn() -> bool,
    left_in: impl Fn() -> Option<PathBuf>,
    listed: impl Fn() -> bool,
    code: Option<i64>,
    unfinished: &str,
    settling: Duration,
) -> Outcome {
    if code == Some(RESTART) {
        return Outcome::RemovedAtRestart;
    }
    let until = Instant::now() + settling;
    while installed() {
        let Some(code) = code else { return Outcome::NotRemoved(unfinished.to_owned()) };
        if Instant::now() >= until {
            applog::warning("copilot", format!("Still installed after its uninstaller ended with {code}"));
            let next = match listed() {
                true => "Try it again, or remove Copilot in Settings > Apps.",
                false => "Restart the PC, then try it again.",
            };
            return Outcome::NotRemoved(format!("Copilot's own uninstaller didn't finish. {next}"));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let Some(code) = code.filter(|code| *code != GONE) else { return Outcome::Removed };
    let Some(folder) = left_in() else { return Outcome::Removed };
    applog::warning("copilot", format!("Left files in {} as its uninstaller ended with {code}", folder.display()));
    Outcome::NotRemoved(format!(
        "Part of it was removed. Some of its files were still in use. Restart the PC, then delete {}.",
        folder.display()
    ))
}

/// Notes in the list of changes that it is gone, which nothing there brings back.
pub fn note(no_store: bool) {
    let lasting = match no_store {
        true => "This PC had no Microsoft Store to install it again from.",
        false => "You can install it again from the Microsoft Store.",
    };
    let detail = "Its own uninstaller removed it for every account on this PC.";
    changes::journal().note(&format!("Removed {NAME}"), detail, lasting);
}

#[cfg(test)]
pub mod tests {
    use std::cell::Cell;

    use serde_json::json;

    use super::*;

    const PROGRAM: &str =
        r"C:\Program Files (x86)\Microsoft\Copilot\Application\159.0.4402.55\Installer\copilot_setup.exe";
    const ARGUMENTS: &str = "--uninstall --mscopilot --channel=stable --system-level --verbose-logging";

    fn found(command: &str) -> Option<Uninstaller> {
        let folders = [r"C:\Program Files (x86)\Microsoft\Copilot", r"C:\Program Files\Microsoft\Copilot"];
        Uninstaller::new(command, &folders.map(PathBuf::from))
    }

    pub fn own() -> Uninstaller {
        found(&format!("\"{PROGRAM}\" {ARGUMENTS}")).unwrap()
    }

    #[test]
    fn its_uninstaller_gets_what_it_is_registered_with() {
        let mut with = vec![PROGRAM];
        with.extend(ARGUMENTS.split(' '));
        assert_eq!(own().call(), json!({ "do": "U", "with": with }));
        // Windows doesn't mind how a path is written.
        assert!(found(&format!(" \"{}\"  --uninstall ", PROGRAM.to_uppercase())).is_some());
        assert!(found(r#""C:\Program Files\Microsoft\Copilot\Application\setup.exe" --uninstall"#).is_some());
    }

    #[test]
    fn only_its_own_uninstaller_is_run() {
        for command in [
            String::new(),
            PROGRAM.to_owned(),
            format!("{PROGRAM} {ARGUMENTS}"),
            format!("\"{PROGRAM}\""),
            // This would install it.
            format!("\"{PROGRAM}\" --mscopilot --system-level"),
            format!("\"{PROGRAM}\" --uninstall & calc.exe"),
            format!("\"{PROGRAM}\" --uninstall --log=\"C:\\some where\""),
            r#""C:\Program Files (x86)\Microsoft\Copilot\Application\copilot.exe" --uninstall"#.to_owned(),
            r#""C:\Program Files (x86)\Microsoft\CopilotX\copilot_setup.exe" --uninstall"#.to_owned(),
            r#""C:\Program Files (x86)\Microsoft\Copilot\..\Edge\setup.exe" --uninstall"#.to_owned(),
            r#""C:\Users\Someone\Microsoft\Copilot\copilot_setup.exe" --uninstall"#.to_owned(),
            r#""Microsoft\Copilot\copilot_setup.exe" --uninstall"#.to_owned(),
        ] {
            assert_eq!(found(&command), None, "{command}");
        }
    }

    #[test]
    fn its_updater_names_a_version_while_it_is_installed() {
        assert!(is_version("159.0.4402.78"));
        for text in ["", "0.0.0.0", "..", "159.0.4402.", r"159.0\..\..\Temp", "159.0.4402.78 "] {
            assert!(!is_version(text), "{text}");
        }
    }

    #[test]
    fn without_an_entry_it_is_the_one_beside_the_program() {
        let folder = crate::state::tests::temp_dir("copilot-unlisted");
        let folders = [folder.join("elsewhere"), folder.join("here")];
        let program = folders[1].join(r"Application\159.0.4402.55\Installer\copilot_setup.exe");
        assert_eq!(Uninstaller::unlisted("159.0.4402.55", &folders), None);
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "").unwrap();
        // It is given what its entry would give it.
        let arguments = ARGUMENTS.split(' ').map(str::to_owned).collect();
        assert_eq!(Uninstaller::unlisted("159.0.4402.55", &folders), Some(Uninstaller { program, arguments }));
        assert_eq!(Uninstaller::unlisted("159.0.4402.78", &folders), None);
    }

    #[test]
    fn what_came_of_it_goes_by_whether_it_is_gone() {
        let soon = Duration::from_millis(600);
        let after = |looks: u32| {
            let left = Cell::new(looks);
            move || left.replace(left.get().saturating_sub(1)) > 0
        };
        let outcome = |looks: u32, left: Option<&str>, listed: bool, code: Option<i64>| {
            let left = left.map(PathBuf::from);
            outcome_while(after(looks), || left.clone(), || listed, code, "Windows stopped.", soon)
        };
        let folder = Some(r"C:\Program Files\Microsoft\Copilot");
        // Files don't count once it says it is gone: it deletes itself last.
        assert_eq!(outcome(0, folder, true, Some(GONE)), Outcome::Removed);
        // The entry goes a moment later.
        assert_eq!(outcome(2, None, true, Some(GONE)), Outcome::Removed);
        assert_eq!(outcome(u32::MAX, folder, true, Some(RESTART)), Outcome::RemovedAtRestart);
        // Gone, although Windows stopped the script before it could say so.
        assert_eq!(outcome(0, None, true, None), Outcome::Removed);
        assert_eq!(outcome(0, None, true, Some(20)), Outcome::Removed);
        for (looks, left, listed, code, expected) in [
            (u32::MAX, folder, true, None, "Windows stopped."),
            (u32::MAX, folder, true, Some(20), "or remove Copilot in Settings > Apps."),
            // Settings wouldn't have it.
            (u32::MAX, folder, false, Some(20), "Restart the PC, then try it again."),
            (0, folder, false, Some(20), r"then delete C:\Program Files\Microsoft\Copilot."),
        ] {
            let Outcome::NotRemoved(reason) = outcome(looks, left, listed, code) else { panic!("{expected}") };
            assert!(reason.ends_with(expected), "{reason}");
        }
    }

    #[test]
    fn a_program_left_behind_is_told_by_its_version() {
        for (name, is_one) in [("159.0.4402.55", true), ("SetupMetrics", false), ("copilotapp.exe", false)] {
            assert_eq!(is_version(name), is_one, "{name}");
        }
    }
}
