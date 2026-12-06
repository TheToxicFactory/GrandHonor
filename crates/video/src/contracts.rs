//! Portable policy for the unshipped video experiment. No device-performance claims.
//! Run without Windows: `rustc --edition=2021 --test contracts.rs -o contracts-test`.

use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rate {
    pub num: u32,
    pub den: u32,
}

impl Rate {
    pub fn new(num: u32, den: u32) -> Result<Self, &'static str> {
        if num == 0 || den == 0 || num as u64 > den as u64 * 240 {
            return Err("frame rate must be positive and at most 240 Hz");
        }
        let (mut a, mut b) = (num, den);
        while b != 0 { (a, b) = (b, a % b); }
        Ok(Self { num: num / a, den: den / a })
    }

    /// Compatibility with old metadata. New bridges must send numerator/denominator.
    pub fn from_decimal(fps: f64) -> Result<Self, &'static str> {
        if !fps.is_finite() || !(1.0..=240.0).contains(&fps) {
            return Err("invalid measured frame rate");
        }
        for num in [24_000, 30_000, 60_000, 120_000] {
            if (fps - num as f64 / 1001.0).abs() < 0.005 {
                return Self::new(num, 1001);
            }
        }
        Self::new((fps * 1_000_000.0).round() as u32, 1_000_000)
    }

    pub fn hz(self) -> f64 { self.num as f64 / self.den as f64 }

    /// Calculate from the absolute frame index, never by adding a rounded interval.
    pub fn timestamp90k(self, index: u64) -> Result<u64, &'static str> {
        u64::try_from(index as u128 * 90_000 * self.den as u128 / self.num as u128)
            .map_err(|_| "timestamp overflow")
    }
}

/// A requested image-model output size, independent of the window/desktop size.
/// Keeping >=1080p unchanged is not proof that a backend can restore at 1x.
pub fn output_size(w: u32, h: u32, upscale: bool) -> Result<(u32, u32), &'static str> {
    if w < 2 || h < 2 || w > 8192 || h > 8192 || w % 2 != 0 || h % 2 != 0 {
        return Err("expected even NV12 dimensions in 2..8192");
    }
    let short = w.min(h);
    if !upscale || short >= 1080 { return Ok((w, h)); }
    let target = if short <= 480 { 720 } else { 1080 };
    // Fit within a 1920x1080 box (rotated for portrait) without distorting aspect.
    let long = w.max(h);
    let limit = if target == 720 { 1280 } else { 1920 };
    let (n, d) = if long as u64 * target as u64 > limit as u64 * short as u64 {
        (limit, long)
    } else { (target, short) };
    let n = n.min(d * 2); // very small sources must not become an unrequested 3x/4x job
    if n <= d { return Ok((w, h)); }
    let scale = |v: u32| ((v as u64 * n as u64 + d as u64) / (2 * d as u64) * 2) as u32;
    Ok((scale(w), scale(h)))
}

pub fn capture_timestamp90k(ticks_100ns: i64) -> Result<u64, &'static str> {
    let ticks = u64::try_from(ticks_100ns).map_err(|_| "negative capture timestamp")?;
    u64::try_from(ticks as u128 * 9 / 1000).map_err(|_| "capture timestamp overflow")
}

pub fn ticks_duration(ticks: u64) -> Result<Duration, &'static str> {
    let nanos = u64::try_from(ticks as u128 * 1_000_000_000 / 90_000)
        .map_err(|_| "timestamp duration overflow")?;
    Ok(Duration::from_nanos(nanos))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TargetFrame {
    pub pts90k: u64,
    pub phase_num: u64,
    pub phase_den: u64,
}

/// Reference cadence for a future decoded-frame bridge, not an interpolation model.
/// Input b must already be available; targets are on an absolute rational display grid.
pub fn interpolation_targets(a: u64, b: u64, target: Rate) -> Result<Vec<TargetFrame>, &'static str> {
    if b <= a || b - a > 90_000 { return Err("reset required after invalid interval/seek/gap"); }
    let period = 90_000u128 * target.den as u128;
    let mut index = (a as u128 * target.num as u128).div_ceil(period);
    let mut frames = Vec::new();
    loop {
        let pts = index * period / target.num as u128;
        if pts >= b as u128 { break; }
        if frames.len() == 16 { return Err("interpolation burst exceeds bounded queue"); }
        let pts = pts as u64;
        if pts >= a { frames.push(TargetFrame { pts90k: pts, phase_num: pts - a, phase_den: b - a }); }
        index += 1;
    }
    Ok(frames)
}

/// Tracks actual output PTS. The caller resets its wall-clock anchor/queue on `reset`.
#[derive(Default)]
pub struct Timeline {
    first: Option<u64>,
    last: Option<u64>,
}

impl Timeline {
    pub fn push(&mut self, pts90k: u64) -> Result<Option<(bool, Duration)>, &'static str> {
        if self.last == Some(pts90k) { return Ok(None); }
        let reset = self.last.is_none_or(|last| pts90k < last || pts90k - last > 90_000);
        if reset { self.first = Some(pts90k); }
        self.last = Some(pts90k);
        Ok(Some((reset, ticks_duration(pts90k - self.first.unwrap())?)))
    }
}

pub const MAX_PENDING_FRAMES: usize = 8;
pub const MAX_PENDING_AGE: Duration = Duration::from_millis(100);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_fractional_media_rates_without_cumulative_rounding() {
        let ntsc = Rate::from_decimal(29.97).unwrap();
        assert_eq!(ntsc, Rate::new(30_000, 1001).unwrap());
        assert_eq!(ntsc.timestamp90k(30_000).unwrap(), 90_090_000);
        assert_eq!(Rate::from_decimal(23.976).unwrap(), Rate::new(24_000, 1001).unwrap());
        assert_eq!(Rate::from_decimal(24.0).unwrap(), Rate::new(24, 1).unwrap());
        assert!(Rate::new(1, 0).is_err());
        assert!(Rate::from_decimal(f64::NAN).is_err());
    }

    #[test]
    fn requested_resolution_never_upscales_1080_or_4k() {
        assert_eq!(output_size(320, 180, true).unwrap(), (640, 360));
        assert_eq!(output_size(426, 240, true).unwrap(), (852, 480));
        assert_eq!(output_size(640, 360, true).unwrap(), (1280, 720));
        assert_eq!(output_size(854, 480, true).unwrap(), (1280, 720));
        assert_eq!(output_size(1280, 720, true).unwrap(), (1920, 1080));
        assert_eq!(output_size(1920, 1080, true).unwrap(), (1920, 1080));
        assert_eq!(output_size(3840, 2160, true).unwrap(), (3840, 2160));
        assert_eq!(output_size(1280, 720, false).unwrap(), (1280, 720));
        assert_eq!(output_size(720, 1280, true).unwrap(), (1080, 1920));
        assert_eq!(output_size(2560, 720, true).unwrap(), (2560, 720));
        assert!(output_size(0, 0, true).is_err());
        assert!(output_size(853, 480, true).is_err());
    }

    #[test]
    fn noninteger_vfi_uses_target_timestamps_not_fixed_duplicate_count() {
        let frames = interpolation_targets(0, 3750, Rate::new(60, 1).unwrap()).unwrap();
        assert_eq!(frames.iter().map(|f| f.pts90k).collect::<Vec<_>>(), [0, 1500, 3000]);
        assert_eq!((frames[1].phase_num, frames[1].phase_den), (1500, 3750));
        let next = interpolation_targets(3750, 7500, Rate::new(60, 1).unwrap()).unwrap();
        assert_eq!(next.iter().map(|f| f.pts90k).collect::<Vec<_>>(), [4500, 6000]);
        assert_eq!(interpolation_targets(0, 3600, Rate::new(60, 1).unwrap()).unwrap().len(), 3);
        assert!(interpolation_targets(10, 10, Rate::new(60, 1).unwrap()).is_err());
        assert!(interpolation_targets(0, 90_000, Rate::new(120, 1).unwrap()).is_err());
    }

    #[test]
    fn capture_clock_is_exact_and_distinct_from_media_clock() {
        assert_eq!(capture_timestamp90k(10_000_000).unwrap(), 90_000);
        assert!(capture_timestamp90k(-1).is_err());
        assert_eq!(ticks_duration(3003).unwrap(), Duration::from_nanos(33_366_666));
    }

    #[test]
    fn timeline_drops_duplicate_pts_and_resets_after_seek_and_discontinuity() {
        let mut clock = Timeline::default();
        assert_eq!(clock.push(9000).unwrap(), Some((true, Duration::ZERO)));
        assert_eq!(clock.push(10_500).unwrap(), Some((false, ticks_duration(1500).unwrap())));
        assert_eq!(clock.push(10_500).unwrap(), None);
        assert_eq!(clock.push(3000).unwrap(), Some((true, Duration::ZERO)));
        assert_eq!(clock.push(300_000).unwrap(), Some((true, Duration::ZERO)));
    }
}
