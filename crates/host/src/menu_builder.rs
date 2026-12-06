use crate::osd::Icon;
use crate::drivers::diagnostics::DriverPanel;
use crate::hw::backlight::{
    BacklightScheduleService, set_backlight_level, set_backlight_timeout,
};
use crate::hw::battery::apply_battery_mode_and_save;
use crate::hw::power;
use crate::hw::sensors::build_telemetry;
use crate::hw::touchpad::{
    apply_gesture, apply_haptics, is_gesture_enabled, is_supported as touchpad_supported,
};
use crate::scheduler::{is_installation_path, is_startup_enabled, set_startup_enabled};
use crate::settings;
use grandhonor_core::locale::{AppLanguage, t};
use grandhonor_core::protocol::{
    BacklightLevel, BatteryMode, ControlItem, PanelState, TouchpadEdgeGesture, TouchpadHaptics,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use windows::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
};
use windows_core::HSTRING;

pub type ActionFn = Box<dyn Fn() + Send + Sync>;

// Identity includes the declaration site and parent rather than a menu ordinal. Text
// distinguishes data-driven siblings; if it changes, an old callback is safely rejected.
#[track_caller]
fn control_key(parent: &str, text: &str, kind: Option<&str>) -> String {
    let at = std::panic::Location::caller();
    format!("{parent}/{}:{}:{}:{}:{}:{text}", at.file(), at.line(), at.column(),
        kind.unwrap_or_default(), text.len())
}

pub struct MenuBuilder {
    items: Vec<ControlItem>,
    commands: Arc<Mutex<HashMap<u32, ActionFn>>>,
    next_id: Arc<Mutex<u32>>,
}

impl MenuBuilder {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            commands: Arc::new(Mutex::new(HashMap::new())),
            next_id: Arc::new(Mutex::new(1)),
        }
    }

    #[track_caller]
    pub fn add_submenu_ex(
        &mut self,
        text: &str,
        help: Option<&str>,
        badge: Option<&str>,
        kind: Option<&str>,
    ) -> SubMenu<'_> {
        let idx = self.items.len();
        self.items.push(ControlItem {
            key: control_key("", text, kind),
            text: text.to_string(),
            help: help.map(str::to_string),
            badge: badge.map(str::to_string),
            command: None,
            selected: false,
            children: Some(Vec::new()),
            kind: kind.map(str::to_string),
            disabled: false,
        });
        SubMenu {
            parent_item: &mut self.items[idx],
            commands: self.commands.clone(),
            next_id: self.next_id.clone(),
        }
    }

    #[track_caller]
    pub fn add_submenu(&mut self, text: &str, help: Option<&str>, kind: Option<&str>) -> SubMenu<'_> {
        self.add_submenu_ex(text, help, None, kind)
    }

    pub fn build_into(
        self,
        status: String,
        telemetry: grandhonor_core::protocol::TelemetrySummary,
    ) -> (PanelState, HashMap<u32, ActionFn>) {
        // "HONOR MagicBook · ZQC-P": the marketing family plus the model code, not the
        // internal codename (DeviceTypeEx) that means nothing to people.
        let bios_key = r"HARDWARE\DESCRIPTION\System\BIOS";
        let clean = |s: String| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        let family = settings::read_hklm_string(bios_key, "SystemFamily").and_then(clean);
        let product = settings::read_hklm_string(bios_key, "SystemProductName").and_then(clean);
        let machine_name = match (family, product) {
            (Some(f), Some(p)) if !f.contains(&p) => format!("{f} · {p}"),
            (Some(f), _) => f,
            (None, Some(p)) => p,
            (None, None) => "HONOR MagicBook".to_string(),
        };
        let bios = crate::hw::firmware::bios_version()
            .map(|v| format!("{machine_name} · BIOS {v}"))
            .unwrap_or(machine_name);

        let state = PanelState {
            revision: 0,
            generation: 0,
            status,
            title: "GrandHonor".to_string(),
            subtitle: bios,
            refresh: t("Обновить", "Refresh", "刷新").to_string(),
            back: t("Назад", "Back", "返回").to_string(),
            telemetry,
            items: self.items,
            language: Some(grandhonor_core::locale::language().code().to_string()),
            notice: None,
            notice_is_error: false,
            job_running: crate::updater::checking() || crate::updater::installing() || crate::drivers::diagnostics::busy()
                || crate::hw::device_check::busy() || crate::hw::app_energy::busy(),
        };
        let mut state = state;
        grandhonor_core::ui_state::assign_control_keys(&mut state.items);
        if let Some((text, error)) = take_panel_notice() {
            state.notice = Some(text);
            state.notice_is_error = error;
        }
        let cmds = self
            .commands
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        (state, cmds)
    }
}

pub struct SubMenu<'a> {
    parent_item: &'a mut ControlItem,
    commands: Arc<Mutex<HashMap<u32, ActionFn>>>,
    next_id: Arc<Mutex<u32>>,
}

impl<'a> SubMenu<'a> {
    fn section_key(&self) -> String {
        let heading = self.parent_item.children.iter().flatten().rev()
            .find(|item| item.children.is_none() && item.command.is_none() && !item.disabled
                && item.kind.is_none() && !item.text.is_empty())
            .map_or("", |item| item.text.as_str());
        format!("{}/section:{}:{heading}", self.parent_item.key, heading.len())
    }

    #[track_caller]
    pub fn add_submenu_ex(
        &mut self,
        text: &str,
        help: Option<&str>,
        badge: Option<&str>,
        kind: Option<&str>,
    ) -> SubMenu<'_> {
        let key = control_key(&self.section_key(), text, kind);
        let children = self.parent_item.children.get_or_insert_with(Vec::new);
        let idx = children.len();
        children.push(ControlItem {
            key,
            text: text.to_string(),
            help: help.map(str::to_string),
            badge: badge.map(str::to_string),
            command: None,
            selected: false,
            children: Some(Vec::new()),
            kind: kind.map(str::to_string),
            disabled: false,
        });
        SubMenu {
            parent_item: &mut children[idx],
            commands: self.commands.clone(),
            next_id: self.next_id.clone(),
        }
    }

    /// Resource pages use their stable ID before any children are built. Their captions
    /// may coincide or change without moving a command to another device.
    #[track_caller]
    pub fn add_submenu_with_id(
        &mut self,
        identity: &str,
        text: &str,
        help: Option<&str>,
        badge: Option<&str>,
        kind: Option<&str>,
    ) -> SubMenu<'_> {
        let key = control_key(&self.section_key(), identity, None);
        let submenu = self.add_submenu_ex(text, help, badge, kind);
        submenu.parent_item.key = key;
        submenu
    }

    #[track_caller]
    pub fn add_item(
        &mut self,
        text: &str,
        action: Option<ActionFn>,
        enabled: bool,
        selected: bool,
        help: Option<&str>,
    ) {
        self.add_command(text, action, help, None, enabled, selected);
    }

    #[track_caller]
    pub fn add_command_ex(
        &mut self,
        text: &str,
        action: Option<ActionFn>,
        help: Option<&str>,
        badge: Option<&str>,
        kind: Option<&str>,
        enabled: bool,
        selected: bool,
    ) {
        let has_action = action.is_some();
        let command = if enabled && let Some(cb) = action {
            let id = self
                .next_id
                .lock()
                .map(|mut n| {
                    let cur = *n;
                    *n += 1;
                    cur
                })
                .unwrap_or(1);
            if let Ok(mut map) = self.commands.lock() {
                map.insert(id, cb);
            }
            Some(id)
        } else {
            None
        };
        let key = control_key(&self.section_key(), text, kind);
        let children = self.parent_item.children.get_or_insert_with(Vec::new);
        children.push(ControlItem {
            key,
            text: text.to_string(),
            help: help.map(str::to_string),
            badge: badge.map(str::to_string),
            command,
            selected,
            children: None,
            kind: kind.map(str::to_string),
            disabled: !enabled && has_action,
        });
    }

    #[track_caller]
    pub fn add_command(
        &mut self,
        text: &str,
        action: Option<ActionFn>,
        help: Option<&str>,
        kind: Option<&str>,
        enabled: bool,
        selected: bool,
    ) {
        self.add_command_ex(text, action, help, None, kind, enabled, selected);
    }

    #[track_caller]
    pub fn add_container(&mut self, text: &str, kind: &str) -> SubMenu<'_> {
        self.add_submenu_ex(text, None, None, Some(kind))
    }

    /// Data-driven controls with an empty or changing caption use their value as identity.
    pub fn set_last_key(&mut self, value: &str) {
        let key = format!("{}/value:{}:{value}", self.parent_item.key, value.len());
        if let Some(item) = self.parent_item.children.as_mut().and_then(|items| items.last_mut()) {
            item.key = key;
        }
    }

    pub fn add_separator(&mut self) {
        let children = self.parent_item.children.get_or_insert_with(Vec::new);
        children.push(ControlItem {
            key: String::new(),
            text: String::new(),
            help: None,
            badge: None,
            command: None,
            selected: false,
            children: None,
            kind: None,
            disabled: false,
        });
    }
}

#[derive(Clone)]
pub struct HostContext {
    pub tray_hwnd: isize,
    pub backlight_schedule: Arc<BacklightScheduleService>,
    pub driver_panel: DriverPanel,
    pub on_update_tray_icon: Arc<dyn Fn() + Send + Sync>,
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub on_notify: Arc<dyn Fn(&str, &str) + Send + Sync>,
    pub on_quit: Arc<dyn Fn() + Send + Sync>,
}

pub fn build_panel_snapshot(ctx: &HostContext) -> (PanelState, HashMap<u32, ActionFn>) {
    let mut root = MenuBuilder::new();

    // 1. Power & Battery
    let mut power = root.add_submenu(
        t("Питание", "Power", "电源"),
        Some(t("Заряд и производительность", "Charging and performance", "充电与性能")),
        Some("battery"),
    );
    // Hidden list the panel reads for right-click on a reading: show it in the tray or not.
    {
        let selected = settings::tray_metrics();
        let mut pins = power.add_container("", "metric-pins");
        for (index, key) in crate::tray_metrics::KEYS.into_iter().enumerate() {
            let bit = 1 << index;
            let update = ctx.on_update_tray_icon.clone();
            pins.add_command_ex(
                key,
                Some(Box::new(move || {
                    settings::toggle_tray_metric(bit);
                    update();
                    let (ru, en, zh) = crate::tray_metrics::LABELS[index];
                    let shown = settings::tray_metrics() & bit != 0;
                    let state = if shown { t("в трее", "in the tray", "已显示在托盘") } else { t("убрано из трея", "removed from the tray", "已从托盘移除") };
                    crate::osd::show(Icon::Display, &format!("{}: {state}", t(ru, en, zh)), None);
                })),
                None, None, Some("pin"), true, selected & bit != 0,
            );
        }
    }
    build_power_profile_section(&mut power);
    {
        let mut charge = power.add_submenu_ex(
            t("Заряд батареи", "Battery charging", "电池充电"),
            Some(t("Постоянный лимит, заряд до 100% один раз и уведомления", "Charge limit, a one-time full charge and notices", "充电上限、单次充满与通知")),
            None, Some("collection"),
        );
        build_battery_section(&mut charge);
    }
    {
        let mut automatic = power.add_submenu_ex(
            t("Автоматическое переключение", "Automatic changes", "自动切换"),
            Some(t("Что менять при подключении зарядки, ночью и при запуске программ", "Choose what changes with the charger, at night and when apps run", "选择接通电源、夜间和应用运行时的行为")),
            None, Some("collection"),
        );
        build_presets_section(&mut automatic);
        build_night_section(&mut automatic);
        build_app_profiles_section(&mut automatic);
    }
    build_app_energy_section(&mut power);

    // 2. Display: refresh rate and HONOR's Display & Eye Comfort modes.
    let mut screen = root.add_submenu(
        t("Экран", "Display", "显示"),
        Some(t("Частота, HDR и защита зрения", "Refresh rate, HDR and eye comfort", "刷新率、HDR 与护眼")),
        Some("display"),
    );
    if let Some((rates, current)) = crate::hw::display::rates() {
        screen.add_item(t("Частота экрана", "Refresh rate", "屏幕刷新率"), None, false, false, None);
        let mut seg = screen.add_container("", "segment");
        for hz in rates {
            seg.add_command_ex(
                &format!("{hz} {}", t("Гц", "Hz", "赫兹")),
                Some(Box::new(move || {
                    if crate::hw::display::set_refresh_rate(hz) {
                        crate::osd::show(Icon::Display, &format!("{hz} {}", t("Гц", "Hz", "赫兹")), None);
                    } else {
                        show_error_box(t("Не удалось сменить частоту экрана.", "Could not change the refresh rate.", "无法更改刷新率。"));
                    }
                })),
                None, None, Some("pill"), true, current == hz,
            );
        }
    }
    build_hdr_section(&mut screen);
    build_display_filter_section(&mut screen);
    build_clarity_section(&mut screen);
    build_oled_section(&mut screen, ctx.on_update_tray_icon.clone());
    // The requested UI no longer exposes Intel post-processing (sharpness, denoise,
    // contrast and skin tone). It also avoids probing those driver features per snapshot.
    build_browser_video_section(&mut screen);

    // 3. Keyboard
    let mut kb = root.add_submenu(
        t("Клавиатура", "Keyboard", "键盘"),
        Some(t(
            "Яркость, таймаут и расписание подсветки",
            "Backlight, idle timeout and schedule",
            "背光、超时与计划",
        )),
        Some("keyboard"),
    );
    build_keyboard_section(&mut kb, ctx.backlight_schedule.clone());
    build_keys_section(&mut kb);

    // 4. Touchpad (only when compatible Goodix/HONOR touchpad is present)
    if touchpad_supported() {
        let mut tp = root.add_submenu(
            t("Тачпад", "Touchpad", "触控板"),
            Some(t(
                "Жесты и тактильный отклик",
                "Gestures and haptic feedback",
                "手势与触觉反馈",
            )),
            Some("touchpad"),
        );
        build_touchpad_section(&mut tp, ctx.tray_hwnd);
        build_media_seek_section(&mut tp, ctx.tray_hwnd);
    }

    // 5. Drivers and BIOS
    let upd_count = ctx.driver_panel.pending_update_count();
    let upd_badge = (upd_count > 0).then(|| upd_count.to_string());
    let mut drv = root.add_submenu_ex(
        t("Драйверы", "Drivers", "驱动"),
        Some(t(
            "Обновления и резервная копия драйверов",
            "Driver updates and backup",
            "驱动更新与备份",
        )),
        upd_badge.as_deref(),
        Some("drivers"),
    );
    ctx.driver_panel.build(&mut drv);
    build_device_check(&mut drv);

    // 5. Settings
    let mut cfg = root.add_submenu(
        t("Система", "System", "系统"),
        Some(t(
            "Уведомления и запуск GrandHonor",
            "Notifications and startup",
            "通知与启动",
        )),
        Some("settings"),
    );
    cfg.add_item(
        t("Уведомления и запуск", "Notifications and startup", "通知与启动"),
        None,
        false,
        false,
        None,
    );
    let notif_enabled = settings::notifications_enabled();
    cfg.add_command_ex(
        t("Уведомления Windows", "Windows notifications", "Windows 通知"),
        Some(Box::new(move || {
            settings::set_notifications_enabled(!settings::notifications_enabled());
        })),
        Some(t(
            "Вместо экранных подсказок, когда они выключены, и для важных событий зарядки",
            "Instead of on-screen notices when they are off, and for important charging events",
            "屏幕提示关闭时代替提示，并用于重要充电事件",
        )),
        None,
        Some("switch"),
        true,
        notif_enabled,
    );
    let osd_on = settings::osd_enabled();
    cfg.add_command_ex(
        t("Экранные подсказки", "On-screen notices", "屏幕提示"),
        Some(Box::new(move || settings::set_osd_enabled(!osd_on))),
        Some(t(
            "Короткая подсказка над панелью задач при нажатии клавиш Fn",
            "A short notice above the taskbar when you press Fn keys",
            "按下 Fn 键时在任务栏上方显示简短提示",
        )),
        None, Some("switch"), true, osd_on,
    );
    let startup_on = is_startup_enabled();
    cfg.add_command_ex(
        t("Запускать с Windows", "Start with Windows", "开机自启动"),
        Some(Box::new(|| {
            let next = !is_startup_enabled();
            if let Err(err) = set_startup_enabled(next) {
                show_error_box(&format!(
                    "{}{err}",
                    t(
                        "Не удалось изменить автозапуск: ",
                        "Failed to change startup setting: ",
                        "无法修改开机自启动设置："
                    )
                ));
            }
        })),
        Some(if is_installation_path() {
            t(
                "Клавиши Fn, жесты и лимиты заряда работают, пока GrandHonor запущен",
                "Fn keys, gestures and charge limits work while GrandHonor runs",
                "GrandHonor 运行时 Fn 键、手势和充电上限才会生效",
            )
        } else {
            t(
                "Доступно после установки через установщик",
                "Available after installing with the setup program",
                "通过安装程序安装后可用",
            )
        }),
        None,
        Some("switch"),
        is_installation_path(),
        startup_on,
    );
    // Developer aid only: release builds have no test-notification button.
    #[cfg(debug_assertions)]
    let notify_cb = ctx.on_notify.clone();
    #[cfg(debug_assertions)]
    cfg.add_command_ex(
        t("Проверить уведомление", "Send test notification", "发送测试通知"),
        Some(Box::new(move || {
            notify_cb(
                "GrandHonor",
                t("Уведомления работают", "Notifications are working", "通知可用"),
            );
        })),
        Some(t(
            "Показать тестовое системное сообщение в трее",
            "Trigger a sample system tray notification",
            "触发示例系统托盘通知",
        )),
        Some(t("Тест", "Test", "测试")),
        Some("card"),
        notif_enabled,
        false,
    );
    cfg.add_separator();
    // Tray readings are chosen on the Power tab: right-click a reading (Все датчики).
    cfg.add_separator();
    cfg.add_item(t("Язык", "Language", "语言"), None, false, false, None);
    let chosen = settings::language_preference();
    let mut languages = cfg.add_container("", "segment");
    languages.add_command_ex(
        t("Авто", "Auto", "自动"),
        Some(Box::new(|| settings::set_language_preference(None))),
        None, None, Some("pill"), true, chosen.is_none(),
    );
    for lang in AppLanguage::ALL {
        languages.add_command_ex(
            lang.native_name(),
            Some(Box::new(move || settings::set_language_preference(Some(lang)))),
            None, None, Some("pill"), true, chosen == Some(lang),
        );
    }
    build_update_section(&mut cfg, ctx.on_quit.clone(), ctx.on_update_tray_icon.clone());
    build_settings_transfer_section(&mut cfg, ctx.on_quit.clone());
    cfg.add_separator();
    let quit_cb = ctx.on_quit.clone();
    cfg.add_command_ex(
        t("Выход из GrandHonor", "Quit GrandHonor", "退出 GrandHonor"),
        Some(Box::new(move || quit_cb())),
        Some(t(
            "Полностью закрыть GrandHonor. Клавиши Fn и жесты перестанут работать",
            "Close GrandHonor completely. Fn keys and gestures stop working",
            "完全退出 GrandHonor。Fn 键和手势将停止工作",
        )),
        None,
        Some("danger"),
        true,
        false,
    );

    let (status, telemetry) = build_telemetry(false);
    root.build_into(status, telemetry)
}

/// Export / import of all settings (settings_transfer.rs). Import restarts GrandHonor.
fn build_settings_transfer_section(menu: &mut SubMenu<'_>, on_quit: Arc<dyn Fn() + Send + Sync>) {
    let mut row = menu.add_container("", "row-2");
    row.add_command_ex(
        t("Экспорт настроек", "Export settings", "导出设置"),
        Some(Box::new(|| {
            if let Err(err) = crate::settings_transfer::export_dialog() {
                show_error_box(&err);
            }
        })),
        Some(t("Сохранить в файл", "Save to a file", "保存到文件")),
        None, Some("card"), true, false,
    );
    row.add_command_ex(
        t("Импорт настроек", "Import settings", "导入设置"),
        Some(Box::new(move || match crate::settings_transfer::import_dialog() {
            Ok(true) => match crate::updater::spawn_relaunch() {
                Ok(()) => on_quit(),
                Err(err) => show_error_box(&err),
            },
            Ok(false) => {}
            Err(err) => show_error_box(&err),
        })),
        Some(t("Загрузить и перезапустить", "Load and restart", "加载并重启")),
        None, Some("card"), true, false,
    );
}

/// GrandHonor updates from GitHub and rollback to the stored previous version (updater.rs).
fn build_update_section(
    menu: &mut SubMenu<'_>,
    on_quit: Arc<dyn Fn() + Send + Sync>,
    sync_timer: Arc<dyn Fn() + Send + Sync>,
) {
    use crate::updater::{self, State};
    menu.add_separator();
    menu.add_item(t("Обновления GrandHonor", "GrandHonor updates", "GrandHonor 更新"), None, false, false, None);
    let automatic = settings::automatic_update_checks();
    menu.add_command_ex(
        t("Проверять автоматически", "Check automatically", "自动检查"),
        Some(Box::new(move || {
            settings::set_automatic_update_checks(!automatic);
            sync_timer();
        })),
        Some(t("Раз в час. Установка по вашему выбору", "Once an hour. You choose when to install", "每小时检查一次，由您决定何时安装")),
        None, Some("switch"), true, automatic,
    );
    let installed = is_installation_path();
    let version = env!("CARGO_PKG_VERSION");
    match updater::state() {
        Some(State::Available(release)) => {
            let title = format!("{} {}", t("Установить версию", "Install version", "安装版本"), release.version);
            let quit = on_quit.clone();
            menu.add_command_ex(
                &title,
                Some(Box::new(move || {
                    let quit = quit.clone();
                    updater::start_update_in_background(release.clone(), move |result| match result {
                        Ok(()) => quit(),
                        Err(err) => {
                            // The panel may be closed by now: a notice that takes no focus too.
                            post_panel_error(&err);
                            crate::osd::notify(crate::osd::Icon::Warning, t("Обновление не установлено", "Update not installed", "更新未安装"));
                        }
                    })
                })),
                Some(if updater::installing() {
                    t("Загрузка и проверка…", "Downloading and checking…", "正在下载并校验…")
                } else if installed {
                    t(
                        "Скачать, проверить и установить. Если что-то пойдёт не так, вернётся текущая версия",
                        "Download, check and install. If anything goes wrong, this version comes back",
                        "下载、校验并安装；如有问题会恢复当前版本",
                    )
                } else {
                    t(
                        "Портативная версия: скачайте установщик со страницы выпусков на GitHub",
                        "Portable copy: download the setup from the GitHub releases page",
                        "便携版：请从 GitHub 发布页面下载安装程序",
                    )
                }),
                None, Some("cta"), installed && !updater::installing(), false,
            );
        }
        other => {
            let checking = updater::checking();
            let help = match other {
                _ if checking => t("Проверка…", "Checking…", "正在检查…").to_string(),
                Some(State::UpToDate) => format!("{} {version}", t("Установлена последняя версия", "Latest version installed", "已是最新版本")),
                Some(State::Failed(err)) => format!(
                    "{}: {err}",
                    t("Не удалось проверить", "Check failed", "检查失败")
                ),
                _ => format!("{} {version}", t("Сейчас установлена", "Installed:", "当前版本")),
            };
            menu.add_command_ex(
                t("Проверить обновление GrandHonor", "Check for GrandHonor updates", "检查 GrandHonor 更新"),
                Some(Box::new(updater::check)),
                Some(&help),
                None, Some("card"), !checking, false,
            );
        }
    }
    if let Some(previous) = updater::rollback_version().filter(|v| v != version) {
        // Hard to undo (GrandHonor closes and its files are replaced): two clicks.
        let title = if is_armed("rollback") {
            format!("{} {previous}", t("Нажмите ещё раз, чтобы вернуть", "Click again to roll back to", "再次点击以回退到"))
        } else {
            format!("{} {previous}", t("Вернуть версию", "Roll back to", "回退到版本"))
        };
        menu.add_command_ex(
            &title,
            Some(Box::new(move || {
                if !confirmed("rollback") {
                    return;
                }
                match updater::start_rollback() {
                    Ok(()) => on_quit(),
                    Err(err) => show_error_box(&err),
                }
            })),
            Some(if installed {
                t(
                    "Если новая версия работает плохо: вернуть сохранённую прошлую",
                    "If the new version misbehaves: restore the stored previous one",
                    "如果新版本有问题：恢复已保存的旧版本",
                )
            } else {
                t("Доступно в установленной версии", "Available in the installed version", "仅安装版可用")
            }),
            None, Some("card"), installed, false,
        );
        // Arming changes the caption, but the same version keeps its keyboard focus.
        // A newly available rollback version remains a different action.
        menu.set_last_key(&format!("rollback:{previous}"));
    }
}

/// Power → App profiles (hw/app_profiles.rs): Performance and the top refresh rate while a
/// chosen program runs.
fn build_app_profiles_section(menu: &mut SubMenu<'_>) {
    let apps = settings::app_profiles();
    let summary = if apps.is_empty() {
        t("Не выбраны", "None chosen", "未选择").to_string()
    } else {
        apps.iter().map(|a| a.trim_end_matches(".exe")).collect::<Vec<_>>().join(", ")
    };
    let mut page = menu.add_submenu_ex(t("Профили программ", "App profiles", "应用配置"), Some(&summary), None, Some("preset"));
    page.add_item(
        t("Программы", "Programs", "程序"),
        None, false, false,
        Some(t(
            "Выбранная программа запрашивает профиль «Производительность» и максимальную частоту экрана",
            "A selected program requests Performance and the highest refresh rate",
            "所选程序运行时请求快速配置和最高刷新率",
        )),
    );
    for app in apps.clone() {
        let rest: Vec<String> = apps.iter().filter(|a| **a != app).cloned().collect();
        let key = format!("app-profile/{app}");
        let armed = is_armed(&key);
        add_app_profile_control(&mut page, &app, armed,
            Box::new(move || {
                if confirmed(&key) {
                    settings::set_app_profiles(&rest);
                    crate::hw::app_profiles::settings_changed();
                }
            }),
        );
    }
    let current = apps.clone();
    page.add_command_ex(
        t("Добавить программу…", "Add a program…", "添加程序…"),
        Some(Box::new(move || {
            match crate::drivers::transfer::open_file_dialog(
                t("Программа для профиля", "Program for the profile", "配置使用的程序"),
                t("Программы", "Programs", "程序"),
                "*.exe",
            ) {
                Ok(Some(path)) => {
                    let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()) else { return };
                    let mut list = current.clone();
                    if !list.contains(&name) {
                        list.push(name);
                    }
                    settings::set_app_profiles(&list);
                    crate::hw::app_profiles::settings_changed();
                }
                Ok(None) => {}
                Err(err) => show_error_box(&err),
            }
        })),
        None, None, Some("card"), true, false,
    );
}

fn add_app_profile_control(page: &mut SubMenu<'_>, app: &str, armed: bool, action: ActionFn) {
    page.add_command_ex(
        app.trim_end_matches(".exe"), Some(action),
        Some(if armed { t("Нажмите ещё раз, чтобы убрать из списка", "Click again to remove it", "再次点击以移除") } else { app }),
        Some(t("Убрать", "Remove", "移除")),
        Some(if armed { "danger" } else { "card" }), true, false,
    );
    // The full app ID survives the card → danger confirmation transition. In particular,
    // the renderer keeps the same focus ID for a second keyboard activation.
    page.set_last_key(&format!("app-profile/{app}"));
}

/// Power → Battery use for the day (hw/app_energy.rs): the top apps by energy in the last
/// 24 hours. Collected only when the user presses the button, then kept for five minutes.
fn build_app_energy_section(menu: &mut SubMenu<'_>) {
    use crate::hw::app_energy;
    let busy = app_energy::busy();
    let cached = app_energy::cached();
    let summary = if busy {
        t("Считаю…", "Counting…", "统计中…")
    } else {
        match &cached {
            Some(Ok(apps)) if !apps.is_empty() => t("24 ч по последним данным Windows", "24 h in the latest Windows data", "Windows 最新数据中的 24 小时"),
            Some(Ok(_)) => t("Данных пока нет", "No data yet", "暂无数据"),
            Some(Err(_)) => t("Не удалось посчитать", "Could not count", "无法统计"),
            None => t("Какие программы тратят заряд", "Which apps use the battery", "哪些应用耗电"),
        }
    };
    let mut page = menu.add_submenu_ex(t("Расход программ", "App energy use", "应用耗电"), Some(summary), None, Some("collection"));
    match &cached {
        Some(Ok(apps)) if !apps.is_empty() => {
            page.add_item(
                t("Программы", "Apps", "应用"),
                None, false, false,
                Some(t(
                    "Доли энергии среди показанных программ по журналу Windows SRUM. Окно 24 ч заканчивается последней записью; журнал может отставать. Это не текущие ватты.",
                    "Energy shares among the apps shown, from Windows SRUM. The 24-hour window ends at its newest record and may lag behind. These are not live watts.",
                    "显示应用在 Windows SRUM 记录中的能耗占比。24 小时窗口截至最新记录，数据可能延迟；不是实时功率。",
                )),
            );
            // Windows' own accounting entries, not programs the user can act on.
            const NOT_APPS: [&str; 6] = ["EMI", "System Interrupts", "System", "Idle", "Unknown", "Registry"];
            let shown: Vec<_> = apps.iter().filter(|a| !NOT_APPS.iter().any(|n| a.name.eq_ignore_ascii_case(n))).collect();
            // Shares among the programs shown, so they add up to 100 % without Windows' own entries.
            let total: f64 = shown.iter().map(|a| a.percent).sum::<f64>().max(f64::EPSILON);
            for app in shown {
                let percent = app.percent * 100.0 / total;
                let share = if percent < 1.0 { "<1%".to_string() } else { format!("{percent:.0}%") };
                page.add_command_ex(&app.name, None, None, Some(&share), Some("stat"), true, false);
            }
        }
        Some(Ok(_)) => page.add_item(
            t("Windows ещё не собрала данные", "Windows has not collected data yet", "Windows 尚未收集数据"),
            None, false, false,
            Some(t("Данные появляются примерно через час работы", "Data appears after about an hour of use", "使用约一小时后会出现数据")),
        ),
        Some(Err(err)) => page.add_item(err, None, false, false, None),
        None => {}
    }
    if cached.is_none() || busy {
        page.add_command_ex(
            if busy { t("Считаю…", "Counting…", "统计中…") } else { t("Посчитать", "Count", "统计") },
            Some(Box::new(|| {
                app_energy::begin();
            })),
            Some(t("Займёт несколько секунд", "Takes a few seconds", "需要几秒钟")),
            None, Some("card"), !busy, false,
        );
    }
}

/// Power → Quiet nights (hw/night_mode.rs): Efficiency between two hours.
fn build_night_section(menu: &mut SubMenu<'_>) {
    let enabled = settings::night_mode_enabled();
    let (from, to) = settings::night_mode_hours();
    menu.add_command_ex(
        t("Ночной профиль", "Night profile", "夜间配置"),
        Some(Box::new(move || {
            settings::set_night_mode_enabled(!enabled);
            crate::hw::night_mode::poke();
        })),
        Some(t(
            "По расписанию выбирает «Экономия». Ручной выбор действует до конца сценария или смены питания",
            "Schedules Saver. A manual choice lasts until the scenario ends or the power source changes",
            "按时段选择节能配置。手动选择持续到场景结束或电源切换",
        )),
        None, Some("switch"), true, enabled,
    );
    if !enabled {
        return;
    }
    let mut row = menu.add_container("", "row-2");
    for (title, current, is_from) in [
        (t("С", "From", "从"), from, true),
        (t("До", "Until", "至"), to, false),
    ] {
        let badge = format!("{current:02}:00");
        let mut sub = row.add_submenu_ex(title, None, Some(&badge), Some("time"));
        let mut grid = sub.add_container("", "grid-hours");
        for h in 0..24u32 {
            grid.add_command_ex(
                &format!("{h:02}:00"),
                Some(Box::new(move || {
                    let (f, u) = settings::night_mode_hours();
                    if is_from { settings::set_night_mode_hours(h, u) } else { settings::set_night_mode_hours(f, h) }
                    crate::hw::night_mode::poke();
                })),
                None, None, Some("pill"), true, h == current,
            );
        }
    }
}

fn build_power_profile_section(menu: &mut SubMenu<'_>) {
    let source = power::current_source();
    let source_label = match source {
        Some(true) => t("От зарядки", "On the charger", "接通电源"),
        Some(false) => t("От батареи", "On battery", "使用电池"),
        None => t("Источник питания неизвестен", "Unknown power source", "电源未知"),
    };
    let applied = power::applied();
    let help = applied.map(|status| format!("{source_label} · {}", status.reason.label()))
        .unwrap_or_else(|| format!("{source_label} · {}", t(
            "Выбор связывает Windows, процессор и режим HONOR",
            "Selecting a profile links Windows, the processor and HONOR mode",
            "选择配置会联动 Windows、处理器与 HONOR 模式",
        )));
    let current = applied.map(|s| s.profile).or_else(|| source.and_then(power::saved_or_current));
    let summary = current.map_or_else(|| help.clone(), |profile| format!("{} · {source_label}", profile.label()));
    let mut profiles = menu.add_submenu_ex(
        t("Профиль производительности", "Performance profile", "性能配置"),
        Some(&summary), None, Some("collection"),
    );
    profiles.add_item(
        t("Выберите подходящий режим", "Choose a mode for your work", "选择适合的模式"), None, false, false,
        Some(&help),
    );
    for profile in power::Profile::ALL {
        profiles.add_command_ex(
            profile.label(),
            Some(Box::new(move || match power::choose(profile) {
                Ok(status) => show_power_result(status),
                Err(err) => show_error_box(&err),
            })),
            Some(profile.description()),
            (current == Some(profile)).then(|| t("Выбран", "Selected", "已选择")),
            Some("profile-choice"), source.is_some(), current == Some(profile),
        );
        profiles.set_last_key(&format!("power-profile:{}", profile as u32));
    }
    let mut actual = profiles.add_submenu_ex(
        t("Результат и восстановление", "Result and recovery", "结果与恢复"),
        Some(t("Что подтвердили Windows и оборудование; повтор незавершённых настроек", "What Windows and the hardware confirmed; retry unfinished changes", "Windows 与硬件确认的结果，以及重试未完成的更改")),
        None, Some("info"),
    );
    actual.add_item(source_label, None, false, false, None);
    if let Some(status) = applied {
        actual.add_item(&format!("{}: {}", t("Запрошенный профиль", "Requested profile", "请求的配置"), status.profile.label()), None, false, false, Some(status.reason.label()));
        actual.add_item(&status.detail(), None, false, false, None);
        if let Some(warning) = status.warning() {
            actual.add_command_ex(t("Применено не полностью", "Partially applied", "未完全应用"), None, Some(warning), None, Some("banner"), false, false);
        }
    } else {
        actual.add_item(t("Результат пока неизвестен", "Result not available yet", "暂无应用结果"), None, false, false, None);
    }
    {
        let mut parameters = actual.add_submenu_ex(
            t("Параметры процессора", "Processor parameters", "处理器参数"),
            Some(t("Текущая схема Windows и доступные ограничения", "The current Windows scheme and available limits", "当前 Windows 方案与可用限制")),
            None, Some("info"),
        );
        for (name, value) in power::applied_parameters() {
            parameters.add_item(&name, None, false, false, Some(&value));
        }
    }
    if crate::hw::battery_alerts::restore_pending() {
        actual.add_command_ex(
            t("Лимит заряда ожидает восстановления", "Charge limit restoration pending", "等待恢复充电限制"),
            None,
            Some(t("Прошивка пока не подтвердила обычный лимит. GrandHonor сохранит запрос и повторит его.",
                "Firmware has not confirmed the normal limit. GrandHonor keeps the request and retries it.",
                "固件尚未确认正常限制。GrandHonor 会保留请求并重试。")),
            None, Some("banner"), false, false,
        );
        add_charge_recovery_action(&mut actual);
    }
    if let Some(message) = crate::hw::saver::recovery_status() {
        actual.add_command_ex(
            t("Настройки требуют внимания", "Settings need attention", "设置需要处理"),
            None, Some(&message), None, Some("banner"), false, false,
        );
        actual.add_command_ex(
            t("Повторить применение настроек", "Retry requested settings", "重试应用所选设置"),
            Some(Box::new(crate::hw::saver::retry_pending)),
            Some(t("Повторить текущий запрос для процессора, Saver и HDR. Незавершённое восстановление останется в журнале.",
                "Retry the current CPU, Saver and HDR request. Unfinished restoration stays in the recovery journal.",
                "重试当前的处理器、Saver 和 HDR 请求。未完成的恢复会保留在日志中。")),
            None, Some("card"), true, false,
        );
        actual.set_last_key("settings-recovery");
    }
    if crate::hw::cpu_profile::legacy_recovery_pending() {
        const ACKNOWLEDGE: &str = "legacy-cpu-recovery";
        actual.add_command_ex(
            if is_armed(ACKNOWLEDGE) {
                t("Нажмите ещё раз: удалить старые записи восстановления",
                    "Click again to discard legacy recovery records", "再次点击以删除旧版恢复记录")
            } else {
                t("Оставить текущие настройки и удалить старые записи восстановления",
                    "Keep current settings and discard legacy recovery", "保留当前设置并删除旧版恢复记录")
            },
            Some(Box::new(|| {
                if !confirmed(ACKNOWLEDGE) { return; }
                match crate::hw::cpu_profile::acknowledge_legacy_recovery() {
                    Ok(()) => show_info_box(t(
                        "Текущие настройки оставлены без изменений. Старые записи сохранены в резервной копии и удалены из очереди восстановления.",
                        "Current settings were kept. Legacy records were backed up and removed from pending recovery.",
                        "当前设置已保留。旧版记录已备份，并从待恢复列表中移除。")),
                    Err(err) => show_error_box(&err),
                }
            })),
            Some(t("У старых записей нет данных, позволяющих безопасно восстановить параметры. Сначала будет создана резервная копия. Новые записи и текущие параметры оборудования останутся без изменений.",
                "Legacy records lack the information needed for safe restoration. A backup is saved first. New recovery records and current hardware settings are kept.",
                "旧版记录缺少安全恢复所需的信息。将先保存备份。新的恢复记录和当前硬件设置均会保留。")),
            None, Some("card"), true, false,
        );
        actual.set_last_key(ACKNOWLEDGE);
    }
}

fn add_charge_recovery_action(menu: &mut SubMenu<'_>) {
    menu.add_command_ex(
        t("Повторить восстановление лимита", "Retry charge limit restoration", "重试恢复充电限制"),
        Some(Box::new(crate::hw::battery_alerts::retry_pending)),
        Some(t("Повторить сохранённый запрос к прошивке. Статус изменится после подтверждения.",
            "Retry the saved firmware request. The status changes after confirmation.",
            "重试已保存的固件请求。确认后状态将更新。")),
        None, Some("card"), true, false,
    );
    menu.set_last_key("charge-limit-recovery");
}

/// "цикл / цикла / циклов" by Russian plural rules (1 цикл, 2 цикла, 5 циклов, 11 циклов).
fn cycles_word(count: u32) -> &'static str {
    let ru = match (count % 10, count % 100) {
        (1, n) if n != 11 => "цикл",
        (2..=4, n) if !(12..=14).contains(&n) => "цикла",
        _ => "циклов",
    };
    t(ru, if count == 1 { "cycle" } else { "cycles" }, "次循环")
}

fn show_power_result(status: power::Applied) {
    if status.warning().is_some() {
        show_info_box(&status.detail());
    } else {
        crate::osd::show(status.profile.icon(), status.profile.label(), None);
    }
}

fn build_presets_section(menu: &mut SubMenu<'_>) {
    use crate::presets::{BACKLIGHT, BRIGHTNESS, MODE, REFRESH};
    let linked = power::linked();
    menu.add_item(
        t("При смене питания", "When the charger changes", "电源切换时"),
        None, false, false, None,
    );
    let enabled = settings::preset_enabled();
    menu.add_command_ex(
        t("Пресеты питания", "Power presets", "电源预设"),
        Some(Box::new(move || settings::set_preset_enabled(!enabled))),
        Some(if linked {
            t("Меняют подсветку, яркость и частоту при смене питания", "Adjust backlight, brightness and refresh rate when the power source changes", "切换电源时调整背光、亮度和刷新率")
        } else {
            t("Меняют режим Windows, подсветку, яркость и частоту при смене питания", "Adjust Windows power mode, backlight, brightness and refresh rate when the power source changes", "切换电源时调整 Windows 电源模式、背光、亮度和刷新率")
        }),
        None, Some("switch"), true, enabled,
    );
    if !enabled {
        return;
    }
    let keep = t("Не менять", "Keep", "不变");
    let owned = |list: &[(u32, &str)]| list.iter().map(|(id, l)| (*id, l.to_string())).collect::<Vec<_>>();
    let modes: Vec<_> = power::Profile::ALL.into_iter().map(|profile| (profile as u32, profile.label().to_string())).collect();
    let lights = owned(&[(1, t("Выкл.", "Off", "关闭")), (2, t("Слабая", "Weak", "弱")), (3, t("Сильная", "Strong", "强"))]);
    let screens = owned(&[(31, "30%"), (51, "50%"), (71, "70%"), (101, "100%")]);
    let hz_label = t("Гц", "Hz", "赫兹");
    let rates: Vec<(u32, String)> = crate::hw::display::rates()
        .map(|(list, _)| list.into_iter().map(|hz| (hz, format!("{hz} {hz_label}"))).collect())
        .unwrap_or_default();
    for (on_ac, title) in [
        (true, t("От зарядки", "On the charger", "接通电源")),
        (false, t("От батареи", "On battery", "使用电池")),
    ] {
        let key = crate::presets::source_key(on_ac);
        let label_of = |list: &[(u32, String)], name: &str| {
            settings::preset_value(key, name)
                .and_then(|v| list.iter().find(|(id, _)| *id == v).map(|(_, l)| l.clone()))
                .unwrap_or_else(|| keep.to_string())
        };
        let mut parts = vec![label_of(&modes, MODE), label_of(&lights, BACKLIGHT), label_of(&screens, BRIGHTNESS)];
        if !rates.is_empty() {
            parts.push(label_of(&rates, REFRESH));
        }
        let summary = parts.join(" · ");
        let mut page = menu.add_submenu_ex(title, Some(&summary), None, Some("preset"));
        let mut groups = vec![
            (if linked {
                t("Профиль для кнопки «Применить сейчас»", "Profile for Apply now", "立即应用时的电源配置")
            } else {
                t("Режим питания Windows", "Windows power mode", "Windows 电源模式")
            }, MODE, &modes),
            (t("Подсветка клавиатуры", "Keyboard backlight", "键盘背光"), BACKLIGHT, &lights),
            (t("Яркость экрана", "Display brightness", "屏幕亮度"), BRIGHTNESS, &screens),
        ];
        if !rates.is_empty() {
            groups.push((t("Частота экрана", "Refresh rate", "刷新率"), REFRESH, &rates));
        }
        for (heading, name, options) in groups {
            page.add_item(heading, None, false, false, None);
            let current = settings::preset_value(key, name);
            let mut seg = page.add_container("", "segment");
            seg.add_command_ex(
                keep,
                Some(Box::new(move || settings::set_preset_value(key, name, None))),
                None, None, Some("pill"), true, current.is_none(),
            );
            for (id, label) in options.iter().cloned() {
                seg.add_command_ex(
                    &label,
                    Some(Box::new(move || settings::set_preset_value(key, name, Some(id)))),
                    None, None, Some("pill"), true, current == Some(id),
                );
            }
        }
        page.add_separator();
        page.add_command_ex(
            t("Применить сейчас", "Apply now", "立即应用"),
            Some(Box::new(move || match crate::presets::apply_now(key) {
                Ok(Some(status)) => show_power_result(status),
                Ok(None) => show_info_box(if power::current_source() == Some(on_ac) {
                    t("Пресет применён.", "Preset applied.", "预设已应用。")
                } else {
                    t("Пресет сохранён для этого источника питания.", "Preset saved for this power source.", "预设已保存到此电源。")
                }),
                Err(err) => show_error_box(&err),
            })),
            Some(t(
                "Яркость, подсветка и частота меняются только для активного источника питания",
                "Brightness, backlight and refresh rate apply only for the active power source",
                "亮度、背光和刷新率仅应用到当前电源",
            )),
            None, Some("card"), true, false,
        );
    }
}

fn build_battery_section(menu: &mut SubMenu<'_>) {
    let current = settings::battery_protection().or_else(settings::preferred_battery_protection);
    // Two choices only (owner's decision): keep the battery at most 70 % for long hours on the
    // charger, or charge it full. HONOR's Office (70–90 %) and Travel (95–100 %) are not offered.
    let modes = [
        (BatteryMode::Home, t("До 70 %", "Up to 70%", "至 70%")),
        (BatteryMode::Disabled, t("До 100 %", "Up to 100%", "至 100%")),
    ];

    // Health from the battery driver: full-charge vs design capacity and cycles.
    let health = crate::hw::battery_health::read().map(|h| {
        let wh = |mwh: u32| format!("{:.1}", f64::from(mwh) / 1000.0);
        let cycles = h
            .cycles
            .map(|c| format!(" · {c} {}", cycles_word(c)))
            .unwrap_or_default();
        let trend = crate::hw::battery_alerts::wear_trend(h.design_mwh)
            .map(|(months, delta)| format!(" · {} {months} {}: {delta:+}%", t("за", "in", "近"), t("мес.", "mo", "个月")))
            .unwrap_or_default();
        format!(
            "{}% · {} {} {} {}{cycles}{trend}",
            h.percent(),
            wh(h.full_mwh),
            t("из", "of", "/"),
            wh(h.design_mwh),
            t("Вт·ч", "Wh", "Wh"),
        )
    });
    menu.add_item(
        t("Лимит заряда", "Charge limit", "充电上限"),
        None,
        false,
        false,
        health.as_deref().map(|h| format!("{} {h}", t("Здоровье:", "Health:", "健康度："))).as_deref(),
    );
    let mut grid = menu.add_container("", "segment");
    for (mode, label) in modes {
        grid.add_command_ex(
            label,
            Some(Box::new(move || match apply_battery_mode_and_save(mode) {
                Ok(()) => crate::osd::show(Icon::Battery, &format!("{} {label}", t("Заряд", "Charge", "充电")), None),
                Err(err) => {
                    crate::log::error_with("Could not start battery configuration", &err);
                    show_error_box(&err.to_string());
                }
            })),
            None,
            None,
            Some("pill"),
            true,
            current == Some(mode),
        );
    }
    let smart = settings::smart_charge_enabled();
    menu.add_command_ex(
        t("Умная зарядка", "Smart charging", "智能充电"),
        Some(Box::new(move || {
            settings::set_smart_charge_enabled(!smart);
            if smart {
                crate::hw::smart_charge::release();
            } else {
                crate::presets::start();
            }
        })),
        Some(if settings::smart_charge_holding() {
            t(
                "Сейчас держим 70–90%: ноутбук долго на зарядке",
                "Holding 70–90% now: the laptop has been on the charger for a long time",
                "正在保持 70–90%：已长时间接通电源",
            )
        } else {
            t(
                "После 3 ч на зарядке держать 70–90%, пока вы не отключите зарядку",
                "After 3 h on the charger, hold 70–90% until you unplug",
                "接通电源 3 小时后保持 70–90%，拔下电源后恢复",
            )
        }),
        None,
        Some("switch"),
        true,
        smart,
    );
    let once = settings::full_charge_once();
    let limited = current.is_some_and(|m| m != BatteryMode::Disabled);
    if crate::hw::battery_alerts::restore_pending() {
        add_charge_recovery_action(menu);
    } else if once || limited {
        menu.add_command_ex(
            t("Зарядить до 100% один раз", "Charge to 100% once", "单次充满 100%"),
            Some(Box::new(move || {
                if once {
                    std::thread::spawn(|| crate::hw::battery_alerts::end_full_charge(false));
                } else {
                    match crate::hw::battery_alerts::start_full_charge() {
                        Ok(()) => crate::osd::show(Icon::Battery, t("Заряжаем до 100%", "Charging to 100%", "正在充至 100%"), None),
                        Err(err) => show_info_box(&err),
                    }
                }
            })),
            Some(if once {
                t(
                    "Лимит снят до полного заряда или отключения зарядки",
                    "The limit is lifted until the battery is full or you unplug",
                    "充满或拔下电源前不限制",
                )
            } else {
                t("Перед поездкой: потом лимит вернётся сам", "Before a trip: the limit comes back by itself", "出行前使用，之后自动恢复上限")
            }),
            None, Some("switch"), true, once,
        );
    }
    let notices = settings::charge_notices_enabled();
    menu.add_command_ex(
        t("Уведомления о заряде", "Charge notices", "电量提示"),
        Some(Box::new(move || settings::set_charge_notices_enabled(!notices))),
        Some(t(
            "Когда заряд дошёл до лимита, осталось 20% и сколько ушло во сне",
            "When charging reaches the limit, at 20% left and the charge used asleep",
            "充到上限、剩余 20% 以及睡眠耗电时提示",
        )),
        None, Some("switch"), true, notices,
    );
}

/// Drivers → Device check: outcomes already collected by the on-demand diagnostic worker.
fn build_device_check(menu: &mut SubMenu<'_>) {
    use crate::hw::device_check::{self, Group, Operation, Status, TOTAL_CHECKS};
    use crate::hw::devices::{self, Radio};
    let report = device_check::snapshot();
    let problem_count = report.problems.len() + report.checks.iter().filter(|check| check.outcome.status == Status::Problem).count();
    let summary = match report.active {
        Some(Operation::Scan) => format!("{} {}/{TOTAL_CHECKS}", t("Проверка", "Checking", "正在检查"), report.checks.len()),
        Some(Operation::Internet) => t("Проверка интернета", "Checking internet access", "正在检查互联网连接").to_string(),
        None if report.cancelled => t("Проверка отменена", "Check cancelled", "检查已取消").to_string(),
        None if problem_count > 0 => format!("{} {problem_count}", t("Результатов с проблемами", "Results with problems", "发现问题的结果")),
        None if report.finished_at.is_some() => t("Есть результаты проверки", "Results are available", "已有检查结果").to_string(),
        None => t("Проверка ещё не запущена", "Check has not run yet", "尚未运行检查").to_string(),
    };
    let badge = (problem_count != 0).then(|| problem_count.to_string());
    let idle = report.active.is_none();
    menu.add_separator();
    let mut page = menu.add_submenu_ex(
        t("Проверка устройств", "Device check", "设备检查"),
        Some(&summary),
        badge.as_deref(),
        Some("collection"),
    );
    if report.active == Some(Operation::Scan) {
        page.add_command(
            if report.cancelled {
                t("Отменяем проверку…", "Cancelling…", "正在取消检查…")
            } else {
                t("Отменить проверку", "Cancel check", "取消检查")
            },
            Some(Box::new(device_check::cancel)),
            Some(&format!("{}/{TOTAL_CHECKS}", report.checks.len())),
            Some("card"),
            !report.cancelled,
            false,
        );
    } else {
        page.add_command(
            t("Запустить проверку", "Run check", "运行检查"),
            Some(Box::new(|| {
                if !device_check::begin(Operation::Scan) {
                    show_error_box(t("Не удалось запустить проверку.", "Could not start the check.", "无法开始检查。"));
                }
            })),
            Some(t("Оборудование и параметры Windows", "Hardware and Windows settings", "硬件和 Windows 设置")),
            Some("cta"), idle, false,
        );
    }
    if let Some((hour, minute, second)) = report.finished_at {
        let time = format!("{hour:02}:{minute:02}:{second:02}");
        page.add_item(
            t("Последняя проверка", "Last check", "上次检查"),
            None, false, false, Some(&time),
        );
    }
    if let Some(status) = report.pnp {
        let help = match status {
            Status::Passed => t("Windows не сообщила о проблемах", "Windows reported no device problems", "Windows 未报告设备问题"),
            Status::Problem => t("Откройте устройство для перезапуска или отката драйвера", "Open a device to restart it or roll back its driver", "打开设备以重新启动或回退驱动"),
            _ => t("Windows не вернула статус всех устройств", "Windows did not return the status of every device", "Windows 未返回所有设备的状态"),
        };
        page.add_command_ex(t("Диспетчер устройств", "Device Manager", "设备管理器"), None,
            Some(&format!("{} · {help}", status.label())), None, Some("banner"), false, false);
    }
    if !report.problems.is_empty() {
        page.add_item(
            t("Устройства с ошибками", "Devices with a problem", "异常设备"),
            None, false, false, None,
        );
        for device in &report.problems {
            add_problem_device(&mut page, device, idle);
        }
    }
    for group in Group::ALL {
        let checks: Vec<_> = report.checks.iter().filter(|check| check.group == group).collect();
        if checks.is_empty() {
            continue;
        }
        let count = checks.len().to_string();
        let mut group_page = page.add_submenu_ex(group.label(), None, Some(&count), Some("collection"));
        for check in checks {
            let status = check.outcome.status;
            let status_text = status.label();
            let help = check.outcome.note.as_deref().map_or_else(|| status_text.to_string(), |note| format!("{status_text} · {note}"));
            group_page.add_item(check.title, None, false, false, Some(&help));
            if let Some(manual) = check.manual {
                if report.manual == Some(manual) {
                    group_page.add_item(manual.prompt(), None, false, false, None);
                    for (label, passed) in [
                        (t("Да", "Yes", "是"), true),
                        (t("Нет", "No", "否"), false),
                    ] {
                        group_page.add_command(label, Some(Box::new(move || device_check::confirm(manual, passed))), None, Some("card"), idle, false);
                    }
                } else if status == Status::Interactive {
                    group_page.add_command(
                        t("Запустить тест", "Start test", "运行测试"),
                        Some(Box::new(move || device_check::start_manual(manual))),
                        Some(manual.prompt()), Some("card"), idle, false,
                    );
                }
            }
        }
    }
    page.add_separator();
    let internet = report.internet.as_ref().and_then(|outcome| outcome.note.as_deref());
    page.add_command(
        t("Проверить интернет", "Check internet access", "检查互联网连接"),
        Some(Box::new(|| {
            if !device_check::begin(Operation::Internet) {
                show_error_box(t("Не удалось запустить проверку.", "Could not start the check.", "无法开始检查。"));
            }
        })),
        internet.or(Some(t("Отдельный HTTPS-запрос к Microsoft", "Separate HTTPS request to Microsoft", "向 Microsoft 发送单独的 HTTPS 请求"))),
        Some("card"), idle, false,
    );
    if let Some(ssd) = report.ssd {
        page.add_separator();
        let state = if ssd.warning || ssd.media_errors > 0 || ssd.used_percent >= 90 {
            t("Требует внимания", "Needs attention", "需要注意")
        } else {
            t("В порядке", "Good", "良好")
        };
        page.add_item(
            &format!("SSD · {}", ssd.model),
            None, false, false,
            Some(&format!(
                "{state} · {} {}% · {} · {:.1} {} · {} {}",
                t("износ", "wear", "磨损"), ssd.used_percent,
                ssd.temperature_c.map_or_else(|| "—".to_string(), |temperature| format!("{temperature} °C")), ssd.written_tb,
                t("ТБ записано", "TB written", "TB 已写入"), ssd.power_on_hours, t("ч работы", "h on", "小时通电"),
            )),
        );
    }
    page.add_separator();
    page.add_item(t("Починка", "Repair", "修复"), None, false, false, None);
    for (radio, label, help) in [
        (
            Radio::Bluetooth,
            t("Перезапустить Bluetooth", "Restart Bluetooth", "重启蓝牙"),
            t("Если мышь, наушники или телефон не подключаются", "When a mouse, headphones or a phone will not connect", "鼠标、耳机或手机无法连接时"),
        ),
        (
            Radio::WiFi,
            t("Перезапустить Wi-Fi", "Restart Wi-Fi", "重启 Wi-Fi"),
            t("Если сеть не находится или постоянно отключается", "When networks are not found or keep dropping", "找不到网络或频繁断开时"),
        ),
    ] {
        let key = format!("radio/{radio:?}");
        let armed = is_armed(&key);
        page.add_command_ex(
            label,
            Some(Box::new(move || {
                // The connection drops for a few seconds: ask once more.
                if !confirmed(&key) {
                    return;
                }
                let result = devices::restart_radio(radio);
                report_repair(label, result);
            })),
            Some(if armed { t("Нажмите ещё раз: связь пропадёт на несколько секунд", "Click again: the connection drops for a few seconds", "再次点击：连接将中断几秒") } else { help }),
            None,
            None,
            idle,
            false,
        );
    }
    page.add_separator();
    let mut row = page.add_container("", "row-2");
    row.add_command_ex(
        t("Отчёт о системе", "System report", "系统报告"),
        Some(Box::new(|| match crate::report::copy_to_clipboard(&crate::report::build()) {
            Ok(()) => crate::osd::show(Icon::Display, t("Отчёт скопирован", "Report copied", "报告已复制"), None),
            Err(err) => show_error_box(&err),
        })),
        Some(t("Скопировать для поддержки или GitHub", "Copy for support or GitHub", "复制以便提交支持或 GitHub")),
        None, Some("card"), true, false,
    );
    row.add_command_ex(
        t("Журнал GrandHonor", "GrandHonor log", "GrandHonor 日志"),
        Some(Box::new(|| crate::unelevated::open(&crate::log::log_path().display().to_string()))),
        Some(t("Что GrandHonor делал и какие были ошибки", "What GrandHonor did and any errors", "GrandHonor 的操作与错误")),
        None, Some("card"), true, false,
    );
    page.add_command_ex(
        t("Найти новое оборудование", "Scan for hardware changes", "扫描硬件改动"),
        Some(Box::new(|| {
            let ok = devices::rescan();
            if ok {
                crate::osd::show(Icon::Display, t("Оборудование обновлено", "Hardware rescanned", "已重新扫描硬件"), None);
            } else {
                show_error_box(t("Не удалось обновить список оборудования.", "Could not scan for hardware changes.", "无法扫描硬件改动。"));
            }
        })),
        Some(t(
            "Как в диспетчере устройств: Windows заново ищет устройства и драйверы",
            "As in Device Manager: Windows looks for devices and drivers again",
            "与设备管理器相同：Windows 重新查找设备与驱动",
        )),
        None,
        None,
        idle,
        false,
    );
}

fn add_problem_device(page: &mut SubMenu<'_>, device: &crate::hw::devices::Device, idle: bool) {
    use crate::hw::devices;
    let help = format!("{} {}: {}", t("Код", "Code", "代码"), device.problem, devices::problem_text(device.problem));
    let mut dev = page.add_submenu_with_id(&format!("device/{}", device.instance_id),
        &device.name, Some(&help), None, Some("driver"));
    let repairable = idle && !device.instance_id.is_empty();
    let (id, name) = (device.instance_id.clone(), device.name.clone());
    dev.add_command_ex(
        t("Перезапустить устройство", "Restart the device", "重启设备"),
        Some(Box::new(move || {
            let result = devices::restart_device(&id);
            report_repair(&name, result);
        })),
        Some(t("Как отключить и включить в диспетчере устройств", "Like disable and enable in Device Manager", "相当于在设备管理器中禁用再启用")),
        None, Some("card"), repairable, false,
    );
    let (id, name) = (device.instance_id.clone(), device.name.clone());
    let key = format!("rollback/{id}");
    let armed = is_armed(&key);
    dev.add_command_ex(
        t("Откатить драйвер", "Roll back driver", "回退驱动程序"),
        Some(Box::new(move || {
            if !confirmed(&key) {
                return;
            }
            let result = devices::rollback_driver(&id);
            report_repair(&name, result);
        })),
        Some(if armed {
            t("Нажмите ещё раз, чтобы откатить", "Click again to roll back", "再次点击以回退")
        } else {
            t("Вернуть драйвер, стоявший до последнего обновления", "Go back to the driver used before the last update", "恢复上次更新前的驱动程序")
        }),
        None, Some("danger"), repairable, false,
    );
}

fn report_repair(name: &str, result: Result<bool, String>) {
    match result {
        Ok(false) => crate::osd::show(Icon::Display, &format!("{name}: {}", t("перезапущено", "restarted", "已重启")), None),
        Ok(true) => show_info_box(&format!(
            "{name}: {}",
            t(
                "перезапуск завершится после перезагрузки Windows.",
                "the restart completes after Windows restarts.",
                "重启 Windows 后完成。",
            )
        )),
        Err(err) => show_error_box(&format!("{name}: {err}")),
    }
}

fn build_hdr_section(menu: &mut SubMenu<'_>) {
    use crate::hw::display_hdr::{self, Policy};
    let Some(state) = display_hdr::status().filter(|state| state.supported) else { return };
    let mut page = menu.add_submenu_ex(
        "HDR",
        Some(if state.active {
            t("Активен", "Active", "已启用")
        } else if state.enabled {
            t("Включён, но не активен", "On, currently inactive", "已打开，当前未生效")
        } else {
            t("Выключен", "Off", "已关闭")
        }),
        None, Some("collection"),
    );
    page.add_command_ex(
        t("Использовать HDR", "Use HDR", "使用 HDR"),
        Some(Box::new(move || {
            if let Err(err) = display_hdr::set_manual(!state.enabled) {
                show_error_box(&err);
            }
        })),
        Some(if state.limited {
            t("Текущий режим ограничен Windows", "Windows limits the current mode", "当前模式受 Windows 限制")
        } else {
            t("На встроенном экране", "On the built-in display", "用于内置显示屏")
        }),
        None, Some("switch"), state.enabled || !state.limited, state.enabled,
    );
    page.add_separator();
    page.add_item(t("Включать автоматически", "Turn on automatically", "自动启用"), None, false, false, None);
    let selected = display_hdr::policy();
    let mut bar = page.add_container("", "segment");
    for (policy, label) in [
        (Policy::Manual, t("Вручную", "Manually", "手动")),
        (Policy::Ac, t("От зарядки", "On the charger", "接通电源")),
        (Policy::Programs, t("В программах", "In apps", "在应用中")),
    ] {
        bar.add_command_ex(label, Some(Box::new(move || display_hdr::set_policy(policy))), None, None, Some("pill"), true, selected == policy);
    }
    if selected == Policy::Programs {
        let apps = settings::hdr_programs();
        for app in &apps {
            let rest = apps.iter().filter(|current| *current != app).cloned().collect::<Vec<_>>();
            page.add_command_ex(
                app,
                Some(Box::new(move || {
                    if settings::set_hdr_programs(&rest) {
                        crate::hw::app_profiles::settings_changed();
                    } else {
                        show_error_box(t("Не удалось сохранить список программ.", "Could not save the app list.", "无法保存应用列表。"));
                    }
                })),
                None, Some(t("Убрать", "Remove", "移除")), Some("card"), true, false,
            );
        }
        page.add_command_ex(
            t("Добавить программу…", "Add an app…", "添加应用…"),
            Some(Box::new(move || {
                match crate::drivers::transfer::open_file_dialog(
                    t("Программа для HDR", "App for HDR", "使用 HDR 的应用"),
                    t("Программы", "Programs", "程序"),
                    "*.exe",
                ) {
                    Ok(Some(path)) => {
                        let Some(name) = path.file_name().and_then(|name| name.to_str()).map(str::to_ascii_lowercase) else { return };
                        let mut list = settings::hdr_programs();
                        if !list.contains(&name) {
                            list.push(name);
                            if settings::set_hdr_programs(&list) {
                                crate::hw::app_profiles::settings_changed();
                            } else {
                                show_error_box(t("Не удалось сохранить список программ.", "Could not save the app list.", "无法保存应用列表。"));
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(err) => show_error_box(&err),
                }
            })),
            None, None, Some("card"), true, false,
        );
    }
    page.add_separator();
    page.add_item(t("Обычное изображение", "SDR content", "SDR 内容"), None, false, false, None);
    let gamma = crate::hw::hdr_tone::enabled();
    page.add_command_ex(
        t("Более тёмные тени · гамма 2.2", "Darker shadows · gamma 2.2", "加深暗部 · Gamma 2.2"),
        Some(Box::new(move || {
            if let Err(err) = crate::hw::hdr_tone::set_enabled(!gamma) {
                show_error_box(&err);
            }
        })),
        Some(t(
            "Экспериментальная тоновая коррекция поверх установленной HDR-калибровки. Делает тени темнее и может изменить HDR-контент. Это предпочтение изображения, а не измерение точности экрана",
            "Experimental tone adjustment on top of an installed HDR calibration. Darkens shadows and can affect HDR content too. This is a picture preference, not a measured display calibration",
            "基于已安装 HDR 校准的实验性色调调整。加深暗部，也可能改变 HDR 内容。这是画面偏好设置，并非实测显示校准",
        )),
        None, Some("switch"), gamma || (state.active && crate::hw::hdr_tone::calibration_available()), gamma,
    );
    let tone_error = crate::hw::hdr_tone::recovery_status();
    if let Some(error) = &tone_error {
        page.add_command_ex(t("Цветовой профиль требует внимания", "Colour profile needs attention", "颜色配置需要处理"),
            None, Some(error), None, Some("banner"), false, false);
    }
    if tone_error.is_some() || (!gamma && (settings::hdr_gamma_profile().is_some() || settings::hdr_gamma_base().is_some())) {
        page.add_command_ex(t("Повторить изменение профиля", "Retry the profile change", "重试配置更改"),
            Some(Box::new(crate::hw::hdr_tone::retry_pending)),
            Some(t("Повторяет выбранное состояние. При выключенной коррекции восстанавливает прежнюю калибровку, сохраняя внешние изменения", "Retries the requested state. When correction is off, restores the previous calibration while preserving external changes", "重试所选状态。关闭校正时恢复之前的校准，并保留外部更改")),
            None, Some("card"), true, false);
        page.set_last_key("hdr-tone-recovery");
    }
    if state.active {
        if let Some(white) = crate::hw::hdr_tone::sdr_white_nits() {
            use crate::hw::hdr_tone::{WHITE_MAX, WHITE_MIN, WHITE_STEP};
            page.add_item(
                t("Яркость SDR при HDR", "SDR brightness in HDR", "HDR 下的 SDR 亮度"),
                None, false, false,
                Some(t("Уровень белого, заданный Windows. Меняется при перетаскивании; это не измерение яркости матрицы", "The white level requested by Windows. Updates while dragging; it is not a measurement of panel luminance", "Windows 请求的白电平。拖动时更新，并非面板亮度的实测值")),
            );
            let nearest = (white.clamp(WHITE_MIN, WHITE_MAX) - WHITE_MIN + WHITE_STEP / 2) / WHITE_STEP * WHITE_STEP + WHITE_MIN;
            let mut slider = page.add_submenu_ex("", None,
                Some(&format!("{white} {}", t("нит", "nits", "尼特"))), Some("slider-live"));
            for nits in (WHITE_MIN..=WHITE_MAX).step_by(WHITE_STEP as usize) {
                let label = match nits {
                    WHITE_MIN => t("Темнее", "Dimmer", "较暗"),
                    WHITE_MAX => t("Ярче", "Brighter", "较亮"),
                    _ => "",
                };
                slider.add_command_ex(
                    label,
                    Some(Box::new(move || {
                        let result = if live_slider_preview() { crate::hw::hdr_tone::preview_sdr_white_nits(nits) }
                            else { crate::hw::hdr_tone::set_sdr_white_nits(nits) };
                        if let Err(err) = result {
                            show_error_box(&err);
                        }
                    })),
                    None, Some(&format!("{nits} {}", t("нит", "nits", "尼特"))), None, true, nearest == nits,
                );
                slider.set_last_key(&nits.to_string());
            }
        }
    }
    page.add_separator();
    page.add_item(t("Калибровка HDR", "HDR calibration", "HDR 校准"), None, false, false, None);
    let (profiles, current) = display_hdr::calibration_profiles();
    for profile in profiles {
        let chosen = current.as_ref().is_some_and(|name| name.eq_ignore_ascii_case(&profile));
        let name = std::path::Path::new(&profile).file_stem().and_then(|name| name.to_str()).unwrap_or(&profile).to_string();
        page.add_command_ex(
            &name,
            Some(Box::new(move || {
                if let Err(err) = display_hdr::select_calibration(&profile) {
                    show_error_box(&err);
                }
            })),
            None, chosen.then(|| t("Активен", "Active", "当前")), Some("card"), true, chosen,
        );
    }
    page.add_command_ex(
        t("Открыть параметры HDR Windows", "Open Windows HDR settings", "打开 Windows HDR 设置"),
        Some(Box::new(|| crate::unelevated::open("ms-settings:display-hdr"))),
        Some(t("Калибровка, яркость SDR и Auto HDR", "Calibration, SDR brightness and Auto HDR", "校准、SDR 亮度和自动 HDR")),
        None, Some("card"), true, false,
    );
}

fn build_oled_section(menu: &mut SubMenu<'_>, update_tray: Arc<dyn Fn() + Send + Sync>) {
    use crate::hw::display;
    let mut page = menu.add_submenu_ex(
        t("Защита экрана", "Screen care", "屏幕保护"),
        Some(t("Яркость, простой и панель задач", "Brightness, idle and taskbar", "亮度、空闲和任务栏")),
        None, Some("collection"),
    );
    if display::built_in_active() {
        let brightness = crate::hw::wmi::display_brightness();
        let summary = brightness.map(|value| format!("{value}%"));
        page.add_item(t("Яркость встроенного экрана", "Built-in display brightness", "内置屏幕亮度"), None, false, false, summary.as_deref());
        if brightness.is_some() {
            let mut options = page.add_container("", "slider");
            for value in 0..=100 {
                let label = if value == 0 { "0%" } else if value == 100 { "100%" } else { "" };
                options.add_command_ex(label, Some(Box::new(move || {
                    if !crate::hw::wmi::set_wmi_brightness(value) {
                        show_error_box(t("Не удалось изменить яркость.", "Could not change brightness.", "无法更改亮度。"));
                    }
                })), None, None, None, true, brightness == Some(value));
                options.set_last_key(&value.to_string());
            }
        }
    }
    if let Some((ac, dc)) = display::display_timeouts() {
        page.add_separator();
        page.add_item(t("Отключать экран при простое", "Turn off display when idle", "空闲时关闭屏幕"), None, false, false,
            Some(t("Для текущей схемы питания Windows", "For the current Windows power plan", "适用于当前 Windows 电源计划")));
        for (on_ac, current) in [(true, ac), (false, dc)] {
            let Some(current) = current else { continue };
            let current_label = timeout_label(current);
            let mut options = page.add_submenu_ex(
                if on_ac { t("От зарядки", "On the charger", "接通电源") } else { t("От батареи", "On battery", "使用电池") },
                None, Some(&current_label), Some("collection"),
            );
            let mut times = vec![60, 120, 180, 300, 600, 900];
            if current != 0 && !times.contains(&current) {
                times.push(current);
                times.sort_unstable();
            }
            times.push(0);
            for seconds in times {
                options.add_command_ex(&timeout_label(seconds), Some(Box::new(move || {
                    if !display::set_display_timeout(on_ac, seconds) {
                        show_error_box(t("Не удалось изменить время отключения экрана.", "Could not change the display timeout.", "无法更改屏幕关闭时间。"));
                    }
                })), None, None, Some("card"), true, current == seconds);
            }
        }
    }
    page.add_separator();
    page.add_command_ex(
        t("Параметры панели задач", "Taskbar settings", "任务栏设置"),
        Some(Box::new(|| crate::unelevated::open("ms-settings:taskbar"))),
        Some(if display::taskbar_auto_hidden() {
            t("Автоскрытие включено", "Auto-hide is on", "自动隐藏已启用")
        } else {
            t("Панель задач не скрывается", "The taskbar does not auto-hide", "任务栏不会自动隐藏")
        }),
        None, Some("card"), true, false,
    );
    let monochrome = settings::monochrome_tray();
    page.add_command_ex(
        t("Монохромный значок GrandHonor", "Monochrome GrandHonor icon", "GrandHonor 单色图标"),
        Some(Box::new(move || {
            settings::set_monochrome_tray(!monochrome);
            update_tray();
        })),
        Some(t("Без цветного ободка и с прозрачным фоном", "Transparent background without the accent outline", "透明背景，无强调色描边")),
        None, Some("switch"), true, monochrome,
    );
    page.add_command_ex(
        t("Монохромный значок ярлыка…", "Monochrome shortcut icon…", "快捷方式单色图标…"),
        Some(Box::new(|| {
            let path = std::env::current_exe().ok().map(|path| path.with_file_name("GrandHonor.Panel.exe"));
            let Some(path) = path.filter(|path| path.is_file()) else {
                show_error_box(t("Панель GrandHonor не найдена.", "The GrandHonor panel was not found.", "找不到 GrandHonor 控制面板。"));
                return;
            };
            if let Some(expected) = option_env!("GRANDHONOR_PANEL_HASH").filter(|hash| !hash.is_empty())
                && !crate::drivers::trust::compute_sha256_hex(&path).is_ok_and(|hash| hash.eq_ignore_ascii_case(expected))
            {
                show_error_box(t("Файл панели не соответствует сборке.", "The panel file does not match this build.", "控制面板文件与此版本不匹配。"));
                return;
            }
            crate::unelevated::open_with(
                &path.to_string_lossy(),
                &format!("--shortcut-icon {}", grandhonor_core::locale::language().code()),
            );
        })),
        Some(t("Выберите ярлык повторно, чтобы вернуть исходный значок", "Choose the shortcut again to restore its original icon", "再次选择快捷方式以恢复原图标")),
        None, Some("card"), true, false,
    );
}

#[allow(dead_code)]
fn build_tray_metrics_section(menu: &mut SubMenu<'_>, update: Arc<dyn Fn() + Send + Sync>) {
    let selected = settings::tray_metrics();
    let mut page = menu.add_submenu_ex(
        t("Показания в трее", "Tray readings", "托盘读数"),
        Some(if selected == 0 { t("Выключены", "Off", "已关闭") } else { t("Включены", "On", "已开启") }),
        None, Some("collection"),
    );
    page.add_item(
        t("Значки датчиков", "Sensor icons", "传感器图标"),
        None, false, false, Some(t("Выберите значки и закрепите их в панели задач Windows", "Choose icons and pin them to the Windows taskbar", "选择图标并将其固定到 Windows 任务栏")),
    );
    for (index, metric) in crate::tray_metrics::LABELS.iter().enumerate() {
        let bit = 1 << index;
        let update = update.clone();
        page.add_command_ex(
            t(metric.0, metric.1, metric.2),
            Some(Box::new(move || {
                settings::toggle_tray_metric(bit);
                update();
            })),
            None, None, Some("switch"), true, selected & bit != 0,
        );
    }
}

fn timeout_label(seconds: u32) -> String {
    match seconds {
        0 => t("Никогда", "Never", "从不").into(),
        n if n % 60 == 0 => format!("{} {}", n / 60, t("мин", "min", "分钟")),
        n => format!("{n} {}", t("с", "s", "秒")),
    }
}

/// Display → Contrast of the whole picture in the display hardware.
fn build_clarity_section(menu: &mut SubMenu<'_>) {
    use crate::hw::display_tune;
    let hdr = crate::hw::display_hdr::any_hdr_active();
    menu.add_separator();
    let contrast = settings::display_contrast();
    menu.add_item(
        t("Контраст", "Contrast", "对比度"), None, false, false,
        Some(if hdr {
            t("Приостановлен, пока включён HDR", "Paused while HDR is on", "HDR 开启时暂停")
        } else {
            t("Меняет тоновую кривую встроенного экрана через таблицу гаммы Windows. При HDR приостанавливается",
              "Changes the built-in display's tone curve through the Windows gamma table. Paused while HDR is active",
              "通过 Windows Gamma 表更改内置屏幕色调曲线。HDR 启用时暂停")
        }),
    );
    let mut seg = menu.add_container("", "segment");
    for (value, label) in [(0u32, t("Выкл.", "Off", "关")), (1, t("Слабый", "Light", "轻")), (2, t("Средний", "Medium", "中")), (3, t("Сильный", "Strong", "强"))] {
        seg.add_command_ex(
            label,
            Some(Box::new(move || {
                if display_tune::set_contrast(value) {
                    settings::set_display_contrast(value);
                    crate::osd::show(Icon::Display, &format!("{}: {label}", t("Контраст", "Contrast", "对比度")), None);
                } else {
                    show_error_box(t("Windows не принял кривую контраста.", "Windows did not accept the contrast curve.", "Windows 未接受对比度曲线。"));
                }
            })),
            None, None, Some("pill"), !hdr, contrast == value,
        );
    }
}
fn build_display_filter_section(menu: &mut SubMenu<'_>) {
    use settings::{ColorProfile, DisplayFilter};
    menu.add_separator();
    if crate::hw::display_hdr::any_hdr_active() {
        menu.add_item(
            t("Комфорт для глаз", "Eye comfort", "护眼"),
            None, false, false,
            Some(t("Цветовые фильтры приостановлены, пока включён HDR", "Colour filters are paused while HDR is on", "HDR 开启时暂停色彩滤镜")),
        );
        build_eye_breaks_section(menu);
        return;
    }
    // sRGB and P3 are computed from the measured primaries of the ZQC-P panel: on another
    // model they would shift colours, so the choice is offered only there.
    if crate::hw::display_filter::profile_supported() && crate::hw::display::built_in_only() {
        let profile = settings::color_profile();
        let profile_help = match profile {
            ColorProfile::Native => t(
                "Полный цветовой охват панели: ярко и насыщенно",
                "The panel's full gamut: vivid and saturated",
                "面板原生色域：鲜艳饱和",
            ),
            ColorProfile::Srgb => t(
                "Преобразование к sRGB по данным модели экрана. Точность конкретной панели не измерена",
                "An sRGB transform based on display-model data. This panel's colour accuracy has not been measured",
                "基于屏幕型号数据的 sRGB 转换。当前面板的色彩准确性尚未测量",
            ),
            ColorProfile::DisplayP3 => t(
                "Широкий охват, как у экранов Apple (Display P3)",
                "Wide gamut, as on Apple displays (Display P3)",
                "与 Apple 显示屏一致的广色域（Display P3）",
            ),
        };
        menu.add_item(t("Цветовой профиль", "Colour profile", "色彩配置"), None, false, false, Some(profile_help));
        let mut profiles = menu.add_container("", "segment");
        for (choice, label) in [
            (ColorProfile::Native, t("Яркий", "Vivid", "鲜艳")),
            (ColorProfile::Srgb, "sRGB"),
            (ColorProfile::DisplayP3, "P3"),
        ] {
            profiles.add_command_ex(
                label,
                Some(Box::new(move || {
                    settings::set_color_profile(choice);
                    crate::hw::display_filter::apply_saved();
                })),
                None, None, Some("pill"), true, profile == choice,
            );
        }
    }
    menu.add_separator();
    let current = settings::display_filter();
    let help = match current {
        DisplayFilter::Off => t(
            "Цвета экрана без изменений",
            "Screen colours unchanged",
            "屏幕颜色不做调整",
        ),
        DisplayFilter::EyeComfort => t(
            "Меньше синего света для вечера и долгой работы",
            "Less blue light for evenings and long sessions",
            "减少蓝光，适合夜间与长时间使用",
        ),
        DisplayFilter::Ebook => t(
            "Тёплый монохром для чтения; оттенок меняется со временем суток",
            "Warm monochrome for reading; the tint follows the time of day",
            "暖色单色阅读模式，色调随时间变化",
        ),
        DisplayFilter::Comfort => t(
            "Чуть спокойнее насыщенность и баланс белого",
            "Slightly calmer saturation and white balance",
            "略微降低饱和度，柔和白平衡",
        ),
    };
    menu.add_item(t("Комфорт для глаз", "Eye comfort", "护眼"), None, false, false, Some(help));
    let mut seg = menu.add_container("", "segment");
    for (choice, label) in [
        (DisplayFilter::Off, t("Выкл.", "Off", "关闭")),
        (DisplayFilter::EyeComfort, t("Тёплый", "Warm", "护眼")),
        (DisplayFilter::Ebook, t("Книга", "E-book", "电子书")),
        (DisplayFilter::Comfort, t("Мягкий", "Soft", "舒适")),
    ] {
        seg.add_command_ex(
            label,
            Some(Box::new(move || {
                settings::set_display_filter(choice);
                crate::hw::display_filter::apply_saved();
            })),
            None, None, Some("pill"), true, current == choice,
        );
    }
    if current == DisplayFilter::EyeComfort {
        let warmth = settings::eye_warmth();
        let mut slider = menu.add_container("", "slider");
        for step in 1..=settings::WARMTH_MAX {
            let label = match step {
                1 => t("Слабее", "Subtle", "弱"),
                settings::WARMTH_MAX => t("Теплее", "Warmer", "暖"),
                _ => "",
            };
            slider.add_command_ex(
                label,
                Some(Box::new(move || {
                    settings::set_eye_warmth(step);
                    crate::hw::display_filter::apply_saved();
                })),
                None, None, None, true, warmth == step,
            );
            slider.set_last_key(&step.to_string());
        }
    }
    build_eye_breaks_section(menu);
}

fn build_eye_breaks_section(menu: &mut SubMenu<'_>) {
    menu.add_separator();
    let every = settings::break_reminder_minutes();
    menu.add_item(
        t("Отдых для глаз", "Eye breaks", "护眼休息"),
        None, false, false,
        Some(t(
            "Напомнить посмотреть вдаль на 20 секунд; пауза в работе сбрасывает отсчёт",
            "A reminder to look into the distance for 20 seconds; a break in work resets it",
            "提醒您远眺 20 秒；离开电脑会重新计时",
        )),
    );
    let mut breaks = menu.add_container("", "segment");
    for minutes in crate::hw::break_reminder::CHOICES {
        let label = if minutes == 0 {
            t("Выкл.", "Off", "关闭").to_string()
        } else {
            format!("{minutes} {}", t("мин", "min", "分钟"))
        };
        breaks.add_command_ex(
            &label,
            Some(Box::new(move || {
                settings::set_break_reminder_minutes(minutes);
                crate::hw::break_reminder::settings_changed();
            })),
            None, None, Some("pill"), true, every == minutes,
        );
    }
}

fn build_keyboard_section(menu: &mut SubMenu<'_>, schedule: Arc<BacklightScheduleService>) {
    menu.add_item(t("Яркость подсветки", "Backlight level", "背光亮度"), None, false, false, None);
    let current_level = settings::keyboard_backlight();
    let levels = [
        (BacklightLevel::Off, t("Выкл.", "Off", "关闭")),
        (BacklightLevel::Low, t("Слабая", "Weak", "弱")),
        (BacklightLevel::High, t("Сильная", "Strong", "强")),
    ];
    let mut seg = menu.add_container("", "segment");
    for (level, label) in levels {
        let sched = schedule.clone();
        seg.add_command_ex(
            label,
            Some(Box::new(move || {
                match set_backlight_level(level) {
                    Ok(()) => {
                        settings::set_keyboard_backlight(Some(level));
                        sched.set_manual_override();
                        let (icon, filled) = match level {
                            BacklightLevel::Off => (Icon::KeyboardOff, 0),
                            BacklightLevel::Low => (Icon::KeyboardLight, 1),
                            BacklightLevel::High => (Icon::KeyboardLight, 2),
                        };
                        crate::osd::show(icon, &format!("{} {label}", t("Подсветка:", "Backlight:", "背光：")), Some((filled, 2)));
                    }
                    Err(err) => {
                        crate::log::error_with("Could not change the keyboard backlight", &err);
                        show_error_box(&err.to_string());
                    }
                }
            })),
            None,
            None,
            Some("pill"),
            true,
            current_level == Some(level),
        );
    }

    menu.add_separator();
    let current_timeout = settings::keyboard_backlight_timeout();
    let current_label = timeout_label(u32::from(current_timeout));
    let mut timeout_menu = menu.add_submenu_ex(
        t("Отключать подсветку через", "Turn off backlight after", "背光关闭时间"),
        None, Some(&current_label), Some("collection"),
    );
    // The same seven choices as HONOR PC Manager (5, 10, 15, 30, 60, 300 s and never), all sent with the firmware's idle-timeout command.
    let timeouts: [(u16, &str); 7] = [
        (0, t("Никогда", "Never", "从不")),
        (5, t("5 с", "5 s", "5 秒")),
        (10, t("10 с", "10 s", "10 秒")),
        (15, t("15 с", "15 s", "15 秒")),
        (30, t("30 с", "30 s", "30 秒")),
        (60, t("1 мин", "1 min", "1 分钟")),
        (300, t("5 мин", "5 min", "5 分钟")),
    ];
    for (secs, label) in timeouts {
        timeout_menu.add_command_ex(
            label,
            Some(Box::new(move || {
                match set_backlight_timeout(secs) {
                    Ok(()) => {
                        settings::set_keyboard_backlight_timeout(secs);
                        crate::osd::show(Icon::KeyboardLight, &format!("{} {label}", t("Отключение подсветки:", "Backlight off after:", "背光关闭：")), None);
                    }
                    Err(err) => {
                        crate::log::error_with("Could not change the keyboard backlight timeout", &err);
                        show_error_box(&err.to_string());
                    }
                }
            })),
            None,
            None,
            Some("card"),
            true,
            current_timeout == secs,
        );
    }

    menu.add_separator();
    let sched_enabled = settings::backlight_schedule_enabled();
    let sched_toggle = schedule.clone();
    menu.add_command_ex(
        t("Подсветка по расписанию", "Backlight schedule", "背光计划"),
        Some(Box::new(move || {
            let on = !settings::backlight_schedule_enabled();
            settings::set_backlight_schedule_enabled(on);
            sched_toggle.settings_changed();
            let text = if on { t("Расписание подсветки включено", "Backlight schedule on", "背光计划已开启") } else { t("Расписание подсветки выключено", "Backlight schedule off", "背光计划已关闭") };
            crate::osd::show(if on { Icon::KeyboardLight } else { Icon::KeyboardOff }, text, None);
        })),
        Some(t(
            "Включает и выключает подсветку в заданные часы",
            "Turns the backlight on and off at set hours",
            "在设定时段开关键盘背光",
        )),
        None,
        Some("switch"),
        true,
        sched_enabled,
    );
    if !sched_enabled {
        return;
    }

    let on_hour = settings::backlight_on_hour();
    let off_hour = settings::backlight_off_hour();
    let mut times_row = menu.add_container("", "row-2");

    let on_badge = format!("{on_hour:02}:00");
    let mut on_sub = times_row.add_submenu_ex(
        t("Включать в", "Turn on", "开启"),
        None,
        Some(&on_badge),
        Some("time"),
    );
    let mut on_grid = on_sub.add_container("", "grid-hours");
    for h in 0..24u32 {
        let sched_h = schedule.clone();
        on_grid.add_command_ex(
            &format!("{h:02}:00"),
            Some(Box::new(move || {
                settings::set_backlight_on_hour(h);
                sched_h.settings_changed();
            })),
            None,
            None,
            Some("pill"),
            true,
            h == on_hour,
        );
    }

    let off_badge = format!("{off_hour:02}:00");
    let mut off_sub = times_row.add_submenu_ex(
        t("Выключать в", "Turn off", "关闭"),
        None,
        Some(&off_badge),
        Some("time"),
    );
    let mut off_grid = off_sub.add_container("", "grid-hours");
    for h in 0..24u32 {
        let sched_h = schedule.clone();
        off_grid.add_command_ex(
            &format!("{h:02}:00"),
            Some(Box::new(move || {
                settings::set_backlight_off_hour(h);
                sched_h.settings_changed();
            })),
            None,
            None,
            Some("pill"),
            true,
            h == off_hour,
        );
    }

    menu.add_item(
        t("Яркость по расписанию", "Scheduled level", "计划亮度"),
        None,
        false,
        false,
        None,
    );
    let sched_level = settings::backlight_schedule_level();
    let mut sched_lvl_seg = menu.add_container("", "segment");
    for (level, label) in [
        (BacklightLevel::Low, t("Слабая", "Weak", "弱")),
        (BacklightLevel::High, t("Сильная", "Strong", "强")),
    ] {
        let sched_l = schedule.clone();
        sched_lvl_seg.add_command_ex(
            label,
            Some(Box::new(move || {
                settings::set_backlight_schedule_level(level);
                sched_l.settings_changed();
            })),
            None,
            None,
            Some("pill"),
            true,
            sched_level == level,
        );
    }
}

/// Keyboard → Keys: actions for the Copilot and YOYO keys (hotkeys.rs).
fn build_keys_section(menu: &mut SubMenu<'_>) {
    use crate::hotkeys::{self, Action};
    menu.add_separator();
    menu.add_item(
        t("Клавиши", "Keys", "按键"),
        None, false, false,
        Some(t("Что делают клавиши Copilot и YOYO", "What the Copilot and YOYO keys do", "Copilot 键与 YOYO 键的功能")),
    );
    for (key, title) in [
        (hotkeys::COPILOT, t("Клавиша Copilot", "Copilot key", "Copilot 键")),
        (hotkeys::YOYO, t("Клавиша YOYO (F11)", "YOYO key (F11)", "YOYO 键 (F11)")),
    ] {
        let current = hotkeys::action(key);
        let app = hotkeys::app_name(key);
        let app_path = settings::key_app(key);
        let badge = match (current, &app) {
            (Action::App, Some(name)) => name.clone(),
            _ => current.label().to_string(),
        };
        let yoyo_help = (key == hotkeys::YOYO).then(|| t(
            "Назначение действует на обычную F11, в том числе на внешней клавиатуре",
            "An assignment also remaps regular F11, including on an external keyboard",
            "分配操作也会重新映射普通 F11，包括外接键盘上的 F11",
        ));
        let mut page = menu.add_submenu_ex(title, yoyo_help, Some(&badge), Some("keyboard"));
        for choice in Action::ALL {
            let confirm_yoyo = key == hotkeys::YOYO && current == Action::Default && choice != Action::Default;
            let confirmation = format!("yoyo/{}", choice.code());
            let help = if confirm_yoyo && is_armed(&confirmation) {
                Some(t("Нажмите ещё раз, чтобы переназначить F11", "Click again to remap F11", "再次点击以重新映射 F11"))
            } else { match choice {
                Action::Default if key == hotkeys::COPILOT => Some(t("Открывает Copilot или то, что выбрано в Параметрах Windows", "Opens Copilot or what Windows Settings say", "打开 Copilot 或 Windows 设置中所选项")),
                Action::Default => Some(t("Обычная клавиша F11 (полный экран в браузере)", "A normal F11 key (full screen in browsers)", "普通 F11 键（浏览器全屏）")),
                Action::App => app_path.as_deref().or(Some(t("Выбрать программу…", "Choose a program…", "选择程序…"))),
                _ => None,
            }};
            page.add_command_ex(
                choice.label(),
                Some(Box::new(move || {
                    if confirm_yoyo && !confirmed(&confirmation) {
                        return;
                    }
                    if choice == Action::App {
                        match crate::drivers::transfer::open_file_dialog(
                            t("Программа для клавиши", "Program for the key", "按键启动的程序"),
                            t("Программы", "Programs", "程序"),
                            "*.exe;*.lnk;*.bat;*.cmd",
                        ) {
                            Ok(Some(path)) if crate::unelevated::is_launchable_program(&path.to_string_lossy()) => {
                                settings::set_key_app(key, Some(&path.to_string_lossy()))
                            }
                            Ok(Some(_)) => {
                                show_error_box(t("Выберите программу: файл .exe, .lnk, .bat или .cmd.", "Choose a program: an .exe, .lnk, .bat or .cmd file.", "请选择程序：.exe、.lnk、.bat 或 .cmd 文件。"));
                                return;
                            }
                            Ok(None) => return,
                            Err(err) => {
                                show_error_box(&err);
                                return;
                            }
                        }
                    }
                    settings::set_key_action(key, (choice != Action::Default).then_some(choice.code()));
                    hotkeys::settings_changed();
                })),
                help, None, None, true, current == choice,
            );
        }
    }
}

fn build_media_seek_section(menu: &mut SubMenu<'_>, hwnd: isize) {
    if !crate::hw::touchpad::input::can_seek() {
        return;
    }
    let enabled = settings::media_seek_enabled();
    let mut page = menu.add_submenu_ex(
        t("Плавная перемотка", "Media scrubbing", "拖动媒体进度"),
        Some(t("Ведите четырьмя пальцами влево или вправо", "Drag four fingers left or right", "四指向左或向右拖动")),
        Some(if enabled { t("Вкл.", "On", "开") } else { t("Выкл.", "Off", "关") }),
        Some("collection"),
    );
    page.add_command_ex(
        t("Разрешить перемотку", "Enable media seeking", "启用快进和快退"),
        Some(Box::new(move || {
            settings::set_media_seek_enabled(!enabled);
            crate::hw::touchpad::input::settings_changed(hwnd);
        })),
        Some(t("Шкала следует за пальцами. Отпустите их, чтобы перейти к выбранному моменту", "The preview follows your fingers. Lift them to seek", "预览随手指移动，抬起手指后跳转")),
        None, Some("switch"), true, enabled,
    );
    page.add_item(
        t("Назначения в Windows", "Windows gesture assignments", "Windows 手势分配"),
        None, false, false,
        Some(t(
            "В дополнительных жестах Windows выберите «Ничего» для движения четырьмя пальцами влево и вправо",
            "In Windows Advanced gestures, choose Nothing for four-finger swipes left and right",
            "在 Windows 高级手势中将四指向左和向右滑动都设为无操作",
        )),
    );
    page.add_command_ex(
        t("Открыть настройки тачпада Windows", "Open Windows touchpad settings", "打开 Windows 触控板设置"),
        Some(Box::new(|| crate::unelevated::open("ms-settings:devices-touchpad"))),
        None, None, Some("card"), true, false,
    );
}

fn build_touchpad_section(menu: &mut SubMenu<'_>, hwnd: isize) {
    menu.add_item(
        t("Тактильный отклик", "Haptic feedback", "触觉反馈强度"),
        None,
        false,
        false,
        None,
    );
    let current = settings::touchpad_haptics();
    let mut seg = menu.add_container("", "segment");
    for (lvl, label) in [
        (TouchpadHaptics::Low, t("Низкий", "Low", "低")),
        (TouchpadHaptics::Medium, t("Средний", "Medium", "中")),
        (TouchpadHaptics::High, t("Высокий", "High", "高")),
    ] {
        seg.add_command_ex(
            label,
            Some(Box::new(move || match apply_haptics(lvl) {
                Ok(()) => {
                    let filled = match lvl { TouchpadHaptics::Low => 1, TouchpadHaptics::Medium => 2, TouchpadHaptics::High => 3 };
                    crate::osd::show(Icon::Touchpad, &format!("{} {label}", t("Отклик тачпада:", "Touchpad haptics:", "触控板反馈：")), Some((filled, 3)));
                }
                Err(err) => {
                    crate::log::error(&format!("Failed to set touchpad haptics level: {err}"));
                    show_error_box(&err);
                }
            })),
            None,
            None,
            Some("pill"),
            true,
            current == Some(lvl),
        );
    }

    menu.add_separator();
    menu.add_item(
        t("Яркость и громкость по краям", "Brightness and volume at the edges", "边缘调节亮度和音量"),
        None,
        false,
        false,
        None,
    );
    for (gesture, label, tip) in [
        (
            TouchpadEdgeGesture::Brightness,
            t("Яркость (левый край)", "Brightness (left edge)", "亮度（左边缘）"),
            t(
                "Проведите вверх или вниз у левого края",
                "Slide up or down along the left edge",
                "沿左边缘上下滑动",
            ),
        ),
        (
            TouchpadEdgeGesture::Volume,
            t("Громкость (правый край)", "Volume (right edge)", "音量（右边缘）"),
            t(
                "Проведите вверх или вниз у правого края",
                "Slide up or down along the right edge",
                "沿右边缘上下滑动",
            ),
        ),
    ] {
        let enabled = is_gesture_enabled(gesture);
        menu.add_command_ex(
            label,
            Some(Box::new(move || match apply_gesture(gesture, !enabled) {
                Ok(()) => {
                    let state = if enabled { t("выкл.", "off", "关") } else { t("вкл.", "on", "开") };
                    crate::osd::show(if enabled { Icon::TouchpadOff } else { Icon::Touchpad }, &format!("{label}: {state}"), None);
                }
                Err(err) => {
                    crate::log::error(&format!("Failed to set touchpad edge gesture: {err}"));
                    show_error_box(&err);
                }
            })),
            Some(tip),
            None,
            Some("switch"),
            true,
            enabled,
        );
    }

    use crate::hw::touchpad::Gesture;
    if Gesture::ALL.into_iter().any(Gesture::is_supported) {
        menu.add_separator();
        menu.add_item(t("Назначения жестов", "Gesture actions", "手势操作"), None, false, false, None);
    }
    let corners = [
        (Gesture::LeftCorner, t("Нажатие в левом верхнем углу", "Press the top-left corner", "按压左上角")),
        (Gesture::RightCorner, t("Нажатие в правом верхнем углу", "Press the top-right corner", "按压右上角")),
        (Gesture::BottomLeft, t("Нажатие в левом нижнем углу", "Press the bottom-left corner", "按压左下角")),
        (Gesture::BottomRight, t("Нажатие в правом нижнем углу", "Press the bottom-right corner", "按压右下角")),
    ];
    if corners.iter().any(|(gesture, _)| gesture.is_supported()) {
        let mut page = menu.add_submenu_ex(
            t("Нажатия в углах", "Corner presses", "角落按压"),
            None, None, Some("collection"),
        );
        for (gesture, label) in corners {
            add_gesture_assignment(&mut page, gesture, label, hwnd);
        }
    }
    let edges = [
        (Gesture::LeftOne, t("Слева · 1 палец", "Left · one finger", "左侧 · 单指")),
        (Gesture::LeftTwo, t("Слева · 2 пальца", "Left · two fingers", "左侧 · 双指")),
        (Gesture::RightOne, t("Справа · 1 палец", "Right · one finger", "右侧 · 单指")),
        (Gesture::Inward, t("Справа · 2 пальца", "Right · two fingers", "右侧 · 双指")),
        (Gesture::TopOne, t("Сверху · 1 палец", "Top · one finger", "顶部 · 单指")),
        (Gesture::TopTwo, t("Сверху · 2 пальца", "Top · two fingers", "顶部 · 双指")),
        (Gesture::BottomOne, t("Снизу · 1 палец", "Bottom · one finger", "底部 · 单指")),
        (Gesture::BottomTwo, t("Снизу · 2 пальца", "Bottom · two fingers", "底部 · 双指")),
    ];
    if edges.iter().any(|(gesture, _)| gesture.is_supported()) {
        let mut page = menu.add_submenu_ex(
            t("Действия по смахиванию", "Swipe actions", "滑动操作"),
            Some(t("Начните у края и проведите к центру", "Start at an edge and swipe in", "从边缘向中心滑动")),
            None, Some("collection"),
        );
        for (gesture, label) in edges {
            add_gesture_assignment(&mut page, gesture, label, hwnd);
        }
    }
}

fn add_gesture_assignment(menu: &mut SubMenu<'_>, gesture: crate::hw::touchpad::Gesture, label: &str, hwnd: isize) {
    use crate::hw::touchpad::{GestureAction, assign_gesture, input};
    if !gesture.is_supported() {
        return;
    }
    let current = GestureAction::current(gesture);
    let action_label = |action| match action {
        GestureAction::None => t("Выключено", "Off", "关闭"),
        GestureAction::Panel => t("Открыть GrandHonor", "Open GrandHonor", "打开 GrandHonor"),
        GestureAction::Minimize => t("Свернуть окно", "Minimize window", "最小化窗口"),
        GestureAction::Screenshot => t("Снимок экрана", "Screenshot", "截图"),
    };
    let mut page = menu.add_submenu_ex(label, None, Some(action_label(current)), Some("keyboard"));
    for action in GestureAction::ALL {
        page.add_command_ex(
            action_label(action),
            Some(Box::new(move || {
                match assign_gesture(gesture, action) {
                    Ok(()) => {
                        input::settings_changed(hwnd);
                        crate::osd::show(Icon::Touchpad, action_label(action), None);
                    }
                    Err(err) => show_error_box(&err),
                }
            })),
            None, None, None, true, action == current,
        );
    }
}

/// The action waiting for a second click (key, when it was armed).
static ARMED: Mutex<Option<(String, std::time::Instant)>> = Mutex::new(None);
const CONFIRM_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);

/// True when `key` was clicked once within the last 5 s (the control then asks again).
pub(crate) fn is_armed(key: &str) -> bool {
    ARMED.lock().ok().is_some_and(|a| a.as_ref().is_some_and(|(k, at)| k == key && at.elapsed() < CONFIRM_WINDOW))
}

/// Two-step confirmation for actions that are hard to undo: the first click arms the control
/// (its label asks to click again), the second within 5 s runs it.
pub(crate) fn confirmed(key: &str) -> bool {
    let Ok(mut armed) = ARMED.lock() else { return false };
    if armed.as_ref().is_some_and(|(k, at)| k == key && at.elapsed() < CONFIRM_WINDOW) {
        *armed = None;
        true
    } else {
        *armed = Some((key.to_string(), std::time::Instant::now()));
        false
    }
}

thread_local! {
    /// True on the panel's IPC thread while one of its actions runs.
    static IN_PANEL_ACTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LIVE_SLIDER_PREVIEW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The message the last panel action left (text, is error), shown once as a banner.
static PANEL_NOTICE: Mutex<Option<(String, bool)>> = Mutex::new(None);

pub fn take_panel_notice() -> Option<(String, bool)> {
    PANEL_NOTICE.lock().ok().and_then(|mut slot| slot.take())
}

fn live_slider_preview() -> bool {
    LIVE_SLIDER_PREVIEW.with(std::cell::Cell::get)
}

/// Runs a panel action so that its error and info messages go into the panel (a message box
/// would take the focus and close the panel, or hide behind it).
pub fn run_panel_action(action: &ActionFn, slider: Option<grandhonor_core::protocol::SliderPhase>) {
    struct Restore(bool, bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            IN_PANEL_ACTION.with(|flag| flag.set(self.0));
            LIVE_SLIDER_PREVIEW.with(|flag| flag.set(self.1));
        }
    }
    let _restore = Restore(
        IN_PANEL_ACTION.with(|flag| flag.replace(true)),
        LIVE_SLIDER_PREVIEW.with(|flag| flag.replace(slider == Some(grandhonor_core::protocol::SliderPhase::Preview))),
    );
    action();
}

/// An error text for the user's language. Messages from Windows, WinHTTP, the task scheduler
/// or the driver tools come in English: in Russian or Chinese they get a translated lead and
/// keep the original as the detail, so the cause stays readable for support.
pub fn localize_error(msg: &str) -> String {
    use grandhonor_core::locale::{AppLanguage, language};
    let untranslated = !msg.chars().any(|c| c.is_alphabetic() && !c.is_ascii());
    if language() == AppLanguage::English || !untranslated || msg.trim().is_empty() {
        return msg.to_string();
    }
    format!("{}: {msg}", t("Не удалось выполнить действие", "The action failed", "操作失败"))
}

fn report(msg: &str, error: bool) {
    let localized;
    let msg = if error {
        localized = localize_error(msg);
        localized.as_str()
    } else {
        msg
    };
    if IN_PANEL_ACTION.with(|f| f.get()) {
        if let Ok(mut slot) = PANEL_NOTICE.lock() {
            *slot = Some((msg.to_string(), error));
        }
        return;
    }
    // Outside a panel action (a background thread, a failed panel start) a message box would
    // jump over a game: an on-screen notice instead, and the text goes to the log.
    if crate::tray::host_running_here() {
        crate::log::info(&format!("Notice: {msg}"));
        let (icon, title) = if error {
            (crate::osd::Icon::Warning, t("GrandHonor: ошибка", "GrandHonor: error", "GrandHonor：错误"))
        } else {
            (crate::osd::Icon::Normal, "GrandHonor")
        };
        crate::osd::notify_detail(icon, title, msg);
        // With Windows notifications off the text would be lost: the panel shows it next time.
        // Only errors, and only when no notification carried the text.
        if error
            && !settings::notifications_enabled()
            && let Ok(mut slot) = PANEL_NOTICE.lock()
        {
            *slot = Some((msg.to_string(), error));
        }
        return;
    }
    let text = HSTRING::from(msg);
    let title = HSTRING::from("GrandHonor");
    let icon = if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe {
        MessageBoxW(None, &text, &title, MB_OK | icon | MB_TOPMOST | MB_SETFOREGROUND);
    }
}

/// An error from work a panel action started on a thread: a banner the next snapshot shows,
/// never a message box (it would take the focus from a game or close the panel).
pub fn post_panel_error(msg: &str) {
    if let Ok(mut slot) = PANEL_NOTICE.lock() {
        *slot = Some((localize_error(msg), true));
    }
    crate::panel_host::invalidate_state();
}

pub fn show_error_box(msg: &str) {
    report(msg, true);
}

fn show_info_box(msg: &str) {
    report(msg, false);
}

/// Display → Video in the browser: options of the GrandHonor browser extension (`BrowserVsr`,
/// sent by the panel's native messaging host) and its install buttons (browser_vsr.rs). Shown
/// only when this build carries the extension.
fn build_browser_video_section(menu: &mut SubMenu<'_>) {
    use crate::browser_vsr::{self, Browser};
    if !browser_vsr::available() {
        return;
    }
    let bits = settings::browser_vsr();
    let on = bits & 1 != 0;
    let npu = bits & 16 != 0;
    let mut page = menu.add_submenu_ex(
        t("Видео в браузере", "Video in the browser", "浏览器视频"),
        Some(t(
            "Запрашиваемые настройки экспериментального расширения. Выполнение, частота кадров и качество обработки в текущем браузере не подтверждены.",
            "Requested settings for the experimental extension. Execution, frame rate and processing quality in this browser are unverified.",
            "实验扩展的请求设置。当前浏览器中的实际执行、帧率和处理质量尚未验证。",
        )),
        Some(if on { t("Запрошено", "Requested", "已请求") } else { t("Выкл.", "Off", "关") }),
        Some("collection"),
    );
    page.add_command_ex(
        t("Запросить обработку", "Request processing", "请求处理"),
        Some(Box::new(|| settings::toggle_browser_vsr(1))),
        Some(t("Сохраняет настройку расширения; наличие файлов не подтверждает обработку видео. Защита видео и ограничения сайта могут препятствовать работе.",
               "Stores the extension preference; installed files do not establish active video processing. Protected video and site restrictions may prevent it.",
               "保存扩展偏好；文件存在不代表视频正在处理。受保护的视频和网站限制可能阻止运行。")),
        None, Some("switch"), true, on,
    );
    page.add_item(
        t("Запрашиваемая частота кадров", "Requested frame rate", "请求帧率"), None, false, false,
        Some(t("Цель для расширения, а не измеренный результат. Фактическая интерполяция и доступный GPU-путь требуют отдельной проверки.",
               "An extension target, not a measured result. Actual interpolation and GPU execution need separate verification.",
               "扩展目标，不是测量结果。实际插帧和 GPU 执行需要单独验证。")),
    );
    let frames = if bits & 64 != 0 { 0 } else if bits & 512 != 0 { 120 } else { 60 };
    let mut seg = page.add_container("", "segment");
    for (value, label) in [(0, t("Выкл.", "Off", "关")), (60, t("До 60", "Up to 60", "至 60")), (120, t("До 120", "Up to 120", "至 120"))] {
        let stored = match value { 0 => 64, 120 => 512, _ => 0 };
        seg.add_command_ex(label, Some(Box::new(move || settings::set_browser_vsr_bits(64 | 512, stored))), None, None, Some("pill"), on, frames == value);
    }
    // (bit, title, help, the bit switches the feature off, needs the badge)
    let mut switches: Vec<(u32, &str, Option<&str>, bool, bool)> = vec![
        (1024, t("Экономить на батарее", "Save battery", "使用电池时节能"),
            Some(t("Запрашивает ограничение обработки при питании от батареи; экономия энергии не измерена.",
                   "Requests reduced processing on battery; energy savings have not been measured.",
                   "请求使用电池时减少处理；节能效果尚未测量。")), true, false),
        (2, t("Плашка VSR", "VSR badge", "VSR 标记"), Some(t("В правом верхнем углу видео", "In the video's top-right corner", "显示在视频右上角")), false, false),
        (4, t("Подробности на плашке", "Details on the badge", "在标记上显示详情"),
            Some(t("Размеры, кадры/с и время обработки", "Sizes, frame rate and processing time", "尺寸、帧率和处理用时")), false, true),
    ];
    if browser_vsr::npu_model_present() {
        switches.insert(1, (16, t("Запросить NPU · опыт", "Request NPU · experimental", "请求 NPU · 实验"),
            Some(t("Найдены файлы модели. Загрузка, совместимость WebNN, реальное выполнение на NPU и качество результата не подтверждены.",
                   "Model files were found. Loading, WebNN compatibility, actual NPU execution and output quality are unverified.",
                   "已发现模型文件。加载、WebNN 兼容性、实际 NPU 执行及输出质量尚未验证。")), false, false));
    }
    if npu && browser_vsr::npu_model_present() {
        switches.push((8, t("Сравнить с оригиналом", "Compare with the original", "与原始画面对比"),
            Some(t("Запрашивает режим сравнения в расширении; выполнение обработки не подтверждает.", "Requests the extension comparison view; this does not confirm processing.", "请求扩展对比视图；不代表处理已执行。")), false, false));
    }
    for (bit, title, help, inverted, needs_badge) in switches {
        page.add_command_ex(
            title,
            Some(Box::new(move || settings::toggle_browser_vsr(bit))),
            help, None, Some("switch"), on && (!needs_badge || bits & 2 != 0), (bits & bit != 0) != inverted,
        );
    }
    page.add_item(
        t("Установка", "Installing", "安装"),
        None, false, false,
        Some(t(
            "Откроются страница расширений и папка. Включите режим разработчика, нажмите «Загрузить распакованное» и выберите эту папку",
            "The extensions page and the folder open. Turn on developer mode, click Load unpacked and choose this folder",
            "将打开扩展页面和文件夹。开启开发者模式，点击“加载解压缩的扩展”并选择该文件夹",
        )),
    );
    for browser in Browser::ALL {
        let installed = browser.executable().is_some();
        page.add_command_ex(
            &format!("{} {}", t("Установить в", "Install in", "安装到"), browser.name()),
            Some(Box::new(move || {
                if let Err(err) = browser_vsr::install(browser) {
                    show_error_box(&err);
                }
            })),
            None, None, Some("card"), installed, false,
        );
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    use grandhonor_core::ui_state::{find_page, resolve_command, retain_page_path};

    fn menu(insert: bool) -> Vec<ControlItem> {
        let mut builder = MenuBuilder::new();
        let mut page = builder.add_submenu("Display", None, Some("display"));
        if insert {
            page.add_command("New action", Some(Box::new(|| {})), None, None, true, false);
        }
        // Both containers and their choices are created at the same declaration sites.
        for heading in ["HDR", "Eye comfort"] {
            page.add_item(heading, None, false, false, None);
            let mut segment = page.add_container("", "segment");
            segment.add_command("Off", Some(Box::new(|| {})), None, None, true, false);
        }
        let mut slider = page.add_container("", "slider");
        for value in if insert { vec![5, 10, 20] } else { vec![10, 20] } {
            slider.add_command("", Some(Box::new(|| {})), None, None, true, false);
            slider.set_last_key(&value.to_string());
        }
        builder.items
    }

    #[test]
    fn same_caption_in_distinct_sections_and_inserted_slider_values_keep_their_own_actions() {
        let old = menu(false);
        let new = menu(true);
        let items = old[0].children.as_ref().unwrap();
        let off_a = &items[1].children.as_ref().unwrap()[0];
        let off_b = &items[3].children.as_ref().unwrap()[0];
        assert_ne!(off_a.key, off_b.key);
        assert_eq!(resolve_command(&new, &off_a.key), Some(2));
        assert_eq!(resolve_command(&new, &off_b.key), Some(3));
        let stop = &items[4].children.as_ref().unwrap()[1];
        assert_eq!(stop.command, Some(4));
        assert_eq!(resolve_command(&new, &stop.key), Some(6));
    }

    #[test]
    fn confirmation_caption_keeps_identity_but_a_different_target_does_not() {
        fn build(armed: bool, version: &str) -> Vec<ControlItem> {
            let mut builder = MenuBuilder::new();
            let mut page = builder.add_submenu("Settings", None, None);
            page.add_command(if armed { "Click again to roll back" } else { "Roll back" },
                Some(Box::new(|| {})), None, Some("card"), true, false);
            page.set_last_key(&format!("rollback:{version}"));
            builder.items
        }
        let before = build(false, "2.8.1");
        let armed = build(true, "2.8.1");
        let other_version = build(true, "2.8.2");
        let key = &before[0].children.as_ref().unwrap()[0].key;
        assert_eq!(resolve_command(&armed, key), Some(1));
        assert_eq!(resolve_command(&other_version, key), None);
    }

    #[test]
    fn app_remove_keeps_keyboard_focus_when_armed_and_distinguishes_full_app_ids() {
        fn build(apps: &[&str], armed: Option<&str>) -> Vec<ControlItem> {
            let mut builder = MenuBuilder::new();
            let mut page = builder.add_submenu("App profiles", None, Some("preset"));
            for app in apps {
                add_app_profile_control(&mut page, app, armed == Some(app), Box::new(|| {}));
            }
            builder.items
        }
        // Both valid executable names have the same shortened display caption.
        let before = build(&["editor.exe", "editor.exe.exe"], None);
        let controls = before[0].children.as_ref().unwrap();
        assert_eq!(controls[0].text, controls[1].text);
        assert_ne!(controls[0].key, controls[1].key);
        let focused_key = &controls[0].key;
        assert_eq!(controls[0].kind.as_deref(), Some("card"));
        let armed = build(&["other.exe", "editor.exe.exe", "editor.exe"], Some("editor.exe"));
        let focused = &armed[0].children.as_ref().unwrap()[2];
        assert_eq!(focused.kind.as_deref(), Some("danger"));
        assert_eq!(focused.key, *focused_key); // render_row uses item:<key> as its focus ID.
        assert_eq!(resolve_command(&armed, focused_key), Some(3));
        assert_eq!(resolve_command(&armed, &controls[1].key), Some(2));
        let removed = build(&["editor.exe.exe"], None);
        assert_eq!(resolve_command(&removed, focused_key), None);
    }

    #[test]
    fn same_named_problem_devices_keep_their_own_pages_and_repair_commands() {
        use crate::hw::devices::Device;
        fn build(devices: &[Device]) -> Vec<ControlItem> {
            let mut builder = MenuBuilder::new();
            let mut page = builder.add_submenu("Devices", None, Some("drivers"));
            for device in devices { add_problem_device(&mut page, device, true); }
            builder.items
        }
        let a = Device { instance_id: r"USB\VID_0001\A".into(), name: "USB Input Device".into(), problem: 10 };
        let mut b = Device { instance_id: r"USB\VID_0001\B".into(), ..a.clone() };
        let old = build(&[a.clone(), b.clone()]);
        let pages = old[0].children.as_ref().unwrap();
        assert_eq!(pages[0].text, pages[1].text);
        assert_ne!(pages[0].key, pages[1].key);
        let page_key = pages[1].key.clone();
        let actions = pages[1].children.as_ref().unwrap();
        let restart = actions[0].key.clone();
        let rollback = actions[1].key.clone();
        assert_eq!(resolve_command(&old, &restart), Some(3));
        assert_eq!(resolve_command(&old, &rollback), Some(4));

        b.name = "Renamed USB device".into();
        let reordered = build(&[b.clone(), a.clone()]);
        let target = find_page(reordered[0].children.as_ref().unwrap(), &page_key).unwrap();
        assert_eq!(target.text, b.name);
        assert_eq!(resolve_command(&reordered, &restart), Some(1));
        assert_eq!(resolve_command(&reordered, &rollback), Some(2));
        let mut path = vec![old[0].key.clone(), page_key];
        let original_path = path.clone();
        retain_page_path(&reordered, &mut path);
        assert_eq!(path, original_path);

        let removed = build(&[a]);
        assert_eq!(resolve_command(&removed, &restart), None);
        assert_eq!(resolve_command(&removed, &rollback), None);
        retain_page_path(&removed, &mut path);
        assert_eq!(path, [old[0].key.clone()]);
    }
}
