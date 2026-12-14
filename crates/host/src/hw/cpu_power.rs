//! Chip power from the Windows "Energy Meter" performance counters (Intel RAPL, exposed by
//! Windows itself; no driver, no admin rights): the whole package, the processor cores (PP0),
//! the graphics domain (PP1) and memory (DRAM). One PDH query with all four counters is opened
//! on first use and reused; a read costs microseconds. The NPU has no counter of its own: it is
//! part of the package figure.

use std::sync::Mutex;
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
        unsafe { PdhCloseQuery(PDH_HQUERY(self.query as *mut _)); }
    }
}

static QUERY: Mutex<Option<(std::time::Instant, Option<Query>)>> = Mutex::new(None);

fn open() -> Result<Query, ()> {
    unsafe {
        let mut query = PDH_HQUERY::default();
        if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
            return Err(());
        }
        let paths = [
            w!(r"\Energy Meter(rapl_package0_pkg)\Power"),
            w!(r"\Energy Meter(rapl_package0_pp0)\Power"),
            w!(r"\Energy Meter(rapl_package0_pp1)\Power"),
            w!(r"\Energy Meter(rapl_package0_dram)\Power"),
            w!(r"\Processor Information(_Total)\Processor Frequency"),
            w!(r"\Processor Information(_Total)\% Processor Performance"),
            w!(r"\GPU Adapter Memory(*)\Shared Usage"),
        ];
        let mut counters = [0isize; 7];
        for (slot, path) in counters.iter_mut().zip(paths) {
            let mut counter = PDH_HCOUNTER::default();
            if PdhAddEnglishCounterW(query, path, 0, &mut counter) == 0 {
                *slot = counter.0 as isize;
            }
        }
        if counters.iter().all(|counter| *counter == 0) {
            let _ = PdhCloseQuery(query);
            return Err(());
        }
        let _ = PdhCollectQueryData(query);
        Ok(Query { query: query.0 as isize, counters })
    }
}

/// Watts of the package, cores, graphics and memory (each `None` when unavailable).
#[derive(Clone, Copy, Default)]
pub struct ChipPower {
    pub package: Option<f64>,
    pub cores: Option<f64>,
    pub graphics: Option<f64>,
    pub memory: Option<f64>,
    /// Effective clock: base frequency × % performance, MHz.
    pub clock_mhz: Option<u32>,
    /// Shared memory used by the busiest graphics adapter (the integrated GPU), MB.
    pub gpu_memory_mb: Option<u32>,
}

pub fn read_package() -> Option<f64> {
    sample(|query| query.watts(0)).flatten()
}

fn sample<T>(read: impl FnOnce(&Query) -> T) -> Option<T> {
    let mut slot = QUERY.lock().ok()?;
    if slot.as_ref().is_none_or(|(opened, query)| {
        opened.elapsed().as_secs() >= 60 && query.as_ref().is_none_or(|q| q.counters.contains(&0))
    }) {
        *slot = Some((std::time::Instant::now(), open().ok()));
    }
    let (_, query) = slot.as_ref()?;
    let query = query.as_ref()?;
    if unsafe { PdhCollectQueryData(PDH_HQUERY(query.query as *mut _)) } != 0 {
        *slot = Some((std::time::Instant::now(), None));
        return None;
    }
    Some(read(query))
}

fn reading(value: PDH_FMT_COUNTERVALUE) -> Option<f64> {
    if value.CStatus > 1 { return None; }
    // All callers request PDH_FMT_DOUBLE. Only VALID_DATA and NEW_DATA are usable.
    let number = unsafe { value.Anonymous.doubleValue };
    (number.is_finite() && number >= 0.0).then_some(number)
}

#[test]
fn rejects_invalid_counter_samples() {
    for (status, number, expected) in [(0, 0.0, Some(0.0)), (1, 25.0, Some(25.0)),
        (2, 128.0, None), (0, f64::NAN, None), (0, -1.0, None)] {
        let mut sample = PDH_FMT_COUNTERVALUE { CStatus: status, ..Default::default() };
        sample.Anonymous.doubleValue = number;
        assert_eq!(reading(sample), expected);
    }
}

impl Query {
    fn watts(&self, index: usize) -> Option<f64> {
        let counter = self.counters[index];
        if counter == 0 {
            return None;
        }
        let mut value = PDH_FMT_COUNTERVALUE::default();
        if unsafe { PdhGetFormattedCounterValue(PDH_HCOUNTER(counter as *mut _), PDH_FMT_DOUBLE, None, &mut value) } != 0 {
            return None;
        }
        reading(value).map(|mw| mw / 1000.0)
    }
}

pub fn read() -> ChipPower {
    sample(|query| unsafe {
        let raw = |counter: isize| -> Option<f64> {
            let mut value = PDH_FMT_COUNTERVALUE::default();
            (counter != 0 && PdhGetFormattedCounterValue(PDH_HCOUNTER(counter as *mut _), PDH_FMT_DOUBLE, None, &mut value) == 0)
                .then(|| reading(value)).flatten().filter(|v| *v > 0.0)
        };
        let clock_mhz = raw(query.counters[4]).zip(raw(query.counters[5])).map(|(base, percent)| (base * percent / 100.0).round() as u32);
        ChipPower {
            package: query.watts(0),
            cores: query.watts(1),
            graphics: query.watts(2),
            memory: query.watts(3),
            clock_mhz,
            gpu_memory_mb: largest_instance(query.counters[6]).map(|bytes| (bytes / 1_048_576.0).round() as u32),
        }
    }).unwrap_or_default()
}

/// The largest value among a wildcard counter's instances (one per graphics adapter: the iGPU,
/// the NPU and the basic display adapter; the iGPU uses by far the most).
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
    if count as usize > buffer.len() * 8 / size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>() { return None; }
    (0..count as usize)
        .filter_map(|i| reading(unsafe { (*items.add(i)).FmtValue }))
        .fold(None, |best: Option<f64>, v| Some(best.map_or(v, |b| b.max(v))))
}
