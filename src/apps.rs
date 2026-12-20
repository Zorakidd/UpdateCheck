//! Preinstalled apps: the ones that come with Windows or a new PC and that hardly anyone uses. Most can be
//! removed for this account without administrator rights. A few, such as Microsoft Edge, only Settings can
//! remove, so for those the app explains where. Windows' ads and Resume are part of Windows, so they are turned
//! off instead, as are the apps that start with Windows, at startup only. Without Game Bar, its links open
//! nothing, so Windows doesn't ask for an app to open them.
//!
//! Only apps on the list below are ever offered. Everything else, including what Windows itself needs and the
//! everyday apps such as Calculator, Photos or Notepad, is left alone.

use std::collections::BTreeSet;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::NaiveDateTime;
use windows::ApplicationModel::PackageSignatureKind;
use windows::Management::Deployment::{PackageManager, PackageTypes};
use windows::core::{HRESULT, HSTRING};

use crate::system::{self, Hive};
use crate::{applog, startup_apps};

/// An app on the list, by the name of its package.
pub struct Known {
    /// The package's name, or the start of it where it ends in a dot, for a publisher's games.
    pub package: &'static str,
    /// The app's name, or empty to use the name the package gives itself.
    pub name: &'static str,
    /// Why someone might keep it; empty if hardly anyone does.
    pub note: &'static str,
    /// Whether "Select recommended" picks it: apps Microsoft has retired, trials, games and promotions.
    pub recommended: bool,
}

const fn app(package: &'static str, name: &'static str, note: &'static str, recommended: bool) -> Known {
    Known { package, name, note, recommended }
}

const RETIRED: &str = "Retired by Microsoft.";

pub const CATALOG: &[Known] = &[
    // Retired, or almost never used.
    app("Microsoft.3DBuilder", "3D Builder", "", true),
    app("Microsoft.Microsoft3DViewer", "3D Viewer", "", true),
    app("Microsoft.Print3D", "Print 3D", "", true),
    app("Microsoft.MSPaint", "Paint 3D", "Not the normal Paint, which stays.", true),
    app("Microsoft.549981C3F5F10", "Cortana", RETIRED, true),
    app("Microsoft.BingNews", "Microsoft News", "", true),
    app("Microsoft.News", "Microsoft News", "", true),
    app("Microsoft.BingFinance", "MSN Money", "", true),
    app("Microsoft.BingSports", "MSN Sports", "", true),
    app("Microsoft.BingTravel", "MSN Travel", "", true),
    app("Microsoft.BingFoodAndDrink", "MSN Food & Drink", "", true),
    app("Microsoft.BingHealthAndFitness", "MSN Health & Fitness", "", true),
    app("Microsoft.Getstarted", "Tips", "", true),
    app("Microsoft.MicrosoftOfficeHub", "Microsoft 365 (Office)", "Only a launcher. Installed Office apps stay.", true),
    app("Microsoft.MicrosoftSolitaireCollection", "Solitaire Collection", "", true),
    app("Microsoft.WindowsFeedbackHub", "Feedback Hub", "", true),
    app("Microsoft.WindowsMaps", "Maps", RETIRED, true),
    app("Microsoft.WindowsCommunicationsApps", "Mail and Calendar", "Retired. The new Outlook replaced it.", true),
    app("Microsoft.People", "People", RETIRED, true),
    app("Microsoft.Messaging", "Messaging", RETIRED, true),
    app("Microsoft.SkypeApp", "Skype", RETIRED, true),
    app("MicrosoftTeams", "Teams (free)", RETIRED, true),
    app("Microsoft.MixedReality.Portal", "Mixed Reality Portal", "Only for VR headsets.", true),
    app("Microsoft.Windows.DevHome", "Dev Home", RETIRED, true),
    app("Microsoft.Wallet", "Microsoft Pay", RETIRED, true),
    app("Microsoft.OneConnect", "Mobile Plans", "", true),
    app("Microsoft.Office.Sway", "Sway", "", true),
    app("Microsoft.NetworkSpeedTest", "Network Speed Test", "", true),
    app("Microsoft.XboxApp", "Xbox Console Companion", "Retired. The Xbox app replaced it.", true),
    app("Microsoft.BingTranslator", "Translator", RETIRED, true),
    app("Microsoft.MicrosoftPowerBIForWindows", "Power BI", RETIRED, true),
    app(
        "Microsoft.RemoteDesktop",
        "Remote Desktop app",
        "Retired. Remote Desktop Connection, which comes with Windows, stays.",
        true,
    ),
    app("Microsoft.Windows.AIHub", "AI Hub", "", true),
    app("Microsoft.PCManager", "PC Manager", "", true),
    app("Microsoft.MicrosoftPCManager", "PC Manager", "", true),
    app("MicrosoftWindows.Client.WebExperience", "Widgets", "The news and weather board on the taskbar.", true),
    app("Microsoft.StartExperiencesApp", "Widgets", "The news and weather board on the taskbar.", true),
    // Left over from Windows 10.
    app("Microsoft.WindowsFeedback", "Windows Feedback", "Retired. The Feedback Hub replaced it.", true),
    app("Microsoft.Office.Lens", "Office Lens", RETIRED, true),
    app("Microsoft.FreshPaint", "Fresh Paint", "", true),
    app("Microsoft.CommsPhone", "Phone", RETIRED, true),
    app("Microsoft.WindowsPhone", "Phone Companion", RETIRED, true),
    app("Microsoft.ConnectivityStore", "Microsoft Wi-Fi", RETIRED, true),
    app("Microsoft.WindowsReadingList", "Reading List", RETIRED, true),
    // Trials, promotions and games that come with a new PC.
    app("5A894077.McAfeeSecurity", "McAfee", "Microsoft Defender protects the PC again once it is gone.", true),
    app("7EE7776C.LinkedInforWindows", "LinkedIn", "", true),
    app("king.com.", "", "", true),
    app("A278AB0D.", "", "", true),
    app("Nordcurrent.CookingFever", "Cooking Fever", "", true),
    app("flaregamesGmbH.", "", "", true),
    app("GAMELOFTSA.", "", "", true),
    app("D52A8D61.", "", "", true),
    app("TheNewYorkTimes.NYTCrossword", "NYT Crossword", "", true),
    app("Playtika.CaesarsSlotsFreeCasino", "Caesars Slots", "", true),
    app("ActiproSoftwareLLC.562882FEEB491", "Code Writer", "", true),
    app("46928bounde.EclipseManager", "Eclipse Manager", "", true),
    app("PricelinePartnerNetwork.Booking.comBigsavingsonhot", "Booking.com", "", true),
    app("AdobeSystemsIncorporated.AdobePhotoshopExpress", "Photoshop Express", "", true),
    app("2FE3CB00.PicsArt-PhotoStudio", "PicsArt", "", true),
    app("613EBCEA.PolarrPhotoEditorAcademicEdition", "Polarr", "", true),
    app("89006A2E.AutodeskSketchBook", "SketchBook", "", true),
    app("ThumbmunkeysLtd.PhototasticCollage", "Phototastic Collage", "", true),
    app("WinZipComputing.WinZipUniversal", "WinZip Universal", "", true),
    app("DB6EA5DB.CyberLinkMediaSuiteEssentials", "CyberLink Media Suite", "", true),
    app("Flipboard.Flipboard", "Flipboard", "", true),
    app("D5EA27B7.Duolingo-LearnLanguagesforFree", "Duolingo", "", true),
    app("XINGAG.XING", "XING", "", true),
    app("ShazamEntertainmentLtd.Shazam", "Shazam", "", true),
    app("ClearChannelRadioDigital.iHeartRadio", "iHeartRadio", "", true),
    app("TuneIn.TuneInRadio", "TuneIn Radio", "", true),
    app("A025C540.Yandex.Music", "Yandex Music", "", true),
    app("9E2F88E3.Twitter", "Twitter", "", true),
    app("6Wunderkinder.Wunderlist", "Wunderlist", "Retired. Microsoft To Do replaced it.", true),
    app("Fitbit.FitbitCoach", "Fitbit Coach", "", true),
    // What PC makers add to welcome you, register the PC or sell you something. Their tools for drivers,
    // updates, fans or the battery are never offered.
    app("AD2F1837.HPJumpStarts", "HP JumpStarts", "", true),
    app("AD2F1837.HPWelcome", "HP Welcome", "", true),
    app("AD2F1837.HPRegistration", "HP Registration", "", true),
    app("AD2F1837.HPConnectedMusic", "HP Connected Music", "", true),
    app("AD2F1837.HPConnectedPhotopoweredbySnapfish", "HP Connected Photo", "", true),
    app("AcerIncorporated.AcerRegistration", "Acer Registration", "", true),
    app("SAMSUNGELECTRONICSCO.LTD.SamsungWelcome", "Samsung Welcome", "", true),
    // Useful to some: offered, but never picked for you.
    app("Microsoft.BingWeather", "Weather", "", false),
    app("Microsoft.BingSearch", "Bing Search", "Gives Windows Search its web results.", false),
    app("Microsoft.GetHelp", "Get Help", "Some troubleshooting links open it.", false),
    app("Clipchamp.Clipchamp", "Clipchamp", "A video editor.", false),
    app("Microsoft.Copilot", "Copilot", "Microsoft's AI assistant.", false),
    app("Microsoft.OutlookForWindows", "Outlook (new)", "Keep it if you read your mail with it.", false),
    app("Microsoft.Todos", "Microsoft To Do", "Keep it if you keep lists in it.", false),
    app("Microsoft.Office.Todo.List", "Microsoft To Do", "Keep it if you keep lists in it.", false),
    app("Microsoft.MicrosoftStickyNotes", "Sticky Notes", "Keep it if you keep notes in it.", false),
    app("Microsoft.Office.OneNote", "OneNote for Windows 10", "Retired. Your notes stay in OneDrive.", false),
    app("Microsoft.WindowsSoundRecorder", "Sound Recorder", "", false),
    app("Microsoft.WindowsAlarms", "Clock", "Alarms, timers and focus sessions.", false),
    app("Microsoft.YourPhone", "Phone Link", "Connects your phone to the PC.", false),
    app("MicrosoftCorporationII.QuickAssist", "Quick Assist", "Lets someone you trust help you remotely.", false),
    app("MSTeams", "Microsoft Teams", "Keep it if you use Teams for work or school.", false),
    app("Microsoft.PowerAutomateDesktop", "Power Automate", "Keep it if you have automated tasks.", false),
    app("SpotifyAB.SpotifyMusic", "Spotify", "Keep it if you listen with it.", false),
    app("Microsoft.ZuneVideo", "Films & TV", "Media Player plays videos too.", false),
    app("Microsoft.GamingApp", "Xbox", "Needed for PC Game Pass and some games.", false),
    app("Microsoft.XboxGamingOverlay", "Game Bar", "Records clips and shows performance in games.", false),
    app("Microsoft.XboxGameOverlay", "Game Bar", "Records clips and shows performance in games.", false),
    app("Microsoft.XboxSpeechToTextOverlay", "Xbox speech to text", "Captions for voice chat in games.", false),
    app("Microsoft.Edge.GameAssist", "Edge Game Assist", "A browser on top of games.", false),
    app("MicrosoftCorporationII.MicrosoftFamily", "Family", "Keep it if you look after a child's account.", false),
    app("Microsoft.MicrosoftJournal", "Journal", "Keep it if you write in it with a pen.", false),
    app("Microsoft.Whiteboard", "Whiteboard", "Keep it if you draw on it with others.", false),
    app(
        "MicrosoftCorporationII.Windows365",
        "Windows App",
        "Keep it if you connect to a Cloud PC or a remote PC with it.",
        false,
    ),
    app(
        "Microsoft.M365Companions",
        "Microsoft 365 Companions",
        "Keep it if you use its People, Files or Calendar on the taskbar.",
        false,
    ),
    app("4DF9E0F8.Netflix", "Netflix", "Keep it if you watch with it.", false),
    app("AmazonVideo.PrimeVideo", "Prime Video", "Keep it if you watch with it.", false),
    app("Disney.37853FC22B2CE", "Disney+", "Keep it if you watch with it.", false),
    app("HULULLC.HULUPLUS", "Hulu", "Keep it if you watch with it.", false),
    app("SlingTVLLC.SlingTV", "Sling TV", "Keep it if you watch with it.", false),
    app("CAF9E577.Plex", "Plex", "Keep it if you watch your media with it.", false),
    app("PandoraMediaInc.", "Pandora", "Keep it if you listen with it.", false),
    app("BytedancePte.Ltd.TikTok", "TikTok", "Keep it if you use it on this PC.", false),
    app("Facebook.", "", "Keep it if you use it on this PC.", false),
    app("Amazon.com.Amazon", "Amazon", "Keep it if you shop with it.", false),
    app("KeeperSecurityInc.Keeper", "Keeper", "Keep it if your passwords are in it.", false),
    app("Drawboard.DrawboardPDF", "Drawboard PDF", "Keep it if you mark up PDFs with it.", false),
];

/// The list's entry for a package, by the package's name.
pub fn known(package: &str) -> Option<&'static Known> {
    CATALOG.iter().find(|known| {
        if known.package.ends_with('.') {
            // Publishers don't always write their own name the same way, such as Facebook and FACEBOOK.
            package.len() > known.package.len()
                && package.get(..known.package.len()).is_some_and(|start| start.eq_ignore_ascii_case(known.package))
        } else {
            package.eq_ignore_ascii_case(known.package)
        }
    })
}

/// An app on the list that is installed for this account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub name: String,
    pub note: String,
    pub recommended: bool,
    /// The package's name, which the log records.
    pub package: String,
    /// The packages of the same name merged into it, such as Game Bar's two. Ignore may have set the app aside
    /// under one of them.
    merged: Vec<String>,
    removal: Removal,
}

/// How an app goes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Removal {
    /// Its packages are removed, named by their family: the package's name and publisher, which stay the same
    /// when the Store updates the app. The full names, with the version in them, are looked up at removal, so
    /// an update since the scan doesn't leave the app behind as gone.
    Packages(Vec<String>),
    /// It is part of Windows, so it is turned off instead. For the startup apps, it is the ones named, which the
    /// tab showed.
    TurnOff { switch: Switch, startup: Vec<&'static str> },
}

impl App {
    /// Whether the app is turned off rather than removed.
    pub fn turns_off(&self) -> bool {
        self.switch().is_some()
    }

    /// What is turned off instead of removed, for a part of Windows.
    pub fn switch(&self) -> Option<Switch> {
        match self.removal {
            Removal::TurnOff { switch, .. } => Some(switch),
            Removal::Packages(_) => None,
        }
    }

    /// Its package and those merged into it, any of which Ignore may have set it aside under.
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.package).chain(&self.merged)
    }

    /// Whether it was set aside with Ignore.
    pub fn is_ignored(&self, ignored: &BTreeSet<String>) -> bool {
        self.keys().any(|key| ignored.contains(key))
    }
}

/// An app only Settings can remove, and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guide {
    pub name: String,
    pub steps: String,
    pub note: &'static str,
}

/// What is installed that could still go.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub apps: Vec<App>,
    pub guides: Vec<Guide>,
    /// Whether Resume is turned off, so the tab can offer to turn it on again.
    pub resume_off: bool,
    /// The startup apps turned off here that are still off, likewise.
    pub startup_off: Vec<&'static str>,
}

impl Scan {
    pub fn count(&self) -> usize {
        self.apps.len() + self.guides.len()
    }

    pub fn recommended(&self) -> usize {
        self.apps.iter().filter(|app| app.recommended).count()
    }

    /// The line the checklist and the Apps tab show, such as "5 apps can still be removed".
    pub fn summary(&self) -> String {
        match self.count() {
            0 => "Nothing left to remove".to_owned(),
            1 => "1 app can still be removed".to_owned(),
            count => format!("{count} apps can still be removed"),
        }
    }

    /// Where they can be removed, such as "3 recommended · 2 more here · 1 in Settings". Empty when all of them
    /// are optional apps on this tab, as the list says as much.
    pub fn breakdown(&self) -> String {
        let mut parts = Vec::new();
        let recommended = self.recommended();
        if recommended > 0 {
            parts.push(format!("{recommended} recommended"));
        }
        let others = self.apps.len() - recommended;
        if others > 0 && (recommended > 0 || !self.guides.is_empty()) {
            parts.push(format!("{others} {}", if recommended > 0 { "more here" } else { "here" }));
        }
        if !self.guides.is_empty() {
            parts.push(format!("{} in Settings", self.guides.len()));
        }
        parts.join(" · ")
    }

    /// What the scan found, without the apps set aside with Ignore. `ignored` holds their packages, and the
    /// names of those only Settings removes.
    pub fn without(&self, ignored: &BTreeSet<String>) -> Scan {
        Scan {
            apps: self.apps.iter().filter(|app| !app.is_ignored(ignored)).cloned().collect(),
            guides: self.guides.iter().filter(|guide| !ignored.contains(&guide.name)).cloned().collect(),
            resume_off: self.resume_off,
            startup_off: self.startup_off.clone(),
        }
    }

    /// The apps set aside with Ignore that are still installed, as the keys to take out of `ignored` to offer
    /// them again and their name, in the order the tab lists them.
    pub fn ignored(&self, ignored: &BTreeSet<String>) -> Vec<(Vec<String>, String)> {
        let apps = self
            .apps
            .iter()
            .filter(|app| app.is_ignored(ignored))
            .map(|app| (app.keys().cloned().collect(), app.name.clone()));
        let guides = self
            .guides
            .iter()
            .filter(|guide| ignored.contains(&guide.name))
            .map(|guide| (vec![guide.name.clone()], guide.name.clone()));
        apps.chain(guides).collect()
    }
}

/// Look for the apps on the list that are installed for this account, and for the ones only Settings removes.
/// Takes a second or so, so it belongs on a background thread.
pub fn scan() -> Result<Scan, String> {
    let manager =
        PackageManager::new().map_err(|error| format!("Windows couldn't list the apps: {}", error.message()))?;
    // Only apps: frameworks, language resources and bundles aren't anything one removes on their own.
    let packages = manager
        .FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main)
        .map_err(|error| format!("Windows couldn't list the apps: {}", error.message()))?;
    let mut apps: Vec<App> = Vec::new();
    let mut game_bar = false;
    for package in packages {
        let Ok(id) = package.Id() else { continue };
        let Ok(name) = id.Name().map(|name| name.to_string()) else { continue };
        game_bar |= is_game_bar(&name);
        let Some(known) = known(&name) else { continue };
        // Parts of Windows are signed by Windows itself and can't be removed for one account.
        if package.SignatureKind().is_ok_and(|kind| kind == PackageSignatureKind::System) {
            continue;
        }
        let Ok(family) = id.FamilyName().map(|name| name.to_string()) else { continue };
        // One package per version or processor type the app is installed in, all of one family.
        if let Some(app) = apps.iter_mut().find(|app| app.package == name) {
            if let Removal::Packages(families) = &mut app.removal
                && !families.contains(&family)
            {
                families.push(family);
            }
            continue;
        }
        let display = if known.name.is_empty() {
            let own = package.DisplayName().map(|name| name.to_string()).unwrap_or_default();
            if own.is_empty() || own.starts_with("ms-resource:") { name[known.package.len()..].to_owned() } else { own }
        } else {
            known.name.to_owned()
        };
        apps.push(App {
            name: display,
            note: known.note.to_owned(),
            recommended: known.recommended,
            package: name,
            merged: Vec::new(),
            removal: Removal::Packages(vec![family]),
        });
    }
    let mut resume_off = false;
    let startup = startup_apps::status();
    for switch in Switch::ALL {
        match switch.state(&startup.on) {
            Some((true, note)) => apps.push(App {
                name: switch.name().to_owned(),
                note,
                recommended: switch != Switch::Resume,
                package: switch.key().to_owned(),
                merged: Vec::new(),
                removal: Removal::TurnOff {
                    switch,
                    startup: if switch == Switch::Startup { startup.on.clone() } else { Vec::new() },
                },
            }),
            // Windows ads, once off, are gone like a removed app.
            Some((false, _)) => resume_off |= switch == Switch::Resume,
            None => {}
        }
    }
    // Also for Game Bar removed some other way, or installed again from the Store.
    sync_game_bar_links(game_bar);
    sort_and_merge(&mut apps);
    Ok(Scan { apps, guides: guides(), resume_off, startup_off: startup.turned_off })
}

/// Put the apps in the order the tab lists them, and make one app of the packages that are the same app under
/// an old and a new name, such as Microsoft News. The one that stays is the same at every scan, whatever order
/// Windows listed the packages in, so what is selected keeps to it.
fn sort_and_merge(apps: &mut Vec<App>) {
    apps.sort_by(|a, b| {
        b.recommended
            .cmp(&a.recommended)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.package.cmp(&b.package))
    });
    apps.dedup_by(|a, b| {
        let same = a.name == b.name;
        if same {
            b.merged.push(std::mem::take(&mut a.package));
            b.merged.append(&mut a.merged);
            if let (Removal::Packages(from), Removal::Packages(into)) = (&mut a.removal, &mut b.removal) {
                into.append(from);
            }
        }
        same
    });
}

// What is turned off instead of removed.

/// What can't be removed, only turned off: parts of Windows, and apps at startup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Windows' ads and the apps it quietly installs to promote them, for this account. Once off, it is gone
    /// from the list like a removed app.
    Ads,
    /// Resume, for everyone on the PC, which takes administrator rights. The end of the tab turns it on again.
    Resume,
    /// The apps on [`crate::startup_apps`]' list that start with Windows, for this account. The end of the tab
    /// turns them on again.
    Startup,
}

impl Switch {
    const ALL: [Switch; 3] = [Switch::Ads, Switch::Resume, Switch::Startup];

    pub fn name(self) -> &'static str {
        match self {
            Switch::Ads => "Windows ads",
            Switch::Resume => "Resume",
            Switch::Startup => "Startup apps",
        }
    }

    /// Its key in the list and among the apps set aside with Ignore.
    fn key(self) -> &'static str {
        match self {
            Switch::Ads => "WindowsAds",
            Switch::Resume => RESUME,
            Switch::Startup => "StartupApps",
        }
    }

    /// Whether it is on, and what the tab says about it: none where Windows doesn't have it. Startup apps, of
    /// which `startup_on` are on, are none unless one is, as the tab tells which ones were turned off here.
    fn state(self, startup_on: &[&str]) -> Option<(bool, String)> {
        match self {
            Switch::Ads => ads_on().map(|on| {
                let note = "Ads, tips and suggested apps in Start, Settings and File Explorer, the games Windows \
                            installs by itself, personalized ads in apps, your language list for websites and your \
                            online accounts in search. Turned off for your account.";
                (on, note.to_owned())
            }),
            Switch::Resume => resume_state().map(|state| {
                let note = match state {
                    Resume::OffTheOldWay => {
                        "Turned off by an earlier version of Update Check, which left it open to changes by programs \
                         you run and also changed Windows' own copy of it. Turn it off again to set that right."
                    }
                    Resume::OffNotGivenBack => {
                        "Turned off, but Windows' own copy of it was left to the administrators instead of given \
                         back to Windows. Turn it off again to set that right."
                    }
                    Resume::On | Resume::Off => {
                        "Continues on this PC what you had open on your phone. It is part of Windows, so it is \
                         turned off for everyone on this PC instead of removed."
                    }
                };
                (state != Resume::Off, note.to_owned())
            }),
            Switch::Startup => (!startup_on.is_empty()).then(|| (true, startup_apps::note(startup_on))),
        }
    }

    /// Turns it off, and of the startup apps the ones in `startup`. Resume takes administrator rights, which
    /// Windows asks for unless the app already has them; [`declined`] tells whether the user said no.
    fn turn_off(self, startup: &[&str]) -> io::Result<()> {
        match self {
            Switch::Ads => turn_off_ads(),
            Switch::Resume => set_resume(false),
            Switch::Startup => startup_apps::turn_off(startup),
        }
    }

    /// Turns Resume or the startup apps turned off here on again, as the end of the tab offers. Windows ads,
    /// once off, are gone like a removed app, and Settings turns them on.
    pub fn turn_on(self) -> io::Result<()> {
        match self {
            Switch::Ads => Err(io::Error::other("Windows ads are turned on again in Settings")),
            Switch::Resume => set_resume(true),
            Switch::Startup => startup_apps::turn_on(),
        }
    }
}

// Windows ads.

/// Where Windows keeps what it may promote to this account.
const CONTENT_DELIVERY: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
const EXPLORER_ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";

const SEARCH_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\SearchSettings";
/// What Windows reads the other way round: 1 is off.
const OPT_OUT: u32 = 1;

/// The account's switches for ads, by key, value and the value that turns it off: the ones Win11Debloat turns
/// off for suggestions, the ones that let Windows install the apps it promotes by itself, and the ones in
/// Settings' Privacy & security > General and Search permissions. Settings writes the same values.
const ADS: [(&str, &str, u32); 20] = [
    // Installing the apps it promotes, such as games in Start, which can bring back the ones removed here.
    (CONTENT_DELIVERY, "SilentInstalledAppsEnabled", 0),
    (CONTENT_DELIVERY, "OemPreInstalledAppsEnabled", 0),
    (CONTENT_DELIVERY, "PreInstalledAppsEnabled", 0),
    // The welcome after updates, with what is new and suggested.
    (CONTENT_DELIVERY, "SubscribedContent-310093Enabled", 0),
    // Suggestions in Start, and recommendations for tips and new apps there.
    (CONTENT_DELIVERY, "SubscribedContent-338388Enabled", 0),
    (CONTENT_DELIVERY, "SystemPaneSuggestionsEnabled", 0),
    (EXPLORER_ADVANCED, "Start_IrisRecommendations", 0),
    // Tips, tricks and suggestions while using Windows.
    (CONTENT_DELIVERY, "SubscribedContent-338389Enabled", 0),
    (CONTENT_DELIVERY, "SoftLandingEnabled", 0),
    // Suggested content in Settings.
    (CONTENT_DELIVERY, "SubscribedContent-338393Enabled", 0),
    (CONTENT_DELIVERY, "SubscribedContent-353694Enabled", 0),
    (CONTENT_DELIVERY, "SubscribedContent-353696Enabled", 0),
    (CONTENT_DELIVERY, "SubscribedContent-353698Enabled", 0),
    // Ways to finish setting up the PC.
    (r"Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement", "ScoobeSystemSettingEnabled", 0),
    // Ads for OneDrive and other cloud storage in File Explorer.
    (EXPLORER_ADVANCED, "ShowSyncProviderNotifications", 0),
    // Notifications that suggest Microsoft's services.
    (r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\Windows.SystemToast.Suggested", "Enabled", 0),
    // The advertising ID, which apps show personalized ads with.
    (r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo", "Enabled", 0),
    // The language list websites may read to show locally relevant content.
    (r"Control Panel\International\User Profile", "HttpAcceptLanguageOptOut", OPT_OUT),
    // Results from the Microsoft account and the work or school account in Windows' search.
    (SEARCH_SETTINGS, "IsMSACloudSearchEnabled", 0),
    (SEARCH_SETTINGS, "IsAADCloudSearchEnabled", 0),
];

/// Whether any of the switches is on, as Windows takes a missing one: none where Windows doesn't promote
/// anything.
fn ads_on() -> Option<bool> {
    if !system::reg_key_exists(Hive::CurrentUser, CONTENT_DELIVERY) {
        return None;
    }
    Some(ADS.iter().any(|(key, value, off)| system::reg_dword(Hive::CurrentUser, key, value) != Some(*off)))
}

/// Turns all of the switches off, and goes on past one that fails. The error is the first one.
fn turn_off_ads() -> io::Result<()> {
    let mut result = Ok(());
    for (key, value, off) in ADS {
        if let Err(error) = system::create_reg_dword(Hive::CurrentUser, key, value, off) {
            applog::warning("apps", format!("Couldn't set {value} in {key}: {error}"));
            if result.is_ok() {
                result = Err(error);
            }
        }
    }
    result
}

// Game Bar's links.

/// The links Windows opens Game Bar with, such as for Win+G, the controller's Xbox button and the hint when a
/// game starts. Without Game Bar, each of them asks for an app to open "ms-gamingoverlay" with.
const GAME_BAR_LINKS: [&str; 3] = ["ms-gamebar", "ms-gamebarservices", "ms-gamingoverlay"];
const GAME_BAR_PACKAGES: [&str; 2] = ["Microsoft.XboxGamingOverlay", "Microsoft.XboxGameOverlay"];

fn is_game_bar(package: &str) -> bool {
    GAME_BAR_PACKAGES.iter().any(|game_bar| package.eq_ignore_ascii_case(game_bar))
}

/// What the links open without Game Bar: a stub of Windows that ends at once and shows nothing.
fn quiet_command() -> String {
    format!("\"{}\"", system::system32("systray.exe").display())
}

#[derive(Debug, PartialEq, Eq)]
enum LinkChange {
    Quiet,
    Restore,
    Leave,
}

/// What a link needs. `command` is what it opens for this account, and `machine` whether it opens something
/// for everyone on the PC. Another app's command stays.
fn link_change(installed: bool, command: Option<&str>, quiet: &str, machine: bool) -> LinkChange {
    let ours = command.is_some_and(|command| command.eq_ignore_ascii_case(quiet));
    match (installed, ours) {
        (true, true) => LinkChange::Restore,
        (false, false) if command.is_none() && !machine => LinkChange::Quiet,
        _ => LinkChange::Leave,
    }
}

/// Without Game Bar, its links open the stub, so Windows no longer asks for an app. With Game Bar, they are
/// its own again. For this account only, and only links nothing else opens.
fn sync_game_bar_links(installed: bool) {
    let quiet = quiet_command();
    for link in GAME_BAR_LINKS {
        let key = format!(r"Software\Classes\{link}");
        let command_key = format!(r"{key}\shell\open\command");
        let command = system::reg_string(Hive::CurrentUser, &command_key, "");
        let machine =
            system::reg_key_exists(Hive::LocalMachine, &format!(r"SOFTWARE\Classes\{link}\shell\open\command"));
        let result = match link_change(installed, command.as_deref(), &quiet, machine) {
            LinkChange::Quiet => quiet_link(link, &key, &command_key, &quiet),
            LinkChange::Restore => system::delete_reg_tree(Hive::CurrentUser, &format!(r"{key}\shell"))
                .and_then(|()| system::delete_reg_value(Hive::CurrentUser, &key, "NoOpenWith")),
            LinkChange::Leave => continue,
        };
        match result {
            Ok(()) => {
                applog::info("apps", format!("{} {link}", if installed { "Gave Game Bar back" } else { "Quieted" }))
            }
            Err(error) => applog::warning("apps", format!("Couldn't change {link}: {error}")),
        }
    }
}

/// Registers the link as one that opens `quiet`, and that Windows never offers to find an app for.
fn quiet_link(link: &str, key: &str, command_key: &str, quiet: &str) -> io::Result<()> {
    system::create_reg_string(Hive::CurrentUser, key, "", &format!("URL:{link}"))?;
    system::create_reg_string(Hive::CurrentUser, key, "URL Protocol", "")?;
    system::create_reg_string(Hive::CurrentUser, key, "NoOpenWith", "")?;
    system::create_reg_string(Hive::CurrentUser, command_key, "", quiet)
}

/// Names in a sentence, such as "Windows ads and Resume".
pub fn and_list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

// Resume.

/// Resume, by its key in the list and among the apps set aside with Ignore.
pub const RESUME: &str = "CrossDeviceResume";

const RESUME_EXE: &str = "CrossDeviceResume.exe";
/// The policy that keeps Windows from starting CrossDeviceResume.exe, as the manifest of the package it is part
/// of names it (Connectivity/DisableCrossDeviceResume). Its definition here, with its default, shows that this
/// version of Windows has it. Setting only the default to 1 doesn't stop Windows from starting Resume at the
/// next sign-in, so the app sets the policy's current value as well, the one an MDM would set.
const RESUME_POLICY: &str = r"SOFTWARE\Microsoft\PolicyManager\default\Connectivity\DisableCrossDeviceResume";
/// The policy's current value, `DisableCrossDeviceResume`, which decides. Only administrators can write either key.
const RESUME_CURRENT: &str = r"SOFTWARE\Microsoft\PolicyManager\current\device\Connectivity";
const RESUME_VALUE: &str = "DisableCrossDeviceResume";
/// Neither policy value stops Windows from starting CrossDeviceResume.exe at sign-in, and neither does Image File
/// Execution Options, since Windows starts it as a package app. Without the file, Windows complains at every
/// sign-in. So the app puts a program that does nothing in its place, and keeps the original beside it for Turn on.
/// The folder of the package CrossDeviceResume.exe is part of, below the Windows folder.
const RESUME_DIR: &str = r"SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy";
/// The original's name while the stub stands in for it.
const RESUME_ORIGINAL: &str = "CrossDeviceResume.exe.original";
/// The stub's name until it takes the original's place, and its name on the way out when Resume is turned on again.
const RESUME_NEW: &str = "CrossDeviceResume.exe.new";
const RESUME_OLD: &str = "CrossDeviceResume.exe.stub";
/// The folder the stub is checked in before it comes into the package's folder. Only administrators may read it, as
/// the stub comes from the user's temporary folder, where a program could put a link to any file in its place.
const RESUME_CHECK: &str = "CrossDeviceResume.exe.check";
/// The switch for it in Settings, which on its own leaves CrossDeviceResume.exe running.
const RESUME_SETTING: &str = r"Software\Microsoft\Windows\CurrentVersion\CrossDeviceResume\Configuration";

/// A program that does nothing and ends at once, which stands in for CrossDeviceResume.exe while Resume is turned
/// off. Its source is `tools/noop.rs`. The app tells it from the original by its length alone, so it stays as it is.
const NOOP_EXE: &[u8] = include_bytes!("../assets/noop.exe");

/// The files of the swap.
struct ResumeFiles {
    /// CrossDeviceResume.exe: the original, or the stub.
    exe: PathBuf,
    /// The original while the stub stands in for it. Only administrators can write the package's folder.
    original: PathBuf,
    /// Where earlier versions of the app kept the original.
    earlier: Option<PathBuf>,
}

impl ResumeFiles {
    fn of_windows() -> Self {
        let folder = system::windows_dir().join(RESUME_DIR);
        Self {
            exe: folder.join(RESUME_EXE),
            original: folder.join(RESUME_ORIGINAL),
            earlier: system::program_data_dir().map(|dir| dir.join("UpdateCheck").join(RESUME_ORIGINAL)),
        }
    }

    fn beside(&self, name: &str) -> PathBuf {
        self.exe.with_file_name(name)
    }

    /// Whether the stub in place is one an earlier version of the app put there. Those wrote it into
    /// CrossDeviceResume.exe, and so into Windows' own copy in WinSxS, kept no original beside it, and left the file
    /// to the user's account, so that any program the user runs could change it. The stub this version puts in place
    /// belongs to the administrators.
    fn stub_of_earlier_version(&self) -> bool {
        !self.original.exists()
            && !system::owned_by_trusted_installer(&self.exe)
            && !system::owned_by_administrators(&self.exe)
    }

    /// Whether the original beside the stub wasn't given back to Windows, as version 0.2.129 couldn't. It is one
    /// file with Windows' own copy in WinSxS, so that copy is left to the administrators too.
    fn original_not_given_back(&self) -> bool {
        self.original.exists() && !system::owned_by_trusted_installer(&self.original)
    }
}

/// Whether CrossDeviceResume.exe is the stub.
fn resume_is_stub(exe: &Path) -> bool {
    std::fs::metadata(exe).is_ok_and(|meta| meta.len() == NOOP_EXE.len() as u64)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resume {
    On,
    Off,
    /// Off, the way an earlier version of the app turned it off, which turning it off again sets right.
    OffTheOldWay,
    /// Off, but the original wasn't given back to Windows, which turning it off again does.
    OffNotGivenBack,
}

/// Whether Resume is on: none where Windows doesn't have it. Only the file counts, as the policy doesn't stop it.
fn resume_state() -> Option<Resume> {
    let files = ResumeFiles::of_windows();
    if resume_is_stub(&files.exe) {
        return Some(if files.stub_of_earlier_version() {
            Resume::OffTheOldWay
        } else if files.original_not_given_back() {
            Resume::OffNotGivenBack
        } else {
            Resume::Off
        });
    }
    (files.exe.exists() && system::reg_key_exists(Hive::LocalMachine, RESUME_POLICY)).then_some(Resume::On)
}

/// Turns Resume on or off for the PC, and the switch in Settings with it. Windows asks for administrator rights
/// unless the app already has them; [`declined`] tells whether the user said no.
fn set_resume(on: bool) -> io::Result<()> {
    let files = ResumeFiles::of_windows();
    let stub = std::env::temp_dir().join(format!("UpdateCheck-noop-{}.exe", std::process::id()));
    let swap = match (on, resume_is_stub(&files.exe)) {
        (false, false) if files.exe.exists() => {
            std::fs::write(&stub, NOOP_EXE)?;
            Some(turn_off_chain(&files, &stub, &AS_ADMINISTRATOR))
        }
        (false, true) if files.stub_of_earlier_version() => {
            let earlier = files.earlier.as_deref().filter(|earlier| kept_by_administrators(earlier));
            if earlier.is_some() {
                std::fs::write(&stub, NOOP_EXE)?;
            }
            Some(turn_off_again_chain(&files, earlier, &stub, &AS_ADMINISTRATOR))
        }
        (false, true) if files.original_not_given_back() => Some(give_back_chain(&files.original, &AS_ADMINISTRATOR)),
        (true, true) if files.original.exists() => Some(turn_on_chain(&files, &AS_ADMINISTRATOR)),
        (true, true) => match files.earlier.as_deref().filter(|earlier| kept_by_administrators(earlier)) {
            Some(earlier) => Some(put_back_chain(&files, earlier, &AS_ADMINISTRATOR)),
            None => return Err(io::Error::other("the original CrossDeviceResume.exe isn't there to put back")),
        },
        // As it should be already, or not there.
        _ => None,
    };
    let result = run_as_administrator(on, swap.as_deref());
    if swap.is_some() && !on {
        let _ = std::fs::remove_file(&stub);
    }
    result?;
    if swap.is_some() && resume_is_stub(&files.exe) == on {
        let still = if on { "the stub" } else { "the original" };
        return Err(io::Error::other(format!("CrossDeviceResume.exe is still {still}")));
    }
    if !on && files.stub_of_earlier_version() {
        return Err(io::Error::other("CrossDeviceResume.exe still belongs to your account, not to Windows"));
    }
    if !on && files.original_not_given_back() {
        return Err(io::Error::other("the original CrossDeviceResume.exe wasn't given back to Windows"));
    }
    // Settings only has the switch once Resume has started for this account; the file is what counts.
    if system::reg_key_exists(Hive::CurrentUser, RESUME_SETTING)
        && let Err(error) = system::set_reg_dword(Hive::CurrentUser, RESUME_SETTING, "IsResumeAllowed", u32::from(on))
    {
        applog::warning("apps", format!("Couldn't set the switch for Resume in Settings: {error}"));
    }
    Ok(())
}

/// Sets the policy's current value and its default, then swaps the files, with cmd.exe as administrator, without
/// a window, so Windows asks only once. An app that runs as administrator already isn't asked.
fn run_as_administrator(on: bool, swap: Option<&str>) -> io::Result<()> {
    let data = u32::from(!on);
    let reg = tool("reg.exe");
    // The policy keys have no space in them, so cmd.exe needs no quotes for them.
    let add =
        |key: &str, value: &str| format!(r"{reg} add HKLM\{key} /v {value} /t REG_DWORD /d {data} /f /reg:64 >nul");
    let policy = format!("{} && {} || exit 3", add(RESUME_CURRENT, RESUME_VALUE), add(RESUME_POLICY, "value"));
    let chain = match swap {
        Some(swap) => format!("{policy} & {swap}"),
        None => policy,
    };
    // cmd.exe reads %name% as a variable even in quotes, and only a folder's name could bring one in.
    if chain.contains('%') {
        return Err(io::Error::other("a folder's name has a % in it, which cmd.exe can't take"));
    }
    match system::run_elevated(&system::system32("cmd.exe"), &cmd_line(&chain), Duration::from_secs(30)) {
        Ok(Some(0)) => Ok(()),
        Ok(Some(2)) => {
            applog::warning("apps", format!("Swapped {RESUME_EXE}, but couldn't give the original back to Windows"));
            Ok(())
        }
        Ok(Some(3)) => Err(io::Error::other("Windows didn't take the policy for Resume")),
        Ok(Some(code)) => Err(io::Error::other(format!("{RESUME_EXE} couldn't be swapped (exit code {code})"))),
        Ok(None) => Err(io::Error::other("cmd.exe didn't finish within 30 seconds")),
        Err(code) => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// How the chains take the package's files over and give them back. Its files belong to TrustedInstaller, and
/// administrators may only read them, so as administrator the chains take a file over for the administrators and
/// then give it back. The tests, which needn't run as administrator, take the files over for the user instead.
struct Owners<'a> {
    /// takeown's switches.
    take: &'a str,
    /// Whose a file is given back to, as icacls names it.
    owner: &'a str,
}

const AS_ADMINISTRATOR: Owners<'static> = Owners { take: "/a /f", owner: TRUSTED_INSTALLER };
const TRUSTED_INSTALLER: &str = "*S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
const ADMINISTRATORS: &str = "*S-1-5-32-544";
const SYSTEM: &str = "*S-1-5-18";
const USERS: &str = "*S-1-5-32-545";
/// All app packages and all restricted ones, which may run the original, so they may run the stub too.
const APP_PACKAGES: &str = "*S-1-15-2-1:RX *S-1-15-2-2:RX";

impl Owners<'_> {
    /// Takes the file over and lets the administrators change it.
    fn take(&self, file: &str) -> String {
        let (takeown, icacls) = (tool("takeown.exe"), tool("icacls.exe"));
        format!("{takeown} {} {file} >nul && {icacls} {file} /grant {ADMINISTRATORS}:F >nul", self.take)
    }

    /// Gives the file back with the rights the package's other files have: its owner may change it, and everyone
    /// else, the administrators too, may only read and run it. icacls first drops whatever the file allowed besides,
    /// as a file left to the user's account by earlier versions of the app may allow anything. Windows' files also
    /// let the package's own apps read and run them under a condition, which icacls can't write; they may anyway.
    /// The owner is set while the administrators may still change the file: once they may only read it, Windows
    /// doesn't let them pass it on any more.
    fn give_back(&self, file: &str) -> String {
        let icacls = tool("icacls.exe");
        format!(
            "{icacls} {file} /reset >nul && {icacls} {file} /setowner {owner} >nul \
             && {icacls} {file} /grant:r {owner}:F {ADMINISTRATORS}:RX {SYSTEM}:RX {USERS}:RX {APP_PACKAGES} >nul \
             && {icacls} {file} /inheritance:r >nul",
            owner = self.owner,
        )
    }
}

/// A program in System32, quoted for cmd.exe.
fn tool(name: &str) -> String {
    quoted(&system::system32(name))
}

fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

/// cmd.exe's command line for `chain`: without the AutoRun commands of the registry or delayed expansion, and
/// with the quotes in the chain kept as they are.
fn cmd_line(chain: &str) -> String {
    format!(r#"/d /v:off /s /c "{chain}""#)
}

/// The stub's SHA-256, as certutil prints it.
fn stub_sha256() -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(NOOP_EXE).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Puts the stub in place of the original, which stays beside it under another name. CrossDeviceResume.exe is one
/// file with Windows' own copy of it in WinSxS, so writing the stub into it would change that copy too, while a
/// rename leaves it as it is. The stub is checked against its SHA-256 where only administrators can read or write,
/// and only then gets the rights of the package's folder. Exit code 1 if nothing changed, 2 if the stub is in place
/// but the original wasn't given back.
fn turn_off_chain(files: &ResumeFiles, stub: &Path, owners: &Owners) -> String {
    let (exe, original, new) = (quoted(&files.exe), quoted(&files.original), quoted(&files.beside(RESUME_NEW)));
    let (check, checked) = (quoted(&files.beside(RESUME_CHECK)), quoted(&files.beside(RESUME_CHECK).join(RESUME_NEW)));
    let (stub, certutil, findstr, icacls) =
        (quoted(stub), tool("certutil.exe"), tool("findstr.exe"), tool("icacls.exe"));
    // An original kept from before Windows updated Resume is older than the one in place. Should it stay, the
    // rename below fails.
    let stale = match files.original.exists() {
        true => format!("{} && del /f /q {original} & ", owners.take(&original)),
        false => String::new(),
    };
    let clean_up = format!("del /f /q {new} >nul 2>&1 & rd /s /q {check} >nul 2>&1");
    format!(
        "{clean_up} & {stale}({private} && copy /y {stub} {checked} >nul \
         && {certutil} -hashfile {checked} SHA256 | {findstr} /x /i /l {hash} >nul \
         && move /y {checked} {new} >nul && {icacls} {new} /reset >nul && {icacls} {new} /grant {APP_PACKAGES} >nul \
         && {take} && ren {exe} {RESUME_ORIGINAL} && ren {new} {RESUME_EXE} \
         || ((if not exist {exe} ren {original} {RESUME_EXE}) & {clean_up} & {give_exe} & exit 1)) \
         & rd /s /q {check} >nul 2>&1 & ({give_original} || exit 2)",
        private = private_folder(&check, owners),
        hash = stub_sha256(),
        take = owners.take(&exe),
        give_exe = owners.give_back(&exe),
        give_original = owners.give_back(&original),
    )
}

/// Makes a folder that only the administrators, Windows and the files' owner may read or write, and what is made in
/// it gets the same rights. icacls gets the rights in quotes, as their brackets would end a group of cmd.exe's.
fn private_folder(folder: &str, owners: &Owners) -> String {
    let icacls = tool("icacls.exe");
    format!(
        r#"md {folder} && {icacls} {folder} /inheritance:r /grant:r "{ADMINISTRATORS}:(OI)(CI)F" "{SYSTEM}:(OI)(CI)F" "{}:(OI)(CI)F" >nul"#,
        owners.owner,
    )
}

/// Puts the original back in place of the stub. Exit code 1 if nothing changed, 2 if the original is back but
/// wasn't given back.
fn turn_on_chain(files: &ResumeFiles, owners: &Owners) -> String {
    let (exe, original, old) = (quoted(&files.exe), quoted(&files.original), quoted(&files.beside(RESUME_OLD)));
    format!(
        "del /f /q {old} >nul 2>&1 & ({take} && ren {exe} {RESUME_OLD} && ren {original} {RESUME_EXE} \
         || ((if not exist {exe} ren {old} {RESUME_EXE}) & {give_original} & exit 1)) \
         & del /f /q {old} >nul 2>&1 & ({give_exe} || exit 2)",
        take = owners.take(&original),
        give_original = owners.give_back(&original),
        give_exe = owners.give_back(&exe),
    )
}

/// Writes the original that earlier versions of the app kept in ProgramData back into CrossDeviceResume.exe. They
/// made it the stub by writing the stub into it, and with it into Windows' own copy in WinSxS, which this mends.
/// Exit codes as for [`turn_on_chain`].
fn put_back_chain(files: &ResumeFiles, earlier: &Path, owners: &Owners) -> String {
    format!("{} & ({} || exit 2)", put_back(files, earlier, owners), owners.give_back(&quoted(&files.exe)))
}

/// Puts the original back as [`put_back_chain`] does, but leaves it to the administrators.
fn put_back(files: &ResumeFiles, earlier: &Path, owners: &Owners) -> String {
    let exe = quoted(&files.exe);
    let folder = earlier.parent().map(quoted).unwrap_or_default();
    format!(
        "({take} && copy /y {earlier} {exe} >nul || ({give_exe} & exit 1)) \
         & del /f /q {earlier} >nul 2>&1 & rd {folder} >nul 2>&1",
        earlier = quoted(earlier),
        take = owners.take(&exe),
        give_exe = owners.give_back(&exe),
    )
}

/// Sets right what an earlier version of the app left when it turned Resume off: puts the original it kept back,
/// which mends Windows' own copy, and turns Resume off again the way this version does, which gives the original
/// back to Windows. Without that original, it only gives the stub back. Exit code 1 if nothing changed; once the
/// original is back, as for [`turn_off_chain`].
fn turn_off_again_chain(files: &ResumeFiles, earlier: Option<&Path>, stub: &Path, owners: &Owners) -> String {
    match earlier {
        Some(earlier) => format!("{} & {}", put_back(files, earlier, owners), turn_off_chain(files, stub, owners)),
        None => give_back_chain(&files.exe, owners),
    }
}

/// Takes the file over and gives it back. Exit code 1 if that failed.
fn give_back_chain(file: &Path, owners: &Owners) -> String {
    let file = quoted(file);
    format!("{} && {} || exit 1", owners.take(&file), owners.give_back(&file))
}

/// Whether the original an earlier version kept can be put back: it and its folder belong to the administrators,
/// as that version made them, so no one without administrator rights put them there. Neither is a link.
fn kept_by_administrators(earlier: &Path) -> bool {
    let original =
        std::fs::symlink_metadata(earlier).is_ok_and(|meta| meta.is_file() && meta.len() != NOOP_EXE.len() as u64);
    let folder = earlier.parent().filter(|folder| std::fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir()));
    original && folder.is_some_and(system::owned_by_administrators) && system::owned_by_administrators(earlier)
}

/// Whether setting Resume failed because the user said no to administrator rights.
pub fn declined(error: &io::Error) -> bool {
    error.raw_os_error() == Some(system::ERROR_CANCELLED as i32)
}

/// Turns a part of Windows off, and of the startup apps the ones in `startup`. For Resume, it also ends
/// CrossDeviceResume.exe, which Windows then no longer starts.
fn turn_off(switch: Switch, startup: &[&str]) -> Outcome {
    if let Err(error) = switch.turn_off(startup) {
        applog::warning("apps", format!("Couldn't turn off {}: {error}", switch.name()));
        return Outcome::NotRemoved(match declined(&error) {
            true => "It needs administrator rights, and Windows didn't get them.".to_owned(),
            false => format!("Windows couldn't turn it off: {error}"),
        });
    }
    if switch == Switch::Resume {
        // This ends the copy of this session only, even with administrator rights; copies of others signed in
        // end when they sign out.
        if let Err(error) = system::end_processes(RESUME_EXE) {
            applog::warning("apps", format!("Couldn't end {RESUME_EXE}: {error}"));
        }
    }
    Outcome::TurnedOff
}

// Removing.

const PACKAGES_IN_USE: HRESULT = HRESULT(0x80073D02_u32 as i32);
const ACCESS_DENIED: HRESULT = HRESULT(0x80070005_u32 as i32);
const PACKAGE_NOT_FOUND: HRESULT = HRESULT(0x80073CF1_u32 as i32);
const REMOVE_FAILED: HRESULT = HRESULT(0x80073CFA_u32 as i32);
const NOT_SUPPORTED: HRESULT = HRESULT(0x80070032_u32 as i32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Removed,
    /// Removed already, by something else, between the scan and now.
    AlreadyGone,
    /// Turned off, for an app Windows can't do without.
    TurnedOff,
    NotRemoved(String),
}

/// Why an app wasn't removed, in a sentence anyone can follow, with Windows' code for whoever wants it.
fn reason(code: HRESULT, extended: HRESULT, text: &str) -> String {
    let sentence = match code {
        PACKAGES_IN_USE => "It is open. Close it and try again.",
        ACCESS_DENIED => "Only an administrator can remove it.",
        REMOVE_FAILED if extended == NOT_SUPPORTED || text.contains("0x80070032") => {
            "It is part of Windows and can't be removed."
        }
        _ => "Windows couldn't remove it.",
    };
    format!("{sentence} (error 0x{:08X})", code.0 as u32)
}

/// Remove one package and wait for Windows to finish. The error is Windows' code, the extended code that
/// sometimes says more, and its own description.
fn remove_package(manager: &PackageManager, full_name: &str) -> Result<(), (HRESULT, HRESULT, String)> {
    let operation = manager
        .RemovePackageAsync(&HSTRING::from(full_name))
        .map_err(|error| (error.code(), HRESULT(0), error.message()))?;
    let outcome = operation.join();
    let code = operation.ErrorCode().unwrap_or(HRESULT(0));
    match outcome {
        Ok(result) => {
            let extended = result.ExtendedErrorCode().unwrap_or(HRESULT(0));
            let failure = if code.is_err() { code } else { extended };
            if failure.is_ok() {
                return Ok(());
            }
            Err((failure, extended, result.ErrorText().map(|text| text.to_string()).unwrap_or_default()))
        }
        Err(error) => Err((if code.is_err() { code } else { error.code() }, HRESULT(0), error.message())),
    }
}

/// The full names of the family's packages installed for this account, as they are now.
fn packages_of(manager: &PackageManager, family: &str) -> windows::core::Result<Vec<String>> {
    let packages = manager.FindPackagesByUserSecurityIdPackageFamilyNameWithPackageTypes(
        &HSTRING::new(),
        &HSTRING::from(family),
        PackageTypes::Main,
    )?;
    let mut full_names = Vec::new();
    for package in packages {
        full_names.push(package.Id()?.FullName()?.to_string());
    }
    Ok(full_names)
}

/// Remove an app for this account.
pub fn remove(manager: &PackageManager, app: &App) -> Outcome {
    let families = match &app.removal {
        Removal::Packages(families) => families,
        Removal::TurnOff { switch, startup } => return turn_off(*switch, startup),
    };
    let mut full_names = Vec::new();
    for family in families {
        match packages_of(manager, family) {
            Ok(found) => full_names.extend(found),
            Err(error) => {
                applog::warning("apps", format!("Couldn't look up {family}: {}", error.message()));
                return Outcome::NotRemoved(format!(
                    "Windows couldn't find the app. (error 0x{:08X})",
                    error.code().0 as u32
                ));
            }
        }
    }
    let mut removed = false;
    for full_name in &full_names {
        match remove_package(manager, full_name) {
            Ok(()) => removed = true,
            Err((PACKAGE_NOT_FOUND, _, _)) => {}
            Err((code, extended, text)) => {
                applog::warning(
                    "apps",
                    format!("Couldn't remove {full_name}: 0x{:08X} {}", code.0 as u32, text.trim()),
                );
                return Outcome::NotRemoved(reason(code, extended, &text));
            }
        }
    }
    if is_game_bar(&app.package) {
        sync_game_bar_links(false);
    }
    if removed { Outcome::Removed } else { Outcome::AlreadyGone }
}

/// Remove the apps one after another, telling `progress` which one is next, and add what happened to the log.
pub fn remove_all(apps: &[App], progress: impl Fn(usize)) -> Vec<Outcome> {
    let manager = PackageManager::new()
        .map_err(|error| format!("Windows couldn't start removing apps. (error 0x{:08X})", error.code().0 as u32));
    let outcomes: Vec<Outcome> = apps
        .iter()
        .enumerate()
        .map(|(index, app)| {
            progress(index);
            match (&manager, &app.removal) {
                // Parts of Windows are turned off without the package manager.
                (_, Removal::TurnOff { switch, startup }) => turn_off(*switch, startup),
                (Ok(manager), Removal::Packages(_)) => remove(manager, app),
                (Err(reason), Removal::Packages(_)) => Outcome::NotRemoved(reason.clone()),
            }
        })
        .collect();
    let now = chrono::Local::now().naive_local();
    write_log(&log_text(now, apps, &outcomes));
    outcomes
}

/// What the removal said, for the window, such as "Removed 2 of 3 apps.". `names` are the apps' names, in the
/// order of `outcomes`.
pub fn result_text(names: &[String], outcomes: &[Outcome]) -> String {
    let total = outcomes.len();
    let failed = outcomes.iter().filter(|outcome| matches!(outcome, Outcome::NotRemoved(_))).count();
    let removed = total - failed;
    let apps = |count: usize| if count == 1 { "1 app".to_owned() } else { format!("{count} apps") };
    // Parts of Windows are turned off instead.
    let turned_off: Vec<&str> = names
        .iter()
        .zip(outcomes)
        .filter(|(_, outcome)| **outcome == Outcome::TurnedOff)
        .map(|(name, _)| name.as_str())
        .collect();
    match failed {
        0 if turned_off.len() == total => format!("Turned off {}.", and_list(&turned_off)),
        0 if !turned_off.is_empty() => {
            format!("Removed {} and turned off {}.", apps(total - turned_off.len()), and_list(&turned_off))
        }
        0 => format!("Removed {}.", apps(total)),
        _ if removed == 0 => {
            format!("Couldn't remove {}. The log says why.", if total == 1 { "it".to_owned() } else { apps(total) })
        }
        _ => format!("Removed {removed} of {total} apps. The log says why the others weren't."),
    }
}

// The log.

/// Where the removals are written down: removed-apps.log beside the checklist.
pub fn log_path() -> PathBuf {
    crate::state::data_file().with_file_name("removed-apps.log")
}

const LOG_LIMIT: u64 = 256 * 1024;

/// One removal, as the log keeps it: a heading, a line per app and a count.
pub fn log_text(when: NaiveDateTime, apps: &[App], outcomes: &[Outcome]) -> String {
    let mut text = format!(
        "=== {} · removing {} ===\n",
        when.format("%Y-%m-%d %H:%M"),
        if apps.len() == 1 { "1 app".to_owned() } else { format!("{} apps", apps.len()) }
    );
    let mut removed = 0;
    for (app, outcome) in apps.iter().zip(outcomes) {
        let (label, reason) = match outcome {
            Outcome::Removed => ("Removed", String::new()),
            Outcome::AlreadyGone => ("Already gone", String::new()),
            Outcome::TurnedOff => ("Turned off", String::new()),
            Outcome::NotRemoved(reason) => ("Not removed", format!(": {reason}")),
        };
        if !matches!(outcome, Outcome::NotRemoved(_)) {
            removed += 1;
        }
        text.push_str(&format!("{label:<13}{} ({}){reason}\n", app.name, app.package));
    }
    let failed = outcomes.len() - removed;
    text.push_str(&format!("{removed} removed, {failed} not removed\n\n"));
    text
}

fn write_log(text: &str) {
    if cfg!(test) {
        return;
    }
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > LOG_LIMIT) {
        let _ = std::fs::rename(&path, path.with_file_name("removed-apps.log.1"));
    }
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(text.as_bytes()));
    if let Err(error) = written {
        applog::warning("apps", format!("Couldn't write {}: {error}", path.display()));
    }
}

// What only Settings removes.

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL_32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

/// The countries of the European Economic Area, the only place Windows lets Edge be uninstalled.
const EEA: [&str; 30] = [
    "AT", "BE", "BG", "CY", "CZ", "DE", "DK", "EE", "ES", "FI", "FR", "GR", "HR", "HU", "IE", "IS", "IT", "LI", "LT",
    "LU", "LV", "MT", "NL", "NO", "PL", "PT", "RO", "SE", "SI", "SK",
];

pub fn in_eea(region: &str) -> bool {
    EEA.iter().any(|country| country.eq_ignore_ascii_case(region.trim()))
}

/// The two-letter code of a Windows region number, such as "DE" for 94.
fn region_code(geo_id: i32) -> Option<String> {
    use windows_sys::Win32::Globalization::{GEO_ISO2, GetGeoInfoW};
    let mut buffer = [0u16; 8];
    // SAFETY: The buffer's length is given in characters, which are its u16s.
    let length = unsafe { GetGeoInfoW(geo_id, GEO_ISO2, buffer.as_mut_ptr(), buffer.len() as i32, 0) };
    (length > 1).then(|| system::from_wide(&buffer))
}

/// The region the PC was set up for, which decides whether Edge can be uninstalled; changing the region
/// afterwards doesn't. Falls back on the region chosen in Settings.
fn device_region() -> Option<String> {
    let key = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Control Panel\DeviceRegion";
    system::reg_dword(Hive::LocalMachine, key, "DeviceRegion")
        .and_then(|id| region_code(id as i32))
        .or_else(|| system::reg_string(Hive::CurrentUser, r"Control Panel\International\Geo", "Name"))
}

const OPEN_INSTALLED_APPS: &str =
    "Open Installed apps, find {name}, select the three dots (…) next to it and then Uninstall.";

fn steps(name: &str) -> String {
    OPEN_INSTALLED_APPS.replace("{name}", name)
}

/// Trial software that PC makers put on new PCs, and what Windows leaves behind, by the start of its name in the
/// list of installed programs.
const TRIALS: [(&str, &str); 9] = [
    ("McAfee", "Microsoft Defender protects the PC again once it is gone."),
    ("Norton", "Microsoft Defender protects the PC again once it is gone."),
    ("WildTangent", ""),
    ("Dropbox Promotion", ""),
    ("ExpressVPN", "Keep it if you pay for it."),
    ("CyberLink", "Keep it if you bought it or play discs with it."),
    ("WPS Office", "Keep it if you write your documents with it."),
    ("Windows PC Health Check", "It only checks whether the PC can run Windows 11."),
    ("Teams Machine-Wide Installer", "It puts the retired classic Teams back for everyone who signs in."),
];

fn installed(display_names: &mut Vec<String>, hive: Hive, key: &str) {
    for subkey in system::reg_subkeys(hive, key) {
        let path = format!(r"{key}\{subkey}");
        if system::reg_dword(hive, &path, "SystemComponent") == Some(1)
            || system::reg_string(hive, &path, "ParentKeyName").is_some()
        {
            continue;
        }
        if let Some(name) = system::reg_string(hive, &path, "DisplayName").filter(|name| !name.trim().is_empty()) {
            display_names.push(name.trim().to_owned());
        }
    }
}

/// The names of the programs Installed apps lists, the desktop ones and those installed for the user alone,
/// sorted.
pub fn installed_names() -> Vec<String> {
    let mut display_names = Vec::new();
    installed(&mut display_names, Hive::LocalMachine, UNINSTALL);
    installed(&mut display_names, Hive::LocalMachine, UNINSTALL_32);
    installed(&mut display_names, Hive::CurrentUser, UNINSTALL);
    display_names.sort_by_key(|name| name.to_lowercase());
    display_names.dedup();
    display_names
}

/// The package families of the Store apps installed for this account, such as SpotifyAB.SpotifyMusic_zpdnekdrzrea0,
/// sorted. Unlike the folders apps keep their data in, which may stay behind, these go with the app.
pub fn installed_families() -> Vec<String> {
    let Ok(manager) = PackageManager::new() else { return Vec::new() };
    let Ok(packages) = manager.FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main) else {
        return Vec::new();
    };
    let mut families: Vec<String> = packages
        .into_iter()
        .filter_map(|package| package.Id().and_then(|id| id.FamilyName()).ok().map(|family| family.to_string()))
        .collect();
    families.sort_unstable();
    families.dedup();
    families
}

/// The apps on the PC that only Settings can remove: Edge where Windows allows it, OneDrive and trials.
pub fn guides() -> Vec<Guide> {
    let mut guides = Vec::new();
    let edge = [(Hive::LocalMachine, UNINSTALL_32), (Hive::LocalMachine, UNINSTALL), (Hive::CurrentUser, UNINSTALL)]
        .iter()
        .any(|(hive, key)| system::reg_key_exists(*hive, &format!(r"{key}\Microsoft Edge")));
    if edge && device_region().is_none_or(|region| in_eea(&region)) {
        guides.push(Guide {
            name: "Microsoft Edge".to_owned(),
            steps: format!(
                "Install another browser first and make it your default. Then {}",
                lowercase_first(&steps("Microsoft Edge"))
            ),
            note: "Windows only offers this in the European Economic Area. Apps that show web pages keep working.",
        });
    }
    let onedrive =
        [(Hive::CurrentUser, UNINSTALL), (Hive::LocalMachine, UNINSTALL), (Hive::LocalMachine, UNINSTALL_32)]
            .iter()
            .any(|(hive, key)| system::reg_key_exists(*hive, &format!(r"{key}\OneDriveSetup.exe")));
    if onedrive {
        guides.push(Guide {
            name: "Microsoft OneDrive".to_owned(),
            steps: steps("Microsoft OneDrive"),
            note: "Files that are only online then aren't on this PC, but they stay safe on onedrive.com.",
        });
    }
    for name in installed_names() {
        if let Some((_, note)) = TRIALS.iter().find(|(start, _)| name.starts_with(start)) {
            guides.push(Guide { steps: steps(&name), name, note });
        }
    }
    guides
}

fn lowercase_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_lowercase().chain(chars).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, package: &str) -> App {
        App {
            name: name.to_owned(),
            note: String::new(),
            recommended: true,
            package: package.to_owned(),
            merged: Vec::new(),
            removal: Removal::Packages(Vec::new()),
        }
    }

    #[test]
    fn what_windows_needs_and_everyday_apps_are_never_offered() {
        for package in [
            "Microsoft.WindowsCalculator",
            "Microsoft.Windows.Photos",
            "Microsoft.ScreenSketch",
            "Microsoft.WindowsNotepad",
            "Microsoft.Paint",
            "Microsoft.ZuneMusic",
            "Microsoft.WindowsCamera",
            "Microsoft.WindowsTerminal",
            "Microsoft.WindowsStore",
            "Microsoft.DesktopAppInstaller",
            "Microsoft.SecHealthUI",
            "Microsoft.XboxIdentityProvider",
            "Microsoft.Xbox.TCUI",
            "Microsoft.GamingServices",
            "Microsoft.WidgetsPlatformRuntime",
            "MicrosoftWindows.CrossDevice",
            "Microsoft.WebMediaExtensions",
            "Microsoft.VCLibs.140.00",
            "Microsoft.StorePurchaseApp",
            "Microsoft.ApplicationCompatibilityEnhancements",
            "Microsoft.AV1VideoExtension",
            "MicrosoftWindows.Client.CoreAI",
            "Microsoft.MinecraftUWP",
            "5319275A.WhatsAppDesktop",
            "DolbyLaboratories.DolbyAccess",
            "E046963F.LenovoCompanion",
            "AD2F1837.HPSupportAssistant",
            "king.com.",
            "Facebook.",
        ] {
            assert!(known(package).is_none(), "{package} must not be offered");
        }
    }

    #[test]
    fn game_bar_links_open_the_stub_only_without_game_bar_and_without_another_app() {
        let quiet = r#""C:\Windows\System32\systray.exe""#;
        let other = r#""C:\Program Files\Overlay\overlay.exe" "%1""#;
        // Without Game Bar, a link nothing opens gets the stub.
        assert_eq!(link_change(false, None, quiet, false), LinkChange::Quiet);
        assert_eq!(link_change(false, Some(quiet), quiet, false), LinkChange::Leave);
        // With Game Bar again, the stub goes.
        assert_eq!(link_change(true, Some(&quiet.to_uppercase()), quiet, false), LinkChange::Restore);
        assert_eq!(link_change(true, None, quiet, false), LinkChange::Leave);
        // Another app's link stays, for this account or for everyone.
        assert_eq!(link_change(false, Some(other), quiet, false), LinkChange::Leave);
        assert_eq!(link_change(true, Some(other), quiet, false), LinkChange::Leave);
        assert_eq!(link_change(false, None, quiet, true), LinkChange::Leave);
        // Both of Game Bar's packages count, as the list shows them as one app.
        assert!(is_game_bar("Microsoft.XboxGamingOverlay") && is_game_bar("microsoft.xboxgameoverlay"));
        assert!(!is_game_bar("Microsoft.GamingApp"));
    }

    #[test]
    fn apps_are_found_by_their_package_name() {
        assert_eq!(known("Microsoft.MSPaint").map(|known| known.name), Some("Paint 3D"));
        assert_eq!(known("microsoft.bingnews").map(|known| known.name), Some("Microsoft News"));
        assert!(known("king.com.CandyCrushSaga").is_some_and(|known| known.recommended && known.name.is_empty()));
        assert!(known("Microsoft.GamingApp").is_some_and(|known| !known.recommended));
        // A publisher's apps, however it writes its name.
        assert!(known("FACEBOOK.317180B0BB486").is_some_and(|known| !known.recommended && known.name.is_empty()));
        assert!(known("flaregamesgmbh.RoyalRevolt2").is_some_and(|known| known.recommended));
        // Both packages of Widgets go together, as one app that is picked for you.
        for package in ["MicrosoftWindows.Client.WebExperience", "Microsoft.StartExperiencesApp"] {
            assert!(known(package).is_some_and(|known| known.name == "Widgets" && known.recommended), "{package}");
        }
    }

    #[test]
    fn packages_shown_as_one_app_agree_on_being_recommended() {
        // The list merges packages of the same name only when they are next to each other, and it sorts the
        // recommended ones first.
        for known in CATALOG {
            for other in CATALOG.iter().filter(|other| other.name == known.name && !known.name.is_empty()) {
                assert_eq!(known.recommended, other.recommended, "{} and {}", known.package, other.package);
                assert_eq!(known.note, other.note, "{} and {}", known.package, other.package);
            }
        }
    }

    #[test]
    fn the_list_has_every_package_once() {
        for (index, known) in CATALOG.iter().enumerate() {
            assert!(!known.package.is_empty());
            assert!(!known.name.is_empty() || known.package.ends_with('.'), "{} needs a name", known.package);
            assert!(
                CATALOG[index + 1..].iter().all(|other| !other.package.eq_ignore_ascii_case(known.package)),
                "{} is listed twice",
                known.package
            );
        }
    }

    #[test]
    fn reasons_are_plain_sentences_with_the_code() {
        let none = HRESULT(0);
        assert_eq!(reason(PACKAGES_IN_USE, none, ""), "It is open. Close it and try again. (error 0x80073D02)");
        assert_eq!(
            reason(REMOVE_FAILED, none, "error 0x80070032: AppX Deployment Remove operation failed."),
            "It is part of Windows and can't be removed. (error 0x80073CFA)"
        );
        assert_eq!(
            reason(REMOVE_FAILED, NOT_SUPPORTED, ""),
            "It is part of Windows and can't be removed. (error 0x80073CFA)"
        );
        assert_eq!(
            reason(HRESULT(0x80073CF9_u32 as i32), none, "Install failed."),
            "Windows couldn't remove it. (error 0x80073CF9)"
        );
    }

    #[test]
    fn the_log_has_a_line_per_app_and_a_count() {
        let when = chrono::NaiveDate::from_ymd_opt(2026, 11, 8).unwrap().and_hms_opt(10, 21, 0).unwrap();
        let apps = [
            app("Microsoft News", "Microsoft.BingNews"),
            app("Tips", "Microsoft.Getstarted"),
            app("Solitaire Collection", "Microsoft.MicrosoftSolitaireCollection"),
        ];
        let outcomes =
            [Outcome::Removed, Outcome::AlreadyGone, Outcome::NotRemoved(reason(PACKAGES_IN_USE, HRESULT(0), ""))];
        assert_eq!(
            log_text(when, &apps, &outcomes),
            "=== 2026-11-08 10:21 · removing 3 apps ===\n\
             Removed      Microsoft News (Microsoft.BingNews)\n\
             Already gone Tips (Microsoft.Getstarted)\n\
             Not removed  Solitaire Collection (Microsoft.MicrosoftSolitaireCollection): It is open. Close it and try again. (error 0x80073D02)\n\
             2 removed, 1 not removed\n\n"
        );
    }

    #[test]
    fn the_result_says_how_many_went() {
        let failed = || Outcome::NotRemoved("x".to_owned());
        let result = |pairs: &[(&str, Outcome)]| {
            let names: Vec<String> = pairs.iter().map(|(name, _)| (*name).to_owned()).collect();
            let outcomes: Vec<Outcome> = pairs.iter().map(|(_, outcome)| outcome.clone()).collect();
            result_text(&names, &outcomes)
        };
        assert_eq!(result(&[("Tips", Outcome::Removed), ("Maps", Outcome::AlreadyGone)]), "Removed 2 apps.");
        assert_eq!(result(&[("Tips", Outcome::Removed)]), "Removed 1 app.");
        assert_eq!(result(&[("Tips", failed())]), "Couldn't remove it. The log says why.");
        assert_eq!(result(&[("Tips", failed()), ("Maps", failed())]), "Couldn't remove 2 apps. The log says why.");
        assert_eq!(
            result(&[("Tips", Outcome::Removed), ("Maps", failed()), ("News", Outcome::Removed)]),
            "Removed 2 of 3 apps. The log says why the others weren't."
        );
        assert_eq!(result(&[("Resume", Outcome::TurnedOff)]), "Turned off Resume.");
        assert_eq!(
            result(&[("Tips", Outcome::Removed), ("Resume", Outcome::TurnedOff)]),
            "Removed 1 app and turned off Resume."
        );
        assert_eq!(
            result(&[("Windows ads", Outcome::TurnedOff), ("Tips", Outcome::Removed), ("Resume", Outcome::TurnedOff)]),
            "Removed 1 app and turned off Windows ads and Resume."
        );
        assert_eq!(and_list(&["Tips", "Maps", "News"]), "Tips, Maps and News");
    }

    #[test]
    fn parts_of_windows_are_told_apart_from_apps() {
        for switch in Switch::ALL {
            assert!(known(switch.key()).is_none(), "{switch:?}");
            assert!(CATALOG.iter().all(|known| known.name != switch.name()), "{switch:?}");
            assert_eq!(Switch::ALL.iter().filter(|other| other.key() == switch.key()).count(), 1);
        }
        let mut values: Vec<(&str, &str)> = ADS.iter().map(|(key, value, _)| (*key, *value)).collect();
        values.sort();
        values.dedup();
        assert_eq!(values.len(), ADS.len());
        assert!(ADS.iter().all(|(_, _, off)| [0, OPT_OUT].contains(off)));
    }

    #[test]
    fn the_summary_counts_both_kinds() {
        let mut scan = Scan::default();
        assert_eq!(scan.summary(), "Nothing left to remove");
        assert_eq!(scan.breakdown(), "");
        scan.apps = vec![
            app("Tips", "Microsoft.Getstarted"),
            App { recommended: false, ..app("Clock", "Microsoft.WindowsAlarms") },
        ];
        scan.guides = vec![Guide { name: "Microsoft Edge".to_owned(), steps: String::new(), note: "" }];
        assert_eq!(scan.summary(), "3 apps can still be removed");
        assert_eq!(scan.breakdown(), "1 recommended · 1 more here · 1 in Settings");
        scan.apps.remove(0);
        assert_eq!(scan.breakdown(), "1 here · 1 in Settings");
        scan.guides.clear();
        assert_eq!(scan.breakdown(), "");
    }

    #[test]
    fn ignored_apps_are_neither_offered_nor_counted() {
        let scan = Scan {
            apps: vec![
                app("Tips", "Microsoft.Getstarted"),
                App { recommended: false, ..app("Clock", "Microsoft.WindowsAlarms") },
            ],
            guides: vec![Guide { name: "Microsoft OneDrive".to_owned(), steps: String::new(), note: "" }],
            resume_off: true,
            startup_off: vec!["Steam"],
        };
        let ignored: BTreeSet<String> =
            ["Microsoft.WindowsAlarms", "Microsoft OneDrive", "Microsoft.BingWeather"].map(str::to_owned).into();
        let offered = scan.without(&ignored);
        assert_eq!(offered.apps, vec![app("Tips", "Microsoft.Getstarted")]);
        assert!(offered.guides.is_empty());
        assert_eq!(offered.summary(), "1 app can still be removed");
        // Only what is still installed is listed as ignored.
        let listed = [("Microsoft.WindowsAlarms", "Clock"), ("Microsoft OneDrive", "Microsoft OneDrive")];
        assert_eq!(scan.ignored(&ignored), listed.map(|(key, name)| (vec![key.to_owned()], name.to_owned())));
        assert_eq!(scan.without(&BTreeSet::new()), scan);
    }

    #[test]
    fn an_app_of_two_packages_stays_ignored_whichever_order_windows_lists_them_in() {
        let gaming = || app("Game Bar", "Microsoft.XboxGamingOverlay");
        let game = || app("Game Bar", "Microsoft.XboxGameOverlay");
        let mut one = vec![app("Tips", "Microsoft.Getstarted"), gaming(), game()];
        let mut other = vec![game(), app("Tips", "Microsoft.Getstarted"), gaming()];
        sort_and_merge(&mut one);
        sort_and_merge(&mut other);
        assert_eq!(one, other);
        let names: Vec<_> = one.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, ["Game Bar", "Tips"]);
        assert_eq!(one[0].keys().collect::<Vec<_>>(), ["Microsoft.XboxGameOverlay", "Microsoft.XboxGamingOverlay"]);
        let scan = Scan { apps: one, ..Scan::default() };
        // Set aside under either package, as an earlier version may have kept the other one.
        for key in ["Microsoft.XboxGameOverlay", "Microsoft.XboxGamingOverlay"] {
            let ignored = BTreeSet::from([key.to_owned()]);
            assert_eq!(scan.without(&ignored).apps, vec![app("Tips", "Microsoft.Getstarted")]);
            let listed = scan.ignored(&ignored);
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].0, ["Microsoft.XboxGameOverlay", "Microsoft.XboxGamingOverlay"]);
        }
    }

    /// An app is looked up by its family when it goes, and found as it is installed now. Nothing is removed.
    #[test]
    fn packages_are_found_by_their_family() {
        let manager = PackageManager::new().unwrap();
        assert_eq!(packages_of(&manager, "Nobody.NoSuchApp_8wekyb3d8bbwe").unwrap(), Vec::<String>::new());
        let packages =
            manager.FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main).unwrap();
        // The Windows Server of a build machine may have no apps for its account.
        let Some(package) = packages.into_iter().next() else { return };
        let id = package.Id().unwrap();
        let found = packages_of(&manager, &id.FamilyName().unwrap().to_string()).unwrap();
        assert!(found.contains(&id.FullName().unwrap().to_string()), "{found:?}");
        // A family is the app's name and the 13 letters and digits that stand for its publisher.
        let families = installed_families();
        assert!(families.contains(&id.FamilyName().unwrap().to_string()), "{families:?}");
        for family in &families {
            let publisher = family.rsplit_once('_').map(|(_, publisher)| publisher);
            assert!(
                publisher.is_some_and(|id| id.len() == 13 && id.chars().all(|c| c.is_ascii_alphanumeric())),
                "{family}"
            );
        }
    }

    /// Lists what this PC has, without removing anything: `cargo test scan_this_pc -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn scan_this_pc() {
        let scan = scan().unwrap();
        for app in &scan.apps {
            println!("{:<28} {:<45} {} {:?}", app.name, app.package, app.recommended, app.removal);
        }
        for guide in &scan.guides {
            println!("{}: {} {}", guide.name, guide.steps, guide.note);
        }
        println!("Resume turned off: {}", scan.resume_off);
        println!("{} · {}", scan.summary(), scan.breakdown());
    }

    #[test]
    fn edge_can_only_go_in_the_eea() {
        assert!(in_eea("DE") && in_eea("no ") && in_eea("is"));
        assert!(!in_eea("US") && !in_eea("GB") && !in_eea("CH") && !in_eea(""));
        assert_eq!(region_code(94).as_deref(), Some("DE"));
        assert_eq!(region_code(244).as_deref(), Some("US"));
    }

    // The swap of CrossDeviceResume.exe, in a folder of its own and as the user, who owns the files there.

    const ORIGINAL: &[u8] = b"MZ the original CrossDeviceResume.exe";

    struct Swap {
        root: PathBuf,
        files: ResumeFiles,
        /// Windows' own copy, the same file as CrossDeviceResume.exe as long as nothing wrote into it.
        store: PathBuf,
        stub: PathBuf,
        owner: String,
    }

    impl Swap {
        fn new(name: &str, exe: &[u8]) -> Self {
            let root = std::env::temp_dir().join(format!("update-check-test-{name}-{}", crate::state::new_id()));
            let (package, winsxs) = (root.join("package"), root.join("winsxs"));
            std::fs::create_dir_all(&package).unwrap();
            std::fs::create_dir_all(&winsxs).unwrap();
            let store = winsxs.join(RESUME_EXE);
            std::fs::write(&store, exe).unwrap();
            let files =
                ResumeFiles { exe: package.join(RESUME_EXE), original: package.join(RESUME_ORIGINAL), earlier: None };
            std::fs::hard_link(&store, &files.exe).unwrap();
            let stub = root.join("noop.exe");
            std::fs::write(&stub, NOOP_EXE).unwrap();
            system::give_to_user(&root);
            Self { root, files, store, stub, owner: system::user_sid() }
        }

        fn owners(&self) -> Owners<'_> {
            Owners { take: "/f", owner: &self.owner }
        }

        /// How the rules name the user: by the SID, or by a short name such as LA for the built-in Administrator,
        /// as whom the tests run on GitHub's machines.
        fn owner_in_rules(&self) -> String {
            let probe = self.root.join("probe");
            std::fs::write(&probe, b"").unwrap();
            let status = std::process::Command::new(system::system32("icacls.exe"))
                .arg(&probe)
                .args(["/inheritance:r", "/grant:r", &format!("{}:F", self.owner)])
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
            let rules = rules(&probe);
            std::fs::remove_file(&probe).unwrap();
            rules.rsplit(";;;").next().unwrap().trim_end_matches(')').to_owned()
        }

        fn turn_off(&self) -> i32 {
            run(&turn_off_chain(&self.files, &self.stub, &self.owners()))
        }

        fn turn_on(&self) -> i32 {
            run(&turn_on_chain(&self.files, &self.owners()))
        }

        fn left(&self, name: &str) -> bool {
            self.files.beside(name).exists()
        }
    }

    impl Drop for Swap {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn read(path: &Path) -> Vec<u8> {
        std::fs::read(path).unwrap_or_default()
    }

    /// Runs the chain as the app does, only not as administrator. Returns cmd.exe's exit code.
    ///
    /// The cmd.exe started as administrator gets the user's environment, in which COMSPEC may name any program,
    /// and cmd.exe starts a side of a pipe that isn't a program of its own, such as `echo`, with that one. Here
    /// COMSPEC names none, so a chain that needed it would fail.
    fn run(chain: &str) -> i32 {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new(system::system32("cmd.exe"))
            .raw_arg(cmd_line(chain))
            .env("COMSPEC", r"C:\no such folder\cmd.exe")
            .creation_flags(system::CREATE_NO_WINDOW)
            .output()
            .unwrap();
        let code = output.status.code().unwrap();
        if code != 0 {
            eprintln!("{chain}\nexit code {code}: {}", String::from_utf8_lossy(&output.stderr));
        }
        code
    }

    /// The stub writing into CrossDeviceResume.exe once wrote it into Windows' own copy in WinSxS as well.
    #[test]
    fn resume_is_turned_off_and_on_without_touching_windows_copy() {
        let swap = Swap::new("resume-swap", ORIGINAL);
        assert_eq!(swap.turn_off(), 0);
        assert_eq!(read(&swap.files.exe), NOOP_EXE);
        assert_eq!(read(&swap.files.original), ORIGINAL);
        assert_eq!(read(&swap.store), ORIGINAL);
        assert!(!swap.left(RESUME_NEW) && !swap.left(RESUME_CHECK));

        assert_eq!(swap.turn_on(), 0);
        assert_eq!(read(&swap.files.exe), ORIGINAL);
        assert_eq!(read(&swap.store), ORIGINAL);
        assert!(!swap.files.original.exists() && !swap.left(RESUME_OLD));
    }

    #[test]
    fn a_stub_that_isnt_the_app_s_own_is_never_put_in_place() {
        let swap = Swap::new("resume-other-stub", ORIGINAL);
        std::fs::write(&swap.stub, b"MZ something else").unwrap();
        assert_eq!(swap.turn_off(), 1);
        assert_eq!(read(&swap.files.exe), ORIGINAL);
        assert!(!swap.files.original.exists() && !swap.left(RESUME_NEW) && !swap.left(RESUME_CHECK));
    }

    /// The stub comes from the user's temporary folder, where a program could put a link to any file in its place.
    /// It is checked where only the administrators may read it, and gets the package folder's rights once it is
    /// checked.
    #[test]
    fn the_stub_is_checked_where_only_administrators_can_read_it() {
        let swap = Swap::new("resume-check", ORIGINAL);
        let (folder, owner) = (swap.files.beside(RESUME_CHECK), swap.owner_in_rules());
        let checked = folder.join(RESUME_NEW);
        let private = private_folder(&quoted(&folder), &swap.owners());
        assert_eq!(run(&format!("{private} && copy /y {} {} >nul", quoted(&swap.stub), quoted(&checked))), 0);
        assert!(rules(&folder).starts_with("D:P"), "{}", rules(&folder));
        for path in [&folder, &checked] {
            let rules = rules(path);
            assert_eq!(rules.matches("(A;").count(), 3, "{rules}");
            for sid in ["BA", "SY", owner.as_str()] {
                assert!(rules.contains(&format!("FA;;;{sid})")), "{sid} in {rules}");
            }
        }

        // Users may read the files in the package's folder, the stub too once it is in place.
        let status = std::process::Command::new(system::system32("icacls.exe"))
            .arg(swap.files.exe.parent().unwrap())
            .args(["/grant", "*S-1-5-32-545:(OI)RX"])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        // What an earlier try left is cleaned up first.
        assert_eq!(swap.turn_off(), 0);
        assert_eq!(read(&swap.files.exe), NOOP_EXE);
        assert!(!swap.left(RESUME_CHECK) && !swap.left(RESUME_NEW));
        assert!(rules(&swap.files.exe).contains("(A;ID;0x1200a9;;;BU)"), "{}", rules(&swap.files.exe));
    }

    #[test]
    fn an_original_that_cant_move_stays_in_place() {
        use std::os::windows::fs::OpenOptionsExt;
        let swap = Swap::new("resume-locked", ORIGINAL);
        // Open without letting anyone rename it.
        let locked = std::fs::OpenOptions::new().read(true).share_mode(1).open(&swap.files.exe).unwrap();
        assert_eq!(swap.turn_off(), 1);
        drop(locked);
        assert_eq!(read(&swap.files.exe), ORIGINAL);
        assert!(!swap.files.original.exists() && !swap.left(RESUME_NEW) && !swap.left(RESUME_CHECK));
    }

    #[test]
    fn the_stub_goes_back_when_the_original_cant_move() {
        use std::os::windows::fs::OpenOptionsExt;
        let swap = Swap::new("resume-locked-original", ORIGINAL);
        assert_eq!(swap.turn_off(), 0);
        let locked = std::fs::OpenOptions::new().read(true).share_mode(1).open(&swap.files.original).unwrap();
        assert_eq!(swap.turn_on(), 1);
        drop(locked);
        assert_eq!(read(&swap.files.exe), NOOP_EXE);
        assert_eq!(read(&swap.files.original), ORIGINAL);
        assert!(!swap.left(RESUME_OLD));
    }

    #[test]
    fn the_original_goes_back_when_the_stub_cant_take_its_place() {
        let swap = Swap::new("resume-stuck-stub", ORIGINAL);
        let package = swap.files.exe.parent().unwrap().to_owned();
        let icacls = |path: &Path, args: &[&str]| {
            let status = std::process::Command::new(system::system32("icacls.exe"))
                .arg(path)
                .args(args)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "icacls {} {args:?}", path.display());
        };
        // The original keeps what it may; whatever the folder gets from now on, nothing new in it may be renamed.
        icacls(&swap.files.exe, &["/inheritance:d"]);
        icacls(&package, &["/deny", &format!("{}:(DC)", swap.owner)]);
        icacls(&package, &["/deny", &format!("{}:(OI)(IO)(DE)", swap.owner)]);
        let code = swap.turn_off();
        icacls(&package, &["/remove:d", &swap.owner, "/t"]);
        assert_eq!(code, 1);
        assert_eq!(read(&swap.files.exe), ORIGINAL);
        assert_eq!(read(&swap.store), ORIGINAL);
        assert!(!swap.files.original.exists());
    }

    /// Windows put a newer CrossDeviceResume.exe in place of the stub, so the original kept is the older one.
    #[test]
    fn an_original_kept_from_before_an_update_makes_way() {
        let swap = Swap::new("resume-updated", ORIGINAL);
        std::fs::write(&swap.files.original, b"MZ an older CrossDeviceResume.exe").unwrap();
        assert_eq!(swap.turn_off(), 0);
        assert_eq!(read(&swap.files.exe), NOOP_EXE);
        assert_eq!(read(&swap.files.original), ORIGINAL);
    }

    /// Earlier versions wrote the stub into CrossDeviceResume.exe, and so into Windows' copy, and kept the original
    /// in ProgramData.
    #[test]
    fn the_original_kept_by_earlier_versions_mends_windows_copy() {
        let swap = Swap::new("resume-earlier", NOOP_EXE);
        let folder = swap.root.join("ProgramData").join("UpdateCheck");
        std::fs::create_dir_all(&folder).unwrap();
        let earlier = folder.join(RESUME_ORIGINAL);
        std::fs::write(&earlier, ORIGINAL).unwrap();
        assert_eq!(run(&put_back_chain(&swap.files, &earlier, &swap.owners())), 0);
        assert_eq!(read(&swap.files.exe), ORIGINAL);
        assert_eq!(read(&swap.store), ORIGINAL);
        assert!(!folder.exists());
        // A user's own file would never be put back, nor a missing one.
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&earlier, ORIGINAL).unwrap();
        system::give_to_user(&folder);
        assert!(!kept_by_administrators(&earlier));
        assert!(!kept_by_administrators(&folder.join("missing")));
    }

    /// The rules of a file, as SDDL: one (A;…) for each rule that allows something. icacls keeps them in a file.
    fn rules(path: &Path) -> String {
        let saved = path.with_extension("rules");
        let status = std::process::Command::new(system::system32("icacls.exe"))
            .arg(path)
            .arg("/save")
            .arg(&saved)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let bytes = std::fs::read(&saved).unwrap();
        std::fs::remove_file(&saved).unwrap();
        let wide: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        let text = String::from_utf16_lossy(&wide);
        text.lines().nth(1).unwrap_or_default().to_owned()
    }

    /// Lets everyone change the file, as any program could do with a file of the user's.
    fn open_to_everyone(path: &Path) {
        let status = std::process::Command::new(system::system32("icacls.exe"))
            .arg(path)
            .args(["/grant", "*S-1-1-0:F"])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success() && rules(path).contains(";;;WD)"), "{}", rules(path));
    }

    /// The rules the package's other files have, and nothing besides: nothing inherited from the folder either.
    fn assert_given_back(swap: &Swap, path: &Path) {
        let rules = rules(path);
        assert!(rules.starts_with("D:P"), "{rules}");
        let owner = swap.owner_in_rules();
        let owner = owner.as_str();
        for sid in [owner, "BA", "SY", "BU", "AC", "S-1-15-2-2"] {
            let access = if sid == owner { "FA" } else { "0x1200a9" };
            assert!(rules.contains(&format!("(A;;{access};;;{sid})")), "{sid} in {rules}");
        }
        assert_eq!(rules.matches("(A;").count(), 6, "{rules}");
    }

    #[test]
    fn a_file_given_back_allows_nothing_it_allowed_before() {
        let swap = Swap::new("resume-rules", ORIGINAL);
        open_to_everyone(&swap.files.exe);
        assert_eq!(swap.turn_off(), 0);
        // The original, and Windows' copy with it, as they are one file.
        assert_given_back(&swap, &swap.files.original);
        open_to_everyone(&swap.files.original);
        assert_eq!(swap.turn_on(), 0);
        assert_given_back(&swap, &swap.files.exe);
        assert_eq!(read(&swap.store), ORIGINAL);
    }

    /// Earlier versions left the stub, and Windows' copy with it, to the user's account, where any program could
    /// open it to everyone. Turning Resume off again puts the original back and turns it off as this version does.
    #[test]
    fn resume_turned_off_the_old_way_is_turned_off_again() {
        let swap = Swap::new("resume-old-way", NOOP_EXE);
        let folder = swap.root.join("ProgramData").join("UpdateCheck");
        std::fs::create_dir_all(&folder).unwrap();
        let earlier = folder.join(RESUME_ORIGINAL);
        std::fs::write(&earlier, ORIGINAL).unwrap();
        open_to_everyone(&swap.files.exe);
        assert!(swap.files.stub_of_earlier_version());

        let chain = turn_off_again_chain(&swap.files, Some(&earlier), &swap.stub, &swap.owners());
        assert_eq!(run(&chain), 0);
        assert_eq!(read(&swap.files.exe), NOOP_EXE);
        assert_eq!(read(&swap.files.original), ORIGINAL);
        assert_eq!(read(&swap.store), ORIGINAL);
        assert!(!folder.exists() && !swap.left(RESUME_NEW));
        assert_given_back(&swap, &swap.files.original);
        assert!(!swap.files.stub_of_earlier_version());
    }

    /// Without the original an earlier version kept, the stub is only given back.
    #[test]
    fn a_stub_of_an_earlier_version_without_its_original_is_given_back() {
        let swap = Swap::new("resume-old-way-alone", NOOP_EXE);
        open_to_everyone(&swap.files.exe);
        assert_eq!(run(&turn_off_again_chain(&swap.files, None, &swap.stub, &swap.owners())), 0);
        assert_eq!(read(&swap.files.exe), NOOP_EXE);
        assert_given_back(&swap, &swap.files.exe);
        // Neither Windows' own programs nor a stub with the original beside it are one an earlier version left.
        let windows =
            ResumeFiles { exe: system::system32("cmd.exe"), original: swap.root.join("missing"), earlier: None };
        assert!(!windows.stub_of_earlier_version());
        let made_here = ResumeFiles { exe: swap.files.exe.clone(), original: swap.store.clone(), earlier: None };
        assert!(!made_here.stub_of_earlier_version());
    }

    /// Version 0.2.129 left the original to the administrators. Turning Resume off again gives it back, and with it
    /// Windows' copy, as they are one file.
    #[test]
    fn an_original_not_given_back_is_given_back() {
        let swap = Swap::new("resume-not-given-back", ORIGINAL);
        assert_eq!(swap.turn_off(), 0);
        open_to_everyone(&swap.files.original);
        // The tests' files belong to the user, not to TrustedInstaller, as Windows' own programs do.
        assert!(swap.files.original_not_given_back());
        assert_eq!(run(&give_back_chain(&swap.files.original, &swap.owners())), 0);
        assert_given_back(&swap, &swap.files.original);
        assert_eq!(read(&swap.files.exe), NOOP_EXE);
        assert_eq!(read(&swap.store), ORIGINAL);
        let windows = ResumeFiles { exe: swap.files.exe.clone(), original: system::system32("cmd.exe"), earlier: None };
        assert!(!windows.original_not_given_back());
        let none = ResumeFiles { exe: swap.files.exe.clone(), original: swap.root.join("missing"), earlier: None };
        assert!(!none.original_not_given_back());
    }

    /// As administrators, the chains may change a file only until it is given back, when they may just read it.
    /// Windows then no longer lets them pass it to TrustedInstaller, so the owner is set before that.
    #[test]
    fn a_file_gets_its_owner_before_the_administrators_lose_their_rights() {
        let chain = AS_ADMINISTRATOR.give_back("\"file\"");
        let at = |part: &str| chain.find(part).unwrap_or_else(|| panic!("{part} in {chain}"));
        assert!(at("/reset") < at("/setowner"), "{chain}");
        assert!(at("/setowner") < at("/grant:r"), "{chain}");
        assert!(at("/setowner") < at("/inheritance:r"), "{chain}");
    }

    #[test]
    fn the_stub_is_checked_by_its_sha256() {
        assert_eq!(stub_sha256().len(), 64);
        assert!(stub_sha256().bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
    }
}
