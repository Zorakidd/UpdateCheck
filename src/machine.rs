//! Changes to the whole PC that only an administrator can make: how services start, whether scheduled tasks are
//! enabled, and a few values under HKEY_LOCAL_MACHINE. All of one change goes in one script, so Windows asks once,
//! and the same steps read backwards put everything back.

use std::time::Duration;

use serde_json::{Value, json};

use crate::changes::Step;
use crate::elevated::{self, Ran};
use crate::services::{self, Start};
use crate::system::{self, Hive, RegData};
use crate::{applog, firewall, power, sandbox};

pub const NO_RIGHTS: &str = "Nothing changed: Windows didn't get administrator rights.";
pub const STILL_RUNNING: &str = "Windows is still working on it. Look again in a few minutes.";

/// The only keys under HKEY_LOCAL_MACHINE the app ever writes. The list of changes is a file any program of this
/// account can write, so what it names is checked against these before an administrator's script sees it.
/// With each is the one value written there, or None where values are named after programs.
const KEYS: [(&str, Option<&str>); 4] = [
    (r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run", None),
    (r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32", None),
    (r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder", None),
    (power::FAST_STARTUP_KEY, Some(power::FAST_STARTUP)),
];

/// A value under HKEY_LOCAL_MACHINE, or in a sandbox what it would have been set to.
pub fn value(key: &str, name: &str) -> Option<RegData> {
    match sandbox::pretended(&format!(r"value {key}\{name}")) {
        Some(text) => from_text(&text),
        None => system::reg_data(Hive::LocalMachine, key, name),
    }
}

/// For the sandbox's own notes: the type and the bytes, or nothing for a deleted value.
fn to_text(data: Option<&RegData>) -> String {
    match data {
        Some(data) => format!("{} {}", data.kind, hex(&data.bytes)),
        None => "none".to_owned(),
    }
}

fn from_text(text: &str) -> Option<RegData> {
    let (kind, bytes) = text.split_once(' ')?;
    let bytes = bytes.as_bytes().as_chunks::<2>().0.iter();
    let bytes = bytes.map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok());
    Some(RegData { kind: kind.parse().ok()?, bytes: bytes.collect::<Option<_>>()? })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether the step is one of those made here.
pub fn needs_admin(step: &Step) -> bool {
    !matches!(step, Step::Registry { .. } | Step::PowerPlan { .. })
}

/// The call that brings the step about, or with `back` undoes it: one of the functions in `WORK`, and its arguments.
fn call(step: &Step, back: bool) -> Result<Value, String> {
    let on = |before: bool, after: bool| if if back { before } else { after } { "/ENABLE" } else { "/DISABLE" };
    match step {
        Step::Service { name, .. } if !services::changes_service(name) => {
            Err(format!("The list of changes names a service this app never changes: {name}"))
        }
        Step::Task { path, before, after } if !services::changes_task(path, if back { *before } else { *after }) => {
            Err(format!("The list of changes names a task this app never changes: {path}"))
        }
        Step::Service { name, before, after } => {
            let start = if back { before } else { after };
            // A service that starts with Windows is started now as well.
            let verb = match start {
                Start::Auto | Start::DelayedAuto => "start",
                Start::Manual => "",
                Start::Disabled => "stop",
            };
            Ok(json!({ "do": "S", "with": [name, start.sc(), verb] }))
        }
        Step::Task { path, before, after } => Ok(json!({ "do": "T", "with": [path, on(*before, *after)] })),
        Step::Machine { key, value, before, after } => {
            let known = |(known, only): &&(&str, Option<&str>)| {
                known.eq_ignore_ascii_case(key) && only.is_none_or(|only| only.eq_ignore_ascii_case(value))
            };
            let (key, _) =
                KEYS.iter().find(known).ok_or("The list of changes names a place this app never writes to.")?;
            let data = if back { before } else { after };
            let (kind, data) = match data {
                None => ("", String::new()),
                Some(data) => match (data.kind, data.bytes.as_slice()) {
                    (3, bytes) => ("REG_BINARY", hex(bytes)),
                    (4, &[a, b, c, d]) => ("REG_DWORD", u32::from_le_bytes([a, b, c, d]).to_string()),
                    _ => return Err("The list of changes names a kind of value this app never writes.".to_owned()),
                },
            };
            Ok(json!({ "do": "V", "with": [key, value, kind, data] }))
        }
        Step::Hibernation { before, after } => {
            Ok(json!({ "do": "P", "with": [if back { before } else { after }.word()] }))
        }
        Step::Firewall { .. } => Err("Firewall rules have a script of their own.".to_owned()),
        Step::Registry { .. } | Step::PowerPlan { .. } => Err("Nothing an administrator is needed for.".to_owned()),
    }
}

/// Does every call: a function by its name, and what to give it. For each it writes the code Windows gave. The short
/// names mustn't be aliases, which PowerShell runs first.
const WORK: &str = "$w=[Environment]::SystemDirectory;\
    function S($n,$t,$g){& ($w+'\\sc.exe') config $n start= $t|Out-Null;$c=$LASTEXITCODE;\
    if($g){& ($w+'\\sc.exe') $g $n|Out-Null};$c}\
    function T($p,$s){& ($w+'\\schtasks.exe') /Change /TN $p $s|Out-Null;$LASTEXITCODE}\
    function P($s){$e=$w+'\\powercfg.exe';& $e /hibernate $(if($s -eq 'off'){'off'}else{'on'})|Out-Null;\
    $c=$LASTEXITCODE;if($c -eq 0 -and $s -ne 'off'){& $e /hibernate /type $s|Out-Null;$c=$LASTEXITCODE};$c}\
    function V($k,$v,$t,$d){$k='HKLM\\'+$k;if($t){& ($w+'\\reg.exe') add $k /v $v /t $t /d $d /f /reg:64|Out-Null}\
    else{& ($w+'\\reg.exe') delete $k /v $v /f /reg:64|Out-Null};$LASTEXITCODE}\
    foreach($r in $d){$a=@($r.with);W (& $r.do @a)}";

/// Whether every one of `count` calls went well, from the lines the script wrote.
pub fn finished(ran: Result<Ran, String>, count: usize) -> Result<(), String> {
    let message = match ran {
        Ok(Ran::Done(_, message)) => message,
        Ok(Ran::Cancelled) => return Err(NO_RIGHTS.to_owned()),
        Ok(Ran::TimedOut) => return Err(STILL_RUNNING.to_owned()),
        Err(error) => return Err(format!("Windows couldn't start: {error}")),
    };
    let codes: Vec<i64> = message.lines().filter_map(|line| line.trim().parse().ok()).collect();
    match codes.iter().find(|code| **code != 0) {
        Some(5) => Err("Windows doesn't let even an administrator change it. (error 5)".to_owned()),
        Some(code) => Err(format!("Windows couldn't change it. (error {code})")),
        None if codes.len() < count => Err("Windows stopped before it was done.".to_owned()),
        None => Ok(()),
    }
}

/// Brings the steps about as administrator, or with `back` undoes them. In a sandbox it only writes down what they
/// would have done.
pub fn apply(steps: &[&Step], back: bool) -> Result<(), String> {
    let rule = |step: &&Step| matches!(step, Step::Firewall { .. });
    let (rules, steps): (Vec<&Step>, Vec<&Step>) = steps.iter().copied().partition(rule);
    let calls: Vec<Value> = steps.iter().map(|step| call(step, back)).collect::<Result<_, _>>()?;
    if !rules.is_empty() {
        let rules = rules.iter().filter_map(|step| match step {
            Step::Firewall { id, rule } => Some((id.as_str(), rule.as_str())),
            _ => None,
        });
        firewall::apply(&rules.collect::<Vec<_>>(), back)?;
    }
    if calls.is_empty() {
        return Ok(());
    }
    if sandbox::on() {
        steps.iter().for_each(|step| pretend(step, back));
        return Ok(());
    }
    let count = calls.len();
    let calls = Value::Array(calls);
    applog::info("machine", format!("As administrator: {calls}"));
    finished(elevated::run_with("change", Duration::from_secs(120), WORK, &calls), count)
}

fn pretend(step: &Step, back: bool) {
    match step {
        Step::Service { name, before, after } => {
            sandbox::pretend(&format!("service {name}"), if back { before } else { after }.sc());
        }
        Step::Task { path, before, after } => {
            sandbox::pretend(&format!("task {path}"), if if back { *before } else { *after } { "on" } else { "off" });
        }
        Step::Machine { key, value, before, after } => {
            let data = if back { before } else { after };
            sandbox::pretend(&format!(r"value {key}\{value}"), &to_text(data.as_ref()));
        }
        Step::Hibernation { before, after } => power::pretend_hibernation(if back { *before } else { *after }),
        Step::Registry { .. } | Step::PowerPlan { .. } | Step::Firewall { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::power::Hibernation;

    fn steps() -> [Step; 3] {
        [
            Step::Service { name: "PcaSvc".to_owned(), before: Start::DelayedAuto, after: Start::Disabled },
            Step::Task { path: r"\Microsoft\Windows\WwanSvc\OobeDiscovery".to_owned(), before: true, after: false },
            Step::Machine {
                key: KEYS[0].0.to_owned(),
                value: "Maker's App".to_owned(),
                before: None,
                after: Some(RegData::binary(&[3, 0, 0xAB])),
            },
        ]
    }

    #[test]
    fn steps_become_calls_and_back() {
        let calls = |back| steps().iter().map(|step| call(step, back).unwrap()).collect::<Vec<_>>();
        let forward = calls(false);
        let call = |name: &str, with: &[&str]| json!({ "do": name, "with": with });
        let task = r"\Microsoft\Windows\WwanSvc\OobeDiscovery";
        assert_eq!(forward[0], call("S", &["PcaSvc", "disabled", "stop"]));
        assert_eq!(forward[1], call("T", &[task, "/DISABLE"]));
        assert_eq!(forward[2], call("V", &[KEYS[0].0, "Maker's App", "REG_BINARY", "0300ab"]));
        let back = calls(true);
        assert_eq!(back[0], call("S", &["PcaSvc", "delayed-auto", "start"]));
        assert_eq!(back[1], call("T", &[task, "/ENABLE"]));
        assert_eq!(back[2], call("V", &[KEYS[0].0, "Maker's App", "", ""]), "a value that wasn't there is deleted");
    }

    #[test]
    fn only_known_places_are_written_as_administrator() {
        let step = |key: &str, data: RegData| Step::Machine {
            key: key.to_owned(),
            value: "x".to_owned(),
            before: Some(data.clone()),
            after: Some(data),
        };
        assert!(call(&step(r"SYSTEM\CurrentControlSet\Services\x", RegData::dword(1)), true).is_err());
        let service = Step::Service { name: "WinDefend".to_owned(), before: Start::Disabled, after: Start::Auto };
        assert!(call(&service, true).is_err());
        let task = Step::Task { path: r"\Maker\Updater".to_owned(), before: true, after: false };
        assert!(call(&task, true).is_err());
        assert!(call(&step(KEYS[0].0, RegData { kind: 1, bytes: vec![0, 0] }), true).is_err());
        let allowed = call(&step(KEYS[1].0, RegData::dword(7)), true).unwrap();
        assert_eq!(allowed["with"], json!([KEYS[1].0, "x", "REG_DWORD", "7"]));
    }

    #[test]
    fn hibernation_and_fast_startup_go_there_and_back() {
        let step = Step::Hibernation { before: Hibernation::Full, after: Hibernation::Reduced };
        assert_eq!(call(&step, false).unwrap(), json!({ "do": "P", "with": ["reduced"] }));
        assert_eq!(call(&step, true).unwrap(), json!({ "do": "P", "with": ["full"] }));
        let fast = |value: &str| Step::Machine {
            key: power::FAST_STARTUP_KEY.to_owned(),
            value: value.to_owned(),
            before: Some(RegData::dword(1)),
            after: Some(RegData::dword(0)),
        };
        let fast_call = call(&fast(power::FAST_STARTUP), false).unwrap();
        assert_eq!(fast_call["with"], json!([power::FAST_STARTUP_KEY, "HiberbootEnabled", "REG_DWORD", "0"]));
        assert!(call(&fast("AcPolicy"), false).is_err(), "nothing else in that key");
    }

    #[test]
    fn a_failed_or_missing_code_is_told() {
        let done = |message: &str| finished(Ok(Ran::Done(0, message.to_owned())), 2);
        assert_eq!(done("0\n0\n"), Ok(()));
        assert!(done("0\n").unwrap_err().contains("stopped"));
        assert!(done("0\n5\n").unwrap_err().contains("error 5"));
        assert_eq!(finished(Ok(Ran::Cancelled), 1), Err(NO_RIGHTS.to_owned()));
    }

    #[test]
    fn values_survive_the_sandboxs_notes() {
        for data in [None, Some(RegData::dword(5)), Some(RegData::binary(&[])), Some(RegData::binary(&[2, 255]))] {
            assert_eq!(from_text(&to_text(data.as_ref())), data);
        }
    }

    #[test]
    fn the_script_fits_on_the_command_line() {
        let folder = Path::new(r"C:\Users\A name of twenty ch\AppData\Local\Temp");
        let real = elevated::Data::new(&std::env::temp_dir(), "change", b"[]").unwrap();
        let script = elevated::with_data(WORK, &real, &folder.join("UpdateCheck-change-0123456789abcdef.txt"));
        assert!(!script.contains('"'), "it goes there in double quotes");
        assert!(script.len() + folder.as_os_str().len() < elevated::LONGEST_SCRIPT, "{}", script.len());
    }

    /// Real PowerShell runs the script on `calls`, with `swaps` in it. Returns the codes and what it said.
    fn run(calls: &Value, swaps: &[(&str, &str)]) -> (Vec<String>, String) {
        let folder = crate::state::tests::temp_dir("machine-script");
        let file = folder.join("codes.txt");
        let data = elevated::Data::new(&folder, "change", calls.to_string().as_bytes()).unwrap();
        let mut work = WORK.to_owned();
        for (from, to) in swaps {
            assert!(work.contains(from), "{from}");
            work = work.replace(from, to);
        }
        let output = system::run_hidden(
            &system::powershell(),
            &["-NoProfile", "-NonInteractive", "-Command", &elevated::with_data(&work, &data, &file)],
            Duration::from_secs(60),
        )
        .unwrap();
        let said = [output.stdout, output.stderr].map(|text| String::from_utf8_lossy(&text).into_owned()).concat();
        let codes = std::fs::read_to_string(&file).unwrap_or_default();
        (codes.lines().map(str::to_owned).collect(), said)
    }

    /// The real reg.exe, but without a change: deleting a value that isn't there does nothing, whether or not the
    /// test runs as administrator.
    #[test]
    fn powershell_runs_every_call() {
        let gone = |name: &str| json!({ "do": "V", "with": [r"SOFTWARE\UpdateCheck-test-missing", name, "", ""] });
        for count in [1, 40] {
            let calls: Vec<Value> = (0..count).map(|index| gone(&format!("Maker's \u{201c}{index}\u{201d}"))).collect();
            let (codes, said) = run(&Value::Array(calls), &[]);
            assert_eq!(codes, vec!["1"; count], "{said}");
        }
    }

    /// The calls with a program that only says what it was given, in place of Windows' own.
    #[test]
    fn windows_programs_get_what_the_steps_say() {
        let mut steps = steps().to_vec();
        steps.push(Step::Hibernation { before: Hibernation::Full, after: Hibernation::Reduced });
        let calls = steps.iter().map(|step| call(step, false).unwrap()).collect::<Vec<_>>();
        let echo = "$e={[Console]::Out.WriteLine('<'+($args -join '|')+'>');$global:LASTEXITCODE=0};";
        let swaps = [
            ("|Out-Null", ""),
            ("$e=$w+'\\powercfg.exe';", echo),
            ("& ($w+'\\sc.exe')", "&$e 'sc'"),
            ("& ($w+'\\schtasks.exe')", "&$e 'schtasks'"),
            ("& ($w+'\\reg.exe')", "&$e 'reg'"),
            ("$w=[Environment]::SystemDirectory;", echo),
        ];
        let (codes, said) = run(&Value::Array(calls), &swaps);
        assert_eq!(codes, ["0"; 4], "{said}");
        let said: Vec<&str> = said.lines().map(str::trim).collect();
        let run = format!(r"HKLM\{}", KEYS[0].0);
        assert_eq!(
            said,
            [
                "<sc|config|PcaSvc|start=|disabled>".to_owned(),
                "<sc|stop|PcaSvc>".to_owned(),
                r"<schtasks|/Change|/TN|\Microsoft\Windows\WwanSvc\OobeDiscovery|/DISABLE>".to_owned(),
                format!("<reg|add|{run}|/v|Maker's App|/t|REG_BINARY|/d|0300ab|/f|/reg:64>"),
                "</hibernate|on>".to_owned(),
                "</hibernate|/type|reduced>".to_owned(),
            ]
        );
    }
}
