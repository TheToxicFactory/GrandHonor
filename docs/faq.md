# FAQ and troubleshooting

[README](../README.md) · [Guide](guide.md) · **FAQ** · [Русский](faq.ru.md) · [中文](faq.zh.md)

### Which laptops are supported?

GrandHonor targets HONOR MagicBook models with HONOR's firmware interface and Windows 11 x64. The project previously reported testing on ZQC-P (Core Ultra X7 358H, BIOS 1.12). That does not automatically validate every feature or this candidate. See the [compatibility matrix](compatibility.md) and report the model, BIOS, Windows build and specific working or failing features.

### Can I uninstall HONOR PC Manager and the other HONOR apps?
Yes: PC Manager, HONOR OSD and Magicore can all go. Keep the HONOR **drivers** in Device Manager — the camera driver, for example, provides the `F8` privacy switch. HONOR Share and multi-screen (part of Magicore) have no GrandHonor equivalent. While HONOR OSD is still installed, GrandHonor keeps it switched off so notices never appear twice; uninstalling GrandHonor turns it back on.

### Why does it need administrator rights? SmartScreen warns about the setup.

Firmware controls require an elevated host; the panel runs with normal user rights. Check the signature status and hashes of the exact release you download. Unsigned builds may trigger SmartScreen or be blocked by Smart App Control. Building from source does not guarantee an exception to application-control policy. Microsoft’s current [Smart App Control FAQ](https://support.microsoft.com/en-gb/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions) says recent Windows updates can allow it to be enabled again without a clean installation; availability depends on the device. Disabling protection is not a required installation step.

### How much does it use?

The resident `GrandHonor.exe` continues running when the panel closes. The panel first hides and can remain in memory for up to 15 seconds to reopen quickly, then exits. Hidden is therefore different from exited. CPU/RAM/GPU usage depends on the page, sensors, device and driver; earlier unqualified numerical estimates have been removed. The [measurement procedure](testing.md#resource-and-energy-measurement) records open/hidden/exited states separately. Temperature regulation can continue with the screen off; suspend and user resume are separate events.

### Why is HONOR Performance unavailable in Performance?
Performance and Maximum request the firmware's performance mode when Windows accepts Performance, the charger is connected, the battery has at least 20 % and HUNTER is off. Open **Power → Applied settings** to see which changes were applied.

### Where is the CPU power limit?
It was removed because it could not hold a watt limit reliably. If an earlier version lowered the processor setting, GrandHonor restores it automatically. Choose **Saver** or use **Quiet nights** to favor lower power use.

### A sensor shows a dash.
GrandHonor has no fresh reading. The load row needs two samples for CPU, GPU and NPU, so give it a second after opening **Power**. If an accelerator still shows a dash, Windows or the driver may not expose its usage.

### Why did the colour filter pause?
The colour filters pause while HDR is enabled. The built-in panel's sRGB and P3 adjustments also pause when an external display is active.

### Why doesn't the four-finger swipe seek in this player?
Turn on **Touchpad → Media scrubbing** and choose **Nothing** for four-finger swipes left and right in Windows Advanced gestures. Start a video and keep its window active. Lift your fingers to apply the position you selected. GrandHonor uses the player's Windows media session or an accessible seek slider. Some players, live streams and browser sites expose neither.

### The bottom corner also opens a menu or the edge gesture scrolls the page.
Windows still receives the normal click or scroll. If it gets in the way, set that gesture to **Off** in the Touchpad tab.

### Why is a reading missing from the tray?

Open **Power → All sensors** and use the sensor’s pin button or context menu. Tab and Enter/Space provide keyboard access. Also check the Windows taskbar’s hidden icons. Tray sensor sampling pauses when the display is off; the temperature regulator follows its separate sleep policy.

### Why does HWiNFO show a different "system power"?

On AC, battery charging power describes energy going into the battery, not total wall power. On battery, discharge is the battery’s reported output, including the laptop’s load and conversion effects. USB-C adapter negotiation and CPU package counters describe other quantities. Different averaging periods and sensor definitions can produce different values; no exact agreement with another utility is promised. A dash means unavailable, not zero.

### "GitHub has paused checks from your address"
GitHub allows 60 update checks an hour per internet address without an account; a VPN or a shared address can use them up. Wait the minutes shown, or download the setup from the [releases page](https://github.com/TheToxicFactory/GrandHonor/releases/latest).

### The setup says it could not close applications.
GrandHonor 2.5.2 and earlier could hang while quitting. Click **Cancel**, end **GrandHonor** in Task Manager (Details tab), run the setup again. Newer versions close by themselves.

### Are my settings kept when I update?
Yes. They live in `%APPDATA%\GrandHonor\settings.json`, which setup never touches, and a copy is saved at every start and before each update. **System → Export settings** saves them to a file of your choice. A failed update rolls back by itself; **System → Roll back** does it by hand.

### The icon vanished or the Fn keys stopped working.
Closing the panel keeps GrandHonor running — Windows may have moved the icon into the hidden area (**^**): drag it onto the taskbar. If it is not there, start GrandHonor from the Start menu and check **System → Start with Windows**.

### The colours look washed out / too saturated.
Choose a **Colour profile** in Display: **Vivid** is the panel's full colour range, **sRGB** matches most web pages and photos, **P3** is in between. Eye comfort adds warmth on top of it.

### How do I check the hardware?
Open **Drivers → Device check → Run check**. The page reports Windows device errors and the outcome of each test. **Could not check** means Windows or the device did not return enough information. **Needs your input** asks you to try a test and confirm the result.

### Why does F11 run a GrandHonor action?
On laptops where YOYO sends `F11`, its assignment also applies to regular `F11`, including on an external keyboard. Choose **Keyboard → Keys → YOYO key (F11) → Windows default** to restore the usual action.

### How do I report a problem?
Open **Drivers → Device check → System report** — it copies the model, BIOS, Windows version and the event log — and paste it into a [new issue](https://github.com/TheToxicFactory/GrandHonor/issues/new/choose). The log file itself is `%LOCALAPPDATA%\GrandHonor\GrandHonor.log`.

### A change or restoration is pending

Open **Power → Applied settings** and review the reported resource/error. Reconnect the original device if it is missing, then use the offered retry. Restart recovery uses saved resource identities; it does not apply another monitor’s or power scheme’s baseline. A pending result is not confirmed success. Application rollback restores GrandHonor files and registration, not a BIOS or vendor driver update.

### Old CPU recovery records need a decision

Older versions did not always save the power scheme and last-applied value. GrandHonor cannot safely infer which current setting those records belong to. **Power → Applied settings → Keep current settings and discard legacy recovery** is an explicit two-step decision: it first saves a diagnostic copy in `%APPDATA%\GrandHonor Recovery`, then removes only those unowned legacy records. Current hardware values and newer recovery records stay intact. If you need the earlier values restored, review that copy and the intended power scheme first. Uninstall stops while unresolved recovery remains; do not delete the journal to hide an error.
