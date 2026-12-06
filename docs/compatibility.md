# Compatibility and trust boundaries

[User guide](guide.md) · [Testing](testing.md) · [Security](../SECURITY.md)

## Supported interface versus tested device

GrandHonor targets Windows 11 x64 laptops exposing HONOR's firmware interface.
Capability discovery and a successful API call are different from acceptance on a
particular model. The project's pre-stabilization README reported MagicBook ZQC-P,
Intel Core Ultra X7 358H and BIOS 1.12. That is a historical project report, not a
new physical test of this branch.

| Environment | Scope | Current meaning |
|---|---|---|
| Linux development machine | Portable core and pure policy tests; limited Windows target type-check | No firmware, Windows GUI or physical sensor proof |
| GitHub Windows runner | Build, test and package; synthetic real-panel smoke when desktop is available | Generic Windows, not the intended Windows 11/HONOR configuration |
| ZQC-P / 358H / BIOS 1.12 | Previously reported project platform | Candidate must repeat the physical acceptance matrix |
| Other HONOR models/BIOS/GPUs | Feature detection may expose a subset | Unverified until recorded per model and feature |

A compatibility report should include date, commit/digest, Windows build, BIOS,
display/driver versions and individual passed/failed/unsupported features. Do not
mark an entire device as supported from one working sensor.

## Function boundaries

- Keep the required HONOR device drivers. GrandHonor supplies controls and resident
  behavior; it does not replace those kernel/firmware interfaces.
- HONOR Share and multi-screen collaboration do not have GrandHonor equivalents.
- HDR can suspend desktop color filtering; an active external display can suspend
  the built-in panel's sRGB/P3 adjustment. This is separate from changing the profile
  preference stored for later use.
- Availability of CPU/GPU/NPU/RAPL counters depends on Windows, hardware and drivers.
  Each unavailable reading is independent. A dash is not a measured zero.
- The old video overlay is retained as an explicit experiment. Current releases do
  not ship a global VSR/VFI/NPU video enhancement feature.
- Software temperature control is not a substitute for firmware thermal protection.
  Its effect and sleep cost must be measured on the device.

## Network behavior

| Operation | Destination and data | Control |
|---|---|---|
| GrandHonor update check | Public metadata from this repository's GitHub releases | Manual or optional hourly check |
| Driver/BIOS lookup | HONOR services, laptop model and installed driver/BIOS/Windows versions | User starts a driver check |
| Package download | Approved HONOR/GitHub hosts over HTTPS; each redirect checked | User chooses download/install |
| Internet diagnostic | Fixed Microsoft HTTPS endpoint | Separate user-started check |

HTTP clients do not use system proxy settings. Corporate proxy-only networks can
therefore prevent these operations. There is no account login or product analytics
upload. A system report is created locally and can contain identifying diagnostics;
review it before sharing.

## Download and execution trust

A release digest detects mismatch against GitHub's published metadata; it is not an
independent signature of the author. A driver package hash and a valid installer
signature serve different roles. Where HONOR supplies no package hash, accepting
one HONOR-signed installer does not authenticate every sibling file in the archive.
Archive path/size/CRC checks remain necessary and do not replace publisher trust.

Program Files, startup task checks, a panel-image hash, the pipe ACL and exact child
PID constrain the elevated host boundary. Preferences and imported files are still
untrusted input; they must not be allowed to forge runtime recovery ownership or
choose arbitrary elevated helper paths. A read-only fixture bypasses no production
authorization: it launches the panel without the elevated host.

Application rollback restores application state that GrandHonor owns. It cannot
undo firmware flashing, arbitrary driver installation or another application's
changes. Pending recovery is retained and reported instead of being called success.

## Windows application reputation

An unsigned release may trigger SmartScreen or be blocked by Smart App Control.
Check the source, artifact hash and signature status of the exact download. Building
locally is not a guarantee that Windows application-control policy will permit the
binary. Managed-device rules still apply.

Microsoft's current [Smart App Control FAQ](https://support.microsoft.com/en-gb/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions)
says recent Windows updates can allow re-enabling it without a clean installation.
Availability depends on the device and Windows configuration; the old blanket claim
that reinstallation is always required is no longer appropriate. Disabling protection
is not a prerequisite built into GrandHonor's installation procedure. A properly
signed release needs a real trusted certificate and verification of final artifacts.
