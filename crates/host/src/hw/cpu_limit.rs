//! GrandHonor 2.2–2.5 cap backups lack both scheme identity and last-written value. They
//! cannot authorize a write to today's active scheme. Keep them for explicit migration.

use crate::settings;
use std::sync::{Mutex, atomic::{AtomicBool, Ordering}};

static LEGACY_PENDING: AtomicBool = AtomicBool::new(false);
static STATUS: Mutex<Option<String>> = Mutex::new(None);

pub fn legacy_recovery_pending() -> bool { LEGACY_PENDING.load(Ordering::Acquire) }
pub fn recovery_status() -> Option<String> { STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone() }

/// No hardware mutation is possible without a saved GUID/ownership. The user can explicitly
/// acknowledge these records after a diagnostic copy, through cpu_profile's migration API.
pub fn restore_original() -> bool {
    let pending = ["CpuCapOriginalAc", "CpuCapOriginalDc"].iter().any(|name| settings::store::get(name).is_some());
    LEGACY_PENDING.store(pending, Ordering::Release);
    let next = pending.then(|| "Legacy CPU cap recovery has no saved scheme identity; current settings and old records were preserved".to_owned());
    let mut status = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    if *status != next {
        if let Some(error) = &next { crate::log::error(error); }
        *status = next;
        crate::panel_host::invalidate_state();
    }
    if !pending { settings::clear_cpu_limits(); }
    !pending
}
