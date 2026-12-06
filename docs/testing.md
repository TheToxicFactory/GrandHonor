# Testing and acceptance

[Development](development.md) · [Architecture](architecture.md) · [Stabilization tracker](stabilization.ru.md)

A result belongs to a specific commit, binary digest, operating system and test
environment. Record these before changing settings. Use **passed**, **failed**,
**blocked** or **not run** for each case. Missing hardware is not a pass and should
not be hidden by a broad skip. Preserve the relevant log and before/applied/restored
values; screenshots alone cannot confirm a firmware setting.

## Automated layers

| Layer | Command / evidence | What it establishes |
|---|---|---|
| Portable core | `cargo test -p grandhonor-core --locked` | Parser, protocol, semantic identity and requested geometry contracts |
| Windows host/panel | `cargo test -p grandhonor-core -p grandhonor -p grandhonor-panel --locked --target x86_64-pc-windows-msvc` | Actual Windows APIs used by hardware-independent tests and platform compilation |
| Release build | `tools/release/build-release.ps1` | Common x64 payload, Setup/ZIP identity, version and release metadata |
| Synthetic UI | `tools/qa/panel_smoke.ps1` | A real GPUI process/window can exchange fixture state and render nonblank frames |
| Physical HONOR | Matrix below | Firmware, EC, display, audio and sleep behavior on the recorded device |

The host suite uses safe child programs to test installer timeout and process-tree
ownership. It never uses a real BIOS updater as a test double. Pipe tests include
both the expected client and a different process. Journal and worker tests inject
controlled read/write/persistence failures instead of depending on actual disk-full
or hardware failure on a developer's computer.

Do not silently remove a test from the required workflow to make a run green. If a
case requires real hardware, isolate and document it, and keep the pure decision
tests mandatory. A Windows Server GitHub runner is useful platform evidence but is
not the Windows 11 hardware matrix.

## Real panel with synthetic data

```powershell
python tools/qa/panel_fixture.py --self-test
./tools/qa/panel_smoke.ps1 -PanelPath dist/GrandHonor/GrandHonor.Panel.exe -OutputDirectory obj/qa/panel
```

The provider launches the actual panel and supplies six sections with representative
controls, missing readings, a delayed operation and error messages. It renumbers
commands after state changes and simulates an external update. The visible banner
explicitly says the data is synthetic. No elevated host or hardware command runs.

The smoke runner waits for a visible window belonging to that exact process ID,
checks IPC health and delivery of an external state change, captures each section,
and closes it with `WM_CLOSE`. It writes `result.json`, per-section status/log files
and `fixture-*.png`. A color-count check rejects blank frames; a person must still
inspect the screenshots for layout defects. Exit 0 means the scripted assertions
passed, 1 means failure, and 2 means the desktop/rendering prerequisite was blocked.
An unavailable GUI must be recorded explicitly rather than represented as a screenshot
or successful smoke run.

For interactive testing, run the fixture directly and slow its responses:

```powershell
python tools/qa/panel_fixture.py --panel dist/GrandHonor/GrandHonor.Panel.exe --response-delay-ms 800 --external-after 5
```

Exercise rapid profile changes and sliders while the delayed response is pending.
The intended control must remain the same after command renumbering. A removed or
disabled action should produce a current-state/retry message. Verify the selected
page, scroll position and keyboard focus after an inserted section.

### Desktop acceptance matrix

| Group | Cases and expected observation |
|---|---|
| Navigation | Six root sections, nested pages, Back; current section remains visible in compact navigation |
| Input | Tab/Shift+Tab, Enter/Space, arrow keys, Menu/Shift+F10 where supported; visible focus; sensor pin/help without mouse |
| Window | Cold/warm reopen, outside click, Esc, ×; pinned focus loss, unpin, repeated tray/open command; no duplicate instance |
| States | Loading, successful empty result, partial result, error, disabled control, retry, missing sensor; no false success |
| Accessibility | Narrator names and selected/disabled state, high contrast, Windows animations off; record actual behavior |
| Language/theme | Russian, English, Chinese; light/dark; long strings and help paragraphs |
| Geometry | 1920×1080 at 100/150/200/250/300%; 3K at 200/225%; RDP and mixed DPI |
| Taskbar/output | Top, bottom and side edges; external monitor with negative origin; title/close reachable and contents scrollable |
| Host updates | Fn/profile, AC/DC, app/night, charge completion, background jobs while panel remains open |

The requested-bound unit tests do not establish that Narrator works or the GPU
actually draws every size correctly. Record manual checks as their own cases.

## Installation and application recovery

Use a disposable Windows VM snapshot and separately named candidate A/B artifacts.
Record SHA-256, EXE/installed version, uninstall key, shortcuts, scheduled task,
settings and owned staging before and after each transition.

| Case | Expected result |
|---|---|
| Clean Setup / portable ZIP | Expected binaries and notices; no unrelated files removed; portable launch does not create autostart implicitly |
| Repair / install from another CWD | Correct payload and version; paths with spaces work; user preferences retained |
| Autostart / single instance / Explorer restart | One resident host; launch opens existing panel; tray re-registers |
| A → B → automatic/manual rollback A | Files, DisplayVersion and shortcuts agree; settings retained; rollback protection still enforced |
| Repair A after rollback / uninstall | Correct maintenance entry; task and owned files removed; pending resource recovery handled before deletion |
| Cancel / partial copy / full disk / B launch failure | Error is visible; known-good backup retained; no success before restoration completes |
| Long installer / bootstrapper child | Busy/staging remain while any tracked process runs; no forced BIOS termination; cleanup after final exit |
| Cleanup retry / locked helper | Retry marker retained; active or unclaimed handoff not deleted by age |
| Damaged driver ZIP | Error without host crash or writes outside destination |

The disposable lifecycle script also seeds one clearly synthetic legacy CPU cap
record after repair. That format has no saved scheme identity, so its CPU recovery
performs no write. The real uninstall helper must return failure, and Setup must
retain the executable, registration, preferences and record. Only the test's own
fixture key is removed before the normal uninstall case. Standard uninstall cleanup
still calls Windows APIs; this is a disposable VM test, not firmware validation.

Unit tests for metadata and filesystem behavior cover controlled faults. They do
not replace an entire A/B/repair/uninstall run. Do not mark the matrix complete
because Inno Setup compiled successfully.

## Physical device acceptance

Start with the exact laptop model/SMBIOS identity, BIOS, Windows build, driver
versions, panel/monitor identity and candidate digest. The review baseline reported
ZQC-P, Core Ultra X7 358H and BIOS 1.12. Confirm the actual device instead of copying
those fields. The user's intended configuration also includes an external display
and a top taskbar.

| Area | Transitions to record |
|---|---|
| Power | All four profiles from panel/tray/Fn+P on AC and DC; source change during apply; power scheme A→B with distinct baselines |
| Automation | Baseline→app/night→manual override→scenario/source end; verify the baseline policy documented in the guide |
| Saver | Enter/exit, repeated cycles, scheme change, device disconnect, explicit external adjustment; compare each owned resource |
| HDR | Manual/AC/Programs × Saver; external display/HDR changes; crash and restart during an apply/restore |
| Charge | Preferred limit × smart hold × charge once; full/unplug/startup/resume; temporary EC failure retains retry intent |
| Sleep | Display off under background load, real suspend, automatic wake, user wake, exit during thermal sample/write |
| Audio/privacy | Built-in, USB and Bluetooth microphones, hotplug and partial failures; F7/LED; camera F8 |
| Inputs/display | Fn/remaps, refresh, backlight, haptics, edge gestures and media seek with multiple sessions |
| Recovery | Normal exit, process crash, reboot and uninstall; retained journal is visible when the original resource is unavailable |

BIOS installation requires a separately approved real vendor package and the
vendor's power/reboot conditions. A successful test double never establishes that
a BIOS flash is safe or that firmware was updated.

## Resource and energy measurement

The collector is read-only and requires explicit process IDs:

```powershell
./tools/qa/measure_resources.ps1 -TargetProcessId 1234,5678 -Scenario 'panel-open-power' -DurationSeconds 60 -OutputDirectory obj/qa/resources/open
```

It records CPU deltas, working set, private bytes, handle and thread counts, and
distinguishes process exit from a reused PID. CPU is reported both as a single-core
equivalent and normalized by logical processor count. The first interval is unknown,
not an invented zero. Outputs are `samples.csv` and `summary.json`.

Run comparable captures after warmup: host only, panel open, pinned, hidden at
0/10/60 seconds, and after repeated reopen/Saver cycles. Preserve the raw series:
one peak is not a leak, but unexplained monotonic handle/private-memory growth is a
reason to investigate. The collector itself adds a small measurement cost. Its
CI self-check validates the script, not GrandHonor's resource use.

The panel smoke also collects fifteen seconds of actual process CPU, memory, handles
and threads for each synthetic page after an additional two-second warmup,
alongside the panel's SHA-256. Raw CPU time and interval duration are retained;
the aggregate uses elapsed-time weighting. These short
Windows runner samples are useful baseline evidence for that binary; they do not
measure the resident host, establish leak freedom or predict laptop battery life.
Use `-ResourceSampleSeconds` and `-WarmupSeconds` for a longer observation and retain
the CSVs. `./tools/qa/test_resources.ps1` verifies fractional CPU-time arithmetic.

The separate resident-host smoke starts the actual hardware host in a disposable,
elevated Windows session, with fresh preferences and no selected power profile:

```powershell
./tools/qa/host_smoke.ps1 -HostPath dist/GrandHonor/GrandHonor.exe -DisposableEnvironment -OutputDirectory obj/qa/host
```

It refuses an existing installation, running process, settings file or automatic
backup. Two cases run with no tray metrics and all six metrics, each with a ten-second
warmup and fifteen seconds of process samples. It sends WM_CLOSE only to the hidden
host window owned by the launched PID and requires a normal exit. Startup may still
attempt vendor hardware calls; do not run this harness on a working personal laptop.
It tests a VM's resident-process cost and lifecycle, not calibrated sensors, physical
HONOR power savings or the visual placement of every Explorer icon. A forced quit
watchdog is a failure, not a successful exit. The real panel interaction fixture is
a separate check; its instrumentation is disabled during resource sampling.

GPU allocation, battery energy and Modern Standby require separate Windows tools
and a physical device. Record the power source, brightness, refresh, network state,
background work and interval. SleepStudy/power reports may supplement those captures.
Do not infer battery energy from process CPU percentages, or extrapolate a virtual
runner to laptop battery life. Remove published numerical resource claims until a
repeatable measurement for the specific candidate exists.

## Sensor and color accuracy

Compare timestamp-aligned raw readings and their definitions. Battery charging
power, battery discharge, package power, subdomain counters and adapter negotiation
describe different quantities. Missing/unavailable is not zero. Check cold-start
sampling and counter resets as well as steady state. A Windows CPU performance
counter is not assumed to be capped at 100 without verifying its counter type.

Color-profile acceptance needs the real display/driver mode and, for accuracy
claims, a colorimeter and stated targets. Matrix algebra tests prove mathematical
properties; they do not prove colorimetric accuracy, white point or gamma on a
specific panel. HDR/external-display suspension must be tested separately.

Record physical cases in [acceptance.template.json](../tools/qa/acceptance.template.json)
or an equivalent report. Keep untested cases visible in the final release decision.
