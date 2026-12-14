//! The WinUI process keeps the same authenticated pipe, lifecycle and telemetry
//! stabilizer as the compatibility renderer. All blocking exchanges run off XAML.
use super::*;
use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn gh_window(tab: *const u16, tray: *const i32, capture: bool) -> i32;
}

pub(super) fn run(capture: bool) -> bool {
    let tab: Vec<u16> = arg_value("--open-tab")
        .or_else(|| std::env::var("GRANDHONOR_OPEN_TAB").ok())
        .unwrap_or_default()
        .encode_utf16()
        .chain([0])
        .collect();
    let tray = parse_tray_rect().map(|r| [r.left, r.top, r.right, r.bottom]);
    // Both arguments remain borrowed until the synchronous XAML loop exits.
    let result = unsafe {
        gh_window(
            tab.as_ptr(),
            tray.as_ref().map_or(std::ptr::null(), |r| r.as_ptr()),
            capture,
        )
    };
    if result < 0 {
        eprintln!("WinUI initialization failed ({result:#x})");
    }
    result == 0
}

#[unsafe(no_mangle)]
extern "C" fn gh_exchange(command: u32) -> *mut c_char {
    static STABLE: std::sync::OnceLock<std::sync::Mutex<Stabilizer>> = std::sync::OnceLock::new();
    let base = grandhonor_core::protocol::BRIGHTNESS_BASE;
    let sdr = grandhonor_core::protocol::SDR_WHITE_BASE;
    // Slider acknowledgements contain only an optional error. Parsing one
    // as a page snapshot would make the window treat it as a broken pipe.
    let reply = if (base..=base + 105).contains(&command)
        || (sdr..=sdr + 100).contains(&command)
        || grandhonor_core::protocol::video_hdr_step(command).is_some()
    {
        exchange::<serde_json::Value>(command)
            .ok()
            .map(|v| v.to_string())
    } else if command == PANEL_TELEMETRY_COMMAND {
        exchange::<TelemetrySummary>(command)
            .ok()
            .and_then(|sample| {
                let mut stable = STABLE.get_or_init(Default::default).lock().ok()?;
                serde_json::to_string(&stable.apply(sample)).ok()
            })
    } else {
        exchange::<PanelState>(command)
            .ok()
            .and_then(|state| serde_json::to_string(&state).ok())
    };
    reply
        .and_then(|s| CString::new(s).ok())
        .map_or(std::ptr::null_mut(), CString::into_raw)
}

#[cfg(test)]
#[test]
fn video_slider_replies_keep_panel_connected() {
    use grandhonor_core::protocol::VIDEO_HDR_BASE;
    use std::process::{Command, Stdio};
    // Exercise the real FFI bridge through the panel's stdio fixture transport.
    if std::env::var_os("GH_TEST_HDR_REPLY").is_some() {
        for offset in 0..133 {
            let reply = gh_exchange(VIDEO_HDR_BASE + offset);
            assert!(!reply.is_null(), "lost panel connection at offset {offset}");
            unsafe {
                let expected = if offset == 42 { r#"{"error":"busy"}"# } else { r#"{"error":null}"# };
                assert_eq!(CStr::from_ptr(reply).to_str().unwrap(), expected);
                gh_free_reply(reply);
            }
        }
        return;
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "native::video_slider_replies_keep_panel_connected", "--nocapture"])
        .env("GH_TEST_HDR_REPLY", "1")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    for offset in 0..133 {
        let value = if offset == 42 { r#"{"error":"busy"}"# } else { r#"{"error":null}"# };
        writeln!(input, "{value}").unwrap();
    }
    drop(input);
    let result = child.wait_with_output().unwrap();
    let lines = String::from_utf8(result.stdout).unwrap();
    assert!(result.status.success(), "{lines}");
    let ids: Vec<u32> = lines.lines().filter_map(|line| line.trim().parse().ok()).collect();
    assert_eq!(ids, (VIDEO_HDR_BASE..VIDEO_HDR_BASE + 133).collect::<Vec<_>>());
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gh_free_reply(ptr: *mut c_char) {
    // Only called with the non-null allocation returned by gh_exchange, once.
    drop(unsafe { CString::from_raw(ptr) });
}

/// The saved position as JSON, or null when there is none to read.
#[unsafe(no_mangle)]
extern "C" fn gh_load_state() -> *mut c_char {
    let Some(path) = state_file() else {
        return std::ptr::null_mut();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return std::ptr::null_mut();
    };
    // A hand-edited or damaged file must never become a large allocation.
    if text.len() > 64 * 1024 {
        return std::ptr::null_mut();
    }
    CString::new(text).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// Replaces the saved position; the caller passes the JSON it built.
#[unsafe(no_mangle)]
unsafe extern "C" fn gh_save_state(text: *const c_char) {
    if text.is_null() {
        return;
    }
    let Ok(text) = unsafe { CStr::from_ptr(text) }.to_str() else {
        return;
    };
    let Some(path) = state_file() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Written beside the target and renamed, so a crash never leaves half a position behind.
    let pending = path.with_extension("json.tmp");
    if std::fs::write(&pending, text).is_ok() {
        let _ = std::fs::rename(&pending, &path);
    }
}
