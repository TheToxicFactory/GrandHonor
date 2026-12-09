//! Writes selected by a user run under a verified, unelevated Windows token.
//! A verified driver payload can be opened from protected staging before impersonation.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{GetTokenInformation, ImpersonateLoggedOnUser, RevertToSelf, TokenElevation, TokenLinkedToken, TOKEN_ELEVATION, TOKEN_LINKED_TOKEN, TOKEN_DUPLICATE, TOKEN_QUERY};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

fn elevation(token: HANDLE) -> windows_core::Result<bool> {
    let mut info = TOKEN_ELEVATION::default();
    let mut returned = 0;
    unsafe { GetTokenInformation(token, TokenElevation, Some((&mut info as *mut TOKEN_ELEVATION).cast()), size_of_val(&info) as u32, &mut returned)?; }
    Ok(info.TokenIsElevated != 0)
}

fn as_user<T>(operation: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    // An unsplit elevated account may have no limited token. Refuse the write in that case.
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(|e| e.to_string())?;
    let process = unsafe { OwnedHandle::from_raw_handle(token.0) };
    if !elevation(HANDLE(process.as_raw_handle())).map_err(|e| e.to_string())? {
        return operation();
    }
    impersonate_user(token)?;
    struct Revert;
    impl Drop for Revert {
        fn drop(&mut self) {
            if unsafe { RevertToSelf() }.is_err() { std::process::abort(); }
        }
    }
    let _revert = Revert;
    operation()
}

fn impersonate_user(process: HANDLE) -> Result<(), String> {
    let impersonate = |raw: HANDLE| -> Result<(), String> {
        let user = unsafe { OwnedHandle::from_raw_handle(raw.0) };
        let candidate = HANDLE(user.as_raw_handle());
        if elevation(candidate).map_err(|e| e.to_string())? { return Err("No unelevated user token".into()); }
        unsafe { ImpersonateLoggedOnUser(candidate) }.map_err(|e| e.to_string())
    };
    // File I/O only needs a queryable, duplicable primary token. Launching the
    // panel requests additional rights that a Windows policy may withhold.
    let shell = crate::panel_launch::shell_process_token(TOKEN_QUERY | TOKEN_DUPLICATE).and_then(impersonate);
    let Err(shell_error) = shell else { return Ok(()) };
    let mut linked = TOKEN_LINKED_TOKEN::default();
    let mut returned = 0;
    unsafe { GetTokenInformation(process, TokenLinkedToken, Some((&mut linked as *mut TOKEN_LINKED_TOKEN).cast()), size_of_val(&linked) as u32, &mut returned) }
        .map_err(|e| format!("Explorer: {shell_error}; TokenLinkedToken: {e}"))?;
    impersonate(linked.LinkedToken).map_err(|e| format!("Explorer: {shell_error}; ImpersonateLoggedOnUser: {e}"))
}

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

fn is_reparse_point(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

/// Creates `dir` if needed and checks that neither it nor any folder above it is a link.
pub fn prepare_dir(dir: &Path) -> Result<(), String> {
    as_user(|| prepare(dir))
}

fn prepare(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    if dir.ancestors().any(is_reparse_point) {
        return Err(format!("{}: {}", dir.display(), grandhonor_core::locale::t("это ссылка, GrandHonor не пишет через ссылки", "is a link; GrandHonor does not write through links", "是链接，GrandHonor 不通过链接写入")));
    }
    Ok(())
}

/// Removes a link (not its target) that stands at `path`.
fn remove_link(path: &Path) -> Result<(), String> {
    if is_reparse_point(path) {
        fs::remove_file(path).or_else(|_| fs::remove_dir(path)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn open_no_follow(path: &Path, append: bool) -> Result<fs::File, String> {
    let mut options = OpenOptions::new();
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    if append {
        options.create(true).append(true);
    } else {
        options.create_new(true).write(true);
    }
    options.open(path).map_err(|e| e.to_string())
}

/// Writes the whole file through a temporary file and a rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    as_user(|| replace_contents(path, |file| file.write_all(bytes)))
}

/// The installer owns this fixed directory. Portable installations still use the user token.
pub fn write_manifest(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if path.parent() == Some(crate::scheduler::install_root().as_path()) && crate::scheduler::has_protected_installation() {
        return replace_contents(path, |file| file.write_all(bytes));
    }
    write_atomic(path, bytes)
}

pub fn copy_to_user(source: &Path, destination: &Path) -> Result<(), String> {
    let mut input = fs::File::open(source).map_err(|e| e.to_string())?;
    as_user(|| replace_contents(destination, |file| std::io::copy(&mut input, file).map(|_| ())))
}

fn replace_contents(path: &Path, write: impl FnOnce(&mut fs::File) -> std::io::Result<()>) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().ok_or("No parent directory")?;
    prepare(dir)?;
    let (tmp, mut file) = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".GrandHonor-{}-{id}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(&tmp) {
            Ok(file) => break (tmp, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    };
    let result = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| {
        // Readers that omit FILE_SHARE_DELETE can briefly prevent replacement.
        let mut attempt = 0;
        loop {
            match fs::rename(&tmp, path) {
                Err(error) if matches!(error.raw_os_error(), Some(5 | 32 | 33)) && attempt < 5 => {
                    std::thread::sleep(std::time::Duration::from_millis(20 << attempt));
                    attempt += 1;
                }
                result => break result,
            }
        }
    });
    if result.is_err() { let _ = fs::remove_file(&tmp); }
    result.map_err(|e| e.to_string())
}

/// Appends to a file, creating it when missing.
pub fn append(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or(grandhonor_core::locale::t("Нет папки", "No folder", "没有文件夹"))?;
    as_user(|| {
        prepare(dir)?;
        remove_link(path)?;
        open_no_follow(path, true)?.write_all(bytes).map_err(|e| e.to_string())
    })
}

/// Renames within a folder already checked by `prepare_dir`, replacing a link at the target.
pub fn rename(from: &Path, to: &Path) -> Result<(), String> {
    if is_reparse_point(from) {
        return Err(format!("{} is a link", from.display()));
    }
    as_user(|| fs::rename(from, to).map_err(|e| e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an interactive Windows shell"]
    fn file_worker_uses_a_non_elevated_interactive_token() {
        use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};
        let mut process = HANDLE::default();
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut process) }.unwrap();
        let process = unsafe { OwnedHandle::from_raw_handle(process.0) };
        impersonate_user(HANDLE(process.as_raw_handle())).unwrap();
        struct Reset;
        impl Drop for Reset { fn drop(&mut self) { unsafe { RevertToSelf() }.unwrap(); } }
        let _reset = Reset;
        let mut thread = HANDLE::default();
        unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut thread) }.unwrap();
        let thread = unsafe { OwnedHandle::from_raw_handle(thread.0) };
        assert!(!elevation(HANDLE(thread.as_raw_handle())).unwrap());
        let root = std::env::temp_dir().join(format!("gh-file-token-{}", std::process::id()));
        let path = root.join("settings.json");
        replace_contents(&path, |f| f.write_all(b"first")).unwrap();
        replace_contents(&path, |f| f.write_all(b"balanced")).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"balanced");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn short_lived_reader_does_not_prevent_replacing_a_settings_file() {
        let dir = std::env::temp_dir().join(format!("gh-sharing-test-{}", std::process::id()));
        let path = dir.join("settings.json");
        write_atomic(&path, b"saver").unwrap();
        let reader = OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
        let reader_thread = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            drop(reader);
        });
        let result = write_atomic(&path, b"balanced");
        reader_thread.join().unwrap();
        let contents = fs::read(&path).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(result, Ok(()));
        assert_eq!(contents, b"balanced");
    }

    #[test]
    fn writes_appends_and_replaces_atomically() {
        let dir = std::env::temp_dir().join(format!("gh-safe-fs-{}", std::process::id()));
        let file = dir.join("a.json");
        write_atomic(&file, b"one").unwrap();
        write_atomic(&file, b"two").unwrap();
        append(&file, b"+").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two+");
        assert!(!dir.join("a.json.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
