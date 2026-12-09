use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{self, SyncSender};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, GetShellWindow, GetWindowThreadProcessId, HC_ACTION, MSG,
    MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_MOUSE_LL, WM_MBUTTONUP, WM_MOUSEWHEEL, WM_QUIT, WindowFromPoint,
};

static OWNER: AtomicIsize = AtomicIsize::new(0);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);

pub(super) fn synchronize(owner: HWND, enabled: bool) {
    let active = HOOK_THREAD.load(Ordering::Acquire);
    if enabled && active == 0 {
        let (ready, thread_id) = mpsc::sync_channel(1);
        OWNER.store(owner.0 as isize, Ordering::Release);
        match std::thread::Builder::new()
            .name("tray-brightness-mouse".into())
            .stack_size(128 * 1024)
            .spawn(move || run(ready))
        {
            Ok(_) => HOOK_THREAD.store(thread_id.recv().unwrap_or_default(), Ordering::Release),
            Err(error) => {
                crate::log::error(&format!("Could not start tray brightness mouse input: {error}"));
            }
        }
    } else if !enabled && active != 0 {
        OWNER.store(0, Ordering::Release);
        HOOK_THREAD.store(0, Ordering::Release);
        unsafe {
            let _ = PostThreadMessageW(active, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

pub(super) fn enabled(owner: HWND) -> bool {
    OWNER.load(Ordering::Acquire) == owner.0 as isize && HOOK_THREAD.load(Ordering::Acquire) != 0
}

fn run(ready: SyncSender<u32>) {
    unsafe {
        let mut message = MSG::default();
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        let hook = match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0) {
            Ok(hook) => hook,
            Err(error) => {
                crate::log::error(&format!("Could not register tray brightness mouse input: {error}"));
                return;
            }
        };
        if ready.send(GetCurrentThreadId()).is_ok() {
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {}
        }
        let _ = UnhookWindowsHookEx(hook);
    }
}

unsafe extern "system" fn mouse_hook(code: i32, event: WPARAM, data: LPARAM) -> LRESULT {
    // Explorer's tray callback contains a position and icon ID. It has no slot for wheel delta.
    // Leave all input delivery intact and perform Shell and hardware calls on other threads.
    if code == HC_ACTION as i32
        && matches!(event.0 as u32, WM_MOUSEWHEEL | WM_MBUTTONUP)
        && HOOK_THREAD.load(Ordering::Acquire) == unsafe { GetCurrentThreadId() }
        && let Some(data) = unsafe { (data.0 as *const MSLLHOOKSTRUCT).as_ref() }
    {
        let owner = HWND(OWNER.load(Ordering::Acquire) as *mut _);
        let delta = if event.0 as u32 == WM_MOUSEWHEEL { data.mouseData >> 16 } else { 0 };
        if !owner.is_invalid() && (delta != 0 || event.0 as u32 == WM_MBUTTONUP) {
            unsafe {
                let _ = PostMessageW(Some(owner), super::MOUSE_ACTION, WPARAM(delta as usize), pack(data.pt));
            }
        }
    }
    unsafe { CallNextHookEx(None, code, event, data) }
}

fn pack(point: POINT) -> LPARAM {
    LPARAM(((u64::from(point.y as u32) << 32) | u64::from(point.x as u32)) as isize)
}

fn unpack(value: LPARAM) -> POINT {
    POINT { x: value.0 as i32, y: (value.0 as u64 >> 32) as i32 }
}

pub(super) fn hits_icon(owner: HWND, position: LPARAM) -> bool {
    let point = unpack(position);
    let shell = unsafe { GetShellWindow() };
    let hovered = unsafe { WindowFromPoint(point) };
    let (mut shell_pid, mut hovered_pid) = (0, 0);
    unsafe {
        GetWindowThreadProcessId(shell, Some(&mut shell_pid));
        GetWindowThreadProcessId(hovered, Some(&mut hovered_pid));
    }
    shell_pid != 0 && shell_pid == hovered_pid && super::icon_rect(owner).is_some_and(|rect| {
        rect.left <= point.x && point.x < rect.right && rect.top <= point.y && point.y < rect.bottom
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_position_keeps_signed_coordinates_across_monitors() {
        let point = POINT { x: -1800, y: 460 };
        let round_trip = unpack(pack(point));
        assert_eq!((round_trip.x, round_trip.y), (point.x, point.y));
        let point = POINT { x: 1930, y: -1080 };
        let round_trip = unpack(pack(point));
        assert_eq!((round_trip.x, round_trip.y), (point.x, point.y));
    }
}
