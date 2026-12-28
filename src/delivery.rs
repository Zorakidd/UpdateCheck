//! Delivery Optimization, "Allow downloads from other PCs" in Settings: whether Windows gets parts of its updates
//! from other PCs and sends them parts in return. The setting belongs to a service, so it is asked for through what
//! Windows offers for that, WMI, which starts no service and takes no administrator. The administrator's script in
//! `machine` changes it.

use std::time::{Duration, Instant};

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize,
    EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::{
    IWbemLocator, WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WbemLocator,
};
use windows::core::{BSTR, IUnknown, Param, w};

use crate::{applog, sandbox};

/// Updates come from Microsoft only.
pub const OFF: u8 = 0;
/// Also from PCs in the same network.
const NETWORK: u8 = 1;
/// Also from PCs on the internet.
const INTERNET: u8 = 3;

/// What a sandbox files the mode under.
const PRETENDED: &str = "delivery optimization";
/// How long to wait for the answer.
const TIMEOUT_MS: i32 = 5000;

/// The modes Settings can choose. The others are up to an organization.
pub fn can_set(mode: u8) -> bool {
    matches!(mode, OFF | NETWORK | INTERNET)
}

/// The mode now, None where Windows doesn't say.
pub fn mode() -> Option<u8> {
    if let Some(mode) = sandbox::pretended(PRETENDED) {
        return mode.parse().ok();
    }
    match ask() {
        Ok(mode) => mode,
        Err(error) => {
            applog::warning("delivery", format!("Couldn't ask for the download mode: {error:?}"));
            None
        }
    }
}

/// Waits a moment for the mode to be the one just set, and says whether another one stays in force. Where Windows
/// doesn't say which it is, nothing speaks against the new one.
pub fn stays_other_than(wanted: u8) -> bool {
    stays(wanted, Duration::from_secs(2), mode)
}

fn stays(wanted: u8, patience: Duration, mode: impl Fn() -> Option<u8>) -> bool {
    let started = Instant::now();
    while mode().is_some_and(|mode| mode != wanted) {
        if started.elapsed() >= patience {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

/// Writes down in a sandbox what the mode would be.
pub fn pretend(mode: u8) {
    sandbox::pretend(PRETENDED, &mode.to_string());
}

fn ask() -> windows::core::Result<Option<u8>> {
    // SAFETY: COM is started on this thread and stopped only if it started here, after `query` has dropped its last
    // interface. An error of its own holds no object of COM's once it is made from its code alone.
    unsafe {
        let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = query().map_err(|error| windows::core::Error::from_hresult(error.code()));
        if started {
            CoUninitialize();
        }
        result
    }
}

/// # Safety
///
/// COM is started on this thread.
unsafe fn query() -> windows::core::Result<Option<u8>> {
    // SAFETY: COM is started, says the caller. The slice and the variant are locals that outlive the calls they are
    // out-parameters of.
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let none = BSTR::new();
        let place = BSTR::from(r"ROOT\Microsoft\Windows\DeliveryOptimization");
        // Without a limit, a WMI that is broken would never answer. Windows' own is two minutes.
        let limit = WBEM_FLAG_CONNECT_USE_MAX_WAIT.0;
        let services = locator.ConnectServer(&place, &none, &none, &none, limit, &none, None)?;
        allow(&services)?;
        let answers = services.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT DownloadMode FROM MSFT_DeliveryOptimizationConfig"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )?;
        allow(&answers)?;
        let mut found = [None];
        let mut count = 0;
        answers.Next(TIMEOUT_MS, &mut found, &mut count).ok()?;
        let [Some(config)] = found else { return Ok(None) };
        let mut mode = VARIANT::default();
        config.Get(w!("DownloadMode"), 0, &mut mode, None, None)?;
        Ok(u32::try_from(&mode).ok().and_then(|mode| mode.try_into().ok()))
    }
}

/// Lets WMI answer in the user's name, without which it refuses. This holds for the very interface it is given, so
/// `proxy` has to be the one that is called and not one asked for anew.
///
/// # Safety
///
/// COM is started on this thread.
unsafe fn allow(proxy: impl Param<IUnknown>) -> windows::core::Result<()> {
    /// Windows' own sign-in, NTLM, and no further check of rights: what Microsoft gives for WMI.
    const SIGN_IN: u32 = 10;
    const RIGHTS: u32 = 0;
    // SAFETY: `proxy` is a live interface, and the rest are constants.
    unsafe {
        CoSetProxyBlanket(
            proxy,
            SIGN_IN,
            RIGHTS,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_modes_of_settings_can_be_set() {
        assert!([OFF, NETWORK, INTERNET].into_iter().all(can_set));
        // For a group of an organization's PCs, and the two without the service.
        assert!(![2, 99, 100].into_iter().any(can_set));
    }

    #[test]
    fn only_a_mode_that_is_read_and_stays_speaks_against_the_new_one() {
        let patience = Duration::from_millis(300);
        assert!(stays(OFF, patience, || Some(INTERNET)));
        assert!(!stays(OFF, patience, || Some(OFF)));
        // Not known: one question is enough.
        let asked = std::cell::Cell::new(0);
        let unread = || {
            asked.set(asked.get() + 1);
            None
        };
        assert!(!stays(OFF, patience, unread));
        assert_eq!(asked.get(), 1);
        // The new one takes a moment.
        let answers = std::cell::RefCell::new(vec![OFF, INTERNET]);
        assert!(!stays(OFF, patience, || answers.borrow_mut().pop()));
        assert!(answers.borrow().is_empty());
    }

    /// Asks this PC, which changes nothing: cargo nextest run --run-ignored only look_at_this_pcs_downloads --no-capture
    #[test]
    #[ignore]
    fn look_at_this_pcs_downloads() {
        for _ in 0..2 {
            let started = std::time::Instant::now();
            println!("mode {:?} in {:?}", ask(), started.elapsed());
        }
    }
}
