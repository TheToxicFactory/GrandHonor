#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod browser_link;
mod launcher;
mod appearance_events;
mod shortcut_icon;
mod settings_cards;
#[cfg(feature = "winui")]
mod native;

use gpui::{
    Animation, AnimationExt, AnyElement, App, Application, Bounds, Context, Div, ElementId,
    FocusHandle, Font, FontFallbacks, FontFeatures, FontStyle, FontWeight,
    IntoElement, KeyDownEvent, SharedString, Stateful, Styled, TitlebarOptions, Window, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, relative, rgb, rgba, size,
};
use grandhonor_core::framing::{MAX_PANEL_RESPONSE_BYTES, read_bounded_line};
use grandhonor_core::locale::{AppLanguage, set_language_override, t};
use grandhonor_core::protocol::{
    ControlItem, PANEL_TELEMETRY_COMMAND, PANEL_TELEMETRY_INTERVAL_MS, PanelState,
    SensorColor, TelemetrySummary, TrayMetric, now_dotnet_ticks,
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
use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const FLYOUT_WIDTH: f32 = 820.0;
const FLYOUT_HEIGHT: f32 = 608.0;
const EDGE_MARGIN: f32 = 12.0;
const INITIAL_SNAPSHOT_WAIT: Duration = Duration::from_millis(900);
const INITIAL_POWER_POLICY_WAIT: Duration = Duration::from_millis(120);
const NAV_SLIDE_DURATION: Duration = Duration::from_millis(240);
static ANIMATE_CONTROLS: AtomicBool = AtomicBool::new(true);

trait SystemMotion: IntoElement + Sized + 'static {
    fn with_system_motion(
        self, id: impl Into<ElementId>, animation: Animation,
        animator: impl Fn(Self, f32) -> Self + 'static,
    ) -> AnyElement {
        if ANIMATE_CONTROLS.load(Ordering::Relaxed) {
            self.with_animation(id, animation, animator).into_any_element()
        } else {
            animator(self, 1.0).into_any_element()
        }
    }
}
impl<E: IntoElement + 'static> SystemMotion for E {}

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

/// A steady display of the estimated CPU clock. Never used for power flow or watt readings:
/// averaging them kept "charging +29.7 W" on screen after the battery began to discharge.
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
            // Clock estimates are intentionally eased between 0.5 s samples.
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
    /// Keep the freshness timestamp current even when no visible reading changes.
    fn update_readings(&mut self, current: &mut TelemetrySummary, incoming: TelemetrySummary) -> bool {
        if incoming.sampled_ticks < current.sampled_ticks {
            return false;
        }
        let next = self.apply(incoming);
        current.sampled_ticks = next.sampled_ticks;
        if *current == next {
            return false;
        }
        *current = next;
        true
    }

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
        // Every power reading is the current sample: mixing past and present values can show
        // charging after the charger is unplugged. Rounding happens only when text is built.
        // Clock: eased, held within 50 MHz, shown in steps of 10 MHz.
        t.cpu_mhz = self.cpu_mhz.update(t.cpu_mhz.map(f64::from), 50.0).map(|v| ((v / 10.0).round() * 10.0) as u32);
        t
    }
}

/// The panel's own remembered position, in the file the WinUI renderer writes as well.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct SavedState {
    #[serde(default)]
    tab: String,
    #[serde(default)]
    path: Vec<SavedCrumb>,
    #[serde(default)]
    offsets: HashMap<String, f32>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedCrumb {
    text: String,
    kind: String,
}

/// Where the panel keeps its position, or `None` when it must not touch the file. A panel the
/// host had to start elevated (no usable user token) neither reads nor writes it: plain file calls
/// follow links, and an elevated write into a user-writable folder is what `safe_fs` exists to
/// prevent. The folder comes from Windows, not from the inherited environment.
fn state_file() -> Option<std::path::PathBuf> {
    if !shortcut_icon::unelevated() {
        return None;
    }
    let dir = shortcut_icon::folder(&windows::Win32::UI::Shell::FOLDERID_LocalAppData).ok()?;
    Some(dir.join("GrandHonor").join("panel-state.json"))
}

struct Panel {
    telemetry_timer: Option<gpui::Task<()>>,
    snapshot: Option<PanelState>,
    path: Vec<String>,
    busy: bool,
    polling: bool,
    /// A follow-up request for a running host job is scheduled (one chain per panel).
    job_poll: bool,
    snapshot_dirty: bool,
    pending_command: Option<Pending>,
    /// Bumped by every request; the slow-host timer compares it.
    request_seq: u64,
    /// No answer within the time limit: a banner says the host is slow.
    host_slow: bool,
    /// Let an outstanding host action finish before dismissing an inactive panel.
    dismiss_after_busy: bool,
    /// The command whose control shows the busy state (only that one dims).
    busy_command: Option<u32>,
    disconnected: bool,
    was_active: bool,
    monitor_foreground: bool,
    focus: FocusHandle,
    keyboard_navigation: bool,
    /// Switches and choices that changed with the last snapshot (they animate once).
    motion: Motion,
    generation: u64,
    nav_slide: Option<NavSlide>,
    stable: Stabilizer,
    /// The Power tab shows every sensor row, not only the main ones.
    sensors_expanded: bool,
    sensor_options: Option<SensorPopup>,
    /// Native bounds animation with a full-size, stable layout.
    reveal: Option<PanelReveal>,
    first_show: Option<gpui::Subscription>,
    /// Position (0–1) of the slider knob while it is dragged, and the stop last sent.
    slider_drag: Option<f32>,
    slider_sent: Option<u32>,
    /// True while the pointer holds the knob; afterwards `slider_drag` keeps the released
    /// stop until the host's next snapshot shows it, so the knob does not jump back.
    slider_active: bool,
    /// Track bounds from the last paint.
    slider_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<gpui::Pixels>>>>,
    popup: Option<settings_cards::Popup>,
    /// Scroll position of every page, so "Back" returns to where you were.
    scroll: HashMap<String, gpui::ScrollHandle>,
    /// Frame of the loading ring, and whether its timer runs.
    spinner_frame: usize,
    spinner_running: bool,
    /// The saved position was already applied to this session.
    restored: bool,
    /// Saved scroll positions waiting for their page to be laid out.
    pending_scroll: HashMap<String, f32>,
}

/// A command waiting for the host to be free.
#[derive(Clone, Debug, PartialEq)]
enum Pending {
    /// A control's command from the snapshot of this generation (ids change between snapshots,
    /// so it is dropped when a newer snapshot arrived first).
    Command { id: u32, generation: u64 },
    /// A slider stop, resolved against the newest snapshot when it is sent.
    Stop { stop: usize, page: Vec<String>, card: Option<String> },
}

struct NavSlide {
    from: f32,
    to: f32,
    start: Instant,
}

impl NavSlide {
    fn position(&self) -> Option<f32> {
        let progress = self.start.elapsed().as_secs_f32() / NAV_SLIDE_DURATION.as_secs_f32();
        (progress < 1.).then(|| self.from + (self.to - self.from) * fluent_ease_out(progress))
    }
}

const PANEL_EXPAND: Duration = Duration::from_millis(260);
const PANEL_CONTENT_IN: Duration = Duration::from_millis(110);
const PANEL_CONTENT_OUT: Duration = Duration::from_millis(55);
const PANEL_COLLAPSE: Duration = Duration::from_millis(165);

#[derive(Clone, Copy)]
struct RevealFrame {
    extent: f32,
    content: f32,
}

impl RevealFrame {
    const HIDDEN: Self = Self { extent: 0.0, content: 0.0 };
    const OPEN: Self = Self { extent: 1.0, content: 1.0 };

    fn fade_out(self) -> Duration {
        PANEL_CONTENT_OUT.mul_f32(self.content)
    }

    fn closing_duration(self) -> Duration {
        self.fade_out() + PANEL_COLLAPSE.mul_f32(self.extent)
    }
}

/// DWM moves the material and shadow. GPUI fades content at its final pixel coordinates.
struct PanelReveal {
    hwnd: windows::Win32::Foundation::HWND,
    full: windows::Win32::Foundation::RECT,
    current: windows::Win32::Foundation::RECT,
    anchor: (i32, i32),
    scale: f32,
    start: Instant,
    closing_from: Option<RevealFrame>,
    applied: RevealFrame,
}

impl PanelReveal {
    fn begin(window: &Window) -> Option<Self> {
        use windows::Win32::Foundation::{HWND, RECT};
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
        let hwnd = HWND(window_hwnd(window)? as *mut _);
        if !appearance_events::observes_window(hwnd) { return None; }
        let mut motion = 0i32;
        let mut rect = RECT::default();
        unsafe {
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut motion).cast()), Default::default()).ok()?;
            GetWindowRect(hwnd, &mut rect).ok()?;
        }
        if motion == 0 { return None; }
        let size = (rect.right - rect.left, rect.bottom - rect.top);
        if size.0 <= 0 || size.1 <= 0 { return None; }
        let anchor = parse_tray_rect().map_or(size, |tray| (
            tray.left.midpoint(tray.right).saturating_sub(rect.left).clamp(0, size.0),
            tray.top.midpoint(tray.bottom).saturating_sub(rect.top).clamp(0, size.1),
        ));
        Some(Self { hwnd, full: rect, current: rect, anchor, scale: window.scale_factor(),
            start: Instant::now(), closing_from: None, applied: RevealFrame::OPEN })
    }

    fn next_frame(&self) -> RevealFrame {
        let elapsed = self.start.elapsed();
        let fraction = |elapsed: Duration, duration: Duration| {
            if elapsed >= duration { 1.0 } else { elapsed.as_secs_f32() / duration.as_secs_f32() }
        };
        match self.closing_from {
            Some(from) => {
                let fade = from.fade_out();
                let content = from.content * (1.0 - fraction(elapsed, fade));
                // Queue a frame without glyphs before resizing. DWM can move the HWND before
                // GPUI's next swap-chain frame becomes visible.
                let extent = if self.applied.content > 0.0 {
                    from.extent
                } else {
                    (from.extent - elapsed.saturating_sub(fade).as_secs_f32()
                        / PANEL_COLLAPSE.as_secs_f32()).max(0.0)
                };
                RevealFrame { extent, content }
            }
            None => RevealFrame {
                extent: fraction(elapsed, PANEL_EXPAND),
                content: if self.applied.extent < 1.0 {
                    0.0
                } else {
                    fluent_ease_out(fraction(elapsed.saturating_sub(PANEL_EXPAND), PANEL_CONTENT_IN))
                },
            },
        }
    }

    fn position(&mut self, frame: RevealFrame) -> bool {
        use windows::Win32::Foundation::RECT;
        let t = frame.extent;
        let expand = |span: i32, seed: f32, progress: f32| {
            let seed = (seed * self.scale).min(span as f32);
            (span as f32 - (span as f32 - seed) * (1.0 - progress).powi(3)).round() as i32
        };
        let (w, h) = (self.full.right - self.full.left, self.full.bottom - self.full.top);
        let width = expand(w, 44.0, t);
        let height = expand(h, 20.0, ((t - 0.08) / 0.92).max(0.0));
        let left = self.full.left + (self.anchor.0 - width / 2).clamp(0, w - width);
        let top = self.full.top + (self.anchor.1 - height / 2).clamp(0, h - height);
        let rect = RECT { left, top, right: left + width, bottom: top + height };
        if rect != self.current && !appearance_events::position_reveal(self.hwnd, rect) { return false; }
        self.current = rect;
        self.applied = frame;
        true
    }
}

impl Panel {
    fn show_initial_frame(&mut self, window: &mut Window, cx: &mut Context<Self>, capture: bool) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_SHOWNOACTIVATE, SetForegroundWindow, ShowWindow};
        let Some(_observer) = self.first_show.take() else { return };
        let Some(raw) = window_hwnd(window) else { return };
        // A hidden HWND gets no animation frames. Size it to the seed before the first show.
        self.reveal = if ANIMATE_CONTROLS.load(Ordering::Relaxed) {
            PanelReveal::begin(window).and_then(|mut reveal| {
                reveal.position(RevealFrame::HIDDEN).then_some(reveal)
            })
        } else {
            None
        };
        apply_window_backdrop(window);
        let hwnd = HWND(raw as *mut _);
        let show = || unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            if !capture { let _ = SetForegroundWindow(hwnd); }
        };
        if self.reveal.is_some() {
            appearance_events::keep_full_viewport(hwnd, show);
        } else {
            show();
        }
        if self.monitor_foreground {
            let timer = cx.background_executor().clone();
            cx.spawn_in(window, async move |panel, cx| {
                // Foreground activation can be delivered asynchronously by Windows.
                timer.timer(Duration::from_millis(125)).await;
                let _ = panel.update_in(cx, |panel, window, cx| {
                    if unsafe { GetForegroundWindow().0 as isize } == raw {
                        panel.was_active = true;
                    } else if panel.busy {
                        panel.dismiss_after_busy = true;
                    } else {
                        panel.begin_dismissal(window, cx);
                    }
                });
            }).detach();
        }
        cx.notify();
    }

    fn begin_dismissal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reveal.as_ref().is_some_and(|reveal| reveal.closing_from.is_some()) {
            return;
        }
        self.save_state();
        // The tray must queue a new activation until this closing HWND is gone.
        flag_window(window, windows::core::w!("GrandHonor.Panel.Closing"));
        if self.first_show.is_some() || !ANIMATE_CONTROLS.load(Ordering::Relaxed) {
            window.remove_window();
            return;
        }
        let from = self.reveal.as_ref().map_or(RevealFrame::OPEN, |reveal| reveal.applied);
        if self.reveal.is_none() {
            self.reveal = PanelReveal::begin(window);
        }
        if let Some(reveal) = &mut self.reveal {
            reveal.closing_from = Some(from);
            reveal.start = std::time::Instant::now();
            let timer = cx.background_executor().clone();
            let deadline = from.closing_duration() + Duration::from_millis(32);
            cx.spawn_in(window, async move |panel, cx| {
                timer.timer(deadline).await;
                let _ = panel.update_in(cx, |_, window, _| window.remove_window());
            }).detach();
            cx.notify();
        } else {
            window.remove_window();
        }
    }

    /// The remembered position, kept by the panel itself so a restored session needs no
    /// new exchange with the host.
    fn save_state(&self) {
        let Some(snapshot) = self.snapshot.as_ref().filter(|state| state.restore_state) else {
            return;
        };
        let Some(file) = state_file() else {
            return;
        };
        let Some(tab) = self.path.first().and_then(|name| snapshot.items.iter().find(|item| &item.text == name)) else {
            return;
        };
        let mut crumbs = Vec::new();
        let mut items: &[ControlItem] = tab.children.as_deref().unwrap_or(&[]);
        for name in self.path.iter().skip(1) {
            let Some(item) = items.iter().find(|item| &item.text == name) else {
                break;
            };
            crumbs.push(SavedCrumb {
                text: item.text.clone(),
                kind: item.kind.clone().unwrap_or_default(),
            });
            items = item.children.as_deref().unwrap_or(&[]);
        }
        let page = self.path.join("/");
        let mut offsets = HashMap::new();
        if let Some(handle) = self.scroll.get(&page) {
            // The WinUI renderer keys pages by the tab kind and the names below it.
            offsets.insert(format!("{}/{page}", tab.kind.clone().unwrap_or_default()), f32::from(handle.offset().y));
        }
        let state = SavedState {
            tab: tab.kind.clone().unwrap_or_default(),
            path: crumbs,
            offsets,
        };
        let Ok(text) = serde_json::to_string(&state) else {
            return;
        };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Written beside the target and renamed, so a crash never leaves half a position.
        let pending = file.with_extension("json.tmp");
        if std::fs::write(&pending, text).is_ok() {
            let _ = std::fs::rename(&pending, &file);
        }
    }

    /// Applies the saved position to the first snapshot of a session; names that no longer
    /// exist are dropped, so a renamed card falls back instead of failing.
    fn restore_state(&mut self, snapshot: &PanelState) {
        if self.restored || !snapshot.restore_state {
            return;
        }
        self.restored = true;
        // A tab the host asked for explicitly wins over the remembered one.
        if arg_value("--open-tab").is_some() || std::env::var("GRANDHONOR_OPEN_TAB").is_ok() {
            return;
        }
        let Some(file) = state_file() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(file) else {
            return;
        };
        if text.len() > 64 * 1024 {
            return;
        }
        let Ok(saved) = serde_json::from_str::<SavedState>(&text) else {
            return;
        };
        let Some(tab) = snapshot.items.iter().find(|item| item.kind.as_deref() == Some(saved.tab.as_str())) else {
            return;
        };
        let mut path = vec![tab.text.clone()];
        let mut items: &[ControlItem] = tab.children.as_deref().unwrap_or(&[]);
        for crumb in &saved.path {
            let Some(item) = items
                .iter()
                .find(|item| item.text == crumb.text && item.kind.as_deref() == Some(crumb.kind.as_str()))
            else {
                break;
            };
            path.push(item.text.clone());
            items = item.children.as_deref().unwrap_or(&[]);
        }
        self.path = path;
        // This renderer keys pages by their names alone.
        self.pending_scroll = saved
            .offsets
            .into_iter()
            .filter_map(|(key, offset)| key.split_once('/').map(|(_, names)| (names.to_owned(), offset)))
            .collect();
    }

    /// Advances the loading ring while the host works and stops it as soon as nothing does.
    fn sync_spinner(&mut self, cx: &mut Context<Self>) {
        let wanted = self.busy || self.snapshot.as_ref().is_some_and(|state| state.job_running);
        if wanted == self.spinner_running {
            return;
        }
        self.spinner_running = wanted;
        if !wanted {
            return;
        }
        let timer = cx.background_executor().clone();
        cx.spawn(async move |panel, cx| {
            loop {
                timer.timer(Duration::from_millis(90)).await;
                let keep = panel.update(cx, |panel, cx| {
                    let wanted = panel.busy || panel.snapshot.as_ref().is_some_and(|state| state.job_running);
                    if wanted {
                        panel.spinner_frame = panel.spinner_frame.wrapping_add(1);
                        cx.notify();
                    }
                    wanted
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
            let _ = panel.update(cx, |panel, _| panel.spinner_running = false);
        })
        .detach();
    }

    fn select_tab(&mut self, name: &str, cx: &mut Context<Self>) {
        self.popup = None;
        self.sensor_options = None;
        if self.path.len() != 1 || self.path.first().map(String::as_str) != Some(name) {
            self.nav_slide = self.snapshot.as_ref().and_then(|state| {
                let rail = |tab: &ControlItem| tab.kind.as_deref() != Some("settings");
                let from = state.items.iter().position(|tab| rail(tab) && self.path.first() == Some(&tab.text))?;
                let to = state.items.iter().position(|tab| rail(tab) && tab.text == name)?;
                if from == to || !ANIMATE_CONTROLS.load(Ordering::Relaxed) {
                    return None;
                }
                let from = self.nav_slide.as_ref().and_then(NavSlide::position).unwrap_or(from as f32);
                Some(NavSlide { from, to: to as f32, start: Instant::now() })
            });
            self.path = vec![name.to_owned()];
        }
        cx.notify();
    }

    fn sync_telemetry_timer(&mut self, window: &Window, cx: &mut Context<Self>) {
        let show_readings = !self.disconnected && self.snapshot.is_some();
        if !show_readings {
            self.telemetry_timer = None;
            return;
        }
        if self.telemetry_timer.is_some() {
            return;
        }
        let timer = cx.background_executor().clone();
        self.telemetry_timer = Some(cx.spawn_in(window, async move |panel, cx| {
            let mut interval = PANEL_TELEMETRY_INTERVAL_MS;
            loop {
                timer.timer(Duration::from_millis(interval)).await;
                let next = panel.update_in(cx, |panel, window, cx| {
                    if panel.monitor_foreground && panel.first_show.is_none() && !panel.busy
                        && !is_foreground_window(window) {
                        panel.begin_dismissal(window, cx);
                        return None;
                    }
                    if panel.disconnected { return None; }
                    panel.request(PANEL_TELEMETRY_COMMAND, cx);
                    if panel.snapshot.as_ref().and_then(|state| state.telemetry.sampled_ticks)
                        .is_some_and(|time| !recent_sample(time)) {
                        cx.notify();
                    }
                    // When only the footer is visible, one sample per second is sufficient.
                    let detailed = panel.selected().and_then(|item| item.kind.as_deref()) == Some("battery");
                    Some(if detailed { PANEL_TELEMETRY_INTERVAL_MS } else { 1000 })
                });
                let Ok(Some(next)) = next else { break };
                interval = next;
            }
        }));
    }

    /// The pointer is at `x` while it holds the slider: move the knob there and apply the stop
    /// under it when that stop changes.
    fn slider_move(&mut self, x: gpui::Pixels, cx: &mut Context<Self>) {
        let Some(bounds) = self.slider_bounds.get() else { return };
        let fraction = slider_fraction(x, bounds);
        if self.slider_drag != Some(fraction) {
            self.slider_drag = Some(fraction);
            self.slider_apply(fraction, cx);
            cx.notify();
        }
    }

    fn slider_apply(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let count = self.slider_stops().len();
        let stop = slider_stop(fraction, count);
        if self.slider_sent != Some(stop as u32) {
            self.slider_sent = Some(stop as u32);
            self.request_stop(stop, cx);
        }
    }

    /// Sends a slider stop now, or queues it (newest wins) while the host is busy; the stop is
    /// looked up in the newest snapshot when it is sent.
    fn request_stop(&mut self, stop: usize, cx: &mut Context<Self>) {
        if self.busy || self.polling {
            self.pending_command = Some(Pending::Stop {
                stop,
                page: self.path.clone(),
                card: self.popup.as_ref().and_then(settings_cards::Popup::slider_card).map(str::to_string),
            });
        } else if let Some(command) = self.slider_stops().get(stop).and_then(|item| item.command) {
            self.request(command, cx);
        }
    }

    /// The pointer let go: the knob settles on the nearest stop and keeps it until the host's
    /// next snapshot shows that stop (no jump back).
    fn slider_finish(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.slider_active) {
            return;
        }
        if let Some(fraction) = self.slider_drag {
            let count = self.slider_stops().len();
            self.slider_drag = (count >= 2).then(|| slider_stop(fraction, count) as f32 / (count - 1) as f32);
            if self.slider_drag.is_some() {
                self.slider_apply(fraction, cx);
            }
        }
        self.slider_sent = None;
        if !self.busy && !self.polling && self.pending_command.is_none() {
            self.slider_drag = None;
        }
        cx.notify();
    }

    fn invalidate_snapshot(&mut self, cx: &mut Context<Self>) {
        self.snapshot_dirty = self.busy || self.polling;
        if !self.snapshot_dirty { self.request(0, cx); }
    }

    fn request(&mut self, command: u32, cx: &mut Context<Self>) {
        if self.busy || self.disconnected {
            return;
        }
        let telemetry_only = command == PANEL_TELEMETRY_COMMAND;
        if self.polling {
            if !telemetry_only {
                self.pending_command.get_or_insert(Pending::Command { id: command, generation: self.generation });
            }
            return;
        }
        self.polling = telemetry_only;
        self.busy = !telemetry_only;
        if self.busy {
            self.busy_command = Some(command);
            // Quick commands never show a busy state; a slow one does after 250 ms.
            let timer = cx.background_executor().clone();
            cx.spawn(async move |panel, cx| {
                timer.timer(Duration::from_millis(250)).await;
                let _ = panel.update(cx, |panel, cx| {
                    if panel.busy {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        // No answer in time: say so (the answer may still come).
        self.request_seq += 1;
        let seq = self.request_seq;
        let limit = if telemetry_only { 4 } else { 10 };
        let timer = cx.background_executor().clone();
        cx.spawn(async move |panel, cx| {
            timer.timer(Duration::from_secs(limit)).await;
            let _ = panel.update(cx, |panel, cx| {
                if panel.request_seq == seq && (panel.busy || panel.polling) {
                    panel.host_slow = true;
                    cx.notify();
                }
            });
        })
        .detach();

        if telemetry_only {
            Self::request_reply(command, Self::receive_telemetry, cx);
        } else {
            Self::request_reply(command, Self::receive_snapshot, cx);
        }
    }

    // Each task carries only its own reply type. Frequent sensor polls need
    // neither space for a full panel snapshot nor a separate boxed allocation.
    fn request_reply<T: DeserializeOwned + Send + 'static>(
        command: u32,
        receive: fn(&mut Self, T, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        let req = cx.background_executor().spawn(async move { exchange::<T>(command) });
        cx.spawn(async move |panel, cx| {
            let result = req.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.busy = false;
                panel.polling = false;
                panel.host_slow = false;
                match result {
                    Ok(reply) => receive(panel, reply, cx),
                    Err(_) => {
                        panel.disconnected = true;
                        panel.finish_request(cx);
                    }
                }
            });
        })
        .detach();
    }

    fn receive_snapshot(&mut self, mut snapshot: PanelState, cx: &mut Context<Self>) {
        if !self.slider_active && self.pending_command.is_none() {
            self.slider_drag = None;
        }
        // A language switch renames every tab: keep the open one by its kind.
        let open_kind = self.tab_kind();
        set_language_override(
            snapshot.language.as_deref().and_then(AppLanguage::from_code),
        );
        self.motion = self
            .snapshot
            .as_ref()
            .map(|old| Motion::between(&old.items, &snapshot.items))
            .unwrap_or_default();
        self.generation += 1;
        match self.snapshot.as_ref().map(|old| old.telemetry.clone()) {
            Some(old) if old.sampled_ticks >= snapshot.telemetry.sampled_ticks => {
                snapshot.telemetry = TelemetrySummary {
                    // Settings shown in the grid (limit, profile) follow the snapshot.
                    charge_label: snapshot.telemetry.charge_label.clone(),
                    mode_label: snapshot.telemetry.mode_label.clone(),
                    performance_active: snapshot.telemetry.performance_active,
                    hunter_active: snapshot.telemetry.hunter_active,
                    ..old
                };
            }
            _ => snapshot.telemetry = self.stable.apply(snapshot.telemetry),
        }
        let job = snapshot.job_running;
        self.restore_state(&snapshot);
        self.snapshot = Some(snapshot);
        if job && !self.job_poll {
            self.job_poll = true;
            let timer = cx.background_executor().clone();
            cx.spawn(async move |panel, cx| {
                // Ask again in a second; if a sensor poll or a command is in
                // flight just then, wait another 250 ms instead of giving up
                // (that answer would not carry the job's end).
                timer.timer(Duration::from_secs(1)).await;
                for _ in 0..40 {
                    let sent = panel.update(cx, |panel, cx| {
                        if !panel.busy && !panel.polling {
                            // The answer starts the next link if the job still runs.
                            panel.job_poll = false;
                            panel.request(0, cx);
                            true
                        } else {
                            false
                        }
                    });
                    if !matches!(sent, Ok(false)) {
                        break;
                    }
                    timer.timer(Duration::from_millis(250)).await;
                }
                let _ = panel.update(cx, |panel, _| panel.job_poll = false);
            })
            .detach();
        }
        let renamed = self.selected().is_none();
        while !self.path.is_empty() && self.selected().is_none() {
            self.path.pop();
        }
        if renamed
            && self.path.is_empty()
            && let Some(tab) = self.snapshot.as_ref().and_then(|s| {
                s.items.iter().find(|item| item.kind == open_kind && open_kind.is_some())
            })
        {
            self.path.push(tab.text.clone());
        }
        if self.path.is_empty()
            && let Some(first) = self.snapshot.as_ref().and_then(|s| {
                let wanted = arg_value("--open-tab")
                    .or_else(|| std::env::var("GRANDHONOR_OPEN_TAB").ok());
                s.items
                    .iter()
                    .find(|item| item.kind.is_some() && item.kind == wanted)
                    .or_else(|| s.items.first())
            })
        {
            self.path.push(first.text.clone());
        }
        self.finish_request(cx);
    }

    fn receive_telemetry(&mut self, telemetry: TelemetrySummary, cx: &mut Context<Self>) {
        if let Some(snapshot) = &mut self.snapshot {
            // A queued command must run even after a stale or unchanged sample.
            let changed = self.stable.update_readings(&mut snapshot.telemetry, telemetry);
            if !changed && self.pending_command.is_none() && !self.snapshot_dirty {
                return;
            }
        }
        self.finish_request(cx);
    }

    fn finish_request(&mut self, cx: &mut Context<Self>) {
        match self.pending_command.take() {
            Some(Pending::Command { id, generation }) if generation == self.generation => self.request(id, cx),
            Some(Pending::Command { .. }) => {} // the page changed under it
            Some(Pending::Stop { stop, page, card }) if page == self.path => {
                if let Some(command) = self.slider_stops_for_card(card.as_deref())
                    .get(stop).and_then(|item| item.command)
                {
                    self.request(command, cx);
                }
            }
            Some(Pending::Stop { .. }) => {}
            None => {}
        }
        if self.snapshot_dirty && !self.busy && !self.polling {
            self.invalidate_snapshot(cx);
        }
        cx.notify();
    }

    fn tab_kind(&self) -> Option<String> {
        let name = self.path.first()?;
        let items = &self.snapshot.as_ref()?.items;
        items.iter().find(|item| &item.text == name)?.kind.clone()
    }

    fn selected(&self) -> Option<&ControlItem> {
        let mut items = self.snapshot.as_ref()?.items.as_slice();
        let mut selected = None;
        for name in &self.path {
            let item = find_page(items, name)?;
            selected = Some(item);
            items = item.children.as_deref().unwrap_or_default();
        }
        selected
    }

    fn slider_stops(&self) -> &[ControlItem] {
        self.slider_stops_for_card(self.popup.as_ref().and_then(settings_cards::Popup::slider_card))
    }

    fn slider_stops_for_card(&self, card: Option<&str>) -> &[ControlItem] {
        self.selected()
            .and_then(|page| page.children.as_deref())
            .and_then(|items| match card {
                Some(card) => settings_cards::slider_for_card(items, card),
                None => items.iter().find(|item| matches!(item.kind.as_deref(), Some("slider" | "sdr-slider" | "brightness-slider"))),
            })
            .and_then(|slider| slider.children.as_deref())
            .unwrap_or_default()
    }
}

/// The item a path step names. Containers without text (a two-column row, a segment) are
/// transparent, so a page inside one is found too; and when a heading and a page share a
/// text (the processor profile's "Plugged in" and the preset page "Plugged in"), the page
/// with content wins over the heading.
fn find_page<'a>(items: &'a [ControlItem], name: &str) -> Option<&'a ControlItem> {
    fn collect<'a>(items: &'a [ControlItem], name: &str, out: &mut Vec<&'a ControlItem>) {
        for item in items {
            if item.text == name {
                out.push(item);
            } else if (item.text.is_empty() || settings_cards::is_card(item)
                || matches!(item.kind.as_deref(), Some("card-context" | "profile-tiles")))
                && let Some(children) = item.children.as_deref()
            {
                collect(children, name, out);
            }
        }
    }
    let mut found = Vec::new();
    collect(items, name, &mut found);
    found
        .iter()
        .copied()
        .find(|item| item.children.as_ref().is_some_and(|c| !c.is_empty()))
        .or_else(|| found.first().copied())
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

type HostPipe = std::sync::Mutex<(io::BufReader<std::fs::File>, std::fs::File)>;

/// The private pipe to the host (`--pipe`): the panel runs without administrator rights and
/// the elevated host answers over it. Without one (fixtures, screenshots) stdin/stdout are used.
fn host_pipe() -> Option<&'static HostPipe> {
    static PIPE: std::sync::OnceLock<Option<HostPipe>> = std::sync::OnceLock::new();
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

fn exchange<T: DeserializeOwned>(command: u32) -> io::Result<T> {
    if arg_value("--pipe").is_some() {
        let Some(pipe) = host_pipe() else {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "no pipe to GrandHonor"));
        };
        let mut ends = pipe.lock().unwrap_or_else(|e| e.into_inner());
        let (reader, writer) = &mut *ends;
        writeln!(writer, "{command}")?;
        writer.flush()?;
        let mut response = String::new();
        // A truncated or oversized reply closes the panel instead of being parsed.
        if read_bounded_line(reader, &mut response, MAX_PANEL_RESPONSE_BYTES)? == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "GrandHonor closed the pipe"));
        }
        return serde_json::from_str(&response).map_err(io::Error::other);
    }
    let mut output = io::stdout().lock();
    writeln!(output, "{command}")?;
    output.flush()?;
    drop(output);

    let mut response = String::new();
    let mut input = io::stdin().lock();
    if read_bounded_line(&mut input, &mut response, MAX_PANEL_RESPONSE_BYTES)? == 0 {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "GrandHonor closed the pipe"));
    }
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
    /// The Desktop Window Manager draws the material below the GPUI scene.
    Acrylic,
    /// Explicit solid palette for disabled or unavailable Windows effects.
    Opaque,
}

/// The current native window material.
static BACKDROP: std::sync::Mutex<Option<Backdrop>> = std::sync::Mutex::new(None);

fn backdrop() -> Backdrop {
    BACKDROP.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or(Backdrop::Opaque)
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
                    // Windows supplies the tint, luminance, noise and blur of Desktop Acrylic.
                    Backdrop::Acrylic => 0,
                    Backdrop::Opaque => 0x202020ff,
                },
                layer: 0xffffff06,
                layer_stroke: 0xffffff0f,
                group: if mode == Backdrop::Opaque { 0x2b2b2bff } else { 0xffffff0f },
                group_hover: 0xffffff17,
                card_stroke: 0xffffff12,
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
                    Backdrop::Acrylic => 0,
                    Backdrop::Opaque => 0xf3f3f3ff,
                },
                layer: 0xffffff80,
                layer_stroke: 0x0000000f,
                group: if mode == Backdrop::Opaque { 0xfbfbfbff } else { 0xffffffcc },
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
    use windows::UI::ViewManagement::{UIColorType, UISettings};
    if let Ok(settings) = UISettings::new()
        && let (Ok(light), Ok(dark)) = (settings.GetColorValue(UIColorType::AccentLight2), settings.GetColorValue(UIColorType::AccentDark1))
    {
        let rgb = |color: windows::UI::Color| u32::from_be_bytes([0, color.R, color.G, color.B]);
        return AccentShades { on_dark: rgb(light), on_light: rgb(dark) };
    }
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
/// settings reaches the open panel.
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
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    let saver = appearance_events::energy_saving().unwrap_or(true)
        || unsafe { GetSystemPowerStatus(&mut status) }.is_err() || status.SystemStatusFlag != 0;
    let effects = windows::UI::ViewManagement::UISettings::new()
        .and_then(|settings| settings.AdvancedEffectsEnabled()).unwrap_or(false);
    let preference = read_user_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        "EnableTransparency",
    ) != Some(0);
    allow_transparency(preference, effects, saver) && !appearance_events::contrast_theme_enabled()
}

fn allow_transparency(preference: bool, effects: bool, saver: bool) -> bool {
    preference && effects && !saver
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

/// A loading ring: eight dots whose brightness follows the current frame, so a long
/// action shows that it is still running instead of looking frozen.
fn spinner(frame: usize, size_px: f32, color: u32) -> Div {
    let dot = (size_px * 0.24).max(2.0);
    let radius = (size_px - dot) / 2.0;
    let mut ring = div().relative().flex_none().size(px(size_px));
    for index in 0..8 {
        let angle = std::f32::consts::TAU * index as f32 / 8.0;
        // The dots behind the leading one fade out, so the ring reads as a rotation.
        let steps = (frame + 8 - index) % 8;
        let opacity = match steps {
            0 => 1.0,
            1 => 0.72,
            2 => 0.48,
            3 => 0.3,
            _ => 0.18,
        };
        ring = ring.child(
            div()
                .absolute()
                .size(px(dot))
                .rounded_full()
                .bg(rgba(color))
                .opacity(opacity)
                .left(px(radius + radius * angle.sin() - dot / 2.0))
                .top(px(radius - radius * angle.cos() - dot / 2.0)),
        );
    }
    ring
}

/// The glyph of a power profile tile: quiet, balanced, performance, maximum.
fn profile_tile_symbol(kind: Option<&str>) -> &'static str {
    match kind {
        Some("profile-quiet") => "\u{e8be}",
        Some("profile-balanced") => "\u{ec49}",
        Some("profile-performance") => "\u{e945}",
        Some("profile-maximum") => "\u{ec4a}",
        _ => "\u{e83f}",
    }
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

/// The reference's fast Fluent curve, cubic-bezier(0.23, 1, 0.32, 1).
fn fluent_ease_out(progress: f32) -> f32 {
    if progress <= 0. || progress >= 1. {
        return progress.clamp(0., 1.);
    }
    let (mut lower, mut upper) = (0., 1.);
    for _ in 0..12 {
        let t: f32 = (lower + upper) * 0.5;
        let x = 3. * (1. - t) * t * (0.23 * (1. - t) + 0.32 * t) + t * t * t;
        if x < progress {
            lower = t;
        } else {
            upper = t;
        }
    }
    1. - (1. - (lower + upper) * 0.5).powi(3)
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
    div()
        .id(id)
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .border_1()
        .border_color(rgba(0x00000000))
        .focus(move |el| el.border_color(rgba(palette.focus)))
        // GPUI emits a standard click on Enter/Space release for a focused control.
        // Running an action on key-down too could complete a two-activation confirmation.
        .on_click(move |event, window, cx| {
            if event.standard_click() {
                action(window, cx);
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
#[derive(Clone)]
struct Ctx<'a> {
    palette: Palette,
    busy: bool,
    popup: Option<&'a settings_cards::Popup>,
    in_popup: bool,
    motion: &'a Motion,
    /// Knob position of a slider being dragged.
    slider_drag: Option<f32>,
    slider_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<gpui::Pixels>>>>,
    /// The command being run (its control alone shows the busy state).
    busy_command: Option<u32>,
    /// Monotonic snapshot number: part of animated element ids, so a change restarts them.
    generation: u64,
    /// Frame of the loading ring shown by the control that is waiting.
    spinner_frame: usize,
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_telemetry_timer(window, cx);
        self.sync_spinner(cx);
        if self.popup.as_ref().is_some_and(|popup| !popup.on_page(&self.path)) {
            settings_cards::dismiss(self, window, cx);
        }
        let mut content_opacity = 1.0;
        if let Some(reveal) = &mut self.reveal {
            let closing = reveal.closing_from.is_some();
            let frame = reveal.next_frame();
            let moving = ANIMATE_CONTROLS.load(Ordering::Relaxed)
                && if closing { frame.extent > 0.0 } else { frame.content < 1.0 };
            if moving && reveal.position(frame) {
                content_opacity = frame.content;
                window.request_animation_frame();
            } else if closing || !reveal.position(RevealFrame::OPEN) {
                content_opacity = 0.0;
                window.remove_window();
            } else {
                self.reveal = None;
            }
        }
        if self.dismiss_after_busy && !self.busy {
            self.dismiss_after_busy = false;
            if !is_foreground_window(window) {
                self.begin_dismissal(window, cx);
            }
        }
        let mut palette = Palette::for_window(window);
        if !self.keyboard_navigation { palette.focus = 0; }
        // The tint must remain constant even when controls fade (including in Energy Saver).
        let surface = div().size_full().overflow_hidden().bg(rgba(palette.backdrop));
        let root = div()
            .id("grandhonor-flyout")
            .track_focus(&self.focus)
            .capture_any_mouse_down(cx.listener(|panel, _, _, cx| {
                if panel.reveal.as_ref().is_some_and(|reveal| reveal.closing_from.is_some()) {
                    cx.stop_propagation();
                    return;
                }
                if panel.keyboard_navigation {
                    panel.keyboard_navigation = false;
                    cx.notify();
                }
            }))
            .capture_key_down(cx.listener(|panel, event: &KeyDownEvent, _, cx| {
                if event.is_held && event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    return;
                }
                if !panel.keyboard_navigation && event.keystroke.key == "tab" {
                    panel.keyboard_navigation = true;
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|panel, ev: &gpui::MouseMoveEvent, _, cx| {
                if panel.slider_active && ev.pressed_button == Some(gpui::MouseButton::Left) {
                    panel.slider_move(ev.position.x, cx);
                }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|panel, _, _, cx| panel.slider_finish(cx)))
            .on_key_down(cx.listener(|panel, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" if panel.popup.is_some() => {
                        settings_cards::dismiss(panel, window, cx);
                        cx.notify();
                    }
                    "escape" if panel.sensor_options.is_some()
                        && panel.path.len() == 1 && panel.tab_kind().as_deref() == Some("battery") => {
                        panel.sensor_options = None;
                        cx.notify();
                    }
                    "escape" if panel.path.len() > 1 => {
                        panel.path.pop();
                        cx.notify();
                    }
                    "escape" => panel.begin_dismissal(window, cx),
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
            .opacity(content_opacity)
            .overflow_hidden();

        if content_opacity == 0.0 { return surface.child(root); }

        let Some(snapshot) = &self.snapshot else {
            return surface.child(root.child(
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
                        } else if self.host_slow {
                            t("GrandHonor отвечает медленно, подождите…", "GrandHonor is taking a while, please wait…", "GrandHonor 响应较慢，请稍候…")
                        } else {
                            t(
                                "Подключение к GrandHonor…",
                                "Connecting to GrandHonor…",
                                "正在连接 GrandHonor…",
                            )
                        },
                    )),
            ));
        };

        let panel_entity = cx.entity().downgrade();
        let tel = &snapshot.telemetry;
        let current_profile = snapshot.items.iter().find(|item| item.kind.as_deref() == Some("battery"))
            .and_then(|item| item.children.as_ref())
            .and_then(|rows| rows.iter().find(|row| row.kind.as_deref() == Some("profile-tiles")))
            .and_then(|row| row.children.as_ref())
            .and_then(|choices| choices.iter().find(|choice| choice.selected))
            .map(|choice| choice.text.as_str()).unwrap_or(&tel.mode_label);
        let source = match tel.ac_online {
            Some(true) => t("Сеть", "On AC", "接通电源"),
            Some(false) => t("Батарея", "On battery", "使用电池"),
            None => "—",
        };
        let ctx = Ctx {
            palette,
            busy: self.busy || self.disconnected,
            popup: self.popup.as_ref(),
            in_popup: false,
            motion: &self.motion,
            slider_drag: self.slider_drag,
            slider_bounds: self.slider_bounds.clone(),
            busy_command: self.busy_command.filter(|_| self.busy),
            generation: self.generation,
            spinner_frame: self.spinner_frame,
        };

        // Navigation on the left, like Windows Settings: the device at the top, then one
        // item per tab with the accent indicator that slides to the chosen one. A narrow
        // window (small screen) keeps the icons only.
        let compact = f32::from(window.bounds().size.width) < 620.0;
        let nav_width = if compact { 64.0 } else { 214.0 };
        const NAV_ITEM: f32 = 34.0;
        const NAV_GAP: f32 = 4.0;
        let selected_tab = snapshot
            .items
            .iter()
            .position(|item| self.path.first() == Some(&item.text))
            .unwrap_or(0);
        let slide = if ANIMATE_CONTROLS.load(Ordering::Relaxed) {
            self.nav_slide.as_ref().and_then(NavSlide::position)
        } else {
            None
        };
        if slide.is_some() {
            window.request_animation_frame();
        } else {
            self.nav_slide = None;
        }
        let indicator_top = |index: f32| index * (NAV_ITEM + NAV_GAP) + (NAV_ITEM - 16.0) / 2.0;
        let mut nav_list = div().relative().flex().flex_col().gap(px(NAV_GAP)).when(selected_tab + 1 < snapshot.items.len(), |el| el.child(
            div()
                .absolute()
                .left_0()
                .w(px(3.))
                .h(px(16.))
                .rounded(px(1.5))
                .bg(rgba(palette.accent))
                .top(px(indicator_top(slide.unwrap_or(selected_tab as f32)))),
        ));
        let mut settings_nav = None;
        for (index, item) in snapshot.items.iter().enumerate() {
            let selected = index == selected_tab;
            let name = item.text.clone();
            let entity = panel_entity.clone();
            let badge = item.badge.clone();
            let tab = control(("tab", index), palette, move |_, cx| {
                    let _ = entity.update(cx, |p, cx| {
                        p.select_tab(&name, cx);
                    });
                })
                .h(px(NAV_ITEM))
                .flex()
                .items_center()
                .when(compact, |el| el.justify_center())
                .gap(px(14.))
                .px(px(12.))
                .rounded(px(4.))
                .when(selected, |el| el.bg(rgba(palette.tab_selected)))
                .when(selected && item.kind.as_deref() == Some("settings"), |el| {
                    el.relative().child(div().absolute().left_0().top(px(9.)).w(px(3.)).h(px(16.)).rounded(px(1.5)).bg(rgba(palette.accent)))
                })
                .hover(move |el| el.bg(rgba(if selected { palette.group_hover } else { palette.hover })))
                .active(move |el| el.bg(rgba(palette.accent_soft)).text_color(rgba(palette.muted)))
                .child(
                    div()
                        .flex_none()
                        .text_color(rgba(if selected { palette.accent } else { palette.text }))
                        .child(glyph(section_symbol(item.kind.as_deref()), 16.)),
                )
                .when(!compact, |el| {
                    el.child(div().flex_1().min_w_0().text_size(px(14.)).truncate().child(item.text.clone()))
                })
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
                });
            if item.kind.as_deref() == Some("settings") {
                settings_nav = Some(tab);
            } else {
                nav_list = nav_list.child(tab);
            }
        }
        let identity = div().flex().items_center().gap(px(10.)).min_w_0()
            .child(badge_emblem(32.))
            .when(!compact, |row| row.child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).truncate().child(snapshot.title.clone()))
                .child(div().text_size(px(11.)).text_color(rgba(palette.muted)).truncate().child(snapshot.subtitle.clone()))));
        let device = div().flex().flex_col().gap(px(12.))
            .pt(px(14.)).pb(px(12.)).when(compact, |col| col.items_center())
            .child(identity.px(px(if compact { 0. } else { 8. }))).when(!compact && !self.disconnected, |col| col.child(
                div().flex().min_w_0().items_center().gap(px(6.)).px(px(8.)).h(px(28.))
                    .rounded(px(4.)).bg(rgba(palette.accent_soft))
                    .child(div().size(px(7.)).flex_none().rounded_full().bg(rgba(palette.accent)))
                    .child(div().min_w_0().text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD)
                        .truncate().child(format!("{current_profile} · {source}")))));
        let nav = div()
            .flex_none()
            .w(px(nav_width))
            .h_full()
            .flex()
            .flex_col()
            .px(px(if compact { 8. } else { 10. })).pb(px(10.))
            .child(device)
            .child(nav_list)
            .child(div().flex_1())
            .when_some(settings_nav, |el, tab| el.child(tab));

        // Title of the page: the tab, or a breadcrumb into its pages (each part goes back).
        let mut crumbs = div().flex().items_center().gap(px(8.)).min_w_0();
        let depth = self.path.len();
        for (level, part) in self.path.iter().enumerate() {
            let last = level + 1 == depth;
            let text = div()
                .font_family(DISPLAY_FONT)
                .text_size(px(if depth > 1 { 22. } else { 28. }))
                .line_height(px(36.))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(part.clone());
            if last {
                crumbs = crumbs.child(div().min_w_0().child(text));
            } else {
                let entity = panel_entity.clone();
                crumbs = crumbs
                    .child(
                        control(("crumb", level), palette, move |_, cx| {
                            let _ = entity.update(cx, |p, cx| {
                                p.path.truncate(level + 1);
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
        let refresh_panel = panel_entity.clone();
        let close_panel = panel_entity.clone();
        let title_bar = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .pl(px(28.))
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
                    .child(div().flex().items_center()
                        .when(snapshot.job_running, |el| el.child(spinner(self.spinner_frame, 16., palette.muted)))
                        .child(control("refresh-btn", palette, move |_, cx| {
                            let _ = refresh_panel.update(cx, |panel, cx| panel.invalidate_snapshot(cx));
                        }).w(px(32.)).h(px(32.)).flex().items_center().justify_center()
                          .rounded(px(4.)).hover(move |el| el.bg(rgba(palette.hover)))
                          .active(move |el| el.bg(rgba(palette.accent_soft)))
                          .child(glyph("\u{e72c}", 14.)))
                    .child(
                        control("close-btn", palette, move |window, cx| {
                            let _ = close_panel.update(cx, |panel, cx| panel.begin_dismissal(window, cx));
                        })
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(px(32.))
                            .h(px(32.))
                            .rounded(px(4.))
                            .text_color(rgba(palette.muted))
                            .hover(move |el| el.bg(rgba(palette.hover)).text_color(rgba(palette.text)))
                            .active(move |el| el.bg(rgba(palette.accent_soft)))
                            .child(glyph("\u{e8bb}", 10.)),
                    )),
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
        let mut content = div().flex().flex_col().gap(px(4.)).pl(px(28.)).pr(px(20.)).pt(px(4.)).pb(px(20.));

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
        if let Some(notice) = self.snapshot.as_ref().and_then(|s| s.notice.as_deref()) {
            let error = self.snapshot.as_ref().is_some_and(|s| s.notice_is_error);
            content = content.child(status_banner(if error { "\u{e7ba}" } else { "\u{e946}" }, notice, error, palette));
        }
        if let Some(section) = self.selected() {
            if self.path.len() == 1 && section.kind.as_deref() == Some("battery") {
                let metrics = section.children.iter().flatten()
                    .find(|item| item.kind.as_deref() == Some("metric-pins"))
                    .and_then(|item| item.children.as_deref())
                    .unwrap_or_default();
                content = content.child(telemetry_overview(tel, metrics, self, panel_entity.clone(), palette));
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
        // A remembered position waits for the page to be laid out, then is clamped to it.
        if let Some(saved) = self.pending_scroll.get(&path_key).copied() {
            let max = f32::from(scroll.max_offset().height);
            if max > 0.0 {
                scroll.set_offset(point(px(0.), px(saved.clamp(-max, 0.0))));
                self.pending_scroll.remove(&path_key);
            }
        }
        // The first page already enters with the window. Slide only after visiting another page.
        let content = if self.scroll.len() == 1 {
            content.into_any_element()
        } else {
            content.with_system_motion(
                SharedString::from(format!("page-{path_key}")),
                Animation::new(Duration::from_millis(180)).with_easing(fluent_ease_out),
                |el, d| el.opacity(d).relative().top(px((1.0 - d) * 7.0)),
            )
        };
        let pane = div()
            .id(SharedString::from(format!("pane-{path_key}")))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(content);

        // The content sits on a translucent layer with a rounded top-left corner.
        let page = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgba(palette.layer))

            .border_l_1()
            .border_color(rgba(palette.layer_stroke))
            .child(title_bar)
            .child(pane);

        let fresh = !self.disconnected && tel.sampled_ticks.is_some_and(recent_sample);
        let mut readings = Vec::new();
        if fresh {
            if let Some(percent) = tel.battery_percent { readings.push(format!("{percent}%")); }
            if !tel.charge_label.is_empty() { readings.push(tel.charge_label.clone()); }
            if !compact {
                if let Some(temp) = tel.cpu_temp { readings.push(format!("CPU {temp} °C")); }
                if let Some(watts) = tel.cpu_watts { readings.push(format!("{watts:.1} {}", t("Вт", "W", "瓦"))); }
                if let Some(rpm) = tel.fan1_rpm.max(tel.fan2_rpm) { readings.push(format!("{rpm} {}", t("об/мин", "rpm", "转/分"))); }
            }
        }
        let quick = |id: &'static str, text: String, cmd: Option<u32>| {
            let chip = badge_pill(text, false, palette);
            if let Some(cmd) = cmd.filter(|_| !ctx.busy) {
                let entity = panel_entity.clone();
                control(id, palette, move |_, cx| {
                    let _ = entity.update(cx, |panel, cx| panel.request(cmd, cx));
                }).rounded(px(4.)).hover(move |el| el.bg(rgba(palette.hover))).child(chip).into_any_element()
            } else { chip.into_any_element() }
        };
        let display = div().flex().items_center().gap(px(8.))
            .when(appearance_events::energy_saving() == Some(true), |el| el.child(badge_pill(t("Энергосбережение", "Energy saver", "节能").into(), false, palette)))
            .when_some(snapshot.hdr_active.filter(|_| !self.disconnected), |el, hdr| el.child(quick("footer-hdr", format!("HDR {}", if hdr { t("вкл.", "on", "开") } else { t("выкл.", "off", "关") }), snapshot.hdr_command)))
            .when_some(snapshot.refresh_hz.filter(|_| !self.disconnected), |el, hz| el.child(quick("footer-rate", format!("{hz} {}", t("Гц", "Hz", "赫兹")), snapshot.rate_command)));
        let power_tab = snapshot.items.iter().find(|item| item.kind.as_deref() == Some("battery")).map(|item| item.text.clone());
        let sensor_text = if readings.is_empty() { "—".into() } else { readings.join(" · ") };
        let meter = control("footer-power", palette, move |_, cx| {
            if let Some(name) = &power_tab {
                let _ = panel_entity.update(cx, |panel, cx| panel.select_tab(name, cx));
            }
        }).min_w_0().flex().gap(px(6.)).items_center().rounded(px(4.))
          .hover(move |el| el.bg(rgba(palette.hover))).child(glyph("\u{e83f}", 13.)).child(div().truncate().child(sensor_text));
        let footer = div().h(px(32.)).px(px(12.)).flex_none().flex().items_center().justify_between()
            .bg(rgba(if palette.dark { 0x0000003d } else { 0x0000000a })).border_t_1().border_color(rgba(palette.separator))
            .text_size(px(11.)).text_color(rgba(palette.muted))
            .child(meter).child(display);
        surface.child(root.child(div().size_full().flex().flex_col()
            .child(div().min_h_0().flex_1().flex().child(nav).child(page)).child(footer)))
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
                content = content.child(div().h(px(if ctx.in_popup { 4. } else { 8. })));
            }
            Role::Header => {
                content = flush(content, &mut group);
                content = content.child(
                    div()
                        .px(px(2.))
                        .pt(px(if ctx.in_popup { 6. } else { 18. }))
                        .pb(px(4.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(if ctx.in_popup { 13. } else { 14. }))
                                .font_weight(FontWeight::SEMIBOLD)
                                // Section titles in the text colour: a heading must outrank the rows under it.
                                .text_color(rgba(ctx.palette.text))
                                .child(item.text.clone()),
                        )
                        .when_some(item.help.clone(), |el, help| {
                            el.child(help_line(help, &item.text, ctx.palette.tertiary, ctx.palette))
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

/// A help line under a control, with an (i) mark and tooltip when the text is long.
fn help_line(help: String, owner: &str, color: u32, palette: Palette) -> Div {
    let short = short_help(&help);
    let full = short.as_deref() != Some(help.as_str());
    let mut line = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(px(12.))
        .line_height(px(15.))
        .text_color(rgba(color));
    if let Some(short) = short {
        line = line.child(div().min_w_0().child(short));
    }
    if full {
        let text = SharedString::from(help);
        line = line.child(
            div()
                .id(SharedString::from(format!("help:{owner}")))
                .flex_none()
                .text_color(rgba(palette.accent))
                .child(glyph("\u{e946}", 12.))
                .tooltip(move |_, cx| cx.new(|_| HelpTip { text: text.clone(), palette }).into()),
        );
    }
    line
}
fn row_role(item: &ControlItem) -> Role {
    if settings_cards::is_card(item) {
        return Role::Block;
    }
    let kind = item.kind.as_deref();
    if item.text.is_empty() && item.children.is_none() {
        return Role::Spacer;
    }
    match kind {
        Some("group-grid" | "profile-tiles" | "backlight-tiles" | "haptic-tiles" | "row-2" | "segment" | "slider" | "sdr-slider" | "brightness-slider" | "grid-hours" | "cta" | "primary" | "banner") => Role::Block,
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
    if settings_cards::is_card(item) {
        return settings_cards::render_card(item, index, prefix, ctx, cx).into_any_element();
    }
    match item.kind.as_deref() {
        Some("group-grid") => render_two_col_grid(item, index, prefix, ctx, cx).into_any_element(),
        Some("profile-tiles") => render_profile_tiles(item, ctx, cx).into_any_element(),
        Some("backlight-tiles" | "haptic-tiles") => settings_cards::level_tiles(item, index, ctx, cx).into_any_element(),
        Some("row-2") => render_two_col_row(item, index, prefix, ctx, cx).into_any_element(),
        Some("segment") => render_segment_bar(item, index, ctx, cx).into_any_element(),
        Some("slider" | "sdr-slider" | "brightness-slider") => render_slider(item, index, ctx, cx).into_any_element(),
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
            .with_system_motion(id, Animation::new(Duration::from_millis(240)).with_easing(ease_out), move |el, d| {
                el.child(draw(d))
            })
            .into_any_element()
    } else {
        draw(1.0).into_any_element()
    };
    div().flex().flex_none().items_center().gap(px(10.)).child(label).child(toggle).into_any_element()
}

fn render_row(item: &ControlItem, index: usize, prefix: &str, ctx: &Ctx, cx: &Context<Panel>) -> Stateful<Div> {
    let palette = ctx.palette;
    let nested = item.children.is_some();
    let kind = item.kind.as_deref();
    let is_switch = kind == Some("switch");
    let is_driver_update = kind == Some("driver-update");
    let is_danger = kind == Some("danger");
    let action = item.command;
    let id = ("item", index);
    let key = item_key(prefix, item);

    let name = item.text.clone();
    let entity = cx.entity().downgrade();
    let interactive = nested || (action.is_some() && !ctx.busy);
    // A switch or action without a command is unavailable (for example in the portable copy):
    // it looks dimmed instead of working-but-dead.
    let unavailable = !nested && action.is_none() && (item.disabled || matches!(kind, Some("switch" | "card" | "danger")));
    let row = if interactive {
        control(id, palette, move |_, cx| {
            let _ = entity.update(cx, |p, cx| {
                if nested {
                    p.path.push(name.clone());
                    cx.notify();
                } else if let Some(cmd) = action {
                    p.request(cmd, cx);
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
        .min_h(px(if ctx.in_popup { 42. } else { 60. }))
        .py(px(if ctx.in_popup { 7. } else { 11. }))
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
                    el.child(help_line(help, &item.text, palette.muted, palette))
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

fn render_cta(item: &ControlItem, index: usize, ctx: &Ctx, cx: &Context<Panel>) -> Stateful<Div> {
    let palette = ctx.palette;
    let action = item.command;
    let id = ("cta", index);
    let entity = cx.entity().downgrade();
    // Only the pressed button shows that it works; one without a command is unavailable.
    let running = action.is_some() && ctx.busy_command == action;
    let button = if let Some(cmd) = action.filter(|_| !ctx.busy) {
        control(id, palette, move |_, cx| {
            let _ = entity.update(cx, |p, cx| p.request(cmd, cx));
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

fn render_profile_tiles(container: &ControlItem, ctx: &Ctx, cx: &Context<Panel>) -> Div {
    let palette = ctx.palette;
    let children = container.children.as_deref().unwrap_or_default();
    let mut header = div().flex().items_start().justify_between().gap_2().px(px(2.)).pt(px(12.))
        .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(container.text.clone()))
            .when_some(container.help.clone(), |el, help| {
                el.child(help_line(help, &container.text, palette.tertiary, palette))
            }));
    if let Some(editor) = children.iter().find(|item| item.kind.as_deref() == Some("collection")) {
        let entity = cx.entity().downgrade();
        let title = editor.text.clone();
        header = header.child(control("customize-power-profiles", palette, move |_, cx| {
            let _ = entity.update(cx, |panel, cx| {
                panel.path.push(title.clone());
                cx.notify();
            });
        })
        .rounded(px(4.)).px_1().h(px(24.)).flex_none().flex().items_center()
        .text_size(px(12.)).text_color(rgba(palette.accent))
        .hover(move |el| el.bg(rgba(palette.hover)))
        .child(editor.text.clone()));
    }
    let tiles: Vec<_> = children.iter().filter(|item| item.kind.as_deref() != Some("collection")).collect();
    let mut grid = div().flex().flex_col().gap_2().child(header);
    for (row_index, pair) in tiles.chunks(2).enumerate() {
        let mut row = div().flex().gap_2();
        for (col_index, item) in pair.iter().enumerate() {
            let id = ("profile-tile", row_index * 2 + col_index);
            let symbol = profile_tile_symbol(item.kind.as_deref());
            let busy = item.command.is_some() && item.command == ctx.busy_command;
            let selected = item.selected;
            let text = if selected { palette.accent_text } else { palette.text };
            let secondary = if selected { palette.accent_text } else { palette.muted };
            let icon_background = if selected { (palette.accent_text & 0xffffff00) | 0x1f } else { palette.hover };
            let button = if let Some(command) = item.command.filter(|_| !ctx.busy) {
                let entity = cx.entity().downgrade();
                control(id, palette, move |_, cx| {
                    let _ = entity.update(cx, |panel, cx| panel.request(command, cx));
                })
                .hover(move |el| if selected { el.opacity(0.94) } else { el.bg(rgba(palette.group_hover)) })
            } else {
                div().id(id).when(item.disabled, |el| el.opacity(0.55))
            };
            row = row.child(palette.surface(button)
                .flex_1().min_w_0().min_h(px(58.)).rounded(px(palette.radius))
                .flex().items_center().gap_2().px(px(10.)).py(px(8.))
                .text_color(rgba(text))
                .when(selected, |el| el.bg(rgba(palette.accent)).border_color(rgba(icon_background)))
                .child(div().size(px(34.)).flex_none().flex().items_center().justify_center()
                    .rounded(px(palette.radius))
                    .bg(rgba(icon_background))
                    .text_color(rgba(text))
                    .child(if busy {
                        spinner(ctx.spinner_frame, 18., text).into_any_element()
                    } else {
                        glyph(symbol, 18.).into_any_element()
                    }))
                .child(div().flex_1().min_w_0().flex().flex_col()
                    .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).truncate().child(item.text.clone()))
                    .when_some(item.help.clone(), |el, help| {
                        let label = SharedString::from(help);
                        let tip = label.clone();
                        el.child(div().id("profile-help").text_size(px(12.)).text_color(rgba(secondary)).truncate()
                            .child(label)
                            .tooltip(move |_, cx| cx.new(|_| HelpTip { text: tip.clone(), palette }).into()))
                    }))
                .when(selected, |el| el.child(div().flex_none().child(glyph("\u{e73e}", 12.)))));
        }
        grid = grid.child(row);
    }
    grid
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
    for (row_idx, pair) in children.chunks(2).enumerate() {
        let mut row = div().flex().gap_2();
        for (col_idx, child) in pair.iter().enumerate() {
            let id = ("tile", base_idx * 100 + row_idx * 10 + col_idx);
            let cmd = child.command;
            let entity = cx.entity().downgrade();
            let card = if let Some(cmd_id) = cmd.filter(|_| !ctx.busy) {
                control(id, palette, move |_, cx| {
                    let _ = entity.update(cx, |p, cx| p.request(cmd_id, cx));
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
                tile.with_system_motion(
                    SharedString::from(format!("tile-{}-{}", base_idx * 100 + row_idx * 10 + col_idx, ctx.generation)),
                    Animation::new(Duration::from_millis(320)).with_easing(ease_out),
                    |el, d| el.opacity(0.5 + 0.5 * d),
                )
                .into_any_element()
            } else {
                tile.into_any_element()
            });
        }
        if pair.len() == 1 {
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
    let mut row = div().flex().gap_2();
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

fn render_segment_bar(container: &ControlItem, base_idx: usize, ctx: &Ctx, cx: &Context<Panel>) -> Div {
    let palette = ctx.palette;
    let children = container.children.as_deref().unwrap_or(&[]);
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
            pill.with_system_motion(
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

    for (idx, child) in children.iter().enumerate() {
        let id = ("seg", base_idx * 100 + idx);
        let entity = cx.entity().downgrade();
        let cmd = child.command;
        let btn = if let Some(cmd_id) = cmd.filter(|_| !ctx.busy) {
            control(id, palette, move |_, cx| {
                let _ = entity.update(cx, |p, cx| p.request(cmd_id, cx));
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
fn render_slider(container: &ControlItem, base_idx: usize, ctx: &Ctx, cx: &Context<Panel>) -> Div {
    let palette = ctx.palette;
    let children = container.children.as_deref().unwrap_or(&[]);
    let count = children.len().max(2);
    let selected = children.iter().position(|c| c.selected).unwrap_or(0);
    let dragging = ctx.slider_drag.is_some();
    let fill = ctx.slider_drag.unwrap_or(selected as f32 / (count - 1) as f32);
    let knob = 20.0;
    let dot = if dragging { 10.0 } else { 12.0 };
    let enabled = !ctx.busy || dragging;

    let bounds_cell = ctx.slider_bounds.clone();
    let measure = gpui::canvas(move |bounds, _, _| bounds_cell.set(Some(bounds)), |_, _, _, _| {})
        .absolute()
        .left_0()
        .right_0()
        .top_0()
        .bottom_0();
    let track = div()
        .id(("slider", base_idx))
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
                    panel.slider_active = true;
                    panel.slider_sent = None;
                    panel.slider_move(ev.position.x, cx);
                }),
            )
            .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(|panel, _, _, cx| panel.slider_finish(cx)))
            .on_key_down(cx.listener(move |panel, ev: &KeyDownEvent, _, cx| {
                // Step from where the knob is now (a queued step counts), not the last snapshot.
                let last = count - 1;
                let here = panel.slider_drag.map_or(selected, |f| slider_stop(f, count));
                let next = match ev.keystroke.key.as_str() {
                    "left" | "down" => here.saturating_sub(1),
                    "right" | "up" => (here + 1).min(last),
                    "home" => 0,
                    "end" => last,
                    _ => return,
                };
                panel.slider_drag = Some(next as f32 / last as f32);
                panel.request_stop(next, cx);
                cx.notify();
                cx.stop_propagation();
            }))
        });
    let caption = |text: &str| div().text_size(px(12.)).text_color(rgba(palette.muted)).child(text.to_string());
    let first = children.first().map(|c| c.text.as_str()).unwrap_or("");
    let last = children.last().map(|c| c.text.as_str()).unwrap_or("");
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(track)
        .when(!first.is_empty() || !last.is_empty(), |el| {
            el.child(div().flex().justify_between().px(px(2.)).child(caption(first)).child(caption(last)))
        })
}

fn render_hour_grid(container: &ControlItem, base_idx: usize, ctx: &Ctx, cx: &Context<Panel>) -> Div {
    let palette = ctx.palette;
    let children = container.children.as_deref().unwrap_or(&[]);
    let mut grid = div().flex().flex_col().gap_2();
    for (row_idx, chunk) in children.chunks(4).enumerate() {
        let mut row = div().flex().gap_2();
        for (col_idx, child) in chunk.iter().enumerate() {
            let id = ("hr", base_idx * 100 + row_idx * 10 + col_idx);
            let cmd = child.command;
            let entity = cx.entity().downgrade();
            let cell = if let Some(cmd_id) = cmd.filter(|_| !ctx.busy) {
                control(id, palette, move |_, cx| {
                    let _ = entity.update(cx, |p, cx| p.request(cmd_id, cx));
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SensorOptions {
    All,
    Fans,
    Metric(TrayMetric),
}

#[derive(Clone, Copy)]
struct SensorPopup {
    choice: SensorOptions,
    anchor: Bounds<gpui::Pixels>,
}

fn metric_label(metric: TrayMetric) -> &'static str {
    match metric {
        TrayMetric::CpuTemperature => t("Процессор", "CPU", "处理器"),
        TrayMetric::BatteryTemperature => t("Батарея", "Battery", "电池"),
        TrayMetric::Fan1 => t("Вентилятор 1", "Fan 1", "风扇 1"),
        TrayMetric::Fan2 => t("Вентилятор 2", "Fan 2", "风扇 2"),
        TrayMetric::CpuPower => t("Мощность ЦП", "CPU power", "CPU 功率"),
        TrayMetric::CpuLoad => t("Загрузка ЦП", "CPU utilization", "CPU 使用率"),
        TrayMetric::GpuLoad => t("Загрузка графики", "GPU utilization", "GPU 使用率"),
        TrayMetric::RamLoad => t("Занято памяти", "RAM in use", "内存占用"),
    }
}

fn metric_pin(item: &ControlItem) -> Option<&ControlItem> {
    item.children.iter().flatten().find(|child| child.kind.as_deref() == Some("pin"))
        .or_else(|| item.command.is_some().then_some(item))
}

fn metric_color(metric: TrayMetric, item: Option<&ControlItem>) -> SensorColor {
    item.and_then(|item| item.children.iter().flatten().find_map(|child| {
        if !child.selected { return None; }
        SensorColor::ALL.into_iter().find(|color| Some(color.id()) == child.kind.as_deref())
    })).unwrap_or_else(|| metric.default_color())
}

fn sensor_menu_button(
    choice: SensorOptions,
    active: bool,
    panel: gpui::WeakEntity<Panel>,
    palette: Palette,
) -> Stateful<Div> {
    let id = match choice {
        SensorOptions::All => 0,
        SensorOptions::Metric(metric) => metric as usize + 1,
        SensorOptions::Fans => TrayMetric::ALL.len() + 1,
    };
    let label = match choice {
        SensorOptions::All => t("Настройки датчиков", "Sensor settings", "传感器设置").to_owned(),
        SensorOptions::Fans => t("Настройки вентиляторов", "Fan settings", "风扇设置").to_owned(),
        SensorOptions::Metric(metric) => format!(
            "{} · {}", metric_label(metric), t("Цвет и значок в трее", "Color and tray icon", "颜色和托盘图标"),
        ),
    };
    let label = SharedString::from(label);
    let bounds = std::rc::Rc::new(std::cell::Cell::new(None));
    let measure = bounds.clone();
    control(("sensor-options", id), palette, move |_, cx| {
        let _ = panel.update(cx, |panel, cx| {
            panel.popup = None;
            panel.sensor_options = if panel.sensor_options.is_some_and(|open| open.choice == choice) {
                None
            } else {
                bounds.get().map(|anchor| SensorPopup { choice, anchor })
            };
            cx.notify();
        });
    })
    .relative().flex_none().size(px(24.)).rounded(px(4.)).flex().items_center().justify_center()
    .text_color(rgba(if active { palette.accent } else { palette.muted }))
    .when(active, |el| el.bg(rgba(palette.accent_soft)))
    .hover(move |el| el.bg(rgba(palette.hover)))
    .child(gpui::canvas(move |rect, _, _| measure.set(Some(rect)), |_, _, _, _| {})
        .absolute().top_0().bottom_0().left_0().right_0())
    .child(glyph("\u{e712}", 14.))
    .when(!active, |el| el.tooltip(move |_, cx| cx.new(|_| HelpTip { text: label.clone(), palette }).into()))
}

fn sensor_options_panel(
    choice: SensorOptions,
    metrics: &[ControlItem],
    panel: gpui::WeakEntity<Panel>,
    busy: bool,
    palette: Palette,
) -> Div {
    let mut list = div().flex().flex_col().gap_1().px(px(12.)).py(px(8.));
    for kind in TrayMetric::ALL {
        let included = match choice {
            SensorOptions::All => true,
            SensorOptions::Fans => matches!(kind, TrayMetric::Fan1 | TrayMetric::Fan2),
            SensorOptions::Metric(selected) => selected == kind,
        };
        if !included { continue; }
        let Some(metric) = metrics.iter().find(|item| item.text == kind.key()) else { continue; };
        let index = kind as usize;
        let Some(pin) = metric_pin(metric) else { continue; };
        let shown = pin.selected;
        let entity = panel.clone();
        let pin_id = ("sensor-pin", index);
        let toggle = if let Some(command) = pin.command.filter(|_| !busy) {
            control(pin_id, palette, move |_, cx| {
                let _ = entity.update(cx, |panel, cx| panel.request(command, cx));
            }).hover(move |el| el.bg(rgba(palette.hover)))
        } else {
            div().id(pin_id).opacity(0.55)
        };
        let mut swatches = div().flex().items_center().gap_1();
        for color in SensorColor::ALL {
            let Some(item) = metric.children.iter().flatten()
                .find(|item| item.kind.as_deref() == Some(color.id())) else { continue; };
            let id = ("sensor-color", index * SensorColor::ALL.len() + color as usize);
            let swatch = if let Some(command) = item.command.filter(|_| !busy) {
                let entity = panel.clone();
                control(id, palette, move |_, cx| {
                    let _ = entity.update(cx, |panel, cx| panel.request(command, cx));
                })
            } else {
                div().id(id).opacity(0.55)
            };
            let label = SharedString::from(item.text.clone());
            swatches = swatches.child(swatch.size(px(24.)).rounded_full()
                .flex().items_center().justify_center()
                .when(item.selected, |el| el.border_color(rgba(palette.accent)).bg(rgba(palette.accent_soft)))
                .hover(move |el| el.bg(rgba(palette.hover)))
                .child(div().size(px(12.)).rounded_full().bg(rgb(color.rgb(palette.dark))))
                .tooltip(move |_, cx| cx.new(|_| HelpTip { text: label.clone(), palette }).into()));
        }
        list = list.child(div().flex().items_center().justify_between().gap_2()
            .child(div().min_w_0().flex_1().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD)
                .truncate().child(metric_label(kind)))
            .child(swatches)
            .child(toggle.flex().items_center().flex_none().gap_1().min_h(px(24.)).px_1()
                .rounded(px(4.)).text_size(px(12.))
                .text_color(rgba(if shown { palette.accent } else { palette.muted }))
                .child(glyph(if shown { "\u{e77a}" } else { "\u{e718}" }, 12.))
                .child(if shown { t("В трее", "In the tray", "已显示") } else { t("Включить в трее", "Show in tray", "在托盘中显示") })));
    }
    list
}

fn sensor_popup(
    popup: SensorPopup,
    metrics: &[ControlItem],
    panel: gpui::WeakEntity<Panel>,
    busy: bool,
    palette: Palette,
) -> AnyElement {
    let content = sensor_options_panel(popup.choice, metrics, panel.clone(), busy, palette);
    let body = div().id("sensor-popup").occlude().max_w(px(414.)).rounded(px(8.))
        .bg(rgba(palette.elevated)).border_1().border_color(rgba(palette.card_stroke))
        .shadow_lg()
        .on_mouse_down_out(move |event, _, cx| {
            if !popup.anchor.contains(&event.position) {
                let _ = panel.update(cx, |panel, cx| {
                    panel.sensor_options = None;
                    cx.notify();
                });
            }
        })
        .child(content);
    let edge = popup.anchor.bottom_right();
    gpui::deferred(gpui::anchored().anchor(gpui::Corner::TopRight)
        .position(point(edge.x, edge.y + px(4.)))
        .snap_to_window_with_margin(px(10.)).child(body)).with_priority(2).into_any_element()
}

fn telemetry_overview(
    telemetry: &TelemetrySummary,
    metrics: &[ControlItem],
    state: &Panel,
    panel: gpui::WeakEntity<Panel>,
    palette: Palette,
) -> Div {
    let disconnected = state.disconnected;
    let expanded = state.sensors_expanded;
    let options = state.sensor_options.map(|open| open.choice);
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
        Some(w) if w < -0.05 => (t("Расход", "Draw", "耗电"), t("от батареи", "on battery", "电池供电")),
        Some(_) if telemetry.ac_online == Some(true) => (t("Не заряжается", "Not charging", "未充电"), t("от сети", "on AC", "接通电源")),
        _ => (t("Мощность батареи", "Battery power", "电池功率"), t("без нагрузки", "idle", "空闲")),
    };
    let charger = telemetry.charger_watts.filter(|_| live);
    let power_note = power.map(|_| match (charger, telemetry.battery_percent) {
        (Some(w), _) => format!("{} {w} {}", t("от зарядки", "charger", "充电器"), t("Вт", "W", "瓦")),
        (None, Some(percent)) => format!("{power_state} · {percent}%"),
        (None, None) => power_state.to_string(),
    });
    let rpm = t("об/мин", "rpm", "转/分");
    let w_unit = t("Вт", "W", "瓦");

    let cell = |label: &str, value: Option<String>, unit: &str, note: Option<String>, kind: Option<TrayMetric>| {
        let metric = kind.and_then(|kind| metrics.iter().find(|item| item.text == kind.key()));
        let pin = metric.and_then(metric_pin);
        let style = kind.map(|kind| (metric_color(kind, metric), pin.is_some_and(|pin| pin.selected)));
        let button = kind.filter(|_| pin.is_some()).map(|kind| {
            let choice = SensorOptions::Metric(kind);
            sensor_menu_button(choice, options == Some(choice), panel.clone(), palette)
        });
        let tile = telemetry_reading(label, value, unit, note, style, button, palette);
        match pin.and_then(|pin| pin.command) {
            Some(command) => {
                let panel = panel.clone();
                tile.on_mouse_down(gpui::MouseButton::Right, move |_, _, cx| {
                    let _ = panel.update(cx, |p, cx| p.request(command, cx));
                })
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
            watts(telemetry.cpu_watts).map(|w| format!("{w} {w_unit} {}", t("чип", "chip", "芯片"))),
            Some(TrayMetric::CpuTemperature),
        ))
        .child(divider())
        .child({
            let note = if telemetry.ac_online == Some(true) {
                telemetry.battery_percent.map(|percent| format!("{} · {percent}%", t("От сети", "On AC", "接通电源")))
            } else {
                telemetry.time_left_min.map(|m| format!("{} {}:{:02}", t("Осталось", "Left", "剩余"), m / 60, m % 60))
                    .or_else(|| telemetry.battery_percent.map(|percent| format!("{percent}%")))
            }.filter(|_| live);
            cell(metric_label(TrayMetric::BatteryTemperature), reading(telemetry.battery_temp), "°C", note, Some(TrayMetric::BatteryTemperature))
        })
        .child(divider())
        .child({
            let fan1 = metrics.iter().find(|item| item.text == TrayMetric::Fan1.key());
            let fan2 = metrics.iter().find(|item| item.text == TrayMetric::Fan2.key());
            let pinned = [fan1, fan2].into_iter().flatten().filter_map(metric_pin).any(|pin| pin.selected);
            let fans_button = (fan1.is_some() || fan2.is_some()).then(|| {
                let choice = SensorOptions::Fans;
                sensor_menu_button(choice, options == Some(choice), panel.clone(), palette)
            });
            let second = reading(telemetry.fan2_rpm)
                .map(|value| format!("{} {value} {rpm}", metric_label(TrayMetric::Fan2)));
            telemetry_reading(
                t("Вентиляторы", "Fans", "风扇"),
                reading(telemetry.fan1_rpm),
                rpm,
                second,
                Some((metric_color(TrayMetric::Fan1, fan1), pinned)),
                fans_button,
                palette,
            )
        });
    let bottom = div()
        .flex()
        .child(cell(
            power_title,
            power.map(|w| format!("{:.1}", w.abs())),
            w_unit,
            power_note,
            None,
        ))
        .child(divider())
        .child(cell(t("Частота ЦП", "CPU clock", "CPU 频率"), telemetry.cpu_mhz.filter(|_| live).map(|m| format!("{:.2}", f64::from(m) / 1000.0)), t("ГГц", "GHz", "GHz"), None, None))
        .child(divider())
        .child(cell(t("Память графики", "Graphics memory", "显存"), telemetry.gpu_memory_mb.filter(|_| live).map(|mb| format!("{:.1}", f64::from(mb) / 1024.0)), t("ГБ", "GB", "GB"), None, None));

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

    // The firmware has no fan target readback, so only the measured speeds are shown.
    let cpu_power_row = div().flex()
        .child(cell(metric_label(TrayMetric::CpuPower), watts(telemetry.cpu_watts), w_unit, None, Some(TrayMetric::CpuPower)));
    let mut load_row = div().flex().gap(px(14.)).px(px(12.)).py(px(9.)).bg(rgba(palette.seg_track));
    for (index, (label, value, kind)) in [
        (t("ЦП", "CPU", "CPU"), telemetry.cpu_load, Some(TrayMetric::CpuLoad)),
        (t("ГП", "GPU", "GPU"), telemetry.gpu_load, Some(TrayMetric::GpuLoad)),
        (t("NPU", "NPU", "NPU"), telemetry.npu_load, None),
        (t("ОЗУ", "RAM", "内存"), telemetry.ram_load, Some(TrayMetric::RamLoad)),
    ].into_iter().enumerate() {
        let value = value.filter(|_| live);
        let fill = value.map_or(0.0, |percent| f32::from(percent.min(100)) / 100.0);
        // Right-click pins the utilization to the notification area, like the other readings.
        let pin = kind.and_then(|kind| metrics.iter().find(|item| item.text == kind.key())).and_then(metric_pin);
        let pinned = pin.is_some_and(|pin| pin.selected);
        let tile = div().id(("sensor-load", index)).flex_1().min_w_0().flex().flex_col().gap_1()
            .child(div().flex().justify_between().text_size(px(11.)).gap_1()
                .child(div().flex().items_center().gap_1().text_color(rgba(palette.muted))
                    .when(pinned, |el| el.child(glyph("\u{e718}", 10.)))
                    .child(label))
                .child(div().font(numeric_font(FontWeight::MEDIUM))
                    .child(value.map_or_else(|| "—".to_owned(), |percent| format!("{percent}%")))))
            .child(div().h(px(3.)).rounded_full().bg(rgba(palette.separator))
                .child(div().h_full().w(relative(fill)).rounded_full().bg(rgba(palette.accent))));
        load_row = load_row.child(match pin.and_then(|pin| pin.command) {
            Some(command) => {
                let panel = panel.clone();
                tile.on_mouse_down(gpui::MouseButton::Right, move |_, _, cx| {
                    let _ = panel.update(cx, |p, cx| p.request(command, cx));
                })
            }
            None => tile,
        });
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
                .child(div().flex().items_center().gap_1()
                    .when(!live, |el| el.child(div().text_size(px(11.))
                        .text_color(rgba(if disconnected { palette.danger } else { palette.tertiary }))
                        .child(status)))
                    .child({
                        let entity = panel.clone();
                        control("sensors-more", palette, move |_, cx| {
                            let _ = entity.update(cx, |state, cx| {
                                state.sensors_expanded = !state.sensors_expanded;
                                cx.notify();
                            });
                        })
                        .flex().items_center().gap_1().h(px(24.)).px_1().rounded(px(4.))
                        .text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgba(palette.accent))
                        .hover(move |el| el.bg(rgba(palette.hover)))
                        .child(if expanded { t("Свернуть", "Show less", "收起") } else { t("Все датчики", "All sensors", "全部传感器") })
                        .child(glyph(if expanded { "\u{e70e}" } else { "\u{e70d}" }, 10.))
                    })
                    .when(!metrics.is_empty(), |el| el.child(sensor_menu_button(
                        SensorOptions::All, options == Some(SensorOptions::All), panel.clone(), palette,
                    )))),
        )
        .child(
            palette
                .surface(div().flex().flex_col().rounded(px(palette.radius)))
                .overflow_hidden()
                .child(top)
                .child(line())
                .child(load_row)
                .when(expanded, |el| el.child(line()).child(bottom).child(line()).child(power_row)
                    .child(line()).child(cpu_power_row)),
        )
        .when_some(state.sensor_options, |el, popup| {
            el.child(sensor_popup(popup, metrics, panel, state.busy || disconnected, palette))
        })
}

/// A number whose changed digits roll in from above, like a flip clock: each character is its
/// own element keyed by position and value, so only the digits that changed animate (once).
fn rolling_number(key: &str, text: &str, palette: Palette, color: u32) -> Div {
    let mut row = div().flex().overflow_hidden().h(px(28.)).text_color(rgba(color));
    let len = text.chars().count();
    for (pos, ch) in text.chars().enumerate() {
        // Counted from the right, so a number gaining a digit keeps its units in place.
        let id = SharedString::from(format!("{key}:{}:{ch}", len - pos));
        row = row.child(
            div()
                .child(ch.to_string())
                .with_system_motion(id, Animation::new(Duration::from_millis(220)).with_easing(ease_out), |el, d| {
                    el.relative().top(px((1.0 - d) * -14.0)).opacity(0.25 + 0.75 * d)
                }),
        );
    }
    let _ = palette;
    row
}

fn telemetry_reading(
    label: &str,
    value: Option<String>,
    unit: &str,
    note: Option<String>,
    sensor: Option<(SensorColor, bool)>,
    options_button: Option<Stateful<Div>>,
    palette: Palette,
) -> Div {
    let has_value = value.is_some();
    let color = if has_value { palette.text } else { palette.tertiary };
    let number = rolling_number(label, &value.unwrap_or_else(|| "—".into()), palette, color);
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .px(px(12.))
        .py(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .min_h(px(24.))
                .when_some(sensor, |el, (color, _)| el.child(div().size(px(7.)).flex_none()
                    .rounded_full().bg(rgb(color.rgb(palette.dark)))))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgba(palette.muted))
                        .truncate()
                        .child(label.to_string()),
                )
                // Pinned to the tray: a small pin after the label.
                .when(sensor.is_some_and(|(_, shown)| shown), |el| el.child(div().flex_none()
                    .text_color(rgba(palette.accent)).child(glyph("\u{e718}", 10.))))
                .child(div().flex_1())
                .when_some(options_button, |el, button| el.child(button)),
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
                .when_some(note, |el, note| el.child(note)),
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
}

/// The HWND itself changes bounds, so DWM can keep the same frame throughout.
fn setup_window_chrome(window: &Window) {
    const DWMWA_TRANSITIONS_FORCEDISABLED: u32 = 3;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;
    if let Some(hwnd) = window_hwnd(window) {
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &1, 4);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND, 4);
        }
    }
    update_window_theme(window);
    refresh_window_effects(window);
}

fn update_window_theme(window: &Window) {
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    if let Some(hwnd) = window_hwnd(window) {
        let dark = u32::from(matches!(window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark));
        unsafe { let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, 4); }
    }
}

fn refresh_window_effects(window: &Window) {
    if let Ok(enabled) = windows::UI::ViewManagement::UISettings::new()
        .and_then(|settings| settings.AnimationsEnabled()) {
        ANIMATE_CONTROLS.store(enabled, Ordering::Relaxed);
    }
    apply_window_backdrop(window);
}

fn apply_window_backdrop(window: &Window) {
    let Some(hwnd) = window_hwnd(window) else { return };
    let composited = !matches!(std::env::var("GPUI_DISABLE_DIRECT_COMPOSITION").as_deref(), Ok("1" | "true"));
    const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
    const DWMSBT_NONE: u32 = 1;
    const DWMSBT_TRANSIENTWINDOW: u32 = 3;
    let enabled = composited && transparency_enabled();
    if BACKDROP.lock().unwrap_or_else(|e| e.into_inner())
        .is_some_and(|mode| (mode != Backdrop::Opaque) == enabled) { return; }
    // Keep GPUI's unblurred transparent gradient disabled. DWM owns the backdrop.
    let mode = if enabled
        && unsafe { DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &DWMSBT_TRANSIENTWINDOW, 4) } >= 0
    {
        Backdrop::Acrylic
    } else {
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &DWMSBT_NONE, 4);
        }
        Backdrop::Opaque
    };
    *BACKDROP.lock().unwrap_or_else(|e| e.into_inner()) = Some(mode);
}

fn flag_window(window: &Window, property: windows::core::PCWSTR) {
    use windows::Win32::Foundation::{HANDLE, HWND};
    use windows::Win32::UI::WindowsAndMessaging::SetPropW;
    if let Some(raw) = window_hwnd(window) {
        unsafe {
            let _ = SetPropW(HWND(raw as *mut _), property, Some(HANDLE(std::ptr::without_provenance_mut(1))));
        }
    }
}

fn is_foreground_window(window: &Window) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    window_hwnd(window).is_some_and(|hwnd| unsafe { GetForegroundWindow().0 as isize } == hwnd)
}

fn primary_tray_pointer_is_down() -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    if unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) } >= 0 {
        return false;
    }
    let Some(rect) = parse_tray_rect() else { return false };
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.is_ok()
        && (rect.left..rect.right).contains(&point.x)
        && (rect.top..rect.bottom).contains(&point.y)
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
    const ABE_LEFT: u32 = 0;
    const ABE_TOP: u32 = 1;
    const ABE_RIGHT: u32 = 2;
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

        let w = FLYOUT_WIDTH.min((right - left - EDGE_MARGIN * 2.0).max(360.0));
        let h = FLYOUT_HEIGHT.min((bottom - top - EDGE_MARGIN * 2.0).max(440.0));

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

        let clamp_x = |ideal: f32| ideal.clamp(left + EDGE_MARGIN, (right - w - EDGE_MARGIN).max(left + EDGE_MARGIN));
        let clamp_y = |ideal: f32| ideal.clamp(top + EDGE_MARGIN, (bottom - h - EDGE_MARGIN).max(top + EDGE_MARGIN));

        let (x, y) = match edge {
            ABE_LEFT => {
                let ideal_y = tray_rect
                    .map_or(bottom - h - EDGE_MARGIN, |r| ((r.top + r.bottom) as f32 / (2.0 * scale)) - h * 0.5);
                (left + EDGE_MARGIN, clamp_y(ideal_y))
            }
            ABE_RIGHT => {
                let ideal_y = tray_rect
                    .map_or(bottom - h - EDGE_MARGIN, |r| ((r.top + r.bottom) as f32 / (2.0 * scale)) - h * 0.5);
                (clamp_x(right - w - EDGE_MARGIN), clamp_y(ideal_y))
            }
            ABE_TOP => {
                let ideal_x = tray_rect
                    .map_or(right - w - EDGE_MARGIN, |r| ((r.left + r.right) as f32 / (2.0 * scale)) - w * 0.5);
                (clamp_x(ideal_x), top + EDGE_MARGIN)
            }
            _ => {
                let ideal_x = tray_rect
                    .map_or(right - w - EDGE_MARGIN, |r| ((r.left + r.right) as f32 / (2.0 * scale)) - w * 0.5);
                (clamp_x(ideal_x), clamp_y(bottom - h - EDGE_MARGIN))
            }
        };

        return Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    }

    let fallback = size(px(FLYOUT_WIDTH), px(FLYOUT_HEIGHT));
    cx.primary_display().map_or_else(
        || Bounds::centered(None, fallback, cx),
        |display| {
            let s = display.bounds();
            Bounds::new(
                point(
                    s.origin.x + (s.size.width - fallback.width - px(EDGE_MARGIN)).max(px(0.)),
                    s.origin.y + (s.size.height - fallback.height - px(60.)).max(px(0.)),
                ),
                fallback,
            )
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
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    let raw = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
    if raw == 0 {
        // The live pipe remains a lifetime signal if the user's token cannot open the host.
        return;
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw as *mut _) };
    let _ = std::thread::Builder::new()
        .name("host-watchdog".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            if unsafe { WaitForSingleObject(handle.as_raw_handle() as isize, INFINITE) } == 0 {
                std::process::exit(0);
            }
        });
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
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
    let managed = arg_value("--pipe").is_some();
    if managed && host_pipe().is_none() {
        std::process::exit(31);
    }
    watch_host_process();
    let capture = host_pid().is_none()
        && std::env::var_os("GRANDHONOR_KEEP_OPEN").is_some();
    // Machines without the Windows App Runtime retain the existing panel.
    #[cfg(feature = "winui")]
    if native::run(capture) {
        return;
    }
    if arg_value("--open-tab").as_deref() == Some("brightness") {
        let _ = exchange::<serde_json::Value>(grandhonor_core::protocol::BRIGHTNESS_BASE + 105);
        return;
    }
    Application::new().run(move |cx: &mut App| {
        let bounds = compute_taskbar_flyout_bounds(cx);
        cx.on_window_closed(|cx| cx.quit()).detach();

        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: false,
                show: false,
                window_min_size: Some(size(px(360.), px(440.))),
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
                position_hidden_window(window, bounds);
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    let startup = Instant::now();
                    let first_show = cx.observe_in(&cx.entity(), window, move |panel: &mut Panel, _, window, cx| {
                        if managed && panel.disconnected {
                            window.remove_window();
                        } else if (panel.snapshot.is_some() || panel.disconnected)
                            && (appearance_events::energy_saving().is_some() || startup.elapsed() >= INITIAL_POWER_POLICY_WAIT)
                        {
                            panel.show_initial_frame(window, cx, capture);
                        }
                    });
                    let timer = cx.background_executor().clone();
                    cx.spawn_in(window, async move |panel, cx| {
                        timer.timer(INITIAL_POWER_POLICY_WAIT).await;
                        let _ = panel.update_in(cx, |panel, _, cx| {
                            if panel.first_show.is_some() && (panel.snapshot.is_some() || panel.disconnected) {
                                cx.notify();
                            }
                        });
                        timer.timer(INITIAL_SNAPSHOT_WAIT.saturating_sub(startup.elapsed())).await;
                        let _ = panel.update_in(cx, |panel, window, cx| {
                            panel.show_initial_frame(window, cx, capture);
                        });
                    }).detach();
                    focus.focus(window);
                    // A single dismissal path serves titlebar, keyboard, and loss of activation.
                    let entity = cx.entity().downgrade();
                    window.on_window_should_close(cx, move |window, cx| {
                        entity.update(cx, |panel, cx| panel.begin_dismissal(window, cx)).is_err()
                    });
                    // GRANDHONOR_KEEP_OPEN=1 keeps it open (screenshots only).
                    cx.observe_window_activation(window, move |panel: &mut Panel, window, cx| {
                        if window.is_window_active() {
                            panel.was_active = true;
                            if panel.dismiss_after_busy && let Some(raw) = window_hwnd(window) {
                                use windows::Win32::Foundation::HWND;
                                use windows::Win32::UI::WindowsAndMessaging::RemovePropW;
                                unsafe {
                                    let _ = RemovePropW(HWND(raw as *mut _), windows::core::w!("GrandHonor.Panel.ClosingFromTrayClick"));
                                }
                            }
                            panel.dismiss_after_busy = false;
                            refresh_accent();
                            cx.notify();
                        } else if panel.was_active && !capture {
                            if primary_tray_pointer_is_down() {
                                flag_window(window, windows::core::w!("GrandHonor.Panel.ClosingFromTrayClick"));
                            }
                            if panel.busy {
                                panel.dismiss_after_busy = true;
                            } else {
                                panel.begin_dismissal(window, cx);
                            }
                        }
                    })
                    .detach();
                    cx.observe_window_appearance(window, |_, window, cx| {
                        update_window_theme(window);
                        cx.notify();
                    }).detach();
                    let mut panel = Panel {
                        telemetry_timer: None,
                        snapshot: None,
                        path: Vec::new(),
                        busy: false,
                        polling: false,
                        job_poll: false,
                        snapshot_dirty: false,
                        pending_command: None,
                        request_seq: 0,
                        host_slow: false,
                        dismiss_after_busy: false,
                        busy_command: None,
                        disconnected: false,
                        was_active: false,
                        monitor_foreground: managed,
                        focus,
                        keyboard_navigation: false,
                        motion: Motion::default(),
                        generation: 0,
                        nav_slide: None,
                        slider_drag: None,
                        slider_sent: None,
                        slider_active: false,
                        slider_bounds: Default::default(),
                        popup: None,
                        scroll: HashMap::new(),
                        spinner_frame: 0,
                        spinner_running: false,
                        restored: false,
                        pending_scroll: HashMap::new(),
                        stable: Stabilizer::default(),
                        sensors_expanded: false,
                        sensor_options: None,
                        reveal: None,
                        first_show: Some(first_show),
                    };
                    panel.request(0, cx);
                    appearance_events::observe(window, cx);
                    panel
                })
            },
        );
        if result.is_err() { std::process::exit(32); }
    });
}

fn position_hidden_window(window: &Window, bounds: Bounds<gpui::Pixels>) {
    use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, PostMessageW, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, WM_SIZE,
    };

    if let Some(hwnd) = window_hwnd(window) {
        let scale = window.scale_factor();
        let pixels = |dimension| (f32::from(dimension) * scale).round() as i32;
        unsafe {
            let hwnd = HWND(hwnd as *mut _);
            let _ = SetWindowPos(
                hwnd, None, pixels(bounds.origin.x), pixels(bounds.origin.y),
                pixels(bounds.size.width), pixels(bounds.size.height), SWP_NOACTIVATE | SWP_NOZORDER,
            );
            // GPUI cannot update its viewport from a synchronous resize inside open_window.
            // Deliver the final client size after the root view has been registered.
            let mut client = RECT::default();
            if GetClientRect(hwnd, &mut client).is_ok() {
                let size = (client.right as u32 & 0xffff) | ((client.bottom as u32) << 16);
                let _ = PostMessageW(Some(hwnd), WM_SIZE, WPARAM(0), LPARAM(size as isize));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str, children: Option<Vec<ControlItem>>) -> ControlItem {
        ControlItem { text: text.into(), help: None, badge: None, command: None, selected: false, children, kind: None, disabled: false }
    }

    #[test]
    fn windows_controls_transparency() {
        assert!(allow_transparency(true, true, false));
        assert!(!allow_transparency(true, true, true));
        assert!(!allow_transparency(false, true, false));
        assert!(!allow_transparency(true, false, false));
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
    fn the_presets_card_and_the_performance_tile_do_not_share_an_icon() {
        // A plug for the power-source presets card, a bolt for the Performance tile.
        assert_ne!(settings_cards::card_icon("plug"), profile_tile_symbol(Some("profile-performance")));
    }

    #[test]
    fn pages_inside_rows_and_after_same_named_headings_are_found() {
        let hour = item("From", Some(vec![item("23:00", None)]));
        let row = item("", Some(vec![hour, item("To", Some(vec![item("07:00", None)]))]));
        let heading = item("Plugged in", None);
        let page = item("Plugged in", Some(vec![item("Mode", None)]));
        let tab = vec![heading, row, page];
        // A page inside a text-less two-column row (night hours, backlight schedule).
        assert_eq!(find_page(&tab, "From").and_then(|p| p.children.as_ref()).map(Vec::len), Some(1));
        // The preset page wins over the processor profile heading with the same text.
        let found = find_page(&tab, "Plugged in").unwrap();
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
    fn power_readings_follow_each_sample_across_charge_discharge_and_gaps() {
        let mut stable = Stabilizer::default();
        let mut shown = |watts: Option<f64>| {
            stable.apply(TelemetrySummary { power_watts: watts, cpu_watts: watts, ..Default::default() }).power_watts
        };
        assert_eq!(shown(Some(50.0)), Some(50.0));
        // The old averaging still showed +29.7 W here, i.e. "charging".
        assert_eq!(shown(Some(-8.0)), Some(-8.0));
        assert_eq!(shown(Some(0.0)), Some(0.0));
        assert_eq!(shown(None), None);
        assert_eq!(shown(Some(12.34)), Some(12.34));
    }

    #[test]
    fn sensor_replies_preserve_freshness_without_repainting_identical_values() {
        let mut stable = Stabilizer::default();
        let mut current = TelemetrySummary::default();
        let sample = |ticks, percent| TelemetrySummary {
            sampled_ticks: Some(ticks),
            battery_percent: Some(percent),
            mode_label: "Balanced".into(),
            ..Default::default()
        };
        assert!(stable.update_readings(&mut current, sample(10, 70)));
        assert!(!stable.update_readings(&mut current, sample(12, 70)));
        assert_eq!(current.sampled_ticks, Some(12));
        assert!(!stable.update_readings(&mut current, sample(11, 69)));
        assert_eq!(current, sample(12, 70));
        assert!(stable.update_readings(&mut current, sample(12, 69)));
        assert_eq!(current, sample(12, 69));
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
}
