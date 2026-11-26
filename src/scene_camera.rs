//! Scene cameras (`[[camera]]`): projection, near / far, lens form,
//! roll, and named cameras selected by `[[cut]]`.
//!
//! What is reused, and from where:
//! * Projection: Bevy's own `Projection::Perspective` /
//!   `Projection::Orthographic` (`bevy_camera` 0.20.1). Orthographic is
//!   `OrthographicProjection::default_3d()` with
//!   `ScalingMode::FixedVertical { viewport_height: ortho_height }` —
//!   the Godot `Camera3D.size` (keep-height) semantics. Perspective
//!   `near` / `far` are the `PerspectiveProjection` fields (Bevy builds
//!   an infinite reverse-Z matrix, so `far` bounds the culling frustum
//!   only; `near_clip_plane` follows `near`).
//! * Lens form: three.js `PerspectiveCamera.setFocalLength` /
//!   `filmGauge` (vertical): `fov = 2 atan(sensor_height / (2
//!   focal_length))`, the inverse of Bevy's own
//!   `bevy_post_process::dof::calculate_focal_length` (`0.5 *
//!   sensor_height / tan(0.5 * fov)`), so a lens camera with `[dof]`
//!   hands DoF the same focal length it was given.
//! * Roll: a rotation about the camera's local view axis (local Z),
//!   applied after position / look-at (Godot / Unreal camera roll).
//!
//! One camera entity renders every shot (like the legacy cut
//! mechanism): each frame the active camera's pose and projection are
//! written to it, so post components, the render target and the
//! prepasses are shared, and a cut is a hard switch at its frame. The
//! system runs only when the scene has a `[[camera]]` table or a
//! camera-only animated knob ([`SceneCameras`] resource present);
//! every other scene is untouched.
//!
//! Every write is a pure function of `FrameTick` (tracks are sampled,
//! nothing is accumulated), so frame-range shards equal full renders.

use crate::headless::FrameTick;
use crate::timeline::{Timeline, TimelineCamera, TimelinePlayer, Track, TrackOverrides, TrackValue};
use bevy::camera::{Exposure, OrthographicProjection, PerspectiveProjection, PhysicalCameraParameters, Projection, ScalingMode};
use bevy::post_process::dof::DepthOfField;
use bevy::prelude::*;

/// Default `sensor_height` in millimetres: the 35 mm full-frame film
/// gate height (three.js `filmGauge` default is the 35 mm width; this
/// is the vertical gate, because the fov here is vertical).
pub const DEFAULT_SENSOR_HEIGHT_MM: f32 = 24.0;

/// Bevy's `PerspectiveProjection::default().fov` (45 degrees).
pub const DEFAULT_FOV: f32 = std::f32::consts::PI / 4.0;

/// Bevy's `PerspectiveProjection::default()` near / far.
pub const DEFAULT_PERSPECTIVE_NEAR: f32 = 0.1;
/// Bevy's `OrthographicProjection::default_3d()` near.
pub const DEFAULT_ORTHO_NEAR: f32 = 0.0;
/// Both Bevy defaults use far = 1000.
pub const DEFAULT_FAR: f32 = 1000.0;

/// The pose the scene setup uses when nothing places the camera (the
/// M1 demo pose, also `audio::DEFAULT_CAMERA_POSITION`).
pub const DEFAULT_POSITION: [f32; 3] = [-2.5, 4.5, 9.0];

/// Vertical field of view in radians for a lens of `focal_length_mm`
/// on a sensor `sensor_height_mm` tall: `2 atan(h / (2 f))`.
pub fn fov_from_focal_length(focal_length_mm: f32, sensor_height_mm: f32) -> f32 {
    2.0 * (sensor_height_mm / (2.0 * focal_length_mm)).atan()
}

/// The inverse: focal length (mm) that gives vertical `fov` (radians).
pub fn focal_length_from_fov(fov: f32, sensor_height_mm: f32) -> f32 {
    0.5 * sensor_height_mm / (0.5 * fov).tan()
}

/// One resolved camera.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraSpec {
    /// `None` = the single unnamed camera (the legacy cut convention
    /// stays in force); `Some` = a named camera.
    pub name: Option<String>,
    pub orthographic: bool,
    /// Static vertical fov, radians (perspective, fov form).
    pub fov: Option<f32>,
    /// Static focal length, mm (perspective, lens form).
    pub focal_length: Option<f32>,
    /// Sensor height, mm (lens form only; default 24).
    pub sensor_height: f32,
    /// World units visible vertically (orthographic only).
    pub ortho_height: Option<f32>,
    pub near: Option<f32>,
    pub far: Option<f32>,
    /// Static roll, degrees.
    pub roll: f32,
    /// Static pose, used when no position / look-at track drives it.
    pub position: Option<[f32; 3]>,
    pub look_at: Option<[f32; 3]>,
    /// Animated knobs: the timeline tracks that drive them (resolved
    /// from `param` tracks, plus the legacy `scalar` "camera" fov).
    pub fov_track: Option<String>,
    pub focal_length_track: Option<String>,
    pub roll_track: Option<String>,
    pub ortho_height_track: Option<String>,
    /// WP-B1 exposure (Bevy `Exposure` / `PhysicalCameraParameters`):
    /// the ev100 form, or the physical form (aperture f-stops,
    /// shutter seconds, ISO). All `None` = Bevy's default exposure.
    pub ev100: Option<f32>,
    pub aperture_f_stops: Option<f32>,
    pub shutter_speed_s: Option<f32>,
    pub sensitivity_iso: Option<f32>,
    pub ev100_track: Option<String>,
    pub aperture_track: Option<String>,
    pub shutter_track: Option<String>,
    pub iso_track: Option<String>,
}

impl CameraSpec {
    /// A default perspective camera (Bevy's defaults, no name).
    pub fn implicit() -> Self {
        CameraSpec {
            name: None,
            orthographic: false,
            fov: None,
            focal_length: None,
            sensor_height: DEFAULT_SENSOR_HEIGHT_MM,
            ortho_height: None,
            near: None,
            far: None,
            roll: 0.0,
            position: None,
            look_at: None,
            fov_track: None,
            focal_length_track: None,
            roll_track: None,
            ortho_height_track: None,
            ev100: None,
            aperture_f_stops: None,
            shutter_speed_s: None,
            sensitivity_iso: None,
            ev100_track: None,
            aperture_track: None,
            shutter_track: None,
            iso_track: None,
        }
    }

    /// The physical exposure form (any of aperture / shutter / ISO,
    /// static or animated).
    pub fn uses_physical(&self) -> bool {
        self.aperture_f_stops.is_some()
            || self.shutter_speed_s.is_some()
            || self.sensitivity_iso.is_some()
            || self.aperture_track.is_some()
            || self.shutter_track.is_some()
            || self.iso_track.is_some()
    }

    /// Any exposure knob (ev100 or physical, static or animated).
    pub fn uses_exposure(&self) -> bool {
        self.ev100.is_some() || self.ev100_track.is_some() || self.uses_physical()
    }

    /// Bevy's `PhysicalCameraParameters` at `frame` (track, else
    /// static, else Bevy's default per field). Only meaningful when
    /// [`uses_physical`](Self::uses_physical).
    pub fn physical_at(&self, timeline: &Timeline, frame: u32, ov: Option<&TrackOverrides>) -> PhysicalCameraParameters {
        let d = PhysicalCameraParameters::default();
        let pick = |t: &Option<String>, st: Option<f32>, def: f32| {
            scalar(timeline, t.as_deref(), frame, ov).or(st).unwrap_or(def)
        };
        PhysicalCameraParameters {
            aperture_f_stops: pick(&self.aperture_track, self.aperture_f_stops, d.aperture_f_stops),
            shutter_speed_s: pick(&self.shutter_track, self.shutter_speed_s, d.shutter_speed_s),
            sensitivity_iso: pick(&self.iso_track, self.sensitivity_iso, d.sensitivity_iso),
            sensor_height: d.sensor_height,
        }
    }

    /// Bevy's `Exposure` at `frame`: the physical form through Bevy's
    /// own `Exposure::from_physical_camera`, else the ev100 track,
    /// else the static ev100, else Bevy's default (ev100 9.7).
    pub fn exposure_at(&self, timeline: &Timeline, frame: u32, ov: Option<&TrackOverrides>) -> Exposure {
        if self.uses_physical() {
            return Exposure::from_physical_camera(self.physical_at(timeline, frame, ov));
        }
        match scalar(timeline, self.ev100_track.as_deref(), frame, ov).or(self.ev100) {
            Some(ev100) => Exposure { ev100 },
            None => Exposure::default(),
        }
    }

    /// The cut / track key: the name, or "" for the unnamed camera.
    pub fn key(&self) -> &str {
        self.name.as_deref().unwrap_or("")
    }

    /// Lens form (static or animated focal length).
    pub fn uses_lens(&self) -> bool {
        self.focal_length.is_some() || self.focal_length_track.is_some()
    }

    pub fn near(&self) -> f32 {
        self.near.unwrap_or(if self.orthographic {
            DEFAULT_ORTHO_NEAR
        } else {
            DEFAULT_PERSPECTIVE_NEAR
        })
    }

    pub fn far(&self) -> f32 {
        self.far.unwrap_or(DEFAULT_FAR)
    }

    pub fn projection_name(&self) -> &'static str {
        if self.orthographic {
            "orthographic"
        } else {
            "perspective"
        }
    }

    /// Vertical fov (radians) at `frame`: a focal-length track, else a
    /// fov track, else the static focal length, else the static fov,
    /// else Bevy's 45 degrees. `None` for an orthographic camera.
    pub fn vertical_fov_at(&self, timeline: &Timeline, frame: u32, ov: Option<&TrackOverrides>) -> Option<f32> {
        if self.orthographic {
            return None;
        }
        if let Some(f) = scalar(timeline, self.focal_length_track.as_deref(), frame, ov) {
            return Some(fov_from_focal_length(f, self.sensor_height));
        }
        if let Some(v) = scalar(timeline, self.fov_track.as_deref(), frame, ov) {
            return Some(v);
        }
        if let Some(f) = self.focal_length {
            return Some(fov_from_focal_length(f, self.sensor_height));
        }
        Some(self.fov.unwrap_or(DEFAULT_FOV))
    }

    /// Ortho height at `frame` (track, else static). `None` for a
    /// perspective camera.
    pub fn ortho_height_at(&self, timeline: &Timeline, frame: u32, ov: Option<&TrackOverrides>) -> Option<f32> {
        if !self.orthographic {
            return None;
        }
        scalar(timeline, self.ortho_height_track.as_deref(), frame, ov).or(self.ortho_height)
    }

    /// Roll in degrees at `frame` (track, else static).
    pub fn roll_at(&self, timeline: &Timeline, frame: u32, ov: Option<&TrackOverrides>) -> f32 {
        scalar(timeline, self.roll_track.as_deref(), frame, ov).unwrap_or(self.roll)
    }

    /// The camera's [`Projection`] at `frame`.
    pub fn projection_at(&self, timeline: &Timeline, frame: u32, ov: Option<&TrackOverrides>) -> Projection {
        if let Some(h) = self.ortho_height_at(timeline, frame, ov) {
            Projection::Orthographic(OrthographicProjection {
                near: self.near(),
                far: self.far(),
                scaling_mode: ScalingMode::FixedVertical { viewport_height: h },
                ..OrthographicProjection::default_3d()
            })
        } else {
            let near = self.near();
            Projection::Perspective(PerspectiveProjection {
                fov: self.vertical_fov_at(timeline, frame, ov).unwrap_or(DEFAULT_FOV),
                near,
                far: self.far(),
                near_clip_plane: Vec4::new(0.0, 0.0, -1.0, -near),
                ..default()
            })
        }
    }
}

fn track_value(t: &Track, frame: u32, ov: Option<&TrackOverrides>) -> TrackValue {
    if let Some(v) = ov.and_then(|o| o.0.get(&t.name)) {
        return *v;
    }
    t.sample(frame)
}

fn scalar(timeline: &Timeline, name: Option<&str>, frame: u32, ov: Option<&TrackOverrides>) -> Option<f32> {
    let t = timeline.track(name?)?;
    match track_value(t, frame, ov) {
        TrackValue::Scalar(v) => Some(v),
        _ => None,
    }
}

/// The camera active at `frame`: the named camera the latest cut
/// selects (the first `[[camera]]` before any cut), or the single
/// unnamed camera.
pub fn active_camera<'a>(cameras: &'a [CameraSpec], timeline: &Timeline, frame: u32) -> &'a CameraSpec {
    if timeline.cameras.is_empty() {
        return &cameras[0];
    }
    let key = timeline.active_camera_track_name(frame).unwrap_or_default();
    cameras
        .iter()
        .find(|c| c.key() == key)
        .unwrap_or(&cameras[0])
}

/// Position + aim target of `spec` at `frame`. The position is the
/// active camera's position track (legacy: the track the cut names),
/// else the static `position`, else [`DEFAULT_POSITION`]. The target
/// is the active look-at track, else the static `look_at`; `None` =
/// keep the rest rotation (the legacy "nothing aims the camera" rule).
pub fn camera_pose(
    spec: &CameraSpec,
    timeline: &Timeline,
    frame: u32,
    ov: Option<&TrackOverrides>,
) -> (Vec3, Option<Vec3>) {
    let key = if timeline.cameras.is_empty() {
        timeline.active_camera_track_name(frame).unwrap_or_default()
    } else {
        spec.key().to_string()
    };
    let vec = |t: &Track| match track_value(t, frame, ov) {
        TrackValue::Vec3(v) => Some(v),
        _ => None,
    };
    let pos = timeline
        .position_track_for(&key)
        .and_then(vec)
        .or(spec.position.map(Vec3::from_array))
        .unwrap_or(Vec3::from_array(DEFAULT_POSITION));
    let target = timeline
        .look_at_track_for(&key)
        .and_then(vec)
        .or(spec.look_at.map(Vec3::from_array));
    (pos, target)
}

/// The resolved cameras of the running scene. Inserted by the scene
/// setup only when the scene has any (see the module docs).
#[derive(Resource, Clone, Debug)]
pub struct SceneCameras {
    pub cameras: Vec<CameraSpec>,
    /// Rotation each camera keeps when nothing aims it, per camera.
    pub rest: Vec<Quat>,
    /// The `[dof]` table's own sensor height (metres), used for a
    /// fov-form camera when some other camera uses the lens form.
    pub dof_sensor_height: f32,
    /// True when some camera uses the lens form: DoF's sensor height
    /// then follows the active camera.
    pub lens_dof: bool,
    /// WP-B1: true when some camera sets an exposure (ev100 or the
    /// physical form): the camera's `Exposure` then follows the
    /// active camera every frame. False = `Exposure` is never written.
    pub exposure_any: bool,
    /// WP-B1: true when some camera uses the physical exposure form:
    /// DoF's aperture then follows the active camera (its physical
    /// aperture, or `dof_aperture` for a camera without one).
    pub physical_dof: bool,
    /// The `[dof]` table's own aperture, for a camera without the
    /// physical form when another camera has it.
    pub dof_aperture: f32,
}

impl SceneCameras {
    /// Rest rotation of camera `i`: aimed from its first position at
    /// its first target (static or the tracks' first keys), else at the
    /// origin — the rule the legacy setup applies to the one camera.
    pub fn build(cameras: Vec<CameraSpec>, timeline: &Timeline, dof_sensor_height: f32) -> Self {
        let rest = cameras
            .iter()
            .map(|c| {
                let key = if timeline.cameras.is_empty() {
                    timeline
                        .tracks
                        .iter()
                        .find(|t| t.kind == crate::timeline::TrackKind::CameraPosition)
                        .map(|t| t.name.clone())
                        .unwrap_or_default()
                } else {
                    c.key().to_string()
                };
                let first = |t: &Track| t.sample_vec3(t.keyframes[0].frame);
                let pos = timeline
                    .position_track_for(&key)
                    .and_then(first)
                    .or(c.position.map(Vec3::from_array))
                    .unwrap_or(Vec3::from_array(DEFAULT_POSITION));
                let target = timeline
                    .look_at_track_for(&key)
                    .and_then(first)
                    .or(c.look_at.map(Vec3::from_array))
                    .unwrap_or(Vec3::ZERO);
                Transform::from_translation(pos).looking_at(target, Vec3::Y).rotation
            })
            .collect();
        let lens_dof = cameras.iter().any(|c| c.uses_lens());
        let exposure_any = cameras.iter().any(|c| c.uses_exposure());
        let physical_dof = cameras.iter().any(|c| c.uses_physical());
        SceneCameras { cameras, rest, dof_sensor_height, lens_dof, exposure_any, physical_dof, dof_aperture: 1.0 }
    }

    /// Set the `[dof]` aperture used for cameras without the physical
    /// form (see [`SceneCameras::physical_dof`]).
    pub fn with_dof_aperture(mut self, aperture_f_stops: f32) -> Self {
        self.dof_aperture = aperture_f_stops;
        self
    }

    /// The active camera's `Exposure` at `frame`.
    pub fn exposure_at(&self, timeline: &Timeline, frame: u32, ov: Option<&TrackOverrides>) -> Exposure {
        active_camera(&self.cameras, timeline, frame).exposure_at(timeline, frame, ov)
    }

    /// The full transform of the active camera at `frame`.
    pub fn transform_at(&self, timeline: &Timeline, frame: u32, ov: Option<&TrackOverrides>) -> (usize, Transform) {
        let spec = active_camera(&self.cameras, timeline, frame);
        let i = self.cameras.iter().position(|c| c == spec).unwrap_or(0);
        let (pos, target) = camera_pose(spec, timeline, frame, ov);
        let base = match target {
            Some(t) => Transform::from_translation(pos).looking_at(t, Vec3::Y).rotation,
            None => self.rest[i],
        };
        let roll = spec.roll_at(timeline, frame, ov);
        let rotation = if roll == 0.0 {
            base
        } else {
            base * Quat::from_rotation_z(roll.to_radians())
        };
        (i, Transform { translation: pos, rotation, scale: Vec3::ONE })
    }
}

/// Write the active camera's pose, projection and (lens form) DoF
/// sensor to the camera entity. Runs after `apply_timeline` and
/// `apply_param_tracks`, so it has the last word on the camera.
#[allow(clippy::type_complexity)]
pub fn apply_scene_cameras(
    tick: Res<FrameTick>,
    cams: Option<Res<SceneCameras>>,
    player: Option<Res<TimelinePlayer>>,
    overrides: Option<Res<TrackOverrides>>,
    mut q: Query<
        (&mut Transform, &mut Projection, Option<&mut DepthOfField>, Option<&mut Exposure>),
        With<TimelineCamera>,
    >,
) {
    let (Some(cams), Some(player)) = (cams, player) else {
        return;
    };
    let frame = tick.0;
    let timeline = &player.timeline;
    let ov = overrides.as_deref();
    let (i, transform) = cams.transform_at(timeline, frame, ov);
    let spec = &cams.cameras[i];
    let projection = spec.projection_at(timeline, frame, ov);
    let exposure = cams.exposure_any.then(|| spec.exposure_at(timeline, frame, ov));
    for (mut t, mut proj, mut dof, exp) in q.iter_mut() {
        t.translation = transform.translation;
        t.rotation = transform.rotation;
        match (&mut *proj, &projection) {
            // Same kind: update the fields in place so Bevy's computed
            // state (aspect ratio, ortho area) is kept until its own
            // `camera_system` refreshes it.
            (Projection::Perspective(p), Projection::Perspective(n)) => {
                p.fov = n.fov;
                p.near = n.near;
                p.far = n.far;
                p.near_clip_plane = n.near_clip_plane;
            }
            (Projection::Orthographic(p), Projection::Orthographic(n)) => {
                p.near = n.near;
                p.far = n.far;
                p.scaling_mode = n.scaling_mode;
            }
            _ => *proj = projection.clone(),
        }
        if let (Some(e), Some(mut x)) = (exposure, exp) {
            if x.ev100 != e.ev100 {
                x.ev100 = e.ev100;
            }
        }
        if cams.physical_dof {
            if let Some(d) = dof.as_mut() {
                let aperture = if spec.uses_physical() {
                    spec.physical_at(timeline, frame, ov).aperture_f_stops
                } else {
                    cams.dof_aperture
                };
                if d.aperture_f_stops != aperture {
                    d.aperture_f_stops = aperture;
                }
            }
        }
        if cams.lens_dof {
            if let Some(mut d) = dof {
                let sensor = if spec.uses_lens() {
                    spec.sensor_height / 1000.0
                } else {
                    cams.dof_sensor_height
                };
                if d.sensor_height != sensor {
                    d.sensor_height = sensor;
                }
            }
        }
    }
}

/// `describe_scene` summary of the scene's cameras (also for a scene
/// with no `[[camera]]`: one default perspective camera).
pub fn describe(cameras: &[CameraSpec], timeline: &Timeline) -> serde_json::Value {
    let implicit = [CameraSpec::implicit()];
    let list: &[CameraSpec] = if cameras.is_empty() { &implicit } else { cameras };
    // The legacy scalar "camera" fov track drives the one camera when
    // no spec recorded it.
    let legacy_fov = timeline
        .tracks
        .iter()
        .find(|t| t.kind == crate::timeline::TrackKind::Scalar && t.target == "camera")
        .map(|t| t.name.clone());
    let cams: Vec<serde_json::Value> = list
        .iter()
        .map(|c| {
            let mut c2 = c.clone();
            if cameras.is_empty() {
                c2.fov_track = legacy_fov.clone();
            }
            let fov0 = c2.vertical_fov_at(timeline, 0, None);
            serde_json::json!({
                "name": c.name,
                "projection": c.projection_name(),
                "vertical_fov_rad": fov0,
                "vertical_fov_deg": fov0.map(|f| f.to_degrees()),
                "lens": if c.uses_lens() { "focal_length" } else if c.orthographic { "orthographic" } else { "fov" },
                "focal_length_mm": c.focal_length,
                // The fov form's equivalent lens on the default 24 mm
                // gate (the three.js filmGauge relation, inverted).
                "equivalent_focal_length_mm_24": if c.uses_lens() { None } else {
                    fov0.map(|f| focal_length_from_fov(f, DEFAULT_SENSOR_HEIGHT_MM))
                },
                "sensor_height_mm": if c.uses_lens() { Some(c.sensor_height) } else { None },
                "ortho_height": c.ortho_height,
                "near": c.near(),
                "far": c.far(),
                "roll_deg": c.roll,
                // WP-B1: Bevy Exposure at frame 0 (ev100), and the
                // form that sets it ("default" = Bevy's 9.7).
                "exposure": {
                    "form": if c.uses_physical() { "physical" } else if c.ev100.is_some() || c.ev100_track.is_some() { "ev100" } else { "default" },
                    "ev100_frame0": c2.exposure_at(timeline, 0, None).ev100,
                    "aperture_f_stops": c.aperture_f_stops,
                    "shutter_speed_s": c.shutter_speed_s,
                    "sensitivity_iso": c.sensitivity_iso,
                },
                "position": c.position,
                "look_at": c.look_at,
                "animated": {
                    "fov": c2.fov_track,
                    "focal_length": c.focal_length_track,
                    "roll": c.roll_track,
                    "ortho_height": c.ortho_height_track,
                    "ev100": c.ev100_track,
                    "aperture_f_stops": c.aperture_track,
                    "shutter_speed_s": c.shutter_track,
                    "sensitivity_iso": c.iso_track,
                },
                "note": "vertical_fov is the value at frame 0 (an animated or noisy lens moves it)",
            })
        })
        .collect();
    // Which camera (named form) or camera_position track (legacy) is
    // active from each switch frame on.
    let mut shots: Vec<serde_json::Value> = Vec::new();
    if let Some(first) = timeline.active_camera_track_name(0) {
        shots.push(serde_json::json!({ "from_frame": 0, "camera": first }));
    }
    for cut in &timeline.cuts {
        if cut.frame == 0 {
            shots.clear();
        }
        shots.push(serde_json::json!({ "from_frame": cut.frame, "camera": cut.camera_track_name }));
    }
    serde_json::json!({
        "form": if !timeline.cameras.is_empty() { "named" } else if cameras.is_empty() { "default" } else { "single" },
        "cameras": cams,
        "active_per_cut": shots,
        "cut_names": if timeline.cameras.is_empty() { "camera_position track names" } else { "[[camera]] names" },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lens_math_matches_the_formula_and_bevy_dof() {
        // 2 atan(24 / (2 * 50)) = 26.99 degrees (a 50 mm lens on a
        // 24 mm-tall gate).
        let fov = fov_from_focal_length(50.0, 24.0);
        assert!((fov.to_degrees() - 26.9915).abs() < 1e-3, "{}", fov.to_degrees());
        // Round trip, and Bevy's own DoF focal length (metres) agrees.
        assert!((focal_length_from_fov(fov, 24.0) - 50.0).abs() < 1e-3);
        let bevy_f = bevy::post_process::dof::calculate_focal_length(0.024, fov);
        assert!((bevy_f - 0.050).abs() < 1e-6, "{bevy_f}");
        // Longer lens -> narrower fov; always inside (0, pi).
        assert!(fov_from_focal_length(200.0, 24.0) < fov);
        let wide = fov_from_focal_length(0.5, 24.0);
        assert!(wide > 0.0 && wide < std::f32::consts::PI);
        // The default 45 degrees is a 28.97 mm lens on 24 mm.
        assert!((focal_length_from_fov(DEFAULT_FOV, 24.0) - 28.9706).abs() < 1e-3);
    }
}
