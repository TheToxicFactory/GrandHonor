# Development

[Architecture](architecture.md) · [Testing](testing.md) · [Release procedure](release.md)

## Supported build environment

The shipped host and panel target **Windows x64, MSVC** (`x86_64-pc-windows-msvc`).
Use the Rust version in [rust-toolchain.toml](../rust-toolchain.toml), Visual Studio
Build Tools with the C++ toolchain and Windows SDK, PowerShell 7, Python 3.11 or
newer, and Inno Setup for the installer. Cargo dependencies are locked in
`Cargo.lock`; use `--locked`. The workspace package version in `Cargo.toml` is the
version source; the release scripts check embedded/installer metadata against it.

From PowerShell in a checkout:

```powershell
rustup target add x86_64-pc-windows-msvc
./build.ps1
./installer/build.ps1 -PayloadDirectory dist/GrandHonor
```

`build.ps1` produces `dist/GrandHonor` and `dist/GrandHonor-win-x64.zip`. The installer
script can reuse that verified payload. Its path arguments refer to the caller's
chosen directory; the scripts locate source files through their own script location
and can also be called by absolute path from another working directory. Paths with
spaces are supported. See [Release procedure](release.md) for a complete deliverable.

Build the panel before the host: the packaged host embeds the SHA-256 of that exact
panel image. If signing is configured, sign the panel **before** computing its hash,
then build/sign the host. A raw `cargo build -p grandhonor` is useful for compilation
but is not a distributable payload with the release identity checks applied.

## Local checks

```powershell
cargo test -p grandhonor-core -p grandhonor -p grandhonor-panel --locked --target x86_64-pc-windows-msvc
python tools/qa/panel_fixture.py --self-test
./tools/qa/panel_smoke.ps1 -PanelPath dist/GrandHonor/GrandHonor.Panel.exe
```

The normal Windows test suite contains hardware-independent tests. It includes real
Windows pipe, filesystem and safe test-process checks, but does not flash BIOS,
change firmware limits or claim a supported laptop is attached. New hardware checks
must be explicit, separately invoked and documented; never add them silently to the
default suite. The UI smoke uses synthetic data and launches only the real panel.

On Linux, use:

```sh
cargo test -p grandhonor-core --locked
python3 tools/qa/panel_fixture.py --self-test
```

A Windows cross-check can catch types if the target and a genuine resource compiler
are installed. It does not execute Windows tests. The panel also needs compatible
native SDK headers for its C dependencies; a successful Rust parser invocation is
not a completed type-check. Wine or a VM is useful only after that environment can
run a basic program reliably. A failed Wine startup says nothing about GrandHonor's
runtime correctness. Use Windows CI for the authoritative platform build.

## Repository map

| Path | Responsibility |
|---|---|
| `crates/core` | Portable formats, contracts, parsers and pure decisions |
| `crates/host/src/hw` | Windows/firmware owners and their pure policy helpers |
| `crates/host/src/drivers` | Catalogs, transfer, trust checks and installer process ownership |
| `crates/host/src/updater*` | Application backup, registration restoration and staging lifecycle |
| `ui/src` | GPUI controls and panel lifecycle |
| `tools/qa` | Synthetic UI and read-only measurement tools |
| `tools/release` | Payload identity, audit, SBOM, notices and release verification |
| `installer` | Inno Setup and packaging entry point |

Before a change, identify the single owner of the affected setting. Commit small,
reviewable units with a regression reproducing a substantive failure. Run the tests
that address that risk, then the required CI gates. Format changed/new code with
the pinned rustfmt without reformatting unrelated legacy modules. Do not equate
test counts with coverage. Describe which platform actually ran each check.

Development and release builds must not contain credentials, private signing keys
or local evidence with machine identifiers. Reports are review artifacts; do not
automatically upload a user's diagnostics. The [compatibility document](compatibility.md)
defines the current device and network assumptions.
