use super::catalog::{
    DriverCheckResult, DriverComponent, DriverUpdate, check_drivers, download_and_run_verified_installer,
    download_and_save_dialog, verify_download_to_temp,
};
use super::transfer::{export_drivers, import_drivers, open_file_dialog, save_file_dialog};
use crate::menu_builder::SubMenu;
use grandhonor_core::locale::t;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const BIOS_ID: i32 = 23;

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct CliDiagOutput<'a> {
    is_complete: bool,
    component_count: usize,
    failures: &'a [String],
    packages: Vec<CliPackage<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct CliPackage<'a> {
    id: i32,
    display_name: &'a str,
    current_version: &'a str,
    version: &'a str,
    is_update: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct CliVerifyOutput<'a> {
    id: i32,
    version: &'a str,
    extension: String,
    size: u64,
}

pub fn run_cli(component: Option<i32>) -> i32 {
    let result = match check_drivers() {
        Ok(r) => r,
        Err(err) => {
            crate::log::error(&format!("Driver diagnostics failed: {err}"));
            eprintln!("{err}");
            return 1;
        }
    };

    if let Some(id) = component {
        let Some(pkg) = result.updates.iter().find(|u| u.component.id == id) else {
            return 2;
        };
        match verify_download_to_temp(pkg) {
            Ok((extension, size)) => {
                let out = CliVerifyOutput {
                    id: pkg.component.id,
                    version: &pkg.version,
                    extension,
                    size,
                };
                if let Ok(json) = serde_json::to_string(&out) {
                    println!("{json}");
                }
                0
            }
            Err(err) => {
                crate::log::error(&format!("Driver verification failed: {err}"));
                eprintln!("{err}");
                1
            }
        }
    } else {
        let out = CliDiagOutput {
            is_complete: result.is_complete,
            component_count: result.components.len(),
            failures: &result.failures,
            packages: result
                .updates
                .iter()
                .map(|u| CliPackage {
                    id: u.component.id,
                    display_name: &u.component.display_name,
                    current_version: &u.component.current_version,
                    version: &u.version,
                    is_update: u.is_update,
                })
                .collect(),
        };
        if let Ok(json) = serde_json::to_string(&out) {
            println!("{json}");
        }
        if result.is_complete { 0 } else { 1 }
    }
}

#[derive(Default)]
struct PanelData {
    result: Option<DriverCheckResult>,
    message: Option<String>,
}

#[derive(Clone, Default)]
pub struct DriverPanel {
    data: Arc<Mutex<PanelData>>,
}

impl DriverPanel {
    pub fn pending_update_count(&self) -> usize {
        self.data
            .lock()
            .ok()
            .and_then(|d| d.result.as_ref().map(|r| r.updates.iter().filter(|u| u.is_update).count()))
            .unwrap_or(0)
    }

    pub fn build(&self, page: &mut SubMenu<'_>) {
        let snapshot = self.data.lock().ok().map(|d| (d.message.clone(), d.result.clone()));
        let mut check = page.add_card(
            t("Каталог драйверов HONOR", "HONOR driver catalogue", "HONOR 驱动目录"),
            Some(t("Проверка драйверов и BIOS по каталогу HONOR", "Check drivers and BIOS against the HONOR catalogue", "根据 HONOR 目录检查驱动和 BIOS")),
            "driver",
        );
        let this = self.clone();
        check.add_command_ex(
            t("Проверить обновления", "Check for updates", "检查更新"),
            Some(Box::new(move || {
                this.in_background(|p| p.scan());
            })),
            None,
            None,
            Some("card-primary"),
            !busy(),
            false,
        );

        if let Some((msg, res)) = snapshot {
            if let Some(m) = msg {
                page.add_command_ex(&m, None, None, None, Some("banner"), true, false);
            }
            if let Some(r) = res {
                let available: HashMap<i32, &DriverUpdate> =
                    r.updates.iter().map(|u| (u.component.id, u)).collect();
                let updates: Vec<&DriverComponent> = r
                    .components
                    .iter()
                    .filter(|c| available.get(&c.id).is_some_and(|u| u.is_update))
                    .collect();
                let others: Vec<&DriverComponent> = r
                    .components
                    .iter()
                    .filter(|c| available.get(&c.id).is_none_or(|u| !u.is_update))
                    .collect();

                if !updates.is_empty() {
                    page.add_item(
                        t("Доступные обновления", "Available updates", "可用更新"),
                        None,
                        false,
                        false,
                        None,
                    );
                    self.add_driver_cards(page, updates, &available, true);
                }

                if !others.is_empty() {
                    let badge = others.len().to_string();
                    let mut section = page.add_submenu_ex(
                        t("Все остальные компоненты", "Other components", "其他组件"),
                        Some(t(
                            "Установленные драйверы и пакеты каталога",
                            "Installed drivers and catalogue packages",
                            "已安装的驱动程序和目录软件包",
                        )),
                        Some(&badge),
                        Some("collection"),
                    );
                    self.add_driver_cards(&mut section, others, &available, false);
                }
            }
        }

    }

    pub fn build_backup(&self, page: &mut SubMenu<'_>) {
        let mut tools = page.add_card(
            t("Резервная копия драйверов", "Driver backup", "驱动备份"),
            Some(t("Сохранить драйверы в архив или восстановить из копии", "Save drivers to an archive or restore from a backup", "将驱动保存到压缩包或从备份恢复")),
            "archive",
        );
        let this_exp = self.clone();
        tools.add_command_ex(
            t("Экспорт", "Export", "导出驱动"),
            Some(Box::new(move || this_exp.export())),
            Some(t("Сохранить все драйверы в архив", "Save all drivers to an archive", "将所有驱动保存为压缩包")),
            None,
            Some("card-action"),
            !busy(),
            false,
        );
        let this_imp = self.clone();
        tools.add_command_ex(
            t("Импорт", "Import", "导入驱动"),
            Some(Box::new(move || this_imp.import())),
            Some(t("Вернуть драйверы из архива", "Restore drivers from an archive", "从压缩包还原驱动")),
            None,
            Some("card-action"),
            !busy(),
            false,
        );
    }

    fn add_driver_cards(
        &self,
        target: &mut SubMenu<'_>,
        mut rows: Vec<&DriverComponent>,
        available: &HashMap<i32, &DriverUpdate>,
        is_update_group: bool,
    ) {
        rows.sort_by(|a, b| {
            (a.id != BIOS_ID)
                .cmp(&(b.id != BIOS_ID))
                .then_with(|| a.display_name.to_ascii_lowercase().cmp(&b.display_name.to_ascii_lowercase()))
        });
        for comp in rows {
            let update = available.get(&comp.id).copied();
            let cur_ver = if comp.current_version == "0" {
                "—"
            } else {
                &comp.current_version
            };
            let badge = match update {
                Some(u) if u.is_update => format!("{cur_ver} → {}", u.version),
                Some(u) if cur_ver == "—" => u.version.clone(),
                Some(_) | None => cur_ver.to_string(),
            };
            let mut details = if is_update_group {
                update
                    .and_then(|u| u.release_date.as_ref().map(|d| format!("{} {d}", t("От", "Released", "发布于"))))
                    .unwrap_or_else(|| t("Проверенный пакет HONOR", "Verified HONOR package", "已验证的 HONOR 软件包").to_string())
            } else {
                let mut text = format!("{}{cur_ver}", t("Установлено: ", "Installed: ", "已安装："));
                if let Some(u) = update {
                    text.push_str("  ·  ");
                    text.push_str(t("Каталог: ", "Catalogue: ", "目录："));
                    text.push_str(&u.version);
                    if let Some(date) = &u.release_date {
                        text.push_str(&format!(" ({date})"));
                    }
                }
                text
            };
            if let Some(dev) = &comp.device_name
                && !dev.eq_ignore_ascii_case(&comp.display_name)
            {
                details.push_str("  ·  ");
                details.push_str(dev);
            }

            let Some(upd) = update.cloned() else {
                target.add_command_ex(&comp.display_name, None, Some(&details), Some(&badge), Some("driver"), true, false);
                continue;
            };

            let title = format!("{} · {badge}", comp.display_name);
            let summary = if comp.id == BIOS_ID && is_update_group {
                if crate::menu_builder::is_armed("driver:bios") {
                    t("Сохраните работу. Ноутбук перезагрузится сам.", "Save your work. The laptop restarts automatically.", "请保存工作。笔记本电脑会自动重启。")
                } else {
                    t("От сети и при заряде от 30%", "AC power and 30% charge required", "需要接通电源且电量不低于 30%")
                }
            } else {
                &details
            };
            let mut item = if is_update_group {
                target.add_card(&title, Some(summary), "driver")
            } else {
                target.add_submenu_ex(&comp.display_name, Some(&details), Some(&badge), Some("driver"))
            };
            if comp.id != BIOS_ID && upd.is_update {
                let u_inst = upd.clone();
                let this_inst = self.clone();
                let key = format!("driver:{}", comp.id);
                let armed = crate::menu_builder::is_armed(&key);
                item.add_command_ex(
                    if installing() {
                        t("Установка…", "Installing…", "正在安装…")
                    } else if armed {
                        t("Подтвердить", "Confirm install", "确认安装")
                    } else {
                        t("Установить", "Install", "安装")
                    },
                    Some(Box::new(move || {
                        if crate::menu_builder::confirmed(&key) {
                            this_inst.install_in_background(u_inst.clone(), false);
                        }
                    })),
                    Some(t(
                        "Перед установкой проверяются целостность и подпись HONOR",
                        "Integrity and HONOR's signature are checked before installing",
                        "安装前会校验完整性和 HONOR 签名",
                    )),
                    None,
                    Some(if armed { "card-danger" } else { "card-action" }),
                    !busy(),
                    false,
                );
            }
            if comp.id == BIOS_ID && upd.is_update {
                let u_bios = upd.clone();
                let this_bios = self.clone();
                let armed = crate::menu_builder::is_armed("driver:bios");
                item.add_command_ex(
                    if installing() {
                        t("Установка…", "Installing…", "正在安装…")
                    } else if armed {
                        t("Подтвердить BIOS", "Confirm BIOS update", "确认 BIOS 更新")
                    } else {
                        t("Установить BIOS", "Install BIOS", "安装 BIOS")
                    },
                    Some(Box::new(move || {
                        if crate::menu_builder::confirmed("driver:bios") {
                            this_bios.install_in_background(u_bios.clone(), true);
                        }
                    })),
                    Some(t(
                        "Подключите зарядку и сохраните работу. Перед запуском проверяется подпись HONOR.",
                        "Plug in the charger and save your work. HONOR’s signature is checked before running.",
                        "请接通电源并保存工作。运行前会校验 HONOR 签名。",
                    )),
                    None,
                    Some(if armed { "card-danger" } else { "card-primary" }),
                    !busy(),
                    false,
                );
            }

            let mut context;
            let details = if is_update_group {
                context = item.add_container(t("Пакет обновления", "Update package", "更新包"), "card-context");
                &mut context
            } else {
                &mut item
            };
            if comp.id == BIOS_ID {
                details.add_command_ex(
                    t("Перед обновлением BIOS", "Before updating the BIOS", "更新 BIOS 前"),
                    None,
                    Some(t(
                        "Подключите зарядку и сохраните работу. Не выключайте ноутбук, пока идёт обновление: он сам перезагрузится.",
                        "Plug in the charger and save your work. Do not turn the laptop off while it updates; it restarts by itself.",
                        "请接通电源并保存工作。更新期间请勿关机，笔记本会自动重启。",
                    )),
                    None, Some("banner"), true, false,
                );
            }
            let u_save = upd.clone();
            let this_save = self.clone();
            details.add_command_ex(
                t("Сохранить проверенный пакет", "Save verified package", "保存已验证的软件包"),
                Some(Box::new(move || {
                    let u = u_save.clone();
                    this_save.in_background(move |p| p.save_package(&u));
                })),
                Some(t(
                    "Скачать, проверить и сохранить в выбранную папку",
                    "Download, check and save to a folder you choose",
                    "下载、校验并保存到所选文件夹",
                )),
                None,
                Some(if comp.id == BIOS_ID { "cta" } else { "card" }),
                !busy(),
                false,
            );
        }
    }

    fn set_message(&self, msg: String) {
        if let Ok(mut d) = self.data.lock() {
            d.message = Some(msg);
        }
    }

    fn scan(&self) {
        match check_drivers() {
            Ok(res) => {
                let count = res.updates.iter().filter(|u| u.is_update).count();
                let msg = if res.is_complete {
                    match grandhonor_core::locale::language() {
                        grandhonor_core::locale::AppLanguage::Russian => format!("Проверка завершена · обновлений: {count}"),
                        grandhonor_core::locale::AppLanguage::Chinese => format!("检查完成 · 可用更新：{count}"),
                        grandhonor_core::locale::AppLanguage::English => format!("Scan complete · {count} update(s)"),
                    }
                } else {
                    // Name what went unanswered; a long list keeps its first five names.
                    let names = res.failures.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
                    let hidden = res.failures.len().saturating_sub(5);
                    let extra = if hidden > 0 { format!(" +{hidden}") } else { String::new() };
                    let list = if names.is_empty() { String::new() } else { format!(" ({names}{extra})") };
                    match grandhonor_core::locale::language() {
                        grandhonor_core::locale::AppLanguage::Russian => format!(
                            "Не удалось получить ответы: {}{list}. Повторите проверку.",
                            res.failed_requests
                        ),
                        grandhonor_core::locale::AppLanguage::Chinese => format!(
                            "未获得有效响应的请求数：{}{list}。请重新检查。",
                            res.failed_requests
                        ),
                        grandhonor_core::locale::AppLanguage::English => format!(
                            "Requests without a usable response: {}{list}. Run the check again.",
                            res.failed_requests
                        ),
                    }
                };
                if let Ok(mut d) = self.data.lock() {
                    d.result = Some(res);
                    d.message = Some(msg);
                }
            }
            Err(err) => {
                crate::log::error(&format!("Driver check failed: {err}"));
                self.set_message(
                    t(
                        "Проверка не завершилась. Проверьте подключение к сети.",
                        "The check failed. Check your network connection.",
                        "检查失败，请检查网络连接。",
                    )
                    .to_string(),
                );
            }
        }
    }

    fn save_package(&self, update: &DriverUpdate) {
        match download_and_save_dialog(update) {
            Ok(Some(_)) => {
                self.set_message(
                    t(
                        "Проверенный пакет сохранён.",
                        "Verified package saved.",
                        "已保存验证过的软件包。",
                    )
                    .to_string(),
                );
            }
            Ok(None) => {}
            Err(err) => {
                crate::log::error(&format!("Driver download failed: {err}"));
                self.set_message(crate::menu_builder::localize_error(&err));
            }
        }
    }

    /// BIOS flashing is refused unless the charger is connected and the battery has 30 %:
    /// a power loss during the flash can leave the laptop unable to start.
    fn install_bios(&self, update: &DriverUpdate) -> bool {
        if !bios_power_ok() {
            self.set_message(
                t(
                    "Для обновления BIOS подключите зарядку; заряд должен быть не ниже 30%.",
                    "Connect the charger; the battery must be at least 30% to update the BIOS.",
                    "请接通电源，且电量需不低于 30% 才能更新 BIOS。",
                )
                .to_string(),
            );
            return false;
        }
        self.install_direct(update, true)
    }

    /// A check of the catalogue, a package download, an export or an import takes seconds to
    /// minutes: it runs on its own thread and the panel keeps asking until it is done.
    /// One driver job at a time (install, check, download, export, import): they share `BUSY`.
    /// Returns false when nothing was started.
    fn in_background(&self, work: impl FnOnce(&DriverPanel) + Send + 'static) -> bool {
        if BUSY.swap(true, Ordering::AcqRel) {
            self.set_message(t("Подождите: идёт другая операция с драйверами", "Please wait: another driver task is running", "请稍候：另一项驱动任务正在进行").to_string());
            return false;
        }
        let this = self.clone();
        let spawned = std::thread::Builder::new().name("drivers-work".into()).spawn(move || {
            work(&this);
            BUSY.store(false, Ordering::Release);
        });
        if spawned.is_err() {
            BUSY.store(false, Ordering::Release);
            return false;
        }
        true
    }

    /// Downloading and installing takes minutes; the user already confirmed with a second click.
    fn install_in_background(&self, update: DriverUpdate, bios: bool) {
        if busy() {
            self.set_message(t("Подождите: идёт другая операция с драйверами", "Please wait: another driver task is running", "请稍候：另一项驱动任务正在进行").to_string());
            return;
        }
        INSTALLING.store(true, Ordering::Release);
        let started = self.in_background(move |this| {
            let ok = if bios { this.install_bios(&update) } else { this.install_direct(&update, false) };
            INSTALLING.store(false, Ordering::Release);
            // The panel may be closed by now: say how it ended; details are on the Drivers page.
            let (icon, text) = if ok {
                (crate::osd::Icon::Normal, t("Драйвер установлен", "Driver installed", "驱动已安装"))
            } else {
                (crate::osd::Icon::Warning, t("Установка не удалась — подробности в «Драйверах»", "Install failed — see Drivers", "安装失败，详见「驱动」"))
            };
            crate::osd::notify(icon, text);
        });
        if !started {
            INSTALLING.store(false, Ordering::Release);
        }
    }

    /// Returns true when the installer ran and reported success.
    fn install_direct(&self, update: &DriverUpdate, bios: bool) -> bool {
        let this = self.clone();
        let confirm = move |_: &str| -> bool {
            // The download can take minutes: check the power again right before flashing.
            if bios && !bios_power_ok() {
                this.set_message(power_refusal().to_string());
                return false;
            }
            true
        };

        match download_and_run_verified_installer(update, confirm) {
            Ok(None) => false,
            Ok(Some(code @ (0 | 3010 | 1641))) => {
                self.scan();
                self.set_message(if code == 3010 || code == 1641 {
                    t(
                        "Установщик завершён. Требуется перезагрузка.",
                        "Installer succeeded. Restart required.",
                        "安装完成，需要重启。",
                    )
                    .to_string()
                } else {
                    t(
                        "Драйвер установлен. Список версий обновлён.",
                        "Driver installed. Versions refreshed.",
                        "驱动已安装，版本已刷新。",
                    )
                    .to_string()
                });
                true
            }
            Ok(Some(code)) => {
                self.set_message(match grandhonor_core::locale::language() {
                    grandhonor_core::locale::AppLanguage::Russian => {
                        format!("Установщик завершился с кодом {code}.")
                    }
                    grandhonor_core::locale::AppLanguage::Chinese => {
                        format!("安装程序返回代码 {code}。")
                    }
                    grandhonor_core::locale::AppLanguage::English => {
                        format!("The installer returned {code}.")
                    }
                });
                false
            }
            Err(err) => {
                crate::log::error(&format!("Driver installation failed: {err}"));
                self.set_message(crate::menu_builder::localize_error(&err));
                false
            }
        }
    }

    fn export(&self) {
        let Ok(Some(path)) = save_file_dialog(
            t("Экспорт драйверов", "Export drivers", "导出驱动"),
            "GrandHonor-drivers.zip",
            "ZIP (*.zip)",
            "*.zip",
            "zip",
        ) else {
            return;
        };
        // The dialog runs while the panel waits (it stays open); the export itself in the background.
        self.in_background(move |p| p.apply_transfer_result(export_drivers(&path), false));
    }

    fn import(&self) {
        let Ok(Some(path)) = open_file_dialog(
            t("Импорт драйверов", "Import drivers", "导入驱动"),
            "Drivers (*.zip;*.inf)",
            "*.zip;*.inf",
        ) else {
            return;
        };
        self.in_background(move |p| p.apply_transfer_result(import_drivers(&path), true));
    }

    fn apply_transfer_result(&self, res: grandhonor_core::protocol::DriverTransferResult, imported: bool) {
        if res.succeeded {
            if imported {
                self.scan();
            }
            let msg = if res.reboot_required {
                t(
                    "Операция завершена. Нужна перезагрузка.",
                    "Driver transfer completed. Restart required.",
                    "驱动传输已完成，需要重启。",
                )
                .to_string()
            } else {
                let count = res.package_count;
                match grandhonor_core::locale::language() {
                    grandhonor_core::locale::AppLanguage::Russian => format!("Обработано пакетов: {count}"),
                    grandhonor_core::locale::AppLanguage::Chinese => format!("已处理软件包：{count}"),
                    grandhonor_core::locale::AppLanguage::English => format!("Packages processed: {count}"),
                }
            };
            self.set_message(msg);
        } else if let Some(err) = res.error {
            self.set_message(crate::menu_builder::localize_error(&err));
        }
    }
}

/// BIOS flashing needs the charger and a known charge of at least 30 % (an unknown charge,
/// 255, is refused): a power loss while flashing can leave the laptop unable to start.
fn bios_power_ok() -> bool {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) }.is_ok()
        && status.ACLineStatus == 1
        && status.BatteryLifePercent != 255
        && status.BatteryLifePercent >= 30
}

fn power_refusal() -> &'static str {
    t(
        "Для обновления BIOS подключите зарядку; заряд должен быть не ниже 30%.",
        "Connect the charger; the battery must be at least 30% to update the BIOS.",
        "请接通电源，且电量需不低于 30% 才能更新 BIOS。",
    )
}

static INSTALLING: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);

/// True while driver work runs in the background (install, check, download, export, import).
pub fn busy() -> bool {
    BUSY.load(Ordering::Acquire) || INSTALLING.load(Ordering::Acquire)
}

/// True while a driver or BIOS package downloads and installs (the panel keeps asking).
pub fn installing() -> bool {
    INSTALLING.load(Ordering::Acquire)
}
