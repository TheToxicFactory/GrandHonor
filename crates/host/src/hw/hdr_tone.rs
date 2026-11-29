//! How ordinary (SDR) pictures look while HDR is on.
//!
//! Windows decodes SDR content with the piecewise sRGB curve when it composes the HDR desktop.
//! Most SDR content is made on gamma 2.2 screens, so dark tones come out lifted and the picture
//! looks washed out. The fix is Windows' own calibration path: a display profile with an MHC2
//! tag whose 1D LUT (in the PQ signal domain) maps "sRGB piecewise" to "gamma 2.2" below SDR
//! white. The LUT depends on the SDR white level, so the profile is rebuilt when it changes.
//! Nothing runs unless the option is on; switching it off removes the profile and gives the
//! display its previous default profile back.

use super::display;
use crate::settings;
use grandhonor_core::locale::t;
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
    ColorProfileGetDisplayUserScope, ColorProfileRemoveDisplayAssociation, ColorProfileSetDisplayDefaultAssociation,
    InstallColorProfileW, UninstallColorProfileW,
};
use windows_core::{HSTRING, PCWSTR};

const PROFILE_PREFIX: &str = "GrandHonor SDR gamma 2.2";
const LUT_SIZE: usize = 1024;
/// Undocumented but stable since Windows 10 1709: the packet Settings › HDR uses for the
/// "SDR content brightness" slider. Every write is read back with the documented getter.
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
    white_raw(&display::built_in_path()?).map(|raw| (raw * 80 + 500) / 1000)
}

pub const WHITE_MIN: u32 = 80;
pub const WHITE_MAX: u32 = 480;
pub const WHITE_STEP: u32 = 40;

pub fn set_sdr_white_nits(nits: u32) -> Result<(), String> {
    let nits = nits.clamp(WHITE_MIN, WHITE_MAX);
    let path = display::built_in_path().ok_or_else(unavailable)?;
    let request = SetSdrWhiteLevel {
        header: display::target_header::<SetSdrWhiteLevel>(&path, SET_SDR_WHITE_LEVEL),
        level: nits * 1000 / 80,
        final_value: 1,
    };
    let error = unsafe { DisplayConfigSetDeviceInfo(&request.header) };
    let confirmed = white_raw(&path).is_some_and(|raw| raw.abs_diff(request.level) <= 13);
    if error != 0 || !confirmed {
        return Err(t(
            "Windows не приняла яркость обычного изображения. Её можно изменить в параметрах HDR Windows.",
            "Windows did not accept the SDR brightness. You can change it in Windows HDR settings.",
            "Windows 未接受 SDR 亮度。可在 Windows HDR 设置中更改。",
        ).into());
    }
    if enabled() {
        rebuild(&path)?;
    }
    Ok(())
}

// ---- Switch ---------------------------------------------------------------------------------

fn unavailable() -> String {
    t("HDR недоступен на встроенном экране.", "HDR is unavailable on the built-in display.", "内置显示屏无法使用 HDR。").into()
}

pub fn set_enabled(on: bool) -> Result<(), String> {
    let path = display::built_in_path().ok_or_else(unavailable)?;
    if on {
        settings::set_hdr_gamma(true);
        if let Err(err) = rebuild(&path) {
            let _ = remove(Some(&path));
            settings::set_hdr_gamma(false);
            return Err(err);
        }
        Ok(())
    } else {
        settings::set_hdr_gamma(false);
        remove(Some(&path))
    }
}

/// Startup and display changes: rebuild only if the option is on and SDR white moved.
pub fn sync() {
    if !enabled() {
        return;
    }
    let Some(path) = display::built_in_path() else { return };
    let Some(nits) = white_raw(&path).map(|raw| (raw * 80 + 500) / 1000) else { return };
    let current = settings::hdr_gamma_profile();
    if BUILT_FOR.load(Ordering::Acquire) == nits && current.is_some() {
        return;
    }
    if current.as_deref() == Some(&profile_name(nits)) && color_dir().join(profile_name(nits)).exists() {
        BUILT_FOR.store(nits, Ordering::Release);
        return;
    }
    if let Err(err) = rebuild(&path) {
        crate::log::error(&err);
    }
}

/// Called when the user picks a Windows calibration while the option is on.
pub fn base_changed(name: &str) -> Result<(), String> {
    settings::set_hdr_gamma_base(Some(name));
    let path = display::built_in_path().ok_or_else(unavailable)?;
    BUILT_FOR.store(0, Ordering::Release);
    rebuild(&path)
}

pub fn chosen_base() -> Option<String> {
    settings::hdr_gamma_base()
}

fn profile_name(nits: u32) -> String {
    format!("{PROFILE_PREFIX} {nits}.icm")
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
    let nits = white_raw(path).map(|raw| (raw * 80 + 500) / 1000).unwrap_or(200);
    // The base is whatever Windows used before GrandHonor (a Windows HDR Calibration profile).
    if settings::hdr_gamma_base().is_none() {
        if let Some(current) = default_profile(path).filter(|name| !is_ours(name)) {
            settings::set_hdr_gamma_base(Some(&current));
        }
    }
    let base = settings::hdr_gamma_base().and_then(|name| std::fs::read(color_dir().join(file_name(&name)?)).ok());
    let bytes = build_profile(nits, base.as_deref());

    let dir = crate::known_dirs::program_data().join("GrandHonor").join("color");
    // Created once, admins/SYSTEM only; it is kept between uses.
    if !dir.is_dir() {
        crate::scheduler::create_protected_directory(&dir, true)?;
    }
    let name = profile_name(nits);
    let file = dir.join(&name);
    std::fs::write(&file, &bytes).map_err(|e| e.to_string())?;
    let scope = scope(path)?;
    let adapter = path.targetInfo.adapterId;
    let source = path.sourceInfo.id;
    unsafe {
        if !InstallColorProfileW(PCWSTR::null(), &HSTRING::from(file.as_os_str())).as_bool() {
            let _ = std::fs::remove_file(&file);
            return Err(t("Windows не установила профиль экрана.", "Windows did not install the display profile.", "Windows 未安装显示配置文件。").into());
        }
        ColorProfileAddDisplayAssociation(scope, &HSTRING::from(name.as_str()), adapter, source, true, true)
            .map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_file(&file);
    let previous = settings::hdr_gamma_profile();
    settings::set_hdr_gamma_profile(Some(&name));
    if let Some(old) = previous.filter(|old| *old != name) {
        drop_profile(scope, path, &old);
    }
    if !default_profile(path).is_some_and(|actual| file_name(&actual).is_some_and(|f| f.eq_ignore_ascii_case(&name))) {
        return Err(t("Windows не подтвердила профиль экрана.", "Windows did not confirm the display profile.", "Windows 未确认显示配置文件。").into());
    }
    BUILT_FOR.store(nits, Ordering::Release);
    Ok(())
}

fn file_name(name: &str) -> Option<String> {
    Path::new(name).file_name()?.to_str().map(str::to_string)
}

fn drop_profile(scope: windows::Win32::UI::ColorSystem::WCS_PROFILE_MANAGEMENT_SCOPE, path: &DISPLAYCONFIG_PATH_INFO, name: &str) {
    unsafe {
        let _ = ColorProfileRemoveDisplayAssociation(scope, &HSTRING::from(name), path.targetInfo.adapterId, path.sourceInfo.id, true);
        let _ = UninstallColorProfileW(PCWSTR::null(), &HSTRING::from(name), true);
    }
}

/// Removes every GrandHonor profile and restores the previous default. Used when the option
/// is switched off and on uninstall; safe to call when nothing was installed.
fn remove(path: Option<&DISPLAYCONFIG_PATH_INFO>) -> Result<(), String> {
    let _guard = LOCK.lock().map_err(|_| unavailable())?;
    BUILT_FOR.store(0, Ordering::Release);
    let base = settings::hdr_gamma_base();
    let installed = settings::hdr_gamma_profile();
    if let Some(path) = path {
        if let Ok(scope) = scope(path) {
            if let Some(name) = installed.as_deref() {
                drop_profile(scope, path, name);
            }
            if let Some(base) = base.as_deref().filter(|base| color_dir().join(file_name(base).unwrap_or_default()).exists()) {
                unsafe {
                    let _ = ColorProfileSetDisplayDefaultAssociation(
                        scope, &HSTRING::from(base), CPT_ICC, CPST_EXTENDED_DISPLAY_COLOR_MODE,
                        path.targetInfo.adapterId, path.sourceInfo.id,
                    );
                }
            }
        }
    }
    // Leftovers (a display that was not connected, a crash between steps).
    if let Ok(entries) = std::fs::read_dir(color_dir()) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str().filter(|n| is_ours(n)) {
                unsafe { let _ = UninstallColorProfileW(PCWSTR::null(), &HSTRING::from(name), true); }
            }
        }
    }
    let _ = std::fs::remove_dir_all(crate::known_dirs::program_data().join("GrandHonor").join("color"));
    settings::set_hdr_gamma_profile(None);
    settings::set_hdr_gamma_base(None);
    Ok(())
}

/// Uninstall: leave Windows exactly as it was. The user's choice stays in settings only if
/// they keep settings; the profile itself is always removed.
pub fn remove_on_uninstall() {
    let path = display::built_in_path();
    if let Err(err) = remove(path.as_ref()) {
        crate::log::error(&err);
    }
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
    let count = be_u32(profile, 128)?.min(256) as usize;
    let mut tags = Vec::with_capacity(count);
    for i in 0..count {
        let entry = 132 + i * 12;
        let sig: [u8; 4] = profile.get(entry..entry + 4)?.try_into().ok()?;
        let offset = be_u32(profile, entry + 4)? as usize;
        let size = be_u32(profile, entry + 8)? as usize;
        tags.push((sig, profile.get(offset..offset.checked_add(size)?)?.to_vec()));
    }
    Some(tags)
}

fn parse_mhc2(tag: &[u8]) -> Option<Mhc2> {
    if tag.get(..4)? != b"MHC2" {
        return None;
    }
    let size = be_u32(tag, 8)? as usize;
    if !(2..=4096).contains(&size) {
        return None;
    }
    let matrix_at = be_u32(tag, 20)? as usize;
    let mut matrix = [0.0; 12];
    for (i, value) in matrix.iter_mut().enumerate() {
        *value = s15(tag, matrix_at + i * 4)?;
    }
    let lut = |slot: usize| -> Option<Vec<f64>> {
        let at = be_u32(tag, 24 + slot * 4)? as usize;
        if tag.get(at..at + 4)? != b"sf32" {
            return None;
        }
        (0..size).map(|i| s15(tag, at + 8 + i * 4)).collect()
    };
    Some(Mhc2 { min_nits: s15(tag, 12)?, max_nits: s15(tag, 16)?, matrix, luts: [lut(0)?, lut(1)?, lut(2)?] })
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

fn xyz(values: [f64; 3]) -> Vec<u8> {
    let mut out = b"XYZ \0\0\0\0".to_vec();
    for v in values {
        put_s15(&mut out, v);
    }
    out
}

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
pub(crate) fn build_profile(white_nits: u32, base: Option<&[u8]>) -> Vec<u8> {
    let base_tags = base.and_then(read_tags).unwrap_or_default();
    let base_mhc2 = base_tags.iter().find(|(sig, _)| sig == b"MHC2").and_then(|(_, data)| parse_mhc2(data));
    let gamma = gamma_lut(f64::from(white_nits), LUT_SIZE);
    let mhc2 = match base_mhc2 {
        Some(b) => Mhc2 {
            min_nits: b.min_nits,
            max_nits: b.max_nits,
            matrix: b.matrix,
            luts: [0, 1, 2].map(|c| gamma.iter().map(|&x| sample(&b.luts[c], x)).collect()),
        },
        None => Mhc2 {
            min_nits: 0.0,
            max_nits: 600.0,
            matrix: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            luts: [gamma.clone(), gamma.clone(), gamma],
        },
    };
    let mut tags: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"desc", mluc(&format!("{PROFILE_PREFIX} ({white_nits} nits)"))),
        (*b"cprt", mluc("No copyright, generated by GrandHonor")),
    ];
    let keep = |sig: &[u8; 4]| !matches!(sig, b"desc" | b"cprt" | b"MHC2" | b"vcgt");
    if base_tags.iter().any(|(sig, _)| sig == b"rXYZ") {
        tags.extend(base_tags.iter().filter(|(sig, _)| keep(sig)).cloned());
    } else {
        let max = mhc2.max_nits;
        tags.extend([
            (*b"wtpt", xyz([0.9642, 1.0, 0.8249])),
            (*b"rXYZ", xyz([0.4361, 0.2225, 0.0139])),
            (*b"gXYZ", xyz([0.3851, 0.7169, 0.0971])),
            (*b"bXYZ", xyz([0.1431, 0.0606, 0.7141])),
            (*b"rTRC", curve_22()),
            (*b"gTRC", curve_22()),
            (*b"bTRC", curve_22()),
            (*b"lumi", xyz([0.0, max, 0.0])),
        ]);
    }
    tags.push((*b"MHC2", mhc2_tag(&mhc2)));

    let table_len = 4 + 12 * tags.len();
    let mut offset = 128 + table_len;
    let mut table = Vec::with_capacity(table_len);
    let mut data = Vec::new();
    table.extend_from_slice(&(tags.len() as u32).to_be_bytes());
    for (sig, bytes) in &tags {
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
        let profile = build_profile(240, None);
        assert_eq!(u32::from_be_bytes(profile[0..4].try_into().unwrap()) as usize, profile.len());
        let tags = read_tags(&profile).unwrap();
        let mhc2 = parse_mhc2(&tags.iter().find(|(s, _)| s == b"MHC2").unwrap().1).unwrap();
        assert_eq!(mhc2.luts[0].len(), LUT_SIZE);
        // A profile made on top of ours keeps one gamma step only once per build.
        let again = build_profile(240, Some(&profile));
        assert!(read_tags(&again).unwrap().iter().filter(|(s, _)| s == b"MHC2").count() == 1);
    }
}
