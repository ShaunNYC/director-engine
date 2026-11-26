# Contributing to Director

Thank you for looking at Director. This file says how to build it, which
checks a change must pass, and which design rules a change must keep.
Everything here applies to human and AI contributors alike.

## Build

See the README for prerequisites. In short, on Linux x86_64:

```
./scripts/setup.sh                 # Rust 1.99.1, lavapipe, release build, smoke render
export PATH=$HOME/.rust/bin:$PATH
cargo build --release
./target/release/director doctor   # environment check
```

On a small machine, `CARGO_BUILD_JOBS=2` keeps link memory down.

## Checks to run before a pull request

Run all of these from the repository root with the release binary built.
Report the numbers (passed / failed / skipped) in the pull request.

| Check | Command | Notes |
|---|---|---|
| Unit and integration tests | `cargo test --release --no-fail-fast` | Includes the drift check of the vendored `bevy_pbr` fork. Needs `./scripts/fetch-models.sh` first: without the sample models the 28 tests that load a glTF model fail. |
| Scene schema | `python3 scripts/check-scene-schema.py` | Every shipped scene validates against `director schema`. |
| MCP server | `python3 scripts/mcp-smoke.py` | End-to-end stdio session; needs `ffmpeg` / `ffprobe`. |
| Sample models | `python3 scripts/check-models.py` | Needs `./scripts/fetch-models.sh` first. |
| Mechanism registry | `DIRECTOR_BIN=./target/release/director python3 scripts/check-mechanisms.py` | Renders every registry example and compares pinned hashes. The default binary of this script is the debug build. |
| Determinism (optional) | `./scripts/check-determinism.sh` | Renders twice and compares every frame hash. |

Pinned frame hashes are host-specific: they were recorded with lavapipe
(Mesa 25.2.8, software Vulkan) on Linux x86_64. On another driver or GPU,
pinned-hash comparisons are expected to fail even when nothing is wrong;
`check-mechanisms.py` and `check-models.py` report that case separately.
Say in the pull request which host the checks ran on. Some mechanism
checks need a display (`director run` windowed mode, run under `xvfb`);
without one they are reported as skipped or failed for that reason.
See `docs/determinism.md` for what is guaranteed where.

## The identity rule

Existing scenes stay byte-identical. A change that adds a feature must
not change a single pixel of any scene that does not use the feature.
Every new key is off by default, and a scene without the key must render
exactly as before. Verify it: render the affected scenes (or all of
`scenes/`) with the old and the new binary and compare the frame hashes,
for example with `director diff` or `scripts/check-determinism.sh
--compare-only`. If a change must alter existing output (a bug fix that
changes pixels), say so explicitly in the pull request, list the scenes
and re-pin their hashes in `mechanisms.toml` in the same change.

## Design rules

- **AI-native first.** The first user is an AI agent. Every capability is
  reachable from a TOML scene, the CLI and the MCP server, and is
  documented in `docs/agent-guide.md`, `docs/mechanisms.md` and the
  registry (`mechanisms.toml`). Error messages name the key, the value
  and the fix.
- **Deterministic.** Every frame is a pure function of the scene and the
  frame index: no wall clock, no unseeded randomness, no history that a
  `--frame-range` shard or a `--stride` preview would not see. Temporal
  effects that cannot meet this are refused, not added.
- **Generic knobs, not presets.** Expose the underlying parameter (an
  intensity, a curve, a pattern) rather than a named look. Presets may
  exist only as shorthands for knob values.
- **No silent no-ops.** A key that would have no effect in its context is
  a hard error that says why, never ignored.
- **The engine ships no assets.** No models, textures or fonts are
  committed beyond small generated test files. Sample models are fetched
  by `scripts/fetch-models.sh` with pinned hashes and must be licence
  checked (see `ATTRIBUTION.md`).
- **Registry and docs move with the code.** A new mechanism gets a
  `mechanisms.toml` entry with an example scene and a verification mode,
  and a section in `docs/mechanisms.md`.
- **Do not edit `vendor/bevy_pbr/` by hand** without updating the patch:
  see `vendor/bevy_pbr/FORK.md`.

## Commits and pull requests

- One topic per pull request; describe what changed, why, and how it was
  verified (which commands, which host, which numbers).
- Keep commit messages factual. English only.
- By contributing you agree that your contribution is licensed under the
  project's licence, MIT OR Apache-2.0, without additional terms.

## Reporting security issues

Do not open a public issue for a vulnerability. See `SECURITY.md`.
