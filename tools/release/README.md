# Release tools

Run the PowerShell entry points with **PowerShell 7**, Python 3.11+, the repository's pinned Rust toolchain, x64 MSVC/Windows SDK, and Inno Setup 7 for Setup. Paths to the repository are resolved from the scripts, not the caller's working directory.

## Commands and outputs

- `./build.ps1`: compiles `x86_64-pc-windows-msvc`, prepares `dist/GrandHonor`, creates `dist/GrandHonor-win-x64.zip`.
- `./installer/build.ps1 -PayloadDirectory dist/GrandHonor`: verifies and reuses that payload. Omitting `-PayloadDirectory` prepares it with the same builder. `-OutputDirectory` changes only the Setup output directory.
- `cargo install cargo-audit --version 0.23.0 --locked`, then `python tools/release/audit.py --output obj/release/audit`: produces raw audit JSON and the release policy result.
- `./tools/release/finalize.ps1`: verifies the current committed source identity, x64 PE files, matching ZIP/payload and passing lockfile audit. The audit must match this commit/policy, be at most 24 hours old, and have no exceptions that expired after it ran. Writes `dist/release-provenance.json`, `dist/SHA256SUMS.txt`, `dist/GrandHonor-sbom.cdx.json`, and `dist/dependency-audit.json`.
- `./tools/release/build-release.ps1`: performs audit, ZIP, Setup, and finalization in that order. Source changes must be committed before finalization. It does not publish.

The host and panel resource versions and the host application manifest are generated from `CARGO_PKG_VERSION` by `resource.rs`. Cargo build and metadata run from the repository root so rustup selects the pinned toolchain and Cargo reads the static CRT configuration, even when the caller starts elsewhere. The caller's location is restored on success and failure. A single payload supplies both ZIP and Setup. `payload-manifest.json` records its files, source commit, target and signing configuration; reuse fails on changed, missing or additional files.

## Signing

The default configuration is explicitly `unsigned`. To sign, install the certificate/private key in the build account's **CurrentUser/My** store and set:

```text
GRANDHONOR_SIGN_CERT_SHA1=<40-hex certificate thumbprint>
GRANDHONOR_SIGN_TIMESTAMP_URL=<HTTPS RFC3161 timestamp service>
GRANDHONOR_SIGNTOOL_PATH=<optional absolute SDK signtool.exe path>
```

Order: copy and sign panel → calculate its final hash → build host with that hash → copy and sign host → package → sign Setup → calculate release digests. Cargo build outputs are not modified by signing. A configured signer must produce a valid signature from the selected certificate and a timestamp; otherwise preparation fails. No certificate or successful real signing is implied by an unsigned CI build. The generated Inno uninstaller is not separately signed by this configuration.

## Dependency and licence policy

`dependency-policy.json` pins the auditor and contains exact package/version/advisory exceptions for the 11 reviewed `unmaintained` warnings, expiring on **2027-01-05**. Vulnerabilities, yanked versions, new warnings and expired exceptions fail the gate. The audit covers the entire lockfile; it does not establish runtime reachability. Raw results retain the official advisory database commit. `pin-project-lite` was moved from the yanked 0.2.18 to compatible 0.2.19; no broad GPUI update is hidden here.

`inventory.py` walks target-filtered Cargo metadata from the shipped host and panel roots. It excludes dev-only and unshipped video roots, marks build dependencies/proc macros separately, and emits CycloneDX `SBOM.cdx.json`, `LICENSES.json`, `LICENSES/`, and notices. “Runtime” denotes the resolved normal dependency graph, not the code retained by the linker.

Some published crates omit upstream licence files. `upstream-licenses/manifest.json` pins supplemental texts to exact source commits, source URLs, file hashes and crate checksums. **mac 0.1.1 and seahash 4.1.0 are explicit upstream-notice exceptions**: the published crate manifests/author declarations and canonical SPDX text are included, with no invented copyright year or holder. For mac the declared Apache-2.0 alternative is selected. Canonical text is labelled as such, not presented as an upstream notice. These entries remain upstream notice follow-ups, and the inventory is not a legal compliance opinion. Unknown missing runtime licence texts fail strict preparation.

## Optional extension

The main release does not require BrowserVsr or the experimental video crate. If `GRANDHONOR_EXTENSION_DIR` is set, that directory must contain a `GrandHonor-extension.json` with `source`, `version`, SPDX `license`, `license_files`, `redistributable: true`, and a `files` map of relative filenames to SHA256. `manifest.json` and each licence file must be in the map. Only verified listed files are copied; reparse paths, traversal, private PEM files and the previously excluded non-redistributable model filenames are rejected. The declared component is added to the SBOM. The declaration is supplied by the extension owner; it is not an independent rights determination.

## Verification and publication boundaries

```text
python -m unittest discover -s tools/release -p test_release.py
pwsh -File tools/release/test-release.ps1
```

These tests exercise audit exceptions, target-graph classification, changed ZIP/lock detection, payload tampering and native-command failures using temporary files. They execute no installers or hardware operations.

CI additionally runs the real Windows host/core/panel suite, synthetic native panel smoke, and the explicitly disposable install/repair/uninstall script from `tools/qa`. The resource collector checks its own PowerShell process. QA artifacts are uploaded even on failure. The runner is Windows Server 2025; a green build is not Windows 11/HONOR hardware acceptance. A/B rollback under injected disk/copy failures and physical firmware/display behaviour require the separate acceptance matrix.

`publish.ps1` runs only in the tag workflow. A missing release may be created only after an HTTP 404 lookup and tag/version/provenance validation. Existing release assets are downloaded and compared byte for byte; differing assets are never overwritten. Rebuilding the same source need not produce identical signed/installer bytes, so a mismatch requires investigating or reusing the already approved artifacts, not silently replacing them.

Updater staging cleanup recognises protected ownership markers and exclusive availability of its live-process lease. It retains active operations and unclaimed helper handoffs; legacy unmarked Temp directories are not guessed to be safe to delete. Rollback restores installation registration and versioned shortcuts alongside binaries. An uninstall cleanup failure now stops removal before deleting the executable or recovery journal, leaving a repair/retry path.
