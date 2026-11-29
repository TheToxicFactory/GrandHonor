//! Extras of the Saver power profile beyond the processor and scheme settings
//! (`cpu_profile`): the lowest refresh rate, brightness at most 50 %, the screen off after
//! 2 minutes, HDR off and the keyboard light off. What was there before is remembered in memory
//! and put back when another profile is chosen, the charger changes the profile, or GrandHonor
//! quits. Nothing runs between changes.

use std::sync::Mutex;

const BRIGHTNESS_CAP: u32 = 50;
const SCREEN_OFF_SECONDS: u32 = 120;

#[derive(Default)]
struct Before {
    ac: bool,
    refresh: Option<u32>,
    brightness: Option<u32>,
    screen_off: Option<u32>,
    hdr: bool,
    backlight: Option<grandhonor_core::protocol::BacklightLevel>,
    /// Wi-Fi adapter's driver key and its MIMO power save and U-APSD values before Saver.
    wifi: Option<(String, Option<String>, Option<String>)>,
    /// Bluetooth was on and Saver turned it off (nothing was connected).
    bluetooth_off: bool,
}

/// Any Bluetooth device (classic or LE) connected right now.
fn bluetooth_in_use() -> bool {
    use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice};
    use windows::Devices::Enumeration::DeviceInformation;
    let connected = |selector: windows::core::Result<windows::core::HSTRING>| -> bool {
        selector
            .and_then(|aqs| DeviceInformation::FindAllAsyncAqsFilter(&aqs)?.get())
            .and_then(|list| list.Size())
            // Unknown: assume in use, never cut a device off.
            .map_or(true, |count| count > 0)
    };
    connected(BluetoothDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected))
        || connected(BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected))
}

/// Turns the Bluetooth radio on or off; returns whether it was on before (None: no radio).
fn set_bluetooth(on: bool) -> Option<bool> {
    use windows::Devices::Radios::{Radio, RadioKind, RadioState};
    let radios = Radio::GetRadiosAsync().ok()?.get().ok()?;
    let radio = (0..radios.Size().ok()?).filter_map(|i| radios.GetAt(i).ok()).find(|r| r.Kind().ok() == Some(RadioKind::Bluetooth))?;
    let was_on = radio.State().ok()? == RadioState::On;
    if was_on != on {
        let target = if on { RadioState::On } else { RadioState::Off };
        if radio.SetStateAsync(target).ok()?.get().ok()? != windows::Devices::Radios::RadioAccessStatus::Allowed {
            crate::log::error("Saver: Windows did not allow switching Bluetooth");
        }
    }
    Some(was_on)
}

/// Driver keywords of Intel Wi-Fi adapters: MIMO power save 1 = static SMPS (one antenna
/// chain), U-APSD 1 = on (sleep between packets where the router supports it).
const MIMO: &str = "MIMOPowerSaveMode";
const UAPSD: &str = "uAPSDSupport";

/// The network adapter whose driver offers MIMO power save (the Wi-Fi card).
fn wifi_key() -> Option<String> {
    (0..64).map(|i| format!(r"SYSTEM\CurrentControlSet\Control\Class\{{4d36e972-e325-11ce-bfc1-08002be10318}}\{i:04}"))
        .find(|key| crate::settings::read_hklm_string(key, MIMO).is_some())
}

/// Writes both values; the driver reads them the next time the adapter starts (after sleep,
/// a reconnect or a restart). Restarting it here dropped Wi-Fi for 2–3 s and every restart's
/// device notifications left host handles behind (measured about +15 per Saver cycle).
fn set_wifi(key: &str, mimo: &str, uapsd: &str) {
    let ok = crate::settings::write_hklm_string(key, MIMO, mimo) & crate::settings::write_hklm_string(key, UAPSD, uapsd);
    if !ok {
        crate::log::error("Saver: Wi-Fi power options not written");
    }
}

static ACTIVE: Mutex<Option<Before>> = Mutex::new(None);

/// Called after every profile change (on its own thread: display calls take a moment).
/// One worker thread for every profile change (COM set up once): a new thread per change left
/// Windows event handles behind each time (measured about +38 per Saver cycle).
pub fn follow(saver: bool, ac: bool) {
    static WORKER: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<(bool, bool)>>> = std::sync::OnceLock::new();
    let sender = WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<(bool, bool)>();
        let _ = std::thread::Builder::new().name("saver".into()).spawn(move || {
            let _com = super::com::ComGuard::mta();
            // Ends with the process (the sender lives in a static).
            while let Ok((saver, ac)) = rx.recv() {
                apply(saver, ac);
            }
        });
        std::sync::Mutex::new(tx)
    });
    if let Ok(tx) = sender.lock() {
        let _ = tx.send((saver, ac));
    }
}

fn apply(saver: bool, ac: bool) {
    let Ok(mut active) = ACTIVE.lock() else { return };
    match (saver, active.is_some()) {
        (true, false) => *active = Some(enter(ac)),
        (false, true) => {
            if let Some(before) = active.take() {
                leave(before);
            }
        }
        // Saver on the other source too: the screen-off time belongs to that source.
        (true, true) if active.as_ref().is_some_and(|b| b.ac != ac) => {
            if let Some(before) = active.take() {
                leave(before);
            }
            *active = Some(enter(ac));
        }
        _ => {}
    }
}

/// GrandHonor quits: put back what Saver changed.
pub fn restore_on_exit() {
    let Some(before) = ACTIVE.lock().ok().and_then(|mut a| a.take()) else { return };
    // On its own COM thread (WinRT waits must not run on the window thread), at most 3 s:
    // quitting must never hang.
    let (done, wait) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("saver-restore".into()).spawn(move || {
        let _com = super::com::ComGuard::mta();
        leave(before);
        let _ = done.send(());
    });
    let _ = wait.recv_timeout(std::time::Duration::from_secs(3));
}

fn enter(ac: bool) -> Before {
    let display = super::display::current_rate();
    let lowest = super::display::rates().and_then(|(rates, _)| rates.into_iter().min());
    // Read now, not from the panel's cache: a stale low value would skip the cap.
    let brightness = super::wmi::display_brightness_now();
    let screen_off = super::display::display_timeouts().and_then(|(on_ac, on_dc)| if ac { on_ac } else { on_dc });
    let hdr = super::display_hdr::status().is_some_and(|s| s.enabled);
    let backlight = crate::settings::keyboard_backlight();
    let wifi = wifi_key().map(|key| {
        let mimo = crate::settings::read_hklm_string(&key, MIMO);
        let uapsd = crate::settings::read_hklm_string(&key, UAPSD);
        (key, mimo, uapsd)
    });
    if let Some((key, mimo, uapsd)) = &wifi
        && (mimo.as_deref() != Some("1") || uapsd.as_deref() != Some("1"))
    {
        set_wifi(key, "1", "1");
    }
    // Bluetooth off only while nothing uses it (headphones, mouse, keyboard stay connected).
    let bluetooth_off = !bluetooth_in_use() && set_bluetooth(false) == Some(true);
    let before = Before { ac, refresh: display, brightness, screen_off, hdr, backlight, wifi, bluetooth_off };

    if let Some(hz) = lowest.filter(|hz| Some(*hz) != display) {
        let _ = super::display::set_refresh_rate(hz);
    }
    if brightness.is_some_and(|b| b > BRIGHTNESS_CAP) {
        let ok = super::wmi::set_wmi_brightness(BRIGHTNESS_CAP);
        crate::log::info(&format!("Saver: brightness {:?} -> {BRIGHTNESS_CAP} ({})", brightness, if ok { "ok" } else { "failed" }));
    } else {
        crate::log::info(&format!("Saver: brightness {brightness:?}, no cap needed"));
    }
    if screen_off.is_none_or(|s| s == 0 || s > SCREEN_OFF_SECONDS) {
        let _ = super::display::set_display_timeout(ac, SCREEN_OFF_SECONDS);
    }
    if hdr && let Err(err) = super::display_hdr::set_manual(false) {
        crate::log::error(&format!("Saver: HDR stayed on: {err}"));
    }
    if backlight.is_some_and(|l| l != grandhonor_core::protocol::BacklightLevel::Off) {
        let _ = super::backlight::set_backlight_level(grandhonor_core::protocol::BacklightLevel::Off);
    }
    // A refresh-rate change makes the driver set the backlight again a moment later: check
    // once more and put the cap back if it was undone.
    if brightness.is_some_and(|b| b > BRIGHTNESS_CAP) {
        std::thread::sleep(std::time::Duration::from_millis(1_500));
        let now = super::wmi::display_brightness_now();
        if now.is_some_and(|b| b > BRIGHTNESS_CAP) {
            let ok = super::wmi::set_wmi_brightness(BRIGHTNESS_CAP);
            crate::log::info(&format!("Saver: brightness reset to {now:?} after the mode change, capped again ({})", if ok { "ok" } else { "failed" }));
        }
    }
    crate::log::info("Saver extras on");
    before
}

fn leave(before: Before) {
    if let Some(hz) = before.refresh {
        let _ = super::display::set_refresh_rate(hz);
    }
    // Brightness only if the user did not change it since (it is still at the cap).
    if let Some(level) = before.brightness
        && super::wmi::display_brightness_now() == Some(BRIGHTNESS_CAP.min(level))
    {
        let _ = super::wmi::set_wmi_brightness(level);
    }
    if let Some(seconds) = before.screen_off
        && super::display::display_timeouts()
            .and_then(|(on_ac, on_dc)| if before.ac { on_ac } else { on_dc })
            == Some(SCREEN_OFF_SECONDS)
    {
        let _ = super::display::set_display_timeout(before.ac, seconds);
    }
    if before.hdr {
        let _ = super::display_hdr::set_manual(true);
    }
    if let Some(level) = before.backlight
        && level != grandhonor_core::protocol::BacklightLevel::Off
    {
        let _ = super::backlight::set_backlight_level(level);
    }
    if let Some((key, Some(mimo), Some(uapsd))) = &before.wifi
        && (mimo != "1" || uapsd != "1")
    {
        set_wifi(key, mimo, uapsd);
    }
    if before.bluetooth_off {
        let _ = set_bluetooth(true);
    }
    crate::log::info("Saver extras off");
}
