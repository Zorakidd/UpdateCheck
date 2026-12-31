//! What Windows does to save power.

use windows_sys::Win32::System::Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES};

/// Whether hibernation is on, so Windows has the file that it needs for fast startup as well.
pub fn has_hibernation() -> bool {
    // SAFETY: A plain struct, which the call fills in.
    let mut can: SYSTEM_POWER_CAPABILITIES = unsafe { std::mem::zeroed() };
    // SAFETY: The pointer is to the struct above, which outlives the call.
    unsafe { GetPwrCapabilities(&mut can) && can.SystemS4 && can.HiberFilePresent }
}
