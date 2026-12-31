//! Preinstalled apps: the ones that come with Windows or a new PC and that hardly anyone uses. Most can be
//! removed for this account without administrator rights. A few, such as Microsoft Edge, only Settings can
//! remove, so for those the app explains where. Windows' ads and Resume are part of Windows, so they are turned
//! off instead, as are the apps that start with Windows, at startup only. Without Game Bar, its links open
//! nothing, so Windows doesn't ask for an app to open them. Services and features of the whole PC that hardly
//! anyone needs are on [`crate::services`]' list, and are offered here too.
//!
//! Windows installs most of these apps in every new account as well. With administrator rights that ends too, and
//! without them the app still goes from this account.
//!
//! Only apps on the list below are ever offered. Everything else, including what Windows itself needs and the
//! everyday apps such as Calculator, Photos or Notepad, is left alone.

use std::collections::BTreeSet;
use std::io::{self, Write as _};
use std::path::PathBuf;

use chrono::NaiveDateTime;
use windows::ApplicationModel::PackageSignatureKind;
use windows::Management::Deployment::{PackageManager, PackageTypes};
use windows::core::{HRESULT, HSTRING};

use crate::changes::{self, Set, Step};
use crate::provisioned::{self, Package};
use crate::services::{self, Part, Start};
use crate::system::{self, Hive};
use crate::{applog, copilot, onedrive, pcinfo, sandbox, startup_apps, tips};

/// An app on the list, by the name of its package.
pub struct Known {
    /// The package's name, or the start of it where it ends in a dot, for a publisher's games.
    pub package: &'static str,
    /// The app's name, or empty to use the name the package gives itself.
    pub name: &'static str,
    /// Why someone might keep it; empty if hardly anyone does. It starts with "Retired" for an app Microsoft gave up,
    /// which the Microsoft Store may no longer have.
    pub note: &'static str,
    /// Whether "Select recommended" picks it: apps Microsoft has retired, trials, games and promotions.
    pub recommended: bool,
}

const fn app(package: &'static str, name: &'static str, note: &'static str, recommended: bool) -> Known {
    Known { package, name, note, recommended }
}

const RETIRED: &str = "Retired by Microsoft.";
const TO_DO: &str = "Keep it if you keep lists in it. Microsoft ends it on June 30, 2027.";
const OFFICE_MOBILE: &str = "Retired. Keep it if you still open documents with it.";
const PLAY: &str = "Keep it if you play it.";

/// AMD's processors with the large cache on only one of their two groups of cores. Their driver learns from
/// Game Bar that a game is running, and keeps it on the cores with the cache. Of the last three, for laptops and
/// company PCs, that isn't known for sure.
const GAME_BAR_PROCESSORS: [&str; 7] = ["7900X3D", "7950X3D", "9900X3D", "9950X3D", "7945HX3D", "9955HX3D", "9965X3D"];

pub const CATALOG: &[Known] = &[
    // Retired, or almost never used.
    app("Microsoft.3DBuilder", "3D Builder", RETIRED, true),
    app("Microsoft.Microsoft3DViewer", "3D Viewer", RETIRED, true),
    app("Microsoft.Print3D", "Print 3D", RETIRED, true),
    app("Microsoft.MSPaint", "Paint 3D", "Retired. It isn't the normal Paint, which stays.", true),
    app("Microsoft.549981C3F5F10", "Cortana", RETIRED, true),
    app("Microsoft.BingNews", "Microsoft News", "", true),
    app("Microsoft.News", "Microsoft News", "", true),
    app("Microsoft.BingFinance", "MSN Money", "", true),
    app("Microsoft.BingSports", "MSN Sports", "", true),
    app("Microsoft.BingTravel", "MSN Travel", RETIRED, true),
    app("Microsoft.BingFoodAndDrink", "MSN Food & Drink", RETIRED, true),
    app("Microsoft.BingHealthAndFitness", "MSN Health & Fitness", RETIRED, true),
    app("Microsoft.Getstarted", "Tips", "", true),
    app("Microsoft.MicrosoftOfficeHub", "Microsoft 365 (Office)", "Only a launcher. Installed Office apps stay.", true),
    app("Microsoft.MicrosoftSolitaireCollection", "Solitaire Collection", "", true),
    app("Microsoft.WindowsFeedbackHub", "Feedback Hub", "", true),
    app("Microsoft.WindowsMaps", "Maps", RETIRED, true),
    app("Microsoft.WindowsCommunicationsApps", "Mail and Calendar", "Retired in favor of the new Outlook.", true),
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
    app("Microsoft.Whiteboard", "Whiteboard", "Retired. Your boards stay on the web and in Teams.", true),
    app("Microsoft.M365Companions", "Microsoft 365 Companions", RETIRED, true),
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
    app("Microsoft.SkypeWiFi", "Skype WiFi", RETIRED, true),
    app("Microsoft.ForzaHorizon3Demo", "Forza Horizon 3 Demo", "", true),
    app("Microsoft.ForzaMotorsport7Demo", "Forza Motorsport 7 Demo", "", true),
    // Left over from Windows 8, on PCs that were upgraded ever since.
    app("Microsoft.BingMaps", "Maps", RETIRED, true),
    app("Microsoft.HelpAndTips", "Help + Tips", RETIRED, true),
    app("Microsoft.MovieMoments", "Movie Moments", RETIRED, true),
    // Trials, promotions and games that come with a new PC.
    app("5A894077.McAfeeSecurity", "McAfee", DEFENDER_AGAIN, true),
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
    app("PricelinePartnerNetwork.", "", "", true),
    app("4AE8B7C2.Booking.comPartnerApp", "Booking.com", "", true),
    app("4AE8B7C2.Booking.comPartnerEdition", "Booking.com", "", true),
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
    app("2703103D.McAfeeCentral", "McAfee Central", "", true),
    app("McAfeeInc.", "", "", true),
    app("C27EB4BA.DropboxOEM", "Dropbox promotion", "", true),
    app("828B5831.", "", "", true),
    app("26720RandomSaladGamesLLC.", "", "", true),
    app("RandomSaladGamesLLC.", "", "", true),
    app("Sidia.LiveWallpaper", "Live Wallpaper", "", true),
    app("41038AXILESOFT.ACGMEDIAPLAYER", "ACG Player", "", true),
    app("AdobeSystemsIncorporated.AdobeRevel", "Adobe Revel", "", true),
    app("MAGIX.MusicMakerJam", "Music Maker Jam", "", true),
    app("CrackleInc.Crackle", "Crackle", "", true),
    app("ESPNInc.WatchESPN", "WatchESPN", "", true),
    app("DailymotionSA.", "", "", true),
    app("FilmOnLiveTVFree.", "", "", true),
    app("Aol.AOLOn", "AOL On", "", true),
    app("7digitalLtd.7digitalMusicStore", "7digital Music Store", "", true),
    app("8tracksradio.8tracksradio", "8tracks radio", "", true),
    app("ChaChaSearch.ChaChaPushNotification", "ChaCha", "", true),
    app("EncyclopaediaBritannica.", "", "", true),
    app("Ebates.EbatesCashBack", "Ebates Cash Back", "", true),
    app("K-NFBReadingTechnologiesI.BookPlace", "Book Place", "", true),
    app("NextIssue.NextIssueMagazine", "Next Issue", "", true),
    app("PublicationsInternational.iCookbookSE", "iCookbook SE", "", true),
    app("MobilesRepublic.NewsRepublic", "News Republic", "", true),
    app("Pinterest.PinItButton", "Pin It Button", "", true),
    app("0D16BB98.Houzz", "Houzz", "", true),
    app("06DAC6F6.StumbleUpon", "StumbleUpon", "", true),
    // What PC makers add to welcome you, register the PC or sell you something. Their tools for drivers,
    // updates, fans or the battery are never offered.
    app("AD2F1837.HPJumpStarts", "HP JumpStarts", "", true),
    app("AD2F1837.HPJumpStart", "HP JumpStarts", "", true),
    app("AD2F1837.HPWelcome", "HP Welcome", "", true),
    app("AD2F1837.HPRegistration", "HP Registration", "", true),
    app("AD2F1837.HPConnectedMusic", "HP Connected Music", "", true),
    app("AD2F1837.HPConnectedPhotopoweredbySnapfish", "HP Connected Photo", "", true),
    app("AD2F1837.GettingStartedwithWindows8", "Getting Started with Windows 8", "", true),
    app("AD2F1837.SavingsCenterFeaturedOffers", "HP Savings Center", "", true),
    app("AD2F1837.HPGames", "HP Games", "", true),
    app("DellInc.PartnerPromo", "Dell Partner Promo", "", true),
    app("DellInc.DellShop", "Dell Shop", "", true),
    app("DellInc.DellProductRegistration", "Dell Product Registration", "", true),
    app("DellInc.DellCustomerConnect", "Dell Customer Connect", "", true),
    app("DellInc.DellGettingStartedwithWindows8", "Getting Started with Windows 8", "", true),
    app("ScreenovateTechnologies.DellMobileConnect", "Dell Mobile Connect", "Retired by Dell.", true),
    app("ScreenovateTechnologies.DellMobileConnectPlus", "Dell Mobile Connect", "Retired by Dell.", true),
    app("ScreenovateTechnologies.AlienwareMobileConnect", "Alienware Mobile Connect", "Retired by Dell.", true),
    app("ScreenovateTechnologies.AlienwareMobileConnectPlus", "Alienware Mobile Connect", "Retired by Dell.", true),
    app("DellInc.DellDigitalDelivery", "Dell Digital Delivery", "Retired by Dell.", true),
    app("DellInc.AlienwareProductRegistration", "Alienware Product Registration", "", true),
    app("DellInc.AlienwareCustomerConnect", "Alienware Customer Connect", "", true),
    app("B9ECED6F.ASUSGIFTBOX", "ASUS GIFTBOX", "", true),
    app("B9ECED6F.ASUSWelcome", "ASUS Welcome", "", true),
    app("B9ECED6F.ASUSProductRegistrationProgram", "ASUS Product Registration", "", true),
    app("B9ECED6F.ASUSTutor", "ASUS Tutor", "", true),
    app("B9ECED6F.ASUSTutorial", "ASUS Tutorial", "", true),
    app("E0469640.LenovoRecommends", "Lenovo Recommends", "", true),
    app("E0469640.YogaPicks", "Yoga Picks", "", true),
    app("GameGeneticsApps.FreeOnlineGamesforLenovo", "Free Online Games for Lenovo", "", true),
    app("AcerIncorporated.AcerRegistration", "Acer Registration", "", true),
    app("SAMSUNGELECTRONICSCO.LTD.SamsungWelcome", "Samsung Welcome", "", true),
    app("LGElectronics.LGEasyGuide2.0", "LG Easy Guide", "", true),
    app("AppUp.IntelAppUpCatalogueAppWorldwideEdition", "Intel AppUp", "", true),
    // Useful to some: offered, but never picked for you.
    app("Microsoft.BingWeather", "Weather", "", false),
    app(
        "Microsoft.BingSearch",
        "Bing Search",
        "Gives search its web results. Where they stay without it, Privacy has a switch for them.",
        false,
    ),
    app("Microsoft.GetHelp", "Get Help", "Some troubleshooting links open it.", false),
    app("Clipchamp.Clipchamp", "Clipchamp", "A video editor.", false),
    app("Microsoft.Copilot", "Copilot (Store app)", "Microsoft's AI assistant.", false),
    app("Microsoft.OutlookForWindows", "Outlook (new)", "Keep it if you read your mail with it.", false),
    app("Microsoft.Todos", "Microsoft To Do", TO_DO, false),
    app("Microsoft.Office.Todo.List", "Microsoft To Do", TO_DO, false),
    app("Microsoft.MicrosoftStickyNotes", "Sticky Notes", "Keep it if you keep notes in it.", false),
    app("Microsoft.Office.OneNote", "OneNote for Windows 10", "Retired. Your notes stay in OneDrive.", false),
    app("Microsoft.Office.Word", "Word Mobile", OFFICE_MOBILE, false),
    app("Microsoft.Office.Excel", "Excel Mobile", OFFICE_MOBILE, false),
    app("Microsoft.Office.PowerPoint", "PowerPoint Mobile", OFFICE_MOBILE, false),
    app("Microsoft.MicrosoftRewards", "Microsoft Rewards", "Keep it if you collect points with it.", false),
    app("Microsoft.MicrosoftMahjong", "Microsoft Mahjong", PLAY, false),
    app("Microsoft.MicrosoftSudoku", "Microsoft Sudoku", PLAY, false),
    app("Microsoft.MicrosoftJigsaw", "Microsoft Jigsaw", PLAY, false),
    app("Microsoft.MicrosoftTreasureHunt", "Microsoft Treasure Hunt", PLAY, false),
    app("Microsoft.MicrosoftJackpot", "Microsoft Jackpot", PLAY, false),
    app("Microsoft.Studios.Wordament", "Wordament", PLAY, false),
    app("Microsoft.WindowsSoundRecorder", "Sound Recorder", "", false),
    app("Microsoft.WindowsAlarms", "Clock", "Alarms, timers and focus sessions.", false),
    app("Microsoft.YourPhone", "Phone Link", "Connects your phone to the PC.", false),
    app(
        "MicrosoftWindows.CrossDevice",
        "Mobile Devices",
        "Shows your phone in File Explorer and lets the PC use its camera.",
        false,
    ),
    app("MicrosoftCorporationII.QuickAssist", "Quick Assist", "Lets someone you trust help you remotely.", false),
    app("MSTeams", "Microsoft Teams", "Keep it if you use Teams for work or school.", false),
    app("Microsoft.PowerAutomateDesktop", "Power Automate", "Keep it if you have automated tasks.", false),
    app(
        "AD2F1837.HPQuickDrop",
        "HP QuickDrop",
        "Keep it if you send files between your phone and this PC with it.",
        false,
    ),
    app("AD2F1837.HPWorkWell", "HP WorkWell", "Keep it if you let it remind you of breaks.", false),
    app("SpotifyAB.SpotifyMusic", "Spotify", "Keep it if you listen with it.", false),
    app("Microsoft.ZuneVideo", "Movies & TV", "Media Player plays videos too.", false),
    app("Microsoft.GamingApp", "Xbox", "Needed for PC Game Pass and some games.", false),
    app("Microsoft.XboxGamingOverlay", "Game Bar", "Records clips and shows performance in games.", false),
    app("Microsoft.XboxGameOverlay", "Game Bar", "Records clips and shows performance in games.", false),
    app("Microsoft.XboxSpeechToTextOverlay", "Xbox speech to text", "Captions for voice chat in games.", false),
    app("Microsoft.Edge.GameAssist", "Edge Game Assist", "A browser on top of games.", false),
    app(
        "MicrosoftCorporationII.MicrosoftFamily",
        "Family",
        "Keep it if you look after a child's account. The Family Safety website does the same.",
        false,
    ),
    app("Microsoft.MicrosoftJournal", "Journal", "Keep it if you write in it with a pen.", false),
    app(
        "MicrosoftCorporationII.Windows365",
        "Windows App",
        "Keep it if you connect to a Cloud PC or a remote PC with it.",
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
    app("Evernote.Evernote", "Evernote", "Keep it if you keep notes in it.", false),
    app("Evernote.Skitch", "Skitch", "Keep it if you mark up pictures with it.", false),
    app("64885BlueEdge.OneCalendar", "One Calendar", "Keep it if your appointments are in it.", false),
    app("AccuWeather.AccuWeatherforWindows8", "AccuWeather", "Keep it if you check the weather with it.", false),
    app(
        "AdobeSystemsIncorporated.AdobeCreativeCloudExpress",
        "Adobe Express",
        "Keep it if you design pictures with it.",
        false,
    ),
    app("BD9B8345.AlbumbySony", "Album by Sony", "Keep it if you look at your photos with it.", false),
    app("BD9B8345.MusicbySony", "Music by Sony", "Keep it if you listen with it.", false),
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

/// The same for a package of this version. The launcher for Office has since become two other apps, under the name its
/// package always had.
fn known_as(package: &str, major: u16) -> Option<&'static Known> {
    static WITH_COPILOT: Known = app(
        copilot::PACKAGE,
        "Microsoft 365 Copilot",
        "Opens Office files, and is Microsoft's AI assistant. Installed Office apps stay.",
        false,
    );
    static COPILOT: Known = app(copilot::PACKAGE, copilot::NAME, copilot::NOTE, false);
    match major {
        0..=18 => known(package),
        _ if !package.eq_ignore_ascii_case(copilot::PACKAGE) => known(package),
        19..=99 => Some(&WITH_COPILOT),
        _ => Some(&COPILOT),
    }
}

/// Whether a PC with this processor needs the app, so that it isn't offered there.
fn is_needed(package: &str, processor: &str) -> bool {
    let needs_it = |word: &str| GAME_BAR_PROCESSORS.iter().any(|name| word.eq_ignore_ascii_case(name));
    is_game_bar(package) && processor.split_whitespace().any(needs_it)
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
    /// Whether Windows installs it in every new account as well.
    spare: bool,
    removal: Removal,
}

/// The entry of the apps Windows only installs in new accounts, under which Ignore sets it aside.
const NEW_ACCOUNTS: &str = "NewAccounts";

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
    /// It belongs to the whole PC, so an administrator turns it off or removes it, with the others chosen.
    Pc(Part),
    /// Its own uninstaller removes it.
    OneDrive,
    /// Its own uninstaller removes it for the whole PC, together with what an administrator does.
    Copilot,
    /// Apps this account doesn't have, but every new one gets, by their families and what they are called.
    NewAccounts { families: Vec<String>, names: Vec<String> },
}

impl App {
    /// The entry for a service or feature of the whole PC.
    pub fn of_part(part: Part) -> App {
        App {
            name: part.name().to_owned(),
            note: part.note().to_owned(),
            recommended: part.recommended(),
            package: part.key().to_owned(),
            merged: Vec::new(),
            spare: false,
            removal: Removal::Pc(part),
        }
    }

    /// The entry for a part as this PC is offered it. `managed` says whether an organization manages the PC, and is
    /// only asked for a part that would matter to one.
    fn offered_part(part: Part, managed: impl FnOnce() -> bool) -> App {
        let mut app = App::of_part(part);
        if part.serves_organization() && managed() {
            app.note.push_str(" Your organization may need it.");
            app.recommended = false;
        }
        app
    }

    /// The entry for OneDrive, where nobody is signed in to it.
    pub fn onedrive() -> App {
        App {
            name: onedrive::NAME.to_owned(),
            note: "Nobody is signed in to it, so it only starts with Windows.".to_owned(),
            recommended: true,
            package: onedrive::NAME.to_owned(),
            merged: Vec::new(),
            spare: false,
            removal: Removal::OneDrive,
        }
    }

    /// The entry for Copilot, where it is a program of its own.
    pub fn copilot() -> App {
        App {
            name: copilot::NAME.to_owned(),
            note: copilot::NOTE.to_owned(),
            recommended: false,
            package: copilot::KEY.to_owned(),
            // Which it was before it became a program, and may have been set aside under.
            merged: vec![copilot::PACKAGE.to_owned()],
            spare: false,
            removal: Removal::Copilot,
        }
    }

    /// The entry for the apps this account doesn't have, but every new one gets.
    fn for_new_accounts(families: Vec<String>, mut names: Vec<String>, recommended: bool) -> App {
        names.sort_by_key(|name| name.to_lowercase());
        // Such as Game Bar's two packages.
        names.dedup();
        let (name, note) = match names.as_slice() {
            [name] => (
                format!("{name} for new accounts"),
                "You don't have it, but Windows installs it in every new account on this PC.".to_owned(),
            ),
            _ => (
                "Apps for new accounts".to_owned(),
                format!(
                    "You don't have them, but Windows installs them in every new account on this PC: {}.",
                    and_list(&names)
                ),
            ),
        };
        App {
            name,
            note,
            recommended,
            package: NEW_ACCOUNTS.to_owned(),
            merged: Vec::new(),
            spare: false,
            removal: Removal::NewAccounts { families, names },
        }
    }

    /// The entry for an installed app of the catalog, which every new account gets too if it is `spare`.
    #[cfg(test)]
    pub fn listed(package: &str, spare: bool) -> App {
        let known = known(package).unwrap();
        App {
            name: known.name.to_owned(),
            note: known.note.to_owned(),
            recommended: known.recommended,
            package: package.to_owned(),
            merged: Vec::new(),
            spare,
            removal: Removal::Packages(Vec::new()),
        }
    }

    /// Whether the app is turned off rather than removed.
    pub fn turns_off(&self) -> bool {
        match self.removal {
            Removal::Packages(_) | Removal::OneDrive | Removal::Copilot | Removal::NewAccounts { .. } => false,
            Removal::TurnOff { .. } => true,
            Removal::Pc(part) => part.turns_off(),
        }
    }

    /// What is turned off instead of removed, for a part of Windows.
    pub fn switch(&self) -> Option<Switch> {
        match self.removal {
            Removal::TurnOff { switch, .. } => Some(switch),
            _ => None,
        }
    }

    /// The part of the whole PC it is, which only an administrator changes.
    pub fn part(&self) -> Option<Part> {
        match self.removal {
            Removal::Pc(part) => Some(part),
            _ => None,
        }
    }

    /// Whether it isn't this account's: a part of the whole PC, a program every account has, or what only new accounts
    /// get.
    pub fn is_for_whole_pc(&self) -> bool {
        matches!(self.removal, Removal::Pc(_) | Removal::Copilot | Removal::NewAccounts { .. })
    }

    /// The apps it stands for that Windows installs in every new account, which an administrator ends.
    pub fn for_new(&self) -> &[String] {
        match &self.removal {
            Removal::NewAccounts { names, .. } => names,
            _ if self.spare => std::slice::from_ref(&self.name),
            _ => &[],
        }
    }

    /// The families of those apps.
    fn families_for_new(&self) -> &[String] {
        match &self.removal {
            Removal::NewAccounts { families, .. } => families,
            Removal::Packages(families) if self.spare => families,
            _ => &[],
        }
    }

    /// Whether it is an app's packages, which are uninstalled.
    pub fn is_package(&self) -> bool {
        matches!(self.removal, Removal::Packages(_))
    }

    /// Whether it is OneDrive, which its own uninstaller removes.
    pub fn is_onedrive(&self) -> bool {
        matches!(self.removal, Removal::OneDrive)
    }

    /// Whether it is the Copilot program, which its own uninstaller removes.
    pub fn is_copilot(&self) -> bool {
        matches!(self.removal, Removal::Copilot)
    }

    /// Whether Microsoft gave the app up, so that the Microsoft Store may no longer have it.
    pub fn is_retired(&self) -> bool {
        self.is_package() && self.note.starts_with("Retired")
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
    /// The features of the whole PC removed that Windows only deletes when it restarts.
    pub pc_leaving: Vec<Part>,
    /// Why Windows couldn't list the apps, if it couldn't. The rest doesn't need that list.
    pub unlisted: Option<String>,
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
            0 if self.unlisted.is_some() => "Nothing else found to remove".to_owned(),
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
            pc_leaving: self.pc_leaving.clone(),
            unlisted: self.unlisted.clone(),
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
    let listed = listed_apps();
    let mut apps = Vec::new();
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
                spare: false,
                removal: Removal::TurnOff {
                    switch,
                    startup: if switch == Switch::Startup { startup.on.clone() } else { Vec::new() },
                },
            }),
            // Windows ads, once off, are gone like a removed app, and so are the parts of the whole PC below.
            Some((false, _)) => resume_off |= switch == Switch::Resume,
            None => {}
        }
    }
    if onedrive::is_removable() {
        apps.push(App::onedrive());
    }
    if copilot::uninstaller().is_some() {
        apps.push(App::copilot());
    }
    let mut pc_leaving = Vec::new();
    for (part, state) in services::scan() {
        match state {
            services::State::On => apps.push(App::offered_part(part, pcinfo::is_managed)),
            services::State::Leaving => pc_leaving.push(part),
        }
    }
    let rest = Scan { apps, guides: guides(), resume_off, startup_off: startup.turned_off, pc_leaving, unlisted: None };
    with_listed(rest, listed)
}

/// The whole scan, from what needs no list of the apps and the apps Windows listed. An error only if there is nothing
/// but that.
fn with_listed(mut scan: Scan, listed: Result<Vec<App>, String>) -> Result<Scan, String> {
    match listed {
        Ok(apps) => scan.apps.extend(apps),
        Err(error) if scan == Scan::default() => return Err(error),
        Err(error) => scan.unlisted = Some(error),
    }
    sort_and_merge(&mut scan.apps);
    Ok(scan)
}

/// The apps installed for this account, and what new accounts get. Without Windows' list of them, neither what is
/// missing here nor whether Game Bar is gone can be told.
fn listed_apps() -> Result<Vec<App>, String> {
    let failed = |reason: &str| format!("Windows couldn't list the apps: {reason}");
    if let Some(reason) = sandbox::pretended("app list") {
        return Err(failed(&reason));
    }
    // Only apps: frameworks, language resources and bundles aren't anything one removes on their own.
    let packages = PackageManager::new()
        .and_then(|manager| {
            manager.FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main)?.First()
        })
        .map_err(|error| failed(&error.message()))?;
    let processor = pcinfo::processor();
    let copilot = copilot::is_installed();
    let mut apps: Vec<App> = Vec::new();
    let mut installed = Vec::new();
    let mut game_bar = false;
    for package in packages {
        let Ok(id) = package.Id() else { continue };
        let Ok(name) = id.Name().map(|name| name.to_string()) else { continue };
        game_bar |= is_game_bar(&name);
        let major = id.Version().map(|version| version.Major).unwrap_or_default();
        let Some(known) = known_as(&name, major) else { continue };
        let Ok(family) = id.FamilyName().map(|name| name.to_string()) else { continue };
        installed.push(family.clone());
        // Parts of Windows are signed by Windows itself and can't be removed for one account. Copilot's program takes
        // its package along.
        if is_needed(&name, &processor)
            || (copilot && known.name == copilot::NAME)
            || package.SignatureKind().is_ok_and(|kind| kind == PackageSignatureKind::System)
        {
            continue;
        }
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
            if own.is_empty() || own.starts_with("ms-resource:") { listed_name(known, &name) } else { own }
        } else {
            known.name.to_owned()
        };
        let (note, recommended) = if known.note == DEFENDER_AGAIN {
            let (note, recommended) = without_scanner(services::start_of("WinDefend"));
            (format!("{note} {ALSO_A_PROGRAM}"), recommended)
        } else {
            (known.note.to_owned(), known.recommended)
        };
        apps.push(App {
            name: display,
            note,
            recommended,
            package: name,
            merged: Vec::new(),
            spare: false,
            removal: Removal::Packages(vec![family]),
        });
    }
    let mut kept = provisioned::list();
    kept.retain(|package| !is_needed(&package.name, &processor) && !(copilot && is_copilots(package)));
    add_new_accounts(&mut apps, kept, &installed);
    // Also for Game Bar removed some other way, or installed again from the Store.
    sync_game_bar_links(game_bar);
    Ok(apps)
}

/// Whether a package Windows keeps for new accounts is the Copilot program's own.
fn is_copilots(package: &Package) -> bool {
    known_as(&package.name, package.major()).is_some_and(|known| known.name == copilot::NAME)
}

/// The name of an app of the list, for a package that doesn't say its own.
fn listed_name(known: &Known, package: &str) -> String {
    if known.name.is_empty() { package[known.package.len()..].to_owned() } else { known.name.to_owned() }
}

fn has_family(families: &[String], family: &str) -> bool {
    families.iter().any(|own| own.eq_ignore_ascii_case(family))
}

/// Marks the apps that Windows installs in new accounts too, and adds one entry for those on the list that this
/// account doesn't have. `kept` is what Windows keeps for them, and `installed` the families this account has.
fn add_new_accounts(apps: &mut Vec<App>, kept: Vec<Package>, installed: &[String]) {
    let (mut families, mut names, mut recommended) = (Vec::new(), Vec::new(), true);
    for package in kept {
        let Some(known) = known_as(&package.name, package.major()) else { continue };
        let name = listed_name(known, &package.name);
        // One package of an app may be here and another only kept, such as Game Bar's two.
        let own = apps.iter_mut().find_map(|app| match &mut app.removal {
            Removal::Packages(own) if app.name == name || has_family(own, &package.family) => {
                Some((own, &mut app.spare))
            }
            _ => None,
        });
        if let Some((own, spare)) = own {
            *spare = true;
            if !has_family(own, &package.family) {
                own.push(package.family);
            }
        } else if !has_family(installed, &package.family) {
            families.push(package.family);
            names.push(name);
            recommended &= known.recommended;
        }
    }
    if !families.is_empty() {
        apps.push(App::for_new_accounts(families, names, recommended));
    }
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
            b.spare |= a.spare;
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
    /// Resume, for this account, as its switch in Settings. The end of the tab turns it on again.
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
                let note = "Ads, tips and suggested apps in Start, Settings, File Explorer, the Share window and on \
                            the lock screen, the games Windows installs by itself, personalized ads and offers, your \
                            language list for websites and your online accounts in search. Turned off for your \
                            account.";
                (on, note.to_owned())
            }),
            Switch::Resume => resume_on().map(|on| {
                let note = "Continues on this PC what you had open on your phone. It is part of Windows, so it is \
                            turned off for your account instead of removed.";
                (on, note.to_owned())
            }),
            Switch::Startup => (!startup_on.is_empty()).then(|| (true, startup_apps::note(startup_on))),
        }
    }

    /// Turns it off, and of the startup apps the ones in `startup`.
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
const PRIVACY: &str = r"Software\Microsoft\Windows\CurrentVersion\Privacy";
/// Where Windows 10 and the first versions of Windows 11 keep the switch for offers and tips, there named Tailored
/// experiences: 1 is on, and on Windows 10 a 2 is too. Later ones keep a 2 there and go by
/// `PersonalizedOffersEnabled`.
const TAILORED: (&str, &str) = (PRIVACY, "TailoredExperiencesWithDiagnosticDataEnabled");
/// What Windows reads the other way round: 1 is off.
const OPT_OUT: u32 = 1;

/// The account's switches for ads, by key, value and the value that turns it off: the ones Win11Debloat turns
/// off for suggestions, the ones that let Windows install the apps it promotes by itself, and the ones under
/// Settings' Privacy & security for recommendations, offers and search. Settings writes the same values.
const ADS: [(&str, &str, u32); 25] = [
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
    // Notices about the account in Start, such as to back up to OneDrive or switch to a Microsoft account. Windows
    // still shows the ones it requires.
    (EXPLORER_ADVANCED, "Start_AccountNotifications", 0),
    // Tips, tricks and suggestions while using Windows.
    (CONTENT_DELIVERY, "SubscribedContent-338389Enabled", 0),
    (CONTENT_DELIVERY, "SoftLandingEnabled", 0),
    // Fun facts, tips and tricks on the lock screen. Its picture stays.
    (CONTENT_DELIVERY, "SubscribedContent-338387Enabled", 0),
    (CONTENT_DELIVERY, "RotatingLockScreenOverlayEnabled", 0),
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
    // The apps Windows promotes among the ones to share something with.
    (r"Software\Microsoft\Windows\CurrentVersion\CDP", "EnablePromotionalAppsForShare", 0),
    // Offers and tips from Microsoft, picked by how the PC is used.
    (PRIVACY, "PersonalizedOffersEnabled", 0),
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
    let on = |(key, value, off): &(&str, &str, u32)| system::reg_dword(Hive::CurrentUser, key, value) != Some(*off);
    Some(tailored() || ADS.iter().any(on) || !tips::on().is_empty())
}

/// Whether the older switch for offers is on.
fn tailored() -> bool {
    is_tailored(system::reg_dword(Hive::CurrentUser, TAILORED.0, TAILORED.1), system::is_windows_10())
}

fn is_tailored(value: Option<u32>, windows_10: bool) -> bool {
    match value {
        None | Some(0) => false,
        Some(1) => true,
        Some(_) => windows_10,
    }
}

/// Turns all of the switches off and the tasks behind the tips, and goes on past one that fails.
fn turn_off_ads() -> io::Result<()> {
    let tasks = tips::on().into_iter().map(|path| Step::Task { path, before: true, after: false });
    let steps: Vec<Step> = ads_off(tailored()).iter().filter_map(Set::step).chain(tasks).collect();
    if steps.is_empty() {
        return Ok(());
    }
    let title = "Turned off Windows ads".to_owned();
    let detail = "Ads, tips and suggested apps in Windows, for your account.".to_owned();
    changes::journal().apply(steps, |_| (title.clone(), detail.clone())).map_err(io::Error::other)
}

/// The values that turn them off, with the older switch only where it is on.
fn ads_off(tailored: bool) -> Vec<Set> {
    let older = tailored.then(|| Set::dword(TAILORED.0, TAILORED.1, 0));
    ADS.map(|(key, value, off)| Set::dword(key, value, off)).into_iter().chain(older).collect()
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
pub fn and_list<S: std::borrow::Borrow<str>>(names: &[S]) -> String {
    match names {
        [] => String::new(),
        [one] => one.borrow().to_owned(),
        [rest @ .., last] => format!("{} and {}", rest.join(", "), last.borrow()),
    }
}

// Resume.

/// Resume, by its key in the list and among the apps set aside with Ignore.
pub const RESUME: &str = "CrossDeviceResume";

const RESUME_EXE: &str = "CrossDeviceResume.exe";
/// The folder of the package CrossDeviceResume.exe is part of, below the Windows folder.
const RESUME_DIR: &str = r"SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy";
/// The switch for it in Settings, for this account.
const RESUME_SETTING: &str = r"Software\Microsoft\Windows\CurrentVersion\CrossDeviceResume\Configuration";
const RESUME_ALLOWED: &str = "IsResumeAllowed";

/// Whether Resume is on for this account: none where Windows doesn't have it. Settings only writes its switch
/// once Resume has started for the account, and until then it is on.
fn resume_on() -> Option<bool> {
    let exe = system::windows_dir().join(RESUME_DIR).join(RESUME_EXE);
    exe.exists().then(|| system::reg_dword(Hive::CurrentUser, RESUME_SETTING, RESUME_ALLOWED) != Some(0))
}

/// Turns Resume on or off for this account, as its switch in Settings does.
fn set_resume(on: bool) -> io::Result<()> {
    let (title, detail) = match on {
        true => ("Turned on Resume", "This PC offers again what you had open on your phone."),
        false => ("Turned off Resume", "This PC no longer offers what you had open on your phone."),
    };
    let set = Set::dword(RESUME_SETTING, RESUME_ALLOWED, u32::from(on));
    changes::all(changes::journal().set(title, detail, &[set]))
}

/// Ends CrossDeviceResume.exe while Resume is off for this account. Windows starts it at every sign-in whatever
/// the switch says, and neither a policy nor a stand-in program stops that: its package runs only the programs
/// its signed catalog lists. So the app ends it whenever it starts, as it does at sign-in.
pub fn end_resume_if_off() {
    if resume_on() == Some(false) {
        end_resume();
    }
}

/// Ends the copy of CrossDeviceResume.exe of this session; copies of others signed in end when they sign out.
fn end_resume() {
    if let Err(error) = system::end_processes(RESUME_EXE) {
        applog::warning("apps", format!("Couldn't end {RESUME_EXE}: {error}"));
    }
}

/// Turns a part of Windows off, and of the startup apps the ones in `startup`. For Resume, it also ends
/// CrossDeviceResume.exe.
fn turn_off(switch: Switch, startup: &[&str]) -> Outcome {
    if let Err(error) = switch.turn_off(startup) {
        applog::warning("apps", format!("Couldn't turn off {}: {error}", switch.name()));
        return Outcome::NotRemoved(format!("Windows couldn't turn it off: {error}"));
    }
    if switch == Switch::Resume {
        end_resume();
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
    /// Removed once the PC restarts, for a feature of Windows.
    RemovedAtRestart,
    /// Gone from this account, but Windows still installs it in new ones, and why.
    RemovedHere(String),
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

/// Remove an app, by the families of its packages, for this account.
fn remove(manager: &PackageManager, app: &App, families: &[String], no_store: bool) -> Outcome {
    if sandbox::on() {
        return Outcome::Removed;
    }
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
    let (mut removed, mut failed) = (false, None);
    for full_name in &full_names {
        match remove_package(manager, full_name) {
            Ok(()) => removed = true,
            Err((PACKAGE_NOT_FOUND, _, _)) => {}
            Err((code, extended, text)) => {
                applog::warning(
                    "apps",
                    format!("Couldn't remove {full_name}: 0x{:08X} {}", code.0 as u32, text.trim()),
                );
                failed.get_or_insert_with(|| reason(code, extended, &text));
            }
        }
    }
    if let Some(reason) = failed {
        if !removed {
            return Outcome::NotRemoved(reason);
        }
        Uninstalled::new(no_store).add(&changes::journal(), &format!("part of {}", app.name));
        return Outcome::NotRemoved(format!("Part of it was removed. {reason}"));
    }
    if is_game_bar(&app.package) {
        sync_game_bar_links(false);
    }
    if removed { Outcome::Removed } else { Outcome::AlreadyGone }
}

/// The apps uninstalled in one go, which are one change. It is written down with the first and grows with each, so
/// that what is gone is on the list even if Update Check ends before the last one.
struct Uninstalled {
    names: Vec<String>,
    entry: Option<u64>,
    /// Whether there is no Microsoft Store to get them back from.
    no_store: bool,
}

impl Uninstalled {
    fn new(no_store: bool) -> Uninstalled {
        Uninstalled { names: Vec::new(), entry: None, no_store }
    }

    fn add(&mut self, journal: &changes::Journal, name: &str) {
        self.names.push(name.to_owned());
        let title = format!("Removed {}", and_list(&self.names));
        if let Some(entry) = self.entry {
            return journal.retitle(entry, &title);
        }
        let lasting = if self.no_store {
            "This PC had no Microsoft Store to install apps again from. What was saved only here is gone."
        } else {
            "What the Microsoft Store still offers can be installed again from there. What was saved only here is gone."
        };
        let written = journal.begin(
            &title,
            "Uninstalled for your account, with what was saved there.",
            Vec::new(),
            Some(lasting),
        );
        match written {
            Ok(entry) => self.entry = Some(entry),
            Err(error) => applog::warning("changes", format!("Couldn't write down {title:?}: {error}")),
        }
    }
}

/// What needs an administrator among the apps chosen, all done in one go: the parts of the whole PC, the apps Windows
/// installs in new accounts, and Copilot.
struct WholePc {
    parts: std::vec::IntoIter<Outcome>,
    /// What happened to each app for new accounts, by its family.
    spare: Vec<(String, Outcome)>,
    /// None if its uninstaller wasn't there to run.
    copilot: Option<Outcome>,
}

impl WholePc {
    fn change(apps: &[App], no_store: bool) -> WholePc {
        let parts: Vec<Part> = apps.iter().filter_map(App::part).collect();
        let families: Vec<String> = apps.iter().flat_map(|app| app.families_for_new().iter().cloned()).collect();
        // Looked up now, as the Store may have brought a newer version of one since the scan.
        let mut spare = if families.is_empty() { Vec::new() } else { provisioned::list() };
        spare.retain(|package| has_family(&families, &package.family));
        let copilot = apps.iter().any(App::is_copilot).then(copilot::uninstaller).flatten();
        let done = services::turn_off(&parts, &spare, copilot.as_ref());
        let mut gone: Vec<String> = Vec::new();
        for (package, outcome) in spare.iter().zip(&done.spare) {
            match outcome {
                Outcome::NotRemoved(reason) => {
                    applog::warning("apps", format!("New accounts still get {}: {reason}", package.family));
                }
                _ => {
                    gone.extend(known_as(&package.name, package.major()).map(|known| listed_name(known, &package.name)))
                }
            }
        }
        if let Some((title, detail, lasting)) = gone_from_new_accounts(gone, no_store) {
            changes::journal().note(&title, &detail, &lasting);
        }
        let has_gone = |outcome: &Outcome| match outcome {
            Outcome::Removed | Outcome::RemovedAtRestart => true,
            // Only files of it are left.
            Outcome::NotRemoved(_) => !copilot::is_installed(),
            _ => false,
        };
        if done.copilot.as_ref().is_some_and(has_gone) {
            copilot::note(no_store);
        }
        WholePc {
            parts: done.parts.into_iter(),
            spare: spare.into_iter().map(|package| package.family).zip(done.spare).collect(),
            copilot: done.copilot,
        }
    }

    /// What happened to the apps of these families for new accounts: the first that didn't go says why.
    fn for_new(&self, families: &[String]) -> Outcome {
        let mut all = Outcome::AlreadyGone;
        for (_, outcome) in self.spare.iter().filter(|(family, _)| has_family(families, family)) {
            all = outcome.clone();
            if matches!(all, Outcome::NotRemoved(_)) {
                break;
            }
        }
        all
    }
}

/// The title, the detail and the way back of the entry in the list of changes, for the apps that new accounts no longer
/// get.
fn gone_from_new_accounts(mut names: Vec<String>, no_store: bool) -> Option<(String, String, String)> {
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    let them = if names.len() == 1 { "it" } else { "them" };
    let title = match names.len() {
        0 => return None,
        1..=3 => format!("Removed {} for new accounts", and_list(&names)),
        count => format!("Removed {count} apps for new accounts"),
    };
    let lasting = if no_store {
        format!("This PC had no Microsoft Store to install {them} again from.")
    } else {
        format!("Any account can still install {them} from the Microsoft Store for as long as it offers {them}.")
    };
    Some((title, format!("Windows no longer installs {} in new accounts on this PC.", and_list(&names)), lasting))
}

/// Remove the apps one after another, telling `progress` which one is next, and add what happened to the log each time.
/// All that needs an administrator goes at the first app that does, so Windows asks only once. `no_store` is whether
/// there is no Microsoft Store to get them back from.
pub fn remove_all(apps: &[App], no_store: bool, progress: impl Fn(usize)) -> Vec<Outcome> {
    let manager = PackageManager::new()
        .map_err(|error| format!("Windows couldn't start removing apps. (error 0x{:08X})", error.code().0 as u32));
    let mut pc: Option<WholePc> = None;
    let change_pc = || WholePc::change(apps, no_store);
    let mut uninstalled = Uninstalled::new(no_store);
    let mut outcomes = Vec::new();
    start_log(&log_heading(chrono::Local::now().naive_local(), apps.len()));
    for (index, app) in apps.iter().enumerate() {
        progress(index);
        let outcome = match (&manager, &app.removal) {
            // Parts of Windows are turned off without the package manager.
            (_, Removal::TurnOff { switch, startup }) => turn_off(*switch, startup),
            (_, Removal::Pc(_)) => pc
                .get_or_insert_with(change_pc)
                .parts
                .next()
                .unwrap_or_else(|| Outcome::NotRemoved("Windows stopped before it got to it.".to_owned())),
            (_, Removal::OneDrive) => onedrive::remove(),
            (_, Removal::Copilot) => {
                pc.get_or_insert_with(change_pc).copilot.clone().unwrap_or_else(copilot::without_uninstaller)
            }
            (_, Removal::NewAccounts { families, .. }) => pc.get_or_insert_with(change_pc).for_new(families),
            (Ok(manager), Removal::Packages(families)) => {
                let for_new = app.spare.then(|| pc.get_or_insert_with(change_pc).for_new(families));
                let here = remove(manager, app, families, no_store);
                if here == Outcome::Removed {
                    uninstalled.add(&changes::journal(), &app.name);
                }
                with_new_accounts(here, for_new)
            }
            (Err(reason), Removal::Packages(_)) => Outcome::NotRemoved(reason.clone()),
        };
        write_log(&log_line(app, &outcome));
        outcomes.push(outcome);
    }
    write_log(&log_count(&outcomes));
    outcomes
}

/// What happened to an app, from what happened to it in this account and, if Windows kept it for them, for new ones.
fn with_new_accounts(here: Outcome, for_new: Option<Outcome>) -> Outcome {
    match (here, for_new) {
        (Outcome::Removed | Outcome::AlreadyGone, Some(Outcome::NotRemoved(reason))) => Outcome::RemovedHere(reason),
        (here, _) => here,
    }
}

/// Why something didn't work, if a single sentence says it for all of it, or else where to read it. A sentence with
/// "it" is about one app.
fn why<'a>(reasons: impl Iterator<Item = &'a str>) -> &'a str {
    let reasons: Vec<&str> = reasons.collect();
    let about_one =
        |reason: &str| reason.split(|c: char| !c.is_alphabetic()).any(|word| word.eq_ignore_ascii_case("it"));
    match reasons.as_slice() {
        [reason] => reason,
        [reason, others @ ..] if !about_one(reason) && others.iter().all(|other| other == reason) => reason,
        _ => "The log says why.",
    }
}

/// What the removal said, for the window, such as "Removed 2 apps.". `names` are the apps' names, in the order of
/// `outcomes`.
pub fn result_text(names: &[String], outcomes: &[Outcome]) -> String {
    let named = |which: fn(&Outcome) -> bool| -> Vec<&str> {
        names.iter().zip(outcomes).filter(|(_, outcome)| which(outcome)).map(|(name, _)| name.as_str()).collect()
    };
    // Parts of Windows are turned off instead.
    let turned_off = named(|outcome| *outcome == Outcome::TurnedOff);
    let failed = named(|outcome| matches!(outcome, Outcome::NotRemoved(_)));
    let kept = named(|outcome| matches!(outcome, Outcome::RemovedHere(_)));
    let some_of = |names: &[&str]| if names.len() <= 3 { and_list(names) } else { format!("{} of them", names.len()) };
    let removed = match outcomes.len() - turned_off.len() - failed.len() {
        0 => None,
        1 => Some("Removed 1 app".to_owned()),
        count => Some(format!("Removed {count} apps")),
    };
    let mut sentences = Vec::new();
    match removed {
        Some(removed) if turned_off.is_empty() => sentences.push(format!("{removed}.")),
        Some(removed) => sentences.push(format!("{removed} and turned off {}.", and_list(&turned_off))),
        None if turned_off.is_empty() => {}
        None => sentences.push(format!("Turned off {}.", and_list(&turned_off))),
    }
    if !failed.is_empty() {
        let why = why(outcomes.iter().filter_map(|outcome| match outcome {
            Outcome::NotRemoved(reason) => Some(reason.as_str()),
            _ => None,
        }));
        sentences.push(format!("That didn't work for {}. {why}", some_of(&failed)));
    }
    if !kept.is_empty() {
        let why = why(outcomes.iter().filter_map(|outcome| match outcome {
            Outcome::RemovedHere(reason) => Some(reason.as_str()),
            _ => None,
        }));
        sentences.push(format!("Windows still installs {} in new accounts. {why}", some_of(&kept)));
    }
    if outcomes.contains(&Outcome::RemovedAtRestart) {
        sentences.push("Restart the PC to finish.".to_owned());
    }
    sentences.join(" ")
}

// The log.

/// Where the removals are written down: removed-apps.log beside the checklist.
pub fn log_path() -> PathBuf {
    crate::state::data_file().with_file_name("removed-apps.log")
}

const LOG_LIMIT: u64 = 256 * 1024;

// The log keeps a heading for each removal, a line per app and a count.

fn log_heading(when: NaiveDateTime, apps: usize) -> String {
    let apps = if apps == 1 { "1 app".to_owned() } else { format!("{apps} apps") };
    format!("=== {} · removing {apps} ===\n", when.format("%Y-%m-%d %H:%M"))
}

fn log_line(app: &App, outcome: &Outcome) -> String {
    let (label, reason) = match outcome {
        Outcome::Removed => ("Removed", String::new()),
        Outcome::AlreadyGone => ("Already gone", String::new()),
        Outcome::TurnedOff => ("Turned off", String::new()),
        Outcome::RemovedAtRestart => ("At restart", String::new()),
        Outcome::RemovedHere(reason) => ("Removed", format!(", but not for new accounts: {reason}")),
        Outcome::NotRemoved(reason) => ("Not removed", format!(": {reason}")),
    };
    format!("{label:<13}{} ({}){reason}\n", app.name, app.package)
}

fn log_count(outcomes: &[Outcome]) -> String {
    let failed = outcomes.iter().filter(|outcome| matches!(outcome, Outcome::NotRemoved(_))).count();
    format!("{} removed, {failed} not removed\n\n", outcomes.len() - failed)
}

/// Writes the heading, in a new file once the old one is long.
fn start_log(heading: &str) {
    let path = log_path();
    if !cfg!(test) && std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > LOG_LIMIT) {
        let _ = std::fs::rename(&path, path.with_file_name("removed-apps.log.1"));
    }
    write_log(heading);
}

fn write_log(text: &str) {
    if cfg!(test) {
        return;
    }
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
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

/// The region the PC was set up for, which decides whether Edge can be uninstalled and search goes by its own switch for
/// web results; changing the region afterwards doesn't. Falls back on the region chosen in Settings.
pub fn device_region() -> Option<String> {
    let key = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Control Panel\DeviceRegion";
    system::reg_dword(Hive::LocalMachine, key, "DeviceRegion")
        .and_then(|id| region_code(id as i32))
        .or_else(|| system::reg_string(Hive::CurrentUser, r"Control Panel\International\Geo", "Name"))
}

/// How to remove an app in Settings, whose page for it has another name on Windows 10, and no three dots.
fn steps(name: &str, windows_10: bool) -> String {
    if windows_10 {
        format!("Open Apps & features, select {name} in the list and then Uninstall.")
    } else {
        format!("Open Installed apps, find {name}, select the three dots (…) next to it and then Uninstall.")
    }
}

const DEFENDER_AGAIN: &str = "Microsoft Defender protects the PC again once it is gone. Keep it if you pay for it.";
const DEFENDER_OFF: &str = "Microsoft Defender isn't on, so nothing would protect this PC without it.";
const ALSO_A_PROGRAM: &str = "If McAfee is also listed under Remove in Settings, remove it there too.";
const NO_FIXES: &str = "It gets no more security updates.";
const OLD_JAVA: &str = "An old version without security updates. Keep it only if an old program needs it.";
const ONLY_UPGRADES: &str = "It only upgrades Windows. Windows Update does that too.";
const FOR_INTERNET_EXPLORER: &str = "Only for Internet Explorer, which Microsoft has retired.";
const ONLY_MANUALS: &str = "Only the manuals, which are on the maker's website too.";
const UNWANTED: &str = "Malwarebytes lists it as unwanted software.";

/// Desktop programs hardly anyone needs, by the start of their name in the list of installed programs, and why.
/// The first that fits counts.
const PROGRAMS: &[(&str, &str)] = &[
    // Trials and what PC makers add.
    ("McAfee Security Scan", "It only checks now and then and doesn't protect the PC."),
    ("WebAdvisor by McAfee", "An add-on for the browser."),
    ("McAfee", DEFENDER_AGAIN),
    ("Norton", DEFENDER_AGAIN),
    ("WildTangent", ""),
    ("Dropbox Promotion", ""),
    ("ExpressVPN", "Keep it if you pay for it."),
    ("CyberLink", "Keep it if you bought it or play discs with it."),
    ("WPS Office", "Keep it if you write your documents with it."),
    ("Adobe Creative Cloud All Apps 2-month membership", "Only an offer."),
    ("Lenovo Now", ""),
    ("Lenovo Subscription Marketplace", ""),
    ("Lenovo User Guide", ONLY_MANUALS),
    ("Acer Jumpstart", ""),
    ("Acer Product Registration", ""),
    ("HP Documentation", ONLY_MANUALS),
    // What Windows leaves behind.
    (HEALTH_CHECK, "It only checks whether the PC can run Windows 11."),
    ("Windows 10 Update Assistant", ONLY_UPGRADES),
    ("Windows 11 Installation Assistant", ONLY_UPGRADES),
    ("Teams Machine-Wide Installer", "It puts the retired classic Teams back for everyone who signs in."),
    // Retired, some of it years ago.
    ("Adobe Flash Player", NO_FIXES),
    ("Adobe Shockwave Player", NO_FIXES),
    ("Microsoft Silverlight", NO_FIXES),
    ("QuickTime", NO_FIXES),
    ("Java 7 Update", OLD_JAVA),
    ("Java(TM) 7", OLD_JAVA),
    ("Java(TM) 6", OLD_JAVA),
    ("Java(TM) SE Runtime Environment 6", OLD_JAVA),
    ("J2SE Runtime Environment", OLD_JAVA),
    // Skype for Business and Skype Meetings are something else.
    ("Skype version", RETIRED),
    ("Skype\u{2122}", RETIRED),
    ("Skype Click to Call", RETIRED),
    ("Windows Live Essentials", "Retired. Keep it if you still use Movie Maker or Photo Gallery."),
    ("Windows Essentials 2012", "Retired. Keep it if you still use Movie Maker or Photo Gallery."),
    ("Intel Unison", "Retired by Intel. Phone Link connects a phone too."),
    ("Pando Media Booster", "It came with online games. Its maker shut down in 2013."),
    ("Google Toolbar", FOR_INTERNET_EXPLORER),
    ("Bing Bar", FOR_INTERNET_EXPLORER),
    ("Yahoo! Toolbar", FOR_INTERNET_EXPLORER),
    ("Ask Toolbar", FOR_INTERNET_EXPLORER),
    // Comes along with other downloads.
    ("OneLaunch", UNWANTED),
    ("Wave Browser", UNWANTED),
    ("WaveBrowser", UNWANTED),
    ("Web Companion", UNWANTED),
    ("Segurazo", UNWANTED),
    ("ByteFence", UNWANTED),
    ("Reimage", UNWANTED),
    ("Restoro", UNWANTED),
    ("MyPC Backup", UNWANTED),
    ("PC Accelerate Pro", UNWANTED),
    ("PC Optimizer Pro", UNWANTED),
    ("DriverUpdate", UNWANTED),
    ("WinZip Driver Updater", UNWANTED),
];

/// What to say about removing another virus scanner, and whether to recommend it. Microsoft Defender takes over by
/// itself, unless it was turned off. While the other one is there, its service only waits to be started.
fn without_scanner(defender: Option<Start>) -> (&'static str, bool) {
    match defender {
        None | Some(Start::Disabled) => (DEFENDER_OFF, false),
        Some(_) => (DEFENDER_AGAIN, true),
    }
}

const HEALTH_CHECK: &str = "Windows PC Health Check";

/// Why an installed program is hardly needed, if it is one of those. The name has to go on with a new word, so
/// that a program whose name only begins with the same letters isn't meant. On Windows 10, the check for Windows 11
/// is still of use.
fn program_note(name: &str, windows_10: bool) -> Option<&'static str> {
    PROGRAMS
        .iter()
        .filter(|(start, _)| !windows_10 || *start != HEALTH_CHECK)
        .find(|(start, _)| {
            name.get(..start.len()).is_some_and(|begin| begin.eq_ignore_ascii_case(start))
                && !name[start.len()..].starts_with(char::is_alphanumeric)
        })
        .map(|(_, note)| *note)
}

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

/// The apps on the PC that only Settings can remove: Edge where Windows allows it, OneDrive while it is in use or
/// installed for the whole PC, Copilot if its uninstaller isn't the usual one, and the desktop programs hardly anyone
/// needs.
pub fn guides() -> Vec<Guide> {
    let mut guides = Vec::new();
    let windows_10 = system::is_windows_10();
    let edge = [(Hive::LocalMachine, UNINSTALL_32), (Hive::LocalMachine, UNINSTALL), (Hive::CurrentUser, UNINSTALL)]
        .iter()
        .any(|(hive, key)| system::reg_key_exists(*hive, &format!(r"{key}\Microsoft Edge")));
    if edge && device_region().is_none_or(|region| in_eea(&region)) {
        guides.push(Guide {
            name: "Microsoft Edge".to_owned(),
            steps: format!(
                "Install another browser first and make it your default. Then {}",
                lowercase_first(&steps("Microsoft Edge", windows_10))
            ),
            note: "Windows only offers this in the European Economic Area. Apps that show web pages keep working.",
        });
    }
    let onedrive =
        [(Hive::CurrentUser, UNINSTALL), (Hive::LocalMachine, UNINSTALL), (Hive::LocalMachine, UNINSTALL_32)]
            .iter()
            .any(|(hive, key)| system::reg_key_exists(*hive, &format!(r"{key}\OneDriveSetup.exe")));
    if onedrive && !onedrive::is_removable() {
        guides.push(Guide {
            name: onedrive::NAME.to_owned(),
            steps: steps(onedrive::NAME, windows_10),
            note: "Files that are only online then aren't on this PC, but they stay safe on onedrive.com.",
        });
    }
    if copilot::is_installed() && copilot::is_listed() && copilot::uninstaller().is_none() {
        guides.push(Guide {
            name: copilot::NAME.to_owned(),
            steps: steps(copilot::NAME, windows_10),
            note: copilot::NOTE,
        });
    }
    for name in installed_names() {
        if let Some(mut note) = program_note(&name, windows_10) {
            if note == DEFENDER_AGAIN {
                (note, _) = without_scanner(services::start_of("WinDefend"));
            }
            guides.push(Guide { steps: steps(&name, windows_10), name, note });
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

    #[test]
    fn a_virus_scanner_is_only_recommended_to_go_where_defender_takes_over() {
        for start in [Start::Auto, Start::DelayedAuto, Start::Manual] {
            assert_eq!(without_scanner(Some(start)), (DEFENDER_AGAIN, true));
        }
        for start in [Some(Start::Disabled), None] {
            assert_eq!(without_scanner(start), (DEFENDER_OFF, false));
        }
    }

    #[test]
    fn the_steps_name_what_this_windows_has() {
        assert_eq!(steps("Skype", true), "Open Apps & features, select Skype in the list and then Uninstall.");
        let steps = steps("Skype", false);
        assert_eq!(steps, "Open Installed apps, find Skype, select the three dots (…) next to it and then Uninstall.");
    }

    fn app(name: &str, package: &str) -> App {
        App {
            name: name.to_owned(),
            note: String::new(),
            recommended: true,
            package: package.to_owned(),
            merged: Vec::new(),
            spare: false,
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
            "AD2F1837.HPPowerManager",
            "B9ECED6F.ASUSPCAssistant",
            "B9ECED6F.ArmouryCrate",
            "DellInc.DellSupportAssistforPCs",
            "DellInc.DellCommandUpdate",
            "Microsoft.Office.Desktop",
            "Microsoft.Office.Desktop.Word",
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
        assert!(known("PricelinePartnerNetwork.Booking.comUSABigsavingson").is_some_and(|known| known.recommended));
        // Dell gave its PCs and those of Alienware the same app under two names.
        for (package, name) in [
            ("ScreenovateTechnologies.DellMobileConnectPlus", "Dell Mobile Connect"),
            ("ScreenovateTechnologies.AlienwareMobileConnect", "Alienware Mobile Connect"),
            ("ScreenovateTechnologies.AlienwareMobileConnectPlus", "Alienware Mobile Connect"),
        ] {
            assert!(known(package).is_some_and(|known| known.name == name && known.recommended), "{package}");
        }
        // Both packages of Widgets go together, as one app that is picked for you.
        for package in ["MicrosoftWindows.Client.WebExperience", "Microsoft.StartExperiencesApp"] {
            assert!(known(package).is_some_and(|known| known.name == "Widgets" && known.recommended), "{package}");
        }
    }

    #[test]
    fn programs_are_found_by_the_start_of_their_name() {
        for (name, note) in [
            ("McAfee LiveSafe", DEFENDER_AGAIN),
            ("McAfee\u{ae} Total Protection", DEFENDER_AGAIN),
            ("McAfee Security Scan Plus", "It only checks now and then and doesn't protect the PC."),
            ("Dropbox promotion", ""),
            ("Adobe Flash Player 32 NPAPI", NO_FIXES),
            ("QuickTime 7", NO_FIXES),
            ("Java 7 Update 80 (64-bit)", OLD_JAVA),
            ("Java(TM) 6 Update 45", OLD_JAVA),
            ("Skype version 8.150", RETIRED),
            ("Skype\u{2122} 7.41", RETIRED),
            ("Google Toolbar for Internet Explorer", FOR_INTERNET_EXPLORER),
            ("OneLaunch", UNWANTED),
            ("DriverUpdate", UNWANTED),
        ] {
            assert_eq!(program_note(name, false), Some(note), "{name}");
            assert_eq!(program_note(name, true), Some(note), "{name} on Windows 10");
        }
        assert!(program_note(HEALTH_CHECK, false).is_some());
        assert_eq!(program_note(HEALTH_CHECK, true), None);
    }

    #[test]
    fn programs_that_only_sound_alike_are_never_offered() {
        for name in [
            "Skype for Business Basic 2016",
            "Skype Meetings App",
            "Java 8 Update 431",
            "Java 17",
            "Java(TM) SE Development Kit 17",
            "Adobe Acrobat (64-bit)",
            "Adobe Creative Cloud",
            "DriverUpdater",
            "Windows Essentials Codec Pack",
            "Windows Live ID Sign-in Assistant",
            "Lenovo Vantage Service",
            "HP Support Assistant",
            "Dropbox",
            "Java 7",
            "",
        ] {
            assert_eq!(program_note(name, false), None, "{name}");
        }
    }

    #[test]
    fn a_more_exact_program_name_comes_before_the_shorter_one() {
        // Otherwise the shorter one would always win.
        for (index, (start, _)) in PROGRAMS.iter().enumerate() {
            assert!(!start.is_empty());
            let start = start.to_lowercase();
            for (earlier, _) in &PROGRAMS[..index] {
                assert!(!start.starts_with(&earlier.to_lowercase()), "{start} is never reached, because of {earlier}");
            }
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
    fn game_bar_is_only_offered_when_the_processor_can_do_without_it() {
        for processor in [
            "AMD Ryzen 9 7950X3D 16-Core Processor",
            "AMD Ryzen 9 9955HX3D 16-Core Processor",
            "AMD Ryzen 9 PRO 9965X3D 16-Core Processor",
        ] {
            assert_eq!(GAME_BAR_PACKAGES.map(|package| is_needed(package, processor)), [true; 2], "{processor}");
            assert!(!is_needed("Microsoft.GamingApp", processor));
        }
        // Every core of a 7800X3D and a 9950X3D2 has the large cache.
        for processor in [
            "AMD Ryzen 7 7800X3D 8-Core Processor",
            "AMD Ryzen 9 9950X3D2 Dual Edition 16-Core Processor",
            "AMD Ryzen 7 PRO 9755X3D 8-Core Processor",
            "12th Gen Intel(R) Core(TM) i7-12700K",
            "",
        ] {
            assert_eq!(GAME_BAR_PACKAGES.map(|package| is_needed(package, processor)), [false; 2], "{processor}");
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
    fn the_launcher_for_office_is_told_from_what_it_became() {
        let named = |major: u16| known_as(copilot::PACKAGE, major).map(|known| (known.name, known.recommended));
        for major in [0, 16, 18] {
            assert_eq!(named(major), Some(("Microsoft 365 (Office)", true)), "{major}");
        }
        assert_eq!(named(19), Some(("Microsoft 365 Copilot", false)));
        for major in [159, 2026] {
            assert_eq!(named(major), Some((copilot::NAME, false)), "{major}");
        }
        // No other app goes by its version.
        for major in [1, 19, 2026] {
            assert_eq!(known_as("Microsoft.BingWeather", major).map(|known| known.name), Some("Weather"));
            assert!(known_as("Microsoft.WindowsCalculator", major).is_none());
        }

        // Neither do the copies for new accounts all have the same name.
        let kept = |version: &str| provisioned::tests::package_of(copilot::PACKAGE, version);
        assert!(is_copilots(&kept("2026.1209.2116.0")) && !is_copilots(&kept("18.1903.1152.0")));
        assert!(!is_copilots(&provisioned::tests::package_of("Microsoft.BingWeather", "2026.1.0.0")));
        let mut apps = Vec::new();
        add_new_accounts(&mut apps, vec![kept("19.2611.52011.0")], &[]);
        assert_eq!(apps[0].name, "Microsoft 365 Copilot for new accounts");
    }

    #[test]
    fn copilot_and_the_app_from_the_store_stay_two() {
        // Each is removed in its own way.
        let mut apps = vec![App::copilot(), App::listed("Microsoft.Copilot", false)];
        sort_and_merge(&mut apps);
        assert_eq!(apps.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(), ["Copilot", "Copilot (Store app)"]);
        assert!(apps[0].is_copilot() && apps[0].is_for_whole_pc() && !apps[0].is_package() && !apps[0].turns_off());
        // What Ignore goes by is no package's name.
        assert!(known(&apps[0].package).is_none());
    }

    #[test]
    fn apps_for_new_accounts_go_with_the_app_or_have_an_entry_of_their_own() {
        let kept = |names: &[&str]| names.iter().map(|name| provisioned::tests::package(name)).collect::<Vec<_>>();
        let family = |name: &str| provisioned::tests::package(name).family;
        let here =
            |package: &str| App { removal: Removal::Packages(vec![family(package)]), ..App::listed(package, false) };
        let (clock, weather) = ("Microsoft.WindowsAlarms", "Microsoft.BingWeather");
        let (game_bar, game_bar_old) = (GAME_BAR_PACKAGES[0], GAME_BAR_PACKAGES[1]);

        // Calculator isn't on the list, so nothing is offered for it.
        let mut apps = vec![here(clock), here(weather)];
        add_new_accounts(&mut apps, kept(&[clock, "Microsoft.WindowsCalculator"]), &[family(clock), family(weather)]);
        assert_eq!(apps, [App { spare: true, ..here(clock) }, here(weather)]);
        assert_eq!((apps[0].for_new(), apps[0].families_for_new()), (&["Clock".to_owned()][..], &[family(clock)][..]));
        assert!(apps[1].for_new().is_empty() && apps[1].families_for_new().is_empty());

        // Both packages of an app are one name, and what is recommended stays so only among its like.
        let mut apps = Vec::new();
        add_new_accounts(&mut apps, kept(&[game_bar, game_bar_old]), &[]);
        assert_eq!(apps.len(), 1);
        assert_eq!((apps[0].name.as_str(), apps[0].recommended), ("Game Bar for new accounts", false));
        assert!(apps[0].is_for_whole_pc() && apps[0].part().is_none() && !apps[0].is_package() && !apps[0].turns_off());
        assert_eq!(apps[0].families_for_new(), [family(game_bar), family(game_bar_old)]);
        let mut apps = Vec::new();
        add_new_accounts(&mut apps, kept(&[weather, game_bar, clock]), &[]);
        assert_eq!(apps[0].name, "Apps for new accounts");
        assert!(
            apps[0].note.ends_with("in every new account on this PC: Clock, Game Bar and Weather."),
            "{}",
            apps[0].note
        );

        // One package here and the other only kept are still one app.
        let mut apps = vec![here(game_bar_old)];
        add_new_accounts(&mut apps, kept(&[game_bar]), &[family(game_bar_old)]);
        assert_eq!((apps.len(), apps[0].spare), (1, true));
        assert_eq!(apps[0].families_for_new(), [family(game_bar_old), family(game_bar)]);

        // What this account has as a part of Windows isn't offered, so neither is it for new accounts.
        let mut apps = Vec::new();
        add_new_accounts(&mut apps, kept(&[clock]), &[family(clock).to_uppercase()]);
        assert!(apps.is_empty());
    }

    #[test]
    fn new_accounts_say_what_didnt_go_for_them() {
        let kept = || Outcome::NotRemoved("No rights.".to_owned());
        let family = |name: &str| vec![name.to_owned()];
        let pc = WholePc {
            parts: Vec::new().into_iter(),
            spare: vec![
                ("a".to_owned(), Outcome::Removed),
                ("b".to_owned(), kept()),
                ("c".to_owned(), Outcome::Removed),
            ],
            copilot: None,
        };
        assert_eq!(pc.for_new(&family("A")), Outcome::Removed);
        assert_eq!(pc.for_new(&["a", "b", "c"].map(str::to_owned)), kept());
        assert_eq!(pc.for_new(&family("d")), Outcome::AlreadyGone);

        let here = Outcome::RemovedHere("No rights.".to_owned());
        assert_eq!(with_new_accounts(Outcome::Removed, Some(kept())), here);
        assert_eq!(with_new_accounts(Outcome::AlreadyGone, Some(kept())), here);
        assert_eq!(with_new_accounts(Outcome::Removed, Some(Outcome::Removed)), Outcome::Removed);
        assert_eq!(with_new_accounts(Outcome::Removed, None), Outcome::Removed);
        let open = Outcome::NotRemoved("It is open.".to_owned());
        assert_eq!(with_new_accounts(open.clone(), Some(kept())), open);
        assert_eq!(
            log_line(&app("Clock", "Microsoft.WindowsAlarms"), &here),
            "Removed      Clock (Microsoft.WindowsAlarms), but not for new accounts: No rights.\n"
        );
        assert_eq!(
            result_text(&["Clock".to_owned(), "Tips".to_owned()], &[here, Outcome::Removed]),
            "Removed 2 apps. Windows still installs Clock in new accounts. No rights."
        );
    }

    #[test]
    fn the_list_of_changes_names_what_new_accounts_no_longer_get() {
        let entry_of = |names: &[&str], no_store| {
            gone_from_new_accounts(names.iter().map(|name| (*name).to_owned()).collect(), no_store)
        };
        let entry = |names: &[&str]| entry_of(names, false);
        assert_eq!(entry(&[]), None);
        let (title, detail, lasting) = entry(&["Game Bar", "Game Bar"]).unwrap();
        assert_eq!(title, "Removed Game Bar for new accounts");
        assert_eq!(detail, "Windows no longer installs Game Bar in new accounts on this PC.");
        assert!(lasting.starts_with("Any account can still install it from"), "{lasting}");
        let (_, _, lasting) = entry_of(&["Game Bar"], true).unwrap();
        assert_eq!(lasting, "This PC had no Microsoft Store to install it again from.");
        let (title, detail, _) = entry(&["Tips", "Clock", "News", "Maps"]).unwrap();
        assert_eq!(title, "Removed 4 apps for new accounts");
        assert!(detail.contains("Clock, Maps, News and Tips"), "{detail}");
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
        let lines: String = apps.iter().zip(&outcomes).map(|(app, outcome)| log_line(app, outcome)).collect();
        assert_eq!(
            log_heading(when, apps.len()) + &lines + &log_count(&outcomes),
            "=== 2026-11-08 10:21 · removing 3 apps ===\n\
             Removed      Microsoft News (Microsoft.BingNews)\n\
             Already gone Tips (Microsoft.Getstarted)\n\
             Not removed  Solitaire Collection (Microsoft.MicrosoftSolitaireCollection): It is open. Close it and try again. (error 0x80073D02)\n\
             2 removed, 1 not removed\n\n"
        );
    }

    #[test]
    fn each_app_is_written_down_as_soon_as_it_is_gone() {
        let folder = crate::state::tests::temp_dir("apps-uninstalled");
        let journal = changes::Journal(folder.join("changes.json"));
        let mut uninstalled = Uninstalled::new(false);
        for (name, title) in [
            ("Weather", "Removed Weather"),
            ("Clock", "Removed Weather and Clock"),
            ("Tips", "Removed Weather, Clock and Tips"),
        ] {
            uninstalled.add(&journal, name);
            let changes = journal.list().unwrap();
            assert_eq!(changes.len(), 1, "one change for all of them");
            assert_eq!(changes[0].title, title);
        }
    }

    #[test]
    fn the_list_of_changes_names_the_store_only_where_there_is_one() {
        for (no_store, back) in [
            (false, "What the Microsoft Store still offers can be installed again from there."),
            (true, "This PC had no Microsoft Store to install apps again from."),
        ] {
            let folder = crate::state::tests::temp_dir(&format!("apps-way-back-{no_store}"));
            let journal = changes::Journal(folder.join("changes.json"));
            Uninstalled::new(no_store).add(&journal, "Weather");
            let expected = format!("{back} What was saved only here is gone.");
            assert_eq!(journal.list().unwrap()[0].lasting.as_deref(), Some(expected.as_str()));
        }
    }

    #[test]
    fn apps_microsoft_gave_up_are_known_as_retired() {
        let listed = App::listed;
        for package in [
            "Microsoft.MSPaint",
            "Microsoft.Microsoft3DViewer",
            "Microsoft.XboxApp",
            "Microsoft.Wallet",
            "Microsoft.Whiteboard",
            "Microsoft.Office.Word",
        ] {
            assert!(listed(package, false).is_retired(), "{package}");
        }
        assert!(!listed("Microsoft.BingWeather", false).is_retired());
    }

    #[test]
    fn the_result_says_how_many_went() {
        let failed = || Outcome::NotRemoved("It is open.".to_owned());
        let result = |pairs: &[(&str, Outcome)]| {
            let names: Vec<String> = pairs.iter().map(|(name, _)| (*name).to_owned()).collect();
            let outcomes: Vec<Outcome> = pairs.iter().map(|(_, outcome)| outcome.clone()).collect();
            result_text(&names, &outcomes)
        };
        assert_eq!(result(&[("Tips", Outcome::Removed), ("Maps", Outcome::AlreadyGone)]), "Removed 2 apps.");
        assert_eq!(result(&[("Tips", Outcome::Removed)]), "Removed 1 app.");
        assert_eq!(result(&[("Tips", failed())]), "That didn't work for Tips. It is open.");
        assert_eq!(
            result(&[("Tips", Outcome::Removed), ("Maps", failed()), ("News", Outcome::Removed)]),
            "Removed 2 apps. That didn't work for Maps. It is open."
        );
        // What is turned off isn't an app that was removed, whether the rest worked or not.
        assert_eq!(
            result(&[("Telemetry", Outcome::TurnedOff), ("Maps", failed()), ("Tips", failed())]),
            "Turned off Telemetry. That didn't work for Maps and Tips. The log says why."
        );
        let many: Vec<(&str, Outcome)> = ["Tips", "Maps", "News", "Paint"].map(|name| (name, failed())).to_vec();
        assert_eq!(result(&many), "That didn't work for 4 of them. The log says why.");
        assert_eq!(result(&[("Resume", Outcome::TurnedOff)]), "Turned off Resume.");
        assert_eq!(
            result(&[("Tips", Outcome::Removed), ("Resume", Outcome::TurnedOff)]),
            "Removed 1 app and turned off Resume."
        );
        assert_eq!(
            result(&[("Windows ads", Outcome::TurnedOff), ("Tips", Outcome::Removed), ("Resume", Outcome::TurnedOff)]),
            "Removed 1 app and turned off Windows ads and Resume."
        );
        // A feature of Windows goes at the next restart.
        assert_eq!(
            result(&[("Telemetry", Outcome::TurnedOff), ("Work Folders", Outcome::RemovedAtRestart)]),
            "Removed 1 app and turned off Telemetry. Restart the PC to finish."
        );
        assert_eq!(
            result(&[("Work Folders", Outcome::RemovedAtRestart), ("Tips", failed())]),
            "Removed 1 app. That didn't work for Tips. It is open. Restart the PC to finish."
        );
        // One reason for all of them is said once.
        let declined = || Outcome::NotRemoved("Windows didn't get administrator rights.".to_owned());
        assert_eq!(
            result(&[("Tips", Outcome::Removed), ("Telemetry", declined()), ("Work Folders", declined())]),
            "Removed 1 app. That didn't work for Telemetry and Work Folders. Windows didn't get administrator rights."
        );
        assert_eq!(
            result(&[("Telemetry", declined()), ("Work Folders", failed())]),
            "That didn't work for Telemetry and Work Folders. The log says why."
        );
        assert_eq!(and_list(&["Tips", "Maps", "News"]), "Tips, Maps and News");
    }

    #[test]
    fn parts_of_windows_are_told_apart_from_apps() {
        for switch in Switch::ALL {
            assert!(known(switch.key()).is_none(), "{switch:?}");
            assert!(CATALOG.iter().all(|known| known.name != switch.name()), "{switch:?}");
            assert_eq!(Switch::ALL.iter().filter(|other| other.key() == switch.key()).count(), 1);
            assert!(Part::all().all(|part| part.key() != switch.key() && part.name() != switch.name()));
        }
        // The list merges apps of the same name, and Ignore keeps them by their key.
        for part in Part::all() {
            assert!(known(part.key()).is_none(), "{part:?}");
            assert!(CATALOG.iter().all(|known| known.name != part.name()), "{part:?}");
        }
        assert!(known(NEW_ACCOUNTS).is_none() && Part::all().all(|part| part.key() != NEW_ACCOUNTS));
        let pc = App::of_part(Part::all().next().unwrap());
        assert_eq!((pc.name.as_str(), pc.package.as_str()), ("Telemetry", "DiagTrack"));
        assert!(pc.turns_off() && pc.switch().is_none() && pc.part().is_some() && !pc.is_package());
        assert!(pc.is_for_whole_pc() && pc.for_new().is_empty());
        assert!(app("Tips", "Microsoft.Getstarted").is_package());
        let mut values: Vec<(&str, &str)> = ADS.iter().map(|(key, value, _)| (*key, *value)).collect();
        values.sort();
        values.dedup();
        assert_eq!(values.len(), ADS.len());
        assert!(ADS.iter().all(|(_, _, off)| [0, OPT_OUT].contains(off)));
    }

    #[test]
    fn telemetry_is_not_recommended_where_an_organization_may_need_it() {
        for part in Part::all() {
            let own = App::offered_part(part, || false);
            assert_eq!((&own.note, own.recommended), (&part.note().to_owned(), part.recommended()), "{part:?}");
            let managed = App::offered_part(part, || true);
            if part.key() == "DiagTrack" {
                assert!(own.recommended && !managed.recommended);
                assert_eq!(managed.note, format!("{} Your organization may need it.", part.note()));
            } else {
                assert!(managed == own, "{part:?}");
            }
        }
    }

    #[test]
    fn the_older_switch_for_offers_is_only_written_where_it_is_on() {
        for windows_10 in [true, false] {
            assert!(!is_tailored(None, windows_10) && !is_tailored(Some(0), windows_10));
            assert!(is_tailored(Some(1), windows_10));
        }
        assert!(is_tailored(Some(2), true) && !is_tailored(Some(2), false));
        assert_eq!(ads_off(false).len(), ADS.len());
        let sets = ads_off(true);
        assert_eq!(sets.len(), ADS.len() + 1);
        assert_eq!(sets.last(), Some(&Set::dword(TAILORED.0, TAILORED.1, 0)));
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
    fn what_needs_no_list_of_the_apps_is_found_without_one() {
        let failed = || Err("Windows couldn't list the apps: Access is denied.".to_owned());
        let rest = || Scan { apps: vec![App::onedrive()], ..Scan::default() };
        let scan = with_listed(rest(), failed()).unwrap();
        assert_eq!(scan.apps, vec![App::onedrive()]);
        assert_eq!(scan.unlisted, failed().err());
        // Nor is it called clean once the rest is gone.
        let ignored = scan.without(&BTreeSet::from([onedrive::NAME.to_owned()]));
        assert_eq!((ignored.count(), ignored.unlisted.is_some()), (0, true));
        assert_ne!(ignored.summary(), Scan::default().summary());
        assert_eq!(with_listed(Scan::default(), failed()).err(), failed().err());
        let whole = with_listed(rest(), Ok(vec![app("Tips", "Microsoft.Getstarted")])).unwrap();
        assert_eq!((whole.apps.len(), whole.unlisted), (2, None));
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
            pc_leaving: Vec::new(),
            unlisted: Some("Windows couldn't list the apps.".to_owned()),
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

    /// The Store turns the package into the program on its own.
    #[test]
    fn copilot_stays_ignored_once_it_is_a_program() {
        let mut ignored = BTreeSet::from([copilot::PACKAGE.to_owned()]);
        let scan = Scan { apps: vec![App::copilot()], ..Scan::default() };
        assert!(scan.without(&ignored).apps.is_empty());
        for key in scan.ignored(&ignored).into_iter().flat_map(|(keys, _)| keys) {
            ignored.remove(&key);
        }
        assert_eq!(scan.without(&ignored).apps, [App::copilot()]);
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
}
