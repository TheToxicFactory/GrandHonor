//! Chip power from the Windows "Energy Meter" performance counters (Intel RAPL, exposed by
//! Windows' meter provider when available; no custom driver): the package, processor cores (PP0),
//! the graphics domain (PP1) and memory (DRAM). One PDH query with all four counters is opened
//! on first use and reused. This backend has no separate NPU power counter and does not infer
//! whether a particular platform's package meter includes the NPU or other SoC domains.

use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows_core::{PCWSTR, w};

struct Query {
    query: isize,
    /// package, cores, graphics, memory, processor frequency, % processor performance,
    /// graphics shared memory (all adapters) — 0 = counter missing
    counters: [isize; 7],
}

// PDH handles may be used from any thread; access is serialized by the mutex.
unsafe impl Send for Query {}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe { let _ = PdhCloseQuery(PDH_HQUERY(self.query as *mut _)); }
    }
}

#[derive(Default)]
struct QueryCache {
    query: Option<Query>,
    attempted: Option<Instant>,
}

const RETRY_AFTER: Duration = Duration::from_secs(30);
static QUERY: Mutex<QueryCache> = Mutex::new(QueryCache { query: None, attempted: None });

fn useful_counters(counters: &[isize; 7]) -> bool {
    counters[..4].iter().any(|c| *c != 0)
        || (counters[4] != 0 && counters[5] != 0)
        || counters[6] != 0
}

fn valid_status(status: u32) -> bool {
    // PDH_CSTATUS_VALID_DATA / PDH_CSTATUS_NEW_DATA.
    status <= 1
}

fn fill_missing(counters: &mut [isize; 7], mut add: impl FnMut(usize) -> Option<isize>) {
    for (index, counter) in counters.iter_mut().enumerate() {
        if *counter == 0 && let Some(added) = add(index) { *counter = added; }
    }
}

fn add_missing(query: &mut Query) {
    let paths = [
        w!(r"\Energy Meter(rapl_package0_pkg)\Power"),
        w!(r"\Energy Meter(rapl_package0_pp0)\Power"),
        w!(r"\Energy Meter(rapl_package0_pp1)\Power"),
        w!(r"\Energy Meter(rapl_package0_dram)\Power"),
        w!(r"\Processor Information(_Total)\Processor Frequency"),
        w!(r"\Processor Information(_Total)\% Processor Performance"),
        w!(r"\GPU Adapter Memory(*)\Shared Usage"),
    ];
    fill_missing(&mut query.counters, |index| {
        let mut counter = PDH_HCOUNTER::default();
        (unsafe { PdhAddEnglishCounterW(PDH_HQUERY(query.query as *mut _), paths[index], 0, &mut counter) } == 0)
            .then_some(counter.0 as isize)
    });
}

fn open() -> Result<Query, ()> {
    unsafe {
        let mut query = PDH_HQUERY::default();
        if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
            return Err(());
        }
        let mut query = Query { query: query.0 as isize, counters: [0; 7] };
        add_missing(&mut query);
        if !useful_counters(&query.counters) {
            return Err(());
        }
        // The common read path takes the first point. Rate counters remain unavailable
        // until another real sample, instead of dividing two almost simultaneous points.
        Ok(query)
    }
}

/// Watts of the package, cores, graphics and memory (each `None` when unavailable).
#[derive(Clone, Copy, Default)]
pub struct ChipPower {
    pub package: Option<f64>,
    pub cores: Option<f64>,
    pub graphics: Option<f64>,
    pub memory: Option<f64>,
    /// Clock estimate: Processor Frequency × % performance, MHz; not per-core readback.
    pub clock_mhz: Option<u32>,
    /// Largest Shared Usage counter among adapters, MiB. This does not identify the iGPU.
    pub gpu_memory_mb: Option<u32>,
}

pub fn read() -> ChipPower {
    let Ok(mut slot) = QUERY.lock() else { return ChipPower::default() };
    let retry = slot.query.as_ref().is_none_or(|q| q.counters.contains(&0));
    if retry && slot.attempted.is_none_or(|at| at.elapsed() >= RETRY_AFTER) {
        slot.attempted = Some(Instant::now());
        // Missing optional domains must not reset working counters' sample baselines
        // every 30 seconds. Add only missing handles to the existing query.
        if let Some(query) = slot.query.as_mut() {
            add_missing(query);
        } else if let Ok(query) = open() {
            slot.query = Some(query);
        }
    }
    let Some(query) = slot.query.as_ref() else { return ChipPower::default() };
    unsafe {
        if PdhCollectQueryData(PDH_HQUERY(query.query as *mut _)) != 0 {
            slot.query = None;
            slot.attempted = Some(Instant::now());
            return ChipPower::default();
        }
        let watts = |counter: isize| -> Option<f64> {
            if counter == 0 {
                return None;
            }
            let mut value = PDH_FMT_COUNTERVALUE::default();
            if PdhGetFormattedCounterValue(PDH_HCOUNTER(counter as *mut _), PDH_FMT_DOUBLE, None, &mut value) != 0 {
                return None;
            }
            if !valid_status(value.CStatus) { return None; }
            let milliwatts = value.Anonymous.doubleValue;
            (milliwatts.is_finite() && milliwatts >= 0.0).then_some(milliwatts / 1000.0)
        };
        let raw = |counter: isize| -> Option<f64> {
            let mut value = PDH_FMT_COUNTERVALUE::default();
            (counter != 0 && PdhGetFormattedCounterValue(PDH_HCOUNTER(counter as *mut _), PDH_FMT_DOUBLE, None, &mut value) == 0)
                .then(|| valid_status(value.CStatus).then(|| value.Anonymous.doubleValue)).flatten()
                .filter(|v| v.is_finite() && *v > 0.0)
        };
        let clock_mhz = raw(query.counters[4]).zip(raw(query.counters[5])).map(|(base, percent)| (base * percent / 100.0).round() as u32);
        ChipPower {
            package: watts(query.counters[0]),
            cores: watts(query.counters[1]),
            graphics: watts(query.counters[2]),
            memory: watts(query.counters[3]),
            clock_mhz,
            gpu_memory_mb: largest_instance(query.counters[6]).map(|bytes| (bytes / 1_048_576.0).round() as u32),
        }
    }
}

/// The largest valid wildcard adapter counter. It does not identify a particular GPU,
/// distinguish a compute accelerator or measure dedicated video memory.
unsafe fn largest_instance(counter: isize) -> Option<f64> {
    if counter == 0 {
        return None;
    }
    let counter = PDH_HCOUNTER(counter as *mut _);
    let (mut size, mut count) = (0u32, 0u32);
    let _ = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None) };
    if size == 0 {
        return None;
    }
    // The buffer holds the items followed by their names: 8-byte aligned words.
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    if unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items)) } != 0 {
        return None;
    }
    (0..count as usize)
        .filter_map(|i| unsafe {
            let value = &(*items.add(i)).FmtValue;
            valid_status(value.CStatus).then(|| value.Anonymous.doubleValue)
        })
        .filter(|v| v.is_finite() && *v >= 0.0)
        .fold(None, |best: Option<f64>, v| Some(best.map_or(v, |b| b.max(v))))
}

/// CPU package power in watts, or `None` when the platform has no energy meter.
#[allow(dead_code)]
pub fn package_watts() -> Option<f64> {
    read().package
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_counters_work_without_package_rapl() {
        assert!(useful_counters(&[0, 0, 0, 0, 1, 2, 0]));
        assert!(useful_counters(&[0, 0, 0, 0, 0, 0, 3]));
        assert!(useful_counters(&[0, 1, 0, 0, 0, 0, 0]));
        assert!(!useful_counters(&[0; 7]));
        assert!(!useful_counters(&[0, 0, 0, 0, 1, 0, 0]));
        assert!(valid_status(0) && valid_status(1));
        assert!(!valid_status(0x800007d1));
    }

    #[test]
    fn retrying_missing_domains_keeps_working_counter_handles_and_baselines() {
        let mut counters = [10, 0, 30, 0, 50, 60, 70];
        let mut requested = Vec::new();
        fill_missing(&mut counters, |index| {
            requested.push(index);
            (index == 1).then_some(20)
        });
        assert_eq!(requested, [1, 3]);
        assert_eq!(counters, [10, 20, 30, 0, 50, 60, 70]);
        requested.clear();
        fill_missing(&mut counters, |index| { requested.push(index); Some(40) });
        assert_eq!(requested, [3]);
        assert_eq!(counters, [10, 20, 30, 40, 50, 60, 70]);
    }
}
