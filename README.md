# Director: designed by AI, for AI

**Director is a free, open-source 3D render engine built for AI agents.**
It is headless: no GUI, no editor, no viewport. An agent writes a scene as
plain text, renders it, looks at the frames, and tries again. It renders
images, video and (early) games.

Website: [director.doonutsaur.com](https://director.doonutsaur.com)

![A giant walks through swords and candle-lit rocks, rendered by Director](renders/showcase/vigil.jpg)

## Why Director

1. **Designed for AI.** Every knob is text: a TOML scene, a JSON Schema of
   834 keys (`director schema`) and a registry of 226 mechanisms
   ([mechanisms.toml](mechanisms.toml)). Nothing is hidden behind a panel.
2. **Headless by design.** No GUI, no editor, no viewport. An agent does
   not need a window, so Director does not have one.
3. **No skills needed.** No plugin, no prompt pack. Give it to your agent:
   `director schema` explains every key, and every error names its own fix.
4. **Fast.** Rust and [Bevy](https://bevy.org) 0.20 on the GPU (Metal,
   Vulkan). Six seconds of 1080p with 63 lights and volumetric fog render
   in 13 seconds on an Apple laptop.
5. **Images, video, games.** Stills, frame sequences and MP4 today. An
   early game mode adds physics, input and a game loop.
6. **Same scene, same bytes.** Every frame is a pure function of the scene
   and the frame index. Change one knob and the diff shows exactly that
   knob, so an agent can learn from its own renders.
7. **Works with your agent.** Any agent that can run a shell command or
   speak MCP: Claude Code, Codex, Cursor, Gemini CLI and more.

### Why not three.js or Blender?

They are built for people. A CLI or an MCP server on top only lets an
agent operate a tool made for human hands. Director was built for agents
from day one, so they can read it, drive it and check it without a human
in the loop.

| | | |
|---|---|---|
| ![Volumetric light](renders/showcase/lowangle.jpg) | ![Moonlight](renders/showcase/moonrain.jpg) | ![Toon](renders/showcase/toon.jpg) |
| volumetric light | pbr | toon |
| ![Halftone](renders/showcase/halftone.jpg) | ![Depth of field](renders/showcase/dof.jpg) | ![Candles](renders/showcase/vigil.jpg) |
| halftone | depth of field | 63 candle lights |

Keywords: AI-native render engine, AI 3D engine, headless 3D rendering,
AI video generation, procedural video, text-to-scene, MCP server for 3D,
agent tools, deterministic rendering, Rust, Bevy, WebGPU.

## How it works

A scene is a TOML file (entities, lights, camera tracks, cuts, materials,
post effects); the engine renders it to a PNG frame sequence and encodes
the frames into video. The same scene renders the same bytes on every run
on the same machine and driver. An agent drives it through a CLI or an
MCP server (stdio), and can validate, render, look at, measure and compare
frames before it commits to a full render.

## What it is and what it is not

- **AI-native.** The first user is an AI agent. Every capability is
  reachable from TOML, the CLI and MCP, described by a JSON Schema
  (`director schema`) and a machine-readable registry of mechanisms
  (`mechanisms.toml`). Unknown or ineffective keys are hard errors that
  name the fix, never silent no-ops.
- **Deterministic.** Byte-identical frames run to run on one machine and
  driver; bit-identical simulation traces across machines. Across
  different drivers or GPUs, frames are compared perceptually. The exact
  guarantee per backend is in [docs/determinism.md](docs/determinism.md).
- **Generic knobs, not presets.** Lights, materials, patterns, particles,
  fog, grading and post effects expose their parameters. Looks come from
  pluggable style packs (PBR, toon, flat, wire), not from canned scenes.
- **Video first.** The output is frames plus a manifest, then a video
  (`director finish`, ffmpeg). Windowed real-time play (`director run`)
  and a WebAssembly preview exist but are secondary.
- **Ships no assets.** No models, textures or fonts beyond a few
  generated test images and tones. Scenes build from primitives, or load
  glTF files you provide; sample models are fetched by a script.
- **Not a text or titling tool.** Apart from the simple `[hud]` widgets
  of game mode, titles and captions are expected to be composited
  outside the engine.
- **Not an editor, not a game engine, not a general Bevy app.** There is
  no GUI.

## Status

Experimental, version 0.1.0, no releases. Developed and tested mainly on
Linux x86_64 with lavapipe (Mesa's software Vulkan driver, no GPU); one
recorded run on macOS / Apple silicon (Metal) passed the determinism
checks; Windows and Linux real-GPU runs have not been recorded (see
[docs/real-gpu-test.md](docs/real-gpu-test.md)). The scene grammar is
large and still changing; existing scenes are kept byte-identical across
changes (see [CONTRIBUTING.md](CONTRIBUTING.md)). Expect rough edges.

## Prerequisites (Linux)

- **Linux x86_64.** `scripts/setup.sh` targets Ubuntu 24.04. On macOS
  or Windows, see [docs/real-gpu-test.md](docs/real-gpu-test.md).
- **Rust 1.99.1.** This is the version the project is built and tested
  with; Bevy 0.20 alone needs at least 1.97.1, newer than many
  distributions ship. `scripts/setup.sh` installs 1.99.1 into
  `~/.rust` from the official tarball; with rustup:
  `rustup toolchain install 1.99.1`.
- **A Vulkan driver.** No GPU is needed: lavapipe works
  (`mesa-vulkan-drivers`, Mesa 25.2.8 is the version the pinned hashes
  were recorded with; `setup.sh` installs it). A real GPU driver works
  too, but its frame hashes differ from the pinned lavapipe ones.
- **System packages** for the build: a C compiler, `pkg-config`,
  ALSA headers; at run time `libvulkan1`, and `ffmpeg` / `ffprobe` for
  video. On Ubuntu:
  `sudo apt-get install build-essential pkg-config libasound2-dev libvulkan1 mesa-vulkan-drivers ffmpeg curl`
- About 3 GB of free disk for the release build (plus the Cargo
  registry), and Python 3 for the check scripts.
- Optional: `xvfb` and `libxkbcommon-x11-0` for the windowed game mode
  (`director run`) and the checks that use it; `director doctor` reports
  them as WARN when missing, which does not affect rendering or its exit
  code.

## Quickstart

```sh
git clone https://github.com/ShaunNYC/director-engine.git director
cd director
./scripts/setup.sh                 # Rust 1.99.1 + lavapipe + release build + smoke render
export PATH=$HOME/.rust/bin:$PATH
./target/release/director doctor   # toolchain, driver, build, 1-frame render

# Render 24 frames of a scene and print the per-frame raw-pixel SHA-256
./target/release/director render scenes/orbit.toml --frames 24 --out renders/orbit --hash

# Determinism: render again and compare (exit 0, mean abs diff 0.0000 on every frame)
./target/release/director render scenes/orbit.toml --frames 24 --out renders/orbit-b
./target/release/director diff renders/orbit renders/orbit-b --out renders/orbit-diff.png

# Encode the frames into an MP4 (needs ffmpeg)
./target/release/director finish renders/orbit renders/orbit.mp4
```

The first build compiles Bevy and takes a while (30 minutes with
`CARGO_BUILD_JOBS=2` on a 4-core machine). `setup.sh` is idempotent and
needs `sudo` only to install the Mesa package. Its last step renders 6
frames and compares frame 0 with a hash pinned on the reference host; on
any other CPU or driver that step prints `setup: FAIL — frame 0 raw hash
... != pinned ...` and exits 1 although the build and the render
succeeded (see "Known limits"). The two renders above compare equal on
any host.

### Talk to the MCP server

`director mcp` serves 17 tools over stdio (newline-delimited JSON-RPC).
Point an MCP client at the command `./target/release/director mcp`
(run from the repository root), or try one call by hand:

```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"shell","version":"0"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_styles","arguments":{}}}' \
  | ./target/release/director mcp
```

The last line of output is the `list_styles` result. `scripts/mcp-smoke.py`
exercises every tool end to end.

### Sample models

```sh
./scripts/fetch-models.sh          # Khronos glTF sample models, pinned SHA-256, into assets/models/
./target/release/director render scenes/gltf/gltf-fox.toml --frames 12 --out renders/fox
```

Models are never committed and never downloaded at render time. Their
licences are listed in [ATTRIBUTION.md](ATTRIBUTION.md) and
[docs/models.md](docs/models.md).

## Documentation

- [docs/agent-guide.md](docs/agent-guide.md): the authoring loop (write
  TOML, validate, preview, diff, finish) with a worked example, for
  agents and humans. Start here.
- [docs/mechanisms.md](docs/mechanisms.md): every mechanism, its keys,
  limits and verification. Its machine-readable twin is
  [mechanisms.toml](mechanisms.toml), served by MCP `list_mechanisms` /
  `describe_mechanism`.
- `director schema [--table <name>]`: JSON Schema of the scene grammar
  (MCP `get_scene_schema`).
- [docs/determinism.md](docs/determinism.md): what is identical where.
- [docs/models.md](docs/models.md): sample models and the model gate.
- [docs/real-gpu-test.md](docs/real-gpu-test.md),
  [docs/reference-host.md](docs/reference-host.md): other hosts.
- [docs/acceptance/phase2-reference-gap.md](docs/acceptance/phase2-reference-gap.md):
  a study of how close the engine gets to a reference film, with the
  gaps it found.
- `scenes/`: about 370 example scenes; most are registry examples.

## Useful commands

- `director render <scene> --preview` (or `--stride N`): every Nth frame;
  saved frames keep their numbers and equal the full render's frames
  (see the agent guide for the exceptions).
- `director diff A B`: per-frame mean abs diff table and a contact sheet.
- `director verify A B`: perceptual verdict (SSIM) for cross-host
  comparisons.
- `director sheet <dir>`, `director probe <scene> --frames 0,24`: look at
  and measure frames (MCP `get_frames`, `probe_scene`).
- `director render <scene> --passes depth,normal,object_id`: auxiliary
  passes next to the colour frames.
- `director verify-manifest <dir>`: check a render against its
  `manifest.json`.
- `director doctor --fix`: repair the environment.

## Known limits

- **Pinned hashes are host-specific.** The hashes in `mechanisms.toml`,
  `scripts/setup.sh` and the check scripts were recorded with lavapipe
  (Mesa 25.2.8) on one class of x86_64 host. lavapipe compiles shaders
  with LLVM for the host CPU, so even another x86_64 CPU model can give
  different hashes; a GPU driver always does. On such a host the
  pinned-hash checks fail while determinism (run twice, compare) still
  holds. Use `director verify` to compare across hosts.
- **Rare run-to-run flicker on lavapipe.** A few pixels can differ by one
  code value in one frame in a minority of runs (traced to instance
  order under lavapipe's threads; docs/determinism.md §3b). Use
  `scripts/check-determinism.sh --tolerance 0.01` for long sequences.
- **Preview frames and motion blur / film grain.** Strided previews of
  scenes with motion blur are not byte-identical to the full render; see
  the agent guide and the acceptance study.
- **Scenes are not sandboxed.** A scene can read files outside the
  project through include, image, model and audio paths. Do not render
  untrusted scenes outside an isolated environment; see
  [SECURITY.md](SECURITY.md).
- `--pre-roll` is clamped to at least 4 warm-up frames; a render that
  saves no frame within 60 s exits with code 2.

## Showcase

![Same scene, three styles: PBR, toon, flat](renders/comparison-3way.png)

*The same orbit scene, frame 12: PBR, toon, flat. One style line changed.*

![Village at sunset, toon style](renders/film/film-still.png)

*Frame 90 of a 30 s short film rendered with Director
(`renders/film/director-30s.mp4`, 720 frames at 24 fps, 4 shots, 4
styles).*

## Contributing, security, licence

- How to build, test and propose changes: [CONTRIBUTING.md](CONTRIBUTING.md).
- How to report a vulnerability, and what a scene can do:
  [SECURITY.md](SECURITY.md).
- Licensed under either of [MIT](LICENSE-MIT) or
  [Apache-2.0](LICENSE-APACHE) at your option. Third-party material is
  listed in [ATTRIBUTION.md](ATTRIBUTION.md); `vendor/bevy_pbr/` is a
  patched copy of Bevy's `bevy_pbr` under Bevy's licences.
