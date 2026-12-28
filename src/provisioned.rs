//! The apps Windows keeps for the whole PC and installs in every new account. Removing an app from an account
//! leaves that copy alone, so an administrator removes it as well. Accounts that have the app keep it, and the
//! Microsoft Store still installs it again.
//!
//! What Windows keeps is in its registry, which needs no administrator rights to read.

use serde_json::Value;

use crate::system::{self, Hive};
use crate::{machine, sandbox};

const KEPT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore\Applications";
/// What a sandbox goes by instead: the full names, with a space between them.
const PRETENDED: &str = "provisioned apps";

/// A package Windows keeps for new accounts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub family: String,
    /// With the version in it, as DISM wants it.
    full_name: String,
}

impl Package {
    /// From a full name such as Microsoft.BingWeather_4.54.63029.0_neutral_~_8wekyb3d8bbwe: the name, the version,
    /// the processor type, the resources and the publisher.
    fn new(full_name: &str) -> Option<Package> {
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '~');
        let parts: Vec<&str> = full_name.split('_').collect();
        let [name, version, _, _, publisher] = parts.as_slice() else { return None };
        (!name.is_empty() && !version.is_empty() && !publisher.is_empty() && parts.iter().all(|p| p.chars().all(plain)))
            .then(|| Package {
                name: (*name).to_owned(),
                family: format!("{name}_{publisher}"),
                full_name: full_name.to_owned(),
            })
    }

    /// The first number of its version.
    pub fn major(&self) -> u16 {
        let version = self.full_name.split('_').nth(1).unwrap_or_default();
        version.split('.').next().and_then(|major| major.parse().ok()).unwrap_or_default()
    }

    /// The call that removes it as administrator.
    pub fn removal(&self) -> Value {
        machine::dism("/Remove-ProvisionedAppxPackage", "/PackageName:", &self.full_name)
    }
}

/// What Windows keeps for new accounts now.
pub fn list() -> Vec<Package> {
    let names = match sandbox::pretended(PRETENDED) {
        Some(names) => names.split_whitespace().map(str::to_owned).collect(),
        None => system::reg_subkeys(Hive::LocalMachine, KEPT),
    };
    names.iter().filter_map(|name| Package::new(name)).collect()
}

/// In a sandbox, takes the packages off what Windows would keep.
pub fn pretend_removed(gone: &[Package]) {
    if gone.is_empty() {
        return;
    }
    let mut left: Vec<String> =
        list().into_iter().filter(|package| !gone.contains(package)).map(|package| package.full_name).collect();
    if left.is_empty() {
        // An empty value reads as none, which would bring back what the real Windows keeps.
        left.push("none".to_owned());
    }
    sandbox::pretend(PRETENDED, &left.join(" "));
}

#[cfg(test)]
pub mod tests {
    use serde_json::json;

    use super::*;

    pub fn package(name: &str) -> Package {
        package_of(name, "1.2.3.0")
    }

    pub fn package_of(name: &str, version: &str) -> Package {
        Package::new(&format!("{name}_{version}_neutral_~_8wekyb3d8bbwe")).unwrap()
    }

    #[test]
    fn a_full_name_tells_the_family_the_store_goes_by() {
        let full_name = "Microsoft.XboxGamingOverlay_7.326.11042.0_neutral_~_8wekyb3d8bbwe";
        let game_bar = Package::new(full_name).unwrap();
        assert_eq!(game_bar.name, "Microsoft.XboxGamingOverlay");
        assert_eq!(game_bar.family, "Microsoft.XboxGamingOverlay_8wekyb3d8bbwe");
        let removal = json!({
            "do": "F",
            "with": ["/Remove-ProvisionedAppxPackage", format!("/PackageName:{full_name}")],
        });
        assert_eq!(game_bar.removal(), removal);
        // One without resources has nothing between the last two underscores.
        assert_eq!(Package::new("A.B_1.0.0.0_x64__pub").unwrap().family, "A.B_pub");
    }

    #[test]
    fn a_full_name_tells_the_version() {
        for (version, major) in [("1.2.3.0", 1), ("2026.1209.2116.0", 2026), ("70000.1.0.0", 0), ("new", 0)] {
            assert_eq!(package_of("A.B", version).major(), major, "{version}");
        }
    }

    #[test]
    fn what_isnt_a_full_name_is_left_alone() {
        for name in ["", "A.B", "A.B_pub", "_1.0_x64__pub", "A.B_1.0_x64__", "A B_1.0_x64__pub", "A.B_1.0_x64_'_pub"] {
            assert_eq!(Package::new(name), None, "{name}");
        }
    }

    /// Reads what this PC keeps, without changing anything: `cargo test provisioned_here -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn provisioned_here() {
        for package in list() {
            let listed = crate::apps::known(&package.name).map_or("", |known| known.name);
            println!("{:<60} {listed}", package.family);
        }
    }
}
