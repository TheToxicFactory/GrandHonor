//! Saver's small write-ahead journal. The platform adapter resolves resource identities;
//! this module owns ordering, recovery and the rule that an external edit is preserved.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Resource {
    Refresh { monitor: String },
    Brightness { monitor: String },
    ScreenTimeout { scheme: String, ac: bool },
    Backlight { machine: String },
    Wifi { adapter: String, property: WifiProperty },
    Bluetooth { id: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WifiProperty { Mimo, Uapsd }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case", deny_unknown_fields)]
pub enum Value { Number(u32), Text(Option<String>), Switch(bool) }

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub resource: Resource,
    pub before: Value,
    pub applied: Value,
    pub restoring: bool,
    pub confirmed: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub version: u32,
    pub machine: String,
    pub entries: Vec<Entry>,
}

pub trait Backend {
    fn read(&mut self, resource: &Resource) -> Result<Value, String>;
    /// A successful call must include readback from this same resource identity.
    fn write(&mut self, resource: &Resource, value: &Value) -> Result<(), String>;
}

impl Journal {
    pub fn new(machine: String) -> Self { Self { version: 1, machine, entries: Vec::new() } }

    pub fn validate(&self, machine: &str) -> Result<(), String> {
        if self.version != 1 || self.machine.is_empty() || self.machine != machine || self.entries.len() > 64 {
            return Err("Saver recovery journal version or computer identity does not match".into());
        }
        let id = |s: &str| !s.is_empty() && s.len() <= 2048 && !s.contains('\0');
        for (i, entry) in self.entries.iter().enumerate() {
            if self.entries[..i].iter().any(|e| e.resource == entry.resource) {
                return Err("Duplicate resource in Saver recovery journal".into());
            }
            let valid = match (&entry.resource, &entry.before, &entry.applied) {
                (Resource::Refresh { monitor }, Value::Number(a), Value::Number(b)) => id(monitor) && (1..=1000).contains(a) && (1..=1000).contains(b),
                (Resource::Brightness { monitor }, Value::Number(a), Value::Number(b)) => id(monitor) && *a <= 100 && *b <= 100,
                (Resource::ScreenTimeout { scheme, .. }, Value::Number(_), Value::Number(_)) => id(scheme) && scheme.len() == 36,
                (Resource::Backlight { machine: saved }, Value::Number(a), Value::Number(b)) => saved == machine && *a <= 2 && *b <= 2,
                (Resource::Wifi { adapter, .. }, Value::Text(a), Value::Text(b)) => id(adapter) && [a, b].iter().all(|v| v.as_ref().is_none_or(|s| s.len() <= 128 && !s.contains('\0'))),
                (Resource::Bluetooth { id: radio }, Value::Switch(_), Value::Switch(_)) => id(radio),
                _ => false,
            };
            if !valid || entry.error.as_ref().is_some_and(|s| s.len() > 4096) {
                return Err("Invalid resource in Saver recovery journal".into());
            }
        }
        Ok(())
    }

    /// Capture every original, persist the complete intent, then allow any hardware write.
    /// Existing entries cannot be recaptured: their original is still owed to the user.
    pub fn apply(&mut self, backend: &mut impl Backend, targets: Vec<(Resource, Value)>, mut save: impl FnMut(&Self) -> Result<(), String>) -> Result<(), String> {
        let start = self.entries.len();
        let mut errors = Vec::new();
        for (resource, applied) in targets {
            if self.entries.iter().any(|e| e.resource == resource) { continue; }
            if self.entries.len() >= 64 { errors.push("Too many Saver recovery resources".into()); break; }
            match backend.read(&resource) {
                Ok(before) if before != applied => self.entries.push(Entry { resource, before, applied, restoring: false, confirmed: false, error: None }),
                Ok(_) => {},
                Err(err) => errors.push(err),
            }
        }
        if let Err(err) = save(self) {
            self.entries.truncate(start);
            return Err(err);
        }
        for i in 0..self.entries.len() {
            let entry = &mut self.entries[i];
            if entry.confirmed || entry.restoring { continue; }
            let result = backend.read(&entry.resource).and_then(|current| {
                if current == entry.applied { return Ok(()); }
                if current != entry.before { return Err("Resource changed while Saver was being applied".into()); }
                backend.write(&entry.resource, &entry.applied)
            });
            entry.confirmed = result.is_ok();
            entry.error = result.err();
            if let Some(err) = &entry.error { errors.push(err.clone()); }
            // The prepared record is already durable if confirming it fails.
            save(self)?;
        }
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }

    /// Restores only values still owned by us, by their saved identity. Missing devices and
    /// failed writes stay in the journal. Removing a completed record is also transactional.
    pub fn restore(&mut self, backend: &mut impl Backend, mut save: impl FnMut(&Self) -> Result<(), String>) -> Result<(), String> {
        for entry in &mut self.entries { entry.restoring = true; }
        self.retry_restore(backend, &mut save)
    }

    /// Retry old pending resources without undoing a successfully active Saver resource.
    pub fn retry_restore(&mut self, backend: &mut impl Backend, mut save: impl FnMut(&Self) -> Result<(), String>) -> Result<(), String> {
        save(self)?;
        let mut i = 0;
        let mut errors = Vec::new();
        while i < self.entries.len() {
            let entry = &self.entries[i];
            if !entry.restoring { i += 1; continue; }
            let result = backend.read(&entry.resource).and_then(|current| {
                if current == entry.before || current != entry.applied { return Ok(()); }
                backend.write(&entry.resource, &entry.before)
            });
            match result {
                Ok(()) => {
                    let completed = self.entries.remove(i);
                    if let Err(err) = save(self) {
                        self.entries.insert(i, completed);
                        return Err(err);
                    }
                }
                Err(err) => {
                    self.entries[i].error = Some(err.clone());
                    errors.push(err);
                    save(self)?;
                    i += 1;
                }
            }
        }
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Mock { values: Vec<(Resource, Value)>, writes: Vec<(Resource, Value)>, fail: bool }
    impl Backend for Mock {
        fn read(&mut self, resource: &Resource) -> Result<Value, String> {
            self.values.iter().find(|(r, _)| r == resource).map(|(_, v)| v.clone()).ok_or("Device absent".into())
        }
        fn write(&mut self, resource: &Resource, value: &Value) -> Result<(), String> {
            if self.fail { return Err("Write failed".into()); }
            let (_, v) = self.values.iter_mut().find(|(r, _)| r == resource).ok_or("Wrong identity")?;
            *v = value.clone();
            self.writes.push((resource.clone(), value.clone()));
            Ok(())
        }
    }
    fn scheme(id: &str) -> Resource { Resource::ScreenTimeout { scheme: id.into(), ac: true } }

    #[test]
    fn saved_scheme_a_is_restored_without_touching_scheme_b() {
        let a = scheme("A"); let b = scheme("B");
        let mut backend = Mock { values: vec![(a.clone(), Value::Number(600)), (b.clone(), Value::Number(900))], ..Default::default() };
        let mut j = Journal::new("machine".into());
        let mut disk = j.clone();
        j.apply(&mut backend, vec![(a.clone(), Value::Number(120))], |j| { disk = j.clone(); Ok(()) }).unwrap();
        assert!(disk.entries[0].confirmed);
        // A fresh instance after a crash uses the durable original and A's identity.
        disk.restore(&mut backend, |_| Ok(())).unwrap();
        assert_eq!(backend.read(&a).unwrap(), Value::Number(600));
        assert_eq!(backend.read(&b).unwrap(), Value::Number(900));
        assert!(disk.entries.is_empty());
    }

    #[test]
    fn persistence_failure_prevents_writes_and_failed_restore_keeps_original() {
        let a = scheme("A");
        let mut backend = Mock { values: vec![(a.clone(), Value::Number(600))], ..Default::default() };
        let mut j = Journal::new("machine".into());
        assert!(j.apply(&mut backend, vec![(a.clone(), Value::Number(120))], |_| Err("Disk full".into())).is_err());
        assert!(backend.writes.is_empty());
        j.apply(&mut backend, vec![(a.clone(), Value::Number(120))], |_| Ok(())).unwrap();
        backend.fail = true;
        assert!(j.restore(&mut backend, |_| Ok(())).is_err());
        assert!(j.entries[0].restoring);
        assert_eq!(j.entries[0].before, Value::Number(600));
        backend.fail = false;
        j.restore(&mut backend, |_| Ok(())).unwrap();
        assert_eq!(backend.read(&a).unwrap(), Value::Number(600));
    }

    #[test]
    fn absent_device_and_external_edit_are_not_overwritten() {
        let a = scheme("A");
        let mut backend = Mock { values: vec![(a.clone(), Value::Number(600))], ..Default::default() };
        let mut j = Journal::new("machine".into());
        j.apply(&mut backend, vec![(a.clone(), Value::Number(120))], |_| Ok(())).unwrap();
        backend.values.clear();
        assert!(j.restore(&mut backend, |_| Ok(())).is_err());
        assert_eq!(j.entries.len(), 1);
        backend.values.push((a.clone(), Value::Number(300)));
        j.restore(&mut backend, |_| Ok(())).unwrap();
        assert_eq!(backend.read(&a).unwrap(), Value::Number(300));
        assert!(j.entries.is_empty());
    }

    #[test]
    fn interrupted_confirmation_and_failed_clear_are_recoverable() {
        let a = scheme("A");
        let mut backend = Mock { values: vec![(a.clone(), Value::Number(600))], ..Default::default() };
        let mut j = Journal::new("machine".into()); let mut prepared = None;
        assert!(j.apply(&mut backend, vec![(a.clone(), Value::Number(120))], |j| {
            if prepared.is_none() { prepared = Some(j.clone()); Ok(()) } else { Err("Crash".into()) }
        }).is_err());
        let mut disk = prepared.unwrap();
        let mut saves = 0;
        assert!(disk.restore(&mut backend, |_| { saves += 1; if saves == 1 { Ok(()) } else { Err("Disk full".into()) } }).is_err());
        assert_eq!(disk.entries.len(), 1);
        assert_eq!(backend.read(&a).unwrap(), Value::Number(600));
        disk.restore(&mut backend, |_| Ok(())).unwrap();
        assert!(disk.entries.is_empty());
    }

    #[test]
    fn optional_registry_value_restores_absence() {
        let wifi = Resource::Wifi { adapter: "id".into(), property: WifiProperty::Uapsd };
        let mut backend = Mock { values: vec![(wifi.clone(), Value::Text(None))], ..Default::default() };
        let mut j = Journal::new("machine".into());
        j.apply(&mut backend, vec![(wifi.clone(), Value::Text(Some("1".into())))], |_| Ok(())).unwrap();
        j.restore(&mut backend, |_| Ok(())).unwrap();
        assert_eq!(backend.read(&wifi).unwrap(), Value::Text(None));
    }

    #[test]
    fn pending_old_device_does_not_restore_a_new_active_device() {
        let a = scheme("A"); let b = scheme("B");
        let mut backend = Mock { values: vec![(a.clone(), Value::Number(600)), (b.clone(), Value::Number(900))], ..Default::default() };
        let mut j = Journal::new("machine".into());
        j.apply(&mut backend, vec![(a.clone(), Value::Number(120))], |_| Ok(())).unwrap();
        backend.fail = true;
        assert!(j.restore(&mut backend, |_| Ok(())).is_err());
        backend.fail = false;
        j.apply(&mut backend, vec![(b.clone(), Value::Number(120))], |_| Ok(())).unwrap();
        j.retry_restore(&mut backend, |_| Ok(())).unwrap();
        assert_eq!(backend.read(&a).unwrap(), Value::Number(600));
        assert_eq!(backend.read(&b).unwrap(), Value::Number(120));
        assert_eq!(j.entries.len(), 1);
        assert_eq!(j.entries[0].resource, b);
    }

    #[test]
    fn failed_apply_retries_without_recapturing_the_original() {
        let a = scheme("A");
        let mut backend = Mock { values: vec![(a.clone(), Value::Number(600))], fail: true, ..Default::default() };
        let mut j = Journal::new("machine".into());
        assert!(j.apply(&mut backend, vec![(a.clone(), Value::Number(120))], |_| Ok(())).is_err());
        backend.fail = false;
        j.apply(&mut backend, vec![(a.clone(), Value::Number(120))], |_| Ok(())).unwrap();
        assert_eq!(j.entries[0].before, Value::Number(600));
        assert_eq!(backend.read(&a).unwrap(), Value::Number(120));
        assert!(j.entries[0].confirmed);
    }

    #[test]
    fn foreign_or_duplicate_journal_is_rejected() {
        let mut j = Journal::new("machine".into());
        assert!(j.validate("another-machine").is_err());
        j.entries.push(Entry { resource: Resource::Brightness { monitor: "panel".into() }, before: Value::Number(80), applied: Value::Number(50), restoring: false, confirmed: true, error: None });
        assert!(j.validate("machine").is_ok());
        j.entries.push(j.entries[0].clone());
        assert!(j.validate("machine").is_err());
    }
}
