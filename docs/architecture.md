# Architecture and state ownership

[Development](development.md) · [Testing](testing.md) · [Compatibility and trust](compatibility.md) · [Stabilization tracker](stabilization.ru.md)

## Processes and boundaries

`GrandHonor.exe` is the elevated resident host. It owns firmware calls, power policy,
event subscriptions, settings, driver installation and update recovery. The tray and
OSD use Win32. `GrandHonor.Panel.exe` is a separate GPUI process launched with the
interactive user's normal token. Closing its window leaves the host running; a
hidden panel may remain warm for up to 15 seconds before it exits. Hidden panels
stop periodic IPC polling; an active request owns one cancellable timeout, rather
than creating a detached watchdog thread for each round trip. Live telemetry does
not animate digits between samples. Windows manages the working set: the host no
longer forcibly evicts resident pages during normal lifecycle events.

`grandhonor-core` contains protocol types and pure decisions: archive parsing,
versions, URL restrictions, SMBIOS parsing, panel geometry and stable control keys.
It can be tested on Linux. `grandhonor-video` is experimental and excluded from
default workspace builds and release payloads; see its [status](../crates/video/README.md).

| Boundary | Owner and contract | Implementation |
|---|---|---|
| Panel → host | One local named pipe, current-user ACL, exact launched PID, verified panel image in a packaged build | [panel_launch](../crates/host/src/panel_launch.rs), [panel_host](../crates/host/src/panel_host.rs) |
| Host → panel | Versioned snapshot; live samples only when requested; dirty revision triggers a full rebuild | [protocol](../crates/core/src/protocol.rs) |
| Host → firmware / OS | Module owns effect and recovery; UI displays a request separately from confirmed results | [hardware modules](../crates/host/src/hw) |
| Download → execution | Restricted HTTPS destination, bounded download and archive, digest/signature checks, protected staging | [drivers](../crates/host/src/drivers), [updater](../crates/host/src/updater.rs) |
| Preferences → runtime state | Runtime recovery records are excluded from settings export/import | [settings](../crates/host/src/settings.rs), [settings_transfer](../crates/host/src/settings_transfer.rs) |

The named pipe rejects remote clients and unexpected process IDs. A random name is
collision resistance, not the sole authorization mechanism. JSON requests are at
most 4 KiB; responses at most 4 MiB, including the final newline. Invalid UTF-8,
incomplete frames and excessive lengths close the channel. The host resolves only
actions it generated, rather than evaluating commands supplied as strings.

## Visible state and commands

The host increments a monotonic revision after relevant device or setting changes.
The panel polls the inexpensive revision endpoint; the host rebuilds conditional
controls only when the revision changes or a background operation needs progress.
Each rebuild also has a generation identifying its numerical action table.

A mutation carries both generation and revision. If either is missing or stale, the
host returns current state and a retry notice without executing the action. Legacy
numeric requests are retained only for reading a snapshot or telemetry. Rendered
controls and queued actions must retain their semantic key, including their parent
section. A fresh snapshot resolves that key to the current command; an absent,
disabled or ambiguous key must not resolve to a different action. Numeric IDs are
transport details and cannot identify pending user intent.

Refresh preserves the selected page and per-page scroll position. A pinned window
stays visible on focus loss; pinning does not create another host or another panel.
Actual keyboard, accessibility and display behavior still needs the desktop matrix
in [Testing](testing.md); geometry unit tests cover the requested rectangle only.

## Contract for temporary system changes

Each module records the following concepts where the affected API supports them:

| Field | Meaning |
|---|---|
| Resource identity | Power scheme GUID plus AC/DC and setting ID; display identity; endpoint/radio identity |
| Baseline | Value observed before GrandHonor took temporary ownership |
| Applied / previous | Last confirmed value, plus a possible value during an interrupted write |
| Owner | Manual request, power profile or automatic scenario |
| Revision | Invalidates work sampled for an old profile or resource |
| Confirmation | API result and readback where available; not merely a selected UI option |
| Recovery | Durable intent retained when a write, readback or restore fails |

Persist recovery intent before changing a recoverable resource. A failed persistence
operation prevents the hardware write. Restore only the identified resource while
its state is still consistent with GrandHonor's ownership. A later external/manual
change must not be overwritten merely because a saved baseline exists. Never apply
scheme A's baseline to scheme B, or a disconnected monitor's baseline to another
monitor. Keep pending work if the original device is unavailable.

Stopping rejects new policy work and serializes final restoration with the last
writer. For worker-owned restoration, join returns only after that final work finishes.
Logging an error does not clear a recovery record. Startup and uninstall recovery
must run before preferences are reapplied or recovery data is discarded. This is a
contract for each affected module, not a second universal policy engine.

### Processor and temperature control

`thermal_worker` is a pure worker lifecycle with one write gate. A target contains
scheme GUID, AC/DC, profile and temperature ceiling. Changing the target increments
the revision. A sensor result from an earlier revision is discarded. Profile writes
and thermal adjustments share serialization; `stop` wakes the worker and joins it
after the worker's final restore, so no later write can follow a successful return.
Tests control the interleaving around sensor reads and
effect calls, including a failed final restore.

Processor ownership records retain both the intended value and the predecessor of
an interrupted write. Restoration compares the current value with that ownership,
preserving a later external edit. A released marker survives the interval between
clearing separate ownership/original records. Thermal ticks change the exposed maximum-state settings for processor
efficiency classes 0, 1 and 2, plus boost mode, rather than every processor row. Failed initial applies are retried by
the existing two-second worker even when the CPU is cool.

Legacy cap backups lack a scheme identity; older profile backups also lack reliable
last-applied ownership. They cannot authorize a blind restore into today's scheme.
They remain visible until the user either resolves them or explicitly chooses to
keep current settings. The latter saves a diagnostic copy under
`%APPDATA%\\GrandHonor Recovery` before clearing only the unowned legacy records.
It performs no CPU writes and does not clear newly owned recovery records. A failed
save/clear remains an error; uninstall cannot silently discard unresolved recovery.

Maximum has no additional software temperature cap or periodic temperature read;
the worker still retries a failed initial profile write. The other three profiles
retain their documented software targets, independent of firmware safety. These
Windows policy values are not a PL1/PL2 watt interface.

The two-second regulator continues while only the display is off, because background
work can still heat the processor. Suspend pauses it. User/display resume restarts
it; automatic maintenance wake alone does not. This policy does not prove a specific
Modern Standby or battery cost; measurement is an explicit acceptance task.

### Profiles and HDR

AC and battery retain separate baseline profiles. A manual selection while an
automatic app/night scenario is active overrides that scenario temporarily; it does
not silently replace the saved baseline. The override ends at the scenario/source
transition documented in the user guide.

HDR has separate manual, AC/app and Saver requests. Saver asks for temporary HDR off
without calling the manual setter. `HdrRecoveryV1` records the original display and
baseline before the effect. A write in progress also records the previous value,
so recovery can recognize either side of an interrupted write. A manual HDR action
explicitly takes ownership away from automation. A Windows refusal or unsuccessful
readback remains an error; it is not reported as an applied setting.

### One-off charging and microphone state

One-off charging has three durable states: idle, charging, restore pending.
Unplugging or reaching full charge commits restore pending before requesting the
preferred/smart-charge limit without the one-off override. It returns to idle only
after a successful firmware operation and a successful state save. Transient errors
receive bounded retries, then retain their state for a later event/startup/resume.
Charge policy operations are serialized so smart charging cannot race that restore.

Microphone changes operate on each active capture endpoint and read its mute state
back. One successful device cannot hide another failed device. A partial result
retains the requested direction for retry, including partial unmute. Unknown state
does not mean all microphones are muted.

## Installers and updates

Driver installers launch suspended and join a Windows Job Object before resuming.
The job tracks the bootstrapper and descendants. It deliberately has no kill-on-close
policy: closing GrandHonor must not terminate a BIOS update. A timeout means the
operation continues; staging and the busy state remain owned by a watcher until
the process tree is empty. Success of the bootstrapper alone is insufficient proof
that all children are done.

An application rollback includes the program files and a bounded snapshot of the
uninstall registration and versioned shortcuts. Validation happens before restoration.
Legacy backups have a limited compatibility path; the installer downgrade check and
its existing rollback-copy protection remain in place. Settings belong to the user
and are not part of replacing application binaries.

Update/rollback staging uses a protected directory and live leases. Cleanup may
remove a completed claimed operation only after all leases close. A locked helper
keeps its marker for a later attempt. Unmarked legacy temporary directories and an
unclaimed handoff are not guessed to be dead based only on elapsed time. That
conservative boundary is preferable to deleting files a delayed installer may need.

## Making further changes

Keep policy decisions separate from Windows effects when adding a regression test.
Extend the owning module's transaction instead of adding a second polling writer.
Route external changes through panel invalidation, and avoid invalidating continuously
when the effective state has not changed. Update the transition tests, the three
user-guide languages and the acceptance record together. Large files can be split
as their responsibilities change; unrelated mass moves obscure review of a fix.
