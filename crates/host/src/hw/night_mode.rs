//! Power → Quiet nights: between two hours the profile is Balanced, whatever the profile of the
//! day is; afterwards the profile from before comes back. One thread sleeps until the next
//! boundary (at most an hour).

use super::power::{self, ProfileReason};
use crate::settings;
use grandhonor_core::locale::t;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;
use windows::Win32::System::SystemInformation::GetLocalTime;

fn shared() -> &'static (Mutex<u64>, Condvar) {
    static S: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();
    S.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

/// Is `hour` inside [from, to), a window that may wrap past midnight (from == to: never).
pub fn in_window(hour: u32, from: u32, to: u32) -> bool {
    if from < to { hour >= from && hour < to } else if from > to { hour >= from || hour < to } else { false }
}

fn secs_until_boundary(from: u32, to: u32) -> u64 {
    let st = unsafe { GetLocalTime() };
    let now = u64::from(st.wHour) * 3600 + u64::from(st.wMinute) * 60 + u64::from(st.wSecond);
    [from, to]
        .iter()
        .map(|&h| {
            let at = u64::from(h) * 3600;
            if at > now { at - now } else { 86_400 - now + at }
        })
        .min()
        .unwrap_or(3600)
}

pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new().name("quiet-nights".into()).stack_size(128 * 1024).spawn(run);
    });
}

/// Settings changed or the laptop woke: check the window now.
pub fn poke() {
    let (lock, cv) = shared();
    if let Ok(mut g) = lock.lock() {
        *g += 1;
    }
    cv.notify_all();
}

pub(crate) fn requested_now() -> bool {
    let (from, to) = settings::night_mode_hours();
    let hour = u32::from(unsafe { GetLocalTime() }.wHour);
    settings::night_mode_enabled() && in_window(hour, from, to)
}

fn apply() {
    let Some(applied) = power::reconcile(false) else { return };
    if applied.reason == ProfileReason::Night {
        let (_, to) = settings::night_mode_hours();
        let text = format!("{} {to:02}:00", t("Баланс до", "Balanced until", "平衡至"));
        crate::osd::notify(applied.profile.icon(), &text);
    } else {
        power::notify_applied(applied);
    }
}

fn run() {
    let (lock, cv) = shared();
    let mut seen = 0;
    loop {
        apply();
        let busy = settings::night_mode_enabled();
        let Ok(guard) = lock.lock() else { return };
        let guard = if busy {
            // Until the next boundary (at most an hour, so a changed clock is caught too).
            let (from, to) = settings::night_mode_hours();
            let wait = Duration::from_secs(secs_until_boundary(from, to).clamp(1, 3600));
            cv.wait_timeout_while(guard, wait, |g| *g == seen).unwrap_or_else(|e| e.into_inner()).0
        } else {
            // Off: sleep until the setting changes.
            cv.wait_while(guard, |g| *g == seen).unwrap_or_else(|e| e.into_inner())
        };
        seen = *guard;
    }
}

#[cfg(test)]
mod tests {
    use super::in_window;

    #[test]
    fn windows_wrap_past_midnight() {
        assert!(in_window(23, 23, 7));
        assert!(in_window(3, 23, 7));
        assert!(!in_window(7, 23, 7));
        assert!(!in_window(12, 23, 7));
        assert!(in_window(13, 12, 14));
        assert!(!in_window(5, 5, 5));
    }
}
