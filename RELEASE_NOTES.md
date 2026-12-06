# GrandHonor 2.8.3

Stabilization candidate. Not published; physical HONOR and final desktop acceptance remain recorded separately in docs/stabilization.ru.md.

- Preserve resource ownership across Saver, HDR, one-off charging and processor settings; retain failed recovery for retry instead of losing the original values.
- Serialize temperature/profile writes and stop the worker before final restoration; distinguish display-off, suspend and user wake.
- Keep driver installer files until the tracked process tree exits; report partial catalog and microphone results accurately.
- Restore application registration and shortcuts with rollback, recover interrupted backup swaps, and clean completed update staging without deleting active handoffs.
- Refresh an open panel after external changes; bind pending/rendered actions to stable identities and reject stale requests. Add keyboard access, a pinned window, persistent battery percentage and applied/recovery details.
- Identify device pages by instance ID, retain navigation through reorder/rename, and return to an existing parent after removal. Keep keyboard focus while confirming removal of an app profile.
- Fit the panel to the actual work area and place notices at the taskbar edge, including a top taskbar.
- Validate truncated ZIP/ZIP64 records and bound imported settings and IPC frames. Keep independent telemetry available when one counter is absent. Reject malformed stored settings without replacing recovery records; serialize fresh file reads and registry mirroring for writers.
- Build one explicit x64 payload for ZIP and Setup; generate version resources, dependency/license inventory, digests and provenance; support optional verified signing in the correct order.
- Require hardware-independent host tests on Windows, add real-panel synthetic smoke and disposable installation checks, and document repeatable device/resource acceptance.
- Keep the unshipped video experiment outside default builds and close VPL sessions on initialization failure.

These notes describe the candidate changes, not completed hardware certification or a signed release. See docs/testing.md for exact test scopes and remaining acceptance.

# GrandHonor 2.8.2

- The panel opens from the tray icon and folds away when you close it with Escape or the close button. Clicking elsewhere still hides it immediately.
- A wider settings area and an accent underline make the selected option easier to find.
- On-screen notices now appear in a compact capsule above the taskbar. Short messages use less space, and keyboard light and playback notices show their level or position alongside the icon.
- The new transitions respect the Windows animation setting. Notices follow the shell theme, accent colour and transparency preference.
