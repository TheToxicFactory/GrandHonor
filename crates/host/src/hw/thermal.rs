//! A two-second software temperature regulator. It continues when only the screen is off
//! (background work still heats the CPU), pauses on suspend, and resumes on user wake.
//! A revision invalidates stale sensor reads; shutdown joins the sole writer before return.

use super::cpu_profile::{self, Profile};
use super::thermal_worker::{Effects, Target, Worker};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

static WORKER: OnceLock<Mutex<Option<Worker>>> = OnceLock::new();

pub fn cap_celsius(profile: Profile) -> Option<i32> {
    match profile {
        Profile::Quiet => Some(50), Profile::Balanced => Some(60), Profile::Performance => Some(70),
        // Maximum must not turn turbo off at a normal sustained operating temperature.
        // Processor/firmware thermal and electrical protections still govern the machine.
        Profile::Maximum => None,
    }
}

fn apply(target: Target, limit: u32) -> bool {
    let Some(profile) = Profile::from_code(target.profile) else { return false };
    let ok = cpu_profile::set_thermal_limit_on_scheme(limit, target.ac, profile, windows_core::GUID::from_u128(target.scheme));
    super::power::cpu_application_result(profile, target.ac, windows_core::GUID::from_u128(target.scheme), ok);
    ok
}

fn apply_full(target: Target, limit: u32) -> bool {
    let Some(profile) = Profile::from_code(target.profile) else { return false };
    let scheme = windows_core::GUID::from_u128(target.scheme);
    let ok = cpu_profile::apply_profile_on_scheme(limit, target.ac, profile, scheme);
    super::power::cpu_application_result(profile, target.ac, scheme, ok);
    ok
}

struct WindowsEffects {
    _com: super::com::ComGuard,
    _session: super::sensors::LiveSessionGuard,
}
impl Effects for WindowsEffects {
    fn temperature(&mut self) -> Option<i32> {
        super::sensors::refresh_tray_icons(true, false, false);
        super::sensors::tray_readings()[0]
    }
    fn apply(&mut self, target: Target, limit: u32) -> bool { apply(target, limit) }
    fn profile(&mut self, target: Target, limit: u32) -> bool { apply_full(target, limit) }
}

/// The profile write and target transition share the regulator's write gate.
pub fn apply_profile(profile: Profile, ac: bool) -> bool {
    let Some(scheme) = cpu_profile::active_scheme_id() else { return false };
    let slot = WORKER.get_or_init(|| Mutex::new(None));
    let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        *slot = Worker::start(|| WindowsEffects {
            _com: super::com::ComGuard::mta(),
            _session: super::sensors::keep_session_on_this_thread(),
        }, Duration::from_secs(2)).ok();
    }
    let target = Target { profile: profile as u32, ac, scheme: scheme.to_u128(), cap: cap_celsius(profile) };
    match slot.as_ref() {
        Some(worker) => worker.update(target, |selected, limit| if selected == target { apply_full(selected, limit) } else { apply(selected, limit) }),
        None => apply_full(target, 0),
    }
}

pub fn pause(paused: bool) {
    if let Some(slot) = WORKER.get()
        && let Some(worker) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
    { worker.pause(paused); }
}

pub fn stop() {
    if let Some(slot) = WORKER.get()
        && let Some(worker) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && !worker.stop()
    { crate::log::error("Temperature cap: final restoration failed; the saved power profile needs recovery"); }
}
