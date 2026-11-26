//! Geometry generators for `[[entity]]` shapes that Bevy does not build.
//!
//! The four new primitives (`cylinder`, `cone`, `capsule`, `torus`) are
//! Bevy's own mesh builders (`bevy_mesh` `CylinderMeshBuilder`,
//! `ConicalFrustumMeshBuilder`, `Capsule3dMeshBuilder`,
//! `TorusMeshBuilder`) and are built in `scene_file::geometry`. This
//! module holds the generators Bevy has no builder for, each following
//! a proven design:
//!
//! * [`extrude`] — three.js `ExtrudeGeometry`: a simple polygon outline
//!   in the XY plane extruded along Z (centred, like Bevy's
//!   `Extrusion`), with an optional rounded bevel. Bevy's `Extrusion`
//!   only takes convex primitives, so the caps are triangulated with
//!   `spade`'s constrained Delaunay triangulation (already in
//!   Cargo.lock through parry).
//! * [`lathe`] — three.js `LatheGeometry`: a 2D profile `[radius, y]`
//!   revolved about the Y axis, optionally through a partial angle.
//! * [`tube`] — three.js `TubeGeometry`: a circle swept along a path
//!   (Bevy's Catmull-Rom spline from `bevy_curve`, or the polyline
//!   itself), with parallel-transport frames (three.js
//!   `computeFrenetFrames`, including its closed-curve twist fix).
//! * [`custom`] — an inline triangle mesh; missing normals come from
//!   Bevy's `Mesh::compute_smooth_normals`.
//!
//! Every generator validates its input and returns `Err(message)` for
//! bad data (the caller prefixes the entity name); every mesh it returns
//! has finite positions, unit normals, UVs and u32 indices, so materials,
//! texture maps, displacement and normal maps (mikktspace tangents) work
//! on it like on the built-in shapes. Everything here is a pure function
//! of its arguments (no RNG, no hashing of addresses), so the same
//! scene builds the same vertex buffers on every run.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, Mesh, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use bevy_curve::{CubicCardinalSpline, CubicGenerator, CyclicCubicGenerator};
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, TAU};

/// Radial / angular segment counts (every round shape and generator).
pub const MIN_SEGMENTS: u32 = 3;
pub const MAX_SEGMENTS: u32 = 256;
/// Height / latitude / tube segment counts.
pub const MAX_RINGS: u32 = 256;
/// Extrude outline points and lathe profile points.
pub const MAX_OUTLINE_POINTS: usize = 256;
/// Tube path points.
pub const MAX_PATH_POINTS: usize = 256;
/// Tube samples along a Catmull-Rom path.
pub const MAX_PATH_SEGMENTS: u32 = 1024;
/// Bevel rounding steps.
pub const MAX_BEVEL_SEGMENTS: u32 = 16;
/// Inline mesh caps.
pub const MAX_MESH_VERTICES: usize = 65_536;
pub const MAX_MESH_TRIANGLES: usize = 65_536;
/// Cap on the vertex count of any generated mesh (keeps a scene file
/// from asking for millions of vertices through segment knobs).
pub const MAX_GENERATED_VERTICES: usize = 262_144;

/// Default segment counts for the generators.
pub const DEFAULT_LATHE_SEGMENTS: u32 = 32;
pub const DEFAULT_TUBE_SEGMENTS: u32 = 12;
pub const DEFAULT_TUBE_PATH_SEGMENTS: u32 = 64;
pub const DEFAULT_BEVEL_SEGMENTS: u32 = 3;

/// Lathe profile corners sharper than this (degrees between adjacent
/// segment normals) get split vertices, so a cup rim or a flat base
/// shades as a hard edge instead of a smeared average normal.
const LATHE_CREASE_DEG: f32 = 60.0;

/// How a tube path is interpolated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TubeCurve {
    /// Bevy `CubicCardinalSpline::new_catmull_rom` through the points.
    CatmullRom,
    /// Straight segments between the points; one ring per point.
    Polyline,
}

pub const VALID_TUBE_CURVES: &str = "catmull_rom, polyline";

/// Plain vertex buffers, turned into a Bevy `Mesh` at the end.
#[derive(Default)]
struct MeshData {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

impl MeshData {
    fn push(&mut self, p: Vec3, n: Vec3, uv: [f32; 2]) -> u32 {
        let i = self.positions.len() as u32;
        self.positions.push(p.to_array());
        self.normals.push(n.to_array());
        self.uvs.push(uv);
        i
    }

    fn into_mesh(self) -> Result<Mesh, String> {
        if self.positions.len() > MAX_GENERATED_VERTICES {
            return Err(format!(
                "the generated mesh has {} vertices, over the {MAX_GENERATED_VERTICES} limit; lower the segment counts",
                self.positions.len()
            ));
        }
        Ok(Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_indices(Indices::U32(self.indices))
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs))
    }
}

fn check_count(what: &str, v: u32, lo: u32, hi: u32) -> Result<u32, String> {
    if (lo..=hi).contains(&v) {
        Ok(v)
    } else {
        Err(format!("{what} must be an integer in {lo}..={hi}, got {v}"))
    }
}

fn finite2(what: &str, pts: &[[f32; 2]]) -> Result<(), String> {
    if let Some((i, p)) = pts.iter().enumerate().find(|(_, p)| !p.iter().all(|v| v.is_finite())) {
        return Err(format!("{what} point {i} must be finite, got {p:?}"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 2D polygon helpers
// ---------------------------------------------------------------------------

fn signed_area(pts: &[Vec2]) -> f32 {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            a.x * b.y - b.x * a.y
        })
        .sum::<f32>()
        * 0.5
}

fn orient(a: Vec2, b: Vec2, c: Vec2) -> f32 {
    (b - a).perp_dot(c - a)
}

/// Closed segments ab and cd intersect or touch (collinear overlap included).
fn segments_touch(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> bool {
    let on_seg = |p: Vec2, q: Vec2, r: Vec2| {
        r.x >= p.x.min(q.x) && r.x <= p.x.max(q.x) && r.y >= p.y.min(q.y) && r.y <= p.y.max(q.y)
    };
    let d1 = orient(c, d, a);
    let d2 = orient(c, d, b);
    let d3 = orient(a, b, c);
    let d4 = orient(a, b, d);
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0)) && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0)) {
        return true;
    }
    (d1 == 0.0 && on_seg(c, d, a))
        || (d2 == 0.0 && on_seg(c, d, b))
        || (d3 == 0.0 && on_seg(a, b, c))
        || (d4 == 0.0 && on_seg(a, b, d))
}

/// A closed polygon is simple: no repeated points, no edge touching a
/// non-adjacent edge, no adjacent edges folding back onto each other.
fn check_simple(what: &str, pts: &[Vec2]) -> Result<(), String> {
    let n = pts.len();
    for i in 0..n {
        for j in (i + 1)..n {
            if pts[i] == pts[j] {
                return Err(format!(
                    "{what}: points {i} and {j} are the same point {:?} (do not repeat the first point at the end; the outline closes itself)",
                    pts[i].to_array()
                ));
            }
        }
    }
    for i in 0..n {
        let (a, b, c) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
        if orient(a, b, c) == 0.0 && (b - a).dot(c - b) < 0.0 {
            return Err(format!("{what}: the outline folds back on itself at point {i}"));
        }
    }
    for i in 0..n {
        for j in (i + 1)..n {
            // Adjacent edges share a point by construction.
            if j == i + 1 || (i == 0 && j == n - 1) {
                continue;
            }
            if segments_touch(pts[i], pts[(i + 1) % n], pts[j], pts[(j + 1) % n]) {
                return Err(format!(
                    "{what}: edge {i}-{} crosses or touches edge {j}-{} — the outline must be a simple polygon",
                    (i + 1) % n,
                    (j + 1) % n
                ));
            }
        }
    }
    Ok(())
}

/// Even-odd point-in-polygon.
fn point_in_polygon(p: Vec2, pts: &[Vec2]) -> bool {
    let n = pts.len();
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (pts[i], pts[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Triangulate a simple CCW polygon: spade's constrained Delaunay
/// triangulation with the outline as constraint edges, keeping the
/// triangles whose centroid is inside the outline. Returns CCW index
/// triples into `pts`.
fn triangulate(pts: &[Vec2]) -> Result<Vec<[u32; 3]>, String> {
    use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};
    let n = pts.len();
    let vertices: Vec<Point2<f64>> = pts.iter().map(|p| Point2::new(p.x as f64, p.y as f64)).collect();
    let edges: Vec<[usize; 2]> = (0..n).map(|i| [i, (i + 1) % n]).collect();
    let cdt = ConstrainedDelaunayTriangulation::<Point2<f64>>::bulk_load_cdt(vertices, edges)
        .map_err(|e| format!("outline triangulation failed: {e:?}"))?;
    if cdt.num_vertices() != n {
        return Err("outline triangulation merged points (points too close together)".into());
    }
    let mut tris = Vec::new();
    for face in cdt.inner_faces() {
        let v = face.vertices();
        let idx = [v[0].fix().index(), v[1].fix().index(), v[2].fix().index()];
        let c = (pts[idx[0]] + pts[idx[1]] + pts[idx[2]]) / 3.0;
        if !point_in_polygon(c, pts) {
            continue;
        }
        let mut t = [idx[0] as u32, idx[1] as u32, idx[2] as u32];
        if orient(pts[idx[0]], pts[idx[1]], pts[idx[2]]) < 0.0 {
            t.swap(1, 2);
        }
        tris.push(t);
    }
    // A simple polygon with n points always has n - 2 triangles.
    if tris.len() != n - 2 {
        return Err(format!(
            "outline triangulation produced {} triangles for {n} points (expected {}); the outline is degenerate",
            tris.len(),
            n - 2
        ));
    }
    Ok(tris)
}

// ---------------------------------------------------------------------------
// extrude
// ---------------------------------------------------------------------------

/// Extrude a simple polygon outline (XY plane, either winding) along Z,
/// centred on z = 0, with an optional rounded bevel of radius `bevel`
/// (0 = sharp edges). Caps face +Z / -Z.
pub fn extrude(points: &[[f32; 2]], depth: f32, bevel: f32, bevel_segments: u32) -> Result<Mesh, String> {
    if !(3..=MAX_OUTLINE_POINTS).contains(&points.len()) {
        return Err(format!(
            "points needs 3..={MAX_OUTLINE_POINTS} [x, y] points, got {}",
            points.len()
        ));
    }
    finite2("points", points)?;
    if !depth.is_finite() || depth <= 0.0 {
        return Err(format!("depth must be finite and > 0, got {depth}"));
    }
    if !bevel.is_finite() || bevel < 0.0 {
        return Err(format!("bevel must be finite and >= 0, got {bevel}"));
    }
    if 2.0 * bevel > depth {
        return Err(format!(
            "bevel {bevel} is more than half the depth {depth}; the front and back bevels would overlap — lower bevel or raise depth"
        ));
    }
    let segs = if bevel > 0.0 {
        check_count("bevel_segments", bevel_segments, 1, MAX_BEVEL_SEGMENTS)?
    } else {
        0
    };
    let mut outline: Vec<Vec2> = points.iter().map(|p| Vec2::new(p[0], p[1])).collect();
    check_simple("points", &outline)?;
    let area = signed_area(&outline);
    let (lo, hi) = bbox2(&outline);
    let extent = (hi - lo).max_element();
    if area.abs() <= 1e-6 * extent * extent {
        return Err("points: the outline encloses no area".into());
    }
    if area < 0.0 {
        outline.reverse();
    }
    let n = outline.len();
    // Outward edge normals of the CCW outline (right-hand side).
    let edge_n: Vec<Vec2> = (0..n)
        .map(|i| {
            let d = (outline[(i + 1) % n] - outline[i]).normalize();
            Vec2::new(d.y, -d.x)
        })
        .collect();
    // Miter offset per vertex for a unit inset: moving every edge
    // inward by 1 moves its end points by -(n1 + n2) / (1 + n1.n2).
    let miter: Vec<Vec2> = (0..n)
        .map(|i| {
            let n1 = edge_n[(i + n - 1) % n];
            let n2 = edge_n[i];
            -(n1 + n2) / (1.0 + n1.dot(n2))
        })
        .collect();
    let inset = |d: f32| -> Vec<Vec2> { (0..n).map(|i| outline[i] + miter[i] * d).collect() };
    let cap = inset(bevel);
    if bevel > 0.0 {
        let bad = check_simple("bevel", &cap).is_err()
            || signed_area(&cap) <= 0.0
            || (0..n).any(|i| (cap[(i + 1) % n] - cap[i]).dot(outline[(i + 1) % n] - outline[i]) <= 0.0);
        if bad {
            return Err(format!(
                "bevel {bevel} is too large for this outline (insetting the outline by it collapses or folds an edge); lower bevel"
            ));
        }
    }
    let half = depth / 2.0;
    // Side profile from the front cap edge to the back cap edge:
    // (inset distance, z, normal z component, normal xy weight).
    let mut profile: Vec<(f32, f32, f32, f32)> = Vec::new();
    if segs == 0 {
        profile.push((0.0, half, 0.0, 1.0));
        profile.push((0.0, -half, 0.0, 1.0));
    } else {
        for k in 0..=segs {
            let t = k as f32 / segs as f32 * FRAC_PI_2;
            let (s, c) = t.sin_cos();
            profile.push((bevel * (1.0 - s), half - bevel * (1.0 - c), c, s));
        }
        for k in (0..=segs).rev() {
            let t = k as f32 / segs as f32 * FRAC_PI_2;
            let (s, c) = t.sin_cos();
            let z = -(half - bevel * (1.0 - c));
            // Front and back meet at z = 0 when bevel = depth / 2.
            if k == segs && profile.last().is_some_and(|p| p.1 == z) {
                continue;
            }
            profile.push((bevel * (1.0 - s), z, -c, s));
        }
    }
    // v along the profile by arc length (measured on the first edge's
    // miter, which every edge shares up to the corner offset).
    let mut prof_len = vec![0.0f32; profile.len()];
    for r in 1..profile.len() {
        let (a, b) = (profile[r - 1], profile[r]);
        prof_len[r] = prof_len[r - 1] + Vec2::new(b.0 - a.0, b.1 - a.1).length();
    }
    let prof_total = prof_len.last().copied().unwrap_or(1.0).max(f32::MIN_POSITIVE);
    // u along the outline by arc length.
    let mut per = vec![0.0f32; n + 1];
    for i in 0..n {
        per[i + 1] = per[i] + (outline[(i + 1) % n] - outline[i]).length();
    }
    let per_total = per[n];
    let mut m = MeshData::default();
    for i in 0..n {
        let j = (i + 1) % n;
        let en = edge_n[i];
        let first = m.positions.len() as u32;
        for (r, &(d, z, nz, nxy)) in profile.iter().enumerate() {
            let normal = Vec3::new(en.x * nxy, en.y * nxy, nz).normalize();
            let v = prof_len[r] / prof_total;
            let pa = outline[i] + miter[i] * d;
            let pb = outline[j] + miter[j] * d;
            m.push(Vec3::new(pa.x, pa.y, z), normal, [per[i] / per_total, v]);
            m.push(Vec3::new(pb.x, pb.y, z), normal, [per[i + 1] / per_total, v]);
        }
        for r in 0..profile.len() - 1 {
            let a = first + 2 * r as u32;
            let b = a + 1;
            let d = a + 2;
            let c = a + 3;
            m.indices.extend_from_slice(&[a, d, b, b, d, c]);
        }
    }
    // Caps: the outline inset by the bevel, triangulated once.
    let tris = triangulate(&cap)?;
    let (lo, hi) = bbox2(&cap);
    let size = (hi - lo).max(Vec2::splat(f32::MIN_POSITIVE));
    for (z, nz) in [(half, 1.0f32), (-half, -1.0f32)] {
        let first = m.positions.len() as u32;
        for p in &cap {
            let u = (p.x - lo.x) / size.x;
            let v = 1.0 - (p.y - lo.y) / size.y;
            m.push(Vec3::new(p.x, p.y, z), Vec3::new(0.0, 0.0, nz), [if nz > 0.0 { u } else { 1.0 - u }, v]);
        }
        for t in &tris {
            if nz > 0.0 {
                m.indices.extend_from_slice(&[first + t[0], first + t[1], first + t[2]]);
            } else {
                m.indices.extend_from_slice(&[first + t[0], first + t[2], first + t[1]]);
            }
        }
    }
    m.into_mesh()
}

fn bbox2(pts: &[Vec2]) -> (Vec2, Vec2) {
    let lo = pts.iter().fold(Vec2::splat(f32::INFINITY), |a, p| a.min(*p));
    let hi = pts.iter().fold(Vec2::splat(f32::NEG_INFINITY), |a, p| a.max(*p));
    (lo, hi)
}

// ---------------------------------------------------------------------------
// lathe
// ---------------------------------------------------------------------------

/// Revolve a profile of `[radius, y]` points about the Y axis through
/// `angle_deg` degrees (360 = a full solid of revolution), starting at
/// +Z and turning toward +X (three.js `LatheGeometry`). The profile is
/// oriented automatically so the surface faces away from the axis:
/// closed against the axis, it must run counter-clockwise in the
/// (radius, y) plane, and a clockwise profile is reversed.
pub fn lathe(points: &[[f32; 2]], segments: u32, angle_deg: f32) -> Result<Mesh, String> {
    if !(2..=MAX_OUTLINE_POINTS).contains(&points.len()) {
        return Err(format!(
            "points needs 2..={MAX_OUTLINE_POINTS} [radius, y] points, got {}",
            points.len()
        ));
    }
    finite2("points", points)?;
    if let Some((i, p)) = points.iter().enumerate().find(|(_, p)| p[0] < 0.0) {
        return Err(format!("points point {i}: the radius (first value) must be >= 0, got {p:?}"));
    }
    let segments = check_count("segments", segments, MIN_SEGMENTS, MAX_SEGMENTS)?;
    if !angle_deg.is_finite() || angle_deg <= 0.0 || angle_deg > 360.0 {
        return Err(format!("angle must be in (0, 360] degrees, got {angle_deg}"));
    }
    let mut prof: Vec<Vec2> = points.iter().map(|p| Vec2::new(p[0], p[1])).collect();
    for i in 1..prof.len() {
        if prof[i] == prof[i - 1] {
            return Err(format!("points {} and {i} are the same point; remove one", i - 1));
        }
    }
    // Close the profile against the axis to decide its orientation.
    let mut closed = vec![Vec2::new(0.0, prof[0].y)];
    closed.extend_from_slice(&prof);
    closed.push(Vec2::new(0.0, prof[prof.len() - 1].y));
    let area = signed_area(&closed);
    if area == 0.0 {
        return Err("points: the profile sweeps no area (it lies on the axis or on one horizontal line)".into());
    }
    if area < 0.0 {
        prof.reverse();
    }
    let k = prof.len();
    // Segment normals in the (radius, y) plane: (dy, -dr), outward for
    // a counter-clockwise profile.
    let seg_n: Vec<Vec2> = (0..k - 1)
        .map(|j| {
            let d = (prof[j + 1] - prof[j]).normalize();
            Vec2::new(d.y, -d.x)
        })
        .collect();
    // Profile vertices: (point, normal, v); a sharp corner is split into
    // two vertices so each side keeps its own normal.
    let mut length = vec![0.0f32; k];
    for j in 1..k {
        length[j] = length[j - 1] + (prof[j] - prof[j - 1]).length();
    }
    let total = length[k - 1];
    let crease = LATHE_CREASE_DEG.to_radians().cos();
    let mut verts: Vec<(Vec2, Vec2, f32)> = Vec::new();
    for j in 0..k {
        let v = length[j] / total;
        let before = (j > 0).then(|| seg_n[j - 1]);
        let after = (j < k - 1).then(|| seg_n[j]);
        match (before, after) {
            (Some(a), Some(b)) if a.dot(b) < crease => {
                verts.push((prof[j], a, v));
                verts.push((prof[j], b, v));
            }
            (Some(a), Some(b)) => {
                let s = a + b;
                if s.length_squared() < 1e-12 {
                    return Err(format!("points: the profile folds back on itself at point {j}"));
                }
                verts.push((prof[j], s.normalize(), v));
            }
            (Some(a), None) | (None, Some(a)) => verts.push((prof[j], a, v)),
            (None, None) => unreachable!("a profile has at least 2 points"),
        }
    }
    let full = angle_deg == 360.0;
    let angle = angle_deg.to_radians();
    let cols = segments as usize + 1;
    let rows = verts.len();
    let mut m = MeshData::default();
    for i in 0..cols {
        let phi = angle * i as f32 / segments as f32;
        let (s, c) = if full && i == cols - 1 { (0.0, 1.0) } else { phi.sin_cos() };
        for &(p, nrm, v) in &verts {
            m.push(
                Vec3::new(p.x * s, p.y, p.x * c),
                Vec3::new(nrm.x * s, nrm.y, nrm.x * c).normalize(),
                [i as f32 / segments as f32, v],
            );
        }
    }
    for i in 0..cols - 1 {
        for r in 0..rows - 1 {
            // Split corner vertices are a zero-length row: no faces.
            if verts[r].0 == verts[r + 1].0 {
                continue;
            }
            let a = (i * rows + r) as u32;
            let b = ((i + 1) * rows + r) as u32;
            let c = b + 1;
            let d = a + 1;
            m.indices.extend_from_slice(&[a, b, d, b, c, d]);
        }
    }
    drop_degenerate(&mut m);
    m.into_mesh()
}

/// Remove triangles with two equal corner positions (the faces a
/// profile point on the axis produces), keeping the vertices.
fn drop_degenerate(m: &mut MeshData) {
    let pos = &m.positions;
    let mut kept = Vec::with_capacity(m.indices.len());
    for t in m.indices.chunks(3) {
        let (a, b, c) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
        if a != b && b != c && a != c {
            kept.extend_from_slice(t);
        }
    }
    m.indices = kept;
}

// ---------------------------------------------------------------------------
// tube
// ---------------------------------------------------------------------------

/// Sweep a circle of `radius` along `path`. `radial` segments around,
/// `path_segments` samples along a Catmull-Rom path (polyline: one ring
/// per point, and `path_segments` must be `None`). `closed` joins the
/// end to the start (no caps); an open tube gets flat end caps.
pub fn tube(
    path: &[[f32; 3]],
    radius: f32,
    radial: u32,
    path_segments: Option<u32>,
    curve: TubeCurve,
    closed: bool,
) -> Result<Mesh, String> {
    let min_points = if closed { 3 } else { 2 };
    if !(min_points..=MAX_PATH_POINTS).contains(&path.len()) {
        return Err(format!(
            "path needs {min_points}..={MAX_PATH_POINTS} [x, y, z] points{}, got {}",
            if closed { " for a closed tube" } else { "" },
            path.len()
        ));
    }
    if let Some((i, p)) = path.iter().enumerate().find(|(_, p)| !p.iter().all(|v| v.is_finite())) {
        return Err(format!("path point {i} must be finite, got {p:?}"));
    }
    if !radius.is_finite() || radius <= 0.0 {
        return Err(format!("radius must be finite and > 0, got {radius}"));
    }
    let radial = check_count("segments", radial, MIN_SEGMENTS, MAX_SEGMENTS)?;
    let pts: Vec<Vec3> = path.iter().map(|p| Vec3::from_array(*p)).collect();
    let n = pts.len();
    for i in 0..n {
        let j = (i + 1) % n;
        if (j != 0 || closed) && pts[i] == pts[j] {
            return Err(format!(
                "path points {i} and {j} are the same point{}",
                if j == 0 { " (a closed tube joins the last point to the first itself; do not repeat it)" } else { "" }
            ));
        }
    }
    // Samples along the path: (position, tangent).
    let mut samples: Vec<(Vec3, Vec3)> = Vec::new();
    match curve {
        TubeCurve::CatmullRom => {
            let steps = check_count(
                "path_segments",
                path_segments.unwrap_or(DEFAULT_TUBE_PATH_SEGMENTS),
                1,
                MAX_PATH_SEGMENTS,
            )?;
            let spline = CubicCardinalSpline::new_catmull_rom(pts.clone());
            let c = if closed { spline.to_curve_cyclic() } else { spline.to_curve() }
                .map_err(|e| format!("path: {e}"))?;
            let spans = c.segments().len() as f32;
            let count = if closed { steps } else { steps + 1 };
            for i in 0..count {
                let t = i as f32 * spans / steps as f32;
                samples.push((c.position(t), c.velocity(t)));
            }
        }
        TubeCurve::Polyline => {
            if path_segments.is_some() {
                return Err("path_segments only applies to curve = \"catmull_rom\" (a polyline tube has one ring per path point); remove it".into());
            }
            for i in 0..n {
                let din = if i > 0 || closed { pts[i] - pts[(i + n - 1) % n] } else { Vec3::ZERO };
                let dout = if i < n - 1 || closed { pts[(i + 1) % n] - pts[i] } else { Vec3::ZERO };
                let mut t = din.normalize_or_zero() + dout.normalize_or_zero();
                if t.length_squared() < 1e-12 {
                    if din != Vec3::ZERO && dout != Vec3::ZERO {
                        return Err(format!("path turns back on itself at point {i}"));
                    }
                    t = din + dout;
                }
                samples.push((pts[i], t));
            }
        }
    }
    let count = samples.len();
    // Tangents; a zero curve velocity falls back to the neighbour chord.
    let mut tangents: Vec<Vec3> = Vec::with_capacity(count);
    for i in 0..count {
        let mut t = samples[i].1.normalize_or_zero();
        if t == Vec3::ZERO {
            let a = samples[if i > 0 { i - 1 } else if closed { count - 1 } else { i }].0;
            let b = samples[if i + 1 < count { i + 1 } else if closed { 0 } else { i }].0;
            t = (b - a).normalize_or_zero();
        }
        if t == Vec3::ZERO {
            return Err(format!("path has no direction at sample {i}"));
        }
        tangents.push(t);
    }
    // Parallel-transport frames (three.js computeFrenetFrames).
    let t0 = tangents[0];
    let a = t0.abs();
    let axis = if a.x <= a.y && a.x <= a.z {
        Vec3::X
    } else if a.y <= a.z {
        Vec3::Y
    } else {
        Vec3::Z
    };
    let v = t0.cross(axis).normalize();
    let mut normals = vec![t0.cross(v)];
    for i in 1..count {
        let mut nrm = normals[i - 1];
        let axis = tangents[i - 1].cross(tangents[i]);
        if axis.length() > f32::EPSILON {
            let theta = tangents[i - 1].dot(tangents[i]).clamp(-1.0, 1.0).acos();
            nrm = Quat::from_axis_angle(axis.normalize(), theta) * nrm;
        }
        normals.push(nrm);
    }
    if closed {
        // Transport once more around the loop to the start and spread
        // the leftover twist evenly over the rings.
        let mut end = normals[count - 1];
        let axis = tangents[count - 1].cross(t0);
        if axis.length() > f32::EPSILON {
            let theta = tangents[count - 1].dot(t0).clamp(-1.0, 1.0).acos();
            end = Quat::from_axis_angle(axis.normalize(), theta) * end;
        }
        let mut twist = normals[0].dot(end).clamp(-1.0, 1.0).acos() / count as f32;
        if t0.dot(normals[0].cross(end)) > 0.0 {
            twist = -twist;
        }
        for i in 1..count {
            normals[i] = Quat::from_axis_angle(tangents[i], twist * i as f32) * normals[i];
        }
    }
    let rings = if closed { count + 1 } else { count };
    let spans = (rings - 1) as f32;
    let mut m = MeshData::default();
    for i in 0..rings {
        let s = i % count;
        let p = samples[s].0;
        let nrm = normals[s].normalize();
        let bin = tangents[s].cross(nrm).normalize();
        for j in 0..=radial {
            let jj = if j == radial { 0 } else { j };
            let (sv, cv) = (TAU * jj as f32 / radial as f32).sin_cos();
            let dir = (-cv * nrm + sv * bin).normalize();
            m.push(p + dir * radius, dir, [i as f32 / spans, j as f32 / radial as f32]);
        }
    }
    let stride = radial + 1;
    for i in 1..rings as u32 {
        for j in 1..=radial {
            let a = stride * (i - 1) + (j - 1);
            let b = stride * i + (j - 1);
            let c = stride * i + j;
            let d = stride * (i - 1) + j;
            m.indices.extend_from_slice(&[a, b, d, b, c, d]);
        }
    }
    // A radius larger than the path's tightest bend folds the inside
    // of the bend through itself: those faces turn against their own
    // normals. Refuse it instead of rendering a pinched, inside-out tube.
    for t in m.indices.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|k| Vec3::from_array(m.positions[t[k] as usize]));
        let face = (b - a).cross(c - a);
        let avg: Vec3 = t.iter().map(|&k| Vec3::from_array(m.normals[k as usize])).sum();
        if face.length() > 1e-9 && face.dot(avg) <= 0.0 {
            return Err(format!(
                "radius {radius} is larger than the path's tightest bend, so the tube folds through itself there; lower radius, spread the path points, or raise path_segments"
            ));
        }
    }
    if !closed {
        for (s, sign) in [(0usize, -1.0f32), (count - 1, 1.0f32)] {
            let ring = if s == 0 { 0 } else { (rings - 1) as u32 * stride };
            let nrm = tangents[s] * sign;
            let center = m.push(samples[s].0, nrm, [0.5, 0.5]);
            let first = m.positions.len() as u32;
            for j in 0..radial {
                let p = Vec3::from_array(m.positions[(ring + j) as usize]);
                let (sv, cv) = (TAU * j as f32 / radial as f32).sin_cos();
                m.push(p, nrm, [0.5 - 0.5 * cv, 0.5 + 0.5 * sv]);
            }
            for j in 0..radial {
                let a = first + j;
                let b = first + (j + 1) % radial;
                // The ring turns counter-clockwise about -tangent, so
                // (center, a, b) faces back along the path: the start
                // cap; the end cap is the reverse.
                if sign > 0.0 {
                    m.indices.extend_from_slice(&[center, b, a]);
                } else {
                    m.indices.extend_from_slice(&[center, a, b]);
                }
            }
        }
    }
    m.into_mesh()
}

// ---------------------------------------------------------------------------
// custom mesh
// ---------------------------------------------------------------------------

/// An inline triangle mesh. `indices` is a flat triangle list. Missing
/// normals are computed with Bevy's `compute_smooth_normals`; missing
/// UVs are a planar projection onto the two largest bounding-box axes.
pub fn custom(
    positions: &[[f32; 3]],
    indices: &[u32],
    normals: Option<&[[f32; 3]]>,
    uvs: Option<&[[f32; 2]]>,
) -> Result<Mesh, String> {
    let nv = positions.len();
    if !(3..=MAX_MESH_VERTICES).contains(&nv) {
        return Err(format!("positions needs 3..={MAX_MESH_VERTICES} [x, y, z] points, got {nv}"));
    }
    if let Some((i, p)) = positions.iter().enumerate().find(|(_, p)| !p.iter().all(|v| v.is_finite())) {
        return Err(format!("positions point {i} must be finite, got {p:?}"));
    }
    if indices.is_empty() || indices.len() % 3 != 0 {
        return Err(format!(
            "indices needs a flat triangle list (a multiple of 3 values, at least 3), got {} values",
            indices.len()
        ));
    }
    if indices.len() / 3 > MAX_MESH_TRIANGLES {
        return Err(format!(
            "indices has {} triangles, over the {MAX_MESH_TRIANGLES} limit",
            indices.len() / 3
        ));
    }
    if let Some((k, i)) = indices.iter().enumerate().find(|(_, i)| **i as usize >= nv) {
        return Err(format!("indices[{k}] = {i} is out of range (positions has {nv} points, valid indices 0..={})", nv - 1));
    }
    for (t, tri) in indices.chunks(3).enumerate() {
        if tri[0] == tri[1] || tri[1] == tri[2] || tri[0] == tri[2] {
            return Err(format!("triangle {t} ({tri:?}) repeats a vertex; every triangle needs three different vertices"));
        }
    }
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_indices(Indices::U32(indices.to_vec()))
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions.to_vec());
    match normals {
        Some(n) => {
            if n.len() != nv {
                return Err(format!("normals needs one [x, y, z] per position ({nv}), got {}", n.len()));
            }
            let mut out = Vec::with_capacity(nv);
            for (i, v) in n.iter().enumerate() {
                let v3 = Vec3::from_array(*v);
                if !v3.is_finite() || v3.length_squared() < 1e-12 {
                    return Err(format!("normals[{i}] must be finite and non-zero, got {v:?}"));
                }
                out.push(v3.normalize().to_array());
            }
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, out);
        }
        None => {
            mesh.compute_smooth_normals();
            let computed = mesh
                .attribute(Mesh::ATTRIBUTE_NORMAL)
                .and_then(|a| a.as_float3())
                .ok_or("normal computation produced no normals")?;
            if let Some(i) = computed.iter().position(|v| {
                let v = Vec3::from_array(*v);
                !v.is_finite() || (v.length() - 1.0).abs() > 1e-3
            }) {
                return Err(format!(
                    "vertex {i} has no well-defined normal (it is used by no triangle, or only by zero-area triangles); remove it or give `normals`"
                ));
            }
        }
    }
    let uv: Vec<[f32; 2]> = match uvs {
        Some(u) => {
            if u.len() != nv {
                return Err(format!("uvs needs one [u, v] per position ({nv}), got {}", u.len()));
            }
            finite2("uvs", u)?;
            u.to_vec()
        }
        None => planar_uvs(positions),
    };
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
    Ok(mesh)
}

/// UVs from the two largest bounding-box axes, scaled to [0, 1].
fn planar_uvs(positions: &[[f32; 3]]) -> Vec<[f32; 2]> {
    let lo = positions.iter().fold(Vec3::splat(f32::INFINITY), |a, p| a.min(Vec3::from_array(*p)));
    let hi = positions.iter().fold(Vec3::splat(f32::NEG_INFINITY), |a, p| a.max(Vec3::from_array(*p)));
    let ext = hi - lo;
    // Axes sorted by extent, largest first; ties keep x, y, z order.
    let mut axes = [0usize, 1, 2];
    axes.sort_by(|a, b| ext[*b].partial_cmp(&ext[*a]).unwrap_or(std::cmp::Ordering::Equal));
    let (ua, va) = (axes[0].min(axes[1]), axes[0].max(axes[1]));
    let su = if ext[ua] > 0.0 { ext[ua] } else { 1.0 };
    let sv = if ext[va] > 0.0 { ext[va] } else { 1.0 };
    positions
        .iter()
        .map(|p| [(p[ua] - lo[ua]) / su, 1.0 - (p[va] - lo[va]) / sv])
        .collect()
}

// ---------------------------------------------------------------------------
// closedness
// ---------------------------------------------------------------------------

/// True when the mesh is a closed surface: after welding vertices that
/// share a position, every edge of every non-degenerate triangle is
/// used by exactly two triangles. Decides the toon outline default and
/// whether `outline = true` is allowed.
pub fn is_closed(mesh: &Mesh) -> bool {
    let Some(pos) = mesh.attribute(Mesh::ATTRIBUTE_POSITION).and_then(|a| a.as_float3()) else {
        return false;
    };
    let idx: Vec<u32> = match mesh.indices() {
        Some(Indices::U32(v)) => v.clone(),
        Some(Indices::U16(v)) => v.iter().map(|&i| i as u32).collect(),
        None => return false,
    };
    let key = |p: [f32; 3]| p.map(|v| if v == 0.0 { 0u32 } else { v.to_bits() });
    let mut weld: HashMap<[u32; 3], u32> = HashMap::new();
    let ids: Vec<u32> = pos
        .iter()
        .map(|p| {
            let next = weld.len() as u32;
            *weld.entry(key(*p)).or_insert(next)
        })
        .collect();
    let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
    for t in idx.chunks(3) {
        let w = [ids[t[0] as usize], ids[t[1] as usize], ids[t[2] as usize]];
        if w[0] == w[1] || w[1] == w[2] || w[0] == w[2] {
            continue;
        }
        for (a, b) in [(w[0], w[1]), (w[1], w[2]), (w[2], w[0])] {
            *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
        }
    }
    !edges.is_empty() && edges.values().all(|&c| c == 2)
}

/// Drop the triangles of an indexed mesh that have two equal corner
/// positions (e.g. the zero-radius top cap of a cone built as a
/// frustum). Vertices are kept, so attributes stay aligned.
pub fn drop_degenerate_triangles(mesh: &mut Mesh) {
    let Some(pos) = mesh.attribute(Mesh::ATTRIBUTE_POSITION).and_then(|a| a.as_float3()) else {
        return;
    };
    let pos = pos.to_vec();
    let idx: Vec<u32> = match mesh.indices() {
        Some(Indices::U32(v)) => v.clone(),
        Some(Indices::U16(v)) => v.iter().map(|&i| i as u32).collect(),
        None => return,
    };
    let mut kept = Vec::with_capacity(idx.len());
    for t in idx.chunks(3) {
        let (a, b, c) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
        if a != b && b != c && a != c {
            kept.extend_from_slice(t);
        }
    }
    mesh.insert_indices(Indices::U32(kept));
}

/// Centre of the mesh's position bounding box.
pub fn bbox_center(mesh: &Mesh) -> Option<Vec3> {
    let pos = mesh.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3()?;
    let lo = pos.iter().fold(Vec3::splat(f32::INFINITY), |a, p| a.min(Vec3::from_array(*p)));
    let hi = pos.iter().fold(Vec3::splat(f32::NEG_INFINITY), |a, p| a.max(Vec3::from_array(*p)));
    (!pos.is_empty()).then(|| (lo + hi) * 0.5)
}

/// Vertex and triangle counts of a mesh (for describe_scene).
pub fn counts(mesh: &Mesh) -> (usize, usize) {
    let v = match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
        Some(VertexAttributeValues::Float32x3(p)) => p.len(),
        _ => 0,
    };
    let t = mesh.indices().map(|i| i.len() / 3).unwrap_or(0);
    (v, t)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Shared invariants for every generated mesh: finite positions,
    /// unit normals (or exactly zero where Bevy's cone puts one), UVs
    /// for every vertex, indices in range, and every non-degenerate
    /// triangle wound so its face normal agrees with its vertex
    /// normals (outward, front-facing).
    pub(crate) fn check_invariants(mesh: &Mesh) {
        let pos = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().as_float3().unwrap();
        let nrm = mesh.attribute(Mesh::ATTRIBUTE_NORMAL).unwrap().as_float3().unwrap();
        let uv = match mesh.attribute(Mesh::ATTRIBUTE_UV_0).unwrap() {
            VertexAttributeValues::Float32x2(v) => v.clone(),
            _ => panic!("UV0 is not float2"),
        };
        assert_eq!(pos.len(), nrm.len());
        assert_eq!(pos.len(), uv.len());
        for (i, p) in pos.iter().enumerate() {
            assert!(p.iter().all(|v| v.is_finite()), "position {i} {p:?}");
            let n = Vec3::from_array(nrm[i]);
            assert!((n.length() - 1.0).abs() < 1e-4, "normal {i} {n:?} is not unit length");
            assert!(uv[i].iter().all(|v| v.is_finite()), "uv {i}");
        }
        let idx: Vec<u32> = match mesh.indices().unwrap() {
            Indices::U32(v) => v.clone(),
            Indices::U16(v) => v.iter().map(|&i| i as u32).collect(),
        };
        assert!(!idx.is_empty() && idx.len() % 3 == 0);
        for t in idx.chunks(3) {
            assert!(t.iter().all(|&i| (i as usize) < pos.len()));
            let [a, b, c] = [0, 1, 2].map(|k| Vec3::from_array(pos[t[k] as usize]));
            let face = (b - a).cross(c - a);
            if face.length() < 1e-7 {
                continue;
            }
            let avg = Vec3::from_array(nrm[t[0] as usize])
                + Vec3::from_array(nrm[t[1] as usize])
                + Vec3::from_array(nrm[t[2] as usize]);
            assert!(face.dot(avg) > 0.0, "triangle {t:?} is wound against its normals");
        }
    }

    fn square() -> Vec<[f32; 2]> {
        vec![[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]]
    }

    #[test]
    fn extrude_square_counts_and_invariants() {
        let m = extrude(&square(), 1.0, 0.0, 0).unwrap();
        let (v, t) = counts(&m);
        // 4 edges x 2 rings x 2 + 2 caps x 4.
        assert_eq!(v, 4 * 2 * 2 + 8);
        assert_eq!(t, 4 * 2 + 2 * 2);
        check_invariants(&m);
        assert!(is_closed(&m));
    }

    #[test]
    fn extrude_concave_bevel_and_winding() {
        // An L shape, given clockwise: the generator re-orients it.
        let mut l = vec![[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [1.0, 1.0], [1.0, 2.0], [0.0, 2.0]];
        l.reverse();
        let m = extrude(&l, 1.0, 0.1, 3).unwrap();
        let (v, t) = counts(&m);
        // 6 edges x 8 profile rings x 2 vertices + 2 caps x 6.
        assert_eq!(v, 6 * 8 * 2 + 12);
        assert_eq!(t, 6 * 7 * 2 + 2 * 4);
        check_invariants(&m);
        assert!(is_closed(&m));
    }

    #[test]
    fn extrude_rejects_bad_outlines() {
        let bow = [[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0]];
        assert!(extrude(&bow, 1.0, 0.0, 0).unwrap_err().contains("crosses"));
        let line = [[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]];
        assert!(extrude(&line, 1.0, 0.0, 0).is_err());
        let rep = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0]];
        assert!(extrude(&rep, 1.0, 0.0, 0).unwrap_err().contains("same point"));
        assert!(extrude(&[[0.0, 0.0], [1.0, 0.0]], 1.0, 0.0, 0).unwrap_err().contains("3..="));
        assert!(extrude(&[[0.0, f32::NAN], [1.0, 0.0], [1.0, 1.0]], 1.0, 0.0, 0).unwrap_err().contains("finite"));
        assert!(extrude(&square(), 1.0, 0.6, 3).unwrap_err().contains("half the depth"));
        assert!(extrude(&square(), 2.0, 0.99, 3).is_ok());
        assert!(extrude(&square(), 4.0, 1.5, 3).unwrap_err().contains("too large"));
        assert!(extrude(&square(), 0.0, 0.0, 0).unwrap_err().contains("depth"));
    }

    #[test]
    fn lathe_vase_counts_and_invariants() {
        // Closed on the axis at both ends: a solid of revolution.
        let prof = [[0.0, 0.0], [1.0, 0.0], [0.6, 1.0], [0.8, 2.0], [0.0, 2.0]];
        let m = lathe(&prof, 16, 360.0).unwrap();
        check_invariants(&m);
        assert!(is_closed(&m));
        // A clockwise profile is reversed to the same surface orientation.
        let mut rev = prof;
        rev.reverse();
        let r = lathe(&rev, 16, 360.0).unwrap();
        check_invariants(&r);
        assert_eq!(counts(&m), counts(&r));
        // Open at the top: not closed.
        let open = lathe(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]], 8, 360.0).unwrap();
        check_invariants(&open);
        assert!(!is_closed(&open));
        // Partial angle: open.
        let part = lathe(&prof, 8, 180.0).unwrap();
        check_invariants(&part);
        assert!(!is_closed(&part));
    }

    #[test]
    fn lathe_rejects_bad_input() {
        assert!(lathe(&[[-1.0, 0.0], [1.0, 1.0]], 8, 360.0).unwrap_err().contains(">= 0"));
        assert!(lathe(&[[1.0, 0.0], [1.0, 1.0]], 2, 360.0).unwrap_err().contains("segments"));
        assert!(lathe(&[[1.0, 0.0], [1.0, 1.0]], 8, 0.0).unwrap_err().contains("angle"));
        assert!(lathe(&[[1.0, 0.0], [1.0, 1.0]], 8, 361.0).unwrap_err().contains("angle"));
        assert!(lathe(&[[0.0, 0.0], [0.0, 1.0]], 8, 360.0).unwrap_err().contains("no area"));
        assert!(lathe(&[[1.0, 0.0], [1.0, 0.0]], 8, 360.0).unwrap_err().contains("same point"));
        assert!(lathe(&[[1.0, 0.0]], 8, 360.0).is_err());
    }

    #[test]
    fn tube_counts_and_invariants() {
        let path = [[0.0, 0.0, 0.0], [1.0, 1.0, 0.0], [2.0, 0.0, 1.0], [3.0, 1.0, 1.0]];
        let m = tube(&path, 0.2, 8, Some(16), TubeCurve::CatmullRom, false).unwrap();
        let (v, t) = counts(&m);
        // 17 rings x 9 + 2 caps x (1 + 8).
        assert_eq!(v, 17 * 9 + 2 * 9);
        assert_eq!(t, 16 * 8 * 2 + 2 * 8);
        check_invariants(&m);
        assert!(is_closed(&m));
        let ring = [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [0.0, 0.0, -1.0]];
        let c = tube(&ring, 0.1, 8, Some(32), TubeCurve::CatmullRom, true).unwrap();
        check_invariants(&c);
        assert!(is_closed(&c));
        let p = tube(&path, 0.2, 8, None, TubeCurve::Polyline, false).unwrap();
        check_invariants(&p);
        assert_eq!(counts(&p).0, 4 * 9 + 2 * 9);
    }

    #[test]
    fn tube_rejects_bad_input() {
        let path = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
        assert!(tube(&path, 0.0, 8, None, TubeCurve::CatmullRom, false).unwrap_err().contains("radius"));
        assert!(tube(&path, 0.1, 8, None, TubeCurve::CatmullRom, true).unwrap_err().contains("closed"));
        assert!(tube(&path, 0.1, 8, Some(4), TubeCurve::Polyline, false).unwrap_err().contains("path_segments"));
        assert!(tube(&path, 0.1, 8, Some(0), TubeCurve::CatmullRom, false).unwrap_err().contains("path_segments"));
        let dup = [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]];
        assert!(tube(&dup, 0.1, 8, None, TubeCurve::CatmullRom, false).unwrap_err().contains("same point"));
        let tight = [[0.0, 0.0, 0.0], [1.0, 1.0, 0.0], [2.0, 0.0, 0.0]];
        assert!(tube(&tight, 0.5, 8, Some(64), TubeCurve::CatmullRom, true).unwrap_err().contains("tightest bend"));
        let back = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 0.0]];
        assert!(tube(&back, 0.1, 8, None, TubeCurve::Polyline, false).unwrap_err().contains("turns back"));
    }

    #[test]
    fn custom_mesh_tetrahedron() {
        let p = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let i = [0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3];
        let m = custom(&p, &i, None, None).unwrap();
        check_invariants(&m);
        assert!(is_closed(&m));
        assert_eq!(counts(&m), (4, 4));
    }

    #[test]
    fn custom_mesh_rejects_bad_input() {
        let p = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        assert!(custom(&p, &[0, 1, 3], None, None).unwrap_err().contains("out of range"));
        assert!(custom(&p, &[0, 1], None, None).unwrap_err().contains("multiple of 3"));
        assert!(custom(&p, &[0, 1, 1], None, None).unwrap_err().contains("repeats"));
        let nan = [[0.0, f32::NAN, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        assert!(custom(&nan, &[0, 1, 2], None, None).unwrap_err().contains("finite"));
        let p4 = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [5.0, 5.0, 5.0]];
        assert!(custom(&p4, &[0, 1, 2], None, None).unwrap_err().contains("vertex 3"));
        assert!(custom(&p, &[0, 1, 2], Some(&[[0.0, 0.0, 1.0]]), None).unwrap_err().contains("normals"));
        assert!(custom(&p, &[0, 1, 2], Some(&[[0.0, 0.0, 0.0]; 3]), None).unwrap_err().contains("non-zero"));
        assert!(custom(&p, &[0, 1, 2], None, Some(&[[0.0, 0.0]])).unwrap_err().contains("uvs"));
        let ok = custom(&p, &[0, 1, 2], None, None).unwrap();
        check_invariants(&ok);
        assert!(!is_closed(&ok));
    }

    #[test]
    fn generators_are_deterministic() {
        let a = extrude(&square(), 1.0, 0.2, 4).unwrap();
        let b = extrude(&square(), 1.0, 0.2, 4).unwrap();
        assert_eq!(
            a.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().as_float3(),
            b.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().as_float3()
        );
        assert_eq!(a.indices().unwrap().iter().collect::<Vec<_>>(), b.indices().unwrap().iter().collect::<Vec<_>>());
    }
}
