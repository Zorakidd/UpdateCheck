//! Hibernation, fast startup and the power plan: the Power area of the Tidy up tab. Each can be put back, and on a
//! PC with a battery all of it is better left on.

use std::io;

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::System::Power::{
    ACCESS_SCHEME, GetPwrCapabilities, PowerEnumerate, PowerGetActiveScheme, PowerSetActiveScheme,
    SYSTEM_POWER_CAPABILITIES,
};
use windows_sys::core::GUID;

use crate::changes::{self, Step};
use crate::system::{self, Hive, RegData};
use crate::tidy::{Control, Group, Item, Preview};
use crate::{machine, sandbox};

pub const FAST_STARTUP_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Power";
pub const FAST_STARTUP: &str = "HiberbootEnabled";
const POWER_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Power";

/// The items' ids.
const HIBERNATION: &str = "hibernation";
const FULL_FILE: &str = "full-hibernation-file";
const FAST: &str = "fast-startup";
const PLAN: &str = "power-plan";

/// What Windows keeps ready to save the PC's memory to the drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hibernation {
    Off,
    /// A smaller file that only does for fast startup.
    Reduced,
    Full,
}

impl Hibernation {
    /// What powercfg and the list of changes call it.
    pub fn word(self) -> &'static str {
        match self {
            Hibernation::Off => "off",
            Hibernation::Reduced => "reduced",
            Hibernation::Full => "full",
        }
    }

    pub fn from_word(word: &str) -> Option<Hibernation> {
        [Hibernation::Off, Hibernation::Reduced, Hibernation::Full].into_iter().find(|state| state.word() == word)
    }
}

/// One of the plans every Windows has the same id for. No other is ever switched to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Balanced,
    High,
    Ultimate,
}

impl Plan {
    const ALL: [Plan; 3] = [Plan::Balanced, Plan::High, Plan::Ultimate];

    pub fn word(self) -> &'static str {
        match self {
            Plan::Balanced => "balanced",
            Plan::High => "high performance",
            Plan::Ultimate => "ultimate performance",
        }
    }

    pub fn from_word(word: &str) -> Option<Plan> {
        Plan::ALL.into_iter().find(|plan| plan.word() == word)
    }

    fn id(self) -> GUID {
        GUID::from_u128(match self {
            Plan::Balanced => 0x381b4222_f694_41f0_9685_ff5bb260df2e,
            Plan::High => 0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c,
            Plan::Ultimate => 0xe9a42b02_d5df_448d_aa00_03f14749eb61,
        })
    }

    fn from_id(id: &GUID) -> Option<Plan> {
        let parts = |id: &GUID| (id.data1, id.data2, id.data3, id.data4);
        Plan::ALL.into_iter().find(|plan| parts(&plan.id()) == parts(id))
    }
}

/// What the area is about, on this PC right now.
struct Seen {
    /// None where the PC can't hibernate at all.
    hibernation: Option<Hibernation>,
    /// The size of the file for it.
    file: u64,
    /// Someone set the file's size by hand, so Windows wouldn't make it smaller.
    own_size: bool,
    fast_startup: bool,
    battery: bool,
    /// None for one the maker of the PC or the user made.
    plan: Option<Plan>,
    has_high: bool,
}

impl Seen {
    fn now() -> Seen {
        let can = capabilities();
        let hibernation = hibernation();
        Seen {
            hibernation,
            file: file_size(hibernation),
            own_size: system::reg_dword(Hive::LocalMachine, POWER_KEY, "HiberFileSizePercent").unwrap_or(0) != 0,
            fast_startup: machine::value(FAST_STARTUP_KEY, FAST_STARTUP) == Some(RegData::dword(1)),
            battery: can.is_none_or(|can| can.SystemBatteriesPresent || can.LidPresent),
            plan: plan(),
            has_high: has_plan(Plan::High),
        }
    }
}

fn capabilities() -> Option<SYSTEM_POWER_CAPABILITIES> {
    let mut can = SYSTEM_POWER_CAPABILITIES::default();
    // SAFETY: Windows fills in the local struct and keeps nothing.
    unsafe { GetPwrCapabilities(&mut can) }.then_some(can)
}

/// None where the PC can't hibernate, or Windows doesn't say.
pub fn hibernation() -> Option<Hibernation> {
    if let Some(word) = sandbox::pretended(HIBERNATION) {
        return Hibernation::from_word(&word);
    }
    let can = capabilities()?;
    match (can.HiberFilePresent, can.HiberFileType) {
        (true, 1) => Some(Hibernation::Reduced),
        (true, _) => Some(Hibernation::Full),
        (false, _) => can.SystemS4.then_some(Hibernation::Off),
    }
}

/// For the sandbox, where nothing happens to the file.
pub fn pretend_hibernation(state: Hibernation) {
    sandbox::pretend(HIBERNATION, state.word());
}

fn file_size(state: Option<Hibernation>) -> u64 {
    let mut file = std::env::var_os("SystemDrive").unwrap_or_else(|| "C:".into());
    file.push(r"\hiberfil.sys");
    // Windows holds the file open, but its folder still tells the size.
    let size = std::fs::metadata(file).map_or(0, |file| file.len());
    match (sandbox::on(), state) {
        (true, None | Some(Hibernation::Off)) => 0,
        (true, Some(Hibernation::Reduced)) => size / 2,
        _ => size,
    }
}

/// The plan in use, if it is one every Windows knows.
pub fn plan() -> Option<Plan> {
    if let Some(word) = sandbox::pretended(PLAN) {
        return Plan::from_word(&word);
    }
    let mut active: *mut GUID = std::ptr::null_mut();
    // SAFETY: On success Windows gives a GUID of its own, which is copied before it is freed the way it asks for.
    unsafe {
        if PowerGetActiveScheme(std::ptr::null_mut(), &mut active) != ERROR_SUCCESS || active.is_null() {
            return None;
        }
        let id = *active;
        LocalFree(active.cast());
        Plan::from_id(&id)
    }
}

fn has_plan(plan: Plan) -> bool {
    (0..64)
        .map_while(|index| {
            let (mut id, mut size) = (GUID::default(), size_of::<GUID>() as u32);
            let null = std::ptr::null();
            // SAFETY: Windows writes at most `size` bytes, the size of the local GUID.
            let result = unsafe {
                PowerEnumerate(std::ptr::null_mut(), null, null, ACCESS_SCHEME, index, (&raw mut id).cast(), &mut size)
            };
            (result == ERROR_SUCCESS).then_some(id)
        })
        .any(|id| Plan::from_id(&id) == Some(plan))
}

/// Switches to the plan, as Settings does. It needs no administrator.
pub fn set_plan(plan: Plan) -> io::Result<()> {
    if sandbox::on() {
        sandbox::pretend(PLAN, plan.word());
        return Ok(());
    }
    if cfg!(test) {
        return Err(io::Error::other("a test never switches the plan"));
    }
    // SAFETY: The GUID outlives the call.
    match unsafe { PowerSetActiveScheme(std::ptr::null_mut(), &plan.id()) } {
        ERROR_SUCCESS => Ok(()),
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

pub fn items() -> Vec<Item> {
    items_for(&Seen::now())
}

fn items_for(seen: &Seen) -> Vec<Item> {
    let group = if seen.battery { Group::Keep } else { Group::Choice };
    let item = |id: &str, name: &str, about: &str, fact: String, on: bool, group, preview| Item {
        id: id.to_owned(),
        name: name.to_owned(),
        about: about.to_owned(),
        fact,
        control: Control::Switch(on),
        group,
        preview,
    };
    let mut items = Vec::new();
    let size = system::size(seen.file);
    if let Some(state) = seen.hibernation {
        let on = state != Hibernation::Off;
        let back = if state == Hibernation::Reduced {
            "Undo it under Changes. Turning it on again here makes the file larger, so there is room to hibernate."
        } else if seen.own_size {
            "Turn it on again here. Windows makes the file anew, but the size you set yourself may be gone."
        } else {
            "Turn it on again here. Windows makes the file anew."
        };
        let mut cost = "\u{201c}Hibernate\u{201d} is gone from the Start menu, and without fast startup the PC takes \
                        a little longer to start."
            .to_owned();
        if seen.battery {
            cost.push_str(" If the battery runs empty while the PC sleeps, unsaved work is lost.");
        }
        items.push(item(
            HIBERNATION,
            "Hibernation",
            "Saves what is open to the drive, so the PC can be fully off and go on where it was. Fast startup needs it \
             too.",
            if on && seen.file > 0 { format!("Its file takes {size}.") } else { String::new() },
            on,
            group,
            Preview {
                happens: "Turns off hibernation and fast startup. Windows deletes the file it keeps for them."
                    .to_owned(),
                gain: format!("Frees {size}. Sleep still works."),
                cost,
                back: back.to_owned(),
                on: "Windows makes room for hibernating on the drive again, and fast startup works again if it is on."
                    .to_owned(),
                admin: true,
                ..Preview::default()
            },
        ));
    }
    let on = seen.hibernation.is_some_and(|state| state != Hibernation::Off);
    // The smaller file does for nothing but fast startup.
    if on && seen.fast_startup && !seen.own_size {
        let full = seen.hibernation == Some(Hibernation::Full);
        items.push(item(
            FULL_FILE,
            "Full-size hibernation file",
            "Large enough to hibernate. Fast startup alone needs only about half of it.",
            String::new(),
            full,
            group,
            Preview {
                happens: "Windows makes the file smaller, so there is only room for fast startup.".to_owned(),
                gain: format!("Frees about {}. The PC starts as fast as before.", system::size(seen.file / 2)),
                cost: "\u{201c}Hibernate\u{201d} is gone from the Start menu.".to_owned(),
                back: "Turn it on again here.".to_owned(),
                on: "Windows makes the file larger again, so the PC can hibernate.".to_owned(),
                admin: true,
                ..Preview::default()
            },
        ));
    }
    if on {
        items.push(item(
            FAST,
            "Fast startup",
            "When you shut down, Windows saves its core to the drive and loads it at the next start.",
            String::new(),
            seen.fast_startup,
            group,
            Preview {
                happens: "Shutting down ends Windows completely, as restarting always does.".to_owned(),
                gain: "Every start is a fresh one. That helps if a device or driver acts up after a start, or if \
                       another system on this PC uses the same drives."
                    .to_owned(),
                cost: "The PC takes a little longer to start.".to_owned(),
                back: "Turn it on again here, or in Control Panel > Power Options.".to_owned(),
                on: "Windows saves its core when you shut down, so the next start is quicker.".to_owned(),
                admin: true,
                ..Preview::default()
            },
        ));
    }
    let fast = matches!(seen.plan, Some(Plan::High | Plan::Ultimate));
    if fast || (seen.plan == Some(Plan::Balanced) && seen.has_high) {
        let name = if seen.plan == Some(Plan::Ultimate) { "Ultimate" } else { "High" };
        // The switch here only knows the plan Windows has for everyone.
        let back = if seen.plan == Some(Plan::Ultimate) || !seen.has_high {
            "Undo it under Changes, or pick the plan in Control Panel > Power Options."
        } else {
            "Turn it on again here, or in Control Panel > Power Options."
        };
        items.push(item(
            PLAN,
            &format!("{name} performance power plan"),
            "Keeps the processor close to full speed, even when there is little to do.",
            String::new(),
            fast,
            Group::Choice,
            Preview {
                happens: "Switches to the Balanced plan, which is what Windows comes with.".to_owned(),
                gain: "Less electricity and heat while the PC has little to do. How much depends on the PC.".to_owned(),
                cost: "The processor needs a moment to get to full speed. If you play games, it can cost frames, so \
                       better leave it on."
                    .to_owned(),
                back: back.to_owned(),
                on: "Switches to the High performance plan. The PC uses more electricity.".to_owned(),
                ..Preview::default()
            },
        ));
    }
    items
}

/// Turns the items on or off. Returns what to say about it.
pub fn run(items: &[Item], on: bool) -> Result<String, String> {
    let seen = Seen::now();
    let word = if on { "on" } else { "off" };
    let steps: Vec<Step> = items.iter().filter_map(|item| step(&seen, &item.id, on)).collect();
    let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
    let names = crate::apps::and_list(&names);
    if steps.is_empty() {
        return Ok(format!("Nothing to do: {names} {word} already."));
    }
    let preview = |item: &Item| if on { item.preview.on.clone() } else { item.preview.happens.clone() };
    let detail = items.first().map(preview).unwrap_or_default();
    changes::journal().apply(&format!("Turned {word} {names}"), &detail, steps)?;
    let verb = if items.len() == 1 { "is" } else { "are" };
    Ok(format!("{names} {verb} {word} now. Undo is under Changes."))
}

/// What turning the item on or off changes, or None if it is that way already.
fn step(seen: &Seen, id: &str, on: bool) -> Option<Step> {
    match id {
        HIBERNATION | FULL_FILE => {
            let before = seen.hibernation?;
            let after = match (on, id) {
                (true, _) if before == Hibernation::Off || id == FULL_FILE => Hibernation::Full,
                (false, HIBERNATION) => Hibernation::Off,
                (false, _) if before == Hibernation::Full => Hibernation::Reduced,
                _ => before,
            };
            (before != after).then_some(Step::Hibernation { before, after })
        }
        FAST => {
            let before = machine::value(FAST_STARTUP_KEY, FAST_STARTUP);
            let after = Some(RegData::dword(u32::from(on)));
            (before != after).then(|| Step::Machine {
                key: FAST_STARTUP_KEY.to_owned(),
                value: FAST_STARTUP.to_owned(),
                before,
                after,
            })
        }
        PLAN => {
            let before = seen.plan?;
            let after = match (on, before) {
                (false, _) => Plan::Balanced,
                (true, Plan::Balanced) => Plan::High,
                (true, _) => before,
            };
            (before != after).then_some(Step::PowerPlan { before, after })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen() -> Seen {
        Seen {
            hibernation: Some(Hibernation::Full),
            file: 12 << 30,
            own_size: false,
            fast_startup: true,
            battery: false,
            plan: Some(Plan::High),
            has_high: true,
        }
    }

    fn ids(seen: &Seen) -> Vec<String> {
        items_for(seen).into_iter().map(|item| item.id).collect()
    }

    #[test]
    fn only_what_makes_sense_on_this_pc_is_there() {
        assert_eq!(ids(&seen()), [HIBERNATION, FULL_FILE, FAST, PLAN]);
        assert_eq!(ids(&Seen { hibernation: Some(Hibernation::Off), file: 0, ..seen() }), [HIBERNATION, PLAN]);
        assert_eq!(ids(&Seen { hibernation: None, plan: None, ..seen() }), [""; 0]);
        // Without fast startup a small file would do for nothing, and a size of one's own stays.
        assert_eq!(ids(&Seen { fast_startup: false, ..seen() }), [HIBERNATION, FAST, PLAN]);
        assert_eq!(ids(&Seen { own_size: true, ..seen() }), [HIBERNATION, FAST, PLAN]);
        assert_eq!(ids(&Seen { plan: Some(Plan::Balanced), has_high: false, ..seen() }).len(), 3);
    }

    #[test]
    fn a_laptop_is_told_to_leave_it_on() {
        let items = items_for(&Seen { battery: true, ..seen() });
        assert!(items.iter().filter(|item| item.id != PLAN).all(|item| item.group == Group::Keep));
        assert!(items[0].preview.cost.contains("battery"));
        assert!(items_for(&seen()).iter().all(|item| item.group == Group::Choice && !item.recommended()));
    }

    #[test]
    fn the_way_back_leads_to_what_was_there() {
        let back = |seen: Seen, id: &str| {
            let item = items_for(&seen).into_iter().find(|item| item.id == id).unwrap();
            item.preview.back
        };
        assert!(back(seen(), HIBERNATION).starts_with("Turn it on again here."));
        assert!(back(Seen { own_size: true, ..seen() }, HIBERNATION).contains("the size you set"));
        // Here it would come back as another one.
        assert!(back(Seen { hibernation: Some(Hibernation::Reduced), ..seen() }, HIBERNATION).starts_with("Undo it"));
        assert!(back(seen(), PLAN).starts_with("Turn it on again here"));
        assert!(back(Seen { plan: Some(Plan::Ultimate), ..seen() }, PLAN).starts_with("Undo it"));
        assert!(back(Seen { has_high: false, ..seen() }, PLAN).starts_with("Undo it"));
    }

    #[test]
    fn switches_go_there_and_back() {
        use Hibernation::{Full, Off, Reduced};
        let hibernation = |before, id, on| match step(&Seen { hibernation: Some(before), ..seen() }, id, on) {
            Some(Step::Hibernation { before: from, after }) => {
                assert_eq!(from, before);
                Some(after)
            }
            None => None,
            other => panic!("{other:?}"),
        };
        assert_eq!(hibernation(Full, HIBERNATION, false), Some(Off));
        assert_eq!(hibernation(Reduced, HIBERNATION, false), Some(Off));
        assert_eq!(hibernation(Off, HIBERNATION, true), Some(Full));
        assert_eq!(hibernation(Reduced, HIBERNATION, true), None);
        assert_eq!(hibernation(Full, FULL_FILE, false), Some(Reduced));
        assert_eq!(hibernation(Reduced, FULL_FILE, true), Some(Full));
        assert_eq!(hibernation(Off, FULL_FILE, false), None);
        let plan = |before, on| step(&Seen { plan: Some(before), ..seen() }, PLAN, on);
        let to = |before, after| Some(Step::PowerPlan { before, after });
        assert_eq!(plan(Plan::Ultimate, false), to(Plan::Ultimate, Plan::Balanced));
        assert_eq!(plan(Plan::Balanced, true), to(Plan::Balanced, Plan::High));
        assert_eq!(plan(Plan::High, true), None);
    }

    #[test]
    fn plans_and_states_are_known_by_their_words_and_ids() {
        for plan in Plan::ALL {
            assert_eq!((Plan::from_word(plan.word()), Plan::from_id(&plan.id())), (Some(plan), Some(plan)));
        }
        assert_eq!(Plan::from_id(&GUID::from_u128(1)), None);
        assert_eq!(Hibernation::from_word("reduced"), Some(Hibernation::Reduced));
        assert_eq!(Hibernation::from_word("size 100"), None);
    }

    /// What the area shows on this PC, without changing it.
    #[test]
    #[ignore = "reads this PC's power settings"]
    fn print_this_pc() {
        for item in items() {
            println!("{} [{:?}, {:?}] {}", item.name, item.control, item.group, item.fact);
        }
    }
}
