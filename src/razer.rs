//! The services Razer Synapse brings along and works without. Each update of Synapse has them start with Windows
//! again.

use crate::changes::Step;
use crate::services::{self, Start};
use crate::system::{self, Hive};

/// Each with a part of its program's path, as names like RGS could be another maker's too. Two services stay for
/// the lighting, Razer Chroma SDK Server and Razer Chroma SDK Service, and Razer Elevation Service because Synapse
/// needs it. So does the game manager of Synapse 3, which that one doesn't start without: it goes by another name.
const EXTRAS: [(&str, &str); 7] = [
    // Vibration in games.
    ("HapticService", "Interhaptics"),
    ("RazerExperienceService", "RazerExperienceService"),
    // Keeps track of the games on the PC.
    ("Razer Game Manager Service 3", "GameManagerService3"),
    ("Razer Chroma SDK Diagnostic Service", "RzDiagnosticService"),
    // Shows a streamer's lighting to who is watching.
    ("Razer Chroma Stream Server", "RzChromaStreamServer"),
    // Updates only itself, and sends usage data.
    ("RGS", "RGSUpdater"),
    ("WYVRN Service", "WYVRN"),
];

/// Whether it is one of the services this app turns off.
pub fn is_extra(service: &str) -> bool {
    EXTRAS.iter().any(|(name, _)| name.eq_ignore_ascii_case(service))
}

/// Those on this PC, and how each starts.
fn found() -> Vec<(&'static str, Start)> {
    let program =
        |name: &str| system::reg_string(Hive::LocalMachine, &format!(r"{}\{name}", services::SERVICES), "ImagePath");
    let found = |&(name, part): &(&'static str, &str)| {
        let razers = program(name)?.to_lowercase().contains(&part.to_lowercase());
        razers.then(|| services::start_of(name)).flatten().map(|start| (name, start))
    };
    EXTRAS.iter().filter_map(found).collect()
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
}
