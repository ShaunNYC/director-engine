//! Many point lights: the generic knobs behind a scene with tens to
//! hundreds of clustered point lights.
//!
//! Three layers, each independent and each off by default (a scene
//! that uses none of them parses to exactly the pre-existing lights
//! and renders byte-identically):
//!
//! * **Per-light knobs** on a `[[light]]` (`LightKeysDto`, flattened
//!   into the light table): `color`, `range` (Bevy
//!   `PointLight::range`, the cluster-assignment and falloff cut-off),
//!   `radius` (Bevy `PointLight::radius`, the spherical light size)
//!   and `shadow_priority`.
//! * **Compact declaration**: `count` + `placement` expands one
//!   `[[light]]` into `count` point lights — `line` (`step`), `grid`
//!   (`columns` + `grid_spacing`), `ring` (`ring_radius`,
//!   `ring_start_deg`) or `scatter` (`scatter_size`, seeded) — every
//!   layout centred on `position`. `intensity_variation` and
//!   `hue_variation` jitter each instance's intensity and hue from one
//!   SplitMix64 stream keyed on `seed`; every instance draws the same
//!   fixed number of values whichever knobs are on, so turning one
//!   knob on never moves another knob's draws.
//! * **The `[lighting]` table** (`LightingDto`): the point-light
//!   shadow budget (`max_shadowed_point_lights`, selection by
//!   `shadow_priority` then declaration order), the point shadow
//!   cubemap size (`PointLightShadowMap`), the camera's
//!   `ClusterConfig`, and the CPU-vs-GPU clustering switch with the
//!   GPU list capacities (`GlobalClusterSettings`).
//!
//! The light kind is a parameter of the resolve functions, not baked
//! into them: `resolve_point` handles the positioned kinds' shared
//! knobs, so a third positioned kind (spot) reuses it unchanged and
//! adds only its cone keys.

use bevy::light::cluster::{
    ClusterConfig, ClusterFarZMode, ClusterZConfig, GlobalClusterSettings,
};
use bevy::light::PointLightShadowMap;
use bevy::prelude::*;
use serde::Deserialize;

use crate::scene_file::FlexF32;

/// More shadow-casting point lights than this without an explicit
/// `[lighting] max_shadowed_point_lights` is a hard error: every
/// shadowed point light is a 6-face depth cubemap rendered every frame
/// (1024² by default — 24 MB per light), so an unbudgeted array would
/// silently cost gigabytes. 16 is above every shipped hand-written
/// scene (none has more than a handful of point lights).
pub const UNBUDGETED_SHADOW_LIMIT: usize = 16;

/// Upper bound on `count` (one `[[light]]` row).
pub const MAX_LIGHT_COUNT: u32 = 4096;
/// Upper bound on the cluster grid size, for both `cluster_mode =
/// "xyz"` (product of `cluster_dimensions`) and `"fixed_z"`
/// (`cluster_total`): 2^20 clusters.
pub const MAX_CLUSTERS: u32 = 1 << 20;
/// Upper bound on `gpu_z_slice_list_capacity` / `gpu_index_list_capacity`
/// (2^24 entries, 256x Bevy's default index-list capacity of 65536).
pub const MAX_GPU_LIST_CAPACITY: u32 = 1 << 24;

/// The per-light knobs, flattened into `[[light]]`. Every field is
/// optional; absent = the pre-existing behaviour (white, Bevy's
/// default range 20 / radius 0, one light, shadowed).
#[derive(Deserialize, Default, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
pub struct LightKeysDto {
    /// sRGB [r, g, b] 0..=255. Default white (the first light of an
    /// `[environment]` scene takes the preset sun colour instead, so
    /// `color` there is a hard error).
    #[serde(default)]
    pub color: Option<[u8; 3]>,
    /// Point, spot and rect lights: Bevy `range` in metres (light
    /// cut-off), > 0; default 20.
    #[serde(default)]
    pub range: Option<FlexF32>,
    /// Point and spot lights: Bevy `radius` in metres (the light's
    /// size: softer highlights, PCSS penumbra), >= 0; default 0.
    #[serde(default)]
    pub radius: Option<FlexF32>,
    /// Point and spot lights: number of instances this row expands to,
    /// 1..=4096, laid out by `placement` around `position`.
    #[serde(default)]
    pub count: Option<u32>,
    /// line | grid | ring | scatter. Required with count > 1.
    #[serde(default)]
    pub placement: Option<String>,
    /// line: offset between consecutive instances [x, y, z].
    #[serde(default)]
    pub step: Option<Vec<FlexF32>>,
    /// grid: instances per row (along X).
    #[serde(default)]
    pub columns: Option<u32>,
    /// grid: [x, z] spacing between columns / rows.
    #[serde(default)]
    pub grid_spacing: Option<Vec<FlexF32>>,
    /// ring: radius in the XZ plane, > 0.
    #[serde(default)]
    pub ring_radius: Option<FlexF32>,
    /// ring: angle of instance 0 in degrees (from +X towards +Z).
    #[serde(default)]
    pub ring_start_deg: Option<FlexF32>,
    /// ring, spot lights only: `true` turns each instance's cone axis
    /// about +Y by the yaw that points the ring's +X outward at that
    /// instance (the same rule as an entity row's `ring_align`).
    #[serde(default)]
    pub ring_align: Option<bool>,
    /// scatter: full extents [x, y, z] of the box instances are
    /// scattered in (uniform), centred on `position`.
    #[serde(default)]
    pub scatter_size: Option<Vec<FlexF32>>,
    /// Seed of the scatter / variation stream. Default 0.
    #[serde(default)]
    pub seed: Option<u64>,
    /// 0..=1: each instance's intensity is multiplied by a uniform
    /// draw in [1 - v, 1 + v].
    #[serde(default)]
    pub intensity_variation: Option<FlexF32>,
    /// 0..=180 degrees: each instance's hue is rotated by a uniform
    /// draw in [-v, +v] (HSV, saturation and value kept).
    #[serde(default)]
    pub hue_variation: Option<FlexF32>,
    /// Point lights: shadow-budget priority (higher keeps its shadow
    /// map first). Requires `[lighting] max_shadowed_point_lights`.
    #[serde(default)]
    pub shadow_priority: Option<i32>,
}

impl LightKeysDto {
    /// Names of the point-only keys that are set (for the
    /// directional-light refusal).
    fn positioned_only_keys(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        for (k, set) in [
            ("range", self.range.is_some()),
            ("radius", self.radius.is_some()),
            ("count", self.count.is_some()),
            ("placement", self.placement.is_some()),
            ("step", self.step.is_some()),
            ("columns", self.columns.is_some()),
            ("grid_spacing", self.grid_spacing.is_some()),
            ("ring_radius", self.ring_radius.is_some()),
            ("ring_start_deg", self.ring_start_deg.is_some()),
            ("ring_align", self.ring_align.is_some()),
            ("scatter_size", self.scatter_size.is_some()),
            ("seed", self.seed.is_some()),
            ("intensity_variation", self.intensity_variation.is_some()),
            ("hue_variation", self.hue_variation.is_some()),
            ("shadow_priority", self.shadow_priority.is_some()),
        ] {
            if set {
                v.push(k);
            }
        }
        v
    }

    /// Every key of this table that is set (for the non-PBR refusal).
    pub fn set_keys(&self) -> Vec<&'static str> {
        let mut v = self.positioned_only_keys();
        if self.color.is_some() {
            v.insert(0, "color");
        }
        v
    }

    /// The layout keys, for [`layout`].
    pub fn placement_keys(&self) -> PlacementKeys<'_> {
        PlacementKeys {
            placement: self.placement.as_deref(),
            step: self.step.as_deref(),
            columns: self.columns,
            grid_spacing: self.grid_spacing.as_deref(),
            ring_radius: self.ring_radius,
            ring_start_deg: self.ring_start_deg,
            ring_align: self.ring_align,
            scatter_size: self.scatter_size.as_deref(),
        }
    }

    pub fn has_intensity_variation(&self) -> bool {
        self.intensity_variation.map(|v| v.0 > 0.0).unwrap_or(false)
    }
}

/// Resolved per-light extras carried on `SceneLight`. `Default` is the
/// pre-existing light: white (or the preset sun colour), Bevy's
/// default range / radius, shadowed.
#[derive(Clone, Debug, PartialEq)]
pub struct LightExtras {
    /// sRGB 0..=1 after variation; `None` = the old colour rule.
    pub color: Option<[f32; 3]>,
    pub range: Option<f32>,
    pub radius: Option<f32>,
    pub shadow_priority: i32,
    /// Point lights: whether this light gets a shadow cubemap (the
    /// budget's verdict; `true` without a budget — the old behaviour).
    pub shadow_maps: bool,
    /// `(index, count)` of an expanded `count` row; `None` for a
    /// single declared light.
    pub instance: Option<(u32, u32)>,
}

impl Default for LightExtras {
    fn default() -> Self {
        Self {
            color: None,
            range: None,
            radius: None,
            shadow_priority: 0,
            shadow_maps: true,
            instance: None,
        }
    }
}

/// One resolved instance of a positioned light row.
#[derive(Clone, Debug)]
pub struct PositionedInstance {
    pub position: [f32; 3],
    /// `ring_align = true` (spot rows): the yaw about +Y, degrees, the
    /// instance's cone axis is turned by. `None` otherwise.
    pub align_yaw_deg: Option<f32>,
    pub intensity: f32,
    pub extras: LightExtras,
}

fn srgb_u8(c: [u8; 3]) -> [f32; 3] {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]
}

/// SplitMix64 step (same generator as `game.rs` / `particle_sim.rs`).
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Uniform in [0, 1) from the top 24 bits (exact in f32).
fn unit(state: &mut u64) -> f32 {
    (splitmix(state) >> 40) as f32 / (1u64 << 24) as f32
}

fn rgb_to_hsv(c: [f32; 3]) -> [f32; 3] {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == c[0] {
        60.0 * (((c[1] - c[2]) / d).rem_euclid(6.0))
    } else if max == c[1] {
        60.0 * ((c[2] - c[0]) / d + 2.0)
    } else {
        60.0 * ((c[0] - c[1]) / d + 4.0)
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    [h, s, max]
}

fn hsv_to_rgb(hsv: [f32; 3]) -> [f32; 3] {
    let [h, s, v] = hsv;
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m]
}

fn finite3(v: [f32; 3]) -> Option<[f32; 3]> {
    v.iter().all(|x| x.is_finite()).then_some(v)
}

/// A layout array key with exactly `N` values. TOML arrays are read as
/// lists so that a wrong length is an error naming the key instead of
/// the extra values being dropped (`grid_spacing = [x, 0, z]` would
/// otherwise read as `[x, 0]`).
fn exact<const N: usize>(key: &str, form: &str, v: Option<&[FlexF32]>) -> Result<Option<[f32; N]>, String> {
    let Some(v) = v else { return Ok(None) };
    if v.len() != N {
        return Err(format!("`{key}` takes {N} values {form}, got {}", v.len()));
    }
    Ok(Some(std::array::from_fn(|i| v[i].0)))
}

/// Validate a directional light's keys: only `color` applies.
pub fn resolve_directional(source: &str, keys: &LightKeysDto) -> Result<LightExtras, String> {
    if let Some(k) = keys.positioned_only_keys().first() {
        return Err(format!(
            "{source}: light kind \"directional\": `{k}` is only valid on a point light (a directional light has no position, range, radius or instances, and its shadow is the cascaded map, not the point-light budget) — remove it"
        ));
    }
    Ok(LightExtras {
        color: keys.color.map(srgb_u8),
        ..LightExtras::default()
    })
}

/// `[[light]] radius` (point / spot): finite and >= 0 metres. Shared by
/// [`resolve_point`] and by `param` tracks on `light.<name>.radius`.
pub fn radius_check(source: &str, kind: &str, r: f32) -> Result<f32, String> {
    if !r.is_finite() || r < 0.0 {
        return Err(format!(
            "{source}: light kind \"{kind}\": `radius` must be finite and >= 0 (metres), got {r}"
        ));
    }
    Ok(r)
}

/// The placement keys of one row, shared by `[[light]]` rows and
/// `[[entity]]` rows (WP-H1: one grammar, two consumers). Every field
/// is the raw authored value; [`layout`] validates them.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlacementKeys<'a> {
    pub placement: Option<&'a str>,
    pub step: Option<&'a [FlexF32]>,
    pub columns: Option<u32>,
    pub grid_spacing: Option<&'a [FlexF32]>,
    pub ring_radius: Option<FlexF32>,
    pub ring_start_deg: Option<FlexF32>,
    pub ring_align: Option<bool>,
    pub scatter_size: Option<&'a [FlexF32]>,
}

impl PlacementKeys<'_> {
    /// The layout keys that are set, in a fixed order (`placement`
    /// itself excluded).
    pub fn set_keys(&self) -> Vec<&'static str> {
        [
            ("step", self.step.is_some()),
            ("columns", self.columns.is_some()),
            ("grid_spacing", self.grid_spacing.is_some()),
            ("ring_radius", self.ring_radius.is_some()),
            ("ring_start_deg", self.ring_start_deg.is_some()),
            ("ring_align", self.ring_align.is_some()),
            ("scatter_size", self.scatter_size.is_some()),
        ]
        .into_iter()
        .filter_map(|(k, set)| set.then_some(k))
        .collect()
    }
}

/// One laid-out instance of a row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// Offset from the row's `position`.
    pub offset: [f32; 3],
    /// The instance's five draws from the row's SplitMix64 stream
    /// (keyed on `seed`), in [0, 1): 0..3 scatter x / y / z, 3 and 4
    /// the two variation draws (lights: intensity, hue; entities:
    /// scale, yaw). Drawn for every instance whatever is in use, so a
    /// light row and an entity row with the same `seed` and count get
    /// the same numbers.
    pub draws: [f32; 5],
    /// `ring_align = true`: the yaw in degrees (about +Y) that turns
    /// the instance's local +X to point away from the ring centre.
    pub align_yaw_deg: Option<f32>,
}

/// Lay out `count` instances (WP-H1: the layout behind both `[[light]]`
/// and `[[entity]]` rows). Every placement is centred on the row's
/// position: `line` + `step`, `grid` + `columns` + `grid_spacing` (rows
/// along +Z), `ring` + `ring_radius` (+ `ring_start_deg`, `ring_align`)
/// in the XZ plane, `scatter` + `scatter_size` (a uniform 3D box). Errors
/// are bare messages; the caller prefixes the row.
pub fn layout(count: u32, keys: &PlacementKeys, seed: u64) -> Result<Vec<Placed>, String> {
    let placement = keys.placement;
    // Placement-specific keys: each is required by its own placement
    // and a hard error on any other.
    let own: &[&str] = match placement {
        None => &[],
        Some("line") => &["step"],
        Some("grid") => &["columns", "grid_spacing"],
        Some("ring") => &["ring_radius", "ring_start_deg", "ring_align"],
        Some("scatter") => &["scatter_size"],
        Some(other) => {
            return Err(format!(
                "unknown placement {other:?}; valid placements: line, grid, ring, scatter"
            ))
        }
    };
    for k in keys.set_keys() {
        if !own.contains(&k) {
            return Err(format!(
                "`{k}` does not apply to placement {:?} — remove it",
                placement.unwrap_or("(none)")
            ));
        }
    }
    let step = exact::<3>("step", "[x, y, z]", keys.step)?;
    let grid_spacing = exact::<2>("grid_spacing", "[x, z]", keys.grid_spacing)?;
    let scatter_size = exact::<3>("scatter_size", "[x, y, z]", keys.scatter_size)?;
    // Layout offsets, every placement centred on `position`.
    let mut offsets: Vec<[f32; 3]> = Vec::with_capacity(count as usize);
    let mut ring_angles: Vec<f32> = Vec::new();
    match placement {
        None => offsets.push([0.0; 3]),
        Some("line") => {
            let Some(step) = step.and_then(finite3) else {
                return Err("placement \"line\" needs a finite `step = [x, y, z]` (offset between instances)".into());
            };
            let mid = (count - 1) as f32 * 0.5;
            for i in 0..count {
                let t = i as f32 - mid;
                offsets.push([step[0] * t, step[1] * t, step[2] * t]);
            }
        }
        Some("grid") => {
            let Some(cols) = keys.columns else {
                return Err("placement \"grid\" needs `columns` (instances per row)".into());
            };
            if cols == 0 || cols > count {
                return Err(format!("`columns` must be 1..=count ({count}), got {cols}"));
            }
            let Some(sp) = grid_spacing else {
                return Err("placement \"grid\" needs `grid_spacing = [x, z]`".into());
            };
            let (sx, sz) = (sp[0], sp[1]);
            if !sx.is_finite() || !sz.is_finite() {
                return Err("`grid_spacing` must be finite".into());
            }
            let rows = count.div_ceil(cols);
            let (cmid, rmid) = ((cols - 1) as f32 * 0.5, (rows - 1) as f32 * 0.5);
            for i in 0..count {
                let (c, r) = (i % cols, i / cols);
                offsets.push([(c as f32 - cmid) * sx, 0.0, (r as f32 - rmid) * sz]);
            }
        }
        Some("ring") => {
            let Some(rr) = keys.ring_radius.map(|v| v.0) else {
                return Err("placement \"ring\" needs `ring_radius`".into());
            };
            if !rr.is_finite() || rr <= 0.0 {
                return Err(format!("`ring_radius` must be finite and > 0, got {rr}"));
            }
            let start = keys.ring_start_deg.map(|v| v.0).unwrap_or(0.0);
            if !start.is_finite() {
                return Err("`ring_start_deg` must be finite".into());
            }
            if keys.ring_align == Some(false) {
                return Err("`ring_align = false` is the default (instances keep their own orientation) — remove it".into());
            }
            for i in 0..count {
                let deg = start + 360.0 * i as f32 / count as f32;
                let a = deg.to_radians();
                offsets.push([rr * a.cos(), 0.0, rr * a.sin()]);
                ring_angles.push(deg);
            }
        }
        Some("scatter") => {
            let Some(size) = scatter_size.and_then(finite3) else {
                return Err("placement \"scatter\" needs a finite `scatter_size = [x, y, z]` (box full extents)".into());
            };
            if size.iter().any(|s| *s < 0.0) || size.iter().all(|s| *s == 0.0) {
                return Err(format!(
                    "`scatter_size` components must be >= 0 with at least one > 0, got {size:?}"
                ));
            }
            // Offsets are filled below from the shared stream.
            offsets.resize(count as usize, [0.0; 3]);
        }
        Some(_) => unreachable!("placement validated above"),
    }
    let scatter = placement == Some("scatter");
    let size = scatter_size.and_then(finite3).unwrap_or([0.0; 3]);
    let align = keys.ring_align == Some(true);
    let mut state = seed;
    let mut out = Vec::with_capacity(count as usize);
    for (i, off) in offsets.into_iter().enumerate() {
        // Five draws per instance, always, in this order.
        let d = [
            unit(&mut state),
            unit(&mut state),
            unit(&mut state),
            unit(&mut state),
            unit(&mut state),
        ];
        let off = if scatter {
            [
                (d[0] - 0.5) * size[0],
                (d[1] - 0.5) * size[1],
                (d[2] - 0.5) * size[2],
            ]
        } else {
            off
        };
        out.push(Placed {
            offset: off,
            draws: d,
            align_yaw_deg: align.then(|| -ring_angles[i]),
        });
    }
    Ok(out)
}

/// Resolve a positioned light row (`kind` names it in errors: "point";
/// a future "spot" shares every key here) into its instances.
pub fn resolve_point(
    source: &str,
    kind: &str,
    position: [f32; 3],
    intensity: f32,
    keys: &LightKeysDto,
) -> Result<Vec<PositionedInstance>, String> {
    let err = |msg: String| Err(format!("{source}: light kind \"{kind}\": {msg}"));
    let range = keys.range.map(|v| v.0);
    if let Some(r) = range {
        if !r.is_finite() || r <= 0.0 {
            return err(format!("`range` must be finite and > 0 (metres), got {r}"));
        }
    }
    let radius = keys.radius.map(|v| v.0);
    if let Some(r) = radius {
        radius_check(source, kind, r)?;
    }
    let count = keys.count.unwrap_or(1);
    if count == 0 || count > MAX_LIGHT_COUNT {
        return err(format!("`count` must be 1..={MAX_LIGHT_COUNT}, got {count}"));
    }
    let placement = keys.placement.as_deref();
    if count > 1 && placement.is_none() {
        return err(format!(
            "`count = {count}` needs `placement` (line, grid, ring or scatter) to lay the instances out"
        ));
    }
    if count == 1 && placement.is_some() {
        return err(
            "`placement` needs `count` > 1 (one light has nothing to lay out) — set count or remove placement".into(),
        );
    }
    if keys.ring_align.is_some() && kind != "spot" {
        return err(
            "`ring_align` turns each instance's orientation to face out of the ring; a point light has no orientation (it shines in every direction) — remove it, or use kind = \"spot\"".into(),
        );
    }
    let iv = keys.intensity_variation.map(|v| v.0).unwrap_or(0.0);
    if !iv.is_finite() || !(0.0..=1.0).contains(&iv) {
        return err(format!("`intensity_variation` must be in 0..=1, got {iv}"));
    }
    let hv = keys.hue_variation.map(|v| v.0).unwrap_or(0.0);
    if !hv.is_finite() || !(0.0..=180.0).contains(&hv) {
        return err(format!("`hue_variation` must be in 0..=180 degrees, got {hv}"));
    }
    let base = keys.color.map(srgb_u8);
    let base_hsv = rgb_to_hsv(base.unwrap_or([1.0, 1.0, 1.0]));
    if hv > 0.0 && base_hsv[1] == 0.0 {
        return err(
            "`hue_variation` needs a saturated `color` (a grey or white light has no hue to rotate) — set color or remove hue_variation".into(),
        );
    }
    let random_used = iv > 0.0 || hv > 0.0 || placement == Some("scatter");
    if keys.seed.is_some() && !random_used {
        return err(
            "`seed` only feeds placement = \"scatter\", intensity_variation and hue_variation; none is in use — remove it".into(),
        );
    }

    let placed = match layout(count, &keys.placement_keys(), keys.seed.unwrap_or(0)) {
        Ok(p) => p,
        Err(m) => return err(m),
    };
    let mut out = Vec::with_capacity(count as usize);
    for (i, p) in placed.into_iter().enumerate() {
        let (off, d) = (p.offset, p.draws);
        let inten = intensity * (1.0 + iv * (2.0 * d[3] - 1.0));
        let color = if hv > 0.0 {
            let mut hsv = base_hsv;
            hsv[0] += hv * (2.0 * d[4] - 1.0);
            Some(hsv_to_rgb(hsv))
        } else {
            base
        };
        let pos = [position[0] + off[0], position[1] + off[1], position[2] + off[2]];
        if pos.iter().any(|v| !v.is_finite()) {
            return err(format!(
                "instance {i} of {count} lands at a non-finite position {pos:?}: the layout ({}) overflows f32 — use a smaller step / grid_spacing / ring_radius / scatter_size",
                placement.unwrap_or("none")
            ));
        }
        out.push(PositionedInstance {
            position: pos,
            align_yaw_deg: p.align_yaw_deg,
            intensity: inten,
            extras: LightExtras {
                color,
                range,
                radius,
                shadow_priority: keys.shadow_priority.unwrap_or(0),
                shadow_maps: true,
                instance: (count > 1).then_some((i as u32, count)),
            },
        });
    }
    Ok(out)
}

/// The `[lighting]` table. Unknown keys are hard errors.
#[derive(Deserialize, Default, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LightingDto {
    /// Point-light shadow budget: at most this many point lights get a
    /// shadow cubemap. Absent = every point light is shadowed (the old
    /// behaviour), refused above `UNBUDGETED_SHADOW_LIMIT`.
    #[serde(default)]
    pub max_shadowed_point_lights: Option<u32>,
    /// Bevy `PointLightShadowMap::size`: a power of two in 64..=4096.
    /// Absent = Bevy's 1024.
    #[serde(default)]
    pub point_shadow_map_size: Option<u32>,
    /// "cpu" | "gpu". Absent = the device default (GPU clustering when
    /// compute shaders are available).
    #[serde(default)]
    pub clustering: Option<String>,
    /// GPU clustering initial list capacities (Bevy
    /// `GlobalClusterGpuSettings`). Not valid with clustering = "cpu".
    #[serde(default)]
    pub gpu_z_slice_list_capacity: Option<u32>,
    #[serde(default)]
    pub gpu_index_list_capacity: Option<u32>,
    /// Camera `ClusterConfig`: "fixed_z" | "xyz" | "single" | "none".
    /// Absent = Bevy's default (FixedZ total 4096, 24 slices).
    #[serde(default)]
    pub cluster_mode: Option<String>,
    /// fixed_z: total cluster count.
    #[serde(default)]
    pub cluster_total: Option<u32>,
    /// fixed_z: number of Z slices.
    #[serde(default)]
    pub cluster_z_slices: Option<u32>,
    /// xyz: [x, y, z] cluster grid.
    #[serde(default)]
    pub cluster_dimensions: Option<[u32; 3]>,
    /// fixed_z / xyz: far plane of the first depth slice.
    #[serde(default)]
    pub cluster_first_slice_depth: Option<FlexF32>,
    /// fixed_z / xyz: constant far Z of the last slice. Absent = the
    /// farthest clusterable light (Bevy `MaxClusterableObjectRange`).
    #[serde(default)]
    pub cluster_far_z: Option<FlexF32>,
    /// fixed_z / xyz: let Bevy shrink X/Y when the index list would
    /// overflow. Default true (Bevy's default).
    #[serde(default)]
    pub cluster_dynamic_resizing: Option<bool>,
    /// WP-G: colour of the flat ambient light (Bevy `AmbientLight::color`
    /// on the camera), sRGB. Absent = white. Works with or without an
    /// `[environment]` preset.
    #[serde(default)]
    pub ambient_color: Option<[u8; 3]>,
    /// WP-G: brightness of the flat ambient light in cd/m² (Bevy
    /// `AmbientLight::brightness`), finite and >= 0. Absent = the
    /// preset's ambient brightness, or Bevy's default 80 without a
    /// preset (or under `[gi]`). 0 = no flat ambient light.
    #[serde(default)]
    pub ambient_brightness: Option<FlexF32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clustering {
    Cpu,
    Gpu {
        z_slice_list_capacity: Option<u32>,
        index_list_capacity: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClusterMode {
    None,
    Single,
    FixedZ { total: u32, z_slices: u32 },
    Xyz { dimensions: [u32; 3] },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClusterSettings {
    pub mode: ClusterMode,
    pub first_slice_depth: f32,
    pub far_z: Option<f32>,
    pub dynamic_resizing: bool,
}

impl ClusterSettings {
    pub fn component(&self) -> ClusterConfig {
        let z_config = ClusterZConfig {
            first_slice_depth: self.first_slice_depth,
            far_z_mode: match self.far_z {
                Some(z) => ClusterFarZMode::Constant(z),
                None => ClusterFarZMode::MaxClusterableObjectRange,
            },
        };
        match self.mode {
            ClusterMode::None => ClusterConfig::None,
            ClusterMode::Single => ClusterConfig::Single,
            ClusterMode::FixedZ { total, z_slices } => ClusterConfig::FixedZ {
                total,
                z_slices,
                z_config,
                dynamic_resizing: self.dynamic_resizing,
            },
            ClusterMode::Xyz { dimensions } => ClusterConfig::XYZ {
                dimensions: UVec3::from_array(dimensions),
                z_config,
                dynamic_resizing: self.dynamic_resizing,
            },
        }
    }
}

/// Resolved `[lighting]`. `None` on `ParsedScene` = no table.
#[derive(Clone, Debug, PartialEq)]
pub struct LightingSettings {
    pub max_shadowed_point_lights: Option<u32>,
    pub point_shadow_map_size: Option<u32>,
    pub clustering: Option<Clustering>,
    pub cluster: Option<ClusterSettings>,
    /// Point lights the budget turned off (filled by `apply_shadow_budget`).
    pub shadows_dropped: usize,
    /// WP-G: `ambient_color` (sRGB), `None` = not set.
    pub ambient_color: Option<[u8; 3]>,
    /// WP-G: `ambient_brightness`, `None` = not set.
    pub ambient_brightness: Option<f32>,
}

impl LightingSettings {
    /// WP-G: true when the scene sets the flat ambient light itself.
    pub fn sets_ambient(&self) -> bool {
        self.ambient_color.is_some() || self.ambient_brightness.is_some()
    }
}

/// Bevy 0.20.1's `GlobalAmbientLight::default().brightness`: the flat
/// ambient every camera without an `AmbientLight` component gets
/// (`bevy_light/src/ambient_light.rs`).
pub const BEVY_DEFAULT_AMBIENT_BRIGHTNESS: f32 = 80.0;

pub fn resolve_lighting(source: &str, dto: &LightingDto) -> Result<LightingSettings, String> {
    let err = |msg: String| Err(format!("{source}: [lighting] {msg}"));
    if let Some(s) = dto.point_shadow_map_size {
        if !(64..=4096).contains(&s) || !s.is_power_of_two() {
            return err(format!(
                "point_shadow_map_size must be a power of two in 64..=4096, got {s}"
            ));
        }
    }
    let gpu_caps = dto.gpu_z_slice_list_capacity.is_some() || dto.gpu_index_list_capacity.is_some();
    for (k, v) in [
        ("gpu_z_slice_list_capacity", dto.gpu_z_slice_list_capacity),
        ("gpu_index_list_capacity", dto.gpu_index_list_capacity),
    ] {
        if v == Some(0) {
            return err(format!("{k} must be >= 1"));
        }
        if let Some(v) = v {
            if v > MAX_GPU_LIST_CAPACITY {
                return err(format!(
                    "{k} must be <= {MAX_GPU_LIST_CAPACITY} (a GPU list of that many entries is already far past any scene's need; Bevy grows the list itself), got {v}"
                ));
            }
        }
    }
    let clustering = match dto.clustering.as_deref() {
        None if gpu_caps => {
            return err(
                "gpu_z_slice_list_capacity / gpu_index_list_capacity need clustering = \"gpu\" (the capacities only exist on the GPU clustering path)".into(),
            )
        }
        None => None,
        Some("cpu") if gpu_caps => {
            return err(
                "gpu_z_slice_list_capacity / gpu_index_list_capacity contradict clustering = \"cpu\" — remove them or use clustering = \"gpu\"".into(),
            )
        }
        Some("cpu") => Some(Clustering::Cpu),
        Some("gpu") => Some(Clustering::Gpu {
            z_slice_list_capacity: dto.gpu_z_slice_list_capacity,
            index_list_capacity: dto.gpu_index_list_capacity,
        }),
        Some(other) => return err(format!("clustering {other:?} is not valid; use \"cpu\" or \"gpu\"")),
    };

    let any_cluster_key = dto.cluster_total.is_some()
        || dto.cluster_z_slices.is_some()
        || dto.cluster_dimensions.is_some()
        || dto.cluster_first_slice_depth.is_some()
        || dto.cluster_far_z.is_some()
        || dto.cluster_dynamic_resizing.is_some();
    let cluster = match dto.cluster_mode.as_deref() {
        None if any_cluster_key => {
            return err("cluster_* keys need cluster_mode (\"fixed_z\" or \"xyz\")".into())
        }
        None => None,
        Some(m @ ("none" | "single")) => {
            if any_cluster_key {
                return err(format!(
                    "cluster_mode = {m:?} takes no cluster_* keys (there is no grid to configure) — remove them"
                ));
            }
            Some(ClusterSettings {
                mode: if m == "none" { ClusterMode::None } else { ClusterMode::Single },
                first_slice_depth: 5.0,
                far_z: None,
                dynamic_resizing: true,
            })
        }
        Some(m @ ("fixed_z" | "xyz")) => {
            let mode = if m == "fixed_z" {
                if dto.cluster_dimensions.is_some() {
                    return err("cluster_dimensions is for cluster_mode = \"xyz\"; fixed_z uses cluster_total + cluster_z_slices".into());
                }
                let total = dto.cluster_total.unwrap_or(4096);
                let z_slices = dto.cluster_z_slices.unwrap_or(24);
                if total > MAX_CLUSTERS {
                    return err(format!(
                        "cluster_total must be <= {MAX_CLUSTERS} (the same cluster budget as cluster_mode = \"xyz\"), got {total}"
                    ));
                }
                if total == 0 || z_slices == 0 || z_slices > total {
                    return err(format!(
                        "fixed_z needs cluster_total >= 1 and 1 <= cluster_z_slices <= cluster_total, got total {total}, z_slices {z_slices}"
                    ));
                }
                ClusterMode::FixedZ { total, z_slices }
            } else {
                if dto.cluster_total.is_some() || dto.cluster_z_slices.is_some() {
                    return err("cluster_total / cluster_z_slices are for cluster_mode = \"fixed_z\"; xyz uses cluster_dimensions".into());
                }
                let Some(d) = dto.cluster_dimensions else {
                    return err("cluster_mode = \"xyz\" needs cluster_dimensions = [x, y, z]".into());
                };
                if d.iter().any(|v| *v == 0) || d.iter().map(|v| *v as u64).product::<u64>() > MAX_CLUSTERS as u64 {
                    return err(format!(
                        "cluster_dimensions must be >= 1 each with at most 1048576 clusters in total, got {d:?}"
                    ));
                }
                ClusterMode::Xyz { dimensions: d }
            };
            let first = dto.cluster_first_slice_depth.map(|v| v.0).unwrap_or(5.0);
            if !first.is_finite() || first <= 0.0 {
                return err(format!("cluster_first_slice_depth must be finite and > 0, got {first}"));
            }
            let far_z = dto.cluster_far_z.map(|v| v.0);
            if let Some(z) = far_z {
                if !z.is_finite() || z <= first {
                    return err(format!(
                        "cluster_far_z must be finite and > cluster_first_slice_depth ({first}), got {z}"
                    ));
                }
            }
            Some(ClusterSettings {
                mode,
                first_slice_depth: first,
                far_z,
                dynamic_resizing: dto.cluster_dynamic_resizing.unwrap_or(true),
            })
        }
        Some(other) => {
            return err(format!(
                "cluster_mode {other:?} is not valid; use \"fixed_z\", \"xyz\", \"single\" or \"none\""
            ))
        }
    };
    let ambient_brightness = dto.ambient_brightness.map(|v| v.0);
    if let Some(b) = ambient_brightness {
        if !b.is_finite() || b < 0.0 {
            return err(format!("ambient_brightness must be finite and >= 0 (cd/m²), got {b}"));
        }
    }
    Ok(LightingSettings {
        ambient_color: dto.ambient_color,
        ambient_brightness,
        max_shadowed_point_lights: dto.max_shadowed_point_lights,
        point_shadow_map_size: dto.point_shadow_map_size,
        clustering,
        cluster,
        shadows_dropped: 0,
    })
}

/// The shadow-budget rule. `lights` is every point light in final
/// declaration order (`(shadow_priority, &mut shadow_maps)`).
/// Without a budget every light keeps its shadow map, and more than
/// `UNBUDGETED_SHADOW_LIMIT` is a hard error. With a budget `n`, the
/// lights are ranked by `shadow_priority` (higher first), ties by
/// declaration order (earlier first); the first `n` keep their shadow
/// maps and the rest render unshadowed. Returns how many were dropped.
pub fn apply_shadow_budget(
    source: &str,
    budget: Option<u32>,
    lights: &mut [(i32, &mut bool)],
) -> Result<usize, String> {
    let Some(n) = budget else {
        if lights.len() > UNBUDGETED_SHADOW_LIMIT {
            return Err(format!(
                "{source}: {} point lights would each render a shadow cubemap (more than {UNBUDGETED_SHADOW_LIMIT} — every shadowed point light renders 6 depth faces per frame); set [lighting] max_shadowed_point_lights to choose how many keep shadows (ranked by shadow_priority, then declaration order)",
                lights.len()
            ));
        }
        return Ok(0);
    };
    let mut order: Vec<usize> = (0..lights.len()).collect();
    // Stable sort: equal priorities keep declaration order.
    order.sort_by_key(|&i| std::cmp::Reverse(lights[i].0));
    let mut dropped = 0;
    for (rank, &i) in order.iter().enumerate() {
        let keep = (rank as u32) < n;
        *lights[i].1 = keep;
        if !keep {
            dropped += 1;
        }
    }
    Ok(dropped)
}

/// Spawn-time application of `[lighting]`: the point shadow map size
/// resource, the camera's `ClusterConfig`, and the clustering path.
pub fn apply_lighting(commands: &mut Commands, cam: Entity, settings: &LightingSettings) {
    if let Some(size) = settings.point_shadow_map_size {
        commands.insert_resource(PointLightShadowMap { size: size as usize });
    }
    if let Some(c) = settings.cluster {
        commands.entity(cam).insert(c.component());
    }
    if settings.shadows_dropped > 0 {
        eprintln!(
            "lighting: shadow budget {}: {} point light(s) render without a shadow map (lowest shadow_priority first, then latest declared)",
            settings.max_shadowed_point_lights.unwrap_or(0),
            settings.shadows_dropped
        );
    }
    if let Some(mode) = settings.clustering {
        commands.queue(move |world: &mut World| {
            let Some(mut g) = world.get_resource_mut::<GlobalClusterSettings>() else {
                eprintln!("lighting: no GlobalClusterSettings resource; `clustering` has no effect on this renderer");
                return;
            };
            match mode {
                Clustering::Cpu => g.gpu_clustering = None,
                Clustering::Gpu {
                    z_slice_list_capacity,
                    index_list_capacity,
                } => match g.gpu_clustering.as_mut() {
                    Some(gpu) => {
                        if let Some(z) = z_slice_list_capacity {
                            gpu.initial_z_slice_list_capacity = z as usize;
                        }
                        if let Some(i) = index_list_capacity {
                            gpu.initial_index_list_capacity = i as usize;
                        }
                    }
                    None => {
                        eprintln!(
                            "lighting: clustering = \"gpu\" requested but this device does not support GPU clustering; using CPU clustering"
                        );
                    }
                },
            }
        });
    }
}

/// `describe_scene` JSON for one light's extras.
pub fn describe(e: &LightExtras) -> serde_json::Value {
    serde_json::json!({
        "color": e.color,
        "range": e.range,
        "radius": e.radius,
        "shadow_priority": e.shadow_priority,
        "shadow_maps": e.shadow_maps,
        "instance": e.instance.map(|(i, n)| serde_json::json!({ "index": i, "count": n })),
    })
}

/// `describe_scene` JSON for `[lighting]`.
pub fn describe_lighting(s: &LightingSettings) -> serde_json::Value {
    serde_json::json!({
        "max_shadowed_point_lights": s.max_shadowed_point_lights,
        "point_shadow_map_size": s.point_shadow_map_size,
        "clustering": s.clustering.map(|c| match c { Clustering::Cpu => "cpu", Clustering::Gpu { .. } => "gpu" }),
        "cluster_mode": s.cluster.map(|c| match c.mode {
            ClusterMode::None => "none",
            ClusterMode::Single => "single",
            ClusterMode::FixedZ { .. } => "fixed_z",
            ClusterMode::Xyz { .. } => "xyz",
        }),
        "shadows_dropped": s.shadows_dropped,
        "ambient_color": s.ambient_color,
        "ambient_brightness": s.ambient_brightness,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(toml_src: &str) -> LightKeysDto {
        toml::from_str(toml_src).expect("keys parse")
    }

    #[test]
    fn single_light_defaults_are_the_old_light() {
        let v = resolve_point("t", "point", [1.0, 2.0, 3.0], 600.0, &LightKeysDto::default()).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].position, [1.0, 2.0, 3.0]);
        assert_eq!(v[0].intensity, 600.0);
        assert_eq!(v[0].extras, LightExtras::default());
    }

    #[test]
    fn line_grid_ring_are_centred() {
        let line = resolve_point("t", "point", [0.0; 3], 1.0, &keys("count = 3\nplacement = \"line\"\nstep = [2, 0, 0]")).unwrap();
        let xs: Vec<f32> = line.iter().map(|l| l.position[0]).collect();
        assert_eq!(xs, vec![-2.0, 0.0, 2.0]);
        let grid = resolve_point("t", "point", [0.0; 3], 1.0, &keys("count = 4\nplacement = \"grid\"\ncolumns = 2\ngrid_spacing = [2, 4]")).unwrap();
        let p: Vec<[f32; 3]> = grid.iter().map(|l| l.position).collect();
        assert_eq!(p, vec![[-1.0, 0.0, -2.0], [1.0, 0.0, -2.0], [-1.0, 0.0, 2.0], [1.0, 0.0, 2.0]]);
        let ring = resolve_point("t", "point", [0.0, 1.0, 0.0], 1.0, &keys("count = 4\nplacement = \"ring\"\nring_radius = 3")).unwrap();
        assert!((ring[0].position[0] - 3.0).abs() < 1e-6 && ring[0].position[1] == 1.0);
        assert!((ring[1].position[2] - 3.0).abs() < 1e-5);
        assert_eq!(ring[3].extras.instance, Some((3, 4)));
    }

    #[test]
    fn scatter_is_seeded_and_bounded() {
        let k = keys("count = 50\nplacement = \"scatter\"\nscatter_size = [10, 2, 6]\nseed = 7");
        let a = resolve_point("t", "point", [0.0; 3], 1.0, &k).unwrap();
        let b = resolve_point("t", "point", [0.0; 3], 1.0, &k).unwrap();
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x.position, y.position);
            assert!(x.position[0].abs() <= 5.0 && x.position[1].abs() <= 1.0 && x.position[2].abs() <= 3.0);
        }
        let c = resolve_point("t", "point", [0.0; 3], 1.0, &keys("count = 50\nplacement = \"scatter\"\nscatter_size = [10, 2, 6]\nseed = 8")).unwrap();
        assert_ne!(a[0].position, c[0].position);
    }

    #[test]
    fn variation_is_bounded_and_independent_of_other_knobs() {
        let only_i = resolve_point("t", "point", [0.0; 3], 100.0, &keys("count = 20\nplacement = \"line\"\nstep = [1, 0, 0]\nintensity_variation = 0.5\nseed = 3\ncolor = [255, 0, 0]")).unwrap();
        let both = resolve_point("t", "point", [0.0; 3], 100.0, &keys("count = 20\nplacement = \"line\"\nstep = [1, 0, 0]\nintensity_variation = 0.5\nhue_variation = 40\nseed = 3\ncolor = [255, 0, 0]")).unwrap();
        for (a, b) in only_i.iter().zip(&both) {
            assert!(a.intensity >= 50.0 && a.intensity <= 150.0);
            assert_eq!(a.intensity, b.intensity, "hue knob must not move intensity draws");
            assert_eq!(a.extras.color, Some([1.0, 0.0, 0.0]));
            let hsv = rgb_to_hsv(b.extras.color.unwrap());
            let dh = if hsv[0] > 180.0 { hsv[0] - 360.0 } else { hsv[0] };
            assert!(dh.abs() <= 40.0 + 1e-3, "hue {dh}");
        }
        assert!(both.iter().any(|l| l.extras.color != Some([1.0, 0.0, 0.0])));
    }

    #[test]
    fn contradictions_are_errors() {
        for src in [
            "count = 3",
            "placement = \"line\"\nstep = [1, 0, 0]",
            "count = 3\nplacement = \"line\"",
            "count = 3\nplacement = \"line\"\nstep = [1, 0, 0]\nring_radius = 2",
            "count = 3\nplacement = \"spiral\"",
            "count = 3\nplacement = \"grid\"\ncolumns = 4\ngrid_spacing = [1, 1]",
            "hue_variation = 10",
            "seed = 4",
            "range = 0",
            "radius = -1",
            "count = 0",
            "intensity_variation = 2",
        ] {
            assert!(resolve_point("t", "point", [0.0; 3], 1.0, &keys(src)).is_err(), "{src}");
        }
        assert!(resolve_directional("t", &keys("range = 4")).is_err());
        assert!(resolve_directional("t", &keys("color = [255, 200, 100]")).is_ok());
        // Layouts that overflow f32 (each key finite on its own).
        for src in [
            "count = 4000\nplacement = \"line\"\nstep = [3e37, 0, 0]",
            "count = 400\nplacement = \"grid\"\ncolumns = 20\ngrid_spacing = [3e37, 1]",
            "count = 50\nplacement = \"scatter\"\nscatter_size = [3e38, 1, 1]\nseed = 1",
        ] {
            let e = resolve_point("t", "point", [3e38, 0.0, 0.0], 1.0, &keys(src)).unwrap_err();
            assert!(e.contains("non-finite position"), "{src}: {e}");
        }
    }

    #[test]
    fn shadow_budget_ranks_by_priority_then_order() {
        let mut flags = [true; 5];
        let prios = [0, 2, 0, 1, 2];
        {
            let mut v: Vec<(i32, &mut bool)> = prios.iter().copied().zip(flags.iter_mut()).collect();
            let dropped = apply_shadow_budget("t", Some(3), &mut v).unwrap();
            assert_eq!(dropped, 2);
        }
        assert_eq!(flags, [false, true, false, true, true]);
        let mut many = vec![true; UNBUDGETED_SHADOW_LIMIT + 1];
        let mut v: Vec<(i32, &mut bool)> = many.iter_mut().map(|b| (0, b)).collect();
        assert!(apply_shadow_budget("t", None, &mut v).is_err());
    }

    const HEAD: &str = "name = \"t\"\nstyle = \"pbr\"\nduration_frames = 1\nwidth = 64\nheight = 36\n";

    fn parse(body: &str) -> Result<crate::scene_file::ParsedScene, String> {
        crate::scene_file::parse_scene_text(&format!("{HEAD}{body}"), "t.toml")
    }

    #[test]
    fn scene_level_rules() {
        // Expansion + budget through the real parser.
        let p = parse(
            "[lighting]\nmax_shadowed_point_lights = 2\n\
             [[light]]\nkind = \"point\"\nposition = [0, 2, 0]\nintensity = 10\ncount = 30\nplacement = \"line\"\nstep = [1, 0, 0]\n\
             [[light]]\nkind = \"point\"\nposition = [0, 3, 0]\nintensity = 10\nshadow_priority = 1\n",
        )
        .unwrap();
        assert_eq!(p.lights.len(), 31);
        let shadowed: Vec<usize> = p.lights.iter().enumerate().filter(|(_, l)| l.extras.shadow_maps).map(|(i, _)| i).collect();
        assert_eq!(shadowed, vec![0, 30]);
        assert_eq!(p.lighting.unwrap().shadows_dropped, 29);
        // Old scenes: no extras, every point light shadowed.
        let old = parse("[[light]]\nkind = \"point\"\nposition = [4, 8, 4]\nintensity = 600\n").unwrap();
        assert_eq!(old.lights[0].extras, LightExtras::default());
        assert!(old.lighting.is_none());
        for (body, needle) in [
            ("[[light]]\nkind = \"point\"\nposition = [0, 2, 0]\nintensity = 10\ncount = 20\nplacement = \"line\"\nstep = [1, 0, 0]\n", "max_shadowed_point_lights"),
            ("[[light]]\nkind = \"point\"\nposition = [0, 2, 0]\nintensity = 10\nshadow_priority = 3\n", "shadow_priority"),
            ("[[light]]\nkind = \"point\"\nposition = [0, 2, 0]\nintensity = 10\nrnage = 3\n", "unknown key \"rnage\""),
            ("[[light]]\nkind = \"directional\"\ndirection = [0, -1, 0]\nintensity = 10\nrange = 3\n", "only valid on a point light"),
            ("[environment]\npreset = \"night\"\n[[light]]\nkind = \"point\"\nposition = [0, 2, 0]\nintensity = 10\ncolor = [255, 0, 0]\n", "preset's sun colour"),
            ("[environment]\npreset = \"night\"\n[[light]]\nkind = \"point\"\nposition = [0, 2, 0]\nintensity = 10\ncount = 2\nplacement = \"line\"\nstep = [1, 0, 0]\n", "cannot be a `count` row"),
            ("[[light]]\nkind = \"point\"\nposition = [0, 2, 0]\nintensity = 10\nintensity_variation = 0.2\nseed = 1\n[[track]]\nkind = \"scalar\"\ntarget = \"key_light\"\n[[track.keyframes]]\nframe = 0\nvalue = 5.0\n", "intensity_variation"),
        ] {
            let e = parse(body).err().unwrap_or_else(|| panic!("expected error for {body}"));
            assert!(e.contains(needle), "{e}");
        }
        // WP9: toon / flat take the per-light keys (they switch the
        // light loop on); wire's unlit faces refuse them.
        let light = "[[light]]\nkind = \"point\"\nposition = [0, 2, 0]\nintensity = 10\nrange = 4\n";
        for style in ["toon", "flat"] {
            let p = crate::scene_file::parse_scene_text(
                &format!("{}{light}", HEAD.replace("pbr", style)),
                "t.toml",
            )
            .unwrap_or_else(|e| panic!("{style}: {e}"));
            assert!(p.style_params.light_loop, "{style}");
            assert_eq!(p.lights[0].extras.range, Some(4.0));
        }
        let wire = crate::scene_file::parse_scene_text(
            &format!("{}{light}", HEAD.replace("pbr", "wire")),
            "t.toml",
        );
        assert!(wire.unwrap_err().contains("does not apply to style \"wire\""));
        // Plain lights keep toon on the key-light path; `lights = "scene"`
        // opts in explicitly.
        let plain = "[[light]]\nkind = \"point\"\nposition = [0, 2, 0]\nintensity = 10\n";
        let p = crate::scene_file::parse_scene_text(&format!("{}{plain}", HEAD.replace("pbr", "toon")), "t.toml").unwrap();
        assert!(!p.style_params.light_loop);
        let p = crate::scene_file::parse_scene_text(
            &format!("{}{plain}[style-params]\nlights = \"scene\"\n", HEAD.replace("pbr", "toon")),
            "t.toml",
        )
        .unwrap();
        assert!(p.style_params.light_loop);
        // pbr ignores the knob, like every [style-params] knob.
        let p = crate::scene_file::parse_scene_text(
            &format!("{}{plain}[style-params]\nlights = \"scene\"\n", HEAD),
            "t.toml",
        )
        .unwrap();
        assert!(!p.style_params.light_loop);
        let e = crate::scene_file::parse_scene_text(
            &format!("{}{plain}[style-params]\nlights = \"all\"\n", HEAD.replace("pbr", "toon")),
            "t.toml",
        )
        .unwrap_err();
        assert!(e.contains("[style-params] lights must be \"key\"") && e.contains("\"all\""), "{e}");
    }

    #[test]
    fn lighting_table_validation() {
        let ok: LightingDto = toml::from_str("max_shadowed_point_lights = 4\npoint_shadow_map_size = 512\nclustering = \"cpu\"\ncluster_mode = \"fixed_z\"\ncluster_total = 2048\ncluster_z_slices = 16").unwrap();
        let s = resolve_lighting("t", &ok).unwrap();
        assert_eq!(s.clustering, Some(Clustering::Cpu));
        assert!(matches!(s.cluster.unwrap().component(), ClusterConfig::FixedZ { total: 2048, z_slices: 16, .. }));
        for bad in [
            "point_shadow_map_size = 1000",
            "clustering = \"cpu\"\ngpu_index_list_capacity = 100",
            "gpu_index_list_capacity = 100",
            "cluster_total = 100",
            "cluster_mode = \"single\"\ncluster_total = 10",
            "cluster_mode = \"xyz\"",
            "cluster_mode = \"fixed_z\"\ncluster_dimensions = [4, 4, 4]",
            "cluster_mode = \"fixed_z\"\ncluster_far_z = 1",
            "clustering = \"fast\"",
            "cluster_mode = \"fixed_z\"\ncluster_total = 4000000000",
            "cluster_mode = \"fixed_z\"\ncluster_total = 1048577",
            "clustering = \"gpu\"\ngpu_index_list_capacity = 4000000000",
            "clustering = \"gpu\"\ngpu_z_slice_list_capacity = 16777217",
        ] {
            let d: LightingDto = toml::from_str(bad).unwrap();
            assert!(resolve_lighting("t", &d).is_err(), "{bad}");
        }
        assert!(toml::from_str::<LightingDto>("max_shadows = 3").is_err());
        // The caps themselves are accepted.
        for edge in [
            "cluster_mode = \"fixed_z\"\ncluster_total = 1048576",
            "clustering = \"gpu\"\ngpu_index_list_capacity = 16777216\ngpu_z_slice_list_capacity = 16777216",
        ] {
            let d: LightingDto = toml::from_str(edge).unwrap();
            assert!(resolve_lighting("t", &d).is_ok(), "{edge}");
        }
        let d: LightingDto = toml::from_str("cluster_mode = \"fixed_z\"\ncluster_total = 1048577").unwrap();
        assert!(resolve_lighting("t", &d).unwrap_err().contains("cluster_total"));
    }
}
