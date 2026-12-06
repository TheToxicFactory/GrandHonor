//! Watch an installer and its children without ever killing a running firmware operation.
//! The caller retains its staging directory and busy lease until this function completes.

use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JobObjectBasicAccountingInformation, QueryInformationJobObject,
};
use windows::Win32::System::Threading::{
    CREATE_SUSPENDED, CreateProcessW, GetExitCodeProcess, PROCESS_INFORMATION, ResumeThread,
    STARTUPINFOW, TerminateProcess,
};
use windows_core::{HSTRING, PWSTR};

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { let _ = CloseHandle(self.0); }
    }
}

fn quote_argument(value: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for ch in value.chars() {
        if ch == '\\' {
            slashes += 1;
        } else {
            out.extend(std::iter::repeat_n('\\', slashes * if ch == '"' { 2 } else { 1 }));
            if ch == '"' { out.push('\\'); }
            out.push(ch);
            slashes = 0;
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

pub(super) fn run(
    executable: &Path,
    arguments: &[&str],
    work_dir: &Path,
    notice_after: Duration,
    mut still_running: impl FnMut(),
) -> Result<i32, String> {
    // No KILL_ON_JOB_CLOSE or breakaway flags: closing GrandHonor must not kill firmware,
    // and a bootstrapper's descendants must remain part of the observed operation.
    let job = Handle(unsafe { CreateJobObjectW(None, None) }.map_err(|e| e.to_string())?);
    let app = HSTRING::from(executable.as_os_str());
    let cwd = HSTRING::from(work_dir.as_os_str());
    let mut command = quote_argument(&executable.to_string_lossy());
    for arg in arguments {
        command.push(' ');
        command.push_str(&quote_argument(arg));
    }
    let mut command: Vec<u16> = command.encode_utf16().chain([0]).collect();
    let startup = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(&app, Some(PWSTR(command.as_mut_ptr())), None, None, false,
            CREATE_SUSPENDED, None, &cwd, &startup, &mut process)
    }.map_err(|e| e.to_string())?;
    let child = Handle(process.hProcess);
    let thread = Handle(process.hThread);
    if let Err(err) = unsafe { AssignProcessToJobObject(job.0, child.0) } {
        // The primary thread has never run: no installer/firmware work has begun.
        unsafe { let _ = TerminateProcess(child.0, 1); }
        return Err(format!("Could not track the installer process tree: {err}"));
    }
    if unsafe { ResumeThread(thread.0) } == u32::MAX {
        unsafe { let _ = TerminateProcess(child.0, 1); }
        return Err("Could not start the tracked installer".into());
    }
    drop(thread);
    let started = Instant::now();
    let mut notified = false;
    loop {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let observed = unsafe {
            QueryInformationJobObject(Some(job.0), JobObjectBasicAccountingInformation,
                (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32, None)
        };
        if observed.is_ok() && info.ActiveProcesses == 0 {
            let mut code = 0;
            unsafe { GetExitCodeProcess(child.0, &mut code) }.map_err(|e| e.to_string())?;
            return Ok(code as i32);
        }
        // A monitoring error is not proof of completion. Retain the staging/lease and
        // retry; returning Err here would let the caller delete a live installer's files.
        if !notified && (started.elapsed() >= notice_after || observed.is_err()) {
            notified = true;
            still_running();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_keep_quotes_and_trailing_backslashes() {
        assert_eq!(quote_argument("C:\\two words\\"), "\"C:\\two words\\\\\"");
        assert_eq!(quote_argument("a\"b"), "\"a\\\"b\"");
    }

    #[test]
    fn waits_for_bootstrapper_child_after_notice_timeout() {
        let dir = std::env::temp_dir().join(format!("GrandHonor-installer-test-{}-{}",
            std::process::id(), grandhonor_core::protocol::now_dotnet_ticks()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("payload.txt"), "kept until child exits").unwrap();
        std::fs::write(dir.join("child.ps1"), "Start-Sleep -Milliseconds 700\nCopy-Item -LiteralPath 'payload.txt' -Destination 'observed.txt'\n").unwrap();
        let powershell = crate::known_dirs::system32().join(r"WindowsPowerShell\v1.0\powershell.exe");
        std::fs::write(dir.join("bootstrap.cmd"), format!("@echo off\r\nstart \"\" /b \"{}\" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File child.ps1\r\nexit /b 0\r\n", powershell.display())).unwrap();
        let mut noticed = false;
        let code = run(&crate::known_dirs::system32().join("cmd.exe"), &["/d", "/c", "bootstrap.cmd"],
            &dir, Duration::from_millis(100), || { noticed = true; }).unwrap();
        assert_eq!(code, 0);
        assert!(noticed, "long-running status must not end the operation");
        assert_eq!(std::fs::read_to_string(dir.join("observed.txt")).unwrap(), "kept until child exits");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
