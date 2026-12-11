# GrandHonor 2.8.12

- The WinUI panel opens from the tray at once with a loading ring instead of waiting for the first readings. A panel that fails to start or never connects is replaced, so a tray click is no longer swallowed by a stuck window.
- System → Remember the last state: the panel reopens on the tab and scroll position it was closed on.
- Long actions — a driver check, an update check, a device check — show an animated ring in the panel header while they run.
- Every card on the Display tab has its own icon, and on the Power tab the power-source presets card no longer shares the Performance tile's icon.
- The Balanced and Performance tiles show their name only; what each profile does is explained in the profile editor below them.
- "Keep current" for Wi-Fi in a power profile ends the saving an earlier profile left on the adapter and returns it to its normal mode.
- Fixed a crash of GrandHonor when it read the screen brightness.
- The panel keeps its last readings while the firmware answers a slow sensor request instead of freezing.
