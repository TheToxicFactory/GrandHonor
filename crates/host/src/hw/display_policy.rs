//! Pure decisions for the built-in screen during a power-profile transition.

pub(super) fn saver_rate(rates: &[u32], current: u32) -> Option<u32> {
    let target = if rates.contains(&60) {
        60
    } else {
        rates.iter().copied().min()?
    };
    (target != current).then_some(target)
}

/// A still-active automatic request owns HDR only when the user has not overridden it.
pub(super) fn restored_hdr(baseline: bool, requested: bool, manual: bool) -> (bool, bool) {
    let automatic = requested && !manual;
    (automatic || baseline, automatic)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TimeoutOwner {
    pub scheme: u128,
    pub ac: bool,
    pub original: u32,
    pub applied: u32,
}

/// A time picked by hand stands until it is handed back, so the preset must not touch that source.
pub(super) fn preset_touches(manual: Option<u32>) -> bool {
    manual.is_none()
}

/// Picking a time by hand drops a preset's ownership of that source without restoring it.
pub(super) fn release_on_manual(saved: Option<TimeoutOwner>, ac: bool) -> bool {
    saved.is_some_and(|owner| owner.ac == ac)
}

/// The six screen-off times the cards offer by themselves.
pub(crate) const STANDARD_TIMEOUTS: [u32; 6] = [0, 60, 120, 300, 600, 1800];

/// The time a card shows: what Windows reports, or the hand-picked mark when Windows will not answer.
pub(crate) fn shown_timeout(reported: Option<u32>, manual: Option<u32>) -> Option<u32> {
    reported.or(manual)
}

/// The offered screen-off times in ascending order. A time Windows already has joins them when it
/// is not one of the six standard choices, so the card shows it instead of an empty selection.
pub(crate) fn timeout_choices(current: Option<u32>) -> Vec<u32> {
    let mut choices = STANDARD_TIMEOUTS.to_vec();
    if let Some(seconds) = current
        && !choices.contains(&seconds)
    {
        choices.push(seconds);
        choices.sort_unstable();
    }
    choices
}

pub(super) fn timeout_error() -> String {
    grandhonor_core::locale::t(
        "Windows не подтвердила время выключения экрана.",
        "Windows did not confirm the screen timeout.",
        "Windows 未确认屏幕关闭时间。",
    )
    .to_owned()
}

pub(super) fn apply_timeout(
    active: u128,
    ac: bool,
    limit: Option<u32>,
    previous: Option<TimeoutOwner>,
    read: impl Fn(u128, bool) -> Option<u32>,
    write: impl Fn(u128, bool, u32) -> bool,
    persist: impl Fn(Option<TimeoutOwner>) -> Result<(), String>,
) -> Result<(), String> {
    if let Some(saved) = previous {
        let current = read(saved.scheme, saved.ac).ok_or_else(timeout_error)?;
        if saved.scheme == active && saved.ac == ac && Some(saved.applied) == limit && current == saved.applied {
            return Ok(());
        }
        if current == saved.applied && !write(saved.scheme, saved.ac, saved.original) {
            return Err(timeout_error());
        }
        persist(None)?;
    }
    if let Some(limit) = limit {
        let current = read(active, ac).ok_or_else(timeout_error)?;
        if current == 0 || current > limit {
            persist(Some(TimeoutOwner {
                scheme: active,
                ac,
                original: current,
                applied: limit,
            }))?;
            if !write(active, ac, limit) {
                return Err(timeout_error());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefer_sixty_and_skip_redundant_mode_sets() {
        assert_eq!(saver_rate(&[48, 60, 120], 120), Some(60));
        assert_eq!(saver_rate(&[48, 60, 120], 60), None);
        assert_eq!(saver_rate(&[90, 48], 90), Some(48));
        assert_eq!(saver_rate(&[], 120), None);
    }

    #[test]
    fn timeout_retains_ownership_on_failures_and_restores_each_scheme_and_source() {
        use std::{
            cell::{Cell, RefCell},
            collections::BTreeMap,
        };
        let values = RefCell::new(BTreeMap::from([((1, true), 900), ((1, false), 600), ((2, true), 0)]));
        let journal = Cell::new(None);
        let readable = Cell::new(true);
        let writable = Cell::new(true);
        let run = |scheme, ac, limit| {
            apply_timeout(
                scheme,
                ac,
                limit,
                journal.get(),
                |s, a| readable.get().then(|| values.borrow()[&(s, a)]),
                |s, a, value| {
                    if writable.get() {
                        values.borrow_mut().insert((s, a), value);
                    }
                    writable.get()
                },
                |state| {
                    journal.set(state);
                    Ok(())
                },
            )
        };
        run(1, true, Some(120)).unwrap();
        let original = journal.get().unwrap();
        readable.set(false);
        assert!(run(1, false, Some(60)).is_err());
        assert_eq!(journal.get(), Some(original));
        readable.set(true);
        writable.set(false);
        assert!(run(1, false, Some(60)).is_err());
        assert_eq!(journal.get(), Some(original));
        writable.set(true);
        run(1, false, Some(60)).unwrap();
        assert_eq!(values.borrow()[&(1, true)], 900);
        run(2, true, Some(300)).unwrap();
        assert_eq!(values.borrow()[&(1, false)], 600);
        run(2, true, None).unwrap();
        assert_eq!(values.borrow()[&(2, true)], 0);
        writable.set(false);
        assert!(run(1, true, Some(120)).is_err());
        assert!(journal.get().is_some());
        writable.set(true);
        run(1, true, Some(120)).unwrap();
        values.borrow_mut().insert((1, true), 45);
        run(1, true, None).unwrap();
        assert_eq!(values.borrow()[&(1, true)], 45);
        assert_eq!(journal.get(), None);
    }

    #[test]
    fn recheck_hdr_ownership_when_leaving_saver() {
        assert_eq!(restored_hdr(false, false, false), (false, false));
        assert_eq!(restored_hdr(false, true, false), (true, true));
        assert_eq!(restored_hdr(false, true, true), (false, false));
        assert_eq!(restored_hdr(true, false, false), (true, false));
    }

    #[test]
    fn a_time_windows_already_has_joins_the_standard_choices() {
        assert_eq!(timeout_choices(None), vec![0, 60, 120, 300, 600, 1800]);
        assert_eq!(timeout_choices(Some(0)), vec![0, 60, 120, 300, 600, 1800]);
        assert_eq!(timeout_choices(Some(600)), vec![0, 60, 120, 300, 600, 1800]);
        assert_eq!(timeout_choices(Some(240)), vec![0, 60, 120, 240, 300, 600, 1800]);
        assert_eq!(timeout_choices(Some(45)), vec![0, 45, 60, 120, 300, 600, 1800]);
        assert_eq!(timeout_choices(Some(3600)), vec![0, 60, 120, 300, 600, 1800, 3600]);
    }

    #[test]
    fn a_card_shows_what_windows_reports_and_falls_back_to_the_hand_picked_mark() {
        assert_eq!(shown_timeout(Some(240), None), Some(240));
        assert_eq!(shown_timeout(Some(240), Some(600)), Some(240));
        assert_eq!(shown_timeout(None, Some(600)), Some(600));
        assert_eq!(shown_timeout(None, None), None);
    }

    #[test]
    fn a_hand_picked_time_stops_the_preset_and_drops_only_its_own_ownership() {
        assert!(preset_touches(None));
        assert!(!preset_touches(Some(0)));
        assert!(!preset_touches(Some(600)));
        let owned = TimeoutOwner { scheme: 7, ac: true, original: 900, applied: 120 };
        assert!(release_on_manual(Some(owned), true));
        assert!(!release_on_manual(Some(owned), false));
        assert!(!release_on_manual(None, true));
    }
}
