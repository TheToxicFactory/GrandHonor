//! The droplet and its face are independent transitions, matching the v3 prototype.

use std::time::Instant;

pub(super) const STAGE_WIDTH: f32 = 340.0;
pub(super) const STAGE_HEIGHT: f32 = 150.0;

const EASE: [f32; 4] = [0.25, 0.1, 0.25, 1.0];
const SPRING: [f32; 4] = [0.22, 1.28, 0.36, 1.0];
const FAST_OUT: [f32; 4] = [0.23, 1.0, 0.32, 1.0];
const SINK: [f32; 4] = [0.4, 0.0, 0.7, 0.2];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Pose {
    // Transforms are about each element's center, in logical pixels relative to the stage.
    pub face: [f32; 4], // center Y, horizontal scale, vertical scale, opacity
    pub blob: [f32; 6], // translate Y, scale X, scale Y, opacity, width, height
    pub anchor: [f32; 3], // horizontal scale, vertical scale, opacity
    pub goo: f32,
    pub content: f32,
}

impl Pose {
    const IDLE: Self = Self {
        face: [155.0, 0.72, 0.72, 0.0],
        blob: [20.0, 0.58, 0.75, 0.0, 96.0, 46.0],
        anchor: [0.4, 0.2, 0.0], goo: 1.0, content: 1.0,
    };

    const RISING: Self = Self {
        face: [93.0, 0.86, 1.04, 0.72],
        blob: [-44.0, 0.86, 1.12, 1.0, 148.0, 62.0],
        anchor: [1.15, 1.25, 1.0], goo: 1.0, content: 1.0,
    };

    pub const SHOWN: Self = Self {
        face: [61.0, 1.0, 1.0, 1.0],
        blob: [-76.0, 1.0, 1.0, 1.0, 248.0, 54.0],
        anchor: [0.55, 0.25, 0.0], goo: 0.0, content: 1.0,
    };

    const HIDING: Self = Self {
        face: [151.0, 0.68, 0.68, 0.0],
        blob: [16.0, 0.62, 0.82, 0.0, 112.0, 48.0],
        anchor: [1.0, 1.05, 1.0], goo: 1.0, content: 1.0,
    };
}

#[derive(Clone, Copy)]
enum Phase {
    Rising,
    Pulse,
    Hiding,
    Restoring,
}

#[derive(Clone, Copy)]
pub(super) struct Motion {
    from: Pose,
    phase: Phase,
    started: Instant,
}

impl Motion {
    pub fn enter(from: Option<Pose>, now: Instant) -> Self {
        Self { from: from.unwrap_or(Pose::IDLE), phase: Phase::Rising, started: now }
    }

    pub fn pulse(from: Pose, now: Instant) -> Self {
        Self { from, phase: Phase::Pulse, started: now }
    }

    pub fn hide(from: Pose, now: Instant) -> Self {
        Self { from, phase: Phase::Hiding, started: now }
    }

    pub fn restore(from: Pose, now: Instant) -> Self {
        Self { from, phase: Phase::Restoring, started: now }
    }

    pub fn hiding(self) -> bool {
        matches!(self.phase, Phase::Hiding)
    }

    pub fn sample(self, now: Instant) -> (Pose, bool) {
        self.sample_ms(now.saturating_duration_since(self.started).as_secs_f32() * 1_000.0)
    }

    fn sample_ms(self, ms: f32) -> (Pose, bool) {
        match self.phase {
            Phase::Rising if ms < 95.0 => (transition(self.from, Pose::RISING, ms, false, false), false),
            Phase::Rising if ms < 555.0 => {
                let rise = transition(self.from, Pose::RISING, 95.0, false, false);
                (transition(rise, Pose::SHOWN, ms - 95.0, false, true), false)
            }
            Phase::Rising => (Pose::SHOWN, true),
            Phase::Hiding if ms < 320.0 => (transition(self.from, Pose::HIDING, ms, true, false), false),
            Phase::Hiding => (Pose::IDLE, true),
            Phase::Restoring if ms < 150.0 => {
                let mix = |a, b| interpolate(a, b, ms / 150.0, FAST_OUT);
                let shown = Pose::SHOWN;
                (Pose {
                    face: std::array::from_fn(|i| mix(self.from.face[i], shown.face[i])),
                    blob: std::array::from_fn(|i| mix(self.from.blob[i], shown.blob[i])),
                    anchor: std::array::from_fn(|i| mix(self.from.anchor[i], shown.anchor[i])),
                    goo: mix(self.from.goo, shown.goo),
                    content: mix(self.from.content, shown.content),
                }, false)
            }
            Phase::Restoring => (Pose::SHOWN, true),
            Phase::Pulse => {
                let mut peak = Pose::SHOWN;
                peak.face = [59.0, 1.035, 0.98, 1.0];
                peak.content = 0.55;
                if ms < 150.0 {
                    (pulse(self.from, peak, ms, 140.0), false)
                } else if ms < 610.0 {
                    let release = pulse(self.from, peak, 150.0, 140.0);
                    (pulse(release, Pose::SHOWN, ms - 150.0, 460.0), false)
                } else {
                    (Pose::SHOWN, true)
                }
            }
        }
    }
}

fn transition(from: Pose, to: Pose, ms: f32, hide: bool, settle: bool) -> Pose {
    let mix = |a, b, duration, curve| interpolate(a, b, ms / duration, curve);
    let (face_dur, blob_dur, transform) = if hide { (280.0, 300.0, SINK) } else { (460.0, 460.0, SPRING) };
    let face = std::array::from_fn(|i| if i == 3 {
        mix(from.face[i], to.face[i], if hide { 180.0 } else { 200.0 }, EASE)
    } else {
        mix(from.face[i], to.face[i], face_dur, transform)
    });
    let blob = std::array::from_fn(|i| match i {
        3 if hide => interpolate(from.blob[i], to.blob[i], (ms - 80.0) / 220.0, EASE),
        3 => mix(from.blob[i], to.blob[i], 180.0, EASE),
        4 if hide => mix(from.blob[i], to.blob[i], 240.0, EASE),
        5 if hide => to.blob[i],
        4 => mix(from.blob[i], to.blob[i], 360.0, SPRING),
        5 => mix(from.blob[i], to.blob[i], 320.0, SPRING),
        _ => mix(from.blob[i], to.blob[i], blob_dur, transform),
    });
    let anchor = std::array::from_fn(|i| if i == 2 {
        mix(from.anchor[i], to.anchor[i], 200.0, EASE)
    } else {
        mix(from.anchor[i], to.anchor[i], 320.0, FAST_OUT)
    });
    let goo = if settle { interpolate(from.goo, to.goo, (ms - 90.0) / 220.0, EASE) }
        else { mix(from.goo, to.goo, 180.0, EASE) };
    Pose { face, blob, anchor, goo, content: mix(from.content, to.content, 120.0, EASE) }
}

fn pulse(from: Pose, to: Pose, ms: f32, duration: f32) -> Pose {
    let mut pose = transition(from, to, ms, false, true);
    let curve = if duration == 140.0 { FAST_OUT } else { SPRING };
    for i in 0..3 {
        pose.face[i] = interpolate(from.face[i], to.face[i], ms / duration, curve);
    }
    pose
}

fn interpolate(from: f32, to: f32, t: f32, curve: [f32; 4]) -> f32 {
    if from == to || t <= 0.0 {
        return from;
    }
    if t >= 1.0 {
        return to;
    }
    let cubic = |t: f32, a: f32, b: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    let (mut left, mut right) = (0.0, 1.0);
    for _ in 0..12 {
        let mid = (left + right) * 0.5;
        if cubic(mid, curve[0], curve[2]) < t { left = mid; }
        else { right = mid; }
    }
    let progress = cubic((left + right) * 0.5, curve[1], curve[3]);
    from + (to - from) * progress
}

// Evaluate the prototype's Gaussian and alpha threshold on a 2-DIP mask. Its source is two
// concentric-axis capsules, so each row is represented by a single extent. The blur kernel can
// reach below the clipped stage, where the edge anchor itself is still present.
const MASK_WIDTH: usize = 172;
const MASK_HEIGHT: usize = 96;

pub(super) fn paint_goo(pixels: &mut [u32], width: usize, scale: f32, pose: Pose, color: u32) {
    if pose.goo <= 0.0 || (pose.anchor[2] <= 0.0 && pose.blob[3] <= 0.0) {
        return;
    }
    let [anchor_x, anchor_y, anchor_alpha] = pose.anchor;
    let [blob_y, blob_x_scale, blob_y_scale, blob_alpha, blob_w, blob_h] = pose.blob;
    let blob_center = STAGE_HEIGHT + 14.0 - blob_h * 0.5 + blob_y;
    let elements = [
        (STAGE_HEIGHT + 6.0, 108.0, 36.0, anchor_x, anchor_y, anchor_alpha),
        (blob_center, blob_w, blob_h, blob_x_scale, blob_y_scale, blob_alpha),
    ];
    let top = elements.iter().filter(|item| item.5 > 0.0)
        .map(|&(y, _, h, _, sy, _)| y - h * sy * 0.5 - 24.0)
        .fold(STAGE_HEIGHT, f32::min).max(0.0);
    let top = (top * 0.5).floor() as usize;
    let layer_alpha = (color >> 24) as f32 / 255.0;
    let mut mask = [[0u8; MASK_WIDTH]; MASK_HEIGHT];
    let mut scratch = [[0u8; MASK_WIDTH]; MASK_HEIGHT];
    for (row, line) in mask.iter_mut().enumerate().skip(top) {
        let y = row as f32 * 2.0 + 1.0;
        for &(center, w, h, sx, sy, opacity) in &elements {
            if opacity <= 0.0 { continue; }
            let radius = h * 0.5;
            let dy = (y - center).abs() / sy;
            if dy >= radius { continue; }
            let extent = ((radius * radius - dy * dy).sqrt() + (w - h) * 0.5) * sx * 0.5;
            let left = MASK_WIDTH as f32 * 0.5 - extent;
            let right = MASK_WIDTH as f32 * 0.5 + extent;
            for (x, alpha) in line.iter_mut().enumerate().take(right.ceil() as usize).skip(left as usize) {
                let coverage = (x as f32 + 1.0 - left).min(right - x as f32).clamp(0.0, 1.0);
                let add = coverage * opacity * layer_alpha;
                *alpha = (add * 255.0 + f32::from(*alpha) * (1.0 - add)).round() as u8;
            }
        }
    }

    // Three passes of widths 9, 9 and 9 approximate a 9-DIP Gaussian at half scale.
    for _ in 0..3 {
        for (src, dst) in mask.iter().zip(scratch.iter_mut()).skip(top) {
            let mut sum = src.iter().take(4).map(|&a| u16::from(a)).sum::<u16>();
            for (x, dest) in dst.iter_mut().enumerate() {
                if x + 4 < MASK_WIDTH { sum += u16::from(src[x + 4]); }
                *dest = ((sum + 4) / 9) as u8;
                if x >= 4 { sum -= u16::from(src[x - 4]); }
            }
        }
        let mut sums = [0u16; MASK_WIDTH];
        for (y, line) in mask.iter_mut().enumerate().skip(top) {
            for (x, dest) in line.iter_mut().enumerate() {
                if y + 4 < MASK_HEIGHT { sums[x] += u16::from(scratch[y + 4][x]); }
                if y == top {
                    for row in scratch.iter().skip(top).take(4) { sums[x] += u16::from(row[x]); }
                }
                *dest = ((sums[x] + 4) / 9) as u8;
                if y >= top + 4 { sums[x] -= u16::from(scratch[y - 4][x]); }
            }
        }
    }

    let mut shades = [0; 256];
    for (sample, pixel) in shades.iter_mut().enumerate() {
        let alpha = ((22.0 * sample as f32 - 9.0 * 255.0).clamp(0.0, 255.0) * pose.goo).round() as u32;
        let premultiply = |shift| ((color >> shift) & 255u32) * alpha / 255u32;
        *pixel = (alpha << 24) | (premultiply(16) << 16) | (premultiply(8) << 8) | premultiply(0);
    }
    for (y, row) in pixels.chunks_exact_mut(width).enumerate().skip((top as f32 * 2.0 * scale) as usize) {
        let sample_y = ((y as f32 + 0.5) / (scale * 2.0) - 0.5).max(0.0);
        let yi = sample_y as usize;
        let yf = sample_y.fract();
        for (x, pixel) in row.iter_mut().enumerate() {
            let sample_x = (x as f32 + 0.5 - width as f32 * 0.5) / (scale * 2.0) + MASK_WIDTH as f32 * 0.5 - 0.5;
            let xi = sample_x as usize;
            let xf = sample_x.fract();
            let sample = |row: &[u8; MASK_WIDTH]| f32::from(row[xi]) * (1.0 - xf) + f32::from(row[xi + 1]) * xf;
            let alpha = (sample(&mask[yi]) * (1.0 - yf) + sample(&mask[yi + 1]) * yf).round() as usize;
            *pixel = shades[alpha];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capsule_rises_morphs_and_detaches() {
        let motion = Motion::enter(None, Instant::now());
        assert_eq!(motion.sample_ms(0.0), (Pose::IDLE, false));
        let (rising, _) = motion.sample_ms(90.0);
        assert!(rising.face[0] < 110.0 && rising.face[1] < 0.9 && rising.goo == 1.0);
        let (detached, _) = motion.sample_ms(425.0);
        assert_eq!(detached.goo, 0.0);
        assert_eq!(motion.sample_ms(555.0), (Pose::SHOWN, true));
    }

    #[test]
    fn repeat_pulses_and_exit_can_be_reversed_in_place() {
        let now = Instant::now();
        let pulse = Motion::pulse(Pose::SHOWN, now);
        let (peak, _) = pulse.sample_ms(140.0);
        assert_eq!(peak.face, [59.0, 1.035, 0.98, 1.0]);
        assert_eq!(peak.content, 0.55);
        let hide = Motion::hide(Pose::SHOWN, now);
        let (sinking, _) = hide.sample_ms(150.0);
        let resumed = Motion::enter(Some(sinking), now);
        assert_eq!(resumed.sample_ms(0.0), (sinking, false));
        assert_eq!(hide.sample_ms(320.0), (Pose::IDLE, true));
    }
}
