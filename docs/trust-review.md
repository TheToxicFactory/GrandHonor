# Targeted trust-boundary review

Review scope: stabilization of the 2.8.2 source baseline, `0ff0d429927313a1283fc261f329621db7d90884`.
This is a source review plus the specifically recorded negative tests, not a claim
of exhaustive penetration testing or security certification.

| Boundary | Preserved or added control | Evidence / remaining check |
|---|---|---|
| Download redirects | HTTPS, exact GitHub hosts / HONOR domain boundary, no credentials or nondefault port | `url_guard` negative tests; a permitted origin is still a trusted publisher dependency |
| ZIP input | EOCD/ZIP64 bounds, disk/count limits, sizes, path checks and CRC | Short/truncated/overflow/traversal tests; Windows import path included in acceptance |
| Panel image | SHA-256 of exact packaged image; read lock through launch | Release pipeline must hash after signing; substituted binary must be refused |
| Pipe client | Current-user/admin/SYSTEM ACL, local-only, first pipe instance, exact launched PID | Windows tests accept intended child and reject a different process |
| IPC framing | 4 KiB request / 4 MiB response limit; complete UTF-8 newline frame | Fragmented UTF-8, partial input and oversize tests |
| Action identity | Generation + revision required; semantic key for pending/rendered intent | Stale/missing revision and key-renumbering tests; live UI regression |
| Imported preferences | Valid JSON/names/value types and runtime-state exclusion | Import tests; persistence failure must not report successful import |
| Privileged filesystem | Protected staging, reparse-point checks and atomic writes | Existing filesystem tests plus targeted Windows junction/file replacement acceptance |
| Driver installer | Job Object tracks descendants; no forced kill on timeout/exit | Safe bootstrapper-child test retains payload and ownership through timeout |
| Updater handoff | Protected known paths, shared live leases and explicit claim markers | Locked/active/claimed staging tests; unclaimed handoff is intentionally retained |
| Rollback registration | Bounded validated metadata before file restore | Version/metadata negative tests; real A/B/repair/uninstall still required |
| Startup task | Protected install root and ACL/ownership validation | Generic unit checks; actual task/Explorer/single-instance acceptance is separate |

No new elevation bypass is asserted from a hypothetical race alone. Reparse-point
and TOCTOU defenses need real Windows adversarial filesystem cases to establish
their limits. In particular, a user-writable preferences directory is not an authority
for arbitrary paths, resource IDs or executable content; each privileged consumer
must validate its own fields even when a shared writer rejects links.

The source review keeps the existing download signatures/digests, restrictions on
helper paths, installer downgrade protection and panel PID check. Optional signing
adds publisher verification only when the actual certificate is available. Package
maintenance advisories are tracked separately from vulnerable-version matches.

Record exact completed Windows runs and residual gaps in the
[stabilization tracker](stabilization.ru.md) and [acceptance record](../tools/qa/acceptance.template.json).
