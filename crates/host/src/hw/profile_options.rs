//! Per-source overrides for the two power profiles. An absent override leaves Windows as it is.
use super::power::Profile;
use grandhonor_core::locale::t;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Hdr,
    Refresh,
    Brightness,
    Timeout,
    Keyboard,
    Wifi,
    Bluetooth,
    Graphics,
    SaverThreshold,
    Hibernate,
}

impl Field {
    pub const ALL: [Self; 10] = [
        Self::Hdr,
        Self::Refresh,
        Self::Brightness,
        Self::Timeout,
        Self::Keyboard,
        Self::Wifi,
        Self::Bluetooth,
        Self::Graphics,
        Self::SaverThreshold,
        Self::Hibernate,
    ];

    pub fn available(self, ac: bool) -> bool {
        !ac || self != Self::SaverThreshold
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Hdr => "Hdr",
            Self::Refresh => "Refresh",
            Self::Brightness => "Brightness",
            Self::Timeout => "Timeout",
            Self::Keyboard => "Keyboard",
            Self::Wifi => "Wifi",
            Self::Bluetooth => "Bluetooth",
            Self::Graphics => "Graphics",
            Self::SaverThreshold => "SaverThreshold",
            Self::Hibernate => "Hibernate",
        }
    }

    /// The field a saved key names; `None` for a field that no longer exists (the processor ones).
    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.name() == name)
    }

    pub fn key(self, ac: bool, profile: Profile) -> String {
        format!(
            "Profile.{}.{}.{}",
            if ac { "Ac" } else { "Dc" },
            profile as u32,
            self.name()
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hdr => "HDR",
            Self::Refresh => t("Частота экрана", "Refresh rate", "刷新率"),
            Self::Brightness => t("Предел яркости", "Brightness limit", "亮度上限"),
            Self::Timeout => t(
                "Выключать экран не позже",
                "Turn screen off within",
                "最迟关闭屏幕时间",
            ),
            Self::Keyboard => t("Подсветка клавиатуры", "Keyboard light", "键盘背光"),
            Self::Wifi => t("Адаптер Wi-Fi", "Wi-Fi adapter", "Wi-Fi 适配器"),
            Self::Bluetooth => t("Bluetooth без подключений", "Idle Bluetooth", "空闲蓝牙"),
            Self::Graphics => t(
                "Питание графики Intel",
                "Intel graphics power",
                "英特尔显卡电源",
            ),
            Self::SaverThreshold => t(
                "Порог энергосбережения Windows",
                "Windows energy saver threshold",
                "Windows 节能阈值",
            ),
            Self::Hibernate => t(
                "Переход из сна в гибернацию",
                "Hibernate after sleep",
                "睡眠后休眠",
            ),
        }
    }

    pub fn values(self) -> &'static [u32] {
        match self {
            Self::Hdr | Self::Refresh => &[0, 1, 2, 3],
            Self::Brightness => &[0, 1, 30, 50, 70],
            Self::Timeout => &[0, 1, 60, 120, 300, 600],
            Self::Graphics => &[0, 1, 2, 3, 4],
            Self::SaverThreshold => &[0, 1, 20, 30, 100],
            Self::Hibernate => &[0, 1, 2, 7200, 10800, 14400],
            _ => &[0, 1, 2],
        }
    }

    pub fn choice(self, value: u32) -> &'static str {
        match (self, value) {
            (_, 0) => t("По умолчанию", "Default", "默认"),
            (_, 1) => t("Без изменений", "Keep current", "保持原样"),
            (Self::Hdr, 3) => t("Вкл.", "On", "开启"),
            (Self::Refresh, 2) => t("60 Гц", "60 Hz", "60 Hz"),
            (Self::Refresh, 3) => t("Наибольшая", "Highest", "最高"),
            (Self::Brightness, 30) => "30%",
            (Self::Brightness, 50) => "50%",
            (Self::Brightness, 70) => "70%",
            (Self::Timeout, 60) => t("1 мин", "1 min", "1 分钟"),
            (Self::Timeout, 120) => t("2 мин", "2 min", "2 分钟"),
            (Self::Timeout, 300) => t("5 мин", "5 min", "5 分钟"),
            (Self::Timeout, 600) => t("10 мин", "10 min", "10 分钟"),
            (Self::Wifi, 2) => t("Экономить", "Save power", "节能"),
            (Self::Graphics, 2) => t("Экономия энергии", "Power saving", "节能"),
            (Self::Graphics, 3) => t("Баланс", "Balanced", "平衡"),
            (Self::Graphics, 4) => t("Производительность", "Performance", "性能"),
            (Self::SaverThreshold, 20) => "20%",
            (Self::SaverThreshold, 30) => "30%",
            (Self::SaverThreshold, 100) => {
                t("При любом заряде", "At any battery level", "任意电量")
            }
            (Self::Hibernate, 2) => t("Никогда", "Never", "从不"),
            (Self::Hibernate, 7200) => t("Через 2 ч", "After 2 hours", "2 小时后"),
            (Self::Hibernate, 10800) => t("Через 3 ч", "After 3 hours", "3 小时后"),
            (Self::Hibernate, 14400) => t("Через 4 ч", "After 4 hours", "4 小时后"),
            _ => t("Выкл.", "Off", "关闭"),
        }
    }

    /// Nothing is written unless the user picks a value for that profile and source.
    pub fn factory(self) -> u32 {
        1
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extras {
    pub keyboard: bool,
    pub wifi: bool,
    pub bluetooth: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    pub hdr: Option<bool>,
    pub refresh: Option<Refresh>,
    pub brightness_cap: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refresh {
    Sixty,
    Highest,
}

#[derive(Default)]
pub struct Options {
    pub screen: Screen,
    pub timeout: Option<u32>,
    pub extras: Extras,
    pub graphics: Option<u32>,
    pub saver_threshold: Option<u32>,
    pub hibernate: Option<u32>,
}

impl Options {
    pub fn load(ac: bool, profile: Profile) -> Self {
        let values = crate::settings::profile_option_values();
        Self::resolve(|field| values.get(&field.key(ac, profile)).copied())
    }

    pub fn resolve(stored: impl Fn(Field) -> Option<u32>) -> Self {
        let choice = |field: Field| {
            stored(field)
                .filter(|v| *v != 0 && field.values().contains(v))
                .unwrap_or_else(|| field.factory())
        };
        let brightness = choice(Field::Brightness);
        let timeout = choice(Field::Timeout);
        Self {
            graphics: choice(Field::Graphics).checked_sub(2),
            saver_threshold: Some(choice(Field::SaverThreshold)).filter(|v| *v > 1),
            hibernate: match choice(Field::Hibernate) {
                1 => None,
                2 => Some(0),
                seconds => Some(seconds),
            },
            screen: Screen {
                hdr: match choice(Field::Hdr) {
                    2 => Some(false),
                    3 => Some(true),
                    _ => None,
                },
                refresh: match choice(Field::Refresh) {
                    2 => Some(Refresh::Sixty),
                    3 => Some(Refresh::Highest),
                    _ => None,
                },
                brightness_cap: (brightness > 1).then_some(brightness),
            },
            timeout: (timeout > 1).then_some(timeout),
            extras: Extras {
                keyboard: choice(Field::Keyboard) == 2,
                wifi: choice(Field::Wifi) == 2,
                bluetooth: choice(Field::Bluetooth) == 2,
            },
        }
    }
}

/// The retired profile codes and the profile that replaced them: 1 (Saver) → Balanced,
/// 4 (Maximum) → Performance.
const RETIRED_CODES: [(u32, Profile); 2] = [(1, Profile::Balanced), (4, Profile::Performance)];

/// "Profile.<Ac|Dc>.<code>.<field>" → (plugged in, code, field name).
fn parse_key(key: &str) -> Option<(bool, u32, &str)> {
    let mut parts = key.split('.');
    if parts.next()? != "Profile" {
        return None;
    }
    let ac = match parts.next()? {
        "Ac" => true,
        "Dc" => false,
        _ => return None,
    };
    let code = parts.next()?.parse().ok()?;
    let field = parts.next()?;
    parts.next().is_none().then_some((ac, code, field))
}

/// One-time clean-up of the retired profiles and of the processor fields: a choice saved for a
/// retired profile moves to the profile that replaced it when that profile has no choice of its
/// own, and every retired key is deleted. Returns the writes to apply: (key, value or None).
fn retired_writes(values: &BTreeMap<String, u32>) -> Vec<(String, Option<u32>)> {
    let mut writes = Vec::new();
    for (key, value) in values {
        let Some((ac, code, name)) = parse_key(key) else { continue };
        let field = Field::from_name(name);
        match RETIRED_CODES.iter().find(|(from, _)| *from == code) {
            Some((_, target)) => {
                if let Some(field) = field {
                    let moved = field.key(ac, *target);
                    if !values.contains_key(&moved) {
                        writes.push((moved, Some(*value)));
                    }
                }
                writes.push((key.clone(), None));
            }
            None => {
                if field.is_none() {
                    writes.push((key.clone(), None));
                }
            }
        }
    }
    writes
}

/// Applies `retired_writes` once, at start; a second run finds nothing left to do.
pub fn migrate_retired() {
    for (key, value) in retired_writes(&crate::settings::profile_option_values()) {
        crate::settings::set_profile_option_value(&key, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_field_leaves_windows_as_it_is() {
        for field in Field::ALL {
            assert_eq!(field.factory(), 1);
        }
        let options = Options::resolve(|_| None);
        assert_eq!(options.graphics, None);
        assert_eq!(options.saver_threshold, None);
        assert_eq!(options.hibernate, None);
        assert_eq!(options.timeout, None);
        assert_eq!(options.screen, Screen::default());
        assert_eq!(options.extras, Extras::default());
    }

    #[test]
    fn both_profiles_are_independent_and_unknown_values_fall_back() {
        let mut values = BTreeMap::new();
        for ac in [true, false] {
            for profile in Profile::ALL {
                for field in Field::ALL {
                    assert!(values.insert(field.key(ac, profile), 1).is_none());
                }
            }
        }
        values.insert(Field::Hdr.key(true, Profile::Balanced), 3);
        values.insert(Field::Brightness.key(false, Profile::Performance), 30);
        for ac in [true, false] {
            for profile in Profile::ALL {
                let options = Options::resolve(|field| values.get(&field.key(ac, profile)).copied());
                assert_eq!(
                    options.screen.hdr,
                    (ac && profile == Profile::Balanced).then_some(true)
                );
                assert_eq!(
                    options.screen.brightness_cap,
                    (!ac && profile == Profile::Performance).then_some(30)
                );
                assert!(!options.extras.wifi);
            }
        }
        assert_eq!(Options::resolve(|_| Some(999)).screen.hdr, None);
        assert_eq!(Options::resolve(|_| Some(0)).timeout, None);
    }

    #[test]
    fn retired_profiles_hand_their_choices_over_and_are_then_deleted() {
        let mut values = BTreeMap::new();
        values.insert("Profile.Dc.1.Timeout".to_string(), 60); // Saver on battery, no Balanced choice
        values.insert("Profile.Dc.1.Wifi".to_string(), 2); // Balanced already chose
        values.insert("Profile.Dc.2.Wifi".to_string(), 1);
        values.insert("Profile.Ac.4.Graphics".to_string(), 4); // Performance already chose
        values.insert("Profile.Ac.3.Graphics".to_string(), 2);
        values.insert("Profile.Ac.1.TempCap".to_string(), 60); // a field that no longer exists
        values.insert("Profile.Ac.3.Boost".to_string(), 3);
        let mut writes = retired_writes(&values);
        writes.sort();
        assert_eq!(
            writes,
            vec![
                ("Profile.Ac.1.TempCap".to_string(), None),
                ("Profile.Ac.3.Boost".to_string(), None),
                ("Profile.Ac.4.Graphics".to_string(), None),
                ("Profile.Dc.1.Timeout".to_string(), None),
                ("Profile.Dc.1.Wifi".to_string(), None),
                ("Profile.Dc.2.Timeout".to_string(), Some(60)),
            ]
        );
        // Applying them leaves nothing to do the next time.
        for (key, value) in &writes {
            match value {
                Some(value) => {
                    values.insert(key.clone(), *value);
                }
                None => {
                    values.remove(key);
                }
            }
        }
        assert!(retired_writes(&values).is_empty());
    }
}
