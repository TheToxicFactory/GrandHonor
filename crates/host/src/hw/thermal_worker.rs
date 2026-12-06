//! The regulator's scheduling/ownership rules, independent of Win32 and sensors.
//! A read may finish after a transition; only the current revision may write.
//! Stop joins the only writer and its final restoration before returning.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub profile: u32,
    pub ac: bool,
    pub scheme: u128,
    pub cap: Option<i32>,
}

pub(super) trait Effects {
    fn temperature(&mut self) -> Option<i32>;
    fn apply(&mut self, target: Target, limit: u32) -> bool;
    fn profile(&mut self, target: Target, limit: u32) -> bool { self.apply(target, limit) }
}

#[derive(Default)]
struct State {
    target: Option<Target>,
    revision: u64,
    paused: bool,
    stopping: bool,
    limit: u32,
    applied: bool,
    cap_pending: bool,
    cool_ticks: u32,
    restore: Vec<Target>,
}

pub(super) struct Worker {
    state: Arc<(Mutex<State>, Condvar)>,
    thread: Mutex<Option<JoinHandle<bool>>>,
}

impl Worker {
    pub fn start<E: Effects + 'static>(factory: impl FnOnce() -> E + Send + 'static, interval: Duration) -> std::io::Result<Self> {
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let shared = state.clone();
        let thread = std::thread::Builder::new().name("thermal-cap".into()).stack_size(256 * 1024)
            .spawn(move || run(shared, factory(), interval))?;
        Ok(Self { state, thread: Mutex::new(Some(thread)) })
    }

    /// Applying a profile and changing the worker's target form one transaction. No stale
    /// tick can run between them, and callers never hold this mutex while joining.
    pub fn update(&self, target: Target, mut apply: impl FnMut(Target, u32) -> bool) -> bool {
        let (lock, cv) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopping { return false; }
        if state.target != Some(target) {
            if let Some(old) = state.target
                && (old.scheme != target.scheme || old.ac != target.ac)
                && (state.limit != 0 || state.cap_pending) && !apply(old, 0)
            {
                state.restore.push(old);
            }
            // A new profile for the same object supersedes an older pending restoration.
            state.restore.retain(|old| old.scheme != target.scheme || old.ac != target.ac);
            // A source/scheme/profile change invalidates a read already in flight.
            state.revision = state.revision.wrapping_add(1);
            state.target = Some(target);
            state.limit = 0;
            state.cool_ticks = 0;
            state.cap_pending = false;
        }
        let ok = apply(target, state.limit);
        state.applied = ok;
        cv.notify_all();
        ok
    }

    pub fn pause(&self, paused: bool) {
        let (lock, cv) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.paused = paused;
        state.revision = state.revision.wrapping_add(1);
        state.cool_ticks = 0;
        cv.notify_all();
    }

    pub fn stop(&self) -> bool {
        let (lock, cv) = &*self.state;
        {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.stopping = true;
            state.revision = state.revision.wrapping_add(1);
            cv.notify_all();
        }
        let handle = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        handle.is_none_or(|handle| handle.join().unwrap_or(false))
    }
}

fn next_limit(limit: u32, cool_ticks: &mut u32, temp: i32, cap: i32) -> u32 {
    if temp >= cap - 5 { *cool_ticks = 0; }
    if temp > cap {
        (if limit == 0 { 100 } else { limit }).saturating_sub(10).max(30)
    } else if limit != 0 && temp < cap - 5 {
        *cool_ticks += 1;
        if *cool_ticks % 3 != 0 { limit }
        else if limit + 10 >= 100 { if temp < cap - 10 { 0 } else { 90 } }
        else { limit + 10 }
    } else { limit }
}

fn run(shared: Arc<(Mutex<State>, Condvar)>, mut effects: impl Effects, interval: Duration) -> bool {
    let (lock, cv) = &*shared;
    loop {
        let state = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = cv.wait_while(state, |s| !s.stopping && (s.paused || s.target.is_none()))
            .unwrap_or_else(|e| e.into_inner());
        if state.stopping {
            let mut ok = true;
            for target in state.restore.drain(..) { ok &= effects.apply(target, 0); }
            if let Some(target) = state.target { ok &= effects.apply(target, 0); }
            return ok;
        }
        let revision = state.revision;
        let (state, timeout) = cv.wait_timeout_while(state, interval,
            |s| !s.stopping && !s.paused && s.revision == revision).unwrap_or_else(|e| e.into_inner());
        if !timeout.timed_out() || state.stopping || state.paused || state.revision != revision { continue; }
        let Some(target) = state.target else { continue };
        drop(state);
        // Profiles without an extra software target still retry pending writes, but do
        // not poll the EC or impose a hidden processor cap of their own.
        let temperature = target.cap.and_then(|_| effects.temperature());
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopping || state.paused || state.revision != revision { continue; }
        state.restore.retain(|target| !effects.apply(*target, 0));
        if !state.applied {
            state.applied = effects.profile(target, state.limit);
            if !state.applied { continue; }
        }
        let limit = state.limit;
        let next = target.cap.map_or(0, |cap| {
            temperature.map_or(limit, |temp| next_limit(limit, &mut state.cool_ticks, temp, cap))
        });
        if next != limit || state.cap_pending {
            state.cap_pending = !effects.apply(target, next);
            if !state.cap_pending {
                // A failed write is retried even if the next sample is cool/unavailable;
                // it never becomes the assumed applied value.
                state.limit = next;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const TARGET: Target = Target { profile: 3, ac: true, scheme: 42, cap: Some(70) };
    struct Mock {
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
        writes: Arc<Mutex<Vec<(Target, u32)>>>,
    }
    impl Effects for Mock {
        fn temperature(&mut self) -> Option<i32> {
            self.entered.send(()).unwrap();
            self.release.recv().ok()?;
            Some(80)
        }
        fn apply(&mut self, target: Target, limit: u32) -> bool {
            self.writes.lock().unwrap().push((target, limit)); true
        }
    }

    #[test]
    fn stop_during_sensor_read_has_only_a_final_restore() {
        let (entered, wait) = mpsc::channel();
        let (release, read) = mpsc::channel();
        let writes = Arc::new(Mutex::new(Vec::new()));
        let logged = writes.clone();
        let worker = Arc::new(Worker::start(move || Mock { entered, release: read, writes: logged }, Duration::from_millis(1)).unwrap());
        worker.update(TARGET, |_, _| true);
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        let stopping = worker.clone();
        let done = std::thread::spawn(move || stopping.stop());
        // Wait for the stop request, not for a timing-dependent sleep.
        loop {
            if worker.state.0.lock().unwrap().stopping { break; }
            std::thread::yield_now();
        }
        release.send(()).unwrap();
        assert!(done.join().unwrap());
        assert_eq!(*writes.lock().unwrap(), vec![(TARGET, 0)]);
        assert!(!worker.update(TARGET, |_, _| panic!("write after stop")));
    }

    #[test]
    fn pause_discards_in_flight_measurement_and_stop_restores() {
        let (entered, wait) = mpsc::channel();
        let (release, read) = mpsc::channel();
        let writes = Arc::new(Mutex::new(Vec::new()));
        let logged = writes.clone();
        let worker = Worker::start(move || Mock { entered, release: read, writes: logged }, Duration::from_millis(1)).unwrap();
        worker.update(TARGET, |_, _| true);
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        worker.pause(true);
        release.send(()).unwrap();
        assert!(worker.stop());
        assert_eq!(*writes.lock().unwrap(), vec![(TARGET, 0)]);
    }

    #[test]
    fn regulator_recovery_requires_three_cool_ticks() {
        let mut ticks = 0;
        assert_eq!(next_limit(0, &mut ticks, 80, 70), 90);
        assert_eq!(next_limit(30, &mut ticks, 80, 70), 30);
        assert_eq!(next_limit(90, &mut ticks, 55, 70), 90);
        assert_eq!(next_limit(90, &mut ticks, 55, 70), 90);
        assert_eq!(next_limit(90, &mut ticks, 55, 70), 0);
    }

    #[test]
    fn failed_initial_profile_retries_without_a_hot_temperature() {
        struct Retry { done: mpsc::Sender<u32> }
        impl Effects for Retry {
            fn temperature(&mut self) -> Option<i32> { None }
            fn apply(&mut self, _: Target, limit: u32) -> bool { let _ = self.done.send(limit); true }
        }
        let (done, wait) = mpsc::channel();
        let worker = Worker::start(move || Retry { done }, Duration::from_millis(1)).unwrap();
        assert!(!worker.update(TARGET, |_, _| false));
        assert_eq!(wait.recv_timeout(Duration::from_secs(2)).unwrap(), 0);
        assert!(worker.state.0.lock().unwrap().applied);
        assert!(worker.stop());
    }

    #[test]
    fn maximum_retries_the_profile_without_sampling_or_disabling_boost() {
        struct Maximum { done: mpsc::Sender<u32> }
        impl Effects for Maximum {
            fn temperature(&mut self) -> Option<i32> { panic!("Maximum has no software thermal target") }
            fn apply(&mut self, _: Target, limit: u32) -> bool {
                assert_eq!(limit, 0);
                let _ = self.done.send(limit);
                true
            }
        }
        let (done, wait) = mpsc::channel();
        let worker = Worker::start(move || Maximum { done }, Duration::from_millis(1)).unwrap();
        let maximum = Target { profile: 4, cap: None, ..TARGET };
        assert!(!worker.update(maximum, |_, limit| { assert_eq!(limit, 0); false }));
        assert_eq!(wait.recv_timeout(Duration::from_secs(2)).unwrap(), 0);
        assert!(worker.stop());
    }

    #[test]
    fn entering_maximum_clears_an_existing_or_unconfirmed_cap() {
        struct Maximum;
        impl Effects for Maximum {
            fn temperature(&mut self) -> Option<i32> { panic!("paused") }
            fn apply(&mut self, _: Target, limit: u32) -> bool { assert_eq!(limit, 0); true }
        }
        let worker = Worker::start(|| Maximum, Duration::from_secs(2)).unwrap();
        worker.pause(true);
        assert!(worker.update(TARGET, |_, _| true));
        {
            let mut state = worker.state.0.lock().unwrap();
            state.limit = 40;
            state.cap_pending = true;
        }
        let maximum = Target { profile: 4, cap: None, ..TARGET };
        let mut writes = Vec::new();
        assert!(worker.update(maximum, |target, limit| { writes.push((target, limit)); true }));
        assert_eq!(writes, [(maximum, 0)]);
        let state = worker.state.0.lock().unwrap();
        assert_eq!(state.limit, 0);
        assert!(!state.cap_pending);
        drop(state);
        assert!(worker.stop());
    }

    #[test]
    fn failed_cap_is_reconciled_after_the_cpu_cools() {
        struct Retry { hot: bool, failed: bool, done: mpsc::Sender<u32> }
        impl Effects for Retry {
            fn temperature(&mut self) -> Option<i32> { let value = if self.hot { 80 } else { 40 }; self.hot = false; Some(value) }
            fn apply(&mut self, _: Target, limit: u32) -> bool {
                if !self.failed { self.failed = true; return false; }
                let _ = self.done.send(limit); true
            }
        }
        let (done, wait) = mpsc::channel();
        let worker = Worker::start(move || Retry { hot: true, failed: false, done }, Duration::from_millis(1)).unwrap();
        assert!(worker.update(TARGET, |_, _| true));
        assert_eq!(wait.recv_timeout(Duration::from_secs(2)).unwrap(), 0);
        assert!(worker.stop());
    }

    #[test]
    fn source_switch_keeps_cleanup_of_a_failed_unconfirmed_cap() {
        struct Fail { attempted: mpsc::Sender<()> }
        impl Effects for Fail {
            fn temperature(&mut self) -> Option<i32> { Some(80) }
            fn apply(&mut self, _: Target, _: u32) -> bool { let _ = self.attempted.send(()); false }
        }
        let (attempted, wait) = mpsc::channel();
        let worker = Worker::start(move || Fail { attempted }, Duration::from_millis(1)).unwrap();
        assert!(worker.update(TARGET, |_, _| true));
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        worker.pause(true);
        let other = Target { ac: false, ..TARGET };
        let mut writes = Vec::new();
        assert!(worker.update(other, |target, limit| { writes.push((target, limit)); target == other }));
        assert_eq!(writes, vec![(TARGET, 0), (other, 0)]);
        assert_eq!(worker.state.0.lock().unwrap().restore, vec![TARGET]);
        assert!(!worker.stop());
    }
}
