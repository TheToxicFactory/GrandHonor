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

/// Coalesce mode broadcasts and explicit requests into one colour update for the final mode.
pub fn apply_saved_after_mode_change() {
    use std::sync::{OnceLock, mpsc};
    static WORKER: OnceLock<Option<mpsc::SyncSender<()>>> = OnceLock::new();
    let sender = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new().name("display-colour".into()).spawn(move || {
            let _com = super::com::ComGuard::mta();
            while rx.recv().is_ok() {
                while rx.recv_timeout(std::time::Duration::from_millis(50)).is_ok() {}
                let _transition = MODE_CHANGE.lock().unwrap_or_else(|err| err.into_inner());
                while rx.try_recv().is_ok() {}
                super::display_filter::apply_saved();
                apply_saved();
                if super::hdr_tone::enabled() { super::hdr_tone::sync(); }
            }
        }).ok().map(|_| tx)
    });
    if let Some(sender) = sender { let _ = sender.try_send(()); }
}

pub(super) static MODE_CHANGE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Puts the saved contrast back (start, resume, display change, HDR off). Does nothing at the
/// default, so another program's gamma table is left alone.
pub fn apply_saved() {
    let contrast = crate::settings::display_contrast();
    if contrast > 0 && !super::display_hdr::status().is_some_and(|s| s.active) {
        let _ = set_contrast(contrast);
    }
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
