# User guide

[README](../README.md) · **Guide** · [FAQ](faq.md) · [Русский](guide.ru.md) · [中文](guide.zh.md)

GrandHonor lives in the tray next to the clock. Click **H** to open the panel. **Pin window** keeps it visible when another application gains focus. In normal flyout mode, clicking elsewhere hides it; `Esc` or × closes the visible panel. Closing the panel keeps the resident host running for Fn keys, gestures and charge policy. A hidden panel may remain in memory for up to 15 seconds before it exits.

Use Tab/Shift+Tab and Enter/Space to navigate controls, open **All sensors**, pin a reading and expand help. The selected page and scroll position are kept when state changes. The panel displays changes from Fn keys, power-source events and completed operations without requiring it to be reopened.

Short notices use the taskbar edge of the current monitor: below a top taskbar or above a bottom taskbar. **System → On-screen notices** controls them. With Windows animations off, the panel and notices appear immediately.

Panel captures below show the actual 2.8.3 candidate with clearly labelled synthetic data. See the [validation record](validation/2026-12-06/README.md). The on-screen notice image directly below is historical; a current physical OSD capture remains part of device acceptance.

<img src="images/osd.png" width="460" alt="On-screen notices">

---

## ⚡ Power

<img src="images/fixture-battery.png" width="380" align="right" alt="Power tab">

**Sensors** refresh while the Power page is visible. The battery percentage, source and current charge mode remain separate from adapter watts. The summary shows available temperatures, fans, power and usage; **All sensors** expands the remaining readings. Layout adapts to the available width rather than assigning a fixed row number. Pin CPU temperature, battery temperature, fan speed and CPU/GPU/RAM percentages with the pin button or context menu. The compact fan icon shows thousands of RPM; its tooltip retains the exact fresh RPM. An unavailable target fan speed is no longer shown as a separate row. A dash means no fresh reading. Counter availability is independent: missing package energy does not hide an available CPU clock or GPU-memory counter. Battery values can update more slowly than processor samples.

**What the watts mean.** CPU Package is a chip-domain meter; cores, graphics and memory may overlap with it and must not be added blindly. Battery flow during discharge represents battery output; charging flow is energy going into the battery. The USB-C reading is not treated as whole-laptop consumption. Without a system meter, exact whole-laptop power on AC is unavailable. CPU clock is labelled as an estimate; Shared Usage does not identify a particular integrated GPU.

**Mode** requests a coordinated Windows, processor and HONOR profile: **Saver**, **Balanced**, **Performance** or **Maximum**. Saver requests processor/device power savings, a lower refresh rate, brightness no higher than 50%, a two-minute display timeout, HDR off and keyboard light off. Actual support depends on the device and driver. Saver, Balanced and Performance use software temperature targets of 50, 60 and 70 °C; reaching them gradually reduces the requested processor performance. Maximum has no additional GrandHonor temperature cap; Windows and firmware safety remain active. These are not PL1/PL2 watt limits or guaranteed temperature ceilings. Profile settings can also request hibernation after extended sleep on battery. AC and battery have separate saved profiles, shared by the panel, tray and `Fn+P`. Check **Applied settings** for what Windows and firmware accepted; choosing a profile is not itself proof that every effect succeeded.

**Performance** and **Maximum** request HONOR Performance when Windows accepts Performance mode, the charger is connected, the battery has at least 20 % and HUNTER is off. **Applied settings** shows what changed and why a part of the profile could be unavailable.

**Battery protection** keeps the battery healthy on a laptop that is often plugged in:

**Charge limit**: **Up to 70%** spares the battery when the laptop spends long hours on the charger (the charge stays between 40 and 70 %); **Up to 100%** charges it full.

The title shows **battery health** (capacity against the original), charge cycles and how it changed over the months.

- **Smart charging** — after 3 hours on the charger, holds 70–90 % until you unplug.
- **Charge to 100 % once** — lifts the limit until full or unplugged. Restoration to the preferred/smart-charge limit must succeed before the one-off state is cleared; temporary firmware errors retain a visible pending state and receive bounded retries.
- **Charge notices** — when charging stops at the limit, at 20 % left, when the battery passes 50 °C and after sleeping on battery (for example "Sleep 8 h: −4%").

**Automatic changes** groups separate pages for AC/battery settings, the night schedule and app profiles. **Power presets** set keyboard light, screen brightness and refresh rate when you plug in or unplug. **Apply now** saves the chosen profile for that source. The other settings apply when that source is active.

**Quiet nights** request Saver during the scheduled hours (23:00–07:00 by default). **App profiles** request Performance and the highest refresh rate while a selected program runs. At night, Quiet takes precedence over the app's power profile. If you choose a profile during a scenario, it takes precedence until that scenario ends or the power source changes. GrandHonor restores the earlier refresh rate if you kept the rate selected by the program. To remove a program, click it twice.

**Battery use today** uses the Windows energy journal for the 24 hours ending at its latest available record. The journal can lag behind the current time, and the percentages are shares among the apps shown, not live watts or measured total laptop consumption. Press **Count** to request a calculation; the result is cached for five minutes. A new system may not yet have enough records, and their availability depends on Windows.

**Restoration and overrides.** A manual profile selected during an app/night scenario is temporary until that scenario ends or the power source changes; the earlier baseline is retained. Saver records the original resource and value before changing it, and restores only its own changes. **Power → Applied settings** distinguishes the requested profile, confirmed parts and pending recovery. A refused write or unavailable device remains pending instead of reporting success. Temperature regulation continues when only the screen is off, pauses on suspend and resumes on user/display wake; automatic wake alone does not resume it.

<br clear="right">

---

## 🖥 Display

<img src="images/fixture-display.png" width="380" align="right" alt="Display tab">

- **Refresh rate** — choose a supported rate for the built-in screen. The refresh-rate key switches it too.
- **HDR** — enable HDR on the built-in display manually, on AC or for chosen apps. Select an existing calibration; **Open Windows HDR settings** opens Windows settings. There is no Store installation button. **SDR brightness in HDR** updates the Windows reference white while dragging; the associated tone profile is reconciled after release. The nits are a Windows parameter, not measured panel luminance. **Darker shadows · gamma 2.2** is an experimental picture preference: it changes near-black tones, can affect HDR and requires a usable installed calibration. It does not improve OLED absolute black. Failed profile restoration remains visible and retryable; uninstall must retain pending recovery.
- **Colour profile** — **Vivid** uses the panel's full colour range; **sRGB** limits the gamut for sRGB content; **P3** uses the P3 target gamut. These settings are intended for the MagicBook ZQC-P built-in screen and appear only on that model. This review did not measure the individual panel with a colorimeter.
- **Eye comfort**
  - **Warm** — less blue light; drag the **warmth slider** from subtle to warmer.
  - **E-book** — a warm monochrome for reading that follows the time of day.
  - **Soft** — slightly calmer saturation and white balance.
- **Eye breaks** — every 20–60 minutes a reminder to look into the distance for 20 seconds. Five minutes away from the laptop count as a break; a full-screen game, video or presentation postpones the reminder.
- **Contrast** — a curve (Off, Light, Medium, Strong) that deepens shadows and brightens highlights on the whole screen. It works in the display hardware, like a monitor's own setting, without a software-rendered filter loop, and pauses while HDR is on. If everything looks too small, **Windows scale** opens the setting that makes it larger (200–225 % suits this screen).
- **Video restoration** — the old driver sharpness, noise-reduction, contrast and skin-tone controls were removed. The available package has no verified browser extension and restoration model; the experimental video process is excluded from distribution. Model research, Intel VPL/OpenVINO and quality/FPS validation are documented in the [research report](research/video-restoration-2026-12-06.ru.md). A model file alone does not establish NPU readiness or working restoration.

The sRGB and P3 adjustments use the built-in panel parameters stored in the project and pause when an external display is active. Those parameters do not replace measurements of the individual display. Colour filters pause while HDR is enabled.

In **Screen care**, drag the brightness slider to adjust the built-in screen. Open **On AC** or **On battery** to choose the corresponding screen-off timeout in the current Windows power plan. You can also open taskbar settings or make the GrandHonor tray icon or a selected desktop shortcut monochrome. Choose the same shortcut again to restore its original icon.

<br clear="right">

---

## ⌨️ Keyboard

<img src="images/fixture-keyboard.png" width="380" align="right" alt="Keyboard tab">

- **Backlight level** — Off, Weak, Strong. The keyboard's own backlight key works as well.
- **Turn off backlight after** — open the row showing the current value and choose 5 s to 5 min without typing, or Never.
- **Backlight schedule** — turn the backlight on and off at set hours (the hours and level appear when it is on).
- **Keys** — choose what the **Copilot** key and the **YOYO** key (`F11`) do: open GrandHonor, take a screenshot, switch the microphone, the power mode or Eye comfort, or open a program you pick. **Windows default** keeps `F11` as it is. Assigning an action to YOYO also remaps regular `F11`, including on an external keyboard.

<br clear="right">

---

## 🖱 Touchpad

<img src="images/fixture-touchpad.png" width="380" align="right" alt="Touchpad tab">

- **Haptic feedback** — how strong the touchpad's click feels.
- **Brightness and volume at the edges** — slide along the left edge for screen brightness, along the right edge for volume.
- **Gesture actions** — open **Corner presses** or **Swipe actions** to assign a corner click or an inward swipe with one or two fingers. Available gestures depend on the touchpad. Each can open GrandHonor, minimize the active window or take a screenshot. New assignments start off. Windows can also handle the click in a bottom corner or the scrolling from an edge swipe.
- **Media scrubbing** — in **Windows Settings → Bluetooth & devices → Touchpad → Advanced gestures**, choose **Nothing** for four-finger swipes left and right. This replaces any shortcuts you assigned for earlier versions. Leave the up and down assignments as they are to keep vertical volume control. In a compatible player, place four fingers on the pad and drag left or right. When on-screen notices are enabled, the timeline previews the selected position as you drag. Lift your fingers to seek to that point.

<br clear="right">

---

## 🧰 Drivers

<img src="images/fixture-drivers.png" width="380" align="right" alt="Drivers tab">

A driver scan can be complete, partial or failed; a partial result names the unchecked categories and keeps successful results. An installer timeout means it may still be running. GrandHonor retains its working files and busy state until the tracked process tree exits; do not start a competing installation.

- **Check for driver updates** asks HONOR for drivers and BIOS for this exact laptop. Each package is checked before it can run: against HONOR's SHA-256 when HONOR publishes one, otherwise by HONOR's signature on its installer (the other files in such a package are not checked one by one); you can also save it.
- **Install BIOS** works only on the charger with at least 30 % battery. Keep the laptop on: it restarts by itself.
- **Driver backup** — **Export** saves all installed drivers to an archive, **Import** puts them back.
- **Device check**
  - Select **Run check** to check the hardware and Windows settings. Expand a group for individual results. You can cancel the check and keep the results collected so far.
  - Sound, camera, microphone and touchpad tests ask you to confirm what you hear or see. The memory checks cover 8 MiB allocated for the test. **Check internet access** sends a separate HTTPS request to Microsoft.
  - Devices with an error are listed with the reason. Open one to **restart** it or **roll back its driver** to the previous version (click twice to confirm).
  - The NVMe health report shows wear, temperature, data written and hours when the drive provides them.
  - **Restart Bluetooth** or **Restart Wi-Fi** when a device will not connect (click twice: the connection drops for a few seconds).
  - **Sleep** — what keeps the laptop awake or the screen on right now: programs, drivers and services, as `powercfg /requests` lists them.
  - **System report** copies the model, BIOS, Windows version, battery, SSD, devices and GrandHonor's log — attach it when you report a problem. **GrandHonor log** opens that log file.

<br clear="right">

---

## ⚙️ System

<img src="images/fixture-settings.png" width="380" align="right" alt="System tab">

- **Tray readings** are chosen in **Power → All sensors** using a pin button or the context menu; the controls also support Tab and Enter/Space.

- **Windows notifications**, **On-screen notices**, **Start with Windows**.
- **Language** — Auto, Русский, English, 中文.
- **Automatic checks** — about once an hour, GrandHonor queries GitHub for a new GrandHonor release and sends a notice when it finds one. This is on by default. Use the switch under **GrandHonor updates** to turn it off. To install an update, use the manual check.
- **Check for GrandHonor updates** — looks for a new GrandHonor release on GitHub. Choose **Install version** to download and install it. If installation fails, the previous version comes back by itself. **Roll back** returns to the stored previous version. To update the portable copy, download the installer.
- **Export / Import settings** — a JSON file; importing restarts GrandHonor.
- **Quit GrandHonor** — closes it completely: Fn keys and gestures stop until you start it again.

<br clear="right">

---

## Keys

| Key | What happens |
|---|---|
| `Fn+P` | Saver → Balanced → Performance → Maximum |
| `F7` | All microphones on / off, with the key's LED |
| `F8` | Camera on / off (an app that tries to use a switched-off camera or microphone gets a notice) |
| `F12` | Screen snip |
| Refresh-rate key | 60 Hz (or the lowest available rate) ↔ highest available rate on the built-in screen |
| Backlight, touchpad, Fn lock keys | Work as printed, with a notice |
| Copilot, YOYO (`F11`) | Your choice in Keyboard → Keys |

## Removing GrandHonor

Settings → Apps → Installed apps → GrandHonor → Uninstall. The uninstaller removes the program, its startup task and the tray entry, and can also clear your settings. If HONOR OSD is still installed, it is turned back on; a camera you switched off with F8 is switched back on. GrandHonor needs an administrator account. When it starts with Windows, or is already running, the Start menu shortcut opens it without a UAC prompt; otherwise Windows asks for elevation.
