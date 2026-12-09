# GrandHonor 2.8.11

- The channel between GrandHonor and its panel has a size limit in both directions: a request above 4 KiB or a reply above 4 MiB closes the channel instead of being read into memory. The largest page measured on a supported laptop is under 300 KB.
- A driver check names the requests that went unanswered — the update platform, a support site, a catalogue section or a package — next to their number, in the panel and on the command line.
- Importing settings refuses a file larger than 1 MiB before reading it whole.

# GrandHonor 2.8.10

- Power profiles are Balanced and Performance only. Each switches HONOR's own mode — the same switch as in HONOR PC Manager and on `Fn+P` — and adds GrandHonor's own actions: screen refresh rate, HDR, brightness limit, time until the screen turns off, keyboard backlight, Wi-Fi and Bluetooth saving, Intel graphics power, the Windows energy saver threshold and hibernation after sleep. The choice is remembered separately for mains and battery, and the panel, the tray menu and the Copilot or YOYO key switch between the two.
- GrandHonor no longer limits the processor through Windows: no turbo switch, no core parking, no frequency cap and no temperature cap. Every processor setting earlier versions wrote is put back to the value the power scheme had before the first change and is never written again. The Windows power mode goes back to Balanced.
- Every device setting of a profile stays on "Keep current" until you choose a value, so updating does not change your screen or devices by itself.
- Quiet nights now ask for Balanced; app profiles still ask for Performance and the highest refresh rate while the chosen program runs.
- The cable rule can set the profile, keyboard backlight, brightness and refresh rate when the charger is plugged in or unplugged.
- The tray shows up to eight coloured readings with their numbers; each one can be pinned, coloured and read from its tooltip. A sun icon opens a brightness flyout that follows the slider while you drag it, changes in five-percent steps with the wheel and can dim the screen or toggle eye protection with the middle mouse button.
- With Microsoft Windows App Runtime 2 (x64) installed, the panel and the brightness flyout use WinUI 3; without it a compatible interface opens.
- Screen: the time until the display turns off can be set separately for mains and battery and overrides the profile preset; HDR and SDR calibration, contrast and eye protection have their own cards.
- Drivers: a found update has an Install button with confirmation, the verified package can be saved, and the panel reports how many requests failed.
- The installer offers Program Files or another administrator-protected folder, keeps your startup choice on its maintenance page and can repair, reinstall or remove GrandHonor; startup is configured on the System tab.

# GrandHonor 2.8.2

- The panel opens from the tray icon and folds away when you close it with Escape or the close button. Clicking elsewhere still hides it immediately.
- A wider settings area and an accent underline make the selected option easier to find.
- On-screen notices now appear in a compact capsule above the taskbar. Short messages use less space, and keyboard light and playback notices show their level or position alongside the icon.
- The new transitions respect the Windows animation setting. Notices follow the shell theme, accent colour and transparency preference.
