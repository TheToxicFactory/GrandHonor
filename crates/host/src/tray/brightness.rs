use crate::hw::wmi::{display_brightness_now, set_wmi_brightness};
use grandhonor_core::locale::t;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::{OnceLock, mpsc};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{InvalidateRect, PtInRect};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::Shell::{NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{HSTRING, w};

mod look;
mod mouse;

pub(crate) const ICON_ID: u32 = 6;
pub(super) const COMPATIBILITY: usize = 3;
pub(super) const RESULT: u32 = WM_APP + 12;
pub(super) const ACTION: u32 = WM_APP + 13;
pub(super) const MOUSE_ACTION: u32 = WM_APP + 14;
pub(super) const PREVIEW: u32 = WM_APP + 15;
pub(super) const OPEN_DISPLAY: usize = 1;
pub(super) const EYE_COMFORT: usize = 2;
const SLIDER: i32 = 100;
const VALUE: i32 = 101;
const DIM: i32 = 102;
const EYE: i32 = 103;
const DISPLAY: i32 = 104;
const SUN: i32 = 105;
const TBM_GETPOS: u32 = WM_USER;
const TBM_SETPOS: u32 = WM_USER + 5;
const TBM_SETRANGE: u32 = WM_USER + 6;
const TBM_SETPAGESIZE: u32 = WM_USER + 21;
const TB_THUMBPOSITION: u16 = 4;
const TB_THUMBTRACK: u16 = 5;
const TB_ENDTRACK: u16 = 8;
const DIM_LEVEL: u32 = 15;

thread_local! {
    static FLYOUT: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static STAGED: Cell<Option<u32>> = const { Cell::new(None) };
    static READBACK: Cell<Option<(u32, bool)>> = const { Cell::new(None) };
    static DRAGGING: Cell<bool> = const { Cell::new(false) };
    static WORK: RefCell<Work> = const { RefCell::new(Work::new()) };
    static FLYOUT_WHEEL: Cell<i32> = const { Cell::new(0) };
    static ICON_WHEEL: Cell<i32> = const { Cell::new(0) };
    static DEFERRED_NOTICE: Cell<Option<u32>> = const { Cell::new(None) };
    static FONT: Cell<windows::Win32::Graphics::Gdi::HFONT> =
        const { Cell::new(windows::Win32::Graphics::Gdi::HFONT(std::ptr::null_mut())) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Read,
    Set(u32),
    Adjust(i32),
    ToggleDim,
}

struct Work {
    pending: VecDeque<Operation>,
    busy: bool,
    // Requested level of the write in progress. Never use this as hardware readback.
    target: Option<u32>,
}

impl Work {
    const fn new() -> Self {
        Self { pending: VecDeque::new(), busy: false, target: None }
    }

    fn submit(&mut self, operation: Operation) -> Option<Operation> {
        if !self.busy {
            self.busy = true;
            return Some(operation);
        }
        match (self.pending.back_mut(), operation) {
            (Some(last @ Operation::Set(_)), Operation::Set(_)) => *last = operation,
            (Some(Operation::Adjust(previous)), Operation::Adjust(delta))
                if previous.signum() == delta.signum() =>
            {
                *previous = (*previous + delta).clamp(-100, 100);
            }
            _ => self.pending.push_back(operation),
        }
        None
    }

    fn preview(&self) -> Option<u32> {
        self.pending.iter().try_fold(self.target?, |level, op| match *op {
            Operation::Adjust(delta) => Some((level as i32 + delta).clamp(0, 100) as u32),
            Operation::Set(level) => Some(level),
            Operation::Read => Some(level),
            Operation::ToggleDim => None,
        })
    }

    fn complete(&mut self) -> Option<Operation> {
        self.target = None;
        let next = self.pending.pop_front();
        self.busy = next.is_some();
        next
    }
}

// Both COM workers share the read/modify/readback and the original Dim level.
fn apply(operation: Operation, preview: impl FnOnce(u32)) -> (Option<u32>, bool) {
    static DIMMED: std::sync::Mutex<Option<(u32, u32)>> = std::sync::Mutex::new(None);
    let mut dimmed = DIMMED.lock().unwrap_or_else(|e| e.into_inner());
    let value = match operation {
        Operation::Read => display_brightness_now(),
        Operation::Set(target) => set_and_verify(target),
        Operation::Adjust(delta) => display_brightness_now().and_then(|current| {
            let target = (current as i32 + delta).clamp(0, 100) as u32;
            preview(target);
            if target == current { Some(current) } else { set_and_verify(target) }
        }),
        Operation::ToggleDim => toggle_dim(&mut dimmed),
    };
    if value.is_some() && matches!(operation, Operation::Set(_) | Operation::Adjust(_)) {
        *dimmed = None;
    }
    let restore = value.is_some_and(|v| dimmed.is_some_and(|(at, _)| at == v));
    (value, restore)
}

pub(crate) fn panel_action(owner: isize, id: u32) -> serde_json::Value {
    let operation = match id {
        0..=100 => Operation::Set(id),
        101 => Operation::Read,
        102 => Operation::ToggleDim,
        103..=105 => {
            let action = [EYE_COMFORT, OPEN_DISPLAY, COMPATIBILITY][(id - 103) as usize];
            let ok = unsafe { PostMessageW(Some(HWND(owner as *mut _)), ACTION, WPARAM(action), LPARAM(0)) }.is_ok();
            return serde_json::json!({"ok": ok});
        }
        _ => return serde_json::Value::Null,
    };
    let previewed = id <= 100 && crate::settings::osd_enabled();
    if previewed {
        super::announce_brightness(id);
    }
    let (level, restore) = apply(operation, |_| {});
    if id != 101 && let Some(value) = level && (!previewed || value != id) {
        super::announce_brightness(value);
    } else if previewed && level.is_none() {
        unavailable();
    }
    serde_json::json!({"level": level, "restore": restore,
        "language": grandhonor_core::locale::language().code()})
}

// Active only on request, with one WMI apartment for the entire read/modify/read-back cycle.
fn dispatch(owner: HWND, operation: Operation) {
    static WORKER: OnceLock<Option<mpsc::SyncSender<Operation>>> = OnceLock::new();
    let raw = owner.0 as isize;
    let worker = WORKER.get_or_init(|| {
        let (send, receive) = mpsc::sync_channel(1);
        std::thread::Builder::new().name("tray-brightness".into()).stack_size(256 * 1024)
            .spawn(move || {
                let _com = crate::hw::com::ComGuard::mta();
                while let Ok(operation) = receive.recv() {
                    let (value, can_restore) = apply(operation, |target| unsafe {
                        // Publish the requested level before the blocking WMI write and verification.
                        let _ = PostMessageW(Some(HWND(raw as *mut _)), PREVIEW, WPARAM(target as usize), LPARAM(0));
                    });

                    let reading = value.map_or(0, |percent| percent as usize + 1);
                    unsafe {
                        let _ = PostMessageW(Some(HWND(raw as *mut _)), RESULT,
                            WPARAM((usize::from(can_restore) << 7) | reading),
                            LPARAM(isize::from(!matches!(operation, Operation::Read))));
                    }
                }
            }).ok().map(|_| send)
    });
    if !worker.as_ref().is_some_and(|worker| worker.try_send(operation).is_ok()) {
        WORK.with(|work| *work.borrow_mut() = Work::new());
        show_readback();
        super::report_brightness_error();
    }
}

pub(super) fn preview(target: Option<u32>) {
    let requested = WORK.with_borrow_mut(|work| {
        if let Some(level) = target {
            work.target = Some(level);
        }
        work.preview()
    });
    if let Some(value) = requested && crate::settings::osd_enabled() {
        super::announce_brightness(value);
    }
}

fn request(owner: HWND, operation: Operation) {
    if let Some(operation) = WORK.with(|work| work.borrow_mut().submit(operation)) {
        dispatch(owner, operation);
    } else if matches!(operation, Operation::Adjust(_)) {
        preview(None);
    }
}

fn set_and_verify(target: u32) -> Option<u32> {
    if !set_wmi_brightness(target) { return None; }
    // WmiSetBrightness can return before CurrentBrightness advances. A stale
    // value here would rewind the OSD and lose the next relative wheel step.
    // Only the hardware worker waits. Input keeps accumulating in Work.
    let mut actual = display_brightness_now();
    for delay in [8, 16, 32, 64] {
        if actual == Some(target) { break; }
        std::thread::sleep(std::time::Duration::from_millis(delay));
        actual = display_brightness_now();
    }
    actual
}

fn toggle_dim(dimmed_from: &mut Option<(u32, u32)>) -> Option<u32> {
    let current = display_brightness_now()?;
    if let Some((dimmed_at, previous)) = *dimmed_from && dimmed_at == current {
        let value = set_and_verify(previous)?;
        *dimmed_from = None;
        return Some(value);
    }
    if current <= DIM_LEVEL {
        *dimmed_from = None;
        return Some(current);
    }
    let value = set_and_verify(DIM_LEVEL)?;
    *dimmed_from = (value < current).then_some((value, current));
    Some(value)
}

pub(super) fn dim(owner: HWND) {
    request(owner, Operation::ToggleDim);
}

pub(super) fn icon_rect(owner: HWND) -> Option<RECT> {
    let id = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: owner,
        uID: ICON_ID,
        ..Default::default()
    };
    unsafe { Shell_NotifyIconGetRect(&id).ok() }
}

pub(super) fn sync_mouse(owner: HWND, enabled: bool) {
    mouse::synchronize(owner, enabled);
    if !enabled {
        ICON_WHEEL.set(0);
    }
}

pub(super) fn mouse_action(owner: HWND, wparam: WPARAM, lparam: LPARAM) -> bool {
    let delta = wparam.0 as i16 as i32;
    if !mouse::enabled(owner) || !mouse::hits_icon(owner, lparam) {
        ICON_WHEEL.set(0);
        return false;
    }
    if delta == 0 {
        return true;
    }
    adjust_wheel(owner, &ICON_WHEEL, delta);
    false
}

fn adjust_wheel(owner: HWND, remainder: &'static std::thread::LocalKey<Cell<i32>>, delta: i32) {
    let sum = remainder.get() + delta;
    remainder.set(sum % 120);
    let change = (sum / 120 * 5).clamp(-100, 100);
    if change != 0 {
        request(owner, Operation::Adjust(change));
    }
}

pub(super) fn close() {
    let hwnd = FLYOUT.get();
    if !hwnd.is_invalid() {
        unsafe { let _ = DestroyWindow(hwnd); }
    }
}

pub(super) fn toggle(owner: HWND) {
    if !FLYOUT.get().is_invalid() {
        close();
        return;
    }
    if icon_rect(owner).and_then(|rect| open_at(owner, rect)).is_none() {
        super::report_brightness_error();
    }
}

pub(super) fn open_at(owner: HWND, rect: RECT) -> Option<()> {
    use windows::Win32::Graphics::Gdi::{
        COLOR_WINDOW, CreateFontIndirectW, LOGFONTW, MONITOR_DEFAULTTONEAREST, MonitorFromPoint,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;

    static REGISTERED: OnceLock<bool> = OnceLock::new();
    let instance = unsafe { GetModuleHandleW(None).ok()? }.into();
    let class = w!("GrandHonorBrightness");
    if !*REGISTERED.get_or_init(|| unsafe {
        InitCommonControls();
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH((COLOR_WINDOW.0 as usize + 1) as *mut _),
            lpszClassName: class,
            ..Default::default()
        }) != 0
    }) {
        return None;
    }
    let anchor = POINT { x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 };
    let monitor = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) };
    let (mut dpi_x, mut dpi_y) = (96, 96);
    unsafe { GetDpiForMonitor(monitor.0 as isize, 0, &mut dpi_x, &mut dpi_y); }
    let px = |value| value * dpi_x as i32 / 96;
    let anchor = POINT { x: anchor.x, y: rect.top - px(6) };
    let size = SIZE { cx: px(290), cy: px(116) };
    let mut bounds = RECT::default();
    unsafe {
        CalculatePopupWindowPosition(&anchor, &size, (TPM_WORKAREA | TPM_BOTTOMALIGN | TPM_CENTERALIGN).0,
            Some(&rect), &mut bounds).ok()?;
    }
    let hwnd = unsafe {
        CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_CONTROLPARENT, class,
            &HSTRING::from(title()), WS_POPUP | WS_BORDER | WS_CLIPCHILDREN,
            bounds.left, bounds.top, size.cx, size.cy, Some(owner), None, Some(instance), None).ok()?
    };
    FLYOUT.set(hwnd);
    let styled = look::initialize();
    unsafe {
        let corner = 2u32; // DWMWCP_ROUND
        let _ = DwmSetWindowAttribute(hwnd, 33, &corner, size_of::<u32>() as u32);
        if styled {
            use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn};
            let radius = px(16);
            let shape = CreateRoundRectRgn(0, 0, size.cx + 1, size.cy + 1, radius, radius);
            if !shape.is_invalid() && SetWindowRgn(hwnd, Some(shape), false) == 0 {
                let _ = DeleteObject(shape.into());
            }
        }
    }
    let mut font = LOGFONTW { lfHeight: -px(15), ..Default::default() };
    super::write_wide(&mut font.lfFaceName, "Segoe UI");
    FONT.set(unsafe { CreateFontIndirectW(&font) });
    let add = |class, text: &str, id: i32, style, rect: [i32; 4]| {
        let [x, y, w, h] = rect.map(px);
        let control = unsafe { CreateWindowExW(Default::default(), class, &HSTRING::from(text),
            WS_CHILD | WS_VISIBLE | style, x, y, w, h, Some(hwnd), Some(HMENU(id as usize as *mut _)),
            Some(instance), None) }.ok()?;
        unsafe { SendMessageW(control, WM_SETFONT, Some(WPARAM(FONT.get().0 as usize)), Some(LPARAM(1))); }
        Some(control)
    };
    let controls = (|| {
        add(w!("STATIC"), "☀", SUN, WINDOW_STYLE(0), [12, 13, 21, 21])?;
        add(w!("STATIC"), title(), -1, WINDOW_STYLE(0), [34, 13, 135, 21])?;
        add(w!("STATIC"), "—", VALUE, WINDOW_STYLE(0), [169, 13, 43, 21])?;
        let slider = add(w!("msctls_trackbar32"), title(), SLIDER, WS_TABSTOP | WS_DISABLED | WINDOW_STYLE(0x10), [8, 36, 270, 32])?;
        let button = WS_TABSTOP | if styled { WINDOW_STYLE(BS_OWNERDRAW as u32) } else { WINDOW_STYLE(0) };
        add(w!("BUTTON"), t("Приглушить", "Dim", "调暗"), DIM, button | WS_DISABLED, [12, 74, 130, 28])?;
        add(w!("BUTTON"), t("Защита зрения", "Eye comfort", "护眼"), EYE, button, [148, 74, 128, 28])?;
        add(w!("BUTTON"), t("Экран", "Display", "显示"), DISPLAY, button, [212, 9, 64, 25])?;
        unsafe {
            SendMessageW(slider, TBM_SETRANGE, Some(WPARAM(1)), Some(LPARAM(100 << 16)));
            SendMessageW(slider, TBM_SETPAGESIZE, None, Some(LPARAM(5)));
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        Some(())
    })();
    if controls.is_none() {
        close();
        return None;
    }
    request(owner, Operation::Read);
    Some(())
}

fn show_readback() {
    let hwnd = FLYOUT.get();
    if hwnd.is_invalid() { return; }
    let value = READBACK.get().map(|(value, _)| value);
    let can_restore = READBACK.get().is_some_and(|(_, can_restore)| can_restore);
    update_label(hwnd, value);
    unsafe {
        STAGED.set(value);
        if let Ok(slider) = GetDlgItem(Some(hwnd), SLIDER) {
            let was_disabled = EnableWindow(slider, value.is_some()).as_bool();
            if let Some(value) = value {
                update_thumb(slider, value);
                if was_disabled { SetFocus(Some(slider)).ok(); }
            }
        }
        if let Ok(button) = GetDlgItem(Some(hwnd), DIM) {
            let _ = EnableWindow(button, can_restore || value.is_some_and(|percent| percent > DIM_LEVEL));
            let label = if can_restore {
                t("Восстановить", "Restore", "恢复")
            } else {
                t("Приглушить", "Dim", "调暗")
            };
            let _ = SetWindowTextW(button, &HSTRING::from(label));
        }
    }
}

fn update_label(hwnd: HWND, value: Option<u32>) {
    if let Ok(label) = unsafe { GetDlgItem(Some(hwnd), VALUE) } {
        let text = value.map_or_else(|| "—".to_string(), |v| format!("{v}%"));
        unsafe { let _ = SetWindowTextW(label, &HSTRING::from(text)); }
    }
}

fn unavailable() {
    crate::osd::show(crate::osd::Icon::Warning, t("Яркость недоступна", "Brightness unavailable", "亮度不可用"), None);
}

pub(super) fn received(owner: HWND, value: usize, mutation: bool) {
    let can_restore = value & 128 != 0;
    let value = (value & 127).checked_sub(1).map(|v| v as u32);
    READBACK.set(value.map(|percent| (percent, can_restore)));
    let next = WORK.with(|work| work.borrow_mut().complete());
    let still_adjusting = next.is_some() || DRAGGING.get();
    if mutation {
        if let Some(value) = value {
            if crate::settings::osd_enabled() {
                DEFERRED_NOTICE.set(None);
                // A slower acknowledgement must never move the indicator backwards mid-burst.
                if !matches!(next, Some(Operation::Adjust(_) | Operation::Set(_))) {
                    super::announce_brightness(value);
                }
            } else {
                DEFERRED_NOTICE.set(Some(value));
            }
        } else if next.is_none() {
            DEFERRED_NOTICE.set(None);
            if crate::settings::osd_enabled() {
                unavailable();
            }
            super::report_brightness_error();
        }
    }
    if let Some(next) = next {
        dispatch(owner, next);
    } else if !still_adjusting {
        finish_adjustment();
    }
}

fn finish_adjustment() {
    show_readback();
    if let Some(value) = DEFERRED_NOTICE.take() {
        super::announce_brightness(value);
    }
}

fn update_thumb(slider: HWND, value: u32) {
    unsafe {
        SendMessageW(slider, TBM_SETPOS, None, Some(LPARAM(value as isize)));
        let _ = InvalidateRect(Some(slider), None, false);
    }
}

fn set_value(owner: HWND, target: u32) {
    let target = target.min(100);
    if STAGED.replace(Some(target)) != Some(target) {
        update_label(FLYOUT.get(), Some(target));
        request(owner, Operation::Set(target));
    }
}

pub(super) fn pretranslate(msg: &MSG) -> bool {
    let hwnd = FLYOUT.get();
    if hwnd.is_invalid()
        || msg.hwnd != hwnd && !unsafe { IsChild(hwnd, msg.hwnd) }.as_bool() {
        return false;
    }
    if msg.message == WM_MOUSEWHEEL {
        let pt = POINT { x: msg.lParam.0 as i16 as i32, y: (msg.lParam.0 >> 16) as i16 as i32 };
        let mut bounds = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut bounds).is_ok() && PtInRect(&bounds, pt).as_bool() } {
            let owner = unsafe { GetWindow(hwnd, GW_OWNER).unwrap_or_default() };
            adjust_wheel(owner, &FLYOUT_WHEEL, (msg.wParam.0 >> 16) as i16 as i32);
        }
        return true;
    }
    if msg.message == WM_KEYDOWN && msg.wParam.0 == 0x1B {
        close();
        return true;
    }
    let mut msg = *msg;
    unsafe { IsDialogMessageW(hwnd, &mut msg).as_bool() }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(result) = look::paint(hwnd, msg, wp, lp) {
        return result;
    }
    unsafe {
        match msg {
            WM_ACTIVATE if wp.0 as u16 == 0 => { let _ = DestroyWindow(hwnd); }
            WM_NCDESTROY => {
                FLYOUT.set(HWND::default());
                STAGED.set(None);
                DRAGGING.set(false);
                FLYOUT_WHEEL.set(0);
                if !WORK.with(|work| work.borrow().busy) {
                    finish_adjustment();
                }
                look::release();
                let font = FONT.replace(Default::default());
                if !font.is_invalid() { let _ = windows::Win32::Graphics::Gdi::DeleteObject(font.into()); }
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_HSCROLL => {
                let event = wp.0 as u16;
                let slider = HWND(lp.0 as *mut _);
                if GetDlgItem(Some(hwnd), SLIDER).ok() != Some(slider) {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
                // THUMBTRACK carries the new position. The native control may still be updating
                // its position inside this notification, so leave ownership of the thumb with it.
                let value = if matches!(event, TB_THUMBPOSITION | TB_THUMBTRACK) {
                    DRAGGING.set(true);
                    (wp.0 >> 16) as u16 as u32
                } else {
                    SendMessageW(slider, TBM_GETPOS, None, None).0 as u32
                };
                set_value(GetWindow(hwnd, GW_OWNER).unwrap_or_default(), value);
                let _ = InvalidateRect(Some(slider), None, false);
                if event == TB_ENDTRACK {
                    DRAGGING.set(false);
                    if !WORK.with(|work| work.borrow().busy) {
                        finish_adjustment();
                    }
                }
            }
            WM_COMMAND => {
                let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
                match wp.0 as u16 as i32 {
                    DIM => dim(owner),
                    EYE => { let _ = PostMessageW(Some(owner), ACTION, WPARAM(EYE_COMFORT), LPARAM(0)); }
                    DISPLAY => {
                        let _ = DestroyWindow(hwnd);
                        let _ = PostMessageW(Some(owner), ACTION, WPARAM(OPEN_DISPLAY), LPARAM(0));
                    }
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                }
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    LRESULT(0)
}

pub(super) fn title() -> &'static str {
    t("Яркость экрана", "Display brightness", "屏幕亮度")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_preview_keeps_reversals_at_the_limit_and_expires_on_readback() {
        let mut work = Work::new();
        work.submit(Operation::Adjust(5));
        work.target = Some(98);
        work.submit(Operation::Adjust(10));
        work.submit(Operation::Adjust(-5));
        assert_eq!(work.preview(), Some(95));
        work.complete();
        assert_eq!(work.preview(), None);
    }

    #[test]
    fn drag_keeps_the_first_write_and_latest_pending_stop() {
        let mut work = Work::new();
        assert_eq!(work.submit(Operation::Set(34)), Some(Operation::Set(34)));
        assert_eq!(work.submit(Operation::Set(53)), None);
        assert_eq!(work.submit(Operation::Set(71)), None);
        assert_eq!(work.complete(), Some(Operation::Set(71)));
        assert_eq!(work.complete(), None);
        assert_eq!(work.submit(Operation::Read), Some(Operation::Read));
    }

    #[test]
    fn wheel_bursts_combine_without_reordering_a_direction_change_or_click() {
        let mut work = Work::new();
        assert_eq!(work.submit(Operation::Read), Some(Operation::Read));
        assert_eq!(work.submit(Operation::Adjust(5)), None);
        assert_eq!(work.submit(Operation::Adjust(5)), None);
        assert_eq!(work.submit(Operation::Adjust(-5)), None);
        assert_eq!(work.submit(Operation::ToggleDim), None);
        assert_eq!(work.submit(Operation::Adjust(-5)), None);
        assert_eq!(work.complete(), Some(Operation::Adjust(10)));
        assert_eq!(work.complete(), Some(Operation::Adjust(-5)));
        assert_eq!(work.complete(), Some(Operation::ToggleDim));
        assert_eq!(work.complete(), Some(Operation::Adjust(-5)));
    }
}

#[link(name = "comctl32")]
unsafe extern "system" { fn InitCommonControls(); }
#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(monitor: isize, kind: u32, x: *mut u32, y: *mut u32) -> i32;
}
#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(hwnd: HWND, attribute: u32, value: &u32, size: u32) -> i32;
}
