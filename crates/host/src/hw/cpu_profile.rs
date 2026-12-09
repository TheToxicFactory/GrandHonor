//! Power → device settings of the two power profiles. A profile is HONOR's firmware mode plus a
//! handful of Windows power-scheme settings that are not about the processor: PCI Express link
//! power management, USB selective suspend, Wi-Fi power saving, the Intel graphics power plan,
//! the Windows energy saver threshold and the time after which sleep turns into hibernation.
//! Windows itself switches between the plugged-in and on-battery values when the charger changes,
//! so nothing runs in the background.
//!
//! GrandHonor never writes the processor subgroup: HONOR's firmware tables, Windows and the
//! processor's own protections decide how fast the CPU runs. Earlier versions did write it
//! (energy preference, boost, core parking, clock caps, load thresholds, a temperature cap);
//! `restore_retired` puts every such setting back to the value the scheme had before GrandHonor
//! first wrote it and then forgets it, so nothing of that remains.
//!
//! Before the first change the scheme's own values are saved (`CpuProfileOriginal`); they come
//! back when a profile stops asking for the setting, or on uninstall.

use super::profile_options::Options;
use crate::settings;
use std::collections::BTreeMap;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::System::Power::{
    PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex, PowerSetActiveScheme,
    PowerWriteACValueIndex, PowerWriteDCValueIndex,
};
use windows_core::GUID;

const SUB_PROCESSOR: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
const SUB_PCIE: GUID = GUID::from_u128(0x501a4d13_42af_4429_9fd1_a8218c268e20);
const SUB_USB: GUID = GUID::from_u128(0x2a737441_1930_4402_8d77_b2bebba308a3);
const SUB_WIFI: GUID = GUID::from_u128(0x19cbb8fa_5279_450e_9fac_8a3d5fedd0c1);
const SUB_INTEL_GRAPHICS: GUID = GUID::from_u128(0x44f3beca_a7c0_460e_9df2_bb8b99e0cba6);
const SUB_SLEEP: GUID = GUID::from_u128(0x238c9fa8_0aad_41ed_83f4_97be242c8f20);
const SUB_ENERGY_SAVER: GUID = GUID::from_u128(0xde830923_a562_41af_a086_e3a2c6bad2da);

/// The two profiles. The numbers are the stored codes; 1 (Saver) and 4 (Maximum) were retired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Balanced = 2,
    Performance = 3,
}

impl Profile {
    pub const ALL: [Profile; 2] = [Profile::Balanced, Profile::Performance];

    /// A retired code reads as the closest profile that is left: Saver as Balanced, Maximum as
    /// Performance, so a saved choice never turns into "no profile".
    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            1 | 2 => Some(Self::Balanced),
            3 | 4 => Some(Self::Performance),
            _ => None,
        }
    }
}

/// One power-scheme setting and its value per profile: (plugged in, on battery).
struct Row {
    group: GUID,
    setting: GUID,
    /// The profile's own value; `None` = written only when the user's choice asks for it.
    balanced: Option<(u32, u32)>,
    performance: Option<(u32, u32)>,
}

const fn row(group: GUID, setting: u128, balanced: (u32, u32), performance: (u32, u32)) -> Row {
    Row { group, setting: GUID::from_u128(setting), balanced: Some(balanced), performance: Some(performance) }
}

/// A setting no profile writes by itself: only the user's choice for that profile and source.
const fn on_request(group: GUID, setting: u128) -> Row {
    Row { group, setting: GUID::from_u128(setting), balanced: None, performance: None }
}

/// The device settings of the active Windows scheme. A setting this laptop's scheme lacks is
/// skipped. No firmware power limit is set here: HONOR's tables (DTT) stay in charge of watts.
const ROWS: [Row; 6] = [
    // PCI Express link power management: 0 off, 1 moderate, 2 maximum saving.
    row(SUB_PCIE, 0xee12f906_d277_404b_b6da_e5fa1a576df5, (1, 2), (1, 1)),
    // USB selective suspend: 1 on, 0 off.
    row(SUB_USB, 0x48e6b7a6_50f5_4782_a5d4_53bb8f07e226, (1, 1), (1, 1)),
    // Wi-Fi power saving: 0 maximum performance … 3 maximum saving.
    on_request(SUB_WIFI, 0x12bbebe6_58d6_4636_95bb_3217ef867c1a),
    // Intel graphics power plan: 0 maximum battery life, 1 balanced, 2 maximum performance.
    on_request(SUB_INTEL_GRAPHICS, 0x3619c3f2_afb2_4afc_b0e9_e7fef372de36),
    // Energy saver turns on at this battery percentage (100 = always on battery).
    on_request(SUB_ENERGY_SAVER, 0xe69653ca_cf7f_4f05_aa73_cb833fa90ad4),
    // Hibernate after this long asleep, seconds (0 = never): on battery only, so a laptop left
    // closed over the weekend does not run flat in Modern Standby.
    on_request(SUB_SLEEP, 0x9d7815a6_7ee4_497e_8888_515a05f02364),
];

/// Every processor setting earlier versions wrote, all of them in the processor subgroup:
/// energy preference per core class, boost mode and policy, core parking, load thresholds,
/// maximum frequency, maximum and minimum processor state, cooling policy, thread scheduling.
/// They are never written again; `restore_retired` only puts back what a journal still holds.
const RETIRED: [GUID; 23] = [
    GUID::from_u128(0x36687f9e_e3a5_4dbf_b1dc_15eb381c6863),
    GUID::from_u128(0x36687f9e_e3a5_4dbf_b1dc_15eb381c6864),
    GUID::from_u128(0x36687f9e_e3a5_4dbf_b1dc_15eb381c6865),
    GUID::from_u128(0xbe337238_0d82_4146_a960_4f3749d470c7),
    GUID::from_u128(0x45bcc044_d885_43e2_8605_ee0ec6e96b59),
    GUID::from_u128(0x0cc5b647_c1df_4637_891a_dec35c318583),
    GUID::from_u128(0x0cc5b647_c1df_4637_891a_dec35c318584),
    GUID::from_u128(0x06cadf0e_64ed_448a_8927_ce7bf90eb35d),
    GUID::from_u128(0x12a0ab44_fe28_4fa9_b3bd_4b64f44960a6),
    GUID::from_u128(0x75b0ae3f_bce0_45a7_8c89_c9611c25e100),
    GUID::from_u128(0x75b0ae3f_bce0_45a7_8c89_c9611c25e101),
    GUID::from_u128(0x75b0ae3f_bce0_45a7_8c89_c9611c25e102),
    GUID::from_u128(0xbc5038f7_23e0_4960_96da_33abaf5935ec),
    GUID::from_u128(0xbc5038f7_23e0_4960_96da_33abaf5935ed),
    GUID::from_u128(0xbc5038f7_23e0_4960_96da_33abaf5935ee),
    GUID::from_u128(0x893dee8e_2bef_41e0_89c6_b55d0929964c),
    GUID::from_u128(0x893dee8e_2bef_41e0_89c6_b55d0929964d),
    GUID::from_u128(0x893dee8e_2bef_41e0_89c6_b55d0929964e),
    GUID::from_u128(0x94d3a615_a899_4ac5_ae2b_e4d8f634367f),
    GUID::from_u128(0xea062031_0e34_4ff1_9b6d_eb1059334028),
    GUID::from_u128(0xea062031_0e34_4ff1_9b6d_eb1059334029),
    GUID::from_u128(0x93b8b6dc_0698_4d1c_9ee4_0644e900c85d),
    GUID::from_u128(0xbae08b81_2d5e_4688_ad6a_13243356654b),
];

impl Row {
    /// Rows without a preset follow the user's choice, so their writes are tracked and released.
    fn optional(&self) -> bool {
        self.balanced.is_none()
    }

    fn target(&self, profile: Profile, ac: bool, options: &Options) -> Option<u32> {
        match self.group {
            SUB_INTEL_GRAPHICS => options.graphics,
            SUB_ENERGY_SAVER if ac => None,
            SUB_ENERGY_SAVER => options.saver_threshold,
            SUB_SLEEP => options.hibernate,
            SUB_WIFI => options.extras.wifi.then_some(3),
            _ => {
                let pair = match profile {
                    Profile::Balanced => self.balanced,
                    Profile::Performance => self.performance,
                }?;
                Some(if ac { pair.0 } else { pair.1 })
            }
        }
    }

    /// Every value this row can write. A journal from before ownership was recorded restores a
    /// setting only when the current value is one of these, so unrelated Windows values stay.
    fn writes(&self, value: u32) -> bool {
        match self.group {
            SUB_WIFI => value == 3,
            SUB_INTEL_GRAPHICS => value <= 2,
            SUB_ENERGY_SAVER => matches!(value, 20 | 30 | 100),
            SUB_SLEEP => matches!(value, 0 | 7_200 | 10_800 | 14_400),
            _ => false,
        }
    }
}

/// The subgroup a setting lives in (the saved values are keyed by setting alone). Every setting
/// that is not a managed row is a retired processor setting.
fn group_of(setting: &GUID) -> GUID {
    ROWS.iter().find(|row| row.setting == *setting).map_or(SUB_PROCESSOR, |row| row.group)
}

fn source_key(ac: bool) -> &'static str {
    if ac { "Ac" } else { "Dc" }
}

/// A power scheme by GUID: the active one, or a saved one.
struct ActiveScheme(GUID);

/// Parses the `{:?}` form of a GUID ("381B4222-F694-41F0-9685-FF5BB260DF2E").
fn parse_guid(text: &str) -> Option<GUID> {
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    (hex.len() == 32).then(|| u128::from_str_radix(&hex, 16).ok()).flatten().map(GUID::from_u128)
}

impl ActiveScheme {
    fn get() -> Option<Self> {
        let mut scheme: *mut GUID = std::ptr::null_mut();
        let ok = unsafe { PowerGetActiveScheme(None, &mut scheme) }.is_ok() && !scheme.is_null();
        if !ok {
            return None;
        }
        let guid = unsafe { *scheme };
        let _ = unsafe { LocalFree(Some(HLOCAL(scheme as *mut _))) };
        Some(Self(guid))
    }

    fn open(text: &str) -> Option<Self> {
        parse_guid(text).map(Self)
    }

    fn guid(&self) -> GUID {
        self.0
    }

    fn read(&self, setting: &GUID, ac: bool) -> Option<u32> {
        let mut value = 0u32;
        let status = unsafe {
            if ac {
                PowerReadACValueIndex(None, Some(&self.0), Some(&group_of(setting)), Some(setting), &mut value).0
            } else {
                PowerReadDCValueIndex(None, Some(&self.0), Some(&group_of(setting)), Some(setting), &mut value)
            }
        };
        (status == 0).then_some(value)
    }

    fn write(&self, setting: &GUID, ac: bool, value: u32) -> bool {
        unsafe {
            if ac {
                PowerWriteACValueIndex(None, &self.0, Some(&group_of(setting)), Some(setting), value).is_ok()
            } else {
                PowerWriteDCValueIndex(None, &self.0, Some(&group_of(setting)), Some(setting), value) == 0
            }
        }
    }

    /// Re-activating the active scheme makes Windows pick up the written values at once.
    /// Only ever called on the active scheme (it would switch to any other).
    fn commit(&self) -> bool {
        Self::get().is_some_and(|active| active.0 == self.0)
            && unsafe { PowerSetActiveScheme(None, Some(&self.0)) }.is_ok()
    }
}

fn active_scheme_id() -> Option<GUID> {
    ActiveScheme::get().map(|scheme| scheme.0)
}

/// Saved scheme values: "scheme-guid|setting-guid=ac,dc;…", keyed by setting so a later
/// version that adds or reorders `ROWS` still reads them. A setting the scheme does not have
/// (an older CPU without LP E-cores) is kept as "-, -"; one missing from the text is left alone.
/// The 2.5.4 form without setting GUIDs ("ac,dc;…" in `ORDER_254`) is still read.
fn encode(scheme: &GUID, values: &[(Option<u32>, Option<u32>)]) -> String {
    let opt = |v: Option<u32>| v.map_or("-".to_string(), |n| n.to_string());
    let list: Vec<String> =
        ROWS.iter().zip(values).map(|(row, (a, d))| format!("{:?}={},{}", row.setting, opt(*a), opt(*d))).collect();
    format!("{:?}|{}", scheme, list.join(";"))
}

/// The settings of 2.5.4, in the order it saved them.
const ORDER_254: [GUID; 8] = [
    GUID::from_u128(0x36687f9e_e3a5_4dbf_b1dc_15eb381c6863),
    GUID::from_u128(0x36687f9e_e3a5_4dbf_b1dc_15eb381c6864),
    GUID::from_u128(0x36687f9e_e3a5_4dbf_b1dc_15eb381c6865),
    GUID::from_u128(0xbe337238_0d82_4146_a960_4f3749d470c7),
    GUID::from_u128(0x45bcc044_d885_43e2_8605_ee0ec6e96b59),
    GUID::from_u128(0x0cc5b647_c1df_4637_891a_dec35c318583),
    GUID::from_u128(0x06cadf0e_64ed_448a_8927_ce7bf90eb35d),
    GUID::from_u128(0x12a0ab44_fe28_4fa9_b3bd_4b64f44960a6),
];

fn parse_pair(text: &str) -> (Option<u32>, Option<u32>) {
    let (a, d) = text.split_once(',').unwrap_or(("-", "-"));
    (a.parse().ok(), d.parse().ok())
}

/// One journal entry as it is stored: every setting it holds an original for, and the ownership
/// map. Kept apart from `Backup` so the retired processor settings survive until they are
/// restored, while the managed rows are indexed by position.
struct Entry {
    guid: String,
    /// Keyed by the setting's number, so the stored text keeps the GUID form.
    values: BTreeMap<u128, (Option<u32>, Option<u32>)>,
    owned: BTreeMap<String, (u32, Option<u32>)>,
}

impl Entry {
    fn parse(entry: &str) -> Option<Self> {
        let (base, owned) = match entry.split_once(";owned=") {
            Some((base, json)) => (base, serde_json::from_str(json).ok()?),
            None => (entry, Default::default()),
        };
        let (scheme, list) = base.split_once('|')?;
        parse_guid(scheme)?;
        let items: Vec<&str> = list.split(';').collect();
        let mut values = BTreeMap::new();
        if items.iter().all(|item| item.contains('=')) {
            for item in items {
                let Some((setting, pair)) = item.split_once('=') else { continue };
                if let Some(guid) = parse_guid(setting) {
                    values.insert(guid.to_u128(), parse_pair(pair));
                }
            }
        } else if items.len() == ORDER_254.len() {
            // 2.5.4 wrote the values by position in its own row order, fixed here so a later
            // change of `ROWS` cannot shift them.
            for (guid, item) in ORDER_254.iter().zip(&items) {
                values.insert(guid.to_u128(), parse_pair(item));
            }
        } else {
            return None;
        }
        Some(Self { guid: scheme.to_string(), values, owned })
    }
}

/// The setting an ownership key ("<setting guid>.Ac") belongs to.
fn owner_setting(key: &str) -> Option<GUID> {
    key.rsplit_once('.').and_then(|(setting, _)| parse_guid(setting))
}

fn is_retired(setting: &GUID) -> bool {
    RETIRED.contains(setting)
}

/// What `restore_retired` has to put back for one entry: (setting, plugged in, original).
fn retired_plan(entry: &Entry) -> Vec<(GUID, bool, u32)> {
    let mut plan = Vec::new();
    for setting in RETIRED {
        let Some((ac, dc)) = entry.values.get(&setting.to_u128()) else { continue };
        for (on_ac, original) in [(true, *ac), (false, *dc)] {
            if let Some(original) = original {
                plan.push((setting, on_ac, original));
            }
        }
    }
    plan
}

/// The entry without its retired settings and their ownership keys.
fn forget_retired(entry: &mut Entry) {
    for setting in RETIRED {
        entry.values.remove(&setting.to_u128());
    }
    entry.owned.retain(|key, _| !owner_setting(key).is_some_and(|setting| is_retired(&setting)));
}

/// Every scheme the profiles have written into keeps its own entry, so switching schemes
/// never loses the values of the one written before. Entries are joined with '/'.
type Saved = Vec<Backup>;

#[derive(Clone, Default)]
struct Backup {
    guid: String,
    values: Vec<(Option<u32>, Option<u32>)>,
    // Last confirmed value and, across an interrupted write, its requested replacement.
    owned: BTreeMap<String, (u32, Option<u32>)>,
}

impl Backup {
    fn parse(entry: &str) -> Option<Self> {
        let entry = Entry::parse(entry)?;
        Some(Self {
            guid: entry.guid,
            values: ROWS
                .iter()
                .map(|row| entry.values.get(&row.setting.to_u128()).copied().unwrap_or((None, None)))
                .collect(),
            owned: entry
                .owned
                .into_iter()
                .filter(|(key, _)| owner_setting(key).is_some_and(|setting| ROWS.iter().any(|row| row.setting == setting)))
                .collect(),
        })
    }

    fn render(&self) -> Option<String> {
        let mut text = encode(&parse_guid(&self.guid)?, &self.values);
        if !self.owned.is_empty() {
            text.push_str(";owned=");
            text.push_str(&serde_json::to_string(&self.owned).ok()?);
        }
        Some(text)
    }

    fn slot(&mut self, index: usize, ac: bool) -> &mut Option<u32> {
        if ac {
            &mut self.values[index].0
        } else {
            &mut self.values[index].1
        }
    }

    fn owns(&self, row: &Row, ac: bool, current: u32) -> bool {
        match self.owned.get(&owner_key(row, ac)) {
            Some((last, pending)) => current == *last || *pending == Some(current),
            // Earlier versions kept only the baseline. Leave unrelated Windows values alone.
            None => row.writes(current),
        }
    }
}

fn owner_key(row: &Row, ac: bool) -> String {
    format!("{:?}.{}", row.setting, source_key(ac))
}

fn load_saved() -> Saved {
    settings::cpu_profile_original().map_or_else(Vec::new, |text| {
        text.split('/').filter_map(Backup::parse).collect()
    })
}

fn store_saved(saved: &[Backup]) -> bool {
    if saved.is_empty() {
        return settings::set_cpu_profile_original(None);
    }
    let Some(entries) = saved.iter().map(Backup::render).collect::<Option<Vec<_>>>() else {
        return false;
    };
    settings::set_cpu_profile_original(Some(&entries.join("/")))
}

fn restore_all(mut saved: Saved) -> bool {
    let active = ActiveScheme::get();
    saved.retain(|backup| {
        let Some(scheme) = ActiveScheme::open(&backup.guid) else {
            return true;
        };
        let mut restored = true;
        for (row, (ac, dc)) in ROWS.iter().zip(&backup.values) {
            for (on_ac, original) in [(true, ac), (false, dc)] {
                let Some(value) = original else { continue };
                if row.optional() {
                    let Some(current) = scheme.read(&row.setting, on_ac) else {
                        restored = false;
                        continue;
                    };
                    if !backup.owns(row, on_ac, current) {
                        continue;
                    }
                }
                restored &= write_and_verify(&scheme, &row.setting, on_ac, *value);
            }
        }
        if active.as_ref().is_some_and(|a| a.0 == scheme.0) {
            restored &= scheme.commit();
        }
        !restored
    });
    store_saved(&saved) && saved.is_empty()
}

fn write_and_verify(scheme: &ActiveScheme, setting: &GUID, ac: bool, value: u32) -> bool {
    if scheme.read(setting, ac) == Some(value) {
        return true;
    }
    scheme.write(setting, ac, value) && scheme.read(setting, ac) == Some(value)
}

// A concurrent Windows mode change may overwrite a successful write before
// readback. Retry just that mandatory row once, on the same active scheme.
// Refusals, missing rows and persistent mismatches still trigger rollback.
fn write_profile_value(
    value: u32,
    mut read: impl FnMut() -> Option<u32>,
    mut write: impl FnMut() -> bool,
    still_active: impl FnOnce() -> bool,
) -> bool {
    match read() {
        Some(current) if current == value => return true,
        None => return false,
        _ => {}
    }
    if !write() { return false; }
    match read() {
        Some(current) if current == value => true,
        Some(_) => still_active() && write() && read() == Some(value),
        None => false,
    }
}

struct Change {
    index: usize,
    ac: bool,
    before: u32,
    target: u32,
    release: bool,
}

// Activating a scheme can race the last writes made by a mode switch.
// Recheck the profile's own rows, including ones that needed no write.
// Optional device settings have separate ownership rules. Never replay them here.
fn confirm_profile_rows(scheme: &ActiveScheme, targets: &[(usize, bool, u32)]) -> bool {
    let mut repaired = false;
    for &(index, ac, target) in targets {
        let setting = &ROWS[index].setting;
        if scheme.read(setting, ac) == Some(target) {
            continue;
        }
        if active_scheme_id() != Some(scheme.0)
            || !write_and_verify(scheme, setting, ac, target)
        {
            return false;
        }
        repaired = true;
    }
    if !repaired { return active_scheme_id() == Some(scheme.0); }
    scheme.commit() && targets.iter().all(|&(index, ac, target)| {
        scheme.read(&ROWS[index].setting, ac) == Some(target)
    })
}

// Journal the original before touching Windows. An external edit becomes the new baseline.
fn plan(
    backup: &mut Backup,
    index: usize,
    ac: bool,
    before: u32,
    target: Option<u32>,
) -> Option<Change> {
    let row = &ROWS[index];
    if row.optional() && !backup.owns(row, ac, before) {
        *backup.slot(index, ac) = None;
        backup.owned.remove(&owner_key(row, ac));
    }
    let original = *backup.slot(index, ac);
    let next = target.or(original)?;
    if row.optional() && next == before {
        if original.is_none() || target.is_none() || original == Some(before) {
            *backup.slot(index, ac) = None;
            backup.owned.remove(&owner_key(row, ac));
        } else {
            backup.owned.insert(owner_key(row, ac), (before, None));
        }
        return None;
    }
    *backup.slot(index, ac) = Some(original.unwrap_or(before));
    if row.optional() {
        backup
            .owned
            .insert(owner_key(row, ac), (before, Some(next)));
    }
    Some(Change {
        index,
        ac,
        before,
        target: next,
        release: target.is_none(),
    })
}

fn finish(backup: &mut Backup, change: &Change) {
    let row = &ROWS[change.index];
    if change.release {
        *backup.slot(change.index, change.ac) = None;
        backup.owned.remove(&owner_key(row, change.ac));
    } else if row.optional() {
        backup
            .owned
            .insert(owner_key(row, change.ac), (change.target, None));
    }
}

/// Writes the chosen profile's device settings for the active power source.
pub fn apply_for_source(ac: bool, profile: Profile) -> bool {
    let Some(scheme) = ActiveScheme::get() else {
        crate::log::error("Cannot read the active Windows power scheme");
        return false;
    };
    let mut saved = load_saved();
    let key = format!("{:?}", scheme.guid());
    let position = saved
        .iter()
        .position(|entry| entry.guid == key)
        .unwrap_or_else(|| {
            saved.push(Backup {
                guid: key,
                values: vec![(None, None); ROWS.len()],
                ..Default::default()
            });
            saved.len() - 1
        });
    let backup = &mut saved[position];
    let options = Options::load(ac, profile);
    let mut changes = Vec::new();
    let mut supported_options = true;
    for (index, row) in ROWS.iter().enumerate() {
        let target = row.target(profile, ac, &options);
        let saved_value = *backup.slot(index, ac);
        if target.is_none() && saved_value.is_none() {
            continue;
        }
        let Some(before) = scheme.read(&row.setting, ac) else {
            if saved_value.is_some() {
                crate::log::error(&format!("Cannot read previously managed power setting {:?}", row.setting));
                return false;
            }
            if target.is_some() {
                crate::log::error(&format!(
                    "Windows does not expose requested power setting {:?}",
                    row.setting
                ));
                supported_options = false;
            }
            continue;
        };
        if let Some(change) = plan(backup, index, ac, before, target) {
            changes.push(change);
        }
    }
    if !store_saved(&saved) {
        crate::log::error("Cannot save original power settings before applying the profile");
        return false;
    }
    let mut written = Vec::new();
    let mut success = true;
    for change in &changes {
        if change.before == change.target {
            continue;
        }
        written.push(change);
        let row = &ROWS[change.index];
        let ok = if row.optional() || change.release {
            write_and_verify(&scheme, &row.setting, change.ac, change.target)
        } else {
            write_profile_value(
                change.target,
                || scheme.read(&row.setting, change.ac),
                || scheme.write(&row.setting, change.ac, change.target),
                || active_scheme_id() == Some(scheme.0),
            )
        };
        if !ok {
            crate::log::error(&format!("Windows rejected power setting {:?}", ROWS[change.index].setting));
            success = false;
            break;
        }
    }
    if success && (written.is_empty() || scheme.commit()) {
        let targets: Vec<_> = changes.iter()
            .filter(|c| !c.release && !ROWS[c.index].optional())
            .map(|c| (c.index, c.ac, c.target))
            .collect();
        let confirmed = confirm_profile_rows(&scheme, &targets);
        if !confirmed {
            crate::log::error("Windows did not retain the requested device settings after activation");
        }
        for change in &changes {
            finish(&mut saved[position], change);
        }
        if !store_saved(&saved) {
            crate::log::error("Cannot save ownership of the applied power settings");
            return false;
        }
        return supported_options && confirmed;
    }
    if success {
        crate::log::error("Could not activate the updated power scheme, restoring prior values");
    }
    for change in written.iter().rev() {
        let setting = &ROWS[change.index].setting;
        if !write_and_verify(&scheme, setting, change.ac, change.before) {
            crate::log::error(&format!(
                "Could not roll back power setting {setting:?}"
            ));
        }
    }
    if !written.is_empty() && !scheme.commit() {
        crate::log::error("Could not reactivate the power scheme after rollback");
    }
    false
}

/// One-time clean-up after the processor profiles were removed: every processor setting an
/// earlier version wrote goes back to the value the scheme had before the first write, and is
/// then forgotten. A value that already matches is not written, so a second run changes nothing.
/// Returns false when something could not be put back; the journal then keeps it for the next run.
pub fn restore_retired() -> bool {
    let Some(text) = settings::cpu_profile_original() else { return true };
    let mut entries = Vec::new();
    for entry in text.split('/').filter(|entry| !entry.is_empty()) {
        match Entry::parse(entry) {
            Some(parsed) => entries.push(parsed),
            None => {
                crate::log::error("The saved original processor settings could not be read");
                return false;
            }
        }
    }
    let active = ActiveScheme::get();
    let mut restored_all = true;
    for entry in &mut entries {
        let Some(scheme) = ActiveScheme::open(&entry.guid) else { continue };
        let mut restored = true;
        let mut written = false;
        for (setting, ac, original) in retired_plan(entry) {
            match scheme.read(&setting, ac) {
                Some(current) if current == original => continue,
                Some(current) => {
                    if write_and_verify(&scheme, &setting, ac, original) {
                        written = true;
                        crate::log::info(&format!(
                            "Processor setting {setting:?} ({}) restored from {current} to {original}",
                            source_key(ac)
                        ));
                    } else {
                        restored = false;
                    }
                }
                None => restored = false,
            }
        }
        if written && active.as_ref().is_some_and(|a| a.0 == scheme.0) && !scheme.commit() {
            restored = false;
        }
        if restored {
            forget_retired(entry);
        } else {
            restored_all = false;
            crate::log::error(&format!(
                "Could not restore every processor setting of scheme {}",
                entry.guid
            ));
        }
    }
    let saved: Saved = entries.into_iter().map(|entry| Backup::parse(&encode_entry(&entry)).unwrap_or_default()).collect();
    if !store_saved(&saved) {
        crate::log::error("Could not save the power settings journal after restoring the processor settings");
        return false;
    }
    restored_all
}

/// The stored form of an entry, so it can be read back as a managed journal.
fn encode_entry(entry: &Entry) -> String {
    let mut text = String::new();
    text.push_str(&entry.guid);
    text.push('|');
    let list: Vec<String> = entry
        .values
        .iter()
        .map(|(setting, (ac, dc))| {
            let opt = |v: Option<u32>| v.map_or("-".to_string(), |n| n.to_string());
            format!("{:?}={},{}", GUID::from_u128(*setting), opt(*ac), opt(*dc))
        })
        .collect();
    text.push_str(&list.join(";"));
    if !entry.owned.is_empty() {
        text.push_str(";owned=");
        text.push_str(&serde_json::to_string(&entry.owned).unwrap_or_default());
    }
    text
}

/// Uninstall: put each scheme's own device values back. Keep failed entries so it can be retried.
pub fn restore_original() {
    if !restore_all(load_saved()) {
        crate::log::error("Could not restore all original power settings");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_write_retries_only_a_transient_overwrite_on_the_same_scheme() {
        for (reads, active, writable, success, count) in [
            (vec![Some(0)], true, true, true, 0),
            (vec![Some(85), Some(0)], true, true, true, 1),
            (vec![Some(85), Some(50), Some(0)], true, true, true, 2),
            (vec![Some(85), Some(50), Some(50)], true, true, false, 2),
            (vec![Some(85), Some(50)], false, true, false, 1),
            (vec![Some(85), None], true, true, false, 1),
            (vec![Some(85)], true, false, false, 1),
        ] {
            let mut reads = reads.into_iter();
            let mut writes = 0;
            assert_eq!(write_profile_value(0, || reads.next().unwrap(), || {
                writes += 1;
                writable
            }, || active), success);
            assert_eq!(writes, count);
        }
    }

    #[test]
    fn requested_scheme_values_follow_only_explicit_choices() {
        use crate::hw::profile_options::{Field, Options};
        for profile in Profile::ALL {
            for ac in [true, false] {
                let keep = Options::resolve(|_| Some(1));
                let defaults = Options::resolve(|_| None);
                let custom = Options::resolve(|field| Some(match field {
                    Field::Graphics => 4,
                    Field::SaverThreshold => 30,
                    Field::Hibernate => 7200,
                    Field::Wifi => 2,
                    _ => 1,
                }));
                for row in ROWS.iter().filter(|row| row.optional()) {
                    assert_eq!(row.target(profile, ac, &keep), None);
                    assert_eq!(row.target(profile, ac, &defaults), None);
                    let expected = match row.group {
                        SUB_INTEL_GRAPHICS => Some(2),
                        SUB_ENERGY_SAVER => (!ac).then_some(30),
                        SUB_SLEEP => Some(7200),
                        SUB_WIFI => Some(3),
                        _ => unreachable!(),
                    };
                    assert_eq!(row.target(profile, ac, &custom), expected);
                }
                // The two settings a profile writes by itself never follow a choice.
                let pcie = ROWS.iter().find(|row| row.group == SUB_PCIE).unwrap();
                let usb = ROWS.iter().find(|row| row.group == SUB_USB).unwrap();
                assert_eq!(pcie.target(Profile::Balanced, false, &custom), Some(2));
                assert_eq!(pcie.target(Profile::Performance, false, &custom), Some(1));
                assert_eq!(usb.target(profile, ac, &custom), Some(1));
            }
        }
    }

    #[test]
    fn legacy_graphics_is_released_once_and_manual_changes_survive_restart() {
        let i = ROWS
            .iter()
            .position(|r| r.group == SUB_INTEL_GRAPHICS)
            .unwrap();
        let mut values = vec![(None, None); ROWS.len()];
        values[i] = (Some(1), Some(2));
        let mut backup = Backup::parse(&encode(&GUID::default(), &values)).unwrap();
        let release = plan(&mut backup, i, true, 0, None).unwrap();
        assert_eq!(release.target, 1);
        finish(&mut backup, &release);
        assert_eq!(backup.values[i], (None, Some(2)));
        assert!(plan(&mut backup, i, true, 2, None).is_none());
        let request = plan(&mut backup, i, true, 1, Some(0)).unwrap();
        let mut interrupted = Backup::parse(&backup.render().unwrap()).unwrap();
        assert_eq!(plan(&mut interrupted, i, true, 0, None).unwrap().target, 1);
        finish(&mut backup, &request);
        let mut restarted = Backup::parse(&backup.render().unwrap()).unwrap();
        assert!(plan(&mut restarted, i, true, 2, None).is_none());
        assert_eq!(restarted.values[i], (None, Some(2)));
    }

    #[test]
    fn saved_values_round_trip() {
        let scheme = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
        let mut values = vec![(Some(50), Some(50)); ROWS.len()];
        values[2] = (None, None);
        let text = encode(&scheme, &values);
        let backup = Backup::parse(&text).unwrap();
        assert_eq!(backup.guid, format!("{scheme:?}"));
        assert_eq!(backup.values, values);
        assert!(Backup::parse("garbage").is_none());
        assert_eq!(parse_guid(&format!("{scheme:?}")), Some(scheme));
        // The 2.5.4 positional form still reads. Its eight settings are all retired, so such a
        // journal holds nothing this version manages.
        let old = format!("{scheme:?}|50,50;50,50;-,-;50,50;50,50;50,50;50,50;50,50");
        let entry = Entry::parse(&old).unwrap();
        assert_eq!(entry.values.len(), 8);
        assert!(Backup::parse(&old).unwrap().values.iter().all(|(ac, dc)| ac.is_none() && dc.is_none()));
    }

    #[test]
    fn a_journal_keeps_retired_settings_until_they_are_restored() {
        let scheme = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
        let retired = RETIRED[12]; // maximum processor state
        let pcie = ROWS[0].setting;
        let text = format!(
            "{scheme:?}|{retired:?}=40,40;{pcie:?}=0,2;owned={{\"{retired:?}.Ac\":[40,null],\"{pcie:?}.Ac\":[1,null]}}"
        );
        let mut entry = Entry::parse(&text).unwrap();
        assert_eq!(retired_plan(&entry), vec![(retired, true, 40), (retired, false, 40)]);
        // The managed journal carries the device setting only.
        let backup = Backup::parse(&text).unwrap();
        assert_eq!(backup.values[0], (Some(0), Some(2)));
        assert!(backup.owned.contains_key(&owner_key(&ROWS[0], true)));
        let rendered = backup.render().unwrap();
        assert!(rendered.contains(&format!("{pcie:?}=0,2")));
        assert!(!rendered.contains(&format!("{retired:?}")));
        // After the restore the entry holds no processor setting and no ownership key for one.
        forget_retired(&mut entry);
        assert!(retired_plan(&entry).is_empty());
        assert!(entry.owned.contains_key(&format!("{pcie:?}.Ac")));
        assert!(!entry.owned.contains_key(&format!("{retired:?}.Ac")));
    }

    #[test]
    fn only_values_a_row_can_write_are_restored_without_ownership_data() {
        let wifi = ROWS.iter().find(|row| row.group == SUB_WIFI).unwrap();
        assert!(wifi.writes(3));
        assert!(!wifi.writes(0));
        let sleep = ROWS.iter().find(|row| row.group == SUB_SLEEP).unwrap();
        assert!(sleep.writes(0) && sleep.writes(14_400));
        assert!(!sleep.writes(3_600));
        let graphics = ROWS.iter().find(|row| row.group == SUB_INTEL_GRAPHICS).unwrap();
        assert!(graphics.writes(2) && !graphics.writes(3));
        let backup = Backup::default();
        assert!(backup.owns(wifi, true, 3));
        assert!(!backup.owns(wifi, true, 1));
    }

    #[test]
    fn a_retired_code_reads_as_the_profile_that_replaced_it() {
        assert_eq!(Profile::from_code(1), Some(Profile::Balanced));
        assert_eq!(Profile::from_code(2), Some(Profile::Balanced));
        assert_eq!(Profile::from_code(3), Some(Profile::Performance));
        assert_eq!(Profile::from_code(4), Some(Profile::Performance));
        assert_eq!(Profile::from_code(0), None);
        assert_eq!(Profile::from_code(5), None);
    }

    #[test]
    fn the_retired_restore_keeps_optional_originals_and_their_ownership() {
        let scheme = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
        let retired = RETIRED[12]; // maximum processor state
        let wifi = ROWS.iter().find(|row| row.group == SUB_WIFI).unwrap();
        let saver = ROWS.iter().find(|row| row.group == SUB_ENERGY_SAVER).unwrap();
        let (wifi_setting, saver_setting) = (wifi.setting, saver.setting);
        let text = format!(
            "{scheme:?}|{retired:?}=40,40;{wifi_setting:?}=-,0;{saver_setting:?}=-,0;owned={{\"{wifi_setting:?}.Dc\":[3,null],\"{saver_setting:?}.Dc\":[100,null]}}"
        );
        let mut entry = Entry::parse(&text).unwrap();
        forget_retired(&mut entry);
        // The rewrite the start-up restore performs keeps every device setting and its ownership.
        let backup = Backup::parse(&encode_entry(&entry)).unwrap();
        let wifi_index = ROWS.iter().position(|row| row.group == SUB_WIFI).unwrap();
        let saver_index = ROWS.iter().position(|row| row.group == SUB_ENERGY_SAVER).unwrap();
        assert_eq!(backup.values[wifi_index], (None, Some(0)));
        assert_eq!(backup.values[saver_index], (None, Some(0)));
        assert!(backup.owned.contains_key(&owner_key(wifi, false)));
        assert!(backup.owned.contains_key(&owner_key(saver, false)));
    }

    #[test]
    fn an_original_is_dropped_only_when_the_program_does_not_own_the_current_value() {
        let wifi = ROWS.iter().position(|row| row.group == SUB_WIFI).unwrap();
        let saver = ROWS.iter().position(|row| row.group == SUB_ENERGY_SAVER).unwrap();
        let mut values = vec![(None, None); ROWS.len()];
        values[wifi] = (None, Some(0));
        values[saver] = (None, Some(0));
        // A journal from before ownership was recorded decides by the value it finds.
        let mut backup = Backup::parse(&encode(&GUID::default(), &values)).unwrap();
        // 2 is not a value the Wi-Fi row writes, so the value is Windows' own: nothing to give back.
        assert!(plan(&mut backup, wifi, false, 2, None).is_none());
        assert_eq!(backup.values[wifi], (None, None));
        // 30 is one of the thresholds the row writes, so the original stays for uninstall.
        assert!(plan(&mut backup, saver, false, 30, None).is_some());
        assert_eq!(backup.values[saver], (None, Some(0)));
    }
}
