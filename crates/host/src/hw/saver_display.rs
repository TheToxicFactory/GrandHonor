//! Apply screen options and restore only values previously changed by GrandHonor.
use super::{
    display, display_hdr, display_policy, display_tune,
    profile_options::{Refresh, Screen},
    wmi,
};
use crate::settings::{self, DisplayValue, ScreenOwnership};
use grandhonor_core::locale::t;
use std::sync::Mutex;

pub(super) struct Controller {
    owner: ScreenOwnership,
    last: Option<Screen>,
}
static ACTIVE: Mutex<Option<Controller>> = Mutex::new(None);

pub(super) fn pending() -> bool {
    ACTIVE
        .lock()
        .is_ok_and(|state| state.as_ref().is_some_and(|s| s.last.is_none()))
}

fn unavailable() -> String {
    t(
        "Экран пока не подтвердил настройку. GrandHonor повторит её при изменении дисплея или питания.",
        "The screen has not confirmed the setting yet. GrandHonor will retry when display or power changes.",
        "屏幕尚未确认设置，GrandHonor 将在显示或电源状态变化时重试。",
    )
    .to_owned()
}

#[derive(Clone, Copy)]
enum Field {
    Rate,
    Brightness,
}
impl Field {
    fn slot(self, owner: &mut ScreenOwnership) -> &mut Option<DisplayValue> {
        match self {
            Self::Rate => &mut owner.rate,
            Self::Brightness => &mut owner.brightness,
        }
    }
}

fn save(
    owner: &mut ScreenOwnership,
    field: Field,
    value: Option<DisplayValue>,
) -> Result<(), String> {
    if *field.slot(owner) == value {
        return Ok(());
    }
    let mut next = owner.clone();
    *field.slot(&mut next) = value;
    settings::save_screen_owner(&next)?;
    *owner = next;
    Ok(())
}

fn apply_value(
    owner: &mut ScreenOwnership,
    field: Field,
    before: u32,
    current: u32,
    target: impl FnOnce(u32) -> u32,
    set: impl FnOnce(u32) -> bool,
) -> Result<(), String> {
    let owned = field
        .slot(owner)
        .filter(|v| v.applied == before || v.pending == Some(before));
    let original = owned.map_or(before, |v| v.original);
    let next = target(original);
    if next != current {
        // Keep both possible readbacks across an interruption between the journal and the device write.
        save(
            owner,
            field,
            Some(DisplayValue {
                original,
                applied: before,
                pending: Some(next),
            }),
        )?;
        if !set(next) {
            return Err(unavailable());
        }
    }
    save(
        owner,
        field,
        (next != original).then_some(DisplayValue {
            original,
            applied: next,
            pending: None,
        }),
    )
}

pub(super) fn follow(screen: Screen, force: bool) -> Result<(), String> {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    active
        .get_or_insert_with(Controller::load)
        .apply(screen, force)
}

fn set_brightness(target: u32) -> bool {
    if !wmi::set_wmi_brightness(target) {
        return false;
    }
    // Some panels acknowledge WmiSetBrightness before CurrentBrightness catches up.
    // Read back with a bounded delay only when needed. Never repeat the write.
    for delay in [0, 25, 50, 100, 200, 300] {
        if delay != 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay));
        }
        if wmi::display_brightness_now() == Some(target) {
            return true;
        }
    }
    false
}

/// A charger preset is the level to restore when a stricter profile cap ends.
pub(crate) fn preset_brightness(ac: bool, level: u32, cap: Option<u32>) -> Result<(), String> {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let state = active.get_or_insert_with(Controller::load);
    let source = display::brightness_source()
        .filter(|key| key.1 == ac)
        .ok_or_else(unavailable)?;
    state.select_source(Some(source))?;
    let monitor = display::built_in_key().ok_or_else(unavailable)?;
    if state.owner.monitor != monitor {
        state.owner = ScreenOwnership {
            monitor,
            brightness_source: state.owner.brightness_source.clone(),
            ..Default::default()
        };
        settings::save_screen_owner(&state.owner)?;
    }
    let target = cap.map_or(level, |limit| level.min(limit));
    let current = wmi::display_brightness_now().ok_or_else(unavailable)?;
    state.last = None;
    save(
        &mut state.owner,
        Field::Brightness,
        Some(DisplayValue {
            original: level,
            applied: current,
            pending: Some(target),
        }),
    )?;
    if !set_brightness(target) {
        return Err(unavailable());
    }
    save(
        &mut state.owner,
        Field::Brightness,
        (target != level).then_some(DisplayValue {
            original: level,
            applied: target,
            pending: None,
        }),
    )
}

impl Controller {
    fn select_source(&mut self, source: Option<(String, bool)>) -> Result<(), String> {
        if let (Some(previous), Some(saved)) =
            (&self.owner.brightness_source, self.owner.brightness)
        {
            if source.is_none() {
                return Err(unavailable());
            }
            if Some(previous) != source.as_ref() {
                if !display::release_inactive_brightness(previous, saved) {
                    return Err(unavailable());
                }
                save(&mut self.owner, Field::Brightness, None)?;
            }
        }
        self.owner.brightness_source = source;
        Ok(())
    }

    pub(super) fn load() -> Self {
        Self {
            owner: settings::screen_owner(),
            last: None,
        }
    }

    pub(super) fn apply(&mut self, screen: Screen, force: bool) -> Result<(), String> {
        let source = display::brightness_source();
        if !force && Some(screen) == self.last && self.owner.brightness_source == source {
            return Ok(());
        }
        let _transition = display_tune::MODE_CHANGE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Mark pending before reads so every failure remains retryable on the next event.
        self.last = None;
        self.select_source(source)?;
        let mut rate_needed = screen.refresh.is_some() || self.owner.rate.is_some();
        let mut brightness_needed =
            screen.brightness_cap.is_some() || self.owner.brightness.is_some();
        if rate_needed || brightness_needed {
            let monitor = display::built_in_key().ok_or_else(unavailable)?;
            if self.owner.monitor != monitor {
                let fresh = ScreenOwnership {
                    monitor,
                    brightness_source: self.owner.brightness_source.clone(),
                    ..Default::default()
                };
                if self.owner.rate.is_some() || self.owner.brightness.is_some() {
                    settings::save_screen_owner(&fresh)?;
                }
                self.owner = fresh;
                rate_needed = screen.refresh.is_some();
                brightness_needed = screen.brightness_cap.is_some();
            }
        }
        // Capture baselines before HDR and refresh changes can reset the brightness.
        let rate = rate_needed.then(display::profile_rates).flatten();
        let brightness = brightness_needed
            .then(wmi::display_brightness_now)
            .flatten();
        let mut outcome = display_hdr::set_profile(screen.hdr);
        if rate_needed {
            let result = rate.ok_or_else(unavailable).and_then(|(rates, before)| {
                let (_, current) = display::profile_rates().ok_or_else(unavailable)?;
                apply_value(
                    &mut self.owner,
                    Field::Rate,
                    before,
                    current,
                    |base| match screen.refresh {
                        Some(Refresh::Sixty) => {
                            display_policy::saver_rate(&rates, base).unwrap_or(base)
                        }
                        Some(Refresh::Highest) => rates.iter().copied().max().unwrap_or(base),
                        None => base,
                    },
                    display::set_refresh_rate,
                )
            });
            outcome = outcome.and(result);
        }
        if brightness_needed {
            let result = brightness.ok_or_else(unavailable).and_then(|before| {
                let current = wmi::display_brightness_now().ok_or_else(unavailable)?;
                apply_value(
                    &mut self.owner,
                    Field::Brightness,
                    before,
                    current,
                    |base| screen.brightness_cap.map_or(base, |limit| base.min(limit)),
                    set_brightness,
                )
            });
            outcome = outcome.and(result);
        }
        outcome?;
        self.last = Some(screen);
        Ok(())
    }
}
