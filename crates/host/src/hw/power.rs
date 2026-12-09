//! Power profiles: two of them, Balanced and Performance. A profile is HONOR's firmware mode
//! (the switch HONOR PC Manager and Fn+P use, through HWMI) plus GrandHonor's own actions:
//! screen refresh rate, HDR, brightness cap, screen-off time, keyboard light, Wi-Fi and Bluetooth
//! savings, the Intel graphics power plan, the Windows energy saver threshold and the time after
//! which sleep turns into hibernation. Nothing limits the processor from Windows: the firmware
//! tables, Windows and the processor's own protections decide how fast it runs.

use super::wmi::{WmiError, honor_wmi_call};
pub use super::cpu_profile::Profile;
use crate::settings;
use grandhonor_core::locale::t;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_core::{GUID, s, w};

const POWER_UNLOCK_SET_COMMAND: u64 = 0x0000_0F04;
const PERFORMANCE_MODE_GET_COMMAND: u64 = 0x0000_0E04;

/// Windows' own "power mode" GUID for Balanced. GrandHonor no longer switches this mode; the
/// name stays only to put it back once (`restore_windows_power_mode_once`).
pub const WINDOWS_BALANCED: GUID = GUID::zeroed();

type GetPowerMode = unsafe extern "system" fn(*mut GUID) -> u32;
type SetPowerMode = unsafe extern "system" fn(*const GUID) -> u32;

struct PowerModeApi {
    ac: (GetPowerMode, SetPowerMode),
    dc: (GetPowerMode, SetPowerMode),
}

fn windows_mode_api(ac: bool) -> Option<(GetPowerMode, SetPowerMode)> {
    static API: OnceLock<Option<PowerModeApi>> = OnceLock::new();
    // Resolve these entry points on demand for Windows builds that lack them.
    // The system DLL remains loaded for the lifetime of the cached function pointers.
    let api = API
        .get_or_init(|| unsafe {
            let module =
                LoadLibraryExW(w!("powrprof.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let get_ac = GetProcAddress(module, s!("PowerGetUserConfiguredACPowerMode"))?;
            let set_ac = GetProcAddress(module, s!("PowerSetUserConfiguredACPowerMode"))?;
            let get_dc = GetProcAddress(module, s!("PowerGetUserConfiguredDCPowerMode"))?;
            let set_dc = GetProcAddress(module, s!("PowerSetUserConfiguredDCPowerMode"))?;
            Some(PowerModeApi {
                ac: (
                    std::mem::transmute::<_, GetPowerMode>(get_ac),
                    std::mem::transmute::<_, SetPowerMode>(set_ac),
                ),
                dc: (
                    std::mem::transmute::<_, GetPowerMode>(get_dc),
                    std::mem::transmute::<_, SetPowerMode>(set_dc),
                ),
            })
        })
        .as_ref()?;
    Some(if ac { api.ac } else { api.dc })
}

/// The Windows power mode of one source, read only.
pub fn windows_mode_for_source(ac: bool) -> Option<GUID> {
    let (get, _) = windows_mode_api(ac)?;
    let mut mode = GUID::zeroed();
    (unsafe { get(&mut mode) } == 0).then_some(mode)
}

pub fn windows_power_mode() -> Option<GUID> {
    windows_mode_for_source(current_source()?)
}

/// True when an earlier version switched the Windows power mode on this machine.
fn managed_windows_mode_before() -> bool {
    settings::linked_power_profiles().is_some()
        || settings::cpu_profile_original().is_some()
        || settings::night_mode_saved("Ac").is_some()
        || settings::night_mode_saved("Dc").is_some()
        || settings::app_profile_state().is_some()
        || settings::app_profile_saved().is_some()
}

/// Puts the Windows power mode back to Balanced for both power sources, once. Earlier versions
/// switched it with every profile; GrandHonor never writes it again, so a mode chosen later in
/// Windows settings stays. Returns false while something could not be put back (it is retried).
pub fn restore_windows_power_mode_once() -> bool {
    if settings::windows_power_mode_restored() || !managed_windows_mode_before() {
        return true;
    }
    let mut restored = true;
    for ac in [true, false] {
        let Some((get, set)) = windows_mode_api(ac) else { continue };
        let mut mode = GUID::zeroed();
        if unsafe { get(&mut mode) } != 0 {
            restored = false;
            continue;
        }
        if mode == WINDOWS_BALANCED {
            continue;
        }
        if unsafe { set(&WINDOWS_BALANCED) } != 0 {
            restored = false;
            continue;
        }
        let mut back = GUID::zeroed();
        if unsafe { get(&mut back) } != 0 || back != WINDOWS_BALANCED {
            restored = false;
            continue;
        }
        crate::log::info(&format!(
            "Windows power mode for {} put back to Balanced",
            if ac { "AC" } else { "battery" }
        ));
    }
    if restored {
        settings::set_windows_power_mode_restored(true);
    }
    restored
}

/// Start-up clean-up of everything the removed processor management left behind: the processor
/// settings of the active and saved schemes go back to their own values, the Windows power mode
/// returns to Balanced once, and the retired profile choices are migrated. Runs before the first
/// profile is applied.
pub fn restore_retired_settings() {
    if !super::cpu_profile::restore_retired() {
        crate::log::error("Some processor settings could not be restored; they are retried at the next start");
    }
    if !restore_windows_power_mode_once() {
        crate::log::error("The Windows power mode could not be put back to Balanced; it is retried at the next start");
    }
    super::profile_options::migrate_retired();
    normalize_saved_choice();
    settings::prune_retired();
}

/// Writes the stored choice in the two-profile form, so a pair saved by an earlier version
/// ("4,1") does not stay behind as it was. A machine that never chose one is left alone.
fn normalize_saved_choice() {
    let Some(value) = settings::linked_power_profiles() else { return };
    let bases = Bases::load();
    let normalized = format!("{},{}", bases.ac as u32, bases.dc as u32);
    if value != normalized
        && let Err(err) = settings::set_linked_power_profiles(&normalized)
    {
        crate::log::error(&format!("Could not save the power profile choice: {err}"));
    }
}

pub fn current_source() -> Option<bool> {
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    match status.ACLineStatus {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

fn unavailable() -> String {
    t("Профиль питания сейчас недоступен.", "The power profile is not available right now.", "电源配置暂时不可用。").into()
}

pub fn can_enable_performance_mode() -> Result<(), String> {
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        return Err(t(
            "Не удалось определить состояние питания.",
            "Could not read system power status.",
            "无法读取电源状态。",
        )
        .to_string());
    }
    if status.ACLineStatus != 1 {
        return Err(t(
            "«Производительный HONOR» доступен только от сети.",
            "HONOR Performance needs the charger.",
            "HONOR 高性能仅在接通电源时可用。",
        )
        .to_string());
    }
    if status.BatteryLifePercent > 100 {
        return Err(t(
            "Не удалось проверить заряд для режима HONOR.",
            "Could not check the battery charge for HONOR Performance.",
            "无法检查 HONOR 高性能所需的电池电量。",
        ).into());
    }
    if status.BatteryLifePercent < 20 {
        return Err(t(
            "Для «Производительного HONOR» заряд должен быть не ниже 20%.",
            "HONOR Performance needs at least 20% charge.",
            "HONOR 高性能要求电量不低于 20%。",
        )
        .to_string());
    }
    Ok(())
}

/// When GrandHonor itself switched the HONOR profile: the firmware then reports the change
/// as an OEM event, which must not be answered as a change of the firmware's own. The time is kept in the
/// settings store on the system-wide tick clock, so a change made by another GrandHonor
/// process (a CLI helper or a hardware check) is recognised by the tray host too.
fn system_tick() -> u32 {
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() as u32 }
}

pub const FIRMWARE_ECHO_MS: u64 = 1_500;

/// True for ~1.5 s after any GrandHonor process changed the HONOR profile.
fn is_software_echo() -> bool {
    settings::profile_write_tick().is_some_and(|at| u64::from(system_tick().wrapping_sub(at)) < FIRMWARE_ECHO_MS)
}

impl Profile {
    pub fn label(self) -> &'static str {
        match self {
            Self::Balanced => t("Баланс", "Balanced", "平衡"),
            Self::Performance => t("Производительность", "Performance", "性能"),
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Balanced => Self::Performance,
            Self::Performance => Self::Balanced,
        }
    }

    pub fn icon(self) -> crate::osd::Icon {
        match self {
            Self::Balanced => crate::osd::Icon::Balanced,
            Self::Performance => crate::osd::Icon::Performance,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Bases {
    ac: Profile,
    dc: Profile,
}

impl Bases {
    /// The saved choice per power source. A machine that never chose one runs Balanced on both.
    fn load() -> Self {
        let default = Self { ac: Profile::Balanced, dc: Profile::Balanced };
        let Some((ac, dc)) = settings::linked_power_profiles().and_then(|value| value.split_once(',').map(|(a, d)| (a.to_owned(), d.to_owned()))) else {
            return default;
        };
        Self {
            ac: Profile::from_code(ac.trim().parse().unwrap_or(0)).unwrap_or(Profile::Balanced),
            dc: Profile::from_code(dc.trim().parse().unwrap_or(0)).unwrap_or(Profile::Balanced),
        }
    }

    fn for_source(self, ac: bool) -> Profile {
        if ac { self.ac } else { self.dc }
    }

    fn set(&mut self, ac: bool, profile: Profile) -> Result<(), String> {
        self.save_choice(ac, profile, settings::set_linked_power_profiles)
    }

    fn save_choice(&mut self, ac: bool, profile: Profile, save: impl FnOnce(&str) -> Result<(), String>) -> Result<(), String> {
        let mut next = *self;
        *if ac { &mut next.ac } else { &mut next.dc } = profile;
        save(&format!("{},{}", next.ac as u32, next.dc as u32))
            .map_err(|cause| format!("{} {cause}", t("Не удалось сохранить профиль питания.", "Could not save the power profile.", "无法保存电源配置。")))?;
        *self = next;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Night,
    Program,
}

fn scenario(night: bool, program: bool) -> Option<Scenario> {
    if night {
        Some(Scenario::Night)
    } else if program {
        Some(Scenario::Program)
    } else {
        None
    }
}

fn current_scenario() -> Option<Scenario> {
    scenario(crate::hw::night_mode::requested_now(), crate::hw::app_profiles::active())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileReason {
    Base,
    Night,
    Program,
    Manual,
}

impl ProfileReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Base => t("Основной профиль", "Base profile", "基础配置"),
            Self::Night => t("Тихие ночи", "Quiet nights", "安静夜间"),
            Self::Program => t("Профиль программы", "App profile", "应用配置"),
            Self::Manual => t("Ручной выбор", "Manual selection", "手动选择"),
        }
    }
}

#[derive(Clone, Copy)]
struct Manual {
    ac: bool,
    profile: Profile,
    scenario: Scenario,
}

fn resolve(base: Profile, ac: bool, active: Option<Scenario>, hold: Option<Manual>) -> (Profile, ProfileReason) {
    if let Some(manual) = hold
        && manual.ac == ac
        && Some(manual.scenario) == active
    {
        return (manual.profile, ProfileReason::Manual);
    }
    match active {
        // Quiet nights used to be the Saver profile; Balanced is the quiet profile that is left.
        Some(Scenario::Night) => (Profile::Balanced, ProfileReason::Night),
        Some(Scenario::Program) => (Profile::Performance, ProfileReason::Program),
        None => (base, ProfileReason::Base),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HonorState {
    Standard,
    Performance,
    Hunter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HonorResult {
    Actual(HonorState),
    Battery,
    Charge,
    Unavailable,
}

impl HonorResult {
    fn label(self) -> &'static str {
        match self {
            Self::Actual(HonorState::Standard) => t("HONOR: обычный", "HONOR: Standard", "HONOR：标准"),
            Self::Actual(HonorState::Performance) => t("HONOR: производительный", "HONOR: Performance", "HONOR：高性能"),
            Self::Actual(HonorState::Hunter) => t("HONOR: активен HUNTER", "HONOR: HUNTER active", "HONOR：HUNTER 已开启"),
            Self::Battery => t("HONOR: требуется зарядка", "HONOR: charger required", "HONOR：需要接通电源"),
            Self::Charge => t("HONOR: нужен заряд от 20%", "HONOR: needs at least 20% charge", "HONOR：电量需至少 20%"),
            Self::Unavailable => t("HONOR: режим недоступен", "HONOR: mode unavailable", "HONOR：模式不可用"),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Applied {
    pub profile: Profile,
    pub reason: ProfileReason,
    ac: bool,
    devices: bool,
    honor: HonorResult,
    screen_ok: bool,
    timeout_ok: bool,
}

impl Applied {
    /// Everything the profile asked for was confirmed by Windows.
    pub fn confirmed(self) -> bool {
        self.devices && self.screen_ok && self.timeout_ok
    }

    pub fn summary(self) -> &'static str {
        if let Some(warning) = self.warning() { return warning; }
        if super::saver::status() == super::saver::Status::Pending {
            return t("Применяются настройки устройств…", "Applying device settings…", "正在应用设备设置…");
        }
        self.reason.label()
    }

    pub fn source_label(self) -> &'static str {
        if self.ac {
            t("От сети", "Plugged in", "已接通电源")
        } else {
            t("От батареи", "On battery", "使用电池")
        }
    }

    pub fn detail(self) -> String {
        let devices = if self.devices {
            t("Схема питания: применена", "Power plan: applied", "电源计划：已应用")
        } else {
            t("Схема питания: не подтверждена", "Power plan: not confirmed", "电源计划：未确认")
        };
        format!("{devices} · {}", self.honor.label())
    }

    pub fn warning(self) -> Option<&'static str> {
        if !self.devices {
            Some(t("Windows не подтвердила параметры схемы питания", "Windows could not confirm the power plan settings", "Windows 未确认电源计划设置"))
        } else if !self.screen_ok || !self.timeout_ok {
            Some(t("Экран не подтвердил параметры профиля", "The display did not confirm the profile settings", "屏幕未确认配置设置"))
        } else if super::saver::status() == super::saver::Status::Failed {
            Some(t("Проверьте подсветку, Wi-Fi и Bluetooth", "Check keyboard light, Wi-Fi and Bluetooth", "请检查键盘背光、Wi-Fi 和蓝牙"))
        } else {
            let expected = if self.profile == Profile::Performance {
                HonorState::Performance
            } else {
                HonorState::Standard
            };
            if self.honor == HonorResult::Actual(expected) { None } else { Some(self.honor.label()) }
        }
    }
}

#[derive(Default)]
struct Controller {
    manual: Option<Manual>,
}

static CONTROL: Mutex<Controller> = Mutex::new(Controller { manual: None });
static APPLIED: Mutex<Option<Applied>> = Mutex::new(None);
static SUSPENDED: AtomicBool = AtomicBool::new(false);
static ON_CHANGED: OnceLock<Arc<dyn Fn() + Send + Sync>> = OnceLock::new();

pub fn on_changed(callback: Arc<dyn Fn() + Send + Sync>) {
    super::saver::on_changed(callback.clone());
    let _ = ON_CHANGED.set(callback);
}

/// Serialize other changes that must re-activate the active Windows power scheme.
pub fn with_power_scheme_write<R>(operation: impl FnOnce() -> R) -> R {
    let _controller = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    operation()
}

pub fn notify_applied(applied: Applied) {
    let label = applied.warning().unwrap_or_else(|| applied.profile.label());
    let icon = if applied.warning().is_some() { crate::osd::Icon::Warning } else { applied.profile.icon() };
    crate::osd::notify(icon, label);
}

pub fn applied() -> Option<Applied> {
    let ac = current_source()?;
    APPLIED.lock().ok()?.filter(|last| last.ac == ac)
}

pub fn current_profile() -> Profile {
    applied().map(|last| last.profile).unwrap_or(Profile::Balanced)
}

/// A charger preset runs before reconciliation. The previous choice can still describe the other
/// source, so resolve the same profile the controller will apply.
pub fn options_for_source(ac: bool) -> super::profile_options::Options {
    let controller = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    let (profile, _) = resolve(Bases::load().for_source(ac), ac, current_scenario(), controller.manual);
    super::profile_options::Options::load(ac, profile)
}

/// The owner hands one source's screen-off time back to the profile preset.
pub fn release_screen_timeout(ac: bool) -> Result<(), String> {
    settings::set_screen_timeout_manual(ac, None);
    let options = options_for_source(ac);
    let _controller = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    super::display::follow_profile_timeout(options.timeout, ac)
}

fn read_honor() -> Option<HonorState> {
    let bytes = honor_wmi_call(PERFORMANCE_MODE_GET_COMMAND).ok()?;
    let active = match bytes.get(1).copied()? {
        0 => HonorState::Standard,
        1 => HonorState::Performance,
        3 => HonorState::Hunter,
        _ => return None,
    };
    settings::set_performance_mode_active(active == HonorState::Performance);
    settings::set_hunter_mode_active(active == HonorState::Hunter);
    Some(active)
}

fn apply_honor(ac: bool, profile: Profile) -> HonorResult {
    // HONOR's Performance firmware table for the Performance profile.
    let fast = profile == Profile::Performance;
    let blocked = if !fast {
        None
    } else if !ac {
        Some(HonorResult::Battery)
    } else if can_enable_performance_mode().is_err() {
        Some(HonorResult::Charge)
    } else {
        None
    };
    if current_source() != Some(ac) || SUSPENDED.load(Ordering::Acquire) {
        return HonorResult::Unavailable;
    }
    let Some(current) = read_honor() else { return blocked.unwrap_or(HonorResult::Unavailable) };
    if current == HonorState::Hunter {
        return HonorResult::Actual(current);
    }
    let enable = fast && blocked.is_none();
    let expected = if enable { HonorState::Performance } else { HonorState::Standard };
    if current != expected {
        if current_source() != Some(ac) || SUSPENDED.load(Ordering::Acquire) {
            return HonorResult::Unavailable;
        }
        if set_power_unlock(enable).is_err() || read_honor() != Some(expected) {
            return HonorResult::Unavailable;
        }
    }
    blocked.unwrap_or(HonorResult::Actual(expected))
}

fn run_profile(controller: &mut Controller, bases: Bases, ac: bool, force: bool) -> Applied {
    let active = current_scenario();
    controller.manual = controller.manual.filter(|m| m.ac == ac && Some(m.scenario) == active);
    let (profile, reason) = resolve(bases.for_source(ac), ac, active, controller.manual);
    let options = super::profile_options::Options::load(ac, profile);
    let timeout = super::display::follow_profile_timeout(options.timeout, ac);
    let honor = apply_honor(ac, profile);
    let devices = !suspended() && current_source() == Some(ac)
        && super::cpu_profile::apply_for_source(ac, profile);
    if suspended() || current_source() != Some(ac) {
        return Applied { profile, reason, ac, devices: false, honor, screen_ok: false, timeout_ok: false };
    }
    let screen = super::saver_display::follow(options.screen, force);
    if let Err(ref error) = timeout { crate::log::error(error); }
    if let Err(ref error) = screen { crate::log::error(error); }
    let result = Applied { profile, reason, ac, devices, honor, screen_ok: screen.is_ok(), timeout_ok: timeout.is_ok() };
    if let Ok(mut last) = APPLIED.lock() {
        *last = Some(result);
    }
    super::saver::follow(options.extras);
    // Without this line the log cannot tell which profile a slow or hot spell ran under.
    crate::log::info(&format!(
        "Power profile {profile:?} on {}: HONOR {honor:?}",
        if ac { "AC" } else { "battery" },
    ));
    if let Some(on_changed) = ON_CHANGED.get() {
        on_changed();
    }
    result
}

fn record_display_result(screen: bool, result: &Result<(), String>) {
    if let Ok(mut last) = APPLIED.lock() && let Some(last) = last.as_mut() {
        if screen { last.screen_ok = result.is_ok(); } else { last.timeout_ok = result.is_ok(); }
    }
}

pub fn configure(ac: bool, profile: Profile, field: super::profile_options::Field, value: u32) -> Result<(), String> {
    if !field.available(ac) || !field.values().contains(&value) { return Err(unavailable()); }
    let controller = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    settings::set_profile_option(&field.key(ac, profile), value)?;
    if !SUSPENDED.load(Ordering::Acquire) && current_source() == Some(ac)
        && resolve(Bases::load().for_source(ac), ac, current_scenario(), controller.manual).0 == profile
    {
        use super::profile_options::{Field, Options};
        let options = Options::load(ac, profile);
        match field {
            Field::Hdr | Field::Refresh | Field::Brightness => {
                let result = super::saver_display::follow(options.screen, true);
                record_display_result(true, &result);
                result.map_err(|why| {
                    format!("{} {why}", t("Настройка сохранена.", "Your setting has been saved.", "设置已保存。"))
                })?;
            }
            Field::Timeout => {
                let result = super::display::follow_profile_timeout(options.timeout, ac);
                record_display_result(false, &result);
                result.map_err(|why| format!("{} {why}", t("Настройка сохранена.", "Your setting has been saved.", "设置已保存。")))?;
            }
            Field::Graphics | Field::SaverThreshold | Field::Hibernate | Field::Wifi => {
                let ok = super::cpu_profile::apply_for_source(ac, profile);
                if let Ok(mut last) = APPLIED.lock() && let Some(last) = last.as_mut() {
                    last.devices = ok;
                }
                if !ok {
                    return Err(t("Выбор сохранён. Windows не подтвердила схему питания.", "Saved. Windows could not confirm the power plan.", "已保存，但 Windows 未确认电源计划。").into());
                }
                if field == Field::Wifi { super::saver::follow(options.extras); }
            }
            Field::Keyboard | Field::Bluetooth => super::saver::follow(options.extras),
        }
    }
    Ok(())
}

/// A selection made through the panel, tray or a remapped key.
pub fn choose(profile: Profile) -> Result<Applied, String> {
    achieve(|_| profile)
}

pub fn cycle_profile() -> Result<Applied, String> {
    achieve(Profile::next)
}

fn achieve(select: impl FnOnce(Profile) -> Profile) -> Result<Applied, String> {
    let mut controller = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    if SUSPENDED.load(Ordering::Acquire) {
        return Err(unavailable());
    }
    let ac = current_source().ok_or_else(unavailable)?;
    let profile = select(current_profile());
    select_locked(&mut controller, ac, profile)
}

/// Fn+P only flips HONOR's firmware table; it is not a profile choice. When the firmware no
/// longer matches the applied profile, the profile's mode is put back.
/// A delayed echo of our own write reads as a match and changes nothing.
pub fn restore_after_firmware_report(received_ms: u64) {
    let _controller = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    if suspended() || received_ms <= LAST_FIRMWARE_WRITE.load(Ordering::Acquire) || is_software_echo() {
        return;
    }
    // Also keeps the stored HONOR state true while no profile has been applied yet.
    let Some(actual) = read_honor() else { return };
    let Some(last) = applied() else { return };
    let expected = match last.honor {
        HonorResult::Actual(state) => state,
        _ => HonorState::Standard,
    };
    if actual == expected || actual == HonorState::Hunter {
        return;
    }
    let honor = apply_honor(last.ac, last.profile);
    if let Ok(mut state) = APPLIED.lock() && let Some(state) = state.as_mut() {
        state.honor = honor;
    }
    if let Some(on_changed) = ON_CHANGED.get() {
        on_changed();
    }
}

fn select_locked(controller: &mut Controller, ac: bool, profile: Profile) -> Result<Applied, String> {
    let mut bases = Bases::load();
    bases.set(ac, profile)?;
    controller.manual = current_scenario().map(|scenario| Manual { ac, profile, scenario });
    Ok(run_profile(controller, bases, ac, false))
}

/// Sets just the named source's baseline. Automatic processing never overwrites it.
pub fn apply_preset_profile(ac: bool, profile: Profile) -> Result<Option<Applied>, String> {
    let mut controller = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    let mut bases = Bases::load();
    bases.set(ac, profile)?;
    if current_source() == Some(ac) {
        controller.manual = current_scenario().map(|scenario| Manual { ac, profile, scenario });
        return Ok(Some(run_profile(&mut controller, bases, ac, false)));
    }
    Ok(None)
}

/// The cable rule's profile for `ac` (presets.rs). It replaces the earlier choice for that
/// source; the caller's reconcile applies it.
pub fn apply_source_rule(ac: bool, profile: Profile) {
    let mut controller = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    controller.manual = None;
    if let Err(err) = Bases::load().set(ac, profile) {
        crate::log::error(&format!("Cable rule: {err}"));
    }
}

pub fn reconcile(force: bool) -> Option<Applied> {
    let mut controller = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    let (bases, ac) = (Bases::load(), current_source()?);
    if SUSPENDED.load(Ordering::Acquire) {
        return None;
    }
    let active = current_scenario();
    controller.manual = controller.manual.filter(|m| m.ac == ac && Some(m.scenario) == active);
    let (profile, reason) = resolve(bases.for_source(ac), ac, active, controller.manual);
    if !force && applied().is_some_and(|last| {
        last.confirmed() && last.profile == profile && last.reason == reason
    }) {
        let retry_timeout = APPLIED.lock().is_ok_and(|last| last.is_some_and(|v| !v.timeout_ok));
        if super::saver::status() == super::saver::Status::Failed {
            super::saver::follow(super::profile_options::Options::load(ac, profile).extras);
        }
        if retry_timeout || super::saver_display::pending() {
            let options = super::profile_options::Options::load(ac, profile);
            if retry_timeout {
                let result = super::display::follow_profile_timeout(options.timeout, ac);
                record_display_result(false, &result);
                if let Err(error) = result { crate::log::error(&error); }
            }
            let result = super::saver_display::follow(options.screen, false);
            record_display_result(true, &result);
            if let Err(error) = result { crate::log::error(&error); }
        }
        return None;
    }
    Some(run_profile(&mut controller, bases, ac, force))
}

/// A topology notification can also be the first moment the resumed internal panel is queryable.
pub fn screen_changed() {
    static QUEUED: AtomicBool = AtomicBool::new(false);
    if QUEUED.swap(true, Ordering::AcqRel) { return; }
    let started = std::thread::Builder::new().name("profile-display".to_owned()).spawn(|| {
        let controller = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
        QUEUED.store(false, Ordering::Release);
        if SUSPENDED.load(Ordering::Acquire) { return; }
        let Some(ac) = current_source() else { return };
        let profile = resolve(Bases::load().for_source(ac), ac, current_scenario(), controller.manual).0;
        let screen = super::profile_options::Options::load(ac, profile).screen;
        let result = super::saver_display::follow(screen, true);
        record_display_result(true, &result);
        if let Err(error) = result { crate::log::error(&error); }
    });
    if started.is_err() { QUEUED.store(false, Ordering::Release); }
}

pub fn mark_suspended() {
    SUSPENDED.store(true, Ordering::Release);
}

pub fn mark_awake() {
    SUSPENDED.store(false, Ordering::Release);
}

pub(super) fn suspended() -> bool {
    SUSPENDED.load(Ordering::Acquire)
}

static LAST_FIRMWARE_WRITE: AtomicU64 = AtomicU64::new(0);

pub fn set_power_unlock(enabled: bool) -> Result<(), WmiError> {
    if enabled {
        can_enable_performance_mode().map_err(WmiError::Unavailable)?;
        if settings::hunter_mode_active() {
            return Err(WmiError::Unavailable(
                t("Включён режим HUNTER.", "HUNTER mode is on.", "HUNTER 模式已开启。").to_string(),
            ));
        }
    }
    let command = POWER_UNLOCK_SET_COMMAND | ((if enabled { 1u64 } else { 0u64 }) << 16);
    settings::set_profile_write_tick(system_tick());
    let result = honor_wmi_call(command);
    LAST_FIRMWARE_WRITE.store(super::events::monotonic_ms(), Ordering::Release);
    result?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_profile_transition_persists_only_the_selected_source() {
        let root = std::env::temp_dir().join(format!("gh-profile-matrix-{}", std::process::id()));
        let path = root.join("profiles.txt");
        for ac in [true, false] {
            for before in Profile::ALL {
                for after in Profile::ALL {
                    let mut pair = Bases { ac: before, dc: before };
                    pair.save_choice(ac, after, |value| crate::safe_fs::write_atomic(&path, value.as_bytes())).unwrap();
                    assert_eq!(pair.for_source(ac), after);
                    assert_eq!(pair.for_source(!ac), before);
                    assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{},{}", pair.ac as u32, pair.dc as u32));
                    let saved = pair;
                    assert!(pair.save_choice(ac, before, |_| Err("write refused".to_owned())).is_err());
                    assert_eq!(pair, saved);
                }
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    use super::*;

    #[test]
    fn night_outranks_apps_and_manual_holds_only_for_its_source_and_scenario() {
        let night = scenario(true, true);
        assert_eq!(night, Some(Scenario::Night));
        let manual = Some(Manual { ac: true, profile: Profile::Performance, scenario: Scenario::Night });
        assert_eq!(resolve(Profile::Balanced, true, night, manual), (Profile::Performance, ProfileReason::Manual));
        assert_eq!(resolve(Profile::Performance, false, night, manual), (Profile::Balanced, ProfileReason::Night));
        assert_eq!(resolve(Profile::Balanced, true, scenario(false, true), manual), (Profile::Performance, ProfileReason::Program));
        assert_eq!(resolve(Profile::Balanced, true, None, manual), (Profile::Balanced, ProfileReason::Base));
    }

    #[test]
    fn a_saved_choice_reads_even_when_a_retired_profile_was_stored() {
        // The retired codes read as the profile that replaced them, so nothing turns into "none".
        let read = |text: &str| {
            let (ac, dc) = text.split_once(',').unwrap();
            Bases {
                ac: Profile::from_code(ac.parse().unwrap()).unwrap(),
                dc: Profile::from_code(dc.parse().unwrap()).unwrap(),
            }
        };
        assert_eq!(read("4,1"), Bases { ac: Profile::Performance, dc: Profile::Balanced });
        assert_eq!(read("2,3"), Bases { ac: Profile::Balanced, dc: Profile::Performance });
    }
}
