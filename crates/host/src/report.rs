//! Drivers → Device check → System report: one text for support or a GitHub issue, copied to
//! the clipboard. It holds the model, BIOS, Windows build, GrandHonor version, battery and SSD
//! health, devices with a problem and the last lines of `GrandHonor.log` (its event log).
//! Nothing is sent anywhere.

use crate::settings;
use windows::Win32::Foundation::{GlobalFree, HANDLE};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

const LOG_LINES: usize = 60;

fn windows_build() -> String {
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let name = settings::read_hklm_string(key, "ProductName").unwrap_or_else(|| "Windows".into());
    let display = settings::read_hklm_string(key, "DisplayVersion").unwrap_or_default();
    let build = settings::read_hklm_string(key, "CurrentBuild").unwrap_or_default();
    let ubr = settings::read_hklm_dword(key, "UBR").map(|u| format!(".{u}")).unwrap_or_default();
    format!("{name} {display} (build {build}{ubr})")
}

/// The last lines of the GrandHonor log.
pub fn log_tail(lines: usize) -> Vec<String> {
    read_tail(&crate::log::log_path(), lines)
}

fn read_tail(path: &std::path::Path, lines: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    const LIMIT: u64 = 128 * 1024;
    let Ok(mut file) = std::fs::File::open(path) else { return Vec::new() };
    let Ok(size) = file.metadata().map(|m| m.len()) else { return Vec::new() };
    if file.seek(SeekFrom::Start(size.saturating_sub(LIMIT))).is_err() { return Vec::new(); }
    let mut bytes = Vec::new();
    if file.take(LIMIT).read_to_end(&mut bytes).is_err() { return Vec::new(); }
    let text = String::from_utf8_lossy(&bytes);
    let mut records = text.lines();
    if size > LIMIT { records.next(); }
    let mut tail: Vec<_> = records.rev().take(lines).map(private).collect();
    tail.reverse();
    tail
}

/// The report is meant for a public GitHub issue: the user's profile folder (it holds the
/// account name) becomes %USERPROFILE%.
fn private(text: &str) -> String {
    // Legacy logs may contain arbitrary external paths and command arguments.
    if text.contains(":\\") || text.contains(":/") || text.contains("\\\\") {
        return "[…]".to_owned();
    }
    let profile = crate::known_dirs::roaming_app_data();
    let Some(home) = profile.parent().and_then(|p| p.parent()) else { return text.to_string() };
    let home = home.to_string_lossy();
    if home.is_empty() {
        return text.to_string();
    }
    let mut line = text.to_owned();
    // Logs created before 2.8.2 could include a device serial after this marker.
    if let Some((before, tail)) = line.split_once("Roll back driver ")
        && let Some((_, error)) = tail.split_once(": ")
    {
        line = format!("{before}Roll back driver: {error}");
    }
    redact_profile(&line, &home)
}

fn redact_profile(text: &str, home: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut remaining = text;
    let count = home.chars().count();
    let pattern = home.to_lowercase();
    while !remaining.is_empty() && count > 0 {
        let end = remaining.char_indices().nth(count).map_or(remaining.len(), |(i, _)| i);
        let (candidate, rest) = remaining.split_at(end);
        let boundary = rest.chars().next().is_none_or(|c| matches!(c, '\\' | '/' | '"' | '\'' | ')' | ',') || c.is_whitespace());
        if boundary && candidate.to_lowercase() == pattern {
            result.push_str("%USERPROFILE%");
            remaining = rest;
        } else {
            let first = remaining.chars().next().unwrap();
            result.push(first);
            remaining = &remaining[first.len_utf8()..];
        }
    }
    result.push_str(remaining);
    result
}

pub fn build() -> String {
    let bios_key = r"HARDWARE\DESCRIPTION\System\BIOS";
    let mut out = vec![format!("GrandHonor {}", env!("CARGO_PKG_VERSION"))];
    let family = settings::read_hklm_string(bios_key, "SystemFamily").unwrap_or_default();
    let product = settings::read_hklm_string(bios_key, "SystemProductName").unwrap_or_default();
    out.push(format!("Model: {} {}", family.trim(), product.trim()));
    out.push(format!("BIOS: {}", crate::hw::firmware::bios_version().unwrap_or_else(|| "?".into())));
    out.push(format!("Windows: {}", windows_build()));
    if let Some(h) = crate::hw::battery_health::read() {
        let cycles = h.cycles.map(|c| format!(", {c} cycles")).unwrap_or_default();
        out.push(format!("Battery: {}% health, {} of {} mWh{cycles}", h.percent(), h.full_mwh, h.design_mwh));
    }
    if let Some(s) = crate::hw::storage::read() {
        out.push(format!(
            "SSD: {}, {}% used, {}% spare, {}, {:.1} TB written, {} h, {} media errors{}",
            s.model,
            s.used_percent,
            s.spare_percent,
            s.temperature_c.map_or_else(|| "temperature unavailable".to_string(), |temperature| format!("{temperature} °C")),
            s.written_tb,
            s.power_on_hours,
            s.media_errors,
            if s.warning { ", CRITICAL WARNING" } else { "" }
        ));
    }
    match crate::hw::devices::problems() {
        Ok((problems, complete)) => {
            if !complete {
                out.push("Devices: status incomplete".into());
            }
            if problems.is_empty() && complete {
                out.push("Devices: Windows reported no problems".into());
            }
            if !problems.is_empty() {
                out.push("Devices with a problem:".into());
                for d in problems {
                    // Only the bus and vendor/product part: the rest can be a device serial number.
                    let id: String = d.instance_id.split('\\').take(2).collect::<Vec<_>>().join("\\");
                    out.push(format!("  code {}: {} ({id})", d.problem, d.name));
                }
            }
        }
        Err(_) => out.push("Devices: status unavailable".into()),
    }
    out.push(String::new());
    out.push(format!("GrandHonor.log, last {LOG_LINES} lines:"));
    out.extend(log_tail(LOG_LINES));
    out.join("\r\n")
}

/// Puts text on the clipboard as Unicode.
pub fn copy_to_clipboard(owner: isize, text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if owner == 0 { return Err("Clipboard owner is unavailable".into()); }
        let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2).map_err(|e| e.to_string())?;
        let ptr = GlobalLock(mem) as *mut u16;
        if ptr.is_null() {
            let _ = GlobalFree(Some(mem));
            return Err("GlobalLock failed".to_string());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(mem);
        if let Err(error) = OpenClipboard(Some(windows::Win32::Foundation::HWND(owner as *mut _))) {
            let _ = GlobalFree(Some(mem));
            return Err(error.to_string());
        }
        let result = EmptyClipboard().and_then(|()| SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(mem.0))));
        let _ = CloseClipboard();
        if result.is_err() {
            let _ = GlobalFree(Some(mem));
        }
        result.map(|_| ()).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tail_drops_truncated_line_and_limits_records() {
        let path = std::env::temp_dir().join(format!("gh-log-{}", grandhonor_core::protocol::now_dotnet_ticks()));
        std::fs::write(&path, format!("{}\nD:\\private\\secret.zip\nE:/private/note", "x".repeat(200_000))).unwrap();
        assert_eq!(super::read_tail(&path, 60), ["[…]", "[…]"]);
        assert_eq!(super::read_tail(&path, 1), ["[…]"]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn omits_external_paths_from_public_logs() {
        for line in [r"Imported D:\personal\custom.json", r"pnputil \\server\private\test.inf", "E:/personal/path"] {
            assert_eq!(super::private(line), "[…]");
        }
    }

    #[test]
    fn hides_case_variants_without_changing_neighbor_profiles() {
        let result = super::redact_profile(r#"saved: "C:\UseRS\ОЛЬгА\a", C:\Users\Ольга2\b"#, r"C:\Users\Ольга");
        assert_eq!(result, r#"saved: "%USERPROFILE%\a", C:\Users\Ольга2\b"#);
    }
}
