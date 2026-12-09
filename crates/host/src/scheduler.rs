use crate::hw::com::{ComGuard, OwnedVariant};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{GENERIC_ALL, GENERIC_WRITE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
    DACL_SECURITY_INFORMATION, GetAce, GetAclInformation, GetTokenInformation, INHERIT_ONLY_ACE,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES,
    FILE_WRITE_DATA, FILE_WRITE_EA, GetFileAttributesW, INVALID_FILE_ATTRIBUTES, WRITE_DAC, WRITE_OWNER,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::System::TaskScheduler::{
    IExecAction, ILogonTrigger, ITaskService, TASK_ACTION_EXEC, TASK_CREATE_OR_UPDATE,
    TASK_LOGON_INTERACTIVE_TOKEN, TASK_RUNLEVEL_HIGHEST, TASK_TRIGGER_LOGON, TaskScheduler,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_core::{BSTR, HSTRING, Interface, PCWSTR, PWSTR};

const TRUSTED_INSTALLER_SID: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
const BUILTIN_ADMINS_SID: &str = "S-1-5-32-544";
const LOCAL_SYSTEM_SID: &str = "S-1-5-18";

const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const REPLACE_MASK: u32 = DELETE.0 | FILE_DELETE_CHILD.0 | WRITE_DAC.0 | WRITE_OWNER.0 | FILE_WRITE_ATTRIBUTES.0;
const WRITE_DELETE_MASK: u32 = REPLACE_MASK | FILE_WRITE_DATA.0 | FILE_APPEND_DATA.0 | FILE_WRITE_EA.0;

const LEGACY_RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "GrandHonor";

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

pub fn create_protected_directory(path: &Path, admins_and_system_only: bool) -> Result<(), String> {
    let sddl = if admins_and_system_only {
        "O:BAD:P(A;OICI;GA;;;BA)(A;OICI;GA;;;SY)"
    } else {
        let user_sid = current_user_sid()?;
        return create_directory_with_sddl(path, &format!("D:P(A;OICI;GA;;;{user_sid})"));
    };
    create_directory_with_sddl(path, sddl)
}

fn create_directory_with_sddl(path: &Path, sddl: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let sddl_h = HSTRING::from(sddl);
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &sddl_h,
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    }
    .map_err(|e| format!("ConvertStringSecurityDescriptor failed: {e}"))?;
    let _sd_guard = LocalFreeGuard(sd.0);

    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let path_h = HSTRING::from(path.as_os_str());
    unsafe {
        windows::Win32::Storage::FileSystem::CreateDirectoryW(&path_h, Some(&sa))
    }
    .map_err(|e| format!("CreateDirectoryW failed: {e}"))?;
    Ok(())
}

pub fn current_user_sid() -> Result<String, String> {
    unsafe {
        let mut token = windows::Win32::Foundation::HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| format!("OpenProcessToken failed: {e}"))?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        let mut buf = vec![0u8; needed as usize];
        let res = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr() as *mut c_void),
            needed,
            &mut needed,
        );
        let _ = windows::Win32::Foundation::CloseHandle(token);
        res.map_err(|e| format!("GetTokenInformation failed: {e}"))?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        sid_to_string(user.User.Sid)
    }
}

fn sid_to_string(sid: PSID) -> Result<String, String> {
    let mut pwstr = PWSTR::null();
    unsafe { ConvertSidToStringSidW(sid, &mut pwstr) }
        .map_err(|e| format!("ConvertSidToStringSidW failed: {e}"))?;
    let _guard = LocalFreeGuard(pwstr.0 as *mut c_void);
    Ok(unsafe { pwstr.to_string().unwrap_or_default() })
}

fn is_trusted_sid(sid_str: &str) -> bool {
    sid_str.eq_ignore_ascii_case(BUILTIN_ADMINS_SID)
        || sid_str.eq_ignore_ascii_case(LOCAL_SYSTEM_SID)
        || sid_str.eq_ignore_ascii_case(TRUSTED_INSTALLER_SID)
}

const INSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\GrandHonor_is1";

fn registered_install_root() -> Option<PathBuf> {
    crate::settings::read_hklm_string(INSTALL_KEY, "InstallLocation")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
}

pub fn install_root() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| registered_install_root()
        .unwrap_or_else(|| crate::known_dirs::program_files().join("GrandHonor"))).clone()
}

pub fn is_installation_path() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let expected = install_root().join("GrandHonor.exe");
    exe.to_string_lossy()
        .eq_ignore_ascii_case(&expected.to_string_lossy())
}

pub fn is_path_protected(path: &Path) -> bool {
    path_denies_untrusted(path, WRITE_DELETE_MASK)
}

fn path_denies_untrusted(path: &Path, mask: u32) -> bool {
    let wide = HSTRING::from(path.as_os_str());
    let attrs = unsafe { GetFileAttributesW(&wide) };
    if attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        return false;
    }

    let mut owner_sid = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let err = unsafe {
        GetNamedSecurityInfoW(
            &wide,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner_sid),
            None,
            Some(&mut dacl),
            None,
            &mut sd,
        )
    };
    if err.0 != 0 || sd.is_invalid() {
        return false;
    }
    let _guard = LocalFreeGuard(sd.0);

    let Ok(owner_str) = sid_to_string(owner_sid) else {
        return false;
    };
    if !is_trusted_sid(&owner_str) || dacl.is_null() {
        return false;
    }

    let mut size_info = ACL_SIZE_INFORMATION::default();
    if unsafe {
        GetAclInformation(
            dacl,
            &mut size_info as *mut _ as *mut c_void,
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    }
    .is_err()
    {
        return false;
    }

    for i in 0..size_info.AceCount {
        let mut ace_ptr: *mut c_void = std::ptr::null_mut();
        if unsafe { GetAce(dacl, i, &mut ace_ptr) }.is_err() || ace_ptr.is_null() {
            return false;
        }
        let header = unsafe { &*(ace_ptr as *const ACE_HEADER) };
        if (header.AceFlags as u32 & INHERIT_ONLY_ACE.0) != 0 {
            continue;
        }
        // Deny ACEs only narrow rights. Fail closed on conditional or object-specific grants.
        if matches!(header.AceType, 1 | 6 | 10 | 12) { continue; }
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE { return false; }
        let ace = unsafe { &*(ace_ptr as *const ACCESS_ALLOWED_ACE) };
        if (ace.Mask & (mask | GENERIC_ALL.0 | GENERIC_WRITE.0)) == 0 {
            continue;
        }
        let sid_ptr = PSID(&ace.SidStart as *const u32 as *mut c_void);
        let Ok(sid_str) = sid_to_string(sid_ptr) else {
            return false;
        };
        if !is_trusted_sid(&sid_str) {
            return false;
        }
    }
    true
}

// An ancestor may permit creation of unrelated children (e.g. C:\). It must never
// permit a standard user to replace our directory, change its ACL or redirect lookup.
fn protected_parents(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    if !matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || parts.next() != Some(Component::RootDir)
        || !parts.all(|part| matches!(part, Component::Normal(_))) {
        return false;
    }
    let Some(parent) = path.parent() else { return false };
    let Some(volume) = parent.ancestors().last() else { return false };
    let drive = HSTRING::from(volume.as_os_str());
    const DRIVE_FIXED: u32 = 3;
    if unsafe { windows::Win32::Storage::FileSystem::GetDriveTypeW(&drive) } != DRIVE_FIXED {
        return false;
    }
    // If removal is interrupted a task may still reference this name. Prevent its re-creation
    // by a standard user even after the installation directory has been deleted.
    is_path_protected(parent)
        && parent.ancestors().skip(1).all(|dir| path_denies_untrusted(dir, REPLACE_MASK))
}

fn protected_tree(path: &Path) -> bool {
    if !is_path_protected(path) {
        return false;
    }
    let Ok(meta) = path.metadata() else { return false };
    if !meta.is_dir() { return true; }
    let Ok(mut children) = path.read_dir() else { return false };
    children.all(|entry| entry.is_ok_and(|item| protected_tree(&item.path())))
}

// Setup calls this copy from its own package before writing or launching installed files.
// A new destination receives its final ACL at creation, including on secondary drives.
pub fn prepare_install_root(path: &Path) -> Result<(), String> {
    if !protected_parents(path) {
        return Err("The parent directory is not protected.".into());
    }
    if !path.try_exists().map_err(|e| e.to_string())? {
        create_directory_with_sddl(path,
            "O:BAD:P(A;OICI;GA;;;BA)(A;OICI;GA;;;SY)(A;OICI;GRGX;;;BU)")?;
        if is_path_protected(path) {
            return Ok(());
        }
        let _ = std::fs::remove_dir(path);
        return Err("The volume did not apply the installation permissions.".into());
    }
    let registered = registered_install_root().is_some_and(|registered|
        path.to_string_lossy().trim_end_matches('\\').eq_ignore_ascii_case(
            registered.to_string_lossy().trim_end_matches('\\')));
    if !registered {
        return Err("Choose a new directory for the first installation.".into());
    }
    if !protected_tree(path) {
        return Err("The installation directory contains unprotected files.".into());
    }
    Ok(())
}

pub fn safe_update_target(root: &Path) -> bool {
    protected_parents(root) && root.is_dir() && protected_tree(root)
}

pub fn has_protected_installation() -> bool {
    if !is_installation_path() {
        return false;
    }
    let root = install_root();
    let host = root.join("GrandHonor.exe");
    let panel = root.join("GrandHonor.Panel.exe");
    is_path_protected(&host)
        && is_path_protected(&panel)
        && is_path_protected(&root)
        && protected_parents(&root)
}

fn startup_task_name() -> Result<String, String> {
    Ok(format!("GrandHonor Startup {}", current_user_sid()?))
}

fn connect_task_service() -> Result<ITaskService, String> {
    let service: ITaskService = unsafe {
        CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)
    }
    .map_err(|e| format!("Windows Task Scheduler is unavailable: {e}"))?;
    let empty = OwnedVariant::default();
    unsafe { service.Connect(&empty.0, &empty.0, &empty.0, &empty.0) }
        .map_err(|e| format!("Task Scheduler Connect failed: {e}"))?;
    Ok(service)
}

pub fn startup_task_enabled() -> bool {
    read_startup_task().unwrap_or(false)
}

pub fn read_startup_task() -> Result<bool, String> {
    let _com = ComGuard::mta();
    let name = startup_task_name()?;
    let service = connect_task_service()?;
    let folder = unsafe { service.GetFolder(&BSTR::from(r"\")) }.map_err(|e| e.to_string())?;
    let task = match unsafe { folder.GetTask(&BSTR::from(name.as_str())) } {
        Ok(task) => task,
        Err(e) if e.code() == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND.to_hresult() => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    unsafe { task.Enabled() }.map(|enabled| enabled.as_bool()).map_err(|e| e.to_string())
}

const TASK_PRIORITY: i32 = 5;

fn startup_task_priority() -> Result<i32, String> {
    let _com = ComGuard::mta();
    let name = startup_task_name()?;
    let service = connect_task_service()?;
    let mut priority = 0;
    unsafe {
        service.GetFolder(&BSTR::from(r"\"))
            .and_then(|folder| folder.GetTask(&BSTR::from(name.as_str())))
            .and_then(|task| task.Definition())
            .and_then(|definition| definition.Settings())
            .and_then(|settings| settings.Priority(&mut priority))
    }
    .map_err(|e| e.to_string())?;
    Ok(priority)
}

pub fn ensure_registered() -> Result<(), String> {
    if !has_protected_installation() {
        return Err(
            "Windows startup requires an administrator-owned installation in a protected folder."
                .to_string(),
        );
    }
    let _com = ComGuard::mta();
    let sid = current_user_sid()?;
    let task_name = format!("GrandHonor Startup {sid}");
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;

    let service = connect_task_service()?;
    let folder = unsafe { service.GetFolder(&BSTR::from(r"\")) }.map_err(|e| e.to_string())?;
    let def = unsafe { service.NewTask(0) }.map_err(|e| e.to_string())?;

    unsafe {
        let reg = def.RegistrationInfo().map_err(|e| e.to_string())?;
        reg.SetDescription(&BSTR::from("Start GrandHonor at Windows sign-in"))
            .map_err(|e| e.to_string())?;

        let principal = def.Principal().map_err(|e| e.to_string())?;
        principal
            .SetUserId(&BSTR::from(sid.as_str()))
            .map_err(|e| e.to_string())?;
        principal
            .SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)
            .map_err(|e| e.to_string())?;
        principal
            .SetRunLevel(TASK_RUNLEVEL_HIGHEST)
            .map_err(|e| e.to_string())?;

        let settings_obj = def.Settings().map_err(|e| e.to_string())?;
        settings_obj
            .SetDisallowStartIfOnBatteries(false.into())
            .map_err(|e| e.to_string())?;
        settings_obj
            .SetStopIfGoingOnBatteries(false.into())
            .map_err(|e| e.to_string())?;
        // The default 7 is below normal (CPU, disk and memory); 5 is an ordinary program.
        settings_obj.SetPriority(TASK_PRIORITY).map_err(|e| e.to_string())?;
        settings_obj
            .SetExecutionTimeLimit(&BSTR::from("PT0S"))
            .map_err(|e| e.to_string())?;

        let triggers = def.Triggers().map_err(|e| e.to_string())?;
        let trigger = triggers.Create(TASK_TRIGGER_LOGON).map_err(|e| e.to_string())?;
        let logon: ILogonTrigger = trigger.cast().map_err(|e| e.to_string())?;
        logon
            .SetUserId(&BSTR::from(sid.as_str()))
            .map_err(|e| e.to_string())?;

        let actions = def.Actions().map_err(|e| e.to_string())?;
        let action = actions.Create(TASK_ACTION_EXEC).map_err(|e| e.to_string())?;
        let exec: IExecAction = action.cast().map_err(|e| e.to_string())?;
        exec.SetPath(&BSTR::from(exe.to_string_lossy().as_ref()))
            .map_err(|e| e.to_string())?;
        exec.SetArguments(&BSTR::from("--background"))
            .map_err(|e| e.to_string())?;

        let empty = OwnedVariant::default();
        folder
            .RegisterTaskDefinition(
                &BSTR::from(task_name.as_str()),
                &def,
                TASK_CREATE_OR_UPDATE.0,
                &empty.0,
                &empty.0,
                TASK_LOGON_INTERACTIVE_TOKEN,
                &empty.0,
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn remove_registered() -> Result<(), String> {
    remove_tasks(true)
}

pub fn remove_legacy_hardware_task() -> Result<(), String> {
    remove_tasks(false)
}

fn remove_tasks(include_startup: bool) -> Result<(), String> {
    let _com = ComGuard::mta();
    let sid = current_user_sid()?;
    let service = connect_task_service()?;
    let folder = unsafe { service.GetFolder(&BSTR::from(r"\")) }.map_err(|e| e.to_string())?;
    let remove = |kind: &str| {
        let name = BSTR::from(format!("GrandHonor {kind} {sid}"));
        match unsafe { folder.DeleteTask(&name, 0) } {
            Ok(()) => Ok(()),
            Err(err) if err.code() == windows_core::HRESULT::from_win32(2) => Ok(()),
            Err(err) => Err(err.to_string()),
        }
    };
    if include_startup { remove("Startup")?; }
    remove("Hardware")
}

static STARTUP: crate::cache::Ttl<bool> = crate::cache::Ttl::new(std::time::Duration::from_secs(60));

/// Cached for a minute (a Task Scheduler RPC per call); a change here clears it.
pub fn is_startup_enabled() -> bool {
    STARTUP.get(|| is_installation_path() && startup_task_enabled())
}

pub fn set_startup_enabled(enabled: bool) -> Result<(), String> {
    STARTUP.clear();
    if enabled {
        ensure_registered()?;
    } else {
        remove_registered()?;
    }
    cleanup_legacy_run_entries();
    Ok(())
}

pub fn migrate_installed_startup() {
    if !is_installation_path() {
        return;
    }
    let _ = remove_legacy_hardware_task();
    // An update keeps the old task: register it again if it still starts below normal priority.
    // A disabled or removed task is left as the user has it.
    if startup_task_priority().is_ok_and(|priority| priority != TASK_PRIORITY)
        && startup_task_enabled()
        && let Err(err) = ensure_registered()
    {
        crate::log::error(&format!("Could not update the GrandHonor startup task: {err}"));
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let expected = format!("\"{}\" --background", exe.to_string_lossy());
    if let Some(prev) = read_hkcu_run_value()
        && prev.eq_ignore_ascii_case(&expected)
        && let Err(err) = set_startup_enabled(true)
    {
        crate::log::error(&format!(
            "Could not migrate GrandHonor Windows startup: {err}"
        ));
    }
}

fn read_hkcu_run_value() -> Option<String> {
    let subkey = HSTRING::from(LEGACY_RUN_KEY);
    let mut key = windows::Win32::System::Registry::HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, Some(0), KEY_READ, &mut key) }.0 != 0 {
        return None;
    }
    let name = HSTRING::from(VALUE_NAME);
    let mut ty = REG_VALUE_TYPE::default();
    let mut bytes = 0u32;
    let st = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut bytes),
        )
    };
    if st.0 != 0 || ty != REG_SZ || bytes < 2 {
        unsafe {
            let _ = RegCloseKey(key);
        }
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    let st = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut bytes),
        )
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    if st.0 != 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn cleanup_legacy_run_entries() {
    let subkey = HSTRING::from(LEGACY_RUN_KEY);
    let mut key = windows::Win32::System::Registry::HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, Some(0), KEY_WRITE, &mut key) }.0 == 0 {
        let name = HSTRING::from(VALUE_NAME);
        unsafe {
            let _ = RegDeleteValueW(key, &name);
            let _ = RegCloseKey(key);
        }
    }
    {
        let lnk = crate::known_dirs::roaming_app_data()
            .join(r"Microsoft\Windows\Start Menu\Programs\Startup")
            .join("GrandHonor.lnk");
        let _ = std::fs::remove_file(lnk);
    }
}

/// The folder's owner and access list as SDDL, for the log when a protection check fails.
pub fn describe_security(path: &Path) -> String {
    use windows::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;
    let wide = HSTRING::from(path.as_os_str());
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let info = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let err = unsafe { GetNamedSecurityInfoW(&wide, SE_FILE_OBJECT, info, None, None, None, None, &mut sd) };
    if err.0 != 0 || sd.is_invalid() {
        return format!("security not readable ({})", err.0);
    }
    let _guard = LocalFreeGuard(sd.0);
    let mut text = PWSTR::null();
    let ok = unsafe { ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, SDDL_REVISION_1, info, &mut text, None) }.is_ok();
    if !ok || text.is_null() {
        return "security not convertible".into();
    }
    let out = unsafe { text.to_string() }.unwrap_or_default();
    let _ = unsafe { LocalFree(Some(HLOCAL(text.0 as *mut _))) };
    out
}
