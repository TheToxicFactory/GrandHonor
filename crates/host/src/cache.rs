//! A tiny time-limited cache for slow system reads that the panel snapshot repeats on every
//! click (battery health, SSD health, display modes, the startup task).

use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct Ttl<T: Clone> {
    slot: Mutex<State<T>>,
    ttl: Duration,
}

struct State<T> {
    generation: u64,
    value: Option<(Instant, T)>,
}

impl<T: Clone> Ttl<T> {
    pub const fn new(ttl: Duration) -> Self {
        Self { slot: Mutex::new(State { generation: 0, value: None }), ttl }
    }

    /// The cached value while it is younger than the TTL, else a fresh `read()`.
    pub fn get(&self, read: impl FnOnce() -> T) -> T {
        let generation = self.slot.lock().ok().map(|mut slot| {
            if let Some((at, value)) = slot.value.as_ref()
                && at.elapsed() < self.ttl
            {
                return Err(value.clone());
            }
            slot.generation = slot.generation.wrapping_add(1);
            Ok(slot.generation)
        });
        let generation = match generation {
            Some(Err(value)) => return value,
            Some(Ok(generation)) => Some(generation),
            None => None,
        };
        let started = Instant::now();
        // Slow system reads must not block invalidation. An older in-flight read
        // may return to its caller, but cannot repopulate an invalidated cache or
        // overwrite a more recently started read.
        let value = read();
        if let Ok(mut slot) = self.slot.lock()
            && generation == Some(slot.generation)
        {
            slot.value = Some((started, value.clone()));
        }
        value
    }

    /// Forget the value (after a change made by GrandHonor itself).
    pub fn clear(&self) {
        if let Ok(mut slot) = self.slot.lock() {
            slot.generation = slot.generation.wrapping_add(1);
            slot.value = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalidation_during_a_slow_read_prevents_stale_cache_repopulation() {
        let cache = Ttl::new(Duration::from_secs(60));
        assert_eq!(cache.get(|| { cache.clear(); 10 }), 10);
        assert_eq!(cache.get(|| 20), 20);
        assert_eq!(cache.get(|| panic!("a fresh value should be cached")), 20);
    }

    #[test]
    fn a_newer_read_wins_over_an_older_in_flight_read() {
        let cache = Ttl::new(Duration::from_secs(60));
        assert_eq!(cache.get(|| { assert_eq!(cache.get(|| 20), 20); 10 }), 10);
        assert_eq!(cache.get(|| panic!("newer data must survive")), 20);
    }
}
