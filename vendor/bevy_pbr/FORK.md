# Fork of `bevy_pbr` 0.20.1 — fog light-texture support

## 1. Version, source, attribution

- Vendored crate: `bevy_pbr` **0.20.1**, copied verbatim from crates.io
  (registry source
  `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/bevy_pbr-0.20.1/`,
  checksum
  `1138d6ed9bbcc43a4d83878062869c20d4292f1112b177acfc1a20cf6ae14f3e`).
- License / attribution preserved: `LICENSE-MIT` and `LICENSE-APACHE`
  kept verbatim; `Cargo.toml` authors and copyright untouched. This is
  a modification of Bevy's `bevy_pbr`, not a new crate.
- Byte-identity: the vendored tree is exactly the registry crate plus
  `vendor/bevy_pbr-fork/bevy_pbr.patch` (3 files; the hunks are
  listed in section 2), and nothing else. This file is the only file in
  `vendor/bevy_pbr/` that is not registry + patch. (Until WP-A4 the tree
  also carried cargo's `.cargo-ok` extraction marker; it was removed,
  it is not part of the crate and nothing reads it.)
- Machine check: `scripts/refresh-bevy-pbr-fork.sh check` fetches the
  registry crate (sha256-verified against `vendor/bevy_pbr-fork/BASE`),
  applies the patch with `--fuzz=0` and requires the result to equal
  `vendor/bevy_pbr/` byte for byte. `check --offline` reverse-applies the
  patch to a copy of the vendored tree and compares every file against
  `vendor/bevy_pbr-fork/upstream.sha256` (the pristine crate's file
  hashes); the cargo test
  `cookie::tests::vendored_bevy_pbr_is_registry_plus_fork_patch` runs
  the offline check, so an edit to `vendor/bevy_pbr/` that is not also
  in the patch file fails `cargo test`.

## 2. The diff, hunk by hunk

The fork adds one fork-local shader def, `FOG_LIGHT_TEXTURES`, and
samples light cookies (Bevy's clustered-decal light textures) in the
volumetric fog pass. It also makes the surface lighting sample the
cookie's `.rgb` instead of its `.r`, so colour cookies project in
colour.

### 2.1 `src/volumetric_fog/volumetric_fog.wesl` (+74 new, 3 changed)

- **F1a (+1):** `ClusteredDecals,` added to the
  `package::render::mesh_view_types::{…}` import. The fog shader
  needs the type name for its own group-2 declarations (F1d).
- **F1b (+13 net, 1 changed):** the single-line
  `import package::render::pbr_lighting::getDistanceAttenuation;`
  becomes a braced import adding `cubemap_uv` and its 10 const
  dependencies (`CUBEMAP_TYPE_*`, `X_PLUS`, `X_MINUS`, `Y_PLUS`,
  `Y_MINUS`, `Z_MINUS`, `Z_PLUS`). The point-cookie sample (F3)
  needs `cubemap_uv`; the consts are imported explicitly rather
  than relied on through transitive composer resolution.
  Cross-module const import from `pbr_lighting` is precedented:
  `src/light_probe/environment_map.wesl:7` imports `LAYER_BASE,
  LAYER_CLEARCOAT` from `package::render::pbr_lighting`, and
  `src/render/pbr_functions.wesl:8` does the same.
  **Form that built: Form A (with the 10 consts).** The fallback
  (drop the 10 const lines, import `cubemap_uv` alone) was not
  needed.
- **F1c (+2):** the two-line conditional enable, immediately after
  the import block:
  ```wesl
  @if(FOG_LIGHT_TEXTURES)
  enable wgpu_binding_array;
  ```
  Load-bearing: the fog shader has no `enable` directive, and the
  shared import's conditional enable
  (`mesh_view_bindings.wesl:8-9`) is false in every fog compilation
  (the shared def is never emitted for fog), so without these lines
  the `binding_array` type in F1d would fail WGSL validation.
  Precedent for the two-line form is `src/lightmap.wesl:3-4`.
- **F1d (+5):** the fork's own declarations, a verbatim copy of
  `mesh_view_bindings.wesl:133-137` with group 1 → 2 and renamed
  bindings (`fog_clustered_decals`, `fog_clustered_decal_textures`,
  `fog_clustered_decal_sampler`), gated on `FOG_LIGHT_TEXTURES`.
  Renamed so they can never collide with the shared import's names
  if the shared def were ever emitted for fog. The `8u` array size
  and entry types match the shared declarations exactly, and
  therefore match the layout entries Bevy builds.
- **F2 (+22 new, 1 changed):** directional cookie sample, inserted
  in the first raymarch after the shadow sample and the atmosphere
  block. Mirrors `pbr_lighting.wesl:902-925` with the binding names
  changed and `P` → `P_world`. `var cookie_sample` is declared
  outside the `@if`, so the accumulate line compiles identically in
  both def states (def off → `vec3(1.0)`, a no-op multiply). The
  accumulate line gains `* cookie_sample` (1 line changed).
- **F3 (+31 new, 1 changed):** point/spot cookie sample, inserted
  in the second raymarch after the point and spot branches have
  built `local_light_attenuation`. Mirrors
  `pbr_lighting.wesl:776-792` (point) + `:822-837` (spot): the point
  arm uses `cubemap_uv` with the decal `tag` as the cubemap type;
  the spot arm reuses `(*light).spot_light_tan_angle`. The
  point/spot branch reuses the loop's own test
  (`i < clusterable_object_index_ranges.first_spot_light_index_offset`).
  The accumulate line gains `* cookie_sample` (1 line changed).

- **F4 (WP-I4, +16 new, 3 changed):** oblique-near-plane views
  (the planar reflector's mirrored camera, `[entity.reflector]
  volumetrics = true`). Lengyel's oblique adjustment
  (`bevy_camera` `projection.rs:437-480`) moves the far plane off
  infinity, so along some rays NDC depth never reaches 0.5 (nor the
  cleared depth 0) in front of the eye; `position_ndc_to_view` then
  returns a point behind the eye, the march direction `Rd_view` points
  backwards and a sky pixel's end depth is negative, so the march was
  skipped for those rows (a hard horizontal cut in the reflected
  fog). In a perspective view (`clip_from_view[3][3] == 0`) a
  direction with view z > 0 is turned around and a negative end depth
  becomes "no surface" (3.4e38). `Rd_view` and
  `view_end_depth_from_buffer` become `var` (2 changed lines plus the
  `let` of the depth). Neither branch is taken for a standard
  perspective or orthographic view, so every non-oblique render is
  unchanged (verified by the full identity run of package I).

- **F5 (WP-J3, +7 new comment lines, 1 changed):** the march-start
  jitter. Upstream offsets `Ro_world` by
  `interleaved_gradient_noise(position.xy, globals.frame_count) *
  jitter_strength`: a world distance, and a noise that changes with
  the frame count (a sharded or strided render would see different
  noise for the same frame). The fork uses frame 0 of the same noise
  (a function of the pixel alone) and multiplies by `step_size_world`,
  so `VolumetricFog::jitter` is a fraction of one march step. The
  engine sets it only from `[volumetrics] jitter` (default 0, which
  adds `Rd_world * 0.0` and leaves every existing render unchanged).
  Why: a long ray with few steps aliases thin shadow sheets into
  blotchy, pixel-stepped holes (gap 12, `scenes/volumetric-spot-far.toml`);
  a per-pixel dither turns that into fine noise. `globals` stays
  imported (unused by the fog shader now).

### 2.2 `src/volumetric_fog/render.rs` (+12 new, 1 changed)

- **R1 (+1 new, 1 changed):** `RenderAdapter` added to the
  `renderer::{…}` import; new use
  `crate::decal::clustered::clustered_decals_are_usable` (a `pub`
  fn — no `pub(crate)` item is touched anywhere in this diff).
- **R2 (+3):** `VolumetricFogPipeline` gains the
  `clustered_decals_are_usable: bool` field.
- **R3 (+2):** `init_volumetric_fog_pipeline` gains
  `render_device: Res<RenderDevice>` and
  `render_adapter: Res<RenderAdapter>` params. Both resources exist
  in the render world at `RenderStartup`; the sibling inits take
  both in the same schedule.
- **R4 (+1):** the struct literal sets the field from the same pub
  predicate the mesh pipeline uses.
- **R5 (+3):** `specialize()` pushes the fork-local def
  `FOG_LIGHT_TEXTURES` exactly when
  `self.clustered_decals_are_usable &&
  cfg!(feature = "pbr_light_textures")` — the same condition the
  mesh pipeline uses for `LIGHT_TEXTURES`. It must **not** be
  `CLUSTERED_DECALS_ARE_USABLE`: emitting the shared def would make
  the shared import declare the decal names at group 1, where the
  fog group-1 layout has no entries 5–7, and wgpu pipeline creation
  would fail.
- **R6 (+1):** the pipeline layout vector gains the third entry,
  `layout.binding_array_layout`, from the same `get_view_layout`
  call as the other two, so the layouts are always from one
  consistent key. The layout always carries the third group, so
  binding a group the shader does not use (def off) is legal.
- **R7 (+1):** the fog node binds group 2,
  `render_pass.set_bind_group(2, &view_bind_group.binding_array,
  &[])`, unconditionally (bound in both def states). The group is
  in scope: the node already queries `&MeshViewBindGroup`.

### 2.3 `src/render/pbr_lighting.wesl` (0 new, 7 changed)

The three `texture_sample` scalars become `vec3` so a colour cookie
samples `.rgb`:

| Function | Lines | Change |
|---|---|---|
| `point_light` | 774, 788 | `var texture_sample = 1f;` → `vec3<f32>(1.0);`, `).r;` → `).rgb;` |
| `spot_light` | 820, 835 | same two changes |
| `directional_light` | 900, 919, 921 | same two changes, plus `texture_sample = 0f;` → `vec3<f32>(0.0);` |

Guards are untouched. With `color` off the bake stays R = G = B, so
sampling `.rgb` from an R = G = B texture yields `(v, v, v)` where
the old text sampled `v` — the three multiplies are numerically
identical. (Spots get their colour from `spot_light`'s own
`texture_sample`: `spot_light` calls `point_light(…,
enable_texture = false)`, so no cookie is sampled inside that call.)

### 2.4 F6: canonical phase order (WP-K K2) — `src/material.rs`, `src/prepass/mod.rs`, `src/render/light.rs`

Bevy 0.20 keeps the render phases from frame to frame. The queue
systems only add entities that became visible or changed
(`DirtySpecializations::iter_to_queue`) and remove the ones that left
(`iter_to_dequeue`), and the phases remove an item by moving the last
item into its slot (`IndexMap::swap_remove`, `RenderBin` entities and
the sorted phases' items). The order of the items, which decides the
draw order of instances in one bin and the order of tied sort keys
(a stable sort keeps the previous order), therefore depended on
which entities had entered and left the view in earlier frames. A
`--frame-range` shard, which starts with an empty phase at frame S,
could draw a tie the other way round from the full render
(`scenes/preview-transparent-ties.toml`; the old
`scenes/acceptance/s5-action-ring.toml` frames 6 and 8).

- **F6a (`material.rs`, `queue_material_meshes`):** after the dequeue
  loop, every visible entity is removed from the four main phases,
  and the queue loop walks `canonical_queue_order(…)` instead of
  `iter_to_queue(…)`: all visible entities sorted by
  `(Entity, MainEntity)`, then last frame's pending entities sorted
  the same way, each main entity once. So the phases are rebuilt in
  the same order every frame, whatever the history.
- **F6b (`material.rs`):** the new `pub fn canonical_queue_order`.
- **F6c (`prepass/mod.rs`, `queue_prepass_material_meshes`):** the same
  for the four prepass / deferred phases.
- **F6d (`render/light.rs`, `queue_shadows`):** the same for each
  shadow view's phase.

Cost: the specialization work is unchanged (pipelines are still
specialized only for dirty entities); only the phase insertion runs
for every visible entity each frame. Bytes: a scene whose visible
set never changes after the first rendered frame keeps its order; a
scene where entities entered or left the view (or were spawned) and
the order of a bin or of tied sort keys mattered can change. The
full identity run lists every changed record (docs/determinism.md
§3c).

## 3. Why group 2, and why the layout can never disagree with the shader

The decal data lives in Bevy's `binding_array` group
(`MeshViewBindGroup.binding_array`), created by Bevy's own
`prepare_mesh_view_bind_groups`. `MeshPipelineViewLayout` has three
layouts; `binding_array_layout` contains the decal entries at
bindings 5/6/7 exactly when decals are usable
(`get_bind_group_layout_entries` returns `None` exactly when
`!clustered_decals_are_usable(…)`). The fork emits its def from the
**same** pub predicate, so shader and layout can never disagree.
On WebGL2/macOS (binding arrays unusable) the def is off, the
group-2 declarations vanish, and the node still binds group 2 —
legal, because the pipeline layout always carries the third group.
The feature is desktop-only, exactly as cookies are today.

## 4. Why this is still a fork (WP-A4, 2026-11-22)

WP-A4 tried, in order, to make the fork unnecessary.

1. **Newer Bevy.** No: crates.io has no `bevy_pbr` newer than 0.20.1
   (checked 2026-11-22; 0.20.1 published 2026-10-28). Bevy `main`
   (fetched from raw.githubusercontent.com on 2026-11-22; workspace
   version `0.20.0-dev`, the commit hash could not be read because the
   GitHub API was not reachable from the build host) still has neither
   change: `src/volumetric_fog/volumetric_fog.wesl` and
   `src/volumetric_fog/render.rs` contain no `decal` or
   `LIGHT_TEXTURES` reference and the fog node still binds only groups 0
   and 1; `src/render/pbr_lighting.wesl` still declares
   `var texture_sample = 1f;` and samples `.r` (lines 773, 819, 899 on
   main). So the fork does not disappear on the next upgrade unless
   upstream lands this before it; re-check both files at every upgrade.
2. **Override from outside the crate.** No, for the fog half; every
   line number below is bevy_pbr 0.20.1:
   - The decal data exists only in the mesh view `binding_array`
     group: `layout_entries` puts entries 5/6/7 into the second array
     (`src/render/mesh_view_bindings.rs:516-524`), returned as
     `MeshPipelineViewLayout::binding_array_layout` (`:609-615`). The
     fog pipeline layout is built inside
     `VolumetricFogPipeline::specialize` with only `main_layout` and the
     fog's own group (`src/volumetric_fog/render.rs:515-521`), and the
     `volumetric_fog` render system binds only groups 0 and 1
     (`render.rs:429-434`). A replacement shader cannot read a group
     that is neither in the pipeline layout nor bound; adding it needs
     both Rust changes (R6, R7).
   - There is no hook to add a shader def or a layout entry:
     `specialize` builds `shader_defs` only from the key
     (`render.rs:471-512`), the key (`VolumetricFogPipelineKey`,
     `render.rs:107-123`) has only private fields and no extension field, and the pipeline's fields are private
     (`render.rs:80-92`), so the engine cannot wrap it. Re-implementing
     the pass in the engine would mean copying the whole of
     `volumetric_fog/` (930 lines) and replacing the system Bevy adds
     to `Core3d` (`mod.rs:99-105`): a bigger, less visible fork.
   - The engine's `[shader-patch]` mechanism (`src/shader_patch.rs`)
     generates the engine's own toon/post shaders under
     `assets/shaders/generated/`; it does not replace Bevy's embedded
     shaders, and could not change the fog bind groups anyway.
   - The surface half (`pbr_lighting.wesl`, 7 lines, shader only) could
     in principle be swapped at runtime through
     `EmbeddedAssetRegistry` before the shader loads
     (`load_shader_library!` in `bevy_shader-0.20.1/src/lib.rs:28-38`
     registers and loads it during `PbrPlugin::build`). It was not
     done: the fog half keeps the fork alive regardless, and a runtime
     swap would add an asset-timing dependency for no upgrade benefit.
3. **Result:** the fork stays, maintained as registry crate + patch
   file with a script and a drift check (section 1, section 5).

## 5. Upgrade procedure (per Bevy release)

Files: `vendor/bevy_pbr-fork/bevy_pbr.patch` (the delta, `patch -p1`),
`vendor/bevy_pbr-fork/upstream.sha256` (pristine file hashes),
`vendor/bevy_pbr-fork/BASE` (base version + `.crate` sha256), and
`scripts/refresh-bevy-pbr-fork.sh` (header comment has the full usage).

1. First re-check upstream (section 4, item 1). If Bevy landed fog
   light textures, drop the `volumetric_fog` hunks; if it also landed
   `.rgb` cookies, delete the fork: remove `vendor/bevy_pbr`,
   `vendor/bevy_pbr-fork`, the `[patch.crates-io]` entry, the cargo
   test above, and revert the `color` knob per the design section 1.4.
2. `scripts/refresh-bevy-pbr-fork.sh rebuild <new version>` unpacks
   the verified registry crate into a scratch directory and applies the
   patch with no fuzz (line offsets are fine and reported). Only when
   every hunk applies does it replace `vendor/bevy_pbr/` (keeping this
   file) and regenerate the patch, manifest and `BASE` for the new
   version. Nothing is ever applied to the live tree directly.
3. If a hunk is rejected, the script prints the rejects, leaves
   `vendor/bevy_pbr/` untouched, and keeps the half-patched tree in
   `target/bevy_pbr-fork-rebase/bevy_pbr-<version>/` (rejects in
   `….rej`). Re-apply those hunks there by hand using section 2 (record
   any new anchor lines in section 2), then run
   `scripts/refresh-bevy-pbr-fork.sh adopt <version> <that tree>`: it
   regenerates the patch, checks that the patch rebuilds the tree
   exactly, and swaps it in.
4. Bump `bevy` in the root `Cargo.toml`, update section 1 (version,
   checksum), build, and run the full verification: `cargo test`
   (includes the drift check), the full identity render of every scene,
   `scripts/check-scene-schema.py`, `scripts/mcp-smoke.py`, and the
   wasm build via `setup-web.sh`. Re-pin any fog/cookie hashes if
   upstream changed rendering.
5. After any deliberate edit to `vendor/bevy_pbr/` on the current base,
   run `scripts/refresh-bevy-pbr-fork.sh write-patch` and commit the
   tree and the patch together; `check` and `cargo test` fail until
   both agree.
