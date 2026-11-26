//! `[[camera]]`: projection, near / far, lens form, roll and named
//! cameras. The runtime lives in `crate::scene_camera`; this file is
//! the TOML DTO and every parse-time rule (each a hard error naming
//! the key and the fix).
//!
//! Forms:
//! * no `[[camera]]`: one default perspective camera (Bevy's 45 degree
//!   fov, near 0.1, far 1000), placed by the legacy camera tracks;
//! * one `[[camera]]` without `name`: the same single camera with its
//!   own projection / lens / roll knobs; the legacy conventions are
//!   unchanged (camera tracks target `"camera"`, cuts name
//!   `camera_position` tracks, a look-at pairs as `"<track>_target"`);
//! * one or more `[[camera]]` WITH names: named cameras. Cuts name a
//!   camera, the first camera is active until the first cut, camera
//!   tracks target `"camera.<name>"`, and animated knobs are
//!   `camera.<name>.<prop>` param addresses. The legacy forms (camera
//!   tracks targeting `"camera"`, a `scalar` "camera" fov track,
//!   `camera.<prop>` without a name) are hard errors there: with
//!   several cameras they would be ambiguous.

use super::*;
use crate::scene_camera::{CameraSpec, DEFAULT_SENSOR_HEIGHT_MM};
use super::params::{ParamProp, ParamTarget};

#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct CameraDto {
    /// Camera name: required when the scene declares more than one
    /// camera. A named camera is selected by `[[cut]] camera = "<name>"`
    /// and its tracks target `"camera.<name>"`. No '.', no '#'.
    #[serde(default)]
    pub(super) name: Option<String>,
    /// "perspective" (default) or "orthographic".
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_PROJECTIONS))))]
    pub(super) projection: Option<String>,
    /// Vertical field of view in RADIANS, (0, pi) (the unit of the
    /// `camera.fov` param track). Perspective only; not with
    /// `focal_length`. Default 45 degrees = 0.78539816.
    #[serde(default)]
    pub(super) fov: Option<FlexF32>,
    /// Lens focal length in millimetres, > 0: vertical fov =
    /// 2 atan(sensor_height / (2 focal_length)). Perspective only; not
    /// with `fov`.
    #[serde(default)]
    pub(super) focal_length: Option<FlexF32>,
    /// Sensor (film gate) height in millimetres, > 0, default 24. Only
    /// with the lens form (`focal_length`, static or animated).
    #[serde(default)]
    pub(super) sensor_height: Option<FlexF32>,
    /// World units visible vertically, > 0. Required with
    /// projection = "orthographic", refused with perspective.
    #[serde(default)]
    pub(super) ortho_height: Option<FlexF32>,
    /// Near plane distance: perspective > 0 (default 0.1);
    /// orthographic finite (default 0). Must be < far.
    #[serde(default)]
    pub(super) near: Option<FlexF32>,
    /// Far plane distance, finite and > near (default 1000).
    /// Perspective: Bevy's projection is infinite reverse-Z, so far
    /// bounds frustum culling (objects beyond it are not drawn).
    #[serde(default)]
    pub(super) far: Option<FlexF32>,
    /// Roll in degrees about the view axis, applied after position /
    /// look-at (positive rolls the camera counter-clockwise, so the image
    /// turns clockwise). Default 0.
    #[serde(default)]
    pub(super) roll: Option<FlexF32>,
    /// Static position, used when no camera_position track places
    /// this camera. Default [-2.5, 4.5, 9].
    #[serde(default)]
    pub(super) position: Option<[FlexF32; 3]>,
    /// Static aim point, used when no camera_look_at track aims this
    /// camera. Default: the origin.
    #[serde(default)]
    pub(super) look_at: Option<[FlexF32; 3]>,
    /// Exposure value at ISO 100 (Bevy `Exposure::ev100`), finite.
    /// Bevy's default is 9.7 (`Exposure::BLENDER`); higher = darker.
    /// Not with the physical form (aperture_f_stops / shutter_speed_s
    /// / sensitivity_iso).
    #[serde(default)]
    pub(super) ev100: Option<FlexF32>,
    /// Physical form (Bevy `PhysicalCameraParameters`): aperture in
    /// f-stops, > 0 (Bevy default 1.0). ev100 = log2(N^2 * 100 /
    /// (t * S)). With [dof] the depth of field uses this aperture.
    #[serde(default)]
    pub(super) aperture_f_stops: Option<FlexF32>,
    /// Physical form: shutter time in seconds, > 0 (Bevy default
    /// 1/125). Exposure only (it does not drive [motion-blur]).
    #[serde(default)]
    pub(super) shutter_speed_s: Option<FlexF32>,
    /// Physical form: ISO sensitivity, > 0 (Bevy default 100).
    #[serde(default)]
    pub(super) sensitivity_iso: Option<FlexF32>,
}

pub(super) const VALID_PROJECTIONS: &str = "perspective, orthographic";

/// Static `[[camera]]` rows, resolved. Returns the specs plus, per
/// spec, whether `sensor_height` was written (checked against the lens
/// form once the animated knobs are known).
pub(super) fn resolve_cameras(
    dtos: &[CameraDto],
    source: &str,
) -> Result<(Vec<CameraSpec>, Vec<bool>), String> {
    let mut specs = Vec::with_capacity(dtos.len());
    let mut sensor_explicit = Vec::with_capacity(dtos.len());
    for (i, d) in dtos.iter().enumerate() {
        let label = match &d.name {
            Some(n) => format!("{source}: [[camera]] {n:?}"),
            None => format!("{source}: [[camera]] #{i}"),
        };
        if dtos.len() > 1 && d.name.is_none() {
            return Err(format!(
                "{label}: this scene declares {} cameras, so every [[camera]] needs a `name` (cuts select cameras by name) — add name = \"...\" to each",
                dtos.len()
            ));
        }
        if let Some(n) = &d.name {
            if n.is_empty() || n.contains('.') || n.contains('#') || n.contains(char::is_whitespace) {
                return Err(format!(
                    "{label}: name {n:?} must be non-empty with no '.', '#' or whitespace (it is used in addresses such as camera.{{name}}.roll)"
                ));
            }
            if let Some(j) = dtos[..i].iter().position(|o| o.name.as_deref() == Some(n.as_str())) {
                return Err(format!(
                    "{label}: duplicate camera name {n:?} (already used by [[camera]] #{j}); camera names must be unique"
                ));
            }
        }
        let orthographic = match d.projection.as_deref() {
            None | Some("perspective") => false,
            Some("orthographic") => true,
            Some(other) => {
                return Err(format!(
                    "{label}: unknown projection {other:?}; valid projections: {VALID_PROJECTIONS}"
                ));
            }
        };
        let f = |v: Option<FlexF32>| v.map(|x| x.0);
        let (fov, focal_length, sensor, ortho_height) =
            (f(d.fov), f(d.focal_length), f(d.sensor_height), f(d.ortho_height));
        if orthographic {
            for (key, set) in [
                ("fov", fov.is_some()),
                ("focal_length", focal_length.is_some()),
                ("sensor_height", sensor.is_some()),
            ] {
                if set {
                    return Err(format!(
                        "{label}: `{key}` is a perspective lens knob, but projection = \"orthographic\" has no field of view — remove `{key}` (an orthographic camera is sized by `ortho_height`), or use projection = \"perspective\""
                    ));
                }
            }
            match ortho_height {
                None => {
                    return Err(format!(
                        "{label}: projection = \"orthographic\" needs `ortho_height` (the world units visible vertically, > 0), e.g. ortho_height = 6.0"
                    ));
                }
                Some(h) if !h.is_finite() || h <= 0.0 => {
                    return Err(format!("{label}: ortho_height must be finite and > 0, got {h}"));
                }
                _ => {}
            }
        } else if let Some(h) = ortho_height {
            return Err(format!(
                "{label}: ortho_height = {h} is an orthographic knob, but this camera is perspective — add projection = \"orthographic\", or remove ortho_height (a perspective camera is sized by fov or focal_length)"
            ));
        }
        if fov.is_some() && focal_length.is_some() {
            return Err(format!(
                "{label}: `fov` and `focal_length` both set the field of view (focal_length gives fov = 2 atan(sensor_height / (2 focal_length))) — keep one of them"
            ));
        }
        if let Some(v) = fov {
            camera_fov_check(&format!("{label}: fov (radians)"), v)?;
        }
        if let Some(v) = focal_length {
            if !v.is_finite() || v <= 0.0 {
                return Err(format!("{label}: focal_length must be finite and > 0 millimetres, got {v}"));
            }
        }
        if let Some(v) = sensor {
            if !v.is_finite() || v <= 0.0 {
                return Err(format!("{label}: sensor_height must be finite and > 0 millimetres, got {v}"));
            }
        }
        let near = f(d.near);
        let far = f(d.far);
        if let Some(n) = near {
            if !n.is_finite() || (!orthographic && n <= 0.0) {
                return Err(format!(
                    "{label}: near = {n} must be finite{} ",
                    if orthographic { "" } else { " and > 0 for a perspective camera (0 is a degenerate projection)" }
                ));
            }
        }
        if let Some(v) = far {
            if !v.is_finite() {
                return Err(format!("{label}: far must be finite, got {v}"));
            }
        }
        let (n_eff, f_eff) = (
            near.unwrap_or(if orthographic { 0.0 } else { 0.1 }),
            far.unwrap_or(1000.0),
        );
        if f_eff <= n_eff {
            return Err(format!(
                "{label}: far ({f_eff}) must be greater than near ({n_eff})"
            ));
        }
        let roll = f(d.roll).unwrap_or(0.0);
        if !roll.is_finite() {
            return Err(format!("{label}: roll must be finite degrees, got {roll}"));
        }
        let v3 = |v: Option<[FlexF32; 3]>| v.map(|a| [a[0].0, a[1].0, a[2].0]);
        let (position, look_at) = (v3(d.position), v3(d.look_at));
        for (key, v) in [("position", position), ("look_at", look_at)] {
            if let Some(a) = v {
                if a.iter().any(|x| !x.is_finite()) {
                    return Err(format!("{label}: {key} {a:?} must be finite"));
                }
            }
        }
        let aim = look_at.unwrap_or([0.0; 3]);
        if position == Some(aim) {
            return Err(format!(
                "{label}: position {aim:?} equals the aim point (look_at, default the origin) — the view direction is undefined; move one of them"
            ));
        }
        // WP-B1 exposure: Bevy's `Exposure` (ev100) or the physical
        // form Bevy derives it from (`PhysicalCameraParameters::ev100`).
        // Both set the same quantity, so writing both is a
        // contradiction.
        let (ev100, aperture, shutter, iso) =
            (f(d.ev100), f(d.aperture_f_stops), f(d.shutter_speed_s), f(d.sensitivity_iso));
        if let Some(v) = ev100 {
            camera_ev100_check(&label, v)?;
            if let Some(k) = [("aperture_f_stops", aperture), ("shutter_speed_s", shutter), ("sensitivity_iso", iso)]
                .iter()
                .find(|(_, v)| v.is_some())
                .map(|(k, _)| *k)
            {
                return Err(format!(
                    "{label}: `ev100` and `{k}` both set the exposure (Bevy derives ev100 = log2(aperture_f_stops^2 * 100 / (shutter_speed_s * sensitivity_iso)) from the physical form) — keep ev100, or the physical keys"
                ));
            }
        }
        for (key, v) in [("aperture_f_stops", aperture), ("shutter_speed_s", shutter), ("sensitivity_iso", iso)] {
            if let Some(v) = v {
                camera_physical_check(&label, key, v)?;
            }
        }
        specs.push(CameraSpec {
            ev100,
            aperture_f_stops: aperture,
            shutter_speed_s: shutter,
            sensitivity_iso: iso,
            name: d.name.clone(),
            orthographic,
            fov,
            focal_length,
            sensor_height: sensor.unwrap_or(DEFAULT_SENSOR_HEIGHT_MM),
            ortho_height,
            near,
            far,
            roll,
            position,
            look_at,
            ..CameraSpec::implicit()
        });
        sensor_explicit.push(sensor.is_some());
    }
    Ok((specs, sensor_explicit))
}

/// What the post-param camera checks need from `convert`.
pub(super) struct CameraChecks<'a> {
    pub source: &'a str,
    pub dof: &'a DofSettings,
    pub dof_sensor_explicit: bool,
    pub dof_aperture_explicit: bool,
    pub ao: &'a AoSettings,
    pub ssr: bool,
    pub decals: usize,
}

/// Bind the animated camera knobs (`param` tracks, the legacy scalar
/// fov track) to their cameras and check every cross-key rule. With
/// no `[[camera]]` the list stays empty unless a camera-only knob is
/// animated (roll, focal_length), which needs the camera system: an
/// implicit default camera is added then.
pub(super) fn finish_cameras(
    cameras: &mut Vec<CameraSpec>,
    sensor_explicit: &[bool],
    timeline: &Timeline,
    params: &[ParamBinding],
    ck: &CameraChecks<'_>,
) -> Result<(), String> {
    let source = ck.source;
    let camera_bindings: Vec<&ParamBinding> = params
        .iter()
        .filter(|b| matches!(b.target, ParamTarget::Camera(_)))
        .collect();
    let mut sensor_explicit = sensor_explicit.to_vec();
    if cameras.is_empty() {
        let needs_system = camera_bindings.iter().any(|b| b.prop != ParamProp::CameraFov);
        if !needs_system {
            return Ok(());
        }
        cameras.push(CameraSpec::implicit());
        sensor_explicit.push(false);
    }
    let legacy_fov = timeline
        .tracks
        .iter()
        .find(|t| t.kind == TrackKind::Scalar && t.target == "camera")
        .map(|t| t.name.clone());
    if let Some(t) = legacy_fov {
        // Only the legacy (unnamed) form gets here: named cameras
        // refuse the scalar "camera" track while converting.
        cameras[0].fov_track = Some(t);
    }
    for b in &camera_bindings {
        let ParamTarget::Camera(key) = &b.target else { continue };
        let Some(c) = cameras.iter_mut().find(|c| c.key() == key.as_str()) else {
            continue;
        };
        let slot = match b.prop {
            ParamProp::CameraFov => &mut c.fov_track,
            ParamProp::CameraFocalLength => &mut c.focal_length_track,
            ParamProp::CameraRoll => &mut c.roll_track,
            ParamProp::CameraOrthoHeight => &mut c.ortho_height_track,
            ParamProp::CameraEv100 => &mut c.ev100_track,
            ParamProp::CameraApertureFStops => &mut c.aperture_track,
            ParamProp::CameraShutterSpeedS => &mut c.shutter_track,
            ParamProp::CameraSensitivityIso => &mut c.iso_track,
            _ => continue,
        };
        *slot = Some(b.track.clone());
    }
    for (i, c) in cameras.iter().enumerate() {
        let label = match &c.name {
            Some(n) => format!("{source}: [[camera]] {n:?}"),
            None => format!("{source}: camera"),
        };
        if c.orthographic {
            for (what, t) in [("fov", &c.fov_track), ("focal_length", &c.focal_length_track)] {
                if let Some(t) = t {
                    return Err(format!(
                        "{label}: track {t:?} animates `{what}`, but the camera is orthographic (no field of view) — animate ortho_height instead, or use projection = \"perspective\""
                    ));
                }
            }
        } else if let Some(t) = &c.ortho_height_track {
            return Err(format!(
                "{label}: track {t:?} animates `ortho_height`, but the camera is perspective — set projection = \"orthographic\" on the [[camera]], or animate fov / focal_length"
            ));
        }
        let fov_form = c.fov.is_some() || c.fov_track.is_some();
        let lens_form = c.focal_length.is_some() || c.focal_length_track.is_some();
        if fov_form && lens_form {
            let what = |s: bool, t: &Option<String>, key: &str| -> String {
                match t {
                    Some(t) => format!("track {t:?} ({key})"),
                    None if s => format!("static `{key}`"),
                    None => String::new(),
                }
            };
            return Err(format!(
                "{label}: {} and {} both drive the field of view — use one lens form: fov (radians) or focal_length (mm, with sensor_height)",
                what(c.fov.is_some(), &c.fov_track, "fov"),
                what(c.focal_length.is_some(), &c.focal_length_track, "focal_length"),
            ));
        }
        // WP-B1: one exposure form per camera, static or animated.
        let ev_form = c.ev100.is_some() || c.ev100_track.is_some();
        if ev_form && c.uses_physical() {
            let ev = match &c.ev100_track {
                Some(t) => format!("track {t:?} (ev100)"),
                None => "static `ev100`".to_string(),
            };
            let phys = [
                ("aperture_f_stops", c.aperture_f_stops.is_some(), &c.aperture_track),
                ("shutter_speed_s", c.shutter_speed_s.is_some(), &c.shutter_track),
                ("sensitivity_iso", c.sensitivity_iso.is_some(), &c.iso_track),
            ]
            .iter()
            .find_map(|(k, st, t)| match t {
                Some(t) => Some(format!("track {t:?} ({k})")),
                None if *st => Some(format!("static `{k}`")),
                None => None,
            })
            .unwrap_or_default();
            return Err(format!(
                "{label}: {ev} and {phys} both set the exposure — use one exposure form: ev100, or the physical aperture_f_stops / shutter_speed_s / sensitivity_iso"
            ));
        }
        if sensor_explicit.get(i).copied().unwrap_or(false) && !lens_form {
            return Err(format!(
                "{label}: sensor_height only shapes the lens form (fov = 2 atan(sensor_height / (2 focal_length))) and this camera has no focal_length (static or animated) — add focal_length, or remove sensor_height"
            ));
        }
        if let Some(t) = timeline.position_track_for(c.key()).filter(|_| !timeline.cameras.is_empty()) {
            if c.position.is_some() {
                return Err(format!(
                    "{label}: static `position` is never used — camera_position track {:?} places this camera at every frame; remove one of them",
                    t.name
                ));
            }
        }
        if let Some(t) = timeline.look_at_track_for(c.key()).filter(|_| !timeline.cameras.is_empty()) {
            if c.look_at.is_some() {
                return Err(format!(
                    "{label}: static `look_at` is never used — camera_look_at track {:?} aims this camera at every frame; remove one of them",
                    t.name
                ));
            }
        }
        if timeline.cameras.is_empty() {
            // Legacy single camera: any camera track wins over the
            // static key at every frame it applies.
            if c.position.is_some() {
                if let Some(t) = timeline.tracks.iter().find(|t| t.kind == TrackKind::CameraPosition) {
                    return Err(format!(
                        "{label}: static `position` is never used — camera_position track {:?} places the camera; remove one of them",
                        t.name
                    ));
                }
            }
            if c.look_at.is_some() {
                if let Some(t) = timeline.tracks.iter().find(|t| t.kind == TrackKind::CameraLookAt) {
                    return Err(format!(
                        "{label}: static `look_at` is never used — camera_look_at track {:?} aims the camera; remove one of them",
                        t.name
                    ));
                }
            }
        }
    }
    // Depth of field and the lens form: Bevy derives DoF's focal
    // length from `[dof] sensor_height` and the fov. A lens camera
    // hands DoF its own sensor height instead (so DoF's focal length is
    // exactly the camera's focal_length), so a second, contradicting
    // sensor height in [dof] is refused.
    if ck.dof.enabled && cameras.iter().any(|c| c.uses_lens()) {
        if ck.dof_sensor_explicit {
            return Err(format!(
                "{source}: [dof] sensor_height is set, but a [[camera]] uses the lens form (focal_length), whose sensor_height already defines the sensor DoF uses — remove [dof] sensor_height (set [[camera]] sensor_height instead)"
            ));
        }
        if let Some(b) = params.iter().find(|b| b.prop == ParamProp::DofSensorHeight) {
            return Err(format!(
                "{source}: track {:?} animates dof.sensor_height, but a [[camera]] uses the lens form, whose sensor_height defines the sensor DoF uses — remove the track",
                b.track
            ));
        }
    }
    // Depth of field and the physical exposure form (WP-B1): Bevy's
    // `PhysicalCameraParameters` carries ONE aperture for both the
    // exposure and the depth of field (`DepthOfField::
    // from_physical_camera`). A camera in the physical form hands DoF
    // its aperture (per active camera, every frame), so a second,
    // contradicting aperture in [dof] is refused — the sensor_height
    // rule above, applied to the aperture.
    if ck.dof.enabled && cameras.iter().any(|c| c.uses_physical()) {
        if ck.dof_aperture_explicit {
            return Err(format!(
                "{source}: [dof] aperture_f_stops is set, but a [[camera]] uses the physical exposure form (aperture_f_stops / shutter_speed_s / sensitivity_iso), whose aperture already defines the aperture DoF uses — remove [dof] aperture_f_stops (set [[camera]] aperture_f_stops instead)"
            ));
        }
        if let Some(b) = params.iter().find(|b| b.prop == ParamProp::DofApertureFStops) {
            return Err(format!(
                "{source}: track {:?} animates dof.aperture_f_stops, but a [[camera]] uses the physical exposure form, whose aperture defines the aperture DoF uses — animate camera[.<name>].aperture_f_stops instead",
                b.track
            ));
        }
    }
    // Features that assume a perspective view.
    if let Some(c) = cameras.iter().find(|c| c.orthographic) {
        let label = match &c.name {
            Some(n) => format!("[[camera]] {n:?}"),
            None => "the [[camera]]".to_string(),
        };
        let refuse = |what: &str, why: &str| -> Result<(), String> {
            Err(format!(
                "{source}: {label} is orthographic, but {what}: {why} — use projection = \"perspective\", or remove {what}"
            ))
        };
        // Toon / flat handle orthographic since WP9: under Bevy's
        // `VIEW_PROJECTION_ORTHOGRAPHIC` view def their shaders take the
        // view direction from the camera's forward axis and pass
        // `is_orthographic = true` to the cluster lookup.
        if ck.dof.enabled {
            refuse("[dof]", "Bevy disables depth of field without a perspective projection (it would silently render sharp)")?;
        }
        if ck.ao.enabled {
            refuse("[ao]", "Bevy's SSAO reconstructs the view vector and sample radius for a perspective view")?;
        }
        if ck.ssr {
            refuse("[reflections] ssr", "Bevy's SSR raymarch assumes a perspective near plane")?;
        }
        if ck.decals > 0 {
            refuse("[[decal]]", "Bevy's forward decal shader computes its view vector for a perspective view")?;
        }
    }
    Ok(())
}

/// `[[camera]] ev100` (static and every animated frame): finite.
pub(super) fn camera_ev100_check(label: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() {
        return Err(format!("{label}: ev100 must be finite (exposure value at ISO 100; Bevy default 9.7), got {v}"));
    }
    Ok(v)
}

/// `[[camera]] aperture_f_stops` / `shutter_speed_s` /
/// `sensitivity_iso` (static and every animated frame): finite and
/// > 0 (Bevy takes log2 of N^2 * 100 / (t * S)).
pub(super) fn camera_physical_check(label: &str, key: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v <= 0.0 {
        return Err(format!(
            "{label}: {key} must be finite and > 0 (Bevy PhysicalCameraParameters: ev100 = log2(aperture_f_stops^2 * 100 / (shutter_speed_s * sensitivity_iso))), got {v}"
        ));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_camera::{active_camera, fov_from_focal_length, SceneCameras};

    const BASE: &str = r#"name = "camera-test"
style = "STYLE"
duration_frames = 24
width = 64
height = 36

[[light]]
name = "key"
kind = "point"
position = [2.0, 4.0, 2.0]
intensity = 800.0

[[entity]]
name = "cube"
shape = "cube"
size = [1.0, 1.0, 1.0]
position = [0.0, 0.5, 0.0]
color = [124, 144, 255]
"#;

    fn scene_in(style: &str, extra: &str) -> Result<ParsedScene, String> {
        parse_scene_text(&format!("{}\n{extra}", BASE.replace("STYLE", style)), "t")
    }
    fn scene(extra: &str) -> Result<ParsedScene, String> {
        scene_in("pbr", extra)
    }
    fn err(extra: &str, want: &[&str]) {
        let e = scene(extra).expect_err("expected a hard error");
        for w in want {
            assert!(e.contains(w), "missing {w:?} in: {e}");
        }
    }
    fn track(name: &str, kind: &str, target: &str, keys: &[(u32, &str)], extra: &str) -> String {
        let mut s = format!("[[track]]\nname = \"{name}\"\nkind = \"{kind}\"\ntarget = \"{target}\"\n{extra}");
        for (f, v) in keys {
            s.push_str(&format!("[[track.keyframes]]\nframe = {f}\nvalue = {v}\n"));
        }
        s
    }

    #[test]
    fn no_camera_table_means_no_camera_system() {
        let p = scene("").unwrap();
        assert!(p.cameras.is_empty());
        // The legacy fov forms keep working without a spec.
        let p = scene(&track("z", "param", "camera.fov", &[(0, "0.7"), (23, "0.5")], "")).unwrap();
        assert!(p.cameras.is_empty());
        // A camera-only knob adds an implicit default camera.
        let p = scene(&track("r", "param", "camera.roll", &[(0, "0.0"), (23, "15.0")], "")).unwrap();
        assert_eq!(p.cameras.len(), 1);
        assert_eq!(p.cameras[0].roll_track.as_deref(), Some("r"));
        assert!(!p.cameras[0].orthographic);
    }

    #[test]
    fn lens_form_gives_the_fov() {
        let p = scene("[[camera]]\nfocal_length = 50.0\n").unwrap();
        let c = &p.cameras[0];
        let fov = c.vertical_fov_at(&p.timeline, 0, None).unwrap();
        assert_eq!(fov, fov_from_focal_length(50.0, 24.0));
        assert!((fov.to_degrees() - 26.9915).abs() < 1e-3);
        let p = scene("[[camera]]\nfocal_length = 50.0\nsensor_height = 36.0\n").unwrap();
        let fov = p.cameras[0].vertical_fov_at(&p.timeline, 0, None).unwrap();
        assert!((fov - 2.0 * (36.0f32 / 100.0).atan()).abs() < 1e-6);
        // Animated focal length: the fov follows every frame.
        let p = scene(&format!(
            "[[camera]]\nsensor_height = 24.0\n{}",
            track("zoom", "param", "camera.focal_length", &[(0, "24.0"), (23, "70.0")], "")
        ))
        .unwrap();
        let c = &p.cameras[0];
        assert_eq!(c.vertical_fov_at(&p.timeline, 23, None), Some(fov_from_focal_length(70.0, 24.0)));
        // Default: Bevy's 45 degrees.
        let p = scene("[[camera]]\nnear = 0.5\n").unwrap();
        assert_eq!(p.cameras[0].vertical_fov_at(&p.timeline, 0, None), Some(std::f32::consts::FRAC_PI_4));
    }

    #[test]
    fn contradictions_are_hard_errors() {
        err("[[camera]]\nfov = 0.7\nfocal_length = 35.0\n", &["`fov` and `focal_length` both set the field of view"]);
        err("[[camera]]\nprojection = \"orthographic\"\northo_height = 5.0\nfov = 0.7\n", &["`fov` is a perspective lens knob"]);
        err("[[camera]]\nprojection = \"orthographic\"\northo_height = 5.0\nfocal_length = 35.0\n", &["`focal_length` is a perspective lens knob"]);
        err("[[camera]]\nprojection = \"orthographic\"\n", &["needs `ortho_height`"]);
        err("[[camera]]\northo_height = 5.0\n", &["ortho_height = 5 is an orthographic knob", "projection = \"orthographic\""]);
        err("[[camera]]\nsensor_height = 36.0\n", &["sensor_height only shapes the lens form"]);
        err("[[camera]]\nprojection = \"fisheye\"\n", &["unknown projection \"fisheye\"", "perspective, orthographic"]);
        err("[[camera]]\nfov = 90.0\n", &["outside (0, pi)", "degrees"]);
        err("[[camera]]\nnear = 0.0\n", &["near = 0 must be finite and > 0"]);
        err("[[camera]]\nnear = 5.0\nfar = 2.0\n", &["far (2) must be greater than near (5)"]);
        err("[[camera]]\nfocal_length = -3.0\n", &["focal_length must be finite and > 0"]);
        err("[[camera]]\nzoom = 2.0\n", &["unknown field `zoom`"]);
        // A track contradicting the static lens form.
        err(
            &format!("[[camera]]\nfocal_length = 35.0\n{}", track("f", "param", "camera.fov", &[(0, "0.7")], "")),
            &["track \"f\" (fov) and static `focal_length` both drive the field of view"],
        );
        err(
            &format!("[[camera]]\nfov = 0.7\n{}", track("f", "param", "camera.focal_length", &[(0, "35.0")], "")),
            &["static `fov` and track \"f\" (focal_length)"],
        );
        // Projection-specific tracks.
        err(
            &format!("[[camera]]\nprojection = \"orthographic\"\northo_height = 4.0\n{}", track("f", "param", "camera.fov", &[(0, "0.7")], "")),
            &["animates `fov`, but the camera is orthographic"],
        );
        err(
            &track("h", "param", "camera.ortho_height", &[(0, "4.0")], ""),
            &["animates `ortho_height`, but the camera is perspective"],
        );
        // Static pose shadowed by a track.
        err(
            &format!("[[camera]]\nposition = [0.0, 2.0, 5.0]\n{}", track("cam", "camera_position", "camera", &[(0, "[1.0, 2.0, 5.0]")], "")),
            &["static `position` is never used", "\"cam\""],
        );
    }

    #[test]
    fn orthographic_refuses_perspective_only_features() {
        let ortho = "[[camera]]\nprojection = \"orthographic\"\northo_height = 5.0\n";
        // WP9: toon / flat take an orthographic camera (their shaders
        // switch on Bevy's VIEW_PROJECTION_ORTHOGRAPHIC def).
        for style in ["toon", "flat", "wire"] {
            let p = scene_in(style, ortho).unwrap();
            assert!(p.cameras[0].orthographic, "{style}");
        }
        err(&format!("{ortho}[dof]\nfocal_distance = 3.0\n"), &["[dof]", "orthographic"]);
        err(&format!("{ortho}[ao]\n[aa]\nmsaa = 0\n"), &["[ao]", "orthographic"]);
        // The projection itself is fine in pbr.
        let p = scene(&format!("{ortho}position = [0.0, 3.0, 6.0]\n")).unwrap();
        assert!(p.cameras[0].orthographic);
        let proj = p.cameras[0].projection_at(&p.timeline, 0, None);
        match proj {
            bevy::camera::Projection::Orthographic(o) => {
                assert_eq!(o.near, 0.0);
                assert_eq!(o.far, 1000.0);
                assert!(matches!(o.scaling_mode, bevy::camera::ScalingMode::FixedVertical { viewport_height } if viewport_height == 5.0));
            }
            other => panic!("expected orthographic, got {other:?}"),
        }
    }

    #[test]
    fn dof_follows_the_lens() {
        err(
            "[[camera]]\nfocal_length = 50.0\n[dof]\nfocal_distance = 3.0\nsensor_height = 0.02\n",
            &["[dof] sensor_height is set, but a [[camera]] uses the lens form"],
        );
        let p = scene("[[camera]]\nfocal_length = 50.0\nsensor_height = 24.0\n[dof]\nfocal_distance = 3.0\n").unwrap();
        let sc = SceneCameras::build(p.cameras.clone(), &p.timeline, p.dof.sensor_height);
        assert!(sc.lens_dof);
        // DoF's own focal length (Bevy's formula on the sensor the
        // camera hands it) is the camera's focal length.
        let fov = p.cameras[0].vertical_fov_at(&p.timeline, 0, None).unwrap();
        let f = bevy::post_process::dof::calculate_focal_length(p.cameras[0].sensor_height / 1000.0, fov);
        assert!((f - 0.050).abs() < 1e-6, "{f}");
    }

    const MULTI: &str = "[[camera]]\nname = \"wide\"\nposition = [0.0, 3.0, 8.0]\n[[camera]]\nname = \"close\"\nfocal_length = 85.0\nposition = [1.0, 1.0, 3.0]\n[[camera]]\nname = \"top\"\nprojection = \"orthographic\"\northo_height = 6.0\nposition = [0.0, 9.0, 0.01]\n";

    #[test]
    fn cuts_select_named_cameras() {
        let p = scene(&format!("{MULTI}[[cut]]\nframe = 8\ncamera = \"close\"\n[[cut]]\nframe = 16\ncamera = \"top\"\n")).unwrap();
        let name_at = |f: u32| active_camera(&p.cameras, &p.timeline, f).name.clone().unwrap();
        assert_eq!(name_at(0), "wide");
        assert_eq!(name_at(7), "wide");
        assert_eq!(name_at(8), "close");
        assert_eq!(name_at(15), "close");
        assert_eq!(name_at(16), "top");
        assert_eq!(name_at(23), "top");
        // A cut at frame 0 replaces the first camera from the start.
        let p = scene(&format!("{MULTI}[[cut]]\nframe = 0\ncamera = \"close\"\n[[cut]]\nframe = 5\ncamera = \"top\"\n[[cut]]\nframe = 9\ncamera = \"wide\"\n")).unwrap();
        assert_eq!(active_camera(&p.cameras, &p.timeline, 0).key(), "close");
        assert_eq!(active_camera(&p.cameras, &p.timeline, 9).key(), "wide");
        // Tracks address their camera by name.
        let p = scene(&format!(
            "{}[[cut]]\nframe = 8\ncamera = \"close\"\n[[cut]]\nframe = 16\ncamera = \"top\"\n{}{}",
            MULTI.replace("position = [1.0, 1.0, 3.0]\n", ""),
            track("cp", "camera_position", "camera.close", &[(8, "[2.0, 1.0, 3.0]"), (15, "[3.0, 1.0, 2.0]")], ""),
            track("r", "param", "camera.top.roll", &[(16, "0.0"), (23, "45.0")], ""),
        ))
        .unwrap();
        let sc = SceneCameras::build(p.cameras.clone(), &p.timeline, 0.01866);
        let (i, t) = sc.transform_at(&p.timeline, 8, None);
        assert_eq!(sc.cameras[i].key(), "close");
        assert_eq!(t.translation, Vec3::new(2.0, 1.0, 3.0));
        assert_eq!(p.cameras[2].roll_track.as_deref(), Some("r"));
    }

    #[test]
    fn named_camera_errors() {
        err(&format!("{MULTI}[[cut]]\nframe = 8\ncamera = \"nope\"\n"), &["camera \"nope\" is not a [[camera]]", "wide, close, top"]);
        err(MULTI, &["[[camera]] \"close\" is never active"]);
        let cuts = "[[cut]]\nframe = 8\ncamera = \"close\"\n[[cut]]\nframe = 16\ncamera = \"top\"\n";
        err(
            &format!("{MULTI}{cuts}{}", track("cp", "camera_position", "camera.ghost", &[(0, "[0.0, 1.0, 5.0]")], "")),
            &["target \"camera.ghost\" is not a camera in this scene"],
        );
        // Old and new forms mixed: ambiguous.
        err(
            &format!("{MULTI}{cuts}{}", track("cp", "camera_position", "camera", &[(0, "[0.0, 1.0, 5.0]")], "")),
            &["this scene declares named cameras", "camera.<name>"],
        );
        err(
            &format!("{MULTI}{cuts}{}", track("z", "scalar", "camera", &[(0, "0.7")], "")),
            &["target \"camera\" is ambiguous"],
        );
        err(
            &format!("{MULTI}{cuts}{}", track("z", "param", "camera.roll", &[(0, "3.0")], "")),
            &["so a camera address names one: camera.<name>.roll"],
        );
        err(
            &format!("{MULTI}{cuts}{}", track("z", "param", "camera.ghost.roll", &[(0, "3.0")], "")),
            &["no [[camera]] named \"ghost\""],
        );
        err("[[camera]]\nname = \"a\"\n[[camera]]\nfov = 0.5\n", &["every [[camera]] needs a `name`"]);
        err("[[camera]]\nname = \"a\"\n[[camera]]\nname = \"a\"\n", &["duplicate camera name \"a\""]);
        err("[[camera]]\nname = \"a.b\"\n", &["no '.', '#' or whitespace"]);
        // A cut naming a camera_position track in the named form.
        err(
            &format!("{MULTI}{cuts}{}[[cut]]\nframe = 20\ncamera = \"cp\"\n", track("cp", "camera_position", "camera.close", &[(8, "[2.0, 1.0, 3.0]")], "")),
            &["camera \"cp\" is not a [[camera]]"],
        );
        // Named address without named cameras.
        err(&track("z", "param", "camera.wide.roll", &[(0, "3.0")], ""), &["this scene declares none"]);
    }

    #[test]
    fn legacy_cut_convention_unchanged_with_an_unnamed_camera() {
        let legacy = format!(
            "[[camera]]\nfocal_length = 35.0\n{}{}{}[[cut]]\nframe = 12\ncamera = \"b\"\n",
            track("a", "camera_position", "camera", &[(0, "[0.0, 2.0, 6.0]")], ""),
            track("b", "camera_position", "camera", &[(12, "[4.0, 2.0, 6.0]")], ""),
            track("b_target", "camera_look_at", "camera", &[(12, "[0.0, 0.5, 0.0]")], ""),
        );
        let p = scene(&legacy).unwrap();
        assert!(p.timeline.cameras.is_empty());
        let sc = SceneCameras::build(p.cameras.clone(), &p.timeline, 0.01866);
        assert_eq!(sc.transform_at(&p.timeline, 0, None).1.translation, Vec3::new(0.0, 2.0, 6.0));
        let t = sc.transform_at(&p.timeline, 12, None).1;
        assert_eq!(t.translation, Vec3::new(4.0, 2.0, 6.0));
        let want = Transform::from_xyz(4.0, 2.0, 6.0).looking_at(Vec3::new(0.0, 0.5, 0.0), Vec3::Y);
        assert_eq!(t.rotation, want.rotation);
    }

    #[test]
    fn roll_turns_about_the_view_axis() {
        let p = scene("[[camera]]\nposition = [0.0, 1.0, 5.0]\nlook_at = [0.0, 1.0, 0.0]\nroll = 90.0\n").unwrap();
        let sc = SceneCameras::build(p.cameras.clone(), &p.timeline, 0.01866);
        let t = sc.transform_at(&p.timeline, 0, None).1;
        // Forward is unchanged; the camera's up turns to world -X.
        assert!((t.forward().as_vec3() - Vec3::NEG_Z).length() < 1e-6);
        assert!((t.up().as_vec3() - Vec3::NEG_X).length() < 1e-6, "{:?}", t.up());
    }

    #[test]
    fn noise_is_seeded_pure_and_range_independent() {
        let noisy = |seed: u64| {
            scene(&track(
                "n",
                "param",
                "light.key.intensity",
                &[(0, "800.0")],
                &format!("noise_amplitude = 300.0\nnoise_frequency = 2.0\nnoise_seed = {seed}\nnoise_octaves = 3\n"),
            ))
            .unwrap()
        };
        let a = noisy(5);
        let t = a.timeline.track("n").unwrap();
        let vals: Vec<TrackValue> = (0..24).map(|f| t.sample(f)).collect();
        // Same seed, same values (a fresh parse, any visiting order).
        let b = noisy(5);
        let tb = b.timeline.track("n").unwrap();
        for f in (0..24).rev() {
            assert_eq!(tb.sample(f), vals[f as usize]);
        }
        // The value at frame N does not depend on what else was
        // sampled (a shard starting at 17 sees frame 17's value).
        let fresh = noisy(5);
        assert_eq!(fresh.timeline.track("n").unwrap().sample(17), vals[17]);
        // Different seed, different values; bounded by the amplitude;
        // actually moving (single keyframe = constant + noise).
        let c = noisy(6);
        let tc = c.timeline.track("n").unwrap();
        assert!((0..24).any(|f| tc.sample(f) != vals[f as usize]));
        let xs: Vec<f32> = vals.iter().map(|v| match v { TrackValue::Scalar(x) => *x, _ => f32::NAN }).collect();
        assert!(xs.iter().all(|x| (x - 800.0).abs() <= 300.0 + 1e-3), "{xs:?}");
        assert!(xs.iter().any(|x| (x - xs[0]).abs() > 1.0), "{xs:?}");
        // Amplitude 0 (or absent) = exactly the keyed value.
        let z = scene(&track("n", "param", "light.key.intensity", &[(0, "800.0")], "noise_amplitude = 0.0\nnoise_frequency = 3.0\n")).unwrap();
        assert!(z.timeline.track("n").unwrap().noise.is_none());
        // The noise layer follows the scene fps: at 48 fps frame 2N
        // is the same instant as frame N at 24 fps.
        // (`fps` must precede the tables.)
        let text48 = format!(
            "fps = 48\n{}\n{}",
            BASE.replace("STYLE", "pbr").replace("duration_frames = 24", "duration_frames = 48"),
            track("n", "param", "light.key.intensity", &[(0, "800.0")], "noise_amplitude = 300.0\nnoise_frequency = 2.0\nnoise_seed = 5\nnoise_octaves = 3\n")
        );
        let p48 = parse_scene_text(&text48, "t").unwrap();
        let t48 = p48.timeline.track("n").unwrap();
        for f in 0..24 {
            assert_eq!(t48.sample(2 * f), vals[f as usize], "frame {f}");
        }
    }

    #[test]
    fn noise_works_on_every_value_kind_and_refuses_the_rest() {
        // Camera (single keyframe), translation, scalar, param vector.
        let s = format!(
            "{}{}{}",
            track("cam", "camera_position", "camera", &[(0, "[0.0, 2.0, 6.0]")], "noise_amplitude = [0.2, 0.1, 0.0]\n"),
            track("mv", "translation", "cube", &[(0, "[0.0, 0.5, 0.0]"), (23, "[1.0, 0.5, 0.0]")], "noise_amplitude = 0.1\nnoise_seed = 2\n"),
            track("kl", "scalar", "key_light", &[(0, "800.0")], "noise_amplitude = 50.0\n"),
        );
        let p = scene(&s).unwrap();
        let cam = p.timeline.track("cam").unwrap();
        let v = (0..24).map(|f| cam.sample_vec3(f).unwrap()).collect::<Vec<_>>();
        assert!(v.iter().all(|x| x.z == 6.0), "a zero-amplitude component is exact");
        assert!(v.iter().any(|x| x.x != v[0].x));
        // Refusals.
        err(&track("v", "param", "entity.cube.visible", &[(0, "true")], "noise_amplitude = 1.0\n"), &["noise_amplitude on a bool address"]);
        err(&track("c", "param", "entity.cube.color", &[(0, "[200, 100, 50]")], "noise_amplitude = 10.0\n"), &["noise_amplitude on a [r, g, b]"]);
        err(&track("kl", "scalar", "key_light", &[(0, "800.0")], "noise_amplitude = [1.0, 2.0, 3.0]\n"), &["is per component, but this track holds a single number"]);
        err(&track("i", "param", "light.key.intensity", &[(0, "800.0")], "noise_amplitude = [1.0, 2.0, 3.0]\n"), &["is per component, but light.<name>.intensity is a single number"]);
        err(&track("kl", "scalar", "key_light", &[(0, "800.0")], "noise_frequency = 2.0\n"), &["`noise_frequency` is set but `noise_amplitude` is not"]);
        err(&track("kl", "scalar", "key_light", &[(0, "800.0")], "noise_amplitude = 1.0\nnoise_octaves = 9\n"), &["noise_octaves must be 1..=8"]);
        err(&track("kl", "scalar", "key_light", &[(0, "800.0")], "noise_amplitude = -1.0\n"), &["must be finite and >= 0"]);
        err(&track("kl", "scalar", "key_light", &[(0, "800.0")], "noise_amplitude = 1.0\nnoise_frequency = 0.0\n"), &["noise_frequency must be finite, > 0"]);
        // Noise that would push a value out of its valid range is caught
        // at every frame, like an overshooting easing.
        err(&track("f", "param", "camera.fov", &[(0, "0.2")], "noise_amplitude = 0.5\nnoise_frequency = 4.0\n"), &["outside (0, pi)"]);
        err(&track("f", "scalar", "camera", &[(0, "0.2")], "noise_amplitude = 0.5\nnoise_frequency = 4.0\n"), &["keyed value plus noise"]);
    }
}
