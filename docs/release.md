# Release procedure

[Development](development.md) · [Testing and acceptance](testing.md) · [Security](../SECURITY.md)

## Produce one payload

Run the release orchestrator on a clean Windows x64 checkout:

```powershell
./tools/release/build-release.ps1
```

It prepares the panel, records its final hash in the host, builds one payload, packs
the ZIP, builds Setup from the same directory, and finalizes release metadata.
`installer/build.ps1 -PayloadDirectory dist/GrandHonor` reuses a prepared payload;
its validation prevents an accidental mixture of binaries from different builds.
Do not rebuild one executable after creating the payload manifest. The payload
builder scopes Cargo commands to the repository root and restores the caller's
working directory, including on failure. This preserves the checked-in static CRT
configuration and directory-based toolchain selection; the Windows workflow also
invokes the build from RUNNER_TEMP. See the primary [Cargo configuration](https://doc.rust-lang.org/cargo/reference/config.html#hierarchical-structure)
and [rustup override](https://rust-lang.github.io/rustup/overrides.html) rules.

| Artifact | Purpose |
|---|---|
| `dist/GrandHonor/` | Common verified payload for ZIP and Setup |
| `GrandHonor-win-x64.zip` | Portable distribution |
| `GrandHonor-Setup-x64.exe` | Installed distribution |
| `SHA256SUMS.txt` | Digests of final downloadable artifacts |
| `release-provenance.json` | Commit/toolchain/version/architecture and artifact identity |
| `GrandHonor-sbom.cdx.json` | CycloneDX component inventory |
| Payload `SBOM.cdx.json`, `LICENSES.json`, `LICENSES/` | Dependency inventory and license texts shipped with the application |

The manifest is evidence of exactly which inputs were packaged. It does not promise
that two independent compiler machines produce byte-identical executables. ZIP and
Setup must carry identical common payload files; finalization verifies metadata
before publishing. The experimental video crate is not an optional hidden executable
in the product bundle.

## Dependencies and signing

```powershell
python tools/release/audit.py --output obj/release/audit
```

The audit policy distinguishes known vulnerabilities from maintenance advisories.
Any accepted maintenance exception must name the exact advisory/package, its reason,
owner and expiry. It must not suppress a new vulnerability. Review the Windows target
dependency closure separately from unrelated packages merely present in the workspace
lockfile. A generated SBOM is an inventory, not a security clearance.

Optional signing uses a certificate already provisioned in the runner's
`CurrentUser/My` certificate store:

```powershell
$env:GRANDHONOR_SIGN_CERT_SHA1 = '<certificate thumbprint>'
$env:GRANDHONOR_SIGN_TIMESTAMP_URL = '<HTTPS timestamp service>'
# Optional if SignTool is not found automatically:
$env:GRANDHONOR_SIGNTOOL_PATH = '<Windows SDK path to signtool.exe>'
./tools/release/build-release.ps1
```

The panel is signed before hashing; the host is signed after embedding that hash;
Setup is signed last. A configured signing operation must fail if signing or signature
verification fails. Without a configured certificate the result is explicitly
unsigned. Never label an unsigned artifact as signed, and never put private keys in
the repository. Timestamping and issuer trust require the actual release credential
and service; the stabilization work does not supply them.

## Required acceptance before publishing

1. The tag, workspace version, PE metadata and installer version agree.
2. The required Windows build/test and packaging gates are green for the exact commit.
3. Audit and license generation complete, with exceptions reviewed and still valid.
4. The Windows installation matrix is recorded: install, update, rollback, repair and
   uninstall; cancellation and an interrupted update retain recoverability.
5. The physical-device matrix covers the supported model's power, charge, HDR and
   sleep/wake transitions. Any unverified behavior is explicitly disclosed.
6. Final digests and provenance describe the downloadable files, including signing
   changes. A rerun may not silently overwrite an existing version with different bytes.

The CI release job and draft PR are separate from physical acceptance. Green CI does
not approve a firmware claim, a certificate or a release. Keep a stabilization PR
as a draft while material acceptance remains unresolved. Use the actual workflow
run and commit IDs in the release record rather than copying an earlier green result.

## Recovery and support

Keep the previous supported package and its metadata available. Application rollback
restores saved binaries, versioned shortcuts and uninstall registration; it does not
undo a BIOS update or a separately installed driver. Protected staging and process
leases prevent active operations from losing their files. Unclaimed/legacy staging
may remain for manual investigation instead of unsafe age-based deletion.

When a user reports failure, ask for the operation, application version, Windows
build and redacted relevant log. Device reports can include process names, paths,
hardware identities and event details; the user should review them before sharing.
Security problems belong in the repository's private advisory flow.

## 2.8.3 checkpoint and release record

- Source under review: `aa6d15e140fa4a1c3aac058abe650ee161c9ad3c`; Windows CI [47653674186](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47653674186) passed all required jobs and finalized unsigned candidate artifacts.
- Read [the version-specific notes](releases/v2.8.3.md), [continuity log](CONTINUITY.ru.md), and [roadmap](ROADMAP.ru.md) before tagging or publishing.
- Firmware/HDR/NFC/PL1-PL2/VSR physical acceptance remains incomplete. Any 2.8.3 publication must clearly state this; do not imply feature completion.
- Releasing requires a real `v2.8.3` Git tag **on the merged, validated commit** and its `release` Actions job to complete. GitHub Actions cannot publish assets merely because a PR workflow succeeded. If a tag-triggered build differs from the earlier candidate, record its new hashes and pass/fail independently.
- Never re-use the hash of an older candidate when a new commit is tagged. Never say GitHub Release is published until `GET /releases/tags/v2.8.3` confirms the asset names and checksums.


## One-shot 2.8.3 prerelease promotion

The `publish-v2-8-3` job in `.github/workflows/build.yml` is deliberately gated on a **push to main** whose head commit message contains `[release-v2.8.3]`. It runs only after Windows, dependency audit and finalization succeed in that **same** workflow run; downloads its exact finalized artifacts, checks all SHA256SUMS, verifies version 2.8.3, creates `v2.8.3` at that commit and publishes a **prerelease** with hardware limitations. The job fails rather than overwriting an existing release. This is intentionally a prerelease because physical HONOR acceptance/signing is incomplete. Do not equate this with a stable supported hardware release. After promotion, verify the release page, tag target and six assets; the existing tag-only `release` job is separate and not needed for this main-branch one-shot operation.
