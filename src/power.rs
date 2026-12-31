//! How Windows saves power: whether it can hibernate, and the plan Set up picks. Only what holds on mains power is
//! set, as a PC with a battery isn't offered it.

use std::{io, ptr};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::System::Power::{
    ACCESS_AC_POWER_SETTING_INDEX, ACCESS_ACTIVE_SCHEME, ACCESS_SCHEME, GetPwrCapabilities, PowerEnumerate,
    PowerGetActiveScheme, PowerReadACValueIndex, PowerSetActiveScheme, PowerSettingAccessCheckEx,
    PowerWriteACValueIndex, SYSTEM_POWER_CAPABILITIES,
};
use windows_sys::Win32::System::Registry::KEY_WRITE;
use windows_sys::Win32::System::SystemServices::{
    GUID_MIN_POWER_SAVINGS, GUID_SLEEP_SUBGROUP, GUID_STANDBY_TIMEOUT, GUID_VIDEO_POWERDOWN_TIMEOUT,
    GUID_VIDEO_SUBGROUP,
};
use windows_sys::core::GUID;

use crate::changes::Step;
use crate::devices::guid_text;
use crate::{sandbox, services, system};

/// Windows' own plan for full speed, High performance.
const FAST: GUID = GUID_MIN_POWER_SAVINGS;

/// A part of how Windows saves power.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// After how many seconds the display goes off in the plan High performance, 0 for never.
    Display,
    /// The same for sleep.
    Sleep,
    /// The plan in use, by its id.
    Plan,
}

impl Part {
    /// The plan comes last, and so goes back first, as Windows takes up what is set in a plan when it begins to use it.
    const ALL: [Part; 3] = [Part::Display, Part::Sleep, Part::Plan];

    pub fn name(self) -> &'static str {
        match self {
            Part::Display => "display off after",
            Part::Sleep => "sleep after",
            Part::Plan => "plan",
        }
    }

    pub fn from_name(name: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|part| part.name() == name)
    }

    fn wanted(self) -> String {
        match self {
            Part::Display => "180".to_owned(),
            Part::Sleep => "0".to_owned(),
            Part::Plan => guid_text(&FAST),
        }
    }

    /// The ids of the setting and of the group it is in, or none for the plan itself.
    fn setting(self) -> Option<(GUID, GUID)> {
        match self {
            Part::Display => Some((GUID_VIDEO_SUBGROUP, GUID_VIDEO_POWERDOWN_TIMEOUT)),
            Part::Sleep => Some((GUID_SLEEP_SUBGROUP, GUID_STANDBY_TIMEOUT)),
            Part::Plan => None,
        }
    }

    /// Whether the user may set it. Windows lets everybody, unless a policy or an administrator says otherwise.
    fn is_free(self) -> bool {
        let (access, id) = match self.setting() {
            Some((_, setting)) => (ACCESS_AC_POWER_SETTING_INDEX, setting),
            None => (ACCESS_ACTIVE_SCHEME, FAST),
        };
        // SAFETY: The pointer is to the id above, which outlives the call.
        unsafe { PowerSettingAccessCheckEx(access, &id, KEY_WRITE) == ERROR_SUCCESS }
    }

    fn pretended(self) -> String {
        format!("power: {}", self.name())
    }
}

/// Whether hibernation is on, so Windows has the file that it needs for fast startup as well.
pub fn has_hibernation() -> bool {
    // SAFETY: A plain struct, which the call fills in.
    let mut can: SYSTEM_POWER_CAPABILITIES = unsafe { std::mem::zeroed() };
    // SAFETY: The pointer is to the struct above, which outlives the call.
    unsafe { GetPwrCapabilities(&mut can) && can.SystemS4 && can.HiberFilePresent }
}

/// The steps to what Set up wants, empty once all is so. None where it isn't offered: with a battery, without the
/// plan, as on a PC that stays online while it sleeps, and where an organization sets any of it.
pub fn steps() -> Option<Vec<Step>> {
    if services::has_battery() || !has_plan(&FAST) || !Part::ALL.into_iter().all(Part::is_free) {
        return None;
    }
    let step = |part: Part| Some(Step::Power { part, before: read(part)?, after: part.wanted() });
    let steps: Vec<Step> = Part::ALL.into_iter().map(step).collect::<Option<_>>()?;
    Some(
        steps
            .into_iter()
            .filter(|step| !matches!(step, Step::Power { before, after, .. } if before == after))
            .collect(),
    )
}

/// How the part is set now.
pub fn read(part: Part) -> Option<String> {
    if let Some(text) = sandbox::pretended(&part.pretended()) {
        return Some(text);
    }
    let Some((group, setting)) = part.setting() else { return Some(guid_text(&plan_in_use()?)) };
    let mut value = 0;
    // SAFETY: Every pointer is to a value that outlives the call.
    let code = unsafe { PowerReadACValueIndex(ptr::null_mut(), &FAST, &group, &setting, &mut value) };
    (code == ERROR_SUCCESS).then(|| value.to_string())
}

pub fn set(part: Part, to: &str) -> io::Result<()> {
    if sandbox::on() {
        sandbox::pretend(&part.pretended(), to);
        return Ok(());
    }
    // No test may change how this PC saves power.
    if cfg!(test) {
        return Err(io::Error::other("not in a test"));
    }
    let unknown = || io::Error::other(format!("{to:?} is unknown"));
    let Some((group, setting)) = part.setting() else { return use_plan(&id_of(to).ok_or_else(unknown)?) };
    let value: u32 = to.parse().map_err(|_| unknown())?;
    // SAFETY: Every pointer is to a value that outlives the call.
    done(unsafe { PowerWriteACValueIndex(ptr::null_mut(), &FAST, &group, &setting, value) })?;
    // A plan in use has to be picked once more to go by it.
    match plan_in_use() {
        Some(plan) if guid_text(&plan) == guid_text(&FAST) => use_plan(&FAST),
        _ => Ok(()),
    }
}

fn plan_in_use() -> Option<GUID> {
    let mut plan: *mut GUID = ptr::null_mut();
    // SAFETY: The pointer is to the one above, which outlives the call.
    if unsafe { PowerGetActiveScheme(ptr::null_mut(), &mut plan) } != ERROR_SUCCESS || plan.is_null() {
        return None;
    }
    // SAFETY: The call succeeded and gave an id, which is copied before it is freed.
    let id = unsafe { *plan };
    // SAFETY: The id is from the call above, which leaves it to the caller to free it once.
    unsafe { LocalFree(plan.cast()) };
    Some(id)
}

fn use_plan(plan: &GUID) -> io::Result<()> {
    // SAFETY: The pointer is to an id that outlives the call.
    done(unsafe { PowerSetActiveScheme(ptr::null_mut(), plan) })
}

/// Whether the PC has the plan. Reading from one it doesn't have can still give Windows' defaults.
fn has_plan(plan: &GUID) -> bool {
    let next = |index: u32| {
        let mut id = GUID::from_u128(0);
        let mut size = size_of::<GUID>() as u32;
        let (none, buffer) = (ptr::null(), ptr::from_mut(&mut id).cast());
        // SAFETY: The buffer is an id of the size given, and both outlive the call.
        let code = unsafe { PowerEnumerate(ptr::null_mut(), none, none, ACCESS_SCHEME, index, buffer, &mut size) };
        (code == ERROR_SUCCESS).then(|| guid_text(&id))
    };
    (0..).map_while(next).any(|id| id == guid_text(plan))
}

/// The id a text of `guid_text` stands for.
fn id_of(text: &str) -> Option<GUID> {
    let id = u128::from_str_radix(&text.replace(['{', '}', '-'], ""), 16).ok().map(GUID::from_u128)?;
    (guid_text(&id) == text).then_some(id)
}

fn done(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS { Ok(()) } else { Err(system::os_error(code)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_is_found_again_by_its_text() {
        let text = guid_text(&FAST);
        assert_eq!(text, "{8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c}");
        assert_eq!(id_of(&text).map(|id| guid_text(&id)), Some(text));
        for wrong in
            ["", "{}", "8c5e7fda", "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c", "{8c5e7fda-e8bf-4a96-9a85-a6e23a8c635}"]
        {
            assert!(id_of(wrong).is_none(), "{wrong}");
        }
    }

    #[test]
    fn the_plan_comes_after_what_is_set_in_it() {
        assert_eq!(Part::ALL.last(), Some(&Part::Plan));
        assert!(Part::ALL.into_iter().all(|part| Part::from_name(part.name()) == Some(part)));
        assert_eq!(Part::from_name("sleep"), None);
    }

    /// Reads only.
    #[test]
    #[ignore = "shows how this PC saves power"]
    fn look_at_this_pc() {
        for part in Part::ALL {
            println!("{}: {:?}, wanted {}, free {}", part.name(), read(part), part.wanted(), part.is_free());
        }
        println!("plan there {}, hibernation {}, left {:?}", has_plan(&FAST), has_hibernation(), steps());
    }
}
