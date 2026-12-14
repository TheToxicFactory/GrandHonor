//! Energy use per app for the last 24 hours, from the Windows System Resource Usage Monitor
//! (SRUM) — the same data the Settings "Battery usage" page shows. `powercfg /srumutil` (needs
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
        .join(format!("GrandHonor-energy-{}-{}", std::process::id(), grandhonor_core::protocol::now_dotnet_ticks()));
    // Administrators and SYSTEM only: a user could otherwise swap the file we read.
    crate::scheduler::create_protected_directory(&dir, true)?;
    let result = run_powercfg(&dir.join("srum.csv"));
    let _ = std::fs::remove_dir_all(&dir);
    result
}

pub(super) fn wait_powercfg(child: &mut std::process::Child, seconds: u64, cancelled: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + std::time::Duration::from_secs(seconds);
    while !cancelled() && Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    false
}

#[test]
fn diagnostic_deadline_and_cancellation_stop_child() {
    use std::os::windows::process::CommandExt;
    for cancel in [false, true] {
        let mut child = std::process::Command::new(crate::known_dirs::system32().join("more.com"))
            .creation_flags(0x0800_0000)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn().unwrap();
        assert!(!wait_powercfg(&mut child, if cancel { 60 } else { 0 }, || cancel));
        let end = Instant::now() + std::time::Duration::from_secs(2);
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

fn run_powercfg(file: &Path) -> Result<Vec<AppUse>, String> {
    use std::os::windows::process::CommandExt;
    let failed = || t("Windows не отдала данные о расходе", "Windows did not provide usage data", "Windows 未提供耗电数据").to_string();
    let mut child = std::process::Command::new(crate::known_dirs::system32().join("powercfg.exe"))
        .arg("/srumutil")
        .arg("/output")
        .arg(file)
        .arg("/csv")
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| failed())?;
    if !wait_powercfg(&mut child, 60, || false) {
        return Err(failed());
    }
    use std::io::Read;
    const MAX_CSV: u64 = 32 * 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(file).map_err(|_| failed())?.take(MAX_CSV + 1)
        .read_to_end(&mut bytes).map_err(|_| failed())?;
    if bytes.len() as u64 > MAX_CSV { return Err(failed()); }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_| failed())?.as_secs() as i64;
    let user = crate::scheduler::current_user_sid()?;
    Ok(parse(&decode(&bytes), now, &user))
}

/// powercfg may write UTF-16 (with BOM) or UTF-8/ANSI text.
pub(super) fn decode(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]));
        return char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
    }
    String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).into_owned()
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

/// Convert the calendar time to Unix seconds. Input without a zone follows Windows local time.
fn timestamp(text: &str) -> Option<i64> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn TzSpecificLocalTimeToSystemTime(zone: *const std::ffi::c_void, local: &SYSTEMTIME, utc: &mut SYSTEMTIME) -> i32;
        fn SystemTimeToFileTime(utc: &SYSTEMTIME, time: &mut FILETIME) -> i32;
        fn GetLocaleInfoEx(locale: *const u16, kind: u32, value: *mut u16, count: i32) -> i32;
    }
    let (date, clock) = text.trim().split_once([' ', 'T'])?;
    let fields: Vec<_> = date.split(['-', '.', '/']).map(str::parse::<u16>).collect::<Result<_, _>>().ok()?;
    let &[first, second, third] = fields.as_slice() else { return None };
    let (year, month, day) = if first >= 1601 {
        (first, second, third)
    } else if third >= 1601 {
        let mut order = [0u16; 4];
        let month_first = date.contains('/') && unsafe { GetLocaleInfoEx(std::ptr::null(), 0x21, order.as_mut_ptr(), 4) } > 0 && order[0] == u16::from(b'0');
        if month_first { (third, first, second) } else { (third, second, first) }
    } else { return None };
    let (clock, zone) = if let Some(clock) = clock.strip_suffix('Z') { (clock, Some(0)) }
        else if let Some(pos) = clock.find(['+', '-']) {
            let (h, m) = clock[pos + 1..].split_once(':')?;
            let (h, m) = (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?);
            if !(0..=23).contains(&h) || !(0..=59).contains(&m) { return None; }
            let offset = (h * 60 + m) * 60;
            (&clock[..pos], Some(if clock.as_bytes()[pos] == b'-' { -offset } else { offset }))
        } else { (clock, None) };
    let mut parts = clock.trim().split(':');
    let (hour, minute) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let second = match parts.next() {
        Some(s) => s.split('.').next()?.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() { return None; }
    let local = SYSTEMTIME { wYear: year, wMonth: month, wDay: day, wHour: hour, wMinute: minute, wSecond: second, ..Default::default() };
    let mut utc = local;
    if zone.is_none() && unsafe { TzSpecificLocalTimeToSystemTime(std::ptr::null(), &local, &mut utc) } == 0 { return None; }
    let mut ft = FILETIME::default();
    if unsafe { SystemTimeToFileTime(&utc, &mut ft) } == 0 { return None; }
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    Some((ticks / 10_000_000) as i64 - 11_644_473_600 - zone.unwrap_or(0))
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

/// Top apps for this Windows user during the 24 hours before the current time. Columns are found by
/// name: the app id, the timestamp, and a total energy column, or the sum of the energy columns
/// (without the "on behalf" ones, which repeat energy counted elsewhere).
fn parse(text: &str, now: i64, user: &str) -> Vec<AppUse> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(header) = lines.next() else { return Vec::new() };
    let header: Vec<String> = split_csv(header).into_iter().map(|h| h.to_ascii_lowercase()).collect();
    let find = |want: &str| header.iter().position(|h| h.replace(' ', "") == want);
    let app_col = find("appid").or_else(|| header.iter().position(|h| h.contains("app"))).unwrap_or(0);
    let time_col = find("timestamp").or_else(|| header.iter().position(|h| h.contains("time") && !h.contains("cpu")));
    let (Some(time_col), Some(user_col)) = (time_col, find("userid").or_else(|| find("usersid"))) else { return Vec::new() };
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

    let rows = lines
        .filter_map(|line| {
            let f = split_csv(line);
            let id = f.get(app_col)?.clone();
            let energy: f64 = energy_cols.iter().filter_map(|&c| f.get(c)?.parse::<f64>().ok()).filter(|v| *v > 0.0).sum();
            let time = timestamp(f.get(time_col)?)?;
            (!id.is_empty() && energy.is_finite() && energy > 0.0 && f.get(user_col)?.eq_ignore_ascii_case(user)
                && (0..DAY_SECONDS).contains(&(now - time))).then_some((id, energy))
        });

    let mut by_app: HashMap<String, (String, f64)> = HashMap::new();
    for (id, energy) in rows {
        let name = app_name(&id);
        if name.is_empty() {
            continue;
        }
        by_app.entry(name.to_lowercase()).or_insert_with(|| (name, 0.0)).1 += energy;
    }
    let total: f64 = by_app.values().map(|v| v.1).sum();
    if total <= 0.0 {
        return Vec::new();
    }
    let mut list: Vec<AppUse> = by_app
        .into_values()
        .map(|(name, energy)| AppUse { name, percent: energy * 100.0 / total })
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
    fn rejects_stale_future_unparseable_and_other_accounts() {
        assert_eq!(timestamp("2026-11-28T12:00:00Z"), timestamp("2026-11-28T14:00:00+02:00"));
        assert!(timestamp("2026-02-31T12:00:00Z").is_none());
        let csv = "AppId,UserId,TimeStamp,TotalEnergy\na.exe,A,2020-01-01 12:00,8\nb.exe,B,2026-11-28 11:00,4\nc.exe,A,unknown,3\nd.exe,A,2026-11-29 12:00,99\ne.exe,A,2026-11-28 11:59,1";
        let list = parse(csv, timestamp("2026-11-28 12:00").unwrap(), "A");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "e");
        assert_eq!(list[0].percent, 100.);
    }

    #[test]
    fn parses_total_last_day() {
        let apps = parse(SAMPLE, timestamp("2026-11-28 22:00").unwrap(), "S-1-5-21-1");
        assert_eq!(apps.len(), 2, "{apps:?}");
        assert_eq!(apps[0].name, "chrome");
        assert!((apps[0].percent - 80.0).abs() < 1e-9);
        assert_eq!(apps[1].name, "WindowsTerminal");
        assert!((apps[1].percent - 20.0).abs() < 1e-9);
    }

    #[test]
    fn sums_parts_without_total() {
        let text = "AppId,TimeStamp,CpuEnergy,DisplayEnergy,CpuEnergyWorkOnBehalf,UserId\n\
a.exe,28.11.2026 10:00,3,1,50,A\n\
b.exe,28.11.2026 11:00,4,0,0,A\n";
        let apps = parse(text, timestamp("2026-11-28 12:00").unwrap(), "A");
        assert_eq!(apps[0].name, "a");
        assert_eq!(apps[1].name, "b");
        assert!((apps[0].percent - 50.0).abs() < 1e-9);
    }

    #[test]
    fn utf16_and_empty() {
        let mut bytes = vec![0xFF, 0xFE];
        for u in "AppId,TotalEnergy\nx.exe,5\n".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        assert!(parse(&decode(&bytes), 0, "A").is_empty());
        assert!(parse("", 0, "A").is_empty());
        assert!(parse("AppId,UserId\nx,y\n", 0, "A").is_empty());
    }
}
