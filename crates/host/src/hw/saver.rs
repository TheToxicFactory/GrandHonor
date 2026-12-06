//! Temporary Saver extras and their durable, identity-bound recovery journal.
//! Every original is saved before its first write. Recovery never targets the current
//! device/plan by accident and never overwrites a value the user changed afterwards.

use super::saver_journal::{Backend, Journal, Resource, Value, WifiProperty};
use crate::settings::{self, StoredValue};
use grandhonor_core::{locale::t, protocol::BacklightLevel};
use std::sync::{Mutex, OnceLock, atomic::{AtomicBool, Ordering}, mpsc};
use std::thread::JoinHandle;
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows_core::HSTRING;

const JOURNAL_KEY: &str = "SaverRecoveryV1";
const BRIGHTNESS_CAP: u32 = 50;
const SCREEN_OFF_SECONDS: u32 = 120;
const MIMO: &str = "MIMOPowerSaveMode";
const UAPSD: &str = "uAPSDSupport";

static STOPPED: AtomicBool = AtomicBool::new(false);
static STATUS: Mutex<Option<String>> = Mutex::new(None);

/// A cheap status snapshot for the panel; no Windows/firmware calls on the UI thread.
pub fn recovery_status() -> Option<String> {
    let errors: Vec<_> = [STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        super::display_hdr::recovery_status(), super::cpu_profile::recovery_status(),
        super::cpu_limit::recovery_status(), settings::store::last_error()].into_iter().flatten().collect();
    (!errors.is_empty()).then(|| errors.join("\n"))
}

fn report(error: Option<String>) {
    let mut status = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    let next = error.map(|err| format!("{} {err}", t("Не все параметры Saver применены или восстановлены:", "Some Saver settings could not be applied or restored:", "部分 Saver 设置未能应用或恢复：")));
    if *status != next {
        if let Some(err) = &next { crate::log::error(err); }
        *status = next;
        crate::panel_host::invalidate_state();
    }
}

fn machine_id() -> Result<String, String> {
    settings::read_hklm_string(r"SOFTWARE\Microsoft\Cryptography", "MachineGuid")
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(|s| s.to_ascii_lowercase()).ok_or("Computer identity is unavailable".into())
}

fn save(journal: &Journal) -> Result<(), String> {
    let value = if journal.entries.is_empty() { None } else {
        Some(StoredValue::Text(serde_json::to_string(journal).map_err(|e| e.to_string())?))
    };
    if settings::store::set(JOURNAL_KEY, value) { Ok(()) }
    else { Err("Cannot save Saver recovery state; no further changes were made".into()) }
}

fn load() -> Result<Journal, String> {
    let machine = machine_id()?;
    let stored = settings::store::get_checked(JOURNAL_KEY)?;
    match stored {
        None => Ok(Journal::new(machine)),
        Some(StoredValue::Text(text)) if text.len() <= 65536 => {
            let journal: Journal = serde_json::from_str(&text).map_err(|_| "Saver recovery journal is unreadable; originals were preserved")?;
            journal.validate(&machine)?;
            Ok(journal)
        }
        _ => Err("Saver recovery journal is unreadable; originals were preserved".into()),
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Target { ac: bool, scheme: Option<String> }
struct Runtime { journal: Result<Journal, String>, active: Option<Target> }
fn runtime() -> &'static Mutex<Runtime> {
    static STATE: OnceLock<Mutex<Runtime>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(Runtime { journal: load(), active: None }))
}

struct Worker { sender: mpsc::Sender<Command>, join: JoinHandle<()> }
enum Command { Follow(bool, Target), Retry, Stop }
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);

/// Queued off the profile/controller lock: the worker alone owns Saver effects.
pub fn follow(saver: bool, ac: bool) {
    let target = Target { ac, scheme: super::cpu_profile::active_scheme_id().map(|g| format!("{g:?}")) };
    enqueue(Command::Follow(saver, target));
}

fn enqueue(command: Command) {
    let mut slot = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    if STOPPED.load(Ordering::Acquire) { return; }
    if slot.is_none() {
        let (sender, receiver) = mpsc::channel();
        let joined = std::thread::Builder::new().name("saver".into()).spawn(move || {
            let _com = super::com::ComGuard::mta();
            while let Ok(mut command) = receiver.recv() {
                // Prefer the latest request; always honor Stop even if more work was queued.
                while !matches!(command, Command::Stop) {
                    match receiver.try_recv() { Ok(next) => command = next, Err(_) => break }
                }
                match command {
                    Command::Follow(saver, target) if !STOPPED.load(Ordering::Acquire) => apply(saver, target),
                    Command::Follow(..) => {},
                    Command::Retry if !STOPPED.load(Ordering::Acquire) => {
                        if super::power::linked() {
                            // Reconcile enqueues the matching Saver follow after the CPU
                            // transaction. No Saver runtime/worker lock is held here.
                            let _ = super::power::reconcile(true);
                        } else {
                            let _ = super::power::if_legacy(super::cpu_profile::apply);
                            let target = Target { ac: super::power::current_source().unwrap_or(false),
                                scheme: super::cpu_profile::active_scheme_id().map(|g| format!("{g:?}")) };
                            apply(false, target);
                        }
                    }
                    Command::Retry => {},
                    Command::Stop => { restore_impl(); break; }
                }
            }
        });
        match joined {
            Ok(join) => *slot = Some(Worker { sender, join }),
            Err(err) => { report(Some(format!("Cannot start Saver worker: {err}"))); return; }
        }
    }
    if slot.as_ref().is_some_and(|worker| worker.sender.send(command).is_err()) {
        report(Some("Saver worker stopped unexpectedly; recovery will be retried on restart".into()));
    }
}

/// Retry the current requested CPU/Saver/HDR state through the existing serial worker.
/// A legacy Windows Efficiency mode does not start Saver extras. No hardware wait in caller.
pub fn retry_pending() { enqueue(Command::Retry); }

fn apply(saver: bool, target: Target) {
    let mut state = runtime().lock().unwrap_or_else(|e| e.into_inner());
    let transition = state.active.as_ref() != Some(&target) || !saver;
    let mut errors = Vec::new();
    if transition {
        if let Ok(journal) = &mut state.journal {
            if let Err(err) = journal.restore(&mut WindowsBackend, save) { errors.push(err); }
        }
        if !saver && let Err(err) = super::display_hdr::set_saver(false) { errors.push(err); }
        state.active = None;
    } else if let Ok(journal) = &mut state.journal
        && let Err(err) = journal.retry_restore(&mut WindowsBackend, save)
    {
        errors.push(err);
    }
    match &mut state.journal {
        Err(err) => errors.push(err.clone()),
        Ok(journal) if saver => {
            let targets = capture_targets(&journal.machine, &target);
            if let Err(err) = journal.apply(&mut WindowsBackend, targets, save) { errors.push(err); }
            if journal.entries.iter().any(|entry| entry.restoring) {
                errors.push("Original values are still waiting for their saved device or power scheme".into());
            }
            // HDR ownership is independently durable. Always set Saver's constraint, even
            // when HDR was already off, so an AC/program policy cannot turn it on underneath.
            if let Err(err) = super::display_hdr::set_saver(true) { errors.push(err); }
            state.active = Some(target);
        }
        Ok(_) => {},
    }
    report((!errors.is_empty()).then(|| errors.join("; ")));
    crate::panel_host::invalidate_state();
}

fn restore_impl() -> bool {
    let mut state = runtime().lock().unwrap_or_else(|e| e.into_inner());
    state.active = None;
    let result = match &mut state.journal {
        Ok(journal) => journal.restore(&mut WindowsBackend, save),
        Err(err) => Err(err.clone()),
    };
    report(result.as_ref().err().cloned());
    // Startup must restore the previous policy's baseline before the current policy starts.
    let hdr = super::display_hdr::recover_at_start();
    result.is_ok() && hdr
}

/// Startup/uninstall recovery runs in MTA before any automatic profile services begin.
pub fn recover_pending() -> bool {
    match std::thread::Builder::new().name("saver-recovery".into()).spawn(|| {
        let _com = super::com::ComGuard::mta();
        restore_impl()
    }) {
        Ok(join) => join.join().unwrap_or(false),
        Err(err) => { report(Some(format!("Cannot start recovery: {err}"))); false }
    }
}

/// Quiesce, wake and join before the final restore. No controller/state lock is held while
/// joining. If Windows itself hangs, the host's shutdown watchdog leaves durable originals.
pub fn restore_on_exit() {
    let worker = {
        let mut slot = WORKER.lock().unwrap_or_else(|e| e.into_inner());
        STOPPED.store(true, Ordering::Release);
        slot.take()
    };
    if let Some(worker) = worker {
        let _ = worker.sender.send(Command::Stop);
        if worker.join.join().is_err() { report(Some("Saver worker failed; recovery will be retried on restart".into())); }
    } else { let _ = recover_pending(); }
}

fn built_in_monitor() -> Option<String> {
    super::display::monitor_path(&super::display::built_in_path()?)
}
fn require_monitor(id: &str) -> Result<(), String> {
    if built_in_monitor().as_deref() == Some(id) { Ok(()) }
    else { Err("The saved built-in display is unavailable; its original values are retained".into()) }
}
fn keyboard_level() -> Option<BacklightLevel> {
    super::wmi::with_shared_session(|s| s.call(0x0000_1306)).ok()
        .and_then(|values| values.get(1).copied()).and_then(|v| BacklightLevel::from_wmi_byte(v as i32))
}
fn level_code(level: BacklightLevel) -> u32 {
    match level { BacklightLevel::Off => 0, BacklightLevel::Low => 1, BacklightLevel::High => 2 }
}
fn level_from_code(value: u32) -> Option<BacklightLevel> {
    match value { 0 => Some(BacklightLevel::Off), 1 => Some(BacklightLevel::Low), 2 => Some(BacklightLevel::High), _ => None }
}
fn wifi_keys() -> impl Iterator<Item = String> {
    (0..256).map(|i| format!(r"SYSTEM\CurrentControlSet\Control\Class\{{4d36e972-e325-11ce-bfc1-08002be10318}}\{i:04}"))
}
fn wifi_key(id: &str) -> Option<String> {
    wifi_keys().find(|key| settings::read_hklm_string(key, "NetCfgInstanceId").is_some_and(|current| current.eq_ignore_ascii_case(id)))
}
fn wifi_name(property: WifiProperty) -> &'static str { match property { WifiProperty::Mimo => MIMO, WifiProperty::Uapsd => UAPSD } }

/// Any Bluetooth device (classic or LE) connected now; unknown is conservatively in use.
fn bluetooth_in_use() -> bool {
    use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice};
    use windows::Devices::Enumeration::DeviceInformation;
    let connected = |selector: windows::core::Result<HSTRING>| -> bool {
        selector.and_then(|aqs| DeviceInformation::FindAllAsyncAqsFilter(&aqs)?.get()).and_then(|list| list.Size()).map_or(true, |count| count > 0)
    };
    connected(BluetoothDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected))
        || connected(BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected))
}
fn bluetooth_ids() -> Vec<String> {
    use windows::Devices::Enumeration::DeviceInformation;
    let list = Radio::GetDeviceSelector().and_then(|aqs| DeviceInformation::FindAllAsyncAqsFilter(&aqs)?.get());
    let Ok(list) = list else { return Vec::new() };
    (0..list.Size().unwrap_or(0)).filter_map(|i| list.GetAt(i).ok()?.Id().ok().map(|id| id.to_string()))
        .filter(|id| bluetooth_radio(id).is_ok()).collect()
}
fn bluetooth_radio(id: &str) -> Result<Radio, String> {
    let radio = Radio::FromIdAsync(&HSTRING::from(id)).and_then(|op| op.get()).map_err(|e| e.to_string())?;
    if radio.Kind().map_err(|e| e.to_string())? != RadioKind::Bluetooth { return Err("The saved Bluetooth radio is unavailable".into()); }
    Ok(radio)
}

fn capture_targets(machine: &str, target: &Target) -> Vec<(Resource, Value)> {
    let mut targets = Vec::new();
    if let Some(monitor) = built_in_monitor() {
        if let Some(hz) = super::display::rates().and_then(|(rates, _)| rates.into_iter().min()) {
            targets.push((Resource::Refresh { monitor: monitor.clone() }, Value::Number(hz)));
        }
        if super::wmi::display_brightness_now().is_some_and(|v| v > BRIGHTNESS_CAP) {
            targets.push((Resource::Brightness { monitor }, Value::Number(BRIGHTNESS_CAP)));
        }
    }
    if let Some(scheme) = &target.scheme
        && let Some(guid) = super::cpu_profile::parse_guid(scheme)
        && super::display::read_timeout(&guid, target.ac).is_some_and(|v| v == 0 || v > SCREEN_OFF_SECONDS)
    {
        targets.push((Resource::ScreenTimeout { scheme: scheme.clone(), ac: target.ac }, Value::Number(SCREEN_OFF_SECONDS)));
    }
    if keyboard_level().is_some_and(|v| v != BacklightLevel::Off) {
        targets.push((Resource::Backlight { machine: machine.into() }, Value::Number(0)));
    }
    if let Some(adapter) = wifi_keys().find(|key| settings::read_hklm_string(key, MIMO).is_some())
        .and_then(|key| settings::read_hklm_string(&key, "NetCfgInstanceId"))
    {
        for property in [WifiProperty::Mimo, WifiProperty::Uapsd] {
            targets.push((Resource::Wifi { adapter: adapter.clone(), property }, Value::Text(Some("1".into()))));
        }
    }
    if !bluetooth_in_use() {
        for id in bluetooth_ids() { targets.push((Resource::Bluetooth { id }, Value::Switch(false))); }
    }
    targets
}

struct WindowsBackend;
impl Backend for WindowsBackend {
    fn read(&mut self, resource: &Resource) -> Result<Value, String> {
        match resource {
            Resource::Refresh { monitor } => { require_monitor(monitor)?; super::display::current_rate().map(Value::Number).ok_or("Cannot read display refresh rate".into()) }
            Resource::Brightness { monitor } => { require_monitor(monitor)?; super::wmi::display_brightness_now().map(Value::Number).ok_or("Cannot read display brightness".into()) }
            Resource::ScreenTimeout { scheme, ac } => {
                let guid = super::cpu_profile::parse_guid(scheme).ok_or("Invalid saved power scheme")?;
                super::display::read_timeout(&guid, *ac).map(Value::Number).ok_or("The saved power scheme is unavailable".into())
            }
            Resource::Backlight { machine } => {
                if machine_id()? != *machine { return Err("Keyboard identity changed".into()); }
                keyboard_level().map(|v| Value::Number(level_code(v))).ok_or("Cannot read keyboard backlight".into())
            }
            Resource::Wifi { adapter, property } => {
                let key = wifi_key(adapter).ok_or("The saved Wi-Fi adapter is unavailable")?;
                settings::read_hklm_optional_string(&key, wifi_name(*property)).map(Value::Text)
            }
            Resource::Bluetooth { id } => {
                match bluetooth_radio(id)?.State().map_err(|e| e.to_string())? {
                    RadioState::On => Ok(Value::Switch(true)), RadioState::Off => Ok(Value::Switch(false)),
                    _ => Err("Bluetooth radio state is not available".into()),
                }
            }
        }
    }
    fn write(&mut self, resource: &Resource, value: &Value) -> Result<(), String> {
        let ok = match (resource, value) {
            (Resource::Refresh { monitor }, Value::Number(hz)) => { require_monitor(monitor)?; super::display::set_refresh_rate(*hz) }
            (Resource::Brightness { monitor }, Value::Number(level)) => { require_monitor(monitor)?; super::wmi::set_wmi_brightness(*level) }
            (Resource::ScreenTimeout { scheme, ac }, Value::Number(seconds)) => {
                let guid = super::cpu_profile::parse_guid(scheme).ok_or("Invalid saved power scheme")?;
                super::display::set_timeout_for_scheme(&guid, *ac, *seconds)
            }
            (Resource::Backlight { machine }, Value::Number(level)) => {
                if machine_id()? != *machine { return Err("Keyboard identity changed".into()); }
                super::backlight::set_backlight_level(level_from_code(*level).ok_or("Invalid saved backlight")?).is_ok()
            }
            (Resource::Wifi { adapter, property }, Value::Text(text)) => {
                let key = wifi_key(adapter).ok_or("The saved Wi-Fi adapter is unavailable")?;
                match text { Some(text) => settings::write_hklm_string(&key, wifi_name(*property), text), None => settings::delete_hklm_value(&key, wifi_name(*property)) }
            }
            (Resource::Bluetooth { id }, Value::Switch(on)) => {
                // Recheck the connection immediately before an off request.
                if !on && bluetooth_in_use() { return Err("Bluetooth is in use; the radio was left on".into()); }
                bluetooth_radio(id)?.SetStateAsync(if *on { RadioState::On } else { RadioState::Off })
                    .and_then(|op| op.get()).map_err(|e| e.to_string())? == RadioAccessStatus::Allowed
            }
            _ => return Err("Invalid Saver resource value".into()),
        };
        if !ok { return Err(format!("Windows refused the Saver change for {resource:?}")); }
        // WinRT radio transitions and WMI firmware writes can complete just after return.
        for attempt in 0..3 {
            if self.read(resource).as_ref() == Ok(value) {
                crate::panel_host::invalidate_state();
                return Ok(());
            }
            if attempt < 2 { std::thread::sleep(std::time::Duration::from_millis(100)); }
        }
        Err(format!("Windows did not confirm the Saver change for {resource:?}"))
    }
}
