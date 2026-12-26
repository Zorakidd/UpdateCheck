//! How the PC's parts are connected, for what PC info warns about: memory on only one channel, a graphics card in a
//! slot with few lanes, Resizable BAR off, and a network cable at a tenth of the speed. Everything here is read
//! without administrator rights, and where Windows doesn't say enough, nothing is said.

use std::ptr::null_mut;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    ALLOC_LOG_CONF, CM_Free_Log_Conf_Handle, CM_Free_Res_Des_Handle, CM_Get_DevNode_PropertyW, CM_Get_First_Log_Conf,
    CM_Get_Next_Res_Des, CM_Get_Parent, CM_Get_Res_Des_Data, CM_Get_Res_Des_Data_Size, CR_SUCCESS, MEM_DES,
    ResType_All, ResType_Mem, ResType_MemLarge,
};
use windows_sys::Win32::Devices::Properties::DEVPKEY_Device_HardwareIds;
use windows_sys::Win32::Foundation::DEVPROPKEY;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2, MIB_IF_TYPE_ETHERNET,
};
use windows_sys::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NdisPhysicalMedium802_3};
use windows_sys::core::GUID;

use crate::graphics::{self, Adapter, Vendor};
use crate::hardware::Memory;
use crate::system::{self, Hive};

/// How many lanes a PCI device uses now, and how many it can use.
const CURRENT_LANES: DEVPROPKEY = pci_property(10);
const MOST_LANES: DEVPROPKEY = pci_property(12);

const fn pci_property(pid: u32) -> DEVPROPKEY {
    DEVPROPKEY { fmtid: GUID::from_u128(0x3ab22e31_8264_4b4e_9af5_a8d2d8e33e62), pid }
}

const NETWORK_ADAPTERS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}";

/// What to do about memory that is on only one of the processor's channels. None if it isn't, or if the slots'
/// names don't tell.
pub fn one_channel(memory: &Memory) -> Option<&'static str> {
    // A virtual machine's memory has no such kind, and soldered memory is on the channels its maker chose.
    let modules = &memory.modules;
    if modules.iter().any(|module| module.soldered || !module.kind.is_some_and(|kind| kind.starts_with("DDR"))) {
        return None;
    }
    if let [_] = modules[..] {
        return (memory.slots > 1).then_some(
            "Only one is used, as there is one module. With a second one of the same kind, many games run faster.",
        );
    }
    let first = channel(&modules.first()?.slot)?;
    let same = |(index, slot): (usize, &str)| {
        // Two slots of one name are the firmware's carelessness.
        channel(slot).as_ref() == Some(&first) && modules[..index].iter().all(|other| other.slot != slot)
    };
    modules.iter().map(|module| module.slot.as_str()).enumerate().all(same).then_some(
        "Only one is used, as all modules are in its slots. Move one as the motherboard's manual shows, and many \
         games run faster.",
    )
}

/// The channel in a slot's name, together with what comes before it, such as a second memory controller. Only for
/// names that leave no doubt: "Controller0-ChannelA-DIMM1", "P0 CHANNEL A DIMM 1", "DIMM_A2".
fn channel(slot: &str) -> Option<String> {
    let slot = slot.to_ascii_lowercase();
    let (before, after) = slot.split_once("channel").or_else(|| slot.split_once("dimm"))?;
    let after = after.trim_start_matches([' ', '_', '-']);
    let letter = after.chars().next().filter(|letter| ('a'..='h').contains(letter))?;
    let rest = &after[1..];
    let ends = if slot.contains("channel") {
        !rest.starts_with(|next: char| next.is_ascii_alphabetic())
    } else {
        !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit())
    };
    ends.then(|| format!("{before}{letter}"))
}

/// How a graphics card is connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lanes {
    pub used: u32,
    pub possible: u32,
}

impl Lanes {
    /// Whether another slot could help. Half of the lanes cost next to nothing, and some cards have only four. So do
    /// a few processors for the graphics card, whatever the slot.
    pub fn too_few(self, processor: &str) -> bool {
        const FOUR_AT_MOST: [&str; 4] = ["8300G", "8300GE", "8500G", "8500GE"];
        let at_most = processor.split_whitespace().any(|word| FOUR_AT_MOST.contains(&word));
        self.possible >= 8 && self.used <= if at_most { 3 } else { 4 }
    }
}

/// The lanes of the card's slot. Not for Intel's cards, nor for AMD's with a switch between the slot and the chip:
/// their chip reports the lanes inside of the card, and Windows doesn't say how the switch is connected.
pub fn lanes(card: &Adapter) -> Option<Lanes> {
    match card.vendor? {
        Vendor::Nvidia => {}
        Vendor::Amd if parent(card.device).and_then(vendor) != Some(Vendor::Amd) => {}
        Vendor::Amd | Vendor::Intel => return None,
    }
    let read = |key| number(card.device, key).filter(|lanes| *lanes > 0);
    Some(Lanes { used: read(&CURRENT_LANES)?, possible: read(&MOST_LANES)? })
}

/// Whether Resizable BAR is on: the processor then reaches all of the card's memory rather than 256 MB at a time.
/// None for cards without it.
pub fn resizable_bar(card: &Adapter) -> Option<bool> {
    const WINDOW: u64 = 256 * 1024 * 1024;
    if !can_resize(card.vendor?, &card.name) {
        return None;
    }
    largest_window(card.device).map(|size| size > WINDOW)
}

/// NVIDIA has it from the RTX 30 series on, AMD from the RX 6000 series on, and Intel in all of its cards.
fn can_resize(vendor: Vendor, name: &str) -> bool {
    let name = name.replace("(TM)", "").replace("(R)", "");
    let words: Vec<&str> = name.split_whitespace().collect();
    let after = |series: &str| {
        let at = words.iter().position(|word| word.eq_ignore_ascii_case(series))?;
        words.get(at + 1).copied()
    };
    let model = |series: &str| after(series).and_then(|word| word.get(..4)?.parse::<u32>().ok());
    match vendor {
        Vendor::Nvidia => words.contains(&"GeForce") && model("RTX").is_some_and(|model| model >= 3000),
        Vendor::Amd => model("RX").is_some_and(|model| model >= 6000),
        // Graphics inside of a processor are called Arc too, but not A or B with a number.
        Vendor::Intel => after("Arc").is_some_and(|word| {
            word.strip_prefix(['A', 'B'])
                .and_then(|number| number.get(..3))
                .is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
        }),
    }
}

/// A wired connection that is up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cable {
    pub adapter: String,
    /// In bits per second.
    pub speed: u64,
    /// The speeds to choose from in the adapter's settings, as every driver has to number them: up to 4 for 10 and
    /// 100 Mbit/s, higher ones for more.
    pub choices: Vec<u32>,
    /// The one chosen there; 0 is automatic.
    pub chosen: u32,
}

impl Cable {
    /// Whether it is stuck at 100 Mbit/s or less, though the adapter can do more and is free to.
    pub fn too_slow(&self) -> bool {
        self.speed > 0 && self.speed <= 100_000_000 && self.chosen == 0 && self.choices.iter().any(|choice| *choice > 4)
    }
}

/// The network cables that are plugged in. Not Wi-Fi, Bluetooth, VPNs or a virtual machine's.
pub fn cables() -> Vec<Cable> {
    let mut table: *mut MIB_IF_TABLE2 = null_mut();
    // SAFETY: The call allocates the table and gives its address to `table`, which outlives the call.
    if unsafe { GetIfTable2(&mut table) } != 0 || table.is_null() {
        return Vec::new();
    }
    // SAFETY: The call succeeded, so the table is there, with as many rows behind it as it says, until it is freed.
    let rows = unsafe {
        let first = (&raw const (*table).Table).cast::<MIB_IF_ROW2>();
        std::slice::from_raw_parts(first, (*table).NumEntries as usize)
    };
    let found: Vec<(String, u64, String)> = rows
        .iter()
        .filter(|row| {
            // A device of its own rather than one of Windows' filters on top of it, and with a socket.
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            let device = flags & 0b111 == 0b101;
            device
                && row.Type == MIB_IF_TYPE_ETHERNET
                && row.PhysicalMediumType == NdisPhysicalMedium802_3
                && row.OperStatus == IfOperStatusUp
        })
        .map(|row| (system::from_wide(&row.Description), row.ReceiveLinkSpeed, braced(&row.InterfaceGuid)))
        .collect();
    // SAFETY: The table came from GetIfTable2, and `rows` isn't used after this.
    unsafe { FreeMibTable(table.cast()) };
    if found.is_empty() {
        return Vec::new();
    }
    let adapters = system::reg_subkeys(Hive::LocalMachine, NETWORK_ADAPTERS);
    let key_of = |guid: &str| {
        adapters.iter().map(|adapter| format!(r"{NETWORK_ADAPTERS}\{adapter}")).find(|key| {
            system::reg_string(Hive::LocalMachine, key, "NetCfgInstanceId")
                .is_some_and(|id| id.eq_ignore_ascii_case(guid))
        })
    };
    found
        .into_iter()
        .map(|(adapter, speed, guid)| {
            let key = key_of(&guid);
            let choices = key.as_ref().map(|key| {
                system::reg_value_names(Hive::LocalMachine, &format!(r"{key}\Ndi\Params\*SpeedDuplex\enum"))
            });
            let chosen = key.and_then(|key| system::reg_string(Hive::LocalMachine, &key, "*SpeedDuplex"));
            Cable {
                adapter,
                speed,
                choices: choices.unwrap_or_default().iter().filter_map(|choice| choice.parse().ok()).collect(),
                chosen: chosen.and_then(|chosen| chosen.trim().parse().ok()).unwrap_or(0),
            }
        })
        .collect()
}

fn braced(guid: &GUID) -> String {
    let [a, b, c, d, e, f, g, h] = guid.data4;
    format!(
        "{{{:08X}-{:04X}-{:04X}-{a:02X}{b:02X}-{c:02X}{d:02X}{e:02X}{f:02X}{g:02X}{h:02X}}}",
        guid.data1, guid.data2, guid.data3
    )
}

fn parent(device: u32) -> Option<u32> {
    let mut parent = 0;
    // SAFETY: The number is given back in `parent`, which outlives the call. A device that is gone is an error.
    (unsafe { CM_Get_Parent(&mut parent, device, 0) } == CR_SUCCESS).then_some(parent)
}

fn vendor(device: u32) -> Option<Vendor> {
    let mut buffer = [0u16; 512];
    let mut size = size_of_val(&buffer) as u32;
    property(device, &DEVPKEY_Device_HardwareIds, buffer.as_mut_ptr().cast(), &mut size)
        .then(|| graphics::vendor_of(&system::from_wide(&buffer)))?
}

fn number(device: u32, key: &DEVPROPKEY) -> Option<u32> {
    let mut number = 0u32;
    let mut size = size_of::<u32>() as u32;
    let read = property(device, key, (&raw mut number).cast(), &mut size) && size == size_of::<u32>() as u32;
    read.then_some(number)
}

/// Reads a device's property into `buffer`, which has to have room for `size` bytes.
fn property(device: u32, key: &DEVPROPKEY, buffer: *mut u8, size: &mut u32) -> bool {
    let mut kind = 0;
    // SAFETY: Both callers give a buffer of their own with its true size, and all of it outlives the call.
    unsafe { CM_Get_DevNode_PropertyW(device, key, &mut kind, buffer, size, 0) == CR_SUCCESS }
}

/// The largest range of addresses the device has for its memory.
fn largest_window(device: u32) -> Option<u64> {
    let mut resources = 0;
    // SAFETY: The handle is given back in `resources`, which outlives the call.
    if unsafe { CM_Get_First_Log_Conf(&mut resources, device, ALLOC_LOG_CONF) } != CR_SUCCESS {
        return None;
    }
    let mut largest = None;
    // The list starts at the handle of the whole, and each entry leads to the next.
    let mut at = resources;
    loop {
        let (mut next, mut kind) = (0, 0);
        // SAFETY: `at` is the list's handle or that of the entry before, and both results outlive the call.
        let found = unsafe { CM_Get_Next_Res_Des(&mut next, at, ResType_All, &mut kind, 0) } == CR_SUCCESS;
        if at != resources {
            // SAFETY: The handle came from the call above in the round before, and isn't used after this.
            unsafe { CM_Free_Res_Des_Handle(at) };
        }
        if !found {
            break;
        }
        at = next;
        if kind == ResType_Mem || kind == ResType_MemLarge {
            largest = largest.max(window_size(at));
        }
    }
    // SAFETY: The handle came from CM_Get_First_Log_Conf, and isn't used after this.
    unsafe { CM_Free_Log_Conf_Handle(resources) };
    largest
}

/// The size of one range from the device's list, which has to be a range of memory.
fn window_size(range: usize) -> Option<u64> {
    let mut size = 0;
    // SAFETY: The caller's handle is one that wasn't freed yet, and `size` outlives the call.
    if unsafe { CM_Get_Res_Des_Data_Size(&mut size, range, 0) } != CR_SUCCESS {
        return None;
    }
    // Windows only gives all of it at once, with the ranges that would be possible after the one in use.
    let mut data = vec![0u8; size as usize];
    // SAFETY: `data` has the size the call is told, and outlives it.
    if unsafe { CM_Get_Res_Des_Data(range, data.as_mut_ptr().cast(), size, 0) } != CR_SUCCESS {
        return None;
    }
    // Both kinds of memory range begin with this structure.
    if data.len() < size_of::<MEM_DES>() {
        return None;
    }
    // SAFETY: There are enough bytes, a read like this needs no alignment, and any bytes make valid numbers.
    let range = unsafe { data.as_ptr().cast::<MEM_DES>().read_unaligned() };
    let (first, last) = (range.MD_Alloc_Base, range.MD_Alloc_End);
    last.checked_sub(first)?.checked_add(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::MemoryModule;

    fn memory(kind: Option<&'static str>, slots: usize, names: &[&str]) -> Memory {
        let module = |name: &&str| MemoryModule {
            slot: (*name).to_owned(),
            size: 16 << 30,
            kind,
            speed: None,
            maker: None,
            part: None,
            soldered: false,
        };
        Memory { modules: names.iter().map(module).collect(), slots }
    }

    #[test]
    fn a_single_module_uses_one_channel() {
        assert!(one_channel(&memory(Some("DDR5"), 4, &["DIMM_A2"])).unwrap().contains("a second one"));
        // Nowhere to put another, a virtual machine, and nothing read.
        assert_eq!(one_channel(&memory(Some("DDR5"), 1, &["DIMM 0"])), None);
        assert_eq!(one_channel(&memory(None, 64, &["RAM slot #0"])), None);
        assert_eq!(one_channel(&Memory::default()), None);
        let mut laptop = memory(Some("DDR5"), 2, &["DIMM 0"]);
        laptop.modules[0].soldered = true;
        assert_eq!(one_channel(&laptop), None);
    }

    #[test]
    fn two_modules_on_one_channel_are_found_by_their_slots() {
        let two = |names: &[&str]| one_channel(&memory(Some("DDR4"), 4, names)).is_some();
        assert!(two(&["DIMM_A1", "DIMM_A2"]));
        assert!(two(&["ChannelA-DIMM0", "ChannelA-DIMM1"]));
        assert!(two(&["P0 CHANNEL A DIMM 0", "P0 CHANNEL A DIMM 1"]));
        assert!(!two(&["DIMM_A2", "DIMM_B2"]));
        assert!(!two(&["ChannelA-DIMM0", "ChannelB-DIMM0"]));
        assert!(!two(&["Controller0-ChannelA-DIMM1", "Controller1-ChannelA-DIMM1"]));
        assert!(!two(&["DIMM_A1", "DIMM_A2", "DIMM_B1"]));
        // Names that don't tell: numbers alone, the same one twice, and letters that count the slots.
        assert!(!two(&["DIMM1", "DIMM2"]));
        assert!(!two(&["ChannelA-DIMM0", "ChannelA-DIMM0"]));
        assert!(!two(&["A0", "A1"]));
        assert!(!two(&["DIMM A", "DIMM B"]));
        assert!(!two(&["", ""]));
    }

    #[test]
    fn only_a_quarter_of_the_lanes_or_less_is_too_few() {
        let too_few = |used, possible| Lanes { used, possible }.too_few("AMD Ryzen 7 9800X3D 8-Core Processor");
        assert!(too_few(4, 16) && too_few(1, 16) && too_few(4, 8));
        assert!(!too_few(16, 16) && !too_few(8, 16) && !too_few(4, 4) && !too_few(8, 8));
        // It has no more for the card.
        let too_few = |used| Lanes { used, possible: 16 }.too_few("AMD Ryzen 5 8500G w/ Radeon 740M Graphics");
        assert!(!too_few(4) && too_few(1));
    }

    #[test]
    fn resizable_bar_is_only_asked_of_cards_that_have_it() {
        for (vendor, name) in [
            (Vendor::Nvidia, "NVIDIA GeForce RTX 3060 Ti"),
            (Vendor::Nvidia, "NVIDIA GeForce RTX 5070 Ti"),
            (Vendor::Amd, "AMD Radeon RX 6800 XT"),
            (Vendor::Amd, "AMD Radeon RX 9070"),
            (Vendor::Intel, "Intel(R) Arc(TM) B580 Graphics"),
        ] {
            assert!(can_resize(vendor, name), "{name}");
        }
        for (vendor, name) in [
            (Vendor::Nvidia, "NVIDIA GeForce RTX 2080 Ti"),
            (Vendor::Nvidia, "NVIDIA GeForce GTX 1660"),
            (Vendor::Nvidia, "NVIDIA Quadro RTX 4000"),
            (Vendor::Amd, "Radeon RX 580 Series"),
            (Vendor::Amd, "AMD Radeon(TM) Graphics"),
            (Vendor::Intel, "Intel(R) Arc(TM) Graphics"),
            (Vendor::Intel, "Intel(R) Arc(TM) 140V GPU (16GB)"),
            (Vendor::Intel, "Intel(R) UHD Graphics 770"),
        ] {
            assert!(!can_resize(vendor, name), "{name}");
        }
    }

    #[test]
    fn a_cable_is_too_slow_when_the_adapter_could_do_more() {
        let cable = |speed, choices: &[u32], chosen| {
            Cable { adapter: String::new(), speed, choices: choices.to_vec(), chosen }.too_slow()
        };
        let gigabit = [0, 1, 2, 3, 4, 6];
        assert!(cable(100_000_000, &gigabit, 0) && cable(10_000_000, &[0, 4, 6, 2500], 0));
        assert!(!cable(1_000_000_000, &gigabit, 0));
        // The adapter can't do more, was set to it, or doesn't say what it can do.
        assert!(!cable(100_000_000, &[0, 1, 2, 3, 4], 0));
        assert!(!cable(100_000_000, &gigabit, 4));
        assert!(!cable(100_000_000, &[], 0));
    }

    #[test]
    #[ignore = "reads this PC's hardware"]
    fn this_pc() {
        let started = std::time::Instant::now();
        println!("one channel: {:?}", one_channel(&crate::hardware::memory()));
        for card in graphics::adapters().unwrap() {
            let window = largest_window(card.device).map(|size| size >> 20);
            println!("{}: {:?}, BAR {:?}, {window:?} MB", card.name, lanes(&card), resizable_bar(&card));
        }
        println!("{:?}", cables());
        println!("{:?}", started.elapsed());
    }
}
