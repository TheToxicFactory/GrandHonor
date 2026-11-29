//! Temperature cap per power profile: Saver 50 °C, Balanced 60 °C, Performance 70 °C,
//! Maximum 80 °C. There is no firmware temperature limit we can set without BIOS changes, so
//! the host holds it: every 2 s it reads the CPU temperature (one firmware call) and, above the
//! cap, lowers the maximum processor state in 10 % steps (down to 30 %) through the power scheme; once
//! the CPU is 5 °C below the cap the clock is raised again step by step until the limit is gone.
//! One thread runs only while a profile is applied; it ends when GrandHonor quits.

use super::cpu_profile::{self, Profile};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Steps of the maximum processor state, %; 30 % is the floor (about 1 GHz, still usable).
const STEP: u32 = 10;
const FLOOR: u32 = 30;
const HYSTERESIS: i32 = 5;

/// The profile and source the regulator follows (0 = none yet).
static PROFILE: AtomicU32 = AtomicU32::new(0);
static ON_AC: AtomicBool = AtomicBool::new(true);
static STARTED: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

pub fn cap_celsius(profile: Profile) -> i32 {
    match profile {
        Profile::Quiet => 50,
        Profile::Balanced => 60,
        Profile::Performance => 70,
        Profile::Maximum => 80,
    }
}

/// Called after every profile change: the regulator follows the new profile and source.
pub fn follow(profile: Profile, ac: bool) {
    PROFILE.store(profile as u32, Ordering::Release);
    ON_AC.store(ac, Ordering::Release);
    if !STARTED.swap(true, Ordering::AcqRel) {
        let spawned = std::thread::Builder::new().name("thermal-cap".into()).stack_size(256 * 1024).spawn(run);
        if spawned.is_err() {
            STARTED.store(false, Ordering::Release);
        }
    }
}

/// GrandHonor quits: stop and lift the clock limit, so the scheme keeps only the profile's values.
pub fn stop() {
    STOP.store(true, Ordering::Release);
    if let Some(profile) = Profile::from_code(PROFILE.load(Ordering::Acquire)) {
        let _ = cpu_profile::set_thermal_limit(0, ON_AC.load(Ordering::Acquire), profile);
    }
}

fn run() {
    let _com = crate::hw::com::ComGuard::mta();
    let _session = super::sensors::keep_session_on_this_thread();
    let mut limit = 0u32;
    // Ticks in a row below the cap: the limit eases off only every third one, so it does not
    // saw between full turbo and the floor (measured: 30 % -> off in 15 s, peaks of 48 W).
    let mut cool_ticks = 0u32;
    let mut followed = (0u32, true);
    while !STOP.load(Ordering::Acquire) {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let Some(profile) = Profile::from_code(PROFILE.load(Ordering::Acquire)) else { continue };
        let ac = ON_AC.load(Ordering::Acquire);
        // A new profile or source starts without a limit.
        if followed != (profile as u32, ac) {
            followed = (profile as u32, ac);
            if limit != 0 {
                limit = 0;
                let _ = cpu_profile::set_thermal_limit(0, ac, profile);
            }
        }
        super::sensors::refresh_tray_icons(true, false, false);
        let Some(temp) = super::sensors::tray_readings()[0] else { continue };
        let cap = cap_celsius(profile);
        if temp >= cap - HYSTERESIS {
            cool_ticks = 0;
        }
        let next = if temp > cap {
            let from = if limit == 0 { 100 } else { limit };
            from.saturating_sub(STEP).max(FLOOR)
        } else if limit != 0 && temp < cap - HYSTERESIS {
            cool_ticks += 1;
            if cool_ticks % 3 != 0 {
                limit
            } else if limit + STEP >= 100 {
                // Off (turbo back) only when well below the cap; else stay at 90 %.
                if temp < cap - 2 * HYSTERESIS { 0 } else { 90 }
            } else {
                limit + STEP
            }
        } else {
            limit
        };
        if next != limit {
            limit = next;
            crate::log::info(&format!("Temperature cap {cap} °C at {temp} °C: clock limit {}", if limit == 0 { "off".to_string() } else { format!("{limit} %") }));
            if !cpu_profile::set_thermal_limit(limit, ac, profile) {
                crate::log::error("Temperature cap: the power scheme refused the clock limit");
            }
        }
    }
}
