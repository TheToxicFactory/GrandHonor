# FAQ and troubleshooting

[README](../README.md) · [Guide](guide.md) · **FAQ** · [Русский](faq.ru.md) · [中文](faq.zh.md)

### Which laptops are supported?
HONOR MagicBook models with HONOR's firmware interface. GrandHonor is tested on the MagicBook ZQC-P (Intel Core Ultra X7 358H, BIOS 1.12) with Windows 11. On another model the panel shows only what the firmware answers; please [report](https://github.com/TheToxicFactory/GrandHonor/issues/new/choose) what works.

### Can I uninstall HONOR PC Manager and the other HONOR apps?
Yes: PC Manager, HONOR OSD and Magicore can all go. Keep the HONOR **drivers** in Device Manager — the camera driver, for example, provides the `F8` privacy switch. HONOR Share and multi-screen (part of Magicore) have no GrandHonor equivalent. While HONOR OSD is still installed, GrandHonor keeps it switched off so notices never appear twice; uninstalling GrandHonor turns it back on.

### Why does it need administrator rights? SmartScreen warns about the setup.
The charge limits, keyboard backlight and fan readings are firmware settings that Windows only allows for administrators. The setup is not code-signed yet, so SmartScreen does not know it: choose **More info → Run anyway**, or build it from the source code. With **Smart App Control** turned on, Windows blocks unsigned programs without that button: GrandHonor can then only be built from source, or Smart App Control turned off in Windows Security → App & browser control (it cannot be turned back on without resetting Windows).

### How much does it use?
The background service `GrandHonor.exe` uses Windows efficiency mode and does not render graphics. Closing the panel ends its window process. Each connected browser can keep a separate `GrandHonor.Panel.exe` process for settings. The browser handles video processing.

### Why is HONOR Performance unavailable in Performance?
Performance requests the firmware's performance mode when the charger is connected, the battery has at least 20 % and HUNTER is off. If part of the profile is unavailable, check the message at the top of Power. Select the profile again after resolving the cause.

### Does GrandHonor limit the processor?
No. A profile switches HONOR's own mode and adjusts the screen and devices; how fast the processor runs is left to the firmware, Windows and the processor itself. Earlier versions limited it from Windows (boost, core parking, clock caps, a temperature limit). All of that was removed, and every setting an earlier version changed is put back to its original value automatically. Choose **Balanced** or use **Quiet nights** to favor lower power use.

### A sensor shows a dash.
GrandHonor has no fresh reading. The load row needs two samples for CPU, GPU and NPU, so give it a second after opening **Power**. If an accelerator still shows a dash, Windows or the driver may not expose its usage.

### Why did the colour filter pause?
The colour filters pause while HDR is enabled. The built-in panel's sRGB and P3 adjustments also pause when an external display is active.

### Why doesn't the four-finger swipe seek in this player?
Turn on **Touchpad → Media scrubbing** and choose **Nothing** for four-finger swipes left and right in Windows Advanced gestures. Start a video and keep its window active. Lift your fingers to apply the position you selected. GrandHonor uses the player's Windows media session or an accessible seek slider. Some players, live streams and browser sites expose neither.

### The bottom corner also opens a menu or the edge gesture scrolls the page.
Windows still receives the normal click or scroll. If it gets in the way, set that gesture to **Off** in the Touchpad tab.

### Why is a reading missing from the tray?
Open **Power → Sensors → ⋯** and enable the reading, then check the Windows taskbar's hidden icons. Readings pause when the display turns off.

### Why does HWiNFO show a different "system power"?
On the charger GrandHonor shows the power going **into the battery** (up to about 70 W while fast-charging), not what the whole laptop uses. On battery, **Draw** is the whole laptop and matches HWiNFO. The charger's USB-C power (for example 100 W = 20 V × 5 A) is shown under it.

### "GitHub has paused checks from your address"
GitHub allows 60 update checks an hour per internet address without an account; a VPN or a shared address can use them up. Wait the minutes shown, or download the setup from the [releases page](https://github.com/TheToxicFactory/GrandHonor/releases/latest).

### The setup says it could not close applications.
GrandHonor 2.5.2 and earlier could hang while quitting. Click **Cancel**, end **GrandHonor** in Task Manager (Details tab), run the setup again. Newer versions close by themselves.

### Are my settings kept when I update?
Yes. They live in `%APPDATA%\GrandHonor\settings.json`, which setup never touches, and the app tries to save a copy at startup and before updates. If settings are empty, unreadable or fail import validation, the previous copy stays intact. The transfer file limit is 1 MiB. **System → Export settings** saves them to a file of your choice. If an update fails, GrandHonor tries to restore the previous version once the app has stopped. For a manual rollback, use **System → Roll back**. If the app will not start, reinstall it in the same folder.

GrandHonor leaves an unreadable settings file untouched. If you have it open in an editor, close the editor and try again. If the error persists, keep the file and include the error message when asking for help.

### The icon vanished or the Fn keys stopped working.
Closing the panel keeps GrandHonor running — Windows may have moved the icon into the hidden area (**^**): drag it onto the taskbar. If it is not there, start GrandHonor from the Start menu and check **System → Start with Windows**.

### The colours look washed out / too saturated.
Choose a **Colour profile** in Display: **Vivid** is the panel's full colour range, **sRGB** matches most web pages and photos, **P3** is in between. Eye comfort adds warmth on top of it.

### How do I check the hardware?
Open **Drivers → Device check → Run check**. The page reports Windows device errors and the outcome of each test. **Could not check** means Windows or the device did not return enough information. **Needs your input** asks you to try a test and confirm the result.

### Why does F11 run a GrandHonor action?
On laptops where YOYO sends `F11`, its assignment also applies to regular `F11`, including on an external keyboard. Choose **Keyboard → Keys → YOYO key (F11) → Windows default** to restore the usual action.

### Why does the driver check ask me to try again?
GrandHonor shows the packages it found and why the check was incomplete. If the catalogue is empty, the server did not respond or a link points to an untrusted site, try again later. In these cases, finding zero updates does not confirm that all drivers are up to date.

### The panel could not save a power profile.
Check the Windows error shown in the panel. If the settings file is busy, wait a moment and select the profile again. GrandHonor keeps your previous selection until it can save the new one.

### How do I report a problem?
Open **Drivers → Device check → System report** — it copies the model, BIOS, Windows version and the event log — and paste it into a [new issue](https://github.com/TheToxicFactory/GrandHonor/issues/new/choose). The log file itself is `%LOCALAPPDATA%\GrandHonor\GrandHonor.log`.

### What if a driver installation takes a long time?

Check whether the installer is waiting for your input. After 30 minutes GrandHonor displays a warning and lets you check and save packages. Installation and import become available again when the installer exits. Never interrupt a BIOS update. Refresh the version list when the update finishes.

File selection times out after five minutes. If the file dialog is still open, close it and repeat the command.

### Why does the panel ask me to try again?

The available commands changed while you were making a selection. GrandHonor cancelled that selection. Check the updated options and try again if you still want to make the change.

## Why does the video start without enhancement?

Connect the charger. The player shows the original while the browser prepares the model for a supported video. If you switch processing off and back on within 30 seconds in the same visible tab, the browser can reuse the prepared model. Processing stops on battery power. Keep the tab visible to adjust HDR while paused. After seeking, smooth motion resumes once the player supplies two new frames.

## How do I reduce glare from sunlight and reflections?

Pause an SDR video and open **Display → Adjust HDR**. If the brightest patches under the photo merge, lower peak brightness. Then try **Highlight brightness** at 60% and compare clouds and reflections. The scale follows the peak and stays fixed as you adjust highlights. Solid white in the source can be dimmed, but lost detail cannot be recovered.

## Why can motion look uneven at 120 fps?

The output rate includes generated frames. When every fifth frame repeats, the extension needs several cycles to recognise the pattern. **Auto ×2** limits 30 fps video to 60 fps even at 120 Hz. The extension reduces changes in sharpness between frames. Grass and leaves may still shimmer. If motion skips, compare it with smoothing off.

After updating GrandHonor, reload GrandHonor VSR once in **Extensions** and refresh the video tab. To check a jump in moving text or a blurred background, replay the same moment at the same resolution with **Video smoothness → Off**. Keep HDR and upscaling unchanged. A 24 fps source targets 48 fps with Auto ×2, even on a 120 Hz screen.
