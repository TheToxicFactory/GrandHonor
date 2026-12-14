//! On-screen display: a rounded HUD that rises from the bottom edge for Fn keys
//! and firmware events (microphone, camera, keyboard light, touchpad, Fn lock, Windows key,
//! refresh rate, HONOR profile): a Windows 11 flyout plate in the system light or dark theme,
//! with a hairline stroke, a soft shadow and level bars in the Windows accent.
//!
//! Icons are the SVG files in `Assets/osd/` (24×24, 1.5 stroke, round caps), compiled in and
//! drawn as vectors with GDI+ anti-aliasing into a per-pixel-alpha layered window; labels use
//! Segoe UI Semibold (Microsoft YaHei UI for Chinese). All of this runs in GrandHonor.exe on one thread that sleeps in
//! `GetMessageW` between transitions. During motion the Windows compositor clock paces
//! presentation. The only timer expires the visible notice. DWM supplies the optional backdrop.

#[path = "osd_backdrop.rs"]
mod backdrop;
#[path = "osd_motion.rs"]
mod motion;

use self::motion::{Motion, Pose, STAGE_HEIGHT, STAGE_WIDTH};
use crate::settings;
use grandhonor_core::shadow::blur_shadow;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BI_RGB,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, ReleaseDC, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, GetMessageW,
    HTTRANSPARENT, HWND_TOPMOST, KillTimer, MSG, PostMessageW, RegisterClassExW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowPos,
    ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WM_APP, WM_NCHITTEST, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_core::{HSTRING, PCWSTR};

const WM_OSD_SHOW: u32 = WM_APP + 40;
const WM_OSD_REFRESH: u32 = WM_APP + 41;
const ENERGY_SAVER: windows_core::GUID = windows_core::GUID::from_u128(0x550e8400_e29b_41d4_a716_446655440000);
const BATTERY_SAVER: windows_core::GUID = windows_core::GUID::from_u128(0xe00958c0_c213_4ace_ac77_fecced2eeea5);
const TIMER_HOLD: usize = 1;
const WM_OSD_SUSPEND: u32 = WM_APP + 42;

// Windows 11 compositor clock. Only the OSD thread waits, and only during motion.
#[link(name = "dcomp")]
unsafe extern "system" {
    fn DCompositionWaitForCompositorClock(count: u32, handles: *const isize, timeout_ms: u32) -> i32;
}
const HOLD_MS: u32 = 2_500;
const FACE_CENTER_Y: f32 = 61.0;

/// HUD geometry in logical pixels (scaled by the monitor DPI).
const WIDTH: f32 = 248.0;
const HEIGHT: f32 = 54.0;
const ICON: f32 = 18.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Mic,
    MicOff,
    Camera,
    CameraOff,
    KeyboardLight,
    KeyboardOff,
    Touchpad,
    TouchpadOff,
    Lock,
    Unlock,
    WindowsKey,
    WindowsKeyOff,
    Display,
    Brightness,
    Performance,
    Balanced,
    Normal,
    Warning,
    Charger,
    Battery,
}

fn svg(icon: Icon) -> &'static str {
    match icon {
        Icon::Mic => include_str!("../../../Assets/osd/mic.svg"),
        Icon::MicOff => include_str!("../../../Assets/osd/mic-off.svg"),
        Icon::Camera => include_str!("../../../Assets/osd/camera.svg"),
        Icon::CameraOff => include_str!("../../../Assets/osd/camera-off.svg"),
        Icon::KeyboardLight => include_str!("../../../Assets/osd/keyboard-light.svg"),
        Icon::KeyboardOff => include_str!("../../../Assets/osd/keyboard-off.svg"),
        Icon::Touchpad => include_str!("../../../Assets/osd/touchpad.svg"),
        Icon::TouchpadOff => include_str!("../../../Assets/osd/touchpad-off.svg"),
        Icon::Lock => include_str!("../../../Assets/osd/lock.svg"),
        Icon::Unlock => include_str!("../../../Assets/osd/unlock.svg"),
        Icon::WindowsKey => include_str!("../../../Assets/osd/windows-key.svg"),
        Icon::WindowsKeyOff => include_str!("../../../Assets/osd/windows-key-off.svg"),
        Icon::Display => include_str!("../../../Assets/osd/display.svg"),
        Icon::Brightness => include_str!("../../../Assets/osd/brightness.svg"),
        Icon::Performance => include_str!("../../../Assets/osd/performance.svg"),
        Icon::Balanced => include_str!("../../../Assets/osd/balanced.svg"),
        Icon::Normal => include_str!("../../../Assets/osd/normal.svg"),
        Icon::Warning => include_str!("../../../Assets/osd/warning.svg"),
        Icon::Charger => include_str!("../../../Assets/osd/charger.svg"),
        Icon::Battery => include_str!("../../../Assets/osd/battery.svg"),
    }
}

struct Notice {
    icon: Icon,
    text: String,
    level: Option<Level>,
    subtitle: Option<&'static str>,
    key: Option<&'static str>,
}

impl Notice {
    fn new(icon: Icon, text: &str, level: Option<Level>) -> Self {
        Self { icon, text: text.into(), level, subtitle: None, key: None }
    }
}

#[derive(Clone, Copy)]
enum Level {
    Steps(u8, u8),
    Progress(f32),
    Percent(u8),
}

impl Level {
    fn fraction(self) -> Option<f32> {
        match self {
            Self::Steps(..) => None,
            Self::Progress(fraction) => Some(fraction),
            Self::Percent(value) => Some(f32::from(value) / 100.0),
        }
    }
}

type Fallback = std::sync::Arc<dyn Fn(&str, &str) + Send + Sync>;
static FALLBACK: std::sync::OnceLock<Fallback> = std::sync::OnceLock::new();

/// The tray notification used by `notify` when on-screen notices are off (set by tray.rs).
pub fn set_fallback(f: Fallback) {
    let _ = FALLBACK.set(f);
}

/// A notice about something the user did not just do (a reminder, a battery event): on screen,
/// or as a Windows notification when on-screen notices are off, so it is never lost.
pub fn notify(icon: Icon, text: &str) {
    if settings::osd_enabled() {
        show(icon, text, None);
    } else if let Some(f) = FALLBACK.get() {
        f("GrandHonor", text);
    }
}

/// A short title on screen and the full text as a Windows notification (when notifications
/// are on): the 172 px plate cannot hold a whole error message.
pub fn notify_detail(icon: Icon, title: &str, body: &str) {
    if settings::osd_enabled() {
        show(icon, title, None);
    }
    if (settings::notifications_enabled() || !settings::osd_enabled())
        && let Some(f) = FALLBACK.get()
    {
        f(title, body);
    }
}

/// Shows a notice for about 2.5 s. Non-blocking; does nothing when on-screen notices are off
/// (used to confirm the user's own actions; background events use `notify`).
pub fn show(icon: Icon, text: &str, level: Option<(u8, u8)>) {
    show_notice(Notice::new(icon, text, level.map(|(filled, total)| Level::Steps(filled, total))));
}

pub fn show_detail(icon: Icon, text: &str, subtitle: &'static str, key: Option<&'static str>) {
    show_notice(Notice { subtitle: Some(subtitle), key, ..Notice::new(icon, text, None) });
}

pub fn show_progress(icon: Icon, text: &str, fraction: f32) {
    show_notice(Notice::new(icon, text, Some(Level::Progress(fraction.clamp(0.0, 1.0)))));
}

pub fn show_percent(icon: Icon, text: &str, subtitle: &'static str, percent: u8) {
    show_notice(Notice {
        subtitle: Some(subtitle),
        ..Notice::new(icon, text, Some(Level::Percent(percent.min(100))))
    });
}

fn show_notice(notice: Notice) {
    if !settings::osd_enabled() {
        return;
    }
    let Some(hwnd) = window() else { return };
    let raw = Box::into_raw(Box::new(notice));
    unsafe {
        if PostMessageW(Some(hwnd), WM_OSD_SHOW, WPARAM(0), LPARAM(raw as isize)).is_err() {
            drop(Box::from_raw(raw));
        }
    }
}

fn window() -> Option<HWND> {
    use std::sync::Mutex;
    // Keep an outstanding handshake after timeout; a slow startup must not
    // create multiple windows. A disconnected sender permits a fresh attempt.
    static START: Mutex<Option<mpsc::Receiver<Option<isize>>>> = Mutex::new(None);
    static LIVE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    use std::sync::atomic::Ordering;
    let mut slot = START.try_lock().ok()?;
    let raw = LIVE.load(Ordering::Acquire);
    if raw != 0 { return Some(HWND(raw as *mut c_void)); }
    let first = slot.is_none();
    if first {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("osd".into()).stack_size(256 * 1024)
            .spawn(move || {
                run(tx, &LIVE);
                LIVE.store(0, Ordering::Release);
            }).ok()?;
        *slot = Some(rx);
    }
    let timeout = if first { Duration::from_millis(500) } else { Duration::ZERO };
    if !startup_finished(&mut slot, timeout) { return None; }
    let raw = LIVE.load(Ordering::Acquire);
    (raw != 0).then_some(HWND(raw as *mut c_void))
}

fn startup_finished<T>(slot: &mut Option<mpsc::Receiver<T>>, timeout: Duration) -> bool {
    if let Some(rx) = slot && matches!(rx.recv_timeout(timeout), Err(mpsc::RecvTimeoutError::Timeout)) {
        return false;
    }
    *slot = None;
    true
}

#[test]
fn worker_handshake_timeout_keeps_a_single_receiver() {
    let (tx, rx) = mpsc::channel();
    let mut slot = Some(rx);
    assert!(!startup_finished(&mut slot, Duration::ZERO));
    tx.send(1).unwrap();
    assert!(startup_finished(&mut slot, Duration::ZERO));
    assert!(slot.is_none());
    let (tx, rx) = mpsc::channel::<i32>();
    slot = Some(rx);
    drop(tx);
    assert!(startup_finished(&mut slot, Duration::ZERO));
    assert!(slot.is_none());
}

fn run(tx: mpsc::Sender<Option<isize>>, live: &std::sync::atomic::AtomicIsize) {
    unsafe {
        let mut token = 0usize;
        let input = GdiplusStartupInput { version: 1, callback: std::ptr::null_mut(), no_thread: 0, no_codecs: 1 };
        if GdiplusStartup(&mut token, &input, std::ptr::null_mut()) != 0 {
            let _ = tx.send(None);
            return;
        }
        let instance = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        let class = HSTRING::from("GrandHonorOsd");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            &class,
            &HSTRING::from("GrandHonor OSD"),
            WS_POPUP,
            0, 0, 1, 1,
            None, None, Some(instance), None,
        );
        let Ok(hwnd) = hwnd else {
            let _ = tx.send(None);
            return;
        };
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Power::{RegisterPowerSettingNotification, UnregisterPowerSettingNotification};
        use windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_WINDOW_HANDLE;
        let power = [ENERGY_SAVER, BATTERY_SAVER].map(|guid| {
            RegisterPowerSettingNotification(HANDLE(hwnd.0), &guid, DEVICE_NOTIFY_WINDOW_HANDLE).ok()
        });
        live.store(hwnd.0 as isize, std::sync::atomic::Ordering::Release);
        let _ = tx.send(Some(hwnd.0 as isize));
        let mut msg = MSG::default();
        use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, PM_REMOVE, WM_QUIT};
        'pump: loop {
            let moving = ACTIVE.with_borrow(|current| current.as_ref()
                .is_some_and(|a| a.motion.is_some() || a.fill.is_some()));
            if !moving {
                if GetMessageW(&mut msg, None, 0, 0).0 <= 0 { break; }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                continue;
            }

            // Bound the wait during display changes and avoid spinning on an unavailable clock.
            let start = Instant::now();
            if DCompositionWaitForCompositorClock(0, std::ptr::null(), 20) != 0 {
                std::thread::sleep(Duration::from_millis(16).saturating_sub(start.elapsed()));
            }
            // Apply queued wheel input before drawing without starving frames under sustained input.
            for _ in 0..16 {
                if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() { break; }
                if msg.message == WM_QUIT { break 'pump; }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            tick(hwnd);
        }
        for handle in power.into_iter().flatten() {
            let _ = UnregisterPowerSettingNotification(handle);
        }
    }
}

/// A DIB selected into a memory DC; created only when a notice changes or starts.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    size: SIZE,
    bits: *mut u32,
}

impl Surface {
    fn new(size: SIZE) -> Option<Self> {
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size.cx,
            biHeight: -size.cy,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let bmi = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        unsafe {
            let bitmap = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                return None;
            }
            let old = SelectObject(dc, HGDIOBJ(bitmap.0));
            let surface = Self { dc, bitmap, old, size, bits: bits.cast() };
            if old.is_invalid() {
                return None;
            }
            std::ptr::write_bytes(surface.bits, 0, surface.len());
            Some(surface)
        }
    }

    fn len(&self) -> usize {
        (self.size.cx * self.size.cy) as usize
    }

    unsafe fn graphics(&self) -> (*mut c_void, *mut c_void) {
        let mut image = std::ptr::null_mut();
        let mut graphics = std::ptr::null_mut();
        unsafe {
            GdipCreateBitmapFromScan0(self.size.cx, self.size.cy, self.size.cx * 4,
                PIXEL_FORMAT_32BPP_PARGB, self.bits.cast(), &mut image);
            GdipGetImageGraphicsContext(image, &mut graphics);
            GdipSetSmoothingMode(graphics, SMOOTHING_ANTIALIAS);
            GdipSetPixelOffsetMode(graphics, PIXEL_OFFSET_HIGH_QUALITY);
            GdipSetTextRenderingHint(graphics, TEXT_ANTIALIAS);
        }
        (image, graphics)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_invalid() {
                SelectObject(self.dc, self.old);
            }
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
        }
    }
}

struct Frame {
    plate: Surface,
    content: Surface,
    blurred_content: Option<Surface>,
    output: Surface,
    pos: POINT,
    scale: f32,
    look: Look,
    plate_frosted: Option<bool>,
}

// Retarget from the visible fill, keeping the number and capsule stationary.
#[derive(Clone, Copy)]
struct Fill { from: f32, to: f32, start: Instant }

impl Fill {
    fn sample(self, now: Instant) -> (f32, bool) {
        let t = (now.saturating_duration_since(self.start).as_secs_f32() / 0.085).min(1.0);
        (self.to + (self.from - self.to) * (1.0 - t).powi(3), t >= 1.0)
    }
}

struct Active {
    fill: Option<Fill>,
    notice: Box<Notice>,
    frame: Frame,
    motion: Option<Motion>,
    hide_at: Instant,
}

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
    static ENERGY_SAVING: Cell<bool> = const { Cell::new(true) };
    static SHADOW: RefCell<Option<(u32, bool, Vec<u8>)>> = const { RefCell::new(None) };
    static BACKDROP: RefCell<Option<backdrop::Backdrop>> = const { RefCell::new(None) };
    static BACKDROP_FAILED: Cell<bool> = const { Cell::new(false) };
}

fn alpha_blend(alpha: f32) -> BLENDFUNCTION {
    BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
        AlphaFormat: AC_SRC_ALPHA as u8,
    }
}

impl Frame {
    fn update_content(&mut self, notice: &Notice) {
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::GdiFlush();
            std::ptr::write_bytes(self.content.bits, 0, self.content.len());
            draw_content(&self.content, self.scale, &self.look, notice);
        }
    }

    // Only repaint the track during interpolation. Reuse glyphs, text and the glass.
    fn update_fill(&mut self, fraction: f32, subtitle: bool) {
        let rect = track_rect(&self.content, self.scale, subtitle);
        let stride = self.content.size.cx as usize;
        let left = (rect.x.floor() as usize).saturating_sub(1);
        let right = ((rect.x + rect.w).ceil() as usize + 1).min(stride);
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::GdiFlush();
            let pixels = std::slice::from_raw_parts_mut(self.content.bits, self.content.len());
            for row in pixels.chunks_exact_mut(stride).take((rect.y + rect.h).ceil() as usize + 1)
                .skip((rect.y.floor() as usize).saturating_sub(1)) {
                row[left..right].fill(0);
            }
            let (image, g) = self.content.graphics();
            draw_track(g, &self.look, rect, fraction);
            GdipDeleteGraphics(g);
            GdipDisposeImage(image);
        }
    }

    fn prepare_content_morph(&mut self) {
        let Some(blurred) = Surface::new(self.content.size) else { return };
        let width = self.content.size.cx as usize;
        let height = self.content.size.cy as usize;
        let radius = (self.scale * 1.5).round() as usize;
        // The text uses a separate premultiplied surface, so its blur doesn't soften the plate.
        // A 3x3 binomial kernel at 1.5 DIP gives the short morph its softened edge.
        let source = unsafe { std::slice::from_raw_parts(self.content.bits, self.content.len()) };
        let dest = unsafe { std::slice::from_raw_parts_mut(blurred.bits, blurred.len()) };
        for y in radius..height - radius {
            for x in radius..width - radius {
                let mut sums = [0u32; 4];
                for (dy, wy) in [(y - radius, 1), (y, 2), (y + radius, 1)] {
                    for (dx, wx) in [(x - radius, 1), (x, 2), (x + radius, 1)] {
                        let pixel = source[dy * width + dx];
                        for (i, sum) in sums.iter_mut().enumerate() {
                            *sum += ((pixel >> (i * 8)) & 255) * wx * wy;
                        }
                    }
                }
                dest[y * width + x] = sums.into_iter().enumerate().fold(0, |pixel, (i, value)| {
                    pixel | (((value + 8) / 16) << (i * 8))
                });
            }
        }
        self.blurred_content = Some(blurred);
    }

    fn composite(&mut self, pose: Pose, frosted: bool) {
        use windows::Win32::Graphics::Gdi::GdiFlush;
        // The DIB is flushed before CPU writes. DWM receives the resulting premultiplied surface.
        unsafe {
            let _ = GdiFlush();
            if self.plate_frosted != Some(frosted) {
                draw_plate(&self.plate, self.scale, &self.look, frosted);
                self.plate_frosted = Some(frosted);
            }
            let pixels = std::slice::from_raw_parts_mut(self.output.bits, self.output.len());
            pixels.fill(0);
            motion::paint_goo(pixels, self.output.size.cx as usize, self.scale, pose, self.look.blob);
        }
        let [y, sx, sy, opacity] = pose.face;
        if opacity <= 0.0 {
            return;
        }
        let width = self.output.size.cx;
        let height = self.output.size.cy;
        let x = width as f32 * (1.0 - sx) * 0.5;
        let y = (y - FACE_CENTER_Y * sy) * self.scale;
        let blend = |source: &Surface, opacity| unsafe {
            let _ = AlphaBlend(self.output.dc, x.round() as i32, y.round() as i32,
                (width as f32 * sx).round() as i32, (height as f32 * sy).round() as i32,
                source.dc, 0, 0, width, height, alpha_blend(opacity));
        };
        blend(&self.plate, opacity);
        if pose.content < 1.0 && let Some(blurred) = &self.blurred_content {
            let mix = ((1.0 - pose.content) / 0.45).clamp(0.0, 1.0);
            blend(blurred, opacity * pose.content * mix);
            blend(&self.content, opacity * pose.content * (1.0 - mix));
        } else {
            blend(&self.content, opacity * pose.content);
        }
    }

    fn show(&mut self, hwnd: HWND, pose: Pose) {
        let frosted = self.update_backdrop(hwnd, pose);
        self.composite(pose, frosted);
        unsafe {
            let screen = GetDC(None);
            let _ = UpdateLayeredWindow(
                hwnd, Some(screen), Some(&self.pos), Some(&self.output.size), Some(self.output.dc),
                Some(&POINT::default()), COLORREF(0), Some(&alpha_blend(1.0)), ULW_ALPHA,
            );
            ReleaseDC(None, screen);
        }
    }

    fn update_backdrop(&self, hwnd: HWND, pose: Pose) -> bool {
        BACKDROP.with_borrow_mut(|current| {
            if self.look.acrylic.is_none() || BACKDROP_FAILED.get() {
                current.take();
                return false;
            };
            let Some(shape) = self.backdrop_shape(pose) else {
                if let Some(window) = current { window.hide(); }
                return false;
            };
            if current.is_none() {
                current.take();
                *current = backdrop::Backdrop::new();
            }
            if current.as_mut().is_some_and(|window| window.show(hwnd, shape)) {
                return true;
            }
            current.take();
            BACKDROP_FAILED.set(true);
            false
        })
    }

    fn backdrop_shape(&self, pose: Pose) -> Option<backdrop::Shape> {
        let [y, sx, sy, opacity] = pose.face;
        let opacity = alpha_blend(opacity).SourceConstantAlpha;
        if opacity == 0 { return None; }
        let scaled_width = (WIDTH * self.scale).round();
        let scaled_height = (HEIGHT * self.scale).round();
        let stage_width = self.output.size.cx as f32;
        let stage_height = self.output.size.cy as f32;
        // Match the rounded AlphaBlend transform. Inset the integer window clip
        // inside the antialiased edge so the backdrop never shows beyond it.
        let left = self.pos.x as f32 + (stage_width * (1.0 - sx) * 0.5).round()
            + (stage_width - scaled_width) * 0.5 * sx;
        let top = self.pos.y as f32 + ((y - FACE_CENTER_Y * sy) * self.scale).round()
            + (FACE_CENTER_Y - HEIGHT * 0.5) * self.scale * sy;
        let bounds = RECT {
            left: left.ceil() as i32 + 1,
            top: top.ceil() as i32 + 1,
            right: (left + scaled_width * sx).floor() as i32 - 1,
            bottom: ((top + scaled_height * sy).floor() as i32 - 1)
                .min(self.pos.y + stage_height as i32),
        };
        (bounds.right > bounds.left && bounds.bottom > bounds.top).then_some(backdrop::Shape {
            bounds,
            corner_width: (scaled_height * sx).round() as i32,
            corner_height: (scaled_height * sy).round() as i32,
            opacity,
        })
    }
}

fn animations_enabled() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
    let mut enabled = 1i32;
    let _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut enabled).cast()), Default::default()) };
    enabled != 0
}

fn hide(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_HOLD);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    ACTIVE.with_borrow_mut(Option::take);
    BACKDROP.with_borrow_mut(Option::take);
    BACKDROP_FAILED.set(false);
    SHADOW.with_borrow_mut(Option::take);
}

fn tick(hwnd: HWND) {
    let finished_hiding = ACTIVE.with_borrow_mut(|current| {
        let Some(active) = current.as_mut() else { return false };
        if active.motion.is_none() && active.fill.is_none() { return false; }
        let now = Instant::now();
        let mut pose = Pose::SHOWN;
        if let Some(motion) = active.motion {
            let (next, done) = motion.sample(now);
            pose = next;
            if done {
                if motion.hiding() { return true; }
                active.motion = None;
                active.frame.blurred_content = None;
            }
        }
        if let Some(fill) = active.fill {
            let (value, done) = fill.sample(now);
            active.frame.update_fill(value, active.notice.subtitle.is_some());
            if done { active.fill = None; }
        }
        active.frame.show(hwnd, pose);
        false
    });
    if finished_hiding {
        hide(hwnd);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    use windows::Win32::System::Power::POWERBROADCAST_SETTING;
    use windows::Win32::UI::WindowsAndMessaging::{
        PBT_POWERSETTINGCHANGE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DWMCOLORIZATIONCOLORCHANGED,
        WM_POWERBROADCAST, WM_SETTINGCHANGE, WM_THEMECHANGED,
    };
    match msg {
        WM_OSD_SHOW => {
            let notice = unsafe { Box::from_raw(lparam.0 as *mut Notice) };
            let now = Instant::now();
            let notice = ACTIVE.with_borrow_mut(|current| {
                let Some(active) = current.as_mut().filter(|active| {
                    active.notice.icon == Icon::Brightness && notice.icon == Icon::Brightness
                }) else {
                    return Some(notice);
                };
                let previous = active.notice.level.and_then(Level::fraction);
                let next = notice.level.and_then(Level::fraction);
                let changed = previous != next || active.notice.text != notice.text
                    || active.notice.subtitle != notice.subtitle;
                if changed {
                    let from = active.fill.map(|fill| fill.sample(now).0).or(previous);
                    active.fill = from.zip(next).filter(|_| animations_enabled())
                        .map(|(from, to)| Fill { from, to, start: now });
                    active.frame.update_content(&notice);
                }
                if let Some(motion) = active.motion.filter(|motion| motion.hiding()) {
                    active.motion = Some(Motion::restore(motion.sample(now).0, now));
                }
                // The compositor tick presents the latest value once per frame.
                // A matching hardware readback only renews the hold.
                if changed && active.motion.is_none() && active.fill.is_none() {
                    active.frame.show(hwnd, Pose::SHOWN);
                }
                active.notice = notice;
                active.hide_at = now + Duration::from_millis(u64::from(HOLD_MS));
                unsafe { SetTimer(Some(hwnd), TIMER_HOLD, HOLD_MS, None); }
                None
            });
            let Some(notice) = notice else { return LRESULT(0) };
            let live_drag = matches!(notice.level, Some(Level::Progress(_)));
            let Some(mut frame) = (unsafe { render(&notice) }) else { return LRESULT(0) };
            ACTIVE.with_borrow_mut(|active| {
                let motion = if live_drag || !animations_enabled() {
                    None
                } else if let Some(active) = active {
                    let pose = active.motion.map_or(Pose::SHOWN, |motion| motion.sample(now).0);
                    Some(if active.motion.is_some_and(Motion::hiding) {
                        Motion::enter(Some(pose), now)
                    } else if notice.icon == Icon::Brightness {
                        Motion::restore(pose, now)
                    } else {
                        frame.prepare_content_morph();
                        Motion::pulse(pose, now)
                    })
                } else {
                    Some(Motion::enter(None, now))
                };
                frame.show(hwnd, motion.map_or(Pose::SHOWN, |motion| motion.sample(now).0));
                *active = Some(Active {
                    fill: None, notice, frame, motion, hide_at: now + Duration::from_millis(u64::from(HOLD_MS)),
                });
                unsafe {
                    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    SetTimer(Some(hwnd), TIMER_HOLD, HOLD_MS, None);
                }
            });
            LRESULT(0)
        }
        WM_POWERBROADCAST if wparam.0 == windows::Win32::UI::WindowsAndMessaging::PBT_APMSUSPEND as usize => {
            // Power broadcasts can re-enter a draw. Release surfaces on the next pump turn.
            unsafe { let _ = PostMessageW(Some(hwnd), WM_OSD_SUSPEND, WPARAM(0), LPARAM(0)); }
            LRESULT(1)
        }
        WM_OSD_REFRESH | WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DISPLAYCHANGE | WM_DPICHANGED
        | WM_DWMCOLORIZATIONCOLORCHANGED | WM_POWERBROADCAST => {
            if msg == WM_POWERBROADCAST && wparam.0 == PBT_POWERSETTINGCHANGE as usize
                && let Some(setting) = unsafe { (lparam.0 as *const POWERBROADCAST_SETTING).as_ref() }
                && setting.PowerSetting == ENERGY_SAVER && setting.DataLength == 4 {
                ENERGY_SAVING.set(unsafe { setting.Data.as_ptr().cast::<u32>().read_unaligned() } != 0);
            }
            let mut end_hide = false;
            ACTIVE.with(|current| {
                let Ok(mut current) = current.try_borrow_mut() else {
                    // A geometry update can synchronously re-enter the window procedure.
                    unsafe { let _ = PostMessageW(Some(hwnd), WM_OSD_REFRESH, WPARAM(0), LPARAM(0)); }
                    return;
                };
                let Some(active) = current.as_mut() else { return };
                active.fill = None;
                if !animations_enabled() && let Some(motion) = active.motion.take() {
                    end_hide = motion.hiding();
                }
                if !end_hide && let Some(mut frame) = unsafe { render(&active.notice) } {
                    if active.frame.blurred_content.is_some() && active.motion.is_some() {
                        frame.prepare_content_morph();
                    }
                    let now = Instant::now();
                    frame.show(hwnd, active.motion.map_or(Pose::SHOWN, |motion| motion.sample(now).0));
                    active.frame = frame;
                }
            });
            if end_hide { hide(hwnd); }
            if msg == WM_OSD_REFRESH { LRESULT(0) }
            else { unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) } }
        }
        WM_OSD_SUSPEND => {
            hide(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_HOLD => {
            let now = Instant::now();
            let at_deadline = ACTIVE.with_borrow(|current| current.as_ref().is_some_and(|active| active.hide_at <= now));
            if at_deadline {
                unsafe { let _ = KillTimer(Some(hwnd), TIMER_HOLD); }
                if animations_enabled() {
                    ACTIVE.with_borrow_mut(|current| {
                        if let Some(active) = current {
                            let pose = active.motion.map_or(Pose::SHOWN, |motion| motion.sample(now).0);
                            active.motion = Some(Motion::hide(pose, now));
                        }
                    });
                } else {
                    hide(hwnd);
                }
            } else {
                // A stale timer message can be delivered after a new hold was armed.
                ACTIVE.with_borrow(|current| {
                    if let Some(active) = current {
                        let wait = active.hide_at.saturating_duration_since(now).as_millis() + 1;
                        unsafe { SetTimer(Some(hwnd), TIMER_HOLD, wait as u32, None); }
                    }
                });
            }
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(monitor: isize, kind: u32, x: *mut u32, y: *mut u32) -> i32;
}

/// The label face, looked up once per script: Segoe UI Semibold (Windows 11's UI face in GDI+),
/// Microsoft YaHei UI for Chinese.
fn label_family(chinese: bool) -> *mut c_void {
    thread_local! {
        static FAMILIES: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0, 0]) };
    }
    FAMILIES.with(|slot| {
        let mut cached = slot.get();
        let ix = usize::from(chinese);
        if cached[ix] != 0 {
            return cached[ix] as *mut c_void;
        }
        let names: &[&str] = if chinese {
            &["Microsoft YaHei UI", "Segoe UI Semibold", "Segoe UI"]
        } else {
            &["Segoe UI Semibold", "Segoe UI"]
        };
        let mut family: *mut c_void = std::ptr::null_mut();
        unsafe {
            for name in names {
                let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
                if GdipCreateFontFamilyFromName(wide.as_ptr(), std::ptr::null_mut(), &mut family) == 0 {
                    break;
                }
                family = std::ptr::null_mut();
            }
        }
        // Kept for the life of the OSD thread.
        cached[ix] = family as usize;
        slot.set(cached);
        family
    })
}

/// Reads a value under HKEY_CURRENT_USER (the signed-in user; the host runs as that user).
fn user_value(subkey: &str, name: &str, flags: windows::Win32::System::Registry::REG_ROUTINE_FLAGS, buf: &mut [u8]) -> Option<usize> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegGetValueW};
    let mut len = buf.len() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(subkey),
            &HSTRING::from(name),
            flags,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    status.is_ok().then_some(len as usize)
}

/// Colours of the plate in the current system theme, as 0xAARRGGBB.
struct Look {
    light: bool,
    plate: u32,
    blob: u32,
    acrylic: Option<u32>,
    stroke: u32,
    ink: u32,
    accent: u32,
    accent_text: u32,
    divider: u32,
    rim: u32,
}

fn look() -> Look {
    look_for(None)
}

/// The plate colours for the system theme, or for a given one (`Some(true)` = light).
fn look_for(theme: Option<bool>) -> Look {
    use windows::Win32::Graphics::Gdi::{COLOR_HIGHLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor};
    use windows::Win32::System::Registry::RRF_RT_REG_DWORD;
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_REMOTESESSION, SPI_GETHIGHCONTRAST, SystemParametersInfoW,
    };
    let mut word = [0u8; 4];
    // Notices are part of the shell: they follow the Windows mode, not the app mode.
    let light = user_value(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        "SystemUsesLightTheme",
        RRF_RT_REG_DWORD,
        &mut word,
    )
    .is_some_and(|_| u32::from_le_bytes(word) != 0);
    let light = theme.unwrap_or(light);
    let accent = shell_accent(light);
    let accent_text = shell_accent_shade(light, true);
    let transparent = user_value(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        "EnableTransparency", RRF_RT_REG_DWORD, &mut word,
    ).is_none_or(|_| u32::from_le_bytes(word) != 0);
    let mut contrast = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    let contrast_known = unsafe {
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, contrast.cbSize, Some((&raw mut contrast).cast()), Default::default()).is_ok()
    };
    if theme.is_none() && contrast.dwFlags.contains(HCF_HIGHCONTRASTON) {
        let rgb = |entry| unsafe { colorref_rgb(GetSysColor(entry)) };
        let plate = 0xff00_0000 | rgb(COLOR_WINDOW);
        let ink = rgb(COLOR_WINDOWTEXT);
        let accent = rgb(COLOR_HIGHLIGHT);
        return Look {
            light, plate, blob: plate, acrylic: None, stroke: 0xff00_0000 | ink,
            ink, accent, accent_text: ink, divider: 0x7f00_0000 | ink, rim: 0,
        };
    }
    let mut status = windows::Win32::System::Power::SYSTEM_POWER_STATUS::default();
    let saver = ENERGY_SAVING.get()
        || unsafe { windows::Win32::System::Power::GetSystemPowerStatus(&mut status) }.is_err() || status.SystemStatusFlag != 0;
    let effects = windows::UI::ViewManagement::UISettings::new()
        .and_then(|settings| settings.AdvancedEffectsEnabled()).unwrap_or(false);
    let frosted = theme.is_none() && contrast_known && transparent && effects && !saver
        && unsafe { GetSystemMetrics(SM_REMOTESESSION) } == 0;
    if light {
        Look { light, plate: 0xFF_F4_F4_F4, blob: 0xFF_F4_F4_F4,
            acrylic: frosted.then_some(0xD0_F6_F6_F9), stroke: 0x1F_00_00_00,
            ink: 0x1B_1B_1B, accent, accent_text, divider: 0x14_00_00_00, rim: 0xD6_FF_FF_FF }
    } else {
        Look { light, plate: 0xFF_26_26_26, blob: 0xFF_26_26_26,
            acrylic: frosted.then_some(0xBF_22_22_26), stroke: 0x26_00_00_00,
            ink: 0xFF_FF_FF, accent, accent_text, divider: 0x17_FF_FF_FF, rim: 0x16_FF_FF_FF }
    }
}

fn colorref_rgb(color: u32) -> u32 {
    ((color & 0xFF) << 16) | (color & 0xFF00) | ((color >> 16) & 0xFF)
}

/// Windows uses the AccentPalette Light2 shade on dark, Dark1 on light.
pub(crate) fn shell_accent(light: bool) -> u32 {
    shell_accent_shade(light, false)
}

fn shell_accent_shade(light: bool, text: bool) -> u32 {
    use windows::Win32::System::Registry::RRF_RT_REG_BINARY;
    let mut palette = [0u8; 64];
    user_value(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent",
        "AccentPalette",
        RRF_RT_REG_BINARY,
        &mut palette,
    )
    .filter(|len| *len >= 32)
    .map(|_| {
        let at = match (light, text) {
            (true, false) => 16, (true, true) => 20, (false, false) => 4, (false, true) => 0,
        };
        (u32::from(palette[at]) << 16) | (u32::from(palette[at + 1]) << 8) | u32::from(palette[at + 2])
    })
    .unwrap_or(match (light, text) {
        (true, false) => 0x00_5F_B8, (true, true) => 0x00_4A_91,
        (false, false) => 0x60_CD_FF, (false, true) => 0x99_EB_FF,
    })
}

/// Draws the HUD into a premultiplied 32-bit bitmap positioned on the active monitor.
/// A Windows 11 flyout plate in the system theme with a hairline stroke and a soft shadow.
unsafe fn render(notice: &Notice) -> Option<Frame> {
    unsafe { render_with(notice, look(), None) }
}

/// `dpi` fixes the scale (an image for the documentation); without it the active monitor's.
unsafe fn render_with(notice: &Notice, look: Look, dpi: Option<u32>) -> Option<Frame> {
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor.0 as isize, 0, &mut dx, &mut dy);
        let dpi = dpi.unwrap_or(dx).max(96);
        let s = dpi as f32 / 96.0;
        let size = SIZE { cx: (STAGE_WIDTH * s).round() as i32, cy: (STAGE_HEIGHT * s).round() as i32 };
        let work = info.rcWork;
        let pos = POINT { x: work.left + (work.right - work.left - size.cx) / 2, y: work.bottom - size.cy };
        let plate_surface = Surface::new(size)?;
        let content = Surface::new(size)?;
        let output = Surface::new(size)?;
        draw_content(&content, s, &look, notice);
        Some(Frame {
            plate: plate_surface, content, blurred_content: None, output,
            pos, scale: s, look, plate_frosted: None,
        })
    }
}

unsafe fn draw_plate(plate_surface: &Surface, s: f32, look: &Look, frosted: bool) {
    let dpi = (s * 96.0).round() as u32;
    let size = plate_surface.size;
    let side = (WIDTH * s).round() as i32;
    let height = (HEIGHT * s).round() as i32;
    let f = side as f32;
    unsafe {
        let m = (size.cx - side) as f32 / 2.0;
        let top = (FACE_CENTER_Y - HEIGHT / 2.0) * s;
        let radius = height as f32 / 2.0;
        let (image, g) = plate_surface.graphics();
        let len = plate_surface.len() * 4;
        let cached = SHADOW.with_borrow(|slot| {
            let Some((cached_dpi, light, pixels)) = slot else { return false };
            if *cached_dpi != dpi || *light != look.light || pixels.len() != len {
                return false;
            }
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), plate_surface.bits.cast(), len);
            true
        });
        if !cached {
            let pixels = std::slice::from_raw_parts_mut(plate_surface.bits.cast::<u8>(), len);
            let shadows = if look.light {
                [(0x2E_00_00_00, 14.0, 10.0), (0x14_00_00_00, 2.0, 2.5)]
            } else {
                [(0x94_00_00_00, 16.0, 11.0), (0x57_00_00_00, 2.0, 2.5)]
            };
            let mut wide = vec![0u8; len];
            for (index, (color, dy, blur)) in shadows.into_iter().enumerate() {
                if index == 1 { pixels.fill(0); }
                let shadow = rounded_rect(m, top + dy * s, f, height as f32, radius);
                let mut fill = std::ptr::null_mut();
                GdipCreateSolidFill(color, &mut fill);
                GdipFillPath(g, fill, shadow);
                GdipDeleteBrush(fill);
                GdipDeletePath(shadow);
                GdipFlush(g, 1);
                blur_shadow(pixels, size.cx as usize, size.cy as usize, (blur * s).round() as usize);
                if index == 0 { wide.copy_from_slice(pixels); }
            }
            for (near, wide) in pixels.iter_mut().skip(3).step_by(4).zip(wide.iter().skip(3).step_by(4)) {
                *near = (u16::from(*near) + u16::from(*wide) * (255 - u16::from(*near)) / 255) as u8;
            }
            // CSS outer shadows are clipped by the border box, including translucent surfaces.
            for (index, alpha) in pixels.iter_mut().skip(3).step_by(4).enumerate() {
                let x = (index % size.cx as usize) as f32 + 0.5 - m - f * 0.5;
                let y = (index / size.cx as usize) as f32 + 0.5 - FACE_CENTER_Y * s;
                let distance = (x.abs() - (f * 0.5 - radius)).max(0.0).hypot(y);
                *alpha = (f32::from(*alpha) * (distance - radius + 0.5).clamp(0.0, 1.0)).round() as u8;
            }
            SHADOW.with_borrow_mut(|slot| *slot = Some((dpi, look.light, pixels.to_vec())));
        }

        // 2. The plate.
        let plate = rounded_rect(m + s * 0.5, top + s * 0.5, f - s, height as f32 - s, radius);
        let mut fill: *mut c_void = std::ptr::null_mut();
        let color = if frosted { look.acrylic.unwrap_or(look.plate) } else { look.plate };
        GdipCreateSolidFill(color, &mut fill);
        GdipFillPath(g, fill, plate);
        GdipDeleteBrush(fill);

        // 3. Hairline stroke, as on Windows 11 flyouts.
        let mut stroke: *mut c_void = std::ptr::null_mut();
        GdipCreatePen1(look.stroke, s.max(1.0), UNIT_PIXEL, &mut stroke);
        GdipDrawPath(g, stroke, plate);
        GdipDeletePen(stroke);
        GdipDeletePath(plate);
        let mut rim = std::ptr::null_mut();
        GdipCreatePen1(look.rim, s.max(1.0), UNIT_PIXEL, &mut rim);
        let mut path = std::ptr::null_mut();
        GdipCreatePath(0, &mut path);
        let inset = 1.5 * s;
        let diameter = height as f32 - 2.0 * inset;
        GdipAddPathArc(path, m + inset, top + inset, diameter, diameter, 225.0, 45.0);
        GdipAddPathArc(path, m + f - inset - diameter, top + inset, diameter, diameter, 270.0, 45.0);
        GdipDrawPath(g, rim, path);
        GdipDeletePath(path);
        GdipDeletePen(rim);

        GdipDeleteGraphics(g);
        GdipDisposeImage(image);
    }
}

fn track_rect(content: &Surface, s: f32, subtitle: bool) -> RectF {
    let width = (WIDTH * s).round();
    let x = (content.size.cx as f32 - width) * 0.5 + 56.0 * s;
    let y = (FACE_CENTER_Y - HEIGHT / 2.0 + if subtitle { 42.0 } else { 39.0 }) * s;
    RectF { x, y, w: width - 73.0 * s, h: 4.0 * s }
}

unsafe fn draw_track(g: *mut c_void, look: &Look, rect: RectF, fraction: f32) {
    let RectF { x, y, w: width, h } = rect;
    unsafe {
        let filled = width * fraction;
        for (w, color) in [(width, look.divider), (filled, 0xFF_00_00_00 | look.accent)] {
            if w <= 0.0 {
                continue;
            }
            let mut brush: *mut c_void = std::ptr::null_mut();
            GdipCreateSolidFill(color, &mut brush);
            let path = rounded_rect(x, y, w, h, h.min(w) / 2.0);
            GdipFillPath(g, brush, path);
            GdipDeletePath(path);
            GdipDeleteBrush(brush);
        }
    }
}

unsafe fn draw_content(content: &Surface, s: f32, look: &Look, notice: &Notice) {
    let f = (WIDTH * s).round();
    let m = (content.size.cx as f32 - f) * 0.5;
    let top = (FACE_CENTER_Y - HEIGHT / 2.0) * s;
    let ink = look.ink;
    unsafe {
        let (image, g) = content.graphics();

        // 4. The icon, scaled from its 24×24 grid.
        let k = ICON * s / 24.0;
        let ox = m + 20.0 * s;
        let oy = top + (HEIGHT - ICON) * 0.5 * s;
        let icon_background = rounded_rect(ox - 7.0 * s, oy - 7.0 * s, 32.0 * s, 32.0 * s, 16.0 * s);
        let mut icon_fill: *mut c_void = std::ptr::null_mut();
        GdipCreateSolidFill(0x29_00_00_00 | look.accent, &mut icon_fill);
        GdipFillPath(g, icon_fill, icon_background);
        GdipDeleteBrush(icon_fill);
        GdipDeletePath(icon_background);
        let mut pen: *mut c_void = std::ptr::null_mut();
        GdipCreatePen1(0xFF_00_00_00 | look.accent, 1.8 * k, UNIT_PIXEL, &mut pen);
        GdipSetPenStartCap(pen, LINE_CAP_ROUND);
        GdipSetPenEndCap(pen, LINE_CAP_ROUND);
        GdipSetPenLineJoin(pen, LINE_JOIN_ROUND);
        for (d, filled) in path_data(svg(notice.icon)) {
            let path = build_path(&parse_path(d), k, ox, oy);
            if filled {
                let mut fill = std::ptr::null_mut();
                GdipCreateSolidFill(0xFF_00_00_00 | look.accent, &mut fill);
                GdipFillPath(g, fill, path);
                GdipDeleteBrush(fill);
            } else {
                GdipDrawPath(g, pen, path);
            }
            GdipDeletePath(path);
        }
        GdipDeletePen(pen);

        // 5. Label to the right of the icon; reserve a line below it for levels.
        let chinese = grandhonor_core::locale::language() == grandhonor_core::locale::AppLanguage::Chinese;
        let family = label_family(chinese);
        let mut font: *mut c_void = std::ptr::null_mut();
        GdipCreateFont(family, 13.0 * s, 0, UNIT_PIXEL, &mut font);
        // Typographic format: natural letter spacing (the default one pads every glyph).
        let mut typographic: *mut c_void = std::ptr::null_mut();
        GdipStringFormatGetGenericTypographic(&mut typographic);
        let mut format: *mut c_void = std::ptr::null_mut();
        GdipCloneStringFormat(typographic, &mut format);
        GdipDeleteStringFormat(typographic);
        GdipSetStringFormatAlign(format, 0); // StringAlignmentNear
        GdipSetStringFormatLineAlign(format, STRING_ALIGN_CENTER);
        GdipSetStringFormatFlags(format, 0x1000); // NoWrap
        GdipSetStringFormatTrimming(format, 3); // EllipsisCharacter
        let mut text_brush: *mut c_void = std::ptr::null_mut();
        GdipCreateSolidFill(0xFF_00_00_00 | ink, &mut text_brush);
        let label_left = m + 56.0 * s;
        let (label_top, label_height) = match (notice.subtitle, notice.level) {
            (Some(_), Some(_)) => (6.0 * s, 18.0 * s),
            (Some(_), None) => (9.0 * s, 21.0 * s),
            (None, Some(_)) => (3.0 * s, 34.0 * s),
            (None, None) => (0.0, (HEIGHT * s).round()),
        };
        let label_top = top + label_top;
        let percent = match notice.level {
            Some(Level::Percent(percent)) => Some(format!("{percent}%")),
            _ => None,
        };
        let detail = percent.as_deref().or(notice.key);
        let detail_width = if detail.is_some() { 38.0 * s } else { 0.0 };
        let content_width = f - 73.0 * s;
        let rect = RectF { x: label_left, y: label_top, w: content_width - detail_width, h: label_height };
        let text: Vec<u16> = notice.text.encode_utf16().collect();
        GdipDrawString(g, text.as_ptr(), text.len() as i32, font, &rect, format, text_brush);
        GdipDeleteBrush(text_brush);
        if let Some(detail) = detail {
            let text: Vec<u16> = detail.encode_utf16().collect();
            let detail = RectF { x: rect.x + rect.w, w: detail_width, ..rect };
            GdipSetStringFormatAlign(format, 2); // StringAlignmentFar
            GdipCreateSolidFill(0xFF_00_00_00 | look.accent_text, &mut text_brush);
            GdipDrawString(g, text.as_ptr(), text.len() as i32, font, &detail, format, text_brush);
            GdipDeleteBrush(text_brush);
        }
        if let Some(subtitle) = notice.subtitle {
            let text: Vec<u16> = subtitle.encode_utf16().collect();
            let subtitle = RectF { y: label_top + label_height, h: 14.0 * s, w: content_width, ..rect };
            let mut secondary: *mut c_void = std::ptr::null_mut();
            GdipCreateFont(family, 11.5 * s, 0, UNIT_PIXEL, &mut secondary);
            GdipSetStringFormatAlign(format, 0);
            GdipCreateSolidFill(0xB0_00_00_00 | ink, &mut text_brush);
            GdipDrawString(g, text.as_ptr(), text.len() as i32, secondary, &subtitle, format, text_brush);
            GdipDeleteBrush(text_brush);
            GdipDeleteFont(secondary);
        }
        GdipDeleteStringFormat(format);
        GdipDeleteFont(font);

        // 6. Segments for hardware levels, a continuous bar for playback position.
        if let Some(Level::Steps(filled, total)) = notice.level && total > 0 {
            let slot = content_width / f32::from(total);
            let gap = (5.0 * s).min(slot * 0.2);
            let seg_w = (24.0 * s).min(slot - gap);
            let seg_h = 4.0 * s;

            let y = top + 39.0 * s;
            for i in 0..total {
                let x = label_left + i as f32 * (seg_w + gap);
                let color = if i < filled { 0xFF_00_00_00 | look.accent } else { look.divider };
                let mut brush: *mut c_void = std::ptr::null_mut();
                GdipCreateSolidFill(color, &mut brush);
                let bar = rounded_rect(x, y, seg_w, seg_h, seg_h / 2.0);
                GdipFillPath(g, brush, bar);
                GdipDeletePath(bar);
                GdipDeleteBrush(brush);
            }
        } else if let Some(fraction) = notice.level.and_then(Level::fraction) {
            draw_track(g, look, track_rect(content, s, notice.subtitle.is_some()), fraction);
        }

        GdipDeleteGraphics(g);
        GdipDisposeImage(image);
    }
}

unsafe fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut c_void {
    let mut path: *mut c_void = std::ptr::null_mut();
    let d = (r * 2.0).min(w).min(h);
    unsafe {
        GdipCreatePath(0, &mut path);
        GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
    }
    path
}

// ---- SVG path data -------------------------------------------------------------------------

/// The geometry and fill of each path in the bundled SVGs.
fn path_data(svg: &str) -> impl Iterator<Item = (&str, bool)> {
    svg.split("<path ").skip(1).filter_map(|element| {
        let (attributes, _) = element.split_once('>')?;
        let (_, data) = attributes.split_once(" d=\"").or_else(|| {
            attributes.strip_prefix("d=\"").map(|data| ("", data))
        })?;
        let (data, _) = data.split_once('"')?;
        Some((data, attributes.contains("fill=\"currentColor\"")))
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

/// Parses SVG path data (M L H V C S A Z, absolute and relative) into moves, lines and cubics.
fn parse_path(d: &str) -> Vec<Seg> {
    let mut out = Vec::new();
    let bytes = d.as_bytes();
    let mut i = 0;
    let mut cmd = b'M';
    let (mut x, mut y, mut sx, mut sy) = (0f32, 0f32, 0f32, 0f32);
    let mut last_c2: Option<(f32, f32)> = None;

    let skip = |i: &mut usize| {
        while *i < bytes.len() && (bytes[*i] == b' ' || bytes[*i] == b',' || bytes[*i] == b'\n') {
            *i += 1;
        }
    };
    let number = |i: &mut usize| -> Option<f32> {
        skip(i);
        let start = *i;
        if *i < bytes.len() && (bytes[*i] == b'-' || bytes[*i] == b'+') {
            *i += 1;
        }
        let mut dot = false;
        while *i < bytes.len() && (bytes[*i].is_ascii_digit() || (bytes[*i] == b'.' && !dot)) {
            dot |= bytes[*i] == b'.';
            *i += 1;
        }
        d.get(start..*i)?.parse().ok()
    };
    let flag = |i: &mut usize| -> Option<bool> {
        skip(i);
        let v = *bytes.get(*i)?;
        *i += 1;
        Some(v == b'1')
    };

    loop {
        skip(&mut i);
        if i >= bytes.len() {
            break;
        }
        if bytes[i].is_ascii_alphabetic() {
            cmd = bytes[i];
            i += 1;
            if cmd == b'z' || cmd == b'Z' {
                out.push(Seg::Close);
                x = sx;
                y = sy;
                last_c2 = None;
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let (bx, by) = if rel { (x, y) } else { (0.0, 0.0) };
        match cmd.to_ascii_uppercase() {
            b'M' => {
                let (Some(nx), Some(ny)) = (number(&mut i), number(&mut i)) else { break };
                x = bx + nx;
                y = by + ny;
                sx = x;
                sy = y;
                out.push(Seg::Move(x, y));
                cmd = if rel { b'l' } else { b'L' };
                last_c2 = None;
            }
            b'L' => {
                let (Some(nx), Some(ny)) = (number(&mut i), number(&mut i)) else { break };
                x = bx + nx;
                y = by + ny;
                out.push(Seg::Line(x, y));
                last_c2 = None;
            }
            b'H' => {
                let Some(nx) = number(&mut i) else { break };
                x = bx + nx;
                out.push(Seg::Line(x, y));
                last_c2 = None;
            }
            b'V' => {
                let Some(ny) = number(&mut i) else { break };
                y = by + ny;
                out.push(Seg::Line(x, y));
                last_c2 = None;
            }
            b'C' => {
                let v: Option<Vec<f32>> = (0..6).map(|_| number(&mut i)).collect();
                let Some(v) = v else { break };
                let seg = Seg::Cubic(bx + v[0], by + v[1], bx + v[2], by + v[3], bx + v[4], by + v[5]);
                last_c2 = Some((bx + v[2], by + v[3]));
                x = bx + v[4];
                y = by + v[5];
                out.push(seg);
            }
            b'S' => {
                let v: Option<Vec<f32>> = (0..4).map(|_| number(&mut i)).collect();
                let Some(v) = v else { break };
                let (c1x, c1y) = last_c2.map_or((x, y), |(cx, cy)| (2.0 * x - cx, 2.0 * y - cy));
                out.push(Seg::Cubic(c1x, c1y, bx + v[0], by + v[1], bx + v[2], by + v[3]));
                last_c2 = Some((bx + v[0], by + v[1]));
                x = bx + v[2];
                y = by + v[3];
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rot)) = (number(&mut i), number(&mut i), number(&mut i)) else { break };
                let (Some(large), Some(sweep)) = (flag(&mut i), flag(&mut i)) else { break };
                let (Some(nx), Some(ny)) = (number(&mut i), number(&mut i)) else { break };
                let (ex, ey) = (bx + nx, by + ny);
                arc_to_cubics(&mut out, (x, y), (rx, ry), rot, large, sweep, (ex, ey));
                x = ex;
                y = ey;
                last_c2 = None;
            }
            _ => break,
        }
    }
    out
}

/// SVG elliptical arc → cubic Béziers (SVG 1.1 implementation notes, F.6).
fn arc_to_cubics(out: &mut Vec<Seg>, p1: (f32, f32), r: (f32, f32), rot_deg: f32, large: bool, sweep: bool, p2: (f32, f32)) {
    let (mut rx, mut ry) = (r.0.abs(), r.1.abs());
    if rx == 0.0 || ry == 0.0 || p1 == p2 {
        out.push(Seg::Line(p2.0, p2.1));
        return;
    }
    let phi = rot_deg.to_radians();
    let (sin, cos) = phi.sin_cos();
    let dx = (p1.0 - p2.0) / 2.0;
    let dy = (p1.1 - p2.1) / 2.0;
    let x1 = cos * dx + sin * dy;
    let y1 = -sin * dx + cos * dy;
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let sign = if large == sweep { -1.0 } else { 1.0 };
    let coef = sign * (num / den).max(0.0).sqrt();
    let cx1 = coef * rx * y1 / ry;
    let cy1 = -coef * ry * x1 / rx;
    let cx = cos * cx1 - sin * cy1 + (p1.0 + p2.0) / 2.0;
    let cy = sin * cx1 + cos * cy1 + (p1.1 + p2.1) / 2.0;
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let theta1 = angle(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut delta = angle((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    if !sweep && delta > 0.0 {
        delta -= std::f32::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f32::consts::TAU;
    }
    let n = (delta.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = delta / n as f32;
    let t = 4.0 / 3.0 * (step / 4.0).tan();
    let map = |ux: f32, uy: f32| (cx + rx * cos * ux - ry * sin * uy, cy + rx * sin * ux + ry * cos * uy);
    for k in 0..n {
        let a1 = theta1 + step * k as f32;
        let a2 = a1 + step;
        let (s1, c1) = a1.sin_cos();
        let (s2, c2) = a2.sin_cos();
        let q1 = map(c1 - t * s1, s1 + t * c1);
        let q2 = map(c2 + t * s2, s2 - t * c2);
        let end = map(c2, s2);
        out.push(Seg::Cubic(q1.0, q1.1, q2.0, q2.1, end.0, end.1));
    }
}

unsafe fn build_path(segs: &[Seg], k: f32, ox: f32, oy: f32) -> *mut c_void {
    let mut path: *mut c_void = std::ptr::null_mut();
    let tx = |v: f32| ox + v * k;
    let ty = |v: f32| oy + v * k;
    unsafe {
        GdipCreatePath(0, &mut path);
        let (mut cx, mut cy) = (0f32, 0f32);
        for seg in segs {
            match *seg {
                Seg::Move(x, y) => {
                    GdipStartPathFigure(path);
                    cx = x;
                    cy = y;
                }
                Seg::Line(x, y) => {
                    GdipAddPathLine(path, tx(cx), ty(cy), tx(x), ty(y));
                    cx = x;
                    cy = y;
                }
                Seg::Cubic(a, b, c, d, x, y) => {
                    GdipAddPathBezier(path, tx(cx), ty(cy), tx(a), ty(b), tx(c), ty(d), tx(x), ty(y));
                    cx = x;
                    cy = y;
                }
                Seg::Close => {
                    GdipClosePathFigure(path);
                }
            }
        }
    }
    path
}

// ---- GDI+ flat API (gdiplus.dll ships with every Windows) -----------------------------------

#[repr(C)]
struct GdiplusStartupInput {
    version: u32,
    callback: *mut c_void,
    no_thread: i32,
    no_codecs: i32,
}


#[repr(C)]
struct RectF {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;
const SMOOTHING_ANTIALIAS: i32 = 4;
const PIXEL_OFFSET_HIGH_QUALITY: i32 = 2;
const TEXT_ANTIALIAS: i32 = 4;
const UNIT_PIXEL: i32 = 2;
const LINE_CAP_ROUND: i32 = 2;
const LINE_JOIN_ROUND: i32 = 2;
const STRING_ALIGN_CENTER: i32 = 1;

#[link(name = "gdiplus")]
unsafe extern "system" {
    fn GdiplusStartup(token: *mut usize, input: *const GdiplusStartupInput, output: *mut c_void) -> i32;
    fn GdipCreateBitmapFromScan0(w: i32, h: i32, stride: i32, format: i32, scan0: *mut c_void, bitmap: *mut *mut c_void) -> i32;
    fn GdipGetImageGraphicsContext(image: *mut c_void, graphics: *mut *mut c_void) -> i32;
    fn GdipSetSmoothingMode(g: *mut c_void, mode: i32) -> i32;
    fn GdipSetPixelOffsetMode(g: *mut c_void, mode: i32) -> i32;
    fn GdipSetTextRenderingHint(g: *mut c_void, hint: i32) -> i32;
    fn GdipCreatePath(fill_mode: i32, path: *mut *mut c_void) -> i32;
    fn GdipStartPathFigure(path: *mut c_void) -> i32;
    fn GdipClosePathFigure(path: *mut c_void) -> i32;
    fn GdipAddPathLine(path: *mut c_void, x1: f32, y1: f32, x2: f32, y2: f32) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn GdipAddPathBezier(path: *mut c_void, x1: f32, y1: f32, x2: f32, y2: f32, x3: f32, y3: f32, x4: f32, y4: f32) -> i32;
    fn GdipAddPathArc(path: *mut c_void, x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32) -> i32;
    fn GdipDeletePath(path: *mut c_void) -> i32;
    fn GdipCreateSolidFill(argb: u32, brush: *mut *mut c_void) -> i32;
    fn GdipDeleteBrush(brush: *mut c_void) -> i32;
    fn GdipFillPath(g: *mut c_void, brush: *mut c_void, path: *mut c_void) -> i32;
    fn GdipCreatePen1(argb: u32, width: f32, unit: i32, pen: *mut *mut c_void) -> i32;
    fn GdipSetPenStartCap(pen: *mut c_void, cap: i32) -> i32;
    fn GdipSetPenEndCap(pen: *mut c_void, cap: i32) -> i32;
    fn GdipSetPenLineJoin(pen: *mut c_void, join: i32) -> i32;
    fn GdipDeletePen(pen: *mut c_void) -> i32;
    fn GdipDrawPath(g: *mut c_void, pen: *mut c_void, path: *mut c_void) -> i32;
    fn GdipCreateFontFamilyFromName(name: *const u16, collection: *mut c_void, family: *mut *mut c_void) -> i32;
    fn GdipCreateFont(family: *mut c_void, size: f32, style: i32, unit: i32, font: *mut *mut c_void) -> i32;
    fn GdipDeleteFont(font: *mut c_void) -> i32;
    fn GdipStringFormatGetGenericTypographic(format: *mut *mut c_void) -> i32;
    fn GdipCloneStringFormat(format: *mut c_void, clone: *mut *mut c_void) -> i32;
    fn GdipSetStringFormatAlign(format: *mut c_void, align: i32) -> i32;
    fn GdipSetStringFormatLineAlign(format: *mut c_void, align: i32) -> i32;
    fn GdipSetStringFormatFlags(format: *mut c_void, flags: i32) -> i32;
    fn GdipSetStringFormatTrimming(format: *mut c_void, trimming: i32) -> i32;
    fn GdipDeleteStringFormat(format: *mut c_void) -> i32;
    fn GdipDrawString(g: *mut c_void, text: *const u16, len: i32, font: *mut c_void, rect: *const RectF, format: *mut c_void, brush: *mut c_void) -> i32;
    fn GdipDeleteGraphics(g: *mut c_void) -> i32;
    fn GdipFlush(g: *mut c_void, intention: i32) -> i32;
    fn GdipDisposeImage(image: *mut c_void) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICONS: [Icon; 20] = [Icon::Mic, Icon::MicOff, Icon::Camera, Icon::CameraOff, Icon::KeyboardLight, Icon::KeyboardOff,
            Icon::Touchpad, Icon::TouchpadOff, Icon::Lock, Icon::Unlock, Icon::WindowsKey, Icon::WindowsKeyOff,
            Icon::Display, Icon::Brightness, Icon::Performance, Icon::Balanced, Icon::Normal,
            Icon::Warning, Icon::Charger, Icon::Battery];

    #[test]
    fn every_marker_survives_both_themes_and_scaling() {
        #[link(name = "gdiplus")]
        unsafe extern "system" { fn GdiplusShutdown(token: usize); }
        let mut token = 0usize;
        let input = GdiplusStartupInput { version: 1, callback: std::ptr::null_mut(), no_thread: 0, no_codecs: 1 };
        assert_eq!(unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) }, 0);
        for dpi in [96, 120, 144, 168, 192] {
            for light in [false, true] {
                let mut shapes = std::collections::HashSet::new();
                for icon in ICONS {
                    let notice = Notice::new(icon, "", None);
                    let frame = unsafe { render_with(&notice, look_for(Some(light)), Some(dpi)) }.unwrap();
                    let surface = &frame.content;
                    let pixels = unsafe { std::slice::from_raw_parts(surface.bits, surface.len()) };
                    let stride = surface.size.cx as usize;
                    let s = frame.scale;
                    let cx = (stride as f32 * 0.5 - (WIDTH * 0.5 - 29.0) * s).round() as usize;
                    let cy = (FACE_CENTER_Y * s).round() as usize;
                    let radius = (12.0 * s).round() as usize;
                    let mut mask = Vec::new();
                    for y in cy - radius..cy + radius {
                        for x in cx - radius..cx + radius {
                            if pixels[y * stride + x] >> 24 > 128 {
                                assert!(x.abs_diff(cx) < radius && y.abs_diff(cy) < radius);
                                mask.push((x, y));
                            }
                        }
                    }
                    assert!(mask.len() > 15, "missing {icon:?} at {dpi} dpi, light={light}");
                    assert!(shapes.insert(mask), "duplicate {icon:?} at {dpi} dpi, light={light}");
                }
            }
        }
        unsafe { GdiplusShutdown(token) };
    }

    #[test]
    fn parses_every_icon() {
        for icon in ICONS
        {
            let paths: Vec<_> = path_data(svg(icon)).collect();
            assert!(!paths.is_empty(), "{icon:?}");
            for (d, _) in paths {
                let segs = parse_path(d);
                assert!(matches!(segs.first(), Some(Seg::Move(..))), "{icon:?}: {d}");
                assert!(segs.len() >= 2, "{icon:?}: {d}");
            }
        }
    }

    #[test]
    fn arc_ends_at_target() {
        let segs = parse_path("M12 3a3 3 0 0 0-3 3");
        let Some(Seg::Cubic(.., x, y)) = segs.last().copied() else { panic!() };
        assert!((x - 9.0).abs() < 1e-3 && (y - 6.0).abs() < 1e-3);
    }
}

/// Draws sample notices in the dark and the light theme onto a backdrop and saves them as a
/// 24-bit BMP (the documentation image; nothing is shown on screen).
pub fn sheet(path: &std::path::Path) -> Result<(), String> {
    use grandhonor_core::locale::t;
    let samples = [
        Notice { subtitle: Some(t("Звук недоступен приложениям", "Apps receive no sound", "应用程序听不到声音")), key: Some("F7"),
            ..Notice::new(Icon::MicOff, t("Микрофон выключен", "Microphone off", "麦克风已关闭"), None) },
        Notice::new(Icon::KeyboardLight, t("Подсветка: слабая", "Keyboard light: low", "键盘背光：低"), Some(Level::Steps(1, 2))),
        Notice::new(Icon::Display, t("120 Гц", "120 Hz", "120 Hz"), None),
        Notice { subtitle: Some(t("Встроенный дисплей", "Built-in display", "内置显示器")),
            ..Notice::new(Icon::Brightness, t("Яркость экрана", "Display brightness", "屏幕亮度"), Some(Level::Percent(68))) },
        Notice { subtitle: Some(t("От сети", "Plugged in", "已接通电源")),
            ..Notice::new(Icon::Performance, t("Производительность", "Performance", "性能"), None) },
    ];
    unsafe {
        let mut token = 0usize;
        let input = GdiplusStartupInput { version: 1, callback: std::ptr::null_mut(), no_thread: 0, no_codecs: 1 };
        if GdiplusStartup(&mut token, &input, std::ptr::null_mut()) != 0 {
            return Err("GDI+ did not start".into());
        }
        let mut tiles: Vec<(usize, usize, Vec<u8>)> = Vec::new();
        for light in [false, true] {
            for notice in &samples {
                let mut frame = render_with(notice, look_for(Some(light)), Some(144)).ok_or("render failed")?;
                frame.composite(Pose::SHOWN, false);
                let _ = windows::Win32::Graphics::Gdi::GdiFlush();
                let pixels = std::slice::from_raw_parts(frame.output.bits.cast::<u8>(), frame.output.len() * 4).to_vec();
                tiles.push((frame.output.size.cx as usize, frame.output.size.cy as usize, pixels));
            }
        }
        let cell_width = tiles.iter().map(|tile| tile.0).max().unwrap_or(0);
        let gap = 12usize;
        let (cols, rows) = (samples.len(), 2usize);
        let width = cols * cell_width + (cols + 1) * gap;
        let tile_height = tiles[0].1;
        let height = rows * tile_height + (rows + 1) * gap;
        let mut canvas = vec![0u8; width * height * 3];
        // Backdrops in the spirit of the Windows 11 wallpapers: deep blue under dark, pale under light.
        for y in 0..height {
            let row = (y >= height / 2) as usize;
            let (top, bottom) = if row == 0 { ([0x3a, 0x2a, 0x1c], [0x6b, 0x45, 0x26]) } else { ([0xf2, 0xe6, 0xd8], [0xe0, 0xc8, 0xa8]) };
            let t = (y % (height / 2)) as f32 / (height / 2) as f32;
            for x in 0..width {
                let at = (y * width + x) * 3;
                for c in 0..3 {
                    canvas[at + c] = (top[c] as f32 + (bottom[c] as f32 - top[c] as f32) * t) as u8;
                }
            }
        }
        for (index, &(side, _, ref pixels)) in tiles.iter().enumerate() {
            let (col, row) = (index % cols, index / cols);
            let ox = gap + col * (cell_width + gap) + (cell_width - side) / 2;
            let oy = gap + row * (tile_height + gap);
            for y in 0..tile_height {
                for x in 0..side {
                    let src = (y * side + x) * 4;
                    let alpha = pixels[src + 3] as u32;
                    let at = ((oy + y) * width + ox + x) * 3;
                    for c in 0..3 {
                        let dst = canvas[at + c] as u32;
                        canvas[at + c] = (pixels[src + c] as u32 + dst * (255 - alpha) / 255).min(255) as u8;
                    }
                }
            }
        }
        // Bottom-up 24-bit BMP with rows padded to 4 bytes.
        let stride = (width * 3 + 3) & !3;
        let mut file = Vec::with_capacity(54 + stride * height);
        let size = (54 + stride * height) as u32;
        file.extend_from_slice(b"BM");
        file.extend_from_slice(&size.to_le_bytes());
        file.extend_from_slice(&[0; 4]);
        file.extend_from_slice(&54u32.to_le_bytes());
        file.extend_from_slice(&40u32.to_le_bytes());
        file.extend_from_slice(&(width as i32).to_le_bytes());
        file.extend_from_slice(&(height as i32).to_le_bytes());
        file.extend_from_slice(&1u16.to_le_bytes());
        file.extend_from_slice(&24u16.to_le_bytes());
        file.extend_from_slice(&[0; 24]);
        for y in (0..height).rev() {
            let row = &canvas[y * width * 3..(y + 1) * width * 3];
            file.extend_from_slice(row);
            file.extend(std::iter::repeat_n(0u8, stride - width * 3));
        }
        std::fs::write(path, file).map_err(|e| e.to_string())
    }
}
