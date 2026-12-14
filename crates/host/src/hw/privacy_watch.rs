//! Notices when an app starts using the microphone or the camera, so GrandHonor can say "the
//! microphone is off, press F7" when you start a call with it switched off, as HONOR OSD did.
//!
//! Both sources are Windows callbacks; nothing is polled:
//! - Microphone: every active capture endpoint's `IAudioSessionManager2` reports new capture
//!   sessions, and each session's `IAudioSessionEvents::OnStateChanged` reports when it becomes
//!   active again (an app reuses its session for the next call).
//! - Camera: Media Foundation's `IMFSensorActivityMonitor` reports which processes stream from a
//!   camera; a process that starts streaming counts as a new use.
//!
//! The registering thread sleeps until an endpoint event. Only incomplete subscriptions
//! use a timed retry. Callbacks arrive on Windows' own (MTA) threads.

use super::com::ComGuard;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use windows::Win32::Media::Audio::{
    AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateActive, AudioSessionStateExpired, DEVICE_STATE_ACTIVE,
    IAudioSessionControl, IAudioSessionEvents, IAudioSessionEvents_Impl, IAudioSessionManager2,
    IAudioSessionNotification, IAudioSessionNotification_Impl, IMMDeviceEnumerator, MMDeviceEnumerator,
    eCapture, IMMNotificationClient, IMMNotificationClient_Impl, EDataFlow, ERole, DEVICE_STATE,
};
use windows::Win32::Media::MediaFoundation::{
    IMFSensorActivitiesReport, IMFSensorActivitiesReportCallback, IMFSensorActivitiesReportCallback_Impl,
    MF_VERSION, MFCreateSensorActivityMonitor, MFSTARTUP_LITE, MFStartup,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows_core::{BOOL, GUID, PCWSTR, Ref, implement};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Microphone,
    Camera,
}

type Handler = Arc<dyn Fn(Device) + Send + Sync>;

/// Starts watching. `on_start` runs on a short-lived thread when an app begins to use a device.
pub fn start(on_start: impl Fn(Device) + Send + Sync + 'static) {
    let handler: Handler = Arc::new(on_start);
    let _ = std::thread::Builder::new()
        .name("privacy-watch".into())
        .stack_size(256 * 1024)
        .spawn(move || run(handler));
}

fn fire(handler: &Handler, device: Device) {
    let handler = handler.clone();
    let _ = std::thread::Builder::new()
        .name("privacy-notice".into())
        .stack_size(128 * 1024)
        .spawn(move || handler(device));
}

#[implement(IMMNotificationClient)]
struct Endpoints(std::thread::Thread);

impl IMMNotificationClient_Impl for Endpoints_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows_core::Result<()> {
        self.0.unpark(); Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows_core::Result<()> { self.0.unpark(); Ok(()) }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows_core::Result<()> { self.0.unpark(); Ok(()) }
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> windows_core::Result<()> { Ok(()) }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &windows::Win32::Foundation::PROPERTYKEY) -> windows_core::Result<()> { Ok(()) }
}

type Sessions = Arc<Mutex<Vec<(IAudioSessionControl, IAudioSessionEvents)>>>;
#[derive(Default)]
struct Microphones {
    partial: bool,
    managers: Vec<(IAudioSessionManager2, IAudioSessionNotification)>,
    sessions: Sessions,
}

impl Drop for Microphones {
    fn drop(&mut self) {
        for (manager, notify) in self.managers.drain(..) {
            let _ = unsafe { manager.UnregisterSessionNotification(&notify) };
        }
        let sessions = std::mem::take(&mut *self.sessions.lock().unwrap_or_else(|e| e.into_inner()));
        for (session, events) in sessions {
            let _ = unsafe { session.UnregisterAudioSessionNotification(&events) };
        }
    }
}

fn run(handler: Handler) {
    let _com = ComGuard::mta();
    let client: IMMNotificationClient = Endpoints(std::thread::current()).into();
    let mut enumerator: Option<IMMDeviceEnumerator> = None;
    let mut camera = None;
    let mut _microphones = None;
    let mut retry = 2;
    loop {
        if camera.is_none() { camera = watch_cameras(&handler).ok(); }
        if enumerator.is_none() {
            if let Ok(devices) = unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER) }
                && unsafe { devices.RegisterEndpointNotificationCallback(&client) }.is_ok() {
                enumerator = Some(devices);
            }
        }
        let mut complete = false;
        if let Some(devices) = &enumerator {
            if let Ok(new) = watch_microphones(&handler, devices) {
                complete = !new.partial;
                _microphones = Some(new);
            }
        }
        if complete && camera.is_some() {
            retry = 2;
            std::thread::park();
        } else {
            // Keep the last working subscriptions while Windows services restart.
            std::thread::park_timeout(std::time::Duration::from_secs(retry));
            retry = (retry * 2).min(300);
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

// ---- Microphone ------------------------------------------------------------------------------

#[implement(IAudioSessionEvents)]
struct SessionEvents {
    handler: Handler,
}

impl IAudioSessionEvents_Impl for SessionEvents_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }
    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> windows_core::Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, state: AudioSessionState) -> windows_core::Result<()> {
        if state == AudioSessionStateActive {
            fire(&self.handler, Device::Microphone);
        }
        Ok(())
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> windows_core::Result<()> {
        Ok(())
    }
}

/// Sessions followed at most (the newest are kept).
const MAX_SESSIONS: usize = 64;

#[implement(IAudioSessionNotification)]
struct NewSessions {
    handler: Handler,
    sessions: Arc<Mutex<Vec<(IAudioSessionControl, IAudioSessionEvents)>>>,
}

impl IAudioSessionNotification_Impl for NewSessions_Impl {
    fn OnSessionCreated(&self, session: Ref<'_, IAudioSessionControl>) -> windows_core::Result<()> {
        if let Some(session) = session.as_ref() {
            follow(session, &self.handler, &self.sessions);
            if unsafe { session.GetState() }.is_ok_and(|s| s == AudioSessionStateActive) {
                fire(&self.handler, Device::Microphone);
            }
        }
        Ok(())
    }
}

/// Subscribes to a session's state changes (so a reused session counts when it starts again).
fn follow(session: &IAudioSessionControl, handler: &Handler, sessions: &Mutex<Vec<(IAudioSessionControl, IAudioSessionEvents)>>) {
    let events: IAudioSessionEvents = SessionEvents { handler: handler.clone() }.into();
    if unsafe { session.RegisterAudioSessionNotification(&events) }.is_ok()
        && let Ok(mut list) = sessions.lock()
    {
        // Every call or recording adds a session: drop the ones Windows has expired, and keep
        // at most MAX_SESSIONS so the list cannot grow for the whole uptime.
        list.retain(|(s, e)| {
            let alive = unsafe { s.GetState() }.is_ok_and(|st| st != AudioSessionStateExpired);
            if !alive {
                let _ = unsafe { s.UnregisterAudioSessionNotification(e) };
            }
            alive
        });
        while list.len() >= MAX_SESSIONS {
            let (s, e) = list.remove(0);
            let _ = unsafe { s.UnregisterAudioSessionNotification(&e) };
        }
        list.push((session.clone(), events));
    }
}

fn watch_microphones(handler: &Handler, enumerator: &IMMDeviceEnumerator) -> windows_core::Result<Microphones> {
    let devices = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)? };
    let mut keep = Microphones::default();
    for i in 0..unsafe { devices.GetCount()? } {
        let subscribe = || -> windows_core::Result<_> {
            let device = unsafe { devices.Item(i)? };
            let manager = unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_INPROC_SERVER, None)? };
            let notify: IAudioSessionNotification =
                NewSessions { handler: handler.clone(), sessions: keep.sessions.clone() }.into();
            unsafe { manager.RegisterSessionNotification(&notify)? };
            Ok((manager, notify))
        };
        let Ok((manager, notify)) = subscribe() else { keep.partial = true; continue };
        keep.managers.push((manager.clone(), notify));
        let Ok(list) = (unsafe { manager.GetSessionEnumerator() }) else { keep.partial = true; continue };
        let Ok(count) = (unsafe { list.GetCount() }) else { keep.partial = true; continue };
        for j in 0..count {
            if let Ok(session) = unsafe { list.GetSession(j) } {
                follow(&session, handler, &keep.sessions);
            }
        }
    }
    Ok(keep)
}

// ---- Camera ----------------------------------------------------------------------------------

#[implement(IMFSensorActivitiesReportCallback)]
struct CameraActivity {
    handler: Handler,
    streaming: Mutex<HashSet<u32>>,
}

impl IMFSensorActivitiesReportCallback_Impl for CameraActivity_Impl {
    fn OnActivitiesReport(&self, report: Ref<'_, IMFSensorActivitiesReport>) -> windows_core::Result<()> {
        let Some(report) = report.as_ref() else { return Ok(()) };
        let mut now = HashSet::new();
        for i in 0..unsafe { report.GetCount() }.unwrap_or(0) {
            let Ok(device) = (unsafe { report.GetActivityReport(i) }) else { continue };
            for j in 0..unsafe { device.GetProcessCount() }.unwrap_or(0) {
                let Ok(process) = (unsafe { device.GetProcessActivity(j) }) else { continue };
                if unsafe { process.GetStreamingState() }.is_ok_and(|s| s.as_bool())
                    && let Ok(pid) = unsafe { process.GetProcessId() }
                {
                    now.insert(pid);
                }
            }
        }
        let started = match self.streaming.lock() {
            Ok(mut previous) => {
                let started = now.difference(&previous).next().is_some();
                *previous = now;
                started
            }
            Err(_) => false,
        };
        if started {
            fire(&self.handler, Device::Camera);
        }
        Ok(())
    }
}

fn watch_cameras(handler: &Handler) -> windows_core::Result<windows_core::IUnknown> {
    static READY: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if READY.get().is_none() {
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
        let _ = READY.set(());
    }
    let callback: IMFSensorActivitiesReportCallback =
        CameraActivity { handler: handler.clone(), streaming: Mutex::new(HashSet::new()) }.into();
    let monitor = unsafe { MFCreateSensorActivityMonitor(&callback)? };
    unsafe { monitor.Start()? };
    windows_core::Interface::cast(&monitor)
}
