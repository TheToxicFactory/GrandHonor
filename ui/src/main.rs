#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod browser_link;
mod launcher;
mod qa;
mod shortcut_icon;

use gpui::{
    Animation, AnimationExt, AnyElement, App, Application, Bounds, Context, Div, ElementId,
    FocusHandle, Font, FontFallbacks, FontFeatures, FontStyle, FontWeight,
    IntoElement, KeyDownEvent, SharedString, Stateful, Styled, TitlebarOptions, Window, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, relative, rgb, rgba, size,
};
use grandhonor_core::locale::{AppLanguage, set_language_override, t};
use grandhonor_core::protocol::{
    ControlItem, PANEL_TELEMETRY_COMMAND, PANEL_UPDATE_COMMAND, PANEL_TELEMETRY_INTERVAL_MS, PanelRequest, PanelState, PanelUpdate,
    SliderPhase, TelemetrySummary, now_dotnet_ticks,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};


fn window_hwnd(window: &Window) -> Option<isize> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(raw) => Some(raw.hwnd.get()),
        _ => None,
    }
}
use serde::de::DeserializeOwned;
use std::collections::{HashMap, HashSet, VecDeque};
use grandhonor_core::ui_state::{assign_control_keys, resolve_command, find_control, find_page, retain_page_path, place_at_edge, WorkArea, TaskbarEdge};
use std::io::{self, Write};
use std::mem::size_of;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FLYOUT_WIDTH: f32 = 860.0;
const FLYOUT_HEIGHT: f32 = 680.0;
const EDGE_MARGIN: f32 = 12.0;
const LIVE_UPDATE_INTERVAL: Duration = Duration::from_millis(50);

/// Holds a reading steady: a new value is shown only when it differs by at least `step` or
/// has persisted for `PERSIST` samples (1.5 s at 0.5 s), so sensor noise of ±1 does not make the
/// figure dance. A missing reading clears it at once: no stale value is ever kept on screen.
#[derive(Default, Clone, Copy)]
struct Hold {
    shown: Option<f64>,
    candidate: Option<f64>,
    seen: u8,
}

const PERSIST: u8 = 3;

impl Hold {
    fn update(&mut self, value: Option<f64>, step: f64) -> Option<f64> {
        let Some(v) = value else {
            *self = Self::default();
            return None;
        };
        match self.shown {
            None => self.shown = Some(v),
            Some(shown) if (v - shown).abs() >= step => {
                self.shown = Some(v);
                self.candidate = None;
                self.seen = 0;
            }
            Some(shown) if (v - shown).abs() < f64::EPSILON => {
                self.candidate = None;
                self.seen = 0;
            }
            Some(_) => {
                if self.candidate.is_some_and(|c| (c - v).abs() < step / 2.0) {
                    self.seen += 1;
                } else {
                    self.candidate = Some(v);
                    self.seen = 1;
                }
                if self.seen >= PERSIST {
                    self.shown = self.candidate;
                    self.candidate = None;
                    self.seen = 0;
                }
            }
        }
        self.shown
    }
}

/// A steady display of the estimated CPU clock; never used for power flow or watt readings.
#[derive(Default, Clone, Copy)]
struct SmoothClock {
    average: Option<f64>,
    hold: Hold,
}

impl SmoothClock {
    fn update(&mut self, value: Option<f64>, step: f64) -> Option<f64> {
        let Some(v) = value else {
            *self = Self::default();
            return None;
        };
        let avg = match self.average {
            // Clock estimates are intentionally smoothed between 0.5 s samples.
            Some(a) => a + (v - a) * 0.35,
            None => v,
        };
        self.average = Some(avg);
        self.hold.update(Some((avg * 10.0).round() / 10.0), step)
    }
}

/// Steadies the Power tab readings between samples.
#[derive(Default)]
struct Stabilizer {
    cpu_temp: Hold,
    battery_temp: Hold,
    fan1: Hold,
    fan2: Hold,
    cpu_mhz: SmoothClock,
}

impl Stabilizer {
    fn apply(&mut self, mut t: TelemetrySummary) -> TelemetrySummary {
        let int = |v: Option<f64>| v.map(|x| x.round() as i32);
        t.cpu_temp = int(self.cpu_temp.update(t.cpu_temp.map(f64::from), 2.0));
        t.battery_temp = int(self.battery_temp.update(t.battery_temp.map(f64::from), 2.0));
        // Fans: steps of 10 rpm, hold within 100 rpm; 0 (stopped) is shown at once.
        let fan = |hold: &mut Hold, v: Option<i32>| match v {
            Some(0) => {
                *hold = Hold::default();
                hold.update(Some(0.0), 100.0).map(|x| x as i32)
            }
            other => int(hold.update(other.map(|r| (f64::from(r) / 10.0).round() * 10.0), 100.0)),
        };
        t.fan1_rpm = fan(&mut self.fan1, t.fan1_rpm);
        t.fan2_rpm = fan(&mut self.fan2, t.fan2_rpm);
        // Keep every power reading from this sample. Mixing past and present values can
        // show charging after AC removal, retain old watts at zero, and prolong settling.
        // Decimal rounding belongs to text formatting, after the flow direction is chosen.
        // Clock: held within 50 MHz, shown in steps of 10 MHz.
        t.cpu_mhz = self.cpu_mhz.update(t.cpu_mhz.map(f64::from), 50.0).map(|v| ((v / 10.0).round() * 10.0) as u32);
        t
    }
}

struct Panel {
    snapshot: Option<PanelState>,
    /// Semantic page keys; captions come from the current snapshot.
    path: Vec<String>,
    busy: bool,
    polling: bool,
    pending_commands: VecDeque<Pending>,
    /// A result remains visible until dismissed, including after a background refresh.
    notice: Option<(String, bool)>,
    pinned: bool,
    expanded_help: HashSet<String>,
    /// Only a live request retains a watchdog; successful polls leave no delayed wakeups.
    request_watchdog: Option<gpui::Task<()>>,
    telemetry_task: Option<gpui::Task<()>>,
    hide_timer: Option<gpui::Task<()>>,
    /// Bumped by every request; the slow-host timer compares it.
    request_seq: u64,
    /// No answer within the time limit: a banner says the host is slow.
    host_slow: bool,
    /// The panel lost focus while the host showed a dialog: take it back afterwards.
    refocus_after_busy: bool,
    /// The command whose control shows the busy state (only that one dims).
    busy_command: Option<u32>,
    disconnected: bool,
    was_active: bool,
    focus: FocusHandle,
    /// Switches and choices that changed with the last snapshot (they animate once).
    motion: Motion,
    generation: u64,
    /// Tab the selection pill slides from, and a counter that restarts that slide.
    tab_from: Option<usize>,
    tab_generation: u64,
    stable: Stabilizer,
    /// The Power tab shows every sensor row, not only the main ones.
    sensors_expanded: bool,
    /// Hidden after losing focus (kept warm so the next tray click shows it at once); bumped
    /// on every hide so only the latest hide's timer ends the process.
    hidden: bool,
    hide_generation: u64,
    reveal: Option<PanelReveal>,
    /// Whether the window frame colour was applied for the dark (true) or light theme.
    framed_dark: Option<bool>,
    /// Position (0–1) of the slider knob while it is dragged, and the stop last sent.
    slider_drag: Option<f32>,
    slider_sent: Option<u32>,
    /// Identities captured by the rendered slider that began this drag.
    slider_keys: Vec<String>,
    slider_owner: Option<String>,
    slider_live: bool,
    slider_last_preview: Option<Instant>,
    slider_preview_timer: Option<gpui::Task<()>>,
    /// Display changes may transiently deactivate the flyout just after a live write.
    live_focus_until: Option<Instant>,
    /// True while the pointer holds the knob; afterwards `slider_drag` keeps the released
    /// stop until the host's next snapshot shows it, so the knob does not jump back.
    slider_active: bool,
    /// Track bounds from the last paint.
    slider_bounds: std::rc::Rc<std::cell::RefCell<HashMap<String, Bounds<gpui::Pixels>>>>,
    /// Scroll position of every page, so "Back" returns to where you were.
    scroll: HashMap<String, gpui::ScrollHandle>,
}

/// A queued action is resolved against the newest menu, never replayed by an obsolete id.
#[derive(Clone, Debug, PartialEq)]
enum Pending {
    Command { key: String },
    Stop { key: String, slider: String, phase: Option<SliderPhase> },
    Refresh,
}

enum Reply {
    Panel(PanelState),
    Update(PanelUpdate),
}

fn queue_slider_stop(queue: &mut VecDeque<Pending>, key: String, slider: String, phase: Option<SliderPhase>) {
    // A final commit supersedes an unsent preview. A new drag must not erase the previous
    // gesture's queued commit, even if it happens on the same slider.
    if matches!(queue.back(), Some(Pending::Stop { slider: previous, phase: previous_phase, .. })
        if *previous == slider && (phase != Some(SliderPhase::Preview) || *previous_phase == Some(SliderPhase::Preview))) {
        queue.pop_back();
    }
    queue.push_back(Pending::Stop { key, slider, phase });
}

fn keep_after_deactivation(busy: bool, dragging: bool, recent_live_write: bool, explicit_exit: bool) -> bool {
    !explicit_exit && (busy || dragging || recent_live_write)
}

fn live_preview_delay(phase: Option<SliderPhase>, elapsed: Option<Duration>) -> Option<Duration> {
    if phase != Some(SliderPhase::Preview) { return None; }
    elapsed.and_then(|elapsed| LIVE_UPDATE_INTERVAL.checked_sub(elapsed)).filter(|delay| !delay.is_zero())
}

/// A real click outside / Alt-Tab / Windows-key action still dismisses the flyout. Only
/// unsolicited activation churn around our display write is protected by the short guard.
fn explicit_focus_exit(window: &Window) -> bool {
    unsafe {
        if [0x12, 0x5B, 0x5C].into_iter().any(|key| GetAsyncKeyState(key) < 0) { return true; }
        if ![0x01, 0x02, 0x04].into_iter().any(|key| GetAsyncKeyState(key) < 0) { return false; }
        let Some(hwnd) = window_hwnd(window) else { return true };
        let mut point = Point::default();
        let mut rect = Rect::default();
        if GetCursorPos(&mut point) == 0 || GetWindowRect(hwnd, &mut rect) == 0 { return true; }
        point.x < rect.left || point.x >= rect.right || point.y < rect.top || point.y >= rect.bottom
    }
}

/// A temporary window region reveals the system backdrop and its content together.
struct PanelReveal {
    hwnd: windows::Win32::Foundation::HWND,
    size: (i32, i32),
    anchor: (i32, i32),
    scale: f32,
    start: std::time::Instant,
    closing_from: Option<f32>,
}

impl PanelReveal {
    fn begin(window: &Window) -> Option<Self> {
        use windows::Win32::Foundation::{HWND, RECT};
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
        let hwnd = HWND(window_hwnd(window)? as *mut _);
        let mut enabled = 0i32;
        let mut rect = RECT::default();
        unsafe {
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut enabled).cast()), Default::default()).ok()?;
            GetWindowRect(hwnd, &mut rect).ok()?;
        }
        if enabled == 0 { return None; }
        let size = (rect.right - rect.left, rect.bottom - rect.top);
        if size.0 <= 0 || size.1 <= 0 { return None; }
        let anchor = parse_tray_rect().map_or(size, |tray| (
            tray.left.midpoint(tray.right).saturating_sub(rect.left).clamp(0, size.0),
            tray.top.midpoint(tray.bottom).saturating_sub(rect.top).clamp(0, size.1),
        ));
        Some(Self { hwnd, size, anchor, scale: window.scale_factor(), start: std::time::Instant::now(), closing_from: None })
    }

    fn progress(&self) -> f32 {
        let elapsed = self.start.elapsed().as_secs_f32();
        match self.closing_from {
            Some(from) => (from - elapsed / 0.22).max(0.0),
            None => (elapsed / 0.42).min(1.0),
        }
    }

    fn step(&self) -> bool {
        use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn};
        let t = self.progress();
        if (self.closing_from.is_none() && t >= 1.0) || (self.closing_from.is_some() && t <= 0.0) { return false; }
        let expand = |span: i32, seed: f32, progress: f32| {
            let seed = (seed * self.scale).min(span as f32);
            (span as f32 - (span as f32 - seed) * (1.0 - progress).powi(3)).round() as i32
        };
        let (w, h) = self.size;
        let width = expand(w, 44.0, t);
        let height = expand(h, 20.0, ((t - 0.08) / 0.92).max(0.0));
        let left = (self.anchor.0 - width / 2).clamp(0, w - width);
        let top = (self.anchor.1 - height / 2).clamp(0, h - height);
        let diameter = ((16.0 + 20.0 * (1.0 - t)) * self.scale).round() as i32;
        unsafe {
            let region = CreateRoundRectRgn(left, top, left + width, top + height, diameter, diameter);
            if region.0.is_null() { return false; }
            // Windows owns a successfully installed region.
            if SetWindowRgn(self.hwnd, Some(region), true) == 0 {
                let _ = DeleteObject(region.into());
                return false;
            }
        }
        true
    }
}

impl Drop for PanelReveal {
    fn drop(&mut self) {
        unsafe { windows::Win32::Graphics::Gdi::SetWindowRgn(self.hwnd, None, true); }
    }
}

/// How long a hidden panel stays warm before its process exits.
const WARM_FOR: Duration = Duration::from_secs(15);

impl Panel {
    fn navigate(&mut self, mut path: Vec<String>, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.snapshot else { return };
        retain_page_path(&snapshot.items, &mut path);
        if path.is_empty() { return; }
        if self.path != path {
            self.slider_finish(cx);
            self.path = path;
            self.slider_active = false;
            self.slider_drag = None;
            self.slider_sent = None;
            self.slider_keys.clear();
            self.slider_owner = None;
            self.slider_bounds.borrow_mut().clear();
        }
    }

    fn toggle_pin(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        self.refocus_after_busy = false;
        if let Some(hwnd) = window_hwnd(window) {
            let name: Vec<u16> = "GrandHonor.Pinned".encode_utf16().chain([0]).collect();
            unsafe { SetPropW(hwnd, name.as_ptr(), isize::from(self.pinned)); }
        }
        cx.notify();
    }

    fn close_from_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.slider_finish(cx);
        let from = self.reveal.as_ref().map_or(1.0, PanelReveal::progress);
        if self.reveal.is_none() {
            self.reveal = PanelReveal::begin(window);
        }
        if let Some(reveal) = &mut self.reveal {
            if reveal.closing_from.is_none() {
                reveal.closing_from = Some(from);
                reveal.start = std::time::Instant::now();
                cx.notify();
            }
        } else {
            window.remove_window();
        }
    }

    fn hide_warm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.slider_finish(cx);
        let Some(hwnd) = window_hwnd(window) else {
            window.remove_window();
            return;
        };
        self.reveal = None;
        self.hidden = true;
        // A hidden window does no periodic polling. Reopening starts one fresh task.
        self.telemetry_task = None;
        self.hide_generation += 1;
        let generation = self.hide_generation;
        let name: Vec<u16> = "GrandHonor.HiddenAt".encode_utf16().chain([0]).collect();
        unsafe {
            // When it hid: the host ignores a tray click right after (that click closed it).
            SetPropW(hwnd, name.as_ptr(), GetTickCount() as isize);
            ShowWindow(hwnd, 0); // SW_HIDE
        }
        let timer = cx.background_executor().clone();
        self.hide_timer = Some(cx.spawn(async move |panel, cx| {
            timer.timer(WARM_FOR).await;
            let _ = panel.update(cx, |panel, cx| {
                if panel.hidden && panel.hide_generation == generation && unsafe { IsWindowVisible(hwnd) } == 0 {
                    cx.quit();
                }
            });
        }));
    }

    fn start_telemetry(&mut self, cx: &mut Context<Self>) {
        if self.telemetry_task.is_some() || self.hidden || self.disconnected { return; }
        let timer = cx.background_executor().clone();
        self.telemetry_task = Some(cx.spawn(async move |panel, cx| {
            let mut tick = 0u64;
            loop {
                timer.timer(Duration::from_millis(PANEL_TELEMETRY_INTERVAL_MS)).await;
                tick += 1;
                let keep = panel.update(cx, |panel, cx| {
                    let power = panel.path.len() == 1 && panel.tab_kind().as_deref() == Some("battery");
                    if !panel.hidden && (power || tick % 2 == 0) {
                        // The host checks a cheap invalidation revision. Only a visible Power
                        // tab samples sensors; other pages do no hardware work when unchanged.
                        panel.request(PANEL_UPDATE_COMMAND, cx);
                        if power && panel.snapshot.as_ref().is_some_and(|s|
                            s.telemetry.sampled_ticks.is_some_and(|time| !recent_sample(time))) {
                            cx.notify();
                        }
                    }
                    !panel.disconnected
                });
                if !keep.unwrap_or(false) { break; }
            }
        }));
    }

    /// The pointer is at `x` while it holds the slider: move the knob there and apply the stop
    /// under it when that stop changes.
    fn slider_move(&mut self, x: gpui::Pixels, cx: &mut Context<Self>) {
        let Some(bounds) = self.slider_owner.as_ref().and_then(|owner| self.slider_bounds.borrow().get(owner).copied()) else { return };
        let fraction = slider_fraction(x, bounds);
        if self.slider_drag != Some(fraction) {
            self.slider_drag = Some(fraction);
            self.slider_apply(fraction, cx);
            cx.notify();
        }
    }

    fn slider_apply(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let count = self.slider_keys.len();
        let stop = slider_stop(fraction, count);
        if self.slider_sent != Some(stop as u32) {
            self.slider_sent = Some(stop as u32);
            if let (Some(key), Some(slider)) = (self.slider_keys.get(stop).cloned(), self.slider_owner.clone()) {
                self.request_stop(key, slider, self.slider_live.then_some(SliderPhase::Preview), cx);
            }
        }
    }

    /// Coalesce only adjacent moves of the same slider; retain the value's semantic key.
    fn request_stop(&mut self, key: String, slider: String, phase: Option<SliderPhase>, cx: &mut Context<Self>) {
        queue_slider_stop(&mut self.pending_commands, key, slider, phase);
        self.drain_pending(cx);
    }

    fn unavailable_action(&mut self, cx: &mut Context<Self>) {
        self.notice = Some((t(
            "Эта настройка больше недоступна. Действие не выполнено; проверьте текущее состояние.",
            "This setting is no longer available. The action was not applied; review the current state.",
            "此设置已不可用，操作未执行。请查看当前状态。",
        ).into(), true));
        cx.notify();
    }

    /// Every rendered callback captures this key. An old numerical command is never looked
    /// up in a new snapshot, even if an event arrives before the next repaint.
    fn request_by_key(&mut self, key: &str, cx: &mut Context<Self>) {
        self.request_by_key_with_phase(key, None, cx);
    }

    fn request_by_key_with_phase(&mut self, key: &str, phase: Option<SliderPhase>, cx: &mut Context<Self>) {
        if self.disconnected { return; }
        let Some(command) = self.snapshot.as_ref().and_then(|s| resolve_command(&s.items, key)) else {
            self.unavailable_action(cx);
            return;
        };
        if self.busy || self.polling {
            self.pending_commands.push_back(Pending::Command { key: key.to_string() });
        } else {
            if phase == Some(SliderPhase::Preview) { self.slider_last_preview = Some(Instant::now()); }
            self.request_with_phase(command, phase, cx);
        }
    }

    /// The pointer let go: the knob settles on the nearest stop and keeps it until the host's
    /// next snapshot shows that stop (no jump back).
    fn slider_finish(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.slider_active) {
            return;
        }
        if let Some(fraction) = self.slider_drag {
            let count = self.slider_keys.len();
            self.slider_drag = (count >= 2).then(|| slider_stop(fraction, count) as f32 / (count - 1) as f32);
            if self.slider_drag.is_some() {
                if self.slider_live {
                    if let (Some(key), Some(owner)) = (self.slider_keys.get(slider_stop(fraction, count)).cloned(), self.slider_owner.clone()) {
                        // Commit even when the last preview already applied this exact stop.
                        self.request_stop(key, owner, Some(SliderPhase::Commit), cx);
                    }
                } else {
                    self.slider_apply(fraction, cx);
                }
            }
        }
        self.slider_sent = None;
        if !self.busy && !self.polling && self.pending_commands.is_empty() {
            self.slider_drag = None;
        }
        cx.notify();
    }

    fn request(&mut self, command: u32, cx: &mut Context<Self>) {
        self.request_with_phase(command, None, cx);
    }

    fn request_with_phase(&mut self, command: u32, phase: Option<SliderPhase>, cx: &mut Context<Self>) {
        if self.disconnected { return; }
        if phase == Some(SliderPhase::Commit) { self.slider_preview_timer = None; }
        let update = matches!(command, PANEL_UPDATE_COMMAND | PANEL_TELEMETRY_COMMAND);
        if self.busy || self.polling {
            if !update {
                if command == 0 {
                    if !self.pending_commands.contains(&Pending::Refresh) {
                        self.pending_commands.push_back(Pending::Refresh);
                    }
                }
            }
            return;
        }
        self.polling = update;
        self.busy = !update;
        self.busy_command = (!update && command != 0).then_some(command);
        if phase.is_some() { self.live_focus_until = Some(Instant::now() + Duration::from_millis(750)); }
        self.request_seq += 1;
        let seq = self.request_seq;
        let timer = cx.background_executor().clone();
        self.request_watchdog = Some(cx.spawn(async move |panel, cx| {
            if !update {
                timer.timer(Duration::from_millis(250)).await;
                let _ = panel.update(cx, |p, cx| { if p.request_seq == seq && p.busy && !p.hidden { cx.notify(); } });
            }
            timer.timer(Duration::from_secs(if update { 4 } else { 10 })).await;
            let _ = panel.update(cx, |p, cx| {
                if p.request_seq == seq && (p.busy || p.polling) {
                    p.host_slow = true;
                    if !p.hidden { cx.notify(); }
                }
            });
        }));
        let request = PanelRequest {
            command: if update { PANEL_UPDATE_COMMAND } else { command },
            generation: self.snapshot.as_ref().map(|s| s.generation).filter(|v| *v != 0),
            revision: self.snapshot.as_ref().map(|s| s.revision).filter(|v| *v != 0),
            telemetry: update && self.path.len() == 1 && self.tab_kind().as_deref() == Some("battery"),
            slider: phase,
        };
        let req = cx.background_executor().spawn(async move {
            if update { exchange(&request).map(Reply::Update) } else { exchange(&request).map(Reply::Panel) }
        });
        cx.spawn(async move |panel, cx| {
            let result = req.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.request_watchdog = None;
                let was_visibly_busy = panel.busy || panel.host_slow;
                panel.busy = false;
                panel.polling = false;
                panel.host_slow = false;
                let mut changed = false;
                match result {
                    Ok(Reply::Panel(snapshot)) => { panel.apply_snapshot(snapshot); changed = true; }
                    Ok(Reply::Update(update)) => {
                        if let Some(snapshot) = update.state { panel.apply_snapshot(snapshot); changed = true; }
                        if let Some(telemetry) = update.telemetry { changed |= panel.apply_telemetry(telemetry); }
                    }
                    Err(_) => { panel.disconnected = true; changed = true; }
                }
                panel.drain_pending(cx);
                if !panel.slider_active && panel.pending_commands.is_empty() && !panel.busy {
                    panel.slider_drag = None;
                }
                if !panel.hidden && (changed || was_visibly_busy) { cx.notify(); }
            });
        }).detach();
    }

    fn apply_telemetry(&mut self, telemetry: TelemetrySummary) -> bool {
        let Some(snapshot) = &mut self.snapshot else { return false };
        if telemetry.sampled_ticks < snapshot.telemetry.sampled_ticks { return false; }
        let telemetry = self.stable.apply(telemetry);
        let mut old = snapshot.telemetry.clone();
        let mut new = telemetry.clone();
        old.sampled_ticks = None;
        new.sampled_ticks = None;
        let changed = old != new;
        snapshot.telemetry = telemetry;
        changed
    }

    fn apply_snapshot(&mut self, mut snapshot: PanelState) {
        // A delayed response must not undo newer settings. A new menu generation may carry
        // the same invalidation revision (refresh after a completed background operation).
        if self.snapshot.as_ref().is_some_and(|old| snapshot.generation < old.generation) { return; }
        let open_kind = self.tab_kind();
        set_language_override(snapshot.language.as_deref().and_then(AppLanguage::from_code));
        assign_control_keys(&mut snapshot.items); // older fixtures may not supply identities
        self.motion = self.snapshot.as_ref().map(|old| Motion::between(&old.items, &snapshot.items)).unwrap_or_default();
        self.generation += 1;
        if let Some(notice) = &snapshot.notice { self.notice = Some((notice.clone(), snapshot.notice_is_error)); }
        match self.snapshot.as_ref().map(|old| old.telemetry.clone()) {
            Some(old) if old.sampled_ticks >= snapshot.telemetry.sampled_ticks => {
                snapshot.telemetry = TelemetrySummary {
                    charge_label: snapshot.telemetry.charge_label.clone(),
                    mode_label: snapshot.telemetry.mode_label.clone(),
                    performance_active: snapshot.telemetry.performance_active,
                    hunter_active: snapshot.telemetry.hunter_active,
                    ..old
                };
            }
            _ => snapshot.telemetry = self.stable.apply(snapshot.telemetry),
        }
        self.snapshot = Some(snapshot);
        retain_page_path(&self.snapshot.as_ref().unwrap().items, &mut self.path);
        if self.path.is_empty()
            && let Some(tab) = self.snapshot.as_ref().and_then(|s| s.items.iter().find(|item| item.kind == open_kind && open_kind.is_some())) {
            self.path.push(tab.key.clone());
        }
        if self.path.is_empty() && let Some(tab) = self.snapshot.as_ref().and_then(|s| {
            let wanted = std::env::var("GRANDHONOR_OPEN_TAB").ok();
            s.items.iter().find(|item| item.kind.is_some() && item.kind == wanted).or_else(|| s.items.first())
        }) { self.path.push(tab.key.clone()); }
    }

    fn drain_pending(&mut self, cx: &mut Context<Self>) {
        while !self.busy && !self.polling && !self.disconnected {
            let phase = match self.pending_commands.front() { Some(Pending::Stop { phase, .. }) => *phase, _ => None };
            if let Some(delay) = live_preview_delay(phase, self.slider_last_preview.map(|last| last.elapsed())) {
                if self.slider_preview_timer.is_none() {
                    let timer = cx.background_executor().clone();
                    self.slider_preview_timer = Some(cx.spawn(async move |panel, cx| {
                        timer.timer(delay).await;
                        let _ = panel.update(cx, |panel, cx| {
                            panel.slider_preview_timer = None;
                            panel.drain_pending(cx);
                        });
                    }));
                }
                return;
            }
            let Some(pending) = self.pending_commands.pop_front() else { break };
            match pending {
                Pending::Refresh => self.request(0, cx),
                Pending::Command { key } => self.request_by_key(&key, cx),
                Pending::Stop { key, phase, .. } => self.request_by_key_with_phase(&key, phase, cx),
            }
        }
    }

    fn tab_kind(&self) -> Option<String> {
        let key = self.path.first()?;
        let items = &self.snapshot.as_ref()?.items;
        find_page(items, key)?.kind.clone()
    }

    fn selected(&self) -> Option<&ControlItem> {
        let mut items = self.snapshot.as_ref()?.items.as_slice();
        let mut selected = None;
        for key in &self.path {
            let item = find_page(items, key)?;
            selected = Some(item);
            items = item.children.as_deref().unwrap_or_default();
        }
        selected
    }


}

/// A `--name value` argument from the host's command line.
fn arg_value(name: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == name {
            return args.next();
        }
    }
    None
}

/// The host's process id: `--host-pid` from the host, or the variable older hosts set.
fn host_pid() -> Option<u32> {
    arg_value("--host-pid")
        .or_else(|| std::env::var("GRANDHONOR_HOST_PID").ok())
        .and_then(|v| v.parse::<u32>().ok())
}

/// The private pipe to the host (`--pipe`): the panel runs without administrator rights and
/// the elevated host answers over it. Without one (fixtures, screenshots) stdin/stdout are used.
fn host_pipe() -> Option<&'static std::sync::Mutex<(io::BufReader<std::fs::File>, std::fs::File)>> {
    static PIPE: std::sync::OnceLock<Option<std::sync::Mutex<(io::BufReader<std::fs::File>, std::fs::File)>>> =
        std::sync::OnceLock::new();
    PIPE.get_or_init(|| {
        let name = arg_value("--pipe")?;
        // Only a pipe name, never a file path.
        if !name.starts_with(r"\\.\pipe\GrandHonor.Panel.") {
            return None;
        }
        let writer = std::fs::OpenOptions::new().read(true).write(true).open(&name).ok()?;
        let reader = writer.try_clone().ok()?;
        Some(std::sync::Mutex::new((io::BufReader::new(reader), writer)))
    })
    .as_ref()
}

fn exchange<T: DeserializeOwned>(request: &PanelRequest) -> io::Result<T> {
    let encoded = serde_json::to_string(request).map_err(io::Error::other)?;
    if arg_value("--pipe").is_some() {
        let Some(pipe) = host_pipe() else {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "no pipe to GrandHonor"));
        };
        let mut ends = pipe.lock().unwrap_or_else(|e| e.into_inner());
        let (reader, writer) = &mut *ends;
        writeln!(writer, "{encoded}")?;
        writer.flush()?;
        let mut response = String::new();
        if grandhonor_core::framing::read_bounded_line(reader, &mut response,
            grandhonor_core::framing::MAX_PANEL_RESPONSE_BYTES)? == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "GrandHonor closed the pipe"));
        }
        return serde_json::from_str(&response).map_err(io::Error::other);
    }
    let mut output = io::stdout().lock();
    writeln!(output, "{encoded}")?;
    output.flush()?;
    drop(output);

    let mut response = String::new();
    grandhonor_core::framing::read_bounded_line(&mut io::stdin().lock(), &mut response,
        grandhonor_core::framing::MAX_PANEL_RESPONSE_BYTES)?;
    serde_json::from_str(&response).map_err(io::Error::other)
}

// ---- Design system ---------------------------------------------------------------------------
//
// Windows 11 (Fluent): the window shows the system acrylic material, the content sits on a
// translucent layer, settings are cards. Type is Segoe UI Variable; the accent is the one
// chosen in Windows, in the shades Windows itself uses for controls.

const TEXT_FONT: &str = "Segoe UI Variable Text";
const DISPLAY_FONT: &str = "Segoe UI Variable Display";

/// How the window background is made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Backdrop {
    /// Windows draws its acrylic material behind the window (Windows 11 22H2 and later).
    System,
    /// Older Windows: a plain blur behind the window, tinted by the panel.
    Blur,
    /// Transparency effects are off in Windows (or composition is unavailable): solid colours.
    Opaque,
}

/// The backdrop the window got (set once, when the window is created).
static BACKDROP: std::sync::Mutex<Backdrop> = std::sync::Mutex::new(Backdrop::Opaque);

fn backdrop() -> Backdrop {
    *BACKDROP.lock().unwrap_or_else(|e| e.into_inner())
}

/// Every colour is 0xRRGGBBAA.
#[derive(Clone, Copy)]
struct Palette {
    dark: bool,
    /// Window fill (transparent over the system material).
    backdrop: u32,
    /// The content area to the right of the navigation.
    layer: u32,
    layer_stroke: u32,
    /// Setting cards and the sensor surface.
    group: u32,
    group_hover: u32,
    card_stroke: u32,
    /// Opaque raised surface: tooltips, the slider thumb ring.
    elevated: u32,
    /// Subtle fill on hover (navigation, small buttons).
    hover: u32,
    separator: u32,
    text: u32,
    muted: u32,
    tertiary: u32,
    accent: u32,
    accent_text: u32,
    accent_soft: u32,
    focus: u32,
    /// Off switch outline and knob, slider rail.
    track: u32,
    danger: u32,
    /// Segmented control track (a control fill) and the selected navigation item.
    seg_track: u32,
    tab_selected: u32,
    /// Corner radius of cards.
    radius: f32,
}

impl Palette {
    fn for_window(window: &Window) -> Self {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let accent = system_accent(dark);
        let mode = backdrop();
        let base = Self {
            dark,
            backdrop: 0,
            layer: 0,
            layer_stroke: 0,
            group: 0,
            group_hover: 0,
            card_stroke: 0,
            elevated: 0,
            hover: 0,
            separator: 0,
            text: 0,
            muted: 0,
            tertiary: 0,
            accent: (accent << 8) | 0xff,
            accent_text: (contrast_on(accent) << 8) | 0xff,
            accent_soft: (accent << 8) | if dark { 0x2e } else { 0x24 },
            focus: 0,
            track: 0,
            danger: 0,
            seg_track: 0,
            tab_selected: 0,
            radius: 6.0,
        };
        if dark {
            Self {
                backdrop: match mode {
                    Backdrop::System => 0x00000000,
                    Backdrop::Blur => 0x202020c8,
                    Backdrop::Opaque => 0x202020ff,
                },
                layer: 0xffffff09,
                layer_stroke: 0x0000001a,
                group: 0xffffff0d,
                group_hover: 0xffffff15,
                card_stroke: 0x00000030,
                elevated: 0x2c2c2cff,
                hover: 0xffffff0f,
                separator: 0xffffff14,
                text: 0xffffffff,
                muted: 0xffffffc8,
                tertiary: 0xffffff8c,
                focus: 0xffffffff,
                track: 0xffffff8b,
                danger: 0xff99a4ff,
                seg_track: 0xffffff0f,
                tab_selected: 0xffffff12,
                ..base
            }
        } else {
            Self {
                backdrop: match mode {
                    Backdrop::System => 0x00000000,
                    Backdrop::Blur => 0xf3f3f3d0,
                    Backdrop::Opaque => 0xf3f3f3ff,
                },
                layer: 0xffffff80,
                layer_stroke: 0x0000000f,
                group: 0xffffffb3,
                group_hover: 0xf9f9f9f0,
                card_stroke: 0x0000000f,
                elevated: 0xf9f9f9ff,
                hover: 0x0000000a,
                separator: 0x0000000f,
                text: 0x000000e4,
                muted: 0x0000009e,
                // At least 4.5:1 on a white card.
                tertiary: 0x0000008a,
                focus: 0x000000e4,
                track: 0x00000072,
                danger: 0xc42b1cff,
                seg_track: 0xffffffb3,
                tab_selected: 0x0000000a,
                ..base
            }
        }
    }

    /// A setting card: a translucent fill with a hairline stroke.
    fn surface<E: Styled>(&self, el: E) -> E {
        el.bg(rgba(self.group)).border_1().border_color(rgba(self.card_stroke))
    }

    /// Segmented controls and buttons: Fluent control corners.
    fn pill_radius(&self, _height: f32) -> f32 {
        4.0
    }
}

fn contrast_on(color: u32) -> u32 {
    let linear = |shift: u32| {
        let channel = ((color >> shift) & 255) as f32 / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0);
    if luminance > 0.179 {
        0x000000
    } else {
        0xffffff
    }
}

const HKEY_CURRENT_USER: isize = -2147483647;

/// Reads a value under HKEY_CURRENT_USER into `data`; returns its type and length.
fn read_user_value(subkey: &str, name: &str, data: &mut [u8]) -> Option<(u32, usize)> {
    const KEY_READ: u32 = 0x20019;
    let subkey: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut hkey: isize = 0;
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
        return None;
    }
    let mut ty = 0u32;
    let mut len = data.len() as u32;
    let status = unsafe {
        RegQueryValueExW(hkey, name.as_ptr(), std::ptr::null(), &mut ty, data.as_mut_ptr(), &mut len)
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    (status == 0).then_some((ty, len as usize))
}

fn read_user_dword(subkey: &str, name: &str) -> Option<u32> {
    const REG_DWORD: u32 = 4;
    let mut data = [0u8; 4];
    match read_user_value(subkey, name, &mut data)? {
        (REG_DWORD, 4) => Some(u32::from_le_bytes(data)),
        _ => None,
    }
}

/// The accent shades Windows uses for controls: a lighter one on dark, a darker one on light.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct AccentShades {
    on_dark: u32,
    on_light: u32,
}

/// `AccentPalette` holds eight RGBA colours, light to dark: Light3, Light2, Light1, the accent,
/// Dark1, Dark2, Dark3 and one more. Windows 11 fills controls with Light2 on dark and Dark1
/// on light.
fn parse_accent_palette(bytes: &[u8]) -> Option<AccentShades> {
    if bytes.len() < 32 {
        return None;
    }
    let colour = |index: usize| {
        let at = index * 4;
        (u32::from(bytes[at]) << 16) | (u32::from(bytes[at + 1]) << 8) | u32::from(bytes[at + 2])
    };
    Some(AccentShades { on_dark: colour(1), on_light: colour(4) })
}

fn read_accent() -> AccentShades {
    let mut data = [0u8; 64];
    if let Some((_, len)) = read_user_value(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent",
        "AccentPalette",
        &mut data,
    ) && let Some(shades) = parse_accent_palette(&data[..len.min(data.len())])
    {
        return shades;
    }
    // No palette: derive both shades from the accent itself (DWM keeps it as 0xAABBGGRR).
    let base = read_user_dword("Software\\Microsoft\\Windows\\DWM", "AccentColor")
        .map(|abgr| ((abgr & 255) << 16) | (abgr & 0xff00) | ((abgr >> 16) & 255))
        .or_else(|| {
            let mut color = 0u32;
            let mut opaque_blend = 0i32;
            (unsafe { DwmGetColorizationColor(&mut color, &mut opaque_blend) } >= 0).then_some(color & 0xff_ffff)
        });
    match base {
        Some(rgb) => {
            let channel = |shift: u32| (rgb >> shift) & 255;
            let mix = |f: &dyn Fn(u32) -> u32| (f(channel(16)) << 16) | (f(channel(8)) << 8) | f(channel(0));
            AccentShades {
                on_dark: mix(&|c| (c + (255 - c) * 45 / 100).min(255)),
                on_light: mix(&|c| c * 78 / 100),
            }
        }
        // The Windows default blue.
        None => AccentShades { on_dark: 0x60cdff, on_light: 0x005fb8 },
    }
}

/// The accent in use; read again each time the panel is shown, so a change in Windows
/// settings reaches an open (or warm) panel.
static ACCENT: std::sync::Mutex<Option<AccentShades>> = std::sync::Mutex::new(None);

fn refresh_accent() {
    *ACCENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(read_accent());
}

fn system_accent(dark: bool) -> u32 {
    let mut cached = ACCENT.lock().unwrap_or_else(|e| e.into_inner());
    let shades = *cached.get_or_insert_with(read_accent);
    if dark { shades.on_dark } else { shades.on_light }
}

/// Windows → Personalisation → Colours → Transparency effects.
fn transparency_enabled() -> bool {
    read_user_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        "EnableTransparency",
    ) != Some(0)
}

/// Display type with tabular figures, so changing readings never shift sideways.
fn numeric_font(weight: FontWeight) -> Font {
    Font {
        family: DISPLAY_FONT.into(),
        features: FontFeatures(Arc::new(vec![("tnum".into(), 1)])),
        fallbacks: font_fallbacks(),
        weight,
        style: FontStyle::Normal,
    }
}

fn font_fallbacks() -> Option<FontFallbacks> {
    Some(FontFallbacks::from_fonts(vec!["Segoe UI".into(), "Microsoft YaHei UI".into()]))
}

fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

fn glyph(code: &'static str, size_px: f32) -> Div {
    div()
        .font_family("Segoe Fluent Icons")
        .text_size(px(size_px))
        .child(code)
}

fn section_symbol(kind: Option<&str>) -> &'static str {
    match kind {
        Some("battery") => "\u{e945}",
        Some("keyboard") => "\u{e765}",
        Some("touchpad") => "\u{efa5}",
        Some("drivers" | "driver-update" | "driver") => "\u{e896}",
        Some("settings") => "\u{e713}",
        Some("display") => "\u{e7f4}",
        Some("time") => "\u{e823}",
        Some("preset") => "\u{e8b1}",
        Some("update") => "\u{e777}",
        _ => "\u{e8b7}",
    }
}

/// Back-out curve with a small (≈4 %) overshoot: the settle of a light spring. Applied inside
/// the animator (GPUI expects easing results within 0–1).
fn spring(t: f32) -> f32 {
    let x = t - 1.0;
    1.0 + 2.2 * x * x * x + 1.2 * x * x
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(4)
}

/// The GrandHonor mark: a graphite squircle with a lit top edge and a strict white H.
/// Same geometry as `Assets/mark.ps1` (the application icon).
fn badge_emblem(side: f32) -> Div {
    let stem_w = (side * 0.105).round().max(2.0);
    let stem_h = (side * 0.43).round();
    let bar_w = (side * 0.39).round();
    div()
        .relative()
        .flex_none()
        .w(px(side))
        .h(px(side))
        .rounded(px(side * 0.2237))
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(0x3a3a3f), 0.),
            linear_color_stop(rgb(0x121214), 1.),
        ))
        .border_1()
        .border_color(rgba(0xffffff1f))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(bar_w - 2.0 * stem_w))
                .child(div().w(px(stem_w)).h(px(stem_h)).rounded(px(0.5)).bg(rgb(0xf5f5f7)))
                .child(div().w(px(stem_w)).h(px(stem_h)).rounded(px(0.5)).bg(rgb(0xf5f5f7))),
        )
        .child(div().absolute().w(px(bar_w)).h(px(stem_w)).bg(rgb(0xf5f5f7)))
}

fn control(
    id: impl Into<ElementId>,
    palette: Palette,
    action: impl Fn(&mut Window, &mut App) + 'static + Clone,
) -> Stateful<Div> {
    let kb_action = action.clone();
    let id = id.into();
    let qa_id = qa::enabled().then(|| id.to_string());
    div()
        .id(id)
        .when_some(qa_id, |el, id| el.relative().child(gpui::canvas(
            move |bounds, window, _| qa::control(id, bounds, window), |_, _, _, _| {},
        ).absolute().left_0().right_0().top_0().bottom_0()))
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .border_1()
        .border_color(rgba(0x00000000))
        .focus(move |el| el.border_color(rgba(palette.focus)))
        .on_click(move |_, window, cx| {
            action(window, cx);
            // A help/pin button inside another control must not activate its parent.
            cx.stop_propagation();
        })
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            // A held activation key must not satisfy a two-step confirmation or toggle
            // a setting repeatedly while the host is preparing its next snapshot.
            if !ev.is_held && matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                kb_action(window, cx);
                cx.stop_propagation();
            }
        })
}

/// What changed with the latest snapshot, so only real changes animate (not the first frame).
#[derive(Default)]
struct Motion {
    /// Keys (`/tab/item`) of switches and choices whose state flipped.
    flipped: HashSet<String>,
    /// Previous selected index of each segmented control, keyed by its option names.
    segment_from: HashMap<String, usize>,
}

fn item_key(prefix: &str, item: &ControlItem) -> String {
    format!("{prefix}/{}", item.text)
}

fn segment_key(container: &ControlItem) -> String {
    container
        .children
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>()
        .join("|")
}

fn collect_state(
    items: &[ControlItem],
    prefix: &str,
    flags: &mut HashMap<String, bool>,
    segments: &mut HashMap<String, usize>,
) {
    for item in items {
        let key = item_key(prefix, item);
        flags.insert(key.clone(), item.selected);
        if let Some(children) = &item.children {
            if item.kind.as_deref() == Some("segment")
                && let Some(ix) = children.iter().position(|c| c.selected)
            {
                segments.insert(segment_key(item), ix);
            }
            collect_state(children, &key, flags, segments);
        }
    }
}

impl Motion {
    fn between(old: &[ControlItem], new: &[ControlItem]) -> Self {
        let (mut old_flags, mut old_segments) = (HashMap::new(), HashMap::new());
        let (mut new_flags, mut new_segments) = (HashMap::new(), HashMap::new());
        collect_state(old, "", &mut old_flags, &mut old_segments);
        collect_state(new, "", &mut new_flags, &mut new_segments);
        let flipped = new_flags
            .iter()
            .filter(|(k, v)| old_flags.get(*k).is_some_and(|old| old != *v))
            .map(|(k, _)| k.clone())
            .collect();
        let segment_from = new_segments
            .iter()
            .filter_map(|(k, ix)| old_segments.get(k).filter(|old| *old != ix).map(|old| (k.clone(), *old)))
            .collect();
        Self { flipped, segment_from }
    }
}

/// Context every control renderer needs.
struct Ctx<'a> {
    palette: Palette,
    busy: bool,
    path: &'a [String],
    motion: &'a Motion,
    /// Knob position of a slider being dragged.
    slider_drag: Option<f32>,
    slider_owner: Option<&'a str>,
    slider_bounds: std::rc::Rc<std::cell::RefCell<HashMap<String, Bounds<gpui::Pixels>>>>,
    /// The command being run (its control alone shows the busy state).
    busy_command: Option<u32>,
    /// Monotonic snapshot number: part of animated element ids, so a change restarts them.
    generation: u64,
    compact: bool,
    expanded_help: &'a HashSet<String>,
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        qa::begin(&self.path, self.busy, self.slider_active);
        if let Some(reveal) = &self.reveal {
            if reveal.step() {
                window.request_animation_frame();
            } else if reveal.closing_from.is_some() {
                window.remove_window();
            } else {
                self.reveal = None;
            }
        }
        // Windows keeps a 1 px frame around the window: a faint hairline in the theme's tone.
        let dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
        if self.framed_dark != Some(dark) {
            set_window_frame(window, dark);
            self.framed_dark = Some(dark);
        }
        if self.refocus_after_busy && !self.busy {
            self.refocus_after_busy = false;
            if !self.pinned { window.activate_window(); }
        }
        let palette = Palette::for_window(window);
        let root = div()
            .id("grandhonor-flyout")
            .track_focus(&self.focus)
            .on_mouse_move(cx.listener(|panel, ev: &gpui::MouseMoveEvent, _, cx| {
                if panel.slider_active {
                    panel.slider_move(ev.position.x, cx);
                }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|panel, _, _, cx| panel.slider_finish(cx)))
            .on_key_down(cx.listener(|panel, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" if panel.path.len() > 1 => {
                        let mut path = panel.path.clone();
                        path.pop();
                        panel.navigate(path, cx);
                        cx.notify();
                    }
                    "escape" => panel.close_from_control(window, cx),
                    "tab" if ev.keystroke.modifiers.shift => window.focus_prev(),
                    "tab" => window.focus_next(),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .flex()
            .flex_col()
            .size_full()
            .font(Font {
                family: TEXT_FONT.into(),
                features: FontFeatures::default(),
                // Segoe UI Variable on Windows 11, Segoe UI before it; Chinese from Microsoft YaHei UI.
                fallbacks: font_fallbacks(),
                weight: FontWeight::NORMAL,
                style: FontStyle::Normal,
            })
            .text_size(px(14.))
            .text_color(rgba(palette.text))
            // No own border or radius: Windows rounds the window (DWMWCP_ROUND) and draws a
            // 1 px frame in DWMWA_BORDER_COLOR. A second, inner rounded border never lines up
            // with the DWM corner and leaves broken corners.
            .bg(rgba(palette.backdrop))
            .overflow_hidden();

        let Some(snapshot) = &self.snapshot else {
            return root.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(badge_emblem(44.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("GrandHonor"),
                    )
                    .child(div().text_size(px(12.)).text_color(rgba(palette.muted)).child(
                        if self.disconnected {
                            t("Соединение закрыто", "Connection closed", "连接已关闭")
                        } else {
                            t(
                                "Подключение к GrandHonor…",
                                "Connecting to GrandHonor…",
                                "正在连接 GrandHonor…",
                            )
                        },
                    )),
            );
        };

        let panel_entity = cx.entity().downgrade();
        let tel = &snapshot.telemetry;
        let mode_active = tel.performance_active || tel.hunter_active;
        let compact = f32::from(window.bounds().size.width) < 620.0;
        let ctx = Ctx {
            palette,
            busy: self.busy || self.disconnected,
            path: &self.path,
            motion: &self.motion,
            slider_drag: self.slider_drag,
            slider_owner: self.slider_owner.as_deref(),
            slider_bounds: self.slider_bounds.clone(),
            busy_command: self.busy_command.filter(|_| self.busy),
            generation: self.generation,
            compact,
            expanded_help: &self.expanded_help,
        };

        // Navigation on the left, like Windows Settings: the device at the top, then one
        // item per tab with the accent indicator that slides to the chosen one. Compact
        // navigation keeps a caption and a full-name tooltip for every icon.
        let nav_width = if compact { 92.0 } else { 200.0 };
        let nav_item = if compact { 56.0 } else { 40.0 };
        const NAV_GAP: f32 = 4.0;
        let selected_tab = snapshot
            .items
            .iter()
            .position(|item| self.path.first() == Some(&item.key))
            .unwrap_or(0);
        let tab_from = self.tab_from.unwrap_or(selected_tab);
        let indicator_top = move |index: f32| index * (nav_item + NAV_GAP) + (nav_item - 16.0) / 2.0;
        let mut nav_list = div().id("nav-list").relative().flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(NAV_GAP)).child(
            div()
                .absolute()
                .left_0()
                .w(px(3.))
                .h(px(16.))
                .rounded(px(1.5))
                .bg(rgba(palette.accent))
                .top(px(indicator_top(selected_tab as f32)))
                .with_animation(
                    SharedString::from(format!("nav-indicator-{}", self.tab_generation)),
                    Animation::new(Duration::from_millis(340)),
                    move |el, d| {
                        let pos = tab_from as f32 + (selected_tab as f32 - tab_from as f32) * spring(d);
                        el.top(px(indicator_top(pos)))
                    },
                ),
        );
        for (index, item) in snapshot.items.iter().enumerate() {
            let selected = index == selected_tab;
            let key = item.key.clone();
            let show_telemetry = item.kind.as_deref() == Some("battery");
            let entity = panel_entity.clone();
            let badge = item.badge.clone();
            let tip = SharedString::from(item.text.clone());
            nav_list = nav_list.child(
                control(SharedString::from(format!("tab:{}", item.key)), palette, move |_, cx| {
                    let _ = entity.update(cx, |p, cx| {
                        if p.path.first() != Some(&key) || p.path.len() > 1 {
                            p.tab_from = p.snapshot.as_ref().and_then(|s| {
                                s.items.iter().position(|it| p.path.first() == Some(&it.key))
                            });
                            p.tab_generation += 1;
                        }
                        p.navigate(vec![key.clone()], cx);
                        if show_telemetry {
                            p.request(PANEL_TELEMETRY_COMMAND, cx);
                        }
                        cx.notify();
                    });
                })
                .h(px(nav_item))
                .flex_none()
                .flex()
                .items_center()
                .when(compact, |el| el.flex_col().justify_center())
                .gap(px(if compact { 4. } else { 14. }))
                .px(px(if compact { 3. } else { 12. }))
                .tooltip(move |_, cx| cx.new(|_| HelpTip { text: tip.clone(), palette }).into())
                .rounded(px(4.))
                .when(selected, |el| el.bg(rgba(palette.tab_selected)))
                .when(!selected, |el| el.hover(move |el| el.bg(rgba(palette.hover))))
                .child(
                    div()
                        .flex_none()
                        .text_color(rgba(if selected { palette.accent } else { palette.text }))
                        .child(glyph(section_symbol(item.kind.as_deref()), 16.)),
                )
                .child(div().min_w_0().text_size(px(if compact { 10. } else { 14. }))
                    .when(!compact, |el| el.flex_1()).child(item.text.clone()))
                .when_some(badge.filter(|_| !compact), |el, b| {
                    el.child(
                        div()
                            .flex_none()
                            .px(px(6.))
                            .rounded_full()
                            .bg(rgba(palette.accent))
                            .text_color(rgba(palette.accent_text))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(b),
                    )
                }),
            );
        }
        let device = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(if compact { 0. } else { 8. }))
            .when(compact, |el| el.justify_center())
            .pt(px(16.))
            .pb(px(20.))
            .child(badge_emblem(if compact { 32. } else { 40. }))
            .when(!compact, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(snapshot.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgba(palette.muted))
                                .truncate()
                                .child(snapshot.subtitle.clone()),
                        )
                        // Only an active special profile (Performance, HUNTER) earns a badge.
                        .when(!self.disconnected && mode_active, |el| {
                            el.child(div().flex().pt(px(4.)).child(badge_pill(tel.mode_label.clone(), false, palette)))
                        }),
                )
            });
        let nav = div()
            .flex_none()
            .w(px(nav_width))
            .h_full()
            .flex()
            .flex_col()
            .px(px(if compact { 8. } else { 12. }))
            .child(device)
            .child(nav_list);

        // Title of the page: the tab, or a breadcrumb into its pages (each part goes back).
        let mut crumbs = div().flex().items_center().gap(px(8.)).min_w_0();
        let depth = self.path.len();
        let mut crumb_items = snapshot.items.as_slice();
        for (level, key) in self.path.iter().enumerate() {
            let Some(page) = find_page(crumb_items, key) else { break };
            crumb_items = page.children.as_deref().unwrap_or_default();
            let last = level + 1 == depth;
            let text = div()
                .font_family(DISPLAY_FONT)
                .text_size(px(if compact { 18. } else if depth > 1 { 22. } else { 28. }))
                .line_height(px(36.))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(page.text.clone());
            if last {
                crumbs = crumbs.child(div().min_w_0().child(text));
            } else {
                let entity = panel_entity.clone();
                let path = self.path[..=level].to_vec();
                crumbs = crumbs
                    .child(
                        control(("crumb", level), palette, move |_, cx| {
                            let _ = entity.update(cx, |p, cx| {
                                p.navigate(path.clone(), cx);
                                cx.notify();
                            });
                        })
                        .flex_shrink()
                        .min_w_0()
                        .max_w(px(200.))
                        .rounded(px(4.))
                        .text_color(rgba(palette.muted))
                        .hover(move |el| el.text_color(rgba(palette.text)))
                        .child(text),
                    )
                    .child(div().flex_none().text_color(rgba(palette.muted)).child(glyph("\u{e76c}", 12.)));
            }
        }
        let section_badge = self.selected().filter(|_| depth > 1).and_then(|s| {
            s.badge.clone().map(|b| (b, s.kind.as_deref() == Some("driver-update")))
        });
        let section_help = self.selected().filter(|_| depth > 1).and_then(|s| s.help.clone());
        let close_panel = panel_entity.clone();
        let pin_panel = panel_entity.clone();
        let pinned = self.pinned;
        let pin_help = SharedString::from(if pinned {
            t("Открепить: панель скроется при следующем переходе в другое окно", "Unpin: the panel will hide the next time you switch windows", "取消固定：下次切换窗口时隐藏面板")
        } else {
            t("Закрепить: оставить панель открытой при работе в других окнах", "Pin: keep the panel open while using other windows", "固定：使用其他窗口时保持面板打开")
        });
        let title_bar = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .pl(px(if compact { 12. } else { 28. }))
            .pr(px(10.))
            .pt(px(10.))
            .pb(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .min_w_0()
                            .pt(px(10.))
                            .child(crumbs)
                            .when_some(section_badge, |el, (b, accented)| el.child(badge_pill(b, accented, palette))),
                    )
                    .child(
                        control("pin-panel", palette, move |window, cx| {
                            let _ = pin_panel.update(cx, |panel, cx| panel.toggle_pin(window, cx));
                        })
                        .flex().flex_none().items_center().gap_1().px(px(5.)).h(px(32.)).rounded(px(4.))
                        .text_size(px(11.)).text_color(rgba(if pinned { palette.accent } else { palette.muted }))
                        .hover(move |el| el.bg(rgba(palette.hover)))
                        .tooltip(move |_, cx| cx.new(|_| HelpTip { text: pin_help.clone(), palette }).into())
                        .child(glyph("\u{e718}", 12.))
                        .child(if pinned { t("Закреплено", "Pinned", "已固定") } else { t("Закрепить", "Pin", "固定") }),
                    )
                    .child(
                        control("close-btn", palette, move |window, cx| {
                            let _ = close_panel.update(cx, |panel, cx| panel.close_from_control(window, cx));
                        })
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(px(40.))
                            .h(px(32.))
                            .rounded(px(4.))
                            .text_color(rgba(palette.muted))
                            .hover(move |el| el.bg(rgba(palette.hover)).text_color(rgba(palette.text)))
                            .child(glyph("\u{e8bb}", 10.)),
                    ),
            )
            .when_some(section_help, |el, help| {
                el.child(
                    div()
                        .pr(px(18.))
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(rgba(palette.muted))
                        .child(help),
                )
            });

        // Scrollable body. The content of each page settles in once when it opens.
        let path_key = self.path.join("/");
        let mut content = div().flex().flex_col().gap(px(4.)).pl(px(if compact { 12. } else { 28. })).pr(px(if compact { 12. } else { 20. })).pt(px(4.)).pb(px(20.));

        if self.disconnected {
            content = content.child(status_banner(
                "\u{e7ba}",
                t(
                    "GrandHonor не отвечает. Закройте и снова откройте панель",
                    "GrandHonor is not responding. Close and reopen the panel",
                    "GrandHonor 无响应。请关闭并重新打开面板",
                ),
                true,
                palette,
            ));
        }
        if self.host_slow && !self.disconnected {
            content = content.child(status_banner(
                "\u{e916}",
                t(
                    "GrandHonor отвечает медленно, подождите…",
                    "GrandHonor is taking a while, please wait…",
                    "GrandHonor 响应较慢，请稍候…",
                ),
                false,
                palette,
            ));
        }
        if let Some((notice, error)) = &self.notice {
            let entity = panel_entity.clone();
            content = content.child(status_banner(if *error { "\u{e7ba}" } else { "\u{e946}" }, notice, *error, palette))
                .child(control("dismiss-notice", palette, move |_, cx| {
                    let _ = entity.update(cx, |p, cx| { p.notice = None; cx.notify(); });
                }).text_size(px(12.)).text_color(rgba(palette.accent))
                .child(t("Закрыть сообщение", "Dismiss message", "关闭消息")));
        }
        if let Some(section) = self.selected() {
            if self.path.len() == 1 && section.kind.as_deref() == Some("battery") {
                let pins: Vec<Pin> = section.children.iter().flatten()
                    .filter(|item| item.kind.as_deref() == Some("metric-pins"))
                    .flat_map(|item| item.children.iter().flatten())
                    .filter(|pin| pin.command.is_some() && !pin.disabled)
                    .map(|pin| (pin.text.clone(), pin.key.clone(), pin.selected))
                    .collect();
                content = content.child(telemetry_overview(tel, self.disconnected, &pins, self.sensors_expanded, panel_entity.clone(), palette));
            }
            if let Some(children) = &section.children {
                let prefix = format!("/{path_key}");
                content = render_children(content, children, &prefix, &ctx, cx);
            }
            if self.path.len() == 1 && section.kind.as_deref() == Some("settings") {
                content = content.child(about_block(palette));
            }
        }

        // Each page keeps its own scroll handle, so going back returns to the same place.
        let scroll = self.scroll.entry(path_key.clone()).or_default().clone();
        let pane = div()
            .id(SharedString::from(format!("pane-{path_key}")))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(content.with_animation(
                SharedString::from(format!("page-{path_key}")),
                Animation::new(Duration::from_millis(260)).with_easing(ease_out),
                |el, d| el.opacity(d).relative().top(px((1.0 - d) * 8.0)),
            ));

        // The content sits on a translucent layer with a rounded top-left corner.
        let page = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .mt(px(8.))
            .flex()
            .flex_col()
            .bg(rgba(palette.layer))
            .rounded_tl(px(8.))
            .border_t_1()
            .border_l_1()
            .border_color(rgba(palette.layer_stroke))
            .child(title_bar)
            .child(pane);

        root.child(div().size_full().flex().child(nav).child(page))
            .when(qa::enabled(), |el| el.child(gpui::canvas(|_, _, _| {}, |_, _, _, _| qa::finish())
                .absolute().size(px(1.))))
    }
}

/// Lays out a page: section titles, inset grouped lists (consecutive rows share one rounded
/// surface with hairline separators, like macOS System Settings), segmented controls and tiles.
fn render_children(
    mut content: Div,
    children: &[ControlItem],
    prefix: &str,
    ctx: &Ctx,
    cx: &Context<Panel>,
) -> Div {
    let mut group: Vec<(usize, &ControlItem)> = Vec::new();
    let flush = |content: Div, group: &mut Vec<(usize, &ControlItem)>| -> Div {
        if group.is_empty() {
            return content;
        }
        let rows = std::mem::take(group);
        content.child(render_group(&rows, prefix, ctx, cx))
    };
    for (index, item) in children.iter().enumerate() {
        // Data for the Power tab's readings (right-click to show in the tray), not a row.
        if item.kind.as_deref() == Some("metric-pins") {
            continue;
        }
        match row_role(item) {
            Role::Row => group.push((index, item)),
            Role::Spacer => {
                content = flush(content, &mut group);
                content = content.child(div().h(px(8.)));
            }
            Role::Header => {
                content = flush(content, &mut group);
                content = content.child(
                    div()
                        .px(px(2.))
                        .pt(px(18.))
                        .pb(px(4.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                // Section titles in the text colour: a heading must outrank the rows under it.
                                .text_color(rgba(ctx.palette.text))
                                .child(item.text.clone()),
                        )
                        .when_some(item.help.clone(), |el, help| {
                            el.child(help_line(help, &item.key, ctx.palette.tertiary, ctx, cx))
                        }),
                );
            }
            Role::Block => {
                content = flush(content, &mut group);
                content = content.child(render_block(item, index, prefix, ctx, cx));
            }
        }
    }
    flush(content, &mut group)
}

enum Role {
    Row,
    Header,
    Spacer,
    Block,
}

/// Longest help shown in full under a control; anything longer shows its first phrase there
/// and the whole text in a tooltip on an (i) mark, so rows stay short for a newcomer.
const HELP_INLINE: usize = 64;

/// The part of a help text shown under the control: all of it when short, else its first
/// phrase when that is short enough, else nothing (the (i) mark carries it).
fn short_help(help: &str) -> Option<String> {
    if help.chars().count() <= HELP_INLINE {
        return Some(help.to_string());
    }
    [". ", ": ", "; ", " — ", ", "]
        .iter()
        .filter_map(|cut| help.find(cut).map(|at| help[..at].trim_end_matches(['.', ':', ';']).to_string()))
        .filter(|first| !first.is_empty() && first.chars().count() <= HELP_INLINE)
        .min_by_key(|first| first.len())
}

/// Tooltip content: the whole help text on a raised surface, at most 260 px wide.
struct HelpTip {
    text: SharedString,
    palette: Palette,
}

impl Render for HelpTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(260.))
            .px(px(9.))
            .py(px(6.))
            .rounded(px(4.))
            .bg(rgba(self.palette.elevated))
            .border_1()
            .border_color(rgba(self.palette.card_stroke))
            .shadow_md()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(rgba(self.palette.text))
            .child(self.text.clone())
    }
}

/// Long help remains readable without a mouse: Enter/Space expands it in the page.
fn help_line(help: String, owner: &str, color: u32, ctx: &Ctx, cx: &Context<Panel>) -> Div {
    let palette = ctx.palette;
    let short = short_help(&help);
    let full = short.as_deref() != Some(help.as_str());
    let expanded = ctx.expanded_help.contains(owner);
    let mut line = div().flex().flex_col().gap(px(4.)).text_size(px(12.))
        .line_height(px(16.)).text_color(rgba(color));
    if expanded {
        line = line.child(help.clone());
    } else if let Some(short) = short {
        line = line.child(short);
    }
    if full {
        let text = SharedString::from(help);
        let owner = owner.to_string();
        let entity = cx.entity().downgrade();
        line = line.child(control(SharedString::from(format!("help:{owner}")), palette, move |_, cx| {
            let _ = entity.update(cx, |p, cx| {
                if !p.expanded_help.remove(&owner) { p.expanded_help.insert(owner.clone()); }
                cx.notify();
            });
        }).flex().items_center().gap_1().text_color(rgba(palette.accent))
          .child(glyph("\u{e946}", 12.))
          .child(if expanded { t("Свернуть", "Show less", "收起") } else { t("Подробнее", "Details", "详情") })
          .tooltip(move |_, cx| cx.new(|_| HelpTip { text: text.clone(), palette }).into()));
    }
    line
}

fn row_role(item: &ControlItem) -> Role {
    let kind = item.kind.as_deref();
    if item.text.is_empty() && item.children.is_none() {
        return Role::Spacer;
    }
    match kind {
        Some("group-grid" | "row-2" | "segment" | "slider" | "slider-live" | "grid-hours" | "cta" | "primary" | "banner") => Role::Block,
        _ if item.children.is_none()
            && item.command.is_none()
            && !item.disabled
            && !matches!(kind, Some("driver" | "driver-update" | "switch" | "stat")) =>
        {
            Role::Header
        }
        _ => Role::Row,
    }
}

fn render_block(item: &ControlItem, index: usize, prefix: &str, ctx: &Ctx, cx: &Context<Panel>) -> AnyElement {
    match item.kind.as_deref() {
        Some("group-grid") => render_two_col_grid(item, index, prefix, ctx, cx).into_any_element(),
        Some("row-2") => render_two_col_row(item, index, prefix, ctx, cx).into_any_element(),
        Some("segment") => render_segment_bar(item, index, ctx, cx).into_any_element(),
        Some("slider" | "slider-live") => render_slider(item, index, ctx, cx).into_any_element(),
        Some("grid-hours") => render_hour_grid(item, index, ctx, cx).into_any_element(),
        Some("banner") => render_banner(item, ctx.palette).into_any_element(),
        _ => render_cta(item, index, ctx, cx).into_any_element(),
    }
}

/// Windows 11 settings: every row is its own card, the cards of a group a few pixels apart.
fn render_group(rows: &[(usize, &ControlItem)], prefix: &str, ctx: &Ctx, cx: &Context<Panel>) -> Div {
    let palette = ctx.palette;
    let mut list = div().flex().flex_col().gap(px(3.));
    for (index, item) in rows {
        let row = render_row(item, *index, prefix, ctx, cx);
        list = list.child(palette.surface(div()).rounded(px(palette.radius)).child(row.rounded(px(palette.radius - 1.0))));
    }
    list
}

fn leading_icon(item: &ControlItem) -> bool {
    // Sub-page rows ("collection") take no leading icon: a download arrow there read as an action.
    matches!(item.kind.as_deref(), Some("driver" | "driver-update"))
}

/// The Fluent toggle: an outlined track with a small knob when off, an accent track with the
/// knob on the right when on, and "On" / "Off" before it as in Windows Settings.
fn render_switch(on: bool, animate: bool, id: SharedString, palette: Palette) -> AnyElement {
    const W: f32 = 40.0;
    const H: f32 = 20.0;
    const KNOB: f32 = 12.0;
    let travel = W - KNOB - 8.0;
    let draw = move |d: f32| {
        let pos = if on { d } else { 1.0 - d };
        let pos = pos.clamp(0.0, 1.0);
        div()
            .relative()
            .flex_none()
            .w(px(W))
            .h(px(H))
            .rounded_full()
            .border_1()
            .border_color(rgba(palette.track))
            .child(div().absolute().top(px(-1.)).left(px(-1.)).w(px(W)).h(px(H)).rounded_full().bg(rgba(palette.accent)).opacity(pos))
            .child(
                div()
                    .absolute()
                    .top(px((H - KNOB) / 2.0 - 1.0))
                    .left(px(3.0 + travel * pos))
                    .size(px(KNOB))
                    .rounded_full()
                    .bg(rgba(if pos > 0.5 { palette.accent_text } else { palette.track })),
            )
    };
    let label = div()
        .flex_none()
        .min_w(px(36.))
        .text_size(px(14.))
        .text_color(rgba(palette.text))
        .child(if on { t("Вкл.", "On", "开") } else { t("Откл.", "Off", "关") });
    let toggle = if animate {
        div()
            .flex_none()
            .with_animation(id, Animation::new(Duration::from_millis(240)).with_easing(ease_out), move |el, d| {
                el.child(draw(d))
            })
            .into_any_element()
    } else {
        draw(1.0).into_any_element()
    };
    div().flex().flex_none().items_center().gap(px(10.)).child(label).child(toggle).into_any_element()
}

fn render_row(item: &ControlItem, _index: usize, prefix: &str, ctx: &Ctx, cx: &Context<Panel>) -> Stateful<Div> {
    let palette = ctx.palette;
    let nested = item.children.is_some();
    let kind = item.kind.as_deref();
    let is_switch = kind == Some("switch");
    let is_driver_update = kind == Some("driver-update");
    let is_danger = kind == Some("danger");
    let action = item.command;
    let id = SharedString::from(format!("item:{}", item.key));
    let action_key = item.key.clone();
    let key = item_key(prefix, item);

    let mut page_path = ctx.path.to_vec();
    page_path.push(item.key.clone());
    let entity = cx.entity().downgrade();
    let interactive = nested || (action.is_some() && !ctx.busy);
    // A switch or action without a command is unavailable (for example in the portable copy):
    // it looks dimmed instead of working-but-dead.
    let unavailable = !nested && action.is_none() && (item.disabled || matches!(kind, Some("switch" | "card" | "danger")));
    let row = if interactive {
        control(id, palette, move |_, cx| {
            let _ = entity.update(cx, |p, cx| {
                if nested {
                    p.navigate(page_path.clone(), cx);
                    cx.notify();
                } else if action.is_some() {
                    p.request_by_key(&action_key, cx);
                }
            });
        })
        .hover(move |el| el.bg(rgba(palette.group_hover)))
    } else {
        div().id(id).border_1().border_color(rgba(0x00000000))
    };

    row.when(unavailable, |el| el.opacity(0.45))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .px(px(16.))
        .min_h(px(60.))
        .py(px(11.))
        .flex_none()
        .when(leading_icon(item), |c| {
            c.child(
                div()
                    .flex_none()
                    .size(px(32.))
                    .rounded(px(4.))
                    .bg(rgba(if is_driver_update { palette.accent } else { palette.seg_track }))
                    .text_color(rgba(if is_driver_update { palette.accent_text } else { palette.text }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(glyph(section_symbol(kind), 14.)),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(if (item.selected && !is_switch) || is_driver_update {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .when(is_danger, |el| el.text_color(rgba(palette.danger)))
                        .truncate()
                        .child(item.text.clone()),
                )
                .when_some(item.help.clone(), |el, help| {
                    if kind == Some("profile-choice") {
                        el.child(div().text_size(px(12.)).line_height(px(17.))
                            .text_color(rgba(palette.muted)).child(help))
                    } else {
                        el.child(help_line(help, &item.key, palette.muted, ctx, cx))
                    }
                }),
        )
        .when_some(item.badge.clone(), |c, b| c.child(badge_pill(b, is_driver_update, palette)))
        .when(is_switch, |c| {
            let animate = ctx.motion.flipped.contains(&key);
            c.child(render_switch(
                item.selected,
                animate,
                SharedString::from(format!("switch-{key}-{}", ctx.generation)),
                palette,
            ))
        })
        .when(!is_switch && !leading_icon(item) && item.selected, |c| {
            c.child(
                div()
                    .flex_none()
                    .text_color(rgba(palette.accent))
                    .child(glyph("\u{e73e}", 13.)),
            )
        })
        .when(nested, |c| {
            c.child(
                div()
                    .flex_none()
                    .text_color(rgba(palette.text))
                    .child(glyph("\u{e76c}", 12.)),
            )
        })
}

fn render_cta(item: &ControlItem, _index: usize, ctx: &Ctx, cx: &Context<Panel>) -> Stateful<Div> {
    let palette = ctx.palette;
    let action = item.command;
    let id = SharedString::from(format!("cta:{}", item.key));
    let action_key = item.key.clone();
    let entity = cx.entity().downgrade();
    // Only the pressed button shows that it works; one without a command is unavailable.
    let running = action.is_some() && ctx.busy_command == action;
    let button = if action.is_some() && !ctx.busy {
        control(id, palette, move |_, cx| {
            let _ = entity.update(cx, |p, cx| p.request_by_key(&action_key, cx));
        })
        .hover(|el| el.opacity(0.9))
    } else {
        div().id(id).opacity(if action.is_none() { 0.45 } else if running { 0.6 } else { 1.0 })
    };
    button
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px(px(16.))
        .py(px(12.))
        .rounded(px(palette.radius))
        .bg(rgba(palette.accent))
        .text_color(rgba(palette.accent_text))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(item.text.clone()),
                )
                .when_some(item.help.clone(), |el, help| {
                    el.child(div().text_size(px(12.)).opacity(0.85).child(help))
                }),
        )
        .child(glyph(if running { "\u{e916}" } else { "\u{e72a}" }, 13.))
}

/// A one-line message above the page, like a Windows InfoBar: an error (red) or information
/// (accent), its icon in a filled circle.
fn status_banner(icon: &'static str, text: &str, error: bool, palette: Palette) -> Div {
    let colour = if error { palette.danger } else { palette.accent };
    let fill = if error {
        if palette.dark { 0x442726ff } else { 0xfde7e9ff }
    } else {
        palette.group
    };
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(16.))
        .py(px(12.))
        .rounded(px(palette.radius))
        .bg(rgba(fill))
        .border_1()
        .border_color(rgba(palette.card_stroke))
        .text_size(px(14.))
        .text_color(rgba(palette.text))
        .child(
            div()
                .flex_none()
                .size(px(18.))
                .rounded_full()
                .bg(rgba(colour))
                .text_color(rgba(if error { if palette.dark { 0x000000ff } else { 0xffffffff } } else { palette.accent_text }))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(icon, 10.)),
        )
        .child(div().flex_1().min_w_0().child(text.to_string()))
}

fn render_banner(item: &ControlItem, palette: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px(px(16.))
        .py(px(12.))
        .rounded(px(palette.radius))
        .bg(rgba(palette.accent_soft))
        .border_1()
        .border_color(rgba(palette.card_stroke))
        .child(
            div()
                .flex_none()
                .size(px(20.))
                .rounded_full()
                .bg(rgba(palette.accent))
                .text_color(rgba(palette.accent_text))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph("\u{e946}", 13.)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(item.text.clone()),
                )
                .when_some(item.help.clone(), |el, help| {
                    el.child(div().text_size(px(12.)).text_color(rgba(palette.muted)).child(help))
                }),
        )
        .when_some(item.badge.clone(), |el, b| el.child(badge_pill(b, true, palette)))
}

fn render_two_col_grid(
    container: &ControlItem,
    base_idx: usize,
    prefix: &str,
    ctx: &Ctx,
    cx: &Context<Panel>,
) -> Div {
    let palette = ctx.palette;
    let children = container.children.as_deref().unwrap_or(&[]);
    let container_key = item_key(prefix, container);
    let mut col = div().flex().flex_col().gap_2();
    for (row_idx, pair) in children.chunks(if ctx.compact { 1 } else { 2 }).enumerate() {
        let mut row = div().flex().gap_2();
        for (col_idx, child) in pair.iter().enumerate() {
            let id = SharedString::from(format!("tile:{}", child.key));
            let action_key = child.key.clone();
            let cmd = child.command;
            let entity = cx.entity().downgrade();
            let card = if cmd.is_some() && !ctx.busy {
                control(id, palette, move |_, cx| {
                    let _ = entity.update(cx, |p, cx| p.request_by_key(&action_key, cx));
                })
                .hover(move |el| el.bg(rgba(palette.group_hover)))
            } else {
                div().id(id).border_1().border_color(rgba(0x00000000)).when(cmd.is_none(), |el| el.opacity(0.45))
            };
            let flipped = ctx.motion.flipped.contains(&item_key(&container_key, child));
            let tile = palette
                .surface(card)
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .px(px(16.))
                .py(px(12.))
                .rounded(px(palette.radius))
                .when(child.selected, |el| el.border_color(rgba(palette.accent)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(child.text.clone()),
                        )
                        .when_some(child.badge.clone(), |el, b| {
                            el.child(badge_pill(b, child.selected, palette))
                        })
                        .when(child.selected && child.badge.is_none(), |el| {
                            el.child(
                                div()
                                    .flex_none()
                                    .text_color(rgba(palette.accent))
                                    .child(glyph("\u{e73e}", 12.)),
                            )
                        }),
                )
                .when_some(child.help.clone(), |el, h| {
                    el.child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgba(palette.muted))
                            .truncate()
                            .child(h),
                    )
                });
            row = row.child(if flipped && child.selected {
                tile.with_animation(
                    SharedString::from(format!("tile-{}-{}", base_idx * 100 + row_idx * 10 + col_idx, ctx.generation)),
                    Animation::new(Duration::from_millis(320)).with_easing(ease_out),
                    |el, d| el.opacity(0.5 + 0.5 * d),
                )
                .into_any_element()
            } else {
                tile.into_any_element()
            });
        }
        if pair.len() == 1 && !ctx.compact {
            row = row.child(div().flex_1());
        }
        col = col.child(row);
    }
    col
}

fn render_two_col_row(
    container: &ControlItem,
    base_idx: usize,
    prefix: &str,
    ctx: &Ctx,
    cx: &Context<Panel>,
) -> Div {
    let children = container.children.as_deref().unwrap_or(&[]);
    let container_key = item_key(prefix, container);
    let mut row = div().flex().when(ctx.compact, |el| el.flex_col()).gap_2();
    for (idx, child) in children.iter().enumerate() {
        let radius = ctx.palette.radius - 1.0;
        row = row.child(
            ctx.palette
                .surface(div().flex_1().min_w_0().rounded(px(ctx.palette.radius)))
                .child(
                    render_row(child, base_idx * 100 + idx, &container_key, ctx, cx)
                        .rounded(px(radius)),
                ),
        );
    }
    row
}

fn render_segment_bar(container: &ControlItem, _base_idx: usize, ctx: &Ctx, cx: &Context<Panel>) -> Div {
    let palette = ctx.palette;
    let children = container.children.as_deref().unwrap_or(&[]);
    if ctx.compact {
        let mut choices = div().flex().flex_col().gap_1().p(px(3.))
            .rounded(px(palette.radius)).bg(rgba(palette.seg_track));
        for child in children {
            let id = SharedString::from(format!("seg:{}", child.key));
            let action_key = child.key.clone();
            let entity = cx.entity().downgrade();
            let button = if child.command.is_some() && !ctx.busy {
                control(id, palette, move |_, cx| {
                    let _ = entity.update(cx, |p, cx| p.request_by_key(&action_key, cx));
                })
            } else { div().id(id) };
            choices = choices.child(button.min_h(px(34.)).px(px(8.)).py(px(6.))
                .rounded(px(4.)).text_size(px(13.))
                .when(child.selected, |el| el.bg(rgba(palette.group_hover)).text_color(rgba(palette.accent)))
                .child(child.text.clone()));
        }
        return choices;
    }
    let count = children.len().max(1);
    let height = 34.0;
    let radius = palette.pill_radius(height);
    let selected = children.iter().position(|c| c.selected);
    let key = segment_key(container);
    let from = ctx.motion.segment_from.get(&key).copied();

    let mut track = div().relative().flex().items_center().h(px(height));
    if let Some(to) = selected {
        let start = from.unwrap_or(to);
        let pill = div()
            .absolute()
            .top_0()
            .bottom_0()
            .w(relative(1.0 / count as f32))
            .left(relative(to as f32 / count as f32))
            .child(
                div()
                    .size_full()
                    .rounded(px(radius))
                    .bg(rgba(palette.group_hover))
                    .flex().items_end().justify_center()
                    .child(div().w(px(18.)).h(px(3.)).rounded_full().bg(rgba(palette.accent))),
            );
        track = track.child(if from.is_some() {
            pill.with_animation(
                SharedString::from(format!("seg-{key}-{}", ctx.generation)),
                Animation::new(Duration::from_millis(340)),
                move |el, d| {
                    let pos = start as f32 + (to as f32 - start as f32) * spring(d);
                    el.left(relative(pos / count as f32))
                },
            )
            .into_any_element()
        } else {
            pill.into_any_element()
        });
    }

    for child in children {
        let id = SharedString::from(format!("seg:{}", child.key));
        let action_key = child.key.clone();
        let entity = cx.entity().downgrade();
        let cmd = child.command;
        let btn = if cmd.is_some() && !ctx.busy {
            control(id, palette, move |_, cx| {
                let _ = entity.update(cx, |p, cx| p.request_by_key(&action_key, cx));
            })
            .when(!child.selected, |el| el.hover(move |el| el.bg(rgba(palette.hover))))
        } else {
            div().id(id).border_1().border_color(rgba(0x00000000))
        };
        track = track.child(
            btn.flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .px(px(4.))
                .rounded(px(radius))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(if child.selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(rgba(palette.text))
                        .truncate()
                        .child(child.text.clone()),
                ),
        );
    }
    div()
        .p(px(3.))
        .rounded(px(radius + 2.0))
        .bg(rgba(palette.seg_track))
        .border_1()
        .border_color(rgba(palette.card_stroke))
        .child(track)
}

/// Where along the track (0–1) a pointer x position is.
fn slider_fraction(x: gpui::Pixels, bounds: Bounds<gpui::Pixels>) -> f32 {
    let width = f32::from(bounds.size.width);
    if width <= 0.0 {
        return 0.0;
    }
    (f32::from(x - bounds.origin.x) / width).clamp(0.0, 1.0)
}

/// The stop nearest to a track position, for `count` stops.
fn slider_stop(fraction: f32, count: usize) -> usize {
    ((fraction * (count.max(2) - 1) as f32).round() as usize).min(count.saturating_sub(1))
}

/// A slider: each child is one stop (left to right) whose command applies it; the first and
/// last child texts label the ends. Press anywhere on the track and drag: the knob follows the
/// pointer and the stop under it is applied as it changes (the newest wins while the host is
/// busy); on release the knob settles on the nearest stop. Left/Right arrows step when focused.
fn render_slider(container: &ControlItem, _base_idx: usize, ctx: &Ctx, cx: &Context<Panel>) -> Div {
    let palette = ctx.palette;
    let children = container.children.as_deref().unwrap_or(&[]);
    let count = children.len().max(2);
    let selected = children.iter().position(|c| c.selected).unwrap_or(0);
    let active_drag = (ctx.slider_owner == Some(container.key.as_str())).then_some(ctx.slider_drag).flatten();
    let dragging = active_drag.is_some();
    let fill = active_drag.unwrap_or(selected as f32 / (count - 1) as f32);
    let knob = 20.0;
    let dot = if dragging { 10.0 } else { 12.0 };
    let enabled = !ctx.busy || dragging;

    let owner = container.key.clone();
    let live = container.kind.as_deref() == Some("slider-live");
    let bounds_owner = owner.clone();
    let mouse_owner = owner.clone();
    let release_owner = owner.clone();
    let keys: Vec<String> = children.iter().map(|item| item.key.clone()).collect();
    let mouse_keys = keys.clone();
    let bounds_cell = ctx.slider_bounds.clone();
    let measure = gpui::canvas(move |bounds, window, _| {
        if qa::enabled() { qa::control(format!("slider:{bounds_owner}"), bounds, window); }
        bounds_cell.borrow_mut().insert(bounds_owner.clone(), bounds);
    }, |_, _, _, _| {})
        .absolute()
        .left_0()
        .right_0()
        .top_0()
        .bottom_0();
    let track = div()
        .id(SharedString::from(format!("slider:{}", container.key)))
        .relative()
        .h(px(28.))
        .mx(px(9.))
        .rounded(px(8.))
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .focus(move |el| el.bg(rgba(palette.hover)))
        .child(measure)
        .child(div().absolute().left_0().right_0().top(px(12.)).h(px(4.)).rounded(px(2.)).bg(rgba(palette.track)))
        .child(div().absolute().left_0().top(px(12.)).h(px(4.)).w(relative(fill)).rounded(px(2.)).bg(rgba(palette.accent)))
        .child(
            div()
                .absolute()
                .top(px(14. - knob / 2.))
                .left(relative(fill))
                .ml(px(-knob / 2.))
                .size(px(knob))
                .rounded_full()
                .bg(rgba(if palette.dark { 0x454545ff } else { 0xffffffff }))
                .border_1()
                .border_color(rgba(palette.card_stroke))
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(dot)).rounded_full().bg(rgba(palette.accent))),
        )
        .when(enabled, |el| {
            el.on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |panel, ev: &gpui::MouseDownEvent, _, cx| {
                    if !panel.snapshot.as_ref().is_some_and(|s| find_control(&s.items, &mouse_owner)
                        .is_some_and(|item| matches!(item.kind.as_deref(), Some("slider" | "slider-live")))) {
                        panel.unavailable_action(cx);
                        return;
                    }
                    panel.slider_keys = mouse_keys.clone();
                    panel.slider_owner = Some(mouse_owner.clone());
                    panel.slider_live = live;
                    panel.slider_active = true;
                    panel.slider_sent = None;
                    panel.slider_move(ev.position.x, cx);
                }),
            )
            .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(move |panel, _, _, cx| {
                if panel.slider_owner.as_ref() == Some(&release_owner) { panel.slider_finish(cx); }
            }))
            .on_key_down(cx.listener(move |panel, ev: &KeyDownEvent, _, cx| {
                // Step from where the knob is now (a queued step counts), not the last snapshot.
                let last = keys.len().saturating_sub(1);
                if last == 0 { return; }
                let current = panel.snapshot.as_ref().and_then(|s| find_control(&s.items, &owner))
                    .and_then(|item| item.children.as_deref())
                    .and_then(|items| items.iter().find(|item| item.selected))
                    .and_then(|item| keys.iter().position(|key| *key == item.key)).unwrap_or(selected);
                let here = if panel.slider_owner.as_ref() == Some(&owner) {
                    panel.slider_drag.map_or(current, |f| slider_stop(f, keys.len()))
                } else { current };
                let next = match ev.keystroke.key.as_str() {
                    "left" | "down" => here.saturating_sub(1),
                    "right" | "up" => (here + 1).min(last),
                    "home" => 0,
                    "end" => last,
                    _ => return,
                };
                panel.slider_owner = Some(owner.clone());
                panel.slider_live = live;
                panel.slider_keys = keys.clone();
                panel.slider_drag = Some(next as f32 / last as f32);
                panel.request_stop(keys[next].clone(), owner.clone(), live.then_some(SliderPhase::Commit), cx);
                cx.notify();
                cx.stop_propagation();
            }))
        });
    let caption = |text: &str| div().text_size(px(12.)).text_color(rgba(palette.muted)).child(text.to_string());
    let first = children.first().map(|c| c.text.as_str()).unwrap_or("");
    let last = children.last().map(|c| c.text.as_str()).unwrap_or("");
    let value = if dragging {
        children.get(slider_stop(fill, count)).and_then(|child| child.badge.clone())
    } else { container.badge.clone() };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .when_some(value, |el, value| el.child(div().text_size(px(14.)).font(numeric_font(FontWeight::MEDIUM)).child(value)))
        .child(track)
        .when(!first.is_empty() || !last.is_empty(), |el| {
            el.child(div().flex().justify_between().px(px(2.)).child(caption(first)).child(caption(last)))
        })
}

fn render_hour_grid(container: &ControlItem, _base_idx: usize, ctx: &Ctx, cx: &Context<Panel>) -> Div {
    let palette = ctx.palette;
    let children = container.children.as_deref().unwrap_or(&[]);
    let mut grid = div().flex().flex_col().gap_2();
    for chunk in children.chunks(4) {
        let mut row = div().flex().gap_2();
        for child in chunk {
            let id = SharedString::from(format!("hr:{}", child.key));
            let action_key = child.key.clone();
            let cmd = child.command;
            let entity = cx.entity().downgrade();
            let cell = if cmd.is_some() && !ctx.busy {
                control(id, palette, move |_, cx| {
                    let _ = entity.update(cx, |p, cx| p.request_by_key(&action_key, cx));
                })
                .when(!child.selected, |el| el.hover(move |el| el.bg(rgba(palette.group_hover))))
            } else {
                div().id(id).border_1().border_color(rgba(0x00000000))
            };
            row = row.child(
                cell.flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(34.))
                    .rounded(px(4.))
                    .when(child.selected, |el| el.bg(rgba(palette.accent)))
                    .when(!child.selected, |el| palette.surface(el))
                    .font(Font {
                        family: TEXT_FONT.into(),
                        features: tabular(),
                        fallbacks: font_fallbacks(),
                        weight: if child.selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM },
                        style: FontStyle::Normal,
                    })
                    .text_size(px(13.))
                    .text_color(rgba(if child.selected { palette.accent_text } else { palette.text }))
                    .child(child.text.clone()),
            );
        }
        grid = grid.child(row);
    }
    grid
}

/// The end of System: name, version and licence, quietly centred like a macOS About line.
fn about_block(palette: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .pt(px(18.))
        .pb(px(6.))
        .child(badge_emblem(28.))
        .child(
            div()
                .font(Font {
                    family: TEXT_FONT.into(),
                    features: tabular(),
                    fallbacks: font_fallbacks(),
                    weight: FontWeight::SEMIBOLD,
                    style: FontStyle::Normal,
                })
                .text_size(px(13.))
                .text_color(rgba(palette.muted))
                .child(format!("GrandHonor {}", env!("CARGO_PKG_VERSION"))),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(rgba(palette.tertiary))
                .child(t("Свободная программа · лицензия MIT", "Free software · MIT licence", "自由软件 · MIT 许可")),
        )
}

/// A reading's tray state: (key from the host, command that toggles it, shown in the tray).
type Pin = (String, String, bool);

fn telemetry_overview(
    telemetry: &TelemetrySummary,
    disconnected: bool,
    pins: &[Pin],
    expanded: bool,
    panel: gpui::WeakEntity<Panel>,
    palette: Palette,
) -> Div {
    let fresh = telemetry.sampled_ticks.is_some_and(recent_sample);
    let live = !disconnected && fresh;
    let status = if disconnected {
        t("Нет связи", "Disconnected", "连接已断开").to_string()
    } else if fresh {
        String::new()
    } else if telemetry.sampled_ticks.is_some() {
        t("Данные устарели", "Out of date", "数据已过期").to_string()
    } else {
        t("Датчики недоступны", "Sensors unavailable", "传感器不可用").to_string()
    };

    let reading = |value: Option<i32>| value.filter(|_| live).map(|v| v.to_string());
    let watts = |value: Option<f64>| value.filter(|_| live).map(|w| format!("{w:.1}"));
    // The battery's own power flow (BatteryStatus): charging = into the battery; on battery =
    // what the whole laptop draws. Fresh only, like every other reading.
    let power = telemetry.power_watts.filter(|_| live);
    let (power_title, power_state) = match power {
        Some(w) if w > 0.05 => (t("Заряд батареи", "Charging", "充电"), t("в батарею", "into battery", "充入电池")),
        Some(w) if w < -0.05 => (t("От батареи", "Battery draw", "电池功耗"), t("разряд", "discharging", "放电")),
        Some(_) if telemetry.ac_online == Some(true) => (t("Не заряжается", "Not charging", "未充电"), t("от сети", "on AC", "接通电源")),
        _ => (t("Батарея", "Battery", "电池"), t("без нагрузки", "idle", "空闲")),
    };
    let charger = telemetry.charger_watts.filter(|_| live);
    let power_note = power.map(|_| match charger {
        Some(w) => format!("{} {w} {}", t("USB-C0 сообщает", "USB-C0 reports", "USB-C0 报告"), t("Вт", "W", "瓦")),
        None => power_state.to_string(),
    });
    // State of charge never competes with charger wattage for the same text line.
    let percent = telemetry.battery_percent.filter(|_| live).map_or_else(|| "—".to_string(), |p| format!("{p}%"));
    let source = if !live { status.as_str() } else { match telemetry.ac_online {
        Some(true) if power.is_some_and(|w| w > 0.05) => t("Заряжается · от сети", "Charging · on AC", "充电中 · 接通电源"),
        Some(true) => t("От сети", "On AC", "接通电源"),
        Some(false) => t("От батареи", "On battery", "电池供电"),
        None => t("Источник неизвестен", "Unknown power source", "电源未知"),
    }};
    let charge = if live && !telemetry.charge_label.is_empty() { telemetry.charge_label.as_str() } else { "—" };
    let battery_summary = div().flex().flex_col().gap_1().px(px(14.)).py(px(10.))
        .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD)
            .child(format!("{} {percent} · {source}", t("Батарея", "Battery", "电池"))))
        .child(div().text_size(px(12.)).text_color(rgba(palette.muted))
            .child(format!("{}: {charge}", t("Действующий режим заряда", "Effective charge mode", "当前充电模式"))));
    let rpm = t("об/мин", "rpm", "转/分");
    let w_unit = t("Вт", "W", "瓦");

    let pin = |key: &str| pins.iter().find(|(name, _, _)| name == key).map(|(_, key, shown)| (key.clone(), *shown));
    let cell = |label: &str, value: Option<String>, unit: &str, note: Option<String>, key: Option<&str>| {
        let tile = telemetry_reading(label, value, unit, note, key.and_then(pin).is_some_and(|(_, shown)| shown), palette);
        match key.and_then(pin) {
            // The labelled button exposes pinning to mouse and keyboard users. Right-click
            // remains a shortcut; it is no longer the only way to discover the action.
            Some((action_key, shown)) => {
                let mouse_key = action_key.clone();
                let context_key = action_key.clone();
                let mouse_panel = panel.clone();
                let button_panel = panel.clone();
                let context_panel = panel.clone();
                let name = label.to_string();
                let tip = SharedString::from(format!("{name}: {}", if shown {
                    t("Убрать значок из трея", "Remove the tray icon", "从托盘移除图标")
                } else { t("Показать значком в трее", "Show as a tray icon", "在托盘中显示图标") }));
                tile.on_mouse_down(gpui::MouseButton::Right, move |_, _, cx| {
                    let _ = mouse_panel.update(cx, |p, cx| p.request_by_key(&mouse_key, cx));
                }).child(control(SharedString::from(format!("pin:{}", key.unwrap_or_default())), palette, move |_, cx| {
                    let _ = button_panel.update(cx, |p, cx| p.request_by_key(&action_key, cx));
                }).on_key_down(move |event: &KeyDownEvent, _, cx| {
                    // Same shortcut as right-click while the labelled pin button is focused.
                    if !event.is_held && (event.keystroke.key == "menu"
                        || (event.keystroke.key == "f10" && event.keystroke.modifiers.shift))
                    {
                        let _ = context_panel.update(cx, |p, cx| p.request_by_key(&context_key, cx));
                        cx.stop_propagation();
                    }
                }).flex().items_center().gap_1().mt_1().text_size(px(11.))
                    .text_color(rgba(palette.accent))
                    .tooltip(move |_, cx| cx.new(|_| HelpTip { text: tip.clone(), palette }).into())
                    .child(glyph("\u{e718}", 10.))
                    .child(if shown { t("В трее ✓", "In tray ✓", "已在托盘 ✓") } else { t("В трей", "Pin to tray", "固定到托盘") }))
            }
            None => tile,
        }
    };
    let divider = || div().w(px(1.)).my(px(12.)).bg(rgba(palette.separator));
    let top = div()
        .flex()
        .child(cell(
            t("Процессор", "CPU", "处理器"),
            reading(telemetry.cpu_temp),
            "°C",
            watts(telemetry.cpu_watts).map(|w| format!("{w} {w_unit} · {}", t("пакет ЦП", "CPU package", "处理器封装"))),
            Some("cpu_temp"),
        ))
        .child(divider())
        .child({
            // Battery: temperature, with the time left (Windows' estimate) under it on battery.
            let left = telemetry.time_left_min.filter(|_| live).map(|m| format!("{} {}:{:02}", t("осталось", "left", "剩余"), m / 60, m % 60));
            cell(t("Батарея", "Battery", "电池"), reading(telemetry.battery_temp), "°C", left, Some("battery_temp"))
        })
        .child(divider())
        .child(cell(
            power_title,
            power.map(|w| format!("{:.1}", w.abs())),
            w_unit,
            power_note,
            None,
        ));
    // Fans: one tile, the faster fan; "stopped" instead of 0 so it does not read as a fault.
    let fan = match (telemetry.fan1_rpm, telemetry.fan2_rpm) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }.filter(|_| live);
    let bottom = div()
        .flex()
        .child(match fan {
            Some(0) => cell(t("Вентиляторы · макс.", "Fans · highest", "风扇 · 最高"), Some(t("стоят", "off", "停止").to_string()), "", None, Some("fans")),
            other => cell(t("Вентиляторы · макс.", "Fans · highest", "风扇 · 最高"), other.map(|v| v.to_string()), rpm, None, Some("fans")),
        })
        .child(divider())
        .child(cell(t("Оценка частоты ЦП", "Estimated CPU clock", "CPU 频率估计"), telemetry.cpu_mhz.filter(|_| live).map(|m| format!("{:.2}", f64::from(m) / 1000.0)), t("ГГц", "GHz", "GHz"), None, None))
        .child(divider())
        .child(cell(t("Общая память адаптера", "Shared adapter memory", "适配器共享内存"), telemetry.gpu_memory_mb.filter(|_| live).map(|mb| format!("{:.1}", f64::from(mb) / 1024.0)), "GiB", Some(t("максимум среди адаптеров", "largest adapter reading", "适配器中的最大读数").into()), None));

    let mut power_row = div().flex();
    for (index, (label, value)) in [
        (t("Ядра", "Cores", "核心"), telemetry.cores_watts),
        (t("Графика", "Graphics", "图形"), telemetry.gpu_watts),
        (t("Память", "Memory", "内存"), telemetry.dram_watts),
    ].into_iter().enumerate() {
        if index != 0 {
            power_row = power_row.child(divider());
        }
        power_row = power_row.child(cell(label, watts(value), w_unit, None, None));
    }

    let mut load_row = div().flex();
    let mut loads = vec![
        (t("Загрузка ЦП", "CPU usage", "CPU 使用率"), telemetry.cpu_load, Some("cpu_load")),
        (t("Загрузка ГП", "GPU usage", "GPU 使用率"), telemetry.gpu_load, Some("gpu_load")),
        (t("ОЗУ занято", "RAM used", "内存使用率"), telemetry.ram_load, Some("ram_load")),
    ];
    if telemetry.npu_load.is_some() {
        loads.push(("NPU", telemetry.npu_load, None));
    }
    for (index, (label, value, key)) in loads.into_iter().enumerate() {
        if index != 0 {
            load_row = load_row.child(divider());
        }
        load_row = load_row.child(cell(label, value.filter(|_| live).map(|v| v.to_string()), "%", None, key));
    }

    let line = || div().h(px(1.)).mx(px(14.)).bg(rgba(palette.separator));
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .pb_1()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(2.))
                .pt(px(4.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(palette.text))
                        .child(t("Датчики", "Sensors", "传感器")),
                )
                .child({
                    let panel = panel.clone();
                    control("sensors-more", palette, move |_, cx| {
                        let _ = panel.update(cx, |p, cx| {
                            p.sensors_expanded = !p.sensors_expanded;
                            cx.notify();
                        });
                    }).flex().items_center().gap(px(4.)).text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM).text_color(rgba(palette.accent))
                        .child(if expanded { t("Меньше", "Less", "收起") } else { t("Все датчики", "All sensors", "全部传感器") })
                        .child(glyph(if expanded { "\u{e70e}" } else { "\u{e70d}" }, 10.))
                }),
        )
        .child(
            palette
                .surface(div().flex().flex_col().rounded(px(palette.radius)))
                .child(battery_summary)
                .child(line())
                .child(top)
                .child(line())
                .child(load_row)
                // The rest on request: fans, clock, graphics memory and power per part.
                .when(expanded, |el| el.child(line()).child(bottom).child(line()).child(power_row)),
        )
        // Secondary shortcut, in addition to the visible keyboard-operable pin buttons.
        .when(expanded && live, |el| {
            el.child(
                div()
                    .px(px(16.))
                    .text_size(px(12.))
                    .text_color(rgba(palette.tertiary))
                    .child(t("«В трей» закрепляет показание; правый клик делает то же самое. Ватты CPU package, потока батареи и USB-C — разные величины, их нельзя складывать.", "‘Pin to tray’ pins a reading; right-click is a shortcut. CPU package, battery-flow and reported USB-C watts measure different things and must not be added together.", "“固定到托盘”可固定读数，右键单击也是快捷方式。处理器封装、电池功率流和 USB-C 报告功率是不同的量，不能直接相加。")),
            )
        })
}

fn telemetry_reading(
    label: &str,
    value: Option<String>,
    unit: &str,
    note: Option<String>,
    in_tray: bool,
    palette: Palette,
) -> Div {
    let has_value = value.is_some();
    let color = if has_value { palette.text } else { palette.tertiary };
    // Sensor changes need one new frame, not a 220 ms animation for every changed digit.
    // The parent uses tabular figures, so replacing the text does not shift other digits.
    let number = div().h(px(28.)).text_color(rgba(color))
        .child(value.unwrap_or_else(|| "—".into()));
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .px(px(16.))
        .py(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgba(palette.muted))
                        .truncate()
                        .child(label.to_string()),
                )
                // Pinned to the tray: a small pin after the label.
                .when(in_tray, |el| el.child(div().text_color(rgba(palette.accent)).child(glyph("\u{e718}", 10.)))),
        )
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(3.))
                .child(
                    div()
                        .font(numeric_font(FontWeight::SEMIBOLD))
                        .text_size(px(24.))
                        .line_height(px(28.))
                        .child(number),
                )
                .when(has_value && !unit.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgba(palette.muted))
                            .child(unit.to_string()),
                    )
                }),
        )
        .child(
            div()
                .h(px(16.))
                .line_height(px(16.))
                .text_size(px(12.))
                .font(Font {
                    family: TEXT_FONT.into(),
                    features: tabular(),
                    fallbacks: font_fallbacks(),
                    weight: FontWeight::NORMAL,
                    style: FontStyle::Normal,
                })
                .text_color(rgba(palette.tertiary))
                .truncate()
                .when_some(note.filter(|_| has_value), |el, note| el.child(note)),
        )
}
fn recent_sample(dotnet_ticks: i64) -> bool {
    let ticks_per_second = 10_000_000;
    // Six missed samples (3 s) and a reading counts as out of date.
    let max_age = 6 * PANEL_TELEMETRY_INTERVAL_MS as i64 * ticks_per_second / 1000;
    (0..max_age).contains(&now_dotnet_ticks().saturating_sub(dotnet_ticks))
}

fn badge_pill(text: String, accented: bool, palette: Palette) -> Div {
    div()
        .flex_none()
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(rgba(if accented { palette.accent } else { palette.seg_track }))
        .border_1()
        .border_color(rgba(if accented { palette.accent } else { palette.card_stroke }))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgba(if accented { palette.accent_text } else { palette.muted }))
        .child(text)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MonitorInfo {
    cb_size: u32,
    monitor: Rect,
    work: Rect,
    flags: u32,
}

#[repr(C)]
#[derive(Default)]
struct AppBarData {
    cb_size: u32,
    hwnd: isize,
    callback_message: u32,
    edge: u32,
    rc: Rect,
    lparam: isize,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        hkey: isize,
        subkey: *const u16,
        options: u32,
        sam_desired: u32,
        phk_result: *mut isize,
    ) -> i32;
    fn RegQueryValueExW(
        hkey: isize,
        value_name: *const u16,
        reserved: *const u32,
        lp_type: *mut u32,
        lp_data: *mut u8,
        lpcb_data: *mut u32,
    ) -> i32;
    fn RegCloseKey(hkey: isize) -> i32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmGetColorizationColor(color: *mut u32, opaque_blend: *mut i32) -> i32;
    fn DwmSetWindowAttribute(window: isize, attribute: u32, value: *const u32, size: u32) -> i32;
    fn DwmExtendFrameIntoClientArea(window: isize, margins: *const Margins) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHAppBarMessage(dw_message: u32, p_data: *mut AppBarData) -> usize;
}

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(hmonitor: isize, dpi_type: u32, dpi_x: *mut u32, dpi_y: *mut u32) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SystemParametersInfoW(
        ui_action: u32,
        ui_param: u32,
        pv_param: *mut Rect,
        f_win_ini: u32,
    ) -> i32;
    fn MonitorFromPoint(pt: Point, dw_flags: u32) -> isize;
    fn GetMonitorInfoW(hmonitor: isize, lpmi: *mut MonitorInfo) -> i32;
    fn GetDpiForSystem() -> u32;
    fn ShowWindow(window: isize, cmd: i32) -> i32;
    fn SetPropW(window: isize, name: *const u16, data: isize) -> i32;
    fn IsWindowVisible(window: isize) -> i32;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn GetWindowRect(window: isize, rect: *mut Rect) -> i32;
}

/// Re-applied when the theme changes: dark or light title colours (they also pick the tone of
/// the acrylic material) and the system's own frame colour.
fn set_window_frame(window: &Window, dark: bool) {
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_COLOR_DEFAULT: u32 = 0xffff_ffff;
    let Some(hwnd) = window_hwnd(window) else { return };
    let dark = u32::from(dark);
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, size_of::<u32>() as u32);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &DWMWA_COLOR_DEFAULT, size_of::<u32>() as u32);
    }
}

/// Rounded corners and the Windows 11 acrylic material behind the whole window (a flyout
/// material, like the quick settings). Without it (older Windows) the window blurs what is
/// behind it; with transparency effects off in Windows, or without composition, it is solid.
fn setup_window_chrome(window: &mut Window) {
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
    const DWMWCP_ROUND: u32 = 2;
    const DWMSBT_TRANSIENTWINDOW: u32 = 3;

    let Some(hwnd) = window_hwnd(window) else { return };
    let dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
    set_window_frame(window, dark);
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND, size_of::<u32>() as u32);
    }
    let composited = std::env::var_os("GPUI_DISABLE_DIRECT_COMPOSITION").is_none();
    let mode = if !composited || !transparency_enabled() {
        Backdrop::Opaque
    } else {
        // The material shows through the parts of the window the panel leaves transparent.
        let margins = Margins { left: -1, right: -1, top: -1, bottom: -1 };
        let system = unsafe {
            DwmExtendFrameIntoClientArea(hwnd, &margins) >= 0
                && DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &DWMSBT_TRANSIENTWINDOW, size_of::<u32>() as u32) >= 0
        };
        if system {
            Backdrop::System
        } else {
            window.set_background_appearance(WindowBackgroundAppearance::Blurred);
            Backdrop::Blur
        }
    };
    *BACKDROP.lock().unwrap_or_else(|e| e.into_inner()) = mode;
}

#[repr(C)]
struct Margins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

fn parse_tray_rect() -> Option<Rect> {
    let raw = arg_value("--tray").or_else(|| std::env::var("GRANDHONOR_TRAY_RECT").ok())?;
    let mut parts = raw.split(',').filter_map(|s| s.trim().parse::<i32>().ok());
    let rect = Rect {
        left: parts.next()?,
        top: parts.next()?,
        right: parts.next()?,
        bottom: parts.next()?,
    };
    (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}

fn infer_taskbar_edge(mon: Rect, work: Rect) -> u32 {
    const ABE_LEFT: u32 = 0;
    const ABE_TOP: u32 = 1;
    const ABE_RIGHT: u32 = 2;
    const ABE_BOTTOM: u32 = 3;

    let gaps = [
        (work.top - mon.top, ABE_TOP),
        (mon.bottom - work.bottom, ABE_BOTTOM),
        (work.left - mon.left, ABE_LEFT),
        (mon.right - work.right, ABE_RIGHT),
    ];
    gaps.into_iter()
        .filter(|(g, _)| *g > 0)
        .max_by_key(|(g, _)| *g)
        .map_or(ABE_BOTTOM, |(_, edge)| edge)
}

fn compute_taskbar_flyout_bounds(cx: &App) -> Bounds<gpui::Pixels> {
    const ABM_GETTASKBARPOS: u32 = 5;
    const SPI_GETWORKAREA: u32 = 0x0030;
    const MONITOR_DEFAULTTOPRIMARY: u32 = 1;
    const MDT_EFFECTIVE_DPI: u32 = 0;
    const ABE_BOTTOM: u32 = 3;

    let tray_rect = parse_tray_rect();
    let anchor_pt = tray_rect.map_or(Point { x: 0, y: 0 }, |r| Point {
        x: (r.left + r.right) / 2,
        y: (r.top + r.bottom) / 2,
    });
    let hmon = unsafe { MonitorFromPoint(anchor_pt, MONITOR_DEFAULTTOPRIMARY) };

    let mut mi = MonitorInfo {
        cb_size: size_of::<MonitorInfo>() as u32,
        monitor: Rect::default(),
        work: Rect::default(),
        flags: 0,
    };
    let has_mon = hmon != 0 && unsafe { GetMonitorInfoW(hmon, &mut mi) } != 0;

    let mut fallback_work = Rect::default();
    let work = if has_mon {
        mi.work
    } else if unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut fallback_work, 0) } != 0 {
        fallback_work
    } else {
        Rect::default()
    };

    if work.right > work.left && work.bottom > work.top {
        let mut dpi_x = 0u32;
        let mut dpi_y = 0u32;
        let dpi = if hmon != 0
            && unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } == 0
            && dpi_x >= 96
        {
            dpi_x
        } else {
            unsafe { GetDpiForSystem() }
        };
        let scale = (dpi as f32 / 96.0).max(1.0);

        let left = work.left as f32 / scale;
        let top = work.top as f32 / scale;
        let right = work.right as f32 / scale;
        let bottom = work.bottom as f32 / scale;

        let mut abd = AppBarData {
            cb_size: size_of::<AppBarData>() as u32,
            ..Default::default()
        };
        let has_bar = unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) } != 0
            && abd.rc.right > abd.rc.left
            && abd.rc.bottom > abd.rc.top
            && (!has_mon || unsafe {
                MonitorFromPoint(Point {
                    x: (abd.rc.left + abd.rc.right) / 2,
                    y: (abd.rc.top + abd.rc.bottom) / 2,
                }, MONITOR_DEFAULTTOPRIMARY) == hmon
            });
        let edge = if has_bar {
            abd.edge
        } else if has_mon {
            infer_taskbar_edge(mi.monitor, mi.work)
        } else {
            ABE_BOTTOM
        };

        let placement = place_at_edge(
            WorkArea { left, top, right, bottom }, (FLYOUT_WIDTH, FLYOUT_HEIGHT),
            EDGE_MARGIN, TaskbarEdge::from_code(edge),
            Some(tray_rect.map_or((right, bottom), |r|
                ((r.left + r.right) as f32 / (2.0 * scale), (r.top + r.bottom) as f32 / (2.0 * scale)))),
        );
        return Bounds::new(point(px(placement.x), px(placement.y)), size(px(placement.width), px(placement.height)));
    }

    let fallback = size(px(FLYOUT_WIDTH), px(FLYOUT_HEIGHT));
    cx.primary_display().map_or_else(
        || Bounds::centered(None, fallback, cx),
        |display| {
            let bounds = display.bounds();
            let placement = place_at_edge(WorkArea {
                left: bounds.origin.x.into(), top: bounds.origin.y.into(),
                right: (bounds.origin.x + bounds.size.width).into(),
                bottom: (bounds.origin.y + bounds.size.height).into(),
            }, (FLYOUT_WIDTH, FLYOUT_HEIGHT), EDGE_MARGIN, TaskbarEdge::Bottom, None);
            Bounds::new(point(px(placement.x), px(placement.y)), size(px(placement.width), px(placement.height)))
        },
    )
}

/// Exits the panel when the GrandHonor host process ends, even if it crashed or was killed.
/// The thread sleeps in `WaitForSingleObject` and uses no CPU.
fn watch_host_process() {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const INFINITE: u32 = u32::MAX;
    let Some(pid) = host_pid()
    else {
        return;
    };
    let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
    if handle == 0 {
        std::process::exit(0);
    }
    let handle = handle as usize;
    let _ = std::thread::Builder::new()
        .name("host-watchdog".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            unsafe { WaitForSingleObject(handle as isize, INFINITE) };
            std::process::exit(0);
        });
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
    fn GetTickCount() -> u32;
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if let Some(origin) = first.as_deref().filter(|arg| browser_link::is_invocation(arg)) {
        browser_link::run(origin);
        return;
    }
    if first.as_deref().is_some_and(|arg| arg == "--open") {
        launcher::run();
        return;
    }
    if first.is_some_and(|arg| arg == "--shortcut-icon") {
        set_language_override(args.next().as_deref().and_then(std::ffi::OsStr::to_str).and_then(AppLanguage::from_code));
        shortcut_icon::run();
        return;
    }
    watch_host_process();
    let capture = host_pid().is_none()
        && std::env::var_os("GRANDHONOR_KEEP_OPEN").is_some();
    Application::new().run(move |cx: &mut App| {
        let bounds = compute_taskbar_flyout_bounds(cx);
        cx.on_window_closed(|cx| cx.quit()).detach();

        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: !capture,
                show: !capture,
                // The selected monitor's work area is the upper bound even at high DPI.
                window_min_size: None,
                titlebar: Some(TitlebarOptions {
                    title: Some("GrandHonor".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                kind: WindowKind::PopUp,
                is_resizable: false,
                is_minimizable: false,
                is_movable: true,
                window_background: WindowBackgroundAppearance::Opaque,
                app_id: Some("GrandHonor.Panel".into()),
                ..Default::default()
            },
            move |window, cx| {
                setup_window_chrome(window);
                if capture {
                    show_capture_window(window, bounds);
                } else {
                    window.activate_window();
                }
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    focus.focus(window);
                    // Like Windows flyouts, hide when the user clicks elsewhere. A short
                    // warm interval permits quick reopening before the process exits.
                    // GRANDHONOR_KEEP_OPEN=1 keeps it open (screenshots only).
                    cx.observe_window_activation(window, move |panel: &mut Panel, window, cx| {
                        if window.is_window_active() {
                            panel.was_active = true;
                            // Shown again by the host from the warm, hidden state: fresh data.
                            // The accent may have changed in Windows settings meanwhile.
                            refresh_accent();
                            cx.notify();
                            if panel.hidden {
                                setup_window_chrome(window);
                                panel.hidden = false;
                                panel.hide_timer = None;
                                panel.reveal = PanelReveal::begin(window);
                                panel.request(0, cx);
                                panel.start_telemetry(cx);
                            }
                        } else if panel.was_active && !capture && !panel.pinned {
                            let recent = panel.live_focus_until.is_some_and(|until| Instant::now() < until);
                            if keep_after_deactivation(panel.busy, panel.slider_active, recent, explicit_focus_exit(window)) {
                                panel.refocus_after_busy = true;
                                cx.notify();
                            } else {
                                panel.hide_warm(window, cx);
                            }
                        }
                    })
                    .detach();
                    cx.observe_window_appearance(window, |_, _, cx| cx.notify()).detach();
                    let mut panel = Panel {
                        snapshot: None,
                        path: Vec::new(),
                        busy: false,
                        polling: false,
                        pending_commands: VecDeque::new(),
                        notice: None,
                        pinned: false,
                        expanded_help: HashSet::new(),
                        request_watchdog: None,
                        telemetry_task: None,
                        hide_timer: None,
                        request_seq: 0,
                        host_slow: false,
                        refocus_after_busy: false,
                        busy_command: None,
                        disconnected: false,
                        was_active: false,
                        focus,
                        motion: Motion::default(),
                        generation: 0,
                        tab_from: None,
                        tab_generation: 0,
                        framed_dark: None,
                        slider_drag: None,
                        slider_sent: None,
                        slider_keys: Vec::new(),
                        slider_owner: None,
                        slider_live: false,
                        slider_last_preview: None,
                        slider_preview_timer: None,
                        live_focus_until: None,
                        slider_active: false,
                        slider_bounds: Default::default(),
                        scroll: HashMap::new(),
                        stable: Stabilizer::default(),
                        sensors_expanded: false,
                        hidden: false,
                        hide_generation: 0,
                        reveal: PanelReveal::begin(window),
                    };
                    panel.request(0, cx);
                    panel.start_telemetry(cx);
                    panel
                })
            },
        );
        if result.is_err() {
            cx.quit();
        }
    });
}

fn show_capture_window(window: &Window, bounds: Bounds<gpui::Pixels>) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos,
    };

    if let Some(hwnd) = window_hwnd(window) {
        let scale = window.scale_factor();
        let pixels = |dimension| (f32::from(dimension) * scale).round() as i32;
        unsafe {
            let _ = SetWindowPos(
                HWND(hwnd as *mut _), None, pixels(bounds.origin.x), pixels(bounds.origin.y),
                pixels(bounds.size.width), pixels(bounds.size.height), SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_slider_queue_keeps_final_commit_between_distinct_drags() {
        let mut queue = VecDeque::new();
        let owner = "white".to_string();
        queue_slider_stop(&mut queue, "80".into(), owner.clone(), Some(SliderPhase::Preview));
        queue_slider_stop(&mut queue, "120".into(), owner.clone(), Some(SliderPhase::Preview));
        assert_eq!(queue.len(), 1);
        queue_slider_stop(&mut queue, "120".into(), owner.clone(), Some(SliderPhase::Commit));
        assert_eq!(queue.front(), Some(&Pending::Stop { key: "120".into(), slider: owner.clone(), phase: Some(SliderPhase::Commit) }));
        queue_slider_stop(&mut queue, "200".into(), owner.clone(), Some(SliderPhase::Preview));
        assert_eq!(queue.len(), 2);
        queue.push_back(Pending::Command { key: "another-action".into() });
        queue_slider_stop(&mut queue, "240".into(), owner, Some(SliderPhase::Preview));
        assert_eq!(queue.len(), 4); // no coalescing across an unrelated action
    }

    #[test]
    fn display_activation_churn_is_guarded_without_capturing_an_explicit_exit() {
        assert!(keep_after_deactivation(false, true, false, false));
        assert!(keep_after_deactivation(false, false, true, false));
        assert!(keep_after_deactivation(true, false, false, false));
        assert!(!keep_after_deactivation(false, false, false, false));
        assert!(!keep_after_deactivation(false, true, true, true));
        assert!(!keep_after_deactivation(true, false, true, true));
    }

    #[test]
    fn live_preview_throttle_has_a_fixed_bound_and_never_delays_release() {
        assert_eq!(live_preview_delay(Some(SliderPhase::Preview), None), None);
        assert_eq!(live_preview_delay(Some(SliderPhase::Preview), Some(Duration::ZERO)), Some(LIVE_UPDATE_INTERVAL));
        assert_eq!(live_preview_delay(Some(SliderPhase::Preview), Some(Duration::from_millis(49))), Some(Duration::from_millis(1)));
        assert_eq!(live_preview_delay(Some(SliderPhase::Preview), Some(LIVE_UPDATE_INTERVAL)), None);
        assert_eq!(live_preview_delay(Some(SliderPhase::Preview), Some(Duration::from_secs(1))), None);
        assert_eq!(live_preview_delay(Some(SliderPhase::Commit), Some(Duration::ZERO)), None);
    }

    fn item(text: &str, children: Option<Vec<ControlItem>>) -> ControlItem {
        ControlItem { key: String::new(), text: text.into(), help: None, badge: None, command: None, selected: false, children, kind: None, disabled: false }
    }

    #[test]
    fn accent_palette_gives_the_windows_control_shades() {
        // Windows default blue: Light3, Light2, Light1, accent, Dark1, Dark2, Dark3, spare.
        let mut bytes = Vec::new();
        for rgb in [0x99ebff, 0x60cdff, 0x00b7ff, 0x0078d4, 0x005fb8, 0x004a99, 0x003e80, 0x888888u32] {
            bytes.extend_from_slice(&[(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 0]);
        }
        let shades = parse_accent_palette(&bytes).unwrap();
        assert_eq!(shades, AccentShades { on_dark: 0x60cdff, on_light: 0x005fb8 });
        assert!(parse_accent_palette(&bytes[..16]).is_none());
    }

    #[test]
    fn long_help_keeps_its_first_phrase() {
        assert_eq!(super::short_help("Short help").as_deref(), Some("Short help"));
        let long = "Video up to 480p: removes blocks, jaggies and banding. Starts in 15–30 s and needs the charger to stay plugged in";
        assert_eq!(super::short_help(long).as_deref(), Some("Video up to 480p"));
        let unbroken = "x".repeat(90);
        assert_eq!(super::short_help(&unbroken), None);
    }

    #[test]
    fn a_disabled_action_stays_a_row() {
        let mut action = item("Install in Google Chrome", None);
        action.kind = Some("card".into());
        action.disabled = true;
        assert!(matches!(row_role(&action), Role::Row));
        assert!(matches!(row_role(&item("Installing", None)), Role::Header));
    }

    #[test]
    fn pages_inside_rows_and_after_same_named_headings_are_found() {
        let hour = item("From", Some(vec![item("23:00", None)]));
        let row = item("", Some(vec![hour, item("To", Some(vec![item("07:00", None)]))]));
        let heading = item("Plugged in", None);
        let page = item("Plugged in", Some(vec![item("Mode", None)]));
        let mut tab = vec![heading, row, page];
        assign_control_keys(&mut tab);
        let from_key = &tab[1].children.as_ref().unwrap()[0].key;
        // A page inside a text-less two-column row (night hours, backlight schedule).
        assert_eq!(find_page(&tab, from_key).and_then(|p| p.children.as_ref()).map(Vec::len), Some(1));
        // The preset page wins over the processor profile heading with the same text.
        let found = find_page(&tab, &tab[2].key).unwrap();
        assert_eq!(found.children.as_ref().unwrap()[0].text, "Mode");
        assert!(find_page(&tab, "Missing").is_none());
    }

    #[test]
    fn slider_stops_round_to_the_nearest() {
        assert_eq!(slider_stop(0.0, 10), 0);
        assert_eq!(slider_stop(1.0, 10), 9);
        assert_eq!(slider_stop(0.5, 10), 5);
        assert_eq!(slider_stop(0.05, 10), 0);
        assert_eq!(slider_stop(0.06, 10), 1);
        let b = Bounds::new(point(px(10.), px(0.)), size(px(100.), px(20.)));
        assert_eq!(slider_fraction(px(60.), b), 0.5);
        assert_eq!(slider_fraction(px(0.), b), 0.0);
        assert_eq!(slider_fraction(px(500.), b), 1.0);
    }

    #[test]
    fn hold_ignores_jitter_but_follows_real_changes() {
        let mut h = Hold::default();
        assert_eq!(h.update(Some(45.0), 2.0), Some(45.0));
        // ±1 noise is not shown...
        assert_eq!(h.update(Some(46.0), 2.0), Some(45.0));
        assert_eq!(h.update(Some(45.0), 2.0), Some(45.0));
        assert_eq!(h.update(Some(44.0), 2.0), Some(45.0));
        // ...a step of 2 is shown at once...
        assert_eq!(h.update(Some(48.0), 2.0), Some(48.0));
        // ...and a small change that lasts 1.5 s is accepted.
        assert_eq!(h.update(Some(49.0), 2.0), Some(48.0));
        assert_eq!(h.update(Some(49.0), 2.0), Some(48.0));
        assert_eq!(h.update(Some(49.0), 2.0), Some(49.0));
        // A missing reading is never replaced by the old value.
        assert_eq!(h.update(None, 2.0), None);
    }

    #[test]
    fn stopped_fans_show_zero_at_once() {
        let mut s = Stabilizer::default();
        let mut t = TelemetrySummary { fan1_rpm: Some(2276), ..Default::default() };
        assert_eq!(s.apply(t.clone()).fan1_rpm, Some(2280));
        t.fan1_rpm = Some(2291);
        assert_eq!(s.apply(t.clone()).fan1_rpm, Some(2280));
        t.fan1_rpm = Some(0);
        assert_eq!(s.apply(t).fan1_rpm, Some(0));
    }

    #[test]
    fn watts_follow_current_samples_without_wrong_direction_or_a_history_tail() {
        let mut stable = Stabilizer::default();
        for (battery, on_ac, package) in [
            (Some(50.0), Some(true), Some(4.2)),
            (Some(-8.0), Some(false), Some(20.0)),
            (Some(0.0), Some(true), Some(0.0)),
            (None, None, None),
            (Some(18.5), Some(true), Some(6.8)),
        ] {
            let input = TelemetrySummary { power_watts: battery, ac_online: on_ac,
                cpu_watts: package, cores_watts: package, gpu_watts: package, dram_watts: package,
                ..Default::default() };
            let shown = stable.apply(input);
            assert_eq!(shown.power_watts, battery);
            assert_eq!(shown.ac_online, on_ac);
            assert_eq!(shown.cpu_watts, package);
            assert_eq!(shown.cores_watts, package);
            assert_eq!(shown.gpu_watts, package);
            assert_eq!(shown.dram_watts, package);
        }
    }
}
