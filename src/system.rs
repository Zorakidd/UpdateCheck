//! Windows itself: the registry, the shell, processes, windows, and starting with Windows.

use std::ffi::OsStr;
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, GetLastError, HANDLE, HWND, LPARAM, RECT, WAIT_OBJECT_0};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, GetMonitorInfoW, GetSysColor,
    HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::Diagnostics::Debug::{
    FORMAT_MESSAGE_FROM_SYSTEM, FORMAT_MESSAGE_IGNORE_INSERTS, FormatMessageW,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_BINARY, REG_DWORD,
    REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD, RRF_RT_REG_SZ,
    RRF_SUBKEY_WOW6464KEY, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW,
    RegGetValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Shell::{
    QUERY_USER_NOTIFICATION_STATE, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    SHQueryUserNotificationState, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, MessageBoxW, MsgWaitForMultipleObjectsEx,
    QS_ALLINPUT, SPI_GETHIGHCONTRAST, SPI_GETWORKAREA, SW_HIDE, SW_RESTORE, SW_SHOWNORMAL, SetForegroundWindow,
    ShowWindow, SystemParametersInfoW,
};

pub const APP_NAME: &str = "UpdateCheck";
pub const TITLE: &str = "Update Check";
pub const USER_AGENT: &str = "Update-Check";
/// Cargo.toml's major and minor version, with the number of commits as the patch version: see build.rs.
pub const VERSION: &str = env!("UPDATE_CHECK_VERSION");

const POLICY_KEY: &str = r"SOFTWARE\Policies\UpdateCheck";
const INSTANCE_MUTEX: &str = r"Local\UpdateCheck.SingleInstance";
/// A copy in a sandbox runs beside the real one.
const SANDBOX_MUTEX: &str = r"Local\UpdateCheck.Sandbox";

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
/// The user cancelled a prompt, such as the one asking for administrator rights.
pub const ERROR_CANCELLED: u32 = 1223;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_MORE_DATA: u32 = 234;
/// What conhost.exe ends with, before it shows anything, where the account it runs in uses the legacy console: it
/// starts no program itself there.
const E_INVALIDARG: u32 = 0x8007_0057;

/// Text as Windows wants it: UTF-16 with a terminating zero.
pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// UTF-16 text up to its terminating zero, if any.
pub fn from_wide(text: &[u16]) -> String {
    let end = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// The text with the environment variables in it filled in, such as `%ProgramFiles%`.
pub fn expand(text: &str) -> String {
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    let source = wide(text);
    let mut expanded = vec![0u16; 4096];
    // SAFETY: The source ends with a zero and outlives the call, and the length given is the buffer's.
    let length = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), expanded.as_mut_ptr(), expanded.len() as u32) };
    if length == 0 || length as usize > expanded.len() { text.to_owned() } else { from_wide(&expanded) }
}

/// Windows' own description of an error code, such as "Access is denied."
pub fn error_text(code: u32) -> String {
    let mut buffer = [0u16; 512];
    // SAFETY: The size passed is the buffer's in u16s, and with FORMAT_MESSAGE_IGNORE_INSERTS no arguments are read.
    let length = unsafe {
        FormatMessageW(
            FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
            std::ptr::null(),
            code,
            0,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            std::ptr::null(),
        )
    };
    let text = String::from_utf16_lossy(&buffer[..length as usize]).trim().to_owned();
    if text.is_empty() { format!("Error {code}") } else { text }
}

pub fn last_error() -> u32 {
    // SAFETY: The call only returns a value.
    unsafe { GetLastError() }
}

/// A function of one of Windows' DLLs that is looked up when it is needed, for one that older versions of
/// Windows 10 lack: linking to it would keep the app from starting on those at all. The DLL stays loaded.
///
/// # Safety
/// `F` must be an `unsafe extern "system" fn` type with the function's exact signature.
pub unsafe fn system_function<F: Copy>(dll: &str, name: &std::ffi::CStr) -> Option<F> {
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    // SAFETY: The temporary name ends with a zero and lives until the call returns, and the file handle must be null.
    let module = unsafe { LoadLibraryExW(wide(dll).as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return None;
    }
    // SAFETY: `module` is loaded and never freed, and a CStr ends with a zero.
    let address = unsafe { GetProcAddress(module, name.as_ptr().cast()) }?;
    // SAFETY: F is as large as a function pointer, checked above, and the caller vouches that it is this function's
    // type. The DLL is never unloaded, so the pointer stays valid.
    Some(unsafe { std::mem::transmute_copy(&address) })
}

/// Windows looks for a DLL loaded by its name in the app's own folder first, and the app is often run from
/// Downloads, where anything downloaded can leave a file named like one of Windows' DLLs. From here on, such a
/// DLL is only looked for in System32. The DLLs the .exe links to are looked for there from the start: see
/// build.rs.
pub fn load_dlls_from_system32_only() {
    use windows_sys::Win32::System::LibraryLoader::SetDefaultDllDirectories;
    // SAFETY: Takes only flags, and LOAD_LIBRARY_SEARCH_SYSTEM32 is one it accepts.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// Gives memory back to Windows that was freed but that Windows' own allocator still keeps for the app. Worth it
/// after something that needed a lot of it for a moment.
pub fn give_memory_back() {
    use windows_sys::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    use windows_sys::Win32::System::SystemServices::{
        HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
    };

    let info = HEAP_OPTIMIZE_RESOURCES_INFORMATION { Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, Flags: 0 };
    let size = size_of_val(&info);
    // SAFETY: No heap means every heap of the process. `info` is the structure this request takes, with its size,
    // and is only read during the call.
    unsafe { HeapSetInformation(std::ptr::null_mut(), HeapOptimizeResources, (&raw const info).cast(), size) };
}

/// UTF-16 text that a Windows function handed out as a pointer to its first character.
///
/// # Safety
/// `text` must be null or point to text that ends in a zero.
pub unsafe fn from_wide_pointer(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut length = 0;
    // SAFETY: The caller promises a zero at the end, and the loop stops at it, so every read is inside the text.
    while unsafe { *text.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: The `length` units before the zero were all just read, so they are all part of the text.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) })
}

/// Where Windows lives, normally C:\Windows. Asked of Windows rather than read from %SystemRoot%, which the
/// program that started the app could have pointed anywhere: the programs in System32 are also started with
/// administrator rights.
pub fn windows_dir() -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut buffer = [0u16; 260];
    // SAFETY: The length passed is the buffer's in u16s.
    let length = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    // Too long for the buffer, the length returned is the size needed instead.
    if length == 0 || length >= buffer.len() {
        return PathBuf::from(r"C:\Windows");
    }
    PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length]))
}

/// A program of Windows', by its full path, so a file of the same name elsewhere on PATH is never run.
pub fn system32(name: &str) -> PathBuf {
    windows_dir().join("System32").join(name)
}

/// The first build of Windows 11. Windows 10 has lower ones.
pub const WINDOWS_11: u32 = 22000;

/// The build of Windows, such as 26100.
pub fn windows_build() -> Option<u32> {
    crate::sandbox::pretended("windows build")
        .or_else(|| reg_string(Hive::LocalMachine, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuild"))?
        .parse()
        .ok()
}

/// Whether this is Windows 10, which has some things in other places than Windows 11, or not at all.
pub fn is_windows_10() -> bool {
    windows_build().is_some_and(|build| build < WINDOWS_11)
}

/// Whether this is a Windows for servers, which ships with other values than the one for PCs.
pub fn is_server() -> bool {
    let here = || reg_string(Hive::LocalMachine, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "InstallationType");
    crate::sandbox::pretended("windows kind").or_else(here).is_some_and(|kind| kind != "Client")
}

/// The memory Windows can use, in bytes. A little less than what is built in.
pub fn usable_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: Windows fills in the struct, whose size is set.
    let read = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    read.then_some(status.ullTotalPhys)
}

/// A folder of the user's or of Windows', by its known-folder ID, wherever it was moved to.
pub fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    known_folder_as(id, 0)
}

/// The same, with Windows' KF_FLAG options for what to do about the folder.
pub fn known_folder_as(id: &windows_sys::core::GUID, options: i32) -> Option<PathBuf> {
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    let mut path: *mut u16 = std::ptr::null_mut();
    // SAFETY: `id` is a live GUID, a null token means the current user, and `path` is a local out-parameter.
    let result = unsafe { SHGetKnownFolderPath(id, options as u32, std::ptr::null_mut(), &mut path) };
    // SAFETY: On success `path` is Windows' text ending in a zero, and it is freed only after this copies it.
    let found = (result == 0 && !path.is_null()).then(|| PathBuf::from(unsafe { from_wide_pointer(path) }));
    // The text is the caller's to free, even when the call failed.
    // SAFETY: The pointer came from SHGetKnownFolderPath and is freed only here; a null one is fine.
    unsafe { windows_sys::Win32::System::Com::CoTaskMemFree(path.cast()) };
    found
}

/// The user's Downloads folder, wherever it was moved to, even if its drive isn't there right now.
pub fn downloads_dir() -> Option<PathBuf> {
    use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DONT_VERIFY};
    known_folder_as(&FOLDERID_Downloads, KF_FLAG_DONT_VERIFY)
        .or_else(|| std::env::var_os("USERPROFILE").map(|profile| PathBuf::from(profile).join("Downloads")))
}

/// The folder 64-bit programs are installed to, normally C:\Program Files.
pub fn program_files_dir() -> PathBuf {
    known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_ProgramFiles)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
}

/// Where an open file really is, links and mounted folders on the way followed. `volume` is how the path begins:
/// with its drive letter for VOLUME_NAME_DOS, as [`std::fs::canonicalize`] gives it, with the volume's
/// \\?\Volume{…} name for VOLUME_NAME_GUID, or with its device for VOLUME_NAME_NT.
pub fn final_path(file: &std::fs::File, volume: u32) -> io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW};
    let mut buffer = vec![0u16; 512];
    loop {
        // SAFETY: The handle is borrowed from a live File, and the length passed is the buffer's in u16s.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                FILE_NAME_NORMALIZED | volume,
            )
        } as usize;
        match len {
            0 => return Err(io::Error::last_os_error()),
            // Without the null at its end.
            len if len < buffer.len() => return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]))),
            // Too small, and `len` is the room it needs.
            len => buffer.resize(len, 0),
        }
    }
}

/// Follows the programs a process starts, leaving out the host of its console window: for a console Update Check
/// opened, the command given to it or typed into it.
pub struct Programs {
    process_id: u32,
    /// The one running at the last look. It is held open, as its exit code is gone with it otherwise.
    running: Option<(u32, Option<OwnedHandle>)>,
    failed: bool,
}

impl Programs {
    pub fn of(process_id: u32) -> Programs {
        Programs { process_id, running: None, failed: false }
    }

    /// Whether one is running now, and whether one of those seen running ended with an error. One whose exit code
    /// can't be read counts as an error too.
    pub fn look(&mut self) -> (bool, bool) {
        let mut programs = Vec::new();
        let (mut listed, mut in_host) = (false, false);
        each_process(|id, parent, name| {
            let host = || ["conhost.exe", "OpenConsole.exe"].iter().any(|host| same_name(name, host));
            if id == self.process_id {
                (listed, in_host) = (true, host());
            } else if parent == self.process_id && !host() {
                programs.push(id);
            }
            false
        });
        // Without a list there is nothing new to say.
        if !listed {
            return (self.running.is_some(), self.failed);
        }
        self.follow(programs, in_host)
    }

    /// Goes by the `programs` that name this process as their parent.
    fn follow(&mut self, programs: Vec<u32>, in_host: bool) -> (bool, bool) {
        let followed = self.running.as_ref().map(|(id, _)| *id);
        // One at a time until it ends, as a command can run two at once.
        let now = followed.filter(|id| programs.contains(id)).or_else(|| {
            // Windows gives the number of a process that ended to a new one, so a program that was there first is
            // some other's.
            programs.into_iter().rfind(|&id| !started_before(id, self.process_id))
        });
        // Started through the host of its window, the console is what that runs.
        if in_host {
            let Some(console) = now else { return (false, false) };
            self.process_id = console;
            return self.look();
        }
        if followed != now {
            if let Some((_, process)) = self.running.take() {
                self.failed |= process.as_ref().and_then(exit_code) != Some(0);
            }
            self.running = now.map(|id| (id, open_to_query(id)));
        }
        (now.is_some(), self.failed)
    }
}

fn open_to_query(process_id: u32) -> Option<OwnedHandle> {
    // SAFETY: Takes any process id. A null handle is handled below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    // SAFETY: An open handle nothing else owns, which is closed with what is returned.
    (!process.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(process) })
}

/// Whether the process `first` started before `second`. One that can't be asked although `second` can isn't of
/// this account, as parts of Windows aren't, so `second` hasn't started it either.
fn started_before(first: u32, second: u32) -> bool {
    let started = |process_id: u32| {
        let process = open_to_query(process_id)?;
        let mut times = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
        let [created, ended, kernel, user] = &mut times;
        // SAFETY: The handle is open with the right this needs, and the times are local out-parameters.
        let ok = unsafe { GetProcessTimes(process.as_raw_handle(), created, ended, kernel, user) } != 0;
        ok.then_some((created.dwHighDateTime, created.dwLowDateTime))
    };
    match (started(first), started(second)) {
        (Some(first), Some(second)) => first < second,
        (first, second) => first.is_none() && second.is_some(),
    }
}

/// The code a process ended with, or 259 (STILL_ACTIVE) while it runs.
fn exit_code(process: &OwnedHandle) -> Option<u32> {
    let mut code = 0;
    // SAFETY: The handle is open with the right this needs, and `code` is a local out-parameter.
    (unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } != 0).then_some(code)
}

/// The ids of the processes of this session that run a program of the file name `name`, but not those of other
/// accounts signed in, which have sessions of their own.
pub fn processes_named(name: &str) -> io::Result<Vec<u32>> {
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    let session_of = |process_id: u32| {
        let mut session = 0;
        // SAFETY: Takes any process id, and `session` is a local out-parameter.
        (unsafe { ProcessIdToSessionId(process_id, &mut session) } != 0).then_some(session)
    };
    // SAFETY: The call only returns a value.
    let own = session_of(unsafe { GetCurrentProcessId() }).ok_or_else(io::Error::last_os_error)?;
    let mut found = Vec::new();
    each_process(|process_id, _, program| {
        if same_name(program, name) && session_of(process_id) == Some(own) {
            found.push(process_id);
        }
        false
    });
    Ok(found)
}

/// Ends the processes of this session that run a program of the file name `name`, as `taskkill /f /im` does,
/// but not those of other accounts signed in, which have sessions of their own. How many it ended.
pub fn end_processes(name: &str) -> io::Result<usize> {
    if crate::sandbox::on() {
        return Ok(0);
    }
    use windows_sys::Win32::System::Threading::{PROCESS_TERMINATE, TerminateProcess};
    let (mut ended, mut failed) = (0, None);
    for process_id in processes_named(name)? {
        // SAFETY: Takes any process id. A null handle is handled, and an open one is closed once below.
        let process = unsafe { OpenProcess(PROCESS_TERMINATE, 0, process_id) };
        if process.is_null() {
            let error = io::Error::last_os_error();
            // One that ended in the meantime has no process left to open.
            if error.raw_os_error() != Some(ERROR_INVALID_PARAMETER as i32) {
                failed = Some(error);
            }
            continue;
        }
        // SAFETY: `process` is open with PROCESS_TERMINATE and is closed only after this.
        match unsafe { TerminateProcess(process, 1) } {
            0 => failed = Some(io::Error::last_os_error()),
            _ => ended += 1,
        }
        // SAFETY: `process` was opened above and isn't used after this.
        unsafe { close_handle(process) };
    }
    failed.map_or(Ok(ended), Err)
}

/// Waits for the processes to end, but not longer than `limit` for all of them. Whether they did. One that
/// can't be waited for, as it runs as administrator, counts as still running.
pub fn wait_for_processes(process_ids: &[u32], limit: Duration) -> bool {
    use windows_sys::Win32::System::Threading::PROCESS_SYNCHRONIZE;
    let deadline = Instant::now() + limit;
    process_ids.iter().all(|&process_id| {
        // SAFETY: Takes any process id. A null handle is handled, and an open one is closed once below.
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, process_id) };
        if process.is_null() {
            // One that ended already has no process left to open.
            return last_error() == ERROR_INVALID_PARAMETER;
        }
        let left = deadline.saturating_duration_since(Instant::now()).as_millis();
        // u32::MAX would be INFINITE.
        let millis = u32::try_from(left).unwrap_or(u32::MAX).min(u32::MAX - 1);
        // SAFETY: `process` is open with PROCESS_SYNCHRONIZE until it is closed below.
        let ended = unsafe { WaitForSingleObject(process, millis) } == WAIT_OBJECT_0;
        // SAFETY: `process` was opened above and isn't used after this.
        unsafe { close_handle(process) };
        ended
    })
}

/// Goes through the processes running now, with each one's id, its parent's and the file name of its program,
/// until `visit` says it found what it looked for. Whether it did.
fn each_process(mut visit: impl FnMut(u32, u32, &[u16]) -> bool) -> bool {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    // SAFETY: Takes only flags and an id. The snapshot it gives is closed once, at the end.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return false;
    }
    // SAFETY: PROCESSENTRY32W is integers and an array of u16s, for which all zeros are valid.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut found = false;
    // SAFETY: The snapshot is open, and `entry` is a local whose `dwSize` holds its size.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more && !found {
        let name = &entry.szExeFile;
        let name = &name[..name.iter().position(|&unit| unit == 0).unwrap_or(name.len())];
        found = visit(entry.th32ProcessID, entry.th32ParentProcessID, name);
        // SAFETY: The same open snapshot and sized `entry` as for the first one.
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    // SAFETY: The snapshot is closed here only, after its last use; `visit` never sees it.
    unsafe { CloseHandle(snapshot) };
    found
}

/// Whether a file name as Windows gives it is `wanted`, its letters in either case.
fn same_name(name: &[u16], wanted: &str) -> bool {
    let lower = |unit: u16| u8::try_from(unit).map_or(unit, |byte| u16::from(byte.to_ascii_lowercase()));
    name.len() == wanted.encode_utf16().count()
        && name.iter().zip(wanted.encode_utf16()).all(|(&unit, other)| lower(unit) == lower(other))
}

/// When Microsoft Defender last updated its protection, from the registry, which anyone may read.
pub fn defender_updated() -> Option<std::time::SystemTime> {
    let key = r"SOFTWARE\Microsoft\Windows Defender\Signature Updates";
    let bytes = reg_binary(Hive::LocalMachine, key, "SignaturesLastUpdated")?;
    let ticks = u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?);
    // A FILETIME counts 100 nanoseconds since 1601.
    let since_1970 = std::time::Duration::from_nanos(ticks.checked_sub(116_444_736_000_000_000)?.checked_mul(100)?);
    std::time::UNIX_EPOCH.checked_add(since_1970)
}

pub fn powershell() -> PathBuf {
    system32(r"WindowsPowerShell\v1.0\powershell.exe")
}

/// winget by its full path: the alias the App Installer puts among the user's app execution aliases, or else
/// wherever PATH has it. Never by its bare name, which would also find a winget.exe in the folder this app is
/// in, often Downloads, and run that instead.
pub fn winget() -> Option<PathBuf> {
    if crate::sandbox::on() {
        return None;
    }
    let local = known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData);
    let alias = local.map(|local| local.join(r"Microsoft\WindowsApps\winget.exe")).filter(|alias| alias.exists());
    alias.or_else(|| {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("winget.exe"))
            .find(|winget| winget.exists())
    })
}

pub fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from(format!("{APP_NAME}.exe")))
}

/// Whether this is the release build that users run, which registers with Windows and updates itself.
/// Development builds leave both alone.
pub const fn is_release() -> bool {
    !cfg!(debug_assertions)
}

// The registry.

#[derive(Clone, Copy, Debug)]
pub enum Hive {
    LocalMachine,
    CurrentUser,
}

impl Hive {
    fn handle(self) -> HKEY {
        match self {
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
            Hive::CurrentUser => HKEY_CURRENT_USER,
        }
    }
}

/// A value's bytes, read from the 64-bit view of the registry, if it has one of the types in `flags`.
fn reg_value(hive: Hive, key: &str, value: &str, flags: u32) -> Option<Vec<u8>> {
    let key = wide(key);
    let value = wide(value);
    let mut size = 0u32;
    let flags = flags | RRF_SUBKEY_WOW6464KEY;
    // SAFETY: Both names end with a zero and outlive the call. With no buffer only the size is asked for.
    let status = unsafe {
        RegGetValueW(
            hive.handle(),
            key.as_ptr(),
            value.as_ptr(),
            flags,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    // The value can grow between the two calls.
    for _ in 0..4 {
        let mut data = vec![0u8; size as usize + 8];
        size = data.len() as u32;
        // SAFETY: `size` is the buffer's length in bytes, and both names end with a zero and outlive the call.
        let status = unsafe {
            RegGetValueW(
                hive.handle(),
                key.as_ptr(),
                value.as_ptr(),
                flags,
                std::ptr::null_mut(),
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match status {
            0 => {
                data.truncate(size as usize);
                return Some(data);
            }
            ERROR_MORE_DATA => continue,
            _ => return None,
        }
    }
    None
}

fn utf16(bytes: &[u8]) -> Vec<u16> {
    bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect()
}

/// A text value, with environment variables in it expanded. Empty text counts as none.
pub fn reg_string(hive: Hive, key: &str, value: &str) -> Option<String> {
    let text = from_wide(&utf16(&reg_value(hive, key, value, RRF_RT_REG_SZ)?)).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

pub fn reg_dword(hive: Hive, key: &str, value: &str) -> Option<u32> {
    let bytes = reg_value(hive, key, value, RRF_RT_REG_DWORD)?;
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

pub fn reg_qword(hive: Hive, key: &str, value: &str) -> Option<u64> {
    let bytes = reg_value(hive, key, value, RRF_RT_REG_QWORD)?;
    Some(u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?))
}

pub fn reg_binary(hive: Hive, key: &str, value: &str) -> Option<Vec<u8>> {
    reg_value(hive, key, value, RRF_RT_REG_BINARY)
}

/// A value as it is, whatever its type, for putting it back exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegData {
    pub kind: u32,
    pub bytes: Vec<u8>,
}

impl RegData {
    pub fn dword(data: u32) -> RegData {
        RegData { kind: REG_DWORD, bytes: data.to_le_bytes().to_vec() }
    }

    pub fn binary(data: &[u8]) -> RegData {
        RegData { kind: REG_BINARY, bytes: data.to_vec() }
    }

    pub fn text(data: &str) -> RegData {
        RegData { kind: REG_SZ, bytes: wide(data).iter().flat_map(|unit| unit.to_le_bytes()).collect() }
    }
}

/// A value of any type, exactly as it is stored: nothing in it is expanded.
pub fn reg_data(hive: Hive, key: &str, value: &str) -> Option<RegData> {
    let key = open_key(hive, key, KEY_READ).ok()?;
    let value = wide(value);
    let mut bytes = vec![0u8; 256];
    // The value can grow between two calls.
    for _ in 0..4 {
        let (mut kind, mut size) = (0u32, bytes.len() as u32);
        // SAFETY: The key is open for reading, the name ends with a zero, and `size` is the buffer's length in bytes.
        let status = unsafe {
            RegQueryValueExW(key.0, value.as_ptr(), std::ptr::null(), &mut kind, bytes.as_mut_ptr(), &mut size)
        };
        match status {
            0 => {
                bytes.truncate(size as usize);
                return Some(RegData { kind, bytes });
            }
            ERROR_MORE_DATA => bytes.resize(size as usize + 8, 0),
            _ => return None,
        }
    }
    None
}

/// Sets a value of any type, and creates the key first if it doesn't exist yet.
pub fn create_reg_data(hive: Hive, key: &str, value: &str, data: &RegData) -> io::Result<()> {
    let key = create_key(hive, key)?;
    // SAFETY: Pointer and length come from one slice, and the key is open with KEY_SET_VALUE.
    let status = unsafe {
        RegSetValueExW(key.0, wide(value).as_ptr(), 0, data.kind, data.bytes.as_ptr(), data.bytes.len() as u32)
    };
    if status == 0 { Ok(()) } else { Err(os_error(status)) }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: A Key is only made from a key Windows just opened, and this is the one place it is closed.
        unsafe { RegCloseKey(self.0) };
    }
}

fn open_key(hive: Hive, key: &str, access: u32) -> Result<Key, u32> {
    let mut handle: HKEY = std::ptr::null_mut();
    // SAFETY: The temporary name ends with a zero and lives past the call, and `handle` is a local out-parameter.
    let status = unsafe { RegOpenKeyExW(hive.handle(), wide(key).as_ptr(), 0, access | KEY_WOW64_64KEY, &mut handle) };
    if status == 0 { Ok(Key(handle)) } else { Err(status) }
}

pub fn reg_key_exists(hive: Hive, key: &str) -> bool {
    open_key(hive, key, KEY_READ).is_ok()
}

/// The names of a key's subkeys.
pub fn reg_subkeys(hive: Hive, key: &str) -> Vec<String> {
    let Ok(key) = open_key(hive, key, KEY_READ) else { return Vec::new() };
    let mut names = Vec::new();
    for index in 0.. {
        let mut name = [0u16; 256];
        let mut length = name.len() as u32;
        // SAFETY: The key is open for reading, `length` is the buffer's size in u16s, and the other pointers are null.
        let status = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                name.as_mut_ptr(),
                &mut length,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status != 0 {
            break;
        }
        names.push(String::from_utf16_lossy(&name[..length as usize]));
    }
    names
}

/// The names of a key's values.
pub fn reg_value_names(hive: Hive, key: &str) -> Vec<String> {
    let Ok(key) = open_key(hive, key, KEY_READ) else { return Vec::new() };
    let mut names = Vec::new();
    // Value names can be up to 16,383 characters long.
    let mut name = vec![0u16; 16_384];
    for index in 0.. {
        let mut length = name.len() as u32;
        // SAFETY: The key is open for reading, and `length` is set to the buffer's size in u16s before each call.
        let status = unsafe {
            RegEnumValueW(
                key.0,
                index,
                name.as_mut_ptr(),
                &mut length,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status != 0 {
            break;
        }
        names.push(String::from_utf16_lossy(&name[..length as usize]));
    }
    names
}

pub fn set_reg_string(hive: Hive, key: &str, value: &str, data: &str) -> io::Result<()> {
    write_string(&open_key(hive, key, KEY_SET_VALUE).map_err(os_error)?, value, data)
}

/// Sets a text value, and creates the key first if it doesn't exist yet. An empty `value` is the key's default.
pub fn create_reg_string(hive: Hive, key: &str, value: &str, data: &str) -> io::Result<()> {
    write_string(&create_key(hive, key)?, value, data)
}

fn write_string(key: &Key, value: &str, data: &str) -> io::Result<()> {
    let data = wide(data);
    // SAFETY: The length is the text's in bytes, its ending zero included, and the value's name ends with a zero.
    let status = unsafe {
        RegSetValueExW(key.0, wide(value).as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32)
    };
    if status == 0 { Ok(()) } else { Err(os_error(status)) }
}

/// Sets a DWORD, and creates the key first if it doesn't exist yet.
pub fn create_reg_dword(hive: Hive, key: &str, value: &str, data: u32) -> io::Result<()> {
    create_reg_data(hive, key, value, &RegData::dword(data))
}

fn create_key(hive: Hive, key: &str) -> io::Result<Key> {
    let mut handle: HKEY = std::ptr::null_mut();
    // SAFETY: The name ends with a zero and outlives the call, the optional pointers are null, and the new key's
    // handle lands in a local that only a Key takes over.
    let status = unsafe {
        RegCreateKeyExW(
            hive.handle(),
            wide(key).as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            std::ptr::null(),
            &mut handle,
            std::ptr::null_mut(),
        )
    };
    if status == 0 { Ok(Key(handle)) } else { Err(os_error(status)) }
}

/// Deletes a key with everything in it. A key that isn't there is fine.
pub fn delete_reg_tree(hive: Hive, key: &str) -> io::Result<()> {
    // SAFETY: The hive is a predefined key, and the temporary name ends with a zero and outlives the call.
    match unsafe { RegDeleteTreeW(hive.handle(), wide(key).as_ptr()) } {
        0 | ERROR_FILE_NOT_FOUND => Ok(()),
        status => Err(os_error(status)),
    }
}

/// The path of a key under HKEY_CURRENT_USER of a test's own, deleted once the test is done. The number in its name
/// keeps two test runs side by side, such as those of both builds, out of each other's way.
#[cfg(test)]
pub struct TestKey(String);

#[cfg(test)]
impl TestKey {
    const ALL: &str = r"Software\UpdateCheck-test";

    pub fn new(name: &str) -> TestKey {
        TestKey(format!(r"{}\{name}-{}", TestKey::ALL, std::process::id()))
    }
}

#[cfg(test)]
impl std::ops::Deref for TestKey {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TestKey {
    fn drop(&mut self) {
        let _ = delete_reg_tree(Hive::CurrentUser, &self.0);
        // The key around them all goes with the last one: this deletes no key that has another in it.
        // SAFETY: The temporary name ends with a zero and lives until the call returns.
        unsafe { windows_sys::Win32::System::Registry::RegDeleteKeyW(HKEY_CURRENT_USER, wide(TestKey::ALL).as_ptr()) };
    }
}

/// Sets a binary value, and creates the key first if it doesn't exist yet.
#[cfg(test)]
pub fn create_reg_binary(hive: Hive, key: &str, value: &str, data: &[u8]) -> io::Result<()> {
    let key = create_key(hive, key)?;
    // SAFETY: Pointer and length come from one slice, and the key is open with KEY_SET_VALUE.
    let status =
        unsafe { RegSetValueExW(key.0, wide(value).as_ptr(), 0, REG_BINARY, data.as_ptr(), data.len() as u32) };
    if status == 0 { Ok(()) } else { Err(os_error(status)) }
}

pub fn delete_reg_value(hive: Hive, key: &str, value: &str) -> io::Result<()> {
    let key = match open_key(hive, key, KEY_SET_VALUE) {
        Ok(key) => key,
        Err(ERROR_FILE_NOT_FOUND) => return Ok(()),
        Err(status) => return Err(os_error(status)),
    };
    // SAFETY: The key is open with KEY_SET_VALUE until `key` drops, and the name ends with a zero.
    match unsafe { RegDeleteValueW(key.0, wide(value).as_ptr()) } {
        0 | ERROR_FILE_NOT_FOUND => Ok(()),
        status => Err(os_error(status)),
    }
}

pub fn os_error(code: u32) -> io::Error {
    io::Error::from_raw_os_error(code as i32)
}

/// A policy the organization set for the app, if it set it as a DWORD.
pub fn policy(name: &str) -> Option<u32> {
    reg_dword(Hive::LocalMachine, POLICY_KEY, name)
}

/// Whether the app may update itself: always, unless the organization rolls out its versions itself.
pub fn self_update_allowed() -> bool {
    policy("DisableSelfUpdate") != Some(1)
}

// Disks.

/// The drive Windows is on, such as "C:".
pub fn system_drive() -> String {
    match windows_dir().components().next() {
        Some(std::path::Component::Prefix(drive)) => drive.as_os_str().to_string_lossy().into_owned(),
        _ => "C:".to_owned(),
    }
}

/// Free and total bytes of the volume `path` is on.
pub fn disk_space(path: &str) -> Option<(u64, u64)> {
    let mut path = path.to_owned();
    if !path.ends_with('\\') {
        path.push('\\');
    }
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: The temporary path ends with a zero and lives past the call, and the out-parameters are local u64s.
    let ok = unsafe { GetDiskFreeSpaceExW(wide(&path).as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
    (ok != 0).then_some((free, total))
}

/// The drive Windows is on with its free and total bytes.
pub fn system_drive_space() -> Option<(String, u64, u64)> {
    let drive = system_drive();
    let (free, total) = disk_space(&drive)?;
    Some((drive, free, total))
}

/// A size as Explorer shows it, in GB or TB counted in powers of 1024: "954 GB", "15.9 GB", "1.82 TB".
pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64 / 1024f64.powi(3);
    let mut unit = "GB";
    if value >= 1000.0 {
        value /= 1024.0;
        unit = "TB";
    }
    if value < 1.0 && unit == "GB" && bytes > 0 {
        let megabytes = (bytes as f64 / 1024f64.powi(2)).round();
        return format!("{megabytes} MB");
    }
    let decimals = if value < 10.0 {
        2
    } else if value < 100.0 {
        1
    } else {
        0
    };
    let mut text = format!("{value:.decimals$}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_owned();
    }
    format!("{text} {unit}")
}

// Running programs.

#[derive(Debug)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    /// Only the tests look at it.
    #[cfg_attr(not(test), expect(dead_code))]
    pub stderr: Vec<u8>,
}

/// Run a program without a console window, wait for it at most `timeout`, and collect what it printed.
/// A program that runs too long is ended, together with whatever it started, and gives a `TimedOut` error.
pub fn run_hidden(program: &Path, args: &[&str], timeout: Duration) -> io::Result<Output> {
    let deadline = Instant::now() + timeout;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    // Straight after the start, long before the program gets to start another one.
    let job = Job::holding(&child);
    let (sender, received) = std::sync::mpsc::channel();
    let streams = [
        child.stdout.take().map(|stream| Box::new(stream) as Box<dyn Read + Send>),
        child.stderr.take().map(|stream| Box::new(stream) as Box<dyn Read + Send>),
    ];
    for (index, stream) in streams.into_iter().enumerate() {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut stream) = stream {
                let _ = stream.read_to_end(&mut bytes);
            }
            let _ = sender.send((index, bytes));
        });
    }
    if let Err(error) = wait_for(&child, deadline) {
        if let Some(job) = &job {
            job.end();
        }
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    let status = child.wait()?;
    // The output ends once everything that holds it has let go, and a program it started and left running holds it
    // too. That one gets until the deadline, and is then ended, after which both outputs get another second.
    let mut output = [Vec::new(), Vec::new()];
    let mut left = output.len();
    let mut wait_until = deadline;
    let mut ended = false;
    while left > 0 {
        match received.recv_timeout(wait_until.saturating_duration_since(Instant::now())) {
            Ok((index, bytes)) => {
                output[index] = bytes;
                left -= 1;
            }
            Err(_) if !ended => {
                if let Some(job) = &job {
                    job.end();
                }
                ended = true;
                wait_until = Instant::now() + Duration::from_secs(1);
            }
            Err(_) => break,
        }
    }
    let [stdout, stderr] = output;
    Ok(Output { code: status.code(), stdout, stderr })
}

/// Wait for `child` to end, but not past `deadline`.
fn wait_for(child: &Child, deadline: Instant) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    let left = deadline.saturating_duration_since(Instant::now()).as_millis();
    // u32::MAX would be INFINITE.
    let millis = u32::try_from(left).unwrap_or(u32::MAX).min(u32::MAX - 1);
    // SAFETY: The process handle belongs to `child`, which is borrowed for the whole wait.
    match unsafe { WaitForSingleObject(child.as_raw_handle(), millis) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err(io::Error::new(io::ErrorKind::TimedOut, "the program didn't finish in time")),
        _ => Err(io::Error::last_os_error()),
    }
}

/// A program `run_hidden` started, together with whatever it starts from then on.
struct Job(HANDLE);

impl Job {
    /// None where Windows didn't make one.
    fn holding(child: &Child) -> Option<Job> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
        // SAFETY: Both pointers may be null: an unnamed job with default security.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return None;
        }
        let job = Job(handle);
        // SAFETY: Both handles are open: the job's owned by `job`, which closes it if this fails, and the process's
        // by the borrowed `child`.
        (unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) } != 0).then_some(job)
    }

    /// End every program in the job.
    fn end(&self) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        // SAFETY: The job's handle stays open as long as `self` lives.
        unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Job {
    /// The programs keep running: only `end` ends them.
    fn drop(&mut self) {
        // SAFETY: A job is only made from an open handle, and only this closes it, once.
        unsafe { close_handle(self.0) };
    }
}

/// A command line that gives a program exactly these arguments, quoted the way the C runtime reads them.
pub fn command_line<S: AsRef<str>>(args: &[S]) -> String {
    let mut line = String::new();
    for (index, arg) in args.iter().enumerate() {
        let arg = arg.as_ref();
        if index > 0 {
            line.push(' ');
        }
        let quote = arg.is_empty() || arg.contains([' ', '\t']);
        if quote {
            line.push('"');
        }
        let mut backslashes = 0;
        for char in arg.chars() {
            match char {
                '\\' => backslashes += 1,
                '"' => {
                    line.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                    line.push('"');
                    backslashes = 0;
                }
                _ => {
                    line.extend(std::iter::repeat_n('\\', backslashes));
                    line.push(char);
                    backslashes = 0;
                }
            }
        }
        line.extend(std::iter::repeat_n('\\', if quote { backslashes * 2 } else { backslashes }));
        if quote {
            line.push('"');
        }
    }
    line
}

// The shell.

/// Open a file, folder, web address or settings page the way Explorer would, or start a program, without
/// waiting for it.
pub fn shell_execute(verb: &str, file: &str, parameters: Option<&str>) -> Result<(), u32> {
    if crate::sandbox::on() {
        return Ok(());
    }
    let verb = wide(verb);
    let file = wide(file);
    let parameters = parameters.map(wide);
    // SAFETY: The struct holds only integers, raw pointers and a union of handles, so all zeros are valid.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ref().map_or(std::ptr::null(), |parameters| parameters.as_ptr());
    info.nShow = SW_SHOWNORMAL;
    // SAFETY: `cbSize` is set, and the strings end with a zero and outlive the call. With SEE_MASK_NOASYNC Windows
    // is done with them when it returns, and without SEE_MASK_NOCLOSEPROCESS it hands out no handle to close.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(last_error());
    }
    Ok(())
}

/// # Safety
///
/// `handle` is open and the caller's own, and nothing uses or closes it afterwards.
unsafe fn close_handle(handle: HANDLE) {
    // SAFETY: The caller vouches for the handle.
    unsafe { CloseHandle(handle) };
}

/// Whether `action` is a URI such as https://… or ms-settings:… rather than a command.
pub fn is_uri(action: &str) -> bool {
    let mut chars = action.chars();
    if !chars.next().is_some_and(|first| first.is_ascii_alphabetic()) {
        return false;
    }
    // A scheme of one letter is a drive, as in C:\Tools.
    for (index, char) in chars.enumerate() {
        if char == ':' {
            return index >= 1;
        }
        if !(char.is_ascii_alphanumeric() || matches!(char, '+' | '.' | '-')) {
            return false;
        }
    }
    false
}

/// Whether the shell opens `action` as a web address, settings page, file or folder. A file only by its full
/// path: a name on its own would be looked for in the folder this app is in, often Downloads, where any download
/// can put a script of that name.
fn opened_by_the_shell(action: &str) -> bool {
    let path = Path::new(action);
    is_uri(action) || (path.is_absolute() && path.exists())
}

/// Whether a command runs winget. Its console gets a window of Windows' own, since winget can't put a new version of
/// Windows Terminal in place while that shows the console.
pub fn runs_winget(action: &str) -> bool {
    action.split_whitespace().any(|word| {
        let word = word.trim_matches('"').to_ascii_lowercase();
        let name = word.rsplit('\\').next().unwrap_or_default();
        matches!(name, "winget" | "winget.exe")
    })
}

/// A program's path the way cmd takes it in a console of Windows' own, which drops the quotes around one without
/// spaces, so what means something to cmd is marked in it instead.
pub fn console_path(path: &Path) -> String {
    let path = path.display().to_string();
    if path.contains(' ') {
        return format!("\"{path}\"");
    }
    let mut marked = String::with_capacity(path.len());
    for char in path.chars() {
        if "&^(),;=".contains(char) {
            marked.push('^');
        }
        marked.push(char);
    }
    marked
}

/// What is in the quotes if they are around all of `action`, as in a path that File Explorer copied.
fn unquoted(action: &str) -> &str {
    let inside = action.strip_prefix('"').and_then(|rest| rest.strip_suffix('"'));
    inside.filter(|inside| !inside.contains('"')).unwrap_or(action)
}

/// cmd's arguments for a command. From one that starts with a quote it takes the first and the last away, whatever
/// they were for, so with /s it gets a pair of its own to take.
fn for_cmd(switch: &str, command: &str) -> String {
    format!("/s {switch} \"{command}\"")
}

/// Whether this account ticked "Use legacy console" in the properties of a console.
fn has_legacy_console() -> bool {
    reg_dword(Hive::CurrentUser, "Console", "ForceV2") == Some(0)
}

/// The program that opens a console for `action`, and its arguments. The host of a window starts no program itself
/// where the `legacy` console is in use, but there cmd's window is never Windows Terminal either.
fn console_for(action: &str, legacy: bool) -> (PathBuf, String) {
    let cmd = system32("cmd.exe");
    if runs_winget(action) && !legacy {
        (system32("conhost.exe"), format!("{} /k {action}", cmd.display()))
    } else {
        (cmd, for_cmd("/k", action))
    }
}

/// Do what a step's Open button promises: open a web address, settings page, file or folder, or else run the
/// action as a command in a console window that stays open, so its output can be read. Returns that console,
/// so the window can tell when it has been closed.
pub fn open_action(action: &str) -> Result<Option<Child>, String> {
    let action = action.trim();
    if opened_by_the_shell(unquoted(action)) || crate::sandbox::on() {
        return shell_execute("open", unquoted(action), None).map(|()| None).map_err(error_text);
    }
    let (program, arguments) = console_for(action, has_legacy_console());
    Command::new(program)
        .raw_arg(arguments)
        // The console starts in the folder this app is in, often Downloads. Without this, cmd would run a
        // winget.exe or winget.cmd put there instead of the real one.
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(Some)
        .map_err(|error| error.to_string())
}

pub fn open_url(url: &str) -> Result<(), String> {
    shell_execute("open", url, None).map_err(error_text)
}

/// The commands for the console: DISM's repair of the Windows image first if `repair`, then System File
/// Checker, both by their full paths.
fn repair_script(repair: bool) -> String {
    let sfc = format!(r#""{}" /scannow"#, system32("sfc.exe").display());
    let finished = "echo. & echo Finished. If files were repaired, restart the PC.";
    if repair {
        let dism = format!(r#""{}" /Online /Cleanup-Image /RestoreHealth"#, system32("Dism.exe").display());
        format!(
            "title Repair Windows & echo Step 1 of 2: Repairing the Windows image with DISM... & {dism} & echo. & \
             echo Step 2 of 2: Checking system files with System File Checker... & {sfc} & {finished}"
        )
    } else {
        format!(
            "title Check system files & echo Checking system files with System File Checker... & {sfc} & {finished}"
        )
    }
}

/// Run DISM and System File Checker as administrator, in a console window that stays until a key is pressed.
/// Returns false if the user said no to administrator rights.
pub fn repair_windows() -> Result<bool, String> {
    run_as_admin_console(&repair_script(true))
}

/// Run only System File Checker, the quicker half of the repair, as administrator.
pub fn check_system_files() -> Result<bool, String> {
    run_as_admin_console(&repair_script(false))
}

/// cmd's command line for a console that runs `script`, then waits for a key and closes. The password may be another
/// person's, who is gone by the time the script is done, so it never leaves a prompt that takes commands as
/// administrator: with /c cmd ends after the script and after Ctrl+C. /d leaves out the AutoRun commands the registry
/// may name, which cmd would otherwise run first, as administrator; the user's own part of the registry is open to any
/// program the user runs.
fn admin_console_parameters(script: &str) -> String {
    format!("/d /c {script} & echo Press any key to close this window. & pause >nul")
}

fn run_as_admin_console(script: &str) -> Result<bool, String> {
    if crate::sandbox::on() {
        return Ok(true);
    }
    // conhost ends at once if it doesn't take the program, and otherwise with the console.
    let wait = Duration::from_secs(2);
    admin_console(script, |program, parameters| run_as_admin(program, parameters, SW_SHOWNORMAL, wait))
}

/// Starts the console with `run`, which gives the exit code of what ended at once. It is a window of Windows' own, which
/// has no button for a new tab, as Windows Terminal does. With the legacy console only cmd itself gets one, and that is
/// never Windows Terminal either. Whether the account has it can't be looked up before, as it may be another person's.
fn admin_console(script: &str, run: impl Fn(&Path, &str) -> Result<Option<u32>, u32>) -> Result<bool, String> {
    let cmd = system32("cmd.exe");
    let parameters = admin_console_parameters(script);
    let mut started = run(&system32("conhost.exe"), &format!("{} {parameters}", cmd.display()));
    if started == Ok(Some(E_INVALIDARG)) {
        started = run(&cmd, &parameters);
    }
    match started {
        Ok(_) => Ok(true),
        Err(ERROR_CANCELLED) => Ok(false),
        Err(code) => Err(error_text(code)),
    }
}

/// Clear Windows' DNS cache, which takes administrator rights. Ok(false) if the user said no.
pub fn flush_dns() -> Result<bool, String> {
    match run_elevated(&system32("ipconfig.exe"), "/flushdns", Duration::from_secs(30)) {
        Ok(Some(0)) => Ok(true),
        Ok(Some(code)) => Err(format!("ipconfig stopped with code {code}.")),
        Ok(None) => Err("Clearing the DNS cache took too long.".to_owned()),
        Err(ERROR_CANCELLED) => Ok(false),
        Err(code) => Err(error_text(code)),
    }
}

/// Run a program as administrator without a window, and wait up to `timeout` for it to finish. Returns its
/// exit code, or None if it was still running; `Err(ERROR_CANCELLED)` if the user said no.
pub fn run_elevated(program: &Path, parameters: &str, timeout: Duration) -> Result<Option<u32>, u32> {
    if crate::sandbox::on() {
        return Err(ERROR_CANCELLED);
    }
    run_as_admin(program, parameters, SW_HIDE, timeout)
}

fn run_as_admin(program: &Path, parameters: &str, show: i32, timeout: Duration) -> Result<Option<u32>, u32> {
    let verb = wide("runas");
    let file = wide(program);
    let parameters = wide(parameters);
    // SAFETY: As in shell_execute: integers, raw pointers and a union of handles, all valid as zeros.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.nShow = show;
    // SAFETY: `cbSize` is set, and the three strings end with a zero and live until the function returns.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(last_error());
    }
    if info.hProcess.is_null() {
        return Ok(None);
    }
    // u32::MAX would be INFINITE.
    let milliseconds = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX).min(u32::MAX - 1);
    // SAFETY: SEE_MASK_NOCLOSEPROCESS made the process handle ours, and it is closed only below.
    let waited = unsafe { WaitForSingleObject(info.hProcess, milliseconds) };
    let mut code = 0u32;
    // SAFETY: The process handle is still open, and `code` is a local out-parameter.
    let finished = waited == WAIT_OBJECT_0 && unsafe { GetExitCodeProcess(info.hProcess, &mut code) } != 0;
    // SAFETY: The process handle is ours, as above, and isn't used after this.
    unsafe { close_handle(info.hProcess) };
    Ok(finished.then_some(code))
}

/// The identifier of the account this runs as, such as "S-1-5-21-…". It is as good as a name, so it stays out of what
/// the app shows and sends.
pub fn account_sid() -> Option<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: The handle of this process needs no closing, and the pointer is to a local that outlives the call.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    // SAFETY: Windows just opened it, and nothing else closes it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    // Room for the struct and the longest identifier there is behind it, 68 bytes.
    let mut user = [0_u64; 12];
    let mut length = 0;
    // SAFETY: The buffer is as long as said, and like `length` it outlives the call.
    let read = unsafe {
        let room = size_of_val(&user) as u32;
        GetTokenInformation(token.as_raw_handle(), TokenUser, user.as_mut_ptr().cast(), room, &mut length)
    };
    if read == 0 {
        return None;
    }
    let mut text = std::ptr::null_mut();
    // SAFETY: The buffer begins with the struct, is aligned for it, and holds the identifier it points to.
    let told = unsafe { ConvertSidToStringSidW((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text) };
    if told == 0 {
        return None;
    }
    // SAFETY: Windows gave out text that ends in a zero.
    let sid = unsafe { from_wide_pointer(text) };
    // SAFETY: It is ours to free like this, and isn't used after that.
    unsafe { LocalFree(text.cast()) };
    Some(sid)
}

/// Whether the error says that a task or its folder isn't there.
pub fn is_no_task(code: windows::core::HRESULT) -> bool {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};

    [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].iter().any(|gone| code == gone.to_hresult())
}

/// Lends Task Scheduler to `work`.
pub fn with_scheduler<T>(
    work: impl FnOnce(&windows::Win32::System::TaskScheduler::ITaskService) -> windows::core::Result<T>,
) -> Result<T, String> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::System::TaskScheduler::{ITaskService, TaskScheduler};
    use windows::Win32::System::Variant::VARIANT;

    // SAFETY: COM is started on this thread and stopped only if it started here, after the last interface and the
    // last error, which may hold an object of COM's, were dropped. A thread that already has COM keeps it.
    unsafe {
        let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| {
            let scheduler: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            let local = VARIANT::default();
            scheduler.Connect(&local, &local, &local, &local)?;
            work(&scheduler)
        })()
        .map_err(|error: windows::core::Error| format!("Couldn't ask Task Scheduler: {}", error.message()));
        if started {
            CoUninitialize();
        }
        result
    }
}

// Windows and instances.

/// Holds the app's single-instance lock until dropped. Without a handle, Windows had no lock to give, and the
/// app carries on without one: two windows are the worst that can happen.
pub struct InstanceLock(HANDLE);

// SAFETY: A handle belongs to the process, not to a thread, and the mutex is never owned (bInitialOwner is 0). The
// handle is only closed, from whichever thread drops the lock.
unsafe impl Send for InstanceLock {}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: The handle is the lock's own, from CreateMutexW, and only this closes it, once.
            unsafe { close_handle(self.0) };
        }
    }
}

/// The lock that keeps a second copy of the app from opening, or None if another copy holds it.
pub fn claim_single_instance() -> Option<InstanceLock> {
    claim(if crate::sandbox::on() { SANDBOX_MUTEX } else { INSTANCE_MUTEX })
}

fn claim(name: &str) -> Option<InstanceLock> {
    let name = wide(name);
    // SAFETY: The name ends with a zero and outlives the call, and null security means the default.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    // Read at once, before anything else can change it.
    let error = last_error();
    // A copy started as administrator holds a lock that this one may not open.
    if error == ERROR_ALREADY_EXISTS || (handle.is_null() && error == ERROR_ACCESS_DENIED) {
        if !handle.is_null() {
            // SAFETY: CreateMutexW gave this handle to this function, and no lock is made from it.
            unsafe { close_handle(handle) };
        }
        return None;
    }
    Some(InstanceLock(handle))
}

/// The full path of the program a process runs.
fn process_image(process_id: u32) -> Option<PathBuf> {
    process_image_from(process_id, 1024)
}

/// The same, with room for `room` UTF-16 units at first. The manifest lets this app run from a path longer than
/// MAX_PATH, so there is more room up to the longest path Windows has if that is too little.
fn process_image_from(process_id: u32, mut room: usize) -> Option<PathBuf> {
    const LONGEST: usize = 32 * 1024;
    let process = open_to_query(process_id)?;
    loop {
        let mut path = vec![0u16; room.clamp(1, LONGEST)];
        let mut length = path.len() as u32;
        let handle = process.as_raw_handle();
        // SAFETY: `handle` is open with the right this needs, and `length` is the buffer's size in u16s.
        if unsafe { QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut length) } != 0 {
            break Some(PathBuf::from(String::from_utf16_lossy(&path[..length as usize])));
        }
        if last_error() != ERROR_INSUFFICIENT_BUFFER || path.len() >= LONGEST {
            break None;
        }
        room = path.len() * 4;
    }
}

/// Whether a program is this app: this very .exe or another copy or build of it, as they share one lock. A
/// sandboxed copy has a lock of its own and only knows itself.
fn is_this_app(image: &Path, exe: &Path, sandboxed: bool) -> bool {
    let name = image.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    image.as_os_str().eq_ignore_ascii_case(exe) || !sandboxed && name.starts_with(&APP_NAME.to_lowercase())
}

/// Bring the window of the copy of this app that is already open to the front. Returns whether there is one.
pub fn focus_window(title: &str) -> bool {
    struct Search {
        title: String,
        exe: PathBuf,
        found: HWND,
    }
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> i32 {
        // SAFETY: `data` is the `&mut search` focus_window passed, alive and untouched by it while EnumWindows runs.
        let search = unsafe { &mut *(data as *mut Search) };
        let mut text = [0u16; 256];
        // SAFETY: The length passed is the buffer's in u16s, and a window that is gone makes the call fail.
        let length = unsafe { GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32) };
        if length <= 0 || String::from_utf16_lossy(&text[..length as usize]) != search.title {
            return 1;
        }
        let mut process_id = 0;
        // SAFETY: `process_id` is a local out-parameter, and a window that is gone makes the call fail.
        unsafe { GetWindowThreadProcessId(window, &mut process_id) };
        let sandboxed = crate::sandbox::on();
        if process_image(process_id).is_some_and(|image| is_this_app(&image, &search.exe, sandboxed)) {
            search.found = window;
            return 0;
        }
        1
    }
    let mut search = Search { title: title.to_owned(), exe: exe_path(), found: std::ptr::null_mut() };
    // SAFETY: `visit` has the signature EnumWindows expects and reads `data` as a Search, which this is. `search`
    // outlives the enumeration, which ends before the call returns.
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
    if search.found.is_null() {
        return false;
    }
    // SAFETY: These calls take any window handle and fail on one that has closed since it was found.
    unsafe {
        if IsIconic(search.found) != 0 {
            ShowWindow(search.found, SW_RESTORE);
        }
        SetForegroundWindow(search.found);
    }
    true
}

/// Whether a reminder would get in the way: a full-screen game, a presentation, or Windows' own do not
/// disturb for full-screen apps.
pub fn user_is_busy() -> bool {
    let mut state: QUERY_USER_NOTIFICATION_STATE = 0;
    // SAFETY: `state` is a local out-parameter of the type asked for.
    let result = unsafe { SHQueryUserNotificationState(&mut state) };
    // QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN and QUNS_PRESENTATION_MODE.
    result >= 0 && matches!(state, 2..=4)
}

/// Let the other programs that start with Windows start too. Explorer starts them one after another, and waits with
/// the next until this one looks for input for the first time. Without this that is only once the window is up, or a
/// new version is downloaded.
pub fn let_sign_in_go_on() {
    // SAFETY: With no handles to wait for the pointer may be null, and with no time to wait it returns at once.
    unsafe { MsgWaitForMultipleObjectsEx(0, std::ptr::null(), 0, QS_ALLINPUT, 0) };
}

pub fn message_box(text: &str, flags: u32) -> i32 {
    // SAFETY: Both temporary texts end with a zero and live until the call returns, and the owner window may be null.
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide(TITLE).as_ptr(), flags) }
}

/// The colors of a contrast theme, each as red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContrastTheme {
    pub window: [u8; 3],
    pub text: [u8; 3],
    pub highlight: [u8; 3],
    pub highlight_text: [u8; 3],
    /// Text of what is turned off.
    pub gray: [u8; 3],
}

/// The contrast theme from Settings, under Accessibility, if one is on. Takes microseconds.
pub fn contrast_theme() -> Option<ContrastTheme> {
    let size = size_of::<HIGHCONTRASTW>() as u32;
    let mut contrast = HIGHCONTRASTW { cbSize: size, ..Default::default() };
    // SAFETY: SPI_GETHIGHCONTRAST writes one HIGHCONTRASTW, and the pointer is to a local one that says its size.
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, size, (&mut contrast as *mut HIGHCONTRASTW).cast(), 0) };
    if ok == 0 || contrast.dwFlags & HCF_HIGHCONTRASTON == 0 {
        return None;
    }
    let color = |index| {
        // SAFETY: The call only returns a value.
        rgb(unsafe { GetSysColor(index) })
    };
    Some(ContrastTheme {
        window: color(COLOR_WINDOW),
        text: color(COLOR_WINDOWTEXT),
        highlight: color(COLOR_HIGHLIGHT),
        highlight_text: color(COLOR_HIGHLIGHTTEXT),
        gray: color(COLOR_GRAYTEXT),
    })
}

/// Windows has red in the lowest byte.
fn rgb(color: u32) -> [u8; 3] {
    let [r, g, b, _] = color.to_le_bytes();
    [r, g, b]
}

/// Whether any part of the area, its left, top, right and bottom in pixels of the desktop, is on a screen.
pub fn on_a_screen(area: [i32; 4]) -> bool {
    !screen_of(area).is_null()
}

/// The screen with the largest part of the area, or null.
fn screen_of([left, top, right, bottom]: [i32; 4]) -> HMONITOR {
    let area = RECT { left, top, right, bottom };
    // SAFETY: The call only reads the local area it is given.
    unsafe { MonitorFromRect(&area, MONITOR_DEFAULTTONULL) }
}

/// The corner nearest to this one that keeps a window of this size, in pixels, clear of the edges and the taskbar of
/// the screen its title bar is on.
pub fn nearest_corner(title_bar: [i32; 4], corner: (i32, i32), width: i32, height: i32) -> Option<(i32, i32)> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: `info` is a local out-parameter that says its size, and the call fails without a screen.
    let ok = unsafe { GetMonitorInfoW(screen_of(title_bar), &mut info) };
    (ok != 0).then(|| nearest_in(&info.rcWork, corner, width, height))
}

/// One that is too big sticks out at the right and the bottom, so that its title bar can be reached.
fn nearest_in(area: &RECT, (x, y): (i32, i32), width: i32, height: i32) -> (i32, i32) {
    let nearest = |at: i32, from: i32, to: i32, size: i32| at.min(to - size).max(from);
    (nearest(x, area.left, area.right, width), nearest(y, area.top, area.bottom, height))
}

/// The main screen without the taskbar, in pixels.
fn work_area() -> Option<RECT> {
    let mut area = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: SPI_GETWORKAREA writes one RECT, and the pointer is to a local one.
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0) };
    (ok != 0 && area.right > area.left && area.bottom > area.top).then_some(area)
}

/// How much larger than usual text should be, from 1 to 2.25: Text size in Settings, under Accessibility.
pub fn text_scale() -> f32 {
    // Asking takes some milliseconds, and this is only there once the size was changed.
    let key = r"Software\Microsoft\Accessibility";
    if reg_dword(Hive::CurrentUser, key, "TextScaleFactor").is_none_or(|percent| percent == 100) {
        return 1.0;
    }
    let scale = windows::UI::ViewManagement::UISettings::new().and_then(|settings| settings.TextScaleFactor());
    scale.map_or(1.0, |scale| scale as f32)
}

/// The width and height of the main screen without the taskbar, in points.
pub fn work_size() -> Option<[f32; 2]> {
    let area = work_area()?;
    // SAFETY: The call only returns a value.
    let scale = unsafe { GetDpiForSystem() }.max(96) as f32 / 96.0;
    Some([area.right - area.left, area.bottom - area.top].map(|pixels| pixels as f32 / scale))
}

/// Where a window of this size, in pixels, is in the middle of the main screen and clear of the taskbar.
pub fn middle_of_the_screen(width: i32, height: i32) -> Option<(i32, i32)> {
    work_area().map(|area| middle_of(&area, width, height))
}

/// The top left corner of a window in the middle of the area. One that is too big sticks out at the right and
/// the bottom, so that its title bar can be reached.
fn middle_of(area: &RECT, width: i32, height: i32) -> (i32, i32) {
    let middle = |from: i32, to: i32, size: i32| from + ((to - from - size) / 2).max(0);
    (middle(area.left, area.right, width), middle(area.top, area.bottom, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_colors_of_a_contrast_theme_are_asked_for() {
        assert_eq!(rgb(0x00DC_C80A), [0x0A, 0xC8, 0xDC]);
        // Windows Server has contrast themes too, so it only has to be asked without trouble.
        assert_eq!(contrast_theme(), contrast_theme());
    }

    #[test]
    fn the_first_window_is_in_the_middle_clear_of_the_taskbar() {
        let area = |left, top, right, bottom| RECT { left, top, right, bottom };
        assert_eq!(middle_of(&area(0, 0, 1024, 728), 576, 696), (224, 16));
        assert_eq!(middle_of(&area(-1870, 40, 0, 1080), 576, 696), (-1223, 212));
        // One that is too big keeps its title bar in reach.
        assert_eq!(middle_of(&area(0, 40, 800, 600), 900, 700), (0, 40));
    }

    #[test]
    fn a_window_that_grew_is_moved_no_further_than_it_has_to_be() {
        let screen = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        assert_eq!(nearest_in(&screen, (200, 150), 856, 800), (200, 150));
        assert_eq!(nearest_in(&screen, (200, 150), 1051, 1039), (200, 1));
        assert_eq!(nearest_in(&screen, (1500, 150), 856, 800), (1064, 150));
        assert_eq!(nearest_in(&screen, (-8, -4), 856, 800), (0, 0));
        // One that is too big keeps its title bar in reach.
        assert_eq!(nearest_in(&screen, (200, 150), 2000, 1100), (0, 0));
        let left = RECT { left: -1870, top: 40, right: 0, bottom: 1080 };
        assert_eq!(nearest_in(&left, (-300, 900), 856, 800), (-856, 280));
        assert_eq!(nearest_corner([-30_000, 0, -29_000, 20], (-30_000, 0), 856, 800), None);
    }

    /// What was seen of a program that runs in an open console for about 2 seconds and ends with `code`: whether it
    /// ran and whether it failed. With `hosted` the console is started through the host of its window.
    fn seen_in_a_console(code: u32, hosted: bool) -> (bool, bool) {
        let (cmd, ping) = (system32("cmd.exe"), system32("ping.exe"));
        // Without quotes of its own, which the host of a window would set anew.
        let program = format!("{} /c {} -n 3 127.0.0.1 ^>nul ^& exit {code}", cmd.display(), ping.display());
        // The console stays open once the program is through, as with /k.
        let mut console = if hosted {
            let mut host = Command::new(system32("conhost.exe"));
            host.raw_arg(format!("--headless {}", cmd.display()));
            host
        } else {
            Command::new(cmd)
        };
        let mut console = console
            .raw_arg(format!(r#"/c "{program} & pause >nul""#))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let mut programs = Programs::of(console.id());
        // On a busy machine the console can take a while to start it.
        let started = Instant::now();
        let (mut ran, mut failed) = (false, false);
        while started.elapsed() < Duration::from_secs(20) {
            let (running, error) = programs.look();
            failed |= error;
            if ran && !running {
                break;
            }
            ran |= running;
            assert!(!running || !failed, "it hasn't ended yet");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(matches!(console.try_wait(), Ok(None)), "the console is still open");
        console.kill().unwrap();
        console.wait().unwrap();
        (ran, failed)
    }

    #[test]
    fn a_program_of_another_is_told_by_its_age_and_two_at_once_are_no_failure() {
        let waiting = || {
            let mut cmd = Command::new(system32("cmd.exe"));
            cmd.raw_arg("/c pause >nul").stdin(Stdio::piped()).creation_flags(CREATE_NO_WINDOW).spawn().unwrap()
        };
        let (mut console, mut one, mut two) = (waiting(), waiting(), waiting());
        let own = std::process::id();
        assert!(started_before(own, console.id()) && !started_before(console.id(), own));

        let mut programs = Programs::of(console.id());
        // This test was there before the console, whatever the list says of its parent.
        assert_eq!(programs.follow(vec![own], false), (false, false));
        // Nor is Windows' own process any of the console's, which only an administrator can ask.
        assert_eq!(programs.follow(vec![4], false), (false, false));
        assert_eq!(programs.follow(vec![one.id(), own], false), (true, false));
        assert_eq!(programs.follow(vec![one.id(), two.id()], false), (true, false));
        one.kill().unwrap();
        one.wait().unwrap();
        // Ended by force, which counts as an error.
        assert_eq!(programs.follow(vec![two.id()], false), (true, true));
        for process in [&mut console, &mut two] {
            process.kill().unwrap();
            process.wait().unwrap();
        }
    }

    #[test]
    fn a_console_runs_a_program_until_its_command_ends() {
        assert_eq!(seen_in_a_console(0, false), (true, false));
        assert_eq!(seen_in_a_console(0, true), (true, false));
    }

    #[test]
    fn a_command_that_failed_is_told_from_one_that_worked() {
        assert_eq!(seen_in_a_console(3, false), (true, true));
        assert_eq!(seen_in_a_console(3, true), (true, true));
    }

    #[test]
    fn winget_gets_a_window_of_windows_own() {
        assert!(runs_winget("winget upgrade --all"));
        assert!(runs_winget(
            r#"title Install apps & "C:\Users\Jo Do\WindowsApps\winget.exe" install --id Valve.Steam"#
        ));
        assert!(!runs_winget("ping 127.0.0.1") && !runs_winget("notepad winget.txt"));
    }

    #[test]
    fn the_legacy_console_is_opened_by_cmd_itself() {
        let (cmd, host) = (system32("cmd.exe"), system32("conhost.exe"));
        let upgrade = "winget upgrade --all";
        let hosted = format!("{} /k {upgrade}", cmd.display());
        for (action, legacy, program, arguments) in [
            (upgrade, false, &host, hosted.as_str()),
            (upgrade, true, &cmd, r#"/s /k "winget upgrade --all""#),
            ("ping 127.0.0.1", false, &cmd, r#"/s /k "ping 127.0.0.1""#),
            ("ping 127.0.0.1", true, &cmd, r#"/s /k "ping 127.0.0.1""#),
        ] {
            assert_eq!(console_for(action, legacy), (program.clone(), arguments.to_owned()), "{action}, {legacy}");
        }
    }

    #[test]
    fn a_console_of_windows_own_finds_a_program_in_any_folder() {
        assert_eq!(console_path(Path::new(r"C:\Jo\winget.exe")), r"C:\Jo\winget.exe");
        assert!(runs_winget(&console_path(Path::new(r"C:\A&B\winget.exe"))));
        let root = crate::state::tests::temp_dir("console-path");
        for name in ["Jo", "A&B", "A&B (C)", "A^B,(C);D=E"] {
            let folder = root.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            let program = folder.join("winget.cmd");
            std::fs::write(&program, "@echo %1>\"%~dp0ran.txt\"\r\n").unwrap();
            let action = format!("title Test & {} it", console_path(&program));
            let cmd = system32("cmd.exe");
            // Without a window, and the second one for the legacy console.
            for (console, line) in [
                (system32("conhost.exe"), format!("--headless {} /c {action}", cmd.display())),
                (cmd.clone(), for_cmd("/c", &action)),
            ] {
                let mut console = Command::new(console);
                // It wants to read from something, too.
                console.raw_arg(line).stdin(Stdio::piped()).stdout(Stdio::piped()).creation_flags(CREATE_NO_WINDOW);
                let mut console = console.spawn().unwrap();
                // It ends early once there is nothing more to read.
                let input = console.stdin.take();
                console.wait_with_output().unwrap();
                drop(input);
                let ran = std::fs::read_to_string(folder.join("ran.txt"));
                assert_eq!(ran.unwrap_or_default().trim(), "it", "{name}");
                std::fs::remove_file(folder.join("ran.txt")).unwrap();
            }
        }
    }

    /// A copy of ping under a name of its own, so that nothing else running is touched.
    #[test]
    fn processes_are_ended_by_the_name_of_their_program() {
        let folder = std::env::temp_dir().join(format!("update-check-test-end-{}", crate::state::new_id()));
        std::fs::create_dir_all(&folder).unwrap();
        let name = format!("update-check-test-{}.exe", crate::state::new_id());
        let program = folder.join(&name);
        std::fs::copy(system32("ping.exe"), &program).unwrap();
        let mut ping = Command::new(&program)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let ended = end_processes(&name.to_uppercase());
        let status = ping.wait().unwrap();
        assert_eq!(end_processes(&name).unwrap(), 0, "nothing of that name is left");
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(ended.unwrap(), 1);
        assert_eq!(status.code(), Some(1), "ended, not finished");
        assert!(!same_name(&wide("ping.exe")[..8], "ping.ex"));
        assert!(same_name(&wide("Ping.EXE")[..8], "ping.exe"));
    }

    #[test]
    fn processes_are_waited_for_until_they_end_or_the_time_is_up() {
        let own = std::process::id();
        let file = exe_path().file_name().unwrap().to_string_lossy().into_owned();
        assert!(processes_named(&file).unwrap().contains(&own));
        let started = Instant::now();
        assert!(!wait_for_processes(&[own], Duration::from_millis(200)));
        assert!(started.elapsed() >= Duration::from_millis(190), "{:?}", started.elapsed());
        let mut ping = Command::new(system32("ping.exe"))
            .args(["-n", "2", "127.0.0.1"])
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        assert!(wait_for_processes(&[ping.id()], Duration::from_secs(20)));
        ping.wait().unwrap();
        // One that is gone already has ended.
        assert!(wait_for_processes(&[ping.id()], Duration::ZERO));
        assert!(wait_for_processes(&[], Duration::ZERO));
    }

    #[test]
    fn a_hidden_program_gives_its_output_and_exit_code() {
        let args = ["/c", "echo", "out&", "echo", "err", "1>&2&", "exit", "3"];
        let output = run_hidden(&system32("cmd.exe"), &args, Duration::from_secs(10)).unwrap();
        assert_eq!(output.code, Some(3));
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "out");
        assert_eq!(String::from_utf8_lossy(&output.stderr).trim(), "err");
    }

    #[test]
    fn a_program_that_runs_too_long_is_ended() {
        let ping = system32("ping.exe");
        let args = ["/c", ping.to_str().unwrap(), "-n", "30", "127.0.0.1"];
        let started = Instant::now();
        let error = run_hidden(&system32("cmd.exe"), &args, Duration::from_millis(500)).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    }

    #[test]
    fn a_program_left_running_holds_up_the_output_only_until_the_deadline() {
        // cmd.exe ends at once, and ping.exe goes on for half a minute with both of cmd.exe's outputs.
        let ping = system32("ping.exe");
        let start = ["start", "", "/b", ping.to_str().unwrap(), "-n", "30", "127.0.0.1"];
        let args = [["/c", "echo", "done&", "echo", "err", "1>&2&"].as_slice(), &start].concat();
        let started = Instant::now();
        let output = run_hidden(&system32("cmd.exe"), &args, Duration::from_secs(2)).unwrap();
        let took = started.elapsed();
        assert_eq!(output.code, Some(0));
        assert!(String::from_utf8_lossy(&output.stdout).starts_with("done"));
        assert_eq!(String::from_utf8_lossy(&output.stderr).trim(), "err");
        // Without the deadline it would take the 30 seconds ping.exe runs.
        assert!(took >= Duration::from_millis(1900) && took < Duration::from_secs(10), "{took:?}");
    }

    #[test]
    fn defenders_last_update_if_there_is_one_is_a_date_of_this_century() {
        if let Some(updated) = defender_updated() {
            let since_1970 = updated.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
            // 2001 to 2100.
            assert!((1_000_000_000..4_102_444_800).contains(&since_1970), "{since_1970}");
        }
    }

    #[test]
    fn sizes_read_like_explorer() {
        let gb = 1024u64.pow(3);
        assert_eq!(size(32 * gb), "32 GB");
        assert_eq!(size((15.9 * gb as f64) as u64), "15.9 GB");
        assert_eq!(size(954 * gb), "954 GB");
        assert_eq!(size(1862 * gb), "1.82 TB");
        assert_eq!(size(512 * 1024 * 1024), "512 MB");
    }

    #[test]
    fn command_lines_quote_like_the_c_runtime() {
        assert_eq!(
            command_line(&[r"C:\Program Files\Update Check\UpdateCheck.exe", "--check"]),
            r#""C:\Program Files\Update Check\UpdateCheck.exe" --check"#
        );
        assert_eq!(command_line(&[r"C:\Tools\UpdateCheck.exe", "--check"]), r"C:\Tools\UpdateCheck.exe --check");
        assert_eq!(command_line(&["a b\\", "", r#"say "hi""#]), r#""a b\\" "" "say \"hi\"""#);
        assert_eq!(command_line(&[r"back\\slash"]), r"back\\slash");
    }

    #[test]
    fn uris_are_told_from_commands() {
        assert!(is_uri("ms-settings:windowsupdate"));
        assert!(is_uri("https://example.com"));
        assert!(is_uri("ms-windows-store://downloadsandupdates"));
        assert!(!is_uri("winget upgrade --all"));
        assert!(!is_uri(r"C:\Windows"));
        assert!(!is_uri(""));
    }

    #[test]
    fn only_a_file_named_by_its_full_path_is_opened_as_a_file() {
        assert!(opened_by_the_shell("ms-settings:windowsupdate"));
        assert!(opened_by_the_shell(&windows_dir().to_string_lossy()));
        // The tests run in the folder with Cargo.toml. A step's action is run as a command there instead.
        assert!(Path::new("Cargo.toml").is_file());
        assert!(!opened_by_the_shell("Cargo.toml"));
        assert!(opened_by_the_shell(&Path::new("Cargo.toml").canonicalize().unwrap().to_string_lossy()));
        assert!(!opened_by_the_shell("winget upgrade --all"));
    }

    #[test]
    fn quotes_in_a_step_s_action_do_no_harm() {
        assert_eq!(unquoted(r#""C:\Program Files""#), r"C:\Program Files");
        assert!(opened_by_the_shell(unquoted(&format!("\"{}\"", windows_dir().display()))));
        for whole in [r"C:\Tools", r#""a.exe" "b.txt""#, r#"echo "hi""#, "\"", ""] {
            assert_eq!(unquoted(whole), whole);
        }

        let run = |command: &str| {
            Command::new(system32("cmd.exe"))
                .raw_arg(for_cmd("/c", command))
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .unwrap()
        };
        let find = format!(r#""{}" "cmd.exe""#, system32("where.exe").display());
        assert!(run(&find).status.success());
        assert_eq!(run(&format!(r#"{find} & exit 3"#)).status.code(), Some(3));
        assert_eq!(run("echo hi").stdout, b"hi\r\n");
        assert_eq!(run(r#"echo "hi""#).stdout, b"\"hi\"\r\n");
    }

    #[test]
    fn the_repair_console_runs_only_windows_own_programs() {
        let sfc = format!(r#""{}" /scannow"#, system32("sfc.exe").display());
        let dism = format!(r#""{}" /Online /Cleanup-Image /RestoreHealth"#, system32("Dism.exe").display());
        for repair in [true, false] {
            let parameters = admin_console_parameters(&repair_script(repair));
            assert!(parameters.starts_with("/d /c title "), "{parameters}");
            assert!(parameters.ends_with("& pause >nul") && !parameters.contains("/k"), "{parameters}");
            assert!(parameters.contains(&sfc), "{parameters}");
            assert_eq!(parameters.contains(&dism), repair, "{parameters}");
            // Never by a bare name, which cmd.exe would first look for in the folder it starts in.
            assert!(!parameters.contains("& sfc") && !parameters.contains("& DISM"), "{parameters}");
        }
        assert!(system32("sfc.exe").is_file() && system32("Dism.exe").is_file());
    }

    #[test]
    fn the_repair_console_opens_with_the_legacy_console_too() {
        let (host, cmd) = (system32("conhost.exe"), system32("cmd.exe"));
        let line = admin_console_parameters("echo hi");
        let in_host = (host.clone(), format!("{} {line}", cmd.display()));
        let alone = (cmd, line);
        for (of_host, of_cmd, expected, runs) in [
            (Ok(None), Ok(None), Ok(true), vec![&in_host]),
            // Closed at once by the user.
            (Ok(Some(0)), Ok(None), Ok(true), vec![&in_host]),
            (Err(ERROR_CANCELLED), Ok(None), Ok(false), vec![&in_host]),
            (Err(ERROR_ACCESS_DENIED), Ok(None), Err(error_text(ERROR_ACCESS_DENIED)), vec![&in_host]),
            (Ok(Some(E_INVALIDARG)), Ok(None), Ok(true), vec![&in_host, &alone]),
            (Ok(Some(E_INVALIDARG)), Err(ERROR_CANCELLED), Ok(false), vec![&in_host, &alone]),
        ] {
            let ran = std::cell::RefCell::new(Vec::new());
            let result = admin_console("echo hi", |program, parameters| {
                ran.borrow_mut().push((program.to_owned(), parameters.to_owned()));
                if program == host { of_host } else { of_cmd }
            });
            assert_eq!(result, expected, "{of_host:?}, {of_cmd:?}");
            assert_eq!(ran.borrow().iter().collect::<Vec<_>>(), runs, "{of_host:?}, {of_cmd:?}");
        }
    }

    #[test]
    fn the_repair_console_closes_with_a_key_and_takes_no_commands() {
        let folder = crate::state::tests::temp_dir("repair-console");
        let parameters = admin_console_parameters("echo done>ran.txt");
        let line = format!("--headless {} {parameters}", system32("cmd.exe").display());
        let mut host = Command::new(system32("conhost.exe"));
        host.raw_arg(line).current_dir(&*folder).stdin(Stdio::piped()).stdout(Stdio::null());
        let mut host = host.spawn().unwrap();
        let mut input = host.stdin.take().unwrap();
        let started = Instant::now();
        while host.try_wait().unwrap().is_none() && started.elapsed() < Duration::from_secs(20) {
            if folder.join("ran.txt").exists() {
                // The first key closes it. A prompt would run the line instead.
                let _ = std::io::Write::write_all(&mut input, b"echo typed>typed.txt\r");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let ended = host.try_wait().unwrap().is_some();
        if !ended {
            host.kill().unwrap();
            host.wait().unwrap();
        }
        assert!(ended, "the console closes");
        assert!(folder.join("ran.txt").exists() && !folder.join("typed.txt").exists());
    }

    #[test]
    fn wide_text_round_trips() {
        assert_eq!(from_wide(&wide("Grüße")), "Grüße");
        assert_eq!(wide("C:\\").last(), Some(&0));
    }

    #[test]
    fn windows_tells_where_its_folders_are() {
        assert!(system32("kernel32.dll").is_file(), "{}", windows_dir().display());
        let drive = system_drive();
        assert!(drive.len() == 2 && drive.ends_with(':') && windows_dir().starts_with(format!(r"{drive}\")), "{drive}");
        assert!(program_files_dir().is_dir());
        assert!(downloads_dir().is_some_and(|dir| dir.is_absolute()));
    }

    #[test]
    fn only_one_copy_holds_the_lock_until_it_lets_go() {
        // A name of its own, so a running copy of the app doesn't hold it.
        let name = format!(r"Local\UpdateCheck.Test.{}", crate::state::new_id());
        let first = claim(&name).expect("nobody holds a new lock");
        assert!(!first.0.is_null());
        assert!(claim(&name).is_none(), "a second copy finds the lock taken");
        drop(first);
        assert!(claim(&name).is_some(), "the lock is free once its holder lets go");
    }

    #[test]
    fn a_programs_path_is_read_however_long_it_is() {
        let own = process_image(std::process::id()).expect("this test's own path");
        let real = |path: &Path| path.canonicalize().unwrap();
        assert_eq!(real(&own), real(&std::env::current_exe().unwrap()));
        assert_eq!(process_image_from(std::process::id(), 4), Some(own));
    }

    #[test]
    fn every_copy_of_the_app_counts_as_the_one_that_is_running() {
        let own = Path::new(r"C:\Tools\UpdateCheck.exe");
        for other in [r"c:\tools\updatecheck.exe", r"D:\Downloads\UpdateCheck (1).exe", r"C:\UpdateCheckDeveloper.exe"]
        {
            assert!(is_this_app(Path::new(other), own, false), "{other}");
        }
        assert!(!is_this_app(Path::new(r"C:\UpdateCheck\notepad.exe"), own, false));
        // Renamed, it still knows itself.
        assert!(is_this_app(Path::new(r"C:\Tools\Check.exe"), Path::new(r"C:\Tools\Check.exe"), false));
        // A sandboxed copy leaves the real one alone.
        assert!(is_this_app(own, own, true));
        assert!(!is_this_app(Path::new(r"D:\Downloads\UpdateCheck.exe"), own, true));
    }
}
