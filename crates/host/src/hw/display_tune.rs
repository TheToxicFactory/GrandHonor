//! Contrast of the whole picture on the built-in display, done in the display hardware like a
//! monitor's own setting, so it costs no CPU or GPU time: an S-curve in the display's gamma
//! table (`SetDeviceGammaRamp`), deeper shadows and brighter highlights without clipping.
//! Windows drops the table on a mode change, sleep or HDR, so `apply_saved` runs again then.
//!
//! Sharpness was tried through the Intel driver's display sharpness filter (IGCL
//! `ctlSetCurrentSharpness`): the driver accepts it (adaptive filter, any intensity up to 100)
//! but nothing changes on the ZQC-P OLED panel, so it is not offered.

use std::ffi::c_void;
use windows::Win32::Graphics::Gdi::{CreateDCW, DeleteDC};
use windows::Win32::UI::ColorSystem::SetDeviceGammaRamp;
use windows::core::{PCWSTR, w};

pub const CONTRAST_LEVELS: u32 = 3;
/// Gamma table for contrast `level` (0 = straight line): a smooth S-curve around mid grey,
/// stronger with each level, ending at black and white so nothing is clipped.
pub fn contrast_ramp(level: u32) -> [[u16; 256]; 3] {
    let strength = [0.0, 0.10, 0.20, 0.30][level.min(CONTRAST_LEVELS) as usize];
    let mut ramp = [[0u16; 256]; 3];
    for i in 0..256 {
        let x = i as f32 / 255.0;
        // Blend of the identity and a smoothstep curve: same ends, steeper middle.
        let s = x * x * (3.0 - 2.0 * x);
        // Fades out in the deep shadows: steepening there merges neighbouring dark tones
        // into visible bands on gradients (the OLED shows every step).
        let shadow = ((x - 0.04) / 0.2).clamp(0.0, 1.0);
        let y = x + (s - x) * strength * 3.0 * shadow * shadow * (3.0 - 2.0 * shadow);
        let value = (y.clamp(0.0, 1.0) * 65535.0).round() as u16;
        for channel in ramp.iter_mut() {
            channel[i] = value;
        }
    }
    ramp
}

/// Writes the contrast curve to the built-in display's gamma table.
pub fn set_contrast(level: u32) -> bool {
    let Some(name) = super::display::built_in_gdi_name() else { return false };
    let ramp = contrast_ramp(level);
    unsafe {
        let dc = CreateDCW(w!("DISPLAY"), PCWSTR(name.as_ptr()), PCWSTR::null(), None);
        if dc.is_invalid() {
            return false;
        }
        let ok = SetDeviceGammaRamp(dc, ramp.as_ptr() as *const c_void).as_bool();
        let _ = DeleteDC(dc);
        if !ok {
            crate::log::error(&format!("Display contrast: Windows refused gamma level {level}"));
        }
        ok
    }
}

/// After a display mode change (refresh rate, resolution, HDR) the driver resets the gamma table
/// a moment after Windows reports the change, so the curve is put back twice: at 0.3 s and 1.5 s.
pub fn apply_saved_after_mode_change() {
    // One worker for all mode changes (a thread per change left handles behind).
    static WORKER: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<()>>> = std::sync::OnceLock::new();
    let sender = WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let _ = std::thread::Builder::new().name("contrast".into()).spawn(move || {
            while rx.recv().is_ok() {
                for delay in [300, 1_200] {
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                    apply_saved();
                }
                // Several changes in a row: one more pass covers them all.
                while rx.try_recv().is_ok() {}
            }
        });
        std::sync::Mutex::new(tx)
    });
    if let Ok(tx) = sender.lock() {
        let _ = tx.send(());
    }
}

/// Puts the saved contrast back (start, resume, display change, HDR off). Does nothing at the
/// default, so another program's gamma table is left alone.
pub fn apply_saved() {
    let contrast = crate::settings::display_contrast();
    if contrast > 0 && !super::display_hdr::status().is_some_and(|s| s.active) {
        let _ = set_contrast(contrast);
    }
}
/// Windows re-encodes a JPEG wallpaper at about 85 % quality, which shows as blocks and bands
/// on dark gradients. `JPEGImportQuality` = 100 keeps it as it is; the wallpaper is applied
/// again so Windows makes a new copy.
pub fn wallpaper_full_quality() -> bool {
    read_desktop_dword("JPEGImportQuality") == Some(100)
}

pub fn set_wallpaper_full_quality(on: bool) -> bool {
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW};
    let mut key = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, w!(r"Control Panel\Desktop"), Some(0), KEY_SET_VALUE, &mut key) }.is_err() {
        return false;
    }
    let ok = unsafe {
        if on {
            let value = 100u32.to_le_bytes();
            RegSetValueExW(key, w!("JPEGImportQuality"), Some(0), REG_DWORD, Some(&value)).is_ok()
        } else {
            let status = RegDeleteValueW(key, w!("JPEGImportQuality"));
            status.is_ok() || status == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND
        }
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    ok && reapply_wallpaper()
}

fn read_desktop_dword(name: &str) -> Option<u32> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let mut value = 0u32;
    let mut size = 4u32;
    let name = windows::core::HSTRING::from(name);
    unsafe { RegGetValueW(HKEY_CURRENT_USER, w!(r"Control Panel\Desktop"), &name, RRF_RT_REG_DWORD, None, Some((&mut value as *mut u32).cast()), Some(&mut size)) }
        .is_ok()
        .then_some(value)
}

/// Sets the current wallpaper file again, so Windows makes a new copy with the new quality.
fn reapply_wallpaper() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW};
    let mut path = [0u16; 512];
    // The original file, not Windows' transcoded copy.
    let original = crate::settings::read_hkcu_string(r"Control Panel\Desktop", "WallPaper");
    let mut wide: Vec<u16> = match original {
        Some(file) if !file.is_empty() && std::path::Path::new(&file).is_file() => file.encode_utf16().chain([0]).collect(),
        _ => {
            if unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, path.len() as u32, Some(path.as_mut_ptr().cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.is_err() {
                return false;
            }
            path.to_vec()
        }
    };
    unsafe { SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, Some(wide.as_mut_ptr().cast()), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) }.is_ok()
}
#[cfg(test)]
mod tests {
    #[test]
    fn contrast_curve_keeps_ends_and_rises() {
        for level in 0..=super::CONTRAST_LEVELS {
            let ramp = super::contrast_ramp(level);
            assert_eq!(ramp[0][0], 0);
            assert_eq!(ramp[0][255], 65535);
            assert!(ramp[0].windows(2).all(|w| w[1] >= w[0]));
        }
        assert_eq!(super::contrast_ramp(0)[0][128], (128.0f32 / 255.0 * 65535.0).round() as u16);
        assert!(super::contrast_ramp(3)[0][64] < super::contrast_ramp(0)[0][64]);
    }
}
