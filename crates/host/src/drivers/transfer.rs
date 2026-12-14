use crate::hw::com::ComGuard;
use crate::scheduler::create_protected_directory;
use grandhonor_core::archive::{ArchiveBudget, create_zip_from_directory};
use grandhonor_core::locale::t;
use grandhonor_core::protocol::DriverTransferResult;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FileOpenDialog, FileSaveDialog,
    IFileDialog, IFileOpenDialog, IFileSaveDialog, SIGDN_FILESYSPATH,
};
use windows_core::{HSTRING, Interface, PCWSTR};

const PIPE_PREFIX: &str = r"\\.\pipe\GrandHonor.DriverTransfer.";
const REBOOT_REQUIRED_EXIT_CODE: i32 = 3010;

pub(super) fn dialog_thread(
    show: impl FnOnce() -> Result<Option<PathBuf>, String> + Send + 'static,
) -> Result<Option<PathBuf>, String> {
    bounded_dialog(show, std::time::Duration::from_secs(300))
}

pub(super) fn dialog_timeout() -> String {
    t("Время выбора файла истекло. Повторите попытку.", "File selection timed out. Try again.", "文件选择超时。请重试。").to_string()
}

pub(super) fn bounded_dialog(
    show: impl FnOnce() -> Result<Option<PathBuf>, String> + Send + 'static,
    limit: std::time::Duration,
) -> Result<Option<PathBuf>, String> {
    use std::sync::{atomic::AtomicBool, mpsc};
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) { ACTIVE.store(false, Ordering::Release); }
    }
    let failed = || t("Не удалось открыть диалог выбора файла.", "Could not open the file dialog.", "无法打开文件对话框。").to_string();
    if ACTIVE.swap(true, Ordering::AcqRel) { return Err(failed()); }
    let guard = Guard;
    let (tx, rx) = mpsc::sync_channel(1);
    let thread = std::thread::Builder::new().name("driver-dialog".into()).spawn(move || {
        let _boundary = super::diagnostics::DriverBoundary::enter();
        let _guard = guard;
        let result = show();
        drop(_guard);
        let _ = tx.send(result);
    }).map_err(|_| failed())?;
    match rx.recv_timeout(limit) {
        Ok(value) => value,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            dismiss_dialog(&thread);
            Err(dialog_timeout())
        },
        Err(_) => Err(failed()),
    }
}

fn dismiss_dialog(thread: &std::thread::JoinHandle<()>) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, GetClassNameW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };
    unsafe extern "system" fn close(hwnd: HWND, expected: LPARAM) -> windows_core::BOOL {
        let mut pid = 0;
        let mut class = [0u16; 32];
        let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        let len = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
        if pid == std::process::id() && tid == expected.0 as u32
            && class[..len].iter().copied().eq("#32770".encode_utf16())
        {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        windows_core::BOOL(1)
    }
    let id = unsafe { GetThreadId(HANDLE(thread.as_raw_handle())) };
    if id != 0 && !thread.is_finished() {
        let _ = unsafe { EnumThreadWindows(id, Some(close), LPARAM(id as isize)) };
    }
}

pub fn save_file_dialog(
    title: &str,
    default_file: &str,
    filter_label: &str,
    filter_spec: &str,
    default_ext: &str,
) -> Result<Option<PathBuf>, String> {
    let title = title.to_string();
    let default_file = default_file.to_string();
    let filter_label = filter_label.to_string();
    let filter_spec = filter_spec.to_string();
    let default_ext = default_ext.to_string();

    dialog_thread(move || {
        let _com = ComGuard::sta();
        let dialog: IFileSaveDialog =
            unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| format!("FileSaveDialog failed: {e}"))?;
        let base: IFileDialog = dialog.cast().map_err(|e| e.to_string())?;
        let title_h = HSTRING::from(title);
        let file_h = HSTRING::from(default_file);
        let ext_h = HSTRING::from(default_ext);
        let flabel_h = HSTRING::from(filter_label);
        let fspec_h = HSTRING::from(filter_spec);
        let filters = [COMDLG_FILTERSPEC {
            pszName: PCWSTR(flabel_h.as_ptr()),
            pszSpec: PCWSTR(fspec_h.as_ptr()),
        }];

        unsafe {
            base.SetTitle(&title_h).map_err(|e| e.to_string())?;
            base.SetFileName(&file_h).map_err(|e| e.to_string())?;
            base.SetDefaultExtension(&ext_h).map_err(|e| e.to_string())?;
            base.SetFileTypes(&filters).map_err(|e| e.to_string())?;
            let opts = base.GetOptions().map_err(|e| e.to_string())?;
            base.SetOptions(opts | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM)
                .map_err(|e| e.to_string())?;
            match base.Show(None) {
                Ok(()) => {
                    let item = base.GetResult().map_err(|e| e.to_string())?;
                    let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(|e| e.to_string())?;
                    let path = pwstr.to_string().map_err(|e| e.to_string())?;
                    CoTaskMemFree(Some(pwstr.as_ptr() as *const _));
                    Ok(Some(PathBuf::from(path)))
                }
                Err(err) if err.code().0 as u32 == 0x8007_04C7 => Ok(None), // ERROR_CANCELLED
                Err(err) => Err(err.to_string()),
            }
        }
    })
}

pub fn open_file_dialog(
    title: &str,
    filter_label: &str,
    filter_spec: &str,
) -> Result<Option<PathBuf>, String> {
    let title = title.to_string();
    let filter_label = filter_label.to_string();
    let filter_spec = filter_spec.to_string();

    dialog_thread(move || {
        let _com = ComGuard::sta();
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| format!("FileOpenDialog failed: {e}"))?;
        let base: IFileDialog = dialog.cast().map_err(|e| e.to_string())?;
        let title_h = HSTRING::from(title);
        let flabel_h = HSTRING::from(filter_label);
        let fspec_h = HSTRING::from(filter_spec);
        let filters = [COMDLG_FILTERSPEC {
            pszName: PCWSTR(flabel_h.as_ptr()),
            pszSpec: PCWSTR(fspec_h.as_ptr()),
        }];

        unsafe {
            base.SetTitle(&title_h).map_err(|e| e.to_string())?;
            base.SetFileTypes(&filters).map_err(|e| e.to_string())?;
            let opts = base.GetOptions().map_err(|e| e.to_string())?;
            base.SetOptions(opts | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)
                .map_err(|e| e.to_string())?;
            match base.Show(None) {
                Ok(()) => {
                    let item = base.GetResult().map_err(|e| e.to_string())?;
                    let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(|e| e.to_string())?;
                    let path = pwstr.to_string().map_err(|e| e.to_string())?;
                    CoTaskMemFree(Some(pwstr.as_ptr() as *const _));
                    Ok(Some(PathBuf::from(path)))
                }
                Err(err) if err.code().0 as u32 == 0x8007_04C7 => Ok(None),
                Err(err) => Err(err.to_string()),
            }
        }
    })
}

pub fn export_cli(archive_path: Option<&str>, result_id: Option<&str>) -> i32 {
    let Some(path) = archive_path.filter(|s| !s.trim().is_empty()) else {
        return 2;
    };
    let result = export_drivers(Path::new(path));
    complete_transfer(result, result_id)
}

pub fn import_cli(source_path: Option<&str>, result_id: Option<&str>) -> i32 {
    let Some(path) = source_path.filter(|s| !s.trim().is_empty()) else {
        return 2;
    };
    let result = import_drivers(Path::new(path));
    complete_transfer(result, result_id)
}

pub fn export_drivers(archive_path: &Path) -> DriverTransferResult {
    let staging = make_staging_dir();
    let mut created = false;
    let res = (|| {
        create_protected_directory(&staging, true)?;
        created = true;
        let drivers = staging.join("drivers");
        fs::create_dir(&drivers).map_err(|e| e.to_string())?;
        let staging_str = drivers.to_string_lossy().into_owned();
        let (exit_code, output) = run_pnputil(&["/export-driver", "*", &staging_str])?;
        let packages = scan_drivers(&drivers, None)?;
        if exit_code != 0 || packages == 0 {
            return Err(format!(
                "{}{}",
                t(
                    "Windows не вернула ни одного стороннего драйвера для выгрузки.",
                    "Windows returned no third-party drivers to export.",
                    "Windows 未返回可导出的第三方驱动程序。"
                ),
                detail(exit_code, &output)
            ));
        }

        let target = std::path::absolute(archive_path).map_err(|e| e.to_string())?;
        let archive = staging.join("drivers.zip");
        create_zip_from_directory(&drivers, &archive).map_err(|e| e.to_string())?;
        crate::safe_fs::copy_to_user(&archive, &target)?;
        crate::log::info(&format!("Exported {packages} driver package(s)"));
        Ok(DriverTransferResult {
            succeeded: true,
            package_count: packages as i32,
            reboot_required: false,
            error: None,
        })
    })();
    if created { let _ = fs::remove_dir_all(&staging); }
    match res {
        Ok(r) => r,
        Err(err) => fail(err),
    }
}

pub fn import_drivers(source_path: &Path) -> DriverTransferResult {
    let staging = make_staging_dir();
    let mut created = false;
    let res = (|| {
        let is_inf = source_path.is_file()
            && source_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("inf"));
        let (args, packages) = if is_inf {
            let full = std::path::absolute(source_path).map_err(|e| e.to_string())?;
            (
                vec![
                    "/add-driver".to_string(),
                    full.to_string_lossy().into_owned(),
                    "/install".to_string(),
                ],
                1usize,
            )
        } else {
            let directory = if source_path.is_file() {
                create_protected_directory(&staging, true)?;
                created = true;
                let mut budget = ArchiveBudget::default();
                budget
                    .extract(source_path, &staging)
                    .map_err(|e| e.to_string())?;
                staging.clone()
            } else if source_path.is_dir() {
                create_protected_directory(&staging, true)?;
                created = true;
                scan_drivers(source_path, Some(&staging))?;
                staging.clone()
            } else {
                return Err(t(
                    "Файл или папка с драйверами не найдены.",
                    "The driver file or folder was not found.",
                    "未找到驱动程序文件或文件夹。",
                )
                .to_string());
            };

            let count = scan_drivers(&directory, None)?;
            if count == 0 {
                return Err(t(
                    "В выбранном источнике нет файлов драйверов (*.inf).",
                    "The selected source contains no driver files (*.inf).",
                    "所选来源中没有驱动程序文件 (*.inf)。",
                )
                .to_string());
            }
            let pattern = std::path::absolute(&directory)
                .map_err(|e| e.to_string())?
                .join("*.inf");
            (
                vec![
                    "/add-driver".to_string(),
                    pattern.to_string_lossy().into_owned(),
                    "/subdirs".to_string(),
                    "/install".to_string(),
                ],
                count,
            )
        };

        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let (exit_code, output) = run_pnputil(&arg_refs)?;
        let reboot = exit_code == REBOOT_REQUIRED_EXIT_CODE;
        if exit_code != 0 && !reboot {
            return Err(format!(
                "{}{}",
                t(
                    "Windows отклонила установку драйверов.",
                    "Windows rejected the driver installation.",
                    "Windows 拒绝了驱动程序安装。"
                ),
                detail(exit_code, &output)
            ));
        }

        crate::log::info(&format!("Imported {packages} driver package(s)"));
        Ok(DriverTransferResult {
            succeeded: true,
            package_count: packages as i32,
            reboot_required: reboot,
            error: None,
        })
    })();
    if created { let _ = fs::remove_dir_all(&staging); }
    match res {
        Ok(r) => r,
        Err(err) => fail(err),
    }
}

fn run_pnputil(args: &[&str]) -> Result<(i32, String), String> {
    let sys_dir = crate::known_dirs::system32().join("pnputil.exe");

    crate::log::info("Running pnputil for driver transfer");
    let output = Command::new(&sys_dir)
        .args(args)
        .output()
        .map_err(|_| {
            t(
                "Не удалось запустить pnputil.",
                "Could not start pnputil.",
                "无法启动 pnputil。",
            )
            .to_string()
        })?;
    let code = output.status.code().unwrap_or(1);
    crate::log::info(&format!("pnputil finished with code {code}"));
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok((code, combined))
}

fn detail(exit_code: i32, output: &str) -> String {
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let tail = lines
        .iter()
        .rev()
        .take(3)
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    if tail.is_empty() {
        format!(" (pnputil: {exit_code})")
    } else {
        format!(" (pnputil: {exit_code}) {tail}")
    }
}

fn fail(err: String) -> DriverTransferResult {
    crate::log::error(&format!("Driver transfer failed: {err}"));
    DriverTransferResult {
        succeeded: false,
        package_count: 0,
        reboot_required: false,
        error: Some(err),
    }
}

fn complete_transfer(result: DriverTransferResult, result_id: Option<&str>) -> i32 {
    let code = if result.succeeded { 0 } else { 1 };
    if let Some(id) = result_id
        && id.len() == 32
        && id.chars().all(|c| c.is_ascii_hexdigit())
    {
        let pipe_path = format!("{PIPE_PREFIX}{id}");
        if let Ok(mut f) = OpenOptions::new().write(true).open(&pipe_path)
            && let Ok(json) = serde_json::to_vec(&result)
        {
            let _ = f.write_all(&json);
        }
    }
    code
}

// Directory imports get the same aggregate budget as archives. pnputil only
// sees the protected copy, never a second traversal of the caller's directory.
fn scan_drivers(root: &Path, destination: Option<&Path>) -> Result<usize, String> {
    use grandhonor_core::archive::{MAX_ARCHIVE_ENTRIES, MAX_EXTRACTED_BYTES};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::io::Read;
    let invalid = || t("Недопустимая структура или размер папки драйверов.",
        "Invalid driver folder structure or size.", "驱动程序文件夹结构或大小无效。").to_owned();
    let error = |e: std::io::Error| e.to_string();
    let mut pending = vec![(root.to_owned(), destination.map(Path::to_owned), 0usize)];
    let mut count = 0;
    let mut entries = 0;
    let mut remaining = MAX_EXTRACTED_BYTES;
    while let Some((dir, target, depth)) = pending.pop() {
        // Hold every component without delete/write sharing until child files
        // have been opened. A replacement cannot redirect a checked parent.
        let mut parents = Vec::new();
        if target.is_some() {
            let absolute = std::path::absolute(&dir).map_err(error)?;
            if absolute.components().any(|c| matches!(c, std::path::Component::ParentDir)) { return Err(invalid()); }
            for parent in absolute.ancestors().collect::<Vec<_>>().into_iter().rev() {
                let handle = OpenOptions::new().access_mode(0x80).share_mode(1)
                    .custom_flags(0x0200_0000 | 0x0020_0000).open(parent).map_err(error)?;
                if handle.metadata().map_err(error)?.file_attributes() & 0x400 != 0 { return Err(invalid()); }
                parents.push(handle);
            }
        }
        let metadata = fs::symlink_metadata(&dir).map_err(error)?;
        if depth > 32 || metadata.file_attributes() & 0x400 != 0 { return Err(invalid()); }
        for item in fs::read_dir(&dir).map_err(error)? {
            let item = item.map_err(error)?;
            entries += 1;
            let info = item.metadata().map_err(error)?;
            if entries > MAX_ARCHIVE_ENTRIES || info.file_attributes() & 0x400 != 0 { return Err(invalid()); }
            let path = item.path();
            let out = target.as_ref().map(|d| d.join(item.file_name()));
            if info.is_dir() {
                if let Some(ref folder) = out { fs::create_dir(folder).map_err(error)?; }
                pending.push((path, out, depth + 1));
                continue;
            }
            if !info.is_file() || info.len() > remaining { return Err(invalid()); }
            if path.extension().is_some_and(|s| s.eq_ignore_ascii_case("inf")) { count += 1; }
            if let Some(dest) = out {
                let input = OpenOptions::new().read(true).custom_flags(0x0020_0000).open(path).map_err(error)?;
                if input.metadata().map_err(error)?.file_attributes() & 0x400 != 0 { return Err(invalid()); }
                let mut output = fs::File::create_new(dest).map_err(error)?;
                let written = std::io::copy(&mut input.take(info.len() + 1), &mut output).map_err(error)?;
                if written != info.len() { return Err(invalid()); }
            }
            remaining -= info.len();
        }
    }
    Ok(count)
}

#[test]
fn driver_tree_is_bounded_and_staged() {
    let root = std::env::temp_dir().join(format!("gh-tree-{}", grandhonor_core::protocol::now_dotnet_ticks()));
    let source = root.join("in");
    let target = root.join("out");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(source.join("test.INF"), b"fixture").unwrap();
    assert_eq!(scan_drivers(&source, Some(&target)), Ok(1));
    assert_eq!(fs::read(target.join("test.INF")).unwrap(), b"fixture");
    let deep = (0..33).fold(source.clone(), |p, _| p.join("x"));
    fs::create_dir_all(deep).unwrap();
    assert!(scan_drivers(&source, None).is_err());
    assert!(scan_drivers(&root.join("missing"), None).is_err());
    fs::remove_dir_all(root).unwrap();
}

fn unique_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    format!(
        "{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

fn make_staging_dir() -> PathBuf {
    // Under C:\Windows\Temp, administrators and SYSTEM only: the user's own %TEMP% can be
    // changed by any of the user's programs while pnputil writes there elevated.
    crate::known_dirs::windows().join("Temp").join(format!("GrandHonor-drivers-{}", unique_id()))
}
