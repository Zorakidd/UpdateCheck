//! Whether Windows finds the PC protected: what its Security Center says about virus protection and the firewall,
//! whichever programs take care of them.

use chrono::TimeDelta;
use windows_sys::Win32::Foundation::S_FALSE;

use crate::services::{self, Start};
use crate::{sandbox, state, system};

/// The providers to ask about, from wscapi.h.
const FIREWALL: u32 = 0x1;
const ANTIVIRUS: u32 = 0x4;
/// How long after Windows the Security Center may start. Its service is one of those that wait until the PC is less busy.
const STARTS_WITHIN: TimeDelta = TimeDelta::minutes(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Good,
    /// Turned off, out of date or put off.
    Attention,
    /// No clear answer, as on Windows Server or with the Security Center turned off.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Protection {
    pub firewall: Health,
    pub antivirus: Health,
}

impl Protection {
    pub const UNKNOWN: Protection = Protection { firewall: Health::Unknown, antivirus: Health::Unknown };

    /// Takes some milliseconds, so not on the window's thread. None while the Security Center still has to start.
    pub fn read() -> Option<Protection> {
        let starting = || may_start() && state::local_now() - services::last_restart() < STARTS_WITHIN;
        Protection::from_answers(ask("firewall health", FIREWALL), ask("antivirus health", ANTIVIRUS), starting)
    }

    fn from_answers(
        firewall: Option<Health>,
        antivirus: Option<Health>,
        starting: impl FnOnce() -> bool,
    ) -> Option<Protection> {
        match (firewall, antivirus) {
            (Some(firewall), Some(antivirus)) => Some(Protection { firewall, antivirus }),
            _ if starting() => None,
            _ => Some(Protection::UNKNOWN),
        }
    }
}

/// Whether the Security Center can start on this PC. A server has none, and some guides turn it off.
pub fn may_start() -> bool {
    services::start_of("wscsvc").is_some_and(|start| start != Start::Disabled)
}

/// None if the Security Center isn't running.
fn ask(pretended: &str, provider: u32) -> Option<Health> {
    type Ask = unsafe extern "system" fn(u32, *mut i32) -> i32;
    match sandbox::pretended(pretended).as_deref() {
        Some("good") => return Some(Health::Good),
        Some("attention") => return Some(Health::Attention),
        Some(_) => return Some(Health::Unknown),
        None => {}
    }
    // SAFETY: WscGetSecurityProviderHealth takes a DWORD and a pointer to an enum to write, and returns an HRESULT.
    let Some(ask) = (unsafe { system::system_function::<Ask>("wscapi.dll", c"WscGetSecurityProviderHealth") }) else {
        return Some(Health::Unknown);
    };
    let mut value = 0;
    // SAFETY: `value` is a local of the enum's size, which the call only writes while it runs.
    let result = unsafe { ask(provider, &mut value) };
    health(result, value)
}

/// What an answer means. While the Security Center's service isn't running, the result is S_FALSE and the value
/// always "poor", which says nothing about the PC.
fn health(result: i32, value: i32) -> Option<Health> {
    match (result, value) {
        (S_FALSE, _) => None,
        (0, 0) => Some(Health::Good),
        (0, 2 | 3) => Some(Health::Attention),
        _ => Some(Health::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_answer_counts() {
        const E_FAIL: i32 = 0x8000_4005_u32.cast_signed();
        for (result, value, expected) in [
            (0, 0, Some(Health::Good)),
            (0, 2, Some(Health::Attention)),
            (0, 3, Some(Health::Attention)),
            // Not watched by the Security Center.
            (0, 1, Some(Health::Unknown)),
            (S_FALSE, 2, None),
            (E_FAIL, 0, Some(Health::Unknown)),
        ] {
            assert_eq!(health(result, value), expected, "{result:#x} with {value}");
        }
    }

    /// The checklist would tick off its steps for good, going by what is left to look at.
    #[test]
    fn a_security_center_that_is_starting_is_waited_for() {
        let good = Some(Health::Good);
        let both = Protection { firewall: Health::Good, antivirus: Health::Good };
        for (firewall, antivirus, starting, expected) in [
            (good, good, true, Some(both)),
            (None, None, true, None),
            // It started between the two questions.
            (None, good, true, None),
            (None, None, false, Some(Protection::UNKNOWN)),
        ] {
            let found = Protection::from_answers(firewall, antivirus, || starting);
            assert_eq!(found, expected, "{firewall:?}, {antivirus:?}, starting: {starting}");
        }
    }

    #[test]
    #[ignore = "asks the PC it runs on"]
    fn what_this_pc_says() {
        println!("{:?}", Protection::read());
    }
}
