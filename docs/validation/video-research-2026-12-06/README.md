# Video probe evidence — 2026-12-06

This is a **Linux CPU architecture/API smoke**, using the real, hash-verified Remaster
student model. It is not a browser, Windows driver, Intel NPU/GPU, restoration-quality,
1080p/4K-throughput or battery benchmark. Model/runtime/input binaries are not stored here.

- `model-provenance.json`: exact author revision, source URL, byte count and downloaded
  SHA256 matched to HF LFS metadata; license card checked at that revision.
- `preparation.json`: native OpenVINO ONNX→IR without additional weight compression,
  operators and deterministic synthetic RGB gradient/checkerboard input64×64, NCHWfp16.
  The tracked preparation script reproduces the same IR/input byte hashes used below.
- `remaster-cpu.json`: actual read/query/compile/inference on explicit CPU, output shape
  and finite values, CPU numerical comparison, five model-only latency samples.
- `remaster-npu.json`, `remaster-gpu.json`: actual explicit requests return `blocked`
  at device selection because only CPU is available; no fallback or latency result.

`model_execution_verified` means this exact graph executed on the named device for
the prepared tensor. A CPU/CPU comparison is a reproducibility check, not an independent
GPU/NPU correctness result. Latency on a repeated64×64 synthetic tensor says nothing
about full-resolution video performance. No compression-quality claim follows from it.

Raw JSON retains historical absolute scratch paths. Content hashes and source revision
identify the inputs independently of those paths. Reproduction commands are in
[`tools/video/README.md`](../../../tools/video/README.md).
