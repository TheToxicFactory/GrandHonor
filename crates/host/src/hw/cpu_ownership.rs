//! Last values written by this version, separate from legacy originals. A prepared write
//! accepts only the new target and a previously owned value after an interrupted write.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Key { pub scheme: String, pub setting: String, pub ac: bool }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub key: Key, pub applied: u32, pub previous: Option<u32>,
    #[serde(default)] pub released: bool,
}

impl Entry {
    pub fn owns(&self, current: u32) -> bool { !self.released && (self.applied == current || self.previous == Some(current)) }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Owned { pub version: u32, pub entries: Vec<Entry> }
impl Default for Owned {
    fn default() -> Self { Self { version: 1, entries: Vec::new() } }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Restore { Write, AlreadyOriginal, Foreign, LegacyUnknown }

impl Owned {
    pub fn get(&self, key: &Key) -> Option<&Entry> { self.entries.iter().find(|e| &e.key == key) }
    pub fn set(&mut self, key: &Key, entry: Option<Entry>) {
        self.entries.retain(|e| &e.key != key);
        if let Some(entry) = entry { self.entries.push(entry); }
    }
    pub fn prepare(&mut self, key: Key, current: u32, target: u32) {
        let previous = self.get(&key).filter(|e| e.owns(current)).map(|_| current);
        let entry = Entry { key: key.clone(), applied: target, previous, released: false };
        self.set(&key, Some(entry));
    }
    /// A resolved source keeps a tombstone until its separate original is cleared. This
    /// prevents a later restore treating a handled external edit as an unknown legacy value.
    pub fn release(&mut self, key: &Key, current: u32) {
        self.set(key, Some(Entry { key: key.clone(), applied: current, previous: None, released: true }));
    }
    pub fn confirm(&mut self, key: &Key) {
        if let Some(entry) = self.entries.iter_mut().find(|e| &e.key == key) { entry.previous = None; }
    }
    pub fn restoration(&self, key: &Key, current: u32, original: u32) -> Restore {
        if current == original { Restore::AlreadyOriginal }
        else { match self.get(key) {
            Some(entry) if entry.owns(current) => Restore::Write,
            Some(_) => Restore::Foreign,
            None => Restore::LegacyUnknown,
        } }
    }

    /// Two separately stored records need a durable release marker between their commits.
    pub fn finish_release(&mut self, mut persist: impl FnMut(&Self) -> bool,
        clear_originals: impl FnOnce() -> bool, has_original: impl Fn(&Key) -> bool) -> bool
    {
        if !persist(self) || !clear_originals() { return false; }
        self.entries.retain(|entry| !entry.released || has_original(&entry.key));
        persist(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(scheme: &str, ac: bool) -> Key { Key { scheme: scheme.into(), setting: "processor".into(), ac } }

    #[test]
    fn only_owned_values_on_the_same_scheme_and_source_are_restored() {
        let mut owned = Owned::default(); let a = key("A", true);
        owned.prepare(a.clone(), 42, 70); owned.confirm(&a);
        assert_eq!(owned.restoration(&a, 70, 42), Restore::Write);
        assert_eq!(owned.restoration(&a, 55, 42), Restore::Foreign);
        assert_eq!(owned.restoration(&key("B", true), 70, 42), Restore::LegacyUnknown);
        assert_eq!(owned.restoration(&key("A", false), 70, 42), Restore::LegacyUnknown);
        assert_eq!(owned.restoration(&a, 42, 42), Restore::AlreadyOriginal);
    }

    #[test]
    fn prepared_write_accepts_previous_ownership_but_not_an_external_value() {
        let mut owned = Owned::default(); let a = key("A", true);
        owned.prepare(a.clone(), 42, 70); owned.confirm(&a);
        owned.prepare(a.clone(), 70, 90);
        assert_eq!(owned.restoration(&a, 70, 42), Restore::Write); // crash before new write
        assert_eq!(owned.restoration(&a, 90, 42), Restore::Write); // crash after new write
        owned.confirm(&a);
        assert_eq!(owned.restoration(&a, 70, 42), Restore::Foreign);
        owned.prepare(a.clone(), 55, 100);
        assert_eq!(owned.restoration(&a, 55, 42), Restore::Foreign);
        assert_eq!(owned.restoration(&a, 100, 42), Restore::Write);
    }

    #[test]
    fn old_originals_without_ownership_never_authorize_an_overwrite() {
        let owned = Owned::default(); let a = key("A", true);
        assert_eq!(owned.restoration(&a, 70, 42), Restore::LegacyUnknown);
        assert_eq!(owned.restoration(&a, 42, 42), Restore::AlreadyOriginal);
    }

    #[test]
    fn released_source_does_not_become_unknown_or_reacquire_a_foreign_value() {
        let mut owned = Owned::default(); let a = key("A", true);
        owned.prepare(a.clone(), 42, 70); owned.confirm(&a);
        owned.release(&a, 55);
        assert_eq!(owned.restoration(&a, 55, 42), Restore::Foreign);
        assert_eq!(owned.restoration(&a, 70, 42), Restore::Foreign);
        assert!(!owned.get(&a).unwrap().owns(55));
    }

    #[test]
    fn failed_original_clear_retains_the_durable_foreign_release_marker() {
        let mut owned = Owned::default(); let a = key("A", true);
        owned.prepare(a.clone(), 42, 70); owned.confirm(&a);
        owned.release(&a, 55);
        let mut disk = Owned::default();
        assert!(!owned.finish_release(|state| { disk = state.clone(); true }, || false, |_| false));
        assert_eq!(disk.restoration(&a, 55, 42), Restore::Foreign);
        assert!(disk.finish_release(|_| true, || true, |_| false));
        assert!(disk.entries.is_empty());
    }

    #[test]
    fn orphan_active_ownership_is_retained_when_released_markers_are_cleaned() {
        let mut owned = Owned::default(); let a = key("A", true); let b = key("B", true);
        owned.prepare(a.clone(), 42, 70); owned.release(&b, 55);
        assert!(owned.finish_release(|_| true, || true, |_| false));
        assert!(owned.get(&a).is_some());
        assert!(owned.get(&b).is_none());
    }
}
