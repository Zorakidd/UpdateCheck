//! The refresh rate each monitor runs at, and the highest it can do. Windows often leaves a new one at 60 Hz.
//!
//! Only rates for the resolution in use count. Settings lists others too, marked with an asterisk, but lowers the
//! resolution for those, and the monitor then stretches the picture.

use std::{io, ptr};

use windows_sys::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_TARGET,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QDC_VIRTUAL_REFRESH_RATE_AWARE, QueryDisplayConfig,
};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, ERROR_SUCCESS};
use windows_sys::Win32::Graphics::Gdi::{
    CDS_TEST, CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DM_BITSPERPEL,
    DM_DISPLAYFREQUENCY, DM_INTERLACED, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsExW,
};

use crate::{applog, sandbox, system};

/// Marks a monitor whose rate Windows raises and lowers by itself, which windows-sys doesn't have.
const DISPLAYCONFIG_PATH_BOOST_REFRESH_RATE: u32 = 0x10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Display {
    /// What Windows calls the monitor at this port, such as \\?\DISPLAY#GSM5B7F#5&2c….
    pub id: String,
    /// What Settings calls it, such as LG ULTRAGEAR.
    pub name: String,
    /// The rate now, in whole Hz as Settings shows it.
    pub now: u32,
    /// The highest rate at the resolution in use.
    pub best: u32,
    /// Whether Windows changes the rate by itself, with Dynamic refresh rate.
    pub dynamic: bool,
}

impl Display {
    /// Rates 1 Hz apart are the same one: monitors list 59.94 Hz as 59 and as 60.
    pub fn is_at_best(&self) -> bool {
        self.dynamic || self.now + 1 >= self.best
    }
}

/// A monitor and what it takes to change it.
struct Found {
    display: Display,
    /// Such as \\.\DISPLAY1, with a zero at the end. It can be another monitor's the next time.
    adapter: [u16; 32],
    mode: DEVMODEW,
    /// How large the picture is that goes to the monitor.
    signal: (u32, u32),
}

/// The monitors in use, apart from those that show the same picture. None are found over a remote connection.
pub fn displays() -> Vec<Display> {
    match find() {
        Ok(found) => found.into_iter().map(|found| found.display).collect(),
        Err(error) => {
            applog::warning("display", format!("Couldn't list the monitors: {error}"));
            Vec::new()
        }
    }
}

/// The monitor's rate now, None while it isn't in use.
pub fn rate_of(id: &str) -> Option<u32> {
    displays().into_iter().find(|display| display.id == id).map(|display| display.now)
}

/// Raises each to its best until the next sign-in. Where one can't, all are as before.
pub fn raise(displays: &[Display]) -> io::Result<()> {
    for (index, display) in displays.iter().enumerate() {
        if let Err(error) = set_rate(&display.id, display.best, false) {
            let _ = lower(&displays[..index], false);
            return Err(error);
        }
    }
    Ok(())
}

/// Puts each back to the rate it had when it was found.
pub fn lower(displays: &[Display], lasting: bool) -> io::Result<()> {
    let mut result = Ok(());
    for display in displays {
        if let Err(error) = set_rate(&display.id, display.now, lasting) {
            applog::warning("display", format!("Couldn't put {} back to {} Hz: {error}", display.name, display.now));
            result = Err(error);
        }
    }
    result
}

/// Sets the monitor's rate at the resolution it has, for good or until the next sign-in. Goes back if the picture
/// sent to the monitor got another size by it.
pub fn set_rate(id: &str, rate: u32, lasting: bool) -> io::Result<()> {
    if sandbox::on() {
        sandbox::pretend(&pretended(id), &rate.to_string());
        return Ok(());
    }
    // No test may change this PC's monitors.
    if cfg!(test) {
        return Err(io::Error::other("not in a test"));
    }
    let before = find_one(id)?;
    change(&before, rate, lasting)?;
    let Some(why) = why_not(&before, find_one(id), rate) else { return Ok(()) };
    Err(io::Error::other(match change(&before, before.display.now, lasting) {
        Ok(()) => why,
        Err(error) => format!("{why} It didn't go back either: {error}"),
    }))
}

/// Why the monitor can't stay at the rate it was set to, by what is found of it `now`. None if it can.
fn why_not(before: &Found, now: io::Result<Found>, rate: u32) -> Option<String> {
    let size = |found: &Found| (found.signal, found.mode.dmPelsWidth, found.mode.dmPelsHeight);
    let name = &before.display.name;
    match now {
        Ok(now) if size(&now) == size(before) && now.display.now.abs_diff(rate) <= 1 => None,
        Ok(_) => Some(format!("{name} can't do {rate} Hz at this resolution.")),
        Err(error) => Some(format!("Windows couldn't check {name} at {rate} Hz: {error}")),
    }
}

/// Where a sandbox keeps the rate the monitor would have.
fn pretended(id: &str) -> String {
    format!("refresh rate of {id}")
}

fn change(found: &Found, rate: u32, lasting: bool) -> io::Result<()> {
    let mut mode = found.mode;
    mode.dmDisplayFrequency = rate;
    mode.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
    // The driver is asked first whether it can.
    for flags in [CDS_TEST, if lasting { CDS_UPDATEREGISTRY } else { 0 }] {
        // SAFETY: The name ends with a zero, and both it and the mode, whose size Windows filled in or this app did,
        // outlive the call.
        let result = unsafe {
            ChangeDisplaySettingsExW(found.adapter.as_ptr(), &raw const mode, ptr::null_mut(), flags, ptr::null())
        };
        if result != DISP_CHANGE_SUCCESSFUL {
            let name = &found.display.name;
            return Err(io::Error::other(format!("Windows didn't set {name} to {rate} Hz (code {result}).")));
        }
    }
    Ok(())
}

fn find_one(id: &str) -> io::Result<Found> {
    let found = find()?.into_iter().find(|found| found.display.id == id);
    found.ok_or_else(|| io::Error::other("The monitor isn't connected, or shows the same as another."))
}

fn find() -> io::Result<Vec<Found>> {
    let (paths, modes) = active_paths()?;
    let source = |path: &DISPLAYCONFIG_PATH_INFO| {
        let source = &path.sourceInfo;
        (source.adapterId.HighPart, source.adapterId.LowPart, source.id)
    };
    // Changing one of two that show the same picture would change the other too.
    let alone =
        |path: &&DISPLAYCONFIG_PATH_INFO| paths.iter().filter(|other| source(other) == source(path)).count() == 1;
    Ok(paths.iter().filter(alone).filter_map(|path| look_at(path, &modes)).collect())
}

/// The connections from a graphics card to a monitor that are in use, and the modes they point to.
fn active_paths() -> io::Result<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    let mut flags = QDC_ONLY_ACTIVE_PATHS | QDC_VIRTUAL_REFRESH_RATE_AWARE;
    for _ in 0..5 {
        let (mut path_count, mut mode_count) = (0u32, 0u32);
        // SAFETY: Both counts are local u32s.
        let mut result = unsafe { GetDisplayConfigBufferSizes(flags, &raw mut path_count, &raw mut mode_count) };
        if result == ERROR_SUCCESS {
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
            // SAFETY: Each list has room for as many as its count says, and only paths in use are asked for, which
            // is when the last argument has to be null.
            result = unsafe {
                QueryDisplayConfig(
                    flags,
                    &raw mut path_count,
                    paths.as_mut_ptr(),
                    &raw mut mode_count,
                    modes.as_mut_ptr(),
                    ptr::null_mut(),
                )
            };
            if result == ERROR_SUCCESS {
                paths.truncate(path_count as usize);
                modes.truncate(mode_count as usize);
                return Ok((paths, modes));
            }
        }
        match result {
            // Windows 10 knows no rates that change by themselves, nor the flag that asks for them.
            ERROR_INVALID_PARAMETER if flags != QDC_ONLY_ACTIVE_PATHS => flags = QDC_ONLY_ACTIVE_PATHS,
            // A monitor was plugged in between the two calls.
            ERROR_INSUFFICIENT_BUFFER => {}
            _ => return Err(io::Error::from_raw_os_error(result as i32)),
        }
    }
    Err(io::Error::from_raw_os_error(ERROR_INSUFFICIENT_BUFFER as i32))
}

fn look_at(path: &DISPLAYCONFIG_PATH_INFO, modes: &[DISPLAYCONFIG_MODE_INFO]) -> Option<Found> {
    let (source, target) = (&path.sourceInfo, &path.targetInfo);
    // One that only a program pretends has whatever rates that program makes up.
    if target.outputTechnology == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL {
        return None;
    }
    let mut adapter = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: source.adapterId,
            id: source.id,
        },
        ..Default::default()
    };
    let mut monitor = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: target.adapterId,
            id: target.id,
        },
        ..Default::default()
    };
    // SAFETY: Each header says which of the two it begins, and how large that is.
    let known = unsafe {
        DisplayConfigGetDeviceInfo((&raw mut adapter).cast()) == 0
            && DisplayConfigGetDeviceInfo((&raw mut monitor).cast()) == 0
    };
    if !known {
        return None;
    }
    // SAFETY: Without the flag for virtual modes, the index is what the path has here.
    let mode_index = unsafe { target.Anonymous.modeInfoIdx };
    let signal = modes.get(mode_index as usize).filter(|mode| mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)?;
    // SAFETY: The mode says that it is a target's.
    let size = unsafe { signal.Anonymous.targetMode.targetVideoSignalInfo.activeSize };

    let adapter = adapter.viewGdiDeviceName;
    let mode = mode_of(&adapter, ENUM_CURRENT_SETTINGS)?;
    // 0 and 1 stand for whatever the monitor starts with.
    if mode.dmDisplayFrequency <= 1 {
        return None;
    }
    let id = system::from_wide(&monitor.monitorDevicePath);
    let name = system::from_wide(&monitor.monitorFriendlyDeviceName);
    let name = match name.trim() {
        "" if is_built_in(target.outputTechnology) => "The built-in display".to_owned(),
        "" => "The monitor".to_owned(),
        name => name.to_owned(),
    };
    let now = sandbox::pretended(&pretended(&id)).and_then(|rate| rate.parse().ok());
    let display = Display {
        id,
        name,
        now: now.unwrap_or(mode.dmDisplayFrequency),
        best: best_rate(&mode, (0..).map_while(|index| mode_of(&adapter, index))),
        dynamic: path.flags & DISPLAYCONFIG_PATH_BOOST_REFRESH_RATE != 0,
    };
    Some(Found { display, adapter, mode, signal: (size.cx, size.cy) })
}

fn is_built_in(technology: i32) -> bool {
    [
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
    ]
    .contains(&technology)
}

/// One of the modes the monitor can show, by its place in Windows' list, or the one in use.
fn mode_of(adapter: &[u16; 32], index: u32) -> Option<DEVMODEW> {
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: The name is Windows' own and ends with a zero. The mode says how large it is, with no room behind it
    // for more from the driver.
    (unsafe { EnumDisplaySettingsExW(adapter.as_ptr(), index, &raw mut mode, 0) } != 0).then_some(mode)
}

/// The highest rate among the modes that are otherwise like the one in use.
fn best_rate(current: &DEVMODEW, modes: impl Iterator<Item = DEVMODEW>) -> u32 {
    // SAFETY: Every bit pattern is a u32, and for a display it is the flags.
    let interlaced = |mode: &DEVMODEW| unsafe { mode.Anonymous2.dmDisplayFlags } & DM_INTERLACED != 0;
    let picture = |mode: &DEVMODEW| (mode.dmPelsWidth, mode.dmPelsHeight, mode.dmBitsPerPel);
    modes
        .filter(|mode| picture(mode) == picture(current) && !interlaced(mode))
        .map(|mode| mode.dmDisplayFrequency)
        .fold(current.dmDisplayFrequency, u32::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u32, height: u32, rate: u32) -> DEVMODEW {
        DEVMODEW {
            dmPelsWidth: width,
            dmPelsHeight: height,
            dmBitsPerPel: 32,
            dmDisplayFrequency: rate,
            ..Default::default()
        }
    }

    #[test]
    fn only_rates_at_the_same_resolution_count() {
        let current = mode(2560, 1440, 60);
        let mut interlaced = mode(2560, 1440, 200);
        interlaced.Anonymous2.dmDisplayFlags = DM_INTERLACED;
        let mut fewer_colors = mode(2560, 1440, 180);
        fewer_colors.dmBitsPerPel = 16;
        let modes = [mode(2560, 1440, 59), mode(2560, 1440, 144), mode(1920, 1080, 240), interlaced, fewer_colors];
        assert_eq!(best_rate(&current, modes.into_iter()), 144);
        assert_eq!(best_rate(&current, std::iter::empty()), 60);
    }

    #[test]
    fn a_rate_one_below_the_best_is_the_same_one() {
        let at = |now, dynamic| Display { id: String::new(), name: String::new(), now, best: 60, dynamic };
        assert!(at(60, false).is_at_best() && at(59, false).is_at_best());
        assert!(!at(50, false).is_at_best());
        assert!(at(50, true).is_at_best(), "Windows raises it by itself");
    }

    #[test]
    fn a_monitor_that_isnt_found_again_is_not_one_that_cant() {
        let found = |width, now| Found {
            display: Display { id: "a".to_owned(), name: "LG".to_owned(), now, best: 240, dynamic: false },
            adapter: [0; 32],
            mode: mode(width, 1440, now),
            signal: (width, 1440),
        };
        let why = |now| why_not(&found(2560, 60), now, 240);
        assert_eq!(why(Ok(found(2560, 239))), None);
        for now in [found(2560, 60), found(1920, 240)] {
            assert_eq!(why(Ok(now)).as_deref(), Some("LG can't do 240 Hz at this resolution."));
        }
        let gone = why(Err(io::Error::other("The monitor isn't connected.")));
        assert_eq!(gone.as_deref(), Some("Windows couldn't check LG at 240 Hz: The monitor isn't connected."));
    }

    /// Looks at this PC's monitors, which changes nothing:
    /// cargo nextest run --run-ignored only look_at_this_pcs_monitors --no-capture
    #[test]
    #[ignore]
    fn look_at_this_pcs_monitors() {
        let started = std::time::Instant::now();
        let found = find().unwrap();
        println!("looked in {:?}", started.elapsed());
        for Found { display, adapter, mode, signal } in found {
            println!("{} {display:?}", system::from_wide(&adapter));
            println!("  {}x{} sent as {signal:?}", mode.dmPelsWidth, mode.dmPelsHeight);
        }
    }
}
