use crate::drivers::trust::compute_sha256_hex;
use crate::menu_builder::{ActionFn, HostContext, build_panel_snapshot};
use grandhonor_core::framing::{MAX_PANEL_REQUEST_BYTES, read_bounded_line};
use grandhonor_core::locale::t;
use grandhonor_core::protocol::{PANEL_TELEMETRY_COMMAND, PanelState};
use std::collections::HashMap;
use std::io::{BufReader, Write};
use std::os::windows::fs::OpenOptionsExt;
use crate::panel_launch::PanelProcess;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetWindowRgnBox, NULLREGION};
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows::Win32::UI::Shell::{NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetPropW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    PostMessageW, SW_RESTORE, SetForegroundWindow, ShowWindow, WM_APP, WM_CLOSE,
};
use windows_core::{BOOL, PCWSTR, w};

pub const RETRY_PANEL_MESSAGE: u32 = WM_APP + 16;
const PANEL_EXIT_WAIT_MS: u32 = 1500;
const PANEL_CLOSING_PROPERTY: PCWSTR = w!("GrandHonor.Panel.Closing");
const PANEL_CLOSING_FROM_TRAY_PROPERTY: PCWSTR = w!("GrandHonor.Panel.ClosingFromTrayClick");

#[derive(Clone, Copy)]
pub enum Tab {
    Brightness,
    Power,
    Display,
    System,
}

impl Tab {
    fn kind(self) -> &'static str {
        match self {
            Self::Brightness => "brightness",
            Self::Power => "battery",
            Self::Display => "display",
            Self::System => "settings",
        }
    }
}

pub struct PanelHost {
    ctx: HostContext,
    child: Arc<Mutex<Option<PanelProcess>>>,
    disposed: Arc<AtomicBool>,
    pending_reopen: Arc<AtomicU32>,
    tray_click: Mutex<TrayClick>,
    /// What the host knows about the panel it started last.
    started: Arc<Start>,
}

/// The child started last: when it began and whether it ever received a page. A panel that
/// never shows a window must be replaced instead of swallowing every tray click.
#[derive(Default)]
struct Start {
    pid: AtomicU32,
    at_ms: AtomicU64,
    first_page: AtomicBool,
}

/// How long a panel may start before a click replaces it. The host answers the first request
/// in well under a second, so a child that is still windowless after this never will show one.
const PANEL_START_GRACE_MS: u64 = 10_000;

/// How long a session may go without delivering a page before it retires itself, so a stuck
/// thread can never keep the tray dead until someone clicks again.
const PANEL_FIRST_PAGE_TIMEOUT_MS: u64 = 15_000;

/// Whether the first-page watchdog retires the child `pid`: it never got a page and shows no
/// window. A visible panel keeps its loading ring and its own 30 s timer.
fn watchdog_retires(started: &Start, pid: u32, has_window: bool) -> bool {
    !has_window && started.pid.load(Ordering::Acquire) == pid && !started.first_page.load(Ordering::Acquire)
}

fn start_is_stuck(started: &Start, pid: u32, now_ms: u64, has_window: bool) -> bool {
    let at = started.at_ms.load(Ordering::Acquire);
    !has_window
        && started.pid.load(Ordering::Acquire) == pid
        && !started.first_page.load(Ordering::Acquire)
        && at != 0
        && now_ms.saturating_sub(at) > PANEL_START_GRACE_MS
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TrayPanel {
    Open(u32),
    ClosingFromTray(u32),
}

enum TrayPress {
    OnOpenPanel(u32),
    Other,
}

#[derive(Default)]
struct TrayClick {
    press: Option<TrayPress>,
    consumed_dismissal: Option<u32>,
}

impl TrayClick {
    fn press(&mut self, panel: Option<TrayPanel>) {
        self.press = Some(match panel {
            Some(TrayPanel::Open(pid)) => TrayPress::OnOpenPanel(pid),
            Some(TrayPanel::ClosingFromTray(pid)) if self.consumed_dismissal != Some(pid) => {
                TrayPress::OnOpenPanel(pid)
            }
            _ => TrayPress::Other,
        });
    }

    fn activate(&mut self, panel: Option<TrayPanel>, keyboard: bool) -> bool {
        let press = self.press.take();
        if keyboard {
            return true;
        }
        match (press, panel) {
            (Some(TrayPress::OnOpenPanel(pid)), current) if current != Some(TrayPanel::Open(pid)) => {
                self.consumed_dismissal = Some(pid);
                false
            }
            // Some selections arrive without a raw button-down notification.
            (None, Some(TrayPanel::ClosingFromTray(pid))) => {
                self.consumed_dismissal.replace(pid) == Some(pid)
            }
            _ => true,
        }
    }
}

impl PanelHost {
    pub fn new(ctx: HostContext) -> Self {
        Self {
            ctx,
            child: Arc::new(Mutex::new(None)),
            disposed: Arc::new(AtomicBool::new(false)),
            pending_reopen: Arc::new(AtomicU32::new(0)),
            tray_click: Mutex::default(),
            started: Arc::new(Start::default()),
        }
    }

    pub fn brightness_pressed(&self) {
        let panel = self.brightness_panel();
        if let Ok(mut click) = self.tray_click.lock() { click.press(panel); }
    }

    fn brightness_panel(&self) -> Option<TrayPanel> {
        let pid = self.child.lock().ok()?.as_ref()?.id();
        let hwnd = find_process_hwnd(pid)?;
        if unsafe { GetPropW(hwnd, w!("GrandHonor.Panel.Brightness")) }.is_invalid() { return None; }
        self.tray_panel()
    }

    pub fn brightness_activated(&self, keyboard: bool) {
        let panel = self.brightness_panel();
        if !self.tray_click.lock().is_ok_and(|mut click| click.activate(panel, keyboard)) { return; }
        if let Some(TrayPanel::Open(pid)) = panel {
            close_process_window(pid);
        } else {
            self.open_tab(Tab::Brightness);
        }
    }

    pub fn tray_pressed(&self) {
        let panel = self.tray_panel();
        if let Ok(mut click) = self.tray_click.lock() {
            click.press(panel);
        }
    }

    pub fn tray_activated(&self, keyboard: bool) {
        let panel = self.tray_panel();
        if self.tray_click.lock().is_ok_and(|mut click| click.activate(panel, keyboard)) {
            self.show();
        }
    }

    fn tray_panel(&self) -> Option<TrayPanel> {
        let pid = self.child.lock().ok()?.as_ref()?.id();
        let hwnd = find_process_hwnd(pid)?;
        if unsafe { GetPropW(hwnd, PANEL_CLOSING_PROPERTY) }.is_invalid() {
            Some(TrayPanel::Open(pid))
        } else if !unsafe { GetPropW(hwnd, PANEL_CLOSING_FROM_TRAY_PROPERTY) }.is_invalid() {
            Some(TrayPanel::ClosingFromTray(pid))
        } else {
            None
        }
    }

    pub fn show(&self) {
        if self.brightness_panel().is_some() {
            self.open(Some(Tab::Power));
        } else {
            self.open(None);
        }
    }

    pub fn open_tab(&self, tab: Tab) {
        self.open(Some(tab));
    }

    fn open(&self, tab: Option<Tab>) {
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
                    if tab.is_some() {
                        close_process_window(pid);
                        let _ = existing.kill();
                        *guard = None;
                    } else if let Some(hwnd) = find_open_process_hwnd(pid) {
                        focus_process_window(hwnd);
                        return;
                    } else if start_is_stuck(
                        &self.started,
                        pid,
                        crate::hw::events::monotonic_ms(),
                        find_process_hwnd(pid).is_some(),
                    ) {
                        // Nothing was drawn and no page was ever sent: this child would keep
                        // every later click dead, so this click starts a fresh panel instead.
                        crate::log::error(&format!("Panel {pid} showed no window; starting a new one"));
                        let _ = existing.kill();
                        *guard = None;
                    } else {
                        // Keep a starting child. If this activation came during teardown,
                        // wait for its process to exit before showing a new panel.
                        self.reopen_after_exit(existing);
                        return;
                    }
                }
                _ => {
                    *guard = None;
                }
            }
        }
        drop(guard);

        if let Err(err) = self.spawn_panel(tab) {
            crate::log::error(&format!("Could not open GrandHonor panel: {err}"));
            crate::menu_builder::show_error_box(t(
                "Не удалось открыть панель. Проверьте файлы установки.",
                "Could not open the panel. Check the installation files.",
                "无法打开控制面板。请检查安装文件。",
            ));
        }
    }

    fn reopen_after_exit(&self, child: &PanelProcess) {
        let pid = child.id();
        if self.pending_reopen.compare_exchange(0, pid, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return;
        }
        let pending = self.pending_reopen.clone();
        let tray = self.ctx.tray_hwnd;
        let worker = child.try_clone().and_then(|watch| {
            thread::Builder::new().name("panel-reopen".into()).stack_size(64 * 1024).spawn(move || {
                if watch.exited_within(PANEL_EXIT_WAIT_MS) && pending.load(Ordering::Acquire) == pid
                    && unsafe { PostMessageW(Some(HWND(tray as *mut _)), RETRY_PANEL_MESSAGE, WPARAM(pid as usize), LPARAM(0)) }.is_ok()
                {
                    return;
                }
                let _ = pending.compare_exchange(pid, 0, Ordering::AcqRel, Ordering::Acquire);
            })
        });
        if worker.is_err() {
            self.pending_reopen.store(0, Ordering::Release);
        }
    }

    pub fn retry_open(&self, pid: u32) {
        if pid == 0 || self.pending_reopen.compare_exchange(pid, 0, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return;
        }
        if self.child.lock().is_ok_and(|child| child.as_ref().is_none_or(|child| child.id() == pid)) {
            self.show();
        }
    }

    fn spawn_panel(&self, tab: Option<Tab>) -> Result<(), String> {
        let opened = std::time::Instant::now();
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
        if let Some(tab) = tab {
            args.push_str(" --open-tab ");
            args.push_str(tab.kind());
        }
        let brightness = matches!(tab, Some(Tab::Brightness));
        let icon = if brightness { crate::tray::brightness::ICON_ID } else { 1 };
        if let Some([l, t, r, b]) = query_tray_icon_rect(self.ctx.tray_hwnd, icon) {
            args.push_str(&format!(" --tray {l},{t},{r},{b}"));
        }
        let mut proc = crate::panel_launch::launch(&panel_path, &args)?;
        let waiter = match proc.try_clone() {
            Ok(waiter) => waiter,
            Err(error) => {
                let _ = proc.kill();
                return Err(error.to_string());
            }
        };
        let pid = proc.id();
        // The tray click gave the host the foreground right; pass it on so the panel becomes
        // the active window. That also light-dismisses the tray overflow (^) flyout.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
        }

        if let Ok(mut guard) = self.child.lock() {
            *guard = Some(proc);
            // Someone is waiting for the window: no economy scheduling until the panel closes.
            // Under the slot's lock, so a closing panel cannot switch it back on after this.
            crate::footprint::leave_efficiency_mode();
        }
        self.started.first_page.store(false, Ordering::Release);
        self.started.pid.store(pid, Ordering::Release);
        self.started.at_ms.store(crate::hw::events::monotonic_ms(), Ordering::Release);

        let ctx = self.ctx.clone();
        let child_ref = self.child.clone();
        let disposed = self.disposed.clone();
        let started = self.started.clone();

        // A session that never delivers a page retires itself: the next click opens a fresh
        // panel even if nobody clicks again, and a stuck thread cannot hold the tray dead.
        // The brightness flyout speaks its own protocol and never asks for a page, and a panel
        // that is already on screen is left to its own timer: only a windowless child is retired.
        let watch_started = started.clone();
        let watch_child = child_ref.clone();
        if !brightness {
            let _ = thread::Builder::new().name("panel-watchdog".into()).stack_size(64 * 1024).spawn(move || {
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(PANEL_FIRST_PAGE_TIMEOUT_MS);
                loop {
                    if watch_started.first_page.load(Ordering::Acquire)
                        || watch_started.pid.load(Ordering::Acquire) != pid
                    {
                        return;
                    }
                    if std::time::Instant::now() >= deadline {
                        break;
                    }
                    thread::sleep(std::time::Duration::from_millis(250));
                }
                // Only the session that still owns the slot is retired; a newer panel is untouched.
                // The page may have arrived between the last poll and the lock: ask again under it.
                if let Ok(mut slot) = watch_child.lock()
                    && slot.as_ref().is_some_and(|child| child.id() == pid)
                    && watchdog_retires(&watch_started, pid, find_process_hwnd(pid).is_some())
                    && let Some(mut child) = slot.take()
                {
                    crate::log::error(&format!(
                        "Panel {pid} received no page within {PANEL_FIRST_PAGE_TIMEOUT_MS} ms; retiring it"
                    ));
                    let _ = child.kill();
                }
            });
        }

        // The wait the user feels: from the click to the first pixels. Only the host can time it
        // against the click, so it is polled here and written once. A visible window is not
        // enough: while the panel prepares its first frame it is clipped to nothing. The small
        // brightness flyout has its own window and is not measured.
        if !brightness {
            let visible_opened = opened;
            let _ = thread::Builder::new().name("panel-visible".into()).stack_size(64 * 1024).spawn(move || {
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(3_000);
                loop {
                    if find_revealed_panel_hwnd(pid).is_some() {
                        crate::log::info(&format!(
                            "Panel started to reveal its content {} ms after the click",
                            visible_opened.elapsed().as_millis()
                        ));
                        return;
                    }
                    if std::time::Instant::now() >= deadline {
                        return;
                    }
                    thread::sleep(std::time::Duration::from_millis(5));
                }
            });
        }

        let worker = thread::Builder::new()
            .name("panel-ipc".into())
            .spawn(move || {
                // Connecting waits for the panel to start: on this thread, not the tray's.
                match crate::panel_launch::accept(pipe, waiter) {
                    Ok((reader, writer)) => {
                        // The panel's own start-up is invisible in the first-page line.
                        crate::log::info(&format!("Panel connected {} ms after the click", opened.elapsed().as_millis()));
                        serve_ipc(ctx, writer, reader, disposed, brightness, pid, opened, started)
                    }
                    Err(err) => {
                        crate::log::error(&format!(
                            "Panel connection refused after {} ms: {err}",
                            opened.elapsed().as_millis()
                        ));
                        // A panel that never connected must not keep swallowing tray clicks.
                        if let Ok(mut slot) = child_ref.lock()
                            && slot.as_ref().is_some_and(|child| child.id() == pid)
                            && let Some(mut child) = slot.take()
                        {
                            let _ = child.kill();
                        }
                    }
                }
                crate::footprint::trim_working_set();
                // A newer panel may already have taken the slot; it keeps full speed.
                if let Ok(slot) = child_ref.lock()
                    && slot.as_ref().is_none_or(|child| child.id() == pid)
                {
                    crate::footprint::enter_efficiency_mode();
                }
                // Never wait for process teardown while holding the tray's lock.
                // A new session may already own the slot when the old pipe closes.
                let retired = child_ref.lock().ok().and_then(|mut slot| {
                    slot.take_if(|child| child.id() == pid)
                });
                // Pipe teardown normally precedes the process signal. Windows
                // can deny termination when the process is already exiting.
                const EXIT_GRACE_MS: u32 = 100;
                if let Some(mut child) = retired && !child.exited_within(EXIT_GRACE_MS) {
                    let termination = child.kill();
                    if !child.exited_within(PANEL_EXIT_WAIT_MS - EXIT_GRACE_MS) {
                        match termination {
                            Err(error) => crate::log::error(&format!("Panel termination failed: {error}")),
                            Ok(()) => crate::log::error("Panel did not exit after its connection closed"),
                        }
                    }
                }
            });
        if let Err(error) = worker {
            self.dismiss();
            return Err(error.to_string());
        }

        Ok(())
    }

    pub fn notify_state_changed(&self) {
        let pid = self.child.lock().ok().and_then(|child| child.as_ref().map(PanelProcess::id));
        if pid.is_some_and(crate::menu_builder::action_will_refresh) {
            return;
        }
        if let Some(hwnd) = pid.and_then(find_open_process_hwnd) {
            unsafe {
                let _ = PostMessageW(Some(hwnd), grandhonor_core::protocol::PANEL_STATE_CHANGED_MESSAGE, Default::default(), Default::default());
            }
        }
    }

    pub fn shutdown(&self) {
        self.disposed.store(true, Ordering::Release);
        self.dismiss();
    }

    pub fn dismiss(&self) {
        self.pending_reopen.store(0, Ordering::Release);
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            close_process_window(child.id());
            let _ = child.kill();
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
    brightness: bool,
    pid: u32,
    opened: std::time::Instant,
    started: Arc<Start>,
) {
    // One COM apartment and one WMI connection for the whole time the panel is open.
    let _com = crate::hw::com::ComGuard::mta();
    if brightness {
        // The flyout never asks for a page: its session counts as delivered once connected.
        started.first_page.store(true, Ordering::Release);
        // A small slider must not enumerate drivers or sample all sensors.
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            // A malformed or oversized frame closes the channel instead of being parsed.
            if read_bounded_line(&mut reader, &mut line, MAX_PANEL_REQUEST_BYTES).is_err() { break; }
            let Some(id) = line.trim().parse::<u32>().ok()
                .and_then(|id| id.checked_sub(grandhonor_core::protocol::BRIGHTNESS_BASE))
                .filter(|id| *id <= 105) else { break };
            if disposed.load(Ordering::Acquire) { break; }
            let reply = crate::tray::brightness::panel_action(ctx.tray_hwnd, id);
            if writeln!(stdin, "{reply}").is_err() { break; }
        }
        return;
    }
    let _live_session = crate::hw::sensors::keep_session_on_this_thread();
    // Build the first snapshot while the panel process is still starting GPUI, so its first
    // request is answered at once instead of after the sensor and system queries.
    // The window shows a loading ring until this reply, so it carries cached readings only: a live
    // sensor sample took 1.5 s here and far longer after sleep. The panel's poll follows.
    let (snapshot, commands) = build_panel_snapshot(&ctx);
    // Slow openings are then visible in the log instead of only on the screen.
    crate::log::info(&format!(
        "Panel first page was ready {} ms after the click (drawing not included)",
        opened.elapsed().as_millis()
    ));
    let mut prebuilt = Some((snapshot, commands));
    let mut reader = BufReader::new(stdout);
    let mut commands: HashMap<u32, ActionFn> = HashMap::new();
    let mut line = String::new();

    while !disposed.load(Ordering::Acquire) {
        // A malformed or oversized request closes the channel instead of being parsed.
        let Ok(n) = read_bounded_line(&mut reader, &mut line, MAX_PANEL_REQUEST_BYTES) else {
            break;
        };
        if n == 0 {
            break;
        }
        let Ok(cmd_id) = line.trim().parse::<u32>() else {
            break;
        };

        let response = if let Some(level) = cmd_id.checked_sub(grandhonor_core::protocol::BRIGHTNESS_BASE)
            .filter(|level| *level <= 101)
        {
            serde_json::to_vec(&crate::tray::brightness::panel_action(ctx.tray_hwnd, level))
        } else if let Some((mask, value)) = grandhonor_core::protocol::video_hdr_step(cmd_id) {
            let error = crate::settings::try_browser_vsr_bits(mask, value).err();
            if let Some(err) = &error {
                crate::menu_builder::post_panel_error(err);
            }
            serde_json::to_vec(&serde_json::json!({ "error": error }))
        } else if let Some(step) = cmd_id.checked_sub(grandhonor_core::protocol::SDR_WHITE_BASE)
            .filter(|step| *step <= 100)
        {
            use crate::hw::hdr_tone::{WHITE_MIN, WHITE_STEP, set_sdr_white_nits};
            let error = set_sdr_white_nits(WHITE_MIN + step * WHITE_STEP).err();
            if let Some(err) = &error {
                crate::log::error(err);
                // The next page, which the panel asks for at once, shows it with the real level.
                crate::menu_builder::post_panel_error(err);
            }
            serde_json::to_vec(&serde_json::json!({ "error": error }))
        } else if cmd_id == PANEL_TELEMETRY_COMMAND {
            serde_json::to_vec(&crate::hw::sensors::sample_live_panel())
        } else if cmd_id == 0
            && let Some((snapshot, new_commands)) = prebuilt.take()
        {
            commands = new_commands;
            started.first_page.store(true, Ordering::Release);
            serde_json::to_vec(&snapshot)
        } else {
            // Messages from the action become a banner in the next snapshot.
            if let Some(action) = commands.get(&cmd_id) {
                crate::menu_builder::run_panel_action(pid, action);
            }
            if disposed.load(Ordering::Acquire) {
                break;
            }
            let (snapshot, new_commands): (PanelState, HashMap<u32, ActionFn>) =
                build_panel_snapshot(&ctx);
            commands = new_commands;
            serde_json::to_vec(&snapshot)
        };
        let Ok(mut json) = response else {
            break;
        };
        json.push(b'\n');
        if stdin.write_all(&json).is_err() || stdin.flush().is_err() {
            break;
        }
    }
}

fn query_tray_icon_rect(hwnd_raw: isize, icon: u32) -> Option<[i32; 4]> {
    if hwnd_raw == 0 {
        return None;
    }
    let id = NOTIFYICONIDENTIFIER {
        cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: HWND(hwnd_raw as *mut std::ffi::c_void),
        uID: icon,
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

/// The panel's own window once its reveal has started. A visible window is not enough: while the
/// panel prepares its first frame it is clipped to nothing and shows the user nothing, and its
/// shadow frame shares the process. Only a window whose region is no longer empty counts.
fn find_revealed_panel_hwnd(target_pid: u32) -> Option<HWND> {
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
        if pid != state.pid || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }
        let mut class = [0u16; 64];
        let len = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
        if String::from_utf16_lossy(&class[..len.min(class.len())]) == "GrandHonorRevealShadow" {
            return BOOL(1);
        }
        let mut bounds = RECT::default();
        // The empty region hides the surface; a clip means the reveal is running and no region
        // at all means it has finished.
        if unsafe { GetWindowRgnBox(hwnd, &mut bounds) } != NULLREGION {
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

fn find_open_process_hwnd(target_pid: u32) -> Option<HWND> {
    find_process_hwnd(target_pid)
        .filter(|&hwnd| unsafe { GetPropW(hwnd, PANEL_CLOSING_PROPERTY) }.is_invalid())
}

fn focus_process_window(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

fn close_process_window(pid: u32) {
    if let Some(hwnd) = find_process_hwnd(pid) {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, Default::default(), Default::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HANDLE;

    #[test]
    fn a_panel_that_never_shows_a_window_is_replaced_after_the_grace_period() {
        let started = Start::default();
        started.pid.store(42, Ordering::Release);
        started.at_ms.store(1_000, Ordering::Release);
        let late = 1_000 + PANEL_START_GRACE_MS + 1;
        assert!(!start_is_stuck(&started, 42, 1_000 + PANEL_START_GRACE_MS, false));
        assert!(start_is_stuck(&started, 42, late, false));
        // A window, a delivered page or another child keeps the panel as it is.
        assert!(!start_is_stuck(&started, 42, late, true));
        assert!(!start_is_stuck(&started, 43, late, false));
        started.first_page.store(true, Ordering::Release);
        assert!(!start_is_stuck(&started, 42, late, false));
    }

    #[test]
    fn the_watchdog_retires_only_a_windowless_panel_that_never_got_a_page() {
        let started = Start::default();
        started.pid.store(7, Ordering::Release);
        assert!(watchdog_retires(&started, 7, false));
        // A panel on screen keeps its ring; another child is not this watchdog's business.
        assert!(!watchdog_retires(&started, 7, true));
        assert!(!watchdog_retires(&started, 8, false));
        // A delivered page, or a connected brightness flyout, ends the watch.
        started.first_page.store(true, Ordering::Release);
        assert!(!watchdog_retires(&started, 7, false));
    }
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_TOPMOST, MSG, PM_REMOVE, PeekMessageW, RemovePropW,
        SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetPropW, SetWindowPos,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
    };

    #[test]
    fn a_tray_press_that_dismissed_the_panel_cannot_restart_it() {
        let open = Some(TrayPanel::Open(42));
        let closing = Some(TrayPanel::ClosingFromTray(42));
        let mut click = TrayClick::default();
        click.press(open);
        assert!(!click.activate(closing, false));
        click.press(closing);
        assert!(click.activate(closing, false), "a second click may reopen during teardown");

        let mut click = TrayClick::default();
        click.press(closing); // WM_ACTIVATE was dispatched first.
        assert!(!click.activate(None, false), "the same click may outlive the window");

        let mut click = TrayClick::default();
        assert!(!click.activate(closing, false), "the same selection can arrive without button-down");
        assert!(click.activate(closing, false));
    }

    #[test]
    fn the_first_click_after_outside_dismissal_and_keyboard_activation_still_open() {
        let mut click = TrayClick::default();
        click.press(None); // Closing due to an outside click looks like an absent panel.
        assert!(click.activate(None, false));
        let open = Some(TrayPanel::Open(42));
        click.press(open);
        assert!(click.activate(open, false));
        assert!(click.activate(Some(TrayPanel::ClosingFromTray(42)), true));
    }

    #[test]
    fn a_visible_window_can_finish_closing_without_being_focused_again() {
        // A visible-style window with an empty rectangle keeps the check off the desktop.
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("STATIC"), w!("GrandHonor close fixture"),
                WS_POPUP | WS_VISIBLE, 0, 0, 0, 0, None, None, None, None)
        }.expect("create isolated window");
        let pid = std::process::id();
        let open = find_open_process_hwnd(pid);
        unsafe { SetPropW(hwnd, PANEL_CLOSING_PROPERTY, Some(HANDLE(1 as *mut _))) }.unwrap();
        let closing = find_open_process_hwnd(pid);
        unsafe {
            RemovePropW(hwnd, PANEL_CLOSING_PROPERTY).unwrap();
            DestroyWindow(hwnd).unwrap();
        }
        assert_eq!(open, Some(hwnd));
        assert_eq!(closing, None);
    }

    #[test]
    fn repeated_activation_keeps_a_starting_child_and_retries_once_if_it_exits() {
        let hwnd = unsafe {
            CreateWindowExW(Default::default(), w!("STATIC"), w!("GrandHonor retry fixture"), WS_POPUP,
                0, 0, 10, 10, None, None, None, None)
        }.expect("create isolated window");
        let host = PanelHost::new(HostContext {
            tray_hwnd: hwnd.0 as isize,
            backlight_schedule: Arc::new(crate::hw::backlight::BacklightScheduleService::start()),
            driver_panel: Default::default(),
            on_update_tray_icon: Arc::new(|| {}),
            on_notify: Arc::new(|_, _| {}),
            on_quit: Arc::new(|| {}),
        });
        let executable = crate::known_dirs::system32().join(r"WindowsPowerShell\v1.0\powershell.exe");
        let fixture = crate::panel_launch::launch(&executable, "-NoProfile -WindowStyle Hidden -Command \"Start-Sleep -Seconds 30\"")
            .expect("start panel fixture");
        let mut observed = fixture.try_clone().expect("retain fixture handle");
        let pid = fixture.id();
        *host.child.lock().unwrap() = Some(fixture);
        host.show();
        host.show();
        assert_eq!(host.child.lock().unwrap().as_ref().unwrap().id(), pid);
        assert_eq!(observed.try_wait().unwrap(), None);
        observed.kill().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut message = MSG::default();
        while !unsafe { PeekMessageW(&mut message, Some(hwnd), RETRY_PANEL_MESSAGE, RETRY_PANEL_MESSAGE, PM_REMOVE) }.as_bool() {
            assert!(std::time::Instant::now() < deadline, "activation was lost during child teardown");
            thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(message.wParam.0, pid as usize);
        assert!(!unsafe { PeekMessageW(&mut message, Some(hwnd), RETRY_PANEL_MESSAGE, RETRY_PANEL_MESSAGE, PM_REMOVE) }.as_bool());
        host.dismiss();
        observed.wait().unwrap();
        assert!(host.child.lock().unwrap().is_none());
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    /// Opens the real panel on a real snapshot and saves what it draws, so the interface can
    /// be looked at without a person at the mouse. Needs a built `GrandHonor.Panel.exe` and a
    /// desktop, so it never runs by itself: `cargo test -p grandhonor -- --ignored`.
    #[test]
    #[ignore = "needs a built panel and a desktop"]
    fn the_real_panel_draws_a_real_snapshot_and_is_captured() {
        let here = std::env::current_exe().expect("test binary path");
        let root = here
            .ancestors()
            .find(|dir| dir.join("Cargo.toml").is_file())
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| here.parent().unwrap().to_path_buf());
        // The installer names the panel after the product; a plain build keeps the crate name.
        let candidates: Vec<std::path::PathBuf> = ["GrandHonor.Panel.exe", "grandhonor-panel.exe"]
            .iter()
            .flat_map(|name| {
                [
                    root.join("target").join("debug").join(name),
                    root.join("target").join("release").join(name),
                    here.with_file_name(name),
                ]
            })
            .collect();
        let exe = candidates
            .iter()
            .find(|path| path.is_file())
            .unwrap_or_else(|| panic!("build the panel first: {candidates:?}"))
            .clone();
        let out_dir = root.join("obj").join("verify");
        std::fs::create_dir_all(&out_dir).expect("output directory");

        let ctx = HostContext {
            tray_hwnd: 0,
            backlight_schedule: Arc::new(crate::hw::backlight::BacklightScheduleService::start()),
            driver_panel: Default::default(),
            on_update_tray_icon: Arc::new(|| {}),
            on_notify: Arc::new(|_, _| {}),
            on_quit: Arc::new(|| {}),
        };
        // What to look at: a tab, the loading ring while the first page is held back, or a
        // running job. `GRANDHONOR_CAPTURE_TAB`, `GRANDHONOR_CAPTURE_HOLD_MS`, `GRANDHONOR_CAPTURE_JOB`.
        let tab = std::env::var("GRANDHONOR_CAPTURE_TAB").ok();
        let hold = std::env::var("GRANDHONOR_CAPTURE_HOLD_MS").ok().and_then(|value| value.parse::<u64>().ok()).unwrap_or(0);
        let job = std::env::var("GRANDHONOR_CAPTURE_JOB").is_ok();
        let restore = std::env::var("GRANDHONOR_CAPTURE_RESTORE").is_ok();

        // Without a host pid and with `GRANDHONOR_KEEP_OPEN` in the environment the panel keeps
        // itself open for the picture instead of dismissing when it is not the active window.
        assert!(
            std::env::var_os("GRANDHONOR_KEEP_OPEN").is_some(),
            "run with GRANDHONOR_KEEP_OPEN=1 so the panel stays open for the picture"
        );
        let pipe = crate::panel_launch::create_pipe().expect("pipe");
        let args = match &tab {
            Some(tab) => format!("--pipe {} --open-tab {tab}", pipe.name),
            None => format!("--pipe {}", pipe.name),
        };
        let panel = crate::panel_launch::launch(&exe, &args).expect("launch the panel");
        let pid = panel.id();
        let (reader, mut writer) = crate::panel_launch::accept(pipe, panel.try_clone().unwrap()).expect("the panel connects");
        // This loop answers what the panel asks without running its actions: nothing is changed
        // on the machine while the interface is being looked at.
        let session = thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            let mut line = String::new();
            let mut first = true;
            loop {
                if read_bounded_line(&mut reader, &mut line, MAX_PANEL_REQUEST_BYTES).is_err() {
                    break;
                }
                let Ok(command) = line.trim().parse::<u32>() else {
                    break;
                };
                if first {
                    first = false;
                    if hold > 0 {
                        thread::sleep(std::time::Duration::from_millis(hold));
                    }
                }
                let reply = if command == PANEL_TELEMETRY_COMMAND {
                    serde_json::to_vec(&crate::hw::sensors::sample_live_panel())
                } else {
                    let (mut snapshot, _) = crate::menu_builder::build_panel_snapshot(&ctx);
                    snapshot.job_running |= job;
                    snapshot.restore_state |= restore;
                    serde_json::to_vec(&snapshot)
                };
                let Ok(mut json) = reply else {
                    break;
                };
                json.push(b'\n');
                if writer.write_all(&json).is_err() || writer.flush().is_err() {
                    break;
                }
            }
        });

        // The window appears at once with a loading ring; the page and its reveal follow.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let hwnd = loop {
            if let Some(hwnd) = find_process_hwnd(pid) {
                break hwnd;
            }
            assert!(std::time::Instant::now() < deadline, "the panel never showed a window");
            thread::sleep(std::time::Duration::from_millis(100));
        };
        // With the first page held back the ring is on screen: capture before it arrives.
        let settle = if hold > 0 { hold * 8 / 10 } else { 3_500 };
        thread::sleep(std::time::Duration::from_millis(settle));
        // The picture is copied from the screen, so the panel has to be above everything else
        // first: otherwise the copy shows whatever window covers it. Only a picture that really
        // shows the panel is saved.
        let mut rect = windows::Win32::Foundation::RECT::default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rect);
        }
        let centre = windows::Win32::Foundation::POINT {
            x: (rect.left + rect.right) / 2,
            y: (rect.top + rect.bottom) / 2,
        };
        let mut on_top = false;
        for _ in 0..10 {
            unsafe {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            }
            thread::sleep(std::time::Duration::from_millis(300));
            let mut top_pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(windows::Win32::UI::WindowsAndMessaging::WindowFromPoint(centre), Some(&mut top_pid));
            }
            if top_pid == pid {
                on_top = true;
                break;
            }
        }
        assert!(on_top, "another window covers the panel, so the picture would show that window instead");
        let picture = out_dir.join(format!("panel{}.bmp", tab.as_ref().map(|tab| format!("-{tab}")).unwrap_or_default()));
        capture_window(hwnd, &picture).expect("capture");
        println!("captured {}", picture.to_string_lossy());
        // A second picture a moment later shows whether a ring really moves.
        if let Some(delay) = std::env::var("GRANDHONOR_CAPTURE_SECOND_MS").ok().and_then(|value| value.parse::<u64>().ok()) {
            thread::sleep(std::time::Duration::from_millis(delay));
            let again = out_dir.join("panel-second.bmp");
            capture_window(hwnd, &again).expect("second capture");
            println!("captured {}", again.to_string_lossy());
        }

        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, Default::default(), Default::default());
        }
        assert!(panel.exited_within(5_000), "the panel did not close");
        let _ = session.join();
    }

    /// Copies the window's rectangle from the screen into a 32-bit BMP (top-down rows).
    fn capture_window(hwnd: HWND, path: &std::path::Path) -> std::io::Result<()> {
        use windows::Win32::Graphics::Gdi::{
            BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject, SRCCOPY,
        };
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        unsafe {
            let mut rect = windows::Win32::Foundation::RECT::default();
            GetWindowRect(hwnd, &mut rect).map_err(std::io::Error::other)?;
            let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
            if width <= 0 || height <= 0 {
                return Err(std::io::Error::other("the window has no size"));
            }
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let previous = SelectObject(memory, bitmap.into());
            BitBlt(memory, 0, 0, width, height, Some(screen), rect.left, rect.top, SRCCOPY).map_err(std::io::Error::other)?;
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = -height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            // Uncompressed 32-bit colour, stored top-down.
            info.bmiHeader.biCompression = 0;
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            let copied = GetDIBits(memory, bitmap, 0, height as u32, Some(pixels.as_mut_ptr().cast()), &mut info as *mut _, DIB_RGB_COLORS);
            SelectObject(memory, previous);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
            if copied != height {
                return Err(std::io::Error::other("the screen copy was incomplete"));
            }
            let mut file = Vec::with_capacity(54 + pixels.len());
            file.extend_from_slice(b"BM");
            file.extend_from_slice(&((54 + pixels.len()) as u32).to_le_bytes());
            file.extend_from_slice(&0u32.to_le_bytes());
            file.extend_from_slice(&54u32.to_le_bytes());
            file.extend_from_slice(&(size_of::<BITMAPINFOHEADER>() as u32).to_le_bytes());
            file.extend_from_slice(&width.to_le_bytes());
            file.extend_from_slice(&(-height).to_le_bytes());
            file.extend_from_slice(&1u16.to_le_bytes());
            file.extend_from_slice(&32u16.to_le_bytes());
            file.extend_from_slice(&0u32.to_le_bytes());
            file.extend_from_slice(&(pixels.len() as u32).to_le_bytes());
            file.extend_from_slice(&[0u8; 16]);
            file.extend_from_slice(&pixels);
            std::fs::write(path, file)
        }
    }
}
