use super::*;

// ---------------------------------------------------------------------------
// Procedural asset kit (item 2) + instancing + environment presets
// ---------------------------------------------------------------------------

/// One part of a kit assembly, in absolute scene coordinates (the kit
/// builder has already applied the instance origin, yaw and scale).
pub(super) struct KitPart {
    pub(super) suffix: &'static str,
    pub(super) shape: Shape,
    pub(super) size: Vec<f32>,
    pub(super) position: [f32; 3],
    pub(super) color: [u8; 3],
    pub(super) scale: [f32; 3],
    pub(super) rotation_euler_deg: [f32; 3],
}

fn shade(color: [u8; 3], f: f32) -> [u8; 3] {
    [
        ((color[0] as f32) * f).round().clamp(0.0, 255.0) as u8,
        ((color[1] as f32) * f).round().clamp(0.0, 255.0) as u8,
        ((color[2] as f32) * f).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Default base color per kit kind, used when the TOML entity omits
/// `color` (the color is the foliage / wall / shirt / ground color).
/// The recolor rule (loop 8, workstream D — documented in
/// docs/mechanisms.md §3.7 and mechanisms.toml `kit.procedural`):
/// `color` REPLACES the primary part's base color outright (it is not
/// multiplied with the default); secondary parts take a shaded copy of
/// it (`shade(color, f)`); every other part keeps a fixed color and
/// ignores `color` entirely. Per kind — terrain: ground = color, hills
/// = shade(color, 0.75); tree: foliage = color, top = shade(color,
/// 0.9), trunk fixed [101, 67, 50]; house: walls = color, roof fixed
/// [165, 60, 45], door [80, 50, 30], window [180, 220, 255], chimney
/// [150, 150, 150]; character: body = color, arms = shade(color,
/// 0.85), legs [40, 40, 50], head [232, 190, 150], hat [60, 50, 45].
/// Writing the default out explicitly renders bit-identically to
/// omitting `color` (see scenes/kit-color-house-explicit-default.toml).
pub(super) fn default_kit_color(kind: KitKind) -> [u8; 3] {
    match kind {
        KitKind::Terrain => [90, 160, 80],
        KitKind::Tree => [74, 158, 84],
        KitKind::House => [235, 220, 190],
        KitKind::Character => [70, 110, 200],
    }
}

/// SplitMix64: integer-only, so scatter placement is deterministic across
/// runs and platforms. No RNG crate needed (Cargo.toml is untouched).
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn rng_f32(state: &mut u64) -> f32 {
    (splitmix64(state) >> 40) as f32 / 16_777_216.0
}

/// Where instance `i` of `count` goes, relative to the entity's
/// `position`. Returns (dx, dz, uniform scale multiplier, yaw degrees).
/// Grid/line are exact; scatter draws from a per-instance stream seeded
/// from (`seed`, `i`), so adding instances never moves earlier ones and
/// the same seed always rebuilds the same scene.
pub(super) fn instance_placement(
    placement: &str,
    count: u32,
    i: u32,
    spacing: f32,
    area: [f32; 2],
    seed: u64,
) -> (f32, f32, f32, f32) {
    match placement {
        "line" => (
            (i as f32 - (count - 1) as f32 / 2.0) * spacing,
            0.0,
            1.0,
            0.0,
        ),
        "scatter" => {
            let mut st = seed
                ^ (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ 0xA24B_AED4_963E_E407;
            let x = (rng_f32(&mut st) - 0.5) * area[0];
            let z = (rng_f32(&mut st) - 0.5) * area[1];
            let s = 0.85 + 0.4 * rng_f32(&mut st);
            let r = 360.0 * rng_f32(&mut st);
            (x, z, s, r)
        }
        _ => {
            // grid
            let cols = (count as f32).sqrt().ceil().max(1.0) as u32;
            let rows = count.div_ceil(cols).max(1);
            let col = i % cols;
            let row = i / cols;
            (
                (col as f32 - (cols - 1) as f32 / 2.0) * spacing,
                (row as f32 - (rows - 1) as f32 / 2.0) * spacing,
                1.0,
                0.0,
            )
        }
    }
}

/// Rotate a local (x, z) offset by `yaw_deg` around Y.
fn rotate_y(offset: [f32; 3], yaw_deg: f32) -> [f32; 3] {
    let a = yaw_deg.to_radians();
    let (s, c) = (a.sin(), a.cos());
    [
        offset[0] * c + offset[2] * s,
        offset[1],
        -offset[0] * s + offset[2] * c,
    ]
}

/// Build one kit instance from primitives only. `size` is the raw TOML
/// size (terrain: [w] or [w, d]; others: [overall scale]);
/// `scale_mul` is the per-instance jitter (1.0 for grid/line);
/// `entity_scale` / `entity_rot` are the entity-level `scale` /
/// `rotation` fields. Every part is a cube/sphere/disc/plane with a
/// StylePack material — no external files, no glTF.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_kit(
    kind: KitKind,
    size: &[f32],
    color: [u8; 3],
    origin: [f32; 3],
    scale_mul: f32,
    entity_scale: [f32; 3],
    entity_rot: [f32; 3],
    seed: u64,
    index: u32,
) -> Vec<KitPart> {
    // Local helper: absolute part from a local offset (rotated by the
    // instance yaw) and a local rotation.
    let part = |suffix: &'static str,
                shape: Shape,
                part_size: Vec<f32>,
                offset: [f32; 3],
                part_color: [u8; 3],
                part_scale: [f32; 3],
                part_rot: [f32; 3]|
     -> KitPart {
        // The entity scale applies to part offsets too: a kit is one
        // rigid assembly, so a part's centre is origin + R_yaw *
        // (S * offset) — the same T*R*S composition a single-entity
        // Transform gives (scale in local space, then yaw, then
        // translate). Before loop 8 the offset was NOT scaled while
        // the part geometry WAS (Transform scale = entity_scale), so
        // any scale != 1 broke the assembly apart: house scale 2 sank
        // the roof slabs into the walls and buried the door/window,
        // scale 0.5 left the roof floating above the shrunken walls
        // (see scenes/house-scale-*.toml). Scale 1 is the identity
        // (offset * 1.0 == offset exactly), so existing scenes render
        // bit-identically. NOTE: only the yaw rotates the offset, as
        // before — pitch/roll never moved part centres, and the scale
        // fix keeps that convention (a kit rotated on X/Z was already
        // approximate; scaling does not make it worse).
        let scaled = [
            offset[0] * entity_scale[0],
            offset[1] * entity_scale[1],
            offset[2] * entity_scale[2],
        ];
        let off = rotate_y(scaled, entity_rot[1]);
        KitPart {
            suffix,
            shape,
            size: part_size,
            position: [origin[0] + off[0], origin[1] + off[1], origin[2] + off[2]],
            color: part_color,
            scale: part_scale,
            rotation_euler_deg: [
                entity_rot[0] + part_rot[0],
                entity_rot[1] + part_rot[1],
                entity_rot[2] + part_rot[2],
            ],
        }
    };

    match kind {
        KitKind::Terrain => {
            let w = size[0] * scale_mul;
            let d = size.get(1).copied().unwrap_or(size[0]) * scale_mul;
            let mut parts = vec![part(
                "ground",
                Shape::Plane,
                vec![w, d],
                [0.0, 0.0, 0.0],
                color,
                entity_scale,
                [0.0, 0.0, 0.0],
            )];
            // Five low flattened-sphere hills, seeded (never on the exact
            // centre, so a kit placed at the origin keeps a clear middle).
            let mut st = seed ^ 0x4849_4C4C ^ (index as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            for h in 0..5 {
                let r = w * (0.08 + 0.06 * rng_f32(&mut st));
                let hx = (rng_f32(&mut st) - 0.5) * (w - 2.0 * r - 1.0);
                let hz = (rng_f32(&mut st) - 0.5) * (d - 2.0 * r - 1.0);
                let hx = if hx.abs() < 1.5 { hx + 1.5 * hx.signum() } else { hx };
                parts.push(part(
                    match h {
                        0 => "hill_a",
                        1 => "hill_b",
                        2 => "hill_c",
                        3 => "hill_d",
                        _ => "hill_e",
                    },
                    Shape::Sphere,
                    vec![r],
                    [hx, 0.0, hz],
                    shade(color, 0.75),
                    [entity_scale[0], entity_scale[1] * 0.35, entity_scale[2]],
                    [0.0, 0.0, 0.0],
                ));
            }
            parts
        }
        KitKind::Tree => {
            let s = size[0] * scale_mul;
            vec![
                part(
                    "trunk",
                    Shape::Cube,
                    vec![0.18 * s, 0.9 * s, 0.18 * s],
                    [0.0, 0.45 * s, 0.0],
                    [101, 67, 50],
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
                part(
                    "foliage",
                    Shape::Sphere,
                    vec![0.7 * s],
                    [0.0, 1.35 * s, 0.0],
                    color,
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
                part(
                    "top",
                    Shape::Sphere,
                    vec![0.45 * s],
                    [0.12 * s, 1.9 * s, 0.0],
                    shade(color, 0.9),
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
            ]
        }
        KitKind::House => {
            let s = size[0] * scale_mul;
            vec![
                part(
                    "walls",
                    Shape::Cube,
                    vec![1.6 * s, 1.0 * s, 1.4 * s],
                    [0.0, 0.5 * s, 0.0],
                    color,
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
                // Gable roof: two sloped slabs meeting at the ridge.
                part(
                    "roof_l",
                    Shape::Cube,
                    vec![1.05 * s, 0.12 * s, 1.7 * s],
                    [-0.42 * s, 1.28 * s, 0.0],
                    [165, 60, 45],
                    entity_scale,
                    [0.0, 0.0, 33.0],
                ),
                part(
                    "roof_r",
                    Shape::Cube,
                    vec![1.05 * s, 0.12 * s, 1.7 * s],
                    [0.42 * s, 1.28 * s, 0.0],
                    [165, 60, 45],
                    entity_scale,
                    [0.0, 0.0, -33.0],
                ),
                part(
                    "door",
                    Shape::Cube,
                    vec![0.4 * s, 0.7 * s, 0.06 * s],
                    [0.3 * s, 0.35 * s, 0.71 * s],
                    [80, 50, 30],
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
                part(
                    "window",
                    Shape::Cube,
                    vec![0.35 * s, 0.35 * s, 0.06 * s],
                    [-0.45 * s, 0.65 * s, 0.71 * s],
                    [180, 220, 255],
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
                part(
                    "chimney",
                    Shape::Cube,
                    vec![0.25 * s, 0.6 * s, 0.25 * s],
                    [0.5 * s, 1.5 * s, -0.3 * s],
                    [150, 150, 150],
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
            ]
        }
        KitKind::Character => {
            let s = size[0] * scale_mul;
            vec![
                part(
                    "leg_l",
                    Shape::Cube,
                    vec![0.18 * s, 0.4 * s, 0.18 * s],
                    [-0.15 * s, 0.2 * s, 0.0],
                    [40, 40, 50],
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
                part(
                    "leg_r",
                    Shape::Cube,
                    vec![0.18 * s, 0.4 * s, 0.18 * s],
                    [0.15 * s, 0.2 * s, 0.0],
                    [40, 40, 50],
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
                part(
                    "body",
                    Shape::Cube,
                    vec![0.6 * s, 0.7 * s, 0.35 * s],
                    [0.0, 0.75 * s, 0.0],
                    color,
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
                part(
                    "arm_l",
                    Shape::Cube,
                    vec![0.14 * s, 0.5 * s, 0.14 * s],
                    [-0.38 * s, 0.85 * s, 0.0],
                    shade(color, 0.85),
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
                part(
                    "arm_r",
                    Shape::Cube,
                    vec![0.14 * s, 0.5 * s, 0.14 * s],
                    [0.38 * s, 0.85 * s, 0.0],
                    shade(color, 0.85),
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
                part(
                    "head",
                    Shape::Sphere,
                    vec![0.28 * s],
                    [0.0, 1.45 * s, 0.0],
                    [232, 190, 150],
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
                part(
                    "hat",
                    Shape::Cube,
                    vec![0.55 * s, 0.12 * s, 0.55 * s],
                    [0.0, 1.74 * s, 0.0],
                    [60, 50, 45],
                    entity_scale,
                    [0.0, 0.0, 0.0],
                ),
            ]
        }
    }
}

/// One instance of an `[[entity]]` row's layout, relative to the row's
/// `position`.
#[derive(Clone, Copy, Debug)]
pub(super) struct EntityInstance {
    pub(super) dx: f32,
    /// `None` on the original layouts (they never move an instance in
    /// Y, and the instance keeps the row's y bit for bit).
    pub(super) dy: Option<f32>,
    pub(super) dz: f32,
    pub(super) scale_mul: f32,
    pub(super) rot_y: f32,
}

impl EntityInstance {
    pub(super) fn y(&self, base: f32) -> f32 {
        match self.dy {
            None => base,
            Some(d) => base + d,
        }
    }
}

/// The resolved layout of one `[[entity]]` row.
pub(super) struct EntityLayout {
    instances: Vec<EntityInstance>,
    /// The original layout's scatter rectangle (also the preset
    /// particle swarm's area); [20, 20] when absent.
    pub(super) area: [f32; 2],
}

impl EntityLayout {
    pub(super) fn instance(&self, i: u32) -> EntityInstance {
        self.instances[i as usize]
    }
}

/// Lay out an `[[entity]]` row (WP-H1). Two grammars:
///
/// * the original entity layouts (`placement = "grid" | "line" |
///   "scatter"` with `spacing` / `area`, default grid), unchanged; or
/// * the light-row layouts (`crate::many_lights::layout`, the same
///   function `[[light]]` rows use), selected by any of their keys
///   (`step`, `columns`, `grid_spacing`, `ring_radius`,
///   `ring_start_deg`, `ring_align`, `scatter_size`) or by
///   `scale_variation` / `yaw_variation` or `placement = "ring"`.
///
/// Mixing the two is a hard error naming the keys.
pub(super) fn entity_layout(e: &EntityDto, source: &str) -> Result<EntityLayout, String> {
    let err = |msg: String| -> Result<EntityLayout, String> {
        Err(format!("{source}: entity {:?}: {msg}", e.name))
    };
    let area: [f32; 2] = match &e.area {
        None => [20.0, 20.0],
        Some(a) if a.len() == 1 => [a[0].0, a[0].0],
        Some(a) if a.len() == 2 => [a[0].0, a[1].0],
        Some(a) => {
            return err(format!(
                "area needs 1 value [size] or 2 values [x, z], got {:?}",
                a.iter().map(|v| v.0).collect::<Vec<f32>>()
            ));
        }
    };
    let keys = crate::many_lights::PlacementKeys {
        placement: e.placement.as_deref(),
        step: e.step.as_deref(),
        columns: e.columns,
        grid_spacing: e.grid_spacing.as_deref(),
        ring_radius: e.ring_radius,
        ring_start_deg: e.ring_start_deg,
        ring_align: e.ring_align,
        scatter_size: e.scatter_size.as_deref(),
    };
    let mut new_keys = keys.set_keys();
    if e.scale_variation.is_some() {
        new_keys.push("scale_variation");
    }
    if e.yaw_variation.is_some() {
        new_keys.push("yaw_variation");
    }
    let row_grammar = !new_keys.is_empty() || e.placement.as_deref() == Some("ring");
    if !row_grammar {
        // The original entity layouts, exactly as before.
        let placement = e.placement.as_deref().unwrap_or("grid");
        if !matches!(placement, "grid" | "line" | "scatter") {
            return err(format!("unknown placement {placement:?}; valid placements: {VALID_PLACEMENTS}"));
        }
        let spacing = e.spacing.unwrap_or_else(default_spacing).0;
        if spacing <= 0.0 {
            return err(format!("spacing must be > 0, got {spacing}"));
        }
        if area[0] <= 0.0 || area[1] <= 0.0 {
            return err(format!("area values must be > 0, got {:?}", area));
        }
        let instances = (0..e.count)
            .map(|i| {
                let (dx, dz, scale_mul, rot_y) = instance_placement(placement, e.count, i, spacing, area, e.seed);
                EntityInstance { dx, dy: None, dz, scale_mul, rot_y }
            })
            .collect();
        return Ok(EntityLayout { instances, area });
    }
    // The light-row layouts. The original layout's own keys contradict
    // them (`area` stays the preset particle swarm's area).
    let particles = e.kind.as_deref() == Some("particles");
    for (k, set) in [("spacing", e.spacing.is_some()), ("area", e.area.is_some() && !particles)] {
        if set {
            return err(format!(
                "`{k}` belongs to the original entity layouts (grid / line / scatter with spacing and area) but this row uses the light-row layout ({}) — one layout per row: use `step` / `columns` + `grid_spacing` / `ring_radius` / `scatter_size`, or drop those keys",
                if new_keys.is_empty() { "placement = \"ring\"".to_string() } else { format!("`{}`", new_keys.join("`, `")) }
            ));
        }
    }
    if e.count > 1 && e.placement.is_none() {
        return err(format!(
            "`count = {}` with {} needs `placement` (line, grid, ring or scatter) to lay the instances out",
            e.count,
            new_keys.join(" / ")
        ));
    }
    if e.count == 1 && e.placement.is_some() {
        return err("`placement` needs `count` > 1 (one instance has nothing to lay out) — set count or remove placement".into());
    }
    let sv = e.scale_variation.map(|v| v.0).unwrap_or(0.0);
    if !sv.is_finite() || !(0.0..1.0).contains(&sv) {
        return err(format!("`scale_variation` must be in 0..1 (a scale must stay > 0), got {sv}"));
    }
    let yv = e.yaw_variation.map(|v| v.0).unwrap_or(0.0);
    if !yv.is_finite() || !(0.0..=180.0).contains(&yv) {
        return err(format!("`yaw_variation` must be in 0..=180 degrees, got {yv}"));
    }
    for (k, v) in [("scale_variation", e.scale_variation), ("yaw_variation", e.yaw_variation)] {
        if v.is_some_and(|v| v.0 == 0.0) {
            return err(format!("`{k} = 0` is the default (no variation) — remove it"));
        }
    }
    if (sv > 0.0 || yv > 0.0) && e.count == 1 {
        return err("`scale_variation` / `yaw_variation` vary the instances of a `count` row; one instance has nothing to vary — remove them".into());
    }
    let placed = match crate::many_lights::layout(e.count, &keys, e.seed) {
        Ok(p) => p,
        Err(m) => return err(m),
    };
    let mut instances = Vec::with_capacity(placed.len());
    for (i, p) in placed.iter().enumerate() {
        let d = p.draws;
        let scale_mul = if sv > 0.0 { 1.0 + sv * (2.0 * d[3] - 1.0) } else { 1.0 };
        let mut rot_y = if yv > 0.0 { yv * (2.0 * d[4] - 1.0) } else { 0.0 };
        if let Some(a) = p.align_yaw_deg {
            rot_y += a;
        }
        let [dx, dy, dz] = p.offset;
        if !(dx.is_finite() && dy.is_finite() && dz.is_finite()) {
            return err(format!(
                "instance {i} of {} lands at a non-finite offset: the layout overflows f32 — use a smaller step / grid_spacing / ring_radius / scatter_size",
                e.count
            ));
        }
        instances.push(EntityInstance { dx, dy: Some(dy), dz, scale_mul, rot_y });
    }
    Ok(EntityLayout { instances, area })
}
