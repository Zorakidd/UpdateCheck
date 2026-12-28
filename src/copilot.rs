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

/// Its entry among the installed programs, with its own uninstaller. A Copilot from Microsoft's MSI has none, only the
/// MSI's.
const ENTRIES: [&str; 2] = [
    r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Microsoft Copilot",
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Microsoft Copilot",
];
/// Where its updater keeps the version that is installed, whichever way Copilot came.
const UPDATER: &str = r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{C50565E9-CCCF-44B4-BA15-5AC5C6569197}";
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

/// Whether its updater looks after it.
fn is_kept_updated() -> bool {
    if sandbox::on() {
        return is_pretended("msi");
    }
    system::reg_string(Hive::LocalMachine, UPDATER, "pv").is_some_and(|version| is_version(&version))
}

/// Whether an updater's note says that something is installed. Microsoft tells it that way for WebView2, which the same
/// updater looks after.
fn is_version(text: &str) -> bool {
    !matches!(text, "" | "0.0.0.0")
}

fn is_pretended(state: &str) -> bool {
    sandbox::pretended(PRETENDED).is_some_and(|pretended| pretended == state)
}

/// Its own uninstaller. None if it isn't installed, or if it has none or its entry names anything else, which is left to
/// Settings.
pub fn uninstaller() -> Option<Uninstaller> {
    if sandbox::on() {
        let program = PathBuf::from("copilot_setup.exe");
        return has_entry().then(|| Uninstaller { program, arguments: vec!["--uninstall".to_owned()] });
    }
    let programs = [system::known_folder(&FOLDERID_ProgramFilesX86), Some(system::program_files_dir())];
    let folders: Vec<PathBuf> =
        programs.into_iter().flatten().map(|programs| programs.join(r"Microsoft\Copilot")).collect();
    ENTRIES.iter().find_map(|key| {
        let command = system::reg_string(Hive::LocalMachine, key, "UninstallString")?;
        Uninstaller::new(&command, &folders).filter(|own| own.program.is_file())
    })
}

/// What to say when there turns out to be no uninstaller to run.
pub fn without_uninstaller() -> Outcome {
    match is_installed() {
        true => Outcome::NotRemoved("Its own uninstaller is missing. Try Settings > Apps.".to_owned()),
        false => Outcome::AlreadyGone,
    }
}

/// In a sandbox, takes it off the installed programs. Returns what its uninstaller would end with.
pub fn pretend_removed() -> i64 {
    sandbox::pretend(PRETENDED, "gone");
    GONE
}

/// What came of running its uninstaller, from the code that ended with. Without one, `unfinished` says why.
pub fn outcome(code: Option<i64>, unfinished: &str) -> Outcome {
    outcome_while(has_entry, code, unfinished, SETTLING)
}

/// The same, going by whether it is still `installed`. That counts more than the code: the entry goes a moment after
/// the uninstaller has ended.
fn outcome_while(installed: impl Fn() -> bool, code: Option<i64>, unfinished: &str, settling: Duration) -> Outcome {
    if code == Some(RESTART) {
        return Outcome::RemovedAtRestart;
    }
    let until = Instant::now() + settling;
    while installed() {
        let Some(code) = code else { return Outcome::NotRemoved(unfinished.to_owned()) };
        if Instant::now() >= until {
            applog::warning("copilot", format!("Still installed after its uninstaller ended with {code}"));
            return Outcome::NotRemoved(
                "Copilot's own uninstaller didn't finish. Try it again, or remove Copilot in Settings > Apps."
                    .to_owned(),
            );
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Outcome::Removed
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
        assert!(!is_version("") && !is_version("0.0.0.0"));
    }

    #[test]
    fn what_came_of_it_goes_by_whether_it_is_gone() {
        let soon = Duration::from_millis(600);
        let after = |looks: u32| {
            let left = Cell::new(looks);
            move || left.replace(left.get().saturating_sub(1)) > 0
        };
        assert_eq!(outcome_while(after(0), Some(GONE), "", soon), Outcome::Removed);
        // The entry goes a moment later.
        assert_eq!(outcome_while(after(2), Some(GONE), "", soon), Outcome::Removed);
        assert_eq!(outcome_while(|| true, Some(RESTART), "", soon), Outcome::RemovedAtRestart);
        // Gone, although Windows stopped the script before it could say so.
        assert_eq!(outcome_while(after(0), None, "Windows stopped.", soon), Outcome::Removed);
        assert_eq!(
            outcome_while(|| true, None, "Windows stopped.", soon),
            Outcome::NotRemoved("Windows stopped.".to_owned())
        );
        let Outcome::NotRemoved(reason) = outcome_while(|| true, Some(20), "", soon) else { panic!() };
        assert!(reason.starts_with("Copilot's own uninstaller didn't finish."), "{reason}");
    }
}
