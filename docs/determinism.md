# Determinism guarantee, per backend

Director's promise is "same input, same output". This page says exactly
which outputs are identical, under which conditions, on which backend,
and what evidence backs each claim. It replaces the informal reading of
"byte-identical frames on every run" in the README: that sentence holds
**on one machine with one driver**, not across machines.

## 1. The three tiers

| Tier | What | Guarantee | Scope |
|---|---|---|---|
| A | CPU-side state: timeline evaluation, physics state traces (`--trace`), `state-trace.json`, `input-log.json`, `events.json`, `audio-triggers.json` | **Bit-identical across runs, processes, hosts, OSes, CPU architectures and GPU backends** | Every supported platform |
| B | Frame pixels (raw-pixel SHA-256 from `--hash`) on the **same machine, same driver, same binary** | **Bit-identical across runs, processes, frame-range shards and resolutions** | Per backend: see the table in §2 |
| C | Frame pixels across **different** drivers, GPUs or host CPUs | **Not guaranteed.** Use perceptual verification (`director verify`: SSIM + mean abs diff, `trust.perceptual-verify`) | All backends |

Tier A comes from the engine design: frame N is a pure function of the
frame index (fixed timestep, no wall clock), Avian runs with
`enhanced-determinism` (libm + parry's deterministic path), the
solver is single-threaded, and the IK trig goes through `libm`. Tier B
is a property of the driver: the engine feeds the GPU identical work,
and a driver that rasterizes the same work the same way gives the same
bytes. Tier C fails by design: different drivers round differently
(1-LSB differences on a few percent of pixels are typical).

## 2. Backend table

| Backend | Platform | Tier B status | Evidence |
|---|---|---|---|
| Vulkan, lavapipe (Mesa 25.2.8, software) | Linux x86_64 | **Holds**, with a rare known exception: a few pixels ±1 LSB in one frame in a minority of runs (1 of 180 frames in 1 of 4 runs; acceptance shot 1: 3 of 28 runs), traced to Bevy's atomic instance order under lavapipe threads (§3b). Use `check-determinism.sh --tolerance 0.01` for long sequences. Pixels are also **host-CPU-bound** (LLVM JIT codegen): AMD EPYC and Intel Xeon render different hashes from the same binary. | §3b below; `docs/reference-host.md`; all registry pins |
| Metal | macOS, Apple silicon (tested on Apple M6, macOS 27.0.1) | **Holds, no exception seen.** 0 differing frames in every repeat: orbit 6 + 120 frames at 640x360 and 1920x1080; `film-shot1-forest` 180 frames ×2 at 640x360 and at 1920x1080; frame-range shard 90..179 equal to the full render (90/90); all 92 pixel-pinned registry entries rendered twice and identical. | `docs/real-gpu-test.md` §"Recorded runs" (WP5, 2026-11-21) |
| Vulkan, real GPU driver (NVIDIA / AMD / Intel) | Linux | **Not tested yet.** Expected to hold like Metal; no run exists. | — |
| DirectX 12 | Windows | **Not tested yet.** The preflight arm is code-reviewed only. | — |
| WebGPU / WebGL2 | Browser (wasm) | **Not claimed.** The scene function is the same code, but no web hash is pinned (`web.determinism`). | `mechanisms.toml` `web.determinism` |

Tier A was checked across backends on 2026-11-21: the three physics
trace pins recorded on lavapipe / x86_64 Linux (`phys-overlap`
`60eed901…`, `phys-drop` `e3713b07…`, `phys-drop-run` `7332d365…`)
reproduce **exactly** on Metal / aarch64 macOS.

The Rust compiler version does not move pixels: on Metal, binaries
built with rustc 1.99.1 and rustc 1.100.0 render the same orbit hashes
at 640x360 and 1920x1080.

## 3. What this means for pins and the gate

- Registry pixel pins (`example_hash` in `mechanisms.toml`) are
  **lavapipe pins**, recorded on AMD EPYC 9D25. They are compared only
  when this host's driver label is lavapipe
  (`PIN_DRIVER_PREFIX` in `scripts/check-mechanisms.py`).
- On any other driver (for example `Metal (macOS)`) the gate does not
  compare pixel pins. It renders each pinned entry **twice** and
  requires the two renders to be identical (Tier B), still compares
  every physics trace pin exactly (Tier A), and reports the entry as
  `ENV-MISMATCH`. The run exits 2 ("right engine, other driver"), never
  0, so a Mac run is never mistaken for a pin-verified run.
- To compare two machines, compare perceptually (`director verify
  <dir-a> <dir-b>`), not by hash.
- A machine's own baseline: record its orbit frame-0 hash (see
  `docs/real-gpu-test.md`) and compare later runs on that machine to it.

## 3a. Frame formats (`[output] format`)

Tier B covers every frame format. The raw hash is always SHA-256 of
the file's own samples (png8 RGBA8 bytes; png16 big-endian u16 RGBA;
exr half-float RGBA bit patterns), and the files themselves are
deterministic too: PNG through the `image` crate's fixed encoder
settings with no time chunk, EXR through the `exr` crate with pinned
ZIP compression, increasing line order, single-threaded writing and no
time or software attributes. So a png16 or exr frame rendered twice is
byte-identical as a file, and a frame-range shard equals the full
render's file (`tests/output_format.rs` checks both on lavapipe). The
EXR depth / normal passes (f32) follow the same rules.

## 3b. The lavapipe run-to-run flicker (WP-G investigation)

**Symptom.** A repeat render of the same scene with the same binary
differs in a handful of pixels by one code value in one frame, and
the majority of runs agree. Recorded on this host (AMD EPYC, lavapipe
25.2.8, default thread count): `scenes/acceptance/s1-nave-wide.toml
--frames 19 --stride 6`, frame 12 differed in 3 of 28 runs (2 or 3
pixels by 1, around x 140-180, y 237-242); `s5-action-ring` frame 8
in 1 of 3 runs (1 pixel). Every other saved frame was identical in
every run.

**Cause (strong evidence, not proof).** Bevy 0.20.1 builds mesh
instance data on the GPU (`GpuMeshPreprocessPlugin`, indirect
drawing). In the indirect path the preprocessing compute shader
places each visible instance in its batch at an `atomicAdd` position
(`bevy_pbr` `render/mesh_preprocess.wesl`: `batch_output_index =
atomicAdd(&indirect_parameters_metadata[..].early_instance_count,
1u)`). lavapipe runs a dispatch on several CPU threads, so the order
of the instances inside one multi-instance draw can change from run
to run; where instances of one batch overlap on screen with blending
or at equal depth, the blend order changes and the 16-bit float
target rounds differently. Evidence, same scene and stride:

| Variant | Runs | Runs that differ from the majority |
|---|---|---|
| default | 28 | 3 (frame 12 only) |
| `LP_NUM_THREADS=1` (one lavapipe thread) | 6 | 0 |
| `NoIndirectDrawing` on every camera (CPU-built instance order; an experiment build, not shipped) | 30 | 0 |
| `[lighting] clustering = "cpu"` | 10 | 1 |
| transmission removed from the scene | 6 | 1 (frame 0) |

At the default rate (3 / 28) thirty clean runs in a row happen by
chance about 3% of the time. What it is not: the engine clock (the
frame tick and Bevy's `FrameCount` are identical run to run), the CPU
particle meshes (hashed identical), GPU light clustering, or
transmission.

**When it occurs.** lavapipe with more than one thread, in a scene
where several instances of one mesh and material are drawn as one
batch and overlap on screen with blending or at equal depth. A real
GPU also executes atomics concurrently, so the same class of
difference is possible there; the Metal runs in §2 showed none.

**Not changed in WP-G.** `NoIndirectDrawing` on the cameras removed
it in the experiment, but it changes the bytes of every scene (s1's
frame 0 changed too), turns off Bevy's GPU-driven instance path, and
Bevy documents the component as insert-at-spawn only.

**WP-K K1: the opt-in `[output] stable_instance_order`.** WP-K
confirmed the mechanism further and looked for a targeted fix first.

- Repro: `scenes/determinism-instance-ties.toml` without its
  `[output]` table: 256 coplanar overlapping striped tiles (one
  multi-draw batch set of 256 single-instance bins), one frame at
  320x180, about 2 s a run. Without the key 24 of 80 runs differed
  from the majority (two series: 12 of 20 and 12 of 60, 10 distinct
  hashes in each).
- It needs more than 64 bins in one batch set, the preprocessing
  workgroup size: 60 tiles gave identical runs and 64 tiles 6 of 6,
  65 gave 1 of 6 different, 100 and 256 differ often. It needs several
  lavapipe threads (`LP_NUM_THREADS=1`: identical) and the GPU
  instance path (`NoIndirectDrawing` on every camera: 8 of 8
  identical). `[aa] msaa = 0` and `[lighting] clustering = "cpu"`
  leave it in place.
- Targeted fixes tried in the fork, each removed again because the
  gate scene still gave several hashes: a slot per instance from its
  rank in the work-item order instead of `atomicAdd` in
  `mesh_preprocess.wesl`; uncompacted indirect draws (one slot per
  bin instead of `atomicAdd(indirect_parameters_count)`) in
  `build_indirect_params.wesl`; the multi-draw without its count
  buffer. So the order is decided by more than one of the GPU path's
  atomics (not pinned down to one), and no change that keeps the
  existing bytes was found.
- So the fix is option (c), an explicit key, default off:
  `[output] stable_instance_order = true` inserts `NoIndirectDrawing`
  on every 3D camera (the planar reflectors' cameras too) in the
  update that spawns it (`insert_no_indirect_drawing`,
  `src/headless.rs`; the system is added only when the key is set).
  The scene's bytes change once (CPU-built instance order) and stay
  fixed after that; scenes without the key are unchanged.

Statistics (this host, lavapipe 25.2.8, default thread count):

| Case | Without the key | With the key |
|---|---|---|
| gate scene, 1 frame | 24 of 80 runs differ from the majority | 0 of 80 (1 hash) |
| `s1-nave-wide --frames 19 --stride 6` (scene copied with the key added) | 13 of 60 (frame 12 only, 2 hashes) | 0 of 60 (identical hashes on all 4 frames) |

The s1 failure rate without the key is 13 / 60 = 0.22 in WP-K (other
renders and builds ran on the host during part of both series) and
was 3 / 28 = 0.107 in WP-G. 60 clean runs in a row happen by chance
with probability 0.78^60 = 4e-7 at the WP-K rate, and 0.893^60 =
0.0011 even at the lower WP-G rate; on the gate scene (p = 0.30)
80 clean runs have probability 0.70^80 = 4e-13. Gate:
`tests/repeat_identity.rs` renders the gate scene 8 times with the
key and requires one hash; without the key it fails unless 7 runs in
a row match the first (at p = 0.30 about 0.7^7 = 8% of the time).

When the key is not set, compare long sequences with
`check-determinism.sh --tolerance 0.01` or `director diff` /
`director verify`, or render with `LP_NUM_THREADS=1` when exact bytes
matter more than speed.

**`s5-action-ring` shards (WP-G open item, resolved in WP-K K2).**
WP-G found that a `--frame-range 5 8` shard of
`scenes/acceptance/s5-action-ring.toml` differed from the full
render in a few floor pixels (frames 6 and 8, one 8-bit code value),
and that saved frame 6 depended on how many frames had been rendered
before it. WP-K found two separate causes; each is fixed and each has
a shard gate in `tests/preview_identity.rs`.

1. *Render-phase order carried across frames (fork hunk F6).* Bevy
   0.20 keeps its render phases from frame to frame: the queue
   systems add only entities that became visible or changed
   (`DirtySpecializations::iter_to_queue`, `bevy_render`
   `camera.rs`) and remove the ones that left (`iter_to_dequeue`),
   and a phase removes an item by moving its last item into the free
   slot (`IndexMap::swap_remove` in `RenderBin::remove` and
   `SortedRenderPhase::remove`, `bevy_render` `render_phase/mod.rs`).
   The item order decides the draw order of the instances in one bin
   and of tied sort keys (the transparent sort is stable, so ties
   keep last frame's order). So it depended on which entities had
   entered and left the view earlier, and a shard (which starts with
   empty phases at frame S) could draw a tie the other way round.
   Evidence on the old s5 inputs (before the s5 scene was reworked, kept as the minimal
   reproduction: fog, motion blur, ribbons, sparks and the grain-only
   parts removed, `[volumetrics] enabled = false`): with the
   CPU-built instance path (`NoIndirectDrawing`, an experiment build)
   the CPU bins of the full render and the shard differ in order at
   frames 5-8; with every phase rebuilt in canonical order the
   png16 difference at frame 6 goes from 8 pixels to 0, and the old
   s5 8-bit shard frames 6 and 8 equal the full render. The fork hunk
   F6 (`vendor/bevy_pbr/FORK.md` §2.4) removes every visible entity
   from the main, prepass and shadow phases after the dequeue step and
   re-adds them sorted by `(Entity, MainEntity)`, every frame.
   Gate: `scenes/preview-transparent-ties.toml` (coincident red and
   blue alpha-blended tiles, a panning camera): before F6 all four
   shard frames differ from the full render (the blend order of a
   tied pair flips); after F6 all four are identical.

2. *Post passes that ran inside every camera's render (engine code).*
   After that rework the new s5 showed a different, larger shard
   difference (1000-3600 pixels per frame, up to 78 code values,
   speckles in the upper fog and around the halo) that went away
   without `[color-grading.channels]`. Bevy runs the `Core3d`
   schedule once per camera (`camera_driver`, `bevy_core_pipeline`
   `schedule.rs`; s5 has the main camera plus the planar reflector's
   mirrored cameras, which render first). `director_channel_grade`
   (`src/channel_grade.rs`) and `director_auto_exposure`
   (`src/post.rs`) used a plain `Query` over every view with their
   component, so each camera's run also ran the pass on the main
   camera's view target. That calls `post_process_write()`, which
   flips the main texture and marks the destination as already
   cleared (`ColorAttachment::mark_as_cleared`, `bevy_render`
   `view/mod.rs`); when that happened in a reflector's run, before
   the main camera's main pass, the main pass loaded last frame's
   texture instead of clearing it. A frame then depended on the
   frames rendered before it. (This is very likely the "toggle breaks
   the next frame's main-pass clear" trap recorded in `src/post.rs`
   for loop 9.) Fix: both systems take `ViewQuery`, so they run on
   the current camera's own view only. Gates:
   `scenes/preview-reflector-channel-grade.toml` and
   `scenes/preview-reflector-auto-exposure.toml` (a planar reflector,
   fog and a moving camera): before, frames 5-8 of the shard all
   differ from the full render; after, all are identical. The new s5
   at 640x360: before, shard frames 5-8 all differ; after, png16
   frames 5-8 differ in 0 pixels. The film-grain and shader-patch
   passes (`src/post.rs`) also iterate a plain `Query`, but they only
   read the main texture and overwrite the out texture, which the
   main camera's own run writes last, so the repeats cost time but
   do not change bytes (§3d).

**Rule found on the way: no new resources for bookkeeping.** In
Bevy 0.20 every resource is an entity. Adding one (even an unused
`init_resource`) shifts the ids of every entity spawned after it, and
entity ids break exact depth ties in the draw order: an early WP-G
build that added a `PostFrameTick` resource moved one edge pixel in
`particle-lights` (where the wall meets the floor). Per-render
bookkeeping goes into an existing resource (`RenderJob`) instead.

## 3c. Records changed by WP-K

Full identity run (`render_all.py`: frame 0 and a `--frame-range K K`
shard per scene, fresh `DIRECTOR_CACHE_DIR`) against the master
baseline (fde7c59, 369 scenes; WP-K adds 4 scenes, 373 rendered):
8 records of 4 scenes changed: 6 from fork hunk F6 (§3b item 1,
the three `particle-lights` scenes) and 2 from the FABRIK fix (§3d,
`anim-ik-fabrik`); every other record of the 369 is identical, and so is every exit
code (60 non-zero records, the `-neg` scenes and the `director run`
scenes, in both).

| Scene | Record | Before (fde7c59) | After (WP-K) |
|---|---|---|---|
| `particle-lights` | f0 | `fc0ffec2ca6bdbf7…` | `07d53eba6e247feb…` |
| `particle-lights` | late (`--frame-range 12 12`) | `897a880060d44fb7…` | `d4f3385287988a4b…` |
| `particle-lights-brightest` | f0 | `d419a1020db940e5…` | `36e7bf76bdca25a5…` |
| `particle-lights-brightest` | late | `358204da51ed46b3…` | `f14d2b59b14b9be8…` |
| `particle-lights-off` | f0 | `b8ff807ff4374c45…` | `d5343e506183b3cc…` |
| `particle-lights-off` | late | `4418575b3283639a…` | `35c4a1b7c8197744…` |
| `anim-ik-fabrik` | f0 | `cc42b13f2465302d…` | `1cc9d6a34ba3…` |
| `anim-ik-fabrik` | late (`--frame-range 5 5`) | `5771b61fff990e8f…` | `2b068ad9b14d…` |

(raw-pixel hashes from `--hash`.) `anim-ik-fabrik`: before the fix
the full render's frame 5 (`83b3055d…`) differed from the shard's
(`5771b61f…`), and frame 0 depended on the ten pre-roll solves of
frame 0; now the full render (twice) and shards starting at frames
1, 3 and 5 all give `2b068ad9b14d…` for frame 5. `particle-lights`:
the new output is the stable one:
with the WP-K binary each scene rendered twice in full (13 frames)
gives the same frame 0 and frame 12 hashes both times, and the full
render's frame 12 equals the `--frame-range 12 12` record. The old
binary was also stable on these scenes, so this is a change of
order, not a removed flicker: the emitters spawn and retire particles
(and with them the lights' shadow views) during pre-roll and the
shot, so the phases had seen insertions and removals before frame 0
was saved, and F6 replaces that incremental order with the
canonical one (inferred from the mechanism; the per-phase order was
not dumped for these scenes). The registry notes of
`particles.lights` carry the new frame-0 PNG file hashes.

## 3d. Cross-frame state audit (WP-K K3)

Every place a frame could depend on the frames rendered before it,
and what was done. "Verified" means a render check on this host;
"by reading" means from the code only.

| Where | State | Finding |
|---|---|---|
| Bevy render phases (`queue_material_meshes`, `queue_prepass_material_meshes`, `queue_shadows`) | phases retained across frames, `swap_remove` | **Real, fixed** (fork hunk F6, §3b item 1). Verified: `preview-transparent-ties` gate. |
| `director_channel_grade` (`src/channel_grade.rs`), `director_auto_exposure` (`src/post.rs`) | plain `Query` in a per-camera schedule; `post_process_write` flips and marks cleared | **Real, fixed** (`ViewQuery`, §3b item 2). Verified: two gates and the new s5 shard. |
| `director_film_grain`, `director_shader_patch` (`src/post.rs`) | plain `Query`, run once per camera | Repeated work, no byte effect: they read the main texture and overwrite the out texture, which the main camera's own run writes last. By reading; the identity run shows no change in grain or patch scenes (they were not changed). |
| glTF material overrides (`apply_gltf_material_overrides`, `rematerialize_gltf`, `src/gltf_spike.rs`) | depth-first walk of each model root's descendants | **Real, fixed.** A model attached to another model's joint (`parent = "<model>/<node>"`) is a descendant of that model, so the parent's `[entity.material]` overrides were applied to the attached model's loader materials too (verified: `anim-fox-attach` with `base_color = [0, 255, 0]` on the fox turned the attached `Box.glb` green; the log said "2 model mesh(es)"). The walks now stop at another model root, so each model keeps its own overrides (after the fix the box keeps its red; "1 model mesh(es)"). The toon / flat rematerial walk had the same shape; there the attached model's own walk happened to win. Gate: `scenes/gltf/gltf-attach-override.toml`, `tests/gltf_attach_override.rs`. |
| FABRIK IK (`solve_ik`, `src/animation.rs`) | the solve started from the joints' current translations, i.e. last frame's result | **Real, fixed.** Frame N depended on earlier frames (and frame 0 on the pre-roll repeats): `anim-ik-fabrik` full frame 5 `83b3055d…` vs `--frame-range 5 5` `5771b61f…`. The solve now starts from the authored rest chain carried by the root (`IkSpec::rest`); non-root joints cannot have tracks (parse-time error), so the start is a pure function of the frame. Two-bone IK is closed-form from the root and target and had no history. Gate: `tests/preview_identity.rs` (`fabrik`). Found by the sweep below. |
| Toon `film-shot2-village` | not isolated | **Open.** The full render's frame 12 differs from a shard starting at frame 11 or 12 in 94 pixels (up to 21 code values, x 0-16, y 120-129, the left edge); shards starting at frames 0, 4 or 8 match. Same on the fde7c59 binary; not changed by `stable_instance_order`; gone with `style = "pbr"`; still there with any one entity group (front trees, back trees, villagers, houses) removed. So some toon-only state is carried across about four frames; not pinned down. |
| `drive_frame_count` (`src/headless.rs`, `Local<Option<u32>>`) | base of the driven `FrameCount` | By design: makes `globals.frame_count` a function of the frame index in strided / sharded renders (WP-G). Shaders that read it: transmission, SSR, SSAO, contact shadows (pinned to 0), temporal shadow filtering. |
| `advance_physics_clock_fixed` (`src/physics.rs`, `Local<bool>`) | restore priming, once | By design (snapshot restore). Physics shards render from frame 0 (WP-G plan), gated by `tests/physics_shard.rs`. |
| `aux_swap_materials` (`src/passes.rs`, `Local<BTreeMap>`) | aux material cache by id | Ordered map, filled at the first aux frame; materials depend on the id only. No history effect found (by reading). |
| `gameplay` `restored_noted` (`Local<bool>`) | log note once | No pixel effect. |
| `spring.rs` | chain state integrated frame to frame | By design. `spring_catch_up` re-simulates from frame 0 for a shard, a stride and a re-seen tick; gated by `tests/spring_shard.rs`. Verified: `s6-fox-tail` shard 5-8 equals the full render. |
| `channel_grade.rs` | per-frame uniform buffer | Stateless apart from the `Query` defect above. |
| `std::collections::HashMap` / `HashSet` (random seed per process) | iteration order | Used for lookups and validation only. The one iteration that feeds the render (`rig.rs`, rest pose) sorts first; `geometry.rs` `edges.values().all(…)` is order-independent. Bevy's own maps use a fixed hasher. By reading. |
| `Time` | wall clock | No render-path system reads `Time`; physics advances a paused `Time<Physics>` by a fixed step; `Time<Fixed>` is read in `director run` only; auto-exposure deliberately avoids `globals.delta_time`. By reading. |
| Occlusion culling (`[culling] occlusion`) | Bevy reads last frame's depth pyramid | Conservative by construction (the late phase draws what the early phase missed). Verified on `culling-film`: frames 40 and 60 of the 61-frame full render equal `--stride 20` and `--frame-range` shards. Not proven for every scene: the split between the early and late phase can change draw order where ties matter. |
| `ViewTarget` main-texture ping-pong (Bevy, `Local<HashMap<_, Weak<AtomicUsize>>>` in `prepare_view_targets`) | which of the two main textures a frame starts in persists across frames | Harmless after the fixes: the main pass clears its texture, and the flip count per frame is the same in every frame (measured on s5). |
| Lavapipe instance order (K1) | GPU atomics, not history | Run-to-run, not cross-frame: §3b, opt-in key. |

**Sweep.** For every scene of `scenes/*.toml` whose `late` identity
record renders (188 scenes), the full render's frame K was compared
with the `--frame-range K K` shard: 185 equal, `anim-ik-fabrik`
(fixed above), `film-shot2-village` (open above), and
`output-format-exr` (EXR frames, not compared by the sweep; its shard
equality is gated by `tests/output_format.rs`). Scenes the engine
refuses to shard (`[gameplay]`, game systems) were not swept.


## 4. Known gaps

- The manifest's `driver` label is derived from the platform (macOS →
  `Metal (macOS)`, Windows → `DirectX 12 (Windows)`) and on Linux from
  the installed `mesa-vulkan-drivers` package, **not** from the adapter
  wgpu actually picked. On a Linux machine with a real GPU **and**
  lavapipe installed, the label says lavapipe while the render uses the
  real GPU, so the gate would compare lavapipe pins and fail. Fix:
  record wgpu's `AdapterInfo` (name + backend + driver) in the manifest.
- On Apple silicon `host_cpu` (`sysctl machdep.cpu.brand_string`, e.g.
  `Apple M6`) also names the GPU, because they are one chip. On other
  platforms the GPU model is not recorded.
- No real-GPU Linux or Windows run exists yet.
