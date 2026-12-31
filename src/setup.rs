//! Setting up a new PC, once: the drivers to download, the Windows settings, some made by this app and the rest
//! by hand in Settings, the apps winget installs, and what to set in them.

use std::collections::BTreeSet;
use std::path::PathBuf;

use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};

use crate::changes::{self, Set, Step};
use crate::display::{self, Display};
use crate::folders::{self, Whereabouts};
use crate::graphics::{self, Vendor};
use crate::sound::{self, Device, Kind, Use};
use crate::system::{self, Hive};
use crate::{
    applog, apps, cleanup, delivery, devices, firefox, hardware, machine, network_driver, night_light, nvidia, power,
    razer, steam, sticky_keys, store, tweaks,
};

// --- Windows settings ---------------------------------------------------------------------------------------

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const SEARCH: &str = r"Software\Microsoft\Windows\CurrentVersion\Search";
const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
/// What of the taskbar is right in Windows 11 as long as there is no value for it.
const RIGHT_AT_FIRST: [&str; 6] =
    ["TaskbarAl", "TaskbarGlomLevel", "MMTaskbarGlomLevel", "MMTaskbarEnabled", "TaskbarBadges", "TaskbarFlashing"];
/// The value in it that has Explorer leave the ending off the names of files.
const HIDE_EXTENSIONS: &str = "HideFileExt";
/// The one that says whether Explorer shows hidden files: 1 for yes, 2 for no.
const HIDDEN: &str = "Hidden";
/// Most of what Settings has for the Start menu of Windows 11.
const START: &str = r"Software\Microsoft\Windows\CurrentVersion\Start";
const CLIPBOARD: &str = r"Software\Microsoft\Clipboard";
/// The first build with a clipboard history, version 1809 of Windows 10.
const FIRST_WITH_CLIPBOARD_HISTORY: u32 = 17763;
/// Where Explorer looks for how long to hold back the startup apps after the sign-in. Windows comes without this key.
const SERIALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize";
/// What the Microsoft Store's settings are filed under, whether they are made here or by hand.
const STORE: &str = "store-settings";

/// A setting the page makes itself the way Settings does: with the values Settings writes for the user, and the
/// notice it sends so Windows shows the change at once. Those of apps are the values these write. uBlock Origin
/// is the user's to add, on the page it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tweak {
    /// Only for the one card this app knows a better driver for than the one Windows comes with.
    NetworkDriver,
    NightLight,
    DarkMode,
    ShortcutArrows,
    /// What the Start menu of Windows 11 shows, all at once. Its tips and ads go with Windows ads on the Apps tab.
    StartMenu,
    /// How the taskbar of Windows 11 looks, all at once. The Widgets button goes with Widgets on the Apps tab, as
    /// Windows keeps its value from other programs, and so it does what is pinned.
    Taskbar,
    /// What the app changes on the taskbar of Windows 10. News and interests is the user's to turn off, as Windows keeps
    /// its value from other programs too.
    TaskView,
    /// The wait Explorer adds before it opens the startup apps. Settings has no switch for it and Microsoft doesn't
    /// document it. Only offered with Windows on an SSD, as anything slower needs the wait.
    StartupDelay,
    StickyKeys,
    /// Only in the developer build, as most people get by without them.
    FileExtensions,
    /// Those of the user and of programs. Windows' own protected ones have a value of their own and stay hidden.
    HiddenFiles,
    ClipboardHistory,
    Power,
    /// Without it, shutting down ends Windows completely. Hibernation itself stays as it is.
    FastStartup,
    DeliveryOptimization,
    Firefox,
    UblockOrigin,
    Store,
    NvidiaRewards,
    /// The services that come with Razer Synapse, which it works without.
    RazerExtras,
    Steam,
}

impl Tweak {
    pub const ALL: [Tweak; 21] = [
        Tweak::NetworkDriver,
        Tweak::NightLight,
        Tweak::DarkMode,
        Tweak::ShortcutArrows,
        Tweak::StartMenu,
        Tweak::Taskbar,
        Tweak::TaskView,
        Tweak::StartupDelay,
        Tweak::StickyKeys,
        Tweak::FileExtensions,
        Tweak::HiddenFiles,
        Tweak::ClipboardHistory,
        Tweak::Power,
        Tweak::FastStartup,
        Tweak::DeliveryOptimization,
        Tweak::Firefox,
        Tweak::UblockOrigin,
        Tweak::Store,
        Tweak::NvidiaRewards,
        Tweak::RazerExtras,
        Tweak::Steam,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Tweak::NetworkDriver => "network-driver",
            Tweak::NightLight => "night-light",
            Tweak::DarkMode => "dark-mode",
            Tweak::ShortcutArrows => "shortcut-arrows",
            Tweak::StartMenu => "start-menu",
            Tweak::Taskbar => "taskbar",
            Tweak::TaskView => "task-view",
            Tweak::StartupDelay => "startup-delay",
            Tweak::StickyKeys => "sticky-keys",
            Tweak::FileExtensions => "file-extensions",
            Tweak::HiddenFiles => "hidden-files",
            Tweak::ClipboardHistory => "clipboard-history",
            Tweak::Power => "power",
            Tweak::FastStartup => "fast-startup",
            Tweak::DeliveryOptimization => "delivery-optimization",
            Tweak::Firefox => "firefox-settings",
            Tweak::UblockOrigin => "ublock-origin",
            Tweak::Store => STORE,
            Tweak::NvidiaRewards => "nvidia-rewards",
            Tweak::RazerExtras => "razer-extras",
            Tweak::Steam => "steam-settings",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Tweak::NetworkDriver => "Network driver",
            Tweak::NightLight => "Night light",
            Tweak::DarkMode => "Dark mode",
            Tweak::ShortcutArrows => "Shortcut arrows",
            Tweak::StartMenu => "Start menu",
            Tweak::Taskbar => "Taskbar",
            Tweak::TaskView => "Task view button",
            Tweak::StartupDelay => "Startup app delay",
            Tweak::StickyKeys => "Sticky Keys shortcuts",
            Tweak::FileExtensions => "File extensions",
            Tweak::HiddenFiles => "Hidden files",
            Tweak::ClipboardHistory => "Clipboard history",
            Tweak::Power => "Power",
            Tweak::FastStartup => "Fast startup",
            Tweak::DeliveryOptimization => "Delivery Optimization",
            Tweak::Firefox => "Firefox",
            Tweak::UblockOrigin => "uBlock Origin",
            Tweak::Store => "Microsoft Store",
            Tweak::NvidiaRewards => "NVIDIA rewards",
            Tweak::RazerExtras => "Razer Synapse",
            Tweak::Steam => "Steam",
        }
    }

    /// How it is once set.
    pub fn note(self) -> &'static str {
        match self {
            Tweak::NetworkDriver => {
                "Killer's own for the network card E3100G, in place of the older one that comes with Windows."
            }
            Tweak::NightLight => {
                "Warmer colors in the evening, at strength 53 if turned on here. May only start after you sign in again."
            }
            Tweak::DarkMode => "Windows and apps in dark colors.",
            Tweak::ShortcutArrows => "Off shortcut icons for every account, after signing in again.",
            Tweak::StartMenu => {
                "Pinned apps, then all apps as a list. No recently added or most used apps, websites or recent files, \
                 which also go from File Explorer and jump lists."
            }
            Tweak::Taskbar => {
                "Icons in the middle, one for each app, on every display. They can flash and show numbers. Search is \
                 an icon with its label, and the Task view button is gone."
            }
            Tweak::TaskView => "Off the taskbar. Windows key+Tab does the same.",
            Tweak::StartupDelay => {
                "Startup apps open right after you sign in instead of several seconds later. The desktop may stutter until \
                 they are open."
            }
            Tweak::StickyKeys => {
                "Pressing Shift five times or holding it, as in games, no longer brings up a question. Goes for \
                 Filter Keys and Toggle Keys too."
            }
            Tweak::FileExtensions => "Full names in File Explorer, such as main.rs. An open folder may need F5.",
            Tweak::HiddenFiles => {
                "Shown pale in File Explorer, such as the folder AppData. Windows' own protected files stay hidden. An \
                 open folder may need F5."
            }
            Tweak::ClipboardHistory => {
                "Windows key+V shows the last things you copied, passwords too. A restart clears all but what you pin."
            }
            Tweak::Power => {
                "High performance plan, the display off after 3 minutes, and no sleep. May use more energy."
            }
            Tweak::FastStartup => {
                "Shutting down ends Windows and its drivers completely, as a restart does. The PC then takes longer to \
                 start."
            }
            Tweak::DeliveryOptimization => "Updates only from Microsoft, and none sent on to other PCs.",
            Tweak::Firefox => {
                "Strict tracking protection, HTTPS only, and websites are told not to sell your data. Usage data, \
                 sponsored content, and suggestions from Firefox and the search engine in the address bar off. Close \
                 Firefox first."
            }
            Tweak::UblockOrigin => {
                "Blocks ads and trackers in Firefox. Use no other blocker beside it. Firefox opens its page, where \
                 you add it."
            }
            Tweak::Store => "Video autoplay and Personalized experiences off, once the Store is next opened.",
            Tweak::NvidiaRewards => "No more notifications about rewards, after a restart at the latest.",
            Tweak::RazerExtras => {
                "Stops services for usage data, Screen Sync, Mood Analyzer and showing your lighting on streams. \
                 Razer headsets and cushions no longer vibrate with a game, and profiles may no longer switch with \
                 one. Other lighting still works. Updates may turn the services on again."
            }
            Tweak::Steam => {
                "Opens in the Library, with 24-hour chat times. Start with Windows, Remote Play, Broadcasting, \
                 smooth scrolling, game news and library extras off. For every account here. Closes Steam briefly."
            }
        }
    }

    /// Who can take it back where Undo can't.
    pub fn undone_by(self) -> Option<&'static str> {
        match self {
            Tweak::Firefox => Some("Firefox's own settings"),
            Tweak::NvidiaRewards => Some("NVIDIA App's own settings"),
            Tweak::Steam => Some("Steam's own settings"),
            _ => None,
        }
    }

    /// Whether it isn't for every PC, so the page is done without it as well.
    pub fn is_optional(self) -> bool {
        matches!(
            self,
            Tweak::StartupDelay | Tweak::HiddenFiles | Tweak::ClipboardHistory | Tweak::Power | Tweak::FastStartup
        )
    }

    /// What the page says beside the button: whether it is optional, the note, and whether Undo can take it back.
    pub fn before(self) -> String {
        let optional = if self.is_optional() { "Optional. " } else { "" };
        match self.undone_by() {
            Some(who) => format!("{optional}{} Undo can't take this back, only {who} can.", self.note()),
            None if self == Tweak::NetworkDriver => {
                format!("{} The network is gone for a few seconds meanwhile.", self.note())
            }
            None => format!("{optional}{}", self.note()),
        }
    }

    /// What the list of changes calls it. uBlock Origin isn't on it, as the user adds it.
    fn done(self) -> &'static str {
        match self {
            Tweak::NetworkDriver => "Installed Killer's network driver",
            Tweak::NightLight => "Turned on Night light's schedule",
            Tweak::DarkMode => "Turned on dark mode",
            Tweak::ShortcutArrows => "Hid the arrows on shortcuts",
            Tweak::StartMenu => "Changed the Start menu",
            Tweak::Taskbar => "Changed the taskbar",
            Tweak::TaskView => "Hid the Task view button",
            Tweak::StartupDelay => "Turned off the delay for startup apps",
            Tweak::StickyKeys => "Turned off the shortcuts for Sticky Keys",
            Tweak::FileExtensions => "Turned on file extensions",
            Tweak::HiddenFiles => "Made hidden files visible",
            Tweak::ClipboardHistory => "Turned on the clipboard history",
            Tweak::Power => "Changed how Windows saves power",
            Tweak::FastStartup => "Turned off fast startup",
            Tweak::DeliveryOptimization => "Turned off downloads from other PCs",
            Tweak::Firefox => "Changed Firefox's settings",
            Tweak::UblockOrigin => "",
            Tweak::Store => "Changed the Microsoft Store's settings",
            Tweak::NvidiaRewards => "Turned off NVIDIA's notifications about rewards",
            Tweak::RazerExtras => "Turned off Razer's extra services",
            Tweak::Steam => "Changed Steam's settings",
        }
    }

    pub fn button(self) -> &'static str {
        match self {
            Tweak::NightLight | Tweak::DarkMode | Tweak::FileExtensions | Tweak::ClipboardHistory => "Turn on",
            Tweak::StartupDelay
            | Tweak::FastStartup
            | Tweak::StickyKeys
            | Tweak::DeliveryOptimization
            | Tweak::Store
            | Tweak::NvidiaRewards => "Turn off",
            Tweak::NetworkDriver => "Install",
            Tweak::Firefox | Tweak::Steam => "Change",
            Tweak::Power | Tweak::StartMenu | Tweak::Taskbar => "Apply",
            Tweak::HiddenFiles => "Show",
            Tweak::RazerExtras => "Patch",
            Tweak::UblockOrigin => "Open",
            Tweak::ShortcutArrows | Tweak::TaskView => "Hide",
        }
    }

    /// Whether its button only opens where the user does the rest.
    pub fn only_opens(self) -> bool {
        self == Tweak::UblockOrigin
    }

    /// The values Settings writes for it under HKEY_CURRENT_USER, by key and name, or for the startup delay those
    /// Explorer reads. None for the driver, the shortcut arrows, Delivery Optimization and Razer's services, which are
    /// the PC's, for Night light and Sticky Keys, whose values are more than a number, and for the apps, which keep
    /// their settings in places of their own.
    fn values(self) -> &'static [(&'static str, &'static str, u32)] {
        match self {
            Tweak::DarkMode => &[(PERSONALIZE, "AppsUseLightTheme", 0), (PERSONALIZE, "SystemUsesLightTheme", 0)],
            Tweak::NetworkDriver
            | Tweak::NightLight
            | Tweak::ShortcutArrows
            | Tweak::StickyKeys
            | Tweak::Power
            | Tweak::FastStartup
            | Tweak::DeliveryOptimization
            | Tweak::Firefox
            | Tweak::UblockOrigin
            | Tweak::Store
            | Tweak::NvidiaRewards
            | Tweak::RazerExtras
            | Tweak::Steam => &[],
            Tweak::StartMenu => &[
                (START, "ShowRecentList", 0),
                (START, "ShowFrequentList", 0),
                (ADVANCED, "Start_TrackDocs", 0),
                (ADVANCED, "Start_RecoPersonalizedSites", 0),
                // 0 sorts all apps into categories, 1 makes them a grid, and 2 a list.
                (START, "AllAppsViewMode", 2),
            ],
            Tweak::Taskbar => &[
                // 0 hides search, 1 shows its icon, 2 the box, and 3 the icon with its label.
                (SEARCH, "SearchboxTaskbarMode", 3),
                (ADVANCED, "ShowTaskViewButton", 0),
                // 0 is left, 1 the middle.
                (ADVANCED, "TaskbarAl", 1),
                // 0 always combines the windows of an app, 1 once the taskbar is full, and 2 never. The second one is
                // for the other displays.
                (ADVANCED, "TaskbarGlomLevel", 0),
                (ADVANCED, "MMTaskbarGlomLevel", 0),
                (ADVANCED, "MMTaskbarEnabled", 1),
                (ADVANCED, "TaskbarBadges", 1),
                (ADVANCED, "TaskbarFlashing", 1),
            ],
            Tweak::TaskView => &[(ADVANCED, "ShowTaskViewButton", 0)],
            // The wait itself, and whether Explorer then goes on waiting until the PC has little to do.
            Tweak::StartupDelay => &[(SERIALIZE, "StartupDelayInMSec", 0), (SERIALIZE, "WaitforIdleState", 0)],
            Tweak::FileExtensions => &[(ADVANCED, HIDE_EXTENSIONS, 0)],
            Tweak::HiddenFiles => &[(ADVANCED, HIDDEN, 1)],
            Tweak::ClipboardHistory => &[(CLIPBOARD, "EnableClipboardHistory", 1)],
        }
    }

    /// Whether it is set. None where only Settings can make it, as Windows doesn't say how it is, or an organization
    /// decides, and for the shortcuts of Sticky Keys and the like while they are in use.
    pub fn is_set(self) -> Option<bool> {
        match self {
            Tweak::NetworkDriver => network_driver::is_new(),
            Tweak::NightLight => night_light::scheduled(),
            Tweak::ShortcutArrows => Some(tweaks::hide_shortcut_arrows().is_none()),
            Tweak::StickyKeys => sticky_keys::shortcuts_off(),
            Tweak::Power => power::steps().map(|steps| steps.is_empty()),
            Tweak::FastStartup => tweaks::fast_startup_is_off(),
            Tweak::DeliveryOptimization => {
                delivery::mode().filter(|mode| delivery::can_set(*mode)).map(|mode| mode == delivery::OFF)
            }
            Tweak::Firefox => Some(firefox::is_set()),
            Tweak::UblockOrigin => Some(firefox::has_ublock_origin()),
            Tweak::Store => store::all_off(),
            Tweak::NvidiaRewards => nvidia::rewards_off(),
            Tweak::RazerExtras => razer::extras_off(),
            Tweak::Steam => Some(steam::is_set()),
            Tweak::ClipboardHistory if clipboard_history_is_barred() => None,
            Tweak::DarkMode
            | Tweak::StartMenu
            | Tweak::Taskbar
            | Tweak::TaskView
            | Tweak::StartupDelay
            | Tweak::FileExtensions
            | Tweak::HiddenFiles
            | Tweak::ClipboardHistory => Some(is_set_under(self.values(), "")),
        }
    }

    /// Whether all of it takes an administrator. Windows asks only once for all of these together, unlike for the
    /// network driver, which has a script of its own.
    pub fn shares_question(self) -> bool {
        matches!(self, Tweak::ShortcutArrows | Tweak::FastStartup | Tweak::DeliveryOptimization | Tweak::RazerExtras)
    }

    /// The steps that make it, if it is made of steps.
    fn steps(self) -> Result<Vec<Step>, String> {
        Ok(match self {
            Tweak::NetworkDriver => {
                let before = network_driver::version().ok_or("Windows doesn't say which driver it uses now.")?;
                vec![Step::Driver { before, after: network_driver::VERSION.to_owned() }]
            }
            Tweak::NightLight => {
                let after = Some(night_light::EVENING);
                // First, so that it comes on in this color. One that can't be read stays as it is.
                let color = night_light::color().filter(|before| *before != after);
                let mut steps: Vec<Step> = color.map(|before| Step::NightColor { before, after }).into_iter().collect();
                steps.push(Step::NightLight { before: false, after: true });
                steps
            }
            Tweak::DeliveryOptimization => {
                let before = delivery::mode().ok_or("Windows doesn't say how it is set now.")?;
                vec![Step::Downloads { before, after: delivery::OFF }]
            }
            Tweak::Power => power::steps().ok_or("Windows doesn't say how it is set now.")?,
            Tweak::FastStartup => {
                vec![tweaks::turn_off_fast_startup().ok_or("Windows doesn't say how it is set now.")?]
            }
            Tweak::ShortcutArrows => tweaks::hide_shortcut_arrows().into_iter().collect(),
            Tweak::Store => {
                let mut steps = Vec::new();
                for setting in store::Setting::ALL {
                    let before = store::value(setting).map_err(|error| error.to_string())?;
                    if before != Some(false) {
                        steps.push(Step::Store { setting, before, after: Some(false) });
                    }
                }
                steps
            }
            Tweak::RazerExtras => razer::steps(),
            _ => Vec::new(),
        })
    }

    pub fn set(self) -> Result<(), String> {
        match self {
            Tweak::NetworkDriver
            | Tweak::NightLight
            | Tweak::DeliveryOptimization
            | Tweak::Power
            | Tweak::FastStartup
            | Tweak::ShortcutArrows
            | Tweak::Store
            | Tweak::RazerExtras => self.apply(self.steps()?),
            Tweak::Firefox => {
                let back = "Firefox's own settings turn each of them back.";
                self.set_for_good(&changes::journal(), back, || firefox::set().map(|()| None))
            }
            Tweak::UblockOrigin => firefox::open_ublock_origin(),
            Tweak::NvidiaRewards => {
                let back = "NVIDIA App's own settings turn them back on.";
                self.set_for_good(&changes::journal(), back, || nvidia::turn_rewards_off().map(|()| None))
            }
            Tweak::Steam => {
                let back = "Steam's own settings turn each of them back on.";
                self.set_for_good(&changes::journal(), back, steam::set)
            }
            Tweak::StickyKeys => self.write(&sticky_keys::without_shortcuts()),
            Tweak::DarkMode
            | Tweak::StartMenu
            | Tweak::Taskbar
            | Tweak::TaskView
            | Tweak::StartupDelay
            | Tweak::FileExtensions
            | Tweak::HiddenFiles
            | Tweak::ClipboardHistory => self.write(&sets_under(self.values(), "")),
        }
    }

    /// Writes values under HKEY_CURRENT_USER, and has Windows go by them at once.
    fn write(self, sets: &[Set]) -> Result<(), String> {
        changes::all(changes::journal().set(self.done(), self.note(), sets)).map_err(|error| error.to_string())?;
        announce_values(sets.iter().map(|set| (set.key.as_str(), set.value.as_str())));
        Ok(())
    }

    fn apply(self, steps: Vec<Step>) -> Result<(), String> {
        if steps.is_empty() {
            return Ok(());
        }
        changes::journal().apply(steps, |_| (self.done().to_owned(), self.note().to_owned()))
    }

    /// Makes a change Undo can't take back; `back` says what does. It is written down first, so that it is on the
    /// list even if the app ends before `make` is through, and taken off again after an error, which means that
    /// nothing was changed. What `make` returns otherwise is what went wrong with a part of it.
    fn set_for_good(
        self,
        journal: &changes::Journal,
        back: &str,
        make: impl FnOnce() -> Result<Option<String>, String>,
    ) -> Result<(), String> {
        debug_assert!(self.undone_by().is_some(), "{} is said to be undone", self.title());
        let entry = journal
            .begin(self.done(), self.note(), Vec::new(), Some(back))
            .map_err(|error| format!("Nothing changed: it can't be written down. ({error})"))?;
        let made = make();
        if made.is_err() {
            journal.forget(entry);
        }
        made?.map_or(Ok(()), Err)
    }
}

/// Makes these settings one after the other. Returns those that couldn't be made, each with the reason for the user.
/// What Windows asks for permission for comes first, while the user is still there to answer.
pub fn set_all(tweaks: &[Tweak]) -> Vec<(Tweak, String)> {
    let left = tweaks.iter().copied().filter(|tweak| tweak.is_set() != Some(true));
    let (shared, mut others): (Vec<Tweak>, Vec<Tweak>) = left.partition(|tweak| tweak.shares_question());
    others.sort_by_key(|tweak| *tweak != Tweak::NetworkDriver);
    let (mut failed, mut asked, mut changes) = (Vec::new(), Vec::new(), Vec::new());
    for tweak in shared {
        match tweak.steps() {
            Ok(steps) if steps.is_empty() => {}
            Ok(steps) => {
                asked.push(tweak);
                changes.push((steps, move |_: &[Step]| (tweak.done().to_owned(), tweak.note().to_owned())));
            }
            Err(error) => failed.push((tweak, error)),
        }
    }
    let results = changes::journal().apply_each(changes);
    failed.extend(asked.into_iter().zip(results).filter_map(|(tweak, result)| Some((tweak, result.err()?))));
    // Asking once more would only get the same answer.
    let is_no = |(_, error): &&(Tweak, String)| [machine::NO_RIGHTS, machine::NOT_ALLOWED].contains(&error.as_str());
    let no = failed.iter().find(is_no).map(|(_, error)| error.clone());
    for tweak in others {
        let result = match &no {
            Some(error) if tweak == Tweak::NetworkDriver => Err(error.clone()),
            _ => tweak.set(),
        };
        failed.extend(result.err().map(|error| (tweak, error)));
    }
    for (tweak, error) in &failed {
        applog::warning("setup", format!("Couldn't set {}: {error}", tweak.title()));
    }
    failed
}

/// Has Windows, Explorer and the apps look again at these values of HKEY_CURRENT_USER, by key and name, if they go by
/// them.
pub fn announce_values<'a>(values: impl Iterator<Item = (&'a str, &'a str)>) {
    let (mut colors, mut taskbar, mut names, mut keyboard) = (false, false, false, false);
    for (key, name) in values {
        colors |= key == PERSONALIZE;
        keyboard |= sticky_keys::KEYS.contains(&key);
        names |= key == ADVANCED && [HIDE_EXTENSIONS, HIDDEN].contains(&name);
        taskbar |= key == SEARCH || key == ADVANCED;
    }
    if names {
        announce_file_types();
    }
    if keyboard {
        sticky_keys::apply();
    }
    // SAFETY: `w!` makes constants that end with a zero, so they are there for as long as the app runs.
    unsafe {
        if colors {
            announce(windows_sys::w!("ImmersiveColorSet"));
        }
        if taskbar {
            announce(windows_sys::w!("TraySettings"));
        }
    }
}

/// Whether an organization keeps the clipboard history off for every account.
fn clipboard_history_is_barred() -> bool {
    let policy = r"SOFTWARE\Policies\Microsoft\Windows\System";
    system::reg_dword(Hive::LocalMachine, policy, "AllowClipboardHistory") == Some(0)
}

/// Has Explorer draw its files again, as it does once a file type changed. The arrows it has drawn on shortcuts can
/// stay until the next sign-in even so.
pub fn announce_file_types() {
    // SAFETY: SHCNE_ASSOCCHANGED takes no items, and both are null.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
}

/// `key` inside `root`, which tests use to keep away from the real settings.
fn under(root: &str, key: &str) -> String {
    if root.is_empty() { key.to_owned() } else { format!(r"{root}\{key}") }
}

fn is_set_under(values: &[(&str, &str, u32)], root: &str) -> bool {
    sets_under(values, root).is_empty()
}

/// What is left to write. What is right already isn't touched.
fn sets_under(values: &[(&str, &str, u32)], root: &str) -> Vec<Set> {
    let is_right = |key: &str, name: &str, data| match system::reg_dword(Hive::CurrentUser, key, name) {
        Some(now) => now == data,
        None => RIGHT_AT_FIRST.contains(&name),
    };
    let left = |&(key, name, data): &(&str, &str, u32)| {
        let key = under(root, key);
        (!is_right(&key, name, data)).then(|| Set::dword(&key, name, data))
    };
    values.iter().filter_map(left).collect()
}

/// Tells every window that a variable of this account changed.
pub fn announce_variables() {
    // SAFETY: The text ends with a zero and is part of the program.
    unsafe { announce(windows_sys::w!("Environment")) };
}

/// Tells every window that a setting changed, as Settings does. A window that doesn't answer within a second is
/// left to notice later.
///
/// # Safety
///
/// `area` ends with a zero and stays as long as the app runs. Other programs get a copy of it, but the app's own
/// window gets the pointer and may still be reading it after the second is up.
unsafe fn announce(area: *const u16) {
    let mut result = 0usize;
    // SAFETY: The caller vouches for `area`, and `result` is a local out-parameter.
    unsafe {
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, area as isize, SMTO_ABORTIFHUNG, 1000, &mut result);
    }
}

/// Raises the monitors to their best rate, which lasts only once `looks_right` said so. Otherwise they go back.
pub fn raise_rates(displays: &[Display], looks_right: impl FnOnce() -> bool) -> Result<(), String> {
    display::raise(displays).map_err(|error| error.to_string())?;
    if !looks_right() {
        applog::info("setup", "The refresh rate goes back.");
        return display::lower(displays, false).map_err(|error| error.to_string());
    }
    // As Windows gives it now, which may be 1 Hz beside what it was asked for.
    let rate = |display: &Display| display::rate_of(&display.id).unwrap_or(display.best);
    let rates: Vec<u32> = displays.iter().map(rate).collect();
    let step = |(display, &after): (&Display, &u32)| {
        let (display, before) = (display.id.clone(), display.now);
        Step::RefreshRate { display, before, after }
    };
    let steps: Vec<Step> = displays.iter().zip(&rates).map(step).collect();
    let raised = |display: &Display| format!("{} from {} to {} Hz", display.name, display.now, display.best);
    let title = "Raised the refresh rate";
    let detail = format!("{}.", displays.iter().map(raised).collect::<Vec<_>>().join(", "));
    let journal = changes::journal();
    let id = match journal.begin(title, &detail, steps.clone(), None) {
        Ok(id) => id,
        Err(error) => {
            // What can't be undone later doesn't stay now.
            return Err(format!("The way back can't be written down. {} ({error})", put_back(displays)));
        }
    };
    let kept = displays.iter().zip(rates).try_for_each(|(display, rate)| display::set_rate(&display.id, rate, true));
    kept.map_err(|error| {
        applog::warning("setup", format!("The refresh rate doesn't last: {error}"));
        let back = put_back(displays);
        // Nothing, unless a monitor didn't go back.
        journal.keep_what_changed(id, &steps, |_| (title.to_owned(), detail.clone()));
        format!("Windows didn't keep the new rate. {back} ({error})")
    })
}

/// Puts the rates back after a failure and says whether that worked.
fn put_back(displays: &[Display]) -> &'static str {
    match display::lower(displays, true) {
        Ok(()) => "The old one is back.",
        Err(_) => "The old one didn't come back either, so set it in Settings.",
    }
}

/// What makes the device the default for everything, None if Windows doesn't say which it is `now`.
fn steps_to_use(kind: Kind, id: &str, now: impl Fn(Use) -> Option<String>) -> Option<Vec<Step>> {
    let (sound, media, calls) = (now(Use::Sound)?, now(Use::Media)?, now(Use::Calls)?);
    // Putting back the device for sound sets the one for media too, so one of its own comes after that.
    let own_media = media != sound;
    let step = |used, before| Step::Sound { kind, used, before, after: id.to_owned() };
    let mut steps = Vec::new();
    if sound != id {
        steps.push(step(Use::Sound, sound));
    }
    if own_media {
        steps.push(step(Use::Media, media));
    }
    if calls != id {
        steps.push(step(Use::Calls, calls));
    }
    Some(steps)
}

/// The device the user picked becomes the default for sound and for calls.
pub fn use_for_all(kind: Kind, device: &Device) -> Result<(), String> {
    let steps = steps_to_use(kind, &device.id, |used| sound::default_of(kind, used))
        .ok_or("Windows doesn't say which device it uses now.")?;
    if steps.is_empty() {
        return Ok(());
    }
    let title = format!("Chose {}", device.name);
    let detail = match kind {
        Kind::Speakers => "Windows plays sound and calls through it.",
        Kind::Microphones => "Windows records with it, in calls too.",
    };
    changes::journal().apply(steps, |_| (title.clone(), detail.to_owned()))
}

// --- Apps and drivers ---------------------------------------------------------------------------------------

const NVIDIA_APP: &str = "https://www.nvidia.com/en-us/software/nvidia-app/";
const AMD_DRIVERS: &str = "https://www.amd.com/en/support/download/drivers.html";
const INTEL_CHIPSET: &str = "https://www.intel.com/content/www/us/en/download/19347/chipset-inf-utility.html";
/// The USB vendor IDs of the device makers whose app the page offers.
const RAZER: &str = "1532";
const LOGITECH: &str = "046D";

/// The languages Firefox comes in as a winget package of its own, such as Mozilla.Firefox.de. American English
/// is Mozilla.Firefox itself.
const FIREFOX_LANGUAGES: &str = "ach af an ar ast az be bg bn br bs ca ca-valencia cak cs cy da de dsb el en-CA en-GB \
    eo es-AR es-CL es-ES es-MX et eu fa ff fi fr fur fy-NL ga-IE gd gl gn gu-IN he hi-IN hr hsb hu hy-AM ia id is it \
    ja ka kab kk km kn ko lij lt lv mk mr ms my nb-NO ne-NP nl nn-NO oc pa-IN pl pt-BR pt-PT rm ro ru sc sco si sk sl \
    son sq sr sv-SE szl ta te tg th tl tr trs uk ur uz vi xh zh-CN zh-TW";

/// Where an offer comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The winget package that installs it.
    Winget(String),
    /// The maker's download page, where winget has no package for it.
    Page(&'static str),
}

/// An app or driver the page offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub key: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    pub source: Source,
    pub installed: bool,
}

/// What the page found on the PC, which decides what it offers and what is done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// Each setting the page can make, and whether it is made.
    pub tweaks: Vec<(Tweak, bool)>,
    /// Whether the taskbar has News and interests on it.
    pub news: bool,
    /// The names of the installed programs, as Installed apps lists them.
    pub programs: Vec<String>,
    /// The package families of the Store apps installed for this account, such as
    /// SpotifyAB.SpotifyMusic_zpdnekdrzrea0.
    pub packages: Vec<String>,
    /// Whether there is no Microsoft Store.
    pub no_store: bool,
    pub graphics: Vec<Vendor>,
    pub processor: Option<Vendor>,
    /// The instance IDs of the devices present, such as USB\VID_1532&PID_0E03\….
    pub devices: Vec<String>,
    /// The language Windows is shown in, such as de-DE.
    pub language: String,
    /// The graphics vendors' apps, where installed.
    pub vendor_apps: Vec<(Vendor, PathBuf)>,
    pub displays: Vec<Display>,
    pub speakers: Vec<Device>,
    pub microphones: Vec<Device>,
    /// Where the user's files are, if they could be on another drive.
    pub folders: Option<Whereabouts>,
}

impl Found {
    /// Whether a program whose name is one of `programs`, or begins with one and a space, is installed, or a
    /// Store app whose package family begins with one of `packages`.
    fn has(&self, programs: &[&str], packages: &[&str]) -> bool {
        let programs: Vec<String> = programs.iter().map(|program| program.to_lowercase()).collect();
        let packages: Vec<String> = packages.iter().map(|package| package.to_lowercase()).collect();
        let program = |name: &String| {
            let name = name.to_lowercase();
            programs.iter().any(|program| {
                name == *program || name.strip_prefix(program.as_str()).is_some_and(|rest| rest.starts_with(' '))
            })
        };
        let package = |family: &String| {
            let family = family.to_lowercase();
            packages.iter().any(|package| family.starts_with(package.as_str()))
        };
        self.programs.iter().any(program) || self.packages.iter().any(package)
    }

    pub fn vendor_app(&self, vendor: Vendor) -> Option<&PathBuf> {
        self.vendor_apps.iter().find(|(other, _)| *other == vendor).map(|(_, exe)| exe)
    }

    /// The apps winget installs, by name.
    pub fn apps(&self) -> Vec<Offer> {
        let mut apps: Vec<Offer> =
            self.offers().into_iter().filter(|offer| matches!(offer.source, Source::Winget(_))).collect();
        apps.sort_by_key(|offer| offer.name.to_lowercase());
        apps
    }

    /// The drivers and graphics apps to download from their makers, the chipset driver first as the makers advise, and
    /// the driver this app installs.
    pub fn drivers(&self) -> Vec<Setting> {
        let from_makers = self.offers().into_iter().filter_map(|offer| match offer.source {
            Source::Page(page) => Some(Setting::Download(offer, page)),
            Source::Winget(_) => None,
        });
        from_makers.chain(self.made(Tweak::NetworkDriver)).collect()
    }

    fn offers(&self) -> Vec<Offer> {
        let mut offers = Vec::new();
        let mut offer = |key, name, note, source, programs: &[&str], packages: &[&str]| {
            let installed = self.has(programs, packages);
            offers.push(Offer { key, name, note, source, installed });
        };
        let winget = |id: &str| Source::Winget(id.to_owned());
        let firefox = Source::Winget(firefox_package(&self.language));
        offer(
            "firefox",
            "Firefox",
            "A browser to use instead of Edge.",
            firefox,
            &["Mozilla Firefox"],
            &["Mozilla.Firefox_"],
        );
        offer("steam", "Steam", "Games, and the store they come from.", winget("Valve.Steam"), &["Steam"], &[]);
        offer(
            "discord",
            "Discord",
            "Chat and voice calls, mostly for games.",
            winget("Discord.Discord"),
            &["Discord"],
            &[],
        );
        offer(
            "spotify",
            "Spotify",
            "Music and podcasts.",
            winget("Spotify.Spotify"),
            &["Spotify"],
            &["SpotifyAB.SpotifyMusic_"],
        );
        offer(
            "ubisoft-connect",
            "Ubisoft Connect",
            "Only for games from Ubisoft.",
            winget("Ubisoft.Connect"),
            &["Ubisoft Connect"],
            &[],
        );
        if has_vendor(&self.devices, RAZER) {
            let note = "Settings and lighting for your Razer devices.";
            offer(
                "razer-synapse",
                "Razer Synapse",
                note,
                winget("RazerInc.RazerInstaller.Synapse4"),
                &["Razer Synapse"],
                &[],
            );
        }
        if has_vendor(&self.devices, LOGITECH) {
            let note = "Settings and lighting for your Logitech G devices.";
            offer("logitech-g-hub", "Logitech G HUB", note, winget("Logitech.GHUB"), &["Logitech G HUB"], &[]);
        }
        match self.processor {
            Some(Vendor::Amd) => {
                let note = "Under Chipsets on AMD's page. Restart after installing.";
                offer(
                    "amd-chipset",
                    "AMD chipset driver",
                    note,
                    Source::Page(AMD_DRIVERS),
                    &["AMD Chipset Software"],
                    &[],
                );
            }
            Some(Vendor::Intel) => {
                let note = "Optional, as Windows has one. Restart after installing.";
                // Its uninstall entry calls some versions SetupChipset.
                let programs = ["Intel(R) Chipset Device Software", "SetupChipset"];
                offer("intel-chipset", "Intel chipset driver", note, Source::Page(INTEL_CHIPSET), &programs, &[]);
            }
            _ => {}
        }
        let note = "Installs the graphics driver and keeps it up to date.";
        if self.graphics.contains(&Vendor::Nvidia) {
            offer("nvidia-app", "NVIDIA App", note, Source::Page(NVIDIA_APP), &["NVIDIA App"], &[]);
        }
        if self.graphics.contains(&Vendor::Amd) {
            offer(
                "amd-software",
                "AMD Software: Adrenalin Edition",
                note,
                Source::Page(AMD_DRIVERS),
                &["AMD Software"],
                &[],
            );
        }
        offers
    }

    /// What to set in Windows, in the order Settings lists it, so the list goes through Settings once from the top.
    pub fn windows(&self) -> Vec<Setting> {
        let tweak = |tweak| self.made(tweak);
        let guide = |key, title, text, target: &str| {
            Some(Setting::ByHand(Guide { key, title, text, open: Some(target.to_owned()) }))
        };
        // A PC without a microphone has none to choose.
        let sound = |kind, devices: &[Device]| (!devices.is_empty()).then(|| Setting::Sound(kind, devices.to_vec()));
        [
            // System
            tweak(Tweak::NightLight).or_else(|| {
                let text = "Set the strength to 53 and turn on Schedule night light.";
                guide("night-light", "Night light", text, "ms-settings:nightlight")
            }),
            (!self.displays.is_empty()).then(|| Setting::RefreshRate(self.displays.clone())),
            sound(Kind::Speakers, &self.speakers),
            sound(Kind::Microphones, &self.microphones),
            // Power
            tweak(Tweak::Power),
            tweak(Tweak::FastStartup),
            // Storage
            self.folders.clone().map(Setting::Folders),
            // System > Advanced
            tweak(Tweak::FileExtensions),
            tweak(Tweak::HiddenFiles),
            // System > Clipboard
            tweak(Tweak::ClipboardHistory),
            // Network & internet
            guide(
                "network",
                "Network",
                "Private only at home, to reach a printer or NAS. Public elsewhere.",
                "ms-settings:network",
            ),
            // Personalization
            tweak(Tweak::DarkMode),
            // Themes, Desktop icon settings
            tweak(Tweak::ShortcutArrows),
            // Start
            tweak(Tweak::StartMenu),
            // Taskbar
            tweak(Tweak::Taskbar),
            tweak(Tweak::TaskView),
            self.news.then_some(Setting::ByHand(Guide {
                key: "news-and-interests",
                title: "News and interests",
                text: "Right-click an empty spot on the taskbar, then News and interests > Turn off.",
                open: None,
            })),
            // Apps > Startup
            tweak(Tweak::StartupDelay),
            // Accessibility > Keyboard
            tweak(Tweak::StickyKeys),
            // Windows Update, Advanced options
            tweak(Tweak::DeliveryOptimization).or_else(|| {
                guide(
                    "delivery-optimization",
                    "Delivery Optimization",
                    "Turn off downloads from other PCs.",
                    "ms-settings:delivery-optimization",
                )
            }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// A setting the page makes, and whether it is made, where the look found it.
    fn made(&self, tweak: Tweak) -> Option<Setting> {
        self.tweaks.iter().find(|(other, _)| *other == tweak).map(|&(tweak, set)| Setting::Made(tweak, set))
    }

    /// What to set in the Microsoft Store and in the apps installed, by name, with Firefox's add-on after it.
    pub fn app_settings(&self) -> Vec<Setting> {
        let offers = self.offers();
        let installed = |key: &str| offers.iter().any(|offer| offer.key == key && offer.installed);
        let mut settings = Vec::new();
        if let Some(exe) = self.vendor_app(Vendor::Amd) {
            settings.push(Setting::ByHand(Guide {
                key: "amd-software-settings",
                title: "AMD Software",
                text: "Install the newest driver and restart. Turn off News and offers, Game Advisor, Issue Detection \
                       and the User Experience Program.",
                open: Some(exe.display().to_string()),
            }));
        }
        if installed("firefox") {
            settings.extend([Tweak::Firefox, Tweak::UblockOrigin].into_iter().filter_map(|tweak| self.made(tweak)));
        }
        if !self.no_store {
            settings.push(self.made(Tweak::Store).unwrap_or_else(|| {
                Setting::ByHand(Guide {
                    key: STORE,
                    title: "Microsoft Store",
                    text: "Turn off Video autoplay and Personalized experiences.",
                    open: Some("ms-windows-store://settings".to_owned()),
                })
            }));
        }
        if let Some(exe) = self.vendor_app(Vendor::Nvidia) {
            let rewards = self.made(Tweak::NvidiaRewards);
            let text = if rewards.is_some() {
                "Install the newest driver under Drivers and restart. Turn on G-SYNC if your monitor has it, and turn \
                 off usage data under Privacy."
            } else {
                "Install the newest driver under Drivers and restart. Turn on G-SYNC if your monitor has it. Turn off \
                 Rewards notifications and, under Privacy, usage data."
            };
            let open = Some(exe.display().to_string());
            settings.push(Setting::ByHand(Guide { key: "nvidia-app-settings", title: "NVIDIA App", text, open }));
            settings.extend(rewards);
        }
        // Not by its offer, which is only there while a Razer device is plugged in.
        if self.has(&["Razer Synapse"], &[]) {
            settings.extend(self.made(Tweak::RazerExtras));
        }
        if installed("steam") {
            settings.extend(self.made(Tweak::Steam));
        }
        settings
    }
}

/// The Firefox package in the language Windows is shown in, or else in American English.
pub fn firefox_package(language: &str) -> String {
    let find = |tag: &str| FIREFOX_LANGUAGES.split_whitespace().find(|known| known.eq_ignore_ascii_case(tag));
    let base = language.split('-').next().unwrap_or_default();
    match find(language).or_else(|| find(base)) {
        Some(known) => format!("Mozilla.Firefox.{known}"),
        None => "Mozilla.Firefox".to_owned(),
    }
}

/// Whether one of the devices is the USB vendor's, plugged in or over Bluetooth, which gives the vendor ID after
/// the 0002 that marks it as a USB one. Product 0000 is none of theirs: some controllers of other makers show a
/// part with Logitech's ID and that product.
pub fn has_vendor(devices: &[String], vendor: &str) -> bool {
    let usb = format!("VID_{vendor}&").to_uppercase();
    let bluetooth = format!("VID&0002{vendor}_").to_uppercase();
    devices.iter().map(|id| id.to_uppercase()).any(|id| {
        (id.contains(&usb) || id.contains(&bluetooth)) && !id.contains("PID_0000") && !id.contains("PID&0000")
    })
}

/// The command a console runs to install the packages one after another, with winget by its full path. Without
/// winget, cmd says that it doesn't know the command, which is the truth.
pub fn install_command(packages: &[String]) -> String {
    let winget = system::winget().map_or_else(|| "winget".to_owned(), |path| system::console_path(&path));
    install_with(&winget, packages)
}

/// The last line tells whether all went well, as what winget said of the first apps may be out of sight by then.
fn install_with(winget: &str, packages: &[String]) -> String {
    // A space after the = would be a value too.
    let mut command = "title Install apps & set uc_failed=".to_owned();
    for package in packages {
        command.push_str(&format!(
            "& echo. & echo Installing {package}... & {winget} install --id {package} --exact --source winget \
             --accept-package-agreements --accept-source-agreements \
             || (echo {package}: winget reported a problem, see above. & set uc_failed=1) "
        ));
    }
    command.push_str(
        "& echo. & if defined uc_failed (echo Finished, but not everything was installed. See above.) \
         else (echo Finished. You can close this window.)",
    );
    command
}

/// The first build with News and interests, version 1909 of Windows 10.
const FIRST_WITH_NEWS: u32 = 18363;

/// Whether the taskbar has News and interests on it, which only Windows 10 has. It starts out on. Turning it off once
/// made `mode` 2. With the later updates it leaves that alone, and `unpinned` isn't 0 any more. Where the `policy` is
/// 0, it is gone from the taskbar and its menu.
fn has_news(build: Option<u32>, server: bool, policy: Option<u32>, mode: Option<u32>, unpinned: Option<u32>) -> bool {
    build.is_some_and(|build| (FIRST_WITH_NEWS..system::WINDOWS_11).contains(&build))
        && !server
        && policy != Some(0)
        && mode != Some(2)
        && unpinned.unwrap_or(0) == 0
}

/// Looks at the PC. Takes some milliseconds, and wakes no drive.
pub fn look() -> Found {
    let build = system::windows_build();
    let windows_11 = build.is_some_and(|build| build >= system::WINDOWS_11);
    let tweaks = Tweak::ALL
        .into_iter()
        .filter(|tweak| match tweak {
            Tweak::StartMenu | Tweak::Taskbar => windows_11,
            Tweak::TaskView => !windows_11,
            Tweak::StartupDelay => hardware::on_ssd(&system::windows_dir()),
            Tweak::FileExtensions => cleanup::DEVELOPER,
            Tweak::ClipboardHistory => build.is_some_and(|build| build >= FIRST_WITH_CLIPBOARD_HISTORY),
            _ => true,
        })
        .filter_map(|tweak| Some((tweak, tweak.is_set()?)))
        .collect();
    let policy =
        system::reg_dword(Hive::LocalMachine, r"SOFTWARE\Policies\Microsoft\Windows\Windows Feeds", "EnableFeeds");
    let feeds =
        |name: &str| system::reg_dword(Hive::CurrentUser, r"Software\Microsoft\Windows\CurrentVersion\Feeds", name);
    let (mode, unpinned) = (feeds("ShellFeedsTaskbarViewMode"), feeds("UnpinReason"));
    let mut graphics: Vec<Vendor> =
        graphics::detect().unwrap_or_default().into_iter().map(|card| card.vendor).collect();
    graphics.dedup();
    let vendor_apps =
        graphics.iter().filter_map(|&vendor| graphics::vendor_app(vendor).map(|app| (vendor, app.exe))).collect();
    let processor = match system::reg_string(
        Hive::LocalMachine,
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "VendorIdentifier",
    ) {
        Some(id) if id.contains("AMD") => Some(Vendor::Amd),
        Some(id) if id.contains("Intel") => Some(Vendor::Intel),
        _ => None,
    };
    Found {
        tweaks,
        news: has_news(build, system::is_server(), policy, mode, unpinned),
        programs: apps::installed_names(),
        packages: apps::installed_families(),
        no_store: store::missing(),
        graphics,
        processor,
        devices: devices::present_ids().unwrap_or_default(),
        language: ui_language(),
        vendor_apps,
        displays: display::displays(),
        speakers: sound::devices(Kind::Speakers),
        microphones: sound::devices(Kind::Microphones),
        folders: folders::look(),
    }
}

/// The language Windows is shown in for the user, such as de-DE.
pub fn ui_language() -> String {
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let mut count = 0u32;
    let mut length = 0u32;
    // SAFETY: A null buffer only asks for the length, which goes with the count into local u32s.
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, std::ptr::null_mut(), &mut length) } == 0 {
        return String::new();
    }
    let mut buffer = vec![0u16; length as usize];
    // SAFETY: The buffer has as many u16s as `length` says, which counts characters.
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer.as_mut_ptr(), &mut length) } == 0 {
        return String::new();
    }
    // A list of names, each ended by a zero: the first is the one in use.
    system::from_wide(&buffer)
}

// --- What is done by hand -----------------------------------------------------------------------------------

/// Something to do by hand, which the user ticks off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guide {
    pub key: &'static str,
    pub title: &'static str,
    pub text: &'static str,
    /// What its Open button opens, as a step's would.
    pub open: Option<String>,
}

/// A row of the lists of drivers and settings: a setting this app makes, and whether it is made, one made by hand, a
/// device to choose, which only the user knows, the monitors' refresh rates, which only the user can see to be right,
/// the drive the user's files are on, or a driver to download, and its maker's page for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    Made(Tweak, bool),
    ByHand(Guide),
    Sound(Kind, Vec<Device>),
    RefreshRate(Vec<Display>),
    Folders(Whereabouts),
    Download(Offer, &'static str),
}

impl Setting {
    pub fn key(&self) -> &'static str {
        match self {
            Setting::Made(tweak, _) => tweak.key(),
            Setting::ByHand(guide) => guide.key,
            Setting::Sound(Kind::Speakers, _) => "main-speakers",
            Setting::Sound(Kind::Microphones, _) => "main-microphone",
            Setting::RefreshRate(_) => "refresh-rate",
            Setting::Folders(_) => FOLDERS,
            Setting::Download(offer, _) => offer.key,
        }
    }

    /// The setting, if it isn't made yet and takes no more than a click on its button.
    pub fn left_to_make(&self) -> Option<Tweak> {
        match self {
            Setting::Made(tweak, false) if !tweak.only_opens() => Some(*tweak),
            _ => None,
        }
    }

    /// Whether it is part of what there is to do. An optional one only is once it is made.
    pub fn counts(&self) -> bool {
        !matches!(self, Setting::Made(tweak, false) if tweak.is_optional())
    }

    /// Whether it is done. `ticked` are the keys of what the user ticked off.
    pub fn is_done(&self, ticked: &BTreeSet<String>) -> bool {
        match self {
            Setting::Made(_, made) => *made,
            Setting::ByHand(_) => ticked.contains(self.key()),
            // With only one there is nothing to choose.
            Setting::Sound(_, devices) => devices.len() == 1 || ticked.contains(self.key()),
            Setting::RefreshRate(displays) => displays.iter().all(Display::is_at_best),
            // Ticked off once the user said that they stay on the drive with Windows.
            Setting::Folders(found) => found.is_off_system_drive() || ticked.contains(FOLDERS),
            Setting::Download(offer, _) => offer.installed,
        }
    }
}

/// What the drive for the user's files is ticked off under.
pub const FOLDERS: &str = "folders";

/// The rate each monitor runs at, such as 'LG ULTRAGEAR at 144 Hz', or what those not at their best could do.
pub fn rates_now(displays: &[Display]) -> String {
    let below: Vec<String> = displays
        .iter()
        .filter(|display| !display.is_at_best())
        .map(|display| format!("{} runs at {} Hz and can do {} Hz.", display.name, display.now, display.best))
        .collect();
    if !below.is_empty() {
        return format!("{} Smoother, but takes more power.", below.join(" "));
    }
    let rate = |display: &Display| match display.dynamic {
        true => format!("{} at up to {} Hz", display.name, display.best),
        false => format!("{} at {} Hz", display.name, display.now),
    };
    displays.iter().map(rate).collect::<Vec<_>>().join(", ")
}

/// Which devices are used now, such as 'Headset' or 'Speakers for sound, Headset for calls'.
pub fn used_now(devices: &[Device]) -> String {
    let name = |used: fn(&Device) -> bool| devices.iter().find(|device| used(device)).map(|device| &device.name);
    match (name(|device| device.for_sound), name(|device| device.for_calls)) {
        (Some(sound), Some(calls)) if sound != calls => format!("{sound} for sound, {calls} for calls"),
        (Some(name), _) | (None, Some(name)) => name.clone(),
        (None, None) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::{Folder, Place};

    #[test]
    fn settings_are_written_and_read_back_as_settings_writes_them() {
        let key = system::TestKey::new("setup");
        let dir = crate::state::tests::temp_dir("setup");
        let journal = changes::Journal(dir.join("changes.json"));
        for tweak in Tweak::ALL.into_iter().filter(|tweak| !tweak.values().is_empty()) {
            let root = under(&key, tweak.key());
            let set = || {
                assert!(!is_set_under(tweak.values(), &root), "{tweak:?} counted as set before it was");
                changes::all(journal.set(tweak.done(), tweak.note(), &sets_under(tweak.values(), &root))).unwrap();
                assert!(is_set_under(tweak.values(), &root), "{tweak:?} not set after setting it");
            };
            set();
            journal.undo(&journal.list().unwrap()[0]).unwrap();
            set();
        }
        // One value of two is not enough for dark mode.
        let root = under(&key, Tweak::DarkMode.key());
        system::create_reg_dword(Hive::CurrentUser, &under(&root, PERSONALIZE), "SystemUsesLightTheme", 1).unwrap();
        assert!(!is_set_under(Tweak::DarkMode.values(), &root));
    }

    #[test]
    fn the_taskbar_is_changed_only_where_it_differs() {
        let root = system::TestKey::new("taskbar");
        let left =
            || -> Vec<String> { sets_under(Tweak::Taskbar.values(), &root).into_iter().map(|set| set.value).collect() };
        // On a new PC, all but these two are as they should be, though Windows has no value for them yet.
        assert_eq!(left(), ["SearchboxTaskbarMode", "ShowTaskViewButton"]);
        // On the left, and combined only once the taskbar is full.
        let write =
            |key, name, data| system::create_reg_dword(Hive::CurrentUser, &under(&root, key), name, data).unwrap();
        write(SEARCH, "SearchboxTaskbarMode", 3);
        write(ADVANCED, "ShowTaskViewButton", 0);
        write(ADVANCED, "TaskbarAl", 0);
        write(ADVANCED, "TaskbarGlomLevel", 1);
        write(ADVANCED, "TaskbarBadges", 1);
        assert_eq!(left(), ["TaskbarAl", "TaskbarGlomLevel"]);
    }

    #[test]
    fn a_device_of_its_own_for_music_comes_back_too() {
        let steps = |sound: &str, media: &str, calls: &str| {
            let now = |used| {
                Some(match used {
                    Use::Sound => sound.to_owned(),
                    Use::Media => media.to_owned(),
                    Use::Calls => calls.to_owned(),
                })
            };
            let steps = steps_to_use(Kind::Speakers, "new", now).unwrap();
            let used = steps.into_iter().map(|step| match step {
                Step::Sound { used, before, after, .. } if after == "new" => (used, before),
                step => panic!("{step:?}"),
            });
            used.collect::<Vec<_>>()
        };
        let before = |used, before: &str| (used, before.to_owned());
        assert_eq!(steps("new", "new", "new"), []);
        assert_eq!(steps("old", "old", "new"), [before(Use::Sound, "old")]);
        assert_eq!(steps("old", "old", "old"), [before(Use::Sound, "old"), before(Use::Calls, "old")]);
        assert_eq!(steps("old", "tv", "new"), [before(Use::Sound, "old"), before(Use::Media, "tv")]);
        assert_eq!(steps("new", "tv", "new"), [before(Use::Media, "tv")]);
        // Putting back the old one for sound takes the music along, so it is told where it was.
        assert_eq!(steps("old", "new", "new"), [before(Use::Sound, "old"), before(Use::Media, "new")]);
        assert!(steps_to_use(Kind::Speakers, "new", |_| None).is_none());
    }

    #[test]
    fn what_cant_be_undone_is_written_down_before_it_is_made() {
        let folder = crate::state::tests::temp_dir("setup-lasting");
        let journal = changes::Journal(folder.join("changes.json"));
        let listed = || journal.list().unwrap().len();
        let set = |made: Result<Option<String>, String>| {
            let before = listed();
            Tweak::Steam.set_for_good(&journal, "Steam's settings.", || {
                assert_eq!(listed(), before + 1, "on the list while it is being made");
                made
            })
        };
        assert_eq!(set(Err("Steam is still open.".to_owned())), Err("Steam is still open.".to_owned()));
        assert_eq!(listed(), 0, "nothing was changed");
        assert_eq!(set(Ok(Some("One file is locked.".to_owned()))), Err("One file is locked.".to_owned()));
        assert_eq!(listed(), 1, "the rest was changed");
        assert_eq!(set(Ok(None)), Ok(()));
        assert_eq!(listed(), 2);
    }

    #[test]
    fn firefox_comes_in_the_language_of_windows() {
        assert_eq!(firefox_package("de-DE"), "Mozilla.Firefox.de");
        assert_eq!(firefox_package("de-AT"), "Mozilla.Firefox.de");
        assert_eq!(firefox_package("en-GB"), "Mozilla.Firefox.en-GB");
        assert_eq!(firefox_package("pt-br"), "Mozilla.Firefox.pt-BR");
        assert_eq!(firefox_package("sv-SE"), "Mozilla.Firefox.sv-SE");
        assert_eq!(firefox_package("en-US"), "Mozilla.Firefox");
        assert_eq!(firefox_package("en-AU"), "Mozilla.Firefox");
        assert_eq!(firefox_package(""), "Mozilla.Firefox");
    }

    #[test]
    fn device_makers_are_told_by_their_usb_vendor_id() {
        let devices = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        assert!(has_vendor(&devices(&[r"USB\VID_1532&PID_0E03\5&12345678&0&6"]), RAZER));
        assert!(has_vendor(
            &devices(&[r"HID\{00001124-0000-1000-8000-00805f9b34fb}_VID&0002046d_PID&b023\9&1"]),
            LOGITECH
        ));
        assert!(!has_vendor(&devices(&[r"USB\VID_046E&PID_0001\1", r"PCI\VEN_1532&DEV_0001\3"]), RAZER));
        assert!(!has_vendor(&devices(&[r"USB\VID_046DA&PID_0001\1"]), LOGITECH));
        // What a Razer controller shows besides its own parts.
        assert!(!has_vendor(&devices(&[r"USB\VID_046D&PID_0000&IG_01\8&12345678&0&01"]), LOGITECH));
    }

    fn found() -> Found {
        Found { language: "de-DE".into(), ..Found::default() }
    }

    #[test]
    fn installed_apps_are_found_by_name_or_store_package() {
        let mut found = found();
        found.programs =
            vec!["Mozilla Firefox (x64 de)".into(), "Steam".into(), "Discord Helper".into(), "SteamVR".into()];
        found.packages = vec!["SpotifyAB.SpotifyMusic_zpdnekdrzrea0".into()];
        let installed: Vec<&str> = found.apps().iter().filter(|offer| offer.installed).map(|offer| offer.key).collect();
        // "Discord Helper" begins with Discord and a space, as a program's name may go on with its version.
        assert_eq!(installed, ["discord", "firefox", "spotify", "steam"]);
        found.programs = vec!["SteamVR".into()];
        found.packages.clear();
        assert!(found.apps().iter().all(|offer| !offer.installed));
    }

    #[test]
    fn drivers_and_device_apps_follow_the_hardware() {
        let mut found = found();
        assert_eq!(found.apps().len(), 5);
        assert!(found.drivers().is_empty());
        found.graphics = vec![Vendor::Nvidia];
        found.processor = Some(Vendor::Intel);
        found.devices = vec![r"USB\VID_1532&PID_0E03\5".into()];
        found.programs = vec!["SetupChipset".into()];
        let keys = |offers: Vec<Offer>| offers.iter().map(|offer| offer.key).collect::<Vec<_>>();
        assert_eq!(keys(found.apps()), ["discord", "firefox", "razer-synapse", "spotify", "steam", "ubisoft-connect"]);
        let drivers = |found: &Found| -> Vec<(&str, bool)> {
            found.drivers().iter().map(|driver| (driver.key(), driver.is_done(&BTreeSet::new()))).collect()
        };
        assert_eq!(drivers(&found), [("intel-chipset", true), ("nvidia-app", false)]);
        found.graphics = vec![Vendor::Amd];
        found.processor = Some(Vendor::Amd);
        assert_eq!(drivers(&found), [("amd-chipset", false), ("amd-software", false)]);
        // Its card is there.
        found.tweaks.push((Tweak::NetworkDriver, false));
        assert_eq!(drivers(&found)[2], ("network-driver", false));
        found.tweaks = vec![(Tweak::NetworkDriver, true)];
        assert_eq!(drivers(&found)[2], ("network-driver", true));
        assert_eq!(found.apps()[1].source, Source::Winget("Mozilla.Firefox.de".into()));
    }

    #[test]
    fn app_settings_come_with_the_apps() {
        let mut found = found();
        found.tweaks = vec![(Tweak::Firefox, false), (Tweak::UblockOrigin, false), (Tweak::Steam, true)];
        let keys = |found: &Found| found.app_settings().iter().map(Setting::key).collect::<Vec<_>>();
        assert_eq!(keys(&found), ["store-settings"]);
        found.no_store = true;
        assert!(keys(&found).is_empty());
        found.no_store = false;
        found.programs = vec!["Steam".into(), "Mozilla Firefox (x64 de)".into()];
        found.vendor_apps =
            vec![(Vendor::Nvidia, PathBuf::from(r"C:\Program Files\NVIDIA Corporation\NVIDIA App\CEF\NVIDIA App.exe"))];
        let all = ["firefox-settings", "ublock-origin", "store-settings", "nvidia-app-settings", "steam-settings"];
        assert_eq!(keys(&found), all);
        assert!(matches!(found.app_settings()[2], Setting::ByHand(_)));
        found.tweaks.push((Tweak::Store, false));
        assert_eq!(keys(&found), all);
        assert_eq!(found.app_settings()[2], Setting::Made(Tweak::Store, false));
        // Firefox's and Steam's are made here rather than by hand.
        assert_eq!(found.app_settings()[0], Setting::Made(Tweak::Firefox, false));
        assert_eq!(found.app_settings()[4], Setting::Made(Tweak::Steam, true));
        // What this app can turn off isn't asked for a second time.
        let Setting::ByHand(guide) = &found.app_settings()[3] else { panic!() };
        assert!(guide.text.contains("Rewards"));
        found.tweaks.push((Tweak::NvidiaRewards, false));
        let Setting::ByHand(guide) = &found.app_settings()[3] else { panic!() };
        assert!(!guide.text.contains("Rewards"));
        assert_eq!(found.app_settings()[4], Setting::Made(Tweak::NvidiaRewards, false));
        // Services left behind by a Synapse that is gone aren't offered. No Razer device has to be plugged in.
        found.tweaks.push((Tweak::RazerExtras, false));
        assert!(!keys(&found).contains(&"razer-extras"));
        found.programs.push("Razer Synapse".into());
        found.devices.clear();
        assert_eq!(found.app_settings()[5], Setting::Made(Tweak::RazerExtras, false));
        assert_eq!(found.app_settings()[6], Setting::Made(Tweak::Steam, true));
    }

    #[test]
    fn windows_settings_go_in_the_order_settings_lists_them() {
        let mut found = found();
        found.tweaks = vec![
            (Tweak::DarkMode, true),
            (Tweak::ShortcutArrows, false),
            (Tweak::StartMenu, false),
            (Tweak::Taskbar, false),
            (Tweak::StartupDelay, false),
            (Tweak::StickyKeys, true),
        ];
        let keys: Vec<&str> = found.windows().iter().map(Setting::key).collect();
        assert_eq!(
            keys,
            [
                "night-light",
                "network",
                "dark-mode",
                "shortcut-arrows",
                "start-menu",
                "taskbar",
                "startup-delay",
                "sticky-keys",
                "delivery-optimization"
            ]
        );
        assert_eq!(found.windows()[2], Setting::Made(Tweak::DarkMode, true));
        // Made here in the same places where this app can, rather than by hand.
        found.tweaks.extend([(Tweak::NightLight, true), (Tweak::DeliveryOptimization, false)]);
        let windows = found.windows();
        assert_eq!(windows.iter().map(Setting::key).collect::<Vec<_>>(), keys);
        assert_eq!(windows[0], Setting::Made(Tweak::NightLight, true));
        assert_eq!(windows[8], Setting::Made(Tweak::DeliveryOptimization, false));
        // Monitors and devices to choose from come where Settings has them.
        found.displays = vec![monitor("LG", 60)];
        found.speakers = vec![device("Headset", true, true)];
        found.microphones = found.speakers.clone();
        let keys: Vec<&str> = found.windows().iter().map(Setting::key).collect();
        assert_eq!(keys[..5], ["night-light", "refresh-rate", "main-speakers", "main-microphone", "network"]);
        // The normal build never finds this one.
        found.tweaks.push((Tweak::FileExtensions, false));
        found.tweaks.extend([
            (Tweak::ClipboardHistory, true),
            (Tweak::HiddenFiles, false),
            (Tweak::FastStartup, false),
            (Tweak::Power, false),
        ]);
        let keys: Vec<&str> = found.windows().iter().map(Setting::key).collect();
        let expected = ["power", "fast-startup", "file-extensions", "hidden-files", "clipboard-history", "network"];
        assert_eq!(keys[4..10], expected);
    }

    #[test]
    fn what_is_optional_says_so_and_is_nothing_left_to_do() {
        for tweak in Tweak::ALL {
            let optional =
                [Tweak::StartupDelay, Tweak::HiddenFiles, Tweak::ClipboardHistory, Tweak::Power, Tweak::FastStartup]
                    .contains(&tweak);
            assert_eq!(tweak.before().starts_with("Optional. "), optional, "{tweak:?}");
            assert_eq!(Setting::Made(tweak, false).counts(), !optional, "{tweak:?}");
            assert!(Setting::Made(tweak, true).counts(), "{tweak:?}");
        }
    }

    #[test]
    fn news_and_interests_is_a_tip_on_windows_10_until_it_is_off() {
        for (build, server, policy, mode, expected) in [
            (Some(19045), false, None, None, true),
            (Some(19045), false, None, Some(0), true),
            // Only its icon, without the weather.
            (Some(19045), false, None, Some(1), true),
            (Some(19045), false, None, Some(2), false),
            // A policy that allows it leaves it to the user.
            (Some(19045), false, Some(1), None, true),
            (Some(19045), false, Some(1), Some(2), false),
            (Some(19045), false, Some(0), None, false),
            (Some(19045), false, Some(0), Some(0), false),
            (Some(18363), false, None, None, true),
            (Some(17763), false, None, None, false),
            (Some(20348), true, None, None, false),
            (Some(22000), false, None, None, false),
            (Some(26100), false, None, Some(0), false),
            (None, false, None, None, false),
        ] {
            let found = has_news(build, server, policy, mode, None);
            assert_eq!(found, expected, "{build:?}, server: {server}, policy {policy:?}, mode {mode:?}");
        }
        // Turned off with a later update, and on again.
        assert!(!has_news(Some(19045), false, None, Some(0), Some(1)));
        assert!(has_news(Some(19045), false, None, Some(0), Some(0)));
        let mut found = found();
        found.tweaks = vec![(Tweak::TaskView, false), (Tweak::StickyKeys, true)];
        let keys = |found: &Found| found.windows().iter().map(|setting| setting.key().to_owned()).collect::<Vec<_>>();
        assert!(!keys(&found).contains(&"news-and-interests".to_owned()));
        found.news = true;
        assert_eq!(keys(&found)[2..5], ["task-view", "news-and-interests", "sticky-keys"]);
        assert!(!found.windows()[3].is_done(&BTreeSet::new()));
    }

    fn monitor(name: &str, now: u32) -> Display {
        Display { id: format!("{{{name}}}"), name: name.to_owned(), now, best: 144, dynamic: false }
    }

    #[test]
    fn the_refresh_rate_is_done_once_every_monitor_is_at_its_best() {
        let ticked = BTreeSet::new();
        let mut monitors = vec![monitor("LG", 144), monitor("BenQ", 60)];
        assert!(!Setting::RefreshRate(monitors.clone()).is_done(&ticked));
        let below = "BenQ runs at 60 Hz and can do 144 Hz. Smoother, but takes more power.";
        assert_eq!(rates_now(&monitors), below);
        monitors[1].now = 144;
        assert!(Setting::RefreshRate(monitors.clone()).is_done(&ticked));
        assert_eq!(rates_now(&monitors), "LG at 144 Hz, BenQ at 144 Hz");
        monitors.remove(0).dynamic = true;
        monitors[0].dynamic = true;
        assert_eq!(rates_now(&monitors), "BenQ at up to 144 Hz");
    }

    #[test]
    fn where_files_are_is_done_off_the_system_drive_or_when_wanted_there() {
        let on = |letters: &[char]| {
            let place = |letter: &char| Place { folder: Folder::Music, path: format!(r"{letter}:\Test\Music").into() };
            Setting::Folders(Whereabouts { places: letters.iter().map(place).collect(), drives: vec!['Q'] })
        };
        let system = system::system_drive().chars().next().unwrap();
        let nothing = BTreeSet::new();
        assert!(on(&['Q', 'R']).is_done(&nothing));
        assert!(!on(&['Q', system]).is_done(&nothing));
        assert!(on(&[system]).is_done(&BTreeSet::from([FOLDERS.to_owned()])));
    }

    #[test]
    fn nobody_is_asked_about_a_rate_that_couldnt_be_set() {
        // No test changes the monitors, so raising them fails here.
        let asked = raise_rates(&[monitor("LG", 60)], || panic!("nothing to look at"));
        assert_eq!(asked, Err("not in a test".to_owned()));
    }

    fn device(name: &str, for_sound: bool, for_calls: bool) -> Device {
        Device { id: format!("{{{name}}}"), name: name.to_owned(), for_sound, for_calls }
    }

    #[test]
    fn the_user_is_asked_for_a_device_only_where_there_is_a_choice() {
        let mut ticked = BTreeSet::new();
        let one = vec![device("Headset", true, true)];
        assert!(Setting::Sound(Kind::Microphones, one.clone()).is_done(&ticked));
        let two = Setting::Sound(Kind::Microphones, vec![one[0].clone(), device("Webcam", false, false)]);
        assert!(!two.is_done(&ticked), "even if one is used for all, it may be the wrong one");
        ticked.insert(two.key().to_owned());
        assert!(two.is_done(&ticked));
        assert_eq!(used_now(&one), "Headset");
        let apart = [device("Headset", false, true), device("Speakers", true, false)];
        assert_eq!(used_now(&apart), "Speakers for sound, Headset for calls");
        assert_eq!(used_now(&[device("Headset", false, false)]), "");
    }

    #[test]
    fn the_install_command_runs_winget_for_each_package() {
        let command = install_command(&["Valve.Steam".into(), "Discord.Discord".into()]);
        assert!(command.starts_with("title Install apps & "));
        let winget = match system::winget() {
            Some(path) => {
                assert!(path.is_absolute());
                format!("& {} install --id ", system::console_path(&path))
            }
            None => "& winget install --id ".to_owned(),
        };
        assert_eq!(command.matches(&winget).count(), 2);
        assert!(command.contains("--id Valve.Steam --exact --source winget --accept-package-agreements"));
        assert!(command.find("Valve.Steam").unwrap() < command.find("Discord.Discord").unwrap());
    }

    /// cmd runs the real command, with a script instead of winget that fails for some of the packages.
    #[test]
    fn the_console_says_which_apps_werent_installed() {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        let folder = crate::state::tests::temp_dir("install-command");
        let script = "@if %3==Not.There exit -1978335212\r\n@if %3==Not.Now exit 1\r\n@echo Got %3\r\n";
        std::fs::write(folder.join("fake.cmd"), script).unwrap();
        let cmd = system::system32("cmd.exe");
        let winget = format!(r"{} /c .\fake.cmd", cmd.display());
        // Once as the console of Windows' own gets it, and once as cmd alone does.
        let run = |hosted: bool, packages: &[&str]| {
            let command = install_with(&winget, &packages.iter().map(|&one| one.to_owned()).collect::<Vec<_>>());
            let (program, line) = if hosted {
                (system::system32("conhost.exe"), format!("--headless {} /c {command}", cmd.display()))
            } else {
                (cmd.clone(), format!("/s /c \"{command}\""))
            };
            let mut console = Command::new(program)
                .raw_arg(line)
                .current_dir(&*folder)
                // As if it was left from before.
                .env("uc_failed", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .creation_flags(system::CREATE_NO_WINDOW)
                .spawn()
                .unwrap();
            // It ends early once there is nothing more to read.
            let input = console.stdin.take();
            let output = console.wait_with_output().unwrap();
            drop(input);
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        for hosted in [false, true] {
            let said = run(hosted, &["One.App", "Two.App"]);
            assert!(said.contains("Got One.App") && said.contains("Got Two.App"), "{said}");
            assert!(said.contains("Finished. You can close this window."), "{said}");
            assert!(!said.contains("reported a problem") && !said.contains("not everything"), "{said}");

            let said = run(hosted, &["Not.There", "One.App", "Not.Now", "Two.App"]);
            for package in ["Not.There", "Not.Now"] {
                assert!(said.contains(&format!("{package}: winget reported a problem, see above.")), "{said}");
            }
            assert_eq!(said.matches("reported a problem").count(), 2, "{said}");
            assert!(said.contains("Got One.App") && said.contains("Got Two.App"), "the others go on: {said}");
            assert!(said.contains("Finished, but not everything was installed. See above."), "{said}");
            assert!(!said.contains("You can close"), "{said}");
        }
    }

    #[test]
    fn guide_keys_are_unique() {
        let mut found = found();
        found.programs = vec!["Steam".into(), "Mozilla Firefox".into(), "Razer Synapse".into()];
        found.vendor_apps = vec![(Vendor::Nvidia, PathBuf::from("n.exe")), (Vendor::Amd, PathBuf::from("a.exe"))];
        found.graphics = vec![Vendor::Nvidia, Vendor::Amd];
        found.devices = vec![r"USB\VID_1532&PID_0E03".into(), r"USB\VID_046D&PID_C52B".into()];
        found.tweaks = Tweak::ALL.iter().map(|&tweak| (tweak, false)).collect();
        found.displays = vec![monitor("LG", 60)];
        found.speakers = vec![device("Headset", true, true)];
        found.microphones = found.speakers.clone();
        let mut keys: Vec<&str> = found.windows().iter().map(Setting::key).collect();
        keys.extend(found.app_settings().iter().chain(&found.drivers()).map(Setting::key));
        keys.extend(found.apps().iter().map(|offer| offer.key));
        let count = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), count);
    }

    /// Looks at the real PC and prints what it found: cargo nextest run --run-ignored only look_at_this_pc --no-capture
    #[test]
    #[ignore]
    fn look_at_this_pc() {
        let started = std::time::Instant::now();
        let found = look();
        println!("looked in {:?}", started.elapsed());
        println!("tweaks: {:?}", found.tweaks);
        println!("language: {} graphics: {:?} processor: {:?}", found.language, found.graphics, found.processor);
        for offer in found.offers() {
            println!("{:<16} installed={} {:?}", offer.key, offer.installed, offer.source);
        }
        println!("drivers: {:?}", found.drivers().iter().map(Setting::key).collect::<Vec<_>>());
        println!("windows: {:?}", found.windows().iter().map(Setting::key).collect::<Vec<_>>());
        println!("app settings: {:?}", found.app_settings().iter().map(Setting::key).collect::<Vec<_>>());
    }
}
