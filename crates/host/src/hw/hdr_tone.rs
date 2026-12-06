//! How ordinary (SDR) pictures look while HDR is on.
//!
//! An optional tone preference uses an MHC2 profile to darken values below SDR reference
//! white. MHC2 transforms the display framebuffer, so this is not isolated to SDR surfaces
//! and is not a measurement-backed calibration. A valid existing calibration is required.
//! The LUT depends on SDR white; live adjustment defers its rebuild until the gesture ends.
//! Nothing runs unless the option is on; switching it off removes the profile and gives the
//! display its previous default profile back.

use super::display;
use crate::settings;
use grandhonor_core::locale::t;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL, DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo,
};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::UI::ColorSystem::{
    CPST_EXTENDED_DISPLAY_COLOR_MODE, CPT_ICC, ColorProfileAddDisplayAssociation, ColorProfileGetDisplayDefault,
    ColorProfileGetDisplayList, ColorProfileGetDisplayUserScope, ColorProfileRemoveDisplayAssociation, ColorProfileSetDisplayDefaultAssociation,
    InstallColorProfileW, UninstallColorProfileW,
};
use windows_core::{HSTRING, PCWSTR, PWSTR};

const PROFILE_PREFIX: &str = "GrandHonor SDR gamma 2.2";
const LUT_SIZE: usize = 1024;
const IDENTITY_MATRIX: [f64; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
const MAX_PROFILE_BYTES: u64 = 4 * 1024 * 1024;
const OWNED_PROFILES_KEY: &str = "HdrGammaOwnedProfiles";
/// Existing private compatibility path; Microsoft documents the getter, not this setter.
/// Keep its known finalValue=1 packet and require readback for every real live write.
const SET_SDR_WHITE_LEVEL: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(-18);

#[repr(C)]
struct SetSdrWhiteLevel {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    level: u32,
    final_value: u8,
}

/// The SDR white the current profile was built for, in nits (0 = none).
static BUILT_FOR: AtomicU32 = AtomicU32::new(0);
static LOCK: Mutex<()> = Mutex::new(());
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

fn record(result: Result<(), String>) -> Result<(), String> {
    let error = result.as_ref().err().cloned();
    if let Ok(mut previous) = LAST_ERROR.lock() && *previous != error {
        *previous = error;
        crate::panel_host::invalidate_state();
    }
    result
}

pub fn recovery_status() -> Option<String> { LAST_ERROR.lock().ok().and_then(|error| error.clone()) }

pub fn retry_pending() {
    let path = display::built_in_path();
    let result = if enabled() { path.as_ref().ok_or_else(unavailable).and_then(rebuild) }
        else { remove(path.as_ref()) };
    if let Err(error) = record(result) { crate::menu_builder::post_panel_error(&error); }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DisplayTarget { low: u32, high: i32, target: u32, source: u32 }

impl DisplayTarget {
    fn of(path: &DISPLAYCONFIG_PATH_INFO) -> Self {
        Self { low: path.targetInfo.adapterId.LowPart, high: path.targetInfo.adapterId.HighPart,
            target: path.targetInfo.id, source: path.sourceInfo.id }
    }
}

static SDR_ADJUSTMENT: Mutex<Option<DisplayTarget>> = Mutex::new(None);

pub fn enabled() -> bool {
    settings::hdr_gamma()
}

fn color_dir() -> PathBuf {
    crate::known_dirs::system32().join("spool").join("drivers").join("color")
}

fn is_ours(name: &str) -> bool {
    Path::new(name).file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(PROFILE_PREFIX))
}

/// Profiles GrandHonor made never appear in the calibration list.
pub fn hide_own(profiles: &mut Vec<String>) {
    profiles.retain(|name| !is_ours(name));
}

// ---- SDR white level ------------------------------------------------------------------------

fn white_raw(path: &DISPLAYCONFIG_PATH_INFO) -> Option<u32> {
    let mut info = DISPLAYCONFIG_SDR_WHITE_LEVEL {
        header: display::target_header::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(path, DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL),
        SDRWhiteLevel: 0,
    };
    (unsafe { DisplayConfigGetDeviceInfo(&mut info.header) } == 0 && info.SDRWhiteLevel > 0).then_some(info.SDRWhiteLevel)
}

/// SDR content brightness in nits (1000 raw = 80 nits).
pub fn sdr_white_nits() -> Option<u32> {
    white_raw(&display::built_in_path()?).map(raw_to_nits)
}

fn raw_to_nits(raw: u32) -> u32 { ((u64::from(raw) * 80 + 500) / 1000) as u32 }
fn requested_white_raw(nits: u32) -> u32 { nits.clamp(WHITE_MIN, WHITE_MAX) * 1000 / 80 }

pub const WHITE_MIN: u32 = 80;
pub const WHITE_MAX: u32 = 480;
pub const WHITE_STEP: u32 = 4;

/// Every preview is a real write plus documented readback. Only ICC reconciliation waits.
pub fn preview_sdr_white_nits(nits: u32) -> Result<(), String> {
    let path = display::built_in_path().ok_or_else(unavailable)?;
    let mut pending = SDR_ADJUSTMENT.lock().map_err(|_| unavailable())?;
    *pending = Some(DisplayTarget::of(&path));
    let request = SetSdrWhiteLevel {
        header: display::target_header::<SetSdrWhiteLevel>(&path, SET_SDR_WHITE_LEVEL),
        level: requested_white_raw(nits),
        final_value: 1,
    };
    let error = if white_raw(&path) == Some(request.level) { 0 }
        else { unsafe { DisplayConfigSetDeviceInfo(&request.header) } };
    let confirmed = white_raw(&path).is_some_and(|raw| raw.abs_diff(request.level) <= 13);
    if error != 0 || !confirmed {
        return Err(t(
            "Windows не приняла яркость обычного изображения. Её можно изменить в параметрах HDR Windows.",
            "Windows did not accept the SDR brightness. You can change it in Windows HDR settings.",
            "Windows 未接受 SDR 亮度。可在 Windows HDR 设置中更改。",
        ).into());
    }
    Ok(())
}

pub fn set_sdr_white_nits(nits: u32) -> Result<(), String> {
    let applied = preview_sdr_white_nits(nits);
    // Release the display-notification guard even when the final write is rejected.
    let finished = finish_sdr_adjustment();
    applied.and(finished)
}

/// Also called on pipe close: an interrupted drag must not leave the tone profile stale.
pub fn finish_sdr_adjustment() -> Result<(), String> {
    let target = SDR_ADJUSTMENT.lock().map_err(|_| unavailable())?.take();
    let Some(target) = target else { return Ok(()) };
    if !enabled() { return Ok(()); }
    let result = display::built_in_path().filter(|path| DisplayTarget::of(path) == target)
        .ok_or_else(unavailable).and_then(|path| rebuild(&path));
    record(result)
}

// ---- Switch ---------------------------------------------------------------------------------

fn unavailable() -> String {
    t("HDR недоступен на встроенном экране.", "HDR is unavailable on the built-in display.", "内置显示屏无法使用 HDR。").into()
}

fn calibration_required() -> String {
    t("Нужен установленный HDR-профиль с корректными данными калибровки. GrandHonor не подставляет выдуманную яркость или цветовой охват.",
        "An installed HDR profile with valid calibration data is required. GrandHonor does not invent display luminance or colour-gamut metadata.",
        "需要已安装且校准数据有效的 HDR 配置文件。GrandHonor 不会虚构显示亮度或色域数据。").into()
}

fn save_failed() -> String {
    t("Не удалось сохранить состояние цветового профиля. Изменение не завершено.",
        "Could not save the colour-profile state. The change is not complete.",
        "无法保存颜色配置状态。更改未完成。").into()
}

pub fn set_enabled(on: bool) -> Result<(), String> {
    record(set_enabled_inner(on))
}

fn set_enabled_inner(on: bool) -> Result<(), String> {
    let path = display::built_in_path().ok_or_else(unavailable)?;
    if on {
        if !settings::set_hdr_gamma(true) { return Err(save_failed()); }
        if let Err(err) = rebuild(&path) {
            let cleanup = remove(Some(&path));
            if !settings::set_hdr_gamma(false) { return Err(format!("{err} {}", save_failed())); }
            return Err(match cleanup { Ok(()) => err, Err(cleanup) => format!("{err} {cleanup}") });
        }
        Ok(())
    } else {
        if !settings::set_hdr_gamma(false) { return Err(save_failed()); }
        remove(Some(&path))
    }
}

/// Startup and display changes: rebuild only if the option is on and SDR white moved.
pub fn sync() {
    if !enabled() {
        return;
    }
    // Display notifications during a drag must not reinstall ICC profiles per movement.
    if SDR_ADJUSTMENT.lock().map_or(true, |pending| pending.is_some()) { return; }
    let Some(path) = display::built_in_path() else { return };
    let Some(nits) = white_raw(&path).map(raw_to_nits) else { return };
    let current = settings::hdr_gamma_profile();
    if BUILT_FOR.load(Ordering::Acquire) == nits
        && current.as_deref().is_some_and(|expected| default_profile(&path).as_deref()
            .is_some_and(|actual| file_name(actual).is_some_and(|name| name.eq_ignore_ascii_case(expected)))) {
        return;
    }
    if let Err(err) = record(rebuild(&path)) {
        crate::log::error(&err);
    }
}

/// Called when the user picks a Windows calibration while the option is on.
pub fn base_changed(name: &str) -> Result<(), String> {
    record(base_changed_inner(name))
}

fn base_changed_inner(name: &str) -> Result<(), String> {
    let bytes = read_calibration(name).ok_or_else(calibration_required)?;
    build_profile(200, Some(&bytes)).map_err(|_| calibration_required())?;
    if !settings::set_hdr_gamma_base(Some(name)) { return Err(save_failed()); }
    let path = display::built_in_path().ok_or_else(unavailable)?;
    BUILT_FOR.store(0, Ordering::Release);
    rebuild(&path)
}

pub fn chosen_base() -> Option<String> {
    settings::hdr_gamma_base()
}

fn stored_text(key: &str) -> Result<Option<String>, String> {
    match settings::store::get_checked(key)? {
        None => Ok(None),
        Some(settings::StoredValue::Text(value)) => Ok(Some(value)),
        _ => Err(format!("Invalid saved colour-profile value: {key}")),
    }
}

fn parse_owned(text: &str) -> Result<Vec<String>, String> {
    if text.len() > 8192 { return Err("The colour-profile recovery list is too large".into()); }
    let names: Vec<String> = serde_json::from_str(text).map_err(|error| error.to_string())?;
    if names.len() > 16 || names.iter().any(|name| !is_ours(name) || name.contains(['/', '\\', '\0'])
        || file_name(name).as_ref() != Some(name) || name.len() > 240)
        || names.iter().enumerate().any(|(index, name)| names[..index].iter().any(|other| other.eq_ignore_ascii_case(name))) {
        return Err("Invalid colour-profile recovery list".into());
    }
    Ok(names)
}

fn owned_profiles() -> Result<Vec<String>, String> {
    let mut names = stored_text(OWNED_PROFILES_KEY)?.map(|text| parse_owned(&text)).transpose()?.unwrap_or_default();
    // Include the single-profile journal of earlier releases until cleanup succeeds.
    if let Some(name) = stored_text("HdrGammaProfile")? {
        if !is_ours(&name) || file_name(&name).as_ref() != Some(&name) { return Err("Invalid saved GrandHonor profile name".into()); }
        if !names.iter().any(|other| other.eq_ignore_ascii_case(&name)) { names.push(name); }
    }
    Ok(names)
}

fn save_owned(names: &[String]) -> Result<(), String> {
    let value = if names.is_empty() { None } else {
        Some(settings::StoredValue::Text(serde_json::to_string(names).map_err(|error| error.to_string())?))
    };
    if settings::store::set(OWNED_PROFILES_KEY, value) { Ok(()) } else { Err(save_failed()) }
}

fn retire_profiles(path: &DISPLAYCONFIG_PATH_INFO, keep: Option<&str>, names: &mut Vec<String>) -> Result<(), String> {
    let scope = scope(path)?;
    for name in names.clone() {
        if keep.is_some_and(|keep| name.eq_ignore_ascii_case(keep)) { continue; }
        drop_profile(scope, path, &name)?;
        names.retain(|other| !other.eq_ignore_ascii_case(&name));
        save_owned(names)?;
    }
    Ok(())
}

fn profile_name(nits: u32, bytes: &[u8]) -> String {
    let hash = format!("{:x}", Sha256::digest(bytes));
    format!("{PROFILE_PREFIX} {nits} {}.icm", &hash[..16])
}

fn read_calibration(name: &str) -> Option<Vec<u8>> {
    if is_ours(name) { return None; }
    let file = color_dir().join(file_name(name)?);
    if std::fs::metadata(&file).ok()?.len() > MAX_PROFILE_BYTES { return None; }
    std::fs::read(file).ok()
}

pub fn calibration_available() -> bool {
    let Some(path) = display::built_in_path() else { return false };
    default_profile(&path).filter(|name| !is_ours(name)).or_else(settings::hdr_gamma_base)
        .and_then(|name| read_calibration(&name)).is_some_and(|bytes| calibration_data(&bytes).is_some())
}

fn scope(path: &DISPLAYCONFIG_PATH_INFO) -> Result<windows::Win32::UI::ColorSystem::WCS_PROFILE_MANAGEMENT_SCOPE, String> {
    unsafe { ColorProfileGetDisplayUserScope(path.targetInfo.adapterId, path.sourceInfo.id) }.map_err(|e| e.to_string())
}

fn default_profile(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let adapter = path.targetInfo.adapterId;
    let source = path.sourceInfo.id;
    unsafe {
        let scope = ColorProfileGetDisplayUserScope(adapter, source).ok()?;
        let name = ColorProfileGetDisplayDefault(scope, adapter, source, CPT_ICC, CPST_EXTENDED_DISPLAY_COLOR_MODE).ok()?;
        let result = (!name.is_null()).then(|| name.to_string().ok()).flatten();
        let _ = LocalFree(Some(HLOCAL(name.0.cast())));
        result
    }
}

fn rebuild(path: &DISPLAYCONFIG_PATH_INFO) -> Result<(), String> {
    let _guard = LOCK.lock().map_err(|_| unavailable())?;
    let mut owned = owned_profiles()?;
    let nits = white_raw(path).map(raw_to_nits).ok_or_else(unavailable)?;
    // The base is whatever Windows used before GrandHonor (a Windows HDR Calibration profile).
    let base_name = default_profile(path).filter(|name| !is_ours(name)).or(stored_text("HdrGammaBase")?)
        .ok_or_else(calibration_required)?;
    let base = read_calibration(&base_name).ok_or_else(calibration_required)?;
    let bytes = build_profile(nits, Some(&base)).map_err(|_| calibration_required())?;
    let name = profile_name(nits, &bytes);
    if default_profile(path).as_deref().is_some_and(|actual| file_name(actual).is_some_and(|actual| actual.eq_ignore_ascii_case(&name))) {
        if !owned.iter().any(|old| old.eq_ignore_ascii_case(&name)) {
            return Err("The active GrandHonor profile has no recovery record".into());
        }
        retire_profiles(path, Some(&name), &mut owned)?;
        BUILT_FOR.store(nits, Ordering::Release);
        return Ok(());
    }
    // Baseline and intended profile are durable before any association changes. A crash
    // after preparation can still remove our profiles and restore the known calibration.
    if !settings::set_hdr_gamma_base(Some(&base_name)) { return Err(save_failed()); }
    if !owned.iter().any(|old| old.eq_ignore_ascii_case(&name)) {
        if owned.len() >= 16 { return Err("Colour-profile cleanup is pending; retry recovery before another change".into()); }
        owned.push(name.clone());
    }
    // Retain both the previous default and the intended replacement before installation.
    // A failed association or interrupted replacement cannot lose ownership of either.
    save_owned(&owned)?;
    if !settings::set_hdr_gamma_profile(Some(&name)) { return Err(save_failed()); }
    BUILT_FOR.store(0, Ordering::Release);

    let dir = crate::known_dirs::program_data().join("GrandHonor").join("color");
    // Created once, admins/SYSTEM only; it is kept between uses.
    if !dir.is_dir() {
        crate::scheduler::create_protected_directory(&dir, true)?;
    }
    let file = dir.join(&name);
    crate::safe_fs::write_atomic(&file, &bytes)?;
    let scope = scope(path)?;
    let adapter = path.targetInfo.adapterId;
    let source = path.sourceInfo.id;
    unsafe {
        let installed_matches = std::fs::read(color_dir().join(&name)).ok().as_deref() == Some(bytes.as_slice());
        if !installed_matches && !InstallColorProfileW(PCWSTR::null(), &HSTRING::from(file.as_os_str())).as_bool() {
            let _ = std::fs::remove_file(&file);
            return Err(t("Windows не установила профиль экрана.", "Windows did not install the display profile.", "Windows 未安装显示配置文件。").into());
        }
        ColorProfileAddDisplayAssociation(scope, &HSTRING::from(name.as_str()), adapter, source, true, true)
            .map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_file(&file);
    if !default_profile(path).is_some_and(|actual| file_name(&actual).is_some_and(|f| f.eq_ignore_ascii_case(&name))) {
        return Err(t("Windows не подтвердила профиль экрана.", "Windows did not confirm the display profile.", "Windows 未确认显示配置文件。").into());
    }
    retire_profiles(path, Some(&name), &mut owned)?;
    BUILT_FOR.store(nits, Ordering::Release);
    Ok(())
}

fn file_name(name: &str) -> Option<String> {
    Path::new(name).file_name()?.to_str().map(str::to_string)
}

fn associated(path: &DISPLAYCONFIG_PATH_INFO, name: &str) -> Result<bool, String> {
    let mut raw = std::ptr::null_mut::<PWSTR>();
    let mut count = 0;
    unsafe {
        ColorProfileGetDisplayList(scope(path)?, path.targetInfo.adapterId, path.sourceInfo.id, &mut raw, &mut count)
            .map_err(|error| error.to_string())?;
        if count > 256 || (count != 0 && raw.is_null()) {
            if !raw.is_null() { let _ = LocalFree(Some(HLOCAL(raw.cast()))); }
            return Err(unavailable());
        }
        let found = count != 0 && std::slice::from_raw_parts(raw, count as usize).iter().any(|entry| {
            !entry.is_null() && entry.to_string().ok().and_then(|value| file_name(&value))
                .is_some_and(|value| value.eq_ignore_ascii_case(name))
        });
        if !raw.is_null() { let _ = LocalFree(Some(HLOCAL(raw.cast()))); }
        Ok(found)
    }
}

fn drop_profile(scope: windows::Win32::UI::ColorSystem::WCS_PROFILE_MANAGEMENT_SCOPE, path: &DISPLAYCONFIG_PATH_INFO, name: &str) -> Result<(), String> {
    if !is_ours(name) { return Err("The pending profile is not owned by GrandHonor".into()); }
    unsafe {
        if associated(path, name)? {
            ColorProfileRemoveDisplayAssociation(scope, &HSTRING::from(name), path.targetInfo.adapterId, path.sourceInfo.id, true)
                .map_err(|error| error.to_string())?;
            if associated(path, name)? { return Err("Windows still associates the GrandHonor colour profile".into()); }
        }
        if color_dir().join(file_name(name).ok_or_else(unavailable)?).exists()
            && !UninstallColorProfileW(PCWSTR::null(), &HSTRING::from(name), true).as_bool() {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}

/// Restore only while our recorded profile still owns the default. Keep recovery metadata
/// until Windows confirms cleanup; an external default is not overwritten.
fn remove(path: Option<&DISPLAYCONFIG_PATH_INFO>) -> Result<(), String> {
    let _guard = LOCK.lock().map_err(|_| unavailable())?;
    BUILT_FOR.store(0, Ordering::Release);
    let base = stored_text("HdrGammaBase")?;
    let mut owned = owned_profiles()?;
    if base.is_none() && owned.is_empty() { return Ok(()); }
    let path = path.ok_or_else(unavailable)?;
    let scope = scope(path)?;
    let current = default_profile(path).and_then(|name| file_name(&name)).ok_or_else(unavailable)?;
    if owned.iter().any(|ours| current.eq_ignore_ascii_case(ours)) {
        let base = base.as_deref().filter(|base| !is_ours(base)
            && file_name(base).is_some_and(|name| color_dir().join(name).is_file())).ok_or_else(calibration_required)?;
        unsafe {
            ColorProfileSetDisplayDefaultAssociation(scope, &HSTRING::from(base), CPT_ICC,
                CPST_EXTENDED_DISPLAY_COLOR_MODE, path.targetInfo.adapterId, path.sourceInfo.id)
                .map_err(|error| error.to_string())?;
        }
        if !default_profile(path).and_then(|name| file_name(&name))
            .is_some_and(|actual| file_name(base).is_some_and(|base| actual.eq_ignore_ascii_case(&base))) {
            return Err("Windows did not confirm the original colour profile".into());
        }
    } else if is_ours(&current) {
        return Err("An unrecognized GrandHonor colour profile is still active; select a known calibration before retrying".into());
    }
    retire_profiles(path, None, &mut owned)?;
    let _ = std::fs::remove_dir_all(crate::known_dirs::program_data().join("GrandHonor").join("color"));
    if !settings::set_hdr_gamma_profile(None) || !settings::set_hdr_gamma_base(None) { return Err(save_failed()); }
    Ok(())
}

/// Uninstall: restore a still-owned default, preserve external choices, and confirm cleanup.
/// Failure retains the recovery records and blocks payload/settings removal in the caller.
pub fn remove_on_uninstall() -> bool {
    let path = display::built_in_path();
    if let Err(err) = record(remove(path.as_ref())) {
        crate::log::error(&err);
        return false;
    }
    true
}

// ---- Profile building (pure, unit-tested) ----------------------------------------------------

fn pq_to_nits(e: f64) -> f64 {
    const M1: f64 = 2610.0 / 16384.0;
    const M2: f64 = 2523.0 / 4096.0 * 128.0;
    const C1: f64 = 3424.0 / 4096.0;
    const C2: f64 = 2413.0 / 4096.0 * 32.0;
    const C3: f64 = 2392.0 / 4096.0 * 32.0;
    let p = e.clamp(0.0, 1.0).powf(1.0 / M2);
    10000.0 * ((p - C1).max(0.0) / (C2 - C3 * p)).powf(1.0 / M1)
}

fn nits_to_pq(nits: f64) -> f64 {
    const M1: f64 = 2610.0 / 16384.0;
    const M2: f64 = 2523.0 / 4096.0 * 128.0;
    const C1: f64 = 3424.0 / 4096.0;
    const C2: f64 = 2413.0 / 4096.0 * 32.0;
    const C3: f64 = 2392.0 / 4096.0 * 32.0;
    let y = (nits / 10000.0).clamp(0.0, 1.0).powf(M1);
    ((C1 + C2 * y) / (1.0 + C3 * y)).powf(M2)
}

fn srgb_encode(linear: f64) -> f64 {
    if linear <= 0.0031308 { linear * 12.92 } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 }
}

/// One LUT entry: what Windows would show for a PQ signal, re-mapped so SDR tones follow
/// gamma 2.2 instead of piecewise sRGB. At and above SDR white it is unchanged.
pub(crate) fn gamma_lut(white_nits: f64, size: usize) -> Vec<f64> {
    (0..size).map(|i| {
        let x = i as f64 / (size - 1) as f64;
        let nits = pq_to_nits(x);
        if nits >= white_nits {
            return x;
        }
        let signal = srgb_encode(nits / white_nits);
        nits_to_pq(signal.powf(2.2) * white_nits)
    }).collect()
}

struct Mhc2 {
    min_nits: f64,
    max_nits: f64,
    matrix: [f64; 12],
    luts: [Vec<f64>; 3],
}

fn be_u32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()))
}

fn s15(data: &[u8], at: usize) -> Option<f64> {
    be_u32(data, at).map(|v| v as i32 as f64 / 65536.0)
}

fn put_s15(out: &mut Vec<u8>, v: f64) {
    out.extend_from_slice(&((v * 65536.0).round() as i32).to_be_bytes());
}

/// Tag table of an ICC profile: (signature, data).
fn read_tags(profile: &[u8]) -> Option<Vec<([u8; 4], Vec<u8>)>> {
    if profile.get(36..40)? != b"acsp" {
        return None;
    }
    let declared = be_u32(profile, 0)? as usize;
    let profile = profile.get(..declared)?;
    let count = be_u32(profile, 128)? as usize;
    if count == 0 || count > 256 { return None; }
    let table_end = 132usize.checked_add(count.checked_mul(12)?)?;
    if table_end > profile.len() { return None; }
    let mut tags = Vec::with_capacity(count);
    for i in 0..count {
        let entry = 132 + i * 12;
        let sig: [u8; 4] = profile.get(entry..entry + 4)?.try_into().ok()?;
        let offset = be_u32(profile, entry + 4)? as usize;
        let size = be_u32(profile, entry + 8)? as usize;
        if offset < table_end || size < 4 || tags.iter().any(|(seen, _)| *seen == sig) { return None; }
        tags.push((sig, profile.get(offset..offset.checked_add(size)?)?.to_vec()));
    }
    Some(tags)
}

fn parse_mhc2(tag: &[u8]) -> Option<Mhc2> {
    if tag.get(..4)? != b"MHC2" {
        return None;
    }
    let size = be_u32(tag, 8)? as usize;
    if size != 0 && !(2..=4096).contains(&size) {
        return None;
    }
    let matrix_at = be_u32(tag, 20)? as usize;
    let mut matrix = IDENTITY_MATRIX;
    if matrix_at != 0 {
        for (i, value) in matrix.iter_mut().enumerate() {
            *value = s15(tag, matrix_at + i * 4)?;
        }
    }
    let lut = |slot: usize| -> Option<Vec<f64>> {
        let at = be_u32(tag, 24 + slot * 4)? as usize;
        if size == 0 { return (at == 0).then(|| vec![0.0, 1.0]); }
        if tag.get(at..at + 4)? != b"sf32" {
            return None;
        }
        (0..size).map(|i| s15(tag, at + 8 + i * 4)).collect()
    };
    let min_nits = s15(tag, 12)?;
    let max_nits = s15(tag, 16)?;
    if min_nits < 0.0 || max_nits <= min_nits { return None; }
    Some(Mhc2 { min_nits, max_nits, matrix, luts: [lut(0)?, lut(1)?, lut(2)?] })
}

fn sample(lut: &[f64], x: f64) -> f64 {
    let pos = x.clamp(0.0, 1.0) * (lut.len() - 1) as f64;
    let i = (pos.floor() as usize).min(lut.len() - 2);
    let f = pos - i as f64;
    lut[i] + (lut[i + 1] - lut[i]) * f
}

fn mhc2_tag(m: &Mhc2) -> Vec<u8> {
    let size = m.luts[0].len();
    let matrix_at = 36u32;
    let lut_len = 8 + 4 * size as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"MHC2");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(size as u32).to_be_bytes());
    put_s15(&mut out, m.min_nits);
    put_s15(&mut out, m.max_nits);
    out.extend_from_slice(&matrix_at.to_be_bytes());
    for slot in 0..3u32 {
        out.extend_from_slice(&(matrix_at + 48 + slot * lut_len).to_be_bytes());
    }
    for v in m.matrix {
        put_s15(&mut out, v);
    }
    for lut in &m.luts {
        out.extend_from_slice(b"sf32");
        out.extend_from_slice(&[0; 4]);
        for &v in lut {
            put_s15(&mut out, v);
        }
    }
    out
}

fn mluc(text: &str) -> Vec<u8> {
    let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut out = Vec::new();
    out.extend_from_slice(b"mluc");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&12u32.to_be_bytes());
    out.extend_from_slice(b"enUS");
    out.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
    out.extend_from_slice(&28u32.to_be_bytes());
    out.extend_from_slice(&utf16);
    out
}

#[cfg(test)]
fn xyz(values: [f64; 3]) -> Vec<u8> {
    let mut out = b"XYZ \0\0\0\0".to_vec();
    for v in values {
        put_s15(&mut out, v);
    }
    out
}

#[cfg(test)]
fn curve_22() -> Vec<u8> {
    let mut out = b"curv\0\0\0\0".to_vec();
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&563u16.to_be_bytes()); // 2.2 as u8Fixed8
    out.extend_from_slice(&[0; 2]);
    out
}

/// Builds the whole profile. The base (the user's Windows HDR Calibration profile, if any)
/// supplies primaries, luminance and its own LUT, which is applied after the gamma LUT, so a
/// calibration is kept rather than replaced.
fn calibration_data(base: &[u8]) -> Option<(Vec<([u8; 4], Vec<u8>)>, Mhc2)> {
    if base.get(12..16)? != b"mntr" || base.get(16..20)? != b"RGB " || base.get(20..24)? != b"XYZ " { return None; }
    let base_tags = read_tags(base)?;
    let b = base_tags.iter().find(|(sig, _)| sig == b"MHC2")
        .and_then(|(_, data)| parse_mhc2(data))?;
    for required in [b"rXYZ", b"gXYZ", b"bXYZ", b"wtpt"] {
        if !base_tags.iter().any(|(sig, data)| sig == required && data.len() >= 20 && data.get(..4) == Some(b"XYZ ")) {
            return None;
        }
    }
    Some((base_tags, b))
}

pub(crate) fn build_profile(white_nits: u32, base: Option<&[u8]>) -> Result<Vec<u8>, &'static str> {
    if !(WHITE_MIN..=WHITE_MAX).contains(&white_nits) { return Err("SDR reference white is outside the supported range"); }
    let (base_tags, b) = base.and_then(calibration_data).ok_or("Missing or invalid base calibration")?;
    let gamma = gamma_lut(f64::from(white_nits), LUT_SIZE);
    let mhc2 = Mhc2 {
        min_nits: b.min_nits,
        max_nits: b.max_nits,
        matrix: b.matrix,
        luts: [0, 1, 2].map(|c| gamma.iter().map(|&x| sample(&b.luts[c], x)).collect()),
    };
    let mut tags: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"desc", mluc(&format!("{PROFILE_PREFIX} ({white_nits} nits)"))),
    ];
    // Keep the installed profile's primaries, luminance and copyright notice verbatim.
    let keep = |sig: &[u8; 4]| !matches!(sig, b"desc" | b"MHC2" | b"vcgt");
    tags.extend(base_tags.iter().filter(|(sig, _)| keep(sig)).cloned());
    tags.push((*b"MHC2", mhc2_tag(&mhc2)));
    Ok(encode_profile(&tags))
}

fn encode_profile(tags: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let table_len = 4 + 12 * tags.len();
    let mut offset = 128 + table_len;
    let mut table = Vec::with_capacity(table_len);
    let mut data = Vec::new();
    table.extend_from_slice(&(tags.len() as u32).to_be_bytes());
    for (sig, bytes) in tags {
        while offset % 4 != 0 {
            data.push(0);
            offset += 1;
        }
        table.extend_from_slice(sig);
        table.extend_from_slice(&(offset as u32).to_be_bytes());
        table.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        data.extend_from_slice(bytes);
        offset += bytes.len();
    }
    let total = 128 + table.len() + data.len();
    let mut header = vec![0u8; 128];
    header[0..4].copy_from_slice(&(total as u32).to_be_bytes());
    header[8..12].copy_from_slice(&0x0430_0000u32.to_be_bytes());
    header[12..16].copy_from_slice(b"mntr");
    header[16..20].copy_from_slice(b"RGB ");
    header[20..24].copy_from_slice(b"XYZ ");
    header[24..36].copy_from_slice(&[0x07, 0xEA, 0, 11, 0, 29, 0, 0, 0, 0, 0, 0]);
    header[36..40].copy_from_slice(b"acsp");
    header[40..44].copy_from_slice(b"MSFT");
    let mut d50 = Vec::new();
    for v in [0.9642, 1.0, 0.8249] {
        put_s15(&mut d50, v);
    }
    header[68..80].copy_from_slice(&d50);
    let mut out = header;
    out.extend_from_slice(&table);
    out.extend_from_slice(&data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calibration_fixture(peak: f64) -> Vec<u8> {
        encode_profile(&[
            (*b"wtpt", xyz([0.9642, 1.0, 0.8249])),
            (*b"rXYZ", xyz([0.4361, 0.2225, 0.0139])),
            (*b"gXYZ", xyz([0.3851, 0.7169, 0.0971])),
            (*b"bXYZ", xyz([0.1431, 0.0606, 0.7141])),
            (*b"rTRC", curve_22()), (*b"gTRC", curve_22()), (*b"bTRC", curve_22()),
            (*b"cprt", mluc("Synthetic test fixture; not a measured display")),
            (*b"MHC2", mhc2_tag(&Mhc2 { min_nits: 0.01, max_nits: peak,
                matrix: IDENTITY_MATRIX, luts: [vec![0.0, 1.0], vec![0.0, 1.0], vec![0.0, 1.0]] })),
        ])
    }

    #[test]
    fn sdr_white_request_bounds_and_units_do_not_overflow() {
        assert_eq!(requested_white_raw(0), 1000);
        assert_eq!(requested_white_raw(80), 1000);
        assert_eq!(requested_white_raw(84), 1050);
        assert_eq!(requested_white_raw(480), 6000);
        assert_eq!(requested_white_raw(u32::MAX), 6000);
        assert_eq!(raw_to_nits(1000), 80);
        assert_eq!(raw_to_nits(1050), 84);
        assert_eq!(raw_to_nits(u32::MAX), 343_597_384);
    }

    #[test]
    fn pq_round_trip() {
        for nits in [0.0, 0.1, 80.0, 203.0, 1000.0] {
            assert!((pq_to_nits(nits_to_pq(nits)) - nits).abs() < 1e-3 * nits.max(1.0));
        }
    }

    #[test]
    fn lut_darkens_shadows_and_keeps_white() {
        let lut = gamma_lut(200.0, LUT_SIZE);
        assert!(lut[0] < 1e-5);
        assert_eq!(*lut.last().unwrap(), 1.0);
        let dark = nits_to_pq(2.0);
        assert!(sample(&lut, dark) < dark);
        let white = nits_to_pq(200.0) + 0.01;
        assert!((sample(&lut, white) - white).abs() < 1e-3);
        assert!(lut.windows(2).all(|w| w[1] >= w[0]));
    }

    #[test]
    fn profile_round_trips_through_reader() {
        let base = calibration_fixture(1250.0);
        let profile = build_profile(240, Some(&base)).unwrap();
        assert_eq!(u32::from_be_bytes(profile[0..4].try_into().unwrap()) as usize, profile.len());
        let tags = read_tags(&profile).unwrap();
        let mhc2 = parse_mhc2(&tags.iter().find(|(s, _)| s == b"MHC2").unwrap().1).unwrap();
        assert_eq!(mhc2.luts[0].len(), LUT_SIZE);
        assert_eq!(mhc2.max_nits, 1250.0);
        assert!((mhc2.min_nits - 0.01).abs() < 0.00002);
        let copyright = |bytes: &[u8]| read_tags(bytes).unwrap().into_iter().find(|(sig, _)| sig == b"cprt").unwrap().1;
        assert_eq!(copyright(&profile), copyright(&base));
        let different_base = calibration_fixture(850.0);
        let different = build_profile(240, Some(&different_base)).unwrap();
        assert_ne!(profile_name(240, &profile), profile_name(240, &different));
    }

    #[test]
    fn missing_or_malformed_calibration_never_invents_600_nits() {
        assert!(build_profile(240, None).is_err());
        assert!(build_profile(240, Some(&[])).is_err());
        assert!(build_profile(240, Some(&calibration_fixture(0.0))).is_err());
        assert!(build_profile(79, Some(&calibration_fixture(800.0))).is_err());
        let mut bad = calibration_fixture(800.0);
        bad[128..132].copy_from_slice(&257u32.to_be_bytes());
        assert!(build_profile(240, Some(&bad)).is_err());
    }

    #[test]
    fn mhc2_optional_identity_matrix_and_luts_are_valid() {
        let mut tag = vec![0u8; 36];
        tag[..4].copy_from_slice(b"MHC2");
        tag[16..20].copy_from_slice(&(900i32 * 65536).to_be_bytes());
        let identity = parse_mhc2(&tag).unwrap();
        assert_eq!(identity.matrix, IDENTITY_MATRIX);
        assert_eq!(identity.luts[0], [0.0, 1.0]);
    }

    #[test]
    fn recovery_list_keeps_old_and_prepared_profiles_and_rejects_foreign_paths() {
        let names = vec![format!("{PROFILE_PREFIX} 80 old.icm"), format!("{PROFILE_PREFIX} 480 new.icm")];
        assert_eq!(parse_owned(&serde_json::to_string(&names).unwrap()).unwrap(), names);
        assert!(parse_owned(r#"["foreign.icm"]"#).is_err());
        assert!(parse_owned(&serde_json::to_string(&vec![names[0].clone(), names[0].clone()]).unwrap()).is_err());
        assert!(parse_owned(&serde_json::to_string(&vec![format!("{PROFILE_PREFIX}\\foreign.icm")]).unwrap()).is_err());
        assert!(parse_owned("{broken").is_err());
        let too_many: Vec<_> = (0..17).map(|index| format!("{PROFILE_PREFIX} {index}.icm")).collect();
        assert!(parse_owned(&serde_json::to_string(&too_many).unwrap()).is_err());
    }
}
