//! Starts the panel without administrator rights and talks to it over a named pipe.
//!
//! The host is elevated; the panel only draws what the host sends, so it runs with the user's
//! normal (medium) token taken from Explorer. Only this user (and SYSTEM, administrators) can
//! open the pipe, it takes one client, and the host checks that the client is the very process
//! it started from the verified GrandHonor.Panel.exe before it answers anything.

use std::ffi::c_void;
use std::fs::File;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
    LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::IO::CancelIoEx;
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    DuplicateTokenEx, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, SecurityImpersonation,
    TOKEN_ACCESS_MASK, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY,
    TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation, TokenPrimary, GetTokenInformation,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, NORMAL_PRIORITY_CLASS, CreateProcessW, CreateProcessWithTokenW, GetCurrentProcess,
    GetExitCodeProcess, LOGON_WITH_PROFILE, OpenProcess, OpenProcessToken, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, STARTF_FORCEOFFFEEDBACK, STARTUPINFOW, TerminateProcess,
    CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
use windows_core::{HSTRING, PCWSTR, PWSTR};

/// How long the panel has to connect before the host gives up on it.
const CONNECT_TIMEOUT_MS: u32 = 20_000;

/// The started panel process (owned handle).
pub struct PanelProcess {
    handle: OwnedHandle,
    pid: u32,
}

impl PanelProcess {
    pub fn id(&self) -> u32 {
        self.pid
    }

    /// `Ok(None)` while it runs, `Ok(Some(code))` once it has exited.
    pub fn try_wait(&mut self) -> std::io::Result<Option<u32>> {
        let handle = HANDLE(self.handle.as_raw_handle());
        match unsafe { WaitForSingleObject(handle, 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0u32;
                unsafe { GetExitCodeProcess(handle, &mut code) }.map_err(std::io::Error::other)?;
                Ok(Some(code))
            }
            _ => Err(std::io::Error::last_os_error()),
        }
    }

    pub fn kill(&mut self) -> std::io::Result<()> {
        unsafe { TerminateProcess(HANDLE(self.handle.as_raw_handle()), 1) }.map_err(std::io::Error::other)
    }

    #[cfg(test)]
    pub fn wait(&mut self) -> std::io::Result<()> {
        match unsafe { WaitForSingleObject(HANDLE(self.handle.as_raw_handle()), 5000) } {
            WAIT_OBJECT_0 => Ok(()),
            WAIT_TIMEOUT => Err(std::io::ErrorKind::TimedOut.into()),
            _ => Err(std::io::Error::last_os_error()),
        }
    }

    pub fn exited_within(&self, milliseconds: u32) -> bool {
        unsafe { WaitForSingleObject(HANDLE(self.handle.as_raw_handle()), milliseconds) == WAIT_OBJECT_0 }
    }

    pub fn try_clone(&self) -> std::io::Result<Self> {
        Ok(Self { handle: self.handle.try_clone()?, pid: self.pid })
    }
}

/// The host's end of the pipe, before the panel connects.
pub struct PanelPipe {
    handle: HANDLE,
    pub name: String,
}

unsafe impl Send for PanelPipe {}

impl Drop for PanelPipe {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

struct LocalFreeGuard(*mut c_void);
impl Drop for LocalFreeGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0)));
            }
        }
    }
}

/// Security attributes built from an SDDL string (kept alive with their descriptor).
pub struct SecurityAttributes {
    attributes: SECURITY_ATTRIBUTES,
    _descriptor: LocalFreeGuard,
}

impl SecurityAttributes {
    pub fn from_sddl(sddl: &str) -> Option<Self> {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(sddl), SDDL_REVISION_1, &mut sd, None) }.ok()?;
        Some(Self {
            attributes: SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            },
            _descriptor: LocalFreeGuard(sd.0),
        })
    }

    pub fn as_ptr(&self) -> *const SECURITY_ATTRIBUTES {
        &self.attributes
    }
}

/// A one-client pipe that only this user (at normal integrity), administrators and SYSTEM can open.
pub fn create_pipe() -> Result<PanelPipe, String> {
    let user = crate::scheduler::current_user_sid()?;
    let mut nonce = [0u8; 16];
    getrandom(&mut nonce);
    let name = format!(
        r"\\.\pipe\GrandHonor.Panel.{}.{}",
        std::process::id(),
        nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    // GA for SYSTEM and administrators, read and write for the user; the label lets a
    // medium-integrity process write to it (an elevated creator's default is High).
    let sddl = HSTRING::from(format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;{user})S:(ML;;NW;;;ME)"));
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut sd, None) }
        .map_err(|e| format!("Pipe security: {e}"))?;
    let _guard = LocalFreeGuard(sd.0);
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let handle = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(name.as_str()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64 * 1024,
            64 * 1024,
            0,
            Some(&sa),
        )
    };
    if handle.is_invalid() {
        return Err(format!("CreateNamedPipe failed: {}", std::io::Error::last_os_error()));
    }
    Ok(PanelPipe { handle, name })
}

fn getrandom(buf: &mut [u8]) {
    // BCryptGenRandom through the system-preferred generator.
    use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
    if unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (t >> ((i % 16) * 8)) as u8 ^ (std::process::id() as u8).wrapping_mul(i as u8 + 1);
        }
    }
}

fn host_is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// The signed-in user's normal token, taken from Explorer (the shell window's process).
pub(crate) fn shell_process_token(access: TOKEN_ACCESS_MASK) -> Result<HANDLE, String> {
    unsafe {
        let shell = GetShellWindow();
        if shell.is_invalid() {
            return Err("No shell window".into());
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(shell, Some(&mut pid));
        if pid == 0 {
            return Err("No shell process".into());
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(|e| format!("OpenProcess(shell): {e}"))?;
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, access, &mut token);
        let _ = CloseHandle(process);
        opened.map_err(|e| format!("OpenProcessToken(shell): {e}"))?;
        Ok(token)
    }
}

fn shell_token() -> Result<HANDLE, String> {
    let token = shell_process_token(TOKEN_DUPLICATE)?;
    unsafe {
        let mut primary = HANDLE::default();
        let access = TOKEN_ACCESS_MASK(
            TOKEN_QUERY.0 | TOKEN_DUPLICATE.0 | TOKEN_ASSIGN_PRIMARY.0 | TOKEN_ADJUST_DEFAULT.0 | TOKEN_ADJUST_SESSIONID.0,
        );
        let duplicated = DuplicateTokenEx(token, access, None, SecurityImpersonation, TokenPrimary, &mut primary);
        let _ = CloseHandle(token);
        duplicated.map_err(|e| format!("DuplicateTokenEx: {e}"))?;
        Ok(primary)
    }
}

/// Starts the panel: with the user's normal token when the host is elevated (falling back to
/// the host's own token if Windows refuses), else as a plain child process.
pub fn launch(exe: &std::path::Path, args: &str) -> Result<PanelProcess, String> {
    let dir = exe.parent().map(|d| HSTRING::from(d.as_os_str())).unwrap_or_default();
    let app = HSTRING::from(exe.as_os_str());
    let line = format!("\"{}\" {args}", exe.to_string_lossy());
    // Both launch paths open a transient tray surface. Suppress Windows' app-start
    // cursor for this child only. Normal busy cursors inside controls still work.
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_FORCEOFFFEEDBACK,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();

    if host_is_elevated() {
        match shell_token() {
            Ok(token) => {
                let mut wide: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
                let started = unsafe {
                    CreateProcessWithTokenW(
                        token,
                        LOGON_WITH_PROFILE,
                        &app,
                        Some(PWSTR(wide.as_mut_ptr())),
                        CREATE_UNICODE_ENVIRONMENT | NORMAL_PRIORITY_CLASS,
                        None,
                        &dir,
                        &startup,
                        &mut info,
                    )
                };
                unsafe {
                    let _ = CloseHandle(token);
                }
                match started {
                    Ok(()) => return Ok(finish(info)),
                    Err(err) => crate::log::error(&format!("Panel without elevation failed, starting it elevated: {err}")),
                }
            }
            Err(err) => crate::log::error(&format!("No user token for the panel, starting it elevated: {err}")),
        }
    }
    let mut wide: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
    unsafe {
        CreateProcessW(
            &app,
            Some(PWSTR(wide.as_mut_ptr())),
            None,
            None,
            false,
            NORMAL_PRIORITY_CLASS,
            None,
            PCWSTR(dir.as_ptr()),
            &startup,
            &mut info,
        )
    }
    .map_err(|e| format!("Failed to launch GrandHonor Panel: {e}"))?;
    Ok(finish(info))
}

fn finish(info: PROCESS_INFORMATION) -> PanelProcess {
    unsafe {
        let _ = CloseHandle(info.hThread);
    }
    crate::footprint::full_speed(info.hProcess.0);
    PanelProcess { handle: unsafe { OwnedHandle::from_raw_handle(info.hProcess.0) }, pid: info.dwProcessId }
}

/// Waits for the panel to connect, then checks it is the process that was started. Returns
/// the pipe as a reader and a writer. A panel that exits or does not connect in time ends it.
pub fn accept(pipe: PanelPipe, panel: PanelProcess) -> Result<(File, File), String> {
    let pid = panel.id();
    accept_client(pipe, panel, pid)
}

fn accept_client(mut pipe: PanelPipe, mut panel: PanelProcess, expected_pid: u32) -> Result<(File, File), String> {
    // Wake the guard as soon as ConnectNamedPipe returns. Otherwise every open
    // panel retains a thread and a duplicate process handle for up to 20 seconds.
    let signal = unsafe { CreateEventW(None, true, false, None) }
        .map_err(|e| format!("Create panel connection event: {e}"))?;
    let signal = Arc::new(unsafe { OwnedHandle::from_raw_handle(signal.0) });
    let guard_signal = signal.clone();
    let connected = Arc::new(AtomicBool::new(false));
    let failure = Arc::new(OnceLock::new());
    // Use the original process object. A fast exit must still wake the blocking pipe wait.
    let name = pipe.name.clone();
    let guard_connected = connected.clone();
    let guard_failure = failure.clone();
    // The guard needs its own handle to the pipe: the waiting thread hands its own to a
    // connected panel and may close it at any time, and a closed value can belong to
    // something else by then.
    let mut duplicated = HANDLE::default();
    unsafe {
        DuplicateHandle(GetCurrentProcess(), pipe.handle, GetCurrentProcess(), &mut duplicated, 0, false, DUPLICATE_SAME_ACCESS)
    }
    .map_err(|e| format!("Duplicate panel pipe handle: {e}"))?;
    // A plain handle value crosses into the guard thread, which owns and closes it.
    let guard_pipe = duplicated.0 as isize;
    std::thread::Builder::new().name("panel-connect-guard".into()).stack_size(64 * 1024).spawn(move || {
            let handles = [HANDLE(panel.handle.as_raw_handle()), HANDLE(guard_signal.as_raw_handle())];
            let wait = unsafe { WaitForMultipleObjects(&handles, false, CONNECT_TIMEOUT_MS) };
            if !guard_connected.load(Ordering::Acquire) {
                let error = match wait {
                    WAIT_OBJECT_0 => match panel.try_wait() {
                        Ok(Some(code)) => format!("Panel exited before connecting (exit code {code})"),
                        _ => "Panel exited before connecting".into(),
                    },
                    WAIT_TIMEOUT => "Panel connection timed out".into(),
                    _ => format!("Waiting for panel: {}", std::io::Error::last_os_error()),
                };
                let _ = guard_failure.set(error);
            }
            if guard_failure.get().is_some() && !guard_connected.load(Ordering::Acquire) {
                // A second client makes the pending wait return. A pipe that cannot be opened
                // that way is woken by cancelling its pending operation instead, so a panel
                // that never connects can never leave this thread blocked for good.
                let mut last = std::io::Error::last_os_error();
                let mut woken = false;
                for _ in 0..3 {
                    match unsafe {
                        CreateFileW(
                            &HSTRING::from(name.as_str()),
                            (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                            FILE_SHARE_NONE,
                            None,
                            OPEN_EXISTING,
                            FILE_FLAGS_AND_ATTRIBUTES(0),
                            None,
                        )
                    } {
                        Ok(handle) => {
                            unsafe {
                                let _ = CloseHandle(handle);
                            }
                            woken = true;
                            break;
                        }
                        Err(_) => {
                            last = std::io::Error::last_os_error();
                            std::thread::sleep(std::time::Duration::from_millis(50));
                        }
                    }
                }
                // A busy pipe already has the client this wait is for: leave its I/O alone.
                if !woken && last.raw_os_error() != Some(ERROR_PIPE_BUSY.0 as i32) && unsafe { CancelIoEx(HANDLE(guard_pipe as *mut c_void), None) }.is_err() {
                    crate::log::error("Panel connection guard could not wake the pipe wait");
                }
            }
            unsafe {
                let _ = CloseHandle(HANDLE(guard_pipe as *mut c_void));
            }
        }).map_err(|e| {
            // The guard never ran, so its duplicate of the pipe handle is still ours to close.
            unsafe {
                let _ = CloseHandle(duplicated);
            }
            format!("Could not start panel connection guard: {e}")
        })?;
    let result = unsafe { ConnectNamedPipe(pipe.handle, None) };
    connected.store(true, Ordering::Release);
    unsafe { SetEvent(HANDLE(signal.as_raw_handle())) }
        .map_err(|e| format!("Signal panel connection: {e}"))?;
    if let Err(err) = result
        && err.code() != ERROR_PIPE_CONNECTED.to_hresult()
    {
        // The guard knows why the wait ended; a cancelled wait must not hide that reason.
        if let Some(error) = failure.get() {
            return Err(error.clone());
        }
        return Err(format!("ConnectNamedPipe: {err}"));
    }
    let mut client = 0u32;
    unsafe { GetNamedPipeClientProcessId(pipe.handle, &mut client) }.map_err(|e| format!("Pipe client: {e}"))?;
    if client != expected_pid {
        if client == std::process::id() && let Some(error) = failure.get() {
            return Err(error.clone());
        }
        return Err(format!("Pipe client {client} is not the panel {expected_pid}"));
    }
    let handle = std::mem::replace(&mut pipe.handle, HANDLE::default());
    let writer = unsafe { File::from_raw_handle(handle.0) };
    let reader = writer.try_clone().map_err(|e| e.to_string())?;
    Ok((reader, writer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn a_panel_that_exits_before_connecting_reports_its_exit_status() {
        let pipe = create_pipe().expect("pipe");
        let executable = crate::known_dirs::system32().join("cmd.exe");
        let mut process = launch(&executable, "/d /c exit 31").expect("launch");
        let error = accept(pipe, process.try_clone().unwrap()).expect_err("the panel did not connect");
        assert!(error.contains("31"), "{error}");
        assert!(!error.contains("is not the panel"), "{error}");
        process.wait().unwrap();
    }

    #[test]
    fn the_started_client_connects_and_talks() {
        let pipe = create_pipe().expect("pipe");
        let short = pipe.name.trim_start_matches(r"\\.\pipe\").to_string();
        let ps = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let script = format!(
            "-NoProfile -Command \"$c=[IO.Pipes.NamedPipeClientStream]::new('.', '{short}', [IO.Pipes.PipeDirection]::InOut); $c.Connect(10000); $w=[IO.StreamWriter]::new($c); $w.AutoFlush=$true; $r=[IO.StreamReader]::new($c); $w.WriteLine('0'); $w.WriteLine('echo:' + $r.ReadLine())\""
        );
        let mut process = launch(&ps, &script).expect("launch");
        let (reader, mut writer) = accept(pipe, process.try_clone().unwrap()).expect("accept");
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "0");
        writeln!(writer, "pong").unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "echo:pong");
        process.wait().unwrap();
    }

    #[test]
    fn another_process_is_refused() {
        let pipe = create_pipe().expect("pipe");
        let short = pipe.name.trim_start_matches(r"\\.\pipe\").to_string();
        let ps = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        // The process that connects is not the one the host expects.
        let script = format!("-NoProfile -Command \"$c=[IO.Pipes.NamedPipeClientStream]::new('.', '{short}'); $c.Connect(10000); Start-Sleep 1\"");
        let mut process = launch(&ps, &script).expect("launch");
        let unexpected = process.id() + 4;
        assert!(accept_client(pipe, process.try_clone().unwrap(), unexpected).is_err());
        process.wait().unwrap();
    }
}
