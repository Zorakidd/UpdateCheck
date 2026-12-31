//! Changes to the whole PC that only an administrator can make: how services start, whether scheduled tasks are
//! enabled, where updates come from and what tuning guides left behind. All of one change goes in one script, so
//! Windows asks once, and the same steps read backwards put everything back.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::changes::Step;
use crate::elevated::{self, Ran};
use crate::services::{self, Start};
use crate::{applog, delivery, firewall, network_driver, sandbox, tips, tweaks};

pub const NO_RIGHTS: &str = "Nothing changed: Windows didn't get administrator rights.";
/// PowerShell runs no more than simple commands on this PC, which App Control for Business can see to.
pub const NOT_ALLOWED: &str =
    "Nothing changed: Windows doesn't let this app's scripts run on this PC. An organization may be in charge of that.";
/// What a script writes for a firewall rule that isn't to be removed after all.
pub const LEFT_ALONE: i64 = -1;
pub const STILL_RUNNING: &str = "Windows is still working on it. Look again in a few minutes.";
/// What DISM ends with where an update or the removal of a part of Windows waits for a restart.
pub const RESTART_PENDING: u32 = 0x800F_0806;

/// What DISM's code means, where the user can do something about it.
pub fn dism_advice(code: u32) -> Option<String> {
    match code {
        RESTART_PENDING => {
            let text = "Windows is waiting for a restart to finish an earlier change. Restart the PC, then try again.";
            Some(text.to_owned())
        }
        // Windows' own copy of its files is damaged, or a file is missing there.
        0x8007_3712 | 0x800F_081F => Some(format!(
            "Some of Windows' own files are damaged. Use Repair Windows in Settings, then try again. \
             (error 0x{code:08X})"
        )),
        _ => None,
    }
}

/// Whether the step is one of those made here.
pub fn needs_admin(step: &Step) -> bool {
    match step {
        Step::Registry { .. }
        | Step::NightLight { .. }
        | Step::NightColor { .. }
        | Step::Sound { .. }
        | Step::RefreshRate { .. }
        | Step::Store { .. }
        | Step::Power { .. }
        | Step::Folders { .. } => false,
        Step::Task { path, .. } => !tips::has(path),
        Step::Service { .. }
        | Step::Firewall { .. }
        | Step::Downloads { .. }
        | Step::Driver { .. }
        | Step::Tweak { .. } => true,
    }
}

/// The call that brings the step about, or with `back` undoes it: one of the functions in `WORK`, and its arguments.
fn call(step: &Step, back: bool) -> Result<Value, String> {
    match step {
        Step::Service { name, .. } if !services::changes_service(name) => {
            Err(format!("The list of changes names a service this app never changes: {name}"))
        }
        Step::Task { path, .. } if !services::changes_task(path) => {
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
            Ok(service(name, *start, verb))
        }
        Step::Task { path, before, after } => Ok(task(path, if back { *before } else { *after })),
        Step::Downloads { before, after } => match if back { *before } else { *after } {
            mode if delivery::can_set(mode) => Ok(json!({ "do": "D", "with": [mode] })),
            mode => Err(format!("The list of changes names a mode this app never sets: {mode}")),
        },
        Step::Tweak { place, before, after, .. } => tweaks::call(place, before, after, back),
        Step::Firewall { .. } | Step::Driver { .. } => Err("It has a script of its own.".to_owned()),
        Step::Registry { .. }
        | Step::NightLight { .. }
        | Step::NightColor { .. }
        | Step::Sound { .. }
        | Step::RefreshRate { .. }
        | Step::Store { .. }
        | Step::Power { .. }
        | Step::Folders { .. } => Err("Nothing an administrator is needed for.".to_owned()),
    }
}

/// Does every call: a function by its name, and what to give it. For each it writes the code Windows gave. The short
/// names mustn't be aliases, which PowerShell runs first. `U` runs a program, by its full path, and `X` one of Windows'
/// own. PowerShell only waits for a program with a window if something reads what it writes. `D` writes what Settings
/// writes for where updates come from: the mode, and 8 as the one who set it. `SetDownloadMode`, Windows' own method
/// for this, notes a 9 there, and Settings then locks its switch as "managed by your organization".
const WORK: &str = "$w=[Environment]::SystemDirectory;\
    function U($p){&$p @args|Out-Null;$LASTEXITCODE}\
    function X($p){U ($w+'\\'+$p+'.exe') @args}\
    function S($n,$t,$g){X sc config $n start= $t;if($g){$null=X sc $g $n}}\
    function T($p,$s){X schtasks /Change /TN $p $s}\
    function F($o,$n){X Dism /Online /NoRestart /Quiet $o $n}\
    function D($m){\
    $k='HKU\\S-1-5-20\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\DeliveryOptimization\\Settings';\
    $c=V $k DownloadMode REG_DWORD ([string]$m);if($c){$c}else{V $k DownloadModeProvider REG_DWORD 8}}\
    function V($k,$n,$t,$v){$a='delete',$k,'/v',$n,'/f';if($t){$a[0]='add';$a+='/t',$t};if($v){$a+='/d',$v};X reg @a}\
    function B($o,$v){$a='/deletevalue','{current}',$o;if($v){$a[0]='/set';$a+=$v};X bcdedit @a}\
    function N($v){X netsh interface tcp set global ('autotuninglevel='+$v)}\
    foreach($r in $d){$a=@($r.with);W(&$r.do @a)}";

/// The call of a service: how it is to start, and what `sc` is to do with it now, such as "stop", or nothing.
pub fn service(name: &str, start: Start, verb: &str) -> Value {
    json!({ "do": "S", "with": [name, start.sc(), verb] })
}

/// The call that turns a task, by its full path, on or off.
pub fn task(path: &str, on: bool) -> Value {
    json!({ "do": "T", "with": [path, if on { "/ENABLE" } else { "/DISABLE" }] })
}

/// The call of a program's own uninstaller, and what to give it. It is someone else's program, so it had better be the
/// last call: should it never end, the others are done.
pub fn uninstaller(program: &Path, arguments: &[String]) -> Value {
    let program = program.to_string_lossy();
    let with: Vec<&str> = std::iter::once(&*program).chain(arguments.iter().map(String::as_str)).collect();
    json!({ "do": "U", "with": with })
}

/// The call of DISM with an option, and what it is for: `kind`, such as "/FeatureName:", and its name.
pub fn dism(option: &str, kind: &str, name: &str) -> Value {
    json!({ "do": "F", "with": [option, format!("{kind}{name}")] })
}

/// The call that sets a value under HKEY_LOCAL_MACHINE, or deletes it if there is no `kind`.
pub fn value(key: &str, name: &str, kind: &str, data: &str) -> Value {
    json!({ "do": "V", "with": [format!(r"HKLM\{key}"), name, kind, data] })
}

/// The call that sets an option this Windows is started with, or takes it away if `to` is empty.
pub fn boot_option(option: &str, to: &str) -> Value {
    json!({ "do": "B", "with": [option, to] })
}

/// The call that sets how much a download may have under way, by netsh's word for it.
pub fn receive_window(to: &str) -> Value {
    json!({ "do": "N", "with": [to] })
}

/// Runs the calls as administrator. For each, in turn, the message has the code Windows gave.
pub fn run(purpose: &str, timeout: Duration, calls: Vec<Value>) -> Result<Ran, String> {
    let calls = Value::Array(calls);
    applog::info("machine", format!("As administrator: {calls}"));
    elevated::run_with(purpose, timeout, WORK, &calls)
}

/// The codes in a script's message, in the order of the calls.
pub fn codes(message: &str) -> Vec<i64> {
    message.lines().filter_map(|line| line.trim().parse().ok()).collect()
}

/// Why the steps weren't all made.
#[derive(Debug)]
pub struct Failed {
    /// For the user.
    pub error: String,
    /// The steps that certainly weren't made.
    pub refused: Vec<Step>,
}

/// The steps the script certainly didn't make. One it wrote no code for may have been made.
fn refused(ran: &Result<Ran, String>, steps: &[&Step]) -> Vec<Step> {
    let all = || steps.iter().copied().cloned().collect();
    match ran {
        Ok(Ran::Done(elevated::RESTRICTED, _)) => all(),
        Ok(Ran::Done(_, message)) => {
            steps.iter().zip(codes(message)).filter(|(_, code)| *code != 0).map(|(step, _)| (*step).clone()).collect()
        }
        Ok(Ran::TimedOut(_)) => Vec::new(),
        Ok(Ran::Cancelled) | Err(_) => all(),
    }
}

/// Whether every one of `count` calls went well, from the lines the script wrote.
pub fn finished(ran: Result<Ran, String>, count: usize) -> Result<(), String> {
    let message = match ran {
        Ok(Ran::Done(elevated::RESTRICTED, _)) => return Err(NOT_ALLOWED.to_owned()),
        Ok(Ran::Done(_, message)) => message,
        Ok(Ran::Cancelled) => return Err(NO_RIGHTS.to_owned()),
        Ok(Ran::TimedOut(_)) => return Err(STILL_RUNNING.to_owned()),
        Err(error) => return Err(format!("Windows couldn't start PowerShell: {error}")),
    };
    let codes = codes(&message);
    match codes.iter().find(|code| **code != 0) {
        Some(5) => Err("Windows doesn't let even an administrator change it. (error 5)".to_owned()),
        Some(&LEFT_ALONE) => {
            Err("A program is back or its rule was changed in the meantime, so that rule stays.".to_owned())
        }
        Some(code) => Err(format!("Windows couldn't change it. (error {code})")),
        None if codes.len() < count => Err("Windows stopped before it was done.".to_owned()),
        None => Ok(()),
    }
}

/// Brings the steps about as administrator, or with `back` undoes them. In a sandbox it only writes down what they
/// would have done.
pub fn apply(steps: &[&Step], back: bool) -> Result<(), Failed> {
    apply_each(&[steps], back).pop().unwrap_or(Ok(()))
}

/// Does the same for several changes, each given by its steps, with a single question from Windows for all that the
/// script does. What goes wrong with one of them doesn't keep the others from being made.
pub fn apply_each(changes: &[&[&Step]], back: bool) -> Vec<Result<(), Failed>> {
    let mut calls = Vec::new();
    // Of each, how many calls come before its own, and the steps these are for.
    let mut parts = Vec::new();
    for steps in changes {
        let first = calls.len();
        parts.push(prepare(steps, back).map(|(steps, its_calls)| {
            calls.extend(its_calls);
            (first, steps)
        }));
    }
    let ran = (!calls.is_empty() && !sandbox::on()).then(|| run("change", Duration::from_secs(120), calls));
    let end = |(first, steps): (usize, Vec<&Step>)| match &ran {
        Some(ran) if !steps.is_empty() => judge(part_of(ran, first, steps.len()), &steps, back),
        Some(_) => Ok(()),
        None => {
            steps.iter().for_each(|step| pretend(step, back));
            Ok(())
        }
    };
    parts.into_iter().map(|part| part.and_then(&end)).collect()
}

/// Makes the steps that need a script of their own. Returns the others, and the calls for them.
fn prepare<'a>(steps: &[&'a Step], back: bool) -> Result<(Vec<&'a Step>, Vec<Value>), Failed> {
    let some = |error: String| Failed { error, refused: Vec::new() };
    let none = |error: String| Failed { error, refused: steps.iter().copied().cloned().collect() };
    let own_script = |step: &&Step| matches!(step, Step::Firewall { .. } | Step::Driver { .. });
    let (own, steps): (Vec<&Step>, Vec<&Step>) = steps.iter().copied().partition(own_script);
    let calls = steps.iter().map(|step| call(step, back)).collect::<Result<_, _>>().map_err(none)?;
    let mut rules = Vec::new();
    for step in own {
        match step {
            Step::Firewall { id, rule } => rules.push((id.as_str(), rule.as_str())),
            Step::Driver { before, .. } => network_driver::apply(before, back).map_err(some)?,
            _ => {}
        }
    }
    if !rules.is_empty() {
        firewall::apply(&rules, back).map_err(some)?;
    }
    Ok((steps, calls))
}

/// What the script said about `count` of its calls, after the `first` ones. Once it has a code for each of them, they
/// are through, even if it is still at a later one.
fn part_of(ran: &Result<Ran, String>, first: usize, count: usize) -> Result<Ran, String> {
    let its_codes =
        |message: &str| -> Vec<String> { codes(message).iter().skip(first).take(count).map(i64::to_string).collect() };
    match ran {
        Ok(Ran::Done(code, message)) => Ok(Ran::Done(*code, its_codes(message).join("\n"))),
        Ok(Ran::TimedOut(message)) => {
            let codes = its_codes(message);
            let message = codes.join("\n");
            Ok(if codes.len() == count { Ran::Done(0, message) } else { Ran::TimedOut(message) })
        }
        Ok(Ran::Cancelled) => Ok(Ran::Cancelled),
        Err(error) => Err(error.clone()),
    }
}

/// How a change went, from what the script said about its steps.
fn judge(ran: Result<Ran, String>, steps: &[&Step], back: bool) -> Result<(), Failed> {
    let refused = refused(&ran, steps);
    finished(ran, steps.len()).map_err(|error| Failed { error, refused })?;
    // An organization's policy goes before what was set here.
    let kept = |step: &&Step| match step {
        Step::Downloads { before, after } => delivery::stays_other_than(if back { *before } else { *after }),
        _ => false,
    };
    if steps.iter().any(kept) {
        let error =
            "Windows took the setting but goes on as before. An organization may be in charge of it.".to_owned();
        return Err(Failed { error, refused: Vec::new() });
    }
    Ok(())
}

fn pretend(step: &Step, back: bool) {
    match step {
        Step::Service { name, before, after } => {
            sandbox::pretend(&format!("service {name}"), if back { before } else { after }.sc());
        }
        Step::Task { path, before, after } => {
            sandbox::pretend(&format!("task {path}"), if if back { *before } else { *after } { "on" } else { "off" });
        }
        Step::Downloads { before, after } => delivery::pretend(if back { *before } else { *after }),
        Step::Tweak { place, before, after, .. } => tweaks::pretend(place, if back { before } else { after }),
        Step::Registry { .. }
        | Step::Firewall { .. }
        | Step::Driver { .. }
        | Step::NightLight { .. }
        | Step::NightColor { .. }
        | Step::Sound { .. }
        | Step::RefreshRate { .. }
        | Step::Store { .. }
        | Step::Power { .. }
        | Step::Folders { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::system;

    fn steps() -> [Step; 2] {
        [
            Step::Service { name: "PcaSvc".to_owned(), before: Start::DelayedAuto, after: Start::Disabled },
            Step::Task { path: r"\Microsoft\Windows\WwanSvc\OobeDiscovery".to_owned(), before: true, after: false },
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
        let back = calls(true);
        assert_eq!(back[0], call("S", &["PcaSvc", "delayed-auto", "start"]));
        assert_eq!(back[1], call("T", &[task, "/ENABLE"]));
    }

    #[test]
    fn what_windows_refused_is_known() {
        let [service, task] = steps();
        let refused = |ran| refused(&ran, &[&service, &task]);
        assert_eq!(refused(Ok(Ran::Done(0, "0\r\n1\r\n".to_owned()))), std::slice::from_ref(&task));
        assert!(refused(Ok(Ran::Done(0, "0\r\n".to_owned()))).is_empty(), "the script may have ended in the middle");
        assert!(refused(Ok(Ran::TimedOut(String::new()))).is_empty());
        assert_eq!(refused(Ok(Ran::Cancelled)), steps());
        assert_eq!(refused(Ok(Ran::Done(elevated::RESTRICTED, String::new()))), steps());
        assert_eq!(refused(Err("no".to_owned())), steps());
    }

    #[test]
    fn each_change_goes_by_its_own_codes() {
        let went = |ran: &Result<Ran, String>, first, count| finished(part_of(ran, first, count), count);
        let done = Ok(Ran::Done(0, "0\r\n5\r\n0\r\n0\r\n".to_owned()));
        assert_eq!(went(&done, 0, 1), Ok(()));
        assert!(went(&done, 1, 1).unwrap_err().contains("error 5"));
        assert_eq!(went(&done, 2, 2), Ok(()));
        assert!(went(&done, 3, 2).unwrap_err().contains("stopped"));
        // Still at the last one, but through with those before it.
        let late = Ok(Ran::TimedOut("0\n5\n".to_owned()));
        assert_eq!(went(&late, 0, 1), Ok(()));
        assert!(went(&late, 1, 1).unwrap_err().contains("error 5"));
        assert_eq!(went(&late, 2, 1), Err(STILL_RUNNING.to_owned()));
        assert_eq!(went(&Ok(Ran::Cancelled), 1, 1), Err(NO_RIGHTS.to_owned()));
        // What isn't the app's to change is never run, and is told of each.
        let service = Step::Service { name: "WinDefend".to_owned(), before: Start::Auto, after: Start::Disabled };
        let results = apply_each(&[&[&service], &[], &[&service]], false);
        assert!(results[1].is_ok() && results.len() == 3);
        assert_eq!(results[2].as_ref().unwrap_err().refused, [service]);
    }

    #[test]
    fn only_what_the_app_changes_is_done_as_administrator() {
        let service = Step::Service { name: "WinDefend".to_owned(), before: Start::Disabled, after: Start::Auto };
        assert!(call(&service, true).is_err());
        let task = Step::Task { path: r"\Maker\Updater".to_owned(), before: true, after: false };
        assert!(call(&task, true).is_err());
        assert!(call(&Step::Downloads { before: 100, after: 0 }, true).is_err());
    }

    #[test]
    fn only_the_accounts_own_tasks_for_tips_need_no_administrator() {
        let task = |account: &str| Step::Task {
            path: format!(r"\SoftLanding\{account}\SoftLandingCreativeManagementTask"),
            before: true,
            after: false,
        };
        let own = task(&system::account_sid().unwrap());
        assert!(!needs_admin(&own) && call(&own, true).is_err());
        let other = task("S-1-5-21-1-2-3-1001");
        assert!(needs_admin(&other) && call(&other, true).is_err());
    }

    #[test]
    fn a_failed_or_missing_code_is_told() {
        let done = |message: &str| finished(Ok(Ran::Done(0, message.to_owned())), 2);
        assert_eq!(done("0\n0\n"), Ok(()));
        assert!(done("0\n").unwrap_err().contains("stopped"));
        assert!(done("0\n-1\n").unwrap_err().contains("stays"));
        assert!(done("0\n5\n").unwrap_err().contains("error 5"));
        assert_eq!(finished(Ok(Ran::Cancelled), 1), Err(NO_RIGHTS.to_owned()));
        let restricted = Ok(Ran::Done(elevated::RESTRICTED, String::new()));
        assert_eq!(finished(restricted, 1), Err(NOT_ALLOWED.to_owned()));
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

    /// The real schtasks.exe, but without a change: there is no such task, whether or not the test runs as
    /// administrator.
    #[test]
    fn powershell_runs_every_call() {
        let gone =
            |name: &str| json!({ "do": "T", "with": [format!(r"\UpdateCheck-test-missing\{name}"), "/DISABLE"] });
        for count in [1, 40] {
            let calls: Vec<Value> = (0..count).map(|index| gone(&format!("Maker's \u{201c}{index}\u{201d}"))).collect();
            let (codes, said) = run(&Value::Array(calls), &[]);
            assert_eq!(codes, vec!["1"; count], "{said}");
        }
    }

    /// The real sc.exe, but without a change: there is no such service. It says so only if it got the name whole.
    #[test]
    fn a_service_with_spaces_in_its_name_stays_one() {
        let calls = json!([service("UpdateCheck test missing 3", Start::Disabled, "stop")]);
        let (codes, said) = run(&calls, &[]);
        assert_eq!(codes, ["1060"], "{said}");
    }

    /// The real regsvr32.exe, which has a window and ends with 3 for a file that isn't there, but only once it has
    /// looked. And what a program is given gets there as it is.
    #[test]
    fn a_program_with_a_window_is_waited_for() {
        let windows = system::windows_dir().join("System32");
        let call = |program: &str, arguments: &[&str]| {
            uninstaller(&windows.join(program), &arguments.iter().map(|text| (*text).to_owned()).collect::<Vec<_>>())
        };
        let calls = json!([
            call("regsvr32.exe", &["/s", r"C:\UpdateCheck test missing\none.dll"]),
            call("cmd.exe", &["/d", "/c", "exit", "19"]),
        ]);
        let (codes, said) = run(&calls, &[]);
        assert_eq!(codes, ["3", "19"], "{said}");
        let (codes, said) = told(&json!([call("setup.exe", &["--uninstall", "--channel=stable"])]), 19);
        assert_eq!(codes, ["19"], "{said:?}");
        assert!(said[0].ends_with(r"\System32\setup.exe|--uninstall|--channel=stable>"), "{said:?}");
    }

    /// Runs the calls with a program that only says what it was given and ends with `code`, in place of Windows' own.
    /// Returns the codes and the lines it said.
    fn told(calls: &Value, code: u32) -> (Vec<String>, Vec<String>) {
        let echo = format!("$e={{[Console]::Out.WriteLine('<'+($args -join '|')+'>');$global:LASTEXITCODE={code}}};");
        let directory = "$w=[Environment]::SystemDirectory;";
        let swaps = [("&$p @args|Out-Null", "&$e $p @args"), ("($w+'\\'+$p+'.exe')", "$p"), (directory, echo.as_str())];
        let (codes, said) = run(calls, &swaps);
        (codes, said.lines().map(|line| line.trim().to_owned()).collect())
    }

    #[test]
    fn where_updates_come_from_is_set_the_way_settings_does_it() {
        let step = Step::Downloads { before: 3, after: 0 };
        let calls = Value::Array([false, true].map(|back| call(&step, back).unwrap()).to_vec());
        let key = r"HKU\S-1-5-20\SOFTWARE\Microsoft\Windows\CurrentVersion\DeliveryOptimization\Settings";
        let add = |name: &str, data: u8| format!("<reg|add|{key}|/v|{name}|/f|/t|REG_DWORD|/d|{data}>");
        let provider = || add("DownloadModeProvider", 8);
        let (codes, said) = told(&calls, 0);
        assert_eq!(codes, ["0", "0"], "{said:?}");
        assert_eq!(said, [add("DownloadMode", 0), provider(), add("DownloadMode", 3), provider()]);
        // Where Windows refuses the mode, nobody has set it.
        let (codes, said) = told(&calls, 5);
        assert_eq!(codes, ["5", "5"], "{said:?}");
        assert_eq!(said, [add("DownloadMode", 0), add("DownloadMode", 3)]);
    }

    #[test]
    fn windows_programs_get_what_the_steps_say() {
        let mut calls = steps().iter().map(|step| call(step, false).unwrap()).collect::<Vec<_>>();
        calls.push(dism("/Remove-Capability", "/CapabilityName:", "Browser.InternetExplorer~~~~0.0.11.0"));
        calls.push(value(r"SOFTWARE\Two words", "Two words", "REG_SZ", "Medium"));
        calls.push(value(r"SYSTEM\Key", "Files", "REG_MULTI_SZ", ""));
        calls.push(value(r"SYSTEM\Key", "Gone", "", ""));
        calls.push(boot_option("useplatformclock", ""));
        calls.push(boot_option("useplatformclock", "yes"));
        calls.push(receive_window("normal"));
        let (codes, said) = told(&Value::Array(calls), 0);
        assert_eq!(codes, ["0"; 9], "{said:?}");
        assert_eq!(
            said,
            [
                "<sc|config|PcaSvc|start=|disabled>",
                "<sc|stop|PcaSvc>",
                r"<schtasks|/Change|/TN|\Microsoft\Windows\WwanSvc\OobeDiscovery|/DISABLE>",
                "<Dism|/Online|/NoRestart|/Quiet|/Remove-Capability|/CapabilityName:Browser.InternetExplorer~~~~0.0.11.0>",
                r"<reg|add|HKLM\SOFTWARE\Two words|/v|Two words|/f|/t|REG_SZ|/d|Medium>",
                r"<reg|add|HKLM\SYSTEM\Key|/v|Files|/f|/t|REG_MULTI_SZ>",
                r"<reg|delete|HKLM\SYSTEM\Key|/v|Gone|/f>",
                "<bcdedit|/deletevalue|{current}|useplatformclock>",
                "<bcdedit|/set|{current}|useplatformclock|yes>",
                "<netsh|interface|tcp|set|global|autotuninglevel=normal>",
            ]
        );
    }
}
