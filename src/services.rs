//! Services, scheduled tasks and optional features of Windows that most PCs never need. They belong to the whole
//! PC rather than to one account, so only an administrator can change them: everything chosen goes into one
//! script, and Windows asks once. Services and tasks are turned off, and undoing the change turns them on again;
//! features are removed, and Windows installs them again where it lists them. The apps Windows keeps for new
//! accounts, in [`crate::provisioned`], go in the same script.
//!
//! Only what is on the list below is ever offered, and only while it is on. Reading what is on needs no
//! administrator rights.

use std::time::Duration;

use serde_json::Value;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, VARIANT_BOOL};

use crate::applog;
use crate::apps::Outcome;
use crate::changes::{self, Change, Journal, Step};
use crate::copilot;
use crate::elevated::{self, Ran};
use crate::machine::{self, NO_RIGHTS, NOT_ALLOWED, STILL_RUNNING};
use crate::programs;
use crate::provisioned::{self, Package};
use crate::razer;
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

/// An optional feature of Windows, by its name and files only it has, any of which means it is there. Its folders say
/// nothing: Windows can leave them behind, empty.
struct Feature {
    name: &'static str,
    kind: Kind,
    files: &'static [(Folder, &'static str)],
}

/// The two kinds of optional features Windows has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One that Windows Features in Control Panel lists.
    Feature,
    /// One that Optional features in Settings lists.
    Capability,
}

impl Kind {
    /// How what was removed comes back. `them` stands for it: "it" or "them".
    pub fn way_back(self, what: &str, them: &str) -> String {
        match self {
            Kind::Feature => format!("Windows Features in Control Panel installs {what} again."),
            Kind::Capability => format!(
                "Optional features in Windows Settings installs {what} again for as long as Microsoft offers {them}."
            ),
        }
    }
}

/// The folder a feature's file is in.
#[derive(Clone, Copy)]
enum Folder {
    System32,
    Windows,
    ProgramFiles,
}

/// The PCs that are offered a part, if they have it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Only {
    Any,
    Desktop,
    Windows10,
}

struct Spec {
    /// Its key in the list and among the apps set aside with Ignore: the name Windows gives it.
    key: &'static str,
    name: &'static str,
    note: &'static str,
    recommended: bool,
    only: Only,
    services: &'static [Service],
    /// Below \Microsoft\Windows\ in Task Scheduler.
    tasks: &'static [&'static str],
    feature: Option<Feature>,
}

const PARTS: [Spec; 16] = [
    Spec {
        key: "DiagTrack",
        name: "Telemetry",
        note: "Sends Microsoft data about how the PC is used, and asks for feedback now and then. Windows works the \
               same without it.",
        recommended: true,
        only: Only::Any,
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
        only: Only::Any,
        services: &[Service { name: "PcaSvc", off: Start::Disabled }],
        tasks: &[],
        feature: None,
    },
    Spec {
        key: "whesvc",
        name: "Windows Health and Optimized Experiences",
        note: "Records what the PC is doing when Windows gets slow, for the reports you send in Feedback Hub. On \
               laptops it also runs the adaptive energy saver.",
        recommended: false,
        only: Only::Desktop,
        services: &[Service { name: "whesvc", off: Start::Disabled }],
        tasks: &[],
        feature: None,
    },
    Spec {
        key: "WMIRegistrationService",
        name: "Intel ME WMI provider",
        note: "Lets software that manages a company's PCs read Intel's Management Engine. Hardly anyone at home \
               uses it.",
        recommended: false,
        only: Only::Any,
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
        only: Only::Desktop,
        services: &[Service { name: "lfsvc", off: Start::Disabled }],
        tasks: &[],
        feature: None,
    },
    Spec {
        key: "WSAIFabricSvc",
        name: "Windows AI components",
        note: "Starts with Windows to host its built-in AI features. Set to start only when something asks for it.",
        recommended: false,
        only: Only::Any,
        services: &[Service { name: "WSAIFabricSvc", off: Start::Manual }],
        tasks: &[],
        feature: None,
    },
    Spec {
        key: "MapsBroker",
        name: "Offline maps",
        note: "Keeps maps downloaded for use without internet up to date. Maps in the browser don't need it.",
        recommended: false,
        only: Only::Any,
        services: &[Service { name: "MapsBroker", off: Start::Disabled }],
        tasks: &[r"Maps\MapsToastTask", r"Maps\MapsUpdateTask"],
        feature: None,
    },
    Spec {
        key: "OobeDiscovery",
        name: "Mobile broadband search",
        note: "Looks for a mobile data modem. Only PCs with a SIM card need it.",
        recommended: false,
        only: Only::Any,
        services: &[],
        tasks: &[r"WwanSvc\OobeDiscovery"],
        feature: None,
    },
    Spec {
        key: "WorkFolders-Client",
        name: "Work Folders",
        note: "Syncs files with a company's file server. Hardly anyone at home uses it.",
        recommended: false,
        only: Only::Any,
        services: &[],
        tasks: &[],
        feature: Some(Feature {
            name: "WorkFolders-Client",
            kind: Kind::Feature,
            files: &[(Folder::System32, "WorkFolders.exe")],
        }),
    },
    Spec {
        key: "SmbDirect",
        name: "SMB Direct",
        note: "File sharing over the RDMA network cards of servers. Normal file sharing stays.",
        recommended: false,
        only: Only::Any,
        services: &[],
        tasks: &[],
        feature: Some(Feature {
            name: "SmbDirect",
            kind: Kind::Feature,
            files: &[(Folder::System32, r"drivers\smbdirect.sys")],
        }),
    },
    Spec {
        key: "StepsRecorder",
        name: "Steps Recorder",
        note: "Records your clicks as a series of pictures. Microsoft has given it up.",
        recommended: false,
        only: Only::Any,
        services: &[],
        tasks: &[],
        feature: Some(Feature {
            name: "App.StepsRecorder~~~~0.0.1.0",
            kind: Kind::Capability,
            files: &[(Folder::System32, "psr.exe")],
        }),
    },
    Spec {
        key: "WindowsMediaPlayer",
        name: "Windows Media Player Legacy",
        note: "The old player beside today's Media Player. Keep it if you burn CDs with it; a few old programs play \
               their videos through it.",
        recommended: false,
        only: Only::Any,
        services: &[],
        tasks: &[],
        feature: Some(Feature {
            name: "Media.WindowsMediaPlayer~~~~0.0.12.0",
            kind: Kind::Capability,
            files: &[(Folder::ProgramFiles, r"Windows Media Player\wmplayer.exe")],
        }),
    },
    Spec {
        key: "InternetExplorer",
        name: "Internet Explorer 11",
        note: "Retired by Microsoft and replaced by Edge. Keep it if you open old company sites in Edge's Internet \
               Explorer mode, which needs it.",
        recommended: false,
        only: Only::Windows10,
        services: &[],
        tasks: &[],
        feature: Some(Feature {
            name: "Browser.InternetExplorer~~~~0.0.11.0",
            kind: Kind::Capability,
            files: &[(Folder::ProgramFiles, r"Internet Explorer\iexplore.exe")],
        }),
    },
    Spec {
        key: "WordPad",
        name: "WordPad",
        note: "The old text editor, which Microsoft has given up. Keep it if you write with it, or have nothing else \
               that opens .rtf files.",
        recommended: false,
        only: Only::Any,
        services: &[],
        tasks: &[],
        feature: Some(Feature {
            name: "Microsoft.Windows.WordPad~~~~0.0.1.0",
            kind: Kind::Capability,
            files: &[(Folder::ProgramFiles, r"Windows NT\Accessories\wordpad.exe")],
        }),
    },
    Spec {
        key: "PowerShellV2",
        name: "PowerShell 2.0",
        note: "The version from 2009, without the protections of today's. Newer versions of Windows come without it. \
               The PowerShell you use stays.",
        recommended: true,
        only: Only::Any,
        services: &[],
        tasks: &[],
        feature: Some(Feature {
            name: "MicrosoftWindowsPowerShellV2Root",
            kind: Kind::Feature,
            files: &[(
                Folder::Windows,
                r"assembly\GAC_MSIL\System.Management.Automation\1.0.0.0__31bf3856ad364e35\System.Management.Automation.dll",
            )],
        }),
    },
    Spec {
        key: "SMB1Protocol",
        name: "SMB 1.0",
        note: "The first kind of Windows file sharing, which viruses such as WannaCry spread through. Only very old \
               network drives, routers and scanners still need it.",
        recommended: false,
        only: Only::Any,
        services: &[],
        tasks: &[],
        feature: Some(Feature {
            name: "SMB1Protocol",
            kind: Kind::Feature,
            files: &[(Folder::System32, r"drivers\mrxsmb10.sys"), (Folder::System32, r"drivers\srv.sys")],
        }),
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

    /// The note for the list of changes, where it is too late to advise keeping it.
    fn past_note(self) -> &'static str {
        let note = self.note();
        note.split_once(" Keep it if").map_or(note, |(what, _)| what)
    }

    pub fn recommended(self) -> bool {
        self.spec().recommended
    }

    /// Whether an organization may need it to manage the PC, as its tools report through telemetry.
    pub fn serves_organization(self) -> bool {
        self.key() == "DiagTrack"
    }

    /// Whether it is turned off rather than removed.
    pub fn turns_off(self) -> bool {
        self.kind().is_none()
    }

    /// For a feature, which kind it is.
    pub fn kind(self) -> Option<Kind> {
        self.spec().feature.as_ref().map(|feature| feature.kind)
    }
}

// What is on.

pub const SERVICES: &str = r"SYSTEM\CurrentControlSet\Services";
const TASKS: &str = r"\Microsoft\Windows\";
const BIOS: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
/// The kinds of case SMBIOS has for PCs that stay in one place: desktops and towers, all-in-ones, servers and
/// mini PCs.
const DESKTOP_CASES: [u32; 12] = [3, 4, 5, 6, 7, 13, 15, 16, 17, 23, 24, 35];
/// What Windows says of the battery of a PC that has none.
const NO_BATTERY: u8 = 128;

/// What the PC says about a part's pieces, in the order the list names them: each service's Start value, and
/// whether each task is enabled. None where a piece isn't there. `feature` is whether any of the feature's files is.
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
/// desktop, as a laptop needs it on the way. Windows 11 has Internet Explorer's file too, but only to open Edge.
pub fn scan() -> Vec<(Part, State)> {
    let desktop = on_desktop();
    let windows_10 = system::is_windows_10();
    let offered = |part: &Part| match part.spec().only {
        Only::Any => true,
        Only::Desktop => desktop,
        Only::Windows10 => windows_10,
    };
    let parts: Vec<Part> = Part::all().filter(offered).collect();
    let paths: Vec<String> =
        parts.iter().flat_map(|part| part.spec().tasks).map(|task| format!("{TASKS}{task}")).collect();
    let mut tasks = task_states(&paths).into_iter().map(TaskState::enabled);
    let journal = changes::journal();
    let changes = journal.list().unwrap_or_default();
    let restart = last_restart();
    parts
        .into_iter()
        .filter_map(|part| {
            let spec = part.spec();
            let pieces = Pieces {
                services: spec.services.iter().map(|service| service_start(service.name)).collect(),
                tasks: spec.tasks.iter().map(|_| tasks.next().flatten()).collect(),
                feature: spec.feature.as_ref().is_some_and(feature_there),
            };
            if spec.feature.is_some() {
                settle(&journal, &changes, part.name(), pieces.feature, restart);
            }
            let leaving = pieces.feature && removed_since(part.name(), &changes, restart);
            is_on(spec, &pieces).then_some((part, if leaving { State::Leaving } else { State::On }))
        })
        .collect()
}

/// Whether the feature was removed after the last restart, and its files waited for the next one then.
fn removed_since(name: &str, changes: &[Change], restart: Now) -> bool {
    let title = leaving_title(name);
    changes.iter().any(|change| change.title == title && change.at > restart)
}

fn removed_title(name: &str) -> String {
    format!("Removed {name}")
}

/// The title of one Windows only deletes at the next restart. One that was gone at once and is there again was
/// installed anew.
fn leaving_title(name: &str) -> String {
    format!("Removed {name}, gone after a restart")
}

/// The title until DISM says that the feature is removed.
fn removing_title(name: &str) -> String {
    format!("Removing {name}")
}

/// Says in the list of changes what became of a feature that was still going when the app stopped waiting for it:
/// it is removed if it isn't `there` anymore, and never was if it is after a restart. One that was leaving is gone
/// by then.
fn settle(journal: &Journal, changes: &[Change], name: &str, there: bool, restart: Now) {
    for change in changes.iter().filter(|change| change.title == leaving_title(name)) {
        if !there || change.at < restart {
            journal.retitle(change.id, &removed_title(name));
        }
    }
    for change in changes.iter().filter(|change| change.title == removing_title(name)) {
        if !there {
            journal.retitle(change.id, &removed_title(name));
        } else if change.at < restart {
            journal.forget(change.id);
        }
    }
}

/// When Windows last started afresh. Shutting down with fast startup on isn't that, and doesn't count here either.
pub fn last_restart() -> Now {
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

/// The calls that remove what Windows keeps for new accounts, then those of the plans, and at last Copilot's own
/// uninstaller.
fn calls(plans: &[Plan], spare: &[Package], copilot: Option<&copilot::Uninstaller>) -> Vec<Value> {
    let windows = spare.iter().map(Package::removal).chain(plans.iter().flat_map(Plan::calls));
    windows.chain(copilot.map(copilot::Uninstaller::call)).collect()
}

/// Makes the calls as administrator, or, in a sandbox, only writes down what they would have done.
fn run(
    plans: &[Plan],
    spare: &[Package],
    copilot: Option<&copilot::Uninstaller>,
    timeout: Duration,
) -> Result<Ran, String> {
    if !sandbox::on() {
        return machine::run("services", timeout, calls(plans, spare, copilot));
    }
    provisioned::pretend_removed(spare);
    let mut codes = vec![0; spare.len()];
    for plan in plans {
        for (name, _, start) in &plan.services {
            sandbox::pretend(&format!("service {name}"), start.sc());
        }
        for task in &plan.tasks {
            sandbox::pretend(&format!("task {TASKS}{task}"), "off");
        }
        codes.resize(codes.len() + plan.services.len() + plan.tasks.len(), 0);
        if let Some(feature) = plan.feature {
            let stays = feature.kind == Kind::Feature;
            sandbox::pretend(&format!("feature {}", feature.name), if stays { "on" } else { "off" });
            codes.push(if stays { RESTART } else { 0 });
        }
    }
    codes.extend(copilot.map(|_| copilot::pretend_removed()));
    Ok(Ran::Done(0, codes.iter().map(|code| format!("{code}\n")).collect()))
}

fn feature_there(feature: &Feature) -> bool {
    if let Some(state) = sandbox::pretended(&format!("feature {}", feature.name)) {
        return state == "on";
    }
    feature.files.iter().any(|(folder, file)| {
        let folder = match folder {
            Folder::System32 => system::windows_dir().join("System32"),
            Folder::Windows => system::windows_dir(),
            Folder::ProgramFiles => system::program_files_dir(),
        };
        folder.join(file).exists()
    })
}

/// Whether this PC is a desktop.
pub fn on_desktop() -> bool {
    is_desktop(system::reg_dword(Hive::LocalMachine, BIOS, "EnclosureType"), has_battery())
}

/// Whether a PC is a desktop, by the case its maker put into the BIOS. No battery alone doesn't make it one, as
/// a laptop's can be taken out, and a PC that doesn't say its case could be a laptop.
fn is_desktop(case: Option<u32>, battery: bool) -> bool {
    // The highest bit says whether the case has a lock.
    !battery && case.is_some_and(|case| DESKTOP_CASES.contains(&(case & 0x7F)))
}

/// Whether there is a battery, or Windows can't say.
pub fn has_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    // SAFETY: A plain struct, which the call fills in.
    let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    // SAFETY: The pointer is to the struct above, which outlives the call.
    let read = unsafe { GetSystemPowerStatus(&mut status) } != 0;
    !(read && status.BatteryFlag == NO_BATTERY)
}

/// What Task Scheduler says about a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    Enabled(bool),
    /// It isn't there.
    Gone,
    /// It couldn't say, which tells nothing about the task.
    Unread,
}

impl TaskState {
    fn of(answer: windows::core::Result<VARIANT_BOOL>) -> TaskState {
        match answer.map_err(|error| error.code()) {
            Ok(enabled) => TaskState::Enabled(enabled.as_bool()),
            Err(code) if [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].iter().any(|gone| code == gone.to_hresult()) => {
                TaskState::Gone
            }
            Err(_) => TaskState::Unread,
        }
    }

    /// None where it isn't there or couldn't be read.
    pub fn enabled(self) -> Option<bool> {
        match self {
            TaskState::Enabled(enabled) => Some(enabled),
            TaskState::Gone | TaskState::Unread => None,
        }
    }
}

/// How each task is, by its full path.
pub fn task_states(paths: &[String]) -> Vec<TaskState> {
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
        Ok(paths.iter().map(|path| TaskState::of(enabled(path))).collect())
    });
    let mut states = states.unwrap_or_else(|error| {
        applog::warning("services", error);
        vec![TaskState::Unread; paths.len()]
    });
    for (state, path) in states.iter_mut().zip(paths) {
        if let Some(pretended) = sandbox::pretended(&format!("task {path}")) {
            *state = TaskState::Enabled(pretended == "on");
        }
    }
    states
}

// Changing them.

/// The pieces of a part to turn off, the ones that are on.
struct Plan {
    /// Each service with how it starts now and how it is to start.
    services: Vec<(&'static str, Start, Start)>,
    tasks: Vec<&'static str>,
    feature: Option<&'static Feature>,
}

impl Plan {
    /// What of the part is on now, which is all the script changes. Empty once it is all off or gone.
    fn of(part: Part) -> Plan {
        let spec = part.spec();
        let paths: Vec<String> = spec.tasks.iter().map(|task| format!("{TASKS}{task}")).collect();
        let tasks = task_states(&paths).into_iter().map(TaskState::enabled);
        Plan {
            services: spec
                .services
                .iter()
                .filter_map(|service| Some((service.name, start_of(service.name)?, service.off)))
                .filter(|(_, now, off)| now.value() < off.value())
                .collect(),
            tasks: spec.tasks.iter().zip(tasks).filter(|(_, on)| *on == Some(true)).map(|(task, _)| *task).collect(),
            feature: spec.feature.as_ref().filter(|feature| feature_there(feature)),
        }
    }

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

    /// The calls that bring it about. A service is stopped as well, also one that may start when it is asked for.
    fn calls(&self) -> Vec<Value> {
        let services = self.services.iter().map(|(name, _, start)| machine::service(name, *start, "stop"));
        let tasks = self.tasks.iter().map(|task| machine::task(&format!("{TASKS}{task}"), false));
        let feature = self.feature.map(|feature| match feature.kind {
            Kind::Feature => machine::dism("/Disable-Feature", "/FeatureName:", feature.name),
            Kind::Capability => machine::dism("/Remove-Capability", "/CapabilityName:", feature.name),
        });
        services.chain(tasks).chain(feature).collect()
    }
}

/// What DISM says when a feature goes at the next restart.
const RESTART: i64 = 3010;
/// What `sc` says of a service that isn't there, which is as good as off.
const NO_SERVICE: i64 = 1060;

/// A code in the form Windows' documentation gives it: a number, or for an HRESULT its hex.
fn code_text(code: i64) -> String {
    if (0..=0xFFFF).contains(&code) { code.to_string() } else { format!("0x{:08X}", code as u32) }
}

/// Why a part wasn't changed, such as "Windows couldn't turn it off. (error 1072)". `doing` is what was to be
/// done, such as "turn it off".
fn failure(code: i64, doing: &str) -> String {
    match code {
        5 => format!("Windows doesn't let even an administrator {doing}. (error 5)"),
        _ => machine::dism_advice(code as u32)
            .unwrap_or_else(|| format!("Windows couldn't {doing}. (error {})", code_text(code))),
    }
}

/// What a part's code says, as the Apps tab and its log tell it. Without one, `unfinished` says why.
fn outcome(code: Option<i64>, feature: bool, unfinished: &str) -> Outcome {
    match code {
        None => Outcome::NotRemoved(unfinished.to_owned()),
        Some(0) if feature => Outcome::Removed,
        Some(0) => Outcome::TurnedOff,
        Some(RESTART) if feature => Outcome::RemovedAtRestart,
        Some(code) => Outcome::NotRemoved(failure(code, if feature { "remove it" } else { "turn it off" })),
    }
}

/// Why the script wrote nothing about anything it was to do: none if it ran. An app may have gone all the same, so
/// it doesn't say that nothing changed.
fn not_run(ran: &Result<Ran, String>) -> Option<String> {
    let reason = match ran {
        Ok(Ran::Done(elevated::RESTRICTED, _)) => NOT_ALLOWED,
        Ok(Ran::Done(..) | Ran::TimedOut(_)) => return None,
        Ok(Ran::Cancelled) => NO_RIGHTS,
        Err(error) => return Some(format!("Windows couldn't start PowerShell: {error}")),
    };
    Some(reason.trim_start_matches("Nothing changed: ").to_owned())
}

fn codes(ran: &Result<Ran, String>) -> Vec<i64> {
    match ran {
        Ok(Ran::Done(_, message) | Ran::TimedOut(message)) => machine::codes(message),
        _ => Vec::new(),
    }
}

/// Why the script wrote nothing about something it was to do, although it ran.
fn unfinished(ran: &Result<Ran, String>) -> &'static str {
    match ran {
        Ok(Ran::TimedOut(_)) => STILL_RUNNING,
        _ => "Windows stopped before it got to it.",
    }
}

/// What happened to each plan, from what the script said after `before` other calls. `dism` is whether DISM still
/// runs now that the script has ended: something may have stopped only the script, and DISM goes on removing the
/// feature it was at.
fn outcomes(plans: &[Plan], ran: &Result<Ran, String>, before: usize, dism: bool) -> Vec<Outcome> {
    if let Some(reason) = not_run(ran) {
        return plans.iter().map(|_| Outcome::NotRemoved(reason.clone())).collect();
    }
    let codes = codes(ran);
    let mut next = before;
    // The first code of a plan's calls that isn't success, or none if the script didn't get through them.
    let of_plans: Vec<Option<i64>> = plans
        .iter()
        .map(|plan| {
            let first = next;
            next += plan.calls().len();
            let own = codes.get(first..next)?;
            Some(own.iter().copied().find(|code| ![0, NO_SERVICE].contains(code)).unwrap_or(0))
        })
        .collect();
    let ended_at = plans.iter().zip(&of_plans).position(|(plan, code)| !plan.is_empty() && code.is_none());
    let ended_at = ended_at.filter(|_| codes.len() >= before);
    plans
        .iter()
        .zip(of_plans)
        .enumerate()
        .map(|(index, (plan, code))| match plan.feature {
            _ if plan.is_empty() => Outcome::AlreadyGone,
            Some(_) if dism && ended_at == Some(index) => Outcome::NotRemoved(STILL_RUNNING.to_owned()),
            feature => outcome(code, feature.is_some(), unfinished(ran)),
        })
        .collect()
}

/// What happened to each app Windows kept for new accounts. Whether it is among those Windows still keeps, `left`,
/// counts more than what DISM said, whose code only tells why.
fn spare_outcomes(spare: &[Package], ran: &Result<Ran, String>, left: &[Package]) -> Vec<Outcome> {
    let codes = codes(ran);
    let outcome = |(index, package): (usize, &Package)| match not_run(ran) {
        _ if !left.contains(package) => Outcome::Removed,
        Some(reason) => Outcome::NotRemoved(reason),
        None => match outcome(codes.get(index).copied(), true, unfinished(ran)) {
            Outcome::NotRemoved(reason) => Outcome::NotRemoved(reason),
            _ => Outcome::NotRemoved("Windows said it was done, but still keeps it.".to_owned()),
        },
    };
    spare.iter().enumerate().map(outcome).collect()
}

fn dism_runs() -> bool {
    programs::running().iter().any(|name| name.eq_ignore_ascii_case("dism.exe"))
}

/// The title of a part once `done` of its `all` steps are made.
fn turned_off_title(name: &str, done: usize, all: usize) -> String {
    format!("Turned off {}{name}", if done < all { "part of " } else { "" })
}

/// What happened to each part, to each app Windows kept for new accounts, and to Copilot.
#[derive(Debug, PartialEq, Eq)]
pub struct Done {
    pub parts: Vec<Outcome>,
    pub spare: Vec<Outcome>,
    pub copilot: Option<Outcome>,
}

/// What happened to a part that something else turned off or removed in the meantime.
fn nothing_to_do(part: Part) -> Outcome {
    if part.turns_off() { Outcome::TurnedOff } else { Outcome::AlreadyGone }
}

/// Turns the parts off, or removes them, removes the `spare` apps Windows keeps for new accounts, and runs `copilot`'s
/// own uninstaller, all in one script as administrator.
pub fn turn_off(parts: &[Part], spare: &[Package], copilot: Option<&copilot::Uninstaller>) -> Done {
    let plans: Vec<Plan> = parts.iter().map(|part| Plan::of(*part)).collect();
    if spare.is_empty() && copilot.is_none() && plans.iter().all(Plan::is_empty) {
        let parts = parts.iter().map(|part| nothing_to_do(*part)).collect();
        return Done { parts, spare: Vec::new(), copilot: None };
    }
    let keys: Vec<&str> = parts.iter().map(|part| part.key()).collect();
    let journal = changes::journal();
    let mut written = Vec::new();
    for (part, plan) in parts.iter().zip(&plans) {
        if plan.is_empty() {
            written.push(None);
            continue;
        }
        let lasting = plan.feature.map(|feature| feature.kind.way_back("it", "it"));
        let title = match plan.feature {
            Some(_) => removing_title(part.name()),
            None => turned_off_title(part.name(), 1, 1),
        };
        match journal.begin(&title, part.past_note(), plan.steps(), lasting.as_deref()) {
            Ok(id) => written.push(Some(id)),
            Err(error) => {
                // Those written down before it won't happen either.
                written.into_iter().flatten().for_each(|id| journal.forget(id));
                let reason = format!("Nothing changed: the way back can't be written down. ({error})");
                let failed = |count| vec![Outcome::NotRemoved(reason.clone()); count];
                let copilot = copilot.map(|_| Outcome::NotRemoved(reason.clone()));
                return Done { parts: failed(parts.len()), spare: failed(spare.len()), copilot };
            }
        }
    }
    let too = if copilot.is_some() { ", and Copilot" } else { "" };
    applog::info("services", format!("Turning off {:?}, and {} apps for new accounts{too}", keys, spare.len()));
    // DISM can take minutes for a feature, and is called for each one by itself.
    let dism = spare.len() + plans.iter().filter(|plan| plan.feature.is_some()).count();
    let ran = run(&plans, spare, copilot, Duration::from_secs(600 + 60 * dism as u64));
    let mut outcomes = outcomes(&plans, &ran, spare.len(), dism_runs());
    for (part, outcome) in parts.iter().zip(&mut outcomes).filter(|(_, outcome)| **outcome == Outcome::AlreadyGone) {
        *outcome = nothing_to_do(*part);
    }
    let left = if spare.is_empty() { Vec::new() } else { provisioned::list() };
    for (((part, plan), outcome), id) in parts.iter().zip(&plans).zip(&outcomes).zip(written) {
        let Some(id) = id else { continue };
        match outcome {
            Outcome::Removed | Outcome::RemovedAtRestart => {
                let leaving = plan.feature.is_some_and(feature_there);
                let title = if leaving { leaving_title(part.name()) } else { removed_title(part.name()) };
                journal.retitle(id, &title);
            }
            Outcome::NotRemoved(reason) => {
                applog::warning("services", format!("Couldn't turn off {}: {reason}", part.key()));
                // One Windows is still working on may yet be made.
                if reason != STILL_RUNNING {
                    let steps = plan.steps();
                    journal.keep_what_changed(id, &steps, |done| {
                        (turned_off_title(part.name(), done.len(), steps.len()), part.past_note().to_owned())
                    });
                }
            }
            Outcome::TurnedOff | Outcome::AlreadyGone | Outcome::RemovedHere(_) => {}
        }
    }
    let copilot = copilot.map(|_| copilot_outcome(calls(&plans, spare, copilot).len(), &ran));
    Done { parts: outcomes, spare: spare_outcomes(spare, &ran, &left), copilot }
}

/// What happened to Copilot, whose uninstaller was the last of this many calls.
fn copilot_outcome(calls: usize, ran: &Result<Ran, String>) -> Outcome {
    match not_run(ran) {
        Some(reason) => Outcome::NotRemoved(reason),
        None => copilot::outcome(codes(ran).get(calls - 1).copied(), unfinished(ran)),
    }
}

/// Whether the app ever changes this service, for checking what the list of changes names.
pub fn changes_service(name: &str) -> bool {
    let ours = |part: Part| part.spec().services.iter().any(|service| service.name.eq_ignore_ascii_case(name));
    Part::all().any(ours) || razer::is_extra(name)
}

/// Whether the app ever turns this task, by its full path, on or off.
pub fn changes_task(path: &str) -> bool {
    let ours = |task: &str| path.strip_prefix(TASKS).is_some_and(|name| name.eq_ignore_ascii_case(task));
    Part::all().any(|part| part.spec().tasks.iter().any(|task| ours(task)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use windows::core::HRESULT;

    use super::*;

    fn plan_of(part: Part) -> Plan {
        let spec = part.spec();
        Plan {
            services: spec.services.iter().map(|service| (service.name, Start::Auto, service.off)).collect(),
            tasks: spec.tasks.to_vec(),
            feature: spec.feature.as_ref(),
        }
    }

    const NOTHING: Plan = Plan { services: Vec::new(), tasks: Vec::new(), feature: None };

    fn part(key: &str) -> Part {
        Part::all().find(|part| part.key() == key).unwrap()
    }

    #[test]
    fn the_list_is_what_was_checked() {
        let keys: Vec<&str> = Part::all().map(Part::key).collect();
        for (index, key) in keys.iter().enumerate() {
            assert!(!keys[index + 1..].contains(key), "{key} is listed twice");
        }
        // Only telemetry and the PowerShell without protections are picked for you; the rest depends on what the PC
        // is used for.
        let picked: Vec<&str> = Part::all().filter(|part| part.recommended()).map(Part::key).collect();
        assert_eq!(picked, ["DiagTrack", "PowerShellV2"]);
        // The health service and location are never offered on a laptop, and Internet Explorer not where its file only
        // opens Edge.
        let only = |only: Only| Part::all().filter(|part| part.spec().only == only).map(Part::key).collect::<Vec<_>>();
        assert_eq!(only(Only::Desktop), ["whesvc", "lfsvc"]);
        assert_eq!(only(Only::Windows10), ["InternetExplorer"]);
        for part in Part::all() {
            let spec = part.spec();
            assert!(!spec.name.is_empty() && !spec.note.is_empty(), "{part:?}");
            let pieces = spec.services.len() + spec.tasks.len() + usize::from(spec.feature.is_some());
            assert!(pieces > 0, "{part:?} has nothing to change");
            // A feature is removed, never turned off, so it stands alone.
            assert!(spec.feature.is_none() || pieces == 1, "{part:?}");
            assert_eq!(part.turns_off(), spec.feature.is_none());
            if let Some(feature) = &spec.feature {
                assert!(!feature.files.is_empty(), "{part:?}");
                let is_file = |name: &str| [".exe", ".dll", ".sys"].iter().any(|end| name.ends_with(end));
                assert!(feature.files.iter().all(|(_, file)| is_file(file)), "{part:?}");
                // Capabilities have a version in their name, and features don't.
                assert_eq!(feature.name.contains("~~~~"), feature.kind == Kind::Capability, "{part:?}");
            }
            for task in spec.tasks {
                assert!(!task.starts_with('\\') && !task.ends_with('\\'), "{task}");
            }
        }
    }

    #[test]
    fn the_list_of_changes_doesnt_advise_keeping_what_is_gone() {
        assert_eq!(part("WindowsMediaPlayer").past_note(), "The old player beside today's Media Player.");
        for part in Part::all() {
            assert!(part.past_note().ends_with('.') && !part.past_note().contains("Keep it"), "{}", part.key());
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
    fn only_a_task_that_isnt_there_is_gone() {
        let refused = |code: u32| TaskState::of(Err(HRESULT(code.cast_signed()).into()));
        assert_eq!([true, false].map(|on| TaskState::of(Ok(on.into()))), [true, false].map(TaskState::Enabled));
        // Neither the task nor its folder.
        assert_eq!([0x8007_0002, 0x8007_0003].map(refused), [TaskState::Gone; 2]);
        // Not allowed to read it, a name it refuses, and its service not running.
        assert_eq!([0x8007_0005, 0x8007_007B, 0x8004_1315].map(refused), [TaskState::Unread; 3]);
        assert_eq!([TaskState::Gone, TaskState::Unread].map(TaskState::enabled), [None; 2]);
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
        assert!(removed_since(name, &[change("Removed Work Folders, gone after a restart", 5)], restart));
        // Windows restarted since and it is there: someone installed it again.
        assert!(!removed_since(name, &[change("Removed Work Folders, gone after a restart", -5)], restart));
        // So did someone where it was gone at once.
        assert!(!removed_since(name, &[change("Removed Work Folders", 5)], restart));
        assert!(!removed_since(name, &[change("Removed SMB Direct, gone after a restart", 5)], restart));
        // Cut short, it may not be going at all.
        assert!(!removed_since(name, &[change("Removing Work Folders", 5)], restart));
    }

    #[test]
    fn a_part_something_else_turned_off_counts_as_off_and_not_as_removed() {
        assert_eq!(nothing_to_do(part("DiagTrack")), Outcome::TurnedOff);
        assert_eq!(nothing_to_do(part("SmbDirect")), Outcome::AlreadyGone);
    }

    #[test]
    fn a_removal_nobody_waited_for_is_settled_later() {
        let folder = crate::state::tests::temp_dir("settle");
        let journal = Journal(folder.join("changes.json"));
        let titles = || journal.list().unwrap().into_iter().map(|change| change.title).collect::<Vec<_>>();
        let settle = |there: bool, restart: Now| {
            super::settle(&journal, &journal.list().unwrap(), "Work Folders", there, restart);
            titles()
        };
        let (now, minute) = (state::local_now(), chrono::Duration::minutes(1));
        journal.note("Removing SMB Direct", "", "");
        journal.note("Removing Work Folders", "", "");
        // DISM may still be at it, until Windows restarts.
        assert_eq!(settle(true, now - minute), ["Removing Work Folders", "Removing SMB Direct"]);
        assert_eq!(settle(false, now - minute), ["Removed Work Folders", "Removing SMB Direct"]);
        journal.note("Removing Work Folders", "", "");
        assert_eq!(settle(true, now + minute), ["Removed Work Folders", "Removing SMB Direct"]);

        // Its files wait for the restart, and whatever is there after it came anew.
        journal.note("Removed Work Folders, gone after a restart", "", "");
        assert_eq!(settle(true, now - minute)[0], "Removed Work Folders, gone after a restart");
        assert_eq!(settle(true, now + minute)[0], "Removed Work Folders");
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
    fn the_calls_change_only_what_is_there_and_new_accounts_come_first() {
        let calls_of = |key: &str| plan_of(part(key)).calls();
        let telemetry = calls_of("DiagTrack");
        assert_eq!(telemetry[0], json!({ "do": "S", "with": ["DiagTrack", "disabled", "stop"] }));
        let task = r"\Microsoft\Windows\Customer Experience Improvement Program\Consolidator";
        assert_eq!(telemetry[1], json!({ "do": "T", "with": [task, "/DISABLE"] }));
        assert_eq!(telemetry.len(), 5);
        assert_eq!(calls_of("WSAIFabricSvc")[0]["with"][1], "demand");
        let one = |option: &str, name: &str| vec![json!({ "do": "F", "with": [option, name] })];
        assert_eq!(calls_of("SmbDirect"), one("/Disable-Feature", "/FeatureName:SmbDirect"));
        let recorder = "/CapabilityName:App.StepsRecorder~~~~0.0.1.0";
        assert_eq!(calls_of("StepsRecorder"), one("/Remove-Capability", recorder));

        let clock = provisioned::tests::package("Microsoft.WindowsAlarms");
        let all = calls(&[NOTHING, plan_of(part("SmbDirect"))], std::slice::from_ref(&clock), None);
        assert_eq!(all, [clock.removal(), calls_of("SmbDirect").remove(0)]);
    }

    #[test]
    fn copilots_own_uninstaller_runs_last_and_only_with_administrator_rights() {
        let own = copilot::tests::own();
        let clock = provisioned::tests::package("Microsoft.WindowsAlarms");
        let all = calls(&[plan_of(part("SmbDirect"))], std::slice::from_ref(&clock), Some(&own));
        assert_eq!((all.len(), all.last()), (3, Some(&own.call())));
        let declined = Outcome::NotRemoved("Windows didn't get administrator rights.".to_owned());
        assert_eq!(copilot_outcome(3, &Ok(Ran::Cancelled)), declined);
    }

    #[test]
    fn only_what_is_on_the_list_counts_as_changed_here() {
        assert!(changes_service("DiagTrack") && !changes_service("WinDefend"));
        assert!(!changes_task(r"\SomeApp\Task") && !changes_task(r"\Microsoft\Windows\A"));
        assert!(changes_task(&format!("{TASKS}WwanSvc\\OobeDiscovery")));
        assert_eq!(Start::ALL.map(|start| Start::from_sc(start.sc())), Start::ALL.map(Some));
        assert_eq!(Start::from_sc("boot"), None);
    }

    /// What the script writes when every call of the plan goes well but the last, which ends with `code`.
    fn lines(plan: &Plan, code: i64) -> String {
        "0\r\n".repeat(plan.calls().len() - 1) + &format!("{code}\r\n")
    }

    #[test]
    fn a_failure_says_what_to_do_about_it() {
        // Codes of an HRESULT come as signed numbers.
        for (code, said) in [
            (5, "Windows doesn't let even an administrator remove it. (error 5)"),
            (1072, "Windows couldn't remove it. (error 1072)"),
            (-2146498548, "Windows couldn't remove it. (error 0x800F080C)"),
            (
                -2146498554,
                "Windows is waiting for a restart to finish an earlier change. Restart the PC, then try again.",
            ),
            (
                -2146498529,
                "Some of Windows' own files are damaged. Use Repair Windows in Settings, then try again. (error \
                 0x800F081F)",
            ),
        ] {
            assert_eq!(failure(code, "remove it"), said);
        }
    }

    #[test]
    fn each_part_gets_what_the_script_said_of_it() {
        let keys = ["DiagTrack", "PcaSvc", "WorkFolders-Client", "SmbDirect", "lfsvc", "OobeDiscovery"];
        let mut plans: Vec<Plan> = keys.map(|key| plan_of(part(key))).into();
        let codes = [NO_SERVICE, 5, RESTART, -2146498548, 1072];
        let message: String = plans.iter().zip(codes).map(|(plan, code)| lines(plan, code)).collect();
        // What is gone already isn't in the script, and so takes no line of it.
        plans.insert(1, NOTHING);
        let said = outcomes(&plans, &Ok(Ran::Done(0, message.clone())), 0, false);
        let expected = [
            Outcome::TurnedOff,
            Outcome::AlreadyGone,
            Outcome::NotRemoved("Windows doesn't let even an administrator turn it off. (error 5)".to_owned()),
            Outcome::RemovedAtRestart,
            Outcome::NotRemoved("Windows couldn't remove it. (error 0x800F080C)".to_owned()),
            Outcome::NotRemoved("Windows couldn't turn it off. (error 1072)".to_owned()),
            Outcome::NotRemoved("Windows stopped before it got to it.".to_owned()),
        ];
        assert_eq!(said, expected);
        // The same after the lines of two apps for new accounts, whatever those say.
        assert_eq!(outcomes(&plans, &Ok(Ran::Done(0, format!("5\n0\n{message}"))), 2, false), expected);
        let declined = Outcome::NotRemoved("Windows didn't get administrator rights.".to_owned());
        assert_eq!(outcomes(&plans[2..4], &Ok(Ran::Cancelled), 0, false), [declined.clone(), declined]);
        let restricted = outcomes(&plans[2..3], &Ok(Ran::Done(elevated::RESTRICTED, String::new())), 0, false);
        let Outcome::NotRemoved(reason) = &restricted[0] else { panic!("{restricted:?}") };
        assert!(reason.starts_with("Windows doesn't let this app's scripts run"), "{reason}");
        assert_eq!(code_text(-2146498548), "0x800F080C");
        assert_eq!(code_text(3010), "3010");
    }

    #[test]
    fn a_part_is_only_off_once_every_call_of_it_went_well() {
        let telemetry = [plan_of(part("DiagTrack"))];
        let said = |message: &str| outcomes(&telemetry, &Ok(Ran::Done(0, message.to_owned())), 0, false).remove(0);
        assert_eq!(said("0\n0\n0\n0\n0\n"), Outcome::TurnedOff);
        assert!(matches!(said("0\n1\n0\n0\n0\n"), Outcome::NotRemoved(reason) if reason.contains("(error 1)")));
        assert_eq!(said("0\n0\n0\n0\n"), Outcome::NotRemoved("Windows stopped before it got to it.".to_owned()));
    }

    #[test]
    fn a_feature_dism_still_removes_isnt_called_untouched() {
        let feature = || plan_of(part("WorkFolders-Client"));
        let service = || Plan { services: vec![("A", Start::Auto, Start::Disabled)], ..NOTHING };
        let ended = |plans: &[Plan], before, dism| outcomes(plans, &Ok(Ran::Done(1, "0\n".to_owned())), before, dism);
        let working = Outcome::NotRemoved(STILL_RUNNING.to_owned());
        let never = Outcome::NotRemoved("Windows stopped before it got to it.".to_owned());
        let plans = [feature(), feature(), feature()];
        assert_eq!(ended(&plans, 0, true), [Outcome::Removed, working.clone(), never.clone()]);
        assert_eq!(ended(&plans, 0, false), [Outcome::Removed, never.clone(), never.clone()]);
        // It ended at a service, so DISM is at work for something else.
        assert_eq!(
            ended(&[feature(), service(), feature()], 0, true),
            [Outcome::Removed, never.clone(), never.clone()]
        );
        // What was done before the app stopped waiting counts, and the rest is still to come.
        let late = outcomes(&plans, &Ok(Ran::TimedOut("0\n5\n".to_owned())), 0, true);
        let refused = Outcome::NotRemoved("Windows doesn't let even an administrator remove it. (error 5)".to_owned());
        assert_eq!(late, [Outcome::Removed, refused, working.clone()]);
        // It ended at an app for new accounts, or right after the only one.
        assert_eq!(ended(&[feature()], 2, true), [never]);
        assert_eq!(ended(&[feature()], 1, true), [working]);
    }

    #[test]
    fn what_windows_still_keeps_for_new_accounts_counts_more_than_what_dism_said() {
        let spare = ["A.Clock", "A.Tips", "A.Paint"].map(provisioned::tests::package);
        let kept = |reason: &str| Outcome::NotRemoved(reason.to_owned());
        let done = |message: &str| Ok(Ran::Done(0, message.to_owned()));
        assert_eq!(
            spare_outcomes(&spare, &done("5\n0\n5\n"), &spare[1..]),
            [
                Outcome::Removed,
                kept("Windows said it was done, but still keeps it."),
                kept("Windows doesn't let even an administrator remove it. (error 5)"),
            ]
        );
        let cancelled = spare_outcomes(&spare[..1], &Ok(Ran::Cancelled), &spare);
        assert_eq!(cancelled, [kept("Windows didn't get administrator rights.")]);
        let late = spare_outcomes(&spare, &Ok(Ran::TimedOut("0\n5\n".to_owned())), &spare[1..]);
        let refused = kept("Windows doesn't let even an administrator remove it. (error 5)");
        assert_eq!(late, [Outcome::Removed, refused, kept(STILL_RUNNING)]);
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
}
