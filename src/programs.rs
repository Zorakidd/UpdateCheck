//! What a program file says about itself, which program a command or a shortcut starts, and how much memory the
//! programs of a folder use right now. All of it only reads.

use std::path::{Path, PathBuf};

use crate::system;

/// What a program's file names itself and its maker. Empty where it doesn't.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    pub name: String,
    pub maker: String,
}

pub fn about(file: &Path) -> About {
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let path = system::wide(file);
    let mut unused = 0;
    // SAFETY: The path ends with a zero and outlives the call, and `unused` is a local out-parameter.
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), &mut unused) };
    if size == 0 {
        return About::default();
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: The buffer has the length given, and the path is as before.
    if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return About::default();
    }
    let query = |what: &str| -> Option<&[u16]> {
        let what = system::wide(what);
        let (mut at, mut length) = (std::ptr::null_mut(), 0u32);
        // SAFETY: `data` is the whole block Windows filled in above, `what` ends with a zero, and both results are
        // local out-parameters.
        let found = unsafe { VerQueryValueW(data.as_ptr().cast(), what.as_ptr(), &mut at, &mut length) } != 0;
        // SAFETY: On success it points at `length` UTF-16 units inside `data`, which outlives the slice.
        (found && length > 0 && !at.is_null())
            .then(|| unsafe { std::slice::from_raw_parts(at.cast::<u16>(), length as usize) })
    };
    // The first language it has: a pair of numbers, not text, whose length is given in bytes.
    let language = query(r"\VarFileInfo\Translation").filter(|pair| pair.len() >= 4);
    let language = language.map_or("040904b0".to_owned(), |pair| format!("{:04x}{:04x}", pair[0], pair[1]));
    let text = |name: &str| {
        let text = query(&format!(r"\StringFileInfo\{language}\{name}")).map(system::from_wide);
        text.map(|text| text.trim().to_owned()).unwrap_or_default()
    };
    About { name: text("FileDescription"), maker: text("CompanyName") }
}

/// Makers of virus protection, by what is in the name they put on their files.
const PROTECTORS: [&str; 19] = [
    "avast",
    "avg",
    "avira",
    "bitdefender",
    "eset",
    "f-secure",
    "g data",
    "gen digital",
    "kaspersky",
    "malwarebytes",
    "mcafee",
    "norton",
    "nortonlifelock",
    "panda",
    "sophos",
    "symantec",
    "trend micro",
    "webroot",
    "withsecure",
];

/// Makers whose background programs belong to a driver: for graphics, sound or a touchpad.
const DRIVER_MAKERS: [&str; 7] =
    ["advanced micro devices", "amd", "conexant", "elan microelectronics", "nvidia", "realtek", "synaptics"];

/// Whether the maker is one of those, by whole words: "eset" is no part of "Reset Software".
fn is_one_of(maker: &str, makers: &[&str]) -> bool {
    let words =
        |text: &str| text.split(|char: char| !char.is_alphanumeric()).map(str::to_lowercase).collect::<Vec<_>>();
    let maker = words(maker);
    makers.iter().any(|name| {
        let name = words(name);
        maker.windows(name.len()).any(|part| part == name)
    })
}

/// Whether the maker of a program makes virus protection.
pub fn is_protector(maker: &str) -> bool {
    is_one_of(maker, &PROTECTORS)
}

/// Whether the maker's background programs belong to a driver.
pub fn is_driver_maker(maker: &str) -> bool {
    is_one_of(maker, &DRIVER_MAKERS)
}

/// Whether the program is gone, rather than out of sight: its drive is built in and there, and Windows says there is
/// no such file. A folder this account can't look into doesn't count.
pub fn is_gone(file: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_FIXED: u32 = 3;
    let Some(root) = file.to_str().and_then(|file| file.get(..3)) else { return false };
    // SAFETY: The path ends in a null and outlives the call.
    let fixed = unsafe { GetDriveTypeW(system::wide(root).as_ptr()) } == DRIVE_FIXED;
    fixed && Path::new(root).is_dir() && matches!(file.try_exists(), Ok(false))
}

/// The program a command starts, with its environment variables expanded already. Without quotes, Windows tries
/// each part up to a space, and so does this.
pub fn of_command(command: &str) -> Option<PathBuf> {
    program_in(command, |path| path.is_file())
}

fn program_in(command: &str, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        let path = PathBuf::from(rest.split('"').next()?);
        return path.is_absolute().then_some(path);
    }
    let ends = command.match_indices(' ').map(|(at, _)| at).chain([command.len()]);
    let mut first = None;
    for end in ends {
        let path = PathBuf::from(&command[..end]);
        let with_ending = PathBuf::from(format!("{}.exe", &command[..end]));
        if exists(&path) {
            return Some(path);
        }
        if exists(&with_ending) {
            return Some(with_ending);
        }
        // None is there: the one that ends like a program is what is missing.
        if first.is_none() && path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("exe")) {
            first = Some(path);
        }
    }
    first.filter(|path| path.is_absolute())
}

/// What a shortcut opens. None for one that opens no file, such as a Store app's.
pub fn of_shortcut(file: &Path) -> Option<PathBuf> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
        STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
    use windows::core::{Interface, PCWSTR};

    let path = system::wide(file);
    // SAFETY: COM is started on this thread and stopped only if it started here, after the last interface was
    // dropped. The path ends with a zero and outlives the calls, and the buffer knows its length.
    let target = unsafe {
        let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let target = (|| -> windows::core::Result<String> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.cast::<IPersistFile>()?.Load(PCWSTR(path.as_ptr()), STGM_READ)?;
            let mut target = [0u16; 1024];
            link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
            Ok(system::from_wide(&target))
        })();
        let target = target.ok();
        if started {
            CoUninitialize();
        }
        target
    };
    let target = system::expand(&target?);
    (!target.is_empty()).then(|| PathBuf::from(target))
}

/// A program running right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub id: u32,
    /// Its file's name, such as "firefox.exe".
    pub name: String,
    /// The memory it has for itself alone, in bytes.
    pub memory: u64,
    /// How long it has kept a processor busy since it started, in hundreds of nanoseconds.
    pub busy: u64,
    /// Its session: 0 for services, another for each account signed in.
    pub session: u32,
    /// The one that started it, whose number may belong to another by now.
    pub parent: u32,
    /// When it started, in hundreds of nanoseconds.
    pub started: u64,
}

/// Every program running, from one question to Windows, which takes about a millisecond.
pub fn running() -> Vec<Running> {
    use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
    use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
    const TOO_SMALL: i32 = 0xC000_0004_u32 as i32;
    // In units of 8 bytes, so that the entries, which hold pointers, are aligned in it.
    let mut buffer = vec![0u64; 64 * 1024];
    let mut needed = 0u32;
    for _ in 0..6 {
        let size = (buffer.len() * 8) as u32;
        // SAFETY: The buffer has the size given, and `needed` is a local out-parameter.
        let status = unsafe {
            NtQuerySystemInformation(SystemProcessInformation, buffer.as_mut_ptr().cast(), size, &mut needed)
        };
        match status {
            0 => break,
            // More may start until the next try.
            TOO_SMALL => buffer.resize(needed as usize / 8 + 16 * 1024, 0),
            _ => return Vec::new(),
        }
    }
    let end = buffer.len() * 8;
    let mut found = Vec::new();
    let mut at = 0usize;
    while at + size_of::<SYSTEM_PROCESS_INFORMATION>() <= end {
        // SAFETY: Windows wrote an entry at `at`, a multiple of 8 inside the buffer, with room for all of it. The
        // struct is integers and pointers, which any bytes are valid for.
        let entry: SYSTEM_PROCESS_INFORMATION =
            unsafe { std::ptr::read(buffer.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_PROCESS_INFORMATION>()) };
        let name = match entry.ImageName.Buffer.is_null() {
            true => String::new(),
            // SAFETY: The name points into the same buffer and has the length given, in bytes.
            false => String::from_utf16_lossy(unsafe {
                std::slice::from_raw_parts(entry.ImageName.Buffer, entry.ImageName.Length as usize / 2)
            }),
        };
        // Windows' headers keep these to themselves: at bytes 24, 32 and 40 of the reserved part are when it started
        // and the times spent in the program and in Windows for it.
        let time = |from: usize| entry.Reserved1[from..from + 8].try_into().map_or(0, u64::from_le_bytes);
        found.push(Running {
            id: entry.UniqueProcessId as usize as u32,
            name,
            memory: entry.PrivatePageCount as u64,
            busy: time(32) + time(40),
            session: entry.SessionId,
            parent: entry.Reserved2 as usize as u32,
            started: time(24),
        });
        if entry.NextEntryOffset == 0 {
            break;
        }
        at += entry.NextEntryOffset as usize;
    }
    found
}

/// The file a running program was started from. None for one Windows doesn't let this account ask about.
pub fn file_of(id: u32) -> Option<PathBuf> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    // SAFETY: Takes any process id. A null handle is handled, and an open one is closed once below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if process.is_null() {
        return None;
    }
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: `process` is open, and `length` is the buffer's length.
    let read = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut length) };
    // SAFETY: `process` was opened above and isn't used after this.
    unsafe { CloseHandle(process) };
    (read != 0).then(|| PathBuf::from(String::from_utf16_lossy(&path[..length as usize])))
}

/// The programs running right now, each with its file where Windows says it.
#[derive(Default)]
pub struct Memory(Vec<(PathBuf, u64)>);

impl Memory {
    pub fn now() -> Memory {
        let running = running().into_iter();
        Memory(running.filter_map(|program| Some((file_of(program.id)?, program.memory))).collect())
    }

    /// What the program uses right now, together with the others in its folder, as programs often start more of
    /// their own. One in a folder it shares with strangers, such as Windows' own, is counted alone.
    pub fn of(&self, program: &Path) -> u64 {
        let folder = program.parent().filter(|folder| !shared(folder));
        let belongs = |file: &Path| match folder {
            Some(folder) => below(file, folder),
            None => same(file, program),
        };
        self.0.iter().filter(|(file, _)| belongs(file)).map(|(_, memory)| memory).sum()
    }
}

pub fn lower(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn same(one: &Path, other: &Path) -> bool {
    lower(one) == lower(other)
}

pub fn below(file: &Path, folder: &Path) -> bool {
    lower(file).strip_prefix(&lower(folder)).is_some_and(|rest| rest.starts_with('\\'))
}

/// Whether programs that have nothing to do with each other are in the folder.
fn shared(folder: &Path) -> bool {
    const NAMES: [&str; 7] = ["downloads", "desktop", "documents", "programs", "bin", "release", "tools"];
    let name = folder.file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
    let windows = system::windows_dir();
    folder.parent().is_none()
        || same(folder, &windows)
        || below(folder, &windows)
        || folder.components().count() <= 2
        || NAMES.contains(&name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makers_are_known_by_whole_words() {
        for maker in
            ["Avast Software", "AVG Technologies CZ, s.r.o.", "G DATA CyberDefense AG", "ESET", "Sophos Limited"]
        {
            assert!(is_protector(maker), "{maker}");
        }
        for maker in ["Realtek Semiconductor", "NVIDIA Corporation", "Advanced Micro Devices, Inc.", "AMD"] {
            assert!(is_driver_maker(maker) && !is_protector(maker), "{maker}");
        }
        for maker in ["Reset Software", "Ubisoft", "Amdocs", ""] {
            assert!(!is_protector(maker) && !is_driver_maker(maker), "{maker}");
        }
    }

    #[test]
    fn the_program_of_a_command_is_found_as_windows_does() {
        let there = |name: &'static str| move |path: &Path| path == Path::new(name);
        let quoted = r#""C:\Program Files\App\app.exe" --tray"#;
        assert_eq!(program_in(quoted, |_| false), Some(PathBuf::from(r"C:\Program Files\App\app.exe")));
        let bare = r"C:\Program Files\App\app.exe --tray now";
        let app = PathBuf::from(r"C:\Program Files\App\app.exe");
        assert_eq!(program_in(bare, there(r"C:\Program Files\App\app.exe")), Some(app.clone()));
        assert_eq!(program_in(bare, |_| false), Some(app), "one that is gone is still named");
        let no_ending = program_in(r"C:\Tools\sync /quiet", there(r"C:\Tools\sync.exe"));
        assert_eq!(no_ending, Some(PathBuf::from(r"C:\Tools\sync.exe")));
        // Found through the PATH, so where it is isn't known.
        assert_eq!(program_in("rundll32.exe something", |_| false), None);
        assert_eq!(program_in("", |_| false), None);
    }

    #[test]
    fn programs_say_what_they_are() {
        let about = about(&system::windows_dir().join("explorer.exe"));
        assert!(!about.name.is_empty() && about.maker.contains("Microsoft"), "{about:?}");
        assert_eq!(super::about(Path::new(r"C:\no\such.exe")), About::default());
    }

    #[test]
    fn this_program_is_among_those_running() {
        let own = std::process::id();
        let running = running();
        let found = running.iter().find(|program| program.id == own).expect("this test");
        let exe = std::env::current_exe().unwrap();
        assert!(exe.file_name().unwrap().to_string_lossy().eq_ignore_ascii_case(&found.name));
        assert!((100_000..10_000_000_000).contains(&found.memory), "{}", found.memory);
        assert!(found.session > 0 || found.busy > 0);
        assert!(same(&file_of(own).unwrap(), &exe));
    }

    #[test]
    fn a_programs_memory_counts_its_folder_but_not_strangers() {
        let list = [
            (r"C:\Apps\Chat\chat.exe", 10),
            (r"C:\Apps\Chat\v2\helper.exe", 5),
            (r"C:\Apps\Chatter\other.exe", 100),
            (r"C:\Windows\System32\a.exe", 7),
            (r"C:\Windows\System32\b.exe", 8),
        ];
        let memory = Memory(list.map(|(file, memory)| (PathBuf::from(file), memory)).into());
        assert_eq!(memory.of(Path::new(r"c:\apps\chat\CHAT.exe")), 15);
        assert_eq!(memory.of(&system::windows_dir().join(r"System32\a.exe")), 7);
        assert_eq!(memory.of(Path::new(r"C:\Apps\Gone\gone.exe")), 0);
    }
}
