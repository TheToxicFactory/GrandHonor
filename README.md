<div align="center">

<img src="docs/images/icon.png" width="96" alt="GrandHonor icon">

# GrandHonor

**A light, ad-free control center for HONOR MagicBook laptops.**<br>
Fn keys, battery care, fans and sensors, display colour and drivers — without HONOR PC Manager.

[![Latest release](https://img.shields.io/github/v/release/TheToxicFactory/GrandHonor?style=flat-square&color=0A84FF&label=release)](https://github.com/TheToxicFactory/GrandHonor/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/TheToxicFactory/GrandHonor/total?style=flat-square&color=30D158)](https://github.com/TheToxicFactory/GrandHonor/releases)
[![Windows 11](https://img.shields.io/badge/Windows%2011-x64-0078D4?style=flat-square&logo=windows11&logoColor=white)](#requirements)
[![Made with Rust](https://img.shields.io/badge/made%20with-Rust-B7410E?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![MIT License](https://img.shields.io/github/license/TheToxicFactory/GrandHonor?style=flat-square&color=8E8E93)](LICENSE)

**English** · [Русский](README.ru.md) · [简体中文](README.zh.md)

### [⬇ Download GrandHonor](https://github.com/TheToxicFactory/GrandHonor/releases/latest)

<img src="docs/images/fixture-display.png" width="760" alt="GrandHonor 2.8.3 panel with clearly labelled synthetic data">

</div>

**2.8.3 stabilization candidate:** changes, verified builds and acceptance status are tracked in [PR #1](https://github.com/TheToxicFactory/GrandHonor/pull/1). Publishing a new public release is a separate step.

## Why GrandHonor

HONOR PC Manager shows ads, feels heavy and often misbehaves — yet without it the Fn keys, touchpad gestures and battery charge limits stop working. GrandHonor does the same job quietly and adds what the stock app is missing.

- **Light.** A resident tray host and a separate panel. Hidden panels may stay warm in memory briefly; resource use is measured per state, not promised to be zero.
- **Private.** No ads, accounts or telemetry. Network requests are for GrandHonor update checks (including the optional hourly check), driver checks or the separate internet check.
- **Controls.** Replaces supported PC Manager and HONOR OSD controls. Keep the required HONOR drivers; HONOR Share and multi-screen collaboration are not replaced.
- **Checked downloads.** Packages pass the implemented hash/signature and archive checks before execution. See [trust boundaries](docs/compatibility.md#download-and-execution-trust) for what those checks establish.

## Features

| | |
|---|---|
| ⚡ **Power** | Live CPU, GPU, NPU and RAM usage where available · CPU and battery temperature, fans, watts and charge limit · **Saver, Balanced, Performance and Maximum** profiles for AC and battery coordinate Windows, the processor and HONOR mode (`Fn+P`) · charger presets · **Quiet nights** · **App profiles** |
| 🔋 **Battery** | Charge limit: up to 70 % or 100 % · **Smart charging** · **Charge to 100 % once** · battery health and its change over time · notices at the limit, at 20 %, when hot and after sleep |
| 🖥 **Display** | Built-in display refresh rate · **HDR** with AC and app rules and calibration profiles · **Vivid, sRGB, P3** colour profiles · **Eye comfort** and eye-break reminders · **Screen care** and monochrome icons |
| ⌨️ **Keyboard** | Backlight level, auto-off and schedule · your own action for the **Copilot** and **YOYO** keys |
| 🖱 **Touchpad** | Haptic strength · edge swipes for brightness and volume · corner actions and one- or two-finger edge swipes on supported touchpads · four-finger media scrubbing in compatible players |
| 🧰 **Drivers** | HONOR driver and BIOS updates · driver backup · **Device check**: hardware and Windows diagnostics, device repair, driver rollback, NVMe health and system report |
| 🎛 **Everyday** | On-screen notices · `F7` microphone with LED · `F8` camera · `F12` screen snip · tray readings and right-click menu · English, Русский, 中文 |

## Screenshots

These are captures of the actual 2.8.3 panel running with explicitly labelled synthetic data. They show the interface, not measured hardware behavior. The [validation record](docs/validation/2026-12-06/README.md) identifies the binary and test scope.

<table>
  <tr>
    <td><img src="docs/images/fixture-battery.png" alt="Power tab"></td>
    <td><img src="docs/images/fixture-display.png" alt="Display tab"></td>
    <td><img src="docs/images/fixture-keyboard.png" alt="Keyboard tab"></td>
  </tr>
  <tr>
    <td align="center"><sub>Power and sensors</sub></td>
    <td align="center"><sub>Colour and eye comfort</sub></td>
    <td align="center"><sub>Backlight and keys</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/fixture-drivers.png" alt="Drivers tab"></td>
    <td><img src="docs/images/fixture-touchpad.png" alt="Touchpad tab"></td>
    <td><img src="docs/images/fixture-settings.png" alt="System tab"></td>
  </tr>
  <tr>
    <td align="center"><sub>Drivers and device check</sub></td>
    <td align="center"><sub>Touchpad</sub></td>
    <td align="center"><sub>System</sub></td>
  </tr>
</table>

## Install

1. Download **GrandHonor-Setup-x64.exe** from the [latest release](https://github.com/TheToxicFactory/GrandHonor/releases/latest).
2. Run it and confirm the administrator prompt — GrandHonor talks to the laptop's firmware.
3. Keep **Start GrandHonor with Windows** ticked and finish. The **H** icon appears next to the clock.

> [!TIP]
> No installer wanted? Unzip **GrandHonor-win-x64.zip** and run `GrandHonor.exe`. It works the same, but does not start with Windows.

> [!NOTE]
> Check the signature status and SHA-256 of the exact release. Unsigned builds can trigger Windows reputation controls; see [FAQ](docs/faq.md) before proceeding.

### Requirements

- An **HONOR MagicBook** with the required firmware interface and drivers. ZQC-P / 358H / BIOS 1.12 was the previously reported test platform; see [candidate compatibility](docs/compatibility.md).
- **Windows 11** x64. Nothing else: no runtimes, no HONOR apps.

## Use

- **Click the tray icon** to open the panel. Pin it to keep it visible across focus changes; otherwise outside click hides it. `Esc` and × close the visible panel.
- **Right-click** for a quick menu: power mode, Eye comfort, microphone, Open, Quit.
- GrandHonor must keep running for the Fn keys, gestures and charge limits. Closing the panel keeps it running; **System → Quit** stops it completely.

| Key | Action |
|---|---|
| `Fn+P` | Saver → Balanced → Performance → Maximum |
| `F7` | Microphone on / off (all microphones, with the key's LED) |
| `F8` | Camera on / off |
| `F12` | Screen snip |
| Refresh-rate key | 60 Hz (or the lowest available rate) ↔ highest available rate on the built-in screen |
| Copilot, YOYO (`F11`) | Your choice in **Keyboard → Keys** |

To update GrandHonor, open **System → Check for GrandHonor updates** and choose **Install version** when one is available. If installation fails, the previous version comes back. To remove GrandHonor, open **Settings → Apps → Installed apps → GrandHonor**.

## Help

📖 [User guide](docs/guide.md) · ❓ [FAQ and troubleshooting](docs/faq.md) · 🐞 [Report a problem](https://github.com/TheToxicFactory/GrandHonor/issues/new/choose) · 🔒 [Security](SECURITY.md)

When reporting a problem, attach **Drivers → Device check → System report**: it copies the model, BIOS, Windows version and the event log.

## Development and acceptance

[Build](docs/development.md) · [Architecture](docs/architecture.md) · [Tests](docs/testing.md) · [Release procedure](docs/release.md) · [Stabilization status](docs/stabilization.ru.md) · [Power, UI, video and NFC review](docs/deep-review-2026-12-06.ru.md)

The release link above continues to point to the published version. Changes on this branch are a stabilization candidate until its acceptance record is complete.

## License

GrandHonor is free and open source under the [MIT License](LICENSE).<br>
GrandHonor is an independent project and is not affiliated with or endorsed by HONOR Device Co., Ltd. HONOR and MagicBook are trademarks of their owner.

### Release status and project continuity

[Changelog](CHANGELOG.md) · [2.8.3 release notes](docs/releases/v2.8.3.md) · [Work history and agent handoff (RU)](docs/CONTINUITY.ru.md) · [Roadmap](docs/ROADMAP.ru.md). The latest verified candidate is **2.8.3**; a published GitHub release is a separate state from the candidate build. Unverified hardware functionality is not advertised as complete.
