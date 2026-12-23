//! Updating itself: the .exe asks GitHub for the latest release and, if it is newer, swaps itself for the
//! release's .exe after checking it against the SHA-256 digest GitHub publishes for it.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::ERROR_BAD_EXE_FORMAT;

use crate::applog;
use crate::system::{self, VERSION};

pub const GITHUB_REPO: &str = "Zorakidd/UpdateCheck";
/// A release's .exe is a few megabytes; anything near this is not one.
const DOWNLOAD_LIMIT: usize = 100 * 1024 * 1024;

/// Always GitHub's: the release found there also brings the digest its download is checked against.
fn releases_url() -> String {
    format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest")
}

/// The numbers of a version such as "v0.2.0", without trailing zeros, so 0.1 and 0.1.0 are the same.
pub fn parse_version(text: &str) -> Option<Vec<u64>> {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    let mut parts = Vec::new();
    for part in text.split('.') {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        parts.push(part.parse().ok()?);
    }
    while parts.len() > 1 && parts.last() == Some(&0) {
        parts.pop();
    }
    Some(parts)
}

pub fn is_newer(tag: &str, installed: &str) -> bool {
    matches!((parse_version(tag), parse_version(installed)), (Some(tag), Some(installed)) if tag > installed)
}

pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: Option<u64>,
    pub digest: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Installed,
    UpToDate,
    /// There is a newer one, but installing it came to nothing before, so it isn't tried again.
    HeldBack,
    Failed,
}

/// Set once an update has replaced the .exe, which this process keeps running from until it restarts.
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Replace the running .exe with a newer release. `Installed` means the caller should restart.
pub fn self_update(data_dir: &Path) -> Outcome {
    // Asked again before the restart, GitHub would offer the same release, and this process, which still
    // reports the old version, would take it for a release that reports the wrong version.
    if INSTALLED.load(Ordering::SeqCst) {
        return Outcome::Installed;
    }
    if !system::is_release() {
        return Outcome::UpToDate;
    }
    let exe = system::exe_path();
    // Left behind by the previous update, and locked until that process has exited.
    let _ = std::fs::remove_file(with_suffix(&exe, ".old"));

    let last = data_dir.join("last-update.txt");
    let result = (|| -> Result<Outcome, String> {
        let Some((tag, asset)) = find_update(VERSION)? else { return Ok(Outcome::UpToDate) };
        if std::fs::read_to_string(&last).is_ok_and(|last| last == marker(&tag, &exe)) {
            // Without this, a release whose .exe reports an older version, or doesn't start, is downloaded every day.
            applog::error(
                "updater",
                format!("Not reinstalling {tag}: it was installed before, and this is still version {VERSION}"),
            );
            return Ok(Outcome::HeldBack);
        }
        install(&asset, &exe)?;
        let _ = std::fs::write(&last, marker(&tag, &exe));
        INSTALLED.store(true, Ordering::SeqCst);
        applog::info("updater", format!("Updated from {VERSION} to {tag}"));
        Ok(Outcome::Installed)
    })();
    result.unwrap_or_else(|error| {
        applog::warning("updater", format!("Update failed: {error}"));
        Outcome::Failed
    })
}

/// Whether another copy has put a newer version in the place of this process's .exe since it started. If that one
/// didn't start, the one before is back, and nothing is left beside it.
pub fn replaced(data_dir: &Path) -> bool {
    was_replaced(data_dir, &system::exe_path(), VERSION)
}

fn was_replaced(data_dir: &Path, exe: &Path, version: &str) -> bool {
    std::fs::read_to_string(data_dir.join("last-update.txt"))
        .is_ok_and(|last| last.lines().next().is_some_and(|tag| is_newer(tag, version) && last == marker(tag, exe)))
        && with_suffix(exe, ".old").exists()
}

/// What is written down about the last update. Copies of the app, such as the developer build beside the usual one,
/// share the data folder, and one being up to date says nothing about the other.
fn marker(tag: &str, exe: &Path) -> String {
    format!("{tag}\n{}", exe.display())
}

/// The latest release and its .exe, if it is newer than `installed`.
fn find_update(installed: &str) -> Result<Option<(String, Asset)>, String> {
    let response = crate::http::get(
        &releases_url(),
        &[("Accept", "application/vnd.github+json")],
        Duration::from_secs(5),
        Duration::from_secs(30),
        4 * 1024 * 1024,
    )?;
    if response.status == 404 {
        // The repository has no release yet, so there is nothing to update to.
        return Ok(None);
    }
    if response.status != 200 {
        return Err(format!("GitHub answered with HTTP status {}", response.status));
    }
    let release: Value =
        serde_json::from_slice(&response.body).map_err(|_| "GitHub's answer isn't the expected JSON".to_owned())?;
    parse_release(&release, installed)
}

/// This build's own .exe among a release's: the developer build stays one.
const ASSET: &str = if crate::cleanup::DEVELOPER { "UpdateCheckDeveloper.exe" } else { "UpdateCheck.exe" };

fn parse_release(release: &Value, installed: &str) -> Result<Option<(String, Asset)>, String> {
    let tag = release.get("tag_name").and_then(Value::as_str).unwrap_or_default().to_owned();
    if !is_newer(&tag, installed) {
        return Ok(None);
    }
    let assets = release.get("assets").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    for asset in assets {
        let name = asset.get("name").and_then(Value::as_str).unwrap_or_default();
        if !name.eq_ignore_ascii_case(ASSET) {
            continue;
        }
        let url = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{name} has no download address"))?;
        return Ok(Some((
            tag,
            Asset {
                name: name.to_owned(),
                url: url.to_owned(),
                size: asset.get("size").and_then(Value::as_u64),
                digest: asset.get("digest").and_then(Value::as_str).map(str::to_owned),
            },
        )));
    }
    applog::warning("updater", format!("Release {tag} has no {ASSET} attached"));
    Ok(None)
}

fn with_suffix(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

fn install(asset: &Asset, exe: &Path) -> Result<(), String> {
    let new = with_suffix(exe, ".new");
    let old = with_suffix(exe, ".old");
    // A download that grows past the size GitHub gave stops there.
    let limit =
        asset.size.map_or(DOWNLOAD_LIMIT, |size| usize::try_from(size).unwrap_or(usize::MAX).min(DOWNLOAD_LIMIT));
    let response = crate::http::get(&asset.url, &[], Duration::from_secs(60), Duration::from_secs(600), limit)?;
    if response.status != 200 {
        return Err(format!("the download of {} answered with HTTP status {}", asset.name, response.status));
    }
    verify(&response.body, asset)?;
    let swapped = write_to_disk(&new, &response.body).map_err(|error| error.to_string()).and_then(|()| {
        // Windows won't overwrite or delete a running .exe, but it does allow renaming it.
        std::fs::rename(exe, &old).map_err(|error| error.to_string())?;
        std::fs::rename(&new, exe).map_err(|error| match std::fs::rename(&old, exe) {
            Ok(()) => error.to_string(),
            Err(back) => {
                format!("{error}, and the running version couldn't be put back ({back}): it is {}", old.display())
            }
        })
    });
    if swapped.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    swapped
}

/// Write `content` to `path` and return only once it is on the disk. A power cut just after the swap could
/// otherwise leave a broken .exe in the app's place.
fn write_to_disk(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(content)?;
    file.sync_all()
}

/// Reject a truncated, corrupted or non-executable download, and one that can't be checked.
pub fn verify(content: &[u8], asset: &Asset) -> Result<(), String> {
    let name = if asset.name.is_empty() { "download" } else { &asset.name };
    if asset.size.is_some_and(|size| size != content.len() as u64) || !content.starts_with(b"MZ") {
        return Err(format!("{name} is incomplete or not a Windows executable"));
    }
    // GitHub publishes a "sha256:<hex>" digest for each release asset. A download that can't be checked
    // against one isn't run.
    let Some(expected) = asset.digest.as_deref().and_then(|digest| digest.strip_prefix("sha256:")) else {
        return Err(format!("{name} comes without a SHA-256 digest to check it against"));
    };
    let actual: String = Sha256::digest(content).iter().map(|byte| format!("{byte:02x}")).collect();
    if !actual.eq_ignore_ascii_case(expected.trim()) {
        return Err(format!("{name} doesn't match the release's SHA-256 digest"));
    }
    Ok(())
}

/// Start the newly installed .exe. The caller exits right after.
pub fn restart(args: impl Iterator<Item = OsString>) -> Result<(), String> {
    start_or_put_back(&system::exe_path(), &args.collect::<Vec<_>>())
}

/// Starts the new version or, where Windows or a virus scanner doesn't let it start, the one before again.
fn start_or_put_back(exe: &Path, args: &[OsString]) -> Result<(), String> {
    let start = || Command::new(exe).args(args).spawn().map(drop);
    // A virus scanner may hold a new file for a moment. One that isn't a program stays that way.
    let moment = |error: &io::Error| error.raw_os_error() != Some(ERROR_BAD_EXE_FORMAT as i32);
    let mut started = start();
    for _ in 0..4 {
        if !started.as_ref().is_err_and(moment) {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
        started = start();
    }
    let Err(error) = started else { return Ok(()) };
    applog::error("updater", format!("Couldn't start the new version: {error}"));
    let old = with_suffix(exe, ".old");
    std::fs::rename(&old, exe).map_err(|back| {
        format!(
            "the new version doesn't start ({error}), and the one before couldn't be put back ({back}): it is {}",
            old.display()
        )
    })?;
    applog::warning("updater", "Put the version before back");
    start().map_err(|again| format!("neither the new version ({error}) nor the one before ({again}) starts"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::temp_dir;
    use serde_json::json;

    fn exe() -> Vec<u8> {
        let mut content = b"MZ".to_vec();
        content.extend([0u8; 100]);
        content
    }

    fn asset_for(content: &[u8]) -> Asset {
        let digest: String = Sha256::digest(content).iter().map(|byte| format!("{byte:02x}")).collect();
        Asset {
            name: "UpdateCheck.exe".to_owned(),
            url: String::new(),
            size: Some(content.len() as u64),
            digest: Some(format!("sha256:{digest}")),
        }
    }

    #[test]
    fn once_installed_the_update_is_not_looked_for_again_before_the_restart() {
        // Also in a development build, which otherwise never updates, and without a data folder to read.
        INSTALLED.store(true, Ordering::SeqCst);
        let outcome = self_update(Path::new("Z:\\no such folder"));
        INSTALLED.store(false, Ordering::SeqCst);
        assert_eq!(outcome, Outcome::Installed);
    }

    #[test]
    fn the_version_before_comes_back_when_the_new_one_doesnt_start() {
        let dir = temp_dir("doesnt-start");
        let (exe, old) = (dir.join("App.exe"), dir.join("App.exe.old"));
        std::fs::write(&exe, "new").unwrap();
        std::fs::write(&old, "before").unwrap();
        // Neither is a program, so the one before is put back but doesn't start either.
        assert!(start_or_put_back(&exe, &[]).unwrap_err().starts_with("neither the new version"));
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "before");
        assert!(!old.exists());
        // With nothing to go back to, the error says where it was to be.
        assert!(start_or_put_back(&exe, &[]).unwrap_err().ends_with("App.exe.old"));
        assert!(exe.exists());
    }

    #[test]
    fn a_copy_notices_that_a_newer_version_took_its_place() {
        let dir = temp_dir("replaced");
        let (exe, last) = (dir.join("App.exe"), dir.join("last-update.txt"));
        let replaced = || was_replaced(&dir, &exe, "0.2.0");
        std::fs::write(with_suffix(&exe, ".old"), "before").unwrap();
        assert!(!replaced(), "nothing was ever updated");
        std::fs::write(&last, marker("v0.3.0", &exe)).unwrap();
        assert!(replaced());
        assert!(!was_replaced(&dir, &exe, "0.3.0"), "it is the new one");
        assert!(!was_replaced(&dir, &dir.join("Other.exe"), "0.2.0"), "another copy was updated");
        std::fs::remove_file(with_suffix(&exe, ".old")).unwrap();
        assert!(!replaced(), "the one before was put back");
    }

    #[test]
    fn an_update_of_one_copy_doesnt_hold_back_another() {
        let (usual, developer) =
            (Path::new(r"C:\Tools\UpdateCheck.exe"), Path::new(r"C:\Tools\UpdateCheckDeveloper.exe"));
        assert_eq!(marker("v0.3.0", usual), marker("v0.3.0", usual));
        assert_ne!(marker("v0.3.0", usual), marker("v0.3.0", developer));
        assert_ne!(marker("v0.3.0", usual), marker("v0.3.1", usual));
    }

    #[test]
    fn only_newer_numeric_versions_count_as_updates() {
        for (tag, installed, newer) in [
            ("v0.2.0", "0.1.0", true),
            ("v0.10.0", "0.9.0", true),
            ("v0.1.0", "0.1.0", false),
            ("v0.1", "0.1.0", false),
            ("v0.0.9", "0.1.0", false),
            ("nightly", "0.1.0", false),
            ("v1..2", "0.1.0", false),
        ] {
            assert_eq!(is_newer(tag, installed), newer, "{tag} vs {installed}");
        }
    }

    #[test]
    fn the_running_version_is_one_a_release_tag_compares_with() {
        assert!(parse_version(VERSION).is_some(), "{VERSION}");
        assert!(is_newer("v999.0.0", VERSION));
        assert!(!is_newer(&format!("v{VERSION}"), VERSION));
    }

    #[test]
    fn updates_come_only_from_the_apps_own_releases() {
        assert_eq!(releases_url(), "https://api.github.com/repos/Zorakidd/UpdateCheck/releases/latest");
    }

    #[test]
    fn verify_accepts_matching_download() {
        assert_eq!(verify(&exe(), &asset_for(&exe())), Ok(()));
    }

    #[test]
    fn verify_rejects_truncated_download() {
        let asset = asset_for(&exe());
        assert!(verify(&exe()[..50], &asset).unwrap_err().contains("incomplete"));
    }

    #[test]
    fn verify_rejects_non_executable() {
        let content = b"<html>".to_vec();
        assert!(verify(&content, &asset_for(&content)).unwrap_err().contains("not a Windows executable"));
    }

    #[test]
    fn verify_rejects_digest_mismatch() {
        let mut asset = asset_for(&exe());
        asset.digest = Some(format!("sha256:{}", "0".repeat(64)));
        assert!(verify(&exe(), &asset).unwrap_err().contains("doesn't match"));
    }

    #[test]
    fn verify_rejects_a_download_without_a_digest() {
        let mut asset = asset_for(&exe());
        asset.digest = None;
        assert!(verify(&exe(), &asset).unwrap_err().contains("without a SHA-256 digest"));
        asset.digest = Some("md5:abc".to_owned());
        assert!(verify(&exe(), &asset).unwrap_err().contains("without a SHA-256 digest"));
    }

    #[test]
    fn this_builds_own_exe_of_a_newer_release_is_picked() {
        let (own, other) = match crate::cleanup::DEVELOPER {
            true => ("UpdateCheckDeveloper.EXE", "UpdateCheck.exe"),
            false => ("UpdateCheck.EXE", "UpdateCheckDeveloper.exe"),
        };
        let release = json!({
            "tag_name": "v9.0.0",
            "assets": [
                {"name": "notes.txt", "browser_download_url": "https://example.com/notes.txt"},
                {"name": other, "browser_download_url": "https://example.com/other.exe"},
                {"name": own, "browser_download_url": "https://example.com/u.exe", "size": 5, "digest": "sha256:ab"},
            ],
        });
        let (tag, asset) = parse_release(&release, "0.2.0").unwrap().unwrap();
        assert_eq!(tag, "v9.0.0");
        assert_eq!(asset.url, "https://example.com/u.exe");
        assert_eq!(asset.size, Some(5));
        assert!(parse_release(&release, "9.0").unwrap().is_none());
        assert!(parse_release(&json!({"tag_name": "v9.0.0", "assets": []}), "0.2.0").unwrap().is_none());
    }

    /// An .exe in a folder of its own, standing in for the running one.
    fn installed_exe(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("update-check-test-{name}-{}", crate::state::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("UpdateCheck.exe");
        std::fs::write(&exe, b"MZ running").unwrap();
        exe
    }

    #[test]
    fn a_checked_download_takes_the_place_of_the_exe() {
        let exe_path = installed_exe("install");
        let mut asset = asset_for(&exe());
        asset.url = crate::http::tests::serve(exe(), Duration::ZERO);
        install(&asset, &exe_path).unwrap();
        assert_eq!(std::fs::read(&exe_path).unwrap(), exe());
        assert_eq!(std::fs::read(with_suffix(&exe_path, ".old")).unwrap(), b"MZ running");
        assert!(!with_suffix(&exe_path, ".new").exists());
        let _ = std::fs::remove_dir_all(exe_path.parent().unwrap());
    }

    #[test]
    fn a_download_that_fails_the_check_leaves_the_exe_alone() {
        let exe_path = installed_exe("reject");
        let mut asset = asset_for(&exe());
        asset.digest = Some(format!("sha256:{}", "0".repeat(64)));
        asset.url = crate::http::tests::serve(exe(), Duration::ZERO);
        assert!(install(&asset, &exe_path).unwrap_err().contains("doesn't match"));
        assert_eq!(std::fs::read(&exe_path).unwrap(), b"MZ running");
        assert!(!with_suffix(&exe_path, ".old").exists() && !with_suffix(&exe_path, ".new").exists());
        let _ = std::fs::remove_dir_all(exe_path.parent().unwrap());
    }

    #[test]
    fn a_swap_that_fails_leaves_no_download_behind() {
        let exe_path = installed_exe("swap");
        // A folder in the way of the old version's new name.
        std::fs::create_dir(with_suffix(&exe_path, ".old")).unwrap();
        let mut asset = asset_for(&exe());
        asset.url = crate::http::tests::serve(exe(), Duration::ZERO);
        assert!(install(&asset, &exe_path).is_err());
        assert_eq!(std::fs::read(&exe_path).unwrap(), b"MZ running");
        assert!(!with_suffix(&exe_path, ".new").exists());
        let _ = std::fs::remove_dir_all(exe_path.parent().unwrap());
    }
}
