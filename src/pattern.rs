//! Procedural patterns: a generic cell-pattern generator baked on the
//! CPU into images, which then feed material slots through the
//! texture-input plumbing (`crate::texture`) — and, standalone, light
//! cookies.
//!
//! One `[entity.material.pattern]` table describes a 2D cell pattern
//! over ONE texture repeat (UV [0, 1]²). Kinds (the mechanism, not an
//! effect): `grid` (rectangular cells), `offset_rows` (rectangular
//! cells, each row shifted by `row_offset` cells), `checker`
//! (alternating cells), `stripes` (bands along U), `hex` (Voronoi
//! cells of a half-offset lattice), `voronoi` (Voronoi cells of a
//! jittered lattice) and `polar` (WP-I5: cells in angle x radius about
//! the texture centre — `cells[0]` spokes around, `cells[1]` rings out
//! to the inscribed circle, optionally twisted; outside the circle is
//! gap). Every kind produces four outputs from one evaluation:
//!
//! * `color`     — cell colour (with per-cell brightness variation) or
//!   the gap colour, sRGB;
//! * `height`    — cell top (with per-cell variation), bevel ramp, gap
//!   floor, linear [0, 1];
//! * `roughness` — per-cell roughness (with variation) or the gap
//!   roughness, linear;
//! * `mask`      — 1 inside a cell, 0 in the gap, linear.
//!
//! A map slot reads one output with `pattern = "<output>"` in place of
//! `path` (see `texture::MapDto`); the height output drives the derived
//! bump normal, parallax and displacement exactly like a height image.
//!
//! Determinism: every per-cell random value is an integer hash of
//! (seed, wrapped cell index, stream) — the same SplitMix finalizer the
//! noise uses — and every geometric step is f32 arithmetic plus
//! `libm` (no platform libm). Cell indices wrap modulo `cells`, so the
//! pattern tiles seamlessly across repeats (rotation excepted, see
//! `rotation`). 2x2 supersampling per texel smooths cell edges.

use serde::Deserialize;

use crate::scene_file::FlexF32;
use crate::texture::Pixels;

/// Default bake resolution (texels per edge).
pub const DEFAULT_RESOLUTION: u32 = 512;

/// Scene-wide budget for `[entity.material.pattern]` bakes: the sum of
/// resolution^2 over every entity row with a pattern. Each bake holds
/// four RGBA16 outputs (32 bytes per texel), so this is about 512 MB.
pub const MAX_SCENE_PATTERN_TEXELS: u64 = 4 * 2048 * 2048;

/// The `[...pattern]` table. Unknown keys are a hard error.
#[derive(Deserialize, Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PatternDto {
    /// `grid` | `offset_rows` | `checker` | `stripes` | `hex` | `voronoi`.
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_KINDS))))]
    pub kind: String,
    #[serde(default)]
    pub seed: Option<u64>,
    /// Bake resolution, texels per edge (16..=2048). Default 512.
    #[serde(default)]
    pub resolution: Option<u32>,
    /// Cells per axis across one texture repeat (integers 1..=256), so
    /// a cell is 1/cells[0] x 1/cells[1] of the repeat. Default [4, 4].
    /// `stripes`: cells[0] stripes, cells[1] must be 1.
    #[serde(default)]
    pub cells: Option<[u32; 2]>,
    /// `offset_rows` only: shift of row r is r * row_offset cells
    /// (0..=1). Default 0.5.
    #[serde(default)]
    pub row_offset: Option<FlexF32>,
    /// Gap band between neighbouring cells, as a fraction of a cell
    /// (0..0.5; each cell loses half of it at its border). Default 0.
    /// Not valid on `checker` (its "gap" is every other cell).
    #[serde(default)]
    pub gap_width: Option<FlexF32>,
    /// How far the gap floor sits below a cell top, 0..=1 of the
    /// height range. Default 1 (gap floor at height 0).
    #[serde(default)]
    pub gap_depth: Option<FlexF32>,
    /// Gap colour, sRGB. Default [96, 96, 96].
    #[serde(default)]
    pub gap_color: Option<[u8; 3]>,
    /// Cell colour, sRGB (multiplies the entity colour when read as a
    /// base_color map). Default white.
    #[serde(default)]
    pub cell_color: Option<[u8; 3]>,
    /// Edge bevel: width of the height ramp from the gap floor up to
    /// the cell top, as a fraction of a cell (0..=0.5). Default 0
    /// (vertical walls). The ramp is smoothstep-shaped.
    #[serde(default)]
    pub bevel: Option<FlexF32>,
    /// Corner roundness of rectangular cells (`grid`, `offset_rows`):
    /// corner radius as a fraction of half a cell (0..=1). Default 0.
    #[serde(default)]
    pub roundness: Option<FlexF32>,
    /// Per-cell brightness variation (0..=1): cell colour * (1 - v * r).
    #[serde(default)]
    pub color_variation: Option<FlexF32>,
    /// Per-cell top-height variation (0..=1): top = 1 - v * r.
    #[serde(default)]
    pub height_variation: Option<FlexF32>,
    /// Cell roughness (0..=1) of the roughness output. Default 0.5.
    #[serde(default)]
    pub roughness: Option<FlexF32>,
    /// Per-cell roughness variation (0..=1): roughness + v * (2r - 1).
    #[serde(default)]
    pub roughness_variation: Option<FlexF32>,
    /// Gap roughness (0..=1). Default 0.9.
    #[serde(default)]
    pub gap_roughness: Option<FlexF32>,
    /// Rotation of the pattern inside the texture, degrees, about the
    /// texture centre. Finite. The bake tiles seamlessly only at
    /// multiples of 90 degrees (use the map's uv_rotation to rotate a
    /// tiling pattern on the surface instead).
    #[serde(default)]
    pub rotation: Option<FlexF32>,
    /// `voronoi`: site jitter inside its cell, 0..=1 (default 1);
    /// `offset_rows`: random extra shift per row, 0..=1 cells
    /// (default 0). Not valid on the other kinds.
    #[serde(default)]
    pub jitter: Option<FlexF32>,
    /// WP-I5, `polar` only: angular shift that grows with the radius,
    /// in turns across the full radius, [-4, 4] (the spokes become
    /// spirals). Default 0.
    #[serde(default)]
    pub twist: Option<FlexF32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatternKind {
    Grid,
    OffsetRows,
    Checker,
    Stripes,
    Hex,
    Voronoi,
    Polar,
}

pub const VALID_KINDS: &str = "grid, offset_rows, checker, stripes, hex, voronoi, polar";

impl PatternKind {
    pub fn parse(s: &str) -> Option<PatternKind> {
        match s {
            "grid" => Some(PatternKind::Grid),
            "offset_rows" => Some(PatternKind::OffsetRows),
            "checker" => Some(PatternKind::Checker),
            "stripes" => Some(PatternKind::Stripes),
            "hex" => Some(PatternKind::Hex),
            "voronoi" => Some(PatternKind::Voronoi),
            "polar" => Some(PatternKind::Polar),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            PatternKind::Grid => "grid",
            PatternKind::OffsetRows => "offset_rows",
            PatternKind::Checker => "checker",
            PatternKind::Stripes => "stripes",
            PatternKind::Hex => "hex",
            PatternKind::Voronoi => "voronoi",
            PatternKind::Polar => "polar",
        }
    }
}

/// A pattern output a map can read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PatternOutput {
    Color,
    Height,
    Roughness,
    Mask,
}

pub const VALID_OUTPUTS: &str = "color, height, roughness, mask";

impl PatternOutput {
    pub fn parse(s: &str) -> Option<PatternOutput> {
        match s {
            "color" => Some(PatternOutput::Color),
            "height" => Some(PatternOutput::Height),
            "roughness" => Some(PatternOutput::Roughness),
            "mask" => Some(PatternOutput::Mask),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            PatternOutput::Color => "color",
            PatternOutput::Height => "height",
            PatternOutput::Roughness => "roughness",
            PatternOutput::Mask => "mask",
        }
    }
}

/// A validated pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct PatternSpec {
    pub kind: PatternKind,
    pub seed: u64,
    pub resolution: u32,
    pub cells: [u32; 2],
    pub row_offset: f32,
    pub gap_width: f32,
    pub gap_depth: f32,
    pub gap_color: [u8; 3],
    pub cell_color: [u8; 3],
    pub bevel: f32,
    pub roundness: f32,
    pub color_variation: f32,
    pub height_variation: f32,
    pub roughness: f32,
    pub roughness_variation: f32,
    pub gap_roughness: f32,
    pub rotation_deg: f32,
    pub jitter: f32,
    /// WP-I5: `polar` twist, turns across the radius.
    pub twist: f32,
}

/// Validate a pattern table. `ctx` prefixes every error (e.g.
/// `scene.toml: entity "wall" [entity.material.pattern]`).
pub fn resolve_pattern(dto: &PatternDto, ctx: &str) -> Result<PatternSpec, String> {
    let kind = PatternKind::parse(&dto.kind)
        .ok_or_else(|| format!("{ctx} unknown kind {:?}; valid: {VALID_KINDS}", dto.kind))?;
    let ranged = |label: &str, v: Option<FlexF32>, lo: f32, hi: f32, def: f32| -> Result<f32, String> {
        match v {
            None => Ok(def),
            Some(f) if f.0.is_finite() && f.0 >= lo && f.0 <= hi => Ok(f.0),
            Some(f) => Err(format!("{ctx} {label} must be finite and in [{lo}, {hi}], got {}", f.0)),
        }
    };
    let only = |label: &str, set: bool, kinds: &[PatternKind]| -> Result<(), String> {
        if set && !kinds.contains(&kind) {
            let names: Vec<&str> = kinds.iter().map(|k| k.name()).collect();
            return Err(format!(
                "{ctx} {label} does not apply to kind {:?} (it applies to: {}); remove {label}",
                kind.name(),
                names.join(", ")
            ));
        }
        Ok(())
    };
    use PatternKind::*;
    only("row_offset", dto.row_offset.is_some(), &[OffsetRows])?;
    only("roundness", dto.roundness.is_some(), &[Grid, OffsetRows, Polar])?;
    only("jitter", dto.jitter.is_some(), &[Voronoi, OffsetRows])?;
    only("gap_width", dto.gap_width.is_some(), &[Grid, OffsetRows, Stripes, Hex, Voronoi, Polar])?;
    only("bevel", dto.bevel.is_some(), &[Grid, OffsetRows, Stripes, Hex, Voronoi, Polar])?;
    only("twist", dto.twist.is_some(), &[Polar])?;
    let resolution = match dto.resolution {
        None => DEFAULT_RESOLUTION,
        Some(r) if (16..=2048).contains(&r) => r,
        Some(r) => return Err(format!("{ctx} resolution must be an integer in 16..=2048, got {r}")),
    };
    let cells = dto.cells.unwrap_or(if kind == Stripes { [4, 1] } else { [4, 4] });
    if !(1..=256).contains(&cells[0]) || !(1..=256).contains(&cells[1]) {
        return Err(format!("{ctx} cells must be integers in 1..=256 per axis, got {cells:?}"));
    }
    if kind == Stripes && cells[1] != 1 {
        return Err(format!(
            "{ctx} stripes vary along U only, so cells[1] must be 1 (got {cells:?}); use rotation (or the map's uv_rotation) for other directions"
        ));
    }
    let gap_width = ranged("gap_width", dto.gap_width, 0.0, 0.499, 0.0)?;
    let bevel = ranged("bevel", dto.bevel, 0.0, 0.5, 0.0)?;
    let rotation_deg = match dto.rotation {
        None => 0.0,
        Some(f) if f.0.is_finite() => f.0,
        Some(f) => return Err(format!("{ctx} rotation must be finite, got {}", f.0)),
    };
    Ok(PatternSpec {
        kind,
        seed: dto.seed.unwrap_or(0),
        resolution,
        cells,
        row_offset: ranged("row_offset", dto.row_offset, 0.0, 1.0, 0.5)?,
        gap_width,
        gap_depth: ranged("gap_depth", dto.gap_depth, 0.0, 1.0, 1.0)?,
        gap_color: dto.gap_color.unwrap_or([96, 96, 96]),
        cell_color: dto.cell_color.unwrap_or([255, 255, 255]),
        bevel,
        roundness: ranged("roundness", dto.roundness, 0.0, 1.0, 0.0)?,
        color_variation: ranged("color_variation", dto.color_variation, 0.0, 1.0, 0.0)?,
        height_variation: ranged("height_variation", dto.height_variation, 0.0, 1.0, 0.0)?,
        roughness: ranged("roughness", dto.roughness, 0.0, 1.0, 0.5)?,
        roughness_variation: ranged("roughness_variation", dto.roughness_variation, 0.0, 1.0, 0.0)?,
        gap_roughness: ranged("gap_roughness", dto.gap_roughness, 0.0, 1.0, 0.9)?,
        rotation_deg,
        jitter: ranged(
            "jitter",
            dto.jitter,
            0.0,
            1.0,
            if kind == Voronoi { 1.0 } else { 0.0 },
        )?,
        twist: ranged("twist", dto.twist, -4.0, 4.0, 0.0)?,
    })
}

// ---------------------------------------------------------------------------
// Evaluation
// ---------------------------------------------------------------------------

fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Per-cell random value in [0, 1) for (seed, cell, stream). Cell
/// indices must already be wrapped (so the pattern tiles).
fn cell_rand(seed: u64, cx: i64, cy: i64, stream: u64) -> f32 {
    let h = mix64(
        seed ^ mix64((cx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (cy as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
            ^ stream.wrapping_mul(0xA24B_AED4_963E_E407),
    );
    (h >> 40) as f32 / 16_777_216.0
}

/// What one sample point sees: which cell (wrapped indices), how far it
/// is from the cell's edge (fraction of a cell; 0 at the edge), and
/// whether it is a gap cell outright (checker's odd cells).
struct Hit {
    cell: (i64, i64),
    edge: f32,
    gap_cell: bool,
}

fn wrapi(i: i64, n: i64) -> i64 {
    i.rem_euclid(n)
}

/// Rounded-rectangle edge distance of a point at cell-local (lx, ly) in
/// [-0.5, 0.5]² (cell-normalised units), corner radius r in [0, 0.5].
fn rect_edge(lx: f32, ly: f32, r: f32) -> f32 {
    let qx = lx.abs() - (0.5 - r);
    let qy = ly.abs() - (0.5 - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    let outside = libm::sqrtf(ox * ox + oy * oy);
    let inside = qx.max(qy).min(0.0);
    -(outside + inside - r)
}

impl PatternSpec {
    /// Evaluate at pattern-space point (u, v) in texture units.
    fn hit(&self, u: f32, v: f32) -> Hit {
        let nx = self.cells[0] as i64;
        let ny = self.cells[1] as i64;
        // Cell-normalised coordinates: one unit = one cell.
        let x = u * nx as f32;
        let y = v * ny as f32;
        match self.kind {
            PatternKind::Grid | PatternKind::Checker | PatternKind::OffsetRows => {
                let row = libm::floorf(y) as i64;
                let shift = if self.kind == PatternKind::OffsetRows {
                    let r = wrapi(row, ny);
                    r as f32 * self.row_offset
                        + self.jitter * cell_rand(self.seed, 0, r, 7)
                } else {
                    0.0
                };
                let xs = x - shift;
                let col = libm::floorf(xs) as i64;
                let lx = xs - col as f32 - 0.5;
                let ly = y - row as f32 - 0.5;
                let cell = (wrapi(col, nx), wrapi(row, ny));
                let edge = if self.kind == PatternKind::Checker {
                    0.5
                } else {
                    rect_edge(lx, ly, self.roundness * 0.5)
                };
                let gap_cell = self.kind == PatternKind::Checker && (cell.0 + cell.1) % 2 == 1;
                Hit { cell, edge, gap_cell }
            }
            PatternKind::Polar => {
                // Angle x radius about the texture centre. r = 1 on the
                // inscribed circle; the angle runs [0, 1) turns from +U,
                // counter-clockwise in UV, plus the twist (turns per unit
                // radius). One unit of x = one spoke, of y = one ring.
                let (du, dv) = (u - 0.5, v - 0.5);
                let r = 2.0 * libm::sqrtf(du * du + dv * dv);
                if r >= 1.0 {
                    return Hit { cell: (0, 0), edge: 0.0, gap_cell: true };
                }
                let turn = libm::atan2f(dv, du) / std::f32::consts::TAU;
                let a = turn + self.twist * r;
                let a = a - libm::floorf(a);
                let xs = a * nx as f32;
                let ys = r * ny as f32;
                let col = libm::floorf(xs) as i64;
                let row = libm::floorf(ys) as i64;
                let lx = xs - col as f32 - 0.5;
                let ly = ys - row as f32 - 0.5;
                // The innermost ring has no inner edge: its cells meet
                // at the centre (one spoke: a full disc).
                let edge = if row == 0 {
                    let outer = 0.5 - ly;
                    if nx == 1 { outer } else { outer.min(0.5 - lx.abs()) }
                } else if nx == 1 {
                    0.5 - ly.abs()
                } else {
                    rect_edge(lx, ly, self.roundness * 0.5)
                };
                Hit { cell: (wrapi(col, nx), row.min(ny - 1)), edge, gap_cell: false }
            }
            PatternKind::Stripes => {
                let col = libm::floorf(x) as i64;
                let lx = x - col as f32 - 0.5;
                Hit {
                    cell: (wrapi(col, nx), 0),
                    edge: 0.5 - lx.abs(),
                    gap_cell: false,
                }
            }
            PatternKind::Hex | PatternKind::Voronoi => {
                // Sites: one per lattice cell. Hex: rows offset by half
                // a cell, site at the cell centre. Voronoi: site
                // jittered inside its cell.
                let row0 = libm::floorf(y) as i64;
                let site = |c: i64, r: i64| -> (f32, f32, (i64, i64)) {
                    let wc = wrapi(c, nx);
                    let wr = wrapi(r, ny);
                    match self.kind {
                        PatternKind::Hex => {
                            let off = if wr % 2 == 1 { 0.5 } else { 0.0 };
                            (c as f32 + 0.5 + off, r as f32 + 0.5, (wc, wr))
                        }
                        _ => {
                            let jx = (cell_rand(self.seed, wc, wr, 11) - 0.5) * self.jitter;
                            let jy = (cell_rand(self.seed, wc, wr, 12) - 0.5) * self.jitter;
                            (c as f32 + 0.5 + jx, r as f32 + 0.5 + jy, (wc, wr))
                        }
                    }
                };
                let col0 = libm::floorf(x) as i64;
                let mut sites: [(f32, f32, (i64, i64)); 25] = [(0.0, 0.0, (0, 0)); 25];
                let mut k = 0;
                for dr in -2..=2 {
                    for dc in -2..=2 {
                        sites[k] = site(col0 + dc, row0 + dr);
                        k += 1;
                    }
                }
                // Nearest site (ties: first in fixed scan order).
                let mut best = 0;
                let mut best_d = f32::INFINITY;
                for (i, s) in sites.iter().enumerate() {
                    let d = (x - s.0) * (x - s.0) + (y - s.1) * (y - s.1);
                    if d < best_d {
                        best_d = d;
                        best = i;
                    }
                }
                let a = sites[best];
                // Exact Voronoi edge distance: min over neighbours of the
                // distance to the bisector between a and b.
                let mut edge = f32::INFINITY;
                for (i, b) in sites.iter().enumerate() {
                    if i == best {
                        continue;
                    }
                    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                    let len = libm::sqrtf(dx * dx + dy * dy);
                    if len < 1e-6 {
                        continue;
                    }
                    let mx = (a.0 + b.0) * 0.5;
                    let my = (a.1 + b.1) * 0.5;
                    let d = ((mx - x) * dx + (my - y) * dy) / len;
                    edge = edge.min(d);
                }
                Hit {
                    cell: a.2,
                    edge: edge.max(0.0),
                    gap_cell: false,
                }
            }
        }
    }

    /// The four outputs at one point: (linear rgb, height, roughness, mask).
    fn sample(&self, u: f32, v: f32) -> ([f32; 3], f32, f32, f32) {
        // Rotation about the texture centre.
        let (u, v) = if self.rotation_deg != 0.0 {
            let a = -self.rotation_deg.to_radians();
            let (s, c) = (libm::sinf(a), libm::cosf(a));
            let (du, dv) = (u - 0.5, v - 0.5);
            (c * du - s * dv + 0.5, s * du + c * dv + 0.5)
        } else {
            (u, v)
        };
        let hit = self.hit(u, v);
        let (cx, cy) = hit.cell;
        let gap_h = 1.0 - self.gap_depth;
        let lin = |c: [u8; 3]| -> [f32; 3] {
            [
                crate::texture::srgb_to_linear(c[0] as f32 / 255.0),
                crate::texture::srgb_to_linear(c[1] as f32 / 255.0),
                crate::texture::srgb_to_linear(c[2] as f32 / 255.0),
            ]
        };
        let half_gap = self.gap_width * 0.5;
        let in_gap = hit.gap_cell || hit.edge < half_gap;
        if in_gap {
            return (lin(self.gap_color), gap_h, self.gap_roughness, 0.0);
        }
        let top = 1.0 - self.height_variation * cell_rand(self.seed, cx, cy, 2);
        let profile = if self.bevel > 0.0 {
            let t = ((hit.edge - half_gap) / self.bevel).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        } else {
            1.0
        };
        let height = gap_h + (top - gap_h) * profile;
        let bright = 1.0 - self.color_variation * cell_rand(self.seed, cx, cy, 1);
        let base = lin(self.cell_color);
        let color = [base[0] * bright, base[1] * bright, base[2] * bright];
        let rough = (self.roughness
            + self.roughness_variation * (cell_rand(self.seed, cx, cy, 3) * 2.0 - 1.0))
            .clamp(0.0, 1.0);
        (color, height, rough, 1.0)
    }

    /// Bake all four outputs at `resolution`² with 2x2 supersampling.
    pub fn bake(&self) -> PatternImages {
        let n = self.resolution as usize;
        let mut color = vec![0u16; n * n * 4];
        let mut height = vec![0u16; n * n * 4];
        let mut rough = vec![0u16; n * n * 4];
        let mut mask = vec![0u16; n * n * 4];
        let to16 = |v: f32| -> u16 { (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16 };
        for j in 0..n {
            for i in 0..n {
                let mut c = [0.0f32; 3];
                let (mut h, mut r, mut m) = (0.0f32, 0.0f32, 0.0f32);
                for (sx, sy) in [(0.25f32, 0.25f32), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                    let u = (i as f32 + sx) / n as f32;
                    let v = (j as f32 + sy) / n as f32;
                    let (sc, sh, sr, sm) = self.sample(u, v);
                    c[0] += sc[0];
                    c[1] += sc[1];
                    c[2] += sc[2];
                    h += sh;
                    r += sr;
                    m += sm;
                }
                let px = (j * n + i) * 4;
                for k in 0..3 {
                    color[px + k] = to16(crate::texture::linear_to_srgb(c[k] * 0.25));
                    height[px + k] = to16(h * 0.25);
                    rough[px + k] = to16(r * 0.25);
                    mask[px + k] = to16(m * 0.25);
                }
                color[px + 3] = 65535;
                height[px + 3] = 65535;
                rough[px + 3] = 65535;
                mask[px + 3] = 65535;
            }
        }
        let p = |data: Vec<u16>| Pixels {
            width: n as u32,
            height: n as u32,
            data,
        };
        PatternImages {
            color: p(color),
            height: p(height),
            roughness: p(rough),
            mask: p(mask),
        }
    }
}

/// The baked outputs (RGBA16; colour sRGB-encoded, the rest linear in
/// R = G = B).
#[derive(Clone, Debug, PartialEq)]
pub struct PatternImages {
    pub color: Pixels,
    pub height: Pixels,
    pub roughness: Pixels,
    pub mask: Pixels,
}

impl PatternImages {
    pub fn get(&self, out: PatternOutput) -> &Pixels {
        match out {
            PatternOutput::Color => &self.color,
            PatternOutput::Height => &self.height,
            PatternOutput::Roughness => &self.roughness,
            PatternOutput::Mask => &self.mask,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dto(kind: &str) -> PatternDto {
        PatternDto {
            kind: kind.into(),
            seed: None,
            resolution: Some(64),
            cells: None,
            row_offset: None,
            gap_width: None,
            gap_depth: None,
            gap_color: None,
            cell_color: None,
            bevel: None,
            roundness: None,
            color_variation: None,
            height_variation: None,
            roughness: None,
            roughness_variation: None,
            gap_roughness: None,
            rotation: None,
            jitter: None,
            twist: None,
        }
    }

    /// WP-I5: polar cells in angle x radius about the centre; outside
    /// the inscribed circle is gap; twist turns the spokes.
    #[test]
    fn polar_cells_and_twist() {
        let mut d = dto("polar");
        d.cells = Some([8, 2]);
        d.gap_width = Some(FlexF32(0.1));
        let spec = resolve_pattern(&d, "t").unwrap();
        // Corner of the texture: outside the circle, gap.
        assert!(spec.hit(0.02, 0.02).gap_cell);
        // Two points at the same radius, half a spoke apart in angle,
        // are different cells; the same angle at the two ring radii too.
        let at = |turn: f32, r: f32| {
            let a = turn * std::f32::consts::TAU;
            spec.hit(0.5 + 0.5 * r * a.cos(), 0.5 + 0.5 * r * a.sin()).cell
        };
        assert_ne!(at(0.06, 0.7), at(0.19, 0.7));
        assert_eq!(at(0.06, 0.7), (0, 1));
        assert_eq!(at(0.06, 0.3), (0, 0));
        assert_eq!(at(0.19, 0.7), (1, 1));
        // A quarter-turn twist moves the outer ring's spokes.
        d.twist = Some(FlexF32(0.25));
        let tw = resolve_pattern(&d, "t").unwrap();
        let a = 0.06f32 * std::f32::consts::TAU;
        assert_ne!(tw.hit(0.5 + 0.35 * a.cos(), 0.5 + 0.35 * a.sin()).cell, (0, 1));
        // twist is polar-only and ranged.
        let mut g = dto("grid");
        g.twist = Some(FlexF32(0.5));
        assert!(resolve_pattern(&g, "t").unwrap_err().contains("twist does not apply to kind \"grid\""));
        d.twist = Some(FlexF32(5.0));
        assert!(resolve_pattern(&d, "t").unwrap_err().contains("twist must be finite and in [-4, 4]"));
    }

    fn texel(p: &Pixels, x: usize, y: usize) -> u16 {
        p.data[(y * p.width as usize + x) * 4]
    }

    #[test]
    fn every_kind_bakes_deterministically() {
        for kind in ["grid", "offset_rows", "checker", "stripes", "hex", "voronoi", "polar"] {
            let mut d = dto(kind);
            if kind != "checker" {
                d.gap_width = Some(FlexF32(0.1));
            }
            let spec = resolve_pattern(&d, "t").unwrap();
            let a = spec.bake();
            let b = spec.bake();
            assert_eq!(a, b, "{kind} must bake identically");
            // Both cells and gaps exist.
            let m = &a.mask;
            let ones = m.data.chunks_exact(4).filter(|t| t[0] == 65535).count();
            let zeros = m.data.chunks_exact(4).filter(|t| t[0] == 0).count();
            assert!(ones > 100 && zeros > 50, "{kind}: ones {ones} zeros {zeros}");
        }
    }

    #[test]
    fn grid_gap_is_at_cell_borders() {
        let mut d = dto("grid");
        d.gap_width = Some(FlexF32(0.2));
        let p = resolve_pattern(&d, "t").unwrap().bake();
        // 64 px, 4 cells -> 16 px cells; texel 0 is on a border (gap),
        // texel 8 is a cell centre.
        assert_eq!(texel(&p.mask, 0, 8), 0);
        assert_eq!(texel(&p.mask, 8, 8), 65535);
        assert_eq!(texel(&p.height, 0, 8), 0);
        assert_eq!(texel(&p.height, 8, 8), 65535);
    }

    #[test]
    fn offset_rows_shift_rows() {
        let mut d = dto("offset_rows");
        d.gap_width = Some(FlexF32(0.2));
        let p = resolve_pattern(&d, "t").unwrap().bake();
        // Row 0 has a vertical gap at x = 0; row 1 (shifted half a
        // cell) has a cell centre there and a gap at x = 8.
        assert_eq!(texel(&p.mask, 0, 8), 0);
        assert_eq!(texel(&p.mask, 0, 24), 65535);
        assert_eq!(texel(&p.mask, 8, 24), 0);
    }

    #[test]
    fn pattern_tiles_seamlessly() {
        // Variation hashes use wrapped cell ids, so column 0 and the
        // column one repeat later see the same cell values.
        let mut d = dto("voronoi");
        d.color_variation = Some(FlexF32(1.0));
        d.gap_width = Some(FlexF32(0.05));
        let s = resolve_pattern(&d, "t").unwrap();
        for v in [0.1f32, 0.37, 0.8] {
            let a = s.sample(0.01, v);
            let b = s.sample(1.01, v);
            assert!((a.0[0] - b.0[0]).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5);
        }
    }

    #[test]
    fn variation_uses_the_seed() {
        let mut d = dto("grid");
        d.color_variation = Some(FlexF32(1.0));
        let a = resolve_pattern(&d, "t").unwrap().bake();
        d.seed = Some(9);
        let b = resolve_pattern(&d, "t").unwrap().bake();
        assert_ne!(a.color, b.color);
        assert_eq!(a.mask, b.mask);
    }

    #[test]
    fn validation_errors() {
        let e = |d: PatternDto| resolve_pattern(&d, "t").unwrap_err();
        assert!(e(dto("brick")).contains(VALID_KINDS));
        let mut d = dto("grid");
        d.row_offset = Some(FlexF32(0.5));
        assert!(e(d).contains("row_offset does not apply"));
        let mut d = dto("checker");
        d.gap_width = Some(FlexF32(0.1));
        assert!(e(d).contains("gap_width does not apply"));
        let mut d = dto("hex");
        d.jitter = Some(FlexF32(0.5));
        assert!(e(d).contains("jitter does not apply"));
        let mut d = dto("stripes");
        d.cells = Some([4, 4]);
        assert!(e(d).contains("cells[1] must be 1"));
        let mut d = dto("grid");
        d.cells = Some([0, 4]);
        assert!(e(d).contains("1..=256"));
        let mut d = dto("grid");
        d.resolution = Some(8);
        assert!(e(d).contains("16..=2048"));
        let mut d = dto("grid");
        d.gap_width = Some(FlexF32(0.6));
        assert!(e(d).contains("gap_width"));
        let mut d = dto("voronoi");
        d.roundness = Some(FlexF32(0.5));
        assert!(e(d).contains("roundness does not apply"));
    }
}
