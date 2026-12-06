//! Registration and versioned shortcuts belong to the same rollback as the binaries.
//! The newer uninstaller stays in place; it already recognises the protected rollback copy.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, KEY_WRITE, REG_VALUE_TYPE, RegCloseKey,
    RegDeleteValueW, RegEnumValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows_core::{HSTRING, PWSTR};

const APP_REG: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\GrandHonor_is1";
pub(super) const SNAPSHOT_FILE: &str = "rollback-registration.json";

#[derive(Serialize, Deserialize)]
struct RegistryValue {
    name: String,
    kind: u32,
    data: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    schema: u32,
    version: String,
    registry: Vec<RegistryValue>,
    // Fixed destinations, never arbitrary paths read from a backup.
    programs_shortcut: Option<Vec<u8>>,
    desktop_shortcut: Option<Vec<u8>>,
}

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open_registration(write: bool) -> Result<Key, String> {
    let mut key = HKEY::default();
    let access = KEY_READ | KEY_WOW64_64KEY | if write { KEY_WRITE } else { KEY_READ };
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(APP_REG),
            Some(0),
            access,
            &mut key,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!(
            "Cannot open installation registration: {}",
            status.0
        ));
    }
    Ok(Key(key))
}

fn read_values(key: HKEY) -> Result<Vec<RegistryValue>, String> {
    let mut values = Vec::new();
    for index in 0..256 {
        let mut name = vec![0u16; 16384];
        let mut name_len = name.len() as u32;
        let mut data = vec![0u8; 65536];
        let mut data_len = data.len() as u32;
        let mut kind = 0;
        let status = unsafe {
            RegEnumValueW(
                key,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            return Ok(values);
        }
        if status != ERROR_SUCCESS {
            return Err(format!(
                "Cannot read installation registration: {}",
                status.0
            ));
        }
        data.truncate(data_len as usize);
        values.push(RegistryValue {
            name: String::from_utf16_lossy(&name[..name_len as usize]),
            kind,
            data,
        });
    }
    Err("Installation registration contains too many values".into())
}

fn shortcut_paths(version: &str) -> Result<[PathBuf; 2], String> {
    if !valid_version(version) {
        return Err("Invalid rollback version".into());
    }
    let mut paths = Vec::new();
    for id in [FOLDERID_CommonPrograms, FOLDERID_PublicDesktop] {
        let raw = unsafe { SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None) }
            .map_err(|e| e.to_string())?;
        let folder = unsafe { raw.to_string() }.map(PathBuf::from);
        unsafe {
            CoTaskMemFree(Some(raw.0.cast()));
        }
        paths.push(
            folder
                .map_err(|e| e.to_string())?
                .join(format!("GrandHonor {version}.lnk")),
        );
    }
    Ok([paths.remove(0), paths.remove(0)])
}

fn valid_version(value: &str) -> bool {
    let parts: Vec<_> = value.split('.').collect();
    (3..=4).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
}

fn read_shortcut(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
        Ok(meta) if meta.is_file() && meta.len() <= 65536 => {
            std::fs::read(path).map(Some).map_err(|e| e.to_string())
        }
        Ok(_) => Err(format!(
            "Not a regular installation shortcut: {}",
            path.display()
        )),
    }
}

pub(super) fn save(backup: &Path, version: &str) -> Result<(), String> {
    let paths = shortcut_paths(version)?;
    let mut registry = read_values(open_registration(false)?.0)?;
    registry.retain(|v| !v.name.eq_ignore_ascii_case("DisplayVersion"));
    registry.push(RegistryValue {
        name: "DisplayVersion".into(),
        kind: 1,
        data: version
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect(),
    });
    let snapshot = Snapshot {
        schema: 1,
        version: version.into(),
        registry,
        programs_shortcut: read_shortcut(&paths[0])?,
        desktop_shortcut: read_shortcut(&paths[1])?,
    };
    let bytes = serde_json::to_vec(&snapshot).map_err(|e| e.to_string())?;
    crate::safe_fs::write_atomic(&backup.join(SNAPSHOT_FILE), &bytes)
}

pub(super) fn validate(backup: &Path, version: &str) -> Result<(), String> {
    if !valid_version(version) {
        return Err("Invalid rollback version".into());
    }
    let path = backup.join(SNAPSHOT_FILE);
    if path.exists() {
        let snapshot: Snapshot =
            serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        if snapshot.schema != 1 || snapshot.version != version || snapshot.registry.len() > 256 {
            return Err("Rollback registration does not match the stored version".into());
        }
        let expected: Vec<u8> = version
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        if !snapshot.registry.iter().any(|v| {
            v.name.eq_ignore_ascii_case("DisplayVersion") && v.kind == 1 && v.data == expected
        }) {
            return Err("Rollback registration has an inconsistent DisplayVersion".into());
        }
    }
    Ok(())
}

pub(super) fn restore(backup: &Path, version: &str) -> Result<(), String> {
    let current_version = crate::settings::read_hklm_string(APP_REG, "DisplayVersion");
    let paths = shortcut_paths(version)?;
    let snapshot_path = backup.join(SNAPSHOT_FILE);
    if snapshot_path.exists() {
        let snapshot: Snapshot =
            serde_json::from_slice(&std::fs::read(&snapshot_path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        if snapshot.schema != 1 || snapshot.version != version || snapshot.registry.len() > 256 {
            return Err("Rollback registration does not match the stored version".into());
        }
        let key = open_registration(true)?;
        // The snapshot is inside the same protected backup as the executables. Restore all
        // values, including EstimatedSize and dates, but never arbitrary registry paths.
        for value in read_values(key.0)? {
            if !snapshot
                .registry
                .iter()
                .any(|v| v.name.eq_ignore_ascii_case(&value.name))
            {
                let result = unsafe { RegDeleteValueW(key.0, &HSTRING::from(value.name)) };
                if result != ERROR_SUCCESS {
                    return Err(format!("Cannot restore registry values: {}", result.0));
                }
            }
        }
        for value in &snapshot.registry {
            let result = unsafe {
                RegSetValueExW(
                    key.0,
                    &HSTRING::from(&value.name),
                    Some(0),
                    REG_VALUE_TYPE(value.kind),
                    Some(&value.data),
                )
            };
            if result != ERROR_SUCCESS {
                return Err(format!(
                    "Cannot restore registry value {}: {}",
                    value.name, result.0
                ));
            }
        }
        for (path, data) in paths
            .iter()
            .zip([snapshot.programs_shortcut, snapshot.desktop_shortcut])
        {
            if let Some(data) = data {
                crate::safe_fs::write_atomic(path, &data)?;
            } else if path.exists() {
                std::fs::remove_file(path).map_err(|e| e.to_string())?;
            }
        }
    } else {
        // Backups produced before this fix contain only files/version.txt. Repair the
        // version gate and retain the newer uninstaller instead of disabling downgrade checks.
        if !crate::settings::write_hklm_string(APP_REG, "DisplayVersion", version) {
            return Err("Cannot restore the installed version registration".into());
        }
        if let Some(current) = current_version
            .as_deref()
            .filter(|v| valid_version(v) && *v != version)
        {
            for (from, to) in shortcut_paths(current)?.iter().zip(&paths) {
                if from.exists() {
                    std::fs::copy(from, to).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    if let Some(current) = current_version
        .as_deref()
        .filter(|v| valid_version(v) && *v != version)
    {
        for path in shortcut_paths(current)? {
            if path.exists() {
                std::fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_version_cannot_name_another_shortcut_path() {
        assert!(valid_version("2.8.2"));
        assert!(valid_version("2.8.2.0"));
        for invalid in [
            "",
            "..",
            "2/8/2",
            "2.8.2\\other",
            "2.8.2-beta",
            "2.8",
            "2.8.2.0.1",
        ] {
            assert!(!valid_version(invalid));
        }
    }

    #[test]
    fn inconsistent_registration_is_rejected_before_restoring_files() {
        let dir = std::env::temp_dir().join(format!(
            "gh-registration-{}-{}",
            std::process::id(),
            grandhonor_core::protocol::now_dotnet_ticks()
        ));
        std::fs::create_dir(&dir).unwrap();
        let mut snapshot = Snapshot {
            schema: 1,
            version: "2.8.2".into(),
            registry: vec![],
            programs_shortcut: None,
            desktop_shortcut: None,
        };
        std::fs::write(
            dir.join(SNAPSHOT_FILE),
            serde_json::to_vec(&snapshot).unwrap(),
        )
        .unwrap();
        assert!(validate(&dir, "2.8.2").is_err());
        snapshot.registry.push(RegistryValue {
            name: "DisplayVersion".into(),
            kind: 1,
            data: "2.8.2"
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect(),
        });
        std::fs::write(
            dir.join(SNAPSHOT_FILE),
            serde_json::to_vec(&snapshot).unwrap(),
        )
        .unwrap();
        assert!(validate(&dir, "2.8.2").is_ok());
        assert!(validate(&dir, "2.9.0").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
