//! The driver Killer makes for its network card E3100G. The one that comes with Windows is years older and loses more
//! packets while the line is full. This one is in Microsoft's update catalog, signed by Microsoft, and only this one
//! file is ever installed. Undo removes it, and Windows goes back to its own.

use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::elevated::{self, Ran};
use crate::system::{self, Hive};
use crate::{applog, devices, http, machine, sandbox, updater};

/// The card's name, which the list of changes knows the driver by.
pub const CARD: &str = "Killer E3100G";
pub const VERSION: &str = "10.75.324.2025";

const URL: &str = "https://catalog.s.download.windowsupdate.com/c/msdownload/update/driver/drvs/2025/12/\
                   5fef884b-60d2-46a1-b107-ea4fc4cbf7af_bb2bc9deb0a5e8fe7c5198d853ea74f0ccaaafcc.cab";
const SHA256: &str = "9d393bddbc9caecba747ee4e97bef37c94a22d124144b13a44581b3f14018da1";
/// More than the file has, which is half a megabyte.
const LIMIT: usize = 1024 * 1024;

/// How the card's ID begins, whoever built it in, and the revisions the driver is for.
const CHIP: &str = r"PCI\VEN_10EC&DEV_3000&";
const REVISIONS: [&str; 3] = ["&REV_03\\", "&REV_06\\", "&REV_0E\\"];

const PRETENDED: &str = "network driver";

/// Unpacks the file where only an administrator can change what is in it, and has Windows install the driver.
const INSTALL: &str = "$s=[Environment]::SystemDirectory;\
    $f=[Environment]::GetFolderPath('ProgramFiles')+'\\UpdateCheck-'+[Guid]::NewGuid();\
    try{$null=[IO.Directory]::CreateDirectory($f);[IO.File]::WriteAllBytes($f+'\\d.cab',$b);\
    $null=&($s+'\\expand.exe') '-F:*' ($f+'\\d.cab') $f;\
    if($LASTEXITCODE-eq0){$null=&($s+'\\pnputil.exe') /add-driver ($f+'\\e3xw10x64.inf') /install};W $LASTEXITCODE}\
    catch{W($_.Exception.GetBaseException().HResult-band65535)}\
    finally{Remove-Item -LiteralPath $f -Recurse -Force}";

/// Removes the driver package `$d` names. Windows then takes its own for the card, at the latest when it looks for
/// new devices.
const REMOVE: &str = "$p=[Environment]::SystemDirectory+'\\pnputil.exe';\
    $null=&$p /delete-driver $d /uninstall;$c=$LASTEXITCODE;$null=&$p /scan-devices;W $c";

/// What pnputil answers when all went well, but the card only goes by it after a restart.
const NEEDS_RESTART: i64 = 3010;
/// And when Windows ranks the driver the card has higher.
const NOT_TAKEN: i64 = 259;

/// The driver the card uses.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Driver {
    version: String,
    /// What Windows calls its .inf file: "oem" and a number, unless it came with Windows.
    inf: String,
}

impl Driver {
    fn came_with_windows(&self) -> bool {
        package_number(&self.inf).is_none()
    }

    /// Whether it is Killer's, this one or a newer one. None for an older one that didn't come with Windows, as someone
    /// chose that, and for a newer one that did, as there is nothing left to do.
    fn is_new(&self) -> Option<bool> {
        let new = updater::parse_version(&self.version)? >= updater::parse_version(VERSION)?;
        (new != self.came_with_windows()).then_some(new)
    }
}

/// The number in a name such as oem36.inf.
fn package_number(inf: &str) -> Option<u32> {
    let number = inf.to_ascii_lowercase().strip_prefix("oem")?.strip_suffix(".inf")?.to_owned();
    if number.bytes().all(|byte| byte.is_ascii_digit()) { number.parse().ok() } else { None }
}

/// Whether the driver is for the device with this instance ID.
fn fits(id: &str) -> bool {
    let id = id.to_ascii_uppercase();
    id.starts_with(CHIP) && REVISIONS.iter().any(|revision| id.contains(revision))
}

fn in_use() -> Option<Driver> {
    if let Some(version) = sandbox::pretended(PRETENDED) {
        let inf = if version == VERSION { "oem0.inf" } else { "rt640x64.inf" };
        return Some(Driver { version, inf: inf.to_owned() });
    }
    let id = devices::present_on("PCI").into_iter().find(|id| fits(id))?;
    let text = |key: &str, name| system::reg_string(Hive::LocalMachine, key, name);
    let key = text(&format!(r"SYSTEM\CurrentControlSet\Enum\{id}"), "Driver")?;
    let key = format!(r"SYSTEM\CurrentControlSet\Control\Class\{key}");
    Some(Driver { version: text(&key, "DriverVersion")?, inf: text(&key, "InfPath")? })
}

/// The version the card uses now. None without the card.
pub fn version() -> Option<String> {
    in_use().map(|driver| driver.version)
}

/// Whether the card has Killer's driver. None without the card, or where there is nothing to say about its driver.
pub fn is_new() -> Option<bool> {
    in_use()?.is_new()
}

/// Installs the driver, or with `back` has Windows use the one it came with again, which was `before`.
pub fn apply(before: &str, back: bool) -> Result<(), String> {
    if sandbox::on() {
        sandbox::pretend(PRETENDED, if back { before } else { VERSION });
        return Ok(());
    }
    if cfg!(test) {
        return Err("a test never changes a driver".to_owned());
    }
    if back { remove() } else { install() }
}

fn install() -> Result<(), String> {
    let file = download()?;
    applog::info("driver", format!("Installing the driver {VERSION} for the {CARD} as administrator."));
    let ran = elevated::run_with_bytes("driver", Duration::from_secs(180), INSTALL, &file);
    settle(ran, |version| version == VERSION)
}

fn remove() -> Result<(), String> {
    let driver = in_use().ok_or("The network card isn't there right now.")?;
    if driver.version != VERSION || driver.came_with_windows() {
        return Err(format!("The network card uses the driver {} now, which stays.", driver.version));
    }
    applog::info("driver", format!("Removing the driver {VERSION} for the {CARD} as administrator."));
    let ran = elevated::run_with("driver", Duration::from_secs(180), REMOVE, &driver.inf.into());
    settle(ran, |version| version != VERSION)
}

/// The file, if it is still the one this app knows.
fn download() -> Result<Vec<u8>, String> {
    let response = http::get(URL, &[], Duration::from_secs(30), Duration::from_secs(120), LIMIT)
        .map_err(|error| format!("Nothing changed, as the driver couldn't be downloaded: {error}"))?;
    if response.status != 200 {
        return Err(format!(
            "Nothing changed, as Microsoft's server didn't send the driver. (HTTP status {})",
            response.status
        ));
    }
    let hash: String = Sha256::digest(&response.body).iter().map(|byte| format!("{byte:02x}")).collect();
    if hash != SHA256 {
        return Err("Nothing changed, as the file Microsoft's server sent isn't the driver this app knows.".to_owned());
    }
    Ok(response.body)
}

/// Waits for the card to have the driver `wanted` says yes to, once the script is through.
fn settle(ran: Result<Ran, String>, wanted: impl Fn(&str) -> bool) -> Result<(), String> {
    let code = match &ran {
        Ok(Ran::Done(_, message)) => machine::codes(message).first().copied(),
        _ => None,
    };
    match code {
        Some(NEEDS_RESTART) => {}
        Some(NOT_TAKEN) => return Err("Windows keeps the driver it has, which it takes to be the better one.".into()),
        _ => machine::finished(ran, 1)?,
    }
    // The card starts again with its driver, which takes a few seconds.
    for _ in 0..20 {
        if version().is_some_and(|version| wanted(&version)) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err("The network card still uses the driver it had. Restart the PC to see whether that changes it.".to_owned())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::elevated::Data;
    use crate::state::tests::temp_dir;

    #[test]
    fn the_driver_is_for_every_e3100g_whoever_built_it_in() {
        for id in [
            r"PCI\VEN_10EC&DEV_3000&SUBSYS_00000000&REV_06\01000000684CE00000",
            r"pci\ven_10ec&dev_3000&subsys_12345678&rev_03\4&1",
            r"PCI\VEN_10EC&DEV_3000&SUBSYS_12345678&REV_0E\4&1",
        ] {
            assert!(fits(id), "{id}");
        }
        for id in [
            r"PCI\VEN_10EC&DEV_3000&SUBSYS_00000000&REV_05\4&1",
            r"PCI\VEN_10EC&DEV_8125&SUBSYS_00000000&REV_06\4&1",
            r"PCI\VEN_8086&DEV_3000&SUBSYS_00000000&REV_06\4&1",
            r"USB\VID_10EC&PID_3000\4&1",
        ] {
            assert!(!fits(id), "{id}");
        }
    }

    #[test]
    fn only_the_driver_that_came_with_windows_is_there_to_replace() {
        let is_new = |version: &str, inf: &str| Driver { version: version.into(), inf: inf.into() }.is_new();
        assert_eq!(is_new("9.1.412.2015", "rt640x64.inf"), Some(false));
        assert_eq!(is_new(VERSION, "oem36.inf"), Some(true));
        assert_eq!(is_new("10.80.101.2026", "OEM7.INF"), Some(true));
        // Someone chose that one.
        assert_eq!(is_new("10.52.1028.2021", "oem7.inf"), None);
        // Windows has caught up.
        assert_eq!(is_new("10.80.101.2026", "rt640x64.inf"), None);
        assert_eq!(is_new("unknown", "rt640x64.inf"), None);
    }

    #[test]
    fn only_a_package_added_to_windows_has_a_number() {
        assert_eq!(package_number("oem36.inf"), Some(36));
        assert_eq!(package_number("OEM0.INF"), Some(0));
        for name in ["rt640x64.inf", "oem.inf", "oem1.inf.bak", "oem1 .inf", "oem+1.inf", "oem*.inf", "xoem1.inf", ""] {
            assert_eq!(package_number(name), None, "{name}");
        }
    }

    #[test]
    fn what_pnputil_answers_is_told_apart() {
        let settle = |code: &str, version: &str| {
            // Without a card there would be nothing to wait for.
            let code = Ok(Ran::Done(0, code.to_owned()));
            match code {
                Ok(Ran::Done(_, ref message)) if message == "259\n" => super::settle(code, |_| version == VERSION),
                _ => super::settle(code, |_| true),
            }
        };
        assert!(settle("259\n", VERSION).unwrap_err().contains("keeps the driver"));
        assert!(settle("5\n", VERSION).unwrap_err().contains("error 5"));
        assert!(settle("", VERSION).unwrap_err().contains("stopped"));
        assert_eq!(super::settle(Ok(Ran::Cancelled), |_| true), Err(machine::NO_RIGHTS.to_owned()));
    }

    #[test]
    fn the_scripts_fit_on_the_command_line() {
        let folder = Path::new(r"C:\Users\A name of twenty ch\AppData\Local\Temp");
        let data = Data::new(&std::env::temp_dir(), "driver", b"").unwrap();
        let message_file = folder.join("UpdateCheck-driver-0123456789abcdef.txt");
        for script in
            [elevated::with_bytes(INSTALL, &data, &message_file), elevated::with_data(REMOVE, &data, &message_file)]
        {
            assert!(!script.contains('"'), "it goes there in double quotes");
            assert!(script.len() + folder.as_os_str().len() < elevated::LONGEST_SCRIPT, "{}", script.len());
        }
    }

    /// The part of the script that installs the driver, which no test runs.
    const ADD: &str = "&($s+'\\pnputil.exe') /add-driver ($f+'\\e3xw10x64.inf') /install";

    /// Real PowerShell runs the script, with `swaps` in it so that nothing on the PC changes. Returns what it wrote.
    fn run(script: impl Fn(&str, &Path) -> String, work: &str, swaps: &[(&str, &str)], folder: &Path) -> String {
        let file = folder.join("codes.txt");
        let mut work = work.to_owned();
        for (from, to) in swaps {
            assert!(work.contains(from), "{from}");
            work = work.replace(from, to);
        }
        let args = ["-NoProfile", "-NonInteractive", "-Command", &script(&work, &file)];
        let output = system::run_hidden(&system::powershell(), &args, Duration::from_secs(60)).unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        std::fs::read_to_string(&file).unwrap_or(said)
    }

    /// With a small file of its own, in a folder of its own, and nothing that installs it.
    #[test]
    fn the_file_is_unpacked_and_cleared_away_again() {
        let folder = temp_dir("network-driver");
        let (inf, cab, programs) = (folder.join("e3xw10x64.inf"), folder.join("made.cab"), folder.join("O'Programs"));
        std::fs::create_dir(&programs).unwrap();
        std::fs::write(&inf, "[Version]").unwrap();
        std::fs::write(folder.join("e3xw10x64.cat"), "signed").unwrap();
        // Two files, as expand.exe only goes by the names in a cabinet with more than one.
        let list = folder.join("files.ddf");
        let options = "Cabinet=on\n.Set CabinetNameTemplate=made.cab\n.Set InfFileName=nul\n.Set RptFileName=nul";
        let place = folder.display();
        let text = format!(
            ".Set {options}\n.Set DiskDirectory1=\"{place}\"\n\"{place}\\e3xw10x64.inf\"\n\"{place}\\e3xw10x64.cat\"\n"
        );
        std::fs::write(&list, text).unwrap();
        let makecab = system::windows_dir().join(r"System32\makecab.exe");
        system::run_hidden(&makecab, &["/F", &list.to_string_lossy()], Duration::from_secs(60)).unwrap();
        let programs_text = elevated::quote(&programs.to_string_lossy());
        let swaps = [
            ("[Environment]::GetFolderPath('ProgramFiles')", programs_text.as_str()),
            // Says 0 if the file is there and has the text.
            (ADD, "&($s+'\\findstr.exe') /c:[Version] ($f+'\\e3xw10x64.inf')"),
        ];
        let data = Data::new(&folder, "driver", &std::fs::read(&cab).unwrap()).unwrap();
        let script = |work: &str, file: &Path| elevated::with_bytes(work, &data, file);
        assert_eq!(run(script, INSTALL, &swaps, &folder), "0\n");
        assert_eq!(std::fs::read_dir(&programs).unwrap().count(), 0);

        // A folder that can't be made: its name is taken by a file.
        let taken = elevated::quote(&inf.join("x").to_string_lossy());
        std::fs::remove_file(folder.join("codes.txt")).unwrap();
        let code = run(script, INSTALL, &[(swaps[0].0, &taken), swaps[1]], &folder);
        assert!(code.trim().parse::<i64>().is_ok_and(|code| code > 0), "{code}");
    }

    /// The code is that of the removal, whatever looking for devices says.
    #[test]
    fn the_removal_says_how_it_went() {
        let folder = temp_dir("network-driver-back");
        let data = Data::new(&folder, "driver", br#""oem36.inf""#).unwrap();
        let script = |work: &str, file: &Path| elevated::with_data(work, &data, file);
        let swaps = [
            ("'\\pnputil.exe'", "'\\cmd.exe'"),
            ("/delete-driver $d /uninstall", "/c if $d==oem36.inf exit 7"),
            ("/scan-devices", "/c exit 9"),
        ];
        assert_eq!(run(script, REMOVE, &swaps, &folder), "7\n");
    }

    /// Reads the driver in use on the real PC: cargo nextest run --run-ignored only network_driver --no-capture
    #[test]
    #[ignore]
    fn look_at_this_pc() {
        let started = std::time::Instant::now();
        let driver = in_use();
        println!("{driver:?}, new: {:?}, read in {:?}", is_new(), started.elapsed());
    }

    /// Downloads the real file and unpacks it, without installing it.
    #[test]
    #[ignore]
    fn the_file_is_still_there() {
        let folder = temp_dir("network-driver-real");
        let data = Data::new(&folder, "driver", &download().unwrap()).unwrap();
        let script = |work: &str, file: &Path| elevated::with_bytes(work, &data, file);
        let programs = elevated::quote(&folder.to_string_lossy());
        // Says 0 if the file is there and names the version.
        let named = "[IO.File]::ReadAllText($f+'\\e3xw10x64.inf').Contains(',10.075.0324.2025')";
        let install = format!("&($s+'\\cmd.exe') /c exit ([int]!{named})");
        let swaps = [("[Environment]::GetFolderPath('ProgramFiles')", programs.as_str()), (ADD, &install)];
        assert_eq!(run(script, INSTALL, &swaps, &folder), "0\n");
    }
}
