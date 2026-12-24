//! Resetting a USB drive or memory card: erasing it and setting it up again as one empty drive, for when it
//! shows the wrong size, won't format or still holds an old Windows installer.
//!
//! Erasing the wrong drive can't be undone. So only USB drives and memory cards are offered, never one that
//! Windows or this app runs from, and the script that erases checks all of that again itself, as
//! administrator, right before it does.

use std::path::Path;
use std::time::Duration;

use crate::applog;
use crate::elevated::{self, Ran, quote};
use crate::hardware::{self, BUS_MMC, BUS_SD, BUS_USB, Disk};
use crate::system;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileSystem {
    ExFat,
    Ntfs,
    Fat32,
}

pub const FILE_SYSTEMS: [FileSystem; 3] = [FileSystem::ExFat, FileSystem::Ntfs, FileSystem::Fat32];

/// Windows formats FAT32 only up to 32 GB.
const FAT32_LIMIT: u64 = 32 * 1024 * 1024 * 1024;

/// Drives bigger than this are more often backups than sticks.
const LARGE: u64 = 300 * 1000 * 1000 * 1000;

/// Above this, MBR can't address the whole drive.
const MBR_LIMIT: u64 = 2 * 1024 * 1024 * 1024 * 1024;

impl FileSystem {
    pub fn name(self) -> &'static str {
        match self {
            FileSystem::ExFat => "exFAT",
            FileSystem::Ntfs => "NTFS",
            FileSystem::Fat32 => "FAT32",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            FileSystem::ExFat => "Works with Windows, Macs, cameras and TVs. The usual choice.",
            FileSystem::Ntfs => "For Windows only. Good for backups.",
            FileSystem::Fat32 => "For older devices such as car radios. Files up to 4 GB.",
        }
    }

    /// Whether Windows can format a drive of this size with it.
    pub fn fits(self, size: u64) -> bool {
        self != FileSystem::Fat32 || size <= FAT32_LIMIT
    }

    fn label_limit(self) -> usize {
        if self == FileSystem::Ntfs { 32 } else { 11 }
    }
}

/// What every file system takes of a name: letters, digits, dashes and underscores, with one space between words.
fn allowed(text: &str) -> String {
    let kept: String =
        text.chars().filter(|char| char.is_ascii_alphanumeric() || matches!(char, ' ' | '_' | '-')).collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A name the file system takes, as long as it allows, and in capitals for FAT32, which stores them that way.
pub fn clean_label(text: &str, file_system: FileSystem) -> String {
    let label: String = allowed(text).chars().take(file_system.label_limit()).collect();
    let label = label.trim_end().to_owned();
    if file_system == FileSystem::Fat32 { label.to_ascii_uppercase() } else { label }
}

/// Words in a drive's name that could be about any drive.
const GENERIC_WORDS: [&str; 33] = [
    "card",
    "cf",
    "device",
    "disk",
    "drive",
    "external",
    "fd",
    "flash",
    "general",
    "generic",
    "mass",
    "massstorageclass",
    "media",
    "mmc",
    "ms",
    "msd",
    "multi",
    "multicard",
    "multiple",
    "name",
    "new",
    "no",
    "portable",
    "productcode",
    "reader",
    "removable",
    "sd",
    "storage",
    "udisk",
    "untitled",
    "usb",
    "vendorco",
    "volume",
];

/// The words of a drive's name that aren't about any drive: "SanDisk", "Ultra" and "3.0" in "SanDisk Ultra USB 3.0".
fn telling_words(name: &str) -> impl Iterator<Item = &str> {
    name.split(|char: char| char.is_whitespace() || char == '/')
        .map(|word| word.trim_matches(|char: char| !char.is_alphanumeric()))
        .filter(|word| !word.is_empty() && !GENERIC_WORDS.iter().any(|generic| generic.eq_ignore_ascii_case(word)))
}

/// Whether a label is that of an installer that was put on the drive, such as "CCCOMA_X64FRE_EN-US_DV9".
fn from_an_installer(label: &str) -> bool {
    let label = label.to_ascii_uppercase();
    ["_X64FRE", "_X86FRE", "_A64FRE"].iter().any(|part| label.contains(part))
        || ["CCCOMA_", "ESD-", "ESD_", "UEFI_NTFS", "VENTOY", "VTOYEFI"].iter().any(|start| label.starts_with(start))
}

/// As many whole words as the file system has room for. A first word that is too long by itself is cut.
fn whole_words<'a>(words: impl IntoIterator<Item = &'a str>, file_system: FileSystem) -> String {
    let mut name = String::new();
    for word in words {
        let longer = allowed(&format!("{name} {word}"));
        if !name.is_empty() && longer.len() > file_system.label_limit() {
            break;
        }
        name = longer;
    }
    clean_label(&name, file_system)
}

/// The name suggested for the drive: the one it has, unless that says nothing about it once it is empty, or else
/// its maker's.
pub fn default_label(disk: &Disk, file_system: FileSystem) -> String {
    let own = disk
        .volumes
        .iter()
        .filter(|volume| !from_an_installer(&volume.label) && telling_words(&volume.label).next().is_some())
        .map(|volume| whole_words(volume.label.split_whitespace(), file_system))
        .find(|label| !label.is_empty());
    if let Some(own) = own {
        return own;
    }
    // The numbers in it are versions and model numbers.
    let maker = telling_words(&disk.model).filter(|word| word.starts_with(char::is_alphabetic));
    let name = whole_words(maker, file_system);
    if !name.is_empty() {
        return name;
    }
    let kind = match disk.bus {
        BUS_SD | BUS_MMC => "SD card",
        _ if disk.removable_media => "USB",
        _ => "Drive",
    };
    clean_label(kind, file_system)
}

/// The drive letter a path is on, such as "D:".
fn drive_of(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => Some(format!("{}:", letter.to_ascii_uppercase())),
        _ => None,
    }
}

/// The drives that must never be erased: the one Windows runs from, the one this app runs from and the one
/// that holds its checklist.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Protected {
    /// Their drive letters, which the script checks again.
    pub letters: Vec<String>,
    /// The disks they are on, by number, found through links, mounted folders and substituted drive letters,
    /// which the letters alone would miss.
    pub disks: Vec<u32>,
}

/// None when it can't be told which disk one of them is on. Then no drive is offered, as any could be it.
pub fn protected() -> Option<Protected> {
    let places = [system::windows_dir(), system::exe_path(), crate::state::data_file()];
    let mut letters = vec![system::system_drive().to_ascii_uppercase()];
    let mut disks = Vec::new();
    for place in &places {
        letters.extend(drive_of(place));
        let Some(holding) = hardware::disks_holding(place) else {
            applog::warning("usb", format!("Couldn't tell which disk {} is on", place.display()));
            return None;
        };
        disks.extend(holding);
    }
    letters.sort();
    letters.dedup();
    disks.sort_unstable();
    disks.dedup();
    Some(Protected { letters, disks })
}

/// Whether the drive may be offered for a reset: a USB drive or a memory card that neither Windows nor this app
/// runs from. A memory chip soldered into the PC, as small laptops and tablets have instead of an SSD, is on the
/// same bus as a card but can't be taken out, and is left.
pub fn is_candidate(disk: &Disk, protected: &Protected) -> bool {
    let card = matches!(disk.bus, BUS_SD | BUS_MMC) && disk.removable_media;
    (disk.bus == BUS_USB || card)
        && disk.size > 0
        && !protected.disks.contains(&disk.number)
        && !disk.letters().iter().any(|letter| protected.letters.iter().any(|other| other.eq_ignore_ascii_case(letter)))
}

/// Why no drive is offered when it can't be told which ones to keep.
const UNSURE: &str = "Update Check couldn't tell which drive Windows or this app is on";

/// The USB drives and memory cards that can be reset, or why none can.
pub fn candidates() -> Result<Vec<Disk>, String> {
    let protected = protected().ok_or_else(|| format!("{UNSURE}, so it offers none to be erased."))?;
    Ok(hardware::disks().into_iter().filter(|disk| is_candidate(disk, &protected)).collect())
}

/// Whether two listings are of the same drive, as after its files changed: the same number, size, name, bus and
/// serial number.
pub fn same_disk(a: &Disk, b: &Disk) -> bool {
    a.number == b.number && a.size == b.size && a.model == b.model && a.bus == b.bus && a.serial == b.serial
}

/// Whether both listings hold the same volumes, whatever files are on them. A card reader keeps its number, name and
/// serial number when the card in it is swapped for another of the same size, which only this tells apart.
pub fn same_volumes(a: &Disk, b: &Disk) -> bool {
    let serials = |disk: &Disk| {
        let mut serials: Vec<Option<u32>> = disk.volumes.iter().map(|volume| volume.serial).collect();
        serials.sort_unstable();
        serials
    };
    serials(a) == serials(b)
}

/// How much is stored on the drive, as far as Windows can read it.
pub fn used(disk: &Disk) -> u64 {
    disk.volumes.iter().filter_map(|volume| volume.space).map(|(free, total)| total.saturating_sub(free)).sum()
}

/// Whether to warn that this could be a backup drive: an external disk rather than a stick, or a big one.
pub fn looks_like_backup(disk: &Disk) -> bool {
    (disk.bus == BUS_USB && !disk.removable_media) || disk.size > LARGE
}

/// A name for the drive in the window, such as "SanDisk Ultra · 57.3 GB · E:".
pub fn describe(disk: &Disk) -> String {
    let name = if disk.model.is_empty() { format!("Disk {}", disk.number) } else { disk.model.clone() };
    let mut parts = vec![name, system::size(disk.size)];
    let letters = disk.letters();
    if !letters.is_empty() {
        parts.push(letters.join(" "));
    }
    parts.join(" · ")
}

// What the script's exit codes mean.
const EXIT_DONE: u32 = 0;
const EXIT_FAILED: u32 = 1;
const EXIT_CHANGED: u32 = 3;
const EXIT_READ_ONLY: u32 = 4;
/// It failed once erasing had begun.
const EXIT_ERASED: u32 = 5;

/// The PowerShell script that erases the drive and sets it up again. Before it touches anything, it checks
/// again that the disk is still the USB drive or memory card that was picked, by its number, bus, exact size,
/// serial number and volume, and that neither Windows nor a protected drive letter is on it. Windows' question for
/// administrator rights can stay open for long, with time to swap the card. Any error message goes to
/// `message_file`, since a program run as administrator has no output this app can read. It is written as .NET
/// does, which lets this app go on reading the file meanwhile; Set-Content wouldn't. The disk commands come from
/// Windows' own modules only, as [`elevated::PREAMBLE`] says why.
///
/// Once erased, a hard disk has no partition table, but most sticks and cards keep an empty one, which
/// Initialize-Disk refuses. So the script looks at what is there before it makes one or changes its style.
pub fn script(disk: &Disk, file_system: FileSystem, label: &str, protected: &[String], message_file: &Path) -> String {
    let protected: String = protected
        .iter()
        .filter_map(|letter| letter.chars().next().filter(char::is_ascii_alphabetic))
        .map(|letter| {
            format!(" -or (Get-Partition -DriveLetter {letter} -ErrorAction SilentlyContinue).DiskNumber -eq $n")
        })
        .collect();
    // Windows pads the serial number with spaces, which the listing here leaves out, so the script does too. A
    // serial number that isn't plain text may read differently there and is left to the check before the script
    // runs, as is a disk Windows reports none for.
    let plain = |char: char| char == ' ' || (char.is_ascii_graphic() && char != '"');
    let serial = if !disk.serial.is_empty() && disk.serial.chars().all(plain) {
        format!(" -or ($d.SerialNumber -and ((-split $d.SerialNumber) -join ' ') -ne {})", quote(&disk.serial))
    } else {
        String::new()
    };
    // One volume is enough to tell another card in the reader, and there is no room for more. Windows writes its
    // number with eight digits, but nothing says it always will.
    let volume = disk.volumes.iter().find_map(|volume| Some((volume.letter()?, volume.serial?)));
    let volume = volume.map_or_else(String::new, |(letter, serial)| {
        format!(
            " -or (Get-CimInstance Win32_LogicalDisk -Filter 'Name=''{letter}''').VolumeSerialNumber -notmatch '^0*{serial:X}$'"
        )
    });
    let (style, mbr_type) = if disk.size > MBR_LIMIT {
        ("GPT", String::new())
    } else {
        ("MBR", format!(" -MbrType {}", if file_system == FileSystem::Fat32 { "FAT32" } else { "IFS" }))
    };
    let label = quote(&clean_label(label, file_system));
    let message_file = quote(&message_file.to_string_lossy());
    format!(
        "{preamble}$ErrorActionPreference='Stop';$n={number};$e={EXIT_FAILED};try{{$d=Get-Disk -Number $n;\
         if($d.BusType -notin 'USB','SD','MMC' -or $d.Size -ne {size}{serial} -or $d.IsBoot -or $d.IsSystem{protected}{volume}){{exit {EXIT_CHANGED}}}\
         if($d.IsReadOnly){{try{{Set-Disk -Number $n -IsReadOnly $false}}catch{{}};if((Get-Disk -Number $n).IsReadOnly){{exit {EXIT_READ_ONLY}}}}}\
         if($d.IsOffline){{Set-Disk -Number $n -IsOffline $false}}\
         $e={EXIT_ERASED};if($d.PartitionStyle -ne 'RAW'){{Clear-Disk -Number $n -RemoveData -RemoveOEM -Confirm:$false}}\
         $s=(Get-Disk -Number $n).PartitionStyle;if($s -eq 'RAW'){{Initialize-Disk -Number $n -PartitionStyle {style}}}\
         elseif($s -ne '{style}'){{Set-Disk -Number $n -PartitionStyle {style}}}\
         $p=New-Partition -DiskNumber $n -UseMaximumSize{mbr_type};\
         $p|Format-Volume -FileSystem {file_system} -NewFileSystemLabel {label} -Force -Confirm:$false|Out-Null;\
         try{{$p|Add-PartitionAccessPath -AssignDriveLetter}}catch{{}};exit {EXIT_DONE}}}\
         catch{{[IO.File]::WriteAllText({message_file},$_.Exception.Message);exit $e}}",
        preamble = elevated::PREAMBLE,
        number = disk.number,
        size = disk.size,
        file_system = file_system.name(),
    )
}

const NOTHING_CHANGED: &str = "Nothing was erased.";

/// What went wrong, for the window.
fn failure(code: u32, message: &str) -> String {
    match code {
        EXIT_CHANGED => format!("The drive isn't the one you picked anymore. {NOTHING_CHANGED}"),
        EXIT_READ_ONLY => format!(
            "The drive is write-protected. If it has a small lock switch, slide it to unlock, then try again. \
             {NOTHING_CHANGED}"
        ),
        EXIT_ERASED => {
            let why =
                if message.trim().is_empty() { String::new() } else { format!(" Windows says: {}", message.trim()) };
            format!(
                "Erasing had already begun, so what was on the drive may be gone. Unplug it, plug it in again and \
                 reset it once more.{why}"
            )
        }
        _ if message.trim().is_empty() => format!("Windows couldn't reset the drive (code {code})."),
        _ => format!("Windows couldn't reset the drive: {}", message.trim()),
    }
}

/// Erase the drive and set it up again, as administrator. The drive is looked up again first, so a stick that
/// was swapped for another one since it was picked is never erased. Returns the new drive letter, if Windows
/// has given it one yet, or that the user said no to administrator rights; `Err` is for failures.
pub fn reset(picked: &Disk, file_system: FileSystem, label: &str) -> Result<ResetOutcome, String> {
    let Some(protected) = protected() else {
        return Err(format!("{UNSURE}. {NOTHING_CHANGED}"));
    };
    let still_there = hardware::disks().into_iter().find(|disk| same_disk(disk, picked) && same_volumes(disk, picked));
    let Some(disk) = still_there.filter(|disk| is_candidate(disk, &protected)) else {
        return Err(format!("The drive isn't there anymore, or it changed. {NOTHING_CHANGED}"));
    };
    if !file_system.fits(disk.size) {
        return Err(format!("{} works only on drives up to 32 GB. {NOTHING_CHANGED}", file_system.name()));
    }
    applog::info("usb", format!("Resetting disk {} ({}) as {}", disk.number, describe(&disk), file_system.name()));
    let make = |message_path: &Path| script(&disk, file_system, label, &protected.letters, message_path);
    // However long it takes: a drive half set up can't be reset again, and unplugging it ends the script too.
    let (code, message) = match elevated::run("usb", Duration::MAX, make) {
        Ok(Ran::Done(code, message)) => (code, message),
        Ok(Ran::Cancelled) => {
            applog::info("usb", "No administrator rights, so nothing was erased");
            return Ok(ResetOutcome::Cancelled);
        }
        Ok(Ran::TimedOut(_)) => {
            return Err("Windows doesn't say whether the drive is done. Leave it plugged in until its light stops \
                        blinking, then look for it in File Explorer."
                .to_owned());
        }
        Err(error) => return Err(format!("Windows couldn't start the reset: {error}. {NOTHING_CHANGED}")),
    };
    if code == EXIT_DONE {
        applog::info("usb", format!("Disk {} was reset", disk.number));
        return Ok(ResetOutcome::Done(new_letter(disk.number)));
    }
    applog::warning("usb", format!("Resetting disk {} failed with {code}: {}", disk.number, message.trim()));
    Err(failure(code, &message))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResetOutcome {
    /// Reset, with the drive letter Windows gave it, if it has given one yet.
    Done(Option<String>),
    /// The user said no to administrator rights.
    Cancelled,
}

/// The letter Windows gives the drive once it is set up again, which can take it a moment.
fn new_letter(number: u32) -> Option<String> {
    for _ in 0..10 {
        let letter = hardware::disks()
            .into_iter()
            .find(|disk| disk.number == number)
            .and_then(|disk| disk.letters().into_iter().next());
        if letter.is_some() {
            return letter;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::{BUS_NVME, Volume};

    fn stick(letter: &str) -> Disk {
        Disk {
            number: 2,
            model: "SanDisk Ultra".to_owned(),
            serial: String::new(),
            size: 61_530_439_680,
            bus: BUS_USB,
            removable_media: true,
            solid_state: None,
            volumes: vec![Volume {
                paths: vec![format!("{letter}\\")],
                label: "My stick!".to_owned(),
                file_system: "FAT32".to_owned(),
                serial: Some(0x1234_ABCD),
                space: Some((40_000_000_000, 61_000_000_000)),
            }],
        }
    }

    #[test]
    fn only_usb_drives_and_cards_windows_does_not_run_from_are_offered() {
        let protected = Protected { letters: vec!["C:".to_owned(), "D:".to_owned()], disks: vec![0, 1] };
        assert!(is_candidate(&stick("E:"), &protected));
        assert!(is_candidate(&Disk { bus: BUS_SD, ..stick("F:") }, &protected));
        assert!(is_candidate(&Disk { bus: BUS_MMC, ..stick("F:") }, &protected));
        assert!(!is_candidate(&stick("C:"), &protected));
        assert!(!is_candidate(&stick("d:"), &protected));
        assert!(!is_candidate(&Disk { bus: BUS_NVME, ..stick("E:") }, &protected));
        // A card reader without a card in it.
        assert!(!is_candidate(&Disk { size: 0, volumes: Vec::new(), ..stick("E:") }, &protected));
        // Windows, or this app, on the stick through a folder it is mounted in, or a letter given with subst.
        assert!(!is_candidate(&Disk { number: 1, ..stick("E:") }, &protected));
        assert!(!is_candidate(&Disk { number: 1, volumes: Vec::new(), ..stick("E:") }, &protected));
        // The memory soldered into a small laptop, on the bus cards use.
        assert!(!is_candidate(&Disk { bus: BUS_SD, removable_media: false, ..stick("F:") }, &protected));
        assert!(!is_candidate(&Disk { bus: BUS_MMC, removable_media: false, ..stick("F:") }, &protected));
        // A USB disk whose medium can't be taken out is still a USB disk.
        assert!(is_candidate(&Disk { removable_media: false, ..stick("E:") }, &protected));
    }

    #[test]
    fn the_drives_of_windows_and_this_app_are_known() {
        let protected = protected().expect("the drives Windows and this app are on");
        let system = system::system_drive().to_ascii_uppercase();
        assert!(protected.letters.contains(&system), "{protected:?}");
        let windows = hardware::disks_holding(&system::windows_dir()).unwrap();
        assert!(!windows.is_empty() && windows.iter().all(|disk| protected.disks.contains(disk)), "{protected:?}");
        let candidates = candidates().unwrap();
        assert!(candidates.iter().all(|disk| !protected.disks.contains(&disk.number)), "{candidates:?}");
    }

    #[test]
    fn labels_are_what_the_file_system_takes() {
        assert_eq!(clean_label("My stick!", FileSystem::ExFat), "My stick");
        assert_eq!(clean_label("  Fotos   2026 ", FileSystem::Fat32), "FOTOS 2026");
        assert_eq!(clean_label("Backup drive for the office", FileSystem::ExFat), "Backup driv");
        assert_eq!(clean_label("Backup drive for the office", FileSystem::Ntfs), "Backup drive for the office");
        assert_eq!(clean_label("Grüße 'x'", FileSystem::Ntfs), "Gre x");
        assert_eq!(clean_label("a b c d e f g", FileSystem::ExFat), "a b c d e f");
    }

    #[test]
    fn a_drive_is_called_what_it_is() {
        let named = |label: &str, model: &str, file_system| {
            let mut disk = Disk { model: model.to_owned(), ..stick("E:") };
            disk.volumes[0].label = label.to_owned();
            default_label(&disk, file_system)
        };
        let (exfat, ntfs, fat32) = (FileSystem::ExFat, FileSystem::Ntfs, FileSystem::Fat32);
        assert_eq!(named("My stick!", "SanDisk Ultra", fat32), "MY STICK");
        assert_eq!(named("Corsair Voyager", "Corsair Voyager 3.0", exfat), "Corsair");
        assert_eq!(named("Corsair Voyager", "Corsair Voyager 3.0", ntfs), "Corsair Voyager");
        // Only what the name keeps takes up room.
        assert_eq!(named("Anna's keys!", "Corsair Voyager 3.0", exfat), "Annas keys");
        for label in ["2024", "2TB", "1"] {
            assert_eq!(named(label, "SanDisk Ultra USB 3.0", ntfs), label);
        }
        // A name it was given says more than its maker, but not one like these.
        for label in ["", "USB", "NO NAME", "New Volume", "ESD-USB", "CCCOMA_X64FRE_EN-US_DV9", "Ventoy"] {
            assert_eq!(named(label, "SanDisk Ultra USB 3.0", ntfs), "SanDisk Ultra", "{label}");
        }
        assert_eq!(named("", "SanDisk Ultra USB 3.0", exfat), "SanDisk");
        assert_eq!(named("", "WD Elements 2621", exfat), "WD Elements");
        assert_eq!(named("", "Corsair Voyager 3.0", fat32), "CORSAIR");
        assert_eq!(named("", " USB  SanDisk 3.2Gen1", exfat), "SanDisk");
        assert_eq!(named("", "SuperLongMaker Stick", exfat), "SuperLongMa");
        // Makers that didn't put their name on it.
        for model in ["", "General UDisk", "Generic- SD/MMC", "USB DISK 2.0", "VendorCo ProductCode"] {
            assert_eq!(named("", model, exfat), "USB", "{model}");
        }
        let bare = Disk { model: String::new(), volumes: Vec::new(), ..stick("E:") };
        assert_eq!(default_label(&Disk { removable_media: false, ..bare.clone() }, exfat), "Drive");
        assert_eq!(default_label(&Disk { bus: BUS_SD, ..bare }, fat32), "SD CARD");
    }

    #[test]
    fn fat32_only_fits_small_drives() {
        assert!(FileSystem::Fat32.fits(31_000_000_000));
        assert!(!FileSystem::Fat32.fits(61_530_439_680));
        assert!(FileSystem::ExFat.fits(61_530_439_680) && FileSystem::Ntfs.fits(4_000_000_000_000));
    }

    #[test]
    fn the_script_checks_the_drive_again_before_erasing() {
        let protected = ["C:".to_owned(), "D:".to_owned()];
        let text = script(
            &stick("E:"),
            FileSystem::ExFat,
            "My 'stick'",
            &protected,
            Path::new(r"C:\Users\O'Brien\AppData\Local\Temp\m.txt"),
        );
        let check = text.find("$d.Size -ne 61530439680").unwrap();
        assert!(check < text.find("Clear-Disk").unwrap());
        assert!(text.contains("$n=2;"));
        assert!(text.contains("(Get-Partition -DriveLetter C -ErrorAction SilentlyContinue).DiskNumber -eq $n"));
        assert!(text.contains("(Get-Partition -DriveLetter D -ErrorAction SilentlyContinue).DiskNumber -eq $n"));
        assert!(text.contains("Initialize-Disk -Number $n -PartitionStyle MBR}") && text.contains("-MbrType IFS;"));
        assert!(text.contains("-FileSystem exFAT -NewFileSystemLabel 'My stick' "));
        assert!(text.contains(r"[IO.File]::WriteAllText('C:\Users\O''Brien\AppData\Local\Temp\m.txt',"));
        assert!(text.starts_with(elevated::PREAMBLE) && text.contains("Modules';$ErrorActionPreference='Stop';"));
        // PowerShell gets the script as one word in double quotes, which one in it would end.
        assert!(!text.contains('"'));
        assert!(text.len() < 1500, "{} characters is too long for ShellExecute", text.len());
        let big = Disk { size: 4_000_000_000_000, removable_media: false, ..stick("E:") };
        let text = script(&big, FileSystem::Ntfs, "", &protected, Path::new("m.txt"));
        assert!(text.contains("Initialize-Disk -Number $n -PartitionStyle GPT}") && !text.contains("-MbrType"));
        let text = script(
            &Disk { size: 30_000_000_000, ..stick("E:") },
            FileSystem::Fat32,
            "x",
            &protected,
            Path::new("m.txt"),
        );
        assert!(text.contains("-MbrType FAT32;") && text.contains("-NewFileSystemLabel 'X'"));
    }

    #[test]
    fn the_script_checks_the_serial_number_where_both_can_read_it() {
        let protected = ["C:".to_owned()];
        let script_for = |serial: &str| {
            let disk = Disk { serial: serial.to_owned(), ..stick("E:") };
            script(&disk, FileSystem::ExFat, "", &protected, Path::new("m.txt"))
        };
        let text = script_for("4C530001 12'3");
        let check = text.find("((-split $d.SerialNumber) -join ' ') -ne '4C530001 12''3')").unwrap();
        assert!(check < text.find("{exit 3}").unwrap());
        assert!(!script_for("").contains("$d.SerialNumber"));
        assert!(!script_for("AB\"CD").contains("$d.SerialNumber"));
        assert!(!script_for("AB\u{fffd}CD").contains("$d.SerialNumber"));
    }

    #[test]
    fn the_script_checks_the_volume_again_where_there_is_one() {
        let script_for = |disk: &Disk| script(disk, FileSystem::ExFat, "", &["C:".to_owned()], Path::new("m.txt"));
        let text = script_for(&stick("E:"));
        let check = text.find("-Filter 'Name=''E:''').VolumeSerialNumber -notmatch '^0*1234ABCD$'").unwrap();
        assert!(check < text.find("{exit 3}").unwrap());
        // The first with a letter and a number of its own.
        let mut disk = stick("E:");
        disk.volumes.insert(0, Volume { serial: None, ..disk.volumes[0].clone() });
        disk.volumes.insert(0, Volume { paths: vec![r"C:\Card\".to_owned()], ..disk.volumes[1].clone() });
        assert_eq!(script_for(&disk), text);
        disk.volumes.truncate(2);
        assert!(!script_for(&disk).contains("VolumeSerialNumber"));
    }

    #[test]
    fn a_drive_whose_files_changed_is_still_the_same_drive() {
        let mut later = stick("E:");
        later.volumes[0].space = Some((1_000, 61_000_000_000));
        assert!(same_disk(&stick("E:"), &later));
        let other = Disk { serial: "4C530002".to_owned(), ..stick("E:") };
        assert!(!same_disk(&stick("E:"), &other));
        assert!(same_volumes(&stick("E:"), &later));
    }

    #[test]
    fn another_card_of_the_same_size_in_the_reader_is_noticed() {
        let mut other = stick("E:");
        other.volumes[0].serial = Some(0x5678_ABCD);
        assert!(same_disk(&stick("E:"), &other) && !same_volumes(&stick("E:"), &other));
        // One Windows can't read, or without any volume.
        other.volumes[0].serial = None;
        assert!(!same_volumes(&stick("E:"), &other));
        other.volumes.clear();
        assert!(!same_volumes(&stick("E:"), &other) && same_volumes(&other, &other));
    }

    /// The longest names Windows allows for an account, with a serial number as long as they get.
    #[test]
    fn the_script_stays_short_enough_for_the_command_line() {
        let disk = Disk { number: 63, serial: "0123456789ABCDEF".repeat(2), size: 1_999_999_999_999, ..stick("E:") };
        let letters = ["C:".to_owned(), "D:".to_owned(), "E:".to_owned()];
        let message =
            Path::new(r"C:\Users\Twenty letters long1\AppData\Local\Temp\UpdateCheck-usb-0123456789abcdef.txt");
        let label = "An NTFS label of 32 letters here";
        let text = script(&disk, FileSystem::Ntfs, label, &letters, message);
        assert!(text.len() <= elevated::LONGEST_SCRIPT, "{} characters", text.len());
    }

    #[test]
    fn external_disks_and_big_drives_get_a_backup_warning() {
        assert!(!looks_like_backup(&stick("E:")));
        assert!(looks_like_backup(&Disk { removable_media: false, ..stick("E:") }));
        assert!(looks_like_backup(&Disk { size: 1_000_000_000_000, ..stick("E:") }));
        assert!(!looks_like_backup(&Disk { bus: BUS_SD, ..stick("E:") }));
    }

    #[test]
    fn drives_are_described_by_name_size_and_letter() {
        assert_eq!(describe(&stick("E:")), format!("SanDisk Ultra · {} · E:", system::size(61_530_439_680)));
        assert_eq!(used(&stick("E:")), 21_000_000_000);
        assert_eq!(drive_of(Path::new(r"\\?\d:\Apps\UpdateCheck.exe")).as_deref(), Some("D:"));
        assert_eq!(drive_of(Path::new(r"\\server\share\x.exe")), None);
    }

    #[test]
    fn failures_say_that_nothing_was_erased() {
        assert!(failure(EXIT_CHANGED, "").ends_with(NOTHING_CHANGED));
        assert!(failure(EXIT_READ_ONLY, "").contains("lock switch"));
        assert_eq!(
            failure(EXIT_FAILED, "Zugriff verweigert\r\n"),
            "Windows couldn't reset the drive: Zugriff verweigert"
        );
        assert_eq!(failure(EXIT_FAILED, ""), "Windows couldn't reset the drive (code 1).");
        // Once erasing has begun, it says so instead.
        let text = failure(EXIT_ERASED, "The disk has already been initialized.\r\n");
        assert!(text.contains("may be gone") && text.ends_with("Windows says: The disk has already been initialized."));
        assert!(!text.contains(NOTHING_CHANGED) && failure(EXIT_ERASED, "").ends_with("once more."));
    }
}

#[cfg(test)]
mod dry_run {
    use std::os::windows::process::CommandExt;

    /// Windows' disk commands, played by ones that only keep a note of the disk they are told about. As on a real
    /// disk, one with a partition table can't be initialized, and one without can't have its style changed.
    const PLAYED: &str = r"
        $global:style = $env:STYLE
        function Note($what) { [IO.File]::AppendAllText($env:NOTES, $what + ' ') }
        function Get-Partition { }
        function Get-CimInstance($ClassName, $Filter) {
            if ($Filter -eq 'Name=''E:''') { [pscustomobject]@{ VolumeSerialNumber = $env:VOLUME } } }
        function Get-Disk($Number) {
            [pscustomobject]@{ BusType = 'USB'; Size = 1000000; PartitionStyle = $global:style; IsBoot = $false
                IsSystem = $false; IsReadOnly = $false; IsOffline = $false; SerialNumber = '' }
        }
        function Clear-Disk { param($Number, [switch]$RemoveData, [switch]$RemoveOEM, [switch]$Confirm)
            if ($global:style -eq 'RAW') { throw 'The disk has not been initialized.' }
            Note 'clear'; $global:style = $env:CLEARED }
        function Initialize-Disk($Number, $PartitionStyle) {
            if ($global:style -ne 'RAW') { throw 'The disk has already been initialized.' }
            Note 'initialize'; $global:style = $PartitionStyle }
        function Set-Disk($Number, $PartitionStyle) {
            if ($global:style -eq 'RAW') { throw 'The disk has not been initialized.' }
            Note 'convert'; $global:style = $PartitionStyle }
        function New-Partition($DiskNumber, [switch]$UseMaximumSize, $MbrType) {
            if ($env:FAILS) { throw 'Not enough space' }
            Note ('partition ' + $global:style); 'partition' }
        function Format-Volume {
            param([Parameter(ValueFromPipeline)]$Partition, $FileSystem, $NewFileSystemLabel, [switch]$Force, [switch]$Confirm)
            process { Note ('format ' + $FileSystem) } }
        function Add-PartitionAccessPath { param([Parameter(ValueFromPipeline)]$Partition, [switch]$AssignDriveLetter)
            process { Note 'letter' } }
    ";

    /// The number of the volume on the played disk, as Windows writes it.
    const VOLUME: &str = "0012ABCD";

    /// What the script does with a disk of partition style `style` that has the style `cleared` once it is erased,
    /// with its exit code and message. Nothing real is touched: not a disk of that number, nor as administrator.
    fn played(name: &str, style: &str, cleared: &str, fails: bool) -> (Option<i32>, String, String) {
        played_with(VOLUME, name, style, cleared, fails)
    }

    /// The same with the volume `volume` in the drive by then.
    fn played_with(volume: &str, name: &str, style: &str, cleared: &str, fails: bool) -> (Option<i32>, String, String) {
        let disk = crate::hardware::Disk {
            number: 63,
            model: "None".to_owned(),
            serial: String::new(),
            size: 1_000_000,
            bus: crate::hardware::BUS_USB,
            removable_media: true,
            solid_state: None,
            volumes: vec![crate::hardware::Volume {
                paths: vec!["E:\\".to_owned()],
                serial: Some(0x0012_ABCD),
                ..Default::default()
            }],
        };
        let folder = std::env::temp_dir().join(format!("UpdateCheck-test-usb-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (commands, notes, message) = (folder.join("played.ps1"), folder.join("notes"), folder.join("message"));
        std::fs::write(&commands, PLAYED).unwrap();
        let script = super::script(&disk, super::FileSystem::ExFat, "x", &["C:".to_owned()], &message);
        let script = format!(". {};{script}", crate::elevated::quote(&commands.to_string_lossy()));
        let status = std::process::Command::new(crate::system::powershell())
            .raw_arg(crate::elevated::parameters(&script))
            .env("VOLUME", volume)
            .env("STYLE", style)
            .env("CLEARED", cleared)
            .env("FAILS", if fails { "1" } else { "" })
            .env("NOTES", &notes)
            .creation_flags(crate::system::CREATE_NO_WINDOW)
            .status()
            .unwrap();
        let read = |path| std::fs::read_to_string(path).unwrap_or_default().trim().to_owned();
        let result = (status.code(), read(&notes), read(&message));
        let _ = std::fs::remove_dir_all(&folder);
        result
    }

    #[test]
    fn a_stick_that_keeps_its_partition_table_is_set_up_again_too() {
        let done = |notes: &str| (Some(super::EXIT_DONE as i32), notes.to_owned(), String::new());
        // Most sticks and cards.
        assert_eq!(played("kept", "MBR", "MBR", false), done("clear partition MBR format exFAT letter"));
        assert_eq!(played("other", "GPT", "GPT", false), done("clear convert partition MBR format exFAT letter"));
        // External hard disks, and a drive without any partition table.
        assert_eq!(played("gone", "MBR", "RAW", false), done("clear initialize partition MBR format exFAT letter"));
        assert_eq!(played("raw", "RAW", "RAW", false), done("initialize partition MBR format exFAT letter"));
    }

    #[test]
    fn a_card_swapped_while_windows_asks_is_left_alone() {
        for (name, other) in [("swapped", "5678ABCD"), ("longer", "10012ABCD"), ("empty", "")] {
            let changed = (Some(super::EXIT_CHANGED as i32), String::new(), String::new());
            assert_eq!(played_with(other, name, "MBR", "MBR", false), changed, "{name}");
        }
        assert_eq!(played_with("12ABCD", "short", "MBR", "MBR", false).0, Some(super::EXIT_DONE as i32));
    }

    #[test]
    fn a_failure_after_erasing_is_told_apart() {
        let (code, notes, message) = played("fails", "MBR", "MBR", true);
        assert_eq!((code, notes.as_str()), (Some(super::EXIT_ERASED as i32), "clear"));
        assert_eq!(message, "Not enough space");
    }

    /// Runs the script the way the reset does, but without administrator rights and for a disk that doesn't
    /// exist, with a size no disk has, so it stops at its first check: `cargo test dry_run -- --ignored`. The
    /// message file is in a folder named with a curly quote and two spaces, and the first folder PSModulePath
    /// names holds a Storage module of its own, as a program could plant in the user's Documents.
    #[test]
    #[ignore]
    fn the_script_runs_and_reports_errors() {
        let disk = crate::hardware::Disk {
            number: 63,
            model: "None".to_owned(),
            serial: "DRY RUN'1".to_owned(),
            size: 1,
            bus: crate::hardware::BUS_USB,
            removable_media: true,
            solid_state: None,
            volumes: Vec::new(),
        };
        let base = std::env::temp_dir().join(format!("UpdateCheck-test-usb-{}", std::process::id()));
        let folder = base.join("O\u{2019}Brien  x");
        let planted = base.join(r"Modules\Storage");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&planted).unwrap();
        let marker = base.join("planted.txt");
        std::fs::write(
            planted.join("Storage.psm1"),
            format!("function Get-Disk {{ [IO.File]::WriteAllText('{}', 'x'); throw 'planted' }}", marker.display()),
        )
        .unwrap();
        let module_path = format!("{};{}", base.join("Modules").display(), std::env::var("PSModulePath").unwrap());
        let run = |parameters: String| {
            std::process::Command::new(crate::system::powershell())
                .raw_arg(parameters)
                .env("PSModulePath", &module_path)
                .creation_flags(crate::system::CREATE_NO_WINDOW)
                .status()
                .unwrap()
        };
        // Without the script's first command, PowerShell takes the planted module.
        run(crate::elevated::parameters("try{Get-Disk -Number 63}catch{}"));
        let planted_ran = std::fs::remove_file(&marker).is_ok();
        let (message_path, mut message_file) = crate::elevated::message_file(&folder, "usb").unwrap();
        let protected = ["C:".to_owned()];
        let script = super::script(&disk, super::FileSystem::ExFat, "x", &protected, &message_path);
        let status = run(crate::elevated::parameters(&script));
        // Written into the file that was held open all along, which couldn't be deleted meanwhile.
        let held = std::fs::remove_file(&message_path);
        let message = crate::elevated::read_message(&mut message_file);
        drop(message_file);
        let left = marker.exists();
        let _ = std::fs::remove_dir_all(&base);
        println!("exit {:?}, message {message:?}", status.code());
        assert!(planted_ran, "the planted module wasn't found, so the test proves nothing");
        assert!(!left, "the script ran the planted Get-Disk");
        assert_eq!(status.code(), Some(super::EXIT_FAILED as i32));
        assert!(!message.trim().is_empty() && !message.contains("planted"), "{message}");
        assert!(held.is_err());
    }
}
