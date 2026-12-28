//! What Windows' updates leave behind: the versions of its own files they replaced, and old files in the Temp folders
//! Windows' services and installers use. Windows clears the first itself, but only after a month and an hour at a
//! time. Both need an administrator, so their size is known only afterwards, from the room it made.

use std::time::Duration;

use chrono::{Local, TimeDelta};

use crate::changes::Change;
use crate::elevated::{self, CHECK, PREAMBLE, Ran};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{applog, changes, cleanup, machine, sandbox, system};

/// The entry in the list of changes, which also says when it was last done.
const DONE: &str = "Cleaned up Windows";
/// There is little to gain again before Windows had its next updates.
const AGAIN_AFTER: TimeDelta = TimeDelta::days(30);
/// After an update to a new version of Windows it can take that long on a slow drive.
const LIMIT: Duration = Duration::from_mins(60);

/// DISM's answers, which it gives as its exit code: done, and done once the PC restarts.
const SUCCESS: u32 = 0;
const RESTART_REQUIRED: u32 = 3010;

/// The versions go as Microsoft documents it, without `/ResetBase`, which would keep updates from being uninstalled.
///
/// Every account may put files into Windows' Temp folder, and even turn an empty folder in it into a link to some
/// other place, so an administrator following it would delete there. So only the files right in the Temp folders go,
/// never what is in folders of theirs. The open file keeps the Temp folder itself from being empty meanwhile. They
/// stay if DISM fails, as the app then says that nothing was cleaned up.
const WORK: &str = "$w=[Environment]::GetFolderPath('Windows');\
    & ($w+'\\System32\\Dism.exe') /Online /NoRestart /Quiet /Cleanup-Image /StartComponentCleanup|Out-Null;\
    $c=$LASTEXITCODE;if($null -eq $c){$c=2};if($c -ne 0 -and $c -ne 3010){exit $c};\
    $o=[DateTime]::UtcNow.AddDays(-7);\
    foreach($p in ($w+'\\Temp'),($w+'\\SystemTemp')){$g=$null;try{\
    $g=[IO.File]::Create(($p+'\\'+[Guid]::NewGuid()),1,[IO.FileOptions]::DeleteOnClose);\
    if([IO.File]::GetAttributes($p) -band 1024){continue};\
    foreach($f in ([IO.DirectoryInfo]$p).GetFiles()){\
    if($f.CreationTimeUtc -lt $o -and $f.LastWriteTimeUtc -lt $o){try{$f.Delete()}catch{}}}\
    }catch{}finally{if($g){$g.Dispose()}}};exit $c";

/// The offer, unless it was done not long ago.
pub fn items() -> Vec<Item> {
    let done = changes::journal().list().unwrap_or_default();
    if done_lately(&done, Local::now().fixed_offset()) { Vec::new() } else { vec![item()] }
}

fn done_lately(changes: &[Change], now: crate::state::Now) -> bool {
    changes.iter().any(|change| change.title == DONE && now - change.at < AGAIN_AFTER)
}

fn item() -> Item {
    Item {
        id: "old-updates".to_owned(),
        name: "Old Windows updates".to_owned(),
        about: "Old versions of Windows' own files, which its updates replaced.".to_owned(),
        fact: String::new(),
        control: Control::Remove,
        group: Group::Off,
        preview: Preview {
            happens:
                "Windows deletes the old versions of its files that updates have replaced, and files older than a \
                      week go from its own Temp folders. This can take several minutes."
                    .to_owned(),
            gain: "More room on the drive. Windows does part of this by itself now and then, so it may be little."
                .to_owned(),
            cost: "Nothing in daily use.".to_owned(),
            back: "The old versions and the temporary files are deleted for good.".to_owned(),
            on: String::new(),
            lasting: true,
            admin: true,
        },
    }
}

/// Cleans it up. Returns what to say about it.
pub fn run() -> Result<String, String> {
    let free = || system::system_drive_space().map_or(0, |(_, free, _)| free);
    let before = free();
    let (ran, freed) = if sandbox::on() {
        std::thread::sleep(Duration::from_secs(4));
        let pretended = sandbox::pretended("old updates").and_then(|size| size.parse().ok());
        (Ok(Ran::Done(SUCCESS, String::new())), pretended.unwrap_or(0))
    } else {
        let ran = elevated::run("windows", LIMIT, |_| format!("{PREAMBLE}{CHECK}{WORK}"));
        (ran, free().saturating_sub(before))
    };
    let code = match ran {
        Ok(Ran::Done(elevated::RESTRICTED, _)) => return Err(machine::NOT_ALLOWED.to_owned()),
        Ok(Ran::Done(code, _)) => code,
        Ok(Ran::Cancelled) => return Err(machine::NO_RIGHTS.to_owned()),
        Ok(Ran::TimedOut(_)) => return Err(machine::STILL_RUNNING.to_owned()),
        Err(error) => return Err(format!("Windows couldn't start cleaning up: {error}")),
    };
    applog::info("old-updates", format!("DISM ended with 0x{code:08X}, {freed} bytes more are free"));
    said(code, freed).inspect(|text| {
        changes::journal().note(DONE, text, "The files are deleted for good.");
    })
}

/// What to say about DISM's answer and the room it made.
fn said(code: u32, freed: u64) -> Result<String, String> {
    match code {
        SUCCESS if freed < cleanup::WORTH_IT => Ok("Windows had nothing left to clean up.".to_owned()),
        RESTART_REQUIRED if freed < cleanup::WORTH_IT => Ok("The files go when the PC restarts.".to_owned()),
        SUCCESS => Ok(format!("Freed {} of old Windows files.", system::size(freed))),
        RESTART_REQUIRED => {
            Ok(format!("Freed {} of old Windows files. The rest goes when the PC restarts.", system::size(freed)))
        }
        _ => Err(machine::dism_advice(code)
            .unwrap_or_else(|| format!("Windows couldn't clean up its old updates. (error 0x{code:08X})"))),
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::path::Path;
    use std::time::SystemTime;

    use super::*;

    #[test]
    fn it_is_offered_again_after_a_month() {
        let now = Local::now().fixed_offset();
        let change = |title: &str, days: i64| Change {
            id: 1,
            at: now - TimeDelta::days(days),
            title: title.to_owned(),
            detail: String::new(),
            steps: Vec::new(),
            lasting: None,
            undone: None,
        };
        assert!(!done_lately(&[], now));
        assert!(done_lately(&[change("Turned off Windows ads", 1), change(DONE, 29)], now));
        assert!(!done_lately(&[change("Cleaned up: Temporary files", 1), change(DONE, 31)], now));
    }

    #[test]
    fn it_says_what_came_of_it() {
        assert_eq!(said(SUCCESS, 3 << 30).unwrap(), "Freed 3 GB of old Windows files.");
        assert_eq!(said(SUCCESS, 1000).unwrap(), "Windows had nothing left to clean up.");
        for freed in [0, 3 << 30] {
            assert!(said(RESTART_REQUIRED, freed).unwrap().ends_with("when the PC restarts."));
        }
        assert!(said(machine::RESTART_PENDING, 0).unwrap_err().contains("Restart the PC"));
        for code in [0x8007_3712, 0x800F_081F] {
            let told = said(code, 0).unwrap_err();
            assert!(told.contains("Use Repair Windows") && told.ends_with(&format!("(error 0x{code:08X})")), "{told}");
        }
        for (code, end) in [(1726, "(error 0x000006BE)"), (0x8007_0070, "(error 0x80070070)")] {
            let told = said(code, 0).unwrap_err();
            assert!(told.starts_with("Windows couldn't clean up") && told.ends_with(end), "{told}");
        }
    }

    #[test]
    fn it_says_that_nothing_of_it_comes_back() {
        let preview = item().preview;
        assert!(preview.lasting && preview.admin);
        assert!([preview.happens, preview.gain, preview.cost, preview.back].iter().all(|text| text.ends_with('.')));
    }

    /// Runs the script in PowerShell with a folder instead of Windows' own and `dism` instead of DISM.
    fn run(windows: &Path, dism: &str) -> (Option<i32>, String) {
        let mut work = WORK.to_owned();
        for (from, to) in [
            ("[Environment]::GetFolderPath('Windows')", elevated::quote(&windows.to_string_lossy())),
            (
                "& ($w+'\\System32\\Dism.exe') /Online /NoRestart /Quiet /Cleanup-Image /StartComponentCleanup",
                dism.to_owned(),
            ),
        ] {
            assert!(work.contains(from), "{from}");
            work = work.replace(from, &to);
        }
        let script = format!("{PREAMBLE}{CHECK}{work}");
        let args = ["-NoProfile", "-NonInteractive", "-Command", &script];
        let output = system::run_hidden(&system::powershell(), &args, Duration::from_secs(60)).unwrap();
        let said = [output.stdout, output.stderr].map(|text| String::from_utf8_lossy(&text).into_owned()).concat();
        (output.code, said)
    }

    /// A file of that age, both made and changed then.
    fn aged(path: &Path, days: u64) {
        use std::os::windows::fs::FileTimesExt;
        fs::write(path, "x").unwrap();
        let then = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
        let times = fs::FileTimes::new().set_created(then).set_modified(then);
        File::options().write(true).open(path).unwrap().set_times(times).unwrap();
    }

    #[test]
    fn only_old_files_right_in_the_temp_folders_go() {
        let windows = crate::state::tests::temp_dir("old-updates");
        let inside = |name: &str| windows.join(name);
        for folder in [r"Temp\folder", "SystemTemp", "Elsewhere"] {
            fs::create_dir_all(inside(folder)).unwrap();
        }
        for (name, days) in [
            (r"Temp\old.log", 8),
            (r"Temp\new.log", 6),
            (r"Temp\open.log", 8),
            (r"Temp\folder\old.log", 8),
            (r"SystemTemp\old.tmp", 30),
            (r"Elsewhere\old.log", 30),
            ("old.log", 30),
        ] {
            aged(&inside(name), days);
        }
        // Copied today, however old what is in it.
        aged(&inside(r"Temp\copied.log"), 8);
        let made = {
            use std::os::windows::fs::FileTimesExt;
            fs::FileTimes::new().set_created(SystemTime::now())
        };
        File::options().write(true).open(inside(r"Temp\copied.log")).unwrap().set_times(made).unwrap();
        let open = {
            use std::os::windows::fs::OpenOptionsExt;
            File::options().read(true).share_mode(1).open(inside(r"Temp\open.log")).unwrap()
        };
        let (code, said) = run(&windows, "cmd /c exit 3010");
        assert_eq!((code, said.trim()), (Some(3010), ""));
        drop(open);
        for (name, stays) in [
            (r"Temp\old.log", false),
            (r"SystemTemp\old.tmp", false),
            (r"Temp\new.log", true),
            (r"Temp\copied.log", true),
            (r"Temp\open.log", true),
            (r"Temp\folder\old.log", true),
            (r"Elsewhere\old.log", true),
            ("old.log", true),
        ] {
            assert_eq!(inside(name).exists(), stays, "{name}");
        }
        assert_eq!(fs::read_dir(inside("Temp")).unwrap().count(), 4, "the script's own file is gone");
        assert_eq!(fs::read_dir(inside("SystemTemp")).unwrap().count(), 0);
    }

    #[test]
    fn nothing_goes_if_dism_fails() {
        let windows = crate::state::tests::temp_dir("old-updates-failed");
        fs::create_dir_all(windows.join("Temp")).unwrap();
        aged(&windows.join(r"Temp\old.log"), 30);
        // DISM's answer comes back whole, however it looks as a signed number.
        let (code, said) = run(&windows, "cmd /c exit -2146498554");
        assert_eq!((code.map(|code| code as u32), said.trim()), (Some(machine::RESTART_PENDING), ""));
        assert!(windows.join(r"Temp\old.log").exists());
    }

    /// A Temp folder that is a link to somewhere else stays as it is, as does one that isn't there.
    #[test]
    fn a_link_in_place_of_a_temp_folder_is_left_alone() {
        let windows = crate::state::tests::temp_dir("old-updates-link");
        let elsewhere = windows.join("Elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        aged(&elsewhere.join("old.log"), 30);
        let link = windows.join("Temp");
        let args = ["/c", "mklink", "/J", link.to_str().unwrap(), elsewhere.to_str().unwrap()];
        system::run_hidden(&system::system32("cmd.exe"), &args, Duration::from_secs(10)).unwrap();
        assert!(link.join("old.log").exists());
        let (code, said) = run(&windows, "cmd /c exit 0");
        assert_eq!((code, said.trim()), (Some(0), ""));
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 1);
        fs::remove_dir(&link).unwrap();
    }

    #[test]
    fn the_script_fits_on_the_command_line() {
        let script = format!("{PREAMBLE}{CHECK}{WORK}");
        assert!(!script.contains('"') && script.len() < elevated::LONGEST_SCRIPT, "{}", script.len());
    }
}
