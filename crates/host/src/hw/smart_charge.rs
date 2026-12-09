//! Smart charging, GrandHonor's version of HONOR PC Manager's "Smart charge" / "AC long-duration
//! protection": a laptop that stays on the charger for hours wears its battery at 100 %. With the
//! switch on, after `HOLD_AFTER` on the charger GrandHonor holds the battery at 70–90 % (Office)
//! while the chosen mode is Unrestricted or Travel, and restores that mode when the charger is
//! removed. One thread waits once for the hold time (no timer ticks); nothing runs on battery.

use crate::hw::battery::set_battery_mode;
use crate::settings;
use grandhonor_core::protocol::BatteryMode;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

pub const HOLD_AFTER: Duration = Duration::from_secs(3 * 60 * 60);
const HOLD_MODE: BatteryMode = BatteryMode::Office;

/// Bumped by every charger change or switch change; a waiting hold ends when it moves.
static GENERATION: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

fn bump() -> u64 {
    let (lock, cv) = &GENERATION;
    let generation = lock.lock().map(|mut g| {
        *g += 1;
        *g
    });
    cv.notify_all();
    generation.unwrap_or(0)
}

/// The thresholds the firmware should have now: the hold while it is active, else the choice.
pub fn effective(preferred: BatteryMode) -> BatteryMode {
    if settings::full_charge_once() && !settings::full_charge_restoring() { BatteryMode::Disabled } else { without_one_off(preferred) }
}

pub(super) fn without_one_off(preferred: BatteryMode) -> BatteryMode {
    if settings::smart_charge_holding() {
        HOLD_MODE
    } else {
        preferred
    }
}

fn wants_hold(preferred: Option<BatteryMode>) -> bool {
    matches!(preferred, None | Some(BatteryMode::Disabled) | Some(BatteryMode::Travel))
}

/// Called when the charger is connected or removed (and once at start).
pub fn on_source(on_ac: bool) {
    let generation = bump();
    if !on_ac {
        release();
        return;
    }
    if !settings::smart_charge_enabled() || settings::smart_charge_holding() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("smart-charge".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            // One wait for the whole hold time; a charger change or the switch ends it early.
            let (lock, cv) = &GENERATION;
            let Ok(guard) = lock.lock() else { return };
            let (guard, _) = cv.wait_timeout_while(guard, HOLD_AFTER, |g| *g == generation).unwrap_or_else(|e| e.into_inner());
            if *guard != generation {
                return;
            }
            // The lock stays held while the hold is applied: a charger removal in the meantime
            // (release, which bumps under this lock) waits and then undoes it, instead of
            // finding nothing to release and leaving the hold on battery.
            let _choice = super::battery::CHOICE.lock().unwrap_or_else(|e| e.into_inner());
            if !settings::smart_charge_enabled()
                || settings::full_charge_once()
                || !wants_hold(settings::preferred_battery_protection())
            {
                return;
            }
            match set_battery_mode(HOLD_MODE) {
                Ok(()) => {
                    settings::set_smart_charge_holding(true);
                    crate::log::info("Smart charging: holding the battery at 70-90% after 3 h on the charger");
                    crate::osd::notify(
                        crate::osd::Icon::Battery,
                        grandhonor_core::locale::t(
                            "Умная зарядка: держим 70–90%",
                            "Smart charging: holding 70–90%",
                            "智能充电：保持 70–90%",
                        ));
                }
                Err(err) => crate::log::error_with("Smart charging could not set the hold", &err),
            }
            drop(guard);
        });
}

/// Ends a hold and puts the chosen mode back (charger removed, switch turned off).
pub fn release() {
    bump();
    let _choice = super::battery::CHOICE.lock().unwrap_or_else(|e| e.into_inner());
    if !settings::smart_charge_holding() {
        return;
    }
    let preferred = settings::preferred_battery_protection().unwrap_or(BatteryMode::Disabled);
    let target = if settings::full_charge_once() && !settings::full_charge_restoring() { BatteryMode::Disabled } else { preferred };
    match set_battery_mode(target) {
        Ok(()) => {
            settings::set_smart_charge_holding(false);
            crate::log::info("Smart charging: hold released");
        }
        Err(err) => crate::log::error_with("Smart charging could not restore the battery mode", &err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_full_charge_modes_are_held() {
        assert!(wants_hold(Some(BatteryMode::Disabled)));
        assert!(wants_hold(Some(BatteryMode::Travel)));
        assert!(!wants_hold(Some(BatteryMode::Home)));
        assert!(!wants_hold(Some(BatteryMode::Office)));
    }
}
