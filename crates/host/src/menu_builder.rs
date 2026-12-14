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
    BacklightLevel, BatteryMode, ControlItem, PanelState, SensorColor, TouchpadEdgeGesture, TouchpadHaptics, TrayMetric,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use windows::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
};
use windows_core::HSTRING;

pub type ActionFn = Box<dyn Fn() + Send + Sync>;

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

    pub fn add_submenu_ex(
        &mut self,
        text: &str,
        help: Option<&str>,
        badge: Option<&str>,
        kind: Option<&str>,
    ) -> SubMenu<'_> {
        let idx = self.items.len();
        self.items.push(ControlItem {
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
            status,
            title: "GrandHonor".to_string(),
            subtitle: bios,
            refresh: t("Обновить", "Refresh", "刷新").to_string(),
            back: t("Назад", "Back", "返回").to_string(),
            telemetry,
            refresh_hz: None,
            hdr_active: None,
            hdr_command: None,
            rate_command: None,
            items: self.items,
            language: Some(grandhonor_core::locale::language().code().to_string()),
            notice: None,
            notice_is_error: false,
            restore_state: settings::panel_state_restore(),
            job_running: crate::updater::checking() || crate::updater::installing() || crate::drivers::diagnostics::busy()
                || crate::drivers::diagnostics::pending_install()
                || crate::hw::device_check::busy() || crate::hw::app_energy::busy(),
        };
        let mut state = state;
        if let Some((text, error)) = PANEL_NOTICE.lock().ok().and_then(|mut s| s.take()) {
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
    fn last_command(&self) -> Option<u32> {
        self.parent_item.children.as_ref()?.last()?.command
    }

    pub fn add_submenu_ex(
        &mut self,
        text: &str,
        help: Option<&str>,
        badge: Option<&str>,
        kind: Option<&str>,
    ) -> SubMenu<'_> {
        let children = self.parent_item.children.get_or_insert_with(Vec::new);
        let idx = children.len();
        children.push(ControlItem {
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
        let children = self.parent_item.children.get_or_insert_with(Vec::new);
        children.push(ControlItem {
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

    pub fn add_container(&mut self, text: &str, kind: &str) -> SubMenu<'_> {
        self.add_submenu_ex(text, None, None, Some(kind))
    }

    pub fn add_card(&mut self, title: &str, help: Option<&str>, icon: &str) -> SubMenu<'_> {
        self.add_submenu_ex(title, help, None, Some(&format!("settings-card:{icon}")))
    }

    pub fn add_separator(&mut self) {
        let children = self.parent_item.children.get_or_insert_with(Vec::new);
        children.push(ControlItem {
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
    build_metric_pins(&mut power, ctx.tray_hwnd);
    build_power_profile_section(&mut power);
    power.add_separator();
    build_battery_section(&mut power);
    power.add_separator();
    build_presets_section(&mut power);
    build_night_section(&mut power);
    build_app_profiles_section(&mut power);
    build_app_energy_section(&mut power);

    // 2. Display: refresh rate and HONOR's Display & Eye Comfort modes.
    let mut screen = root.add_submenu(
        t("Экран", "Display", "显示"),
        Some(t("Частота, HDR и защита зрения", "Refresh rate, HDR and eye comfort", "刷新率、HDR 与护眼")),
        Some("display"),
    );
    let display_rates = crate::hw::display::rates();
    let refresh_hz = display_rates.as_ref().map(|(_, hz)| *hz);
    let mut rate_command = None;
    screen.add_item(t("Дисплей и яркость", "Display and brightness", "显示与亮度"), None, false, false, None);
    if let Some((rates, current)) = display_rates {
        let next_rate = crate::hw::display::quick_refresh_target(&rates, current);
        let mut card = screen.add_card(
            t("Частота обновления", "Refresh rate", "屏幕刷新率"),
            Some(t("Частота встроенного экрана", "Built-in display refresh rate", "内置屏幕刷新率")),
            "refresh-rate",
        );
        let mut seg = card.add_container("", "card-choice");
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
            if next_rate == Some(hz) && hz != current { rate_command = seg.last_command(); }
        }
    }
    build_screen_timeout_section(&mut screen);
    let hdr = crate::hw::display_hdr::status();
    let hdr_command = build_hdr_section(&mut screen, hdr);
    build_oled_section(&mut screen, ctx.on_update_tray_icon.clone());
    if let Some((id, _, enabled)) = crate::hw::devices::touchscreen() {
        let mut card = screen.add_card(t("Сенсорный экран", "Touchscreen", "触摸屏"),
            Some(t("Отключение до перезагрузки. Тачпад продолжит работать",
                   "Off until restart. The touchpad stays active", "重启后恢复触摸，不影响触控板")), "display");
        card.add_command_ex(t("Касания экрана", "Touch input", "屏幕触控"), Some(Box::new(move || {
            if !crate::hw::devices::set_touchscreen(&id, !enabled) {
                show_error_box(t("Не удалось подтвердить состояние сенсорного экрана",
                    "Could not verify the touchscreen state", "无法确认触摸屏状态"));
            }
        })), None, None, Some("switch"), true, enabled);
    }
    screen.add_item(t("Цвет и комфорт глаз", "Colour and eye comfort", "色彩与护眼"), None, false, false, None);
    build_display_filter_section(&mut screen);
    build_clarity_section(&mut screen);
    // Sharpness, noise reduction, contrast and skin tone of the Intel driver were removed:
    // they are plain filters, not video restoration, and browsers bypass them anyway.
    if crate::browser_vsr::available() {
        screen.add_item(t("Видео", "Video", "视频"), None, false, false, None);
        build_browser_video_section(&mut screen);
    }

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
    drv.add_item(t("Диагностика и резервные копии", "Diagnostics and backups", "诊断与备份"), None, false, false, None);
    build_device_check(&mut drv, ctx.tray_hwnd);
    ctx.driver_panel.build_backup(&mut drv);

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
        t("Поведение и запуск", "Behaviour and startup", "行为与启动"),
        None,
        false,
        false,
        None,
    );
    let osd_on = settings::osd_enabled();
    let mut osd_card = cfg.add_card(
        t("Экранные подсказки (OSD)", "On-screen notices (OSD)", "屏幕提示 (OSD)"),
        Some(t(
            "Подсказки о яркости, звуке и клавишах Fn",
            "Notices for brightness, sound and Fn keys",
            "亮度、声音和 Fn 键提示",
        )),
        "osd",
    );
    osd_card.add_command_ex(
        t("Экранные подсказки", "On-screen notices", "屏幕提示"),
        Some(Box::new(move || settings::set_osd_enabled(!osd_on))),
        None, None, Some("switch"), true, osd_on,
    );
    let mut osd_context = osd_card.add_container(
        t("Подсказки и уведомления", "Notices and notifications", "提示与通知"),
        "card-context",
    );
    let notif_enabled = settings::notifications_enabled();
    osd_context.add_command_ex(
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
    let mut tests = osd_context.add_card(t("Предпросмотр", "Preview", "预览"), None, "osd");
    for (label, icon, notice) in [
        (t("Режим", "Profile", "模式"), Icon::Performance, t("Производительность", "Performance", "性能")),
        (t("F7", "F7", "F7"), Icon::MicOff, t("Микрофон выключен", "Microphone off", "麦克风已关闭")),
        (t("Яркость", "Brightness", "亮度"), Icon::Display, t("Яркость 60%", "Brightness 60%", "亮度 60%")),
    ] {
        tests.add_command_ex(label, Some(Box::new(move || crate::osd::show(icon, notice, None))),
            None, None, Some("card-action"), osd_on, false);
    }
    // Developer aid only: release builds have no test-notification button.
    #[cfg(debug_assertions)]
    let notify_cb = ctx.on_notify.clone();
    #[cfg(debug_assertions)]
    osd_context.add_command_ex(
        t("Проверить уведомление", "Send test notification", "发送测试通知"),
        Some(Box::new(move || notify_cb(
            "GrandHonor", t("Уведомления работают", "Notifications are working", "通知可用"),
        ))),
        None, None, Some("card"), notif_enabled, false,
    );
    let restore_on = settings::panel_state_restore();
    let mut restore = cfg.add_card(
        t("Сохранять последнее состояние", "Remember the last state", "记住上次状态"),
        Some(t(
            "Открывать панель на той же вкладке и прокрутке, где она была закрыта",
            "Reopen the panel on the tab and scroll position it was closed on",
            "在关闭时的选项卡和滚动位置重新打开面板",
        )),
        "restore",
    );
    restore.add_command_ex(
        t("Сохранять последнее состояние", "Remember the last state", "记住上次状态"),
        Some(Box::new(move || settings::set_panel_state_restore(!restore_on))),
        None, None, Some("switch"), true, restore_on,
    );
    let startup_on = is_startup_enabled();
    let installed = is_installation_path();
    let mut startup = cfg.add_card(
        t("Запускать вместе с Windows", "Start with Windows", "开机自启动"),
        Some(if installed {
            t(
                "Клавиши Fn, жесты и лимиты заряда работают, пока GrandHonor запущен",
                "Fn keys, gestures and charge limits work while GrandHonor runs",
                "GrandHonor 运行时 Fn 键、手势和充电上限才会生效",
            )
        } else {
            t("Доступно после установки через установщик", "Available after installing with the setup program", "通过安装程序安装后可用")
        }),
        "startup",
    );
    startup.add_command_ex(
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
        None, None, Some("switch"), installed, startup_on,
    );
    let chosen = settings::language_preference();
    let mut language = cfg.add_card(t("Язык интерфейса", "Interface language", "界面语言"), None, "language");
    let mut languages = language.add_container("", "card-choice");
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
    cfg.add_item(t("Обновления и управление", "Updates and management", "更新与管理"), None, false, false, None);
    build_update_section(&mut cfg, ctx.on_quit.clone(), ctx.on_update_tray_icon.clone());
    build_settings_transfer_section(&mut cfg, ctx.on_quit.clone());
    let quit_cb = ctx.on_quit.clone();
    let armed = is_armed("quit");
    let mut quit = cfg.add_card(
        t("Завершить GrandHonor", "Quit GrandHonor", "退出 GrandHonor"),
        Some(t(
            "Клавиши Fn и жесты перестанут работать",
            "Fn keys and gestures stop working",
            "Fn 键和手势将停止工作",
        )),
        "quit",
    );
    quit.add_command_ex(
        if armed { t("Подтвердить выход", "Confirm quit", "确认退出") } else { t("Выход", "Quit", "退出") },
        Some(Box::new(move || { if confirmed("quit") { quit_cb(); } })),
        None, None, Some(if armed { "card-danger" } else { "card-action" }), true, false,
    );

    let (status, telemetry) = build_telemetry(false);
    let (mut snapshot, commands) = root.build_into(status, telemetry);
    snapshot.refresh_hz = refresh_hz;
    snapshot.hdr_command = hdr_command;
    snapshot.rate_command = rate_command;
    snapshot.hdr_active = hdr.filter(|value| value.supported).map(|value| value.active);
    (snapshot, commands)
}

/// Export / import of all settings (settings_transfer.rs). Import restarts GrandHonor.
fn build_settings_transfer_section(menu: &mut SubMenu<'_>, on_quit: Arc<dyn Fn() + Send + Sync>) {
    let mut row = menu.add_card(
        t("Перенос настроек", "Settings transfer", "迁移设置"),
        Some(t("Сохранить в файл или загрузить из него", "Save to or load from a file", "将设置保存到文件或从中加载")),
        "transfer",
    );
    row.add_command_ex(
        t("Экспорт", "Export", "导出"),
        Some(Box::new(|| {
            if let Err(err) = crate::settings_transfer::export_dialog() {
                show_error_box(&err);
            }
        })),
        Some(t("Сохранить в файл", "Save to a file", "保存到文件")),
        None, Some("card-action"), true, false,
    );
    row.add_command_ex(
        t("Импорт", "Import", "导入"),
        Some(Box::new(move || match crate::settings_transfer::import_dialog() {
            Ok(true) => match crate::updater::spawn_relaunch() {
                Ok(()) => on_quit(),
                Err(err) => show_error_box(&err),
            },
            Ok(false) => {}
            Err(err) => show_error_box(&err),
        })),
        Some(t("Загрузить и перезапустить", "Load and restart", "加载并重启")),
        None, Some("card-action"), true, false,
    );
}

/// GrandHonor updates from GitHub and rollback to the stored previous version (updater.rs).
fn build_update_section(
    menu: &mut SubMenu<'_>,
    on_quit: Arc<dyn Fn() + Send + Sync>,
    sync_timer: Arc<dyn Fn() + Send + Sync>,
) {
    use crate::updater::{self, State};
    let installed = is_installation_path();
    let version = env!("CARGO_PKG_VERSION");
    let checking = updater::checking();
    let state = updater::state();
    let summary = match &state {
        _ if checking => t("Проверка…", "Checking…", "正在检查…").to_string(),
        Some(State::UpToDate) => format!("{} {version}", t("Установлена последняя версия", "Latest version installed", "已是最新版本")),
        Some(State::Available(release)) => format!("{} {}", t("Доступна версия", "Version available:", "可用版本"), release.version),
        Some(State::Failed(err)) => format!("{}: {err}", t("Не удалось проверить", "Check failed", "检查失败")),
        _ => format!("{} {version}", t("Сейчас установлена", "Installed:", "当前版本")),
    };
    let mut card = menu.add_card(
        t("Обновления GrandHonor", "GrandHonor updates", "GrandHonor 更新"),
        Some(&summary),
        "update",
    );
    match state {
        Some(State::Available(release)) => {
            let quit = on_quit.clone();
            card.add_command_ex(
                t("Установить", "Install", "安装"),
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
                None, Some("card-action"), installed && !updater::installing(), false,
            );
        }
        _ => {
            card.add_command_ex(
                t("Проверить", "Check", "检查"),
                Some(Box::new(updater::check)),
                None, None, Some("card-action"), !checking, false,
            );
        }
    }
    let automatic = settings::automatic_update_checks();
    let mut menu = card.add_container(t("Параметры обновлений", "Update settings", "更新设置"), "card-context");
    menu.add_command_ex(
        t("Проверять автоматически", "Check automatically", "自动检查"),
        Some(Box::new(move || {
            settings::set_automatic_update_checks(!automatic);
            sync_timer();
        })),
        Some(t("Раз в час. Установка по вашему выбору", "Once an hour. You choose when to install", "每小时检查一次，由您决定何时安装")),
        None, Some("switch"), true, automatic,
    );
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
    let mut card = menu.add_card(t("Профили программ", "App profiles", "应用配置"), Some(&summary), "apps");
    let mut page = card.add_submenu_ex(t("Программы", "Programs", "程序"), None, None, Some("card-link"));
    page.add_item(
        t("Программы", "Programs", "程序"),
        None, false, false,
        Some(t(
            "Выбранная программа запрашивает профиль «Быстрый» и максимальную частоту экрана",
            "A selected program requests Fast and the highest refresh rate",
            "所选程序运行时请求快速配置和最高刷新率",
        )),
    );
    for app in apps.clone() {
        let rest: Vec<String> = apps.iter().filter(|a| **a != app).cloned().collect();
        let key = format!("app-profile/{app}");
        let armed = is_armed(&key);
        page.add_command_ex(
            app.trim_end_matches(".exe"),
            Some(Box::new(move || {
                if confirmed(&key) {
                    settings::set_app_profiles(&rest);
                    crate::hw::app_profiles::settings_changed();
                }
            })),
            Some(if armed { t("Нажмите ещё раз, чтобы убрать из списка", "Click again to remove it", "再次点击以移除") } else { &app }),
            Some(t("Убрать", "Remove", "移除")),
            Some(if armed { "danger" } else { "card" }), true, false,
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
            Some(Ok(apps)) if !apps.is_empty() => t("За последние 24 часа", "Last 24 hours", "最近 24 小时"),
            Some(Ok(_)) => t("Данных пока нет", "No data yet", "暂无数据"),
            Some(Err(_)) => t("Не удалось посчитать", "Could not count", "无法统计"),
            None => t("Расход приложений этой учётной записи", "Energy used by apps in this account", "当前帐户的应用能耗"),
        }
    };
    let mut card = menu.add_card(t("Энергия программ за сутки", "App energy in 24 hours", "24 小时应用能耗"), Some(summary), "chart");
    let mut page = card.add_submenu_ex(t("Расход", "Usage", "用量"), None, None, Some("card-link"));
    match &cached {
        Some(Ok(apps)) if !apps.is_empty() => {
            page.add_item(
                t("Программы", "Apps", "应用"),
                None, false, false,
                Some(t(
                    "Доля энергии всех программ этой учётной записи за последние 24 часа, от сети и батареи",
                    "Share of total app energy for this account in the last 24 hours, on AC and battery",
                    "最近 24 小时占当前帐户全部应用能耗的比例，包括接通电源和使用电池",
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
    let active = enabled && crate::hw::night_mode::requested_now();
    let summary = format!("{} · {from:02}:00–{to:02}:00", if active {
        t("По расписанию", "In scheduled hours", "处于计划时段")
    } else {
        t("Расписание", "Schedule", "计划")
    });
    let title = t("Тихие ночи", "Quiet nights", "安静夜间");
    let mut card = menu.add_card(title, Some(&summary), "moon");
    card.add_command_ex(
        title,
        Some(Box::new(move || {
            settings::set_night_mode_enabled(!enabled);
            crate::hw::night_mode::poke();
        })),
        None,
        None, Some("switch"), true, enabled,
    );
    let mut options = card.add_container(t("Расписание", "Schedule", "计划"), "card-context");
    options.add_item(t("Профиль «Баланс»", "Balanced profile", "平衡配置"), None, false, false, Some(t(
        "Ручной выбор действует до конца сценария или смены питания.",
        "A manual choice lasts until the schedule ends or the power source changes.",
        "手动选择持续到计划结束或电源切换。",
    )));
    let mut row = options.add_container("", "row-2");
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

fn build_metric_pins(menu: &mut SubMenu<'_>, hwnd: isize) {
    let selected = settings::tray_metrics();
    let mut pins = menu.add_container("", "metric-pins");
    for kind in TrayMetric::ALL {
        let bit = kind.bit();
        let mut metric = pins.add_container(kind.key(), "metric");
        metric.add_command_ex(
            t("Показывать в трее", "Show in the tray", "在托盘中显示"),
            Some(Box::new(move || {
                if !settings::toggle_tray_metric(kind) {
                    show_error_box(t("Не удалось сохранить выбор датчика.", "Could not save the selected tray reading.", "无法保存所选的托盘读数。"));
                    return;
                }
                let shown = settings::tray_metrics() & bit != 0;
                if crate::tray::registered_readings(hwnd).map(|mask| mask & bit != 0) != Some(shown) {
                    show_error_box(t("Windows не подтвердила изменение значка в трее.", "Windows could not confirm the tray icon change.", "Windows 未能确认托盘图标的更改。"));
                    return;
                }
                let state = if shown { t("в трее", "in the tray", "已显示在托盘") } else { t("убрано из трея", "removed from the tray", "已从托盘移除") };
                crate::osd::show(Icon::Display, &format!("{} · {state}", crate::tray_metrics::label(kind)), None);
            })),
            None, None, Some("pin"), true, selected & bit != 0,
        );
        if kind == TrayMetric::RamLoad {
            let chosen = settings::ram_in_gigabytes();
            for (gigabytes, label, id) in [
                (false, t("В процентах", "In percent", "以百分比显示"), "unit-percent"),
                (true, t("В гигабайтах", "In gigabytes", "以 GB 显示"), "unit-gigabytes"),
            ] {
                metric.add_command_ex(
                    label,
                    Some(Box::new(move || {
                        settings::set_ram_in_gigabytes(gigabytes);
                        // Redraws a pinned icon at once.
                        let _ = crate::tray::registered_readings(hwnd);
                    })),
                    None, None, Some(id), true, gigabytes == chosen,
                );
            }
        }
        let chosen = settings::tray_metric_color(kind);
        for color in SensorColor::ALL {
            let label = match color {
                SensorColor::Cyan => t("Голубой", "Blue", "蓝色"),
                SensorColor::Green => t("Зелёный", "Green", "绿色"),
                SensorColor::Purple => t("Фиолетовый", "Purple", "紫色"),
                SensorColor::Amber => t("Янтарный", "Amber", "琥珀色"),
                SensorColor::Coral => t("Коралловый", "Coral", "珊瑚色"),
                SensorColor::Neutral => t("Нейтральный", "Neutral", "中性色"),
            };
            metric.add_command_ex(
                label,
                Some(Box::new(move || {
                    if !settings::set_tray_metric_color(kind, color) {
                        show_error_box(t("Не удалось сохранить цвет датчика.", "Could not save the sensor color.", "无法保存传感器颜色。"));
                        return;
                    }
                    let _ = crate::tray::registered_readings(hwnd);
                })),
                None, None, Some(color.id()), true, color == chosen,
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
    let help = applied.map(|status| format!("{source_label} · {}", status.summary()))
        .unwrap_or_else(|| format!("{source_label} · {}", t(
            "Выбор переключает режим HONOR и настройки экрана и устройств",
            "Selecting a profile switches HONOR mode and the screen and device settings",
            "选择配置会切换 HONOR 模式以及屏幕和设备设置",
        )));
    let current = applied.map(|s| s.profile);
    let values = settings::profile_option_values();
    let mut tiles = menu.add_submenu_ex(t("Режим питания", "Power mode", "电源模式"), Some(&help), None, Some("profile-tiles"));
    for profile in power::Profile::ALL {
        let kind = match profile {
            power::Profile::Balanced => "profile-balanced",
            power::Profile::Performance => "profile-performance",
        };
        // The two tiles carry their name only; the editor below explains what each profile does.
        tiles.add_command_ex(
            profile.label(),
            Some(Box::new(move || match power::choose(profile) {
                Ok(status) => show_power_result(status),
                Err(err) => show_error_box(&err),
            })),
            None, None, Some(kind),
            source.is_some(), current == Some(profile),
        );
    }
    build_profile_options(&mut tiles, &values);
}

/// What a profile does, in one line: HONOR's own switch, and nothing that limits the processor.
fn profile_effects(profile: power::Profile, ac: bool) -> String {
    let honor = match profile {
        power::Profile::Balanced => t("Режим HONOR: обычный", "HONOR mode: Standard", "HONOR 模式：标准"),
        power::Profile::Performance if ac => t(
            "Режим HONOR: производительный, от сети и при заряде от 20%",
            "HONOR mode: Performance, on the charger and from 20% charge",
            "HONOR 模式：高性能，需接通电源且电量不低于 20%",
        ),
        power::Profile::Performance => t(
            "Режим HONOR: обычный — производительный доступен только от сети",
            "HONOR mode: Standard — Performance needs the charger",
            "HONOR 模式：标准 — 高性能仅在接通电源时可用",
        ),
    };
    let rest = t(
        "Экран и устройства — по настройкам ниже; процессор не ограничивается",
        "Screen and devices follow the settings below; the processor is never limited",
        "屏幕和设备按下方设置；处理器不受限制",
    );
    format!("{honor}. {rest}.")
}

fn build_profile_options(menu: &mut SubMenu<'_>, values: &std::collections::BTreeMap<String, u32>) {
    use crate::hw::profile_options::Field;
    let mut editor = menu.add_submenu_ex(
        t("Настроить профили", "Customize profiles", "自定义电源配置"),
        Some(t("Экран и устройства для каждого источника питания", "Screen and device settings for each power source", "分别设置接通电源和使用电池时的屏幕与设备")),
        None, Some("collection"));
    for ac in [true, false] {
        let source = if ac { t("От сети", "On AC", "接通电源") } else { t("От батареи", "On battery", "使用电池") };
        for profile in power::Profile::ALL {
            let title = format!("{} · {source}", profile.label());
            let effects = profile_effects(profile, ac);
            let mut page = editor.add_submenu_ex(&title, Some(&effects), None, Some("collection"));
            for field in Field::ALL.into_iter().filter(|field| field.available(ac)) {
                let stored = values.get(&field.key(ac, profile)).copied().filter(|v| field.values().contains(v)).unwrap_or(0);
                let factory = field.choice(field.factory());
                let detail = match field {
                    Field::Hdr => t("При выключении HDR возвращаются выбранные цвет и контраст SDR.", "Turning HDR off restores the selected SDR colour and contrast.", "关闭 HDR 后恢复所选的 SDR 色彩和对比度。"),
                    Field::Graphics => t("Энергосбережение драйвера может менять яркость и контраст.", "Driver power saving can change brightness and contrast.", "驱动节能可能改变亮度和对比度。"),
                    Field::SaverThreshold => t("При этом заряде Windows может приглушить экран и отключить прозрачность.", "At this charge Windows may dim the screen and disable transparency.", "电量达到此值时 Windows 可能调暗屏幕并关闭透明效果。"),
                    Field::Wifi => t("Влияет на адаптер и схему питания Wi-Fi.", "Applies to the adapter and the Windows Wi-Fi power plan.", "影响适配器和 Windows 无线网络电源设置。"),
                    _ if stored == 0 => t("По умолчанию", "Default", "默认"),
                    _ => "",
                };
                let effective = if stored == 0 { factory } else { field.choice(stored) };
                let mut options = page.add_submenu_ex(field.label(), (!detail.is_empty()).then_some(detail),
                    Some(effective), Some("collection"));
                for &value in field.values() {
                    let label = if value == 0 { format!("{} · {factory}", field.choice(0)) } else { field.choice(value).to_owned() };
                    options.add_command_ex(&label, Some(Box::new(move || {
                        if let Err(error) = power::configure(ac, profile, field, value) { show_error_box(&error); }
                    })), None, None, Some("card"), true, value == stored);
                }
            }
        }
    }
}

#[cfg(test)]
mod profile_editor_tests {
    use super::*;
    #[test]
    fn editor_exposes_all_sources_profiles_and_choices_with_one_selected() {
        use crate::hw::profile_options::Field;
        let mut builder = MenuBuilder::new();
        let mut values = std::collections::BTreeMap::new();
        values.insert(Field::Hdr.key(true, power::Profile::Balanced), 3);
        build_profile_options(&mut builder.add_submenu("Power", None, None), &values);
        let editor = &builder.items[0].children.as_ref().unwrap()[0];
        let profiles = editor.children.as_ref().unwrap();
        assert_eq!(profiles.len(), 4);
        for (index, source) in profiles.chunks_exact(2).enumerate() {
            for (p, profile) in source.iter().zip(power::Profile::ALL) {
                let fields = p.children.as_ref().unwrap();
                let visible: Vec<_> = Field::ALL.into_iter().filter(|field| field.available(index == 0)).collect();
                assert_eq!(fields.len(), visible.len());
                for (field, kind) in fields.iter().zip(visible) {
                    let choices = field.children.as_ref().unwrap();
                    assert_eq!(choices.len(), kind.values().len());
                    let chosen = choices.iter().position(|choice| choice.selected).unwrap();
                    let expected = if index == 0 && profile == power::Profile::Balanced && kind == Field::Hdr { 3 } else { 0 };
                    assert_eq!(kind.values()[chosen], expected);
                    assert_eq!(choices.iter().filter(|choice| choice.selected).count(), 1);
                    assert!(choices.iter().all(|choice| choice.command.is_some()));
                }
            }
        }
    }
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
    if let Some(warning) = status.warning() {
        show_info_box(&format!("{warning}. {}", status.detail()));
    } else {
        crate::osd::show(status.profile.icon(), status.profile.label(), None);
    }
}

fn build_presets_section(menu: &mut SubMenu<'_>) {
    use crate::presets::{BACKLIGHT, BRIGHTNESS, MODE, REFRESH};
    let enabled = settings::preset_enabled();
    let title = t("Пресеты при смене питания", "Power source presets", "电源切换预设");
    let summary = t("Профиль, подсветка, яркость и частота", "Profile, backlight, brightness and refresh rate", "配置、背光、亮度和刷新率");
    let mut card = menu.add_card(title, Some(summary), "plug");
    card.add_command_ex(
        title,
        Some(Box::new(move || settings::set_preset_enabled(!enabled))),
        None,
        None, Some("switch"), true, enabled,
    );
    let mut context = card.add_container(t("Источники питания", "Power sources", "电源"), "card-context");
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
        (true, t("Кабель подключён", "Cable plugged in", "已接通电源线")),
        (false, t("Кабель отключён", "Cable unplugged", "已拔下电源线")),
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
        let mut page = context.add_submenu_ex(title, Some(&summary), None, Some("preset"));
        let mut groups = vec![
            (t("Профиль питания", "Power profile", "电源配置"), MODE, &modes),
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
        t("Батарея и сценарии", "Battery and automation", "电池和自动化"),
        None,
        false,
        false,
        health.as_deref().map(|h| format!("{} {h}", t("Здоровье:", "Health:", "健康度："))).as_deref(),
    );
    let smart = settings::smart_charge_enabled();
    let once = settings::full_charge_once();
    let notices = settings::charge_notices_enabled();
    let flags: Vec<_> = [
        (smart, t("Умная зарядка", "Smart charging", "智能充电")),
        (once, t("100% один раз", "100% once", "单次充满")),
        (notices, t("Уведомления", "Notices", "提示")),
    ].into_iter().filter_map(|(on, label)| on.then_some(label)).collect();
    let summary = if flags.is_empty() {
        t("Дополнительные опции выключены", "Extra options are off", "附加选项已关闭").to_owned()
    } else {
        flags.join(" · ")
    };
    let title = t("Лимит заряда и защита батареи", "Charge limit and battery protection", "充电上限和电池保护");
    let mut card = menu.add_card(title, Some(&summary), "battery");
    let other_limit = match current {
        Some(BatteryMode::Office) => Some("70–90%"),
        Some(BatteryMode::Travel) => Some("95–100%"),
        _ => None,
    };
    let mut grid = card.add_submenu_ex(title, None, other_limit, Some("card-choice"));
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
    let mut options = card.add_container(t("Дополнительно о зарядке", "Charging options", "充电选项"), "card-context");
    options.add_command_ex(
        t("Умная зарядка", "Smart charging", "智能充电"),
        Some(Box::new(move || {
            if let Err(message) = settings::set_smart_charge_enabled(!smart) {
                show_error_box(&message);
                return;
            }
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
    let limited = current.is_some_and(|m| m != BatteryMode::Disabled);
    if once || limited {
        options.add_command_ex(
            t("Зарядить до 100% один раз", "Charge to 100% once", "单次充满 100%"),
            Some(Box::new(move || {
                if once {
                    if let Err(message) = crate::hw::battery_alerts::finish_full_charge(false) {
                        show_error_box(&message);
                    }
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
    options.add_command_ex(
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
fn build_device_check(menu: &mut SubMenu<'_>, tray_hwnd: isize) {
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
    let mut card = menu.add_card(
        t("Проверка устройств и здоровья SSD", "Device and SSD health check", "设备与 SSD 健康检查"),
        Some(&summary),
        "driver",
    );
    let mut page = card.add_submenu_ex(
        t("Проверка устройств", "Device check", "设备检查"),
        None,
        badge.as_deref(),
        Some("card-link"),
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
            let help = format!("{} {}: {}", t("Код", "Code", "代码"), device.problem, devices::problem_text(device.problem));
            let mut dev = page.add_submenu_ex(&device.name, Some(&help), None, Some("driver"));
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
            Some(&format!("{state} · {}", ssd.summary())),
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
        Some(Box::new(move || match crate::report::copy_to_clipboard(tray_hwnd, &crate::report::build()) {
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

fn build_hdr_section(menu: &mut SubMenu<'_>, hdr: Option<crate::hw::display_hdr::HdrState>) -> Option<u32> {
    use crate::hw::display_hdr::{self, Policy};
    let state = hdr.filter(|state| state.supported)?;
    let mut card = menu.add_card(
        t("HDR и калибровка SDR", "HDR and SDR calibration", "HDR 与 SDR 校准"),
        Some(if state.active {
            t("Активен", "Active", "已启用")
        } else if state.enabled {
            t("Включён, но не активен", "On, currently inactive", "已打开，当前未生效")
        } else {
            t("Выключен", "Off", "已关闭")
        }),
        "hdr",
    );
    card.add_command_ex(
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
    let command = card.last_command();
    let mut page = card.add_container(
        t("Параметры HDR и SDR", "HDR and SDR settings", "HDR 与 SDR 设置"),
        "card-context",
    );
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
        let mut apps_page = page.add_submenu_ex(
            t("Программы для HDR", "Apps for HDR", "使用 HDR 的应用"),
            None, None, Some("collection"),
        );
        let apps = settings::hdr_programs();
        for app in &apps {
            let rest = apps.iter().filter(|current| *current != app).cloned().collect::<Vec<_>>();
            apps_page.add_command_ex(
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
        apps_page.add_command_ex(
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
            "Экспериментально: профиль экрана Windows делает тени темнее и может повлиять на HDR-контент. Абсолютный чёрный OLED от этого не меняется. Это предпочтение, а не калибровка по измерениям",
            "Experimental: a Windows display profile that darkens shadows and can affect HDR content too. OLED's absolute black does not change. A picture preference, not a measured calibration",
            "实验性：使用 Windows 显示配置文件加深暗部，也可能影响 HDR 内容。OLED 的绝对黑不会因此改变。这是画面偏好，并非实测校准",
        )),
        None, Some("switch"), true, gamma,
    );
    if state.active {
        if let Some(white) = crate::hw::hdr_tone::sdr_white_nits() {
            use crate::hw::hdr_tone::{WHITE_MAX, WHITE_MIN, WHITE_STEP};
            page.add_item(
                t("Яркость обычного изображения", "SDR content brightness", "SDR 内容亮度"),
                None, false, false,
                // The slider shows the number itself and follows the drag.
                Some(t(
                    "Уровень белого, который запрашивает Windows, а не измерение яркости матрицы",
                    "The white level Windows requests, not a measurement of panel luminance",
                    "Windows 请求的白电平，并非面板亮度的实测值",
                )),
            );
            let nearest = (white.clamp(WHITE_MIN, WHITE_MAX) - WHITE_MIN + WHITE_STEP / 2) / WHITE_STEP * WHITE_STEP + WHITE_MIN;
            let mut slider = page.add_container("", "sdr-slider");
            for nits in (WHITE_MIN..=WHITE_MAX).step_by(WHITE_STEP as usize) {
                let label = match nits {
                    WHITE_MIN => t("Темнее", "Dimmer", "较暗"),
                    WHITE_MAX => t("Ярче", "Brighter", "较亮"),
                    _ => "",
                };
                slider.add_command_ex(
                    label,
                    Some(Box::new(move || {
                        if let Err(err) = crate::hw::hdr_tone::set_sdr_white_nits(nits) {
                            show_error_box(&err);
                        }
                    })),
                    None, None, None, true, nearest == nits,
                );
            }
        }
    }
    let mut page = page.add_submenu_ex(
        t("Калибровка HDR", "HDR calibration", "HDR 校准"),
        None, None, Some("collection"),
    );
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
    command
}

fn build_oled_section(menu: &mut SubMenu<'_>, update_tray: Arc<dyn Fn() + Send + Sync>) {
    use crate::hw::display;
    let brightness = display::built_in_active().then(crate::hw::wmi::display_brightness).flatten();
    let summary = brightness.map(|value| format!("{} · {value}%", t("Яркость", "Brightness", "亮度")));
    let mut card = menu.add_card(
        t("Яркость и защита экрана", "Brightness and screen care", "亮度和屏幕保护"),
        summary.as_deref().or(Some(t("Простой и панель задач", "Idle and taskbar", "空闲和任务栏"))),
        "brightness",
    );
    let mut page = card.add_container(t("Яркость, трей и экран", "Brightness, tray and display", "亮度、托盘和显示"), "card-context");
    if let Some(brightness) = brightness {
        page.add_item(t("Яркость встроенного экрана", "Built-in display brightness", "内置屏幕亮度"), None, false, false, Some(&format!("{brightness}%")));
        let mut options = page.add_container("", "brightness-slider");
        for value in 0..=100 {
            let label = if value == 0 { "0%" } else if value == 100 { "100%" } else { "" };
            options.add_command_ex(label, Some(Box::new(move || {
                if crate::hw::wmi::set_wmi_brightness(value) {
                    if let Some(applied) = crate::hw::wmi::display_brightness() {
                        crate::tray::announce_brightness(applied);
                    }
                } else {
                    show_error_box(t("Не удалось изменить яркость.", "Could not change brightness.", "无法更改亮度。"));
                }
            })), None, None, None, true, brightness == value);
        }
    }
    let tray_enabled = settings::tray_brightness_enabled();
    let refresh_tray = update_tray.clone();
    page.add_command_ex(
        t("Значок яркости в трее", "Brightness icon in the tray", "托盘中的亮度图标"),
        Some(Box::new(move || {
            if settings::set_tray_brightness_enabled(!tray_enabled) {
                refresh_tray();
            } else {
                show_error_box(t("Не удалось сохранить настройку.", "Could not save the setting.", "无法保存设置。"));
            }
        })),
        Some(t("Колесо меняет яркость на 5%", "The wheel adjusts brightness by 5%", "滚轮以 5% 为步长调整亮度")),
        None, Some("switch"), brightness.is_some() || tray_enabled, tray_enabled,
    );
    if tray_enabled {
        let current = settings::tray_brightness_middle_action();
        page.add_item(t("Нажатие колеса", "Middle click", "中键单击"), None, false, false, None);
        let mut choices = page.add_container("", "segment");
        for (action, label) in [
            (0, t("Яркость 15% ↔", "Dim to 15% ↔", "亮度 15% ↔")),
            (1, t("Защита зрения", "Eye comfort", "护眼")),
            (2, t("Погасить экран", "Screen off", "关闭屏幕")),
        ] {
            choices.add_command_ex(label, Some(Box::new(move || {
                if !settings::set_tray_brightness_middle_action(action) {
                    show_error_box(t("Не удалось сохранить настройку.", "Could not save the setting.", "无法保存设置。"));
                }
            })), None, None, Some("pill"), true, current == action);
        }
    }
    let mut page = page.add_submenu_ex(
        t("Простой и панель задач", "Idle and taskbar", "空闲和任务栏"),
        None, None, Some("collection"),
    );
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
                // The same hand-picked time as the Display page's card: the preset must not undo it.
                options.add_command_ex(&timeout_label(seconds), Some(Box::new(move || {
                    if let Err(err) = display::set_manual_timeout(on_ac, seconds) {
                        show_error_box(&err);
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
    let contrast = settings::display_contrast();
    let mut card = menu.add_card(
        t("Контрастность", "Contrast", "对比度"),
        Some(if hdr {
            t("Приостановлен, пока включён HDR", "Paused while HDR is on", "HDR 开启时暂停")
        } else {
            t("Плотнее тени и ярче светлые места на всём экране. Как в меню монитора: без нагрузки на процессор и видеокарту",
              "Deeper shadows and brighter highlights on the whole screen. Like a monitor's own menu: no load on the processor or graphics",
              "全屏阴影更深、亮部更亮。如同显示器菜单：不占用处理器和显卡")
        }), "contrast",
    );
    let mut seg = card.add_container("", "card-choice");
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
/// Display → how long the screen stays on without input, separately for each power source.
fn build_screen_timeout_section(menu: &mut SubMenu<'_>) {
    use crate::hw::{display, display_policy};
    let timeouts = display::display_timeouts();
    // A hand-picked time must stay handable back even while Windows refuses to report its own.
    let manual = [settings::screen_timeout_manual(true), settings::screen_timeout_manual(false)];
    if timeouts.is_none() && manual.iter().all(Option::is_none) { return; }
    let help = t(
        "Через сколько минут бездействия гаснет экран. Выбранное вручную время главнее пресета профиля.",
        "How long the screen stays on without input. A hand-picked time overrides the profile preset.",
        "无操作后多久关闭屏幕。手动选择的时间优先于配置预设。",
    );
    for (ac, title, current) in [
        (true, t("Отключение экрана: от сети", "Screen off: on AC", "关闭屏幕：接通电源"), display_policy::shown_timeout(timeouts.and_then(|both| both.0), manual[0])),
        (false, t("Отключение экрана: от батареи", "Screen off: on battery", "关闭屏幕：使用电池"), display_policy::shown_timeout(timeouts.and_then(|both| both.1), manual[1])),
    ] {
        // One choice group per card: the panel shows only the first group of a card.
        let icon = if ac { "screen-off-ac" } else { "screen-off-battery" };
        let mut card = menu.add_card(title, Some(help), icon);
        let mut choices = card.add_container("", "card-choice");
        // A time Windows already has joins the six standard choices and is only shown: picking it
        // must not turn the preset's time into a hand-picked one.
        for seconds in display_policy::timeout_choices(current) {
            let label = screen_timeout_label(seconds);
            let action: Option<ActionFn> = if display_policy::STANDARD_TIMEOUTS.contains(&seconds) {
                let shown = label.clone();
                Some(Box::new(move || match display::set_manual_timeout(ac, seconds) {
                    Ok(()) => crate::osd::show(Icon::Display, &format!("{}: {shown}", t("Экран", "Screen", "屏幕")), None),
                    Err(err) => show_error_box(&err),
                }))
            } else {
                None
            };
            choices.add_command_ex(&label, action, None, None, Some("pill"), true, current == Some(seconds));
        }
        if settings::screen_timeout_manual(ac).is_some() {
            choices.add_command_ex(
                t("Вернуть пресету", "Hand back to the profile", "交回配置"),
                Some(Box::new(move || {
                    if let Err(err) = crate::hw::power::release_screen_timeout(ac) {
                        show_error_box(&err);
                    }
                })),
                Some(t("Снова применить тайм-аут профиля", "Apply the profile's timeout again", "重新应用配置的超时")),
                None, Some("pill"), true, false,
            );
        }
    }
}

/// One screen-off time as the owner reads it: minutes when whole, seconds otherwise.
fn screen_timeout_label(seconds: u32) -> String {
    if seconds == 0 {
        return t("Никогда", "Never", "从不").to_string();
    }
    if seconds % 60 == 0 {
        format!("{} {}", seconds / 60, t("мин", "min", "分钟"))
    } else {
        format!("{} {}", seconds, t("с", "s", "秒"))
    }
}

fn build_display_filter_section(menu: &mut SubMenu<'_>) {
    use settings::{ColorProfile, DisplayFilter};
    let hdr = crate::hw::display_hdr::any_hdr_active();
    let paused = t("Цветовые фильтры приостановлены, пока включён HDR", "Colour filters are paused while HDR is on", "HDR 开启时暂停色彩滤镜");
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
                "Точные цвета встроенного экрана для интернета, фото и офиса",
                "Accurate colours on the built-in screen for the web, photos and office work",
                "内置屏幕上适合网页、照片与办公的准确色彩",
            ),
            ColorProfile::DisplayP3 => t(
                "Широкий охват, как у экранов Apple (Display P3)",
                "Wide gamut, as on Apple displays (Display P3)",
                "与 Apple 显示屏一致的广色域（Display P3）",
            ),
        };
        let mut card = menu.add_card(
            t("Цветовой профиль", "Colour profile", "色彩配置"),
            Some(if hdr { paused } else { profile_help }),
            "color",
        );
        let mut profiles = card.add_container("", "card-choice");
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
                None, None, Some("pill"), !hdr, profile == choice,
            );
        }
    }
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
    let mut card = menu.add_card(
        t("Защита зрения и отдых глаз", "Eye comfort and breaks", "护眼与休息"),
        Some(if hdr { paused } else { help }),
        "eye",
    );
    card.add_command_ex(
        t("Защита зрения", "Eye comfort", "护眼"),
        Some(Box::new(move || {
            let next = if current == DisplayFilter::EyeComfort { DisplayFilter::Off } else { DisplayFilter::EyeComfort };
            settings::set_display_filter(next);
            crate::hw::display_filter::apply_saved();
        })),
        None, None, Some("switch"), !hdr, current == DisplayFilter::EyeComfort,
    );
    let mut page = card.add_container(t("Комфорт глаз", "Eye comfort", "护眼"), "card-context");
    page.add_item(t("Режим изображения", "Picture mode", "画面模式"), None, false, false, None);
    let mut seg = page.add_container("", "segment");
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
            None, None, Some("pill"), !hdr, current == choice,
        );
    }
    if current == DisplayFilter::EyeComfort && !hdr {
        let warmth = settings::eye_warmth();
        page.add_item(t("Теплота оттенка", "Tint warmth", "色调暖度"), None, false, false, None);
        let mut slider = page.add_container("", "slider");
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
        }
    }
    build_eye_breaks_section(&mut page);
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
    menu.add_item(t("Подсветка клавиатуры", "Keyboard backlight", "键盘背光"), None, false, false, None);
    let current_level = settings::keyboard_backlight();
    let levels = [
        (BacklightLevel::Off, t("Выкл.", "Off", "关闭")),
        (BacklightLevel::Low, t("Слабая", "Weak", "弱")),
        (BacklightLevel::High, t("Сильная", "Strong", "强")),
    ];
    let mut seg = menu.add_container("", "backlight-tiles");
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

    let current_timeout = settings::keyboard_backlight_timeout();
    let current_label = timeout_label(u32::from(current_timeout));
    let mut card = menu.add_card(
        t("Автоотключение и расписание", "Timeout and schedule", "超时与计划"),
        Some(t("Отключение подсветки в простое", "Turn the backlight off when idle", "空闲时关闭背光")),
        "time",
    );
    let mut timeout_menu = card.add_submenu_ex("", None, Some(&current_label), Some("card-choice"));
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

    let sched_enabled = settings::backlight_schedule_enabled();
    let sched_toggle = schedule.clone();
    let mut context = card.add_container(t("Расписание подсветки", "Backlight schedule", "背光计划"), "card-context");
    context.add_command_ex(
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

    let mut menu = context.add_submenu_ex(
        t("Часы и уровень подсветки", "Hours and backlight level", "时间与背光亮度"),
        None, None, Some("collection"),
    );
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
        t("Переназначение клавиш", "Key remapping", "按键重新映射"),
        None, false, false,
        Some(t("Перехват активен только при назначенном действии. Нажатия не сохраняются.", "Remapping is active only when an action is assigned. Key presses are never stored.", "仅在分配操作时启用重新映射，不存储按键记录。")),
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
        let mut card = menu.add_card(title, yoyo_help, "keyboard");
        let mut page = card.add_submenu_ex("", None, Some(&badge), Some("card-choice"));
        for choice in Action::ALL {
            let confirm_yoyo = key == hotkeys::YOYO && current == Action::Default && choice != Action::Default;
            let confirmation = format!("yoyo/{}", choice.code());
            let armed = confirm_yoyo && is_armed(&confirmation);
            let help = if armed {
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
                help, None, (confirm_yoyo && !armed).then_some("choice-confirm"), true, current == choice,
            );
        }
    }
}

fn build_media_seek_section(menu: &mut SubMenu<'_>, hwnd: isize) {
    if !crate::hw::touchpad::input::can_seek() {
        return;
    }
    let enabled = settings::media_seek_enabled();
    let mut card = menu.add_card(
        t("Перемотка медиа четырьмя пальцами", "Four-finger media scrubbing", "四指拖动媒体进度"),
        Some(t("Ведите четырьмя пальцами влево или вправо", "Drag four fingers left or right", "四指向左或向右拖动")),
        "video",
    );
    card.add_command_ex(
        t("Тест", "Test", "测试"),
        Some(Box::new(|| crate::osd::show_progress(
            Icon::Touchpad, t("Перемотка", "Media scrubbing", "拖动媒体进度"), 0.6,
        ))),
        None, None, Some("card-action"), true, false,
    );
    card.add_command_ex(
        t("Разрешить перемотку", "Enable media seeking", "启用快进和快退"),
        Some(Box::new(move || {
            settings::set_media_seek_enabled(!enabled);
            crate::hw::touchpad::input::settings_changed(hwnd);
        })),
        Some(t("Шкала следует за пальцами. Отпустите их, чтобы перейти к выбранному моменту", "The preview follows your fingers. Lift them to seek", "预览随手指移动，抬起手指后跳转")),
        None, Some("switch"), true, enabled,
    );
    let mut page = card.add_container(t("Жесты Windows", "Windows gestures", "Windows 手势"), "card-context");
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
    let mut seg = menu.add_container("", "haptic-tiles");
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
        t("Жесты вдоль краёв и углы", "Edge gestures and corners", "边缘和角落手势"),
        None,
        false,
        false,
        None,
    );
    for (gesture, label, tip, icon) in [
        (
            TouchpadEdgeGesture::Brightness,
            t("Яркость (левый край)", "Brightness (left edge)", "亮度（左边缘）"),
            t(
                "Проведите вверх или вниз у левого края",
                "Slide up or down along the left edge",
                "沿左边缘上下滑动",
            ),
            "brightness",
        ),
        (
            TouchpadEdgeGesture::Volume,
            t("Громкость (правый край)", "Volume (right edge)", "音量（右边缘）"),
            t(
                "Проведите вверх или вниз у правого края",
                "Slide up or down along the right edge",
                "沿右边缘上下滑动",
            ),
            "volume",
        ),
    ] {
        let enabled = is_gesture_enabled(gesture);
        let mut card = menu.add_card(label, Some(tip), icon);
        card.add_command_ex(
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

    build_media_seek_section(menu, hwnd);
    use crate::hw::touchpad::Gesture;
    if !Gesture::ALL.into_iter().any(Gesture::is_supported) {
        return;
    }
    let mut card = menu.add_card(
        t("Нажатия в углах и смахивания", "Corner presses and edge swipes", "角落按压和边缘滑动"),
        None, "touchpad",
    );
    let mut page = card.add_submenu_ex(
        t("Назначения жестов", "Gesture actions", "手势操作"),
        None, None, Some("card-link"),
    );
    let corners = [
        (Gesture::LeftCorner, t("Нажатие в левом верхнем углу", "Press the top-left corner", "按压左上角")),
        (Gesture::RightCorner, t("Нажатие в правом верхнем углу", "Press the top-right corner", "按压右上角")),
        (Gesture::BottomLeft, t("Нажатие в левом нижнем углу", "Press the bottom-left corner", "按压左下角")),
        (Gesture::BottomRight, t("Нажатие в правом нижнем углу", "Press the bottom-right corner", "按压右下角")),
    ];
    if corners.iter().any(|(gesture, _)| gesture.is_supported()) {
        page.add_item(t("Нажатия в углах", "Corner presses", "角落按压"), None, false, false, None);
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
        page.add_item(
            t("Действия по смахиванию", "Swipe actions", "滑动操作"),
            None, false, false,
            Some(t("Начните у края и проведите к центру", "Start at an edge and swipe in", "从边缘向中心滑动")),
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
    let mut card = menu.add_card(label, None, "touchpad");
    let mut page = card.add_submenu_ex("", None, Some(action_label(current)), Some("card-choice"));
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
    let Ok(mut armed) = ARMED.lock() else { return true };
    if armed.as_ref().is_some_and(|(k, at)| k == key && at.elapsed() < CONFIRM_WINDOW) {
        *armed = None;
        true
    } else {
        *armed = Some((key.to_string(), std::time::Instant::now()));
        false
    }
}

thread_local! {
    /// Only the initiating panel gets a fresh snapshot in the action reply.
    static ACTION_PANEL: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

pub fn action_will_refresh(pid: u32) -> bool {
    ACTION_PANEL.get() == Some(pid)
}

/// The message the last panel action left (text, is error), shown once as a banner.
static PANEL_NOTICE: Mutex<Option<(String, bool)>> = Mutex::new(None);

/// Runs a panel action so that its error and info messages go into the panel (a message box
/// would take the focus and close the panel, or hide behind it).
pub fn run_panel_action(pid: u32, action: &ActionFn) {
    let previous = ACTION_PANEL.replace(Some(pid));
    action();
    ACTION_PANEL.set(previous);
}

#[test]
fn only_the_synchronous_action_reply_replaces_a_refresh() {
    let action: ActionFn = Box::new(|| {
        assert!(action_will_refresh(42));
        assert!(!action_will_refresh(43));
        assert!(!std::thread::spawn(|| action_will_refresh(42)).join().unwrap());
    });
    run_panel_action(42, &action);
    assert!(!action_will_refresh(42));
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
    if ACTION_PANEL.get().is_some() {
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
    let mut card = menu.add_card(
        t("Видео в браузере", "Video in the browser", "浏览器视频"),
        Some(t(
            "Улучшение видео и удвоение частоты кадров работают только от сети",
            "Video enhancement and frame doubling require AC power",
            "仅接通电源时增强视频并将帧率加倍",
        )),
        "video",
    );
    card.add_command_ex(
        t("Улучшать видео", "Enhance video", "增强视频"),
        Some(Box::new(|| settings::toggle_browser_vsr(1))),
        Some(t("Видео с защитой от копирования и сайты, которые запрещают обработку, остаются без изменений",
               "Copy-protected video and sites that forbid processing stay unchanged",
               "受版权保护的视频和禁止处理的网站保持不变")),
        None, Some("switch"), true, on,
    );
    let mut page = card.add_submenu_ex(
        t("Параметры видео", "Video settings", "视频设置"),
        None, None, Some("card-link"),
    );
    let mut smooth = page.add_card(
        t("Плавность видео (RIFE)", "Video smoothness (RIFE)", "视频流畅度 (RIFE)"),
        Some(t("30 → 60 или 60 → 120 кадров/с. Если экран не поддерживает удвоение, сохраняется исходная частота.",
               "30 → 60 or 60 → 120 fps. Keeps the original rate if the display cannot show twice as many frames.",
               "30 → 60 或 60 → 120 帧/秒。如果屏幕刷新率不足，则保留原始帧率。")),
        "video",
    );
    let enabled = bits & 64 == 0;
    let mut seg = smooth.add_container("", "card-choice");
    for (value, label) in [(false, t("Выкл.", "Off", "关")), (true, t("Авто ×2", "Auto ×2", "自动 ×2"))] {
        let stored = if value { 0 } else { 64 };
        seg.add_command_ex(label, Some(Box::new(move || settings::set_browser_vsr_bits(64 | 512, stored))), None, None, Some("pill"), on, enabled == value);
    }
    // Bit 11 enables video HDR. Each tuning field holds step + 1, zero uses the default.
    let hdr = bits & 2048 != 0;
    let mut hdr_card = page.add_card(
        t("HDR для SDR-видео", "HDR for SDR video", "为 SDR 视频启用 HDR"),
        Some(t("Требуется HDR в Windows и поддержка браузера. Яркость зависит от экрана",
               "Requires Windows HDR and browser support. Brightness depends on the display",
               "需要 Windows HDR 和浏览器支持。亮度取决于显示器")), "video");
    hdr_card.add_command_ex(t("Расширить диапазон яркости", "Expand brightness range", "扩展亮度范围"),
        Some(Box::new(|| settings::toggle_browser_vsr(2048))), None, None, Some("switch"), on, hdr);
    let mut tuning = hdr_card.add_submenu_ex(t("Настроить HDR", "Adjust HDR", "调整 HDR"), None, None, Some("card-link"));
    for (shift, title, unit, base, increment, default) in [
        (12, t("Пиковая яркость", "Peak brightness", "峰值亮度"), t(" нит", " nits", " 尼特"), 150, 50, 9),
        (37, t("Яркость бликов", "Highlight brightness", "高光亮度"), "%", 20, 4, 15),
        (17, t("Яркость полутонов", "Middle grey", "中灰亮度"), "%", 50, 5, 10),
        (32, t("Яркость полутеней", "Shadow brightness", "暗部亮度"), "%", 50, 5, 10),
        (22, t("Контраст", "Contrast", "对比度"), "%", 50, 5, 10),
        (27, t("Насыщенность", "Saturation", "饱和度"), "%", 0, 10, 10),
    ] {
        let stored = if shift == 37 { settings::hdr_highlights() } else if shift == 32 { settings::hdr_shadows() } else { (bits >> shift) & 31u32 };
        let code = |i: u32| match (shift, i) {
            (12, 0..=4) => 22 + i,
            (12, 5..=25) => i - 4,
            _ => i + 1,
        };
        let count = if shift == 12 { 28 } else { 21 };
        let selected = (0..count).find(|&i| code(i) == stored).unwrap_or(default);
        tuning.add_item(title, None, false, false, None);
        let field = format!("video-hdr-{}", (shift - 12) / 5);
        let mut slider = tuning.add_container("", "slider");
        for i in 0..count {
            let (mask, value) = if shift == 37 { (0, 32 + code(i)) } else if shift == 32 { (0, code(i)) } else { (31 << shift, code(i) << shift) };
            let label = format!("{}{unit}", base + increment * i);
            slider.add_command_ex(&label, Some(Box::new(move ||
                settings::set_browser_vsr_bits(mask, value)
            )), Some(title), None, Some(&field), true, i == selected);
        }
    }
    tuning.add_command_ex(t("Сбросить настройки HDR", "Reset HDR settings", "重置 HDR 设置"),
        Some(Box::new(settings::reset_video_hdr)), None, None, None, true, false);
    // (bit, title, help, needs the badge)
    let mut switches: Vec<(u32, &str, Option<&str>, bool)> = vec![
        (2, t("Плашка VSR", "VSR badge", "VSR 标记"), Some(t("В правом верхнем углу видео", "In the video's top-right corner", "显示在视频右上角")), false),
        (4, t("Подробности на плашке", "Details on the badge", "在标记上显示详情"),
            Some(t("Размеры, кадры/с и время обработки", "Sizes, frame rate and processing time", "尺寸、帧率和处理用时")), true),
    ];
    if browser_vsr::npu_model_present() {
        switches.insert(0, (16, t("Апскейлинг на NPU", "Upscaling on the NPU", "NPU 超分"),
            Some(t("Опыт: видео до 480p увеличивается без блоков и лесенок (144p → 360p, 240p → 480p, 360p и 480p → 720p), 720p и выше остаётся оригиналом. Кадры достраивает RIFE, если он включён. Нужен WebNN в браузере, запуск около 30 с, только от зарядки",
                   "Experimental: video up to 480p is enlarged without blocks and jaggies (144p → 360p, 240p → 480p, 360p and 480p → 720p); 720p and above stays original. RIFE adds frames when it is on. Needs WebNN in the browser, starts in about 30 s, only on the charger",
                   "实验功能：480p 及以下视频放大并去除色块和锯齿（144p → 360p，240p → 480p，360p 和 480p → 720p），720p 及以上保持原样。开启 RIFE 时由其补帧。需要浏览器支持 WebNN，启动约需 30 秒，仅在接通电源时")), false));
    }
    // Shown with or without the NPU: it splits whatever is switched on (upscaling, frame generation).
    switches.push((8, t("Сравнить с оригиналом", "Compare with the original", "与原始画面对比"),
        Some(t("Полоса посередине: слева оригинал, справа то, что включено",
               "A bar in the middle: the original on the left, what is switched on on the right",
               "中间一条竖线：左侧为原始画面，右侧为已开启的效果")), false));
    for (bit, title, help, needs_badge) in switches {
        page.add_command_ex(
            title,
            Some(Box::new(move || settings::toggle_browser_vsr(bit))),
            help, None, Some("switch"), on && (!needs_badge || bits & 2 != 0), bits & bit != 0,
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

