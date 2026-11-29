//! `GrandHonor.Panel.exe --open`: what the Start menu and desktop shortcuts run, so opening
//! GrandHonor never shows a UAC prompt when it can be avoided. The panel executable runs with
//! the user's normal rights:
//! 1. GrandHonor already runs: its "open the panel" event is set (the host allows the user to
//!    set it) and the host opens the panel.
//! 2. It does not run but its sign-in task exists: the task starts it elevated without a
//!    prompt, then the event is set as soon as the host has created it.
//! 3. Otherwise GrandHonor.exe is started the usual way (Windows asks for elevation).

use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::System::Threading::{
    EVENT_MODIFY_STATE, GetCurrentProcess, OpenEventW, OpenProcessToken, SetEvent,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PWSTR, w};

const OPEN_EVENT: &str = "GrandHonor.OpenPanel";

/// Sets the running host's event; false when no host has created it.
fn signal_host() -> bool {
    let Ok(event) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(OPEN_EVENT)) }) else {
        return false;
    };
    let set = unsafe { SetEvent(event) }.is_ok();
    unsafe {
        let _ = CloseHandle(event);
    }
    set
}

fn user_sid() -> Option<String> {
    unsafe {
        let mut token = Default::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        let mut buf = vec![0u8; needed as usize];
        let read = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), needed, &mut needed);
        let _ = CloseHandle(token);
        read.ok()?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
        let sid = text.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    }
}

/// Starts the sign-in task GrandHonor registers for this user ("GrandHonor Startup <SID>").
fn run_startup_task() -> bool {
    use std::os::windows::process::CommandExt;
    let Some(sid) = user_sid() else { return false };
    let Some(system) = std::env::var_os("SystemRoot") else { return false };
    let schtasks = std::path::PathBuf::from(system).join(r"System32\schtasks.exe");
    std::process::Command::new(schtasks)
        .args(["/run", "/tn", &format!("GrandHonor Startup {sid}")])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn run() {
    if signal_host() {
        return;
    }
    if run_startup_task() {
        // The host creates the event within a second or two of starting.
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(250));
            if signal_host() {
                return;
            }
        }
    }
    let Some(host) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("GrandHonor.exe"))) else {
        return;
    };
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(host.as_os_str()), None, None, SW_SHOWNORMAL);
    }
}
