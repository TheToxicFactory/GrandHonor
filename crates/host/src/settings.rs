use grandhonor_core::protocol::{
    BacklightLevel, BatteryMode, SensorColor, TouchpadEdgeGesture, TouchpadHaptics, TrayMetric,
};
use grandhonor_core::locale::AppLanguage;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_DWORD,
    REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_core::{HSTRING, PCWSTR};

const SETTINGS_SUBKEY: &str = r"Software\GrandHonor";
const DEFAULT_BACKLIGHT_TIMEOUT: u16 = 60;

static GATE: OnceLock<Mutex<()>> = OnceLock::new();

fn gate() -> &'static Mutex<()> {
    GATE.get_or_init(|| Mutex::new(()))
}

#[derive(Clone, Debug)]
pub struct TooltipState {
    pub performance_mode_active: bool,
    pub hunter_mode_active: bool,
}

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

fn open_user_key(write: bool) -> Option<OwnedRegKey> {
    let subkey = HSTRING::from(SETTINGS_SUBKEY);
    let mut handle = HKEY::default();
    let status = unsafe {
        if write {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &subkey,
                Some(0),
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                None,
                &mut handle,
                None,
            )
        } else {
            RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, Some(0), KEY_READ, &mut handle)
        }
    };
    if status == ERROR_SUCCESS {
        Some(OwnedRegKey(handle))
    } else {
        None
    }
}

pub fn read_hkcu_string(subkey: &str, name: &str) -> Option<String> {
    let sub = HSTRING::from(subkey);
    let mut handle = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &sub, Some(0), KEY_READ, &mut handle) } != ERROR_SUCCESS {
        return None;
    }
    let key = OwnedRegKey(handle);
    read_reg_string(key.0, name)
}

pub fn read_hklm_string(subkey: &str, name: &str) -> Option<String> {
    let sub = HSTRING::from(subkey);
    let mut handle = HKEY::default();
    let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &sub, Some(0), KEY_READ, &mut handle) };
    if status != ERROR_SUCCESS {
        return None;
    }
    let key = OwnedRegKey(handle);
    read_reg_string(key.0, name)
}

/// Writes a string value under an existing HKLM key (the elevated host only).
pub fn write_hklm_string(subkey: &str, name: &str, value: &str) -> bool {
    let sub = HSTRING::from(subkey);
    let mut handle = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &sub, Some(0), windows::Win32::System::Registry::KEY_SET_VALUE, &mut handle) } != ERROR_SUCCESS {
        return false;
    }
    let key = OwnedRegKey(handle);
    let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
    let status = unsafe { RegSetValueExW(key.0, &HSTRING::from(name), Some(0), REG_SZ, Some(bytes)) };
    status == ERROR_SUCCESS
}

pub fn read_hklm_dword(subkey: &str, name: &str) -> Option<u32> {
    let sub = HSTRING::from(subkey);
    let mut handle = HKEY::default();
    let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &sub, Some(0), KEY_READ, &mut handle) };
    if status != ERROR_SUCCESS {
        return None;
    }
    let key = OwnedRegKey(handle);
    read_reg_dword(key.0, name)
}

/// One stored setting, as kept in `HKCU\Software\GrandHonor`.
#[derive(Clone, Debug, PartialEq)]
pub enum StoredValue {
    Dword(u32),
    Text(String),
}

/// Runtime state, not user choices: never exported or imported.
const RUNTIME_VALUES: [&str; 29] = [
    // Firmware and tray state, not the user's choice: never exported or imported.
    "SmartChargeHolding",
    "BatteryProtectionMode",
    "TrayIconPromoted",
    "CpuProfileOriginal",
    "ProfileWriteTick",
    "AppProfileSaved",
    "AppProfileState",
    "NightModeSavedAc",
    "FullChargeOnce",
    "BatteryWear",
    "NightModeSavedDc",
    "PerformanceModeActive",
    "HunterModeActive",
    "CpuCapOriginalAc",
    "CpuCapOriginalDc",
    "SensorSnapshot",
    "HdrGammaProfile",
    "HdrGammaBase",
    "ProfileTimeoutOwner",
    "ProfileScreenOwner",
    "ProfileHdrOwner",
    "SaverKeyboardOwner",
    "SaverWifiMimoOwner",
    "SaverWifiUapsdOwner",
    "SaverBluetoothOwner",
    // A hand-picked screen-off time lives in the active Windows scheme; the mark only says
    // that the preset must leave it alone. Carrying the mark to another machine would block
    // the preset there for a time Windows never received.
    "ScreenTimeoutManualAc",
    "ScreenTimeoutManualDc",
    // The Windows power mode was put back to Balanced once; the mark keeps a later choice.
    "WindowsPowerModeRestored",
    // NPU upscaling is off until the user turns it on; the mark says a stored bit was cleared
    // once, so a switch turned on later is never touched again.
    "BrowserVsrNpuDefaultCleared",
];

pub fn is_user_setting(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
        && !name.starts_with('.')
        && !RUNTIME_VALUES.iter().any(|key| key.eq_ignore_ascii_case(name))
}

/// Every user setting currently stored (runtime state excluded), sorted by name.
pub fn all_user_settings() -> Vec<(String, StoredValue)> {
    store::all().into_iter().filter(|(n, _)| is_user_setting(n)).collect()
}

/// Windows 11 puts every new tray icon into the hidden overflow (^), so GrandHonor looked
/// "closed" after its panel closed. Once — only while the user has never decided for this
/// icon (`IsPromoted` absent in `HKCU\Control Panel\NotifyIconSettings\<id>`) — show it on
/// the taskbar. Returns true when the entry was found (promoted now or decided by the user).
pub fn promote_tray_icon_once(exe: &std::path::Path) -> bool {
    use windows::Win32::System::Registry::RegEnumKeyExW;
    if read_u32("TrayIconPromoted") == Some(1) {
        return true;
    }
    let root = HSTRING::from(r"Control Panel\NotifyIconSettings");
    let mut handle = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &root, Some(0), KEY_READ, &mut handle) } != ERROR_SUCCESS {
        return false;
    }
    let root_key = OwnedRegKey(handle);
    // Explorer stores Program Files paths with the FOLDERID_ProgramFilesX64 GUID.
    let program_files = crate::known_dirs::program_files().to_string_lossy().into_owned();
    let expand = |p: &str| p.replacen("{6D809377-6AF0-444B-8957-A3773F02200E}", &program_files, 1);
    let ours = exe.to_string_lossy().to_lowercase();
    let mut found = false;
    for index in 0..512u32 {
        let mut buf = [0u16; 128];
        let mut len = buf.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(root_key.0, index, Some(windows_core::PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None)
        };
        if status != ERROR_SUCCESS {
            break;
        }
        let sub = HSTRING::from(format!(r"Control Panel\NotifyIconSettings\{}", String::from_utf16_lossy(&buf[..len as usize])));
        let mut icon = HKEY::default();
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &sub, Some(0), KEY_READ | KEY_WRITE, &mut icon) } != ERROR_SUCCESS {
            continue;
        }
        let icon = OwnedRegKey(icon);
        let Some(path) = read_reg_string(icon.0, "ExecutablePath") else { continue };
        if expand(&path).to_lowercase() != ours {
            continue;
        }
        found = true;
        if read_reg_dword(icon.0, "IsPromoted").is_none() {
            let _ = write_reg_dword(icon.0, "IsPromoted", 1);
            crate::log::info("Tray icon shown on the taskbar (first run)");
        }
    }
    if found {
        write_u32("TrayIconPromoted", Some(1));
    }
    found
}

/// Smart charging (see `hw/smart_charge.rs`), default off.
pub fn smart_charge_enabled() -> bool {
    read_u32("SmartCharge") == Some(1)
}

pub fn set_smart_charge_enabled(enabled: bool) -> Result<(), String> {
    store::try_set("SmartCharge", Some(StoredValue::Dword(u32::from(enabled))))
}

/// True while smart charging holds the battery at 70–90 % on a long charger session.
pub fn smart_charge_holding() -> bool {
    read_u32("SmartChargeHolding") == Some(1)
}

pub fn save_smart_hold(holding: bool, mode: BatteryMode) -> Result<(), String> {
    store::try_batch(&[
        ("SmartChargeHolding", holding.then_some(StoredValue::Dword(1))),
        ("BatteryProtectionMode", Some(StoredValue::Text(mode.as_str().to_owned()))),
    ])
}

/// Display → Eye comfort mode (see `hw/display_filter.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayFilter {
    Off,
    EyeComfort,
    Ebook,
    Comfort,
}

impl DisplayFilter {
    pub fn code(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::EyeComfort => "eye",
            Self::Ebook => "ebook",
            Self::Comfort => "comfort",
        }
    }
}

pub fn display_filter() -> DisplayFilter {
    match read_str("DisplayFilter").as_deref() {
        Some("eye") => DisplayFilter::EyeComfort,
        Some("ebook") => DisplayFilter::Ebook,
        Some("comfort") => DisplayFilter::Comfort,
        _ => DisplayFilter::Off,
    }
}

pub fn hdr_policy() -> u32 {
    read_u32("HdrPolicy").unwrap_or(0)
}

pub fn set_hdr_policy(policy: u32) {
    write_u32("HdrPolicy", Some(policy));
}

/// Sensors show memory in use in gigabytes instead of percent.
pub fn ram_in_gigabytes() -> bool {
    read_u32("RamInGigabytes") == Some(1)
}

pub fn set_ram_in_gigabytes(on: bool) {
    write_u32("RamInGigabytes", on.then_some(1));
}

pub fn hdr_gamma() -> bool {
    read_u32("HdrGamma") == Some(1)
}

pub fn set_hdr_gamma(on: bool) {
    write_u32("HdrGamma", on.then_some(1));
}

/// File name of the display profile GrandHonor installed for SDR gamma 2.2.
pub fn hdr_gamma_profile() -> Option<String> {
    read_str("HdrGammaProfile")
}

pub fn set_hdr_gamma_profile(name: Option<&str>) {
    write_str("HdrGammaProfile", name);
}

/// The display's default HDR profile before GrandHonor's, restored when the option is off.
pub fn hdr_gamma_base() -> Option<String> {
    read_str("HdrGammaBase")
}

pub fn set_hdr_gamma_base(name: Option<&str>) {
    write_str("HdrGammaBase", name);
}

pub fn hdr_programs() -> Vec<String> {
    read_str("HdrPrograms").and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

pub fn set_hdr_programs(programs: &[String]) -> bool {
    let Ok(text) = serde_json::to_string(programs) else { return false };
    if text.len() > 256 {
        return false;
    }
    write_str("HdrPrograms", Some(&text));
    hdr_programs() == programs
}

pub fn tray_metrics() -> u32 {
    read_u32("TrayMetrics").unwrap_or(0) & TrayMetric::MASK
}

fn tray_metric_color_key(metric: TrayMetric) -> &'static str {
    match metric {
        TrayMetric::CpuTemperature => "TrayMetricColor.Cpu",
        TrayMetric::BatteryTemperature => "TrayMetricColor.Battery",
        TrayMetric::Fan1 => "TrayMetricColor.Fans",
        TrayMetric::Fan2 => "TrayMetricColor.Fan2",
        TrayMetric::CpuPower => "TrayMetricColor.Watts",
        TrayMetric::CpuLoad => "TrayMetricColor.CpuLoad",
        TrayMetric::GpuLoad => "TrayMetricColor.GpuLoad",
        TrayMetric::RamLoad => "TrayMetricColor.RamLoad",
    }
}

pub fn tray_metric_color(metric: TrayMetric) -> SensorColor {
    read_u32(tray_metric_color_key(metric))
        .and_then(|code| SensorColor::ALL.into_iter().find(|color| *color as u32 == code))
        .unwrap_or_else(|| metric.default_color())
}

pub fn set_tray_metric_color(metric: TrayMetric, color: SensorColor) -> bool {
    store::set(tray_metric_color_key(metric), Some(StoredValue::Dword(color as u32)))
}

pub fn media_seek_enabled() -> bool {
    read_u32("MediaSeekGestures") == Some(1)
}

pub fn set_media_seek_enabled(enabled: bool) {
    write_u32("MediaSeekGestures", Some(u32::from(enabled)));
}

/// Browser video options as bits: 1 on, 2 badge, 4 details on the badge, 8 compare,
/// 16 NPU upscaling, 32 Intel AI upscaling off, 64 frame generation off, 128|256 sharpening
/// (0 medium, 1 off, 2 light, 3 strong), 512 frame generation up to 120 instead of 60. The
/// browser extension reads the same key through GrandHonor's native messaging host.
/// NPU upscaling (16) is off until the user turns it on: it costs 13–15 W and is experimental
/// (owner's decision, 2026-12-11).
pub const BROWSER_VSR_DEFAULT: u32 = 1 | 2 | 4 | 32;

pub fn browser_vsr() -> u32 {
    read_u32("BrowserVsr").unwrap_or(BROWSER_VSR_DEFAULT)
}

/// Replaces the bits in `mask` with `value` (for choices that span several bits).
pub fn set_browser_vsr_bits(mask: u32, value: u32) {
    if let Err(error) = try_browser_vsr_bits(mask, value) {
        crate::menu_builder::post_panel_error(&error);
    }
}

pub fn hdr_shadows() -> u32 {
    read_u32("BrowserHdrShadows").unwrap_or(0)
}

pub fn hdr_highlights() -> u32 {
    read_u32("BrowserHdrHighlights").unwrap_or(0)
}

pub fn reset_video_hdr() {
    if let Err(error) = store::try_batch(&[
        ("BrowserVsr", Some(StoredValue::Dword(browser_vsr() & 4095))),
        ("BrowserHdrShadows", None),
        ("BrowserHdrHighlights", None),
    ]) {
        crate::menu_builder::post_panel_error(&error);
    }
}

pub fn try_browser_vsr_bits(mask: u32, value: u32) -> Result<(), String> {
    if mask == 0 && (33..=53).contains(&value) {
        return store::try_set("BrowserHdrHighlights", Some(StoredValue::Dword(value - 32)));
    }
    if mask == 0 {
        return store::try_set("BrowserHdrShadows", Some(StoredValue::Dword(value)));
    }
    let updated = (browser_vsr() & !mask) | (value & mask);
    store::try_set("BrowserVsr", Some(StoredValue::Dword(updated)))
}

pub fn toggle_browser_vsr(bit: u32) {
    write_u32("BrowserVsr", Some(browser_vsr() ^ bit));
}

/// NPU upscaling is off until the user turns it on. The bit is cleared once from a stored value
/// (an earlier choice, or a build that shipped no model); a switch turned on later stays.
pub fn apply_browser_vsr_npu_default() {
    if read_u32("BrowserVsrNpuDefaultCleared") == Some(1) {
        return;
    }
    if let Some(bits) = read_u32("BrowserVsr") {
        if bits & 16 != 0 {
            write_u32("BrowserVsr", Some(bits & !16));
        }
    }
    write_u32("BrowserVsrNpuDefaultCleared", Some(1));
}

/// Writes a string value under HKCU, creating the key.
pub fn create_hkcu_string(subkey: &str, value: &str) -> Result<(), WIN32_ERROR> {
    let sub = HSTRING::from(subkey);
    let mut handle = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(HKEY_CURRENT_USER, &sub, Some(0), None, REG_OPTION_NON_VOLATILE, KEY_READ | KEY_WRITE, None, &mut handle, None)
    };
    if status != ERROR_SUCCESS {
        return Err(status);
    }
    let key = OwnedRegKey(handle);
    write_reg_string(key.0, "", value)
}

pub fn automatic_update_checks() -> bool {
    read_u32("AutomaticUpdateChecks").unwrap_or(1) != 0
}

pub fn set_automatic_update_checks(enabled: bool) {
    write_u32("AutomaticUpdateChecks", Some(u32::from(enabled)));
}

pub fn toggle_tray_metric(metric: TrayMetric) -> bool {
    store::set("TrayMetrics", Some(StoredValue::Dword(tray_metrics() ^ metric.bit())))
}

pub fn monochrome_tray() -> bool {
    read_u32("MonochromeTray") == Some(1)
}

pub fn tray_brightness_enabled() -> bool {
    read_u32("TrayBrightness").is_none_or(|value| value == 1)
}

pub fn set_tray_brightness_enabled(enabled: bool) -> bool {
    store::set("TrayBrightness", Some(StoredValue::Dword(u32::from(enabled))))
}

pub fn tray_brightness_middle_action() -> u32 {
    read_u32("TrayBrightnessMiddleAction").filter(|value| *value <= 2).unwrap_or(0)
}

pub fn set_tray_brightness_middle_action(action: u32) -> bool {
    action <= 2 && store::set("TrayBrightnessMiddleAction", Some(StoredValue::Dword(action)))
}

pub fn set_monochrome_tray(enabled: bool) {
    write_u32("MonochromeTray", Some(u32::from(enabled)));
}

pub fn set_display_filter(value: DisplayFilter) {
    write_str("DisplayFilter", Some(value.code()));
}

/// Display → Colour profile (see `hw/display_filter.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorProfile {
    Native,
    Srgb,
    DisplayP3,
}

pub fn color_profile() -> ColorProfile {
    match read_str("ColorProfile").as_deref() {
        Some("srgb") => ColorProfile::Srgb,
        Some("p3") => ColorProfile::DisplayP3,
        _ => ColorProfile::Native,
    }
}

pub fn set_color_profile(value: ColorProfile) {
    write_str("ColorProfile", Some(match value {
        ColorProfile::Native => "native",
        ColorProfile::Srgb => "srgb",
        ColorProfile::DisplayP3 => "p3",
    }));
}

/// How warm Eye comfort is, 1 (barely) to 10 (warmest). Earlier versions stored three levels.
pub const WARMTH_MAX: u32 = 10;

pub fn eye_warmth() -> u32 {
    if let Some(v) = read_u32("EyeComfortWarmth") {
        return v.clamp(1, WARMTH_MAX);
    }
    match read_str("EyeComfortLevel").as_deref() {
        Some("light") => 3,
        Some("strong") => 8,
        _ => 5,
    }
}

pub fn set_eye_warmth(value: u32) {
    write_u32("EyeComfortWarmth", Some(value.clamp(1, WARMTH_MAX)));
}

/// Display → Contrast curve: 0 off (default), 1 light, 2 medium, 3 strong.
pub fn display_contrast() -> u32 {
    read_u32("DisplayContrast").unwrap_or(0).min(crate::hw::display_tune::CONTRAST_LEVELS)
}

pub fn set_display_contrast(level: u32) {
    write_u32("DisplayContrast", Some(level));
}

/// Display → Eye break reminder interval in minutes; 0 = off (default).
pub fn break_reminder_minutes() -> u32 {
    read_u32("BreakReminder").unwrap_or(0)
}

pub fn set_break_reminder_minutes(minutes: u32) {
    write_u32("BreakReminder", Some(minutes));
}

/// Battery notices: charge limit reached, low battery, charge lost asleep (default on).
pub fn charge_notices_enabled() -> bool {
    read_u32("ChargeNotices") != Some(0)
}

pub fn set_charge_notices_enabled(enabled: bool) {
    write_u32("ChargeNotices", Some(u32::from(enabled)));
}

/// True while "Charge to 100 % once" has lifted the limit (`hw/battery_alerts.rs`).
pub fn full_charge_once() -> bool {
    matches!(read_u32("FullChargeOnce"), Some(1 | 2))
}

pub fn full_charge_restoring() -> bool { read_u32("FullChargeOnce") == Some(2) }

pub fn mark_full_charge_restoring() -> Result<(), String> { store::try_set("FullChargeOnce", Some(StoredValue::Dword(2))) }

pub fn save_one_off_charge() -> Result<(), String> {
    store::try_batch(&[
        ("FullChargeOnce", Some(StoredValue::Dword(1))),
        ("BatteryProtectionMode", Some(StoredValue::Text(BatteryMode::Disabled.as_str().to_owned()))),
    ])
}

/// Monthly full-charge capacity, "yyyymm=mWh,..." (`hw/battery_alerts.rs`).
pub fn battery_wear() -> Option<String> {
    read_str("BatteryWear")
}

pub fn set_battery_wear(value: Option<&str>) {
    write_str("BatteryWear", value);
}

/// Power → Quiet nights: Efficiency mode between two hours (`hw/night_mode.rs`).
pub fn night_mode_enabled() -> bool {
    read_u32("NightMode") == Some(1)
}

pub fn set_night_mode_enabled(enabled: bool) {
    write_u32("NightMode", Some(u32::from(enabled)));
}

pub fn night_mode_hours() -> (u32, u32) {
    (read_u32("NightModeFrom").unwrap_or(23).min(23), read_u32("NightModeTo").unwrap_or(7).min(23))
}

pub fn set_night_mode_hours(from: u32, to: u32) {
    write_u32("NightModeFrom", Some(from.min(23)));
    write_u32("NightModeTo", Some(to.min(23)));
}

/// The Windows power mode an earlier version saved for a quiet night, per power source
/// ("Ac"/"Dc"). Only read now, as a sign that GrandHonor used to switch that mode.
pub fn night_mode_saved(source: &str) -> Option<u32> {
    read_u32(&format!("NightModeSaved{source}"))
}

/// What a remappable key does (`hotkeys.rs`): "Copilot" or "Yoyo" → action code.
pub fn key_action(key: &str) -> Option<String> {
    read_str(&format!("KeyAction{key}"))
}

pub fn set_key_action(key: &str, action: Option<&str>) {
    write_str(&format!("KeyAction{key}"), action);
}

/// The program a key starts when its action is "app".
pub fn key_app(key: &str) -> Option<String> {
    read_str(&format!("KeyApp{key}"))
}

pub fn set_key_app(key: &str, path: Option<&str>) {
    write_str(&format!("KeyApp{key}"), path);
}

/// What an app profile will restore ("mode,rate"); runtime state, survives a crash.
pub fn app_profile_saved() -> Option<String> {
    read_str("AppProfileSaved")
}

pub fn set_app_profile_saved(value: Option<&str>) {
    write_str("AppProfileSaved", value);
}

/// Source and exact applied state for recovering a running app's temporary changes.
pub fn app_profile_state() -> Option<String> {
    read_str("AppProfileState")
}

pub fn set_app_profile_state(value: Option<&str>) {
    write_str("AppProfileState", value);
}

/// Per-app profiles: program file names, "game.exe|other.exe" (`hw/app_profiles.rs`).
pub fn app_profiles() -> Vec<String> {
    read_str("AppProfiles")
        .map(|s| s.split('|').map(str::trim).filter(|n| !n.is_empty()).map(str::to_ascii_lowercase).collect())
        .unwrap_or_default()
}

pub fn set_app_profiles(names: &[String]) {
    let text = names.join("|");
    write_str("AppProfiles", (!text.is_empty()).then_some(text.as_str()));
}

/// On-screen notices for Fn keys and firmware events (default on).
pub fn osd_enabled() -> bool {
    read_u32("OsdEnabled") != Some(0)
}

pub fn set_osd_enabled(enabled: bool) {
    write_u32("OsdEnabled", Some(u32::from(enabled)));
}

/// Whether the panel reopens on the tab and scroll position it was closed on (default off).
pub fn panel_state_restore() -> bool {
    read_u32("PanelStateRestore") == Some(1)
}

pub fn set_panel_state_restore(enabled: bool) {
    write_u32("PanelStateRestore", Some(u32::from(enabled)));
}

/// Like `write_hklm_dword`, but creates the key first when it is missing.
pub fn create_hklm_dword(subkey: &str, name: &str, value: u32) -> Result<(), WIN32_ERROR> {
    let sub = HSTRING::from(subkey);
    let mut handle = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            &sub,
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut handle,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status);
    }
    let key = OwnedRegKey(handle);
    write_reg_dword(key.0, name, value)
}

fn read_reg_string(key: HKEY, name: &str) -> Option<String> {
    let value_name = HSTRING::from(name);
    let mut ty = REG_VALUE_TYPE::default();
    let mut bytes = 0u32;
    let status = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS || ty != REG_SZ || bytes < 2 {
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    let status = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn read_reg_dword(key: HKEY, name: &str) -> Option<u32> {
    let value_name = HSTRING::from(name);
    let mut ty = REG_VALUE_TYPE::default();
    let mut val = 0u32;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut ty),
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut bytes),
        )
    };
    if status == ERROR_SUCCESS && ty == REG_DWORD {
        Some(val)
    } else {
        None
    }
}

fn write_reg_string(key: HKEY, name: &str, value: &str) -> Result<(), WIN32_ERROR> {
    let value_name = HSTRING::from(name);
    let mut wide: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let bytes = unsafe {
        std::slice::from_raw_parts(wide.as_mut_ptr() as *const u8, wide.len() * 2)
    };
    let status = unsafe { RegSetValueExW(key, &value_name, Some(0), REG_SZ, Some(bytes)) };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(status)
    }
}

fn write_reg_dword(key: HKEY, name: &str, value: u32) -> Result<(), WIN32_ERROR> {
    let value_name = HSTRING::from(name);
    let bytes = value.to_le_bytes();
    let status = unsafe { RegSetValueExW(key, &value_name, Some(0), REG_DWORD, Some(&bytes)) };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(status)
    }
}

fn delete_reg_value(key: HKEY, name: &str) {
    let value_name = HSTRING::from(name);
    let status = unsafe { RegDeleteValueW(key, &value_name) };
    if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
        crate::log::error(&format!("RegDeleteValueW({name}) failed: {:?}", status));
    }
}

fn read_str(name: &str) -> Option<String> {
    match store::get(name)? {
        StoredValue::Text(s) => Some(s),
        StoredValue::Dword(_) => None,
    }
}

// Writes are skipped when the stored value already matches, so repeated sensor samples
// and state refreshes cause no disk writes.
fn write_str(name: &str, value: Option<&str>) {
    store::set(name, value.map(|v| StoredValue::Text(v.to_string())));
}

fn read_u32(name: &str) -> Option<u32> {
    match store::get(name)? {
        StoredValue::Dword(v) => Some(v),
        StoredValue::Text(_) => None,
    }
}

fn write_u32(name: &str, value: Option<u32>) {
    store::set(name, value.map(StoredValue::Dword));
}

/// Mirrors one value into `HKCU\Software\GrandHonor`, so earlier GrandHonor versions (which
/// read the registry) see the same settings after a rollback.
fn mirror_to_registry(name: &str, value: Option<&StoredValue>) {
    let Ok(_g) = gate().lock() else { return };
    let Some(key) = open_user_key(true) else { return };
    match value {
        Some(StoredValue::Dword(v)) => {
            if read_reg_dword(key.0, name) != Some(*v) {
                let _ = write_reg_dword(key.0, name, *v);
            }
        }
        Some(StoredValue::Text(s)) => {
            if read_reg_string(key.0, name).as_deref() != Some(s.as_str()) {
                let _ = write_reg_string(key.0, name, s);
            }
        }
        None => delete_reg_value(key.0, name),
    }
}

/// Every value in the registry key (user choices and runtime state), for the one-time move
/// into the settings file.
fn registry_values() -> Vec<(String, StoredValue)> {
    use windows::Win32::System::Registry::RegEnumValueW;
    let Ok(_g) = gate().lock() else { return Vec::new() };
    let Some(key) = open_user_key(false) else { return Vec::new() };
    let mut out = Vec::new();
    for index in 0..1024u32 {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let status = unsafe {
            RegEnumValueW(key.0, index, Some(windows_core::PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None)
        };
        if status != ERROR_SUCCESS {
            break;
        }
        let name = String::from_utf16_lossy(&buf[..len as usize]);
        if name == "SensorSnapshot" {
            continue;
        }
        if let Some(v) = read_reg_dword(key.0, &name) {
            out.push((name, StoredValue::Dword(v)));
        } else if let Some(s) = read_reg_string(key.0, &name) {
            out.push((name, StoredValue::Text(s)));
        }
    }
    out
}

/// The settings file: `%APPDATA%\GrandHonor\settings.json`, the one place every GrandHonor
/// version reads and writes. Same JSON format as an export. Writes are atomic (temp file +
/// rename) under a cross-process mutex; readers reload only when the file changed.
pub mod store {
    use super::StoredValue;
    use serde_json::{Map, Value, json};
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use std::time::SystemTime;

    pub const FORMAT: &str = "GrandHonor settings";

    struct Cache {
        stamp: Option<(SystemTime, u64)>,
        values: BTreeMap<String, StoredValue>,
    }

    static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

    pub fn path() -> PathBuf {
        crate::known_dirs::roaming_app_data()
            .join("GrandHonor")
            .join("settings.json")
    }

    fn stamp() -> Option<(SystemTime, u64)> {
        let meta = std::fs::metadata(path()).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }

    /// Serializes writers across GrandHonor processes (tray host, CLI helpers).
    struct ProcessLock(isize);
    impl Drop for ProcessLock {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe { ReleaseMutex(self.0) };
            }
        }
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(attrs: *const std::ffi::c_void, owner: i32, name: *const u16) -> isize;
        fn WaitForSingleObject(handle: isize, ms: u32) -> u32;
        fn ReleaseMutex(handle: isize) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    fn process_lock(timeout: u32) -> Option<ProcessLock> {
        static HANDLE: OnceLock<isize> = OnceLock::new();
        let h = *HANDLE.get().unwrap_or(&0);
        let h = if h == 0 {
            let name: Vec<u16> = "Local\\GrandHonor.Settings\0".encode_utf16().collect();
            let new = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            if new == 0 { return None; }
            if let Err(extra) = HANDLE.set(new) { unsafe { CloseHandle(extra); } }
            *HANDLE.get()?
        } else { h };
        (h != 0 && matches!(unsafe { WaitForSingleObject(h, timeout) }, 0 | 0x80)).then(|| ProcessLock(h))
    }

    pub fn parse(text: &str) -> Option<BTreeMap<String, StoredValue>> {
        let root: Value = serde_json::from_str(text).ok()?;
        if root["format"].as_str() != Some(FORMAT) {
            return None;
        }
        let map = root["settings"].as_object()?;
        map.iter()
                .map(|(k, v)| match v {
                    Value::Number(n) => n.as_u64().filter(|&n| n <= u32::MAX as u64).map(|n| (k.clone(), StoredValue::Dword(n as u32))),
                    Value::String(s) => Some((k.clone(), StoredValue::Text(s.clone()))),
                    _ => None,
                })
                .collect()
    }

    pub fn render(values: &BTreeMap<String, StoredValue>) -> String {
        let mut map = Map::new();
        for (k, v) in values {
            map.insert(k.clone(), match v {
                StoredValue::Dword(n) => json!(n),
                StoredValue::Text(s) => json!(s),
            });
        }
        serde_json::to_string_pretty(&json!({ "format": FORMAT, "version": env!("CARGO_PKG_VERSION"), "settings": map }))
            .unwrap_or_default()
    }

    fn write_file(values: &BTreeMap<String, StoredValue>) -> Result<(), String> {
        // The host is elevated and this folder is the user's: never write through a link.
        let text = render(values);
        if text.len() > grandhonor_core::SETTINGS_LIMIT {
            return Err(grandhonor_core::locale::t("Слишком большой файл настроек.", "Settings file is too large.", "设置文件过大。").to_owned());
        }
        crate::safe_fs::write_atomic(&path(), text.as_bytes())
    }

    // Only absence permits legacy migration. A failed read must never become
    // the base for a full-file replacement, including during import.
    fn read_existing(file: &std::path::Path) -> Result<Option<BTreeMap<String, StoredValue>>, String> {
        let failure = || grandhonor_core::locale::t(
            "Не удалось прочитать настройки. Файл оставлен без изменений.",
            "Could not read settings. The file was left unchanged.",
            "无法读取设置。文件未更改。").to_owned();
        match grandhonor_core::read_settings(file) {
            Ok(text) => parse(&text).map(Some).ok_or_else(failure),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(failure()),
        }
    }

    fn load() -> Result<BTreeMap<String, StoredValue>, String> {
        let file = path();
        if let Some(values) = read_existing(&file)? { return Ok(values); }
        let _guard = process_lock(0).ok_or_else(|| grandhonor_core::locale::t(
            "Файл настроек занят.", "Settings file is busy.", "设置文件正忙。").to_owned())?;
        if let Some(values) = read_existing(&file)? { return Ok(values); }
        let values = super::registry_values().into_iter().collect();
        write_file(&values)?;
        Ok(values)
    }

    #[test]
    fn settings_file_missing_locked_corrupt_and_recovered() {
        use std::os::windows::fs::OpenOptionsExt;
        let file = std::env::temp_dir().join(format!("gh-settings-{}.json", grandhonor_core::protocol::now_dotnet_ticks()));
        assert_eq!(read_existing(&file), Ok(None));
        std::fs::write(&file, "{").unwrap();
        assert!(read_existing(&file).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{");
        let text = render(&BTreeMap::new());
        std::fs::write(&file, &text).unwrap();
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        assert!(read_existing(&file).is_err());
        drop(lock);
        assert_eq!(read_existing(&file), Ok(Some(BTreeMap::new())));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        std::fs::write(&file, vec![b' '; grandhonor_core::SETTINGS_LIMIT + 1]).unwrap();
        assert!(grandhonor_core::read_settings(&file).is_err());
        std::fs::remove_file(file).unwrap();
    }

    fn with_cache<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
        let mut slot = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let now = stamp();
        let stale = match slot.as_ref() {
            Some(cache) => cache.stamp != now || now.is_none(),
            None => true,
        };
        if stale {
            match load() {
                Ok(values) => *slot = Some(Cache { stamp: now, values }),
                Err(_) if slot.is_none() => *slot = Some(Cache { stamp: None, values: BTreeMap::new() }),
                Err(_) => {} // Preserve the last good snapshot and retry on the next read.
            }
        }
        f(slot.as_mut().expect("cache filled"))
    }

    pub fn get(name: &str) -> Option<StoredValue> {
        with_cache(|c| c.values.get(name).cloned())
    }

    pub fn all() -> Vec<(String, StoredValue)> {
        with_cache(|c| c.values.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
    }

    pub fn profile_values() -> BTreeMap<String, u32> {
        with_cache(|c| c.values.iter().filter_map(|(name, value)| {
            if let StoredValue::Dword(v) = value && name.starts_with("Profile.") { Some((name.clone(), *v)) } else { None }
        }).collect())
    }

    /// Sets (Some) or removes (None) a value. No write when nothing changes.
    pub fn set(name: &str, value: Option<StoredValue>) -> bool {
        try_set(name, value).is_ok()
    }

    pub fn try_set(name: &str, value: Option<StoredValue>) -> Result<(), String> {
        try_batch(&[(name, value)])
    }

    pub fn try_batch(changes: &[(&str, Option<StoredValue>)]) -> Result<(), String> {
        let _lock = process_lock(3_000).ok_or_else(|| grandhonor_core::locale::t(
            "Файл настроек занят. Повторите выбор.", "The settings file is busy. Try again.", "设置文件正忙，请重试。").to_owned())?;
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let mut values = load()?;
        if changes.iter().all(|(name, value)| values.get(*name) == value.as_ref()) { return Ok(()); }
        for &(name, ref value) in changes {
            match value {
                Some(v) => { values.insert(name.to_owned(), v.clone()); }
                None => { values.remove(name); }
            }
        }
        write_file(&values)?;
        *cache = Some(Cache { stamp: stamp(), values });
        for (name, value) in changes { super::mirror_to_registry(name, value.as_ref()); }
        Ok(())
    }

    /// Export only a fresh, complete snapshot, never cached fallback values.
    pub fn export_snapshot() -> Result<Vec<(String, StoredValue)>, String> {
        let values = read_existing(&path())?.unwrap_or_default();
        Ok(values.into_iter().filter(|(name, _)| super::is_user_setting(name)).collect())
    }

    pub fn import(incoming: &[(String, StoredValue)], backup: &std::path::Path) -> Result<(), String> {
        let _lock = process_lock(3_000).ok_or_else(|| "Could not lock the settings file".to_owned())?;
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let mut values = load()?;
        let original: Vec<_> = values.iter().filter(|(name, _)| super::is_user_setting(name))
            .map(|(name, value)| (name.clone(), value.clone())).collect();
        if !original.is_empty() {
            let text = crate::settings_transfer::encode(original)?;
            crate::safe_fs::write_atomic(backup, text.as_bytes())?;
        }
        values.extend(incoming.iter().cloned());
        write_file(&values)?;
        *cache = Some(Cache { stamp: stamp(), values });
        for (name, value) in incoming { super::mirror_to_registry(name, Some(value)); }
        Ok(())
    }
}

pub fn notifications_enabled() -> bool {
    read_u32("NotificationsEnabled") != Some(0)
}

pub fn set_notifications_enabled(enabled: bool) {
    write_u32("NotificationsEnabled", Some(if enabled { 1 } else { 0 }));
}

/// Deletes the CPU power limits of earlier versions (the feature was removed).
pub fn clear_cpu_limits() {
    for mode in ["Efficiency", "Balanced", "Performance"] {
        write_u32(&format!("CpuLimit{mode}"), None);
    }
}

/// The scheme's own "maximum processor state" before GrandHonor capped it, per power source
/// ("Ac"/"Dc"), kept so it can be restored after a limit is removed, on quit or after a crash.
pub fn cpu_cap_original(source: &str) -> Option<u32> {
    read_u32(&format!("CpuCapOriginal{source}"))
}

pub fn set_cpu_cap_original(source: &str, value: Option<u32>) {
    write_u32(&format!("CpuCapOriginal{source}"), value);
}

/// The active scheme's own processor values before a profile changed them (runtime state).
pub fn cpu_profile_original() -> Option<String> {
    read_str("CpuProfileOriginal")
}

pub fn set_cpu_profile_original(value: Option<&str>) -> bool {
    store::set("CpuProfileOriginal", value.map(|v| StoredValue::Text(v.into())))
}

/// A single setting activates linked profiles and stores both source selections.
pub fn linked_power_profiles() -> Option<String> {
    read_str("LinkedPowerProfiles")
}

pub fn set_linked_power_profiles(value: &str) -> Result<(), String> {
    store::try_set("LinkedPowerProfiles", Some(StoredValue::Text(value.into())))
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct DisplayValue {
    pub original: u32,
    pub applied: u32,
    pub pending: Option<u32>,
}

#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ScreenOwnership {
    pub monitor: String,
    pub rate: Option<DisplayValue>,
    pub brightness: Option<DisplayValue>,
    #[serde(default)]
    pub brightness_source: Option<(String, bool)>,
}

pub(crate) fn has_display_owner() -> bool {
    ["ProfileScreenOwner", "ProfileHdrOwner", "ProfileTimeoutOwner"].iter().any(|key| store::get(key).is_some())
}

pub(crate) fn profile_timeout_owner() -> Option<crate::hw::display_policy::TimeoutOwner> {
    let (scheme, ac, original, applied): (String, bool, u32, u32) =
        serde_json::from_str(&read_str("ProfileTimeoutOwner")?).ok()?;
    Some(crate::hw::display_policy::TimeoutOwner { scheme: u128::from_str_radix(&scheme, 16).ok()?, ac, original, applied })
}

pub(crate) fn save_profile_timeout_owner(value: Option<crate::hw::display_policy::TimeoutOwner>) -> Result<(), String> {
    let stored = value.map(|saved| {
        serde_json::to_string(&(format!("{:032x}", saved.scheme), saved.ac, saved.original, saved.applied)).map(StoredValue::Text)
    }).transpose().map_err(|e| e.to_string())?;
    store::try_set("ProfileTimeoutOwner", stored)
}

pub(crate) fn screen_owner() -> ScreenOwnership {
    read_str("ProfileScreenOwner").and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

pub(crate) fn save_screen_owner(owner: &ScreenOwnership) -> Result<(), String> {
    let value = (owner.rate.is_some() || owner.brightness.is_some())
        .then(|| serde_json::to_string(owner).map(StoredValue::Text)).transpose().map_err(|e| e.to_string())?;
    store::try_set("ProfileScreenOwner", value)
}

pub(crate) fn profile_hdr_owner() -> Option<(String, bool, bool)> {
    read_str("ProfileHdrOwner").and_then(|v| serde_json::from_str(&v).ok())
}

pub(crate) fn save_profile_hdr_owner(value: Option<(&str, bool, bool)>) -> Result<(), String> {
    let value = value.map(|v| serde_json::to_string(&v).map(StoredValue::Text)).transpose().map_err(|e| e.to_string())?;
    store::try_set("ProfileHdrOwner", value)
}

pub fn profile_option_values() -> std::collections::BTreeMap<String, u32> {
    store::profile_values()
}

pub fn set_profile_option(key: &str, value: u32) -> Result<(), String> {
    store::try_set(key, (value != 0).then_some(StoredValue::Dword(value)))
}

/// Sets or removes one saved profile option by its key (the one-time migration of the retired
/// profiles and processor fields).
pub fn set_profile_option_value(key: &str, value: Option<u32>) {
    let _ = store::try_set(key, value.map(StoredValue::Dword));
}

/// Whether the Windows power mode was already put back to Balanced. Done once, so a mode the
/// user picks later in Windows settings is never changed again.
pub fn windows_power_mode_restored() -> bool {
    read_u32("WindowsPowerModeRestored") == Some(1)
}

pub fn set_windows_power_mode_restored(done: bool) {
    write_u32("WindowsPowerModeRestored", Some(u32::from(done)));
}

/// A screen-off time the owner picked by hand for one source. While it stands the profile
/// preset leaves that source's timeout alone.
pub fn screen_timeout_manual(ac: bool) -> Option<u32> {
    read_u32(if ac { "ScreenTimeoutManualAc" } else { "ScreenTimeoutManualDc" })
}

pub fn set_screen_timeout_manual(ac: bool, seconds: Option<u32>) {
    write_u32(if ac { "ScreenTimeoutManualAc" } else { "ScreenTimeoutManualDc" }, seconds);
}

/// Per power source presets ("Ac"/"Dc"): applied when the charger is plugged in or removed.
pub fn preset_enabled() -> bool {
    read_u32("PresetsEnabled") == Some(1)
}

pub fn set_preset_enabled(enabled: bool) {
    write_u32("PresetsEnabled", Some(u32::from(enabled)));
}

/// A preset value: `None` = leave unchanged.
pub fn preset_value(source: &str, name: &str) -> Option<u32> {
    read_u32(&format!("Preset{source}{name}"))
}

pub fn set_preset_value(source: &str, name: &str, value: Option<u32>) {
    write_u32(&format!("Preset{source}{name}"), value);
}

/// Interface language chosen in System. `None` follows the Windows language.
pub fn language_preference() -> Option<AppLanguage> {
    read_str("Language").and_then(|code| AppLanguage::from_code(&code))
}

pub fn set_language_preference(language: Option<AppLanguage>) {
    write_str("Language", language.map(AppLanguage::code));
    grandhonor_core::locale::set_language_override(language);
}

/// What the peripheral Saver changed and owes back, kept so a crash cannot strand it.
pub fn saver_owner(name: &str) -> Option<String> {
    match store::get(name) {
        Some(StoredValue::Text(text)) => Some(text),
        _ => None,
    }
}

pub fn save_saver_owner(name: &str, value: Option<&str>) -> bool {
    store::set(name, value.map(|text| StoredValue::Text(text.to_owned())))
}

pub fn keyboard_backlight() -> Option<BacklightLevel> {
    read_str("KeyboardBacklightLevel").and_then(|s| BacklightLevel::parse(&s))
}

pub fn set_keyboard_backlight(level: Option<BacklightLevel>) {
    write_str("KeyboardBacklightLevel", level.map(BacklightLevel::as_str));
}

pub fn keyboard_backlight_timeout() -> u16 {
    read_u32("KeyboardBacklightTimeout")
        .and_then(|v| u16::try_from(v).ok())
        .unwrap_or(DEFAULT_BACKLIGHT_TIMEOUT)
}

pub fn set_keyboard_backlight_timeout(seconds: u16) {
    write_u32("KeyboardBacklightTimeout", Some(seconds as u32));
}

pub fn performance_mode_active() -> bool {
    read_u32("PerformanceModeActive").is_some_and(|v| v != 0)
}

pub fn set_performance_mode_active(active: bool) {
    write_u32("PerformanceModeActive", Some(if active { 1 } else { 0 }));
}

pub fn hunter_mode_active() -> bool {
    read_u32("HunterModeActive").is_some_and(|v| v != 0)
}

pub fn set_hunter_mode_active(active: bool) {
    write_u32("HunterModeActive", Some(if active { 1 } else { 0 }));
}

pub fn battery_protection() -> Option<BatteryMode> {
    read_str("BatteryProtectionMode").and_then(|s| BatteryMode::parse(&s))
}

pub fn save_charge_choice(mode: BatteryMode, manual: bool) -> Result<(), String> {
    let value = Some(StoredValue::Text(mode.as_str().to_owned()));
    let changes = [
        ("BatteryProtectionMode", value.clone()), ("FullChargeOnce", None),
        ("PreferredBatteryProtectionMode", value), ("SmartChargeHolding", None),
    ];
    store::try_batch(if manual { &changes } else { &changes[..2] })
}

pub fn set_battery_protection(mode: Option<BatteryMode>) {
    write_str("BatteryProtectionMode", mode.map(BatteryMode::as_str));
}

pub fn preferred_battery_protection() -> Option<BatteryMode> {
    read_str("PreferredBatteryProtectionMode").and_then(|s| BatteryMode::parse(&s))
}



pub fn seed_preferred_battery_protection() {
    if read_str("PreferredBatteryProtectionMode").is_none()
        && let Some(current) = read_str("BatteryProtectionMode")
    {
        write_str("PreferredBatteryProtectionMode", Some(&current));
    }
}

/// Keys of the removed processor management and of the standalone HONOR switch. Deleted once,
/// at start, so nothing of them remains in the settings file.
pub fn prune_retired() {
    for key in [
        "CpuProfileAc",
        "CpuProfileDc",
        "CpuProfileOwnedV1",
        "PowerUnlockEnabled",
        "NightModeSavedAc",
        "NightModeSavedDc",
    ] {
        let _ = store::try_set(key, None);
    }
}

pub fn backlight_schedule_enabled() -> bool {
    read_u32("BacklightScheduleEnabled").is_some_and(|v| v != 0)
}

pub fn set_backlight_schedule_enabled(enabled: bool) {
    write_u32(
        "BacklightScheduleEnabled",
        Some(if enabled { 1 } else { 0 }),
    );
}

pub fn backlight_on_hour() -> u32 {
    read_u32("BacklightOnHour").unwrap_or(18).min(23)
}

pub fn set_backlight_on_hour(hour: u32) {
    write_u32("BacklightOnHour", Some(hour.min(23)));
}

pub fn backlight_off_hour() -> u32 {
    read_u32("BacklightOffHour").unwrap_or(6).min(23)
}

pub fn set_backlight_off_hour(hour: u32) {
    write_u32("BacklightOffHour", Some(hour.min(23)));
}

pub fn backlight_schedule_level() -> BacklightLevel {
    match read_str("BacklightScheduleLevel").and_then(|s| BacklightLevel::parse(&s)) {
        Some(BacklightLevel::High) => BacklightLevel::High,
        _ => BacklightLevel::Low,
    }
}

pub fn set_backlight_schedule_level(level: BacklightLevel) {
    let normalized = match level {
        BacklightLevel::Off => BacklightLevel::Low,
        other => other,
    };
    write_str("BacklightScheduleLevel", Some(normalized.as_str()));
}

pub fn touchpad_haptics() -> Option<TouchpadHaptics> {
    read_str("TouchpadHapticsLevel").and_then(|s| TouchpadHaptics::parse(&s))
}

pub fn set_touchpad_haptics(level: Option<TouchpadHaptics>) {
    write_str(
        "TouchpadHapticsLevel",
        level.map(TouchpadHaptics::as_str),
    );
}

pub fn touchpad_edge_gesture(gesture: TouchpadEdgeGesture) -> Option<bool> {
    read_u32(&format!("TouchpadEdgeGesture.{}", gesture.key_suffix())).map(|v| v != 0)
}

pub fn set_touchpad_edge_gesture(gesture: TouchpadEdgeGesture, enabled: Option<bool>) {
    write_u32(
        &format!("TouchpadEdgeGesture.{}", gesture.key_suffix()),
        enabled.map(|v| if v { 1 } else { 0 }),
    );
}

pub fn touchpad_assignment(gesture: &str) -> Option<String> {
    read_str(&format!("TouchpadAction.{gesture}"))
}

pub fn set_touchpad_assignment(gesture: &str, action: &str) -> bool {
    store::set(&format!("TouchpadAction.{gesture}"), Some(StoredValue::Text(action.into())))
}

/// When a GrandHonor process last wrote the HONOR profile (low 32 bits of `GetTickCount64`,
/// a clock shared by all processes), so the tray host can tell its echo from a firmware change.
pub fn profile_write_tick() -> Option<u32> {
    read_u32("ProfileWriteTick")
}

pub fn set_profile_write_tick(tick: u32) {
    write_u32("ProfileWriteTick", Some(tick));
}

pub fn read_tooltip_state() -> TooltipState {
    TooltipState {
        performance_mode_active: read_u32("PerformanceModeActive").is_some_and(|v| v != 0),
        hunter_mode_active: read_u32("HunterModeActive").is_some_and(|v| v != 0),
    }
}

#[cfg(test)]
mod store_tests {
    use super::{StoredValue, store};
    use std::collections::BTreeMap;

    #[test]
    fn settings_file_round_trips_and_rejects_foreign_json() {
        let mut values = BTreeMap::new();
        values.insert("Language".to_string(), StoredValue::Text("ru".into()));
        values.insert("PresetAcRefresh".to_string(), StoredValue::Dword(120));
        let text = store::render(&values);
        assert_eq!(store::parse(&text), Some(values));
        assert_eq!(store::parse(r#"{"settings":{}}"#), None);
        assert_eq!(store::parse("not json"), None);
        let mut invalid: serde_json::Value = serde_json::from_str(&text).unwrap();
        invalid["settings"]["invalid"] = serde_json::json!([1]);
        assert_eq!(store::parse(&invalid.to_string()), None);
        assert!(super::is_user_setting("TouchpadEdgeGesture.Brightness"));
        assert!(!super::is_user_setting("PerformanceModeActive"));
        assert!(!super::is_user_setting("hDrGaMmApRoFiLe"));
        assert!(super::is_user_setting("Profile.Dc.4.Hdr"));
        for key in ["ProfileScreenOwner", "ProfileHdrOwner", "ProfileTimeoutOwner", "SaverKeyboardOwner", "SaverWifiMimoOwner", "SaverWifiUapsdOwner", "SaverBluetoothOwner", "ScreenTimeoutManualAc", "ScreenTimeoutManualDc", "BrowserVsrNpuDefaultCleared"] {
            assert!(!super::is_user_setting(key));
        }
        assert!(!super::is_user_setting("../x"));
    }
}
