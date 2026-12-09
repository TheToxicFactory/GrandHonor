use crate::hw::sensors;
use grandhonor_core::locale::t;
use grandhonor_core::protocol::TrayMetric;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, PostMessageW};

pub fn label(metric: TrayMetric) -> &'static str {
    match metric {
        TrayMetric::CpuTemperature => t("Температура процессора", "CPU temperature", "处理器温度"),
        TrayMetric::BatteryTemperature => t("Температура батареи", "Battery temperature", "电池温度"),
        TrayMetric::Fan1 => t("Вентилятор 1", "Fan 1", "风扇 1"),
        TrayMetric::Fan2 => t("Вентилятор 2", "Fan 2", "风扇 2"),
        TrayMetric::CpuPower => t("Мощность процессора", "CPU package power", "处理器封装功耗"),
        TrayMetric::CpuLoad => t("Загрузка процессора", "CPU utilization", "CPU 使用率"),
        TrayMetric::GpuLoad => t("Загрузка графики", "GPU utilization", "GPU 使用率"),
        TrayMetric::RamLoad => t("Занято памяти", "RAM in use", "内存占用"),
    }
}

fn icon_id(metric: TrayMetric) -> u32 {
    // Keep existing Shell identities. ID 6 belongs to the brightness icon.
    match metric {
        TrayMetric::CpuTemperature => 2,
        TrayMetric::BatteryTemperature => 3,
        TrayMetric::Fan1 => 4,
        TrayMetric::CpuPower => 5,
        TrayMetric::Fan2 => 7,
        TrayMetric::CpuLoad => 8,
        TrayMetric::GpuLoad => 9,
        TrayMetric::RamLoad => 10,
    }
}

/// The utilization icons: read from Windows counters, independent of the HONOR firmware.
const LOADS: u32 = TrayMetric::CpuLoad.bit() | TrayMetric::GpuLoad.bit() | TrayMetric::RamLoad.bit();

static PACKAGE_WATTS_TENTHS: Mutex<Option<(Instant, i32)>> = Mutex::new(None);
static DISPLAY_ON: AtomicBool = AtomicBool::new(true);
static SUSPENDED: AtomicBool = AtomicBool::new(false);
static TOOLTIP: AtomicBool = AtomicBool::new(false);

pub fn set_display_on(on: bool) {
    DISPLAY_ON.store(on, Ordering::Release);
    if on {
        SUSPENDED.store(false, Ordering::Release);
    }
}

pub fn display_on() -> bool {
    DISPLAY_ON.load(Ordering::Acquire) && !SUSPENDED.load(Ordering::Acquire)
}

pub fn observe_sleep_event(event: u32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{PBT_APMRESUMESUSPEND, PBT_APMSUSPEND};
    let suspended = match event {
        PBT_APMSUSPEND => true,
        PBT_APMRESUMESUSPEND => false,
        _ => return false,
    };
    SUSPENDED.swap(suspended, Ordering::AcqRel) != suspended && DISPLAY_ON.load(Ordering::Acquire)
}

/// Coalesces panel-independent timer and hover requests on one WMI apartment.
pub fn request(hwnd: HWND, result_message: u32, tooltip: bool) {
    if !display_on() {
        return;
    }
    static WORK: OnceLock<Option<mpsc::SyncSender<()>>> = OnceLock::new();
    let worker = WORK.get_or_init(|| {
        let raw = hwnd.0 as isize;
        let (send, receive) = mpsc::sync_channel(1);
        std::thread::Builder::new().name("tray-sensors".into()).stack_size(256 * 1024).spawn(move || {
            let _com = crate::hw::com::ComGuard::mta();
            let _session = sensors::keep_session_on_this_thread();
            while receive.recv().is_ok() {
                let tooltip = TOOLTIP.swap(false, Ordering::AcqRel);
                let mask = crate::settings::tray_metrics();
                if display_on() && (tooltip || mask != 0) {
                    if tooltip {
                        // The tooltip shows everything, the slow values included.
                        sensors::refresh_tray(true, true);
                    } else {
                        let shown = |metric: TrayMetric| mask & metric.bit() != 0;
                        sensors::refresh_tray_icons(
                            shown(TrayMetric::CpuTemperature),
                            [shown(TrayMetric::Fan1), shown(TrayMetric::Fan2)],
                            shown(TrayMetric::BatteryTemperature),
                        );
                    }
                    if mask & LOADS != 0 {
                        // Windows counters only; graphics engines are opened only when pinned.
                        sensors::refresh_tray_loads(
                            mask & TrayMetric::CpuLoad.bit() != 0,
                            mask & TrayMetric::GpuLoad.bit() != 0,
                            mask & TrayMetric::RamLoad.bit() != 0,
                        );
                    }
                    if mask & TrayMetric::CpuPower.bit() != 0 {
                        let watts = crate::hw::cpu_power::read_package();
                        if let Ok(mut sample) = PACKAGE_WATTS_TENTHS.lock() {
                            *sample = watts.map(|watts| (Instant::now(), (watts * 10.0).round() as i32));
                        }
                    }
                    unsafe {
                        let _ = PostMessageW(Some(HWND(raw as *mut _)), result_message, WPARAM(tooltip as usize), LPARAM(0));
                    }
                }
            }
        }).ok().map(|_| send)
    });
    if let Some(worker) = worker {
        if tooltip {
            TOOLTIP.store(true, Ordering::Release);
        }
        let _ = worker.try_send(());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct IconState {
    value: Option<i32>,
    /// Memory only: `value` is tenths of a gigabyte in use, not percent.
    gigabytes: bool,
    color: u32,
    size: i32,
    language: grandhonor_core::locale::AppLanguage,
}

impl IconState {
    /// The whole number drawn on the icon.
    fn number(self, metric: TrayMetric) -> Option<i32> {
        if self.gigabytes { self.value.map(rounded_tenths) } else { icon_value(metric, self.value) }
    }
}

fn rounded_tenths(tenths: i32) -> i32 {
    tenths / 10 + i32::from(tenths % 10 >= 5)
}

fn gigabyte_tenths(megabytes: u32) -> i32 {
    ((u64::from(megabytes) * 10 + 512) / 1024) as i32
}

fn memory_value(used_mb: u32, total_mb: u32) -> String {
    let text = |mb| {
        let tenths = gigabyte_tenths(mb);
        format!("{}{}{}", tenths / 10, t(",", ".", "."), tenths % 10)
    };
    format!("{} / {} {}", text(used_mb), text(total_mb), t("ГБ", "GB", "GB"))
}

#[derive(Default)]
pub struct Icons {
    shown: [Option<IconState>; TrayMetric::ALL.len()],
    pub timer_active: bool,
}

impl Icons {
    pub fn contains(id: u32) -> bool {
        TrayMetric::ALL.into_iter().any(|metric| icon_id(metric) == id)
    }

    pub fn registered_mask(&self) -> u32 {
        self.shown.iter().enumerate().fold(0, |mask, (index, slot)| {
            mask | (u32::from(slot.is_some()) << index)
        })
    }

    pub fn is_empty(&self) -> bool {
        self.shown.iter().all(Option::is_none)
    }

    pub fn explorer_restarted(&mut self) {
        self.shown = [None; TrayMetric::ALL.len()];
    }

    pub fn refresh(&mut self, hwnd: HWND, callback: u32, mask: u32, dark: bool, size: i32) {
        let ([cpu, battery, fan1, fan2], watts, [cpu_load, gpu_load, _, ram_load]) = if display_on() {
            let watts = PACKAGE_WATTS_TENTHS.lock().ok().and_then(|sample| {
                sample.filter(|(at, _)| at.elapsed() < Duration::from_secs(3)).map(|(_, watts)| watts)
            });
            (sensors::tray_readings(), watts, sensors::tray_load_readings())
        } else {
            ([None; 4], None, [None; 4])
        };
        let language = grandhonor_core::locale::language();
        for metric in TrayMetric::ALL {
            let slot = &mut self.shown[metric as usize];
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: icon_id(metric),
                ..Default::default()
            };
            if mask & metric.bit() == 0 {
                if slot.is_some() && unsafe { Shell_NotifyIconW(NIM_DELETE, &data) }.as_bool() {
                    *slot = None;
                }
                continue;
            }
            let value = match metric {
                TrayMetric::CpuTemperature => cpu,
                TrayMetric::BatteryTemperature => battery,
                TrayMetric::Fan1 => fan1,
                TrayMetric::Fan2 => fan2,
                TrayMetric::CpuPower => watts,
                TrayMetric::CpuLoad => cpu_load.map(i32::from),
                TrayMetric::GpuLoad => gpu_load.map(i32::from),
                TrayMetric::RamLoad => ram_load.map(i32::from),
            };
            let gigabytes = metric == TrayMetric::RamLoad && crate::settings::ram_in_gigabytes();
            // The percent reading stays the freshness check: a dark screen shows a dash.
            let memory = (gigabytes && value.is_some()).then(crate::hw::utilization::ram_mb).flatten();
            let value = if gigabytes { memory.map(|(used, _)| gigabyte_tenths(used)) } else { value };
            let color = crate::settings::tray_metric_color(metric).rgb(dark);
            let next = IconState { value, gigabytes, color, size, language };
            if *slot == Some(next) {
                continue;
            }
            data.uFlags = NIF_TIP | NIF_SHOWTIP | NIF_MESSAGE;
            let number = next.number(metric);
            let image_changed = slot.is_none_or(|old| {
                old.color != color || old.size != size || old.number(metric) != number
            });
            if image_changed {
                let text = number.map_or_else(|| "-".into(), |number| number.to_string());
                data.hIcon = crate::tray::create_icon_from_bgra(size, &pixels(size, color, &text));
                if data.hIcon.is_invalid() {
                    continue;
                }
                data.uFlags |= NIF_ICON;
            }
            let detail = match memory {
                Some((used, total)) => memory_value(used, total),
                None => tooltip_value(metric, value),
            };
            crate::tray::write_wide(&mut data.szTip, &format!("{} · {detail}", label(metric)));
            data.uCallbackMessage = callback;
            let ok = if image_changed {
                let ok = crate::tray::update_shell_icon(&mut data, slot.is_some());
                unsafe { let _ = DestroyIcon(data.hIcon); }
                ok
            } else {
                unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool()
            };
            if ok {
                *slot = Some(next);
            } else if !image_changed {
                // Recreate with an image on the next tick if Explorer lost the registration.
                *slot = None;
            }
        }
    }
}

fn icon_value(metric: TrayMetric, value: Option<i32>) -> Option<i32> {
    if metric == TrayMetric::CpuPower {
        value.map(rounded_tenths)
    } else {
        value
    }
}

fn tooltip_value(metric: TrayMetric, value: Option<i32>) -> String {
    let Some(value) = value else {
        return t("Нет свежих данных", "No recent reading", "暂无最新读数").into();
    };
    match metric {
        TrayMetric::Fan1 | TrayMetric::Fan2 => format!("{value} {}", t("об/мин", "rpm", "转/分")),
        TrayMetric::CpuPower => format!(
            "{}{}{} {}",
            value / 10, t(",", ".", "."), value % 10, t("Вт", "W", "瓦"),
        ),
        TrayMetric::CpuTemperature | TrayMetric::BatteryTemperature => format!("{value} °C"),
        TrayMetric::CpuLoad | TrayMetric::GpuLoad | TrayMetric::RamLoad => format!("{value}%"),
    }
}

fn pixels(size: i32, color: u32, text: &str) -> Vec<u32> {
    const DIGITS: [[u8; 5]; 10] = [
        [7, 5, 5, 5, 7], [2, 6, 2, 2, 7], [7, 1, 7, 4, 7], [7, 1, 7, 1, 7], [5, 5, 7, 1, 1],
        [7, 4, 7, 1, 7], [7, 4, 7, 5, 7], [7, 1, 1, 1, 1], [7, 5, 7, 5, 7], [7, 5, 7, 1, 7],
    ];
    let width = text.len() as i32 * 4 - 1;
    let vertical_fit = ((size - 4) / 5).max(1);
    let scale_x = ((size - 1) / width).clamp(1, vertical_fit);
    let scale_y = vertical_fit.min(scale_x * 2);
    let mut left = (size - width * scale_x) / 2;
    let top = (size - 5 * scale_y) / 2;
    let mut pixels = vec![0; (size * size) as usize];
    let color = 0xff00_0000 | color;
    for ch in text.bytes() {
        let glyph = match ch {
            b'0'..=b'9' => DIGITS[(ch - b'0') as usize],
            _ => [0, 0, 7, 0, 0],
        };
        for (row, bits) in glyph.into_iter().enumerate() {
            for column in 0..3 {
                if bits & (1 << (2 - column)) != 0 {
                    for dy in 0..scale_y {
                        for dx in 0..scale_x {
                            let x = left + column * scale_x + dx;
                            let y = top + row as i32 * scale_y + dy;
                            if (0..size).contains(&x) && (0..size).contains(&y) {
                                pixels[(y * size + x) as usize] = color;
                            }
                        }
                    }
                }
            }
        }
        left += 4 * scale_x;
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_metrics_keep_shell_identities_and_fan_pins_independent() {
        assert_eq!(TrayMetric::Fan1.bit(), 4);
        assert_eq!(TrayMetric::Fan2.bit(), 16);
        assert_eq!(TrayMetric::CpuPower.bit(), 8);
        assert_eq!(icon_id(TrayMetric::Fan1), 4);
        assert_eq!(icon_id(TrayMetric::Fan2), 7);
        assert_eq!(icon_id(TrayMetric::CpuPower), 5);
        assert!(!Icons::contains(6)); // Brightness.
    }

    #[test]
    fn load_icons_append_stable_bits_ids_and_percent_text() {
        // The five earlier metrics keep their bits, so saved selections still mean the same.
        let earlier = [TrayMetric::CpuTemperature, TrayMetric::BatteryTemperature, TrayMetric::Fan1, TrayMetric::CpuPower, TrayMetric::Fan2];
        assert_eq!(earlier.map(TrayMetric::bit), [1, 2, 4, 8, 16]);
        assert_eq!(TrayMetric::MASK, 0xff);
        assert_eq!(LOADS, 0b1110_0000);
        let mut ids: Vec<_> = TrayMetric::ALL.into_iter().map(icon_id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), TrayMetric::ALL.len());
        assert!(!ids.contains(&6) && !ids.contains(&1)); // Brightness and the main icon.
        for metric in [TrayMetric::CpuLoad, TrayMetric::GpuLoad, TrayMetric::RamLoad] {
            assert_eq!(icon_value(metric, Some(100)), Some(100));
            assert_eq!(tooltip_value(metric, Some(37)), "37%");
            assert_eq!(pixels(16, 0xffffff, "100").len(), 256);
        }
    }

    #[test]
    fn memory_icon_shows_whole_gigabytes_and_the_tooltip_both_amounts() {
        let state = IconState {
            value: Some(gigabyte_tenths(12_698)), gigabytes: true, color: 0, size: 16,
            language: grandhonor_core::locale::language(),
        };
        assert_eq!(state.number(TrayMetric::RamLoad), Some(12));
        assert_eq!(IconState { gigabytes: false, value: Some(39), ..state }.number(TrayMetric::RamLoad), Some(39));
        let tip = memory_value(12_698, 32_256).replace(',', ".");
        assert!(tip.starts_with("12.4 / 31.5 "), "{tip}");
    }

    #[test]
    fn tray_metric_icons_use_integer_digits_at_standard_size() {
        for (metric, value, text) in [
            (TrayMetric::CpuTemperature, 48, "48"),
            (TrayMetric::BatteryTemperature, 33, "33"),
            (TrayMetric::Fan1, 0, "0"),
            (TrayMetric::Fan2, 2719, "2719"),
            (TrayMetric::CpuPower, 126, "13"),
        ] {
            assert_eq!(icon_value(metric, Some(value)).map(|n| n.to_string()).as_deref(), Some(text));
        }
        assert_eq!(icon_value(TrayMetric::Fan1, None), None);
        assert!(tooltip_value(TrayMetric::Fan2, Some(2719)).starts_with("2719 "));
        let image = pixels(16, 0xffffff, "2719");
        // All four 3-pixel glyphs fit in the 16-pixel icon with one empty column between them.
        for x in [0, 4, 8, 12] {
            assert!((x..x + 3).any(|column| (0..16).any(|y| image[y * 16 + column] != 0)));
        }
        for x in [3, 7, 11, 15] {
            assert!((0..16).all(|y| image[y * 16 + x] == 0));
        }
    }
}
