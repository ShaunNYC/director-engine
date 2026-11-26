# Reference host for pinned hashes

Decision recorded 2026-11-21.

Pinned frame hashes in `mechanisms.toml`, `scripts/setup.sh` and the
docs are host-bound: lavapipe compiles shaders with LLVM for the host
CPU, so the same binary renders different raw pixels on different CPU
models (see the registry header). One host is therefore the reference.

**Reference host:** AMD EPYC 9D25, Mesa 25.2.8 (lavapipe,
`mesa-vulkan-drivers` 25.2.8, any Ubuntu 24.04 revision), Rust 1.99.1,
release binary, 640x360 unless an entry says otherwise.

What this means in practice:

- A pinned-hash check (`scripts/check-mechanisms.py`, `setup.sh` step 5)
  is a PASS or FAIL only on the reference host. On any other CPU,
  `check-mechanisms.py` reports `ENV-MISMATCH` for manifest-backed pins
  and the remaining pinned comparisons fail. Those are host differences,
  not regressions. `setup.sh` prints a warning instead of failing when
  the smoke-render hash differs on a CPU other than the reference one. On a host whose driver is not lavapipe at all (for
  example Metal on a Mac), the gate does not compare pixel pins: it
  renders each pinned entry twice, requires identical results, still
  compares physics trace pins exactly, and reports `ENV-MISMATCH`
  (exit 2). See [determinism.md](determinism.md) for the guarantee per
  backend.
- Determinism (render twice, byte-identical) holds on every host and is
  checked everywhere: `scripts/check-determinism.sh` and every
  `verify = "render-twice"` registry entry.
- Re-pin only on the reference host. A change that moves a pin must
  name the new hash measured there.
- Cloud containers do not all get the same CPU. Before running the
  pinned gate, check `grep -m1 "model name" /proc/cpuinfo`. If it is
  not the reference CPU, run the determinism and render-twice checks
  and leave pinned-hash comparisons to a reference-host run.

This stays the reference until a real-GPU reference exists (see
`docs/real-gpu-test.md`).
