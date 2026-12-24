//! Firefox's settings for privacy and against advertising, which it keeps in a file of the profile it opens with,
//! and the add-on that blocks what is left. Firefox writes that file again when it closes, so it is changed while
//! Firefox is closed. Closing it is up to the user: it holds open pages, and what was typed into them.
//!
//! Left out is what many would take for a fault: deleting cookies on closing signs out everywhere, and encrypted
//! DNS without a way back fails for names only the home or company network knows.
//!
//! An add-on can't be installed from outside: Firefox takes it only from its own window, with the user's yes. The
//! one way around that is an organization's policy, which would lock the user out of settings. So the app opens its
//! page.

use std::path::{Path, PathBuf};
use std::time::Duration;

use windows_sys::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_RoamingAppData};

use crate::system::{self, Hive};
use crate::{applog, sandbox};

/// Each setting by the name Firefox gives it, with the value its Settings page writes. Firefox itself turns on what
/// belongs to strict protection the next time it starts.
const PREFERENCES: [(&str, &str); 11] = [
    // Enhanced Tracking Protection: Strict.
    ("browser.contentblocking.category", "\"strict\""),
    // HTTPS-Only Mode in all windows.
    ("dom.security.https_only_mode", "true"),
    // Tell websites not to sell or share my data.
    ("privacy.globalprivacycontrol.enabled", "true"),
    // Technical and interaction data, and the daily usage ping.
    ("datareporting.healthreport.uploadEnabled", "false"),
    ("datareporting.usage.uploadEnabled", "false"),
    // Search suggestions in the address bar, for which everything typed there goes to the search engine.
    ("browser.urlbar.suggest.searches", "false"),
    // Suggestions from Firefox and from its sponsors in the address bar.
    ("browser.urlbar.suggest.quicksuggest.all", "false"),
    ("browser.urlbar.suggest.quicksuggest.sponsored", "false"),
    // Sponsored shortcuts and stories on new tabs.
    ("browser.newtabpage.activity-stream.showSponsored", "false"),
    ("browser.newtabpage.activity-stream.showSponsoredTopSites", "false"),
    ("browser.newtabpage.activity-stream.showSponsoredCheckboxes", "false"),
];

/// The ID Firefox knows uBlock Origin by, and its page. It is the only blocker offered, as its makers warn that a
/// second one can keep it from working.
const UBLOCK_ORIGIN: &str = "uBlock0@raymondhill.net";
const UBLOCK_ORIGIN_PAGE: &str = "https://addons.mozilla.org/firefox/addon/ublock-origin/";

/// How long a Firefox just closed gets to end.
const ENDING: Duration = Duration::from_secs(3);
const NEVER_OPENED: &str = "Open Firefox once first, so that there are settings to change.";

/// A Firefox by where it keeps its profiles, and its program.
struct Install {
    folder: PathBuf,
    exe: Option<PathBuf>,
}

/// The Firefox from Mozilla's page or winget, and the one from the Microsoft Store.
fn installs() -> Vec<Install> {
    if let Some(sandbox) = sandbox::folder() {
        return vec![Install { folder: sandbox.join("Firefox"), exe: Some(sandbox.join("firefox.exe")) }];
    }
    let mut installs = Vec::new();
    if let Some(roaming) = system::known_folder(&FOLDERID_RoamingAppData) {
        let key = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\firefox.exe";
        let exe = [Hive::CurrentUser, Hive::LocalMachine]
            .into_iter()
            .filter_map(|hive| system::reg_string(hive, key, ""))
            .map(|exe| PathBuf::from(exe.trim_matches('"')))
            .find(|exe| exe.is_absolute() && exe.exists());
        installs.push(Install { folder: roaming.join(r"Mozilla\Firefox"), exe });
    }
    if let Some(local) = system::known_folder(&FOLDERID_LocalAppData) {
        const PACKAGE: &str = "Mozilla.Firefox_n80bbvh6b1yt2";
        let alias = local.join(r"Microsoft\WindowsApps").join(PACKAGE).join("firefox.exe");
        installs.push(Install {
            folder: local.join("Packages").join(PACKAGE).join(r"LocalCache\Roaming\Mozilla\Firefox"),
            exe: alias.exists().then_some(alias),
        });
    }
    installs
}

/// The profiles a Firefox opens with, from the file where each installation in this folder has its own.
fn default_profiles(folder: &Path) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(folder.join("installs.ini")).unwrap_or_default();
    // With forward slashes, from this folder on or else in full.
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("Default="))
        .map(|path| folder.join(path.replace('/', r"\")))
        .collect()
}

/// Of the profiles Firefox opens by itself, the one used last, by when it wrote its settings, and the program that
/// opens it. An earlier Firefox may have left some behind. One picked by hand at each start doesn't count.
fn profile(installs: &[Install]) -> Option<(PathBuf, Option<&PathBuf>)> {
    installs
        .iter()
        .flat_map(|install| default_profiles(&install.folder).into_iter().map(move |profile| (profile, install)))
        .filter_map(|(profile, install)| {
            let written = std::fs::metadata(profile.join("prefs.js")).and_then(|file| file.modified()).ok()?;
            Some((written, profile, install.exe.as_ref()))
        })
        .max_by_key(|(written, ..)| *written)
        .map(|(_, profile, exe)| (profile, exe))
}

fn is_set_in(installs: &[Install]) -> bool {
    profile(installs)
        .is_some_and(|(profile, _)| std::fs::read(profile.join("prefs.js")).is_ok_and(|text| has_preferences(&text)))
}

fn set_in(installs: &[Install]) -> Result<(), String> {
    let (profile, _) = profile(installs).ok_or(NEVER_OPENED)?;
    let file = profile.join("prefs.js");
    let change = || {
        let text = std::fs::read(&file)?;
        crate::state::replace_file(&file, &with_preferences(&text))
    };
    change().map_err(|error| format!("Couldn't change {}: {error}", file.display()))
}

pub fn is_set() -> bool {
    is_set_in(&installs())
}

/// Changes the settings of the profile used last. An error means that nothing was changed.
pub fn set() -> Result<(), String> {
    // The sandbox has a profile of its own, which no Firefox has open.
    if !sandbox::on() {
        let open = system::processes_named("firefox.exe").map_err(|error| error.to_string())?;
        if !system::wait_for_processes(&open, ENDING) {
            return Err("Firefox is open, and would put its settings back when it closes. Close all of its windows, \
                        then try again. History > Restore previous session brings your tabs back."
                .to_owned());
        }
    }
    set_in(&installs())
}

/// Whether the profile has uBlock Origin, and it isn't turned off.
fn has_ublock_origin_in(installs: &[Install]) -> bool {
    let list = profile(installs).and_then(|(profile, _)| std::fs::read(profile.join("extensions.json")).ok());
    let list: serde_json::Value = list.and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
    let on = |add_on: &serde_json::Value| add_on["id"] == UBLOCK_ORIGIN && add_on["active"] == true;
    list["addons"].as_array().is_some_and(|add_ons| add_ons.iter().any(on))
}

pub fn has_ublock_origin() -> bool {
    has_ublock_origin_in(&installs())
}

/// Opens its page in Firefox, whichever browser opens links otherwise.
pub fn open_ublock_origin() -> Result<(), String> {
    let installs = installs();
    let last_used = profile(&installs).and_then(|(_, exe)| exe);
    let exe = last_used.or_else(|| installs.iter().find_map(|install| install.exe.as_ref()));
    let exe = exe.ok_or("Update Check can't find Firefox. Open it once, then try again.")?;
    applog::info("setup", format!("Opening {UBLOCK_ORIGIN_PAGE} in {}.", exe.display()));
    system::shell_execute("open", &exe.display().to_string(), Some(UBLOCK_ORIGIN_PAGE)).map_err(system::error_text)
}

// --- The file -------------------------------------------------------------------------------------------------

/// The name and the value in a line such as `user_pref("browser.startup.page", 3);`. Each has a line of its own.
fn preference(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let inside = line.trim_ascii().strip_prefix(b"user_pref(\"")?.strip_suffix(b");")?;
    let end = inside.iter().position(|&byte| byte == b'"')?;
    let value = inside[end + 1..].trim_ascii_start().strip_prefix(b",")?;
    Some((&inside[..end], value.trim_ascii()))
}

fn lines(text: &[u8]) -> impl DoubleEndedIterator<Item = &[u8]> {
    text.split_inclusive(|&byte| byte == b'\n')
}

/// A setting without a line has Firefox's default, which differs from country to country for some, so it isn't
/// taken as set.
fn has_preferences(text: &[u8]) -> bool {
    PREFERENCES.iter().all(|(name, wanted)| {
        // The last line counts, as Firefox reads them in turn.
        let set = lines(text).rev().filter_map(preference).find(|(other, _)| *other == name.as_bytes());
        set.is_some_and(|(_, value)| value == wanted.as_bytes())
    })
}

/// The text with each setting at its value, and the rest as it was. Firefox sorts the lines when it writes them.
fn with_preferences(text: &[u8]) -> Vec<u8> {
    let ours = |line: &&[u8]| {
        preference(line).is_some_and(|(name, _)| PREFERENCES.iter().any(|(other, _)| other.as_bytes() == name))
    };
    let mut changed = lines(text).filter(|line| !ours(line)).collect::<Vec<_>>().concat();
    let newline = if text.windows(2).any(|pair| pair == b"\r\n") { "\r\n" } else { "\n" };
    if !changed.is_empty() && !changed.ends_with(b"\n") {
        changed.extend(newline.bytes());
    }
    for (name, value) in PREFERENCES {
        changed.extend(format!("user_pref(\"{name}\", {value});{newline}").bytes());
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::temp_dir;

    const HEADER: &str = "// Mozilla User Preferences\r\n\r\n// DO NOT EDIT THIS FILE.\r\n\r\n";

    /// Reads this PC's Firefox without writing anything.
    #[test]
    #[ignore]
    fn look_at_this_pcs_firefox() {
        let installs = installs();
        for install in &installs {
            println!("{}: {:?} {:?}", install.folder.display(), install.exe, default_profiles(&install.folder));
        }
        let Some((profile, exe)) = profile(&installs) else { return println!("never opened") };
        println!("used last: {} with {exe:?}", profile.display());
        println!("set: {}, uBlock Origin: {}", is_set_in(&installs), has_ublock_origin_in(&installs));
        let text = std::fs::read(profile.join("prefs.js")).unwrap();
        let changed = with_preferences(&text);
        assert!(has_preferences(&changed));
        assert_eq!(with_preferences(&changed), changed);
        println!("{} lines, {} after a change", lines(&text).count(), lines(&changed).count());
    }

    #[test]
    fn settings_get_their_value_and_the_rest_stays() {
        let text = format!(
            "{HEADER}user_pref(\"app.note\", \"a \\\"quoted\\\"); text\");\r\n\
             user_pref(\"browser.contentblocking.category\", \"standard\");\r\n\
             user_pref(\"dom.security.https_only_mode_ever_enabled\", true);\r\n\
             user_pref(\"zoom\", 3);\r\n"
        );
        assert!(!has_preferences(text.as_bytes()));
        let changed = String::from_utf8(with_preferences(text.as_bytes())).unwrap();
        assert!(changed.starts_with(&format!(
            "{HEADER}user_pref(\"app.note\", \"a \\\"quoted\\\"); text\");\r\n\
             user_pref(\"dom.security.https_only_mode_ever_enabled\", true);\r\nuser_pref(\"zoom\", 3);\r\n\
             user_pref(\"browser.contentblocking.category\", \"strict\");\r\n\
             user_pref(\"dom.security.https_only_mode\", true);\r\n"
        )));
        assert!(!changed.contains("standard") && !changed.replace("\r\n", "").contains('\n'));
        assert!(has_preferences(changed.as_bytes()));
        assert_eq!(with_preferences(changed.as_bytes()), changed.as_bytes());
        // Of two lines Firefox takes the later one.
        let later = format!("{changed}user_pref(\"dom.security.https_only_mode\", false);\r\n");
        assert!(!has_preferences(later.as_bytes()));
        assert_eq!(with_preferences(later.as_bytes()), changed.as_bytes());
        // A last line without its end, and line ends of the other kind.
        let changed = String::from_utf8(with_preferences(b"user_pref(\"a\", 1);\nuser_pref(\"b\", 2);")).unwrap();
        assert!(changed.starts_with("user_pref(\"a\", 1);\nuser_pref(\"b\", 2);\nuser_pref(\"browser."));
        assert!(!changed.contains('\r'));
    }

    #[test]
    fn the_profile_used_last_is_set() {
        let dir = temp_dir("firefox");
        let install = |name: &str| Install { folder: dir.join(name), exe: Some(dir.join(name).join("firefox.exe")) };
        let installs = [install("classic"), install("store")];
        assert_eq!(set_in(&installs), Err(NEVER_OPENED.to_owned()));
        assert!(!has_ublock_origin_in(&installs));

        let profile_in = |install: &Install, ini: &str, name: &str, age: u64| {
            std::fs::create_dir_all(install.folder.join("Profiles").join(name)).unwrap();
            std::fs::write(install.folder.join("installs.ini"), ini).unwrap();
            let prefs = install.folder.join("Profiles").join(name).join("prefs.js");
            std::fs::write(&prefs, HEADER).unwrap();
            let written = std::time::SystemTime::now() - Duration::from_secs(age);
            std::fs::File::options().write(true).open(&prefs).unwrap().set_modified(written).unwrap();
            prefs
        };
        let left = profile_in(&installs[0], "[8B04]\nDefault=Profiles/old.default\nLocked=1\n", "old.default", 9000);
        let used = profile_in(&installs[1], "[3683]\r\nDefault=Profiles/new.default\r\n", "new.default", 60);
        let (found, exe) = profile(&installs).unwrap();
        assert_eq!((found.as_path(), exe), (used.parent().unwrap(), installs[1].exe.as_ref()));

        assert!(!is_set_in(&installs));
        assert_eq!(set_in(&installs), Ok(()));
        assert!(is_set_in(&installs));
        assert_eq!(std::fs::read_to_string(&left).unwrap(), HEADER);

        for (add_on, there) in [("other@example.com", false), (UBLOCK_ORIGIN, true)] {
            let list = |on: bool| format!(r#"{{"addons":[{{"id":"a@b"}},{{"id":"{add_on}","active":{on}}}]}}"#);
            std::fs::write(used.with_file_name("extensions.json"), list(true)).unwrap();
            assert_eq!(has_ublock_origin_in(&installs), there);
            std::fs::write(used.with_file_name("extensions.json"), list(false)).unwrap();
            assert!(!has_ublock_origin_in(&installs));
        }
    }
}
