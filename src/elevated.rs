//! Running a PowerShell script as administrator, for the few things only an administrator can change. Windows
//! asks once per script. The script goes on PowerShell's command line, so nothing can swap it on its way, and
//! what it has to say comes back through a file this app made and keeps open.

use std::fs::File;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::system;

/// The longest script that goes on the command line. ShellExecute takes about 2,000 characters in all, and
/// PowerShell's own path and switches come before the script.
pub const LONGEST_SCRIPT: usize = 1500;

/// Text in PowerShell's single quotes, where only a single quote needs escaping, by doubling it. PowerShell
/// takes the curly ones for single quotes too, as in a folder named O’Brien, so they are doubled as well.
pub fn quote(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('\'');
    for char in text.chars() {
        if matches!(char, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            quoted.push(char);
        }
        quoted.push(char);
    }
    quoted.push('\'');
    quoted
}

/// What every script starts with. The first folder PSModulePath names is in the user's Documents, where any
/// program could put a module of the same name as one of Windows' for PowerShell to load as administrator, so
/// modules come from Windows' own folder only.
pub const PREAMBLE: &str = r"$env:PSModulePath=$PSHOME+'\Modules';";

/// Ends the script with the code `RESTRICTED` before it does anything where App Control for Business has PowerShell run
/// it in Constrained Language Mode, also for administrators: hardly any .NET call works there, so nothing it does would.
pub const CHECK: &str = "if($ExecutionContext.SessionState.LanguageMode-ne0){exit 77};";
/// None of Windows' own error codes.
pub const RESTRICTED: u32 = 77;

/// PowerShell's command line for the script, which is one word in double quotes, so spaces in it stay as they
/// are. The script has no double quotes of its own.
pub fn parameters(script: &str) -> String {
    format!(r#"-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "{script}""#)
}

/// A new, empty file with a name nobody can guess, in `folder`, for the script's messages, made here and to be
/// kept open until the script is done. The script, as administrator, then writes into the file this app made:
/// while it is open, nothing can rename or delete it, or the folders it is in, to put a link to some other file
/// in its place. `purpose` goes in its name, such as "usb".
pub fn message_file(folder: &Path, purpose: &str) -> std::io::Result<(PathBuf, File)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_READ, FILE_SHARE_READ, FILE_SHARE_WRITE};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos()),
    );
    hasher.write_u32(std::process::id());
    let path = folder.join(format!("UpdateCheck-{purpose}-{:016x}.txt", hasher.finish()));
    // Never a file, or a link, that is there already. Shared for the script's writing, but not for deleting.
    let file = File::options()
        // Making a file needs `write` here, but reading is all the handle is for.
        .write(true)
        .create_new(true)
        .access_mode(FILE_GENERIC_READ)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&path)?;
    Ok((path, file))
}

/// What the script wrote into its message file, without a mark before UTF-8 if there is one.
pub fn read_message(file: &mut File) -> String {
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_owned()
}

/// Data for a script that would be too long for the command line, in a file of its own. The script gets the file's
/// hash on its command line, and does nothing if what it reads isn't what this app wrote.
#[derive(Debug)]
pub struct Data {
    pub path: PathBuf,
    /// SHA-256, the way .NET's BitConverter writes it: "0A-1B-...".
    pub hash: String,
    /// Open so that nothing changes the file before the script has read it.
    file: Option<File>,
}

impl Data {
    pub fn new(folder: &Path, purpose: &str, content: &[u8]) -> std::io::Result<Data> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        let (path, made) = message_file(folder, purpose)?;
        let hash: Vec<String> = Sha256::digest(content).iter().map(|byte| format!("{byte:02X}")).collect();
        let mut data = Data { path, hash: hash.join("-"), file: None };
        let written = File::options().append(true).open(&data.path).and_then(|mut file| file.write_all(content));
        // Closed before anything else, as `data` can't delete the file on its way out while it is open.
        drop(made);
        written?;
        data.file = Some(File::options().read(true).share_mode(FILE_SHARE_READ).open(&data.path)?);
        Ok(data)
    }
}

/// The script: `work` with the bytes of the data file as `$b`, if they are still what this app wrote into it. `work`
/// writes a line for each thing it does with `W`.
pub fn with_bytes(work: &str, data: &Data, message_file: &Path) -> String {
    format!(
        "{PREAMBLE}{CHECK}$m={};function W($c){{[IO.File]::AppendAllText($m,''+$c+[char]10)}};$b=[IO.File]::ReadAllBytes({});\
         if([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($b))-ne'{}'){{exit 3}};{work}",
        quote(&message_file.to_string_lossy()),
        quote(&data.path.to_string_lossy()),
        data.hash,
    )
}

/// The same for a data file with JSON, which `work` gets as `$d`.
pub fn with_data(work: &str, data: &Data, message_file: &Path) -> String {
    let work = format!("$d=[Text.Encoding]::UTF8.GetString($b)|ConvertFrom-Json;{work}");
    with_bytes(&work, data, message_file)
}

/// Runs `work` on the data as administrator, as `run` does. However much data there is, Windows asks once.
pub fn run_with(purpose: &str, timeout: Duration, work: &str, data: &Value) -> Result<Ran, String> {
    run_over(purpose, timeout, data.to_string().as_bytes(), |data, message_file| with_data(work, data, message_file))
}

/// The same with bytes as they are.
pub fn run_with_bytes(purpose: &str, timeout: Duration, work: &str, bytes: &[u8]) -> Result<Ran, String> {
    run_over(purpose, timeout, bytes, |data, message_file| with_bytes(work, data, message_file))
}

fn run_over(
    purpose: &str,
    timeout: Duration,
    bytes: &[u8],
    script: impl FnOnce(&Data, &Path) -> String,
) -> Result<Ran, String> {
    let data = Data::new(&std::env::temp_dir(), purpose, bytes).map_err(|error| error.to_string())?;
    let ran = run(purpose, timeout, |message_file| script(&data, message_file));
    if matches!(ran, Ok(Ran::TimedOut(_))) {
        // The script may yet read it.
        std::mem::forget(data);
    }
    ran
}

impl Drop for Data {
    fn drop(&mut self) {
        self.file = None;
        let _ = std::fs::remove_file(&self.path);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Ran {
    /// The script's exit code, and what it wrote into its message file.
    Done(u32, String),
    /// The user said no to administrator rights.
    Cancelled,
    /// Still running after the time it was given, with what it wrote until then. Its message file stays open, and
    /// in its place, for as long as this app runs, since the script may yet write to it.
    TimedOut(String),
}

/// Runs the script `script` makes, as administrator, and waits up to `timeout` for it. `script` gets the path
/// of the message file. `Err` says why it couldn't start.
pub fn run(purpose: &str, timeout: Duration, script: impl FnOnce(&Path) -> String) -> Result<Ran, String> {
    let (message_path, mut message_file) =
        message_file(&std::env::temp_dir(), purpose).map_err(|error| error.to_string())?;
    let script = script(&message_path);
    let result = if script.len() > LONGEST_SCRIPT {
        Err(None)
    } else {
        system::run_elevated(&system::powershell(), &parameters(&script), timeout).map_err(Some)
    };
    let ran = match result {
        Ok(Some(code)) => Ok(Ran::Done(code, read_message(&mut message_file))),
        Ok(None) => {
            let message = read_message(&mut message_file);
            std::mem::forget(message_file);
            return Ok(Ran::TimedOut(message));
        }
        Err(Some(system::ERROR_CANCELLED)) => Ok(Ran::Cancelled),
        Err(Some(error)) => Err(system::error_text(error)),
        Err(None) => Err(format!("the script is {} characters long, more than Windows takes", script.len())),
    };
    drop(message_file);
    let _ = std::fs::remove_file(&message_path);
    ran
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_single_quote_is_doubled() {
        assert_eq!(quote("plain"), "'plain'");
        assert_eq!(quote("O'Brien"), "'O''Brien'");
        assert_eq!(quote("O\u{2019}Brien"), "'O\u{2019}\u{2019}Brien'");
        assert_eq!(
            quote("\u{2018}\u{201A}\u{201B}'\u{2019}"),
            "'\u{2018}\u{2018}\u{201A}\u{201A}\u{201B}\u{201B}''\u{2019}\u{2019}'"
        );
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn the_script_is_one_word_on_the_command_line() {
        assert_eq!(parameters("exit 0"), r#"-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "exit 0""#);
        assert!(!PREAMBLE.contains('"'));
    }

    /// Real PowerShell, limited as App Control limits it, but without administrator rights.
    #[test]
    fn a_restricted_script_ends_before_it_does_anything() {
        let folder = crate::state::tests::temp_dir("restricted-script");
        let file = folder.join("said.txt");
        let data = Data::new(&folder, "test", b"[1]").unwrap();
        let script = with_data("foreach($r in $d){W $r}", &data, &file);
        assert!(CHECK.ends_with(&format!("{{exit {RESTRICTED}}};")));
        let run = |script: &str| {
            let args = ["-NoProfile", "-NonInteractive", "-Command", script];
            system::run_hidden(&system::powershell(), &args, Duration::from_secs(60)).unwrap().code
        };
        let restricted = format!("$ExecutionContext.SessionState.LanguageMode='ConstrainedLanguage';{script}");
        assert_eq!((run(&restricted), file.exists()), (Some(RESTRICTED as i32), false));
        assert_eq!(run(&script), Some(0));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "1\n");
    }

    #[test]
    fn the_message_file_is_made_new_and_stays_in_place_while_open() {
        let (path, mut file) = message_file(&std::env::temp_dir(), "test").unwrap();
        let (other, second) = message_file(&std::env::temp_dir(), "test").unwrap();
        drop(second);
        std::fs::remove_file(&other).unwrap();
        assert_ne!(path, other);
        assert!(path.file_name().unwrap().to_string_lossy().starts_with("UpdateCheck-test-"));
        // A file that is there already, or a link in its place, is never taken.
        assert!(File::options().write(true).create_new(true).open(&path).is_err());
        // The script can write into it, but nothing can move or delete it until it is closed.
        std::fs::write(&path, "\u{feff}Zugriff verweigert").unwrap();
        let moved = std::fs::rename(&path, path.with_extension("old"));
        let deleted = std::fs::remove_file(&path);
        let message = read_message(&mut file);
        drop(file);
        let _ = std::fs::remove_file(path.with_extension("old"));
        let _ = std::fs::remove_file(&path);
        assert!(moved.is_err() && deleted.is_err(), "{moved:?} {deleted:?}");
        assert_eq!(message, "Zugriff verweigert");
        assert!(!path.exists());
    }

    #[test]
    fn data_for_a_script_stays_as_it_was_written() {
        let data = Data::new(&std::env::temp_dir(), "test", b"abc").unwrap();
        assert!(data.hash.starts_with("BA-78-16-BF-") && data.hash.len() == 95);
        assert_eq!(std::fs::read(&data.path).unwrap(), b"abc");
        assert!(std::fs::write(&data.path, "changed").is_err());
        assert!(std::fs::remove_file(&data.path).is_err());
        let path = data.path.clone();
        drop(data);
        assert!(!path.exists());
    }

    /// A script too long for the command line never reaches Windows, so nothing asks for administrator rights.
    #[test]
    fn a_script_too_long_is_refused_before_windows_asks() {
        let result = run("test", Duration::from_secs(1), |_| "x".repeat(LONGEST_SCRIPT + 1));
        assert!(result.as_ref().is_err_and(|error| error.contains("characters long")), "{result:?}");
    }
}
