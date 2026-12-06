# Security

GrandHonor runs with administrator rights because it changes firmware settings, so its safety matters. This page explains what it does to stay safe and how to report a problem privately.

## Reporting a vulnerability

Please **do not open a public issue** for a security problem. Use [Report a vulnerability](https://github.com/TheToxicFactory/GrandHonor/security/advisories/new) on the Security tab of this repository instead. Describe what you found, how to reproduce it and the GrandHonor version (System tab). You will get an answer as soon as possible; fixes are released as a new version.

## Supported versions

Only the latest release receives fixes. Check for it in **System → Check for GrandHonor updates**, then choose **Install version**. [Latest release](https://github.com/TheToxicFactory/GrandHonor/releases/latest)

## How GrandHonor protects you

- **No telemetry.** The optional hourly GrandHonor update check requests public release metadata from GitHub. A driver check sends HONOR your laptop's model and the versions of its drivers, BIOS and Windows. The separate internet check sends one HTTPS request to Microsoft.
- **Fixed destinations.** Driver checks talk only to HONOR's servers. Updates come from this repository's GitHub releases. Connections use HTTPS and ignore system proxies. Downloads follow at most five checked redirects. The internet check uses one fixed address and follows no redirects.
- **Verified downloads.** A driver must match the SHA-256 published by HONOR and carry a valid signature; packages without a published hash (BIOS from the support site among them) are accepted only when they contain exactly one installer signed by HONOR; the other files in such a package are not checked one by one. A GrandHonor update must match the SHA-256 that GitHub publishes for the release file.
- **Recoverable updates.** A verified installation backup is prepared before handoff. A failed launch triggers restoration of the saved application files, uninstall registration and shortcuts. Restoration itself can fail; errors and recovery data are retained. This does not roll back a BIOS or vendor driver installation.
- **Protected install folder.** GrandHonor starts with Windows only from `C:\Program Files\GrandHonor`, which only administrators can change, and the background program checks the panel's fingerprint before starting it. The panel itself runs without administrator rights and talks to the background program over a private channel that only your account can open.
- **Your settings stay yours.** Settings are stored for your Windows account only and are never uploaded.

## Limits and failure behavior

The host runs elevated; the panel runs with normal user rights. The pipe accepts only
the exact launched process ID, rejects remote clients, and restricts access to the
current user, administrators and SYSTEM. Requests and replies have bounded UTF-8
frames. A modifying request must match both the current menu generation and state
revision. The packaged host holds and checks the panel image used for that build.
A raw developer build without an embedded panel hash is not an equivalent release.

Temporary resource changes save their identified baseline and ownership before the
write. Failed restoration remains pending; disconnected resources are not replaced
with an arbitrary current device. Recovery records are not imported as user preferences.
Installer process trees and update staging have explicit owners: a timeout is not
permission to delete working files or terminate a firmware updater.

Hashes supplied by a download service establish consistency with that service;
they do not independently authenticate the project author. For a package without
an HONOR hash, a signed installer does not authenticate every sibling archive file.
No source review or CI result is a blanket guarantee against all filesystem races
or hardware failures. The [targeted review](docs/trust-review.md) lists controls,
negative tests and the remaining Windows acceptance scope.

Release signing is optional infrastructure and needs a real provisioned certificate.
Final artifact metadata must state whether signatures were actually created and
verified. See the [release procedure](docs/release.md); unsigned output must never be
presented as signed. Dependency maintenance advisories are tracked separately from
known vulnerable-version matches with dated, exact exceptions.

System reports are local files and may include hardware identities, process names,
paths and log details. Review/redact them before attaching them to a public issue.
Network/proxy behavior and model-specific limitations are recorded in
[Compatibility and trust boundaries](docs/compatibility.md).
