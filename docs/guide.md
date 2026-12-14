# User guide

[README](../README.md) · **Guide** · [FAQ](faq.md) · [Русский](guide.ru.md) · [中文](guide.zh.md)

GrandHonor lives in the tray, next to the clock. **Click** the **H** icon to open the panel. Click outside it, press `Esc` or select × to close it. **Hover** over the icon for the HONOR mode and sensor readings. **Right-click** to change the power mode, Eye comfort or microphone state. **Quit** in that menu opens **System**, where you can confirm quitting. GrandHonor keeps running after the panel closes so the Fn keys, gestures and charge limits remain available.

Changes made with keys and from the tray show a short notice above the taskbar. Turn notices off in **System → On-screen notices**; reminders and battery notices then arrive as Windows notifications.

The main panel and brightness slider open from their tray icons. Click another window and it takes focus immediately while the panel closes smoothly toward its icon. A capsule rises from the bottom edge for each new notice. Further changes while it is visible update the same notice. Turning off animation effects in Windows makes the panel and notices appear immediately.

With Microsoft Windows App Runtime 2 (x64), the panel and brightness slider use WinUI 3. Without the runtime GrandHonor opens the compatibility interface. Windows controls the theme, accent and transparency. Energy saver switches the panel and on-screen notices to a solid background. Closing the panel releases its process.

<img src="images/osd.png" width="460" alt="On-screen notices">

---

The bottom bar shows battery and sensor readings on every page. Select the readings to return to Power. Select HDR or the refresh rate to change it when your display allows it. The refresh button beside the page title requests the current state.

## ⚡ Power

<img src="images/power.png" width="380" align="right" alt="Power tab">

### Sensors and tray readings

**Sensors** show CPU and battery temperatures, fan speeds, battery power and CPU clock, with bars for CPU, GPU, NPU and RAM usage. The **RAM** bar menu offers **In percent** or **In gigabytes**, and the tray icon follows (whole gigabytes on the icon, used / total in its tooltip). Right-click a bar to pin that load to the tray. The battery power tile names the state: **Charging** (positive watts), **Discharging** (negative, the whole laptop’s draw) or **Battery idle**. Idle reads 0 W: the laptop runs on AC while the firmware holds the charge at the limit of the chosen protection. **All sensors** adds graphics memory and power for individual processor components. A dash means there is no fresh reading.

Select a reading or right-click it to choose its colour and pin it. The sensor menu **⋯** contains all eight tray readings (CPU, battery, fans, watts, CPU load, GPU load and RAM load). Fan 1 and Fan 2 can be pinned separately. The icon shows digits, and its tooltip gives the name and units. A stopped fan reads 0. A dash means no recent reading.

Windows may put a newly enabled reading under the arrow next to the clock. Drag it next to the clock to keep it visible. GrandHonor confirms the change after Windows accepts the icon.

### Power modes and profiles

**Power mode** is your choice: in the panel, the tray menu, or with the Copilot or YOYO key set to **Next power mode** (the two profiles cycle). It is remembered separately for AC and battery. There are two profiles, **Balanced** and **Performance**. Each one switches HONOR's own mode — the same switch HONOR PC Manager and `Fn+P` use — and adds GrandHonor's own actions: screen refresh rate, HDR, brightness limit, screen-off time, keyboard light, Wi-Fi and Bluetooth savings, the Intel graphics power plan, the Windows energy saver threshold and the time after which sleep turns into hibernation.

GrandHonor never limits the processor from Windows: no turbo switch, no core parking, no clock cap, no temperature limit. How fast the CPU runs is decided by the firmware, Windows and the processor itself. Earlier versions wrote such settings; after an update every one of them is put back to the value the power plan had before GrandHonor first changed it, and nothing writes them again.

If you unplug and reconnect the charger with the lid closed, the AC profile should return on wake.

| Profile | HONOR mode | Power plan settings it writes |
|---|---|---|
| Balanced | Standard | PCIe link saving: moderate on AC, maximum on battery; USB selective suspend on |
| Performance | Performance on the charger, Standard on battery | PCIe link saving: moderate on both; USB selective suspend on |

Everything else in a profile stays **Keep current** until you choose a value, so an update never changes your screen or devices on its own. **Performance** requests HONOR Performance when the charger is connected, the battery has at least 20 % and HUNTER is off; otherwise it stays in the Standard mode and the panel says so. Click the selected profile again to retry.

Intel graphics power, the Windows energy saver threshold and the hibernation delay change only when you choose a value in the profile; until then Windows keeps its own. Leaving a profile may restore previous values. Check power source presets, schedules and app rules separately.

**If the picture changes**, check HDR and the brightness limit for the current source. Returning to SDR reactivates your selected colour profile, contrast and filter. Windows energy saver can dim the screen further. Power source presets can also change brightness and refresh rate when the charger is connected or disconnected.

Intel graphics power, the Windows energy saver threshold on battery and hibernation timing follow system settings by default. After an upgrade, GrandHonor may restore the original plan values once for settings previously managed by the app. Select explicit values in a profile if needed.

Open **Power → Customize profiles**, then choose a profile marked **On AC** or **On battery**. You can set HDR on or off, choose the refresh rate, limit brightness or set a maximum screen timeout. Keyboard light, the Wi-Fi adapter’s power-saving options and turning off idle Bluetooth are separate choices. **Keep current** leaves that setting to Windows or your existing controls. For the Wi-Fi adapter, **Keep current** also ends the power saving GrandHonor switched on, so an adapter left saving by an earlier profile returns to full performance. **Default** restores the original behaviour of that profile. After you first select a power profile, changes to its active settings apply immediately. Windows must support the requested display mode. Other choices take effect when that profile and power source are active.

### Battery, charging and automation

Under **Battery and automation**, the heading shows battery health, capacity, charge cycles and any recorded change in capacity.

**Charge limit and battery protection**: **Up to 70%** spares the battery when the laptop spends long hours on the charger (the charge stays between 40 and 70 %); **Up to 100%** charges it full.

Use **⋯** on that card for these charging options.

- **Smart charging** — after 3 hours on the charger, holds 70–90 % until you unplug.
- **Charge to 100 % once** — before a trip: lifts the limit until the battery is full or you unplug, then the limit comes back.
- **Charge notices** — when charging stops at the limit, at 20 % left, when the battery passes 50 °C and after sleeping on battery (for example "Sleep 8 h: −4%").

**Power source presets** are the cable rule. For **Cable plugged in** and **Cable unplugged** you choose the profile, keyboard light, screen brightness and refresh rate. The rule runs when you plug in or unplug the cable, and the profile also when GrandHonor starts. A profile you then choose by hand holds until the cable changes again. With **Keep**, the profile last chosen for that source stays. **Apply now** assigns the profile to a source without waiting for the cable.

**Quiet nights** request Balanced during the scheduled hours (23:00–07:00 by default). Open **⋯** to change the schedule. **App profiles** request Performance and the highest refresh rate while a selected program runs. At night, Quiet takes precedence over the app's power profile. If you choose a profile during a scenario, it takes precedence until that scenario ends or the power source changes. GrandHonor restores the earlier refresh rate if you kept the rate selected by the program. To remove a program, click it twice.

**App energy in 24 hours** lists the programs in your Windows account for which Windows recorded energy use during the last 24 hours, on battery and on AC. The list shows up to ten programs. Each percentage is a share of energy recorded for all programs in your account. Press **Count** to refresh the list. GrandHonor keeps the result for five minutes.

<br clear="right">

---

## 🖥 Display

<img src="images/display.png" width="380" align="right" alt="Display tab">

- **Refresh rate** — choose a supported rate for the built-in screen. The refresh-rate key switches it too.
- **Screen off: on AC** and **Screen off: on battery** — how long the screen stays on without input: never, 1, 2, 5, 10 or 30 minutes. A time Windows already has that is not in this list is shown as its own entry; it cannot be picked, so the profile keeps that source. A hand-picked time overrides the profile preset, and **Hand back to the profile** returns it to the preset.
- **HDR and SDR calibration** switches HDR on the built-in display. Open **⋯** for automatic rules, SDR brightness, gamma correction and installed HDR calibration profiles. **Open Windows HDR settings** also gives access to Auto HDR. **Gamma 2.2 for SDR content** corrects washed-out shadows in ordinary apps and videos with a Windows display profile for the built-in screen. Your HDR calibration stays active. Dark parts of HDR videos and games get noticeably darker too, so switch the correction off for them. Switching gamma correction off or uninstalling GrandHonor removes the SDR profile. SDR brightness changes while you drag the slider.
- **Colour profile** — **Vivid** uses the panel's full colour range; **sRGB** gives accurate colours for the web, photos and office work; **P3** is the wide gamut of Apple displays. The profiles are measured for the built-in screen of the MagicBook ZQC-P and appear only on that model.
- **Eye comfort and breaks** switches the warm filter. Open **⋯** for picture modes, tint warmth and break reminders.
  - **Warm** — less blue light; drag the **warmth slider** from subtle to warmer.
  - **E-book** — a warm monochrome for reading that follows the time of day.
  - **Soft** — slightly calmer saturation and white balance.
- **Eye breaks** — every 20–60 minutes a reminder to look into the distance for 20 seconds. Five minutes away from the laptop count as a break; a full-screen game, video or presentation postpones the reminder.
- **Contrast** — a curve (Off, Light, Medium, Strong) that deepens shadows and brightens highlights on the whole screen. It works in the display hardware with no load on the processor or graphics and pauses while HDR is on.

The sRGB and P3 adjustments use values measured for the built-in panel and pause when an external display is active. Colour filters pause while HDR is enabled.

In **Brightness and screen care**, open **⋯** and drag the brightness slider. Under **Idle and taskbar**, you can also choose the screen-off timeout for **On the charger** or **On battery** in the current Windows power plan; it overrides the preset as well. You can also open taskbar settings or make the GrandHonor tray icon or a selected desktop shortcut monochrome. Choose the same shortcut again to restore its original icon.

Click the sun icon in the tray to open the built-in screen brightness slider. The screen brightness changes as you drag the slider. Turn the wheel over the icon or inside the popup to adjust brightness in five-percentage-point steps. The gear opens **Display**. The indicator stays in place. The number shows the requested brightness and the bar follows smoothly. If the display applies a different level, the number updates when Windows confirms it. In the Display brightness options, you can hide the icon or choose what clicking it with the middle button does: dim to 15% and restore the previous level, toggle Eye comfort, or turn off the screen.

On supported laptops, **Display → Touchscreen** turns off touch on the built-in display until Windows restarts. Use the touchpad or mouse to turn it back on at any time.

### Video in the browser

Click the **H** icon → **Display** → **Video**. The **Video in the browser** card sets up the GrandHonor extension for Microsoft Edge and Google Chrome; until the extension is installed, the settings change nothing. A build without the extension has no **Video** section.

- **Enhance video** — the master switch. Copy-protected video and sites that forbid processing stay unchanged.
- **Video settings** — a sub-page with every other setting.
  - **Video smoothness (RIFE)**: **Off** or **Auto ×2**. At most one midpoint is added between adjacent frames. 30 fps targets 60, and 60 fps targets 120 on a 120 Hz display. If doubling exceeds the display refresh rate, playback keeps the source rate. On a 120 Hz display, 24, 25 and 50 fps target 48, 50 and 100 fps. At normal speed without upscaling, the extension automatically smooths 30 fps video when every fifth frame repeats. When a power profile switches the display to 60 Hz, the extension follows the actual refresh rate of the browser. On bright pages with dense text, the extension may temporarily show original frames to keep lines straight.
  - **Power** — on battery or when power information is unavailable, the original video plays without enhancements. Reconnecting the charger restores your choices.
  - **HDR for SDR video** expands brightness on supported displays with HDR enabled in Windows. Use **Adjust HDR** to change peak brightness (150–1500 nits), highlight brightness (20–100% of peak, default 80%), middle grey, shadow brightness, contrast and saturation. Raise shadow brightness slightly if you lose detail in dark scenes. In the main panel, brightness and colour change as you drag a slider. Compare shadows along the waterfront and bright windows in the [Shanghai night photograph](https://polyhaven.com/a/shanghai_bund) by Greg Zaal (CC0). The four rightmost patches below it represent 85, 90, 95 and 100% of the selected peak. Lower the peak if they merge. With Windows HDR off, the preview uses SDR. To check highlights on AC power, pause an SDR video with video HDR active in a visible tab. The sliders update the paused picture. The value in nits is an estimate. Native HDR video stays unchanged.
  - **Upscaling on the NPU** — for video up to 480p, the extension upscales up to 30 frames per second and blends the result with the original. RIFE then adds intermediate frames when smoothing is on. The actual output rate depends on display refresh and load. If processing falls behind, the browser shows the original. Neural upscaling is off at 720p and above. Needs WebNN in the browser, starts in about 30 s and runs only on the charger. If the browser refuses neural acceleration, the badge in the video corner says so in words. A build without the model has no such switch.
  - **VSR badge** and **Details on the badge** — the badge in the video's top-right corner, and the sizes, frame rate and processing time on it. A clock means the next frame is pending. Original means upscaling is inactive. The arrow shows input and drawing rates. The display may show fewer distinct frames.
  - **Compare with the original** — a bar in the middle: the original on the left, what is switched on on the right.
  - **Installing** is a caption with a hint. The **Install in Microsoft Edge** / **Install in Google Chrome** buttons link GrandHonor with the browser and open the extensions page and the extension folder; a button is inactive when that browser is not installed. The extension itself is installed by hand: turn on developer mode on the extensions page, click Load unpacked and choose the folder that opens.

<br clear="right">

---

## ⌨️ Keyboard

<img src="images/keyboard.png" width="380" align="right" alt="Keyboard tab">

- **Backlight level** — Off, Weak, Strong. The keyboard's own backlight key works as well.
- **Timeout and schedule** — select 5 s to 5 min without typing, or Never. Open **⋯** to enable the schedule, then choose its hours and backlight level.
- **Key remapping** — use the menus on the **Copilot key** and **YOYO key** cards to choose an action. **Windows default** keeps `F11` as it is. Assigning an action to YOYO takes a second click and also remaps regular `F11`, including on an external keyboard.

<br clear="right">

---

## 🖱 Touchpad

<img src="images/touchpad.png" width="380" align="right" alt="Touchpad tab">

- **Haptic feedback** — how strong the touchpad's click feels.
- **Brightness and volume at the edges** — slide along the left edge for screen brightness, along the right edge for volume.
- **Corner presses and edge swipes** — open the card and use the menus to assign a corner click or an inward swipe with one or two fingers. Available gestures depend on the touchpad. Each can open GrandHonor, minimize the active window or take a screenshot. New assignments start off. Windows can also handle the click in a bottom corner or the scrolling from an edge swipe.
- **Media scrubbing** — in **Windows Settings → Bluetooth & devices → Touchpad → Advanced gestures**, choose **Nothing** for four-finger swipes left and right. This replaces any shortcuts you assigned for earlier versions. Leave the up and down assignments as they are to keep vertical volume control. In a compatible player, place four fingers on the pad and drag left or right. When on-screen notices are enabled, the timeline previews the selected position as you drag. Lift your fingers to seek to that point.

<br clear="right">

---

## 🧰 Drivers

<img src="images/drivers.png" width="380" align="right" alt="Drivers tab">

- **Check for updates** asks HONOR for drivers and BIOS for this exact laptop. An available update has an **Install** action with a confirmation and a **⋯** menu to save the verified package. GrandHonor checks the SHA-256 when HONOR publishes it. Otherwise, GrandHonor checks the HONOR signature on the installer, leaving the other files in the package without individual verification.
  - A ZIP with several EXE files can only be saved using **⋯**. If HONOR provides a SHA-256 checksum, it must match. Otherwise the archive must contain at least one EXE and every EXE must be signed by HONOR. Other files are not individually verified. Installation from ZIP always requires exactly one validly signed EXE.
- **Install BIOS** works only on the charger with at least 30 % battery. Keep the laptop on: it restarts by itself.
- **Driver backup** — **Export** saves all installed drivers to an archive, **Import** puts them back.
- **Device check**
  - Select **Run check** to check the hardware and Windows settings. Expand a group for individual results. You can cancel the check and keep the results collected so far.
  - Sound, camera, microphone and touchpad tests ask you to confirm what you hear or see. The memory checks cover 8 MiB allocated for the test. **Check internet access** sends a separate HTTPS request to Microsoft.
  - Devices with an error are listed with the reason. Open one to **restart** it or **roll back its driver** to the previous version (click twice to confirm).
  - The NVMe report shows wear, temperature, data written and hours of use for the drive containing Windows. Readings are unavailable if GrandHonor cannot identify a single system drive or the drive provides no data.
  - **Restart Bluetooth** or **Restart Wi-Fi** when a device will not connect (click twice: the connection drops for a few seconds).
  - **Sleep** shows which programs, drivers and services currently keep the laptop awake or the screen on, as listed by `powercfg /requests`.
  - **Scan for hardware changes** searches for newly connected devices, just like Device Manager.
  - **System report** copies the model, BIOS, Windows version, battery, SSD, devices and GrandHonor's log — attach it when you report a problem. **GrandHonor log** opens that log file.

<br clear="right">

---

## ⚙️ System

<img src="images/system.png" width="380" align="right" alt="System tab">

- Choose the tray readings and their colors in **Power → Sensors → ⋯**.

- **Windows notifications**, **On-screen notices**, **Start with Windows**.
- **Remember the last state** — the panel reopens on the tab, sub-page and scroll position it was closed on. Off by default: the panel then always opens on **Power**. The position is kept in `%LOCALAPPDATA%\GrandHonor\panel-state.json`. Opening a tab from the tray (a reading, the brightness gear, Quit) still goes to that tab.
- **Language** — Auto follows the Windows display language. Russian and Chinese use their own translations, and other languages use English. Choose Русский, English or 中文 to set a language manually.
- **Automatic checks** — about once an hour, GrandHonor queries GitHub for a new GrandHonor release and sends a notice when it finds one. This is on by default. Use the switch under **GrandHonor updates** to turn it off. To install an update, use the manual check.
- **Check for GrandHonor updates** — looks for a new GrandHonor release on GitHub. Choose **Install version** to download and install it. If installation fails, the previous version comes back by itself. **Roll back** returns to the stored previous version.
- **Export / Import settings** — a JSON file; importing restarts GrandHonor.
- **Quit GrandHonor** — closes it completely: Fn keys and gestures stop until you start it again.

<br clear="right">

---

## Keys

| Key | What happens |
|---|---|
| `F7` | All microphones on / off, with the key's LED |
| `F8` | Camera on / off (an app that tries to use a switched-off camera or microphone gets a notice) |
| `F12` | Screen snip |
| Refresh-rate key | 60 Hz (or the lowest available rate) ↔ highest available rate on the built-in screen |
| Backlight, touchpad, Fn lock keys | Work as printed, with a notice |
| Copilot, YOYO (`F11`) | Your choice in Keyboard → Keys |

## Removing GrandHonor

Settings → Apps → Installed apps → GrandHonor → Uninstall. The uninstaller removes the program, its startup task and the tray entry, and can also clear your settings. If HONOR OSD is still installed, it is turned back on; a camera you switched off with F8 is switched back on. GrandHonor needs an administrator account. When it starts with Windows, or is already running, the Start menu shortcut opens it without a UAC prompt; otherwise Windows asks for elevation.
