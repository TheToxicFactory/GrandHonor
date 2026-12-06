# Changelog — GrandHonor

All entries distinguish verified software behavior from unverified physical-device behavior. Release/tag status is tracked separately from build-candidate status.

## 2.8.3 — 2026-12-06 — stabilization candidate

### Fixed and improved
- Removed GrandHonor's extra 80 °C software cap from Maximum that could lower CPU maximum state and disable boost. Windows/OEM safety remains intact.
- Coordinated CPU Windows performance classes 0/1/2, preserve original settings with recovery journal and explicitly separate requested and confirmed OEM/Windows state.
- Added CPU/GPU/RAM utilization as optional tray pins, preserving older settings mask bits and reducing unnecessary refreshes.
- Corrected fan telemetry: actual tachometer RPM only; unavailable target bytes are not presented as supported measurements.
- Fixed stale charge/discharge direction caused by power-value smoothing; improved battery, PDH, utilization and SRUM invalid-value handling.
- Simplified power profile navigation, split detailed settings into separate pages, and improved stable UI action identities.
- Limited SDR-white preview command rate, retained final commit, deferred ICC reconciliation, and avoided unwanted dismissal after a short activation bounce.
- Stopped polling while panel is hidden and exit warm panel after 15 seconds. Removed per-sample digit animations and normal-path EmptyWorkingSet.
- Strengthened recovery, installer process-tree ownership, rollback, import validation, archive framing, and release provenance.
- Removed conventional driver video sliders from the neural-video UI. Experimental video lifetimes/timestamps/FFI improved but excluded from distribution.
- Added read-only NFC driver discovery and researched official NTAG/I²C and driver paths.

### Verification
- [Windows Actions 47653674186](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47653674186): 118 host + 29 core + 13 panel = **160 native Windows tests**, all passing; native UI interactions, resident host, lifecycle, SBOM/audit and finalization passed.
- Final candidate: **unsigned** x64 Setup and portable ZIP. Exact package hashes are in [PR #1](https://github.com/TheToxicFactory/GrandHonor/pull/1) and [version notes](docs/releases/v2.8.3.md).
- Device-dependent and long-run metrics are NOT validated on an HONOR laptop. See [roadmap](docs/ROADMAP.ru.md).

### Not shipped as completed features
- Direct PL1/PL2/Tau power limits, whole-system AC watts sensor, programmable NFC tag/action, browser-wide AI VSR/VFI, or proven GPU/NPU model performance.
- CPU Hyper-Threading control is not applicable to X7 358H (16 cores/16 threads).

## 2.8.2 — 2026-11-30
- Prior public release. See [v2.8.2](https://github.com/TheToxicFactory/GrandHonor/releases/tag/v2.8.2) for its original assets and release notes.

## Continuity
[Chronological engineering handoff](docs/CONTINUITY.ru.md) · [Detailed review](docs/deep-review-2026-12-06.ru.md) · [Testing](docs/testing.md) · [Release procedure](docs/release.md).
