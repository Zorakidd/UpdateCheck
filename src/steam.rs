//! The Steam settings that Steam keeps on the PC rather than with the account, so that every new PC, and every
//! account new to one, starts with Steam's defaults: whether it starts with Windows, which is the sign-in entry
//! in `Run`, smooth scrolling, which is in Steam's own registry key, and Remote Play, Broadcasting, the library's
//! modes and the news about games, in a file in each account's folder. Steam writes that file again when it closes,
//! so it is changed while Steam is closed.
//!
//! Drawing web views and decoding videos on the graphics card stay on: without them the processor does that work.
//! Nothing here touches downloads.

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::system::{self, Hive};
use crate::{applog, startup_apps};

/// The file with an account's settings, in the account's folder.
const LOCAL_CONFIG: &str = r"config\localconfig.vdf";
/// The block around everything in that file.
const ROOT: &str = "UserLocalConfigStore";
/// How long Steam gets to close, which takes it some seconds.
const CLOSING: Duration = Duration::from_secs(60);

/// Each setting by where it is in the block, and the value Steam writes for it.
const SETTINGS: [(&[&str], &str); 6] = [
    // Broadcasting: disabled.
    (&["Broadcast", "Permissions"], "0"),
    // Remote Play: off.
    (&["streaming_v2", "EnableStreaming"], "0"),
    // Library: Low bandwidth mode, Low performance mode and Disable community content.
    (&["LibraryLowBandwidthMode"], "1"),
    (&["LibraryLowPerfMode"], "1"),
    (&["LibraryDisableCommunityContent"], "1"),
    // Interface: no windows about new and upcoming releases.
    (&["news", "NotifyAvailableGames"], "0"),
];
/// Interface: smooth scrolling in web views, which is on unless this is 0.
const SMOOTH_SCROLLING: &str = "SmoothScrollWebViews";

/// Where Steam is, and where it keeps its settings and Windows the sign-in entries, under HKEY_CURRENT_USER. The
/// tests use places of their own.
struct Places {
    steam: Option<PathBuf>,
    settings: String,
    run: String,
    approved: String,
}

fn windows() -> Places {
    let settings = r"Software\Valve\Steam".to_owned();
    // Steam writes its folder with forward slashes, such as c:/program files (x86)/steam.
    let steam = system::reg_string(Hive::CurrentUser, &settings, "SteamPath")
        .map(|path| PathBuf::from(path.replace('/', r"\")))
        .filter(|folder| folder.is_dir());
    Places {
        steam,
        settings,
        run: r"Software\Microsoft\Windows\CurrentVersion\Run".to_owned(),
        approved: r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run".to_owned(),
    }
}

/// The settings files of the accounts that signed in to Steam on this PC, in folders named by number.
fn account_files(steam: &Path) -> Vec<PathBuf> {
    let Ok(folders) = std::fs::read_dir(steam.join("userdata")) else { return Vec::new() };
    let mut files: Vec<PathBuf> = folders
        .filter_map(Result::ok)
        .filter(|folder| folder.file_name().to_str().is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit())))
        .map(|folder| folder.path().join(LOCAL_CONFIG))
        .filter(|file| file.is_file())
        .collect();
    files.sort();
    files
}

/// The sign-in entries that start Steam, by their names in `Run`, and whether Task Manager lets each one run.
fn startup_entries(places: &Places) -> Vec<(String, bool)> {
    system::reg_value_names(Hive::CurrentUser, &places.run)
        .into_iter()
        .filter(|value| {
            system::reg_string(Hive::CurrentUser, &places.run, value)
                .is_some_and(|command| startup_apps::launches(&command, "steam.exe"))
        })
        .map(|value| {
            let on = startup_apps::approved(system::reg_binary(Hive::CurrentUser, &places.approved, &value).as_deref());
            (value, on)
        })
        .collect()
}

fn scrolls_plainly(places: &Places) -> bool {
    system::reg_dword(Hive::CurrentUser, &places.settings, SMOOTH_SCROLLING) == Some(0)
}

fn is_set_in(places: &Places) -> bool {
    let Some(steam) = &places.steam else { return false };
    let files = account_files(steam);
    !files.is_empty()
        && scrolls_plainly(places)
        && files.iter().all(|file| std::fs::read(file).is_ok_and(|text| has_settings(&text)))
        && startup_entries(places).iter().all(|(_, on)| !on)
}

/// Gives every account its settings and takes away the sign-in entries, as Steam does when its box is unticked,
/// together with what Task Manager noted for them, which would keep the entry off once Steam wrote it again. It goes
/// on past what fails, and returns that if something else was changed. An error means that nothing was.
fn set_in(places: &Places) -> Result<Option<String>, String> {
    let steam = places.steam.as_ref().ok_or("Steam isn't installed for this account.")?;
    let files = account_files(steam);
    if files.is_empty() {
        return Err("Sign in to Steam once first, so that there are settings to change.".to_owned());
    }
    let (mut changed, mut failed) = (false, Vec::new());
    for file in &files {
        match write_settings(file) {
            Ok(written) => changed |= written,
            Err(error) => failed.push(format!("Couldn't change {}: {error}", file.display())),
        }
    }
    if !scrolls_plainly(places) {
        match system::create_reg_dword(Hive::CurrentUser, &places.settings, SMOOTH_SCROLLING, 0) {
            Ok(()) => changed = true,
            Err(error) => failed.push(format!("Couldn't turn off smooth scrolling: {error}")),
        }
    }
    for (value, _) in startup_entries(places) {
        let removed = system::delete_reg_value(Hive::CurrentUser, &places.run, &value).and_then(|()| {
            changed = true;
            system::delete_reg_value(Hive::CurrentUser, &places.approved, &value)
        });
        if let Err(error) = removed {
            failed.push(format!("Couldn't stop Steam from starting with Windows: {error}"));
        }
    }
    match failed.is_empty() {
        true => Ok(None),
        false if changed => Ok(Some(format!("{}\n\nThe rest is changed.", failed.join("\n")))),
        false => Err(failed.join("\n")),
    }
}

pub fn is_set() -> bool {
    is_set_in(&windows())
}

/// Closes Steam if it is open, the way its Exit does, changes the settings, and opens it again in the
/// notification area, where it starts.
pub fn set() -> Result<Option<String>, String> {
    let places = windows();
    let steam = places.steam.clone().ok_or("Steam isn't installed for this account.")?;
    let exe = steam.join("steam.exe").display().to_string();
    let open = system::processes_named("steam.exe").map_err(|error| error.to_string())?;
    if !open.is_empty() {
        applog::info("setup", "Closing Steam to change its settings.");
        // The Steam started for this hands -shutdown to the one open and ends.
        system::shell_execute("open", &exe, Some("-shutdown")).map_err(system::error_text)?;
        if !system::wait_for_processes(&open, CLOSING) {
            return Err("Steam didn't close within a minute. Close it, then try again.".to_owned());
        }
    }
    let result = set_in(&places);
    if !open.is_empty()
        && let Err(code) = system::shell_execute("open", &exe, Some("-silent"))
    {
        applog::warning("setup", format!("Couldn't open Steam again: {}", system::error_text(code)));
    }
    result
}

/// Gives the file every setting's value, and returns whether it had others.
fn write_settings(file: &Path) -> io::Result<bool> {
    let text = std::fs::read(file)?;
    let changed = with_settings(&text).map_err(|Unexpected| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "the file isn't laid out the way Steam writes it, so it stays as it is",
        )
    })?;
    if changed == text {
        return Ok(false);
    }
    crate::state::replace_file(file, &changed)?;
    Ok(true)
}

// --- The file -------------------------------------------------------------------------------------------------

/// A text that isn't laid out the way Steam writes it.
#[derive(Debug, PartialEq, Eq)]
struct Unexpected;

/// A block of Steam's KeyValues text, by where its parts are in the text: keys and values in quotes, and blocks
/// in braces.
struct Block {
    entries: Vec<(Range<usize>, Value)>,
    /// Where its closing brace is, or the end of the text for the text itself.
    end: usize,
    /// How many blocks it is inside, plus one: what is in it is indented with as many tabs.
    depth: usize,
}

enum Value {
    /// What is between the quotes.
    Text(Range<usize>),
    Block(Block),
}

impl Block {
    /// The value of the first key that is `key`, its letters in either case, as Steam reads keys.
    fn get(&self, text: &[u8], key: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(name, _)| text[name.clone()].eq_ignore_ascii_case(key.as_bytes()))
            .map(|(_, value)| value)
    }
}

enum Token {
    Text(Range<usize>),
    Open,
    /// A closing brace, by where it is.
    Close(usize),
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    /// The next key, value or brace, past spaces and comments. None at the end of the text.
    fn token(&mut self) -> Result<Option<Token>, Unexpected> {
        let text = self.text;
        loop {
            let Some(&byte) = text.get(self.at) else { return Ok(None) };
            match byte {
                _ if byte.is_ascii_whitespace() => self.at += 1,
                b'/' if text.get(self.at + 1) == Some(&b'/') => {
                    self.at =
                        text[self.at..].iter().position(|&byte| byte == b'\n').map_or(text.len(), |end| self.at + end);
                }
                b'{' => {
                    self.at += 1;
                    return Ok(Some(Token::Open));
                }
                b'}' => {
                    self.at += 1;
                    return Ok(Some(Token::Close(self.at - 1)));
                }
                b'"' => {
                    let start = self.at + 1;
                    let mut at = start;
                    loop {
                        match text.get(at) {
                            None => return Err(Unexpected),
                            // A quote or backslash written as \" or \\.
                            Some(b'\\') => at += 2,
                            Some(b'"') => break,
                            Some(_) => at += 1,
                        }
                    }
                    self.at = at + 1;
                    return Ok(Some(Token::Text(start..at)));
                }
                _ => {
                    // A word without quotes, which ends at a space, a quote or a brace.
                    let start = self.at;
                    let word = text[start..]
                        .iter()
                        .position(|&byte| byte.is_ascii_whitespace() || matches!(byte, b'"' | b'{' | b'}'));
                    self.at = word.map_or(text.len(), |end| start + end);
                    return Ok(Some(Token::Text(start..self.at)));
                }
            }
        }
    }

    /// The entries up to the brace that closes the block, or for the text itself up to its end.
    fn block(&mut self, depth: usize) -> Result<Block, Unexpected> {
        let mut entries = Vec::new();
        loop {
            let key = match self.token()? {
                Some(Token::Text(key)) => key,
                Some(Token::Close(end)) if depth > 0 => return Ok(Block { entries, end, depth }),
                None if depth == 0 => return Ok(Block { entries, end: self.text.len(), depth }),
                _ => return Err(Unexpected),
            };
            let value = match self.token()? {
                Some(Token::Text(value)) => Value::Text(value),
                Some(Token::Open) => Value::Block(self.block(depth + 1)?),
                _ => return Err(Unexpected),
            };
            entries.push((key, value));
        }
    }
}

fn parse(text: &[u8]) -> Result<Block, Unexpected> {
    Parser { text, at: 0 }.block(0)
}

/// What to change in the text so that a setting has its value: the part to replace, and what with. None where it
/// has it already.
fn edit(text: &[u8], top: &Block, path: &[&str], wanted: &str) -> Result<Option<(Range<usize>, String)>, Unexpected> {
    let Some(Value::Block(root)) = top.get(text, ROOT) else { return Err(Unexpected) };
    let mut block = root;
    for (index, key) in path.iter().enumerate() {
        let last = index + 1 == path.len();
        match block.get(text, key) {
            Some(Value::Block(inner)) if !last => block = inner,
            Some(Value::Text(value)) if last => {
                return Ok((text[value.clone()] != *wanted.as_bytes()).then(|| (value.clone(), wanted.to_owned())));
            }
            Some(_) => return Err(Unexpected),
            None => return Ok(Some(insertion(text, block, &path[index..], wanted))),
        }
    }
    Err(Unexpected)
}

/// Where and what to add to `block` for `keys`: the last with the value, inside blocks for the others, indented
/// with tabs as Steam does it.
fn insertion(text: &[u8], block: &Block, keys: &[&str], wanted: &str) -> (Range<usize>, String) {
    let newline = if text.windows(2).any(|pair| pair == b"\r\n") { "\r\n" } else { "\n" };
    let tabs = |level: usize| "\t".repeat(block.depth + level);
    let mut added = String::new();
    for (level, key) in keys.iter().enumerate() {
        if level + 1 == keys.len() {
            added += &format!("{}\"{key}\"\t\t\"{wanted}\"{newline}", tabs(level));
        } else {
            added += &format!("{0}\"{key}\"{newline}{0}{{{newline}", tabs(level));
        }
    }
    for level in (0..keys.len() - 1).rev() {
        added += &format!("{}}}{newline}", tabs(level));
    }
    // On the lines before the closing brace, where only its tabs are before it on its line.
    let line = text[..block.end].iter().rposition(|&byte| byte == b'\n').map_or(0, |newline| newline + 1);
    if text[line..block.end].iter().all(|&byte| byte == b'\t' || byte == b' ') {
        (line..line, added)
    } else {
        (block.end..block.end, format!("{newline}{added}"))
    }
}

fn has_settings(text: &[u8]) -> bool {
    parse(text)
        .is_ok_and(|top| SETTINGS.iter().all(|(path, wanted)| matches!(edit(text, &top, path, wanted), Ok(None))))
}

/// The text with every setting at its value, and the rest as it was.
fn with_settings(text: &[u8]) -> Result<Vec<u8>, Unexpected> {
    let mut text = text.to_vec();
    for (path, wanted) in SETTINGS {
        // Read again after each change, which moves what comes after it.
        let top = parse(&text)?;
        if let Some((range, with)) = edit(&text, &top, path, wanted)? {
            text.splice(range, with.bytes());
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Steam writes it, cut short, with a value that holds quotes and braces.
    const STEAM_DEFAULTS: &str = "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\n\t{\n\t\t\"Permissions\"\t\t\"1\"\n\t}\n\
        \t\"streaming_v2\"\n\t{\n\t\t\"EnableStreaming\"\t\t\"1\"\n\t}\n\
        \t\"WebStorage\"\n\t{\n\t\t\"Tabs\"\t\t\"{\\\"open\\\":\\\"}\\\\\\\"}\"\n\t}\n\
        \t\"CloudKeyCRC\"\t\t\"-430431370\"\n}\n";

    const SET: &str = "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\n\t{\n\t\t\"Permissions\"\t\t\"0\"\n\t}\n\
        \t\"streaming_v2\"\n\t{\n\t\t\"EnableStreaming\"\t\t\"0\"\n\t}\n\
        \t\"WebStorage\"\n\t{\n\t\t\"Tabs\"\t\t\"{\\\"open\\\":\\\"}\\\\\\\"}\"\n\t}\n\
        \t\"CloudKeyCRC\"\t\t\"-430431370\"\n\t\"LibraryLowBandwidthMode\"\t\t\"1\"\n\
        \t\"LibraryLowPerfMode\"\t\t\"1\"\n\t\"LibraryDisableCommunityContent\"\t\t\"1\"\n\
        \t\"news\"\n\t{\n\t\t\"NotifyAvailableGames\"\t\t\"0\"\n\t}\n}\n";

    /// Reads this PC's Steam files and shows the lines a change would make, without writing anything.
    #[test]
    #[ignore]
    fn look_at_this_pcs_steam() {
        let places = windows();
        println!("steam: {:?}, set: {}", places.steam, is_set_in(&places));
        println!("smooth scrolling off: {}", scrolls_plainly(&places));
        println!("starts with Windows: {:?}", startup_entries(&places));
        for file in account_files(places.steam.as_deref().unwrap_or(Path::new(""))) {
            let text = std::fs::read(&file).unwrap();
            let changed = with_settings(&text).unwrap();
            assert_eq!(with_settings(&changed).unwrap(), changed);
            let lines = |text: &[u8]| String::from_utf8_lossy(text).lines().map(str::to_owned).collect::<Vec<_>>();
            let (before, after) = (lines(&text), lines(&changed));
            println!("{}: set {}, {} to {} bytes", file.display(), has_settings(&text), text.len(), changed.len());
            for line in before.iter().filter(|line| !after.contains(line)) {
                println!("  - {line}");
            }
            for line in after.iter().filter(|line| !before.contains(line)) {
                println!("  + {line}");
            }
        }
    }

    #[test]
    fn settings_are_changed_where_they_are_and_added_where_missing() {
        let changed = with_settings(STEAM_DEFAULTS.as_bytes()).unwrap();
        assert_eq!(String::from_utf8(changed.clone()).unwrap(), SET);
        assert!(!has_settings(STEAM_DEFAULTS.as_bytes()));
        assert!(has_settings(&changed));
        // Set once is set: nothing changes the second time.
        assert_eq!(with_settings(&changed).unwrap(), changed);
    }

    #[test]
    fn missing_blocks_are_added_as_steam_indents_them() {
        let text =
            "\"UserLocalConfigStore\"\r\n{\r\n\t\"friends\"\r\n\t{\r\n\t\t\"SignIntoFriends\"\t\t\"1\"\r\n\t}\r\n}\r\n";
        let changed = String::from_utf8(with_settings(text.as_bytes()).unwrap()).unwrap();
        let expected = "\"UserLocalConfigStore\"\r\n{\r\n\t\"friends\"\r\n\t{\r\n\t\t\"SignIntoFriends\"\t\t\"1\"\r\n\t}\r\n\
            \t\"Broadcast\"\r\n\t{\r\n\t\t\"Permissions\"\t\t\"0\"\r\n\t}\r\n\
            \t\"streaming_v2\"\r\n\t{\r\n\t\t\"EnableStreaming\"\t\t\"0\"\r\n\t}\r\n\
            \t\"LibraryLowBandwidthMode\"\t\t\"1\"\r\n\t\"LibraryLowPerfMode\"\t\t\"1\"\r\n\
            \t\"LibraryDisableCommunityContent\"\t\t\"1\"\r\n\
            \t\"news\"\r\n\t{\r\n\t\t\"NotifyAvailableGames\"\t\t\"0\"\r\n\t}\r\n}\r\n";
        assert_eq!(changed, expected);
        // Keys are read in either case, and a block on one line gets its lines after the brace.
        let text = "// Steam\n\"userlocalconfigstore\" { \"broadcast\" { \"permissions\" \"1\" } }";
        let changed = String::from_utf8(with_settings(text.as_bytes()).unwrap()).unwrap();
        assert!(changed.starts_with("// Steam\n\"userlocalconfigstore\" { \"broadcast\" { \"permissions\" \"0\" } \n"));
        assert!(has_settings(changed.as_bytes()));
    }

    #[test]
    fn a_text_laid_out_otherwise_stays_as_it_is() {
        for text in [
            "",
            "\"Other\"\n{\n}\n",
            "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\t\t\"1\"\n}\n",
            "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\n\t{\n\t\t\"Permissions\"\n\t\t{\n\t\t}\n\t}\n}\n",
            "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\n\t{\n",
            "\"UserLocalConfigStore\"\n{\n\t\"Tabs\"\t\t\"{\\\"open\n}\n",
            "\"UserLocalConfigStore\"\n{\n}\n}\n",
        ] {
            assert_eq!(with_settings(text.as_bytes()), Err(Unexpected), "{text:?}");
            assert!(!has_settings(text.as_bytes()));
        }
    }

    const USER: Hive = Hive::CurrentUser;
    const STEAM_ENTRY: &str = r#""C:\Program Files (x86)\Steam\steam.exe" -silent"#;

    #[test]
    fn every_account_and_the_sign_in_entry_are_set() {
        let key = system::TestKey::new("steam");
        let root = &*key;
        let steam = std::env::temp_dir().join(format!("update-check-test-steam-{}", crate::state::new_id()));
        let places = Places {
            steam: Some(steam.clone()),
            settings: format!(r"{root}\Steam"),
            run: format!(r"{root}\Run"),
            approved: format!(r"{root}\Approved"),
        };
        assert!(!is_set_in(&places));
        assert_eq!(
            set_in(&places),
            Err("Sign in to Steam once first, so that there are settings to change.".to_owned())
        );

        let accounts = [steam.join(r"userdata\874967131"), steam.join(r"userdata\12")];
        for account in &accounts {
            std::fs::create_dir_all(account.join("config")).unwrap();
            std::fs::write(account.join(LOCAL_CONFIG), STEAM_DEFAULTS).unwrap();
        }
        // Neither the folder of no account nor one not named by number is an account's.
        std::fs::create_dir_all(steam.join(r"userdata\0")).unwrap();
        std::fs::create_dir_all(steam.join(r"userdata\ac\config")).unwrap();
        std::fs::write(steam.join(r"userdata\ac").join(LOCAL_CONFIG), "not Steam's").unwrap();
        system::create_reg_string(USER, &places.run, "Steam", STEAM_ENTRY).unwrap();
        system::create_reg_string(USER, &places.run, "Discord", r"C:\Discord\Update.exe --processStart Discord.exe")
            .unwrap();
        system::create_reg_binary(USER, &places.approved, "Steam", &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert!(!is_set_in(&places));

        assert_eq!(set_in(&places), Ok(None));
        assert!(is_set_in(&places));
        for account in &accounts {
            assert_eq!(std::fs::read_to_string(account.join(LOCAL_CONFIG)).unwrap(), SET);
            assert!(!account.join(r"config\localconfig.vdf.tmp").exists());
        }
        assert_eq!(std::fs::read_to_string(steam.join(r"userdata\ac").join(LOCAL_CONFIG)).unwrap(), "not Steam's");
        assert_eq!(system::reg_string(USER, &places.run, "Steam"), None);
        assert_eq!(system::reg_binary(USER, &places.approved, "Steam"), None);
        assert!(system::reg_string(USER, &places.run, "Discord").is_some());
        assert_eq!(system::reg_dword(USER, &places.settings, SMOOTH_SCROLLING), Some(0));

        // Smooth scrolling turned on again in Steam, or never turned off, is told from the rest.
        system::create_reg_dword(USER, &places.settings, SMOOTH_SCROLLING, 1).unwrap();
        assert!(!is_set_in(&places));
        assert_eq!(set_in(&places), Ok(None));
        assert!(is_set_in(&places));

        // An entry turned off in Task Manager doesn't start Steam either.
        system::create_reg_string(USER, &places.run, "Steam", STEAM_ENTRY).unwrap();
        system::create_reg_binary(USER, &places.approved, "Steam", &[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert!(is_set_in(&places));
        // An account that signed in since, with Steam's defaults, is not set yet.
        let new = steam.join(r"userdata\99\config");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("localconfig.vdf"), STEAM_DEFAULTS).unwrap();
        assert!(!is_set_in(&places));

        // One account's file that can't be changed doesn't keep the others from it, and is told apart from nothing
        // having been changed.
        std::fs::write(accounts[0].join(LOCAL_CONFIG), "not Steam's").unwrap();
        let failed = set_in(&places).unwrap().unwrap();
        assert!(failed.contains("874967131") && failed.ends_with("The rest is changed."), "{failed}");
        assert_eq!(std::fs::read_to_string(new.join("localconfig.vdf")).unwrap(), SET);
        assert!(set_in(&places).unwrap_err().contains("874967131"));

        std::fs::remove_dir_all(&steam).unwrap();
        system::delete_reg_tree(USER, root).unwrap();
        assert!(!is_set_in(&Places { steam: None, ..places }));
    }
}
