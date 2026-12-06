//! HDR ownership without display APIs. Saver is a temporary request, never a manual action.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Owned {
    pub monitor: String,
    pub before: bool,
    pub applied: bool,
    /// During a write either value may be observed after a crash. Persist before the write.
    pub previous: Option<bool>,
}

#[derive(Default)]
pub(super) struct State {
    pub requested: Option<u32>,
    pub saver: bool,
    pub manual: bool,
    pub owned: Option<Owned>,
}

impl State {
    pub fn reconcile(
        &mut self, requested: Option<u32>, saver: bool, monitor: &str, current: bool,
        mut set: impl FnMut(bool) -> Result<(), String>,
        mut save: impl FnMut(Option<&Owned>) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.requested != requested || self.saver != saver {
            self.manual = false;
            self.requested = requested;
            self.saver = saver;
        }
        if let Some(owned) = self.owned.as_ref() {
            // A disconnected/replaced panel must never receive another panel's baseline.
            if owned.monitor != monitor { return Ok(()); }
            if current != owned.applied && owned.previous != Some(current) {
                save(None)?;
                self.owned = None;
                self.manual = true;
            }
        }
        let wanted = if self.manual { None } else if saver { Some(false) } else { requested.map(|_| true) };
        if let Some(enabled) = wanted {
            let before = self.owned.as_ref().map_or(current, |o| o.before);
            if self.owned.as_ref().is_some_and(|o| o.applied == enabled && o.previous.is_none()) && current == enabled {
                return Ok(());
            }
            let pending = Owned { monitor: monitor.into(), before, applied: enabled, previous: Some(current) };
            save(Some(&pending))?;
            self.owned = Some(pending);
            if current != enabled { set(enabled)?; }
            let confirmed = Owned { previous: None, ..self.owned.as_ref().unwrap().clone() };
            save(Some(&confirmed))?;
            self.owned = Some(confirmed);
        } else if let Some(owned) = self.owned.as_ref() {
            if current != owned.before { set(owned.before)?; }
            save(None)?;
            self.owned = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn step(state: &mut State, hdr: &Cell<bool>, request: Option<u32>, saver: bool) {
        state.reconcile(request, saver, "panel", hdr.get(), |v| { hdr.set(v); Ok(()) }, |_| Ok(())).unwrap();
    }

    #[test]
    fn saver_preserves_auto_hdr_baseline_until_scenario_ends() {
        for request in [1, 2] {
            for before in [false, true] {
                let mut state = State::default();
                let hdr = Cell::new(before);
                step(&mut state, &hdr, Some(request), false);
                assert!(hdr.get());
                step(&mut state, &hdr, Some(request), true);
                assert!(!hdr.get());
                step(&mut state, &hdr, Some(request), false);
                assert!(hdr.get());
                step(&mut state, &hdr, None, false);
                assert_eq!(hdr.get(), before);
                assert!(state.owned.is_none());
            }
        }
    }

    #[test]
    fn failed_restore_retains_ownership_and_retries() {
        let mut state = State::default();
        let hdr = Cell::new(false);
        step(&mut state, &hdr, Some(1), false);
        assert!(state.reconcile(None, false, "panel", true, |_| Err("display busy".into()), |_| Ok(())).is_err());
        assert!(state.owned.is_some());
        step(&mut state, &hdr, None, false);
        assert!(!hdr.get());
    }

    #[test]
    fn recovery_accepts_an_interrupted_write_but_not_another_monitor() {
        let owned = Owned { monitor: "panel".into(), before: false, applied: false, previous: Some(true) };
        let mut state = State { owned: Some(owned), ..Default::default() };
        state.reconcile(None, false, "other", true, |_| panic!("wrong monitor"), |_| Ok(())).unwrap();
        assert!(state.owned.is_some());
        let hdr = Cell::new(true);
        step(&mut state, &hdr, None, false);
        assert!(!hdr.get());
    }

    #[test]
    fn manual_external_change_is_not_overwritten() {
        let mut state = State::default();
        let hdr = Cell::new(false);
        step(&mut state, &hdr, Some(1), false);
        hdr.set(false);
        step(&mut state, &hdr, Some(1), false);
        assert!(!hdr.get());
        assert!(state.owned.is_none());
        assert!(state.manual);
    }

    #[test]
    fn failed_journal_write_prevents_hardware_mutation() {
        let mut state = State::default();
        assert!(state.reconcile(Some(1), false, "panel", false,
            |_| panic!("must journal before writing"), |_| Err("disk full".into())).is_err());
        assert!(state.owned.is_none());
    }
}
