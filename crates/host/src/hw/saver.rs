//! Reversible peripheral savings. One event-driven COM worker owns the devices.
use super::profile_options::{Extras, Screen};
use grandhonor_core::protocol::BacklightLevel;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};

const KEYBOARD_BACKLIGHT_GET: u64 = 0x0000_1306;
const MIMO: &str = "MIMOPowerSaveMode";
const UAPSD: &str = "uAPSDSupport";
// Originals are written to these settings before a device is touched and removed once they are
// back, so a crash or kill while a profile is active cannot leave the changes behind.
const KEYBOARD_OWNER: &str = "SaverKeyboardOwner";
const MIMO_OWNER: &str = "SaverWifiMimoOwner";
const UAPSD_OWNER: &str = "SaverWifiUapsdOwner";
const BLUETOOTH_OWNER: &str = "SaverBluetoothOwner";

#[derive(Default)]
struct Before {
    keyboard: Keyboard,
    wifi: Option<Wifi>,
    bluetooth: Option<RadioState>,
}

#[derive(Default)]
struct Keyboard {
    original: Option<BacklightLevel>,
    active: bool,
    revision: u64,
    /// Saves (Some) or forgets (None) the original; unset in unit tests.
    persist: Option<fn(Option<&BacklightLevel>) -> bool>,
}

fn level_code(level: BacklightLevel) -> i32 {
    match level {
        BacklightLevel::Off => 0x02,
        BacklightLevel::Low => 0x03,
        BacklightLevel::High => 0x04,
    }
}

fn persist_keyboard(level: Option<&BacklightLevel>) -> bool {
    crate::settings::save_saver_owner(KEYBOARD_OWNER, level.map(|l| level_code(*l).to_string()).as_deref())
}

fn persist_text(name: &str, value: Option<String>) -> bool {
    crate::settings::save_saver_owner(name, value.as_deref())
}

impl Before {
    /// Starts from what an earlier run left owing, so the first request restores or keeps it.
    fn load() -> Self {
        let mut before = Self::default();
        before.keyboard.persist = Some(persist_keyboard);
        if let Some(level) = crate::settings::saver_owner(KEYBOARD_OWNER)
            .and_then(|text| text.parse::<i32>().ok())
            .and_then(BacklightLevel::from_wmi_byte)
        {
            before.keyboard.original = Some(level);
            before.keyboard.active = true;
            before.keyboard.revision = super::backlight::level_revision();
        }
        let wifi = |name: &str| {
            parse_wifi_owner(&crate::settings::saver_owner(name)?)
        };
        let (mimo, uapsd) = (wifi(MIMO_OWNER), wifi(UAPSD_OWNER));
        if let Some(key) = mimo.as_ref().or(uapsd.as_ref()).map(|(key, _)| key.clone()) {
            before.wifi = Some(Wifi {
                key,
                mimo: mimo.map(|(_, value)| value),
                uapsd: uapsd.map(|(_, value)| value),
            });
        }
        before.bluetooth = match crate::settings::saver_owner(BLUETOOTH_OWNER).as_deref() {
            Some("on") => Some(RadioState::On),
            Some("off") => Some(RadioState::Off),
            _ => None,
        };
        before
    }
}

/// Whether the adapter still carries a saving value this module writes although no journal
/// records it: an older build could leave it behind, and "keep current" has to end it, so the
/// worker must run even when nothing else asks for it.
fn leftover_saving() -> bool {
    wifi_key().is_some_and(|key| {
        [MIMO, UAPSD]
            .iter()
            .any(|name| crate::settings::read_hklm_string(&key, name).as_deref() == Some(SAVING))
    })
}

fn journal_present() -> bool {
    [KEYBOARD_OWNER, MIMO_OWNER, UAPSD_OWNER, BLUETOOTH_OWNER]
        .iter()
        .any(|name| crate::settings::saver_owner(name).is_some())
}

struct Wifi {
    key: String,
    mimo: Option<String>,
    uapsd: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    Ready,
    Pending,
    Failed,
}

#[derive(Clone, Copy)]
struct Request {
    generation: u64,
    options: Extras,
}

struct Progress {
    generation: u64,
    status: Status,
    keyboard_requested: bool,
    keyboard_held: bool,
}

static PROGRESS: Mutex<Progress> = Mutex::new(Progress {
    generation: 0,
    status: Status::Ready,
    keyboard_requested: false,
    keyboard_held: false,
});
static ON_CHANGED: OnceLock<Arc<dyn Fn() + Send + Sync>> = OnceLock::new();
static WORKER: Mutex<Option<mpsc::Sender<Request>>> = Mutex::new(None);
static ACTIVE: Mutex<Option<Before>> = Mutex::new(None);
static STOPPED: AtomicBool = AtomicBool::new(false);

pub(super) fn status() -> Status {
    PROGRESS.lock().map_or(Status::Failed, |state| state.status)
}

/// Read under backlight::with_level_access before any automatic level write.
pub(super) fn keyboard_overridden() -> bool {
    let progress = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
    progress.keyboard_requested || progress.keyboard_held
}

pub(super) fn on_changed(callback: Arc<dyn Fn() + Send + Sync>) {
    let _ = ON_CHANGED.set(callback);
}

fn finish(request: Request, result: Status) {
    let mut progress = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
    if progress.generation != request.generation {
        return;
    }
    progress.status = result;
    drop(progress);
    if let Some(callback) = ON_CHANGED.get() {
        callback();
    }
}

pub fn follow(options: Extras) {
    if STOPPED.load(Ordering::Acquire) {
        return;
    }
    let mut sender = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    if sender.is_none()
        && options == Extras::default()
        && status() == Status::Ready
        && !journal_present()
        && !leftover_saving()
    {
        return;
    }
    let request = {
        let mut progress = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
        progress.generation = progress.generation.wrapping_add(1);
        progress.status = Status::Pending;
        progress.keyboard_requested = options.keyboard;
        Request {
            generation: progress.generation,
            options,
        }
    };
    if sender.is_none() {
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("saver".into())
            .spawn(move || run(rx))
        {
            Ok(_) => *sender = Some(tx),
            Err(error) => {
                crate::log::error_with("Could not start the peripheral profile worker", &error)
            }
        }
    }
    if sender.as_ref().is_some_and(|tx| tx.send(request).is_ok()) {
        return;
    }
    *sender = None;
    drop(sender);
    finish(request, Status::Failed);
}

fn run(rx: mpsc::Receiver<Request>) {
    let _com = super::com::ComGuard::mta();
    while let Ok(mut request) = rx.recv() {
        for latest in rx.try_iter() {
            request = latest;
        }
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if STOPPED.load(Ordering::Acquire) {
            return;
        }
        let ok = apply(active.get_or_insert_with(Before::load), request.options);
        drop(active);
        finish(request, if ok { Status::Ready } else { Status::Failed });
    }
}

/// `reconcile_release` without a store, for the unit tests.
#[cfg(test)]
fn release_value<T: PartialEq + Clone>(
    original: &mut Option<T>,
    owned_value: &T,
    restored: &T,
    read: impl Fn() -> Option<T>,
    write: impl FnOnce(&T) -> bool,
) -> bool {
    reconcile_release(original, owned_value, restored, read, write, |_| true)
}

/// Keep an original until a successful read proves it was restored or changed manually.
#[cfg(test)]
fn reconcile_value<T: PartialEq>(
    original: &mut Option<T>,
    target: Option<T>,
    owned_value: T,
    read: impl Fn() -> Option<T>,
    write: impl FnOnce(&T) -> bool,
) -> bool {
    reconcile_durable(original, target, owned_value, read, write, |_| true)
}

/// `reconcile_value` that saves the original through `persist` before the first device
/// write, and forgets it only after the device is back. A failed save writes nothing.
fn reconcile_durable<T: PartialEq>(
    original: &mut Option<T>,
    target: Option<T>,
    owned_value: T,
    read: impl Fn() -> Option<T>,
    write: impl FnOnce(&T) -> bool,
    persist: impl Fn(Option<&T>) -> bool,
) -> bool {
    if target.is_none() && original.is_none() {
        return true;
    }
    let Some(current) = read() else { return false };
    if let Some(target) = target {
        if current == target {
            return true;
        }
        if !persist(Some(&current)) {
            return false;
        }
        *original = Some(current);
        return write(&target) && read() == Some(target);
    }
    if current == owned_value {
        let Some(saved) = original.as_ref() else {
            return true;
        };
        if !write(saved) || read().as_ref() != Some(saved) {
            return false;
        }
    }
    if !persist(None) {
        return false;
    }
    *original = None;
    true
}

fn live_backlight() -> Option<BacklightLevel> {
    let bytes = super::wmi::honor_wmi_call(KEYBOARD_BACKLIGHT_GET).ok()?;
    BacklightLevel::from_wmi_byte(i32::from(*bytes.get(1)?))
}

impl Keyboard {
    fn apply(
        &mut self,
        off: bool,
        revision: u64,
        schedule: impl FnOnce() -> Option<BacklightLevel>,
        read: impl Fn() -> Option<BacklightLevel>,
        write: impl FnOnce(&BacklightLevel) -> bool,
    ) -> bool {
        let persist = self.persist;
        let save = |level: Option<&BacklightLevel>| persist.is_none_or(|save| save(level));
        if self.active && self.revision != revision {
            // An explicit Windows-side command owns the new level, even when it also set Off.
            if !save(None) {
                return false;
            }
            *self = Self { persist, ..Self::default() };
        }
        if off {
            self.active = true;
            self.revision = revision;
            return reconcile_durable(
                &mut self.original,
                Some(BacklightLevel::Off),
                BacklightLevel::Off,
                read,
                write,
                save,
            );
        }
        if !self.active {
            return true;
        }
        let mut restore = schedule().or(self.original);
        if !reconcile_durable(&mut restore, None, BacklightLevel::Off, read, write, save) {
            return false;
        }
        self.active = false;
        self.original = None;
        true
    }
}

/// Driver keywords of Intel Wi-Fi adapters. Static SMPS uses one antenna chain.
fn wifi_key() -> Option<String> {
    (0..64)
        .map(wifi_key_at)
        .find(|key| crate::settings::read_hklm_string(key, MIMO).is_some())
}

fn wifi_key_at(index: u32) -> String {
    format!(r"SYSTEM\CurrentControlSet\Control\Class\{{4d36e972-e325-11ce-bfc1-08002be10318}}\{index:04}")
}

/// A saved "key, newline, original" pair. The settings file is user-writable and the host is
/// elevated, so only an adapter key this module could itself have chosen is accepted.
fn parse_wifi_owner(text: &str) -> Option<(String, String)> {
    let (key, value) = text.split_once('\n')?;
    ((0..64).any(|index| wifi_key_at(index) == key) && value.len() <= 128 && !value.contains('\0'))
        .then(|| (key.to_owned(), value.to_owned()))
}

/// What this module writes to save power, and the performance setting a "keep current" choice
/// returns to when an earlier build left the saving value behind without a journal.
const SAVING: &str = "1";
const PERFORMANCE: &str = "0";

/// "Keep current" must not leave a device in the saving state this module writes. A recorded
/// original comes back as before; without a journal a value that is still ours is put back to
/// `restored`, because an older build could write it without recording anything. A value this
/// module never writes is left alone.
fn reconcile_release<T: PartialEq + Clone>(
    original: &mut Option<T>,
    owned_value: &T,
    restored: &T,
    read: impl Fn() -> Option<T>,
    write: impl FnOnce(&T) -> bool,
    persist: impl Fn(Option<&T>) -> bool,
) -> bool {
    if original.is_some() {
        return reconcile_durable(original, None, owned_value.clone(), read, write, persist);
    }
    // Without a journal nothing is owed, and a value that cannot be read cannot be ours to
    // release: an adapter without this keyword is left alone and reported as fine.
    let Some(current) = read() else { return true };
    if current != *owned_value {
        return true;
    }
    write(restored) && read().as_ref() == Some(restored)
}

fn wifi_setting(key: &str, name: &str, original: &mut Option<String>, save: bool) -> bool {
    let value = SAVING.to_owned();
    let owner = if name == MIMO { MIMO_OWNER } else { UAPSD_OWNER };
    let read = || crate::settings::read_hklm_string(key, name);
    let write = |value: &String| crate::settings::write_hklm_string(key, name, value);
    let persist = |saved: Option<&String>| persist_text(owner, saved.map(|saved| format!("{key}\n{saved}")));
    if save {
        reconcile_durable(original, Some(value.clone()), value, read, write, persist)
    } else {
        reconcile_release(original, &value, &PERFORMANCE.to_owned(), read, write, persist)
    }
}

fn apply_wifi(wifi: &mut Option<Wifi>, save: bool) -> bool {
    if wifi.is_none() {
        let Some(key) = wifi_key() else { return !save };
        // Without a journal there is nothing to restore, but an earlier build could have set the
        // saving value without one. A "keep current" choice still has to leave the adapter out of it.
        let saves = |name: &str| crate::settings::read_hklm_string(&key, name).as_deref() == Some(SAVING);
        if !save && !saves(MIMO) && !saves(UAPSD) {
            return true;
        }
        *wifi = Some(Wifi {
            key,
            mimo: None,
            uapsd: None,
        });
    }
    let Some(adapter) = wifi else { return true };
    let mimo_ok = wifi_setting(&adapter.key, MIMO, &mut adapter.mimo, save);
    let uapsd_ok = if adapter.uapsd.is_some()
        || save && crate::settings::read_hklm_string(&adapter.key, UAPSD).is_some()
        || crate::settings::read_hklm_string(&adapter.key, UAPSD).as_deref() == Some(SAVING)
    {
        wifi_setting(&adapter.key, UAPSD, &mut adapter.uapsd, save)
    } else {
        true
    };
    if adapter.mimo.is_none() && adapter.uapsd.is_none() && (!save || !mimo_ok) {
        *wifi = None;
    }
    mimo_ok && uapsd_ok
}

fn bluetooth_in_use() -> windows::core::Result<bool> {
    use windows::Devices::Bluetooth::{
        BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice,
    };
    use windows::Devices::Enumeration::DeviceInformation;
    let connected = |selector: windows::core::Result<windows::core::HSTRING>| {
        let aqs = selector?;
        Ok::<_, windows::core::Error>(
            DeviceInformation::FindAllAsyncAqsFilter(&aqs)?
                .get()?
                .Size()?
                > 0,
        )
    };
    Ok(
        connected(BluetoothDevice::GetDeviceSelectorFromConnectionStatus(
            BluetoothConnectionStatus::Connected,
        ))? || connected(BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(
            BluetoothConnectionStatus::Connected,
        ))?,
    )
}

fn apply_bluetooth(original: &mut Option<RadioState>, save: bool) -> bool {
    if !save && original.is_none() {
        return true;
    }
    if save {
        match bluetooth_in_use() {
            Ok(true) => return true,
            Ok(false) => {}
            Err(_) => return false,
        }
    }
    let Some(radios) = Radio::GetRadiosAsync().and_then(|op| op.get()).ok() else {
        return false;
    };
    let Some(count) = radios.Size().ok() else {
        return false;
    };
    let Some(radio) = (0..count)
        .filter_map(|i| radios.GetAt(i).ok())
        .find(|radio| radio.Kind().ok() == Some(RadioKind::Bluetooth))
    else {
        return false;
    };
    reconcile_durable(
        original,
        save.then_some(RadioState::Off),
        RadioState::Off,
        || {
            radio
                .State()
                .ok()
                .filter(|state| matches!(*state, RadioState::On | RadioState::Off))
        },
        |state| {
            radio
                .SetStateAsync(*state)
                .and_then(|op| op.get())
                .is_ok_and(|status| status == RadioAccessStatus::Allowed)
        },
        |state| {
            persist_text(
                BLUETOOTH_OWNER,
                state.map(|state| if *state == RadioState::On { "on" } else { "off" }.to_owned()),
            )
        },
    )
}

fn apply(before: &mut Before, options: Extras) -> bool {
    let keyboard_ok = super::backlight::with_level_access(|| {
        let restored = before.keyboard.active && !options.keyboard;
        let ok = before.keyboard.apply(
            options.keyboard,
            super::backlight::level_revision(),
            super::backlight::scheduled_level,
            live_backlight,
            |level| super::backlight::write_level(*level).is_ok(),
        );
        if ok
            && restored
            && let Some(level) = live_backlight()
        {
            crate::settings::set_keyboard_backlight(Some(level));
        }
        PROGRESS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keyboard_held = before.keyboard.active;
        ok
    });
    let wifi_ok = apply_wifi(&mut before.wifi, options.wifi);
    let bluetooth_ok = apply_bluetooth(&mut before.bluetooth, options.bluetooth);
    if !keyboard_ok {
        crate::log::error("Power profile: keyboard light state unconfirmed");
    }
    if !wifi_ok {
        crate::log::error("Power profile: Wi-Fi adapter power settings unconfirmed");
    }
    if !bluetooth_ok {
        crate::log::error("Power profile: Bluetooth state unconfirmed");
    }
    keyboard_ok && wifi_ok && bluetooth_ok
}

/// GrandHonor quits: put back what the active profile changed.
pub fn restore_on_exit() {
    STOPPED.store(true, Ordering::Release);
    WORKER.lock().unwrap_or_else(|e| e.into_inner()).take();
    PROGRESS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keyboard_requested = false;
    if let Err(error) = super::power::with_power_scheme_write(|| {
        super::display::follow_profile_timeout(None, false)
    }) {
        crate::log::error(&error);
    }
    if let Err(error) = super::saver_display::follow(Screen::default(), true) {
        crate::log::error(&error);
    }
    // WinRT waits must stay off the window thread. Bound the exit wait.
    let (done, wait) = mpsc::channel();
    if let Err(error) = std::thread::Builder::new()
        .name("saver-restore".into())
        .spawn(move || {
            let _com = super::com::ComGuard::mta();
            if let Some(before) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
                && !apply(before, Extras::default())
            {
                let _ = apply(before, Extras::default());
            }
            let _ = done.send(());
        })
    {
        crate::log::error_with("Could not start peripheral profile restoration", &error);
        return;
    }
    if wait
        .recv_timeout(std::time::Duration::from_secs(3))
        .is_err()
    {
        crate::log::error("Power profile: peripheral restoration did not finish before exit");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn keep_current_puts_back_a_saving_value_an_older_build_left_without_a_journal() {
        use std::cell::RefCell;
        let owned = SAVING.to_owned();
        let performance = PERFORMANCE.to_owned();

        // No journal and the value this module writes: the adapter goes back to performance.
        let device = RefCell::new(Some(SAVING.to_owned()));
        let mut original = None;
        assert!(release_value(
            &mut original,
            &owned,
            &performance,
            || device.borrow().clone(),
            |value| { *device.borrow_mut() = Some(value.clone()); true },
        ));
        assert_eq!(device.borrow().as_deref(), Some(PERFORMANCE));
        assert!(original.is_none());

        // A value this module never writes stays exactly as it is.
        let device = RefCell::new(Some("3".to_owned()));
        let mut original = None;
        assert!(release_value(
            &mut original,
            &owned,
            &performance,
            || device.borrow().clone(),
            |_| panic!("a value this module never writes must not be touched"),
        ));
        assert_eq!(device.borrow().as_deref(), Some("3"));

        // Nothing to read and nothing recorded: nothing of ours is owed, so nothing is written.
        let mut original = None;
        assert!(release_value(&mut original, &owned, &performance, || None, |_| {
            panic!("a value that cannot be read must not be written")
        }));
        assert!(original.is_none());

        // A recorded original still wins over the performance setting.
        let device = RefCell::new(Some(SAVING.to_owned()));
        let mut original = Some("2".to_owned());
        assert!(release_value(
            &mut original,
            &owned,
            &performance,
            || device.borrow().clone(),
            |value| { *device.borrow_mut() = Some(value.clone()); true },
        ));
        assert_eq!(device.borrow().as_deref(), Some("2"));
        assert!(original.is_none());
    }

    #[test]
    fn keyboard_catches_up_with_the_schedule_and_leaves_a_manual_level_alone() {
        use BacklightLevel::{High, Low, Off};
        let mut keyboard = Keyboard::default();
        let live = Cell::new(Some(Off));
        let read = || live.get();
        let write = |level: &BacklightLevel| {
            live.set(Some(*level));
            true
        };

        assert!(keyboard.apply(true, 0, || None, read, write));
        assert!(keyboard.active && keyboard.original.is_none());
        assert!(!keyboard.apply(false, 0, || Some(High), read, |_| false));
        assert!(keyboard.active);
        assert!(keyboard.apply(false, 0, || Some(High), read, write));
        assert_eq!(live.get(), Some(High));
        assert!(!keyboard.active);

        assert!(keyboard.apply(true, 0, || None, read, write));
        live.set(Some(Low));
        assert!(keyboard.apply(
            false,
            0,
            || Some(Off),
            read,
            |_| panic!("manual level must be retained")
        ));
        assert_eq!(live.get(), Some(Low));
    }

    #[test]
    fn explicitly_setting_off_releases_ownership_even_when_readback_is_unchanged() {
        use BacklightLevel::{High, Off};
        let mut keyboard = Keyboard::default();
        let live = Cell::new(Some(High));
        let read = || live.get();
        let write = |level: &BacklightLevel| {
            live.set(Some(*level));
            true
        };

        assert!(keyboard.apply(true, 0, || None, read, write));
        assert_eq!(live.get(), Some(Off));
        assert!(keyboard.apply(
            false,
            1,
            || Some(High),
            read,
            |_| panic!("explicit Off must be retained")
        ));
        assert_eq!(live.get(), Some(Off));
        assert!(!keyboard.active);
    }

    #[test]
    fn the_original_is_saved_before_the_write_and_forgotten_only_after_the_restore() {
        use std::cell::RefCell;
        let log = RefCell::new(Vec::<&str>::new());
        let live = Cell::new(Some(5u32));
        let read = || live.get();
        let write = |v: &u32| {
            log.borrow_mut().push("write");
            live.set(Some(*v));
            true
        };
        let persist = |v: Option<&u32>| {
            log.borrow_mut().push(if v.is_some() { "save" } else { "forget" });
            true
        };
        let mut original = None;
        assert!(reconcile_durable(&mut original, Some(1), 1, read, write, persist));
        assert_eq!(*log.borrow(), ["save", "write"]);
        // A failed restore keeps the record.
        assert!(!reconcile_durable(&mut original, None, 1, read, |_| false, persist));
        assert_eq!(*log.borrow(), ["save", "write"]);
        assert!(reconcile_durable(&mut original, None, 1, read, write, persist));
        assert_eq!(*log.borrow(), ["save", "write", "write", "forget"]);
        assert_eq!((live.get(), original), (Some(5), None));
    }

    #[test]
    fn a_failed_save_touches_nothing_and_a_failed_forget_stays_retryable() {
        let live = Cell::new(Some(5u32));
        let read = || live.get();
        let write = |v: &u32| {
            live.set(Some(*v));
            true
        };
        let mut original = None;
        assert!(!reconcile_durable(&mut original, Some(1), 1, read, |_| panic!("no write"), |_| false));
        assert_eq!((live.get(), original), (Some(5), None));
        assert!(reconcile_durable(&mut original, Some(1), 1, read, write, |_| true));
        assert!(!reconcile_durable(&mut original, None, 1, read, write, |v| v.is_some()));
        assert_eq!((live.get(), original), (Some(5), Some(5)));
    }

    #[test]
    fn only_a_wifi_adapter_key_this_module_could_choose_is_trusted() {
        let key = wifi_key_at(7);
        let good = format!("{key}\n3");
        assert_eq!(parse_wifi_owner(&good), Some((key.clone(), "3".to_owned())));
        assert_eq!(parse_wifi_owner(&key), None);
        assert_eq!(parse_wifi_owner(&format!("SOFTWARE\\Anything\n0")), None);
        assert_eq!(parse_wifi_owner(&format!("{}\n0", wifi_key_at(64))), None);
        assert_eq!(parse_wifi_owner(&format!("{key}\n{}", "9".repeat(129))), None);
    }

    #[test]
    fn a_keyboard_loaded_from_the_journal_restores_the_saved_level_after_a_crash() {
        use BacklightLevel::{High, Off};
        let mut keyboard = Keyboard {
            original: Some(High),
            active: true,
            revision: 7,
            persist: Some(|_| true),
        };
        let live = Cell::new(Some(Off));
        assert!(keyboard.apply(false, 7, || None, || live.get(), |level| {
            live.set(Some(*level));
            true
        }));
        assert_eq!(live.get(), Some(High));
        assert!(!keyboard.active);
    }

    #[test]
    fn retries_restoration_after_read_and_write_failures_and_preserves_a_manual_change() {
        use BacklightLevel::{High, Low, Off};
        let mut original = None;
        let live = Cell::new(Some(High));
        let read = || live.get();
        let write = |level: &BacklightLevel| {
            live.set(Some(*level));
            true
        };

        assert!(reconcile_value(&mut original, Some(Off), Off, read, write));
        assert_eq!(live.get(), Some(Off));
        live.set(None);
        assert!(!reconcile_value(&mut original, None, Off, read, write));
        live.set(Some(Off));
        assert!(!reconcile_value(&mut original, None, Off, read, |_| false));
        assert!(reconcile_value(&mut original, None, Off, read, write));
        assert_eq!(live.get(), Some(High));

        assert!(reconcile_value(&mut original, Some(Off), Off, read, write));
        live.set(Some(Low));
        assert!(reconcile_value(&mut original, None, Off, read, |_| panic!(
            "manual level must be retained"
        )));
        assert_eq!(live.get(), Some(Low));
        assert_eq!(original, None);
    }

    #[test]
    fn a_successful_api_call_needs_readback_and_an_unknown_write_outcome_remains_reversible() {
        let mut original = None;
        let live = Cell::new(Some(true));
        let read = || live.get();
        assert!(!reconcile_value(
            &mut original,
            Some(false),
            false,
            read,
            |_| true
        ));
        assert_eq!(original, Some(true));
        assert!(!reconcile_value(
            &mut original,
            Some(false),
            false,
            read,
            |_| {
                live.set(None);
                true
            }
        ));
        assert_eq!(original, Some(true));
        live.set(Some(false));
        assert!(reconcile_value(&mut original, None, false, read, |on| {
            live.set(Some(*on));
            true
        }));
        assert_eq!(live.get(), Some(true));
        assert_eq!(original, None);
    }
}
