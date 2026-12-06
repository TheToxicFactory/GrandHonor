//! Relative app energy over 24 hours before the newest accepted record of the Windows
//! System Resource Usage Monitor (SRUM). `powercfg /srumutil` (needs
//! administrator rights, which the host has) writes its energy table as CSV; we read it once,
//! delete it and keep the result for five minutes. Nothing runs until the user asks for it on
//! the page: no timer, no background thread when idle.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use grandhonor_core::locale::t;

const CACHE_FOR: Duration = Duration::from_secs(5 * 60);
const TOP: usize = 10;
const DAY_SECONDS: i64 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq)]
pub struct AppUse {
    pub name: String,
    /// Share of all energy apps used in the period, 0–100.
    pub percent: f64,
}

#[derive(Default)]
struct State {
    busy: bool,
    result: Option<(Instant, Result<Vec<AppUse>, String>)>,
}

static STATE: Mutex<State> = Mutex::new(State { busy: false, result: None });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn busy() -> bool {
    state().busy
}

/// The last result while it is fresh (younger than five minutes).
pub fn cached() -> Option<Result<Vec<AppUse>, String>> {
    let s = state();
    s.result.as_ref().filter(|(at, _)| at.elapsed() < CACHE_FOR).map(|(_, r)| r.clone())
}

/// Collects the data on a short-lived thread unless a fresh result exists or one is running.
/// Returns false when nothing was started.
pub fn begin() -> bool {
    {
        let mut s = state();
        if s.busy || s.result.as_ref().is_some_and(|(at, _)| at.elapsed() < CACHE_FOR) {
            return false;
        }
        s.busy = true;
    }
    let started = std::thread::Builder::new()
        .name("app-energy".into())
        .spawn(|| {
            let result = collect();
            let mut s = state();
            s.result = Some((Instant::now(), result));
            s.busy = false;
        })
        .is_ok();
    if !started {
        state().busy = false;
    }
    started
}

fn collect() -> Result<Vec<AppUse>, String> {
    let dir = crate::known_dirs::windows()
        .join("Temp")
        .join(format!("GrandHonor-energy-{}", std::process::id()));
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    // Administrators and SYSTEM only: a user could otherwise swap the file we read.
    crate::scheduler::create_protected_directory(&dir, true)?;
    let result = run_powercfg(&dir.join("srum.csv"));
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn run_powercfg(file: &Path) -> Result<Vec<AppUse>, String> {
    use std::os::windows::process::CommandExt;
    let failed = || t("Windows не отдала данные о расходе", "Windows did not provide usage data", "Windows 未提供耗电数据").to_string();
    let status = std::process::Command::new(crate::known_dirs::system32().join("powercfg.exe"))
        .arg("/srumutil")
        .arg("/output")
        .arg(file)
        .arg("/csv")
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|_| failed())?;
    if !status.success() {
        return Err(failed());
    }
    let bytes = std::fs::read(file).map_err(|_| failed())?;
    Ok(parse(&decode(&bytes)))
}

/// powercfg may write UTF-16 (with BOM) or UTF-8/ANSI text.
fn decode(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{FEFF}').unwrap_or(&text).to_string()
}

fn split_csv(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(std::mem::take(&mut field).trim().to_string()),
            _ => field.push(c),
        }
    }
    fields.push(field.trim().to_string());
    fields
}

/// Seconds since an arbitrary epoch for "YYYY-MM-DD hh:mm[:ss]" (also with '/', '.' or 'T'),
/// or day-first "DD.MM.YYYY hh:mm[:ss]". Only differences matter. Month-first and localized
/// AM/PM formats are not supported; there is no locale-based guessing.
fn timestamp(text: &str) -> Option<i64> {
    if text.len() > 64 || !text.chars().all(|c| c.is_ascii_digit() || c.is_ascii_whitespace()
        || matches!(c, '-' | '/' | '.' | ':' | 'T')) { return None; }
    let nums: Vec<i64> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .take(6)
        .map(|s| s.parse().ok())
        .collect::<Option<_>>()?;
    if nums.len() < 5 {
        return None;
    }
    let (y, mo, d) = if nums[0] > 31 { (nums[0], nums[1], nums[2]) } else if nums[2] > 31 { (nums[2], nums[1], nums[0]) } else { return None };
    let (h, mi, s) = (nums[3], nums[4], *nums.get(5).unwrap_or(&0));
    if !(1..=9999).contains(&y) || !(1..=12).contains(&mo)
        || !(0..=23).contains(&h) || !(0..=59).contains(&mi) || !(0..=59).contains(&s) {
        return None;
    }
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days_in_month = match mo { 2 => if leap { 29 } else { 28 }, 4 | 6 | 9 | 11 => 30, _ => 31 };
    if !(1..=days_in_month).contains(&d) {
        return None;
    }
    // Days from civil date (Howard Hinnant's algorithm).
    let (y2, m2) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe;
    Some(days * 86_400 + h * 3600 + mi * 60 + s)
}

/// Short app name from a SRUM app id: a file path, a packaged app id or a service name.
fn app_name(id: &str) -> String {
    let id = id.trim_matches(|c: char| c == '!' || c.is_whitespace());
    let last = id.rsplit(['\\', '/']).next().unwrap_or(id);
    let last = last.split('!').next().unwrap_or(last);
    let last = match last.rfind('.') {
        Some(dot) if last[dot + 1..].eq_ignore_ascii_case("exe") => &last[..dot],
        _ => last,
    };
    // Packaged apps: "Microsoft.WindowsTerminal_8wekyb3d8bbwe" → "WindowsTerminal".
    if id.contains(['\\', '/']) || !last.contains('_') {
        return last.to_string();
    }
    let family = last.split('_').next().unwrap_or(last);
    family.rsplit('.').next().filter(|s| !s.is_empty()).unwrap_or(family).to_string()
}

/// Top apps by energy over the 24 hours before the newest row in the CSV. Columns are found by
/// name: the app id, the timestamp, and a total energy column, or the sum of the energy columns
/// (without the "on behalf" ones, which repeat energy counted elsewhere).
pub fn parse(text: &str) -> Vec<AppUse> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(header) = lines.next() else { return Vec::new() };
    let header: Vec<String> = split_csv(header).into_iter().map(|h| h.to_ascii_lowercase()).collect();
    let find = |want: &str| header.iter().position(|h| h.replace(' ', "") == want);
    let app_col = find("appid").or_else(|| header.iter().position(|h| h.contains("app"))).unwrap_or(0);
    let Some(time_col) = find("timestamp").or_else(|| header.iter().position(|h| h.contains("time") && !h.contains("cpu")))
        else { return Vec::new() };
    let energy_cols: Vec<usize> = match header.iter().position(|h| h.contains("total") && h.contains("energy")) {
        Some(total) => vec![total],
        None => header
            .iter()
            .enumerate()
            .filter(|(_, h)| h.contains("energy") && !h.contains("behalf"))
            .map(|(i, _)| i)
            .collect(),
    };
    if energy_cols.is_empty() {
        return Vec::new();
    }

    let rows: Vec<(String, i64, f64)> = lines
        .filter_map(|line| {
            let f = split_csv(line);
            let id = f.get(app_col)?.clone();
            // A missing/invalid time cannot establish membership in the displayed window.
            let time = timestamp(f.get(time_col)?)?;
            let mut energy = 0.0f64;
            for &column in &energy_cols {
                let part = f.get(column)?.parse::<f64>().ok()?;
                if !part.is_finite() { return None; }
                if part > 0.0 { energy += part; }
            }
            (!id.is_empty() && energy.is_finite() && energy > 0.0).then_some((id, time, energy))
        })
        .collect();
    let Some(newest) = rows.iter().map(|row| row.1).max() else { return Vec::new() };

    let mut by_app: HashMap<String, (String, f64)> = HashMap::new();
    for (id, time, energy) in rows {
        if newest - time >= DAY_SECONDS {
            continue;
        }
        let name = app_name(&id);
        if name.is_empty() {
            continue;
        }
        let total = &mut by_app.entry(name.to_lowercase()).or_insert_with(|| (name, 0.0)).1;
        *total += energy;
        if !total.is_finite() { return Vec::new(); }
    }
    let total: f64 = by_app.values().map(|v| v.1).sum();
    if !total.is_finite() || total <= 0.0 {
        return Vec::new();
    }
    let mut list: Vec<AppUse> = by_app
        .into_values()
        .map(|(name, energy)| AppUse { name, percent: energy / total * 100.0 })
        .collect();
    list.sort_by(|a, b| b.percent.total_cmp(&a.percent).then_with(|| a.name.cmp(&b.name)));
    list.truncate(TOP);
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\u{FEFF}AppId, UserId, TimeStamp, CpuEnergyConsumption, SocEnergyConsumption, DisplayEnergyConsumption, CpuEnergyConsumptionWorkOnBehalf, TotalEnergyConsumption\r\n\
\"\\Device\\HarddiskVolume3\\Program Files\\Google\\Chrome\\Application\\chrome.exe\", S-1-5-21-1, 2026-11-28 10:00:00, 100, 10, 50, 999, 600\r\n\
\"\\Device\\HarddiskVolume3\\Program Files\\Google\\Chrome\\Application\\chrome.exe\", S-1-5-21-1, 2026-11-28 20:00:00, 100, 10, 50, 999, 200\r\n\
\"Microsoft.WindowsTerminal_8wekyb3d8bbwe\", S-1-5-21-1, 2026-11-28 21:00:00, 1, 1, 1, 0, 200\r\n\
\"\\Device\\HarddiskVolume3\\Windows\\explorer.exe\", S-1-5-21-1, 2026-11-26 09:00:00, 1, 1, 1, 0, 5000\r\n\
\"\\Device\\HarddiskVolume3\\Windows\\System32\\svchost.exe\", S-1-5-18, 2026-11-28 22:00:00, 0, 0, 0, 0, 0\r\n";

    #[test]
    fn parses_total_last_day() {
        let apps = parse(SAMPLE);
        assert_eq!(apps.len(), 2, "{apps:?}");
        assert_eq!(apps[0].name, "chrome");
        assert!((apps[0].percent - 80.0).abs() < 1e-9);
        assert_eq!(apps[1].name, "WindowsTerminal");
        assert!((apps[1].percent - 20.0).abs() < 1e-9);
    }

    #[test]
    fn sums_parts_without_total() {
        let text = "AppId,TimeStamp,CpuEnergy,DisplayEnergy,CpuEnergyWorkOnBehalf\n\
a.exe,28.11.2026 10:00,3,1,50\n\
b.exe,28.11.2026 11:00,4,0,0\n";
        let apps = parse(text);
        assert_eq!(apps[0].name, "a");
        assert_eq!(apps[1].name, "b");
        assert!((apps[0].percent - 50.0).abs() < 1e-9);
    }

    #[test]
    fn utf16_and_empty() {
        let mut bytes = vec![0xFF, 0xFE];
        for u in "AppId,TimeStamp,TotalEnergy\nx.exe,2026-12-06 12:00:00,5\n".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(parse(&decode(&bytes))[0].name, "x");
        assert!(parse("").is_empty());
        assert!(parse("AppId,UserId\nx,y\n").is_empty());
    }

    #[test]
    fn invalid_timestamps_never_enter_or_move_the_latest_24_hour_window() {
        let text = "AppId,TimeStamp,TotalEnergy\n\
latest.exe,2026-12-06 12:00:00,10\n\
recent.exe,2026-12-05 12:00:01,30\n\
cutoff.exe,2026-12-05 12:00:00,5000\n\
old.exe,2026-12-04 15:00:00,5000\n\
broken.exe,not-a-time,100000\n\
missing.exe,,100000\n\
impossible.exe,2026-02-31 12:00:00,100000\n\
bad-hour.exe,2026-12-07 24:00:00,100000\n";
        let apps = parse(text);
        assert_eq!(apps, vec![AppUse { name: "recent".into(), percent: 75.0 }, AppUse { name: "latest".into(), percent: 25.0 }]);
        assert!(parse("AppId,TimeStamp,TotalEnergy\nx.exe,not-a-time,100\ny.exe,,200\n").is_empty());
        assert!(parse("AppId,TotalEnergy\nx.exe,100\n").is_empty());
    }

    #[test]
    fn timestamps_reject_impossible_calendar_and_clock_values() {
        assert_eq!(timestamp("2026-12-06T12:30:45"), timestamp("06.12.2026 12:30:45"));
        assert_eq!(timestamp("2026/12/06 12:30"), timestamp("2026.12.06 12:30:00"));
        assert!(timestamp("2024-02-29 23:59:59").is_some());
        for invalid in ["2025-02-29 12:00", "2026-04-31 12:00", "2026-12-06 24:00",
            "2026-12-06 12:60", "2026-12-06 12:30:60", "999999999999999999-01-01 00:00",
            "broken2026-12-06 12:30:00"] {
            assert!(timestamp(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn nonfinite_energy_and_overflow_never_produce_a_percentage() {
        let text = "AppId,TimeStamp,TotalEnergy\n\
valid.exe,2026-12-06 12:00,5\n\
infinity.exe,2026-12-06 12:00,inf\n\
nan.exe,2026-12-06 12:00,NaN\n\
overflow.exe,2026-12-06 12:00,1e999\n";
        assert_eq!(parse(text), vec![AppUse { name: "valid".into(), percent: 100.0 }]);
        assert!(parse("AppId,TimeStamp,CpuEnergy,DisplayEnergy\nx.exe,2026-12-06 12:00,2,inf\n").is_empty());
        assert!(parse("AppId,TimeStamp,CpuEnergy,DisplayEnergy\nx.exe,2026-12-06 12:00,1e308,1e308\n").is_empty());
        for second in ["a.exe", "b.exe"] {
            let overflow = format!("AppId,TimeStamp,TotalEnergy\na.exe,2026-12-06 12:00,1e308\n{second},2026-12-06 12:00,1e308\n");
            assert!(parse(&overflow).is_empty());
        }
        let large = parse("AppId,TimeStamp,TotalEnergy\na.exe,2026-12-06 12:00,1e307\nb.exe,2026-12-06 12:00,1e307\n");
        assert_eq!(large.len(), 2);
        assert!(large.iter().all(|app| app.percent == 50.0));
    }
}
