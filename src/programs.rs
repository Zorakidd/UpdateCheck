//! Which programs run right now, and whether one is gone for good. All of it only reads.

use std::path::Path;

use crate::system;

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

/// The file names of all programs running, such as "firefox.exe", from one question to Windows, which takes about a
/// millisecond.
pub fn running() -> Vec<String> {
    use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
    use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
    const TOO_SMALL: i32 = 0xC000_0004_u32 as i32;
    // In units of 8 bytes, so that the entries, which hold pointers, are aligned in it.
    let mut buffer = vec![0u64; 64 * 1024];
    let mut needed = 0u32;
    let mut tries = 0;
    loop {
        let size = (buffer.len() * 8) as u32;
        // SAFETY: The buffer has the size given, and `needed` is a local out-parameter.
        let status = unsafe {
            NtQuerySystemInformation(SystemProcessInformation, buffer.as_mut_ptr().cast(), size, &mut needed)
        };
        match status {
            0 => break,
            // More may start until the next try.
            TOO_SMALL if tries < 5 => buffer.resize(needed as usize / 8 + 16 * 1024, 0),
            _ => return Vec::new(),
        }
        tries += 1;
    }
    let end = buffer.len() * 8;
    let mut found = Vec::new();
    let mut at = 0usize;
    while at + size_of::<SYSTEM_PROCESS_INFORMATION>() <= end {
        // SAFETY: Windows wrote an entry at `at`, a multiple of 8 inside the buffer, with room for all of it. The
        // struct is integers and pointers, which any bytes are valid for.
        let entry: SYSTEM_PROCESS_INFORMATION =
            unsafe { std::ptr::read(buffer.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_PROCESS_INFORMATION>()) };
        if !entry.ImageName.Buffer.is_null() {
            // SAFETY: The name points into the same buffer and has the length given, in bytes.
            found.push(String::from_utf16_lossy(unsafe {
                std::slice::from_raw_parts(entry.ImageName.Buffer, entry.ImageName.Length as usize / 2)
            }));
        }
        if entry.NextEntryOffset == 0 {
            break;
        }
        at += entry.NextEntryOffset as usize;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_program_is_among_those_running() {
        let exe = std::env::current_exe().unwrap();
        let own = exe.file_name().unwrap().to_string_lossy();
        assert!(running().iter().any(|name| name.eq_ignore_ascii_case(&own)), "{own}");
    }
}
