//! On-screen display: a rounded HUD next to the active monitor’s taskbar edge for Fn keys
//! and firmware events (microphone, camera, keyboard light, touchpad, Fn lock, Windows key,
//! refresh rate, HONOR profile): a Windows 11 flyout plate in the system light or dark theme,
//! with a hairline stroke, a soft shadow and level bars in the Windows accent.
//!
//! Icons are the SVG files in `Assets/osd/` (24×24, 1.5 stroke, round caps), compiled in and
//! drawn as vectors with GDI+ anti-aliasing into a per-pixel-alpha layered window; labels use
//! Segoe UI Semibold (Microsoft YaHei UI for Chinese). All of this runs in GrandHonor.exe on one thread that sleeps in
//! `GetMessageW` while nothing is shown: no GPU device, no extra process, timers only while a
//! notice is visible.

use crate::settings;
use grandhonor_core::shadow::blur_shadow;
use grandhonor_core::ui_state::{infer_taskbar_edge, place_at_edge, TaskbarEdge, WorkArea};
use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::{OnceLock, mpsc};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BI_RGB,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, MonitorFromPoint, ReleaseDC, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{ABM_GETTASKBARPOS, APPBARDATA, SHAppBarMessage};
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
const TIMER_HOLD: usize = 1;
const HOLD_MS: u32 = 1_500;
/// Animations are timed in milliseconds and stepped on every DWM frame (`DwmFlush`), so they
/// run at the display rate: 120 steps per second on a 120 Hz panel, 60 on a 60 Hz one.
const FADE_IN_MS: f32 = 260.0;
const FADE_OUT_MS: f32 = 240.0;
const RISE: f32 = 36.0; // logical px the HUD rises while appearing

/// HUD geometry in logical pixels (scaled by the monitor DPI).
const WIDTH: f32 = 264.0;
const HEIGHT: f32 = 68.0;
const ICON: f32 = 28.0;
const ICON_TOP: f32 = 20.0;
const LIFT: f32 = 16.0; // distance of the overlay from the taskbar edge
const MARGIN: f32 = 24.0; // transparent room around the plate for its shadow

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
}

#[derive(Clone, Copy)]
enum Level {
    Steps(u8, u8),
    Progress(f32),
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

/// Shows a notice for about 1.5 s. Non-blocking; does nothing when on-screen notices are off
/// (used to confirm the user's own actions; background events use `notify`).
pub fn show(icon: Icon, text: &str, level: Option<(u8, u8)>) {
    show_notice(icon, text, level.map(|(filled, total)| Level::Steps(filled, total)));
}

pub fn show_progress(icon: Icon, text: &str, fraction: f32) {
    show_notice(icon, text, Some(Level::Progress(fraction.clamp(0.0, 1.0))));
}

fn show_notice(icon: Icon, text: &str, level: Option<Level>) {
    if !settings::osd_enabled() {
        return;
    }
    let Some(hwnd) = window() else { return };
    let raw = Box::into_raw(Box::new(Notice { icon, text: text.to_string(), level }));
    unsafe {
        if PostMessageW(Some(hwnd), WM_OSD_SHOW, WPARAM(0), LPARAM(raw as isize)).is_err() {
            drop(Box::from_raw(raw));
        }
    }
}

fn window() -> Option<HWND> {
    static HWND_RAW: OnceLock<Option<isize>> = OnceLock::new();
    let raw = HWND_RAW.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("osd".into())
            .stack_size(256 * 1024)
            .spawn(move || run(tx))
            .ok()?;
        rx.recv().ok().flatten()
    });
    raw.map(|h| HWND(h as *mut c_void))
}

fn run(tx: mpsc::Sender<Option<isize>>) {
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
        let _ = tx.send(Some(hwnd.0 as isize));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// The rendered frame kept while a notice is visible (the fade re-blends it).
struct Frame {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    pos: POINT,
    size: SIZE,
    alpha: u8,
    /// Device pixels of the entrance animation, directed away from the taskbar edge.
    rise: POINT,
    /// The premultiplied BGRA pixels (owned by `bitmap`).
    bits: *mut c_void,
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

thread_local! {
    static FRAME: RefCell<Option<Frame>> = const { RefCell::new(None) };
    static PROGRESS_SHADOW: RefCell<Option<(u32, Vec<u8>)>> = const { RefCell::new(None) };
}

fn blend(hwnd: HWND, frame: &Frame) {
    blend_at(hwnd, frame, frame.pos);
}

fn blend_at(hwnd: HWND, frame: &Frame, pos: POINT) {
    let bf = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: frame.alpha,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let src = POINT::default();
    unsafe {
        let screen = GetDC(None);
        let _ = UpdateLayeredWindow(
            hwnd, Some(screen), Some(&pos), Some(&frame.size), Some(frame.dc), Some(&src),
            COLORREF(0), Some(&bf), ULW_ALPHA,
        );
        ReleaseDC(None, screen);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_OSD_SHOW => {
            let notice = unsafe { Box::from_raw(lparam.0 as *mut Notice) };
            let was_visible = FRAME.with(|slot| slot.borrow().is_some());
            let progress = matches!(notice.level, Some(Level::Progress(_)));
            if !progress {
                PROGRESS_SHADOW.with(|slot| slot.borrow_mut().take());
            }
            if let Some(frame) = unsafe { render(&notice) } {
                FRAME.with(|slot| *slot.borrow_mut() = Some(frame));
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_HOLD);
                    if !was_visible || !progress {
                        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    }
                }
                if was_visible || progress {
                    // A drag follows the next input frame immediately.
                    FRAME.with(|slot| {
                        if let Some(frame) = slot.borrow().as_ref() {
                            blend(hwnd, frame);
                        }
                    });
                } else {
                    FRAME.with(|slot| {
                        if let Some(frame) = slot.borrow_mut().as_mut() {
                            frame.alpha = 0;
                            blend(hwnd, frame);
                        }
                    });
                    unsafe { let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE); }
                    animate(hwnd, true);
                }
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    SetTimer(Some(hwnd), TIMER_HOLD, HOLD_MS, None);
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_HOLD => {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_HOLD);
            }
            if animate(hwnd, false) {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                // Free the bitmap: nothing is kept while the HUD is hidden.
                FRAME.with(|slot| slot.borrow_mut().take());
                PROGRESS_SHADOW.with(|slot| slot.borrow_mut().take());
            }
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmFlush() -> i32;
}

/// Fades the HUD in (rising on a light spring) or out (sinking slightly), one step per DWM
/// frame. A fade-out stops early and returns false when a new notice arrives, so the next one
/// appears without waiting.
fn animate(hwnd: HWND, appear: bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{PM_NOREMOVE, PeekMessageW};
    let total = if appear { FADE_IN_MS } else { FADE_OUT_MS };
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};
    let mut enabled = 1i32;
    let _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut enabled).cast()), Default::default()) };
    let start = std::time::Instant::now();
    let finished = loop {
        let t = if enabled == 0 { 1.0 } else { (start.elapsed().as_secs_f32() * 1000.0 / total).min(1.0) };
        let fade = 1.0 - (1.0 - t).powi(3);
        let (level, travel) = if appear {
            // Back-out spring: a ≈4 % overshoot above the resting place, then settle.
            let x = t - 1.0;
            let spring = 1.0 + 2.2 * x * x * x + 1.2 * x * x;
            (fade, 1.0 - spring)
        } else {
            (1.0 - t * t, t * t)
        };
        let stop = FRAME.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(frame) = slot.as_mut() else { return true };
            frame.alpha = (level.clamp(0.0, 1.0) * 255.0).round() as u8;
            let offset = POINT {
                x: (travel * frame.rise.x as f32).round() as i32,
                y: (travel * frame.rise.y as f32).round() as i32,
            };
            // Shape the cached pixels; text and icons retain their original sampling.
            if t < 1.0 {
                use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
                let openness = if appear { fade } else { 1.0 - t * t };
                let width = frame.size.cx;
                let height = frame.size.cy;
                let inset_x = (0.43 * width as f32 * (1.0 - openness)) as i32;
                let inset_y = (0.33 * height as f32 * (1.0 - openness)) as i32;
                unsafe {
                    let radius = height - 2 * inset_y;
                    let region = CreateRoundRectRgn(inset_x, inset_y, width-inset_x, height-inset_y, radius, radius);
                    if !region.0.is_null() && SetWindowRgn(hwnd, Some(region), false) == 0 {
                        let _ = DeleteObject(region.into());
                    }
                }
            }
            blend_at(hwnd, frame, POINT { x: frame.pos.x + offset.x, y: frame.pos.y + offset.y });
            false
        });
        if stop || t >= 1.0 {
            break true;
        }
        {
            let mut msg = MSG::default();
            if unsafe { PeekMessageW(&mut msg, Some(hwnd), WM_OSD_SHOW, WM_OSD_SHOW, PM_NOREMOVE) }.as_bool() {
                break false;
            }
        }
        if unsafe { DwmFlush() } < 0 {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    };
    unsafe { windows::Win32::Graphics::Gdi::SetWindowRgn(hwnd, None, false); }
    finished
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
    plate: u32,
    stroke: u32,
    ink: u32,
    accent: u32,
}

fn look() -> Look {
    look_for(None)
}

/// The plate colours for the system theme, or for a given one (`Some(true)` = light).
fn look_for(theme: Option<bool>) -> Look {
    use windows::Win32::System::Registry::{RRF_RT_REG_BINARY, RRF_RT_REG_DWORD};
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
    // AccentPalette: eight RGBA colours, Light3 … Dark3; Windows uses Light2 on dark, Dark1 on light.
    let mut palette = [0u8; 64];
    let accent = user_value(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent",
        "AccentPalette",
        RRF_RT_REG_BINARY,
        &mut palette,
    )
    .filter(|len| *len >= 32)
    .map(|_| {
        let at = if light { 16 } else { 4 };
        (u32::from(palette[at]) << 16) | (u32::from(palette[at + 1]) << 8) | u32::from(palette[at + 2])
    })
    .unwrap_or(if light { 0x00_5F_B8 } else { 0x60_CD_FF });
    let transparent = user_value(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        "EnableTransparency", RRF_RT_REG_DWORD, &mut word,
    ).is_some_and(|_| u32::from_le_bytes(word) != 0);
    let alpha = if transparent { 0xeb00_0000 } else { 0xff00_0000 };
    if light {
        Look { plate: alpha | 0x00_F9_F9_F9, stroke: 0x1F_00_00_00, ink: 0x1B_1B_1B, accent }
    } else {
        Look { plate: alpha | 0x00_2C_2C_2C, stroke: 0x24_FF_FF_FF, ink: 0xFF_FF_FF, accent }
    }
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
        let compact = notice.level.is_none() && notice.text.chars().count() <= 14;
        let width = if compact { 214.0 } else { WIDTH };
        let work = info.rcWork;
        if work.right <= work.left || work.bottom <= work.top { return None; }
        let s = (dpi as f32 / 96.0)
            .min((work.right - work.left) as f32 / (width + 2.0 * (MARGIN + LIFT)))
            .min((work.bottom - work.top) as f32 / (HEIGHT + 2.0 * (MARGIN + LIFT)));
        let side = (width * s).round() as i32;
        let margin = (MARGIN * s).round() as i32;
        let full = side + 2 * margin;
        let height = (HEIGHT * s).round() as i32;
        let rows = height + 2 * margin;
        let area = |r: windows::Win32::Foundation::RECT| WorkArea {
            left: r.left as f32, top: r.top as f32, right: r.right as f32, bottom: r.bottom as f32,
        };
        let mut bar = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
        // ABM also handles an auto-hidden primary taskbar, where rcWork has no gap.
        // Other monitors fall back to their own work-area inset, never the primary's edge.
        let has_bar = SHAppBarMessage(ABM_GETTASKBARPOS, &mut bar) != 0
            && bar.rc.right > bar.rc.left && bar.rc.bottom > bar.rc.top
            && MonitorFromPoint(POINT { x: (bar.rc.left + bar.rc.right) / 2, y: (bar.rc.top + bar.rc.bottom) / 2 }, MONITOR_DEFAULTTONEAREST) == monitor;
        let edge = if has_bar { TaskbarEdge::from_code(bar.uEdge) }
            else { infer_taskbar_edge(area(info.rcMonitor), area(work)) };
        let placement = place_at_edge(area(work), (full as f32, rows as f32), LIFT * s, edge, None);
        let pos = POINT { x: placement.x.round() as i32, y: placement.y.round() as i32 };
        let travel = (RISE * s).round() as i32;
        let rise = match edge {
            TaskbarEdge::Top => POINT { x: 0, y: -travel },
            TaskbarEdge::Left => POINT { x: -travel, y: 0 },
            TaskbarEdge::Right => POINT { x: travel, y: 0 },
            TaskbarEdge::Bottom => POINT { x: 0, y: travel },
        };

        let ink: u32 = look.ink;

        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: full,
            biHeight: -rows,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let bmi = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, HGDIOBJ(bitmap.0));
        let len = (full * rows * 4) as usize;
        let progress = matches!(notice.level, Some(Level::Progress(_)));
        let cached = progress && PROGRESS_SHADOW.with(|slot| {
            let slot = slot.borrow();
            let Some((cached_dpi, pixels)) = slot.as_ref() else { return false };
            if *cached_dpi != dpi || pixels.len() != len {
                return false;
            }
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast(), len);
            true
        });
        if !cached {
            std::ptr::write_bytes(bits.cast::<u8>(), 0, len);
        }

        let mut image: *mut c_void = std::ptr::null_mut();
        GdipCreateBitmapFromScan0(full, rows, full * 4, PIXEL_FORMAT_32BPP_PARGB, bits, &mut image);
        let mut g: *mut c_void = std::ptr::null_mut();
        GdipGetImageGraphicsContext(image, &mut g);
        GdipSetSmoothingMode(g, SMOOTHING_ANTIALIAS);
        GdipSetPixelOffsetMode(g, PIXEL_OFFSET_HIGH_QUALITY);
        GdipSetInterpolationMode(g, INTERPOLATION_HIGH_QUALITY_BILINEAR);
        GdipSetTextRenderingHint(g, TEXT_ANTIALIAS);

        let f = side as f32;
        let m = margin as f32;
        let radius = height as f32 / 2.0;

        // 1. Drop shadow: the plate shape, lower by 8 px, blurred on the CPU.
        if !cached {
            let shadow = rounded_rect(m, m + 5.0 * s, f, height as f32, radius);
            let mut shadow_fill: *mut c_void = std::ptr::null_mut();
            GdipCreateSolidFill(0x59_00_00_00, &mut shadow_fill);
            GdipFillPath(g, shadow_fill, shadow);
            GdipDeleteBrush(shadow_fill);
            GdipDeletePath(shadow);
            GdipFlush(g, 1);
            let pixels = std::slice::from_raw_parts_mut(bits.cast(), len);
            blur_shadow(pixels, full as usize, rows as usize, (6.0 * s).round() as usize);
            if progress {
                PROGRESS_SHADOW.with(|slot| *slot.borrow_mut() = Some((dpi, pixels.to_vec())));
            }
        }

        // 2. The plate.
        let plate = rounded_rect(m + 0.5, m + 0.5, f - 1.0, height as f32 - 1.0, radius);
        let mut fill: *mut c_void = std::ptr::null_mut();
        GdipCreateSolidFill(look.plate, &mut fill);
        GdipFillPath(g, fill, plate);
        GdipDeleteBrush(fill);

        // 3. Hairline stroke, as on Windows 11 flyouts.
        let mut stroke: *mut c_void = std::ptr::null_mut();
        GdipCreatePen1(look.stroke, s.max(1.0), UNIT_PIXEL, &mut stroke);
        GdipDrawPath(g, stroke, plate);
        GdipDeletePen(stroke);
        GdipDeletePath(plate);

        // 4. The icon, scaled from its 24×24 grid.
        let k = ICON * s / 24.0;
        let ox = m + 18.0 * s;
        let oy = m + ICON_TOP * s;
        let mut pen: *mut c_void = std::ptr::null_mut();
        GdipCreatePen1(0xFF_00_00_00 | ink, 1.5 * k, UNIT_PIXEL, &mut pen);
        GdipSetPenStartCap(pen, LINE_CAP_ROUND);
        GdipSetPenEndCap(pen, LINE_CAP_ROUND);
        GdipSetPenLineJoin(pen, LINE_JOIN_ROUND);
        for d in path_data(svg(notice.icon)) {
            let path = build_path(&parse_path(d), k, ox, oy);
            GdipDrawPath(g, pen, path);
            GdipDeletePath(path);
        }
        GdipDeletePen(pen);

        // 5. Label to the right of the icon; reserve a line below it for levels.
        let chinese = grandhonor_core::locale::language() == grandhonor_core::locale::AppLanguage::Chinese;
        let family = label_family(chinese);
        let mut font: *mut c_void = std::ptr::null_mut();
        GdipCreateFont(family, 14.0 * s, 0, UNIT_PIXEL, &mut font);
        // Typographic format: natural letter spacing (the default one pads every glyph).
        let mut typographic: *mut c_void = std::ptr::null_mut();
        GdipStringFormatGetGenericTypographic(&mut typographic);
        let mut format: *mut c_void = std::ptr::null_mut();
        GdipCloneStringFormat(typographic, &mut format);
        GdipDeleteStringFormat(typographic);
        GdipSetStringFormatAlign(format, 0); // StringAlignmentNear
        GdipSetStringFormatLineAlign(format, STRING_ALIGN_CENTER);
        let mut text_brush: *mut c_void = std::ptr::null_mut();
        GdipCreateSolidFill(0xF0_00_00_00 | ink, &mut text_brush);
        let label_left = m + 60.0 * s;
        let label_top = m + if notice.level.is_some() { 5.0 * s } else { 0.0 };
        let label_height = if notice.level.is_some() { 43.0 * s } else { height as f32 };
        let rect = RectF { x: label_left, y: label_top, w: f - 80.0 * s, h: label_height };
        let text: Vec<u16> = notice.text.encode_utf16().collect();
        GdipDrawString(g, text.as_ptr(), text.len() as i32, font, &rect, format, text_brush);
        GdipDeleteBrush(text_brush);
        GdipDeleteStringFormat(format);
        GdipDeleteFont(font);

        // 6. Segments for hardware levels, a continuous bar for playback position.
        if let Some(Level::Steps(filled, total)) = notice.level && total > 0 {
            let slot = rect.w / f32::from(total);
            let gap = (5.0 * s).min(slot * 0.2);
            let seg_w = (24.0 * s).min(slot - gap);
            let seg_h = 5.0 * s;

            let y = label_top + label_height + 2.0 * s;
            for i in 0..total {
                let x = label_left + i as f32 * (seg_w + gap);
                let color = if i < filled { 0xFF_00_00_00 | look.accent } else { 0x3D_00_00_00 | ink };
                let mut brush: *mut c_void = std::ptr::null_mut();
                GdipCreateSolidFill(color, &mut brush);
                let bar = rounded_rect(x, y, seg_w, seg_h, seg_h / 2.0);
                GdipFillPath(g, brush, bar);
                GdipDeletePath(bar);
                GdipDeleteBrush(brush);
            }
        } else if let Some(Level::Progress(fraction)) = notice.level {
            let width = rect.w;
            let x = label_left;
            let y = label_top + label_height + 2.0 * s;
            let h = 5.0 * s;
            let filled = width * fraction;
            for (w, color) in [(width, 0x3D_00_00_00 | ink), (filled, 0xFF_00_00_00 | look.accent)] {
                if w <= 0.0 {
                    continue;
                }
                let mut brush: *mut c_void = std::ptr::null_mut();
                GdipCreateSolidFill(color, &mut brush);
                let path = rounded_rect(x, y, w, h, h / 2.0);
                GdipFillPath(g, brush, path);
                GdipDeletePath(path);
                GdipDeleteBrush(brush);
            }
        }

        GdipDeleteGraphics(g);
        GdipDisposeImage(image);
        Some(Frame { dc, bitmap, old, pos, size: SIZE { cx: full, cy: rows }, alpha: 255, rise, bits })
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

/// The `d` attributes of every `<path>` in an SVG file.
fn path_data(svg: &str) -> impl Iterator<Item = &str> {
    svg.split(" d=\"").skip(1).filter_map(|rest| rest.split('"').next())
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
const INTERPOLATION_HIGH_QUALITY_BILINEAR: i32 = 6;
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
    fn GdipDeleteStringFormat(format: *mut c_void) -> i32;
    fn GdipDrawString(g: *mut c_void, text: *const u16, len: i32, font: *mut c_void, rect: *const RectF, format: *mut c_void, brush: *mut c_void) -> i32;
    fn GdipDeleteGraphics(g: *mut c_void) -> i32;
    fn GdipFlush(g: *mut c_void, intention: i32) -> i32;
    fn GdipSetInterpolationMode(g: *mut c_void, mode: i32) -> i32;
    fn GdipDisposeImage(image: *mut c_void) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_icon() {
        for icon in [Icon::Mic, Icon::MicOff, Icon::Camera, Icon::CameraOff, Icon::KeyboardLight, Icon::KeyboardOff,
            Icon::Touchpad, Icon::TouchpadOff, Icon::Lock, Icon::Unlock, Icon::WindowsKey, Icon::WindowsKeyOff,
            Icon::Display, Icon::Performance, Icon::Balanced, Icon::Normal, Icon::Warning, Icon::Charger, Icon::Battery]
        {
            let paths: Vec<_> = path_data(svg(icon)).collect();
            assert!(!paths.is_empty(), "{icon:?}");
            for d in paths {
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
        Notice { icon: Icon::MicOff, text: t("Микрофон выключен", "Microphone off", "麦克风已关闭").to_string(), level: None },
        Notice { icon: Icon::KeyboardLight, text: t("Подсветка: слабая", "Keyboard light: low", "键盘背光：低").to_string(), level: Some(Level::Steps(1, 2)) },
        Notice { icon: Icon::Display, text: t("120 Гц", "120 Hz", "120 Hz").to_string(), level: None },
        Notice { icon: Icon::Performance, text: t("Режим: Производительность", "Mode: Performance", "模式：性能").to_string(), level: None },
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
                let frame = render_with(notice, look_for(Some(light)), Some(144)).ok_or("render failed")?;
                let side = frame.size.cx as usize;
                let pixels = std::slice::from_raw_parts(frame.bits.cast::<u8>(), side * frame.size.cy as usize * 4).to_vec();
                tiles.push((side, frame.size.cy as usize, pixels));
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
