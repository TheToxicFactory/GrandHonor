<div align="center">

<img src="docs/images/icon.png" width="96" alt="GrandHonor 图标">

# GrandHonor

**为荣耀 MagicBook 笔记本打造的轻量、无广告控制中心。**<br>
Fn 键、电池养护、风扇与传感器、屏幕色彩与驱动 —— 无需荣耀电脑管家。

[![最新版本](https://img.shields.io/github/v/release/TheToxicFactory/GrandHonor?style=flat-square&color=0A84FF&label=release)](https://github.com/TheToxicFactory/GrandHonor/releases/latest)
[![下载量](https://img.shields.io/github/downloads/TheToxicFactory/GrandHonor/total?style=flat-square&color=30D158)](https://github.com/TheToxicFactory/GrandHonor/releases)
[![Windows 11](https://img.shields.io/badge/Windows%2011-x64-0078D4?style=flat-square&logo=windows11&logoColor=white)](#系统要求)
[![Rust](https://img.shields.io/badge/made%20with-Rust-B7410E?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![MIT 许可证](https://img.shields.io/github/license/TheToxicFactory/GrandHonor?style=flat-square&color=8E8E93)](LICENSE)

[English](README.md) · [Русский](README.ru.md) · **简体中文**

### [⬇ 下载 GrandHonor](https://github.com/TheToxicFactory/GrandHonor/releases/latest)

<img src="docs/images/fixture-display.png" width="760" alt="GrandHonor 2.8.3 面板，含明确标记的模拟数据">

</div>

**2.8.3 稳定性候选版本：** 改动、已验证的构建和验收状态见 [PR #1](https://github.com/TheToxicFactory/GrandHonor/pull/1)。公开发布新版本是单独的步骤。

## 为什么选择 GrandHonor

荣耀电脑管家会显示广告、运行沉重且时常出错，但卸载后 Fn 键、触控板手势和电池充电上限都会失效。GrandHonor 安静地完成同样的工作，并补上原厂软件缺少的功能。

- **轻量。** 常驻托盘程序与独立面板。隐藏的面板可能短暂保留在内存中；按状态测量资源，而不承诺零占用。
- **隐私。** 无广告、无账户、无遥测。联网仅用于 GrandHonor 更新检查（含可关闭的每小时检查）、驱动检查或单独的互联网连接检查。
- **控制。** 替代支持的电脑管家和 HONOR OSD 控制。仍需荣耀驱动；不替代荣耀分享或多屏协同。
- **下载校验。** 执行前检查哈希、签名和压缩包；具体[信任边界](docs/compatibility.md#download-and-execution-trust)另有说明。

## 功能

| | |
|---|---|
| ⚡ **电源** | 读取可用的 CPU、GPU、NPU 与内存实时使用率 · CPU 与电池温度、风扇、功率和充电上限 · 接通电源和使用电池可分别选择**节能、平衡、性能和极致**配置，联动 Windows、处理器和荣耀模式（`Fn+P`）· 电源切换预设 · **安静夜间** · **应用配置** |
| 🔋 **电池** | 充电上限：至 70 % 或 100 %· **智能充电** · **单次充满 100 %** · 电池健康度及其变化 · 到达上限、剩余 20 %、过热和睡眠耗电提示 |
| 🖥 **显示** | 内置屏幕刷新率 · **HDR** 电源与应用规则和校准配置 · 色彩配置 **鲜艳、sRGB、P3** · **护眼**和休息提醒 · **屏幕保护**与单色图标 |
| ⌨️ **键盘** | 背光亮度、自动关闭与计划 · 自定义 **Copilot** 键与 **YOYO** 键功能 |
| 🖱 **触控板** | 触觉反馈强度 · 边缘滑动调节亮度与音量 · 在兼容触控板上设置角落操作和单指或双指边缘手势 · 在兼容播放器中用四指拖动播放进度 |
| 🧰 **驱动** | 荣耀驱动与 BIOS 更新 · 驱动备份 · **设备检查**：硬件和 Windows 诊断、设备修复、驱动回退、NVMe 健康状况和系统报告 |
| 🎛 **日常** | 屏幕提示 · `F7` 麦克风（带指示灯）· `F8` 摄像头 · `F12` 截图 · 托盘读数和右键菜单 · English、Русский、中文 |

## 截图

下方图片来自实际运行的 2.8.3 面板，数据明确标记为模拟数据。图片展示界面，不代表硬件测试结果。具体版本、文件哈希和测试范围见[验证记录](docs/validation/2026-12-06/README.md)。

<table>
  <tr>
    <td><img src="docs/images/fixture-battery.png" alt="电源"></td>
    <td><img src="docs/images/fixture-display.png" alt="显示"></td>
    <td><img src="docs/images/fixture-keyboard.png" alt="键盘"></td>
  </tr>
  <tr>
    <td align="center"><sub>电源和传感器</sub></td>
    <td align="center"><sub>色彩和护眼</sub></td>
    <td align="center"><sub>背光和按键</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/fixture-drivers.png" alt="驱动"></td>
    <td><img src="docs/images/fixture-touchpad.png" alt="触控板"></td>
    <td><img src="docs/images/fixture-settings.png" alt="系统"></td>
  </tr>
  <tr>
    <td align="center"><sub>驱动和设备检查</sub></td>
    <td align="center"><sub>触控板</sub></td>
    <td align="center"><sub>系统</sub></td>
  </tr>
</table>

## 安装

1. 从[最新版本](https://github.com/TheToxicFactory/GrandHonor/releases/latest)下载 **GrandHonor-Setup-x64.exe**。
2. 运行并确认管理员权限提示 —— GrandHonor 需要与笔记本固件通信。
3. 保持勾选**开机启动 GrandHonor** 并完成安装。时钟旁会出现 **H** 图标。

> [!TIP]
> 不想安装？解压 **GrandHonor-win-x64.zip** 并运行 `GrandHonor.exe`，功能相同，但不会开机自启。

> [!NOTE]
> 请检查具体版本的签名和 SHA-256。未签名版本可能触发 Windows 信誉保护；运行前请阅读 [FAQ](docs/faq.zh.md)。

### 系统要求

- 具有所需固件接口和驱动的 **荣耀 MagicBook**。ZQC-P / 358H / BIOS 1.12 是此前报告的测试平台；当前候选版本的[兼容性状态](docs/compatibility.md)单独记录。
- **Windows 11** x64。无需其他任何组件或荣耀软件。

## 使用

- **单击托盘图标**打开面板。固定窗口可在切换程序时保持可见；否则单击外部将隐藏它。`Esc` 和 × 关闭可见面板。
- **右键单击**打开快捷菜单：电源模式、护眼、麦克风、打开、退出。
- Fn 键、手势和充电上限需要 GrandHonor 保持运行。关闭面板不会退出；**系统 → 退出**才会完全关闭。

| 按键 | 功能 |
|---|---|
| `Fn+P` | 节能 → 平衡 → 性能 → 极致 |
| `F7` | 麦克风开关（所有麦克风，带按键指示灯） |
| `F8` | 摄像头开关 |
| `F12` | 截图 |
| 刷新率键 | 内置屏幕的 60 Hz（或最低可用刷新率）↔ 最高可用刷新率 |
| Copilot、YOYO（`F11`） | 在**键盘 → 按键**中自选 |

要更新 GrandHonor，请打开 **系统 → 检查 GrandHonor 更新**，有新版本时选择 **安装版本**。安装失败会恢复原版本。要卸载 GrandHonor，请打开 **设置 → 应用 → 已安装的应用 → GrandHonor**。

## 帮助

📖 [使用指南](docs/guide.zh.md) · ❓ [常见问题](docs/faq.zh.md) · 🐞 [报告问题](https://github.com/TheToxicFactory/GrandHonor/issues/new/choose) · 🔒 [安全](SECURITY.md)

报告问题时，请附上**驱动 → 设备检查 → 系统报告**：它会复制型号、BIOS、Windows 版本和事件日志。

## 开发与验收

[构建](docs/development.md) · [架构](docs/architecture.md) · [测试](docs/testing.md) · [发布](docs/release.md) · [稳定性任务状态](docs/stabilization.ru.md) · [电源、界面、视频与 NFC 审查](docs/deep-review-2026-12-06.ru.md)

上方下载链接仍指向已发布版本。本分支的更改在验收完成前属于稳定性候选版本。

## 许可证

GrandHonor 是基于 [MIT 许可证](LICENSE)的免费开源软件。<br>
GrandHonor 是独立项目，与荣耀终端有限公司无关，也未获其认可。HONOR 与 MagicBook 是其所有者的商标。

### 发布记录与后续工作

[版本历史](CHANGELOG.md) · [2.8.3 说明](docs/releases/v2.8.3.md) · [研发交接记录（俄文）](docs/CONTINUITY.ru.md) · [路线图（俄文）](docs/ROADMAP.ru.md)。已验证的候选版本为 **2.8.3**。构建完成不等于已发布 GitHub Release；未经硬件验证的功能不列为已完成。
