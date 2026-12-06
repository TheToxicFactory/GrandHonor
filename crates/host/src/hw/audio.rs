use super::com::ComGuard;
use super::wmi::set_mic_mute_led;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator,
    eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows_core::{GUID, implement};

const E_NOTFOUND_HRESULT: i32 = -2147023728i32; // 0x80070490

/// One Windows volume step on the current default playback device.
pub fn step_output_volume(up: bool) -> bool {
    let _com = ComGuard::mta();
    let volume = unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)
            .and_then(|enumerator| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
            .and_then(|device| device.Activate::<IAudioEndpointVolume>(CLSCTX_INPROC_SERVER, None))
    };
    volume.is_ok_and(|volume| unsafe {
        if up { volume.VolumeStepUp(&GUID::zeroed()) } else { volume.VolumeStepDown(&GUID::zeroed()) }
    }.is_ok())
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback {
    led_state: Arc<AtomicI32>,
    led_gate: Arc<Mutex<()>>,
    disposed: Arc<AtomicBool>,
    last_default_mute: AtomicI32,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows_core::Result<()> {
        if pnotify.is_null() || self.disposed.load(Ordering::Acquire) {
            return Ok(());
        }
        let muted = i32::from(unsafe { (*pnotify).bMuted.as_bool() });
        if self.last_default_mute.swap(muted, Ordering::AcqRel) == muted { return Ok(()); }
        let state_ref = self.led_state.clone();
        let disposed = self.disposed.clone();
        let led_gate = self.led_gate.clone();
        // A notification describes one endpoint, not all microphones. Never light the
        // privacy LED from the default endpoint alone after a partial mute failure.
        thread::spawn(move || {
            let _com = ComGuard::mta();
            let _led = led_gate.lock().unwrap_or_else(|e| e.into_inner());
            let all = unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER) }
                .ok().and_then(|e| capture_all_muted(&e));
            if !disposed.load(Ordering::Acquire) {
                update_led(&state_ref, all == Some(true), false);
                crate::panel_host::invalidate_state();
            }
        });
        Ok(())
    }
}

struct AudioState {
    enumerator: Option<IMMDeviceEnumerator>,
    volume: Option<IAudioEndpointVolume>,
    callback: Option<IAudioEndpointVolumeCallback>,
    endpoint_id: Option<String>,
    failure_logged: bool,
    pending_mute: Option<bool>,
}

pub struct MicMuteService {
    gate: Mutex<AudioState>,
    led_state: Arc<AtomicI32>,
    led_gate: Arc<Mutex<()>>,
    disposed: Arc<AtomicBool>,
}

impl MicMuteService {
    pub fn new() -> Self {
        Self {
            gate: Mutex::new(AudioState {
                enumerator: None,
                volume: None,
                callback: None,
                endpoint_id: None,
                failure_logged: false,
                pending_mute: None,
            }),
            led_state: Arc::new(AtomicI32::new(-1)),
            led_gate: Arc::new(Mutex::new(())),
            disposed: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn sync(&self) {
        let _com = ComGuard::mta();
        let mut state = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        if self.disposed.load(Ordering::Acquire) { return; }
        let _ = self.resolve(&mut state);
        let _led = self.led_gate.lock().unwrap_or_else(|e| e.into_inner());
        let all = state.enumerator.as_ref().and_then(capture_all_muted);
        update_led(&self.led_state, all == Some(true), true);
        crate::panel_host::invalidate_state();
    }

    pub fn toggle(&self) -> Option<MuteResult> {
        let _com = ComGuard::mta();
        let mut state = self.gate.lock().ok()?;
        if self.disposed.load(Ordering::Acquire) { return None; }
        let _ = self.resolve(&mut state);
        let _led = self.led_gate.lock().unwrap_or_else(|e| e.into_inner());
        let Some(enumerator) = state.enumerator.as_ref() else {
            update_led(&self.led_state, false, false);
            return Some(collect_mute_results(true, [("Microphone enumeration".into(), Err("Audio service is unavailable".into()))]));
        };
        // Retry mute after a partial failure instead of unmuting the already-muted default.
        let target = state.pending_mute.unwrap_or_else(|| capture_all_muted(enumerator) != Some(true));
        let mut result = set_all_capture_mute(enumerator, target);
        let confirmed = capture_all_matching(enumerator, target);
        if result.complete() && confirmed != Some(true) {
            result.failures.push("Could not confirm all microphones after the change".into());
        }
        state.pending_mute = (!result.complete()).then_some(target);
        update_led(&self.led_state, result.complete() && target, false);
        crate::log::info(&format!("Microphone target mute={target}: {} confirmed, {} failed: {}",
            result.changed, result.failures.len(), result.failures.join("; ")));
        crate::panel_host::invalidate_state();
        Some(result)
    }

    /// Some(true) only when every active capture endpoint confirms mute.
    pub fn all_muted(&self) -> Option<bool> {
        let _com = ComGuard::mta();
        let mut state = self.gate.lock().ok()?;
        if self.disposed.load(Ordering::Acquire) { return None; }
        let _ = self.resolve(&mut state);
        capture_all_muted(state.enumerator.as_ref()?)
    }

    /// Current mute state of the default microphone, if there is one.
    pub fn is_muted(&self) -> Option<bool> {
        let _com = ComGuard::mta();
        let mut state = self.gate.lock().ok()?;
        if self.disposed.load(Ordering::Acquire) {
            return None;
        }
        let volume = self.resolve(&mut state)?;
        unsafe { volume.GetMute() }.ok().map(|v| v.as_bool())
    }

    fn resolve(&self, state: &mut AudioState) -> Option<IAudioEndpointVolume> {
        if state.enumerator.is_none() {
            match unsafe {
                CoCreateInstance::<_, IMMDeviceEnumerator>(
                    &MMDeviceEnumerator,
                    None,
                    CLSCTX_INPROC_SERVER,
                )
            } {
                Ok(enum_obj) => state.enumerator = Some(enum_obj),
                Err(err) => {
                    log_once(state, &format!("Microphone mute is unavailable: {err}"));
                    return None;
                }
            }
        }
        let enumerator = state.enumerator.as_ref()?;
        let device = match unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) } {
            Ok(dev) => dev,
            Err(err) => {
                if err.code().0 != E_NOTFOUND_HRESULT {
                    log_once(
                        state,
                        &format!("No default capture endpoint (0x{:08X})", err.code().0 as u32),
                    );
                }
                release_volume(state);
                return None;
            }
        };

        let id = unsafe {
            match device.GetId() {
                Ok(pwstr) => {
                    let s = pwstr.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(pwstr.as_ptr() as *const _));
                    s
                }
                Err(_) => {
                    release_volume(state);
                    return None;
                }
            }
        };

        if let Some(ref existing) = state.volume
            && state.endpoint_id.as_deref() == Some(id.as_str())
        {
            return Some(existing.clone());
        }

        release_volume(state);

        let volume: IAudioEndpointVolume = match unsafe { device.Activate(CLSCTX_INPROC_SERVER, None) }
        {
            Ok(v) => v,
            Err(_) => {
                log_once(state, "Could not activate the capture endpoint volume");
                return None;
            }
        };

        let callback: IAudioEndpointVolumeCallback = VolumeCallback {
            led_state: self.led_state.clone(),
            led_gate: self.led_gate.clone(),
            disposed: self.disposed.clone(),
            last_default_mute: AtomicI32::new(unsafe { volume.GetMute() }.map_or(-1, |v| i32::from(v.as_bool()))),
        }
        .into();

        if unsafe { volume.RegisterControlChangeNotify(&callback) }.is_ok() {
            state.callback = Some(callback);
        }
        state.volume = Some(volume.clone());
        state.endpoint_id = Some(id);
        state.failure_logged = false;
        Some(volume)
    }
}

impl Drop for MicMuteService {
    fn drop(&mut self) {
        self.disposed.store(true, Ordering::Release);
        if let Ok(mut state) = self.gate.lock() {
            release_volume(&mut state);
            state.enumerator = None;
        }
    }
}

#[derive(Debug)]
pub struct MuteResult {
    /// Requested state, only a global success when complete() is true.
    pub muted: bool,
    pub changed: usize,
    pub failures: Vec<String>,
}

impl MuteResult {
    pub fn complete(&self) -> bool { self.changed > 0 && self.failures.is_empty() }
}

fn collect_mute_results(muted: bool, results: impl IntoIterator<Item = (String, Result<(), String>)>) -> MuteResult {
    let mut out = MuteResult { muted, changed: 0, failures: Vec::new() };
    for (id, result) in results {
        match result { Ok(()) => out.changed += 1, Err(err) => out.failures.push(format!("{id}: {err}")) }
    }
    if out.changed == 0 && out.failures.is_empty() { out.failures.push("No active microphone".into()); }
    out
}

fn capture_all_muted(enumerator: &IMMDeviceEnumerator) -> Option<bool> {
    capture_all_matching(enumerator, true)
}

fn capture_all_matching(enumerator: &IMMDeviceEnumerator, requested: bool) -> Option<bool> {
    unsafe {
        let devices = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE).ok()?;
        let count = devices.GetCount().ok()?;
        if count == 0 { return None; }
        let mut all = true;
        for i in 0..count {
            let device = devices.Item(i).ok()?;
            let volume = device.Activate::<IAudioEndpointVolume>(CLSCTX_INPROC_SERVER, None).ok()?;
            all &= volume.GetMute().ok()?.as_bool() == requested;
        }
        Some(all)
    }
}

fn set_all_capture_mute(enumerator: &IMMDeviceEnumerator, mute: bool) -> MuteResult {
    let devices = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) };
    let devices = match devices {
        Ok(devices) => devices,
        Err(err) => return collect_mute_results(mute, [("Microphone enumeration".into(), Err(err.to_string()))]),
    };
    let count = match unsafe { devices.GetCount() } {
        Ok(count) => count,
        Err(err) => return collect_mute_results(mute, [("Microphone count".into(), Err(err.to_string()))]),
    };
    collect_mute_results(mute, (0..count).map(|i| {
        let mut id = format!("Microphone {}", i + 1);
        let result = (|| -> Result<(), String> {
            let device = unsafe { devices.Item(i) }.map_err(|e| e.to_string())?;
            if let Ok(p) = unsafe { device.GetId() } {
                if let Ok(value) = unsafe { p.to_string() } { id = value; }
                unsafe { CoTaskMemFree(Some(p.as_ptr().cast())) };
            }
            let volume = unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_INPROC_SERVER, None) }.map_err(|e| e.to_string())?;
            unsafe { volume.SetMute(mute, &GUID::zeroed()) }.map_err(|e| e.to_string())?;
            let actual = unsafe { volume.GetMute() }.map_err(|e| e.to_string())?.as_bool();
            if actual != mute { return Err("Windows did not confirm the requested mute state".into()); }
            Ok(())
        })();
        (id, result)
    }))
}

#[cfg(test)]
mod mute_tests {
    use super::*;

    #[test]
    fn secondary_failure_is_partial_and_retry_can_finish() {
        let partial = collect_mute_results(true, [("default".into(), Ok(())), ("usb".into(), Err("SetMute failed".into()))]);
        assert!(!partial.complete());
        assert_eq!(partial.changed, 1);
        assert!(partial.failures[0].contains("usb"));
        let retry = collect_mute_results(true, [("default".into(), Ok(())), ("usb".into(), Ok(()))]);
        assert!(retry.complete());
        assert!(!collect_mute_results(true, [("enumerate".into(), Err("unavailable".into()))]).complete());
        assert!(!collect_mute_results(true, []).complete());
    }
}

fn release_volume(state: &mut AudioState) {
    if let (Some(vol), Some(cb)) = (&state.volume, &state.callback) {
        unsafe {
            let _ = vol.UnregisterControlChangeNotify(cb);
        }
    }
    state.callback = None;
    state.volume = None;
    state.endpoint_id = None;
}

fn update_led(led_state: &AtomicI32, muted: bool, force: bool) {
    let target = if muted { 1 } else { 0 };
    if led_state.swap(target, Ordering::AcqRel) == target && !force {
        return;
    }
    if !set_mic_mute_led(muted) {
        let _ = led_state.compare_exchange(target, -1, Ordering::AcqRel, Ordering::Acquire);
    }
}

fn log_once(state: &mut AudioState, msg: &str) {
    if !state.failure_logged {
        state.failure_logged = true;
        crate::log::error(msg);
    }
}
