use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_LOG_BYTES: u64 = 1024 * 1024;

static LOG_GATE: OnceLock<Mutex<()>> = OnceLock::new();
static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();

pub fn log_path() -> &'static PathBuf {
    LOG_PATH.get_or_init(|| {
        let base = crate::known_dirs::local_app_data();
        base.join("GrandHonor").join("GrandHonor.log")
    })
}

pub fn info(message: &str) {
    write_entry("INFO", message);
}

pub fn error(message: &str) {
    write_entry("ERROR", message);
}

pub fn error_with(context: &str, err: &dyn std::fmt::Display) {
    write_entry("ERROR", &format!("{context} | {err}"));
}

// Keep driver and Windows diagnostics inside a single bounded record.
fn record_text(message: &str) -> std::borrow::Cow<'_, str> {
    const LIMIT: usize = 4096;
    let end = message.floor_char_boundary(LIMIT);
    let slice = &message[..end];
    if end == message.len() && !slice.contains(['\r', '\n', '\0']) {
        return std::borrow::Cow::Borrowed(slice);
    }
    let mut line = slice.replace(['\r', '\n', '\0'], " ");
    if end < message.len() { line.push('…'); }
    std::borrow::Cow::Owned(line)
}

#[test]
fn log_records_preserve_unicode_and_bound_multiline_errors() {
    assert_eq!(record_text("abc\r\n[INFO]\0"), "abc  [INFO] ");
    let text = "界".repeat(1800);
    let line = record_text(&text);
    assert!(line.len() <= 4099 && line.ends_with('…'));
    assert_eq!(record_text("Журнал"), "Журнал");
}

fn write_entry(level: &str, message: &str) {
    let gate = LOG_GATE.get_or_init(|| Mutex::new(()));
    let _guard = if std::thread::panicking() {
        let Ok(guard) = gate.try_lock() else { return };
        guard
    } else {
        gate.lock().unwrap_or_else(|e| e.into_inner())
    };
    let path = log_path();
    // The log folder is the user's and the host is elevated: no writes through links.
    if path.parent().is_none_or(|dir| crate::safe_fs::prepare_dir(dir).is_err()) {
        return;
    }
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.len() > MAX_LOG_BYTES
    {
        if crate::safe_fs::rename(path, &path.with_extension("log.1")).is_err() {
            return; // A locked previous log must not cause unbounded growth.
        }
    }
    let st = unsafe { GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} [{}] {}\r\n",
        st.wYear,
        st.wMonth,
        st.wDay,
        st.wHour,
        st.wMinute,
        st.wSecond,
        st.wMilliseconds,
        level,
        record_text(message)
    );
    let _ = crate::safe_fs::append(path, line.as_bytes());
}
