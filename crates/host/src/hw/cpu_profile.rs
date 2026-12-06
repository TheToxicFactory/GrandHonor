//! Power → Processor profile: Quiet, Balanced or Performance, chosen separately for the charger
//! and for battery. A profile is a set of documented processor settings of the active Windows
//! power scheme (energy preference per core class, boost, core parking, ramp thresholds),
//! written once to the scheme's plugged-in and on-battery values; Windows itself switches
//! between them when the charger changes, so nothing runs in the background.
//!
//! This is what HONOR PC Manager's "Performance" does on the Windows side (its own scheme
//! "Honor Performance"), minus the 100 % minimum processor state that keeps the CPU hot at
//! idle. Before the first change the scheme's own values are saved (`CpuProfileOriginal`) and
//! they come back when both sources are set to "Keep", or on uninstall.

use crate::settings;
use std::sync::Mutex;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::System::Power::{
    PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex, PowerSetActiveScheme,
    PowerWriteACValueIndex, PowerWriteDCValueIndex,
};
use windows_core::GUID;

const SUB_PROCESSOR: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// "Экономия": shown as Saver; the code keeps its old name and number.
    Quiet = 1,
    Balanced = 2,
    Performance = 3,
    Maximum = 4,
}

impl Profile {
    pub const ALL: [Profile; 4] = [Profile::Quiet, Profile::Balanced, Profile::Performance, Profile::Maximum];

    pub fn from_code(code: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|p| *p as u32 == code)
    }
}

const SUB_PCIE: GUID = GUID::from_u128(0x501a4d13_42af_4429_9fd1_a8218c268e20);
const SUB_USB: GUID = GUID::from_u128(0x2a737441_1930_4402_8d77_b2bebba308a3);
const SUB_WIFI: GUID = GUID::from_u128(0x19cbb8fa_5279_450e_9fac_8a3d5fedd0c1);
const SUB_INTEL_GRAPHICS: GUID = GUID::from_u128(0x44f3beca_a7c0_460e_9df2_bb8b99e0cba6);
const SUB_SLEEP: GUID = GUID::from_u128(0x238c9fa8_0aad_41ed_83f4_97be242c8f20);
const SUB_ENERGY_SAVER: GUID = GUID::from_u128(0xde830923_a562_41af_a086_e3a2c6bad2da);

/// One power-scheme setting and its value per profile: (plugged in, on battery).
struct Row {
    group: GUID,
    setting: GUID,
    quiet: (u32, u32),
    balanced: (u32, u32),
    performance: (u32, u32),
    maximum: (u32, u32),
}

const fn row(group: GUID, setting: u128, quiet: (u32, u32), balanced: (u32, u32), performance: (u32, u32), maximum: (u32, u32)) -> Row {
    Row { group, setting: GUID::from_u128(setting), quiet, balanced, performance, maximum }
}

/// The four presets use settings present in the active Windows scheme. A setting this
/// laptop's scheme lacks is skipped. Saver requests lower CPU clocks and core parking;
/// Balanced caps the clock on battery only; Performance follows HONOR's "Honor Performance"
/// scheme except the 100 % minimum state; Maximum also drops device power saving.
/// No firmware power limit is set here: HONOR's tables (DTT) stay in charge of watts.
const ROWS: [Row; 24] = [
    // Energy performance preference, 0 = fastest … 100 = most efficient, per core class.
    row(SUB_PROCESSOR, 0x36687f9e_e3a5_4dbf_b1dc_15eb381c6863, (85, 90), (50, 60), (20, 30), (0, 10)),
    row(SUB_PROCESSOR, 0x36687f9e_e3a5_4dbf_b1dc_15eb381c6864, (85, 90), (50, 60), (20, 30), (0, 10)),
    // Class 2 is in current Microsoft winnt.h (older windows-rs metadata omits it).
    row(SUB_PROCESSOR, 0x36687f9e_e3a5_4dbf_b1dc_15eb381c6865, (80, 90), (33, 50), (10, 30), (0, 10)),
    // Boost mode: 0 off, 2 enabled/aggressive depending on the processor interface.
    row(SUB_PROCESSOR, 0xbe337238_0d82_4146_a960_4f3749d470c7, (0, 0), (2, 0), (2, 2), (2, 2)),
    // Boost policy, % of the boost headroom used.
    row(SUB_PROCESSOR, 0x45bcc044_d885_43e2_8605_ee0ec6e96b59, (20, 10), (85, 40), (100, 85), (100, 100)),
    // Core parking: minimum unparked cores, %.
    row(SUB_PROCESSOR, 0x0cc5b647_c1df_4637_891a_dec35c318583, (10, 5), (75, 25), (100, 75), (100, 100)),
    // Load thresholds to raise and to lower performance, %.
    row(SUB_PROCESSOR, 0x06cadf0e_64ed_448a_8927_ce7bf90eb35d, (90, 90), (60, 90), (30, 45), (10, 20)),
    row(SUB_PROCESSOR, 0x12a0ab44_fe28_4fa9_b3bd_4b64f44960a6, (40, 40), (20, 30), (10, 15), (5, 10)),
    // Maximum processor frequency in MHz (0 = no limit) for the exposed classes.
    row(SUB_PROCESSOR, 0x75b0ae3f_bce0_45a7_8c89_c9611c25e100, (1400, 1200), (0, 2200), (0, 0), (0, 0)),
    row(SUB_PROCESSOR, 0x75b0ae3f_bce0_45a7_8c89_c9611c25e101, (1400, 1200), (0, 2200), (0, 0), (0, 0)),
    row(SUB_PROCESSOR, 0x75b0ae3f_bce0_45a7_8c89_c9611c25e102, (1400, 1200), (0, 2200), (0, 0), (0, 0)),
    // Maximum processor state, %: the software temperature policy's performance request.
    // It is not a watt limit; the physical effect depends on HWP and firmware. Saver also
    // requests a lower maximum. Historical watt/clock anecdotes are not calibration data.
    row(SUB_PROCESSOR, 0xbc5038f7_23e0_4960_96da_33abaf5935ec, (70, 50), (100, 100), (100, 100), (100, 100)),
    // Windows exposes separate maximum states for processor efficiency classes 1 and 2.
    // Capping only the unsuffixed setting leaves the others at their previous maximum.
    row(SUB_PROCESSOR, 0xbc5038f7_23e0_4960_96da_33abaf5935ed, (70, 50), (100, 100), (100, 100), (100, 100)),
    row(SUB_PROCESSOR, 0xbc5038f7_23e0_4960_96da_33abaf5935ee, (70, 50), (100, 100), (100, 100), (100, 100)),
    // A previous OEM/custom plan may have a 100% minimum. Permit idle downscaling for
    // every exposed class, including Maximum; load/boost policy remains independent.
    row(SUB_PROCESSOR, 0x893dee8e_2bef_41e0_89c6_b55d0929964c, (5, 5), (5, 5), (5, 5), (5, 5)),
    row(SUB_PROCESSOR, 0x893dee8e_2bef_41e0_89c6_b55d0929964d, (5, 5), (5, 5), (5, 5), (5, 5)),
    row(SUB_PROCESSOR, 0x893dee8e_2bef_41e0_89c6_b55d0929964e, (5, 5), (5, 5), (5, 5), (5, 5)),
    // Cooling policy: 0 passive (slow the processor first), 1 active (fans first).
    row(SUB_PROCESSOR, 0x94d3a615_a899_4ac5_ae2b_e4d8f634367f, (0, 0), (1, 0), (1, 1), (1, 1)),
    // PCI Express link power management: 0 off, 1 moderate, 2 maximum saving.
    row(SUB_PCIE, 0xee12f906_d277_404b_b6da_e5fa1a576df5, (2, 2), (1, 2), (1, 1), (0, 0)),
    // USB selective suspend: 1 on, 0 off.
    row(SUB_USB, 0x48e6b7a6_50f5_4782_a5d4_53bb8f07e226, (1, 1), (1, 1), (1, 1), (0, 0)),
    // Wi-Fi power saving: 0 maximum performance … 3 maximum saving.
    row(SUB_WIFI, 0x12bbebe6_58d6_4636_95bb_3217ef867c1a, (3, 3), (0, 2), (0, 1), (0, 0)),
    // Intel graphics power plan: 0 maximum battery life, 1 balanced, 2 maximum performance.
    row(SUB_INTEL_GRAPHICS, 0x3619c3f2_afb2_4afc_b0e9_e7fef372de36, (0, 0), (1, 1), (2, 1), (2, 2)),
    // Energy saver turns on at this battery percentage (100 = always on battery).
    row(SUB_ENERGY_SAVER, 0xe69653ca_cf7f_4f05_aa73_cb833fa90ad4, (100, 100), (20, 20), (20, 20), (20, 20)),
    // Hibernate after this long asleep, seconds (0 = never): on battery only, so a laptop left
    // closed over the weekend does not run flat in Modern Standby.
    row(SUB_SLEEP, 0x9d7815a6_7ee4_497e_8888_515a05f02364, (0, 7_200), (0, 10_800), (0, 14_400), (0, 0)),
];

// A transaction covers capture/persistence of originals, every write, readback and rollback.
// Thermal and profile changes use the same gate; no settings snapshot can be overwritten by
// an interleaved writer. The thermal limit belongs to the transaction, not a global atomic.
static WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn set_thermal_limit_on_scheme(percent: u32, ac: bool, profile: Profile, scheme: GUID) -> bool {
    let profiles = if ac { [Some(Some(profile)), None] } else { [None, Some(Some(profile))] };
    apply_to_scheme(profiles, Some(ActiveScheme(scheme)), percent, true)
}

pub fn apply_profile_on_scheme(percent: u32, ac: bool, profile: Profile, scheme: GUID) -> bool {
    let profiles = if ac { [Some(Some(profile)), None] } else { [None, Some(Some(profile))] };
    apply_to_scheme(profiles, Some(ActiveScheme(scheme)), percent, false)
}

const MAX_STATE: GUID = GUID::from_u128(0xbc5038f7_23e0_4960_96da_33abaf5935ec);
const MAX_STATE_1: GUID = GUID::from_u128(0xbc5038f7_23e0_4960_96da_33abaf5935ed);
const MAX_STATE_2: GUID = GUID::from_u128(0xbc5038f7_23e0_4960_96da_33abaf5935ee);
const MIN_STATE: GUID = GUID::from_u128(0x893dee8e_2bef_41e0_89c6_b55d0929964c);
const MIN_STATE_1: GUID = GUID::from_u128(0x893dee8e_2bef_41e0_89c6_b55d0929964d);
const MIN_STATE_2: GUID = GUID::from_u128(0x893dee8e_2bef_41e0_89c6_b55d0929964e);
const BOOST_MODE: GUID = GUID::from_u128(0xbe337238_0d82_4146_a960_4f3749d470c7);

#[cfg_attr(not(test), allow(dead_code))]
fn is_clock_cap(setting: &GUID) -> bool {
    (setting.to_u128() >> 8) == 0x75b0ae3f_bce0_45a7_8c89_c9611c25e1
}

impl Row {
    fn value(&self, profile: Profile, ac: bool) -> u32 {
        self.value_with_limit(profile, ac, 0)
    }

    fn value_with_limit(&self, profile: Profile, ac: bool, limit: u32) -> u32 {
        let preset = self.preset(profile, ac);
        if limit == 0 {
            return preset;
        }
        // The soft temperature policy disables boost while reducing maximum state.
        // Firmware remains responsible for safety; this requests no calibrated watt limit.
        if self.setting == BOOST_MODE {
            return 0;
        }
        if !matches!(self.setting, MAX_STATE | MAX_STATE_1 | MAX_STATE_2) {
            return preset;
        }
        if preset == 0 { limit } else { preset.min(limit) }
    }

    fn preset(&self, profile: Profile, ac: bool) -> u32 {
        let pair = match profile {
            Profile::Quiet => self.quiet,
            Profile::Balanced => self.balanced,
            Profile::Performance => self.performance,
            Profile::Maximum => self.maximum,
        };
        if ac { pair.0 } else { pair.1 }
    }
}

/// The subgroup a setting lives in (the saved values are keyed by setting alone).
fn group_of(setting: &GUID) -> GUID {
    ROWS.iter().find(|row| row.setting == *setting).map_or(SUB_PROCESSOR, |row| row.group)
}
fn source_key(ac: bool) -> &'static str {
    if ac { "Ac" } else { "Dc" }
}

pub fn chosen(ac: bool) -> Option<Profile> {
    settings::cpu_profile(source_key(ac)).and_then(Profile::from_code)
}

/// A power scheme by GUID: the active one, or a saved one.
struct ActiveScheme(GUID);

/// Parses the `{:?}` form of a GUID ("381B4222-F694-41F0-9685-FF5BB260DF2E").
pub(super) fn parse_guid(text: &str) -> Option<GUID> {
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
        // Inactive schemes need no activation; never switch the user's scheme to restore it.
        Self::get().is_some_and(|active| active.0 != self.0 || unsafe { PowerSetActiveScheme(None, Some(&self.0)) }.is_ok())
    }
}

/// Saved scheme values: "scheme-guid|setting-guid=ac,dc;…", keyed by setting so a later
/// version that adds or reorders `ROWS` still reads them. A setting the scheme does not have
/// (an older CPU without LP E-cores) is kept as "-,-"; one missing from the text is left alone.
/// The 2.5.4 form without setting GUIDs ("ac,dc;…" in `ROWS` order) is still read.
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

fn decode(text: &str) -> Option<(String, Vec<(Option<u32>, Option<u32>)>)> {
    let (scheme, list) = text.split_once('|')?;
    parse_guid(scheme)?;
    let value = |p: &str| if p == "-" { Some(None) } else { p.parse().ok().map(Some) };
    let pair = |p: &str| -> Option<(Option<u32>, Option<u32>)> {
        let (a, d) = p.split_once(',')?;
        Some((value(a)?, value(d)?))
    };
    let items: Vec<&str> = list.split(';').collect();
    let values = if items.iter().all(|i| i.contains('=')) {
        let keyed: Vec<(GUID, (Option<u32>, Option<u32>))> = items.iter().map(|item| {
            let (g, v) = item.split_once('=')?;
            let guid = parse_guid(g)?;
            ROWS.iter().any(|row| row.setting == guid).then_some((guid, pair(v)?))
        }).collect::<Option<_>>()?;
        if keyed.iter().enumerate().any(|(i, (g, _))| keyed[..i].iter().any(|(other, _)| g == other)) { return None; }
        ROWS.iter().map(|row| keyed.iter().find(|(g, _)| *g == row.setting).map_or((None, None), |(_, v)| *v)).collect()
    } else if items.len() == ORDER_254.len() {
        // 2.5.4 wrote the values by position in its own row order, fixed here so a later
        // change of `ROWS` cannot shift them.
        let old: Vec<(GUID, (Option<u32>, Option<u32>))> = ORDER_254.iter().zip(&items).map(|(g, i)| Some((*g, pair(i)?))).collect::<Option<_>>()?;
        ROWS.iter().map(|row| old.iter().find(|(g, _)| *g == row.setting).map_or((None, None), |(_, v)| *v)).collect()
    } else {
        return None;
    };
    Some((scheme.to_string(), values))
}

/// Every scheme the profiles have written into keeps its own entry, so switching schemes
/// never loses the values of the one written before. Entries are joined with '/'.
type Saved = Vec<(String, Vec<(Option<u32>, Option<u32>)>)>;

fn load_saved() -> Result<Saved, String> {
    let stored = settings::store::get_checked("CpuProfileOriginal")?;
    match stored {
        None => Ok(Vec::new()),
        Some(settings::StoredValue::Text(text)) if text.len() <= 1024 * 1024 => {
            if text.is_empty() { return Ok(Vec::new()); }
            text.split('/').map(|entry| decode(entry).ok_or_else(|| "CPU original journal is unreadable; records were preserved".to_owned())).collect()
        }
        _ => Err("CPU original journal is unreadable; records were preserved".into()),
    }
}

fn store_saved(saved: &Saved) -> bool {
    if saved.is_empty() {
        return settings::set_cpu_profile_original(None);
    }
    let text: Vec<String> = saved
        .iter()
        .filter_map(|(guid, values)| parse_guid(guid).map(|g| encode(&g, values)))
        .collect();
    settings::set_cpu_profile_original(Some(&text.join("/")))
}

use super::cpu_ownership::{Entry as OwnedEntry, Key as OwnedKey, Owned, Restore};

static RECOVERY_ERROR: Mutex<Option<String>> = Mutex::new(None);
static LEGACY_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn recovery_status() -> Option<String> { RECOVERY_ERROR.lock().unwrap_or_else(|e| e.into_inner()).clone() }
pub fn legacy_recovery_pending() -> bool {
    LEGACY_PENDING.load(std::sync::atomic::Ordering::Acquire) || super::cpu_limit::legacy_recovery_pending()
}

fn update_legacy_status(saved: &Saved, owned: &Owned) {
    let pending = saved.iter().any(|(scheme, values)| {
        parse_guid(scheme).is_some_and(|guid| ROWS.iter().zip(values).any(|(row, (ac, dc))| {
            [(true, ac), (false, dc)].into_iter().any(|(source, value)| {
                value.is_some() && owned.get(&owned_key(&guid, &row.setting, source)).is_none()
            })
        }))
    });
    LEGACY_PENDING.store(pending, std::sync::atomic::Ordering::Release);
    let mut messages: Vec<String> = recovery_status().unwrap_or_default().split("; ")
        .filter(|s| !s.is_empty() && !s.starts_with("Legacy CPU originals")).map(str::to_owned).collect();
    if pending { messages.push("Legacy CPU originals have no last-written ownership; current values were preserved".into()); }
    report_recovery((!messages.is_empty()).then(|| messages.join("; ")));
}

/// A metadata-only startup scan makes unresolved legacy recovery visible in the normal
/// host, including Keep settings and inactive plans. It never writes a Windows power value.
pub fn scan_legacy_recovery() {
    let _writes = WRITES.lock().unwrap_or_else(|e| e.into_inner());
    match (load_saved(), load_owned()) {
        (Ok(saved), Ok(owned)) => update_legacy_status(&saved, &owned),
        (Err(err), _) | (_, Err(err)) => report_recovery(Some(err)),
    }
    let _ = super::cpu_limit::restore_original();
}
fn report_recovery(error: Option<String>) {
    let mut slot = RECOVERY_ERROR.lock().unwrap_or_else(|e| e.into_inner());
    if *slot != error {
        if let Some(err) = &error { crate::log::error(err); }
        *slot = error;
        crate::panel_host::invalidate_state();
    }
}
fn owned_key(scheme: &GUID, setting: &GUID, ac: bool) -> OwnedKey {
    OwnedKey { scheme: format!("{scheme:?}"), setting: format!("{setting:?}"), ac }
}
fn load_owned() -> Result<Owned, String> {
    let stored = settings::store::get_checked("CpuProfileOwnedV1")?;
    let Some(value) = stored else { return Ok(Owned::default()) };
    let settings::StoredValue::Text(text) = value else { return Err("CPU ownership journal is unreadable".into()) };
    if text.len() > 1024 * 1024 { return Err("CPU ownership journal is too large".into()); }
    let owned: Owned = serde_json::from_str(&text).map_err(|_| "CPU ownership journal is unreadable")?;
    if owned.version != 1 || owned.entries.len() > 4096 { return Err("CPU ownership journal version or size is invalid".into()); }
    let mut keys = std::collections::BTreeSet::new();
    for entry in &owned.entries {
        if parse_guid(&entry.key.scheme).is_none()
            || !parse_guid(&entry.key.setting).is_some_and(|id| ROWS.iter().any(|row| row.setting == id))
            || !keys.insert((&entry.key.scheme, &entry.key.setting, entry.key.ac))
        { return Err("CPU ownership journal contains an invalid or duplicate setting".into()); }
    }
    Ok(owned)
}
fn store_owned(owned: &Owned) -> bool {
    let value = if owned.entries.is_empty() { None } else {
        let Ok(text) = serde_json::to_string(owned) else { return false };
        Some(settings::StoredValue::Text(text))
    };
    settings::store::set("CpuProfileOwnedV1", value)
}

fn has_original(saved: &Saved, key: &OwnedKey) -> bool {
    let Some(index) = parse_guid(&key.setting).and_then(|id| ROWS.iter().position(|row| row.setting == id)) else { return false };
    saved.iter().find(|(scheme, _)| scheme == &key.scheme).and_then(|(_, values)| values.get(index))
        .is_some_and(|(ac, dc)| if key.ac { ac.is_some() } else { dc.is_some() })
}

/// Explicit migration only: preserve current Windows settings and archive old records which
/// cannot prove ownership. The caller must present this as a separate confirmed user action.
/// Active, prepared and released records in CpuProfileOwnedV1 are never removed here.
pub fn acknowledge_legacy_recovery() -> Result<(), String> {
    super::power::with_power_scheme_write(|| {
        let _writes = WRITES.lock().unwrap_or_else(|e| e.into_inner());
        let mut saved = load_saved()?;
        let owned = load_owned()?;
        let mut legacy = Vec::new();
        for (scheme, values) in &mut saved {
            let guid = parse_guid(scheme).ok_or("Invalid legacy CPU scheme")?;
            for (row, (ac, dc)) in ROWS.iter().zip(values.iter_mut()) {
                for (on_ac, original) in [(true, ac), (false, dc)] {
                    let Some(value) = *original else { continue };
                    let key = owned_key(&guid, &row.setting, on_ac);
                    if owned.get(&key).is_none() {
                        legacy.push(serde_json::json!({"scheme": scheme, "setting": key.setting, "ac": on_ac, "original": value}));
                        *original = None;
                    }
                }
            }
        }
        let caps: Vec<_> = ["CpuCapOriginalAc", "CpuCapOriginalDc"].into_iter().filter_map(|name| {
            settings::store::get(name).map(|value| (name, value))
        }).collect();
        if legacy.is_empty() && caps.is_empty() { return Err("No legacy CPU recovery records need acknowledgement".into()); }
        let caps_json: Vec<_> = caps.iter().map(|(name, value)| {
            let value = match value { settings::StoredValue::Dword(n) => serde_json::json!(n), settings::StoredValue::Text(s) => serde_json::json!(s) };
            serde_json::json!({"name": name, "value": value})
        }).collect();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_millis();
        // This sibling folder survives an uninstall which deletes GrandHonor's settings.
        let backup = crate::known_dirs::roaming_app_data().join("GrandHonor Recovery").join(format!("legacy-cpu-{stamp}-{}.json", std::process::id()));
        let bytes = serde_json::to_vec_pretty(&serde_json::json!({
            "format": "GrandHonor legacy CPU recovery", "version": 1,
            "decision": "keep current settings; discard only unowned legacy recovery",
            "cpu_originals": legacy, "old_cap_originals": caps_json,
        })).map_err(|e| e.to_string())?;
        crate::safe_fs::write_atomic(&backup, &bytes)?;
        crate::log::info(&format!("Legacy recovery diagnostic copy: {}", backup.display()));
        saved.retain(|(_, values)| values.iter().any(|(a, d)| a.is_some() || d.is_some()));
        if !store_saved(&saved) { return Err("Diagnostic copy saved, but legacy CPU records could not be cleared".into()); }
        for (name, _) in caps {
            if !settings::store::set(name, None) { return Err(format!("Diagnostic copy saved, but {name} could not be cleared")); }
        }
        update_legacy_status(&saved, &owned);
        let _ = super::cpu_limit::restore_original();
        crate::panel_host::invalidate_state();
        Ok(())
    })
}

/// Restore only confirmed/prepared values this version owns. Old backups without ownership
/// remain available but cannot justify overwriting a value that may have been edited outside.
fn restore_all() -> bool {
    let _writes = WRITES.lock().unwrap_or_else(|e| e.into_inner());
    let mut saved = match load_saved() { Ok(saved) => saved, Err(err) => { report_recovery(Some(err)); return false; } };
    let mut owned = match load_owned() {
        Ok(owned) => owned,
        Err(err) => { report_recovery(Some(err)); return false; }
    };
    let mut errors = Vec::new();
    let mut legacy_pending = false;
    for (guid, values) in &mut saved {
        let Some(scheme) = ActiveScheme::open(guid) else { errors.push("Saved CPU power scheme is unavailable"); continue };
        for (row, (ac, dc)) in ROWS.iter().zip(values.iter_mut()) {
            for (on_ac, original) in [(true, ac), (false, dc)] {
                let Some(value) = *original else { continue };
                let key = owned_key(&scheme.0, &row.setting, on_ac);
                let Some(current) = scheme.read(&row.setting, on_ac) else { errors.push("Saved CPU setting is unavailable"); continue };
                match owned.restoration(&key, current, value) {
                    Restore::Write => {
                        if !write_and_verify(&scheme, &row.setting, on_ac, value) || !scheme.commit() {
                            errors.push("A CPU original could not be restored"); continue;
                        }
                    }
                    Restore::AlreadyOriginal | Restore::Foreign => {},
                    Restore::LegacyUnknown => { legacy_pending = true; errors.push("Legacy CPU originals have no last-written ownership; current values were preserved"); continue; }
                }
                owned.release(&key, value);
                *original = None;
            }
        }
    }
    saved.retain(|(_, values)| values.iter().any(|(a, d)| a.is_some() || d.is_some()));
    if owned.entries.iter().any(|entry| !entry.released && !has_original(&saved, &entry.key)) {
        errors.push("CPU ownership has no matching original; recovery state was retained");
    }
    // A durable release marker covers the gap between the two independent setting writes.
    // If originals cannot be cleared, the next run still recognizes a resolved foreign edit.
    let committed = owned.finish_release(store_owned, || store_saved(&saved), |key| has_original(&saved, key));
    LEGACY_PENDING.store(legacy_pending, std::sync::atomic::Ordering::Release);
    if !committed { errors.push("Could not save CPU recovery state"); }
    errors.sort_unstable(); errors.dedup();
    report_recovery((!errors.is_empty()).then(|| errors.join("; ")));
    committed && saved.is_empty() && owned.entries.is_empty()
}

fn write_and_verify(scheme: &ActiveScheme, setting: &GUID, ac: bool, value: u32) -> bool {
    if scheme.read(setting, ac) == Some(value) {
        return true;
    }
    scheme.write(setting, ac, value) && scheme.read(setting, ac) == Some(value)
}

/// Writes the chosen profiles into the active scheme, or puts the scheme's own values back
/// when neither source has one. Used until the user first chooses a linked profile.
pub fn apply() -> bool {
    let (ac, dc) = (chosen(true), chosen(false));
    if ac.is_none() && dc.is_none() {
        return restore_all();
    }
    apply_to_scheme([Some(ac), Some(dc)], None, 0, false)
}

pub fn active_scheme_id() -> Option<GUID> {
    ActiveScheme::get().map(|scheme| scheme.0)
}

/// Current Windows setting values, not inferred watts or a claim that HWP/firmware obeys
/// every policy. A missing class/setting stays unavailable instead of becoming zero.
pub fn policy_readback(ac: bool) -> Vec<(String, String)> {
    use grandhonor_core::locale::t;
    let _writes = WRITES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(scheme) = ActiveScheme::get() else {
        return vec![(t("Схема питания Windows", "Windows power scheme", "Windows 电源计划").into(),
            t("Недоступна", "Unavailable", "不可用").into())];
    };
    let mut rows = vec![(t("Схема питания Windows", "Windows power scheme", "Windows 电源计划").into(), format!("{:?}", scheme.0))];
    for (name, settings, unit) in [
        (t("Максимальное состояние CPU", "Maximum CPU state", "CPU 最大状态"), &[MAX_STATE, MAX_STATE_1, MAX_STATE_2][..], "%"),
        (t("Минимальное состояние CPU", "Minimum CPU state", "CPU 最小状态"), &[MIN_STATE, MIN_STATE_1, MIN_STATE_2][..], "%"),
        (t("Предпочтение энергии CPU (меньше — быстрее)", "CPU energy preference (lower is faster)", "CPU 能效偏好（越低越快）"),
            &ROWS[..3].iter().map(|row| row.setting).collect::<Vec<_>>(), "%"),
        (t("Ограничение частоты CPU в Windows", "Windows CPU frequency limit", "Windows CPU 频率限制"),
            &ROWS.iter().filter(|row| is_clock_cap(&row.setting)).map(|row| row.setting).collect::<Vec<_>>(), " MHz"),
    ] {
        let value = settings.iter().enumerate().map(|(class, setting)| {
            let value = scheme.read(setting, ac).map_or_else(|| "—".to_string(), |v| format!("{v}{unit}"));
            format!("{} {class}: {value}", t("класс", "class", "类"))
        }).collect::<Vec<_>>().join(" · ");
        rows.push((name.into(), value));
    }
    let boost = scheme.read(&BOOST_MODE, ac).map_or_else(|| "—".into(), |mode| {
        if mode == 0 { t("Выключен", "Disabled", "禁用").into() }
        else { format!("{} ({mode})", t("Разрешён политикой Windows", "Allowed by Windows policy", "Windows 策略允许")) }
    });
    rows.push(("CPU boost".into(), boost));
    rows.push((t("Значение частоты 0", "Frequency value 0", "频率值 0").into(),
        t("Нет ограничения этой настройкой. HWP и прошивка могут не использовать ограничение MHz.",
            "This setting imposes no frequency cap. HWP and firmware may ignore the MHz setting.",
            "此设置不限制频率。HWP 和固件可能忽略 MHz 设置。").into()));
    rows
}

fn apply_to_scheme(profiles: [Option<Option<Profile>>; 2], scheme: Option<ActiveScheme>, limit: u32, thermal_only: bool) -> bool {
    let _writes = WRITES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(scheme) = scheme.or_else(ActiveScheme::get) else { return false };
    let mut owned = match load_owned() {
        Ok(owned) => owned,
        Err(err) => { report_recovery(Some(err)); return false; }
    };
    let mut saved = match load_saved() { Ok(saved) => saved, Err(err) => { report_recovery(Some(err)); return false; } };
    let key = format!("{:?}", scheme.guid());
    let originals = match saved.iter_mut().find(|(g, _)| *g == key) {
        // Settings added by a newer version have no saved original yet: read them now.
        Some((_, values)) => {
            for (row, slot) in ROWS.iter().zip(values.iter_mut()) {
                if slot.0.is_none() && slot.1.is_none() {
                    *slot = (scheme.read(&row.setting, true), scheme.read(&row.setting, false));
                    for (ac, value) in [(true, slot.0), (false, slot.1)] {
                        if let Some(value) = value { owned.release(&owned_key(&scheme.0, &row.setting, ac), value); }
                    }
                }
                // Starting new ownership after Keep, or upgrading legacy backups: capture
                // the current value, never assume that the old backup is still ours.
                if !thermal_only {
                    for (i, original) in [&mut slot.0, &mut slot.1].into_iter().enumerate() {
                        if profiles[i].is_some_and(|p| p.is_some())
                            && owned.get(&owned_key(&scheme.0, &row.setting, i == 0)).is_none_or(|entry| entry.released)
                        { *original = scheme.read(&row.setting, i == 0); }
                    }
                }
            }
            values.clone()
        }
        None => {
            let values: Vec<_> = ROWS.iter().map(|r| (scheme.read(&r.setting, true), scheme.read(&r.setting, false))).collect();
            if values.iter().all(|(a, d)| a.is_none() && d.is_none()) {
                return false;
            }
            // Both sources are captured, but untouched values are explicitly unowned.
            // They are new snapshots, not legacy records requiring user acknowledgement.
            for (row, (ac, dc)) in ROWS.iter().zip(&values) {
                for (source, value) in [(true, ac), (false, dc)] {
                    if let Some(value) = value { owned.release(&owned_key(&scheme.0, &row.setting, source), *value); }
                }
            }
            saved.push((key, values.clone()));
            values
        }
    };
    // Persist the originals before any writes, including when converting positional backups.
    if !store_saved(&saved) {
        return false;
    }
    struct Write { key: OwnedKey, setting: GUID, ac: bool, before: u32, target: u32, prior: Option<OwnedEntry>, restoring: bool }
    let mut changed = Vec::<Write>::new();
    let mut ok = [false; 2];
    let mut foreign_thermal = false;
    for (row, (orig_ac, orig_dc)) in ROWS.iter().zip(&originals) {
        if thermal_only && !matches!(row.setting, MAX_STATE | MAX_STATE_1 | MAX_STATE_2 | BOOST_MODE) { continue; }
        for (index, original) in [orig_ac, orig_dc].into_iter().enumerate() {
            let (Some(profile), Some(original)) = (profiles[index], original) else { continue };
            let ac = index == 0;
            let value = profile.map_or(*original, |p| row.value_with_limit(p, ac, limit));
            let Some(before) = scheme.read(&row.setting, ac) else { return false };
            let key = owned_key(&scheme.0, &row.setting, ac);
            let prior = owned.get(&key).cloned();
            ok[index] = true;
            if thermal_only && !prior.as_ref().is_some_and(|entry| entry.owns(before))
                && !profile.is_some_and(|p| row.value(p, ac) == before)
            {
                foreign_thermal = true;
                continue;
            }
            if profile.is_none() {
                match owned.restoration(&key, before, value) {
                    Restore::Foreign | Restore::AlreadyOriginal => { owned.release(&key, before); continue; }
                    Restore::LegacyUnknown => {
                        LEGACY_PENDING.store(true, std::sync::atomic::Ordering::Release);
                        report_recovery(Some("Legacy CPU originals have no last-written ownership; current values were preserved".into()));
                        return false;
                    }
                    Restore::Write => {},
                }
            }
            if before != value {
                // Prepare the entire batch before any writes. After a crash either this
                // target or an actually owned predecessor may be restored, never a foreign value.
                owned.prepare(key.clone(), before, value);
                changed.push(Write { key, setting: row.setting, ac, before, target: value, prior, restoring: profile.is_none() });
            } else if owned.get(&key).is_some_and(|entry| entry.applied == before) {
                // A previous final journal commit failed, but current readback confirms it.
                owned.confirm(&key);
            } else if !thermal_only && profile.is_some() && owned.get(&key).is_none() {
                // This new snapshot did not need a hardware write. It must not later be
                // mistaken for a legacy backup with missing ownership metadata.
                owned.release(&key, before);
            }
        }
    }
    let supported = profiles.into_iter().enumerate().all(|(i, p)| p.is_none() || ok[i]);
    if !supported || foreign_thermal && limit != 0 || !store_owned(&owned) { return false; }
    let mut failed = false;
    for write in &changed {
        if !write_and_verify(&scheme, &write.setting, write.ac, write.target) { failed = true; break; }
    }
    if !failed && (changed.is_empty() || scheme.commit()) {
        for write in &changed {
            if write.restoring { owned.release(&write.key, write.target); } else { owned.confirm(&write.key); }
        }
        if store_owned(&owned) { report_recovery(None); update_legacy_status(&saved, &owned); return !foreign_thermal; }
        // Prepared ownership on disk still covers the applied state, but it is not a
        // confirmed success to callers until its final commit can be completed.
        report_recovery(Some("Could not confirm CPU ownership on disk".into()));
        return false;
    }
    for write in &changed {
        let current = scheme.read(&write.setting, write.ac);
        if current == Some(write.before)
            || current == Some(write.target) && write_and_verify(&scheme, &write.setting, write.ac, write.before)
        {
            owned.set(&write.key, write.prior.clone());
        } else if current.is_some_and(|value| value != write.target) {
            // Another writer won the race: preserve it instead of rolling it back.
            owned.release(&write.key, current.unwrap());
        } else {
            crate::log::error(&format!("Could not roll back processor setting {:?}", write.setting));
        }
    }
    if !changed.is_empty() && !scheme.commit() {
        crate::log::error("Could not reactivate the power scheme after processor profile rollback");
    }
    let _ = store_owned(&owned);
    false
}

/// Uninstall: put each scheme's own values back. Keep failed entries so it can be retried.
pub fn restore_original() -> bool {
    let restored = restore_all();
    if !restored { crate::log::error("Could not restore all original processor settings"); }
    restored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_values_round_trip() {
        let scheme = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
        let mut values = vec![(Some(50), Some(50)); ROWS.len()];
        values[2] = (None, None);
        let text = encode(&scheme, &values);
        let (guid, back) = decode(&text).unwrap();
        assert_eq!(guid, format!("{scheme:?}"));
        assert_eq!(back, values);
        assert!(decode("garbage").is_none());
        assert_eq!(parse_guid(&format!("{scheme:?}")), Some(scheme));
        // The 2.5.4 positional form still reads.
        // Its eight settings come back in place; settings added since then stay unknown.
        let old = format!("{scheme:?}|50,50;50,50;-,-;50,50;50,50;50,50;50,50;50,50");
        let expected: Vec<_> = ROWS
            .iter()
            .map(|row| match ORDER_254.iter().position(|g| *g == row.setting) {
                Some(2) | None => (None, None),
                Some(_) => (Some(50), Some(50)),
            })
            .collect();
        assert_eq!(decode(&old).unwrap().1, expected);
    }

    #[test]
    fn balanced_matches_windows_and_performance_is_faster() {
        // Percent settings stay within 0–100 (the clock caps are MHz).
        for row in ROWS.iter().filter(|r| !is_clock_cap(&r.setting) && r.group != SUB_SLEEP) {
            for ac in [true, false] {
                assert!(Profile::ALL.iter().all(|p| row.value(*p, ac) <= 100));
            }
        }
        // Energy preference: lower is faster.
        assert!(ROWS[0].value(Profile::Performance, true) < ROWS[0].value(Profile::Balanced, true));
        assert!(ROWS[0].value(Profile::Quiet, true) > ROWS[0].value(Profile::Balanced, true));
        // Quiet turns boost off.
        assert_eq!(ROWS[3].value(Profile::Quiet, false), 0);
    }

    #[test]
    fn saver_and_thermal_limits_cover_all_three_documented_efficiency_classes() {
        let row = |setting| ROWS.iter().find(|row| row.setting == setting).unwrap();
        for setting in [MAX_STATE, MAX_STATE_1, MAX_STATE_2] {
            assert_eq!(row(setting).value(Profile::Quiet, true), 70);
            assert_eq!(row(setting).value(Profile::Quiet, false), 50);
            assert_eq!(row(setting).value_with_limit(Profile::Quiet, false, 40), 40);
            assert_eq!(row(setting).value_with_limit(Profile::Quiet, false, 90), 50);
            assert_eq!(row(setting).value(Profile::Maximum, true), 100);
        }
        for setting in [MIN_STATE, MIN_STATE_1, MIN_STATE_2] {
            assert!(Profile::ALL.into_iter().all(|profile| row(setting).value(profile, true) < 30));
        }
        assert_ne!(row(BOOST_MODE).value(Profile::Maximum, true), 0);
    }
}
