//! Geometric probes: numbers instead of pixels.
//!
//! The recorder ([`record_probe`]) runs inside a normal render App, in
//! PostUpdate after transform propagation, visibility propagation and
//! the camera update, and before the frame is captured — so it sees the
//! scene exactly as it is rendered for that frame (timeline, param
//! tracks, particles, water, physics all applied). Nothing extra is
//! rendered for the geometric part.
//!
//! Conventions (all reported in the JSON's `conventions` block by the
//! caller):
//! * pixel coordinates: origin top-left, x right, y down, continuous
//!   edges — pixel (i, j) spans [i, i+1] x [j, j+1]; boxes are
//!   `[xmin, ymin, xmax, ymax]` in these units (Bevy's
//!   `Camera::world_to_viewport` convention);
//! * world bounds: axis-aligned box of the object's mesh vertices in
//!   world space (exact for CPU-side meshes; skinned / morphed glTF
//!   meshes use their bind-pose vertices);
//! * screen box: the projection of the object's triangles after
//!   clipping them to the near plane (`screen_box`, may extend outside
//!   the frame) and its intersection with the frame
//!   (`screen_box_clipped`);
//! * `in_frame`: `none` (no part of the screen box inside the frame),
//!   `full` (the whole box inside), `partial` otherwise — geometric,
//!   occlusion is NOT considered (see the object-id statistics for that);
//! * `coverage_pixels` (when requested): pixels whose centre lies inside
//!   one of the object's front-facing triangles, the object rendered
//!   ALONE (a CPU rasterization of the same triangles; no occluders).

use bevy::math::Affine3A;
use bevy::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use crate::passes::{Legend, Owner};

/// The probe request (a resource of the render App).
#[derive(Resource, Clone)]
pub struct ProbeRequest {
    /// Frames to record (others are ignored).
    pub frames: BTreeSet<u32>,
    /// Also rasterize every object alone (`coverage_pixels`).
    pub coverage: bool,
    pub legend: Arc<Legend>,
    /// frame -> recorded JSON (filled by [`record_probe`]).
    pub results: Arc<Mutex<BTreeMap<u32, serde_json::Value>>>,
}

/// Round for stable, readable JSON (f32 -> f64 otherwise prints noise).
pub fn round_to(x: f32, decimals: i32) -> f64 {
    let m = 10f64.powi(decimals);
    let v = (x as f64 * m).round() / m;
    if v == 0.0 { 0.0 } else { v }
}

fn v3(v: Vec3) -> serde_json::Value {
    serde_json::json!([round_to(v.x, 4), round_to(v.y, 4), round_to(v.z, 4)])
}

fn box4(b: [f32; 4]) -> serde_json::Value {
    serde_json::json!([round_to(b[0], 2), round_to(b[1], 2), round_to(b[2], 2), round_to(b[3], 2)])
}

// ---------------------------------------------------------------------------
// Projection maths (pure, unit-tested)
// ---------------------------------------------------------------------------

/// Clip a clip-space polygon against the near plane (`z <= w`, Bevy's
/// reverse-Z: ndc z <= 1) and the far plane (`z >= 0`; never active for
/// Bevy's infinite perspective, active for orthographic).
pub fn clip_polygon(poly: &[Vec4]) -> Vec<Vec4> {
    fn clip_against(poly: &[Vec4], dist: impl Fn(Vec4) -> f32) -> Vec<Vec4> {
        let mut out = Vec::with_capacity(poly.len() + 2);
        if poly.is_empty() {
            return out;
        }
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            let da = dist(a);
            let db = dist(b);
            if da >= 0.0 {
                out.push(a);
            }
            if (da >= 0.0) != (db >= 0.0) {
                let t = da / (da - db);
                out.push(a + (b - a) * t);
            }
        }
        out
    }
    let p = clip_against(poly, |v| v.w - v.z);
    clip_against(&p, |v| v.z)
}

/// Clip-space point to continuous pixel coordinates (origin top-left).
pub fn clip_to_pixel(c: Vec4, width: f32, height: f32) -> Vec2 {
    let ndc = c.truncate() / c.w;
    Vec2::new((ndc.x + 1.0) * 0.5 * width, (1.0 - ndc.y) * 0.5 * height)
}

/// Per-object projection accumulator.
#[derive(Clone, Debug, Default)]
pub struct ScreenAccum {
    pub min: Vec2,
    pub max: Vec2,
    pub any: bool,
}

impl ScreenAccum {
    fn add(&mut self, p: Vec2) {
        if self.any {
            self.min = self.min.min(p);
            self.max = self.max.max(p);
        } else {
            self.min = p;
            self.max = p;
            self.any = true;
        }
    }

    /// `[xmin, ymin, xmax, ymax]`, or None when nothing projected.
    pub fn unclipped(&self) -> Option<[f32; 4]> {
        self.any.then_some([self.min.x, self.min.y, self.max.x, self.max.y])
    }

    /// The box intersected with the frame, or None when disjoint.
    pub fn clipped(&self, width: f32, height: f32) -> Option<[f32; 4]> {
        let b = self.unclipped()?;
        let c = [b[0].max(0.0), b[1].max(0.0), b[2].min(width), b[3].min(height)];
        (c[0] < c[2] && c[1] < c[3]).then_some(c)
    }

    /// `none` / `partial` / `full` (geometric; see module docs).
    pub fn in_frame(&self, width: f32, height: f32) -> &'static str {
        let (Some(b), Some(_)) = (self.unclipped(), self.clipped(width, height)) else {
            return "none";
        };
        if b[0] >= 0.0 && b[1] >= 0.0 && b[2] <= width && b[3] <= height {
            "full"
        } else {
            "partial"
        }
    }
}

/// Project one world-space triangle: near/far clip, accumulate the
/// screen box, and (optionally) rasterize its front face into `mask`
/// (row-major, `width * height`, pixel centres). Returns true if any
/// part of it survived clipping.
pub fn project_triangle(
    clip_from_world: &Mat4,
    tri: [Vec3; 3],
    width: u32,
    height: u32,
    accum: &mut ScreenAccum,
    mask: Option<&mut [bool]>,
) -> bool {
    let poly = [
        *clip_from_world * tri[0].extend(1.0),
        *clip_from_world * tri[1].extend(1.0),
        *clip_from_world * tri[2].extend(1.0),
    ];
    let clipped = clip_polygon(&poly);
    if clipped.len() < 3 {
        return false;
    }
    let (wf, hf) = (width as f32, height as f32);
    let pts: Vec<Vec2> = clipped.iter().map(|c| clip_to_pixel(*c, wf, hf)).collect();
    for p in &pts {
        accum.add(*p);
    }
    if let Some(mask) = mask {
        // Bevy's front face is counter-clockwise in NDC (y up), i.e.
        // clockwise in pixel space (y down): negative signed area.
        let mut area = 0.0f32;
        for i in 0..pts.len() {
            let a = pts[i];
            let b = pts[(i + 1) % pts.len()];
            area += a.x * b.y - b.x * a.y;
        }
        if area < 0.0 {
            for i in 1..pts.len() - 1 {
                raster_triangle(pts[0], pts[i], pts[i + 1], width, height, mask);
            }
        }
    }
    true
}

/// Mark the pixels whose centres lie inside a pixel-space triangle
/// (edges inclusive; the mask is a union, so shared edges never matter).
fn raster_triangle(a: Vec2, b: Vec2, c: Vec2, width: u32, height: u32, mask: &mut [bool]) {
    let min = a.min(b).min(c);
    let max = a.max(b).max(c);
    let x0 = (min.x - 0.5).ceil().max(0.0) as i64;
    let y0 = (min.y - 0.5).ceil().max(0.0) as i64;
    let x1 = ((max.x - 0.5).floor() as i64).min(width as i64 - 1);
    let y1 = ((max.y - 0.5).floor() as i64).min(height as i64 - 1);
    if x0 > x1 || y0 > y1 {
        return;
    }
    let edge = |p: Vec2, q: Vec2, r: Vec2| (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
    let area = edge(a, b, c);
    if area == 0.0 {
        return;
    }
    let s = area.signum();
    for y in y0..=y1 {
        for x in x0..=x1 {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let w0 = edge(b, c, p) * s;
            let w1 = edge(c, a, p) * s;
            let w2 = edge(a, b, p) * s;
            if w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0 {
                mask[y as usize * width as usize + x as usize] = true;
            }
        }
    }
}

/// World-space triangles of a mesh under a transform (triangle lists
/// only; other topologies and meshes without CPU-side positions yield
/// nothing).
pub fn world_triangles(mesh: &Mesh, world_from_local: &Affine3A) -> (Vec<Vec3>, Vec<[usize; 3]>) {
    use bevy::mesh::{PrimitiveTopology, VertexAttributeValues};
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return (Vec::new(), Vec::new());
    }
    let Ok(Some(VertexAttributeValues::Float32x3(positions))) =
        mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION)
    else {
        return (Vec::new(), Vec::new());
    };
    let verts: Vec<Vec3> = positions
        .iter()
        .map(|p| world_from_local.transform_point3(Vec3::from_array(*p)))
        .collect();
    let tris: Vec<[usize; 3]> = match mesh.try_indices_option() {
        Ok(Some(ind)) => {
            let idx: Vec<usize> = ind.iter().collect();
            idx.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()
        }
        _ => (0..verts.len() / 3).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect(),
    };
    (verts, tris)
}

// ---------------------------------------------------------------------------
// The recorder system
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ObjGeom {
    meshes: usize,
    wmin: Vec3,
    wmax: Vec3,
    has_verts: bool,
    dmin: f32,
    dmax: f32,
    accum: ScreenAccum,
    coverage: u64,
}

/// Record the probe for the current frame (see module docs).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn record_probe(
    req: Res<ProbeRequest>,
    tick: Res<crate::headless::FrameTick>,
    job: Option<Res<crate::headless::RenderJob>>,
    gate: Option<Res<crate::gltf_spike::GltfLoadGate>>,
    cams: Query<(&Camera, &GlobalTransform, &Projection), With<crate::timeline::TimelineCamera>>,
    meshes: Query<(Entity, &Mesh3d, &GlobalTransform), Without<crate::gltf_spike::OutlineShell>>,
    named: Query<(&crate::timeline::TimelineTarget, &InheritedVisibility)>,
    vis: Query<&InheritedVisibility>,
    targets: Query<&crate::timeline::TimelineTarget>,
    parents: Query<&ChildOf>,
    emitters: Query<&crate::particle_sim::SimEmitterMesh>,
    water: Option<Res<crate::water::WaterState>>,
    lights: Query<(
        Entity,
        &GlobalTransform,
        Option<&PointLight>,
        Option<&SpotLight>,
        Option<&DirectionalLight>,
        Option<&crate::scene_file::SceneLightName>,
    )>,
    mesh_assets: Res<Assets<Mesh>>,
    scene_cams: (
        Option<Res<crate::scene_camera::SceneCameras>>,
        Option<Res<crate::timeline::TimelinePlayer>>,
    ),
) {
    let frame = tick.0;
    if !req.frames.contains(&frame) || gate.as_ref().is_some_and(|g| !g.ready) {
        return;
    }
    let Some((camera, cam_gt, projection)) = cams.iter().next() else {
        return;
    };
    let (width, height) = match &job {
        Some(j) => (j.width, j.height),
        None => match camera.physical_viewport_size() {
            Some(s) => (s.x, s.y),
            None => return,
        },
    };
    let (wf, hf) = (width as f32, height as f32);
    let clip_from_world = camera.clip_from_view() * cam_gt.affine().inverse();
    let view_from_world = Mat4::from(cam_gt.affine().inverse());
    let cam_pos = cam_gt.translation();

    // Hidden flag per owner.
    let mut hidden: HashMap<Owner, bool> = HashMap::new();
    for (t, v) in &named {
        hidden.entry(Owner::Named(t.0.clone())).or_insert(!v.get());
    }

    // Geometry per legend id.
    let mut geom: BTreeMap<u32, ObjGeom> = BTreeMap::new();
    let mut mask = if req.coverage {
        vec![false; width as usize * height as usize]
    } else {
        Vec::new()
    };
    // Group meshes per owner id first, so coverage is one mask per object.
    let mut per_id: BTreeMap<u32, Vec<(Entity, Handle<Mesh>, Affine3A)>> = BTreeMap::new();
    for (entity, mesh3d, gt) in &meshes {
        let Some(owner) =
            crate::passes::resolve_owner(entity, mesh3d, &targets, &parents, &emitters, water.as_deref())
        else {
            continue;
        };
        let Some(id) = req.legend.id_of(&owner) else {
            continue;
        };
        if !matches!(owner, Owner::Named(_)) {
            let h = vis.get(entity).map(|v| !v.get()).unwrap_or(false);
            hidden.insert(owner.clone(), h);
        }
        per_id
            .entry(id)
            .or_default()
            .push((entity, mesh3d.0.clone(), gt.affine()));
    }
    for (id, list) in per_id.iter_mut() {
        list.sort_by_key(|(e, _, _)| e.to_bits());
        let g = geom.entry(*id).or_default();
        if req.coverage {
            mask.iter_mut().for_each(|m| *m = false);
        }
        for (_, handle, affine) in list.iter() {
            g.meshes += 1;
            let Some(mesh) = mesh_assets.get(handle) else {
                continue;
            };
            let (verts, tris) = world_triangles(mesh, affine);
            for v in &verts {
                let d = -(view_from_world.transform_point3(*v)).z;
                if g.has_verts {
                    g.wmin = g.wmin.min(*v);
                    g.wmax = g.wmax.max(*v);
                    g.dmin = g.dmin.min(d);
                    g.dmax = g.dmax.max(d);
                } else {
                    g.wmin = *v;
                    g.wmax = *v;
                    g.dmin = d;
                    g.dmax = d;
                    g.has_verts = true;
                }
            }
            for t in &tris {
                let (Some(a), Some(b), Some(c)) = (verts.get(t[0]), verts.get(t[1]), verts.get(t[2]))
                else {
                    continue;
                };
                project_triangle(
                    &clip_from_world,
                    [*a, *b, *c],
                    width,
                    height,
                    &mut g.accum,
                    if req.coverage { Some(&mut mask[..]) } else { None },
                );
            }
        }
        if req.coverage {
            g.coverage = mask.iter().filter(|m| **m).count() as u64;
        }
    }

    let mut objects = Vec::new();
    for e in &req.legend.entries {
        let owner = match e.kind {
            "emitter" => {
                let idx = req
                    .legend
                    .entries
                    .iter()
                    .filter(|x| x.kind == "emitter")
                    .position(|x| x.id == e.id)
                    .unwrap_or(0);
                Owner::Emitter(idx)
            }
            "water" => Owner::Water,
            _ => Owner::Named(e.name.clone()),
        };
        let mut o = serde_json::Map::new();
        o.insert("id".into(), e.id.into());
        o.insert("name".into(), e.name.clone().into());
        o.insert("kind".into(), e.kind.into());
        o.insert(
            "hidden".into(),
            hidden.get(&owner).copied().unwrap_or(false).into(),
        );
        let g = geom.remove(&e.id).unwrap_or_default();
        o.insert("meshes".into(), g.meshes.into());
        if g.has_verts {
            let center = (g.wmin + g.wmax) * 0.5;
            o.insert(
                "world_bounds".into(),
                serde_json::json!({"min": v3(g.wmin), "max": v3(g.wmax)}),
            );
            o.insert("distance".into(), round_to(center.distance(cam_pos), 4).into());
            o.insert(
                "depth_range".into(),
                serde_json::json!([round_to(g.dmin, 4), round_to(g.dmax, 4)]),
            );
            o.insert("behind_camera".into(), (g.dmax <= 0.0).into());
        } else {
            o.insert("world_bounds".into(), serde_json::Value::Null);
            o.insert("distance".into(), serde_json::Value::Null);
            o.insert("depth_range".into(), serde_json::Value::Null);
            o.insert("behind_camera".into(), serde_json::Value::Null);
        }
        o.insert(
            "screen_box".into(),
            g.accum.unclipped().map(box4).unwrap_or(serde_json::Value::Null),
        );
        let clipped = g.accum.clipped(wf, hf);
        o.insert(
            "screen_box_clipped".into(),
            clipped.map(box4).unwrap_or(serde_json::Value::Null),
        );
        o.insert("in_frame".into(), g.accum.in_frame(wf, hf).into());
        let frac = clipped
            .map(|c| (c[2] - c[0]) * (c[3] - c[1]) / (wf * hf))
            .unwrap_or(0.0);
        o.insert("frame_fraction".into(), round_to(frac, 6).into());
        if req.coverage {
            o.insert("coverage_pixels".into(), g.coverage.into());
        }
        objects.push(serde_json::Value::Object(o));
    }

    // Camera.
    let (fov, near, far, proj_kind) = match projection {
        Projection::Perspective(p) => (Some(p.fov), p.near, p.far, "perspective"),
        Projection::Orthographic(o) => (None, o.near, o.far, "orthographic"),
        _ => (None, 0.0, 0.0, "custom"),
    };
    let ortho_height = match projection {
        Projection::Orthographic(o) => match o.scaling_mode {
            bevy::camera::ScalingMode::FixedVertical { viewport_height } => Some(viewport_height),
            _ => Some(o.area.height()),
        },
        _ => None,
    };
    let mut camera_json = serde_json::json!({
        "position": v3(cam_pos),
        "look": v3(*cam_gt.forward()),
        "up": v3(*cam_gt.up()),
        "projection": proj_kind,
        "fov_y_deg": fov.map(|f| round_to(f.to_degrees(), 4)),
        "near": round_to(near, 4),
        "far": round_to(far, 4),
    });
    // `[[camera]]` scenes: which camera this frame is shot through, and
    // its lens / orthographic size (the pose above already includes roll).
    if let (Some(sc), Some(player)) = (scene_cams.0.as_deref(), scene_cams.1.as_deref()) {
        let spec = crate::scene_camera::active_camera(&sc.cameras, &player.timeline, frame);
        let o = camera_json.as_object_mut().expect("object");
        o.insert("name".into(), spec.name.clone().into());
        o.insert("ortho_height".into(), ortho_height.map(|h| round_to(h, 4)).into());
        let focal = match (spec.uses_lens(), fov) {
            (true, Some(f)) => Some(round_to(
                crate::scene_camera::focal_length_from_fov(f, spec.sensor_height),
                4,
            )),
            _ => None,
        };
        o.insert("focal_length_mm".into(), focal.into());
    }

    // Lights, in spawn (scene) order.
    let mut light_rows: Vec<_> = lights
        .iter()
        .filter(|(_, _, p, s, d, _)| p.is_some() || s.is_some() || d.is_some())
        .collect();
    light_rows.sort_by_key(|(e, ..)| e.to_bits());
    let screen_of = |world: Vec3| -> serde_json::Value {
        match camera.world_to_viewport_with_depth(cam_gt, world) {
            Ok(p) => serde_json::json!({
                "x": round_to(p.x, 2),
                "y": round_to(p.y, 2),
                "depth": round_to(p.z, 4),
                "in_frame": p.x >= 0.0 && p.y >= 0.0 && p.x <= wf && p.y <= hf,
            }),
            Err(_) => serde_json::Value::Null,
        }
    };
    let mut lights_json = Vec::new();
    for (i, (_, gt, point, spot, dir, name)) in light_rows.into_iter().enumerate() {
        let mut l = serde_json::Map::new();
        l.insert("index".into(), i.into());
        l.insert(
            "name".into(),
            name.map(|n| match n.instance {
                Some(k) => serde_json::Value::from(format!("{}#{k}", n.row)),
                None => serde_json::Value::from(n.row.clone()),
            })
            .unwrap_or(serde_json::Value::Null),
        );
        if let Some(p) = point {
            l.insert("kind".into(), "point".into());
            l.insert("position".into(), v3(gt.translation()));
            l.insert("intensity".into(), round_to(p.intensity, 4).into());
            l.insert("screen".into(), screen_of(gt.translation()));
        } else if let Some(s) = spot {
            l.insert("kind".into(), "spot".into());
            l.insert("position".into(), v3(gt.translation()));
            l.insert("direction".into(), v3(*gt.forward()));
            l.insert("intensity".into(), round_to(s.intensity, 4).into());
            l.insert("screen".into(), screen_of(gt.translation()));
        } else if let Some(d) = dir {
            l.insert("kind".into(), "directional".into());
            l.insert("direction".into(), v3(*gt.forward()));
            l.insert("illuminance".into(), round_to(d.illuminance, 4).into());
            // Where the light comes from on screen (the sun's position):
            // a point far along the direction TOWARD the light.
            l.insert("screen".into(), screen_of(cam_pos - *gt.forward() * 1.0e4));
        }
        lights_json.push(serde_json::Value::Object(l));
    }

    let value = serde_json::json!({
        "frame": frame,
        "camera": camera_json,
        "lights": lights_json,
        "objects": objects,
    });
    req.results
        .lock()
        .expect("probe results lock")
        .insert(frame, value);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera at (0, 0, 5) looking at the origin, Bevy's default
    /// perspective (fov 45 deg vertical), 640x360.
    fn test_camera(width: f32, height: f32) -> Mat4 {
        let proj = PerspectiveProjection {
            aspect_ratio: width / height,
            ..Default::default()
        };
        use bevy::camera::CameraProjection;
        let clip_from_view = proj.get_clip_from_view();
        let cam = Transform::from_xyz(0.0, 0.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y);
        clip_from_view * Mat4::from(cam.compute_affine().inverse())
    }

    fn cube_tris(half: f32, center: Vec3) -> Vec<[Vec3; 3]> {
        let mesh = Mesh::from(Cuboid::new(2.0 * half, 2.0 * half, 2.0 * half));
        let (v, t) = world_triangles(&mesh, &Affine3A::from_translation(center));
        t.iter().map(|i| [v[i[0]], v[i[1]], v[i[2]]]).collect()
    }

    #[test]
    fn known_box_projects_to_expected_pixels() {
        let (w, h) = (640u32, 360u32);
        let m = test_camera(w as f32, h as f32);
        let mut acc = ScreenAccum::default();
        let mut mask = vec![false; (w * h) as usize];
        for t in cube_tris(0.5, Vec3::ZERO) {
            project_triangle(&m, t, w, h, &mut acc, Some(&mut mask));
        }
        // Front face at z = 0.5 is 4.5 m from the camera. Half-height of
        // the view at that depth: 4.5 * tan(22.5 deg); the face's 0.5 m
        // half-extent covers 0.5 / (4.5 tan 22.5) of the half-frame.
        let s = 0.5 / (4.5 * (std::f32::consts::PI / 8.0).tan());
        let half_px_y = s * h as f32 / 2.0;
        let half_px_x = half_px_y; // square pixels
        let b = acc.unclipped().unwrap();
        let exp = [320.0 - half_px_x, 180.0 - half_px_y, 320.0 + half_px_x, 180.0 + half_px_y];
        for k in 0..4 {
            assert!((b[k] - exp[k]).abs() < 0.01, "box {b:?} vs expected {exp:?}");
        }
        assert_eq!(acc.in_frame(w as f32, h as f32), "full");
        // Coverage of the front face alone: pixel centres inside the
        // square, i.e. about (2 * half_px)^2.
        let cov = mask.iter().filter(|x| **x).count() as f32;
        let area = (2.0 * half_px_x) * (2.0 * half_px_y);
        assert!((cov - area).abs() / area < 0.03, "coverage {cov} vs area {area}");
    }

    #[test]
    fn box_behind_camera_projects_nothing() {
        let (w, h) = (640u32, 360u32);
        let m = test_camera(w as f32, h as f32);
        let mut acc = ScreenAccum::default();
        for t in cube_tris(0.5, Vec3::new(0.0, 0.0, 10.0)) {
            project_triangle(&m, t, w, h, &mut acc, None);
        }
        assert!(acc.unclipped().is_none());
        assert_eq!(acc.in_frame(w as f32, h as f32), "none");
    }

    #[test]
    fn box_off_to_the_side_is_partial_or_none() {
        let (w, h) = (640u32, 360u32);
        let m = test_camera(w as f32, h as f32);
        // Half the frame width at depth 5 is 5 * tan(22.5) * aspect = 3.68 m.
        let mut acc = ScreenAccum::default();
        for t in cube_tris(0.5, Vec3::new(3.68, 0.0, 0.0)) {
            project_triangle(&m, t, w, h, &mut acc, None);
        }
        assert_eq!(acc.in_frame(w as f32, h as f32), "partial");
        let c = acc.clipped(w as f32, h as f32).unwrap();
        assert_eq!(c[2], 640.0);
        let mut acc2 = ScreenAccum::default();
        for t in cube_tris(0.5, Vec3::new(20.0, 0.0, 0.0)) {
            project_triangle(&m, t, w, h, &mut acc2, None);
        }
        assert_eq!(acc2.in_frame(w as f32, h as f32), "none");
        assert!(acc2.unclipped().is_some());
    }

    #[test]
    fn near_plane_clipping_keeps_the_visible_part() {
        // A triangle spanning from behind the camera to in front of it.
        let (w, h) = (640u32, 360u32);
        let m = test_camera(w as f32, h as f32);
        let mut acc = ScreenAccum::default();
        let tri = [Vec3::new(-1.0, -1.0, 0.0), Vec3::new(1.0, -1.0, 0.0), Vec3::new(0.0, -1.0, 10.0)];
        assert!(project_triangle(&m, tri, w, h, &mut acc, None));
        let b = acc.unclipped().unwrap();
        assert!(b.iter().all(|v| v.is_finite()));
        // Everything is below the horizon (y = -1 < camera y 0).
        assert!(b[1] > 180.0);
    }

    #[test]
    fn rounding_is_stable() {
        assert_eq!(round_to(0.1, 4), 0.1);
        assert_eq!(round_to(-0.00001, 4), 0.0);
        assert_eq!(round_to(1.23456, 2), 1.23);
    }
}
