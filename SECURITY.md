# Security policy

## Reporting a vulnerability

Please do not open a public issue for a security problem. Report it
privately through GitHub's "Report a vulnerability" button on the
repository's Security tab (private vulnerability reporting). Include the
Director commit, the host, a minimal scene or MCP request that shows the
problem, and what you expected. You should get an answer within two
weeks. There are no releases yet; fixes land on the default branch.

## Threat model in one paragraph

Director is a local tool. It renders scenes from TOML files and serves
an MCP server over stdio to the process that started it. It opens no
network port and downloads nothing at render time (only
`scripts/setup.sh`, `scripts/fetch-models.sh` and
`scripts/setup-web.sh` download, with pinned versions and hashes). The
inputs that matter are scene files, shader patches inside them, and MCP
tool arguments, all of which may be written by an AI agent or come from
someone else. **Treat a scene file like a script you are about to run:
the engine does not sandbox it.** Run untrusted scenes as an
unprivileged user, in a container or VM, with only the files they need.

## What a scene or an MCP call can do today

This section describes the current behaviour as read in the source at
the time of writing (file references are to `src/`). It is a statement
of fact, not a guarantee; the gaps are listed so that users can decide
how to run the engine.

### Reading files

- **`[[include]]` paths** (`src/scene_file/include.rs`): joined onto the
  including file's directory and canonicalized; absolute paths and `..`
  are accepted, so a scene can make the engine parse any readable file
  as TOML. Include cycles are rejected. Parse errors can quote parts of
  the included file, so through an MCP client a scene can disclose
  fragments of TOML-like files outside the project.
- **Image paths** (material maps, cookies, sky and probe images;
  `src/texture.rs`, rebased for fragments in
  `src/scene_file/include.rs`): resolved relative to the scene file;
  `..` and absolute paths are not rejected. Images are decoded with the
  `image` crate and capped in size (for example `MAX_MAP_EDGE = 4096` in
  `src/texture.rs`).
- **Model paths** (`src/scene_file/gltf_model.rs`): must end in `.glb`
  and are joined onto `<asset root>/assets/`; `..` and absolute paths
  are not rejected. glTF files are parsed by the `gltf` crate through
  Bevy.
- **Audio files** (`[audio]` clips, `src/scene_file/audio.rs`, and
  `[output.video] audio`, `src/scene_file/output.rs`): the clip path is
  joined onto `assets/`, the video audio path onto the scene's
  directory, neither confined. The video audio file is passed to
  `ffmpeg` at finish time and muxed into the output video.
- **MCP `scene_path`** arguments (`src/mcp.rs`) name any file the
  process can read.

### Writing files

- **Render output** goes to the directory given by `--out` (CLI) or
  `out_dir` (MCP `render_scene`, `render_demo`, `probe_scene`,
  `check_determinism`). The MCP argument is not confined to
  `renders/`: an absolute path or `..` is accepted and the directory is
  created (`src/headless.rs`, `create_dir_all`). Files written there are
  frames, `manifest.json` and optional pass / trace files with fixed
  names. A scene file itself cannot choose the output directory.
- **MCP `finish_video`** writes the video to the `out` argument, any
  path (`src/mcp.rs`, `src/finish.rs`).
- **MCP `save_scene`** writes only `scenes/<name>.toml`: the name must
  match `[A-Za-z0-9_-]+`, the TOML must pass the full scene loader
  first, and an existing file is replaced only with `overwrite = true`
  (`src/mcp.rs`, `save_scene`).
- **Shader patches** write generated WGSL to
  `assets/shaders/generated/` under a content-hash file name
  (`src/shader_patch.rs`).
- **The probe bake cache** writes under `cache/` (see
  `docs/mechanisms.md`, light probes).

### Executing code

- **Shader patches** (`[shader-patch]`, `src/shader_patch.rs`) are WGSL
  snippets inserted into a fixed template that runs on the GPU. A
  snippet is limited to 4096 characters and 8 uniforms, may not contain
  `@`, `var<...>`, control flow, declarations, texture access or a list
  of banned identifiers (`check_banned`), and the wrapped snippet must
  validate with `naga` before it is used. It cannot run code on the CPU.
  Remaining risk: a valid but expensive expression, and bugs in the GPU
  driver's shader compiler.
- **External programs**: `ffmpeg` / `ffprobe` (finish) are started with
  an argument vector, not a shell (`src/finish.rs`). `director doctor
  --fix` runs `scripts/setup.sh` and `cargo build`; it is a CLI command,
  not an MCP tool.

### Resource use

Many inputs have hard caps, for example: MCP renders at most 600 frames
per call (`MAX_FRAMES`, `src/mcp.rs`), at most 16 returned frames and
2048 px images (`src/feedback.rs`), 4096 simulated particles per emitter
(`src/particle_sim.rs`), generated mesh vertex and triangle limits
(`src/geometry.rs`), 4 planar reflectors (`src/reflector.rs`), baked
probe voxel and view budgets (`src/scene_file/probes.rs`), and a 60 s
watchdog for a render that saves no frame. Gaps: the CLI frame count,
the scene `duration_frames` and `width` / `height` have no upper bound
found in the source, so a scene can ask for very large or very long
renders that fill memory or disk.

## Known gaps (open decisions for the maintainer)

1. Confine scene-relative paths (includes, images, models, audio) to the
   project or an explicit allow-list of roots, and reject `..` and
   absolute paths by default.
2. Confine MCP `out_dir` and `finish_video` `out` to `renders/` (or a
   configured root).
3. Upper bounds on frame size, frame count and total output bytes.
4. Avoid echoing contents of non-scene files in parse errors.

Until these land, run Director on untrusted scenes only inside an
isolated environment.
