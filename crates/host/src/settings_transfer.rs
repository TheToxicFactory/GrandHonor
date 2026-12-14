//! Export and import of GrandHonor settings, and the automatic settings backup.
//!
//! Every user choice lives in `%APPDATA%\GrandHonor\settings.json` (`settings::store`). Updates
//! and repairs never touch that file, so nothing is lost on update. On top of that:
//! - System → Export settings writes them to a JSON file the user picks;
//! - System → Import settings reads such a file, stores the values and restarts GrandHonor,
//!   which applies everything (limits, backlight, touchpad, presets, language) at start-up;
//! - `%LOCALAPPDATA%\GrandHonor\settings-backup.json` is refreshed at every start and before
//!   every update, and is the default file offered by Import.

use crate::settings::{self, StoredValue, store::FORMAT};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};

/// An export of every user setting is a few kilobytes; anything far larger is not one.
const MAX_IMPORT_BYTES: usize = 1024 * 1024;

pub fn backup_path() -> PathBuf {
    crate::log::log_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir)
        .join("settings-backup.json")
}

pub(crate) fn encode(values: Vec<(String, StoredValue)>) -> Result<String, String> {
    let text = settings::store::render(&values.into_iter().collect());
    // The import limit also applies to exports. Never replace a recoverable file
    // with an empty or unusable one.
    parse(&text)?;
    Ok(text)
}

fn parse(text: &str) -> Result<Vec<(String, StoredValue)>, String> {
    if text.len() > MAX_IMPORT_BYTES {
        return Err(grandhonor_core::locale::t(
            "Файл настроек превышает ограничение импорта 1 МиБ.",
            "The settings file exceeds the 1 MiB import limit.",
            "设置文件超过 1 MiB 的导入限制。",
        ).into());
    }
    let root: Value = serde_json::from_str(text).map_err(|e| format!("{}: {e}", grandhonor_core::locale::t("Это не файл настроек", "Not a settings file", "不是设置文件")))?;
    if root["format"].as_str() != Some(FORMAT) {
        return Err(grandhonor_core::locale::t("Это не экспорт настроек GrandHonor.", "This file is not a GrandHonor settings export.", "此文件不是 GrandHonor 设置导出。").into());
    }
    let map = root["settings"].as_object().ok_or(grandhonor_core::locale::t("В файле нет настроек.", "The file has no settings.", "文件中没有设置。"))?;
    let mut values = map
        .iter()
        .filter(|(name, _)| settings::is_user_setting(name))
        .map(|(name, v)| match v {
            Value::Number(n) => n.as_u64().filter(|&n| n <= u32::MAX as u64).map(|n| StoredValue::Dword(n as u32)),
            Value::String(s) if s.encode_utf16().count() <= 32_767 => Some(StoredValue::Text(s.clone())),
            _ => None,
        }.map(|v| (name.clone(), v)).ok_or_else(|| format!("{}: {name}", grandhonor_core::locale::t("Неверное значение настройки", "Invalid setting value", "设置值无效"))))
        .collect::<Result<Vec<_>, _>>()?;
    if values.is_empty() {
        return Err(grandhonor_core::locale::t("В файле нет настроек.", "The file contains no settings.", "文件中没有设置。").into());
    }
    // Match the store's BTreeMap order even when serde_json preserves input order.
    values.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(values)
}

fn write_file(path: &Path, automatic: bool) -> Result<(), String> {
    let values = settings::store::export_snapshot()?;
    if automatic && values.is_empty() { return Ok(()); }
    let text = encode(values)?;
    crate::safe_fs::write_atomic(path, text.as_bytes())
}

/// Refreshes the automatic backup (start-up, before updates). Errors are only logged.
pub fn refresh_backup() {
    if let Err(err) = write_file(&backup_path(), true) {
        crate::log::error(&format!("Settings backup failed: {err}"));
    }
}

/// System → Export settings.
pub fn export_dialog() -> Result<bool, String> {
    let Some(path) = crate::drivers::transfer::save_file_dialog(
        grandhonor_core::locale::t("Экспорт настроек GrandHonor", "Export GrandHonor settings", "导出 GrandHonor 设置"),
        "GrandHonor-settings.json",
        "JSON",
        "*.json",
        "json",
    )?
    else {
        return Ok(false);
    };
    write_file(&path, false)?;
    Ok(true)
}

/// System → Import settings. On `Ok(true)` the caller restarts GrandHonor.
pub fn import_dialog() -> Result<bool, String> {
    let Some(path) = crate::drivers::transfer::open_file_dialog(
        grandhonor_core::locale::t("Импорт настроек GrandHonor", "Import GrandHonor settings", "导入 GrandHonor 设置"),
        "JSON",
        "*.json",
    )?
    else {
        return Ok(false);
    };
    // Never read an unbounded file into memory: the limit is enforced before parsing.
    let mut text = String::new();
    std::fs::File::open(&path)
        .map_err(|e| e.to_string())?
        .take((MAX_IMPORT_BYTES + 1) as u64)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    let values = parse(&text)?;
    // Keep what was there before, in case the imported file was the wrong one.
    settings::store::import(&values, &backup_path().with_file_name("settings-before-import.json"))?;
    let written = values.len();
    crate::log::info(&format!("Imported {written} settings"));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_snapshot_roundtrip_and_limits() {
        let old = r#"{"format":"GrandHonor settings","version":"2.5.6","settings":{"Language":"zh","BrowserVsr":39,"FullChargeOnce":1,"Profile.Ac.2.Display":42}}"#;
        let values = parse(old).unwrap();
        assert_eq!(values.len(), 3);
        assert_eq!(parse(&super::encode(values.clone()).unwrap()).unwrap(), values);
        assert!(super::encode(vec![]).is_err());
        assert!(super::encode(vec![("Language".into(), StoredValue::Text("x".repeat(32768)))]).is_err());
        let oversized = (0..35).map(|i| (format!("Key{i}"), StoredValue::Text("a".repeat(32767)))).collect();
        assert!(super::encode(oversized).is_err());
    }

    #[test]
    fn parses_exports_and_rejects_foreign_files() {
        let ok = r#"{"format":"GrandHonor settings","version":"2.2.3","settings":
            {"Language":"ru","CpuLimitBalanced":30,"PerformanceModeActive":1,"Bad-Name":2}}"#;
        let values = parse(ok).unwrap();
        assert!(values.contains(&("Language".into(), StoredValue::Text("ru".into()))));
        assert!(values.contains(&("CpuLimitBalanced".into(), StoredValue::Dword(30))));
        assert!(!values.iter().any(|(n, _)| n == "PerformanceModeActive" || n == "Bad-Name"));
        assert!(parse(r#"{"format":"other","settings":{"A":1}}"#).is_err());
        assert!(parse("not json").is_err());
        let invalid = r#"{"format":"GrandHonor settings","settings":{"Language":"ru","Battery":{}}}"#;
        assert!(parse(invalid).is_err());
        let imported = r#"{"format":"GrandHonor settings","settings":{"Language":"ru","HdrGammaBase":"foreign.icc","HdrGammaProfile":"foreign.icc"}}"#;
        assert_eq!(parse(imported).unwrap(), vec![("Language".into(), StoredValue::Text("ru".into()))]);
    }

    #[test]
    fn a_file_at_the_limit_is_read_and_a_larger_one_is_refused_before_parsing() {
        let base = r#"{"format":"GrandHonor settings","settings":{"Language":"ru"}}"#;
        let padded = format!("{base}{}", " ".repeat(MAX_IMPORT_BYTES - base.len()));
        assert_eq!(padded.len(), MAX_IMPORT_BYTES);
        assert_eq!(parse(&padded).unwrap(), vec![("Language".into(), StoredValue::Text("ru".into()))]);
        let over = format!("{base}{}", " ".repeat(MAX_IMPORT_BYTES - base.len() + 1));
        assert!(parse(&over).is_err());
        // A file that is not settings at all is refused for what it is, not for its size.
        assert!(parse(&" ".repeat(MAX_IMPORT_BYTES + 1)).is_err());
    }
}
