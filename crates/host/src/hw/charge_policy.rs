//! Durable state of a one-off full charge. Pending restore survives every failing step.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OnceState { Idle, Charging, RestorePending }

impl OnceState {
    pub fn from_code(value: u32) -> Self {
        match value { 1 => Self::Charging, 2 => Self::RestorePending, _ => Self::Idle }
    }
    pub fn code(self) -> u32 {
        match self { Self::Idle => 0, Self::Charging => 1, Self::RestorePending => 2 }
    }
}

/// A crash/partial EC command must request restoration, not claim an active full charge.
pub(super) fn start_once(
    mut persist: impl FnMut(OnceState) -> Result<(), String>,
    lift_and_confirm: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    persist(OnceState::RestorePending)?;
    lift_and_confirm()?;
    persist(OnceState::Charging)
}

pub(super) fn restore_once(
    state: OnceState,
    mut persist: impl FnMut(OnceState) -> Result<(), String>,
    apply_without_once_override: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    if state == OnceState::Idle { return Ok(false); }
    persist(OnceState::RestorePending)?;
    apply_without_once_override()?;
    persist(OnceState::Idle)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn firmware_failure_keeps_pending_and_second_attempt_restores() {
        let state = Cell::new(OnceState::Charging);
        let attempts = Cell::new(0);
        let persist = |s| { state.set(s); Ok(()) };
        assert!(restore_once(state.get(), persist, || {
            attempts.set(attempts.get() + 1); Err("EC unavailable".into())
        }).is_err());
        assert_eq!(state.get(), OnceState::RestorePending);
        assert!(restore_once(state.get(), persist, || {
            attempts.set(attempts.get() + 1); Ok(())
        }).unwrap());
        assert_eq!(state.get(), OnceState::Idle);
        assert_eq!(attempts.get(), 2);
    }

    #[test]
    fn persist_precedes_effect_and_failed_commit_remains_retryable() {
        let events = RefCell::new(Vec::new());
        assert!(restore_once(OnceState::Charging, |s| {
            events.borrow_mut().push(s.code());
            if s == OnceState::Idle { Err("disk full".into()) } else { Ok(()) }
        }, || { events.borrow_mut().push(99); Ok(()) }).is_err());
        assert_eq!(*events.borrow(), vec![2, 99, 0]);
        assert!(restore_once(OnceState::Charging, |_| Err("disk full".into()),
            || panic!("must persist intent first")).is_err());
        assert!(!restore_once(OnceState::Idle, |_| panic!(), || panic!()).unwrap());
    }

    #[test]
    fn interrupted_start_is_always_a_pending_restore() {
        for fail_effect in [true, false] {
            let state = Cell::new(OnceState::Idle);
            assert!(start_once(|next| {
                if next == OnceState::Charging { return Err("commit failed".into()); }
                state.set(next); Ok(())
            }, || if fail_effect { Err("partial EC write".into()) } else { Ok(()) }).is_err());
            assert_eq!(state.get(), OnceState::RestorePending);
        }
        assert!(start_once(|_| Err("prepare failed".into()), || panic!("write before durable intent")).is_err());
    }
}
