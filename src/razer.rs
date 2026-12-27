//! The services Razer Synapse brings along and works without. An update of Synapse may have them start with Windows
//! again.

use crate::changes::Step;
use crate::services::{self, Start};
use crate::system::{self, Hive};

/// Each with a part of its program's path, as names like RGS could be another maker's too. Two services stay for
/// the lighting, Razer Chroma SDK Server and Razer Chroma SDK Service, and Razer Elevation Service because Synapse
/// needs it.
const EXTRAS: [(&str, &str); 7] = [
    // Vibration that follows a game, on headsets, seat cushions and controllers with Sensa.
    ("HapticService", "Interhaptics"),
    // Screen Sync and Mood Analyzer for the lighting, and Impact Engine for vibration.
    ("RazerExperienceService", "RazerExperienceService"),
    // Finds the games on the PC, so that a profile can switch with one.
    (GAME_MANAGER, "GameManagerService3"),
    ("Razer Chroma SDK Diagnostic Service", "RzDiagnosticService"),
    // Shows a streamer's lighting to who is watching.
    ("Razer Chroma Stream Server", "RzChromaStreamServer"),
    // Updates only itself, and sends usage data.
    ("RGS", "RGSUpdater"),
    // Loads modules of WYVRN, Razer's platform for the makers of games.
    ("WYVRN Service", "WYVRN"),
];

const GAME_MANAGER: &str = "Razer Game Manager Service 3";

/// Services of Synapse 3, which doesn't start without the game manager, and of Razer Cortex, whose library it fills.
const NEED_GAME_MANAGER: [&str; 2] = ["Razer Synapse Service", "CortexLauncherService"];

/// Whether it is one of the services this app turns off.
pub fn is_extra(service: &str) -> bool {
    EXTRAS.iter().any(|(name, _)| name.eq_ignore_ascii_case(service))
}

/// Those on this PC that nothing else here needs, and how each starts.
fn found() -> Vec<(&'static str, Start)> {
    let program =
        |name: &str| system::reg_string(Hive::LocalMachine, &format!(r"{}\{name}", services::SERVICES), "ImagePath");
    let installed = |service: &str| services::start_of(service).is_some();
    let found = |&(name, part): &(&'static str, &str)| {
        let razers = program(name)?.to_lowercase().contains(&part.to_lowercase());
        (razers && !needed(name, installed)).then(|| services::start_of(name)).flatten().map(|start| (name, start))
    };
    EXTRAS.iter().filter_map(found).collect()
}

/// Whether another of Razer's programs on the PC needs the service.
fn needed(name: &str, installed: impl Fn(&str) -> bool) -> bool {
    name == GAME_MANAGER && NEED_GAME_MANAGER.into_iter().any(installed)
}

/// Whether all of them are off. None without any.
pub fn extras_off() -> Option<bool> {
    all_off(&found())
}

fn all_off(services: &[(&str, Start)]) -> Option<bool> {
    (!services.is_empty()).then(|| services.iter().all(|(_, start)| *start == Start::Disabled))
}

/// What turns off those that are still on.
pub fn steps() -> Vec<Step> {
    steps_for(&found())
}

fn steps_for(services: &[(&str, Start)]) -> Vec<Step> {
    let on = services.iter().filter(|(_, start)| *start != Start::Disabled);
    on.map(|&(name, before)| Step::Service { name: name.to_owned(), before, after: Start::Disabled }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_still_on_is_turned_off() {
        assert_eq!(all_off(&[]), None);
        let mut services = [("RGS", Start::Auto), ("HapticService", Start::Disabled), ("WYVRN Service", Start::Manual)];
        assert_eq!(all_off(&services), Some(false));
        let step = |name: &str, before| Step::Service { name: name.to_owned(), before, after: Start::Disabled };
        assert_eq!(steps_for(&services), [step("RGS", Start::Auto), step("WYVRN Service", Start::Manual)]);
        services = services.map(|(name, _)| (name, Start::Disabled));
        assert_eq!(all_off(&services), Some(true));
        assert!(steps_for(&services).is_empty());
    }

    #[test]
    fn what_synapse_needs_stays() {
        for (name, _) in EXTRAS {
            assert!(is_extra(name) && services::changes_service(name), "{name}");
        }
        let needed = [
            "Razer Chroma SDK Server",
            "Razer Chroma SDK Service",
            "Razer Elevation Service",
            "Razer Synapse Service",
            "Razer Game Manager Service",
        ];
        for name in needed {
            assert!(!is_extra(name) && !services::changes_service(name), "{name}");
        }
    }

    #[test]
    fn the_game_manager_stays_with_synapse_3_and_cortex() {
        let kept_with = |other: &str| {
            let kept = EXTRAS.iter().map(|(name, _)| *name).filter(|name| needed(name, |service| service == other));
            kept.collect::<Vec<_>>()
        };
        assert_eq!(kept_with("Razer Synapse Service"), ["Razer Game Manager Service 3"]);
        assert_eq!(kept_with("CortexLauncherService"), ["Razer Game Manager Service 3"]);
        assert!(kept_with("Razer Chroma SDK Service").is_empty());
    }
}
