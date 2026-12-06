//! Decoding and freshness rules without platform I/O. Tests exercise firmware payloads,
//! missing counters and units; they do not claim a measurement on real HONOR hardware.

use std::time::{Duration, Instant};

/// GFNS reports status and one little-endian tachometer. Its remaining buffer bytes are
/// not a documented target-speed field (confirmed by the ZQC-P/M1010 DSDT).
pub fn fan_rpm(out: &[u8]) -> Option<i32> {
    if out.first() != Some(&0) { return None; }
    let rpm = i32::from(u16::from_le_bytes([*out.get(1)?, *out.get(2)?]));
    // A broad plausibility bound, not a claimed rated fan speed. Zero means stopped.
    (rpm <= 20_000).then_some(rpm)
}

pub fn temperature(out: &[u8]) -> Option<i32> {
    if out.first() != Some(&0) { return None; }
    let magnitude = i32::from(*out.get(2)?);
    if magnitude > 125 { return None; }
    match out.get(1)? { 0 => Some(magnitude), 1 => Some(-magnitude), _ => None }
}

pub fn fresh_loads(sample: Option<(Instant, [Option<u8>; 4])>, now: Instant, max_age: Duration) -> [Option<u8>; 4] {
    sample.filter(|(at, _)| now.checked_duration_since(*at).is_some_and(|age| age < max_age))
        .map_or([None; 4], |(_, values)| values.map(|v| v.filter(|percent| *percent <= 100)))
}

/// WMI uses milliwatts. A known inactive direction must not erase a valid active rate
/// just because its unused property is missing/BATTERY_UNKNOWN_RATE.
pub fn battery_watts(charge: Option<u64>, discharge: Option<u64>, charging: Option<bool>, discharging: Option<bool>) -> Option<f64> {
    let valid = |rate: Option<u64>| rate.filter(|rate| *rate < u32::MAX as u64).map(|rate| rate as f64 / 1000.0);
    match (charging, discharging) {
        (Some(true), Some(false)) => valid(charge),
        (Some(false), Some(true)) => valid(discharge).map(|watts| -watts),
        (Some(true), Some(true)) => None,
        (Some(false), Some(false)) => (valid(charge) == Some(0.0) && valid(discharge) == Some(0.0)).then_some(0.0),
        _ => Some(valid(charge)? - valid(discharge)?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fan_payload_keeps_zero_and_does_not_invent_a_target_from_padding() {
        assert_eq!(fan_rpm(&[0, 0, 0, 0xff, 0xff]), Some(0));
        assert_eq!(fan_rpm(&[0, 0x34, 0x08, 0xff, 0xff]), Some(2100));
        assert_eq!(fan_rpm(&[0, 0x28, 0x23]), Some(9000));
        assert_eq!(fan_rpm(&[1, 0x34, 0x08]), None);
        assert_eq!(fan_rpm(&[0, 0xff, 0xff]), None);
        assert_eq!(fan_rpm(&[0, 0x34]), None);
    }

    #[test]
    fn temperature_zero_and_sign_are_values_not_missing_sensors() {
        assert_eq!(temperature(&[0, 0, 0]), Some(0));
        assert_eq!(temperature(&[0, 1, 5]), Some(-5));
        assert_eq!(temperature(&[0, 0, 55]), Some(55));
        assert_eq!(temperature(&[0, 2, 55]), None);
        assert_eq!(temperature(&[1, 0, 55]), None);
        assert_eq!(temperature(&[0, 0, 255]), None);
        assert_eq!(temperature(&[0]), None);
    }

    #[test]
    fn stale_utilization_is_unknown_and_independent_counters_keep_zero() {
        let now = Instant::now();
        let age = Duration::from_secs(3);
        let values = [Some(0), None, Some(99), Some(101)];
        assert_eq!(fresh_loads(Some((now, values)), now, age), [Some(0), None, Some(99), None]);
        assert_eq!(fresh_loads(Some((now, values)), now + age, age), [None; 4]);
        assert_eq!(fresh_loads(Some((now + age, values)), now, age), [None; 4]);
        assert_eq!(fresh_loads(None, now, age), [None; 4]);
    }

    #[test]
    fn battery_flow_uses_the_confirmed_direction_and_rejects_unknown_active_rates() {
        let unknown = Some(u32::MAX as u64);
        assert_eq!(battery_watts(unknown, Some(15_350), Some(false), Some(true)), Some(-15.35));
        assert_eq!(battery_watts(Some(42_000), unknown, Some(true), Some(false)), Some(42.0));
        assert_eq!(battery_watts(Some(0), unknown, Some(false), Some(true)), None);
        assert_eq!(battery_watts(Some(0), Some(0), Some(false), Some(false)), Some(0.0));
        assert_eq!(battery_watts(Some(42_000), Some(15_350), Some(true), Some(true)), None);
        assert_eq!(battery_watts(None, Some(0), None, None), None);
    }
}
