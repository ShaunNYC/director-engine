//! `[entity.geometry]`: the segment counts of the round primitives and
//! the inputs of the generators (`extrude`, `lathe`, `tube`, `mesh`).
//!
//! The four round primitives are Bevy's own mesh builders
//! (`bevy_mesh`): `cylinder` = `CylinderMeshBuilder`, `cone` =
//! `ConicalFrustumMeshBuilder` (top radius 0, or the optional third
//! size value — a frustum's slanted per-vertex normals keep the tip
//! well defined, where Bevy's `ConeMeshBuilder` writes a zero tip
//! normal on purpose), `capsule` = `Capsule3dMeshBuilder`, `torus` =
//! `TorusMeshBuilder`. The generators live in `crate::geometry`.
//!
//! Every shape is built once, at parse time, so a bad outline, an
//! out-of-range index or a segment count over the cap is a validation
//! error naming the entity and the key, never a render-time panic.

use super::*;
use crate::geometry::{self as gen, TubeCurve};
use std::sync::Arc;

/// The `[entity.geometry]` table. Which keys apply depends on the
/// entity's `shape`; a key the shape does not take is a hard error
/// naming the key and the keys it does take. Unknown keys are a hard
/// error (`deny_unknown_fields`).
#[derive(Deserialize, Clone, Default)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct GeometryDto {
    /// Segments around the axis: cylinder / cone / capsule (default 32),
    /// torus main ring (default 32), lathe (default 32), tube (default
    /// 12). Integer 3..=256.
    #[serde(default)]
    pub(super) segments: Option<u32>,
    /// Segments along the other direction: cylinder / cone height
    /// segments (default 1, 1..=256), capsule latitudes (even, 4..=256,
    /// default 16), torus tube segments (3..=256, default 24).
    #[serde(default)]
    pub(super) rings: Option<u32>,
    /// extrude: the outline, [[x, y], ...] in the XY plane (3..=256
    /// points, a simple polygon, either winding; do not repeat the
    /// first point). lathe: the profile, [[radius, y], ...] (2..=256
    /// points, radius >= 0).
    #[serde(default)]
    pub(super) points: Option<Vec<[FlexF32; 2]>>,
    /// extrude: depth along Z (required, > 0); the solid spans
    /// [-depth/2, depth/2].
    #[serde(default)]
    pub(super) depth: Option<FlexF32>,
    /// extrude: rounded bevel radius (default 0 = sharp edges); at most
    /// depth / 2, and small enough that the inset outline stays simple.
    #[serde(default)]
    pub(super) bevel: Option<FlexF32>,
    /// extrude: bevel rounding steps, 1..=16 (default 3); needs bevel > 0.
    #[serde(default)]
    pub(super) bevel_segments: Option<u32>,
    /// lathe: sweep angle in degrees, (0, 360] (default 360). Below 360
    /// the surface is open at both sides.
    #[serde(default)]
    pub(super) angle: Option<FlexF32>,
    /// tube: the path, [[x, y, z], ...] (2..=256 points; 3 or more when
    /// closed).
    #[serde(default)]
    pub(super) path: Option<Vec<[FlexF32; 3]>>,
    /// tube: how the path is interpolated: `catmull_rom` (default, Bevy
    /// Catmull-Rom spline through the points) or `polyline` (one ring
    /// per point).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(crate::geometry::VALID_TUBE_CURVES))))]
    pub(super) curve: Option<String>,
    /// tube: radius (required, > 0).
    #[serde(default)]
    pub(super) radius: Option<FlexF32>,
    /// tube: samples along a catmull_rom path, 1..=1024 (default 64).
    #[serde(default)]
    pub(super) path_segments: Option<u32>,
    /// tube: join the end back to the start (default false; an open
    /// tube gets flat end caps).
    #[serde(default)]
    pub(super) closed: Option<bool>,
    /// mesh: vertex positions [[x, y, z], ...] (3..=65536).
    #[serde(default)]
    pub(super) positions: Option<Vec<[FlexF32; 3]>>,
    /// mesh: flat triangle list of vertex indices (a multiple of 3,
    /// counter-clockwise = front face; at most 65536 triangles).
    #[serde(default)]
    pub(super) indices: Option<Vec<u32>>,
    /// mesh: optional per-vertex normals (one per position, non-zero;
    /// normalized). Omitted = smooth normals computed from the triangles.
    #[serde(default)]
    pub(super) normals: Option<Vec<[FlexF32; 3]>>,
    /// mesh: optional per-vertex UVs (one per position). Omitted = a
    /// planar projection onto the two largest bounding-box axes.
    #[serde(default)]
    pub(super) uvs: Option<Vec<[FlexF32; 2]>>,
}

/// A shape's built mesh, shared by every instance of one `[[entity]]`.
#[derive(Debug)]
pub struct EntityGeometry {
    pub mesh: Mesh,
    /// Closed surface (every welded edge shared by two triangles):
    /// the toon outline default, and whether `outline = true` is valid.
    pub closed: bool,
}

pub(super) const VALID_GEOMETRY_KEYS_BY_SHAPE: &[(Shape, &[&str])] = &[
    (Shape::Cylinder, &["segments", "rings"]),
    (Shape::Cone, &["segments", "rings"]),
    (Shape::Capsule, &["segments", "rings"]),
    (Shape::Torus, &["segments", "rings"]),
    (Shape::Extrude, &["points", "depth", "bevel", "bevel_segments"]),
    (Shape::Lathe, &["points", "segments", "angle"]),
    (Shape::Tube, &["path", "radius", "segments", "path_segments", "curve", "closed"]),
    (Shape::Mesh, &["positions", "indices", "normals", "uvs"]),
];

fn present_keys(g: &GeometryDto) -> Vec<&'static str> {
    let mut k = Vec::new();
    let mut add = |on: bool, name: &'static str| {
        if on {
            k.push(name);
        }
    };
    add(g.segments.is_some(), "segments");
    add(g.rings.is_some(), "rings");
    add(g.points.is_some(), "points");
    add(g.depth.is_some(), "depth");
    add(g.bevel.is_some(), "bevel");
    add(g.bevel_segments.is_some(), "bevel_segments");
    add(g.angle.is_some(), "angle");
    add(g.path.is_some(), "path");
    add(g.curve.is_some(), "curve");
    add(g.radius.is_some(), "radius");
    add(g.path_segments.is_some(), "path_segments");
    add(g.closed.is_some(), "closed");
    add(g.positions.is_some(), "positions");
    add(g.indices.is_some(), "indices");
    add(g.normals.is_some(), "normals");
    add(g.uvs.is_some(), "uvs");
    k
}

/// Size rules of the round primitives (and "no size" for generators):
/// `(wanted text, length ok)`.
pub(super) fn size_rule(shape: Shape, len: usize) -> (&'static str, bool) {
    match shape {
        Shape::Cube => ("3 values [x, y, z]", len == 3),
        Shape::Sphere | Shape::Disc => ("1 value [radius]", len == 1),
        Shape::Plane => ("1 value [width] or 2 values [width, depth]", len == 1 || len == 2),
        Shape::Cylinder => ("2 values [radius, height]", len == 2),
        Shape::Cone => (
            "2 values [radius, height] or 3 values [bottom_radius, height, top_radius]",
            len == 2 || len == 3,
        ),
        Shape::Capsule => ("2 values [radius, length] (length = the straight middle, without the caps)", len == 2),
        Shape::Torus => ("2 values [major_radius, minor_radius]", len == 2),
        Shape::Extrude | Shape::Lathe | Shape::Tube | Shape::Mesh => ("no value", len == 0),
    }
}

fn v2(p: &[[FlexF32; 2]]) -> Vec<[f32; 2]> {
    p.iter().map(|v| [v[0].0, v[1].0]).collect()
}

fn v3(p: &[[FlexF32; 3]]) -> Vec<[f32; 3]> {
    p.iter().map(|v| [v[0].0, v[1].0, v[2].0]).collect()
}

/// Build the mesh of a new shape (cylinder .. mesh). `None` for the
/// four original shapes, whose meshes `setup` builds as before (an
/// `[entity.geometry]` table on one of them is a hard error).
pub(super) fn resolve_geometry(
    shape: Shape,
    size: &[f32],
    g: Option<&GeometryDto>,
    name: &str,
    source: &str,
) -> Result<Option<Arc<EntityGeometry>>, String> {
    let shape_name = shape.name();
    let err = |m: String| format!("{source}: entity {name:?} (shape {shape_name:?}): {m}");
    let Some(allowed) = VALID_GEOMETRY_KEYS_BY_SHAPE.iter().find(|(s, _)| *s == shape).map(|(_, k)| *k) else {
        if g.is_some() {
            return Err(err(
                "[entity.geometry] does not apply to cube / sphere / disc / plane (their meshes have no segment or generator knobs); remove the table".into(),
            ));
        }
        return Ok(None);
    };
    let empty = GeometryDto::default();
    let g = g.unwrap_or(&empty);
    for key in present_keys(g) {
        if !allowed.contains(&key) {
            return Err(err(format!(
                "[entity.geometry] `{key}` does not apply to this shape; shape {shape_name:?} takes: {}",
                allowed.join(", ")
            )));
        }
    }
    let required = |on: bool, key: &str, what: &str| -> Result<(), String> {
        if on {
            Ok(())
        } else {
            Err(err(format!("[entity.geometry] `{key}` is required ({what})")))
        }
    };
    let count = |key: &str, v: Option<u32>, default: u32, lo: u32, hi: u32| -> Result<u32, String> {
        let v = v.unwrap_or(default);
        if (lo..=hi).contains(&v) {
            Ok(v)
        } else {
            Err(err(format!("[entity.geometry] {key} must be an integer in {lo}..={hi}, got {v}")))
        }
    };
    // Round primitives: size values are dimensions, finite and > 0.
    if matches!(shape, Shape::Cylinder | Shape::Cone | Shape::Capsule | Shape::Torus) {
        if let Some(v) = size.iter().find(|v| !v.is_finite() || **v <= 0.0) {
            // A cone's top radius may be 0 (that is the default cone).
            if !(shape == Shape::Cone && size.len() == 3 && size[2] == 0.0 && size[..2].iter().all(|x| x.is_finite() && *x > 0.0)) {
                return Err(err(format!("size values must be finite and > 0, got {size:?} ({v} is not)")));
            }
        }
    }
    let seg = |default| count("segments", g.segments, default, gen::MIN_SEGMENTS, gen::MAX_SEGMENTS);
    let mesh: Mesh = match shape {
        Shape::Cylinder => {
            let rings = count("rings", g.rings, 1, 1, gen::MAX_RINGS)?;
            Cylinder::new(size[0], size[1]).mesh().resolution(seg(32)?).segments(rings).build()
        }
        Shape::Cone => {
            let rings = count("rings", g.rings, 1, 1, gen::MAX_RINGS)?;
            let top = size.get(2).copied().unwrap_or(0.0);
            let mut m = ConicalFrustum { radius_top: top, radius_bottom: size[0], height: size[1] }
                .mesh()
                .resolution(seg(32)?)
                .segments(rings)
                .build();
            gen::drop_degenerate_triangles(&mut m);
            m
        }
        Shape::Capsule => {
            let rings = count("rings", g.rings, 16, 4, gen::MAX_RINGS)?;
            if rings % 2 != 0 {
                return Err(err(format!(
                    "[entity.geometry] rings (capsule latitudes, split evenly between the two caps) must be even, got {rings}"
                )));
            }
            Capsule3d::new(size[0], size[1]).mesh().longitudes(seg(32)?).latitudes(rings).build()
        }
        Shape::Torus => {
            if size[1] >= size[0] {
                return Err(err(format!(
                    "size [major_radius, minor_radius] needs minor_radius < major_radius (got {size:?}); a larger tube radius makes the surface pass through itself"
                )));
            }
            let rings = count("rings", g.rings, 24, gen::MIN_SEGMENTS, gen::MAX_RINGS)?;
            Torus { minor_radius: size[1], major_radius: size[0] }
                .mesh()
                .minor_resolution(rings as usize)
                .major_resolution(seg(32)? as usize)
                .build()
        }
        Shape::Extrude => {
            required(g.points.is_some(), "points", "the outline to extrude, [[x, y], ...]")?;
            required(g.depth.is_some(), "depth", "the extrusion depth along Z")?;
            let bevel = g.bevel.map(|b| b.0).unwrap_or(0.0);
            if g.bevel_segments.is_some() && bevel <= 0.0 {
                return Err(err("[entity.geometry] bevel_segments needs bevel > 0 (there is no bevel to round); remove it or set bevel".into()));
            }
            gen::extrude(
                &v2(g.points.as_ref().unwrap()),
                g.depth.unwrap().0,
                bevel,
                g.bevel_segments.unwrap_or(gen::DEFAULT_BEVEL_SEGMENTS),
            )
            .map_err(|m| err(format!("[entity.geometry] {m}")))?
        }
        Shape::Lathe => {
            required(g.points.is_some(), "points", "the profile to revolve, [[radius, y], ...]")?;
            gen::lathe(
                &v2(g.points.as_ref().unwrap()),
                g.segments.unwrap_or(gen::DEFAULT_LATHE_SEGMENTS),
                g.angle.map(|a| a.0).unwrap_or(360.0),
            )
            .map_err(|m| err(format!("[entity.geometry] {m}")))?
        }
        Shape::Tube => {
            required(g.path.is_some(), "path", "the points the tube follows, [[x, y, z], ...]")?;
            required(g.radius.is_some(), "radius", "the tube radius")?;
            let curve = match g.curve.as_deref() {
                None | Some("catmull_rom") => TubeCurve::CatmullRom,
                Some("polyline") => TubeCurve::Polyline,
                Some(other) => {
                    return Err(err(format!(
                        "[entity.geometry] unknown curve {other:?}; valid curves: {}",
                        gen::VALID_TUBE_CURVES
                    )));
                }
            };
            gen::tube(
                &v3(g.path.as_ref().unwrap()),
                g.radius.unwrap().0,
                g.segments.unwrap_or(gen::DEFAULT_TUBE_SEGMENTS),
                g.path_segments,
                curve,
                g.closed.unwrap_or(false),
            )
            .map_err(|m| err(format!("[entity.geometry] {m}")))?
        }
        Shape::Mesh => {
            required(g.positions.is_some(), "positions", "the vertex positions, [[x, y, z], ...]")?;
            required(g.indices.is_some(), "indices", "the triangle list")?;
            let normals = g.normals.as_ref().map(|n| v3(n));
            let uvs = g.uvs.as_ref().map(|u| v2(u));
            gen::custom(
                &v3(g.positions.as_ref().unwrap()),
                g.indices.as_ref().unwrap(),
                normals.as_deref(),
                uvs.as_deref(),
            )
            .map_err(|m| err(format!("[entity.geometry] {m}")))?
        }
        Shape::Cube | Shape::Sphere | Shape::Disc | Shape::Plane => unreachable!("handled above"),
    };
    let closed = match shape {
        Shape::Cylinder | Shape::Cone | Shape::Capsule | Shape::Torus | Shape::Extrude | Shape::Tube => true,
        _ => gen::is_closed(&mesh),
    };
    Ok(Some(Arc::new(EntityGeometry { mesh, closed })))
}
