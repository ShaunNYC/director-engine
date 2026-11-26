# Real-GPU test procedure (loop 4, first run WP5)

This document is the exact procedure for a run on real hardware — a
Mac, a Windows PC, or a Linux machine with a real NVIDIA / AMD / Intel
GPU. **Status (2026-11-21):** the macOS arm has been run on Apple
silicon (Apple M6, Metal) and passes; the results are under
"Recorded runs" below. The Windows arm is still code-reviewed only,
and no Linux real-GPU run exists yet. The determinism guarantee per
backend is in [determinism.md](determinism.md).

## What you need

- The repo on the machine (`git clone` from GitHub). No lavapipe install is needed on a real-GPU
  machine: `scripts/setup.sh` installs it as a fallback, but on a
  machine with a real GPU driver you can skip that step and just
  build.
- Rust 1.99.1 (`cargo` / `rustc` on PATH). `doctor` checks for exactly
  `cargo 1.99.1`. On macOS / Windows use rustup:
  `rustup toolchain install 1.99.1 && rustup override set 1.99.1`
  (`scripts/setup.sh` is Linux x86_64 only and refuses to run
  elsewhere). Linux needs a Vulkan driver installed (the vendor
  driver: NVIDIA / AMD / Intel). macOS needs nothing extra (wgpu uses
  Metal). Windows needs a GPU driver (wgpu uses DirectX 12).
- `ffmpeg` / `ffprobe` on PATH for `mcp-smoke.py` (macOS:
  `brew install ffmpeg`).
- The glTF sample models in `assets/models/` for the full mechanism
  gate (gitignored; Khronos glTF-Sample-Assets, see `ATTRIBUTION.md`).

## Steps (same on all three platforms)

```sh
cd director
export PATH="$HOME/.rust/bin:$PATH"   # only if Rust lives there
CARGO_BUILD_JOBS=2 cargo build --release
./target/release/director doctor
./target/release/director render scenes/orbit.toml --frames 6 --out renders/real-gpu-check --hash
./scripts/check-determinism.sh 6
python3 scripts/mcp-smoke.py
```

## Expected output

### `doctor`

Five lines: Rust toolchain, Vulkan driver, build, 1-frame render, xvfb.
All must PASS (or SKIP) and the exit code must be 0; the optional xvfb
line may also be WARN on Linux without xvfb. The xvfb line is
`SKIP  xvfb: Linux-only (...)` on macOS / Windows (windowed runs use
the native window system there).

Check 2, the driver line:

| Machine | Expected line |
|---|---|
| Linux, real GPU | `PASS  Vulkan driver (real GPU): /usr/share/vulkan/icd.d/<vendor>_icd.json (lavapipe also present as fallback)` — or without the fallback note if lavapipe is not installed |
| Linux, lavapipe only | `PASS  Vulkan driver (lavapipe): /usr/share/vulkan/icd.d/lvp_icd.json + /usr/lib/x86_64-linux-gnu/libvulkan_lvp.so present` |
| macOS | `PASS  Vulkan driver: Metal (macOS) — no Vulkan ICD needed` |
| Windows | `PASS  Vulkan driver: DirectX 12 (Windows) — no Vulkan ICD needed` |

All checks must PASS or SKIP (exit 0). If check 2 FAILs on Linux, the
machine has no usable Vulkan ICD at all — install the vendor driver
or lavapipe (`./scripts/setup.sh` installs lavapipe).

### `render` — hashes WILL differ from the lavapipe pin

Frame hashes are driver-dependent. The lavapipe-pinned orbit
frame-0 raw hash is `4c1a8334f28e6aed5bab6f848333dab4c562f182c3acb035931928b4bba6f515`
— **do not expect it on real hardware.** A different hash is
expected and is not a failure. What must hold instead:

1. The render exits 0 and writes 6 PNGs.
2. Frame 0 looks sane when viewed: dark background, blue cube on a
   grey disc (same composition as the lavapipe frame).
3. `check-determinism.sh 6` prints `DETERMINISM OK` — two runs on
   the SAME machine must agree with each other, even though they
   disagree with lavapipe.
4. `mcp-smoke.py` prints `MCP SMOKE OK`.

Record the new machine's orbit frame-0 raw hash as that machine's
own baseline (do not overwrite the lavapipe pin — the pin is the
CI/VM baseline, and this VM has no GPU).

## What to report back

- `doctor` output (all four lines) and exit code.
- Orbit frame-0 raw hash from `--hash`.
- `check-determinism.sh 6` result.
- `mcp-smoke.py` result.
- Whether frame 0 looks correct (attach or describe it).
- Any failure, with the exact stderr text.

## Known limitations of this procedure

- The preflight is a presence check only: it proves a usable ICD
  (or a native backend) exists, not that wgpu picks the real GPU.
  On a machine with both a real GPU and lavapipe installed, wgpu
  prefers the high-performance adapter (the real GPU) — verify by
  the frame hash differing from the lavapipe pin and by the frames
  rendering far faster than lavapipe (~0.56 s/frame at 640×360).
- `VK_ICD_FILENAMES` overrides the ICD scan (any non-empty value
  counts). Unset it for this test unless you are deliberately
  pointing at a driver.
- `DIRECTOR_VULKAN_ICD_DIRS` is a test-only override for the
  preflight simulation seam; it does not affect wgpu. Do not set
  it for a real-GPU test.

## Recorded runs

### macOS, Apple silicon (WP5, 2026-11-21)

Machine: Apple M6 (12-core GPU, Metal 4), macOS 27.0.1 (26A434),
aarch64. Binary: release, base commit `604073e`, built with rustc 1.99.1 and again with
rustc 1.100.0 (same hashes). Clean release build: 2 min 54 s.

`doctor` (after the WP5 fixes, rustc 1.99.1), exit 0:

```
PASS  Rust toolchain: cargo 1.99.1 (5f94df478 2026-08-27) (~/.cargo/bin/cargo)
PASS  Vulkan driver: Metal (macOS) — no Vulkan ICD needed
PASS  build: <repo>/target/release/director exists
PASS  1-frame render: <repo>/renders/doctor-check/frame_000000.png written
SKIP  xvfb: Linux-only (no X11 here; windowed runs use the native window system)
doctor: all checks passed
```

wgpu adapter (Bevy log): `name: "Apple M6", device_type: IntegratedGpu, backend: Metal`.

Hashes (raw-pixel SHA-256, frame 0) — this machine's baselines:

| Scene | Size | Frame-0 hash | Repeat run |
|---|---|---|---|
| `scenes/orbit.toml` (6 frames) | 640x360 | `6f2c81122162f8148847daadfd66616765043e6db5d0949fda8d2c809e381167` | identical, all 6 frames |
| `scenes/orbit.toml` (6 frames) | 1920x1080 | `b396c9156be41a11b796c04d43a40f4b800eb2087b31d01a7ced26de5ffd657a` | identical, all 6 frames |
| `scenes/film-shot1-forest.toml` (180 frames) | 640x360 | `fdbe26f091412a3697ad53cba3a7aeed521abc302ce94282155043be3b778cf1` | identical, 180/180 |
| `scenes/film-shot1-forest.toml` (180 frames) | 1920x1080 | `de56160a6cd7a4a42828af256e38542081fdb0568bb8e8d75786ec003182ec21` | identical, 180/180 |

The lavapipe orbit pin is `4c1a8334…`; the Metal hash differs, as
expected. Frame 0 looks correct: dark background, blue cube on a grey
disc (same composition as lavapipe).

Timings (wall clock, whole process including startup and the 10
pre-roll frames):

| Run | 640x360 | 1920x1080 |
|---|---|---|
| orbit, 6 frames | 0.43 s | 0.47 s |
| orbit, 120 frames | 2.61 s | 3.08 s |
| orbit, marginal cost per frame | ~19 ms | ~23 ms |
| film-shot1-forest, 180 frames | 4.03 s | 4.96 s |

For scale: lavapipe renders orbit at ~0.56 s/frame at 640x360, and
film shot 1 (180 frames) took 149–247 s on the VM. Metal is roughly
25–50x faster on these scenes.

Procedure results:

- `render scenes/orbit.toml --frames 6 --hash`: exit 0, 6 PNGs.
- `check-determinism.sh 6`: `DETERMINISM OK: 6 frames identical across two runs (in order)`.
- `mcp-smoke.py`: `MCP SMOKE OK: all checks passed` (after the two
  stale expectations below were fixed).
- `--frame-range 90 179` of film shot 1: all 90 frames byte-identical
  to the same frames of the full render.
- Physics trace pins (recorded on lavapipe / x86_64): `phys-overlap`,
  `phys-drop`, `phys-drop-run` reproduce **exactly** on Metal.
- `cargo test --release`: 250 passed, 0 failed.
- `check-mechanisms.py` (release binary): `177 passed, 17 skipped,
  92 env-mismatch, 0 failed`, exit 2. Every env-mismatch entry is a
  lavapipe pixel pin that was rendered twice on Metal with identical
  results (see determinism.md §3). Wall time 174 s.

What the run found and fixed (macOS arm was untested before this run):

1. `doctor` xvfb check FAILed on every Mac with an apt fix. Now a SKIP
   off Linux.
2. `doctor` toolchain FAIL pointed to `scripts/setup.sh`, and
   `doctor --fix` ran it — on a Mac that downloads an x86_64 Linux
   toolchain. The fix line is now the rustup command off Linux, and
   `--fix` does not run setup.sh off Linux. `setup.sh` itself refuses
   to run on anything but Linux x86_64.
3. `manifest.json` recorded `host_cpu: "unknown"` (no /proc on macOS)
   and `driver: "unknown (mesa-vulkan-drivers not installed)"`. Now
   `Apple M6` (sysctl) and `Metal (macOS)` / `DirectX 12 (Windows)`;
   `check-mechanisms.py` mirrors the same rule.
4. `check-mechanisms.py` compared lavapipe pixel pins on a Metal host
   and reported 85 "failures". Now pins are compared only on the pin
   driver; elsewhere the entry must render twice identically and is
   reported as ENV-MISMATCH (exit 2).
5. `check-mechanisms.py` crashed with a relative `DIRECTOR_BIN` (one
   check runs with `cwd=/tmp`); `BIN` is now absolute. The
   `gameplay-in-run render==run` check compared against the lavapipe
   pin; it now compares against this host's live `ui.hud-text` render.
6. `check-determinism.sh --compare-only` needed `sha256sum`, which
   macOS before 15 does not ship; it falls back to `shasum -a 256`.
7. `mcp-smoke.py` had two stale expectations (true on every host, not
   only macOS): `describe_scene` counts lacked `emitters`, and the
   manifest `scene_file` is canonical-absolute since loop 12.
