use crate::drivers::trust::compute_sha256_hex;
use crate::menu_builder::{HostContext, build_panel_snapshot};
use grandhonor_core::locale::t;
use grandhonor_core::protocol::{PANEL_TELEMETRY_COMMAND, PANEL_UPDATE_COMMAND, PanelRequest, PanelUpdate, SliderPhase};
use grandhonor_core::ui_state::{confirm_live_slider, live_slider_owner};
use std::io::{BufReader, Write};
use grandhonor_core::framing::{read_bounded_line, MAX_PANEL_REQUEST_BYTES, MAX_PANEL_RESPONSE_BYTES};
use std::os::windows::fs::OpenOptionsExt;
use crate::panel_launch::PanelProcess;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows::Win32::UI::Shell::{NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW,
    SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE,
};
use windows_core::BOOL;

/// A tray click first deactivates the open panel, which closes itself. A click arriving this
/// soon after that close is the same "toggle off" gesture and must not reopen the panel.
const REOPEN_GUARD_MS: u64 = 400;

/// Cheap invalidation for actual device/settings changes. The visible panel asks for this
/// revision; hardware is read only after it changes, never on every animation frame.
static STATE_REVISION: AtomicU64 = AtomicU64::new(1);

pub fn invalidate_state() {
    STATE_REVISION.fetch_add(1, Ordering::AcqRel);
}

pub fn state_revision() -> u64 {
    STATE_REVISION.load(Ordering::Acquire)
}

pub struct PanelHost {
    ctx: HostContext,
    child: Arc<Mutex<Option<PanelProcess>>>,
    disposed: Arc<AtomicBool>,
    closed_at_ms: Arc<AtomicU64>,
}

impl PanelHost {
    pub fn new(ctx: HostContext) -> Self {
        Self {
            ctx,
            child: Arc::new(Mutex::new(None)),
            disposed: Arc::new(AtomicBool::new(false)),
            closed_at_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn toggle_or_open(&self, focus_if_open: bool) {
        if self.disposed.load(Ordering::Acquire) {
            return;
        }
        let Ok(mut guard) = self.child.lock() else {
            return;
        };
        if let Some(existing) = guard.as_mut() {
            match existing.try_wait() {
                Ok(None) => {
                    let pid = existing.id();
                    // The panel hides instead of exiting and stays warm for a short interval: show it
                    // again at once, unless it hid a moment ago (that tray click closed it).
                    if let Some((hwnd, hidden_at)) = find_hidden_panel(pid) {
                        let since = unsafe { windows::Win32::System::SystemInformation::GetTickCount() }.wrapping_sub(hidden_at);
                        if focus_if_open || u64::from(since) >= REOPEN_GUARD_MS {
                            unsafe {
                                let _ = ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_SHOW);
                                let _ = SetForegroundWindow(hwnd);
                            }
                        }
                        return;
                    }
                    if focus_if_open || panel_is_pinned(pid) {
                        focus_process_window(pid);
                    } else {
                        close_process_window(pid);
                        let _ = existing.kill();
                    }
                    return;
                }
                _ => {
                    *guard = None;
                }
            }
        }
        drop(guard);

        let closed_at = self.closed_at_ms.load(Ordering::Acquire);
        if !focus_if_open
            && closed_at != 0
            && crate::hw::events::monotonic_ms().saturating_sub(closed_at) < REOPEN_GUARD_MS
        {
            return;
        }

        if let Err(err) = self.spawn_panel() {
            crate::log::error(&format!("Could not open GrandHonor panel: {err}"));
            crate::menu_builder::show_error_box(t(
                "Не удалось открыть панель. Проверьте файлы установки.",
                "Could not open the panel. Check the installation files.",
                "无法打开控制面板。请检查安装文件。",
            ));
        }
    }

    fn spawn_panel(&self) -> Result<(), String> {
        // Handle count at each open: a slow leak shows as a steady rise in the log.
        let mut handles = 0u32;
        if unsafe { windows::Win32::System::Threading::GetProcessHandleCount(windows::Win32::System::Threading::GetCurrentProcess(), &mut handles) }.is_ok() {
            crate::log::info(&format!("Panel open; host handles: {handles}"));
        }
        let exe_dir = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .parent()
            .ok_or("Missing host directory")?
            .to_path_buf();
        let panel_path = exe_dir.join("GrandHonor.Panel.exe");
        if !panel_path.is_file() {
            return Err(format!("Missing {}", panel_path.to_string_lossy()));
        }

        let _panel_lock = if let Some(expected_hash) = option_env!("GRANDHONOR_PANEL_HASH")
            && !expected_hash.is_empty()
        {
            let lock = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ.0)
                .open(&panel_path)
                .map_err(|e| e.to_string())?;
            let actual = compute_sha256_hex(&panel_path)?;
            if !actual.eq_ignore_ascii_case(expected_hash) {
                return Err("GrandHonor.Panel.exe does not match this build.".to_string());
            }
            Some(lock)
        } else {
            None
        };

        // The panel runs with the user's normal rights and connects back over a private pipe.
        let pipe = crate::panel_launch::create_pipe()?;
        let mut args = format!("--pipe {} --host-pid {}", pipe.name, std::process::id());
        if let Some([l, t, r, b]) = query_tray_icon_rect(self.ctx.tray_hwnd) {
            args.push_str(&format!(" --tray {l},{t},{r},{b}"));
        }
        let proc = crate::panel_launch::launch(&panel_path, &args)?;
        let pid = proc.id();
        // The tray click gave the host the foreground right; pass it on so the panel becomes
        // the active window. That also light-dismisses the tray overflow (^) flyout.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
        }

        if let Ok(mut guard) = self.child.lock() {
            *guard = Some(proc);
        }

        let ctx = self.ctx.clone();
        let child_ref = self.child.clone();
        let disposed = self.disposed.clone();
        let closed_at_ms = self.closed_at_ms.clone();

        thread::Builder::new()
            .name("panel-ipc".into())
            .spawn(move || {
                // Connecting waits for the panel to start: on this thread, not the tray's.
                match crate::panel_launch::accept(pipe, pid) {
                    Ok((reader, writer)) => serve_ipc(ctx, writer, reader, disposed),
                    Err(err) => crate::log::error(&format!("Panel connection refused: {err}")),
                }
                closed_at_ms.store(crate::hw::events::monotonic_ms(), Ordering::Release);
                if let Ok(mut guard) = child_ref.lock()
                    && let Some(mut child) = guard.take()
                {
                    if child.id() == pid {
                        let _ = child.kill();
                        let _ = child.wait();
                    } else {
                        *guard = Some(child);
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        Ok(())
    }

    pub fn shutdown(&self) {
        self.disposed.store(true, Ordering::Release);
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            close_process_window(child.id());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for PanelHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn serve_ipc(
    ctx: HostContext,
    mut stdin: std::fs::File,
    stdout: std::fs::File,
    disposed: Arc<AtomicBool>,
) {
    // One COM apartment and one WMI connection for the whole time the panel is open.
    let _com = crate::hw::com::ComGuard::mta();
    let _live_session = crate::hw::sensors::keep_session_on_this_thread();
    // Build the first snapshot while the panel process is still starting GPUI, so its first
    // request is answered at once instead of after the sensor and system queries.
    // A fresh sensor sample first, so the first page shows live readings, not dashes that a
    // poll replaces half a second later.
    let mut generation = 0u64;
    let rebuild = |generation: &mut u64| {
        // Sample before building: a concurrent hardware change remains dirty for the next poll.
        let revision = state_revision();
        let (mut snapshot, commands) = build_panel_snapshot(&ctx);
        *generation += 1;
        snapshot.generation = *generation;
        snapshot.revision = revision;
        (snapshot, commands)
    };
    let (mut cached, mut commands) = rebuild(&mut generation);
    cached.telemetry = crate::hw::sensors::sample_live();
    let mut first = true;
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();

    while !disposed.load(Ordering::Acquire) {
        line.clear();
        let Ok(n) = read_bounded_line(&mut reader, &mut line, MAX_PANEL_REQUEST_BYTES) else { break };
        if n == 0 { break; }
        // Legacy numeric read-only requests remain accepted. Every mutating action must
        // identify its generation/revision, including requests from older clients.
        let request = match line.trim().parse::<u32>() {
            Ok(command) => PanelRequest { command, ..Default::default() },
            Err(_) => match serde_json::from_str::<PanelRequest>(&line) {
                Ok(request) => request,
                Err(_) => break,
            },
        };
        let response = if request.command == PANEL_TELEMETRY_COMMAND {
            serde_json::to_vec(&crate::hw::sensors::sample_live())
        } else if request.command == PANEL_UPDATE_COMMAND {
            let changed = cached.revision != state_revision() || cached.job_running;
            let mut telemetry = request.telemetry.then(crate::hw::sensors::sample_live);
            let state = if changed {
                (cached, commands) = rebuild(&mut generation);
                if let Some(sample) = telemetry.take() { cached.telemetry = sample; }
                Some(cached.clone())
            } else { None };
            serde_json::to_vec(&PanelUpdate { state, telemetry })
        } else if request.command == 0 && first {
            first = false;
            serde_json::to_vec(&cached)
        } else {
            let mut rejected = false;
            let mut preview_ack = false;
            if request.command != 0 {
                if request.matches(cached.generation, state_revision()) {
                    let live_owner = request.slider.and_then(|_| live_slider_owner(&cached.items, request.command));
                    if let Some(action) = commands.get(&request.command)
                        && (request.slider.is_none() || live_owner.is_some()) {
                        crate::menu_builder::run_panel_action(action, request.slider);
                        preview_ack = request.slider == Some(SliderPhase::Preview);
                        if preview_ack {
                            // Keep the action table and revision: a display/settings event
                            // racing this write must still force a fresh snapshot next time.
                            // Only the setter-confirmed slider changes, without querying all
                            // hardware and rebuilding every command for each pointer move.
                            let notice = crate::menu_builder::take_panel_notice();
                            if !notice.as_ref().is_some_and(|(_, error)| *error) {
                                confirm_live_slider(&mut cached.items, live_owner.as_deref().unwrap(), request.command);
                            }
                            cached.notice = notice.as_ref().map(|(text, _)| text.clone());
                            cached.notice_is_error = notice.is_some_and(|(_, error)| error);
                        } else {
                            invalidate_state();
                        }
                    } else { rejected = true; }
                } else { rejected = true; }
            }
            if disposed.load(Ordering::Acquire) { break; }
            if rejected && let Err(error) = crate::hw::hdr_tone::finish_sdr_adjustment() {
                crate::log::error(&error);
                crate::menu_builder::post_panel_error(&error);
            }
            if !preview_ack { (cached, commands) = rebuild(&mut generation); }
            if rejected {
                cached.notice = Some(t(
                    "Настройка изменилась, пока выполнялся запрос. Показано актуальное состояние; повторите действие.",
                    "This setting changed while the request was pending. Review the current state and try again.",
                    "请求等待期间设置已更改。已显示当前状态，请确认后重试。",
                ).into());
                cached.notice_is_error = true;
            }
            serde_json::to_vec(&cached)
        };
        let Ok(mut json) = response else {
            break;
        };
        json.push(b'\n');
        if json.len() > MAX_PANEL_RESPONSE_BYTES {
            crate::log::error("Panel snapshot exceeds the protocol size limit");
            break;
        }
        if stdin.write_all(&json).is_err() || stdin.flush().is_err() {
            break;
        }
    }
    // A close/crash may prevent a final mouse-up request. The value was already confirmed;
    // finish any deferred colour-profile reconciliation once before releasing this session.
    if let Err(error) = crate::hw::hdr_tone::finish_sdr_adjustment() {
        crate::log::error(&error);
        crate::menu_builder::post_panel_error(&error);
    }
}

fn query_tray_icon_rect(hwnd_raw: isize) -> Option<[i32; 4]> {
    if hwnd_raw == 0 {
        return None;
    }
    let id = NOTIFYICONIDENTIFIER {
        cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: HWND(hwnd_raw as *mut std::ffi::c_void),
        uID: 1,
        ..Default::default()
    };
    let rc = unsafe { Shell_NotifyIconGetRect(&id) }.ok()?;
    if rc.right > rc.left && rc.bottom > rc.top {
        Some([rc.left, rc.top, rc.right, rc.bottom])
    } else {
        None
    }
}

fn find_process_hwnd(target_pid: u32) -> Option<HWND> {
    struct Search {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == state.pid && unsafe { IsWindowVisible(hwnd) }.as_bool() {
            state.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut search = Search {
        pid: target_pid,
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
}

/// The panel's main window while it is hidden and warm: the one carrying the
/// "GrandHonor.HiddenAt" property (tick count when it hid), with that tick.
fn find_hidden_panel(target_pid: u32) -> Option<(HWND, u32)> {
    struct Search {
        pid: u32,
        found: Option<(HWND, u32)>,
    }
    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == state.pid && !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            let tick = unsafe { windows::Win32::UI::WindowsAndMessaging::GetPropW(hwnd, windows::core::w!("GrandHonor.HiddenAt")) };
            if !tick.is_invalid() {
                state.found = Some((hwnd, tick.0 as usize as u32));
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut search = Search { pid: target_pid, found: None };
    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
}

fn panel_is_pinned(pid: u32) -> bool {
    find_process_hwnd(pid).is_some_and(|hwnd| unsafe {
        !windows::Win32::UI::WindowsAndMessaging::GetPropW(hwnd, windows::core::w!("GrandHonor.Pinned")).is_invalid()
    })
}

fn focus_process_window(pid: u32) {
    if let Some(hwnd) = find_process_hwnd(pid) {
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn close_process_window(pid: u32) {
    if let Some(hwnd) = find_process_hwnd(pid) {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, Default::default(), Default::default());
        }
    }
}
