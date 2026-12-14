//! Native messaging host for the GrandHonor browser extension.
//!
//! The browser starts `GrandHonor.Panel.exe chrome-extension://<id>/` unelevated with its stdio
//! as pipes. This mode sends the extension's options from `settings.json` (key `BrowserVsr`)
//! and sends them again whenever the file changes. It waits on a directory change notification,
//! so it uses no CPU between changes, and exits when the browser closes the port (stdin EOF).

use std::io::{Read, Write};
use std::path::PathBuf;
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_FILE_NAME, FindCloseChangeNotification,
    FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::core::PCWSTR;

/// The only extension allowed to talk to GrandHonor (fixed by the key in its manifest). The key is
/// public, so the origin is not a secret: this link only ever sends options and accepts no commands.
pub const EXTENSION_ORIGIN: &str = "chrome-extension://hkhjfheinfpppebmejofemdgpimphgpd/";

/// Bits of `BrowserVsr`; the default turns enhancement, badge and frame rate on, and leaves
/// NPU upscaling to the user's own choice.
const ENABLED: u32 = 1;
const BADGE: u32 = 2;
const STATS: u32 = 4;
const COMPARE: u32 = 8;
/// NPU upscaling, and Intel options whose bits switch things off; same layout as the host's
/// `settings::browser_vsr`.
const NPU: u32 = 16;
const NO_UPSCALE: u32 = 32;
const NO_FRAME_GEN: u32 = 64;
const SHARPNESS_SHIFT: u32 = 7;
const FRAMES_120: u32 = 512;
const DEFAULT: u32 = ENABLED | BADGE | STATS | NO_UPSCALE;

pub fn is_invocation(arg: &std::ffi::OsStr) -> bool {
    arg.to_str().is_some_and(|s| s.starts_with("chrome-extension://"))
}

pub fn run(origin: &std::ffi::OsStr) {
    if origin.to_str() != Some(EXTENSION_ORIGIN) {
        return;
    }
    let Some(dir) = settings_dir() else { return };
    // The browser closes stdin when the port closes: end the process then.
    std::thread::spawn(|| {
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 4096];
        while matches!(stdin.read(&mut buf), Ok(n) if n > 0) {}
        std::process::exit(0);
    });
    let mut last = None;
    watch(&dir, || send_if_changed(&dir, &mut last));
}

fn watch(dir: &std::path::Path, mut publish: impl FnMut() -> std::io::Result<()>) {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut delay = 1;
    loop {
        let handle = unsafe {
            FindFirstChangeNotificationW(PCWSTR(wide.as_ptr()), false, FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME)
        };
        // Subscribe first so a replacement racing the first read stays signalled.
        if publish().is_err() {
            if let Ok(h) = handle { let _ = unsafe { FindCloseChangeNotification(h) }; }
            return;
        }
        if let Ok(h) = handle {
            while unsafe { WaitForSingleObject(h, INFINITE) }.0 == 0 {
                if unsafe { FindNextChangeNotification(h) }.is_err() { break; }
                delay = 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
                if publish().is_err() {
                    let _ = unsafe { FindCloseChangeNotification(h) };
                    return;
                }
            }
            let _ = unsafe { FindCloseChangeNotification(h) };
        }
        std::thread::sleep(std::time::Duration::from_secs(delay));
        delay = (delay * 2).min(30);
    }
}

/// <profile>\AppData\Roaming\GrandHonor, built like the host's known_dirs::roaming_app_data
/// (from the profile directory, not the redirectable shell folder), so both read one file.
fn settings_dir() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::TOKEN_QUERY;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::Win32::UI::Shell::GetUserProfileDirectoryW;
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = GetUserProfileDirectoryW(token, Some(windows::core::PWSTR(buf.as_mut_ptr())), &mut len).is_ok();
        let _ = CloseHandle(token);
        let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
        if !ok || n == 0 {
            return None;
        }
        let profile = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
        Some(profile.join("AppData").join("Roaming").join("GrandHonor"))
    }
}

/// The options, or None while the file cannot be read or parsed (being replaced): a missing
/// file or key means the defaults, a failed read must not push them over the user's choice.
/// The interface language chosen in GrandHonor (`ru`, `en`, `zh`), or None for the system one.
fn read_options(dir: &std::path::Path) -> Option<(u32, Option<String>, u32)> {
    let text = match grandhonor_core::read_settings(&dir.join("settings.json")) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Some((DEFAULT, None, 0)),
        Err(_) => return None,
    };
    let value = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    let settings = value.get("settings")?.as_object()?;
    let bits = match settings.get("BrowserVsr") {
        Some(v) => u32::try_from(v.as_u64()?).ok()?,
        None => DEFAULT,
    };
    let language = settings.get("Language").and_then(|v| v.as_str()).and_then(|lang| {
        let lang = lang.to_ascii_lowercase();
        ["ru", "en", "zh"].into_iter().find(|code| lang.starts_with(code)).map(str::to_string)
    });
    let extra_steps = settings.get("BrowserHdrShadows").and_then(|v| v.as_u64())
        .filter(|&v| v <= 21).unwrap_or(0) as u32;
    let highlights = settings.get("BrowserHdrHighlights").and_then(|v| v.as_u64())
        .filter(|&v| v <= 21).unwrap_or(0) as u32;
    Some((bits, language, extra_steps | (highlights << 5)))
}

/// The NPU upscaling model shipped next to this executable.
fn npu_model_present() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("BrowserVsr").join("models").join("liveaction-webnn.bin")))
        .is_some_and(|path| path.is_file())
}

fn send_if_changed(dir: &std::path::Path, last: &mut Option<(u32, Option<String>, u32)>) -> std::io::Result<()> {
    let (bits, language, extra_steps) = wait_options(dir);
    send_options(bits, language, extra_steps, last)
}

fn wait_options(dir: &std::path::Path) -> (u32, Option<String>, u32) {
    let mut wait = 100;
    loop {
        if let Some(snapshot) = read_options(dir) { return snapshot; }
        // stdin EOF terminates the native host even while access is denied.
        std::thread::sleep(std::time::Duration::from_millis(wait));
        wait = (wait * 2).min(30_000);
    }
}

fn send_options(bits: u32, language: Option<String>, extra_steps: u32, last: &mut Option<(u32, Option<String>, u32)>) -> std::io::Result<()> {
    let language = language.or_else(|| Some(grandhonor_core::locale::system_language().code().to_string()));
    let current = Some((bits, language.clone(), extra_steps));
    if *last == current {
        return Ok(());
    }
    *last = current;
    let message = serde_json::json!({
        "enabled": bits & ENABLED != 0,
        "videoHdr": bits & 2048 != 0,
        "hdrSteps": (bits >> 12) | (extra_steps << 20),
        "badge": bits & BADGE != 0,
        "stats": bits & STATS != 0,
        "compare": bits & COMPARE != 0,
        // NPU upscaling needs its model, which only a build that ships the extension has.
        "npu": bits & NPU != 0 && npu_model_present(),
        "upscale": bits & NO_UPSCALE == 0,
        "frameGen": bits & NO_FRAME_GEN == 0,
        "frameRate": if bits & FRAMES_120 != 0 { 120 } else { 60 },
        // Stored 0 is the default (medium); the extension gets 0 off .. 3 strong.
        "sharpness": match (bits >> SHARPNESS_SHIFT) & 3 { 1 => 0, 2 => 1, 3 => 3, _ => 2 },
        // On battery the extension limits frame generation (it reads the charger state itself).
        "language": language,
    })
    .to_string();
    let mut out = std::io::stdout().lock();
    out.write_all(&(message.len() as u32).to_le_bytes())?;
    out.write_all(message.as_bytes())?;
    out.flush()
}

#[cfg(test)]
mod tests {
    #[test]
    fn subscription_recovers_and_catches_change_during_first_read() {
        use std::{fs, sync::mpsc, time::Duration};
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("gh-subscribe-{}", grandhonor_core::protocol::now_dotnet_ticks()));
        let path = dir.clone();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut step = 0;
            super::watch(&path, || {
                let snapshot = super::wait_options(&path);
                tx.send(snapshot.0).unwrap();
                step += 1;
                match step {
                    1 => fs::create_dir(&path)?, // subscription initially unavailable
                    2 => fs::write(path.join("settings.json"), r#"{"settings":{"BrowserVsr":513}}"#)?,
                    _ => return Err(std::io::ErrorKind::BrokenPipe.into()),
                }
                Ok(())
            });
        });
        for expected in [super::DEFAULT, super::DEFAULT, 513] {
            assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), expected);
        }
        worker.join().unwrap();
        let file = dir.join("settings.json");
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(file).unwrap();
        assert_eq!(super::read_options(&dir), None);
        let path = dir.clone();
        let (tx, rx) = mpsc::channel();
        let reader = std::thread::spawn(move || tx.send(super::wait_options(&path)).unwrap());
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        drop(lock); // Unlock alone generates no file-change event.
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap().0, 513);
        reader.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_options_as_one_snapshot() {
        let dir = std::env::temp_dir().join(format!("gh-options-{}", grandhonor_core::protocol::now_dotnet_ticks()));
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(super::read_options(&dir), Some((super::DEFAULT, None, 0)));
        let file = dir.join("settings.json");
        std::fs::write(&file, "{").unwrap();
        assert_eq!(super::read_options(&dir), None);
        std::fs::write(&file, r#"{"settings":{"BrowserVsr":513,"Language":"ru-RU"}}"#).unwrap();
        assert_eq!(super::read_options(&dir), Some((513, Some("ru".into()), 0)));
        let hdr = 2048u32 | (21 << 27) | (1 << 12);
        std::fs::write(&file, serde_json::json!({"settings":{"BrowserVsr":hdr,"BrowserHdrShadows":21}}).to_string()).unwrap();
        assert_eq!(super::read_options(&dir), Some((hdr, None, 21)));
        std::fs::write(&file, serde_json::json!({"settings":{"BrowserVsr":hdr,"BrowserHdrShadows":21,"BrowserHdrHighlights":16}}).to_string()).unwrap();
        assert_eq!(super::read_options(&dir), Some((hdr, None, 21 | (16 << 5))));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn origin_must_match() {
        assert!(super::is_invocation(std::ffi::OsStr::new(super::EXTENSION_ORIGIN)));
        assert!(!super::is_invocation(std::ffi::OsStr::new("--shortcut-icon")));
    }
}
