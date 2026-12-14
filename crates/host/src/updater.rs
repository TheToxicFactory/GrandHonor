//! GrandHonor self-update from its GitHub releases, with automatic and manual rollback.
//!
//! 1. `check` reads the latest release from the GitHub API (api.github.com only).
//! 2. `start_update` downloads `GrandHonor-Setup-x64.exe` into a Windows Temp folder only
//!    Administrators and SYSTEM can write, and requires the file's SHA-256 to equal the
//!    `digest` GitHub publishes for that asset. It backs up the installed host and panel to
//!    `%ProgramData%\GrandHonor\rollback`, copies itself next to the setup as the helper, starts
//!    `helper --apply-update <setup>` and lets the host quit.
//! 3. The helper runs the setup silently, starts the new version and waits 15 s. If setup fails
//!    or the new host does not stay up, it restores the backup and starts the old version.
//! 4. `start_rollback` brings back the backed-up version on request (System tab).

use crate::drivers::http::{download_to_file_with, get_text, get_text_once};
use crate::drivers::trust::compute_sha256_hex;
use crate::scheduler::{create_protected_directory, install_root, is_installation_path, is_path_protected};
use grandhonor_core::url_guard::validate_update_redirect;
use grandhonor_core::version::is_newer_version;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows_core::HSTRING;

/// Release files of this repository only (not any github.com path).
const RELEASE_DOWNLOAD_PATH: &str = "/TheToxicFactory/GrandHonor/releases/download/";
const RELEASES_API: &str = "https://api.github.com/repos/TheToxicFactory/GrandHonor/releases/latest";
const SETUP_ASSET: &str = "GrandHonor-Setup-x64.exe";
const MAX_SETUP_SIZE: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub enum State {
    UpToDate,
    Available(Release),
    Failed(String),
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub fn state() -> Option<State> {
    STATE.lock().ok().and_then(|s| s.clone())
}

fn set_state(state: State) {
    if let Ok(mut slot) = STATE.lock() {
        *slot = Some(state);
    }
}

static CHECKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LAST_CHECK: Mutex<Option<Instant>> = Mutex::new(None);
pub const CHECK_INTERVAL: Duration = Duration::from_secs(3600);
const CHECK_COALESCE: Duration = Duration::from_secs(55 * 60);

/// True while a check runs (the panel shows "Checking…" and asks again shortly).
pub fn checking() -> bool {
    CHECKING.load(std::sync::atomic::Ordering::Acquire)
}

/// Asks GitHub for the latest release on a background thread (up to 15 s) and remembers the
/// answer for the panel; the panel stays usable meanwhile.
pub fn check() {
    start_check(false);
}

pub fn check_automatically() {
    if crate::settings::automatic_update_checks() && !installing() {
        start_check(true);
    }
}

fn start_check(automatic: bool) {
    use std::sync::atomic::Ordering;
    if CHECKING.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Ok(mut last) = LAST_CHECK.lock() {
        if automatic && last.is_some_and(|previous| previous.elapsed() < CHECK_COALESCE) {
            CHECKING.store(false, Ordering::Release);
            return;
        }
        *last = Some(Instant::now());
    }
    let spawned = std::thread::Builder::new().name("update-check".into()).stack_size(256 * 1024).spawn(move || {
        match fetch_latest(automatic) {
            Ok(Some(release)) => {
                let changed = !matches!(state(), Some(State::Available(previous)) if previous.version == release.version);
                set_state(State::Available(release));
                if automatic && changed && crate::settings::automatic_update_checks() {
                    crate::osd::notify(crate::osd::Icon::Display, grandhonor_core::locale::t(
                        "Доступно обновление GrandHonor",
                        "GrandHonor update available",
                        "GrandHonor 有可用更新",
                    ));
                }
            }
            Ok(None) => set_state(State::UpToDate),
            Err(err) => {
                crate::log::error(&format!("Update check failed: {err}"));
                if !automatic {
                    set_state(State::Failed(err));
                }
            }
        }
        CHECKING.store(false, Ordering::Release);
    });
    if spawned.is_err() {
        CHECKING.store(false, Ordering::Release);
    }
}

fn fetch_latest(automatic: bool) -> Result<Option<Release>, String> {
    let response = if automatic { get_text_once(RELEASES_API, 8_000) } else { get_text(RELEASES_API, 15_000) }?;
    if matches!(response.status, 403 | 429) && is_rate_limited(&response.body) {
        return Err(rate_limit_message(response.rate_limit_reset));
    }
    if response.status != 200 {
        return Err(if response.status == 403 {
            grandhonor_core::locale::t(
                "GitHub отказал в проверке (часто из-за VPN или лимита запросов). Повторите позже",
                "GitHub refused the check (often a VPN or the request limit). Try again later",
                "GitHub 拒绝了检查（常见于 VPN 或请求限制），请稍后重试",
            )
            .to_string()
        } else {
            format!("{} {}", grandhonor_core::locale::t("Ответ GitHub:", "GitHub answered", "GitHub 返回"), response.status)
        });
    }
    parse_release(&response.body, env!("CARGO_PKG_VERSION"))
}

/// GitHub allows 60 unauthenticated API requests an hour per address; a VPN or a shared
/// address can use them up. Its answer then says "API rate limit exceeded".
fn is_rate_limited(body: &[u8]) -> bool {
    String::from_utf8_lossy(body).contains("rate limit")
}

fn rate_limit_message(reset: Option<u64>) -> String {
    use grandhonor_core::locale::t;
    let minutes = reset.and_then(|unix| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        Some(unix.saturating_sub(now).div_ceil(60).max(1))
    });
    // Whole sentences per language: word order differs, so no glued pieces.
    match minutes {
        Some(m) => t(
            "GitHub временно ограничил проверки с вашего адреса (часто из-за VPN). Повторите через {m} мин",
            "GitHub has paused checks from your address for a while (often a VPN). Try again in {m} min",
            "GitHub 暂时限制了您的地址（常见于 VPN），请在 {m} 分钟后重试",
        )
        .replace("{m}", &m.to_string()),
        None => t(
            "GitHub временно ограничил проверки с вашего адреса (часто из-за VPN). Повторите позже",
            "GitHub has paused checks from your address for a while (often a VPN). Try again later",
            "GitHub 暂时限制了您的地址（常见于 VPN），请稍后重试",
        )
        .to_string(),
    }
}

fn parse_release(body: &[u8], current: &str) -> Result<Option<Release>, String> {
    let json: serde_json::Value = serde_json::from_slice(body).map_err(|e| e.to_string())?;
    let tag = json["tag_name"].as_str().ok_or(grandhonor_core::locale::t("У выпуска нет версии", "Release has no tag", "发布没有版本号"))?;
    let version = tag.trim_start_matches('v').to_string();
    if !is_newer_version(&version, current) {
        return Ok(None);
    }
    let asset = json["assets"]
        .as_array()
        .and_then(|assets| assets.iter().find(|a| a["name"].as_str() == Some(SETUP_ASSET)))
        .ok_or(grandhonor_core::locale::t("В выпуске нет установщика", "The release has no setup file", "发布中没有安装程序"))?;
    let url = asset["browser_download_url"].as_str().ok_or(grandhonor_core::locale::t("Нет адреса загрузки", "No download URL", "没有下载地址"))?.to_string();
    let size = asset["size"].as_u64().ok_or(grandhonor_core::locale::t("Не указан размер", "No size", "未注明大小"))?;
    let sha256 = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or(grandhonor_core::locale::t("GitHub не опубликовал SHA-256 установщика, устанавливать нельзя", "GitHub published no SHA-256 for the setup; refusing to install it", "GitHub 未公布安装程序的 SHA-256，拒绝安装"))?
        .to_string();
    if size == 0 || size > MAX_SETUP_SIZE {
        return Err(grandhonor_core::locale::t("Неожиданный размер установщика", "Unexpected setup size", "安装程序大小异常").into());
    }
    Ok(Some(Release { version, url, size, sha256 }))
}

pub fn rollback_dir() -> PathBuf {
    crate::known_dirs::program_data()
        .join("GrandHonor")
        .join("rollback")
}

/// `C:\ProgramData\GrandHonor` must be writable by administrators and SYSTEM only: under
/// ProgramData a normal user may create folders, and a folder they own could hold a forged
/// "previous version" that a rollback would copy into Program Files and start elevated.
/// Existing untrusted directories are left untouched.
pub(crate) fn ensure_protected_root() -> Result<PathBuf, String> {
    let root = crate::known_dirs::program_data().join("GrandHonor");
    if std::fs::symlink_metadata(&root).is_err()
        && let Err(err) = create_protected_directory(&root, true)
        && !is_path_protected(&root) {
        return Err(err);
    }
    if is_path_protected(&root) { Ok(root) } else {
        crate::log::error(&format!("Rejected update root {} ({})", root.display(), crate::scheduler::describe_security(&root)));
        Err(format!("{}: {}", root.display(), grandhonor_core::locale::t("Папка не защищена", "Folder is not protected", "文件夹未受保护")))
    }
}

fn complete_backup(dir: &Path) -> Option<String> {
    if !is_path_protected(dir) || !dir.join("GrandHonor.exe").is_file() || !dir.join("GrandHonor.Panel.exe").is_file() {
        return None;
    }
    let version = std::fs::read_to_string(dir.join("version.txt")).ok()?;
    let version = version.trim();
    (!version.is_empty() && version.bytes().all(|c| c.is_ascii_digit() || c == b'.')).then(|| version.to_owned())
}

fn available_backup() -> Option<(PathBuf, String)> {
    let canonical = rollback_dir();
    let root = canonical.parent()?;
    if !is_path_protected(root) { return None; }
    [canonical.clone(), root.join("rollback.previous")].into_iter().find_map(|dir| {
        let version = complete_backup(&dir)?;
        Some((dir, version))
    })
}

pub fn rollback_version() -> Option<String> { available_backup().map(|(_, version)| version) }

fn exclusive(root: &Path) -> Result<std::fs::File, String> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().share_mode(0).read(true).write(true).create(true)
        .truncate(false).open(root.join("update.lock")).map_err(|e| e.to_string())
}

struct WorkDir(PathBuf);
impl Drop for WorkDir {
    fn drop(&mut self) {
        if self.0.as_os_str().is_empty() { return; }
        let _ = std::fs::remove_file(self.0.join(SETUP_ASSET));
        if std::fs::remove_dir_all(&self.0).is_ok() { return; }
        use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
        // The helper cannot unlink its own image on Windows. Queue the files first.
        for path in [self.0.join(SETUP_ASSET), self.0.join("GrandHonor-updater.exe"), self.0.clone()] {
            if path.exists() { let _ = unsafe { MoveFileExW(&HSTRING::from(path.as_os_str()), None, MOVEFILE_DELAY_UNTIL_REBOOT) }; }
        }
    }
}

fn staging_dir(tag: &str) -> Result<WorkDir, String> {
    let root = ensure_protected_root()?;
    let dir = root.join(format!("{tag}-{}-{}", std::process::id(), grandhonor_core::protocol::now_dotnet_ticks()));
    create_protected_directory(&dir, true)?;
    Ok(WorkDir(dir))
}

fn helper_staging(expected_tag: &str) -> Option<WorkDir> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let root = rollback_dir();
    let parent = root.parent()?;
    let (tag, ids) = dir.file_name()?.to_str()?.split_once('-')?;
    let (pid, tick) = ids.split_once('-')?;
    (exe.file_name()?.eq_ignore_ascii_case("GrandHonor-updater.exe") && tag == expected_tag &&
        pid.parse::<u32>().is_ok() && tick.parse::<i64>().is_ok() && dir.parent() == Some(parent) &&
        is_path_protected(parent) && is_path_protected(dir)).then(|| WorkDir(dir.to_owned()))
}

fn backup_current() -> Result<(), String> {
    let root = ensure_protected_root()?;
    let _lock = exclusive(&root)?;
    let next = root.join("rollback.next");
    let previous = root.join("rollback.previous");
    let current = rollback_dir();
    if next.exists() { std::fs::remove_dir_all(&next).map_err(|e| e.to_string())?; }
    create_protected_directory(&next, true)?;
    let result = (|| -> Result<(), String> {
        copy_tree(&install_root(), &next, true)?;
        if !next.join("GrandHonor.exe").is_file() || !next.join("GrandHonor.Panel.exe").is_file() {
            return Err("Incomplete installation backup".into());
        }
        std::fs::write(next.join("version.txt"), env!("CARGO_PKG_VERSION")).map_err(|e| e.to_string())?;
        publish_backup(&next, &current, &previous, complete_backup(&current).is_some()).map_err(|e| e.to_string())
    })();
    if result.is_err() { let _ = std::fs::remove_dir_all(next); }
    result
}

fn publish_backup(next: &Path, current: &Path, previous: &Path, current_complete: bool) -> std::io::Result<()> {
    if current_complete {
        if previous.exists() { std::fs::remove_dir_all(previous)?; }
        std::fs::rename(current, previous)?;
    } else if current.exists() {
        std::fs::remove_dir_all(current)?;
    }
    if let Err(error) = std::fs::rename(next, current) {
        if previous.exists() { let _ = std::fs::rename(previous, current); }
        return Err(error);
    }
    if previous.exists() { let _ = std::fs::remove_dir_all(previous); }
    Ok(())
}

/// Files of the installation that a backup skips: the uninstaller (setup writes its own) and
/// renamed copies of running executables.
fn skipped_in_backup(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with(".restore-") || lower.starts_with("unins") || lower.ends_with(".old") || lower == "version.txt"
}

/// Copies `from` into `to` recursively (no links followed). `top` marks the installation root,
/// where uninstaller files are skipped.
fn copy_tree(from: &Path, to: &Path, top: bool) -> Result<(), String> {
    use std::os::windows::fs::MetadataExt;
    for entry in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        if top && skipped_in_backup(&name.to_string_lossy()) {
            continue;
        }
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let target = to.join(&name);
        if std::fs::symlink_metadata(&target).is_ok_and(|m| m.file_attributes() & 0x400 != 0) {
            return Err(format!("Unexpected reparse point: {}", target.display()));
        }
        if std::fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?.file_attributes() & 0x400 != 0 {
            continue;
        } else if kind.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
            copy_tree(&entry.path(), &target, false)?;
        } else {
            copy_with_retry(&entry.path(), &target)?;
        }
    }
    Ok(())
}

/// A file can be held for a moment by the exiting host or the browser: up to 10 s of retries.
fn copy_with_retry(from: &Path, to: &Path) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..20 {
        match std::fs::copy(from, to) {
            Ok(_) => return Ok(()),
            Err(e) => {
                last = e.to_string();
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    Err(format!("{}: {last}", to.display()))
}

fn spawn_helper(dir: &Path, args: &[&str]) -> Result<(), String> {
    let helper = dir.join("GrandHonor-updater.exe");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::copy(&me, &helper).map_err(|e| e.to_string())?;
    Command::new(&helper).args(args).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

static INSTALLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True while an update downloads and is checked (the panel keeps asking meanwhile).
pub fn installing() -> bool {
    INSTALLING.load(std::sync::atomic::Ordering::Acquire)
}

/// Runs `start_update` on its own thread so the panel stays responsive during the download;
/// `done` gets the result (on `Ok` it must quit the host).
pub fn start_update_in_background(release: Release, done: impl FnOnce(Result<(), String>) + Send + 'static) {
    use std::sync::atomic::Ordering;
    if INSTALLING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("update-install".into()).spawn(move || {
        let result = start_update(&release);
        // The result first: the panel keeps asking while INSTALLING is set, so the banner
        // is in place before it stops.
        done(result);
        INSTALLING.store(false, Ordering::Release);
    });
    if spawned.is_err() {
        INSTALLING.store(false, Ordering::Release);
    }
}

/// Downloads, verifies and hands over to the helper. On `Ok` the caller must quit the host.
pub fn start_update(release: &Release) -> Result<(), String> {
    use grandhonor_core::locale::t;
    if !is_installation_path() || !crate::scheduler::safe_update_target(&install_root()) {
        return Err(t(
            "Для обновления установите GrandHonor в защищённую папку.",
            "Updates require a protected GrandHonor installation.",
            "更新需要在受保护的文件夹中安装 GrandHonor。",
        )
        .into());
    }
    let url = url::Url::parse(&release.url).map_err(|e| e.to_string())?;
    if url.scheme() != "https"
        || !grandhonor_core::url_guard::is_trusted_update_host(url.host_str().unwrap_or(""))
        || !(url.host_str() == Some("github.com") && url.path().starts_with(RELEASE_DOWNLOAD_PATH))
    {
        return Err(t("Адрес загрузки не ведёт на выпуск GrandHonor на GitHub.", "The download address is not GrandHonor's GitHub release.", "下载地址不是 GrandHonor 的 GitHub 发布。").into());
    }
    let mut dir = staging_dir("update")?;
    let setup = dir.0.join(SETUP_ASSET);
    let status = download_to_file_with(&url, &setup, release.size, 120_000, validate_update_redirect)?;
    if status != 200 {
        return Err(format!("{} ({status})", t("Загрузка не удалась", "Download failed", "下载失败")));
    }
    let size = std::fs::metadata(&setup).map_err(|e| e.to_string())?.len();
    let hash = compute_sha256_hex(&setup)?;
    if size != release.size || !hash.eq_ignore_ascii_case(&release.sha256) {
        return Err(t("Скачанный установщик не совпадает с контрольной суммой GitHub. Ничего не изменено.", "The downloaded setup does not match GitHub's checksum. Nothing was changed.", "下载的安装程序与 GitHub 校验和不符，未做任何更改。").into());
    }
    backup_current()?;
    crate::settings_transfer::refresh_backup();
    spawn_helper(&dir.0, &["--apply-update", &setup.to_string_lossy()])?;
    dir.0.clear();
    Ok(())
}

/// Hands the rollback to the helper. On `Ok` the caller must quit the host.
pub fn start_rollback() -> Result<(), String> {
    if rollback_version().is_none() {
        return Err(grandhonor_core::locale::t("Прошлая версия не сохранена.", "No previous version is stored.", "没有保存的旧版本。").into());
    }
    let mut dir = staging_dir("rollback")?;
    spawn_helper(&dir.0, &["--apply-rollback"])?;
    dir.0.clear();
    Ok(())
}

fn host_running() -> Option<bool> {
    let name = HSTRING::from("GrandHonor.SingleInstance");
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) } {
        Ok(handle) => {
            unsafe {
                let _ = CloseHandle(handle);
            }
            Some(true)
        }
        Err(e) if e.code() == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND.to_hresult() => Some(false),
        Err(_) => None,
    }
}

fn wait_host_exit(limit: Duration) -> bool {
    let start = Instant::now();
    while host_running() != Some(false) {
        if start.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    true
}

fn start_installed_host() -> Option<std::process::Child> {
    let root = install_root();
    if !crate::scheduler::safe_update_target(&root) { return None; }
    Command::new(root.join("GrandHonor.exe")).arg("--background").spawn().ok()
}

/// The new host must still be running 15 s after start.
fn healthy(child: Option<std::process::Child>) -> bool {
    let Some(mut child) = child else { return false };
    std::thread::sleep(Duration::from_secs(15));
    matches!(child.try_wait(), Ok(None)) && host_running() == Some(true)
}

fn restore_backup() -> Result<PathBuf, String> {
    let app = install_root();
    if !crate::scheduler::safe_update_target(&app) { return Err("The installation folder is not protected.".into()); }
    let root = ensure_protected_root()?;
    let _lock = exclusive(&root)?;
    let Some((dir, version)) = available_backup() else {
        return Err(grandhonor_core::locale::t("Сохранённая прошлая версия лежит в незащищённой папке, восстанавливать её нельзя", "The stored previous version is not in a protected folder; not restoring it", "保存的旧版本不在受保护的文件夹中，无法恢复").into());
    };
    if host_running() != Some(false) { return Err("Host exit not confirmed".into()); }
    restore_files(&dir, &app, || {
        let key = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\GrandHonor_is1";
        if crate::settings::write_hklm_string(key, "DisplayVersion", &version) { Ok(()) }
        else { Err("Could not restore the installed version".into()) }
    })
}

// Preserve extra files in shared directories. Never inject unknown scripts
// into an older extension. Keep them outside the loadable package instead.
fn preserve_extras(current: &Path, next: &Path, retained: &Path, browser: bool) -> Result<(), String> {
    use std::fs;
    use std::os::windows::fs::MetadataExt;
    let err = |e: std::io::Error| e.to_string();
    for entry in fs::read_dir(current).map_err(err)? {
        let entry = entry.map_err(err)?;
        let name = entry.file_name();
        let meta = entry.metadata().map_err(err)?;
        if meta.file_attributes() & 0x400 != 0 { return Err("Unexpected link during restore".into()); }
        let target = next.join(&name);
        if meta.is_dir() {
            preserve_extras(&entry.path(), &target, &retained.join(&name), browser)?;
        } else if !target.try_exists().map_err(err)? {
            let code = browser && target.extension().is_some_and(|ext|
                ["js", "mjs", "css", "html", "json", "bin"].iter().any(|e| ext.eq_ignore_ascii_case(e)));
            let folder = if code { retained } else { next };
            fs::create_dir_all(folder).map_err(err)?;
            copy_with_retry(&entry.path(), &folder.join(&name))?;
        }
    }
    Ok(())
}

// Stage on the installation volume, including for a custom installation path.
// No destination is moved until the entire copy is ready. Undo in reverse on error.
fn restore_files(dir: &Path, app: &Path, commit: impl FnOnce() -> Result<(), String>) -> Result<PathBuf, String> {
    use std::fs;
    let work = app.join(format!(".restore-{}-{}", std::process::id(), grandhonor_core::protocol::now_dotnet_ticks()));
    fs::create_dir(&work).map_err(|e| e.to_string())?;
    let next = work.join("next");
    let old = work.join("old");
    let mut moved = Vec::new();
    let mut published = Vec::new();
    let result = (|| {
        for folder in [&next, &old] { fs::create_dir(folder).map_err(|e| e.to_string())?; }
        copy_tree(dir, &next, true)?;
        for required in ["GrandHonor.exe", "GrandHonor.Panel.exe"] {
            if !next.join(required).is_file() { return Err(format!("Missing {required}")); }
        }
        let mut names = fs::read_dir(&next).map_err(|e| e.to_string())?
            .map(|entry| entry.map(|e| e.file_name())).collect::<std::io::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        for optional in ["BrowserVsr", "GrandHonor.Video.exe", "GrandHonor.VideoHost.json",
                         "GrandHonor.BrowserHost.json", "THIRD-PARTY-NOTICES.txt"] {
            if !next.join(optional).try_exists().map_err(|e| e.to_string())? {
                names.push(optional.into());
            }
        }
        for name in &names {
            let current = app.join(name);
            if current.is_dir() {
                preserve_extras(&current, &next.join(name), &work.join("retained").join(name),
                    name.eq_ignore_ascii_case("BrowserVsr"))?;
            }
        }
        // Publish the entry point last.
        names.sort_by_key(|name| name.eq_ignore_ascii_case("GrandHonor.exe"));
        for name in &names {
            let path = app.join(name);
            if path.try_exists().map_err(|e| e.to_string())? {
                let prior = old.join(name);
                fs::rename(&path, &prior).map_err(|e| format!("{}: {e}", path.display()))?;
                moved.push((prior, path));
            }
        }
        for name in names {
            let staged = next.join(&name);
            if staged.try_exists().map_err(|e| e.to_string())? {
                let path = app.join(name);
                fs::rename(&staged, &path).map_err(|e| e.to_string())?;
                published.push((path, staged));
            }
        }
        commit()
    })();
    if result.is_err() {
        let mut failed = false;
        for (from, to) in published.into_iter().rev().chain(moved.into_iter().rev()) {
            failed |= fs::rename(from, to).is_err();
        }
        if failed { return Err(format!("Incomplete recovery. Retained files in {}", work.display())); }
    }
    if result.is_err() { let _ = fs::remove_dir_all(&work); }
    result.map(|()| work)
}

fn discard_stage(work: &Path) {
    if work.join("retained").is_dir() {
        // Keep only unmatched extension resources, not the entire replaced installation.
        if std::fs::remove_dir_all(work.join("old")).is_err() {
            crate::log::error("Could not remove previous rollback payload");
        }
        let _ = std::fs::remove_dir_all(work.join("next"));
        crate::log::info(&format!("Unmatched extension resources retained in {}", work.display()));
        return;
    }
    if let Err(e) = std::fs::remove_dir_all(work) {
        crate::log::error(&format!("Could not remove restore staging folder: {e}"));
    }
}

fn start_restored_host(work: &Path) -> bool {
    if !healthy(start_installed_host()) {
        crate::log::error(&format!("Restored host failed its startup check. Previous files retained in {}", work.display()));
        return false;
    }
    discard_stage(work);
    true
}

/// Helper entry: `--apply-update <setup>`.
pub fn apply_update(setup: &str) -> i32 {
    let Some(stage) = helper_staging("update") else { return 1 };
    if Path::new(setup) != stage.0.join(SETUP_ASSET) { return 1; }
    crate::log::info("Update helper started");
    if !wait_host_exit(Duration::from_secs(30)) {
        crate::log::error("Update aborted: GrandHonor did not exit");
        return 1;
    }
    let code = Command::new(setup)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"])
        .status()
        .ok()
        .and_then(|s| s.code());
    if code == Some(0) && healthy(start_installed_host()) {
        crate::log::info("Update installed and the new version is running");
        return 0;
    }
    crate::log::error(&format!("Update failed (setup exit {code:?}); restoring the previous version"));
    if !wait_host_exit(Duration::from_secs(10)) {
        crate::log::error("Rollback cancelled: could not confirm host exit");
        return 3;
    }
    match restore_backup() {
        Ok(work) => if start_restored_host(&work) { 2 } else { 3 },
        Err(err) => {
            crate::log::error(&err);
            3
        }
    }
}

/// `--relaunch`: waits for the running GrandHonor to exit, then starts this executable again
/// (after a settings import, so every setting is applied by a clean start).
pub fn relaunch() -> i32 {
    if !wait_host_exit(Duration::from_secs(30)) {
        return 1;
    }
    match std::env::current_exe().and_then(|exe| Command::new(exe).arg("--background").spawn()) {
        Ok(_) => 0,
        Err(err) => {
            crate::log::error(&format!("Relaunch failed: {err}"));
            1
        }
    }
}

/// Starts the `--relaunch` helper and returns; the caller then quits the host.
pub fn spawn_relaunch() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Command::new(exe).arg("--relaunch").spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Helper entry: `--apply-rollback`.
pub fn apply_rollback() -> i32 {
    let Some(_stage) = helper_staging("rollback") else { return 1 };
    if !wait_host_exit(Duration::from_secs(30)) {
        return 1;
    }
    let old_processor_host = rollback_version().is_some_and(|version| {
        grandhonor_core::version::compare_versions(&version, "2.5.6") != std::cmp::Ordering::Greater
    });
    match restore_backup() {
        Ok(work) => {
            // Earlier versions only knew about their own processor profile selections.
            // Restore each scheme before the older host reapplies those selections.
            if old_processor_host {
                if !crate::hw::cpu_profile::restore_retired() {
                    crate::log::error("Could not restore every processor setting before the rollback");
                }
                crate::hw::cpu_profile::restore_original();
            }
            if !start_restored_host(&work) { return 3; }
            crate::log::info("Rolled back to the stored version");
            0
        }
        Err(err) => {
            crate::log::error(&err);
            3
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = r#"{"tag_name":"v2.9.0","assets":[{"name":"GrandHonor-Setup-x64.exe","size":3913582,
        "digest":"sha256:16a1b30d36cebdc1001c922de1de41e0a77d2666be3d962a7aadb27680fedc90",
        "browser_download_url":"https://github.com/o/r/releases/download/v2.9.0/GrandHonor-Setup-x64.exe"}]}"#;

    #[test]
    fn failed_publication_keeps_a_complete_previous_copy() {
        let root = std::env::temp_dir().join(format!("gh-backup-test-{}-{}", std::process::id(), grandhonor_core::protocol::now_dotnet_ticks()));
        let current = root.join("current");
        let next = root.join("next");
        let previous = root.join("previous");
        std::fs::create_dir_all(&current).unwrap();
        std::fs::write(current.join("fixture"), b"old").unwrap();
        assert!(publish_backup(&next, &current, &previous, true).is_err());
        assert_eq!(std::fs::read(current.join("fixture")).unwrap(), b"old");
        std::fs::create_dir(&next).unwrap();
        std::fs::write(next.join("fixture"), b"new").unwrap();
        publish_backup(&next, &current, &previous, true).unwrap();
        assert_eq!(std::fs::read(current.join("fixture")).unwrap(), b"new");
        assert!(!previous.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restore_replaces_payload_removes_new_components_and_preserves_uninstaller() {
        let root = std::env::temp_dir().join(format!("gh-restore-test-{}-{}", std::process::id(), grandhonor_core::protocol::now_dotnet_ticks()));
        let backup = root.join("backup");
        let app = root.join("app");
        for folder in [&backup, &app] { std::fs::create_dir_all(folder.join("BrowserVsr")).unwrap(); }
        std::fs::write(backup.join("GrandHonor.exe"), b"old").unwrap();
        std::fs::write(backup.join("BrowserVsr/shared.js"), b"old-extension").unwrap();
        std::fs::write(app.join("GrandHonor.exe"), b"new").unwrap();
        std::fs::write(app.join("BrowserVsr/user.txt"), b"user").unwrap();
        std::fs::write(app.join("BrowserVsr/new.js"), b"new").unwrap();
        std::fs::write(app.join("GrandHonor.Video.exe"), b"optional").unwrap();
        std::fs::write(app.join("unins000.dat"), b"retain").unwrap();
        assert!(restore_files(&backup, &app, || Ok(())).is_err());
        assert_eq!(std::fs::read(app.join("GrandHonor.exe")).unwrap(), b"new");
        std::fs::write(backup.join("GrandHonor.Panel.exe"), b"panel").unwrap();
        use std::os::windows::fs::OpenOptionsExt;
        let busy = std::fs::OpenOptions::new().read(true).share_mode(0).open(app.join("GrandHonor.exe")).unwrap();
        assert!(restore_files(&backup, &app, || panic!("busy host must prevent commit")).is_err());
        drop(busy);
        assert!(app.join("BrowserVsr/new.js").exists());
        assert_eq!(std::fs::read(app.join("GrandHonor.exe")).unwrap(), b"new");
        assert!(restore_files(&backup, &app, || Err("registry failure".into())).is_err());
        assert_eq!(std::fs::read(app.join("GrandHonor.exe")).unwrap(), b"new");
        assert!(app.join("BrowserVsr/new.js").exists());
        assert!(!app.join("GrandHonor.Panel.exe").exists());
        let work = restore_files(&backup, &app, || Ok(())).unwrap();
        assert_eq!(std::fs::read(work.join("old/GrandHonor.exe")).unwrap(), b"new");
        discard_stage(&work);
        assert_eq!(std::fs::read(app.join("GrandHonor.exe")).unwrap(), b"old");
        assert_eq!(std::fs::read(app.join("BrowserVsr/shared.js")).unwrap(), b"old-extension");
        assert!(!app.join("BrowserVsr/new.js").exists());
        assert_eq!(std::fs::read(app.join("BrowserVsr/user.txt")).unwrap(), b"user");
        assert_eq!(std::fs::read(work.join("retained/BrowserVsr/new.js")).unwrap(), b"new");
        assert!(skipped_in_backup(work.file_name().unwrap().to_str().unwrap()));
        assert!(!app.join("GrandHonor.Video.exe").exists());
        assert_eq!(std::fs::read(app.join("unins000.dat")).unwrap(), b"retain");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn parses_newer_release_and_requires_digest() {
        let release = parse_release(BODY.as_bytes(), "2.1.6").unwrap().unwrap();
        assert_eq!(release.version, "2.9.0");
        assert_eq!(release.size, 3913582);
        assert!(parse_release(BODY.as_bytes(), "2.9.0").unwrap().is_none());
        let no_digest = BODY.replace("sha256:16a1", "md5:16a1");
        assert!(parse_release(no_digest.as_bytes(), "2.1.6").is_err());
    }
}
