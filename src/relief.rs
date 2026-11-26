//! Height-driven relief: parallax mapping and CPU displacement, both
//! driven by a material's height slot (`[entity.material.maps.height]`,
//! from an image file or a procedural pattern output).
//!
//! * `[entity.material.parallax]` — Bevy's own parallax mapping
//!   (`StandardMaterial::depth_map` + `parallax_depth_scale` +
//!   `parallax_mapping_method` + `max_parallax_layer_count`). The
//!   depth map is the height inverted (Bevy: white = deep), the depth
//!   scale is the height map's `strength` (both are "relief depth
//!   relative to one texture repeat"). Shading only: silhouettes and
//!   depth stay the flat geometry's. PBR only.
//! * `[entity.material.displacement]` — real geometry: the entity's
//!   mesh is subdivided on the CPU (`subdivisions` levels of 1 -> 4
//!   midpoint splits), then vertices that share a position (a cube
//!   corner's three copies, an edge midpoint's two) displace together,
//!   by one averaged normal and one averaged height per group, so hard
//!   edges stay closed; a lone vertex moves along its normal by
//!   `scale * (height(uv) - midlevel)` metres, and normals are
//!   recomputed (angle-weighted smooth normals over shared vertices).
//!   Works in every style that renders the mesh (geometry is
//!   style-independent).
//!
//! Determinism: subdivision walks triangles in index order and creates
//! midpoints in that order (the edge map is a lookup only); grouping
//! sorts by position and sweeps with an open-group list (no hash map);
//! sampling is bilinear f32 math on the decoded height texels.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use serde::Deserialize;
use std::collections::HashMap;

use crate::scene_file::FlexF32;
use crate::texture::{MapSpec, UvTransform};

/// Upper bound on the triangles a displaced mesh may have.
pub const MAX_DISPLACED_TRIANGLES: usize = 1 << 20;
/// Scene-wide displacement budget: the sum over every displaced
/// instance (each builds its own mesh) of its triangle count. Four
/// entities at the per-entity limit.
pub const MAX_DISPLACED_TRIANGLES_SCENE: usize = 1 << 22;

#[derive(Deserialize, Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ParallaxDto {
    /// `occlusion` (default, Bevy's parallax occlusion mapping) |
    /// `relief` (binary-search refinement).
    #[serde(default)]
    pub method: Option<String>,
    /// Depth layers (Bevy `max_parallax_layer_count`), 1..=256,
    /// default 16. More = fewer stair-step artifacts, slower.
    #[serde(default)]
    pub layers: Option<u32>,
    /// `relief` only: extra binary-search steps (1..=64, default 5).
    #[serde(default)]
    pub relief_steps: Option<u32>,
}

#[derive(Deserialize, Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DisplacementDto {
    /// Midpoint subdivision levels (0..=8; each level x4 triangles).
    #[serde(default)]
    pub subdivisions: Option<u32>,
    /// Displacement in metres at height 1 relative to `midlevel`
    /// (finite, non-zero; negative pushes inward).
    pub scale: FlexF32,
    /// Height that stays on the original surface (0..=1, default 0.5).
    #[serde(default)]
    pub midlevel: Option<FlexF32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParallaxMethod {
    Occlusion,
    Relief { steps: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parallax {
    pub method: ParallaxMethod,
    pub layers: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Displacement {
    pub subdivisions: u32,
    pub scale: f32,
    pub midlevel: f32,
}

pub fn resolve_parallax(dto: &ParallaxDto, ctx: &str) -> Result<Parallax, String> {
    let layers = match dto.layers {
        None => 16,
        Some(v) if (1..=256).contains(&v) => v,
        Some(v) => return Err(format!("{ctx} layers must be an integer in 1..=256, got {v}")),
    };
    let method = match dto.method.as_deref() {
        None | Some("occlusion") => {
            if dto.relief_steps.is_some() {
                return Err(format!(
                    "{ctx} relief_steps only applies to method = \"relief\"; set method = \"relief\" or remove relief_steps"
                ));
            }
            ParallaxMethod::Occlusion
        }
        Some("relief") => match dto.relief_steps {
            None => ParallaxMethod::Relief { steps: 5 },
            Some(v) if (1..=64).contains(&v) => ParallaxMethod::Relief { steps: v },
            Some(v) => {
                return Err(format!("{ctx} relief_steps must be an integer in 1..=64, got {v}"));
            }
        },
        Some(s) => return Err(format!("{ctx} unknown method {s:?}; valid: occlusion, relief")),
    };
    Ok(Parallax { method, layers })
}

pub fn resolve_displacement(dto: &DisplacementDto, ctx: &str) -> Result<Displacement, String> {
    let subdivisions = match dto.subdivisions {
        None => 4,
        Some(v) if v <= 8 => v,
        Some(v) => return Err(format!("{ctx} subdivisions must be an integer in 0..=8, got {v}")),
    };
    let scale = dto.scale.0;
    if !scale.is_finite() || scale == 0.0 {
        return Err(format!(
            "{ctx} scale must be finite and non-zero (metres at height 1 above midlevel), got {scale}"
        ));
    }
    let midlevel = match dto.midlevel {
        None => 0.5,
        Some(v) if v.0.is_finite() && (0.0..=1.0).contains(&v.0) => v.0,
        Some(v) => return Err(format!("{ctx} midlevel must be finite and in [0, 1], got {}", v.0)),
    };
    Ok(Displacement {
        subdivisions,
        scale,
        midlevel,
    })
}

impl Parallax {
    pub fn bevy_method(&self) -> bevy::pbr::ParallaxMappingMethod {
        match self.method {
            ParallaxMethod::Occlusion => bevy::pbr::ParallaxMappingMethod::Occlusion,
            ParallaxMethod::Relief { steps } => {
                bevy::pbr::ParallaxMappingMethod::Relief { max_steps: steps }
            }
        }
    }
}

/// JSON summary for MCP `describe_scene` (null when both are off).
/// Used by `mcp.rs`, which only the native binary compiles.
#[allow(dead_code)]
pub fn describe(parallax: Option<&Parallax>, displacement: Option<&Displacement>) -> serde_json::Value {
    if parallax.is_none() && displacement.is_none() {
        return serde_json::Value::Null;
    }
    serde_json::json!({
        "parallax": parallax.map(|p| serde_json::json!({
            "method": match p.method { ParallaxMethod::Occlusion => "occlusion", ParallaxMethod::Relief { .. } => "relief" },
            "relief_steps": match p.method { ParallaxMethod::Relief { steps } => Some(steps), _ => None },
            "layers": p.layers,
        })),
        "displacement": displacement.map(|d| serde_json::json!({
            "subdivisions": d.subdivisions,
            "scale": d.scale,
            "midlevel": d.midlevel,
        })),
    })
}

/// Triangle count of `mesh` (indexed triangle list), for the budget
/// check at parse time.
pub fn triangle_count(mesh: &Mesh) -> usize {
    match mesh.indices() {
        Some(Indices::U16(v)) => v.len() / 3,
        Some(Indices::U32(v)) => v.len() / 3,
        None => 0,
    }
}

/// Bilinear sample of the height slot at mesh UV `uv` (after the
/// material's UV placement), honouring the map's wrap mode. Texel
/// centres sit at (i + 0.5) / w, like the GPU sampler.
pub fn sample_height(map: &MapSpec, uv: UvTransform, at: [f32; 2]) -> f32 {
    let a = uv.affine();
    let p = a.transform_point2(Vec2::from_array(at));
    let (w, h) = (map.pixels.width as i64, map.pixels.height as i64);
    let x = p.x * w as f32 - 0.5;
    let y = p.y * h as f32 - 0.5;
    let x0 = libm::floorf(x);
    let y0 = libm::floorf(y);
    let fx = x - x0;
    let fy = y - y0;
    let (x0, y0) = (x0 as i64, y0 as i64);
    let s = |xi: i64, yi: i64| -> f32 {
        crate::texture::scalar_at(map, map.wrap.index(xi, w), map.wrap.index(yi, h))
    };
    if map.filter == crate::texture::Filter::Nearest {
        let xi = libm::floorf(p.x * w as f32) as i64;
        let yi = libm::floorf(p.y * h as f32) as i64;
        return s(xi, yi);
    }
    // Saturating: `as i64` saturates on huge coordinates and a plain
    // `+ 1` would then overflow (WP8 bound).
    let (x1, y1) = (x0.saturating_add(1), y0.saturating_add(1));
    let a0 = s(x0, y0) + (s(x1, y0) - s(x0, y0)) * fx;
    let a1 = s(x0, y1) + (s(x1, y1) - s(x0, y1)) * fx;
    a0 + (a1 - a0) * fy
}

/// Group vertex indices whose positions coincide (within `tol` in
/// every component), in deterministic order. `positions` are finite
/// (Bevy primitives). Returns groups in founding order; each group's
/// members are in sorted-position order.
///
/// Sweep in lexicographic position order; each vertex joins the
/// lowest-numbered earlier group whose anchor (first member) is within
/// `tol` on all three axes, else founds a new group. Until WP8 the
/// candidates were a list of "open" anchors trimmed by x only, which is
/// quadratic on faces normal to X (every vertex of such a face shares
/// x). The candidates now come from a uniform grid of cell `2 * tol`
/// (27 neighbouring cells), which returns exactly the same groups: an
/// anchor the old sweep had closed fails the x test for every later
/// vertex too (x is non-decreasing along the sweep and float
/// subtraction is monotonic), and a match is never more than one cell
/// away (keys are taken relative to the mesh minimum, so the key error
/// is a few hundredths of a cell). `tests::group_coincident_matches_sweep`
/// checks the two against each other.
pub(crate) fn group_coincident(positions: &[Vec3], tol: f32) -> Vec<Vec<usize>> {
    assert!(positions.iter().all(|p| p.is_finite()));
    let mut order: Vec<usize> = (0..positions.len()).collect();
    order.sort_by(|&a, &b| {
        positions[a]
            .to_array()
            .partial_cmp(&positions[b].to_array())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let lo = positions.iter().fold(Vec3::splat(f32::INFINITY), |a, p| a.min(*p));
    let cell = 2.0 * tol;
    let grid = tol > 0.0 && cell.is_finite();
    let key = |p: [f32; 3]| -> [i64; 3] {
        if grid {
            [
                libm::floorf((p[0] - lo.x) / cell) as i64,
                libm::floorf((p[1] - lo.y) / cell) as i64,
                libm::floorf((p[2] - lo.z) / cell) as i64,
            ]
        } else {
            // tol <= 0: only exact equality matches (`+ 0.0` folds -0 into +0).
            [(p[0] + 0.0).to_bits() as i64, (p[1] + 0.0).to_bits() as i64, (p[2] + 0.0).to_bits() as i64]
        }
    };
    let reach: i64 = if grid { 1 } else { 0 };
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut anchors: Vec<[f32; 3]> = Vec::new();
    // Cell -> group indices founded in it, ascending.
    let mut cells: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
    for &vi in &order {
        let p = positions[vi].to_array();
        let k = key(p);
        let mut placed: Option<usize> = None;
        for dx in -reach..=reach {
            for dy in -reach..=reach {
                for dz in -reach..=reach {
                    let Some(list) = cells.get(&[k[0] + dx, k[1] + dy, k[2] + dz]) else {
                        continue;
                    };
                    for &gi in list {
                        if placed.is_some_and(|b| gi >= b) {
                            break;
                        }
                        let a = anchors[gi];
                        if (p[0] - a[0]).abs() <= tol
                            && (p[1] - a[1]).abs() <= tol
                            && (p[2] - a[2]).abs() <= tol
                        {
                            placed = Some(gi);
                            break;
                        }
                    }
                }
            }
        }
        let gi = match placed {
            Some(g) => g,
            None => {
                groups.push(Vec::new());
                anchors.push(p);
                let g = groups.len() - 1;
                cells.entry(k).or_default().push(g);
                g
            }
        };
        groups[gi].push(vi);
    }
    groups
}

/// Subdivide + displace + recompute normals. `mesh` must be an indexed
/// triangle list with positions, normals and UV0 (every engine shape
/// is). Vertices that share a position displace together, by one
/// averaged normal and one averaged height per coincident group, so
/// hard edges stay closed; a lone vertex moves along its own normal.
/// Returns a fresh mesh with those three attributes.
pub fn displace_mesh(
    mesh: &Mesh,
    height: &MapSpec,
    uv: UvTransform,
    d: &Displacement,
) -> Result<Mesh, String> {
    let pos = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .and_then(|v| v.as_float3())
        .ok_or("mesh has no float3 positions")?;
    let nrm = mesh
        .attribute(Mesh::ATTRIBUTE_NORMAL)
        .and_then(|v| v.as_float3())
        .ok_or("mesh has no float3 normals")?;
    let uvs = match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        Some(VertexAttributeValues::Float32x2(v)) => v.clone(),
        _ => return Err("mesh has no float2 UV0".into()),
    };
    let mut p: Vec<Vec3> = pos.iter().map(|a| Vec3::from_array(*a)).collect();
    let mut n: Vec<Vec3> = nrm.iter().map(|a| Vec3::from_array(*a)).collect();
    let mut t: Vec<Vec2> = uvs.iter().map(|a| Vec2::from_array(*a)).collect();
    let mut idx: Vec<u32> = match mesh.indices() {
        Some(Indices::U16(v)) => v.iter().map(|&i| i as u32).collect(),
        Some(Indices::U32(v)) => v.clone(),
        None => return Err("mesh has no indices".into()),
    };
    if idx.len() / 3 * (1usize << (2 * d.subdivisions)) > MAX_DISPLACED_TRIANGLES {
        return Err(format!(
            "subdividing {} triangles {} times exceeds {MAX_DISPLACED_TRIANGLES} triangles",
            idx.len() / 3,
            d.subdivisions
        ));
    }
    for _ in 0..d.subdivisions {
        let mut mid: HashMap<(u32, u32), u32> = HashMap::new();
        let mut out = Vec::with_capacity(idx.len() * 4);
        let mut midpoint = |a: u32, b: u32, p: &mut Vec<Vec3>, n: &mut Vec<Vec3>, t: &mut Vec<Vec2>| -> u32 {
            let key = (a.min(b), a.max(b));
            if let Some(&m) = mid.get(&key) {
                return m;
            }
            let (ia, ib) = (a as usize, b as usize);
            p.push((p[ia] + p[ib]) * 0.5);
            n.push((n[ia] + n[ib]).normalize_or_zero());
            t.push((t[ia] + t[ib]) * 0.5);
            let m = (p.len() - 1) as u32;
            mid.insert(key, m);
            m
        };
        for tri in idx.chunks_exact(3) {
            let (a, b, c) = (tri[0], tri[1], tri[2]);
            let ab = midpoint(a, b, &mut p, &mut n, &mut t);
            let bc = midpoint(b, c, &mut p, &mut n, &mut t);
            let ca = midpoint(c, a, &mut p, &mut n, &mut t);
            out.extend_from_slice(&[a, ab, ca, ab, b, bc, ca, bc, c, ab, bc, ca]);
        }
        idx = out;
    }
    // Seal split vertices (cube edges; see §2): vertices that share a
    // position displace together, by one shared normal and height.
    // tol is relative to the mesh size (§2.4); a lone vertex takes
    // the exact old path, so meshes without split vertices are
    // bit-identical after this change.
    let tol = if p.is_empty() {
        0.0
    } else {
        let mut lo = p[0];
        let mut hi = p[0];
        for v in &p[1..] {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
        (hi - lo).length() * 1e-6
    };
    for g in group_coincident(&p, tol) {
        if g.len() == 1 {
            let i = g[0];
            let hgt = sample_height(height, uv, t[i].to_array());
            p[i] += n[i] * (d.scale * (hgt - d.midlevel));
        } else {
            let mut sum_n = Vec3::ZERO;
            let mut sum_h = 0.0f32;
            for &i in &g {
                sum_n += n[i];
                sum_h += sample_height(height, uv, t[i].to_array());
            }
            let avg_n = if sum_n.length() < 1e-6 {
                n[g[0]]
            } else {
                sum_n.normalize()
            };
            let avg_h = sum_h / g.len() as f32;
            let dv = avg_n * (d.scale * (avg_h - d.midlevel));
            for &i in &g {
                p[i] += dv;
            }
        }
    }
    let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    m.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        p.iter().map(|v| v.to_array()).collect::<Vec<[f32; 3]>>(),
    );
    m.insert_attribute(
        Mesh::ATTRIBUTE_NORMAL,
        n.iter().map(|v| v.to_array()).collect::<Vec<[f32; 3]>>(),
    );
    m.insert_attribute(
        Mesh::ATTRIBUTE_UV_0,
        t.iter().map(|v| v.to_array()).collect::<Vec<[f32; 2]>>(),
    );
    m.insert_indices(Indices::U32(idx));
    m.try_compute_smooth_normals()
        .map_err(|e| format!("recomputing normals failed: {e}"))?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texture::*;
    use std::sync::Arc;

    fn height_map(w: u32, h: u32, f: impl Fn(u32, u32) -> u16) -> MapSpec {
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = f(x, y);
                data.extend_from_slice(&[v, v, v, 65535]);
            }
        }
        MapSpec {
            slot: MapSlot::Height,
            source: MapSource::File {
                path: "h".into(),
                resolved: "h".into(),
            },
            uv: UvTransform::default(),
            wrap: Wrap::Repeat,
            filter: Filter::Linear,
            strength: 0.05,
            color_space: ColorSpace::Linear,
            channel: Channel::R,
            flip_y: false,
            pixels: Arc::new(Pixels {
                width: w,
                height: h,
                data,
            }),
        }
    }

    #[test]
    fn subdivision_counts_and_flat_height_keeps_plane_flat() {
        let base = Mesh::from(Plane3d::new(Vec3::Y, Vec2::splat(1.0)));
        assert_eq!(triangle_count(&base), 2);
        let map = height_map(4, 4, |_, _| 32768);
        let d = Displacement {
            subdivisions: 3,
            scale: 1.0,
            midlevel: 32768.0 / 65535.0,
        };
        let m = displace_mesh(&base, &map, UvTransform::default(), &d).unwrap();
        assert_eq!(triangle_count(&m), 2 * 64);
        let pos = m.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().as_float3().unwrap();
        assert!(pos.iter().all(|p| p[1].abs() < 1e-5));
        // Deterministic.
        let m2 = displace_mesh(&base, &map, UvTransform::default(), &d).unwrap();
        assert_eq!(
            m.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().as_float3(),
            m2.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().as_float3()
        );
    }

    #[test]
    fn white_rises_black_sinks() {
        let base = Mesh::from(Plane3d::new(Vec3::Y, Vec2::splat(1.0)));
        // Left half (u < 0.5) black, right half white; nearest.
        let mut map = height_map(2, 1, |x, _| if x == 0 { 0 } else { 65535 });
        map.filter = Filter::Nearest;
        let d = Displacement {
            subdivisions: 2,
            scale: 0.5,
            midlevel: 0.5,
        };
        let m = displace_mesh(&base, &map, UvTransform::default(), &d).unwrap();
        let pos = m.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().as_float3().unwrap();
        let uvs = match m.attribute(Mesh::ATTRIBUTE_UV_0).unwrap() {
            VertexAttributeValues::Float32x2(v) => v.clone(),
            _ => unreachable!(),
        };
        for (p, uv) in pos.iter().zip(uvs) {
            if uv[0] < 0.49 {
                assert!((p[1] + 0.25).abs() < 1e-5, "{p:?} {uv:?}");
            } else if uv[0] > 0.51 && uv[0] < 0.99 {
                assert!((p[1] - 0.25).abs() < 1e-5, "{p:?} {uv:?}");
            }
        }
    }

    #[test]
    fn knob_validation() {
        let e = resolve_parallax(
            &ParallaxDto { method: Some("steep".into()), layers: None, relief_steps: None },
            "t",
        )
        .unwrap_err();
        assert!(e.contains("occlusion, relief"));
        let e = resolve_parallax(
            &ParallaxDto { method: None, layers: None, relief_steps: Some(3) },
            "t",
        )
        .unwrap_err();
        assert!(e.contains("relief_steps only applies"));
        assert!(resolve_parallax(
            &ParallaxDto { method: None, layers: Some(0), relief_steps: None },
            "t"
        )
        .is_err());
        let ok = resolve_parallax(
            &ParallaxDto { method: Some("relief".into()), layers: Some(32), relief_steps: None },
            "t",
        )
        .unwrap();
        assert_eq!(ok.method, ParallaxMethod::Relief { steps: 5 });
        let dd = |s: f32, sub: Option<u32>, mid: Option<f32>| DisplacementDto {
            subdivisions: sub,
            scale: FlexF32(s),
            midlevel: mid.map(FlexF32),
        };
        assert!(resolve_displacement(&dd(0.0, None, None), "t").unwrap_err().contains("non-zero"));
        assert!(resolve_displacement(&dd(0.1, Some(9), None), "t").unwrap_err().contains("0..=8"));
        assert!(resolve_displacement(&dd(0.1, None, Some(1.5)), "t").unwrap_err().contains("midlevel"));
        let ok = resolve_displacement(&dd(-0.1, None, None), "t").unwrap();
        assert_eq!((ok.subdivisions, ok.midlevel), (4, 0.5));
    }

    fn checker_map() -> MapSpec {
        let mut map = height_map(4, 4, |x, y| if (x + y) % 2 == 0 { 0 } else { 65535 });
        map.filter = Filter::Nearest;
        map
    }

    fn aabb_tol(p: &[Vec3]) -> f32 {
        let mut lo = p[0];
        let mut hi = p[0];
        for v in &p[1..] {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
        (hi - lo).length() * 1e-6
    }

    fn output_positions(m: &Mesh) -> Vec<Vec3> {
        m.attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap()
            .iter()
            .map(|a| Vec3::from_array(*a))
            .collect()
    }

    #[test]
    fn cube_corner_groups_displace_together() {
        let map = checker_map();
        let d = Displacement {
            subdivisions: 0,
            scale: 0.12,
            midlevel: 0.5,
        };
        for sub in [0, 1, 2] {
            let d = Displacement {
                subdivisions: sub,
                ..d
            };
            let base = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
            let m = displace_mesh(&base, &map, UvTransform::default(), &d).unwrap();
            let p = output_positions(&m);
            let groups = group_coincident(&p, aabb_tol(&p));
            let mut corners = 0;
            for g in &groups {
                assert!(g.len() <= 3, "group {g:?} has more than 3 members");
                if g.len() == 3 {
                    corners += 1;
                }
                for &a in g {
                    for &b in g {
                        assert_eq!(
                            (p[a] - p[b]).length(),
                            0.0,
                            "group {g:?} spread at subdivisions {sub}"
                        );
                    }
                }
            }
            assert_eq!(corners, 8, "subdivisions {sub}: expected 8 corner groups");
        }
    }

    #[test]
    fn singleton_meshes_bit_identical() {
        let map = checker_map();
        let d = Displacement {
            subdivisions: 0,
            scale: 0.12,
            midlevel: 0.5,
        };
        for base in [
            Mesh::from(Sphere::new(1.0)),
            Mesh::from(Plane3d::new(Vec3::Y, Vec2::splat(0.5))),
            Mesh::from(Circle::new(1.0)),
        ] {
            let m = displace_mesh(&base, &map, UvTransform::default(), &d).unwrap();
            let p = output_positions(&m);
            let bpos = base
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .unwrap();
            let bnrm = base
                .attribute(Mesh::ATTRIBUTE_NORMAL)
                .unwrap()
                .as_float3()
                .unwrap();
            let buvs = match base.attribute(Mesh::ATTRIBUTE_UV_0).unwrap() {
                VertexAttributeValues::Float32x2(v) => v.clone(),
                _ => unreachable!(),
            };
            for i in 0..p.len() {
                let hgt = sample_height(&map, UvTransform::default(), buvs[i]);
                let expected = Vec3::from_array(bpos[i])
                    + Vec3::from_array(bnrm[i]) * (d.scale * (hgt - d.midlevel));
                assert_eq!(p[i], expected, "vertex {i} differs from the old per-vertex formula");
            }
        }
        // Sphere at subdivisions 2: the grouping must never merge
        // distinct vertices at high subdivisions.
        let d2 = Displacement {
            subdivisions: 2,
            ..d
        };
        let base = Mesh::from(Sphere::new(1.0));
        let m = displace_mesh(&base, &map, UvTransform::default(), &d2).unwrap();
        let p = output_positions(&m);
        let groups = group_coincident(&p, aabb_tol(&p));
        assert!(
            groups.iter().all(|g| g.len() == 1),
            "sphere at subdivisions 2 has a non-singleton group"
        );
    }

    /// The pre-WP8 sweep, kept as the oracle for the grid version.
    fn group_coincident_sweep(positions: &[Vec3], tol: f32) -> Vec<Vec<usize>> {
        let mut order: Vec<usize> = (0..positions.len()).collect();
        order.sort_by(|&a, &b| {
            positions[a]
                .to_array()
                .partial_cmp(&positions[b].to_array())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut groups: Vec<Vec<usize>> = Vec::new();
        let mut open: Vec<(usize, [f32; 3])> = Vec::new();
        for &vi in &order {
            let p = positions[vi].to_array();
            let mut placed = None;
            for (gi, anchor) in open.iter() {
                if (p[0] - anchor[0]).abs() <= tol
                    && (p[1] - anchor[1]).abs() <= tol
                    && (p[2] - anchor[2]).abs() <= tol
                {
                    placed = Some(*gi);
                    break;
                }
            }
            let gi = match placed {
                Some(g) => g,
                None => {
                    groups.push(Vec::new());
                    open.push((groups.len() - 1, p));
                    groups.len() - 1
                }
            };
            groups[gi].push(vi);
            open.retain(|(_, a)| (p[0] - a[0]).abs() <= tol);
        }
        groups
    }

    #[test]
    fn group_coincident_matches_sweep() {
        // Subdivided engine shapes (the real input) ...
        for (base, sub) in [
            (Mesh::from(Cuboid::new(1.0, 1.0, 1.0)), 4u32),
            (Mesh::from(Sphere::new(1.0)), 2),
            (Mesh::from(Plane3d::new(Vec3::Y, Vec2::splat(0.5))), 4),
        ] {
            let map = height_map(4, 4, |_, _| 32768);
            let d = Displacement { subdivisions: sub, scale: 0.0, midlevel: 0.5 };
            let m = displace_mesh(&base, &map, UvTransform::default(), &d).unwrap();
            let p = output_positions(&m);
            let tol = aabb_tol(&p);
            assert_eq!(group_coincident(&p, tol), group_coincident_sweep(&p, tol));
        }
        // ... and a dense jittered cloud with off-centre coordinates,
        // near-ties at the tolerance, -0.0 and tol = 0.
        let mut st: u64 = 0x1234_5678;
        let mut r = || {
            st = st.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((st >> 40) as f32) / 16_777_216.0
        };
        let tol = 1e-3;
        let mut pts = Vec::new();
        for _ in 0..3000 {
            let base = Vec3::new((r() * 8.0).floor(), (r() * 8.0).floor(), (r() * 8.0).floor()) * 0.01 + Vec3::splat(100.0);
            let j = Vec3::new(r() - 0.5, r() - 0.5, r() - 0.5) * (2.2 * tol);
            pts.push(base + j);
        }
        pts.push(Vec3::new(-0.0, 0.0, 0.0));
        pts.push(Vec3::new(0.0, -0.0, 0.0));
        for t in [tol, 0.0, 2.5e-4] {
            assert_eq!(group_coincident(&pts, t), group_coincident_sweep(&pts, t), "tol {t}");
        }
    }

    #[test]
    fn group_coincident_adversarial() {
        let positions = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.5, 0.0, 0.0),
            Vec3::new(1e-7, 0.0, 0.0),
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(5e-8, 10.0, 0.0),
        ];
        let tol = 1e-6 * (200.0f32).sqrt();
        let groups = group_coincident(&positions, tol);
        assert_eq!(
            groups,
            vec![vec![0, 2, 4], vec![6], vec![3], vec![1, 5]]
        );
        assert_eq!(group_coincident(&positions, tol), groups);
    }

    #[test]
    fn cube_corner_average_normal_and_height() {
        let d = Displacement {
            subdivisions: 0,
            scale: 0.12,
            midlevel: 0.5,
        };
        let base = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
        // (a) Checker map: the (+,+,+) corner's three copies
        // (members [2, 10, 19]) all sample height 0, mean 0.0.
        let map = checker_map();
        let m = displace_mesh(&base, &map, UvTransform::default(), &d).unwrap();
        let p = output_positions(&m);
        let corner = [2, 10, 19];
        for &i in &corner[1..] {
            assert_eq!(p[i], p[corner[0]], "corner copies split");
        }
        let disp = p[corner[0]] - Vec3::new(0.5, 0.5, 0.5);
        let dir = disp.normalize();
        let expected_dir = -Vec3::new(1.0, 1.0, 1.0).normalize();
        assert!(
            (dir - expected_dir).length() < 1e-5,
            "corner direction {dir:?}, want {expected_dir:?}"
        );
        assert!(
            (disp.length() - 0.06).abs() < 1e-6,
            "corner magnitude {}, want 0.06",
            disp.length()
        );
        // (b) Height averaging: a 2x2 Clamp Nearest X-checker map
        // (1.0 off-diagonal, 0.0 on-diagonal) gives corner (+,-,+)
        // (members [1, 11, 20]) heights [1, 1, 0], mean 2/3.
        let mut xmap = height_map(2, 2, |x, y| if x == y { 0 } else { 65535 });
        xmap.filter = Filter::Nearest;
        xmap.wrap = Wrap::Clamp;
        let m = displace_mesh(&base, &xmap, UvTransform::default(), &d).unwrap();
        let p = output_positions(&m);
        let expected =
            Vec3::new(0.5, -0.5, 0.5) + Vec3::new(1.0, -1.0, 1.0).normalize() * 0.02;
        for i in [1, 11, 20] {
            assert!(
                (p[i] - expected).length() < 1e-6,
                "corner (+,-,+) member {i} at {:?}, want {expected:?}",
                p[i]
            );
        }
    }

    #[test]
    fn zero_sum_fallback_uses_first_member_normal() {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
            ],
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_NORMAL,
            vec![
                [1.0, 0.0, 0.0],
                [-1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0],
            ],
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_UV_0,
            vec![[0.0, 0.0], [0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
        );
        mesh.insert_indices(Indices::U32(vec![0, 2, 3, 1, 2, 3]));
        let map = height_map(2, 2, |_, _| 65535);
        let d = Displacement {
            subdivisions: 0,
            scale: 0.12,
            midlevel: 0.5,
        };
        let out = displace_mesh(&mesh, &map, UvTransform::default(), &d).unwrap();
        let p = output_positions(&out);
        assert_eq!(p[0], Vec3::new(0.06, 0.0, 0.0));
        assert_eq!(p[1], Vec3::new(0.06, 0.0, 0.0));
        assert!(p.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn displace_mesh_is_deterministic() {
        let map = checker_map();
        let d = Displacement {
            subdivisions: 2,
            scale: 0.12,
            midlevel: 0.5,
        };
        let base = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
        let m1 = displace_mesh(&base, &map, UvTransform::default(), &d).unwrap();
        let m2 = displace_mesh(&base, &map, UvTransform::default(), &d).unwrap();
        for attr in [
            Mesh::ATTRIBUTE_POSITION,
            Mesh::ATTRIBUTE_NORMAL,
            Mesh::ATTRIBUTE_UV_0,
        ] {
            assert_eq!(m1.attribute(attr), m2.attribute(attr), "{attr:?} differs");
        }
    }
}
