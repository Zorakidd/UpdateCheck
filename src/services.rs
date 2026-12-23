//! Services, scheduled tasks and optional features of Windows that most PCs never need. They belong to the whole
//! PC rather than to one account, so only an administrator can change them: everything chosen goes into one
//! script, and Windows asks once. Services and tasks are turned off, and undoing the change turns them on again;
//! features are removed, and Windows Features installs them again.
//!
//! Only what is on the list below is ever offered, and only while it is on. Reading what is on needs no
//! administrator rights.

use std::cell::OnceCell;
use std::path::Path;
use std::time::Duration;

use crate::applog;
use crate::apps::Outcome;
use crate::changes::{self, Change, Step};
use crate::elevated::{self, Ran, quote};
use crate::machine::{NO_RIGHTS, STILL_RUNNING};
use crate::programs;
use crate::sandbox;
use crate::state::{self, Now};
use crate::system::{self, Hive};

/// How a service starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Auto,
    DelayedAuto,
    Manual,
    Disabled,
}

impl Start {
    const ALL: [Start; 4] = [Start::Auto, Start::DelayedAuto, Start::Manual, Start::Disabled];

    pub fn from_sc(name: &str) -> Option<Start> {
        Start::ALL.into_iter().find(|start| start.sc() == name)
    }

    /// As `sc config` names it.
    pub fn sc(self) -> &'static str {
        match self {
            Start::Auto => "auto",
            Start::DelayedAuto => "delayed-auto",
            Start::Manual => "demand",
            Start::Disabled => "disabled",
        }
    }

    /// Its Start value in the registry. A delayed start is an automatic one with a value of its own beside it.
    fn value(self) -> u32 {
        match self {
            Start::Auto | Start::DelayedAuto => 2,
            Start::Manual => 3,
            Start::Disabled => 4,
        }
    }
}

struct Service {
    name: &'static str,
    /// What turning it off sets.
    off: Start,
}

/// An optional feature of Windows, by its name and a file in System32 only it has.
struct Feature {
    name: &'static str,
    file: &'static str,
}

struct Spec {
    /// Its key in the list and among the apps set aside with Ignore: the name Windows gives it.
    key: &'static str,
    name: &'static str,
    note: &'static str,
    recommended: bool,
    /// Whether only desktop PCs are offered it.
    desktop_only: bool,
    services: &'static [Service],
    /// Below \Microsoft\Windows\ in Task Scheduler.
    tasks: &'static [&'static str],
    feature: Option<Feature>,
}

const PARTS: [Spec; 9] = [
    Spec {
        key: "DiagTrack",
        name: "Telemetry",
        note: "Sends Microsoft data about how the PC is used, and asks for feedback now and then. Windows works the \
               same without it.",
        recommended: true,
        desktop_only: false,
        services: &[Service { name: "DiagTrack", off: Start::Disabled }],
        tasks: &[
            r"Customer Experience Improvement Program\Consolidator",
            r"Customer Experience Improvement Program\UsbCeip",
            r"Feedback\Siuf\DmClient",
            r"Feedback\Siuf\DmClientOnScenarioDownload",
        ],
        feature: None,
    },
    Spec {
        key: "PcaSvc",
        name: "Program Compatibility Assistant",
        note: "Watches the programs you start, to offer other settings when an old one seems to fail. Programs run \
               the same without it.",
        recommended: false,
        desktop_only: false,
        services: &[Service { name: "PcaSvc", off: Start::Disabled }],
        tasks: &[],
        feature: None,
    },
    Spec {
        key: "WMIRegistrationService",
        name: "Intel ME WMI provider",
        note: "Lets software that manages a company's PCs read Intel's Management Engine. Hardly anyone at home \
               uses it.",
        recommended: false,
        desktop_only: false,
        services: &[Service { name: "WMIRegistrationService", off: Start::Disabled }],
        tasks: &[],
        feature: None,
    },
    Spec {
        key: "lfsvc",
        name: "Location service",
        note: "Tells apps and websites where the PC is. A desktop PC rarely needs that: weather and maps ask for \
               your town instead.",
        recommended: false,
        desktop_only: true,
        services: &[Service { name: "lfsvc", off: Start::Disabled }],
        tasks: &[],
        feature: None,
    },
    Spec {
        key: "WSAIFabricSvc",
        name: "Windows AI components",
        note: "Starts with Windows to host its built-in AI features. Set to start only when something asks for it.",
        recommended: false,
        desktop_only: false,
        services: &[Service { name: "WSAIFabricSvc", off: Start::Manual }],
        tasks: &[],
        feature: None,
    },
    Spec {
        key: "MapsBroker",
        name: "Offline maps",
        note: "Keeps maps downloaded for use without internet up to date. Maps in the browser don't need it.",
        recommended: false,
        desktop_only: false,
        services: &[Service { name: "MapsBroker", off: Start::Disabled }],
        tasks: &[r"Maps\MapsToastTask", r"Maps\MapsUpdateTask"],
        feature: None,
    },
    Spec {
        key: "OobeDiscovery",
        name: "Mobile broadband search",
        note: "Looks for a mobile data modem. Only PCs with a SIM card need it.",
        recommended: false,
        desktop_only: false,
        services: &[],
        tasks: &[r"WwanSvc\OobeDiscovery"],
        feature: None,
    },
    Spec {
        key: "WorkFolders-Client",
        name: "Work Folders",
        note: "Syncs files with a company's file server. Hardly anyone at home uses it.",
        recommended: false,
        desktop_only: false,
        services: &[],
        tasks: &[],
        feature: Some(Feature { name: "WorkFolders-Client", file: "WorkFolders.exe" }),
    },
    Spec {
        key: "SmbDirect",
        name: "SMB Direct",
        note: "File sharing over the RDMA network cards of servers. Normal file sharing stays.",
        recommended: false,
        desktop_only: false,
        services: &[],
        tasks: &[],
        feature: Some(Feature { name: "SmbDirect", file: r"drivers\smbdirect.sys" }),
    },
];

/// A part of Windows on the list.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Part(usize);

impl std::fmt::Debug for Part {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.spec().key)
    }
}

impl Part {
    pub fn all() -> impl Iterator<Item = Part> {
        (0..PARTS.len()).map(Part)
    }

    fn spec(self) -> &'static Spec {
        &PARTS[self.0]
    }

    pub fn key(self) -> &'static str {
        self.spec().key
    }

    pub fn name(self) -> &'static str {
        self.spec().name
    }

    pub fn note(self) -> &'static str {
        self.spec().note
    }

    pub fn recommended(self) -> bool {
        self.spec().recommended
    }

    /// Whether it is turned off rather than removed.
    pub fn turns_off(self) -> bool {
        self.spec().feature.is_none()
    }
}

// What is on.

const SERVICES: &str = r"SYSTEM\CurrentControlSet\Services";
const TASKS: &str = r"\Microsoft\Windows\";
const BIOS: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
/// The kinds of case SMBIOS has for PCs that stay in one place: desktops and towers, all-in-ones, servers and
/// mini PCs.
const DESKTOP_CASES: [u32; 12] = [3, 4, 5, 6, 7, 13, 15, 16, 17, 23, 24, 35];
/// What Windows says of the battery of a PC that has none.
const NO_BATTERY: u8 = 128;

/// What the PC says about a part's pieces, in the order the list names them: each service's Start value, and
/// whether each task is enabled. None where a piece isn't there. `feature` is whether the feature's file is.
#[derive(Default)]
struct Pieces {
    services: Vec<Option<u32>>,
    tasks: Vec<Option<bool>>,
    feature: bool,
}

/// Whether a part is on, which any of its pieces being on makes it. One the PC doesn't have is not. A feature is on
/// while it is there.
fn is_on(spec: &Spec, pieces: &Pieces) -> bool {
    let mut services = spec.services.iter().zip(&pieces.services);
    services.any(|(service, start)| start.is_some_and(|start| start < service.off.value()))
        || pieces.tasks.contains(&Some(true))
        || pieces.feature
}

/// How a part that isn't off is right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    On,
    /// Removed, but still there until Windows restarts.
    Leaving,
}

/// The parts that are on, or still there until Windows restarts. Location is left out unless the PC is surely a
/// desktop, as a laptop needs it on the way.
pub fn scan() -> Vec<(Part, State)> {
    let desktop = is_desktop(system::reg_dword(Hive::LocalMachine, BIOS, "EnclosureType"), has_battery());
    let parts: Vec<Part> = Part::all().filter(|part| desktop || !part.spec().desktop_only).collect();
    let paths: Vec<String> =
        parts.iter().flat_map(|part| part.spec().tasks).map(|task| format!("{TASKS}{task}")).collect();
    let mut tasks = tasks_enabled(&paths).into_iter();
    // Read once, and only if a feature is there.
    let changes = OnceCell::new();
    let changes = || changes.get_or_init(|| changes::journal().list().unwrap_or_default());
    parts
        .into_iter()
        .filter_map(|part| {
            let spec = part.spec();
            let pieces = Pieces {
                services: spec.services.iter().map(|service| service_start(service.name)).collect(),
                tasks: spec.tasks.iter().map(|_| tasks.next().flatten()).collect(),
                feature: spec.feature.as_ref().is_some_and(feature_there),
            };
            let leaving = pieces.feature && removed_since(part.name(), changes(), last_restart());
            is_on(spec, &pieces).then_some((part, if leaving { State::Leaving } else { State::On }))
        })
        .collect()
}

/// Whether the feature was removed after the last restart. Windows only deletes its files at the next one.
fn removed_since(name: &str, changes: &[Change], restart: Now) -> bool {
    let title = removed_title(name);
    changes.iter().any(|change| change.title == title && change.at > restart)
}

fn removed_title(name: &str) -> String {
    format!("Removed {name}")
}

/// When Windows last started afresh. Shutting down with fast startup on isn't that, and doesn't count here either.
fn last_restart() -> Now {
    // SAFETY: Takes nothing and only returns a number.
    let running = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    state::local_now() - chrono::Duration::milliseconds(running.cast_signed())
}

fn service_start(name: &str) -> Option<u32> {
    start_of(name).map(Start::value)
}

/// How the service starts now: none where it isn't there, or is one of the drivers Windows starts by itself.
pub fn start_of(name: &str) -> Option<Start> {
    if let Some(start) = sandbox::pretended(&format!("service {name}")).and_then(|start| Start::from_sc(&start)) {
        return Some(start);
    }
    let key = format!(r"{SERVICES}\{name}");
    match system::reg_dword(Hive::LocalMachine, &key, "Start")? {
        2 if system::reg_dword(Hive::LocalMachine, &key, "DelayedAutostart") == Some(1) => Some(Start::DelayedAuto),
        2 => Some(Start::Auto),
        3 => Some(Start::Manual),
        4 => Some(Start::Disabled),
        _ => None,
    }
}

/// Runs the script for the plans as administrator, or, in a sandbox, only writes down what it would have done.
fn run(plans: &[Plan], timeout: Duration) -> Result<Ran, String> {
    if !sandbox::on() {
        return elevated::run("services", timeout, |message_file| script(plans, message_file));
    }
    let mut message = String::new();
    for plan in plans.iter().filter(|plan| !plan.is_empty()) {
        for (name, _, start) in &plan.services {
            sandbox::pretend(&format!("service {name}"), start.sc());
        }
        for task in &plan.tasks {
            sandbox::pretend(&format!("task {TASKS}{task}"), "off");
        }
        message.push_str(&format!("{} 0\n", plan.key));
    }
    Ok(Ran::Done(0, message))
}

fn feature_there(feature: &Feature) -> bool {
    system::system32(feature.file).exists()
}

/// Whether the PC is a desktop, by the case its maker put into the BIOS. No battery alone doesn't make it one, as
/// a laptop's can be taken out, and a PC that doesn't say its case could be a laptop.
fn is_desktop(case: Option<u32>, battery: bool) -> bool {
    // The highest bit says whether the case has a lock.
    !battery && case.is_some_and(|case| DESKTOP_CASES.contains(&(case & 0x7F)))
}

/// Whether there is a battery, or Windows can't say.
fn has_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    // SAFETY: A plain struct, which the call fills in.
    let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    // SAFETY: The pointer is to the struct above, which outlives the call.
    let read = unsafe { GetSystemPowerStatus(&mut status) } != 0;
    !(read && status.BatteryFlag == NO_BATTERY)
}

/// Whether each task, by its full path, is enabled: none where it isn't there or Task Scheduler can't say.
pub fn tasks_enabled(paths: &[String]) -> Vec<Option<bool>> {
    if paths.is_empty() {
        return Vec::new();
    }
    let states = system::with_scheduler(|scheduler| {
        // SAFETY: COM runs on this thread for as long as the scheduler is lent.
        let root = unsafe { scheduler.GetFolder(&r"\".into())? };
        let enabled = |path: &String| {
            // SAFETY: As above.
            unsafe { root.GetTask(&path.as_str().into()).and_then(|task| task.Enabled()) }
        };
        Ok(paths.iter().map(|path| enabled(path).ok().map(|enabled| enabled.as_bool())).collect())
    });
    let mut states = states.unwrap_or_else(|error| {
        applog::warning("services", error);
        vec![None; paths.len()]
    });
    for (state, path) in states.iter_mut().zip(paths) {
        if let Some(pretended) = sandbox::pretended(&format!("task {path}")) {
            *state = Some(pretended == "on");
        }
    }
    states
}

// Changing them.

/// The pieces of a part to turn off, the ones that are on.
struct Plan<'a> {
    key: &'a str,
    /// Each service with how it starts now and how it is to start.
    services: Vec<(&'a str, Start, Start)>,
    tasks: Vec<&'a str>,
    feature: Option<&'a str>,
}

impl Plan<'static> {
    /// What of the part is on now, which is all the script changes. Empty once it is all off or gone.
    fn of(part: Part) -> Plan<'static> {
        let spec = part.spec();
        let paths: Vec<String> = spec.tasks.iter().map(|task| format!("{TASKS}{task}")).collect();
        let tasks = tasks_enabled(&paths);
        Plan {
            key: spec.key,
            services: spec
                .services
                .iter()
                .filter_map(|service| Some((service.name, start_of(service.name)?, service.off)))
                .filter(|(_, now, off)| now.value() < off.value())
                .collect(),
            tasks: spec.tasks.iter().zip(tasks).filter(|(_, on)| *on == Some(true)).map(|(task, _)| *task).collect(),
            feature: spec.feature.as_ref().filter(|feature| feature_there(feature)).map(|feature| feature.name),
        }
    }
}

impl Plan<'_> {
    fn is_empty(&self) -> bool {
        self.services.is_empty() && self.tasks.is_empty() && self.feature.is_none()
    }

    /// What it changes, for the list of changes. A feature isn't among it, as that can't be undone.
    fn steps(&self) -> Vec<Step> {
        let service =
            |&(name, before, after): &(&str, Start, Start)| Step::Service { name: name.to_owned(), before, after };
        let task = |task: &&str| Step::Task { path: format!("{TASKS}{task}"), before: true, after: false };
        self.services.iter().map(service).chain(self.tasks.iter().map(task)).collect()
    }
}

/// What DISM says when a feature goes at the next restart.
const RESTART: i64 = 3010;
/// What `sc` says of a service that isn't there, which is as good as off.
const NO_SERVICE: i64 = 1060;

/// The script that turns the parts off as administrator. For each part it writes a line into `message_file`: the
/// part's key and the first code that wasn't success, or 0. Windows' programs are called by their full path, and
/// only with single quotes, as the script goes on the command line in double quotes. The short names of its
/// functions mustn't be aliases, which PowerShell runs first: `R` is Invoke-History.
fn script(plans: &[Plan], message_file: &Path) -> String {
    let mut script = format!(
        "{}$w=[Environment]::SystemDirectory;$m={};$x={};\
         function W($k,$c){{[IO.File]::AppendAllText($m,$k+' '+$c+[char]10)}}\
         function C{{foreach($c in $args){{if($c -ne 0 -and $c -ne {NO_SERVICE}){{return $c}}}};0}}\
         function S($n,$t){{& ($w+'\\sc.exe') config $n start= $t|Out-Null;$c=$LASTEXITCODE;\
         & ($w+'\\sc.exe') stop $n|Out-Null;$c}}\
         function T($p){{& ($w+'\\schtasks.exe') /Change /TN ($x+$p) /DISABLE|Out-Null;$LASTEXITCODE}}",
        elevated::PREAMBLE,
        quote(&message_file.to_string_lossy()),
        quote(TASKS),
    );
    if plans.iter().any(|plan| plan.feature.is_some()) {
        script.push_str(
            "function F($f){& ($w+'\\Dism.exe') /Online /Disable-Feature ('/FeatureName:'+$f) /NoRestart /Quiet\
             |Out-Null;$LASTEXITCODE}",
        );
    }
    for plan in plans.iter().filter(|plan| !plan.is_empty()) {
        let services = plan.services.iter().map(|(name, _, start)| format!("(S {} {})", quote(name), start.sc()));
        let tasks = plan.tasks.iter().map(|task| format!("(T {})", quote(task)));
        let feature = plan.feature.map(|feature| format!("(F {})", quote(feature)));
        let calls: Vec<String> = services.chain(tasks).chain(feature).collect();
        script.push_str(&format!("W {} (C {});", quote(plan.key), calls.join(" ")));
    }
    script
}

/// The code the script wrote for each part, by its key.
fn codes(message: &str) -> Vec<(&str, i64)> {
    message
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
        .filter_map(|(key, code)| Some((key, code.trim().parse().ok()?)))
        .collect()
}

/// A code in the form Windows' documentation gives it: a number, or for an HRESULT its hex.
fn code_text(code: i64) -> String {
    if (0..=0xFFFF).contains(&code) { code.to_string() } else { format!("0x{:08X}", code as u32) }
}

/// Why a part wasn't changed, such as "Windows couldn't turn it off. (error 1072)". `doing` is what was to be
/// done, such as "turn it off".
fn failure(code: i64, doing: &str) -> String {
    match code {
        5 => format!("Windows doesn't let even an administrator {doing}. (error 5)"),
        _ => format!("Windows couldn't {doing}. (error {})", code_text(code)),
    }
}

/// What a part's code says, as the Apps tab and its log tell it.
fn outcome(code: Option<i64>, feature: bool) -> Outcome {
    match code {
        None => Outcome::NotRemoved("Windows stopped before it got to it.".to_owned()),
        Some(0) if feature => Outcome::Removed,
        Some(0) => Outcome::TurnedOff,
        Some(RESTART) if feature => Outcome::RemovedAtRestart,
        Some(code) => Outcome::NotRemoved(failure(code, if feature { "remove it" } else { "turn it off" })),
    }
}

/// What happened to each plan, from what the script said. `dism` is whether DISM still runs now that the script has
/// ended: something may have stopped only the script, and DISM goes on removing the feature it was at.
fn outcomes(plans: &[Plan], ran: Result<Ran, String>, dism: bool) -> Vec<Outcome> {
    let failed = |reason: String| plans.iter().map(|_| Outcome::NotRemoved(reason.clone())).collect();
    let message = match ran {
        Ok(Ran::Done(_, message)) => message,
        Ok(Ran::Cancelled) => return failed(NO_RIGHTS.to_owned()),
        Ok(Ran::TimedOut) => return failed(STILL_RUNNING.to_owned()),
        Err(error) => return failed(format!("Windows couldn't start: {error}")),
    };
    let codes = codes(&message);
    let code = |plan: &Plan| codes.iter().find(|(key, _)| *key == plan.key).map(|(_, code)| *code);
    let ended_at = plans.iter().position(|plan| !plan.is_empty() && code(plan).is_none());
    plans
        .iter()
        .enumerate()
        .map(|(index, plan)| match plan.feature {
            _ if plan.is_empty() => Outcome::AlreadyGone,
            Some(_) if dism && ended_at == Some(index) => Outcome::NotRemoved(STILL_RUNNING.to_owned()),
            feature => outcome(code(plan), feature.is_some()),
        })
        .collect()
}

fn dism_runs() -> bool {
    programs::running().iter().any(|name| name.eq_ignore_ascii_case("dism.exe"))
}

/// The title of a part once `done` of its `all` steps are made.
fn turned_off_title(name: &str, done: usize, all: usize) -> String {
    format!("Turned off {}{name}", if done < all { "part of " } else { "" })
}

/// Turns the parts off, or removes them, in one script as administrator, and says what happened to each.
pub fn turn_off(parts: &[Part]) -> Vec<Outcome> {
    let plans: Vec<Plan> = parts.iter().map(|part| Plan::of(*part)).collect();
    if plans.iter().all(Plan::is_empty) {
        return plans.iter().map(|_| Outcome::AlreadyGone).collect();
    }
    let keys: Vec<&str> = parts.iter().map(|part| part.key()).collect();
    let journal = changes::journal();
    let mut written = Vec::new();
    for (part, plan) in parts.iter().zip(&plans) {
        if plan.is_empty() {
            written.push(None);
            continue;
        }
        let lasting = plan.feature.map(|_| "Windows Features in Control Panel installs it again.");
        let title = match plan.feature {
            // It is only called removed once DISM says so, as that is what `removed_since` goes by.
            Some(_) => format!("Removing {}", part.name()),
            None => turned_off_title(part.name(), 1, 1),
        };
        match journal.begin(&title, part.note(), plan.steps(), lasting) {
            Ok(id) => written.push(Some(id)),
            Err(error) => {
                // Those written down before it won't happen either.
                written.into_iter().flatten().for_each(|id| journal.forget(id));
                let reason = format!("Nothing changed: the way back can't be written down. ({error})");
                return plans.iter().map(|_| Outcome::NotRemoved(reason.clone())).collect();
            }
        }
    }
    applog::info("services", format!("Turning off {}", keys.join(", ")));
    // DISM can take minutes for a feature.
    let ran = run(&plans, Duration::from_secs(600));
    let outcomes = outcomes(&plans, ran, dism_runs());
    for (((part, plan), outcome), id) in parts.iter().zip(&plans).zip(&outcomes).zip(written) {
        let Some(id) = id else { continue };
        match outcome {
            Outcome::Removed | Outcome::RemovedAtRestart => journal.retitle(id, &removed_title(part.name())),
            Outcome::NotRemoved(reason) => {
                applog::warning("services", format!("Couldn't turn off {}: {reason}", part.key()));
                // One Windows is still working on may yet be made.
                if reason != STILL_RUNNING {
                    let steps = plan.steps();
                    journal.keep_what_changed(id, &steps, |done| {
                        (turned_off_title(part.name(), done.len(), steps.len()), part.note().to_owned())
                    });
                }
            }
            Outcome::TurnedOff | Outcome::AlreadyGone => {}
        }
    }
    outcomes
}

/// Whether the app ever changes this service, for checking what the list of changes names.
pub fn changes_service(name: &str) -> bool {
    Part::all().any(|part| part.spec().services.iter().any(|service| service.name.eq_ignore_ascii_case(name)))
}

/// Whether the app ever turns this task, by its full path, on or off.
pub fn changes_task(path: &str) -> bool {
    let ours = |task: &str| path.strip_prefix(TASKS).is_some_and(|name| name.eq_ignore_ascii_case(task));
    Part::all().any(|part| part.spec().tasks.iter().any(|task| ours(task)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan_of(part: Part) -> Plan<'static> {
        let spec = part.spec();
        Plan {
            key: spec.key,
            services: spec.services.iter().map(|service| (service.name, Start::Auto, service.off)).collect(),
            tasks: spec.tasks.to_vec(),
            feature: spec.feature.as_ref().map(|feature| feature.name),
        }
    }

    fn part(key: &str) -> Part {
        Part::all().find(|part| part.key() == key).unwrap()
    }

    #[test]
    fn the_list_is_what_was_checked() {
        let keys: Vec<&str> = Part::all().map(Part::key).collect();
        for (index, key) in keys.iter().enumerate() {
            assert!(!keys[index + 1..].contains(key), "{key} is listed twice");
        }
        // Only telemetry is picked for you; the rest depends on what the PC is used for.
        assert_eq!(Part::all().filter(|part| part.recommended()).collect::<Vec<_>>(), [part("DiagTrack")]);
        // Location is never offered on a laptop.
        assert_eq!(Part::all().filter(|part| part.spec().desktop_only).collect::<Vec<_>>(), [part("lfsvc")]);
        for part in Part::all() {
            let spec = part.spec();
            assert!(!spec.name.is_empty() && !spec.note.is_empty(), "{part:?}");
            let pieces = spec.services.len() + spec.tasks.len() + usize::from(spec.feature.is_some());
            assert!(pieces > 0, "{part:?} has nothing to change");
            // A feature is removed, never turned off, so it stands alone.
            assert!(spec.feature.is_none() || pieces == 1, "{part:?}");
            assert_eq!(part.turns_off(), spec.feature.is_none());
            for task in spec.tasks {
                assert!(!task.starts_with('\\') && !task.ends_with('\\'), "{task}");
            }
        }
    }

    #[test]
    fn a_laptop_without_its_battery_is_no_desktop() {
        // A tower, one with a lock, an all-in-one and a mini PC.
        for case in [3, 0x80 | 7, 13, 35] {
            assert!(is_desktop(Some(case), false), "{case}");
            assert!(!is_desktop(Some(case), true), "{case} with a battery");
        }
        // Portable, laptop, notebook, handheld, sub notebook, tablet, convertible and detachable, and cases the
        // maker calls other or unknown.
        for case in [8, 9, 10, 0x80 | 10, 11, 14, 30, 31, 32, 1, 2, 0] {
            assert!(!is_desktop(Some(case), false), "{case}");
        }
        assert!(!is_desktop(None, false));
    }

    #[test]
    fn a_part_is_on_while_any_piece_of_it_is() {
        let telemetry = part("DiagTrack").spec();
        let pieces = |start: Option<u32>, tasks: [Option<bool>; 4]| Pieces {
            services: vec![start],
            tasks: tasks.to_vec(),
            feature: false,
        };
        assert!(is_on(telemetry, &pieces(Some(2), [Some(true); 4])));
        assert!(!is_on(telemetry, &pieces(Some(4), [Some(false); 4])));
        // An update that enables one task again turns it on again.
        assert!(is_on(telemetry, &pieces(Some(4), [Some(false), None, Some(true), None])));
        // Pieces that aren't there don't count.
        assert!(!is_on(telemetry, &pieces(Some(4), [None; 4])));
        assert!(!is_on(telemetry, &pieces(None, [None; 4])));
        // The AI components are off once they start only when asked.
        let ai = part("WSAIFabricSvc").spec();
        let start = |value: u32| Pieces { services: vec![Some(value)], ..Pieces::default() };
        assert!(is_on(ai, &start(2)) && !is_on(ai, &start(3)) && !is_on(ai, &start(4)));
        // Location is off only once disabled, as Windows starts it when asked.
        assert!(is_on(part("lfsvc").spec(), &start(3)));
        // A feature is on while its file is there, and gone like a removed app without it.
        let work_folders = part("WorkFolders-Client").spec();
        assert!(is_on(work_folders, &Pieces { feature: true, ..Pieces::default() }));
        assert!(!is_on(work_folders, &Pieces::default()));
    }

    #[test]
    fn a_removed_feature_is_leaving_until_the_restart() {
        let restart = last_restart();
        assert!(restart < state::local_now());
        let change = |title: &str, minutes: i64| Change {
            id: 1,
            at: restart + chrono::Duration::minutes(minutes),
            title: title.to_owned(),
            detail: String::new(),
            steps: Vec::new(),
            lasting: None,
            undone: None,
        };
        let name = part("WorkFolders-Client").name();
        assert!(removed_since(name, &[change("Removed Work Folders", 5)], restart));
        // Windows restarted since and it is there: someone installed it again.
        assert!(!removed_since(name, &[change("Removed Work Folders", -5)], restart));
        assert!(!removed_since(name, &[change("Removed SMB Direct", 5)], restart));
        // Cut short, it may not be going at all.
        assert!(!removed_since(name, &[change("Removing Work Folders", 5)], restart));
    }

    #[test]
    fn the_list_of_changes_gets_every_piece_as_it_was() {
        let telemetry = plan_of(part("DiagTrack"));
        let steps = telemetry.steps();
        assert_eq!(steps.len(), 5);
        assert_eq!(
            steps[0],
            Step::Service { name: "DiagTrack".to_owned(), before: Start::Auto, after: Start::Disabled }
        );
        assert!(
            steps[1..]
                .iter()
                .all(|step| { matches!(step, Step::Task { path, before: true, after: false } if changes_task(path)) })
        );
        assert!(plan_of(part("SmbDirect")).steps().is_empty());
    }

    #[test]
    fn the_script_turns_off_only_what_is_there_with_windows_own_programs() {
        let message = Path::new(r"C:\Users\O'Brien\AppData\Local\Temp\UpdateCheck-services-0123456789abcdef.txt");
        let plans: Vec<Plan> = Part::all().map(plan_of).collect();
        let text = script(&plans, message);
        assert!(text.starts_with(elevated::PREAMBLE));
        // PowerShell gets the script as one word in double quotes, which one in it would end.
        assert!(!text.contains('"'), "{text}");
        assert!(text.len() <= elevated::LONGEST_SCRIPT, "{} characters is too long for ShellExecute", text.len());
        assert!(text.contains(r"$m='C:\Users\O''Brien\AppData\Local\Temp\UpdateCheck-services-0123456789abcdef.txt'"));
        assert!(text.contains("$w=[Environment]::SystemDirectory;") && text.contains(r"$x='\Microsoft\Windows\';"));
        assert!(text.contains(r"& ($w+'\sc.exe') config $n start= $t") && text.contains(r"& ($w+'\schtasks.exe')"));
        assert!(text.contains("/DISABLE"));
        assert!(text.contains(
            "W 'DiagTrack' (C (S 'DiagTrack' disabled) \
             (T 'Customer Experience Improvement Program\\Consolidator') \
             (T 'Customer Experience Improvement Program\\UsbCeip') (T 'Feedback\\Siuf\\DmClient') \
             (T 'Feedback\\Siuf\\DmClientOnScenarioDownload'));"
        ));
        assert!(text.contains("W 'WSAIFabricSvc' (C (S 'WSAIFabricSvc' demand));"));
        assert!(text.contains("W 'lfsvc' (C (S 'lfsvc' disabled));"));
        assert!(text.contains("W 'OobeDiscovery' (C (T 'WwanSvc\\OobeDiscovery'));"));
        assert!(text.contains("W 'SmbDirect' (C (F 'SmbDirect'));"));
        assert!(text.contains(r"& ($w+'\Dism.exe') /Online /Disable-Feature ('/FeatureName:'+$f) /NoRestart /Quiet"));
        // What isn't there anymore isn't in it, and without a feature DISM isn't either.
        let empty = Plan { key: "PcaSvc", services: Vec::new(), tasks: Vec::new(), feature: None };
        let text = script(&[empty, plan_of(part("lfsvc"))], message);
        assert!(!text.contains("PcaSvc") && text.contains("'lfsvc'") && !text.contains("Dism"));
    }

    #[test]
    fn only_what_is_on_the_list_counts_as_changed_here() {
        assert!(changes_service("DiagTrack") && !changes_service("WinDefend"));
        assert!(!changes_task(r"\SomeApp\Task") && !changes_task(r"\Microsoft\Windows\A"));
        assert!(changes_task(&format!("{TASKS}WwanSvc\\OobeDiscovery")));
        assert_eq!(Start::ALL.map(|start| Start::from_sc(start.sc())), Start::ALL.map(Some));
        assert_eq!(Start::from_sc("boot"), None);
    }

    #[test]
    fn each_part_gets_what_the_script_said_of_it() {
        let plans: Vec<Plan> = ["DiagTrack", "PcaSvc", "WorkFolders-Client", "SmbDirect", "lfsvc", "OobeDiscovery"]
            .map(|key| plan_of(part(key)))
            .into();
        let gone = Plan { key: "WSAIFabricSvc", services: Vec::new(), tasks: Vec::new(), feature: None };
        let plans: Vec<Plan> = plans.into_iter().chain([gone]).collect();
        let message = "\u{feff}DiagTrack 0\r\nPcaSvc 5\nWorkFolders-Client 3010\nSmbDirect -2146498548\nlfsvc 1072\n";
        let said = outcomes(&plans, Ok(Ran::Done(0, message.to_owned())), false);
        assert_eq!(
            said,
            [
                Outcome::TurnedOff,
                Outcome::NotRemoved("Windows doesn't let even an administrator turn it off. (error 5)".to_owned()),
                Outcome::RemovedAtRestart,
                Outcome::NotRemoved("Windows couldn't remove it. (error 0x800F080C)".to_owned()),
                Outcome::NotRemoved("Windows couldn't turn it off. (error 1072)".to_owned()),
                Outcome::NotRemoved("Windows stopped before it got to it.".to_owned()),
                Outcome::AlreadyGone,
            ]
        );
        let cancelled = outcomes(&plans[..2], Ok(Ran::Cancelled), false);
        assert_eq!(cancelled, [Outcome::NotRemoved(NO_RIGHTS.to_owned()), Outcome::NotRemoved(NO_RIGHTS.to_owned())]);
        assert_eq!(code_text(-2146498548), "0x800F080C");
        assert_eq!(code_text(3010), "3010");
    }

    #[test]
    fn a_feature_dism_still_removes_isnt_called_untouched() {
        let plan = |key, feature| Plan {
            key,
            services: if feature { Vec::new() } else { vec![("A", Start::Auto, Start::Disabled)] },
            tasks: Vec::new(),
            feature: feature.then_some(key),
        };
        let ended = |plans: &[Plan], dism| outcomes(plans, Ok(Ran::Done(1, "one 0\n".to_owned())), dism);
        let working = Outcome::NotRemoved(STILL_RUNNING.to_owned());
        let never = Outcome::NotRemoved("Windows stopped before it got to it.".to_owned());
        let plans = [plan("one", true), plan("two", true), plan("three", true)];
        assert_eq!(ended(&plans, true), [Outcome::Removed, working, never.clone()]);
        assert_eq!(ended(&plans, false), [Outcome::Removed, never.clone(), never.clone()]);
        // It ended at a service, so DISM is at work for something else.
        assert_eq!(ended(&[plan("two", false), plan("three", true)], true), [never.clone(), never]);
    }

    #[test]
    fn a_part_that_is_half_off_says_so() {
        assert_eq!(turned_off_title("Maps", 2, 2), "Turned off Maps");
        assert_eq!(turned_off_title("Maps", 1, 2), "Turned off part of Maps");
    }

    /// Reads what this PC has, without changing anything: `cargo test read_this_pc -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn read_this_pc() {
        let case = system::reg_dword(Hive::LocalMachine, BIOS, "EnclosureType");
        println!("case: {case:?}, battery: {}, desktop: {}", has_battery(), is_desktop(case, has_battery()));
        for (part, on) in scan() {
            println!("{:<24} {on:?}", part.key());
        }
    }

    /// Runs the script the way turning off does, but without administrator rights and only for a service and a
    /// task that don't exist, so it changes nothing and shows that PowerShell takes the script and that every
    /// part reports back: `cargo test services_dry_run -- --ignored --nocapture`. DISM is left out, as tests
    /// never run it.
    #[test]
    #[ignore]
    fn services_dry_run() {
        use std::os::windows::process::CommandExt;
        let missing = ("UpdateCheckNoSuchService", Start::Auto, Start::Disabled);
        let plans = [
            Plan { key: "a", services: vec![missing], tasks: Vec::new(), feature: None },
            Plan { key: "b", services: Vec::new(), tasks: vec![r"UpdateCheck\NoSuchTask"], feature: None },
            Plan { key: "c", services: vec![missing], tasks: vec![r"UpdateCheck\NoSuchTask"], feature: None },
        ];
        let folder =
            std::env::temp_dir().join(format!("UpdateCheck-test-services-{} O\u{2019}Brien", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (message_path, mut message_file) = elevated::message_file(&folder, "services").unwrap();
        let text = script(&plans, &message_path);
        let status = std::process::Command::new(system::powershell())
            .raw_arg(elevated::parameters(&text))
            .creation_flags(system::CREATE_NO_WINDOW)
            .status()
            .unwrap();
        let message = elevated::read_message(&mut message_file);
        drop(message_file);
        let _ = std::fs::remove_dir_all(&folder);
        println!("exit {:?}\n{message}", status.code());
        let codes = codes(&message);
        let keys: Vec<&str> = codes.iter().map(|(key, _)| *key).collect();
        assert_eq!(keys, ["a", "b", "c"], "{message}");
        // A service that isn't there is as good as off, and a task that isn't there fails, also after one that
        // went well.
        assert!(!text.contains("Dism"));
        assert_eq!(codes[0].1, 0, "{message}");
        assert_ne!(codes[1].1, 0, "{message}");
        assert_eq!(codes[2].1, codes[1].1, "{message}");
    }
}
