//! Protected update staging with a shared live-process lease and a handoff marker.
//! Cleanup never infers liveness from a PID, and never collects an unclaimed handoff.

use std::fs::{File, OpenOptions};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const LEASE: &str = "operation.lock";
const HANDOFF: &str = "helper-handoff";
const CLAIMED: &str = "helper-claimed";
const MARKER: &str = "GrandHonor staging v1\n";

pub(super) struct Stage {
    dir: PathBuf,
    lease: Option<File>,
    keep: bool,
}

fn open_lease(dir: &Path, create: bool, exclusive: bool) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(create)
        // READ | WRITE permits parent and helper to overlap; no DELETE while either lives.
        .share_mode(if exclusive { 0 } else { 1 | 2 })
        .custom_flags(0x0020_0000) // FILE_FLAG_OPEN_REPARSE_POINT
        .open(dir.join(LEASE))
}

fn regular(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & 0x400 == 0)
}

impl Stage {
    pub(super) fn create(tag: &str) -> Result<Self, String> {
        cleanup();
        let dir = crate::known_dirs::windows().join("Temp").join(format!(
            "GrandHonor-{tag}-{}-{}",
            std::process::id(),
            grandhonor_core::protocol::now_dotnet_ticks()
        ));
        crate::scheduler::create_protected_directory(&dir, true)?;
        let lease = match open_lease(&dir, true, false) {
            Ok(file) => file,
            Err(err) => {
                let _ = std::fs::remove_dir(&dir);
                return Err(err.to_string());
            }
        };
        let stage = Self {
            dir,
            lease: Some(lease),
            keep: false,
        };
        std::fs::write(stage.dir.join("staging-owner.txt"), MARKER).map_err(|e| e.to_string())?;
        Ok(stage)
    }

    pub(super) fn path(&self) -> &Path {
        &self.dir
    }

    pub(super) fn prepare_handoff(&self) -> Result<(), String> {
        std::fs::write(self.dir.join(HANDOFF), b"waiting for helper lease\n")
            .map_err(|e| e.to_string())
    }

    pub(super) fn handed_off(&mut self) {
        self.keep = true;
    }

    pub(super) fn claim_current_helper() -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = exe
            .parent()
            .ok_or("Missing helper directory")?
            .to_path_buf();
        if !is_our_stage(&dir) || !dir.join(HANDOFF).is_file() {
            return Err("Update helper is not in an owned staging directory".into());
        }
        let lease = open_lease(&dir, false, false).map_err(|e| e.to_string())?;
        // Created only after the helper holds the shared lease. The parent still holds its
        // lease until start_update returns, so a collector cannot enter the handoff gap.
        std::fs::write(dir.join(CLAIMED), b"helper owns operation lease\n")
            .map_err(|e| e.to_string())?;
        Ok(Self {
            dir,
            lease: Some(lease),
            keep: false,
        })
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.lease.take();
        if !self.keep {
            // A running helper cannot delete its own image on Windows. The next installed
            // host collects the remainder after the helper exits and releases the lease.
            if let Err(err) = remove_finished(&self.dir) {
                crate::log::info(&format!(
                    "Staging cleanup deferred for {}: {err}",
                    self.dir.display()
                ));
            }
        }
    }
}

fn remove_finished(dir: &Path) -> std::io::Result<()> {
    let helper = dir.join("GrandHonor-updater.exe");
    if helper.exists() {
        // Check before deleting any marker: remove_dir_all may otherwise delete our
        // ownership evidence and only then fail on the still-running helper image.
        drop(
            OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .custom_flags(0x0020_0000)
                .open(helper)?,
        );
    }
    std::fs::remove_dir_all(dir)
}

fn is_our_stage(dir: &Path) -> bool {
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    (name.starts_with("GrandHonor-update-") || name.starts_with("GrandHonor-rollback-"))
        && dir.parent() == Some(crate::known_dirs::windows().join("Temp").as_path())
        && regular(dir)
        && regular(&dir.join(LEASE))
        && crate::scheduler::is_path_protected(dir)
        && std::fs::read_to_string(dir.join("staging-owner.txt")).is_ok_and(|v| v == MARKER)
}

pub(super) fn cleanup() {
    let Ok(entries) = std::fs::read_dir(crate::known_dirs::windows().join("Temp")) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !is_our_stage(&dir) || (dir.join(HANDOFF).exists() && !dir.join(CLAIMED).is_file()) {
            continue;
        }
        let Ok(lease) = open_lease(&dir, false, true) else {
            continue;
        };
        // No running owner, and no future helper may claim this directory. New operations
        // always get a new name. Release our own lock before deleting the lock file.
        drop(lease);
        if let Err(err) = remove_finished(&dir) {
            crate::log::info(&format!(
                "Staging cleanup will retry {}: {err}",
                dir.display()
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_parent_or_helper_excludes_cleanup() {
        let dir = std::env::temp_dir().join(format!(
            "gh-stage-lease-{}-{}",
            std::process::id(),
            grandhonor_core::protocol::now_dotnet_ticks()
        ));
        std::fs::create_dir(&dir).unwrap();
        let parent = open_lease(&dir, true, false).unwrap();
        let helper = open_lease(&dir, false, false).unwrap();
        assert!(open_lease(&dir, false, true).is_err());
        drop(parent);
        assert!(open_lease(&dir, false, true).is_err());
        drop(helper);
        drop(open_lease(&dir, false, true).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deferred_cleanup_keeps_ownership_markers() {
        let dir = std::env::temp_dir().join(format!(
            "gh-stage-marker-{}-{}",
            std::process::id(),
            grandhonor_core::protocol::now_dotnet_ticks()
        ));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("GrandHonor-updater.exe"), b"test image").unwrap();
        std::fs::write(dir.join("staging-owner.txt"), MARKER).unwrap();
        let image = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.join("GrandHonor-updater.exe"))
            .unwrap();
        assert!(remove_finished(&dir).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("staging-owner.txt")).unwrap(),
            MARKER
        );
        drop(image);
        remove_finished(&dir).unwrap();
        assert!(!dir.exists());
    }
}
