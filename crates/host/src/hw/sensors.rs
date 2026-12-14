use super::com::ComGuard;
use std::cell::RefCell;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use super::wmi::{HonorWmiSession, WmiError, read_battery_power_watts};
use crate::settings;
use grandhonor_core::locale::t;
use grandhonor_core::protocol::{
    BacklightLevel, BatteryMode, SensorSnapshot, TelemetrySummary, now_dotnet_ticks,
};

const FAN_SPEED_GET_COMMAND: u64 = 0x0000_0802;
const TEMPERATURE_GET_COMMAND: u64 = 0x0000_0202;
const KEYBOARD_BACKLIGHT_GET_COMMAND: u64 = 0x0000_1306;
const BATTERY_THRESHOLDS_GET_COMMAND: u64 = 0x0000_1103;
const PERFORMANCE_MODE_GET_COMMAND: u64 = 0x0000_0E04;

const SMART_MODE: i32 = 0;
const PERFORMANCE_MODE: i32 = 1;
const HUNTER_MODE: i32 = 3;

thread_local! {
    /// A WMI connection kept alive on the panel IPC thread while the panel is open, so each
    /// six-second sample costs only the BIOS calls instead of a new WMI connection.
    static LIVE_SESSION: RefCell<Option<HonorWmiSession>> = const { RefCell::new(None) };
}

/// Keeps one WMI session on the calling thread until the returned guard is dropped.
/// The caller must hold a `ComGuard` for longer than the guard.
pub fn keep_session_on_this_thread() -> LiveSessionGuard {
    LIVE_SESSION.with(|cell| *cell.borrow_mut() = Some(HonorWmiSession::new()));
    LiveSessionGuard
}

pub struct LiveSessionGuard;

impl Drop for LiveSessionGuard {
    fn drop(&mut self) {
        super::utilization::reset();
        LIVE_SESSION.with(|cell| cell.borrow_mut().take());
    }
}

/// Slow-changing readings (battery temperature, charge limit, firmware profile, backlight)
/// are refreshed at most this often; fast ones are read on every panel sample. Below FRESH_FOR,
/// so a slow value never turns into a dash between two full reads.
const SLOW_INTERVAL: Duration = Duration::from_millis(2_500);
const FRESH_FOR: Duration = Duration::from_secs(3);
/// Tooltip and battery reads for the tray: at most this often.
const TRAY_INTERVAL: Duration = Duration::from_millis(2_850);
/// Tray icons: CPU temperature every tick (1 s), fans every 2 s, battery every 3 s.
const TRAY_CPU_EVERY: Duration = Duration::from_millis(900);
const TRAY_FANS_EVERY: Duration = Duration::from_millis(1_900);
/// A tray reading older than this becomes a dash (one slow tick plus the read itself).
const TRAY_FRESH_FOR: Duration = Duration::from_millis(3_500);

#[derive(Clone, Default)]
struct Sample {
    values: SensorSnapshot,
    fast: Option<Instant>,
    cpu: Option<Instant>,
    fans: [Option<Instant>; 2],
    battery: Option<Instant>,
    slow: Option<Instant>,
}

static SAMPLE: Mutex<Option<Sample>> = Mutex::new(None);
static SAMPLE_GATE: Mutex<()> = Mutex::new(());
/// The latest utilization read by either the open panel or a pinned tray icon.
static LOAD_SAMPLE: Mutex<Option<(Instant, [Option<u8>; 4])>> = Mutex::new(None);

fn recent(at: Option<Instant>, age: Duration) -> bool {
    at.is_some_and(|at| at.elapsed() < age)
}

fn sample_cached() -> Sample {
    SAMPLE.lock().ok().and_then(|sample| sample.clone()).unwrap_or_default()
}

pub fn read_and_store(_request_id: &str) -> Result<SensorSnapshot, WmiError> {
    refresh(true, Duration::ZERO, false).map(|sample| sample.values)
}
/// Charger contract from the HONOR USB-C controller, refreshed with the slow readings:
/// watts (0 = none) and when they were read. Shown only while fresh and on AC.
static CHARGER_WATTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static CHARGER_READ_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Port 0 (USB-C) voltage in mV and current in mA, as HONOR's HardwareSdk reads them
/// (HotInterface::GetVoltageUSB0 / GetCurrentUSB0). Byte 0 is the status, bytes 2–3 the value.
const USB0_VOLTAGE_COMMAND: u64 = 0x0000_0902;
const USB0_CURRENT_COMMAND: u64 = 0x0010_0902;

fn read_charger(session: &mut HonorWmiSession) {
    let value = |session: &mut HonorWmiSession, command: u64| -> Option<u32> {
        let out = session.call(command).ok()?;
        if out.first() != Some(&0) || out.get(1) == Some(&1) {
            return None;
        }
        let v = u32::from(u16::from_le_bytes([*out.get(2)?, *out.get(3)?]));
        (v > 0).then_some(v)
    };
    let watts = match (value(session, USB0_VOLTAGE_COMMAND), value(session, USB0_CURRENT_COMMAND)) {
        // A sane USB-C PD contract: 5–48 V, up to 5 A.
        (Some(mv), Some(ma)) if (4_500..=48_500).contains(&mv) && ma <= 5_000 => (mv * ma + 500_000) / 1_000_000,
        _ => 0,
    };
    CHARGER_WATTS.store(watts, std::sync::atomic::Ordering::Release);
    CHARGER_READ_MS.store(super::events::monotonic_ms(), std::sync::atomic::Ordering::Release);
}

fn fresh_charger_watts() -> Option<u32> {
    use std::sync::atomic::Ordering;
    let at = CHARGER_READ_MS.load(Ordering::Acquire);
    let age = super::events::monotonic_ms().saturating_sub(at);
    (at != 0 && age < FRESH_FOR.as_millis() as u64)
        .then(|| CHARGER_WATTS.load(Ordering::Acquire))
        .filter(|&w| w > 0)
}

/// One live sample for the open Power tab (every 0.5 s): CPU temperature and both fans are
/// read from the firmware each time (3 BIOS calls); the rest comes from a full read that is
/// repeated every five seconds. Every returned value is from the latest successful read.
pub fn sample_live() -> TelemetrySummary {
    let _ = refresh(false, Duration::from_millis(400), false);
    live_summary()
}

/// The same sample for the open panel, never waiting for a refresh that is already running:
/// a slow firmware call must not freeze the panel behind the sensor cache.
pub fn sample_live_panel() -> TelemetrySummary {
    let _ = refresh_with(false, Duration::from_millis(400), false, false);
    live_summary()
}

fn live_summary() -> TelemetrySummary {
    let mut telemetry = build_telemetry(true).1;
    [telemetry.cpu_load, telemetry.gpu_load, telemetry.npu_load, telemetry.ram_load] = sample_loads([true; 4]);
    if let Some((used, total)) = super::utilization::ram_mb() {
        (telemetry.ram_used_mb, telemetry.ram_total_mb) = (Some(used), Some(total));
    }
    telemetry
}

fn sample_loads(requested: [bool; 4]) -> [Option<u8>; 4] {
    let values = if requested == [true; 4] {
        super::utilization::sample()
    } else {
        super::utilization::sample_selected(requested)
    };
    if let Ok(mut sample) = LOAD_SAMPLE.lock() {
        *sample = Some((Instant::now(), values));
    }
    values
}

/// Utilization for pinned tray icons comes from Windows counters only: no firmware call, and
/// graphics or NPU engines are not opened when only CPU or RAM is pinned.
pub fn refresh_tray_loads(cpu: bool, gpu: bool, ram: bool) {
    sample_loads([cpu, gpu, false, ram]);
}

/// [CPU, GPU, NPU, RAM] percent; `None` when missing, older than `TRAY_FRESH_FOR` or above 100.
pub fn tray_load_readings() -> [Option<u8>; 4] {
    super::sensor_values::fresh_loads(LOAD_SAMPLE.lock().ok().and_then(|sample| *sample), Instant::now(), TRAY_FRESH_FOR)
}

/// Tray icons without the panel: only the readings that are shown, only when due, and never
/// the slow panel values (backlight, charge limit, profile, charger).
pub fn refresh_tray_icons(cpu: bool, fans: [bool; 2], battery: bool) {
    let Ok(_gate) = SAMPLE_GATE.lock() else { return };
    let mut sample = sample_cached();
    let cpu = cpu && !recent(sample.cpu, TRAY_CPU_EVERY);
    let fan1 = fans[0] && !recent(sample.fans[0], TRAY_FANS_EVERY);
    let fan2 = fans[1] && !recent(sample.fans[1], TRAY_FANS_EVERY);
    let battery = battery && !recent(sample.battery, TRAY_INTERVAL);
    if !cpu && !fan1 && !fan2 && !battery {
        return;
    }
    let _com = ComGuard::mta();
    LIVE_SESSION.with(|cell| {
        let mut slot = cell.borrow_mut();
        let mut fresh_session;
        let session = match slot.as_mut() {
            Some(session) => session,
            None => {
                fresh_session = HonorWmiSession::new();
                &mut fresh_session
            }
        };
        let values = &mut sample.values;
        if cpu {
            values.cpu_temp = read_temperature(session, 0);
            values.sampled_ticks = now_dotnet_ticks();
            sample.cpu = Some(Instant::now());
        }
        if fan1 {
            (values.fan1_rpm, values.fan1_target_rpm) = read_fan(session, 0);
            sample.fans[0] = Some(Instant::now());
        }
        if fan2 {
            (values.fan2_rpm, values.fan2_target_rpm) = read_fan(session, 1);
            sample.fans[1] = Some(Instant::now());
        }
        if battery {
            values.battery_temp = read_temperature(session, 0x0E);
            sample.battery = Some(Instant::now());
        }
    });
    if let Ok(mut slot) = SAMPLE.lock() {
        *slot = Some(sample);
    }
}

pub fn refresh_tray(fast: bool, battery: bool) {
    let _ = refresh(false, if fast { TRAY_INTERVAL } else { Duration::MAX }, battery);
}

pub fn tray_readings() -> [Option<i32>; 4] {
    fresh_tray_readings(&sample_cached())
}

fn fresh_tray_readings(sample: &Sample) -> [Option<i32>; 4] {
    [
        sample.values.cpu_temp.filter(|_| recent(sample.cpu, TRAY_FRESH_FOR)),
        sample.values.battery_temp.filter(|_| recent(sample.battery, TRAY_FRESH_FOR)),
        sample.values.fan1_rpm.filter(|_| recent(sample.fans[0], FRESH_FOR)),
        sample.values.fan2_rpm.filter(|_| recent(sample.fans[1], FRESH_FOR)),
    ]
}

fn refresh(force: bool, fast_interval: Duration, battery: bool) -> Result<Sample, WmiError> {
    refresh_with(force, fast_interval, battery, true)
}

/// `wait` is false for the open panel: it takes the cached readings instead of queueing
/// behind a refresh that is already talking to the firmware.
fn refresh_with(force: bool, fast_interval: Duration, battery: bool, wait: bool) -> Result<Sample, WmiError> {
    let _gate = if wait {
        SAMPLE_GATE.lock().map_err(|_| WmiError::Unavailable("Sensor cache unavailable".into()))?
    } else {
        match SAMPLE_GATE.try_lock() {
            Ok(gate) => gate,
            Err(_) => return Ok(sample_cached()),
        }
    };
    let mut sample = sample_cached();
    let full = force || !recent(sample.slow, SLOW_INTERVAL);
    let fast = full || !recent(sample.fast, fast_interval);
    let battery = full || (battery && !recent(sample.battery, TRAY_INTERVAL));
    if !fast && !battery {
        return Ok(sample);
    }
    let _com = ComGuard::mta();
    LIVE_SESSION.with(|cell| {
        let mut slot = cell.borrow_mut();
        let mut fresh_session;
        let session = match slot.as_mut() {
            Some(session) => session,
            None => {
                fresh_session = HonorWmiSession::new();
                &mut fresh_session
            }
        };
        if full {
            let values = &mut sample.values;
            values.keyboard_backlight_mode = read_value(session, KEYBOARD_BACKLIGHT_GET_COMMAND, 1, "keyboard backlight mode");
            (values.charge_start, values.charge_end) = read_battery_thresholds(session);
            values.performance_mode = read_performance_mode(session);
            if system_power_status().1 == Some(true) {
                read_charger(session);
            } else {
                CHARGER_WATTS.store(0, std::sync::atomic::Ordering::Release);
            }
            sample.slow = Some(Instant::now());
            store_firmware_state(values);
        }
        if fast {
            let values = &mut sample.values;
            (values.fan1_rpm, values.fan1_target_rpm) = read_fan(session, 0);
            sample.fans[0] = Some(Instant::now());
            (values.fan2_rpm, values.fan2_target_rpm) = read_fan(session, 1);
            sample.fans[1] = Some(Instant::now());
            values.cpu_temp = read_temperature(session, 0);
            values.sampled_ticks = now_dotnet_ticks();
            sample.cpu = Some(Instant::now());
            sample.fast = sample.cpu;
        }
        if battery {
            sample.values.battery_temp = read_temperature(session, 0x0E);
            sample.battery = Some(Instant::now());
        }
    });
    if let Ok(mut slot) = SAMPLE.lock() {
        *slot = Some(sample.clone());
    }
    Ok(sample)
}

fn store_firmware_state(snapshot: &SensorSnapshot) {
    if let Some(mode) = snapshot.performance_mode
        && matches!(mode, SMART_MODE | PERFORMANCE_MODE | HUNTER_MODE)
    {
        settings::set_hunter_mode_active(mode == HUNTER_MODE);
        settings::set_performance_mode_active(mode == PERFORMANCE_MODE);
    }

    if let Some(level) = snapshot.keyboard_backlight_mode.and_then(BacklightLevel::from_wmi_byte) {
        settings::set_keyboard_backlight(Some(level));
    }

    if let Some(mode) = BatteryMode::from_thresholds(snapshot.charge_start, snapshot.charge_end) {
        settings::set_battery_protection(Some(mode));
    }

}

/// The firmware reports only the tachometer: GFNS defines status plus one little-endian
/// speed, so there is no target-speed readback (the second value stays `None`). 0 rpm is real.
fn read_fan(session: &mut HonorWmiSession, index: u8) -> (Option<i32>, Option<i32>) {
    match session.call(FAN_SPEED_GET_COMMAND | ((index as u64) << 16)) {
        Ok(out) => (super::sensor_values::fan_rpm(&out), None),
        Err(err) => {
            crate::log::error_with(&format!("Could not read fan {} speed", index + 1), &err);
            (None, None)
        }
    }
}

fn read_performance_mode(session: &mut HonorWmiSession) -> Option<i32> {
    match session.call(PERFORMANCE_MODE_GET_COMMAND) {
        Ok(out) => out.get(1).copied().map(i32::from),
        Err(err) if err.is_rejected().is_some() => None,
        Err(err) => {
            crate::log::error_with("Could not read performance mode", &err);
            None
        }
    }
}

/// Battery temperature alone (zone 0x0E), for the overheat notice on power broadcasts.
pub fn battery_temperature() -> Option<i32> {
    let _com = ComGuard::mta();
    read_temperature(&mut HonorWmiSession::new(), 0x0E)
}

fn read_temperature(session: &mut HonorWmiSession, zone: u8) -> Option<i32> {
    match session.call(TEMPERATURE_GET_COMMAND | ((zone as u64) << 16)) {
        // Status in byte 0, sign in byte 1 (1 = below zero), degrees in byte 2, as HONOR reads it.
        Ok(out) => super::sensor_values::temperature(&out),
        Err(err) => {
            crate::log::error_with(&format!("Could not read temperature zone 0x{zone:02X}"), &err);
            None
        }
    }
}

pub(super) fn read_battery_thresholds(session: &mut HonorWmiSession) -> (Option<i32>, Option<i32>) {
    match session.call(BATTERY_THRESHOLDS_GET_COMMAND) {
        Ok(out) => (
            out.get(1).copied().map(i32::from),
            out.get(2).copied().map(i32::from),
        ),
        Err(err) => {
            crate::log::error_with("Could not read battery charge thresholds", &err);
            (None, None)
        }
    }
}

fn read_value(
    session: &mut HonorWmiSession,
    command: u64,
    offset: usize,
    name: &str,
) -> Option<i32> {
    match session.call(command) {
        Ok(out) => out.get(offset).copied().map(i32::from),
        Err(err) => {
            crate::log::error_with(&format!("Could not read {name}"), &err);
            None
        }
    }
}

pub fn build_telemetry(include_power_watts: bool) -> (String, TelemetrySummary) {
    let state = settings::read_tooltip_state();
    let sample = sample_cached();
    let slow = recent(sample.slow, FRESH_FOR).then_some(&sample.values);

    let mode_label = if state.hunter_mode_active {
        "HUNTER".to_string()
    } else if state.performance_mode_active {
        t("Производительный HONOR", "HONOR Performance", "HONOR 高性能").to_string()
    } else {
        t("Обычный HONOR", "HONOR Standard", "HONOR 标准").to_string()
    };

    let backlight_level = slow
        .and_then(|s| s.keyboard_backlight_mode)
        .and_then(BacklightLevel::from_wmi_byte);
    let backlight_label = match backlight_level {
        Some(BacklightLevel::Off) => t("выкл.", "off", "关").to_string(),
        Some(BacklightLevel::Low) => t("слабая", "weak", "弱").to_string(),
        Some(BacklightLevel::High) => t("сильная", "strong", "强").to_string(),
        None => "—".to_string(),
    };

    let charge_label = match slow.and_then(|s| Some((s.charge_start?, s.charge_end?))) {
        Some((start, end)) => format!("{start}–{end}%"),
        // No fresh firmware reading: a dash, never the saved choice in its place.
        None => "—".to_string(),
    };

    let power_watts = if include_power_watts {
        read_battery_power_watts()
    } else {
        None
    };
    let power_label = power_watts.map(format_power_watts);
    let (battery_percent, ac_online) = system_power_status();

    let cpu_temp = sample.values.cpu_temp.filter(|_| recent(sample.cpu, FRESH_FOR));
    let battery_temp = recent(sample.battery, FRESH_FOR).then_some(sample.values.battery_temp).flatten();
    let fan1_fresh = recent(sample.fans[0], FRESH_FOR);
    let fan2_fresh = recent(sample.fans[1], FRESH_FOR);
    let fan1_rpm = sample.values.fan1_rpm.filter(|_| fan1_fresh);
    // The firmware reports no fan target (`read_fan`); the protocol fields stay for old panels.
    let fan1_target: Option<i32> = None;
    let fan2_rpm = sample.values.fan2_rpm.filter(|_| fan2_fresh);
    let fan2_target: Option<i32> = None;

    let mut lines = vec![
        // The chosen power profile first (what the user picked), the firmware mode after it.
        format!("{}{} · {}", t("Режим: ", "Mode: ", "模式："), super::power::current_profile().label(), mode_label),
        format!("{}{}", t("Подсветка: ", "Backlight: ", "背光："), backlight_label),
        format!("{}{}", t("Заряд: ", "Charge limit: ", "充电限制："), charge_label),
    ];
    if let Some(ref pw) = power_label {
        lines.push(format!("{}{}", t("Батарея: ", "Battery: ", "电池功率："), pw));
    }
    if cpu_temp.is_some() || battery_temp.is_some() {
        let cpu = cpu_temp.map(|v| format!("{v}°C")).unwrap_or_else(|| "—".into());
        let bat = battery_temp
            .map(|v| format!("{v}°C"))
            .unwrap_or_else(|| "—".into());
        lines.push(format!(
            "CPU: {cpu}{}{bat}",
            t("; батарея: ", "; battery: ", "；电池：")
        ));
    }
    if fan1_rpm.is_some() || fan2_rpm.is_some() {
        let f1 = format_fan(fan1_rpm, fan1_target);
        let f2 = format_fan(fan2_rpm, fan2_target);
        if fan1_target.is_some() || fan2_target.is_some() {
            lines.push(format!("{}{} / {}", t("Вент.: ", "Fans: ", "风扇："), f1, f2));
        } else {
            lines.push(format!(
                "{}{}/{}{}",
                t("Вент.: ", "Fans: ", "风扇："),
                f1,
                f2,
                t(" об/мин", " RPM", " 转/分")
            ));
        }
    }

    let chip = if include_power_watts { super::cpu_power::read() } else { Default::default() };
    let charger_watts = if include_power_watts && ac_online == Some(true) { fresh_charger_watts() } else { None };
    let time_left_min = if include_power_watts && ac_online == Some(false) { battery_time_left_min() } else { None };
    let summary = TelemetrySummary {
        sampled_ticks: sample.fast.map(|_| sample.values.sampled_ticks),
        mode_label,
        performance_active: state.performance_mode_active,
        hunter_active: state.hunter_mode_active,
        charge_label,
        backlight_label,
        cpu_temp,
        battery_temp,
        fan1_rpm,
        fan1_target,
        fan2_rpm,
        fan2_target,
        power_label,
        power_watts,
        battery_percent,
        ac_online,
        cpu_watts: chip.package,
        charger_watts,
        cpu_load: None,
        gpu_load: None,
        npu_load: None,
        ram_load: None,
        // Cheap kernel call, so the first page already shows it.
        ram_used_mb: super::utilization::ram_mb().map(|(used, _)| used),
        ram_total_mb: super::utilization::ram_mb().map(|(_, total)| total),
        cores_watts: chip.cores,
        gpu_watts: chip.graphics,
        dram_watts: chip.memory,
        cpu_mhz: chip.clock_mhz,
        gpu_memory_mb: chip.gpu_memory_mb,
        time_left_min,
    };

    (lines.join("\n"), summary)
}

/// Windows' own estimate of the battery time left (the one in the taskbar's battery flyout),
/// in minutes; `None` while it is still estimating or on the charger.
fn battery_time_left_min() -> Option<u32> {
    let mut status = windows::Win32::System::Power::SYSTEM_POWER_STATUS::default();
    unsafe { windows::Win32::System::Power::GetSystemPowerStatus(&mut status) }.ok()?;
    (status.BatteryLifeTime != u32::MAX && status.BatteryLifeTime > 0).then(|| status.BatteryLifeTime / 60)
}

/// Battery level and charger state from the kernel: no WMI, no I/O, microseconds.
fn system_power_status() -> (Option<u8>, Option<bool>) {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        return (None, None);
    }
    let percent = (status.BatteryLifePercent <= 100).then_some(status.BatteryLifePercent);
    let ac = match status.ACLineStatus {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    (percent, ac)
}

fn format_fan(rpm: Option<i32>, target: Option<i32>) -> String {
    let base = rpm.map(|v| v.to_string()).unwrap_or_else(|| "—".into());
    match target {
        Some(tgt) => format!("{base}→{tgt}"),
        None => base,
    }
}

fn format_power_watts(watts: f64) -> String {
    if watts.abs() < 0.05 {
        return t("0 Вт", "0 W", "0 瓦").to_string();
    }
    let sign = if watts > 0.0 { "+" } else { "" };
    format!("{sign}{watts:.1}{}", t(" Вт", " W", " 瓦"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_fan_readings_keep_independent_values_and_freshness() {
        let now = Instant::now();
        let mut sample = Sample {
            values: SensorSnapshot {
                fan1_rpm: Some(0),
                fan2_rpm: Some(2719),
                ..Default::default()
            },
            fans: [Some(now); 2],
            ..Default::default()
        };
        assert_eq!(fresh_tray_readings(&sample), [None, None, Some(0), Some(2719)]);

        sample.fans[0] = Some(now - FRESH_FOR);
        assert_eq!(fresh_tray_readings(&sample), [None, None, None, Some(2719)]);

        sample.fans[0] = Some(now);
        sample.values.fan2_rpm = None;
        assert_eq!(fresh_tray_readings(&sample), [None, None, Some(0), None]);
    }
}
