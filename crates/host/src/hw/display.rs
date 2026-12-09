//! Built-in display refresh rate, for the HONOR refresh-rate key (event 0x2A7).
//! Toggles the built-in display between its highest rate and 60 Hz (or its lowest rate)
//! at the current resolution, the same switch Windows Settings → Display → Advanced offers.

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HLOCAL, LocalFree};
use windows::Win32::Graphics::Gdi::{
    CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
    DM_DISPLAYFREQUENCY, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE, EnumDisplaySettingsW,
};
use windows::Win32::System::Power::{
    PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex, PowerSetActiveScheme,
    PowerWriteACValueIndex, PowerWriteDCValueIndex,
};
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage};
use windows_core::{GUID, PCWSTR};

pub(super) fn active_paths() -> Option<Vec<DISPLAYCONFIG_PATH_INFO>> {
    let flags = QDC_ONLY_ACTIVE_PATHS;
    // Hotplug can change the required lengths between the two API calls.
    for _ in 0..3 {
        let (mut paths, mut modes) = (0, 0);
        unsafe { GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes) }.ok().ok()?;
        let mut path_info = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode_info = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let result = unsafe {
            QueryDisplayConfig(flags, &mut paths, path_info.as_mut_ptr(), &mut modes, mode_info.as_mut_ptr(), None)
        };
        if result == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        result.ok().ok()?;
        path_info.truncate(paths as usize);
        return Some(path_info);
    }
    None
}

pub(super) fn built_in_path() -> Option<DISPLAYCONFIG_PATH_INFO> {
    active_paths()?.into_iter().find(is_internal)
}

pub fn built_in_active() -> bool {
    built_in_path().is_some()
}

pub fn built_in_only() -> bool {
    active_paths().is_some_and(|paths| paths.len() == 1 && is_internal(&paths[0]))
}

pub(super) fn target_header<T>(path: &DISPLAYCONFIG_PATH_INFO, kind: DISPLAYCONFIG_DEVICE_INFO_TYPE) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size_of::<T>() as u32,
        adapterId: path.targetInfo.adapterId,
        id: path.targetInfo.id,
    }
}

pub(super) fn monitor_path(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: target_header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(path, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME),
        ..Default::default()
    };
    if unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } != 0 {
        return None;
    }
    let end = name.monitorDevicePath.iter().position(|&ch| ch == 0).unwrap_or(name.monitorDevicePath.len());
    (end > 0).then(|| String::from_utf16_lossy(&name.monitorDevicePath[..end]))
}

pub(super) fn monitor_key(path: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(path.to_lowercase().as_bytes()))
}

pub(super) fn built_in_key() -> Option<String> {
    Some(monitor_key(&monitor_path(&built_in_path()?)?))
}

fn source_name() -> Option<DISPLAYCONFIG_SOURCE_DEVICE_NAME> {
    let paths = active_paths()?;
    let path = paths.iter().find(|path| is_internal(path))?;
    // A cloned source would change the external screen at the same time.
    if paths.iter().filter(|other| {
        other.sourceInfo.adapterId == path.sourceInfo.adapterId && other.sourceInfo.id == path.sourceInfo.id
    }).count() != 1 {
        return None;
    }
    let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        },
        ..Default::default()
    };
    (unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } == 0 && name.viewGdiDeviceName[0] != 0).then_some(name)
}

/// GDI device name of the built-in display (`\\.\DISPLAYn`, null-terminated), when it has its
/// own source (not cloned to an external screen).
pub(super) fn built_in_gdi_name() -> Option<Vec<u16>> {
    let name = source_name()?;
    let end = name.viewGdiDeviceName.iter().position(|&ch| ch == 0).unwrap_or(name.viewGdiDeviceName.len());
    Some(name.viewGdiDeviceName[..end].iter().copied().chain([0]).collect())
}

fn is_internal(path: &DISPLAYCONFIG_PATH_INFO) -> bool {
    path.targetInfo.targetAvailable.as_bool() && matches!(
        path.targetInfo.outputTechnology,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED
    )
}

fn mode(name: PCWSTR, index: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    unsafe { EnumDisplaySettingsW(name, index, &mut dm) }.as_bool().then_some(dm)
}

/// Rates the built-in display supports at its current resolution and color depth.
fn supported_rates(name: PCWSTR, current: &DEVMODEW) -> Vec<u32> {
    let mut rates = Vec::new();
    for i in 0..1000 {
        let Some(m) = mode(name, ENUM_DISPLAY_SETTINGS_MODE(i)) else { break };
        if m.dmPelsWidth == current.dmPelsWidth
            && m.dmPelsHeight == current.dmPelsHeight
            && m.dmBitsPerPel == current.dmBitsPerPel
            && m.dmDisplayFrequency > 1
            && !rates.contains(&m.dmDisplayFrequency)
        {
            rates.push(m.dmDisplayFrequency);
        }
    }
    rates.sort_unstable();
    rates
}

static RATES: crate::cache::Ttl<Vec<u32>> = crate::cache::Ttl::new(std::time::Duration::from_secs(30));

/// Only enumerate supported modes on cache misses. Always read the actual rate for the UI.
pub fn rates() -> Option<(Vec<u32>, u32)> {
    profile_rates().filter(|(rates, _)| rates.len() >= 2)
}

/// A fixed-rate panel already satisfies both lowest and highest. Keep it distinguishable from a failed read.
pub(super) fn profile_rates() -> Option<(Vec<u32>, u32)> {
    let display = source_name()?;
    let name = PCWSTR(display.viewGdiDeviceName.as_ptr());
    let current = mode(name, ENUM_CURRENT_SETTINGS)?;
    let rates = RATES.get(|| supported_rates(name, &current));
    (!rates.is_empty()).then_some((rates, current.dmDisplayFrequency))
}

pub fn topology_changed() {
    RATES.clear();
}

pub fn current_rate() -> Option<u32> {
    let display = source_name()?;
    mode(PCWSTR(display.viewGdiDeviceName.as_ptr()), ENUM_CURRENT_SETTINGS).map(|mode| mode.dmDisplayFrequency)
}

/// Sets an exact refresh rate if the display supports it at the current resolution.
pub fn set_refresh_rate(hz: u32) -> bool {
    let Some(display) = source_name() else { return false };
    let name = PCWSTR(display.viewGdiDeviceName.as_ptr());
    let Some(mut current) = mode(name, ENUM_CURRENT_SETTINGS) else { return false };
    if current.dmDisplayFrequency == hz {
        return true;
    }
    if !RATES.get(|| supported_rates(name, &current)).contains(&hz) {
        return false;
    }
    current.dmDisplayFrequency = hz;
    current.dmFields = DM_DISPLAYFREQUENCY;
    let result = unsafe { ChangeDisplaySettingsExW(name, Some(&current), None, CDS_UPDATEREGISTRY, None) };
    let ok = result == DISP_CHANGE_SUCCESSFUL && mode(name, ENUM_CURRENT_SETTINGS).is_some_and(|mode| mode.dmDisplayFrequency == hz);
    RATES.clear(); // Discard snapshots collected while the driver was changing mode.
    // A mode change drops the gamma table (contrast curve).
    super::display_tune::apply_saved_after_mode_change();
    ok
}

/// Switches to the other rate and returns it, or `None` if there is nothing to switch.
pub fn toggle_refresh_rate() -> Option<u32> {
    RATES.clear();
    let display = source_name()?;
    let name = PCWSTR(display.viewGdiDeviceName.as_ptr());
    let current = mode(name, ENUM_CURRENT_SETTINGS)?;
    let rates = supported_rates(name, &current);
    let target = quick_refresh_target(&rates, current.dmDisplayFrequency)?;
    set_refresh_rate(target).then_some(target)
}

pub fn quick_refresh_target(rates: &[u32], current: u32) -> Option<u32> {
    let max = *rates.last()?;
    let low = if max > 60 && rates.contains(&60) { 60 } else { *rates.first()? };
    (low != max).then_some(if current >= max { low } else { max })
}

const VIDEO_SUBGROUP: GUID = GUID::from_u128(0x7516b95f_f776_4464_8c53_06167f40cc99);
const VIDEO_IDLE: GUID = GUID::from_u128(0x3c0bc021_c8a8_4e07_a973_6b14cbcb2b7e);

fn scheme() -> Option<GUID> {
    let mut raw = std::ptr::null_mut();
    unsafe {
        PowerGetActiveScheme(None, &mut raw).ok().ok()?;
        let scheme = raw.as_ref().copied();
        let _ = LocalFree(Some(HLOCAL(raw.cast())));
        scheme
    }
}

const BRIGHTNESS: GUID = GUID::from_u128(0xaded5e82_b909_4619_9949_f5d71dac0bcb);

fn video_value(scheme: &GUID, ac: bool, setting: &GUID) -> Option<u32> {
    let mut value = 0;
    let code = unsafe {
        if ac {
            PowerReadACValueIndex(None, Some(scheme), Some(&VIDEO_SUBGROUP), Some(setting), &mut value).0
        } else {
            PowerReadDCValueIndex(None, Some(scheme), Some(&VIDEO_SUBGROUP), Some(setting), &mut value)
        }
    };
    (code == 0).then_some(value)
}

fn read_timeout(scheme: &GUID, ac: bool) -> Option<u32> {
    video_value(scheme, ac, &VIDEO_IDLE)
}

pub(super) fn brightness_source() -> Option<(String, bool)> {
    Some((format!("{:032x}", scheme()?.to_u128()), super::power::current_source()?))
}

fn write_brightness(id: &GUID, ac: bool, value: u32) -> bool {
    if value > 100 { return false; }
    let written = unsafe {
        if ac {
            PowerWriteACValueIndex(None, id, Some(&VIDEO_SUBGROUP), Some(&BRIGHTNESS), value).is_ok()
        } else {
            PowerWriteDCValueIndex(None, id, Some(&VIDEO_SUBGROUP), Some(&BRIGHTNESS), value) == 0
        }
    };
    written && video_value(id, ac, &BRIGHTNESS) == Some(value)
}

pub(super) fn release_inactive_brightness(key: &(String, bool), saved: crate::settings::DisplayValue) -> bool {
    let Ok(id) = u128::from_str_radix(&key.0, 16).map(GUID::from_u128) else { return false };
    let Some(current) = video_value(&id, key.1, &BRIGHTNESS) else { return false };
    (current != saved.applied && Some(current) != saved.pending) || write_brightness(&id, key.1, saved.original)
}

/// WMI changes the panel immediately. A later PowerSetActiveScheme reloads VIDEONORMALLEVEL,
/// so keep the same value in this source's plan without reactivating it on each slider tick.
pub(super) fn with_brightness_value(target: u32, apply: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let id = scheme().ok_or("No active power scheme")?;
    let ac = super::power::current_source().ok_or("Unknown power source")?;
    let Some(previous) = video_value(&id, ac, &BRIGHTNESS) else { return apply() };
    if previous != target && !write_brightness(&id, ac, target) {
        return Err("Could not update Windows brightness".into());
    }
    let result = if scheme() == Some(id) && super::power::current_source() == Some(ac) {
        apply()
    } else {
        Err("Power source changed during brightness adjustment".into())
    };
    if result.is_err() && previous != target && video_value(&id, ac, &BRIGHTNESS) == Some(target) {
        let _ = write_brightness(&id, ac, previous);
    }
    result
}

pub fn display_timeouts() -> Option<(Option<u32>, Option<u32>)> {
    let scheme = scheme()?;
    Some((read_timeout(&scheme, true), read_timeout(&scheme, false)))
}

/// Called under the power controller lock, before selecting the final Windows mode.
/// Re-activating a scheme later can reset brightness and the selected overlay.
pub(super) fn follow_profile_timeout(limit: Option<u32>, ac: bool) -> Result<(), String> {
    use crate::settings::{profile_timeout_owner, save_profile_timeout_owner};
    if !super::display_policy::preset_touches(crate::settings::screen_timeout_manual(ac)) {
        return Ok(());
    }
    let previous = profile_timeout_owner();
    if previous.is_none() && limit.is_none() { return Ok(()); }
    let active = scheme().ok_or_else(super::display_policy::timeout_error)?;
    super::display_policy::apply_timeout(active.to_u128(), ac, limit, previous,
        |id, source| read_timeout(&GUID::from_u128(id), source),
        |id, source, value| {
            let target = GUID::from_u128(id);
            if target == active { return set_timeout_on_scheme(active, source, value); }
            // Restore an inactive scheme without reactivating it.
            unsafe {
                if source { PowerWriteACValueIndex(None, &target, Some(&VIDEO_SUBGROUP), Some(&VIDEO_IDLE), value).is_ok() }
                else { PowerWriteDCValueIndex(None, &target, Some(&VIDEO_SUBGROUP), Some(&VIDEO_IDLE), value) == 0 }
            }
        }, save_profile_timeout_owner)
}

pub fn set_display_timeout(ac: bool, seconds: u32) -> bool {
    super::power::with_power_scheme_write(|| set_timeout_on_active_scheme(ac, seconds))
}

/// The owner's own screen-off time for one source: written now and kept against the presets.
pub fn set_manual_timeout(ac: bool, seconds: u32) -> Result<(), String> {
    use crate::settings::{profile_timeout_owner, save_profile_timeout_owner, set_screen_timeout_manual};
    if !set_display_timeout(ac, seconds) {
        return Err(super::display_policy::timeout_error());
    }
    // A preset that still owns this source lets go without restoring: the owner chose a new time.
    if super::display_policy::release_on_manual(profile_timeout_owner(), ac) {
        save_profile_timeout_owner(None)?;
    }
    set_screen_timeout_manual(ac, Some(seconds));
    Ok(())
}

fn set_timeout_on_active_scheme(ac: bool, seconds: u32) -> bool {
    let Some(active) = scheme() else { return false };
    set_timeout_on_scheme(active, ac, seconds)
}

fn set_timeout_on_scheme(active: GUID, ac: bool, seconds: u32) -> bool {
    if scheme() != Some(active) { return false; }
    let Some(original) = read_timeout(&active, ac) else { return false };
    if original == seconds {
        return true;
    }
    let write = |value| unsafe {
        if ac {
            PowerWriteACValueIndex(None, &active, Some(&VIDEO_SUBGROUP), Some(&VIDEO_IDLE), value).is_ok()
        } else {
            PowerWriteDCValueIndex(None, &active, Some(&VIDEO_SUBGROUP), Some(&VIDEO_IDLE), value) == 0
        }
    };
    if !write(seconds) {
        return false;
    }
    if scheme() != Some(active)
        || unsafe { PowerSetActiveScheme(None, Some(&active)) }.is_err()
        || read_timeout(&active, ac) != Some(seconds)
    {
        let _ = write(original);
        if scheme() == Some(active) {
            let _ = unsafe { PowerSetActiveScheme(None, Some(&active)) };
        }
        return false;
    }
    true
}

pub fn taskbar_auto_hidden() -> bool {
    let mut taskbar = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut taskbar) & ABS_AUTOHIDE as usize != 0 }
}
