use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// DotNet DateTime epoch (0001-01-01) to Unix epoch (1970-01-01) in 100ns ticks.
const DOTNET_UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
const DOTNET_MAX_TICKS: i64 = 3_155_378_975_999_999_999;
const TICKS_PER_SECOND: i64 = 10_000_000;
const SNAPSHOT_FRESHNESS_SECS: i64 = 30;
/// Payload-free notification to the panel HWND. State still comes through the verified pipe.
pub const PANEL_STATE_CHANGED_MESSAGE: u32 = 0x8000 + 0x471;
pub const PANEL_TELEMETRY_COMMAND: u32 = u32::MAX;
/// Stable IDs independent of the current menu. 0..100 set the built-in panel,
/// 101 reads it, 102 dims/restores, 103 opens eye comfort, 104 opens Display,
/// 105 requests the compatibility flyout when Windows App Runtime is absent.
pub const BRIGHTNESS_BASE: u32 = 0xffff_fe00;
/// SDR content brightness steps 0..=100, sent while the slider moves. Like the brightness range
/// they keep their numbers, so a drag neither rebuilds the page nor closes the menu holding it.
pub const SDR_WHITE_BASE: u32 = 0xffff_fc00;
/// The first 84 commands retain their original encoding. Mask zero selects
/// separate shadows (1..21) and highlights (33..53). Keep legacy peak IDs.
pub const VIDEO_HDR_BASE: u32 = SDR_WHITE_BASE + 128;
pub fn video_hdr_step(id: u32) -> Option<(u32, u32)> {
    let offset = id.checked_sub(VIDEO_HDR_BASE)?;
    match offset {
        84..=104 => return Some((0, offset - 83)),
        105..=111 => return Some((31 << 12, (offset - 83) << 12)),
        112..=132 => return Some((0, offset - 79)),
        133.. => return None,
        _ => {}
    }
    let shift = 12 + 5 * (offset / 21);
    Some((31 << shift, (1 + offset % 21) << shift))
}

#[test]
fn video_hdr_steps_are_disjoint() {
    assert_eq!(video_hdr_step(VIDEO_HDR_BASE - 1), None);
    assert_eq!(video_hdr_step(VIDEO_HDR_BASE + 133), None);
    for i in 112..133 {
        assert_eq!(video_hdr_step(VIDEO_HDR_BASE + i), Some((0, i - 79)));
    }
    for i in 84..105 {
        assert_eq!(video_hdr_step(VIDEO_HDR_BASE + i), Some((0, i - 83)));
    }
    for i in 105..112 {
        assert_eq!(video_hdr_step(VIDEO_HDR_BASE + i), Some((31 << 12, (i - 83) << 12)));
    }
    for i in 0..84 {
        let (mask, value) = video_hdr_step(VIDEO_HDR_BASE + i).unwrap();
        assert_eq!(mask & 4095, 0);
        assert_eq!(mask.count_ones(), 5);
        assert_eq!(value >> (12 + 5 * (i / 21)), i % 21 + 1);
        assert_eq!(value & !mask, 0);
    }
}
/// The open Power tab asks for a live sample this often.
pub const PANEL_TELEMETRY_INTERVAL_MS: u64 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BatteryMode {
    Disabled,
    Home,
    Office,
    Travel,
}

impl BatteryMode {
    pub fn parse(value: &str) -> Option<Self> {
        if value.eq_ignore_ascii_case("disabled") {
            Some(Self::Disabled)
        } else if value.eq_ignore_ascii_case("home") {
            Some(Self::Home)
        } else if value.eq_ignore_ascii_case("office") {
            Some(Self::Office)
        } else if value.eq_ignore_ascii_case("travel") {
            Some(Self::Travel)
        } else {
            None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::Home => "Home",
            Self::Office => "Office",
            Self::Travel => "Travel",
        }
    }

    pub fn thresholds(self) -> (u8, u8) {
        match self {
            Self::Home => (40, 70),
            Self::Office => (70, 90),
            Self::Travel => (95, 100),
            Self::Disabled => (0, 100),
        }
    }

    pub fn from_thresholds(start: Option<i32>, end: Option<i32>) -> Option<Self> {
        match (start, end) {
            (Some(40), Some(70)) => Some(Self::Home),
            (Some(70), Some(90)) => Some(Self::Office),
            (Some(95), Some(100)) => Some(Self::Travel),
            (Some(0), Some(100)) => Some(Self::Disabled),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BacklightLevel {
    Off,
    Low,
    High,
}

impl BacklightLevel {
    pub fn parse(value: &str) -> Option<Self> {
        if value.eq_ignore_ascii_case("off") {
            Some(Self::Off)
        } else if value.eq_ignore_ascii_case("low") {
            Some(Self::Low)
        } else if value.eq_ignore_ascii_case("high") {
            Some(Self::High)
        } else {
            None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Low => "Low",
            Self::High => "High",
        }
    }

    pub fn from_wmi_byte(value: i32) -> Option<Self> {
        match value {
            0x02 => Some(Self::Off),
            0x03 => Some(Self::Low),
            0x04 => Some(Self::High),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TouchpadHaptics {
    Low = 0,
    Medium = 1,
    High = 2,
}

impl TouchpadHaptics {
    pub fn parse(value: &str) -> Option<Self> {
        if value.eq_ignore_ascii_case("low") {
            Some(Self::Low)
        } else if value.eq_ignore_ascii_case("medium") {
            Some(Self::Medium)
        } else if value.eq_ignore_ascii_case("high") {
            Some(Self::High)
        } else {
            None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchpadEdgeGesture {
    Brightness = 0x07,
    Volume = 0x08,
}

impl TouchpadEdgeGesture {
    pub fn key_suffix(self) -> &'static str {
        match self {
            Self::Brightness => "Brightness",
            Self::Volume => "Volume",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensorSnapshot {
    pub sampled_ticks: i64,
    pub fan1_rpm: Option<i32>,
    pub fan2_rpm: Option<i32>,
    pub cpu_temp: Option<i32>,
    pub battery_temp: Option<i32>,
    pub keyboard_backlight_mode: Option<i32>,
    pub charge_start: Option<i32>,
    pub charge_end: Option<i32>,
    pub fan1_target_rpm: Option<i32>,
    pub fan2_target_rpm: Option<i32>,
    pub performance_mode: Option<i32>,
}

/// Current time in 100 ns ticks since 0001-01-01 (full precision: samples are 0.5 s apart).
pub fn now_dotnet_ticks() -> i64 {
    let ticks = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_nanos() / 100).min(i64::MAX as u128) as i64)
        .unwrap_or(0);
    DOTNET_UNIX_EPOCH_TICKS.saturating_add(ticks)
}

impl SensorSnapshot {
    pub fn is_fresh(&self) -> bool {
        let now = now_dotnet_ticks();
        let age = now.saturating_sub(self.sampled_ticks);
        (0..SNAPSHOT_FRESHNESS_SECS * TICKS_PER_SECOND).contains(&age)
    }

    pub fn serialize(&self, request_id: &str) -> String {
        fn opt(v: Option<i32>) -> String {
            v.map(|n| n.to_string()).unwrap_or_default()
        }
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            request_id,
            self.sampled_ticks,
            opt(self.fan1_rpm),
            opt(self.fan2_rpm),
            opt(self.cpu_temp),
            opt(self.battery_temp),
            opt(self.keyboard_backlight_mode),
            opt(self.charge_start),
            opt(self.charge_end),
            opt(self.fan1_target_rpm),
            opt(self.fan2_target_rpm),
            opt(self.performance_mode),
        )
    }

    pub fn try_parse(value: &str) -> Option<Self> {
        let parts: Vec<&str> = value.split('|').collect();
        if !matches!(parts.len(), 9 | 12) {
            return None;
        }
        let ticks: i64 = parts[1].parse().ok()?;
        if !(0..=DOTNET_MAX_TICKS).contains(&ticks) {
            return None;
        }
        let parse_opt = |s: &str| -> Option<i32> { s.parse::<i32>().ok() };
        let extended = parts.len() == 12;
        Some(Self {
            sampled_ticks: ticks,
            fan1_rpm: parse_opt(parts[2]),
            fan2_rpm: parse_opt(parts[3]),
            cpu_temp: parse_opt(parts[4]),
            battery_temp: parse_opt(parts[5]),
            keyboard_backlight_mode: parse_opt(parts[6]),
            charge_start: parse_opt(parts[7]),
            charge_end: parse_opt(parts[8]),
            fan1_target_rpm: if extended { parse_opt(parts[9]) } else { None },
            fan2_target_rpm: if extended { parse_opt(parts[10]) } else { None },
            performance_mode: if extended { parse_opt(parts[11]) } else { None },
        })
    }
}

/// The discriminants are the bit positions in the persisted tray selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayMetric {
    CpuTemperature = 0,
    BatteryTemperature = 1,
    Fan1 = 2,
    CpuPower = 3,
    Fan2 = 4,
    CpuLoad = 5,
    GpuLoad = 6,
    RamLoad = 7,
}

impl TrayMetric {
    pub const ALL: [Self; 8] = [
        Self::CpuTemperature, Self::BatteryTemperature, Self::Fan1, Self::Fan2, Self::CpuPower,
        Self::CpuLoad, Self::GpuLoad, Self::RamLoad,
    ];
    pub const MASK: u32 = (1 << Self::ALL.len()) - 1;

    pub const fn bit(self) -> u32 {
        1 << (self as u32)
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::CpuTemperature => "cpu_temp",
            Self::BatteryTemperature => "battery_temp",
            Self::Fan1 => "fan1",
            Self::Fan2 => "fan2",
            Self::CpuPower => "cpu_watts",
            Self::CpuLoad => "cpu_load",
            Self::GpuLoad => "gpu_load",
            Self::RamLoad => "ram_load",
        }
    }

    pub const fn default_color(self) -> SensorColor {
        match self {
            Self::CpuTemperature => SensorColor::Cyan,
            Self::BatteryTemperature => SensorColor::Green,
            Self::Fan1 => SensorColor::Purple,
            Self::Fan2 => SensorColor::Coral,
            Self::CpuPower => SensorColor::Amber,
            Self::CpuLoad => SensorColor::Neutral,
            Self::GpuLoad => SensorColor::Green,
            Self::RamLoad => SensorColor::Purple,
        }
    }
}

/// Stable sensor palette shared by the panel and notification area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum SensorColor {
    Cyan = 1,
    Green,
    Purple,
    Amber,
    Coral,
    Neutral,
}

impl SensorColor {
    pub const ALL: [Self; 6] = [
        Self::Cyan, Self::Green, Self::Purple, Self::Amber, Self::Coral, Self::Neutral,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Cyan => "cyan",
            Self::Green => "green",
            Self::Purple => "purple",
            Self::Amber => "amber",
            Self::Coral => "coral",
            Self::Neutral => "mono",
        }
    }

    pub const fn rgb(self, dark: bool) -> u32 {
        let (dark_rgb, light_rgb) = match self {
            Self::Cyan => (0x56ccff, 0x0067c0),
            Self::Green => (0x6ccb5f, 0x0f7b0f),
            Self::Purple => (0xc6adff, 0x6b4eff),
            Self::Amber => (0xffc933, 0x9d5d00),
            Self::Coral => (0xff8a80, 0xc42b1c),
            Self::Neutral => (0xe2e2e6, 0x3a3a3e),
        };
        if dark { dark_rgb } else { light_rgb }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySummary {
    #[serde(default)]
    pub sampled_ticks: Option<i64>,
    pub mode_label: String,
    pub performance_active: bool,
    pub hunter_active: bool,
    pub charge_label: String,
    pub backlight_label: String,
    pub cpu_temp: Option<i32>,
    pub battery_temp: Option<i32>,
    pub fan1_rpm: Option<i32>,
    pub fan1_target: Option<i32>,
    pub fan2_rpm: Option<i32>,
    pub fan2_target: Option<i32>,
    pub power_label: Option<String>,
    /// Battery power in watts: positive while charging, negative while discharging.
    #[serde(default)]
    pub power_watts: Option<f64>,
    /// Battery charge from `GetSystemPowerStatus`, 0–100.
    #[serde(default)]
    pub battery_percent: Option<u8>,
    /// Whether the charger is connected.
    #[serde(default)]
    pub ac_online: Option<bool>,
    /// CPU package power in watts (Windows Energy Meter / RAPL).
    #[serde(default)]
    pub cpu_watts: Option<f64>,
    /// Charger power agreed over USB-C PD (volts × amps of the contract), when one is connected.
    #[serde(default)]
    pub charger_watts: Option<u32>,
    #[serde(default)]
    pub cpu_load: Option<u8>,
    #[serde(default)]
    pub gpu_load: Option<u8>,
    #[serde(default)]
    pub npu_load: Option<u8>,
    #[serde(default)]
    pub ram_load: Option<u8>,
    /// Physical memory in use and installed, MiB.
    #[serde(default)]
    pub ram_used_mb: Option<u32>,
    #[serde(default)]
    pub ram_total_mb: Option<u32>,
    /// Processor cores alone (RAPL PP0), watts.
    #[serde(default)]
    pub cores_watts: Option<f64>,
    /// Graphics domain of the chip (RAPL PP1), watts.
    #[serde(default)]
    pub gpu_watts: Option<f64>,
    /// Memory (RAPL DRAM), watts.
    #[serde(default)]
    pub dram_watts: Option<f64>,
    /// Effective processor clock (base frequency × % performance), MHz.
    #[serde(default)]
    pub cpu_mhz: Option<u32>,
    /// Shared memory the integrated graphics uses now, MB.
    #[serde(default)]
    pub gpu_memory_mb: Option<u32>,
    /// Battery time left as Windows estimates it, minutes (on battery only).
    #[serde(default)]
    pub time_left_min: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlItem {
    pub text: String,
    pub help: Option<String>,
    #[serde(default)]
    pub badge: Option<String>,
    pub command: Option<u32>,
    pub selected: bool,
    pub children: Option<Vec<ControlItem>>,
    pub kind: Option<String>,
    /// An action that cannot run right now: shown dimmed in its own place, not as a heading.
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelState {
    pub status: String,
    pub title: String,
    pub subtitle: String,
    pub refresh: String,
    pub back: String,
    #[serde(default)]
    pub refresh_hz: Option<u32>,
    #[serde(default)]
    pub hdr_active: Option<bool>,
    #[serde(default)]
    pub hdr_command: Option<u32>,
    #[serde(default)]
    pub rate_command: Option<u32>,
    pub telemetry: TelemetrySummary,
    pub items: Vec<ControlItem>,
    /// Interface language code (`ru`, `en`, `zh`) the panel must use for its own strings.
    #[serde(default)]
    pub language: Option<String>,
    /// The result of the last action when it needs words (an error or an explanation): the
    /// panel shows it as a banner instead of a message box that would close the panel.
    #[serde(default)]
    pub notice: Option<String>,
    #[serde(default)]
    pub notice_is_error: bool,
    /// A long job (update check) runs in the background: the panel asks again shortly.
    #[serde(default)]
    pub job_running: bool,
    /// The panel may reopen on the tab and scroll position it was closed on.
    #[serde(default)]
    pub restore_state: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DriverTransferResult {
    pub succeeded: bool,
    pub package_count: i32,
    pub reboot_required: bool,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_load_metrics_append_bits_and_keep_earlier_selections_valid() {
        use TrayMetric::*;
        // A selection saved before the utilization icons existed still reads the same.
        assert_eq!([CpuTemperature, BatteryTemperature, Fan1, CpuPower, Fan2].map(TrayMetric::bit), [1, 2, 4, 8, 16]);
        assert_eq!([CpuLoad, GpuLoad, RamLoad].map(TrayMetric::bit), [32, 64, 128]);
        assert_eq!(TrayMetric::MASK, 0xff);
        let mut keys: Vec<_> = TrayMetric::ALL.map(TrayMetric::key).to_vec();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), TrayMetric::ALL.len());
    }

    #[test]
    fn telemetry_accepts_older_json_without_new_fields() {
        let json = r#"{"modeLabel":"Smart","performanceActive":false,"hunterActive":false,
            "chargeLabel":"40–70%","backlightLabel":"off","cpuTemp":50,"batteryTemp":null,
            "fan1Rpm":null,"fan1Target":null,"fan2Rpm":null,"fan2Target":null,"powerLabel":null}"#;
        let telemetry: TelemetrySummary = serde_json::from_str(json).expect("older payload");
        assert_eq!(telemetry.sampled_ticks, None);
        assert_eq!(telemetry.power_watts, None);
    }

    #[test]
    fn snapshot_round_trip_and_bounds() {
        let snap = SensorSnapshot {
            sampled_ticks: now_dotnet_ticks(),
            fan1_rpm: Some(2200),
            fan2_rpm: Some(1900),
            cpu_temp: Some(54),
            battery_temp: Some(31),
            keyboard_backlight_mode: Some(0x04),
            charge_start: Some(40),
            charge_end: Some(70),
            fan1_target_rpm: Some(2300),
            fan2_target_rpm: None,
            performance_mode: Some(1),
        };
        let s = snap.serialize("req1");
        let parsed = SensorSnapshot::try_parse(&s).expect("valid snapshot");
        assert_eq!(parsed, snap);
        assert!(parsed.is_fresh());

        assert!(SensorSnapshot::try_parse("id|-1|0|0|0|0|0|0|0").is_none());
        assert!(SensorSnapshot::try_parse("id|9999999999999999999|0|0|0|0|0|0|0").is_none());
        assert!(SensorSnapshot::try_parse("id|100|1|2").is_none());
    }
}
