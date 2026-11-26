# glTF models: fetching them and running the model gate

Director never commits model files and never downloads them at render
time. Scenes and tests that use `model = "models/X.glb"` need the sample
models on disk first, under `assets/models/` (ignored by git).

## Fetch the models

```sh
./scripts/fetch-models.sh           # download what is missing, verify all
./scripts/fetch-models.sh --check   # verify only, no network
```

The script downloads from KhronosGroup/glTF-Sample-Assets at the pinned
commit `8f492390ddc7a2ae221a1369ef560589cf8c70fb` and checks every file
against a pinned SHA-256.
A mismatch exits 1 and the bad file is not installed. A second run
downloads nothing: a file that is already present with the right hash
is left alone. It needs `curl` and `sha256sum` (or `shasum` on macOS).

| Model | Used for | License |
|---|---|---|
| Box | static, untextured | CC-BY-4.0 |
| Avocado | static, textured | CC0-1.0 |
| BoomBox | static, full PBR texture set | CC0-1.0 |
| Fox | skinned, 3 clips (Survey, Walk, Run) | CC0-1.0 mesh, CC-BY-4.0 rig and animation |
| CesiumMan | skinned, 1 unnamed clip | CC-BY-4.0 plus Cesium logo terms |
| AnimatedMorphCube | 2 morph targets, 1 clip ("Square") on the morph weights only | CC0-1.0 |
| CompareClearcoat | KHR_materials_clearcoat + ior (WP-B2) | CC0-1.0 plus Khronos logo terms |
| CompareEmissiveStrength | KHR_materials_emissive_strength (WP-B2) | CC0-1.0 plus Khronos logo terms |
| IORTestGrid | KHR_materials_transmission + volume + specular + ior (WP-B2) | CC0-1.0 |
| AnisotropyStrengthTest | KHR_materials_anisotropy, carries TANGENT (WP-B2) | CC0-1.0 |
| MorphStressTest | 8 named morph targets ("Key 1" .. "Key 8") on node "Main", 3 weight clips (WP-E2) | CC-BY-4.0 |
| RiggedSimple | skinned cylinder, joints "Bone" and "Bone.001", 1 unnamed clip (WP-E) | CC-BY-4.0 |

Credits for the CC-BY models are in `ATTRIBUTION.md`. To add a model,
check its license first (see "License rules" below), add it to the list
in `scripts/fetch-models.sh` with its SHA-256, and add its credit to
`ATTRIBUTION.md`.

## License rules

Only models with a clean open license are used: CC0-1.0, CC-BY-4.0,
Apache-2.0 or MIT, plus the logo/trademark notes the sample repository
attaches to some models. Check a candidate's entry in the sample
repository's `REUSE.toml` first. An SPDX identifier containing `NC`,
`ND`, `SA`, `SCEA` or `LicenseRef-*` (other than the Cesium and Khronos
logo notes) is a reject. Excluded on these grounds: Duck (SCEA
shared-source license), DamagedHelmet (CC-BY-NC-4.0), BrainStem
(proprietary Poser EULA), Sponza (unclear provenance).

## Run the model gate

```sh
python3 scripts/check-models.py            # models must already be present
python3 scripts/check-models.py --fetch    # fetch first, then check
python3 scripts/check-models.py --no-cargo # skip the Rust tests
```

It checks, in order:

1. The models are present and match their hashes.
2. `cargo test --release model`: the Rust tests that read the models
   (`model_scene_validates_natively`, `s10_model_target_errors`, and the
   WP-E `rig_model_*` tests in `src/scene_file/rig_tests.rs`). Without
   the models these tests fail.
3. Every scene in `scenes/` and `scenes/gltf/` that references a model:
   negative scenes (`*-neg.toml`) must exit 1 without writing a frame;
   every other scene renders frame 0 and a late frame
   (`min(duration_frames - 1, 12)`) twice each, and the two runs must be
   byte-identical. A scene that plays a clip (or has a clip / morph /
   bone param track) must show a different late frame than frame 0. A
   character-rig scene (fades, masks, `time_offset`, rig param tracks,
   `parent = "<model>/<node>"`) also renders frames 0..K in one run,
   and its frame K must equal the single-frame `--frame-range` render.

Pinned pixel hashes are not compared by the gate, because lavapipe
pixels depend on the host CPU (see `docs/determinism.md`).
`scripts/check-mechanisms.py` compares the `gltf.*` pins.

## Morph targets

Morph targets render and animate through Bevy's own glTF loader and
animation system; Director adds nothing. A clip that animates morph
weights plays like any other clip: `animation = "<clip>"` on the model
entity, on the same frame clock (frame N shows clip time
`(N / fps) mod duration`). Example: `scenes/gltf-morph-cube.toml`
(the cube is a plain cube at frame 0 and thins to a slab by frame 36).

Bevy's `morph` and `morph_animation` features are listed in
`Cargo.toml`. They were already on before through other crates (the
vendored `bevy_pbr` turns on `bevy_render/morph` and `bevy_mesh/morph`,
and `bevy_gltf` turns on `bevy_animation/bevy_mesh`), so listing them
changes only the feature lists of the `bevy` and `bevy_internal` crates,
which have no code behind these two names. Every existing scene renders
byte-identical with them listed.

Toon and flat: re-materialing keeps the mesh and its
`MeshMorphWeights`, so the morph plays in both. The toon outline shell
is a separate entity; it gets a clone of the mesh's `MeshMorphWeights`
(a reference to the same animated weights), so the outline follows the
morph. Before that fix the shell kept the undeformed cube and showed as
a black block behind the thinned mesh. Checked by
`scenes/gltf/gltf-morph-cube-toon.toml` (its `fps = 8` puts the thinned
pose at frame 12, the late frame the gate renders). Known gap: on a mesh
that is both skinned and morphed, the toon shell inflates the base
positions but not the morph deltas (no sample model has both).

## Morph weight tracks, bone tracks and attachments (WP-E)

Morph weights can be set from the scene file with a param track:
`target = "entity.<model>.morph.<target>"`, where `<target>` is a target
name from the mesh's `extras.targetNames`, `<node>/<target>` to pick one
mesh node, or the target index. Values are in [-1, 1]. `morph_mode =
"add"` on the model entity adds the track to what a clip wrote this
frame; the default `override` replaces it. Bone (any glTF node) tracks
work the same way: `entity.<model>.bone.<node>.rotation` (Euler XYZ
degrees), `.translation`, `.scale`, with `bone_mode`. A shape or model
entity can hang from a node with `parent = "<model>/<node>"`. Node names
are the glTF names (or `GltfNode<i>` when unnamed) and may contain dots
(`Bone.001`); the MCP `describe_scene` tool lists them, with the clips
and the morph targets, under `models`. Examples:
`scenes/gltf/gltf-morph-tracks.toml` (+ `-toon`, `-flat`),
`scenes/gltf/gltf-rigged-bone-track-toon.toml`,
`scenes/anim-fox-bone-track.toml`, `scenes/anim-fox-attach.toml`;
the interaction scene `scenes/gltf/gltf-rig-probe-reflector.toml` (a
baked probe and a planar reflector over rig tracks that all step at one
frame; the gate checks that the mirror and the bake see that frame);
negatives `gltf-morph-unknown-target-neg.toml`,
`gltf-attach-unknown-bone-neg.toml`, `gltf-crossfade-conflict-neg.toml`.
Full reference: `docs/mechanisms.md` §19.1-19.4.

Toon: the outline shell is a clone of the mesh entity sharing its
`MeshMorphWeights` and skin, so it follows morph tracks and bone tracks
(checked by `gltf-morph-tracks-toon.toml` and
`gltf-rigged-bone-track-toon.toml`). The shell inflates along the base
normals by a constant, so on a strongly morphed mesh the outline width
does not scale with the morph delta (cosmetic).

## Material extensions (WP-B2)

The engine loads only the glTF material extensions Bevy 0.20.1's loader
turns into `StandardMaterial` fields, textures included (the engine
enables `pbr_multi_layer_material_textures`, `pbr_anisotropy_texture`,
`pbr_specular_textures` and `pbr_transmission_textures`):
`KHR_materials_anisotropy`, `KHR_materials_clearcoat`,
`KHR_materials_emissive_strength`, `KHR_materials_ior`,
`KHR_materials_specular`, `KHR_materials_transmission`,
`KHR_materials_volume`. Any other entry in `extensionsUsed` is a
parse-time hard error naming it, and anisotropy on a primitive the
loader gives no tangents is a hard error naming the primitive. Toon and
flat allow `KHR_materials_emissive_strength` only. From the sample
repository, CompareAnisotropy (KHR_texture_transform), TransmissionTest
(KHR_xmp) and ClearCoatTest (BLEND materials) are refused. Example
scenes: `scenes/gltf/gltf-clearcoat.toml`, `gltf-anisotropy.toml`,
`gltf-emissive-strength.toml` (+ `-toon`), `gltf-ior-grid.toml`,
`gltf-material-override.toml` (+ `-off`); negatives
`gltf-clearcoat-toon-neg.toml`, `gltf-override-key-neg.toml`. Full
reference: "StandardMaterial scalars" in `docs/mechanisms.md`.

## Base colour, roughness and metalness overrides (WP-I1)

A model's `[entity.material]` may replace the file's `baseColorFactor`,
`roughnessFactor` and `metallicFactor` (`base_color`, `roughness`,
`metalness`). Bevy multiplies those factors by the base-colour and
metallic-roughness textures, so by default the override tints or
scales the texture; `base_color_texture = "drop"` and
`metallic_roughness_texture = "drop"` remove the texture so the value
is flat. Table keys apply to every material;
`[entity.material.per_material."<name>"]` or `."#<index>"` targets one
material. `describe_scene` lists each model's materials (index, name,
textures). toon / flat take `base_color` (+ texture drop) only. Colour,
roughness and metalness are animatable through param tracks (every
material of the model). Examples: `scenes/gltf/gltf-model-factors.toml`
(+ `-off`, `-toon`), `gltf-model-per-material.toml`,
`gltf-model-factor-tracks.toml`. Full reference: "StandardMaterial
scalars" -> "glTF models" in `docs/mechanisms.md`.
