//! NVIDIA App's notifications about rewards, which are advertising. The app keeps that setting in a small file for
//! the whole PC, one line for each. Its other settings, such as usage data, are in files it guards or writes anew.

use std::path::{Path, PathBuf};

use windows_sys::Win32::UI::Shell::FOLDERID_ProgramData;

use crate::{sandbox, system};

const SETTING: &str = "ShowRewardsNotification";
const END: &str = "</BackendConfiguration>";

fn file() -> Option<PathBuf> {
    let data = match sandbox::folder() {
        Some(sandbox) => sandbox.join("ProgramData"),
        None => system::known_folder(&FOLDERID_ProgramData)?,
    };
    Some(data.join(r"NVIDIA Corporation\NVIDIA App\NvBackend\config.xml"))
}

/// Whether the notifications are off. None without the file, or with one this app doesn't know its way around in.
pub fn rewards_off() -> Option<bool> {
    let text = std::fs::read_to_string(file()?).ok()?;
    without_rewards(&text).map(|off| off == text)
}

/// Turns them off. An error means that nothing was changed.
pub fn turn_rewards_off() -> Result<(), String> {
    turn_off_in(&file().ok_or("Windows doesn't say where programs keep their data.")?)
}

fn turn_off_in(file: &Path) -> Result<(), String> {
    let failed = |error| format!("Couldn't change {}: {error}", file.display());
    let text = std::fs::read_to_string(file).map_err(failed)?;
    let off = without_rewards(&text).ok_or("NVIDIA App keeps this setting differently now. Turn it off in the app.")?;
    crate::state::replace_file(file, off.as_bytes()).map_err(failed)
}

/// The file with the setting at 0, in the line it has, such as `<Setting name='ShowRewardsNotification' value='1' />`,
/// or in one of its own before the end. None if the file isn't built that way.
fn without_rewards(text: &str) -> Option<String> {
    if let Some(name) = text.find(SETTING) {
        let rest = &text[name..];
        let tag = &rest[..rest.find('>')?];
        let value = tag.find("value=")? + "value=".len();
        let quote = tag[value..].chars().next().filter(|quote| matches!(quote, '\'' | '"'))?;
        let start = name + value + 1;
        let end = start + text[start..name + tag.len()].find(quote)?;
        return Some(format!("{}0{}", &text[..start], &text[end..]));
    }
    let end = text.rfind(END)?;
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    Some(format!("{}  <Setting name='{SETTING}' value='0' />{newline}{}", &text[..end], &text[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "<BackendConfiguration version='1.0'>\n  <Setting name='BatteryBoostIsSupported' value='1' />\n  \
                        <Setting name='ShowRewardsNotification' value='1' />\n  <Setting name='Other' value='1' />\n\
                        </BackendConfiguration>\n";

    #[test]
    fn only_the_rewards_are_turned_off() {
        let off = FILE.replace("ShowRewardsNotification' value='1'", "ShowRewardsNotification' value='0'");
        assert_eq!(without_rewards(FILE).as_ref(), Some(&off));
        assert_eq!(without_rewards(&off).as_ref(), Some(&off));
        // Before the app has written the setting down, it is on.
        let line = "  <Setting name='ShowRewardsNotification' value='0' />\n";
        let missing = off.replace(line, "");
        assert_eq!(without_rewards(&missing), Some(missing.replace(END, &format!("{line}{END}"))));
        let quoted = r#"<Setting name="ShowRewardsNotification" value="true"/>"#;
        assert_eq!(without_rewards(quoted).unwrap(), quoted.replace("true", "0"));
        for other in
            ["", "{}", "<Setting name='ShowRewardsNotification' /> value='1'", "ShowRewardsNotification value='1"]
        {
            assert_eq!(without_rewards(other), None, "{other}");
        }
    }

    #[test]
    fn the_file_is_changed_in_its_place() {
        let dir = crate::state::tests::temp_dir("nvidia");
        let file = dir.join("config.xml");
        assert!(turn_off_in(&file).is_err());
        assert!(!file.exists());
        std::fs::write(&file, FILE).unwrap();
        assert_eq!(turn_off_in(&file), Ok(()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), without_rewards(FILE).unwrap());
        std::fs::write(&file, "{}").unwrap();
        assert!(turn_off_in(&file).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}");
    }
}
