# GrandHonor: power, telemetry and tray review — 2026-12-06

## Scope and evidence boundary

Baseline: local `cbc4c926dc0f9e1fb2b89af10d756785b5c7a6d9`, corresponding to remote `e2f946d` / tree `1222d06`. Worktree: `worktrees/grandhonor-power-metrics`, branch `codex/grandhonor-power-metrics-20261206`.

This report covers power/CPU policy and recovery, battery, firmware identity and WMI readings, telemetry and tray metric runtime. UI/profile navigation, HDR sliders, device diagnostics and release integration have different owners. The user’s HONOR MagicBook Pro 14 OLED 2026 with Core Ultra X7 358H was not accessible. No HONOR EC/SMI/MSR command was executed on hardware in this review.

Evidence classes used below:

- **L**: production Rust logic executed natively on Linux, with no Windows/hardware effects. Thermal Effects are explicit mocks.
- **C**: all host sources and host tests compiled/typechecked against the Windows MSVC target with real Windows bindings/resources. This is not a Windows execution or a physical validation.
- **S**: direct source/contract review, including primary Microsoft/Intel sources and the public ACPI dump.
- **H**: requires the actual HONOR unit, its firmware and drivers. No result is claimed.

Four commits are ready for cherry-pick, in order: `924e10c`, `5091041`, `78252a7`, `99f6e36`. The final worktree is clean. There are **14 additional host tests** versus the baseline. The root agent owns native Windows CI and the final integrated test count.

## Confirmed defects fixed

| Finding | Mechanism and consequence | Change / evidence |
|---|---|---|
| Maximum could be substantially slower than manual performance mode | Baseline Maximum used an 80 °C software target. Every two seconds the thermal loop could lower maximum processor state by 10 points down to 30. Any active cap forced boost mode to 0; recovery required repeated cool samples. This is a concrete independent source of throttling, not a physical explanation of every observed slowdown. | Maximum has `cap=None`, never samples the EC for its own temperature cap, and still retries pending profile writes. Transition from a confirmed or uncertain old cap writes the uncapped Maximum profile. `thermal.rs:12`, `thermal_worker.rs:112,240,259`; L+C+S. OEM electrical/thermal protections remain active. |
| Saver/thermal cap covered only the unsuffixed CPU maximum | Windows exposes separate class 1 and class 2 settings. Baseline only wrote `PROCTHROTTLEMAX`; other classes could retain their prior limit. Minimum state could also remain at 100 from an OEM/custom plan. | Maximum state is now managed for classes 0/1/2; minimum state is 5 for all exposed classes. Full transactions and thermal-only updates include the same GUIDs. Missing settings remain absent. `cpu_profile.rs:66,130,554,738`; C+S. |
| HUNTER incorrectly counted as a successfully applied Saver/Balanced profile | The old success condition accepted any actual HONOR mode for the two low-power profiles. HUNTER is deliberately preserved, so it could contradict Saver while the UI reported success. | Explicit profile/mode matching; Saver/Balanced require Standard, Performance/Maximum require Performance. HUNTER ownership is preserved and reported as a mismatch. `power.rs:400`; C+S. |
| CPU/GPU/RAM could not be pinned | Persistent mask and icon arrays supported only three entries. | Six stable metric keys; bits 1/2/4 retain their meanings, 8/16/32 add CPU/GPU/RAM. Worker sampling continues with the panel closed. CPU/RAM-only requests do not enumerate GPU/NPU devices. `tray_metrics.rs:12,36,105`, `utilization.rs:318`; C+S. UI pin controls are integrated by the UI owner. |
| Fan target data were invented from padding | The ZQC-P DSDT GFNS response has a status byte and a little-endian tachometer in bytes 1–2. The remaining zero-filled buffer does not define a target tachometer. Baseline parsed bytes 3–4 as a target. | Return actual tachometer only; target remains unavailable. Preserve real 0 RPM. Broader sanity bound accepts values above the arbitrary old 8000 RPM cutoff without claiming a rated speed. `sensor_values.rs:8`, `sensors.rs:276`; L+C+S. |
| Zero/negative temperatures could become unavailable or misleading | A status/sign/magnitude payload has distinct valid zero and negative values. | Validate status, length, sign and plausible magnitude independently. `sensor_values.rs:15`, `sensors.rs:306`; L+C+S. Sensor accuracy remains H. |
| Valid battery flow disappeared when the unused rate was unknown | Old code required both ChargeRate and DischargeRate even when charging/discharging flags identified only one active direction. | Use the confirmed active direction; reject an unknown active rate and contradictory flags; aggregate all active battery records. `sensor_values.rs:29`, `wmi.rs:405`; L+C+S. |
| Missing optional PDH counters periodically reset working ones | Every 30 seconds the entire PDH query was reopened to retry an absent domain. This discarded valid rate baselines and collected nearly simultaneous initial points. | Add only missing handles in place. Initial rate data stay unavailable until a genuine second point. Independent valid counters continue. `cpu_power.rs:51,74,104,203`; C+S. |
| Missing accelerators could stay absent forever | The first empty DXCore adapter list was retained indefinitely if there were no adapters to become invalid. | Retry a requested missing class after 30 seconds. Only requested GPU/NPU classes are enumerated. `utilization.rs:329`; C+S, actual adapter recovery H. |
| Old firmware flags masqueraded as fresh telemetry | The tooltip used persisted Performance/HUNTER flags and otherwise said Standard even after a failed or stale firmware read. | Live mode/flags come from fresh sensor state; unknown, unsupported and expired mode explicitly say unconfirmed. `sensors.rs:345,518`; C+S. |
| Invalid battery capacities could become plausible health percentages/history | The health reader accepted `0xffffffff` capacities and did not verify a system battery. | Reject 0, `0xffffffff`, relative units, non-system batteries and truncated IOCTL output; no history point is generated from such a reading. `battery_health.rs:116,155,185`; C+S. |
| Raw fan tooltip precision could cause redundant HICON allocation | Exact RPM varies even when the displayed compact kRPM glyph is unchanged. | Exact tooltip uses NIF_TIP-only update; rasterize/create an icon only if rendered text, theme or size changes. `tray_metrics.rs:83,136,232`; C+S. |

## Processor facts and what power control means

[Intel’s 358H specification](https://www.intel.com/content/www/us/en/products/sku/245527/intel-core-ultra-x7-processor-358h-18m-cache-up-to-4-80-ghz/specifications.html) identifies 16 cores and 16 threads: 4 P, 8 E, 4 low-power E. It lists 25 W Processor Base Power, 80 W Maximum Turbo Power and 15 W Minimum Assured Power; Arc B390 has 12 Xe cores and the NPU is rated at 50 INT8 TOPS. These are SKU specifications, not a reading of the laptop’s current PL1/PL2. A 16-core/32-thread or Hyper-Threading toggle should not be offered for this CPU.

[HONOR’s product page](https://www.honor.com/cn/laptops/honor-magicbook-pro-14-2026/) includes the X7-358H variant, but its approximately 80 W whole-system performance claim is footnoted for the **X9-388H** on AC in high-performance mode. It is not evidence that the user’s 358H has PL1=80 W or that a package meter measures whole-system power.

[Microsoft MaxPerformance](https://learn.microsoft.com/en-us/windows-hardware/customize/power-settings/options-for-perf-state-engine-maxperformance) defines a percentage of maximum processor performance. A 50% policy is not 50% measured utilization and is not a fixed 25 W/40 W limit. Frequency limits, EPP, parking, boost and device policies are requests to Windows and hardware; actual response depends on the platform and workload.

### The class 2 source gap was resolved with the primary SDK

Older cached windows-rs 0.61.3 metadata and public Learn summaries only named classes 0/1. Fetching Microsoft’s current [winnt.h](https://github.com/microsoft/win32metadata/blob/main/generation/WinSDK/RecompiledIdlHeaders/um/winnt.h) directly supplied the definitions for:

| Setting | Class 2 GUID | Header line |
|---|---|---:|
| Maximum state | `bc5038f7-23e0-4960-96da-33abaf5935ee` | 17669 |
| Minimum state | `893dee8e-2bef-41e0-89c6-b55d0929964e` | 17697 |
| Maximum frequency | `75b0ae3f-bce0-45a7-8c89-c9611c25e102` | 17712 |
| Energy preference | `36687f9e-e3a5-4dbf-b1dc-15eb381c6865` | 17937 |

Fetched file blob SHA: `9cff0d5c088d98294c8def907a47a0ed9c650521`. Evidence: `docs/validation/2026-12-06/power-metrics/windows-class2-primary-source.md`. The implementation checks whether Windows can read each setting before writing it. A class number is not asserted to map to a particular P/E/LP-E group on the user’s machine.

### Current requested profile matrix

Each value pair below is **AC/DC**. Values describe the code, not measured watts. All 24 setting rows are captured in the ownership journal before effects; an absent setting is skipped.

| Windows setting group (row count) | Saver | Balanced | Performance | Maximum |
|---|---|---|---|---|
| EPP classes 0/1 (2) | 85/90 | 50/60 | 20/30 | 0/10 |
| EPP class 2 (1) | 80/90 | 33/50 | 10/30 | 0/10 |
| Boost mode (1) | 0/0 | 2/0 | 2/2 | 2/2 |
| Boost policy (1) | 20/10 | 85/40 | 100/85 | 100/100 |
| Minimum unparked cores, unsuffixed setting (1) | 10/5 | 75/25 | 100/75 | 100/100 |
| Performance-increase threshold (1) | 90/90 | 60/90 | 30/45 | 10/20 |
| Performance-decrease threshold (1) | 40/40 | 20/30 | 10/15 | 5/10 |
| MHz limit classes 0/1/2 (3) | 1400/1200 | 0/2200 | 0/0 | 0/0 |
| Maximum state classes 0/1/2 (3) | 70/50 | 100/100 | 100/100 | 100/100 |
| Minimum state classes 0/1/2 (3) | 5/5 | 5/5 | 5/5 | 5/5 |
| Cooling policy (1) | passive/passive | active/passive | active/active | active/active |
| PCIe link saving (1) | 2/2 | 1/2 | 1/1 | 0/0 |
| USB selective suspend (1) | on/on | on/on | on/on | off/off |
| Wi-Fi power saving (1) | 3/3 | 0/2 | 0/1 | 0/0 |
| Intel graphics power plan (1) | 0/0 | 1/1 | 2/1 | 2/2 |
| Battery energy-saver threshold (1) | 100/100 | 20/20 | 20/20 | 20/20 |
| Hibernate timeout, seconds (1) | 0/7200 | 0/10800 | 0/14400 | 0/0 |

The linked Windows modes are Efficiency, Balanced, Performance and Performance. Requested HONOR modes are Standard, Standard, Performance and Performance; the latter two require AC, known battery charge of at least 20%, confirmed Windows mode and no active HUNTER override. The extra software temperature targets are 50 °C, 60 °C, 70 °C and **none** respectively. Historical unsourced watt/clock measurements were removed from code comments.

There is one documented boost-mode policy, not an invented separate boost GUID for each class. On autonomous processor interfaces, the meaning of enabled/aggressive code 2 is platform-dependent; it is not proof of an observed turbo clock.

## Complete metric catalogue

| Field / UI meaning | Actual source and units | Update/freshness | Limits and unavailable state |
|---|---|---|---|
| CPU temperature | HONOR GTMP zone 0, status/sign/integer °C; supplied DSDT maps it to EC CDTS | live sensor request at least 400 ms apart; tray about 1 s; visible expiry 3 s, tray 3.5 s | Not proven to be maximum per-core DTS or calibrated package hotspot. Invalid payload → unavailable. |
| Battery temperature | GTMP zone 0x0E; DSDT EC BTND, °C | slow live group 2.5 s; tray ~2.85 s; expiry 3/3.5 s | Physical calibration/zone equivalence on the user’s firmware remains H. |
| Fan 1 / fan 2 actual | GFNS fan index0/1; bytes1/2 LE RPM | live fast group; tray ~1.9 s; expiry3/3.5 s | 0 means stopped; failures are not0. No target RPM contract. Tray shows max available actual fan; exact RPM in tooltip, compact kRPM glyph. |
| Fan target | No supported source in this GFNS payload | none | Unavailable. UI owner removes misleading target duplication and pairs any future target with the same fan. |
| CPU utilization | GetSystemTimes delta: kernel+user minus idle, % | per-thread sampler ~850 ms cache; first delta needs120 ms second point; reset after3 s pause | Real idle0 retained. Not percentage of thermal/watt budget. |
| GPU utilization | DXCore busiest engine time delta, microseconds / elapsed microseconds | same sampling/cache; missing requested devices retry after30 s | Max engine, not sum; includes available graphics adapters, not guaranteed integrated-only. Driver/OS support required. |
| NPU utilization | DXCore ML/NPU list; compute-only fallback with NPU driver-name check; busiest engine % | same; no NPU query when only CPU/GPU/RAM tray pins request other fields | No NPU watt limit or power measurement implied. ABI/runtime/provider behavior needs native support and physical validation. |
| RAM use | GlobalMemoryStatusEx.dwMemoryLoad, % | same demand/cache; no priming delay if RAM-only | Physical memory load, not GrandHonor private memory. |
| CPU package watts | PDH Energy Meter `rapl_package0_pkg` Power, existing provider milliwatt-to-watt conversion | new collection on each power telemetry request; real second point required for rate counters | Package scope; not entire laptop. Provider availability and units should be confirmed from the installed counter metadata. No NPU inclusion assumption. |
| CPU cores / graphics / DRAM watts | Optional PDH PP0 / PP1 / DRAM meters, W | same | Independent optional domains; do not add them to package and call that total. Missing domain does not blank others. |
| Whole-laptop watts on AC | No verified backend | none | Not fabricated from package watts or USB reported values. |
| Battery flow | Active BatteryStatus ChargeRate/DischargeRate, mW→W; +charge / −discharge | WMI cache1 s | Battery flow, not AC whole-system demand. Confirmed active direction can survive unknown unused rate; active unknown remains unavailable. |
| USB-C reported power | HONOR USB-C0 voltage×current, mV×mA→rounded W | slow group2.5 s; expiry3 s; shown only AC known online | Only port0. Not verified negotiated PD contract, wall input or total consumption. No guessed port selection. |
| CPU clock | PDH Processor Frequency × % Processor Performance /100, MHz | PDH sampling | Estimate/aggregate, not per-core instantaneous hardware readback. |
| Graphics shared memory | Largest valid PDH Shared Usage among adapters, bytes/1048576→MiB | PDH sampling | Not dedicated VRAM and not positively identified iGPU. |
| Battery percentage / AC source | GetSystemPowerStatus,0–100%, AC0/1 | each telemetry build | Unknown source/255 does not become an online/offline guess. |
| Battery time left | GetSystemPowerStatus.BatteryLifeTime, seconds→minutes | each telemetry build, onlyDC | Windows estimate; unknown/u32MAX omitted. |
| Battery health / capacities / cycles | Battery driver QUERY_TAG + QUERY_INFORMATION; mWh and optional cycle count | on demand, cache60 s | Reject relative/non-system/unknown/truncated data. Capacity percentage rounded and capped100. First suitable system battery, not a multiple-battery weighted total. |
| Battery history / trend | Persisted monthly full-charge capacity, up to18 months | event/startup sampling | Historical capacity observations, not live power or a prediction of remaining lifespan. |
| App energy share | `powercfg /srumutil` CSV; relative energy contribution | explicit request, cache5 min | 24h before newest CSV row, not guaranteed wall-clock last24h; not live watts. Parse/schema/locale limitations remain; UI owner informed. |
| Charge range / one-off / pending | Fresh OEM charge thresholds plus durable one-off state | slow group + completion invalidation | Fresh range is separate from preferred range; missing threshold readback is a dash, pending restore is explicit. |
| HONOR mode | Fresh OEM mode0/1/3 | slow group, expiry3 s | Unknown/expired mode is unconfirmed; persistent flags never prove current firmware state. |

The tray can pin CPU temperature, battery temperature, maximum actual fan speed, CPU utilization, GPU utilization and RAM use. NPU remains panel telemetry in this change. Icons stop sampling when the display is off; the thermal worker for capped profiles may still sample CPU temperature because background workloads can continue. Maximum does not generate that thermal EC polling.

## Module and runtime coverage

Every source path below is relative to the repository at `99f6e36`. This table describes what was inspected or tested; a C mark never means a physical operation passed.

| Module/functions | Covered behavior | Evidence / remaining boundary |
|---|---|---|
| `power.rs:27–97`: mode API, source reads, mode setters | Dynamic System32 entry points; AC/DC-specific readback; unknown source fails; setter success is verified | S+C; actual Windows power mode availability H/nativeWindows |
| `power.rs:101,536,549,690,706,725`: HONOR gate/read/set/suspend/restore | AC and charge gating; HUNTER preservation; firmware readback and partial outcome | S+C, new mode-match test; physical command acknowledgement/readback H |
| `power.rs:213–328,583–674`: linked bases, scenarios, manual choices, presets, reconciliation | Night priority; app/temporary manual intent; independent AC/DC baseline; retry of failed application | S+C; baseline pure resolver tests retained; end-to-end power broadcasts H |
| `power.rs:358–432,507–529`: Applied/status/readback | Desired vs Windows confirmed vs CPU transaction vs HONOR result; optional current parameter rows | S+C, HUNTER test; current parameter API consumed by UI owner |
| `power.rs:442–501,675–688`: locking/legacy/startup/shutdown | Serialized scheme writes; restoration invoked even Keep/Keep; suspend/quiescence prevents new controller writes | S+C; no new native event-loop execution here |
| `cpu_profile.rs:66–175`: full24-row policy | Units, per-source presets, class0/1/2 max/min, boost interaction | S+C, expanded production matrix regression; real HWP acceptance H |
| `cpu_profile.rs:250–497,554–688` + `cpu_ownership.rs` | GUID/source-keyed originals; prepare before effect; readback, rollback, external-value preservation, released tombstones, legacy backup/ack | S+C; prior regression suite retained; class additions do not delete old journal keys. Windows policy read/write outcomes H/nativeWindows |
| `cpu_limit.rs` | Old identity-free originals are preserved, not blindly written to current scheme; explicit migration path | S+C; no new effect in this stage |
| `thermal.rs` + `thermal_worker.rs` | Single writer,2 s loop, revision rejection, pause/resume, retries, source cleanup, stop/join; Maximum uncapped | L8/8+C+S; mock Windows effects only |
| `saver.rs:40–204` + `saver_journal.rs` | Durable machine/device/scheme identities; serialized latest intent; incomplete restore retained; shutdown join and startup recovery | S+C; earlier native journal regression results belong to earlier baseline; no new real-device run |
| `saver.rs:205–349` | Lowest display rate, brightness cap50%, screen timeout120s, keyboard off, Wi-Fi registry hints, unused Bluetooth radio off; restore only owned values | S+C; driver/hardware behavior H. Wi-Fi confirms registry, not immediate driver uptake; no Wi-Fi reset added |
| `battery.rs` | Serialized commands; disable sequence; actual threshold readback; manual choice; delayed generation-checked resume recovery | S+C; actual EC settling/retry H |
| `charge_policy.rs` + `battery_alerts.rs:29–183` | Durable prepare→lift→commit; pending restore priority; bounded retry; stop barrier; unknown percent does not block owed restore | S+C; prior pure tests retained; actual charge transitions H |
| `battery_alerts.rs:184–317` | Sleep loss, wake reason, monthly capacity, low/hot/limit notices | S+C; notice thresholds are software policy, not a diagnosis of battery health |
| `smart_charge.rs` | Three-hour AC hold, generation cancellation, one-off priority, serialized hold/release | S+C; current effective-mode tests retained; effect/persistence failure injection on hardware not performed |
| `sensors.rs:30–257` | Session ownership, independent freshness, live/tray requests, power/battery source reads, load sharing | S+C; sensor decoder/freshness tests L; real WMI latency and counter freshness H |
| `sensors.rs:258–344` + `sensor_values.rs` | Firmware field decoding, fan tachometer, sign/temperature, charge/backlight mode reads | L4/4+C+S; provided DSDT corroborates contract, user firmware H |
| `sensors.rs:345–537` | Fresh summary, explicit unknown firmware, battery status/time, fan/power formatting | S+C, new firmware freshness regression |
| `wmi.rs` | OEM status byte validation, connection retry, shared-session serialization; battery direction and aggregation | S+C, flow decoder L; COM/firmware calls H/nativeWindows |
| `cpu_power.rs` | Independent PDH handles, rate baselines, missing-only retries, valid statuses, nonnegative shared-memory values | S+C, handle retry regression; actual meters/units H |
| `utilization.rs` | CPU/engine deltas, selected sampling, RAM-only fast path, missing adapter refresh, NPU name fallback | S+C, new RAM-only native-OS test compiled; execution waits for Windows CI; physical NPU H |
| `battery_health.rs` | Driver structure/length/unit/capability validation, rounding, capacity sentinel handling | S+C, new invalid-data test; real driver values H |
| `firmware.rs` | Read-only SMBIOS identity cache, BIOS fallback sources | S+C; baseline core SMBIOS tests retained; machine identity H |
| `app_profiles.rs` / `night_mode.rs` | Event/schedule entry points into linked controller; legacy own-mode restore | S+C; no new changes or hardware claim |
| `app_energy.rs` | SRUM collection path, demand-only worker/cache, CSV/date/share calculation | Root/UI follow-up rejects missing or invalid timestamps, impossible dates/clocks, nonfinite energy and sum overflow. Six production parser tests passed on Linux; integrated native execution is pending CI. Window remains anchored to the newest accepted record; no calibrated total-energy claim |
| `tray_metrics.rs` + settings mask | Stable6-key catalog; coalesced worker; display gate; Explorer recreation; exact tooltips; glyph image cache | S+C,2 new icon tests. Root/UI own tray event-loop integration and discoverable pins |

## Real PL1/PL2: feasible next implementation path

The current code **does not set or read PL1/PL2/Tau directly**. It uses Windows CPU/device policies and an existing HONOR Standard/Performance mode command. `cpu_power.rs` has no PawnIO, WinRing0, MSR/MMIO transport or custom driver; it only consumes PDH counters. Adding a slider that translates CPU percentage into watts would be false.

Intel’s [Panther Lake datasheet, document872188](https://cdrdv2-public.intel.com/872188/872188-001.pdf), distinguishes package PL1/PL2/Tau from platform/Psys data. Public indexed sections describe the power-control concepts and SKU recommendations; full PDF retrieval was unavailable in this environment. No per-unit HONOR values were inferred from its static examples.

### What the public ACPI dump proves

Corpus: `research/honor-linux`, upstream [rs0x29a/Linux-on-HONOR-MagicBook-14-Pro-2026-AI_ZQC-P_M1010](https://github.com/rs0x29a/Linux-on-HONOR-MagicBook-14-Pro-2026-AI_ZQC-P_M1010), tree `9563185`. It is a public firsthand dump, not a measurement made on this user’s machine.

| Candidate | Static evidence | Why it is not an enabled watt slider |
|---|---|---|
| OEM GPPT getter, MFID03/SFID0B | SSDT21 WMAA dispatch478; DSDT2605 reads EC PP1M, PP1R, PP2R, PP4R, PPP1, PPP2 into bytes | Read-only in the supplied AML, but units/semantics and relationship to active RAPL limits are not established. A future exact-firmware-gated diagnostic may expose raw values without labelling them watts. |
| GCPL / SPLV,03/0C and03/0D | SSDT21 dispatch482/486; DSDT2625/2636 pass a buffer to SMI and return DAOU | The SMI implementation is opaque. A name starting G is not evidence that this path is safe or read-only. |
| SVRF rail fields,07/0F | SSDT21 dispatch898; DSDT4217 writes VCCC/VCCG/VCCS/VCCL with accepted byte1..0x33 or0xff, plus SVFT and PPL4 | It is a multi-effect command, can partially write before reporting an error, and writes PPL4 unconditionally. Numeric acceptance is not a documented watts contract or safe operating range. |
| GVRF,07/10 | DSDT4290 returns VRMS/PL4 and multiple VR/energy fields | It does not expose a straightforward original VCCC/G/S/L snapshot for reliable ownership restoration. |
| DTT PPCC/CPLX | SSDT18:2550/2613 builds capability ranges from PL1X/PL2X and other fields | Static NPCC literals are overwritten dynamically. Capability range is not proof of current enforced PL1/PL2. |
| SPL1/RPL1 in resiliency path | DSDT27192/27220 writes/restores a mapped package power field and clamp during GUAM | Specialized firmware sleep/resiliency path, not a general user power API. Calling it would mix application state with firmware ownership. |

The dump’s separate README contains another machine’s observations such as a50 W firmware cap and per-rail byte meanings. These do not establish the user’s active limits, BIOS behavior or safe write semantics. No such commands were executed here.

### A supported backend is possible, but must first identify and read

[PawnIO.Modules IntelMSR.p](https://github.com/namazso/PawnIO.Modules/blob/main/IntelMSR.p) is a concrete candidate transport. The inspected module permits reading RAPL units and package limit/status registers and includes `MSR_PKG_POWER_LIMIT`0x610 in its write allowlist. Its current module entry check is x64 plus Intel vendor, **not a per-model358H compatibility guarantee**. The project still needs a narrow signed backend, distribution/security review, CPU/model-specific register support and its own control contract; it cannot treat every allowed module write as safe on every Intel CPU.

A practical sequence is:

1. Add read-only capability discovery: CPU family/model/stepping, package identity, driver/signature/version, supported domains, RAPL unit registers, limit enable/lock bits and current PL1/PL2/Tau. Unsupported/locked/unknown must remain explicit.
2. Compare the readback with DTT/HONOR mode transitions and a known workload on the exact machine. Detect whether firmware rewrites the values and whether an MMIO/EC limit is tighter than MSR state.
3. For any write path, constrain settings to identified model/platform bounds; preserve unrelated bits; persist originals and last-applied values before effects; read back the write; retain failed recovery and preserve foreign edits.
4. Test AC/DC, sleep/resume, app/night profiles, process crash, reboot, updater and uninstall. A loop that repeatedly fights DTT is not acceptable as a successful profile.
5. Only then enable an explicit PL1/PL2/Tau control with displayed effective readback and a scoped reset. CPU/iGPU/NPU coordination is a shared-budget policy validated under CPU-only, GPU-only and mixed workloads; three independent arbitrary watt sliders would misrepresent the platform.

[Intel IGCL](https://intel.github.io/drivers.gpu.control-library/api.html) exposes power-domain properties including `canControl`, limits and energy counters. [Level Zero Sysman](https://oneapi-src.github.io/level-zero-spec/level-zero/latest/sysman/api/apis/power.html) also defines power-domain capability/readback; its extended limit API is the current alternative to deprecated basic setters. API existence is not support on358H. A read-only device/domain capability probe is a reasonable first milestone; the current PDH backend alone cannot supply PL settings. No driver was installed as part of this review.

## Validation performed and remaining physical checks

Executed in this worktree:

- Windows-target host compilation: `cargo check -p grandhonor --tests --locked --target x86_64-pc-windows-msvc`, real rust1.100.0, resource compiler, isolated `cross-power-metrics` target. Final run PASS in2.27s; log `docs/validation/2026-12-06/power-metrics/power-metrics-host-check.log`. Three unused public UI API warnings are expected until UI integration.
- Production `sensor_values.rs` compiled as a Linux Rust test module: **4/4 PASS**; log `docs/validation/2026-12-06/power-metrics/power-sensor-tests.log`.
- Production `thermal_worker.rs` included by a small Linux harness with explicit Effects mocks: **8/8 PASS**; log `docs/validation/2026-12-06/power-metrics/power-thermal-tests.log`. Covers stop during sensor read, pause, initial-write retry, failed-cap recovery, source cleanup, Maximum boot/retry and transition from an old/pending cap.
- `git diff --check`: PASS. No edits to root worktree, no push, no Windows/HONOR hardware execution.

Native Windows CI must run the full14 added tests and integration with the UI/protocol changes. That can validate the actual Windows RAM-only path and desktop APIs on its host; it still cannot prove HONOR sensor calibration or firmware behavior.

On the user’s358H the meaningful acceptance comparison is: identical AC/DC state, charger, ambient conditions, Windows/DTT/graphics drivers, screen brightness/refresh and workload; capture requested and current Windows settings, HONOR mode, package and battery flow separately, sustained benchmark throughput/frame times and fan/temperature traces. Compare manual baseline against Maximum and Saver, including Saver→Maximum, restart inMaximum and transitions after a foreign tool changes policy. Real savings/performance claims need those traces. Generic CI and static constants cannot substitute for them.
