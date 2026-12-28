//! Whether Windows finds the PC protected: what its Security Center says about virus protection and the firewall,
//! whichever programs take care of them.

use crate::{sandbox, system};

/// The providers to ask about, from wscapi.h.
const FIREWALL: u32 = 0x1;
const ANTIVIRUS: u32 = 0x4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Good,
    /// Turned off, out of date or put off.
    Attention,
    /// No clear answer, as on Windows Server or before the Security Center has started.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Protection {
    pub firewall: Health,
    pub antivirus: Health,
}

impl Protection {
    pub const UNKNOWN: Protection = Protection { firewall: Health::Unknown, antivirus: Health::Unknown };

    /// Takes some milliseconds, so not on the window's thread.
    pub fn read() -> Protection {
        Protection { firewall: ask("firewall health", FIREWALL), antivirus: ask("antivirus health", ANTIVIRUS) }
    }
}

fn ask(pretended: &str, provider: u32) -> Health {
    type Ask = unsafe extern "system" fn(u32, *mut i32) -> i32;
    match sandbox::pretended(pretended).as_deref() {
        Some("good") => return Health::Good,
        Some("attention") => return Health::Attention,
        Some(_) => return Health::Unknown,
        None => {}
    }
    // SAFETY: WscGetSecurityProviderHealth takes a DWORD and a pointer to an enum to write, and returns an HRESULT.
    let Some(ask) = (unsafe { system::system_function::<Ask>("wscapi.dll", c"WscGetSecurityProviderHealth") }) else {
        return Health::Unknown;
    };
    let mut value = 0;
    // SAFETY: `value` is a local of the enum's size, which the call only writes while it runs.
    let result = unsafe { ask(provider, &mut value) };
    health(result, value)
}

/// What an answer means. While the Security Center's service isn't running, the result is S_FALSE and the value
/// always "poor", which says nothing about the PC.
fn health(result: i32, value: i32) -> Health {
    match (result, value) {
        (0, 0) => Health::Good,
        (0, 2 | 3) => Health::Attention,
        _ => Health::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_answer_counts() {
        const S_FALSE: i32 = 1;
        const E_FAIL: i32 = 0x8000_4005_u32.cast_signed();
        for (result, value, expected) in [
            (0, 0, Health::Good),
            (0, 2, Health::Attention),
            (0, 3, Health::Attention),
            // Not watched by the Security Center.
            (0, 1, Health::Unknown),
            (S_FALSE, 2, Health::Unknown),
            (E_FAIL, 0, Health::Unknown),
        ] {
            assert_eq!(health(result, value), expected, "{result:#x} with {value}");
        }
    }

    #[test]
    #[ignore = "asks the PC it runs on"]
    fn what_this_pc_says() {
        println!("{:?}", Protection::read());
    }
}
