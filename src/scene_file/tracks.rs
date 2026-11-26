use super::*;
use bevy_curve::{EaseFunction, JumpAt};

#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct TrackDto {
    #[serde(default)]
    pub(super) name: Option<String>,
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_TRACK_KINDS))))]
    pub(super) kind: String,
    pub(super) target: String,
    pub(super) keyframes: Vec<KeyframeDto>,
    /// Track-level interpolation for [x, y, z]-valued tracks: "linear"
    /// (default, per-component lerp) or "catmull_rom" (Bevy's uniform
    /// Catmull-Rom spline through every key; per-key easing still
    /// shapes each segment's time parameter).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_INTERPOLATIONS))))]
    pub(super) interpolation: Option<String>,
    /// Seeded procedural noise ADDED to the keyframed value at every
    /// frame: the peak offset, in the track's own value units (a
    /// number, or [x, y, z] per component on an [x, y, z] track; a
    /// number on an [x, y, z] track applies to every component).
    /// Finite and >= 0; absent or 0 = no noise (bit-identical). Works
    /// on a single-keyframe track (a constant plus noise). Not on bool
    /// or colour values.
    #[serde(default)]
    pub(super) noise_amplitude: Option<NoiseAmplitudeDto>,
    /// Noise rate in Hz (lattice cells per second at the scene `fps`),
    /// finite, > 0 and <= 1000. Default 1. Needs noise_amplitude.
    #[serde(default)]
    pub(super) noise_frequency: Option<FlexF32>,
    /// Noise seed (integer). Default 0. Same seed, same noise; each
    /// component of an [x, y, z] track gets its own stream. Needs
    /// noise_amplitude.
    #[serde(default)]
    pub(super) noise_seed: Option<u64>,
    /// fBm octaves, 1..=8 (each doubles the rate and halves the
    /// amplitude). Default 1. Needs noise_amplitude.
    #[serde(default)]
    pub(super) noise_octaves: Option<u32>,
}

/// `noise_amplitude`: one number, or one per component.
#[derive(Deserialize, Clone, Copy, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(untagged)]
pub(super) enum NoiseAmplitudeDto {
    Uniform(FlexF32),
    PerComponent([FlexF32; 3]),
}

/// Resolve a track's noise keys. `None` when there is no noise
/// (amplitude absent or all zero). `vector` = the track holds
/// [x, y, z] values (a param track's type is only known later; it is
/// passed as `None` and checked in `params`). Hard errors: the rate /
/// seed / octave keys without an amplitude (they would do nothing),
/// out-of-range values, and a per-component amplitude on a number
/// track.
pub(super) fn resolve_track_noise(
    t: &TrackDto,
    vector: Option<bool>,
    fps: Fps,
    context: &str,
) -> Result<Option<crate::timeline::TrackNoise>, String> {
    let Some(amp) = t.noise_amplitude else {
        for (key, set) in [
            ("noise_frequency", t.noise_frequency.is_some()),
            ("noise_seed", t.noise_seed.is_some()),
            ("noise_octaves", t.noise_octaves.is_some()),
        ] {
            if set {
                return Err(format!(
                    "{context}: `{key}` is set but `noise_amplitude` is not, so there is no noise to shape — add noise_amplitude (the peak offset, in the track's value units) or remove {key}"
                ));
            }
        }
        return Ok(None);
    };
    let amplitude = match amp {
        NoiseAmplitudeDto::Uniform(a) => [a.0; 3],
        NoiseAmplitudeDto::PerComponent(a) => {
            if vector == Some(false) {
                return Err(format!(
                    "{context}: noise_amplitude {:?} is per component, but this track holds a single number — give one number",
                    [a[0].0, a[1].0, a[2].0]
                ));
            }
            [a[0].0, a[1].0, a[2].0]
        }
    };
    if amplitude.iter().any(|a| !a.is_finite() || *a < 0.0) {
        return Err(format!(
            "{context}: noise_amplitude {amplitude:?} must be finite and >= 0 (it is the peak offset; the sign of the noise varies by itself)"
        ));
    }
    let frequency = t.noise_frequency.map(|f| f.0).unwrap_or(1.0);
    if !frequency.is_finite() || frequency <= 0.0 || frequency > 1000.0 {
        return Err(format!(
            "{context}: noise_frequency must be finite, > 0 and <= 1000 Hz, got {frequency}"
        ));
    }
    let octaves = t.noise_octaves.unwrap_or(1);
    if !(1..=8).contains(&octaves) {
        return Err(format!("{context}: noise_octaves must be 1..=8, got {octaves}"));
    }
    if amplitude.iter().all(|a| *a == 0.0) {
        return Ok(None);
    }
    Ok(Some(crate::timeline::TrackNoise {
        amplitude,
        frequency,
        seed: t.noise_seed.unwrap_or(0),
        octaves,
        fps_num: fps.num,
        fps_den: fps.den,
        per_component: matches!(amp, NoiseAmplitudeDto::PerComponent(_)),
    }))
}

#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct KeyframeDto {
    pub(super) frame: u32,
    pub(super) value: ValueDto,
    #[serde(default = "default_easing")]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(with = "EasingSchema", extend("default" = "linear")))]
    pub(super) easing: EasingDto,
}

/// A keyframe `easing`: a name (`"linear"`, `"cubic_in_out"`, ...) or
/// a one-key table for the parameterised curves
/// (`{ cubic_bezier = [x1, y1, x2, y2] }`, `{ steps = 4, jump = "end" }`,
/// `{ elastic = 6.0 }`). Kept as the raw TOML value and resolved by
/// [`resolve_easing`], so a bad table gets a message naming the valid
/// forms instead of serde's "did not match any variant".
#[derive(Deserialize, Clone, Debug)]
#[serde(transparent)]
pub(super) struct EasingDto(pub(super) toml::Value);

/// Segment easing, read from the starting keyframe: a name, or a
/// table with exactly one of `cubic_bezier`, `steps` or `elastic`.
#[cfg(not(target_arch = "wasm32"))]
#[derive(schemars::JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
pub(super) enum EasingSchema {
    #[schemars(extend("enum" = crate::scene_file::schema_enum(VALID_EASINGS)))]
    Name(String),
    Curve(EasingCurveSchema),
}

/// Schema-only: the table form of an easing. Give exactly one of
/// `cubic_bezier`, `steps` (with optional `jump`) or `elastic`.
#[cfg(not(target_arch = "wasm32"))]
#[derive(schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[allow(dead_code)]
pub(super) struct EasingCurveSchema {
    /// CSS cubic-bezier control points [x1, y1, x2, y2]; x1 and x2 in [0, 1].
    cubic_bezier: Option<[f32; 4]>,
    /// Bevy `EaseFunction::Steps`: number of steps (>= 1).
    steps: Option<u32>,
    /// With `steps`: where the jumps happen (default "end").
    #[schemars(extend("enum" = crate::scene_file::schema_enum(VALID_JUMPS)))]
    jump: Option<String>,
    /// Bevy `EaseFunction::Elastic(omega)`: oscillation frequency, finite and > 0.
    elastic: Option<f32>,
}

/// A keyframe value: a `[x, y, z]` array for Vec3 kinds, a single number
/// for `scalar`. Untagged so either TOML shape deserializes. Numbers may
/// be integers or floats (see [`FlexF32`]).
#[derive(Deserialize, Clone, Copy, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(untagged)]
pub(super) enum ValueDto {
    Vec3([FlexF32; 3]),
    Scalar(FlexF32),
    /// `param` tracks on bool addresses (`visible`) only.
    Bool(bool),
}

#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct CutDto {
    pub(super) frame: u32,
    pub(super) camera: String,
}

pub(super) const VALID_TRACK_KINDS: &str =
    "translation, rotation_euler, scalar, camera_position, camera_look_at, param";

/// Every named easing, in `timeline::NAMED_EASINGS` order (a unit test
/// keeps the two in sync).
pub(super) const VALID_EASINGS: &str = "linear, smoothstep, step, quadratic_in, quadratic_out, quadratic_in_out, cubic_in, cubic_out, cubic_in_out, quartic_in, quartic_out, quartic_in_out, quintic_in, quintic_out, quintic_in_out, smooth_step_in, smooth_step_out, smoother_step_in, smoother_step_out, smoother_step, sine_in, sine_out, sine_in_out, circular_in, circular_out, circular_in_out, exponential_in, exponential_out, exponential_in_out, elastic_in, elastic_out, elastic_in_out, back_in, back_out, back_in_out, bounce_in, bounce_out, bounce_in_out";

/// The table forms of `easing`, for error messages.
pub(super) const VALID_EASING_TABLES: &str =
    "{ cubic_bezier = [x1, y1, x2, y2] }, { steps = N, jump = \"start\" | \"end\" | \"none\" | \"both\" }, { elastic = omega }";

/// `jump` spellings for `{ steps = N, jump = ... }` (`timeline::NAMED_JUMPS`).
pub(super) const VALID_JUMPS: &str = "start, end, none, both";

/// Track-level `interpolation` values.
pub(super) const VALID_INTERPOLATIONS: &str = "linear, catmull_rom";

/// Resolve a keyframe `easing` (a name or a one-key table) into the
/// timeline's [`Easing`]. `context` names the track and keyframe.
pub(super) fn resolve_easing(dto: &EasingDto, context: &str) -> Result<Easing, String> {
    match &dto.0 {
        toml::Value::String(name) => crate::timeline::NAMED_EASINGS
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, e)| *e)
            .ok_or_else(|| {
                format!(
                    "{context}: unknown easing {name:?}; valid easings: {VALID_EASINGS}; or a table: {VALID_EASING_TABLES}"
                )
            }),
        toml::Value::Table(t) => {
            let allowed = ["cubic_bezier", "steps", "jump", "elastic"];
            if let Some(k) = t.keys().find(|k| !allowed.contains(&k.as_str())) {
                return Err(format!(
                    "{context}: easing table has unknown key {k:?}; valid tables: {VALID_EASING_TABLES}"
                ));
            }
            let curves: Vec<&str> = ["cubic_bezier", "steps", "elastic"]
                .into_iter()
                .filter(|k| t.contains_key(*k))
                .collect();
            if curves.len() != 1 {
                return Err(format!(
                    "{context}: an easing table needs exactly one of cubic_bezier, steps, elastic (got {}); valid tables: {VALID_EASING_TABLES}",
                    if curves.is_empty() { "none".to_string() } else { curves.join(", ") }
                ));
            }
            if t.contains_key("jump") && curves[0] != "steps" {
                return Err(format!(
                    "{context}: easing key `jump` only goes with `steps`; valid tables: {VALID_EASING_TABLES}"
                ));
            }
            let num = |v: &toml::Value| -> Option<f32> {
                match v {
                    toml::Value::Float(f) => Some(*f as f32),
                    toml::Value::Integer(i) => Some(*i as f32),
                    _ => None,
                }
            };
            match curves[0] {
                "cubic_bezier" => {
                    let arr = t["cubic_bezier"].as_array();
                    let p: Option<Vec<f32>> = arr.map(|a| a.iter().map(num).collect::<Option<Vec<f32>>>()).flatten();
                    let p = match p {
                        Some(p) if p.len() == 4 && p.iter().all(|v| v.is_finite()) => p,
                        _ => {
                            return Err(format!(
                                "{context}: easing cubic_bezier must be 4 finite numbers [x1, y1, x2, y2], got {}",
                                t["cubic_bezier"]
                            ));
                        }
                    };
                    if !(0.0..=1.0).contains(&p[0]) || !(0.0..=1.0).contains(&p[2]) {
                        return Err(format!(
                            "{context}: easing cubic_bezier x1 and x2 must be in [0, 1] (time cannot run backwards, as in CSS cubic-bezier), got [{}, {}, {}, {}]",
                            p[0], p[1], p[2], p[3]
                        ));
                    }
                    Ok(Easing::CubicBezier([p[0], p[1], p[2], p[3]]))
                }
                "steps" => {
                    let n = match &t["steps"] {
                        toml::Value::Integer(i) if *i >= 1 => *i as usize,
                        other => {
                            return Err(format!(
                                "{context}: easing steps must be an integer >= 1, got {other}"
                            ));
                        }
                    };
                    let jump = match t.get("jump") {
                        None => JumpAt::End,
                        Some(toml::Value::String(j)) => match crate::timeline::NAMED_JUMPS
                            .iter()
                            .find(|(name, _)| name == j)
                        {
                            Some((_, ja)) => *ja,
                            None => {
                                return Err(format!(
                                    "{context}: easing jump {j:?} is unknown; valid jumps: {VALID_JUMPS}"
                                ));
                            }
                        },
                        Some(other) => {
                            return Err(format!(
                                "{context}: easing jump must be a string ({VALID_JUMPS}), got {other}"
                            ));
                        }
                    };
                    Ok(Easing::Ease(EaseFunction::Steps(n, jump)))
                }
                _ => {
                    let omega = num(&t["elastic"]).filter(|w| w.is_finite() && *w > 0.0);
                    match omega {
                        Some(w) => Ok(Easing::Ease(EaseFunction::Elastic(w))),
                        None => Err(format!(
                            "{context}: easing elastic (omega) must be a finite number > 0, got {}",
                            t["elastic"]
                        )),
                    }
                }
            }
        }
        other => Err(format!(
            "{context}: easing must be a name ({VALID_EASINGS}) or a table ({VALID_EASING_TABLES}), got {other}"
        )),
    }
}

/// Reject tracks that can never take effect (loop 8). Every case here
/// used to validate rc=0 and change zero pixels — the worst failure mode
/// for an agent user, who cannot tell a dead track from a working one
/// by looking at the exit code. Rules, each naming the track and the fix:
/// * a `camera_position` track must be reachable: the first one (the
///   default active camera, unless a cut at frame 0 switches away) or
///   one a `[[cut]]` names — otherwise no frame ever applies it;
/// * a `camera_look_at` track must pair with a reachable camera track
///   (`"<camera>_target"`) or be the only look-at track in the timeline
///   (then it aims the active camera, whatever its name is);
/// * at most one `scalar` track per target — two tracks driving the same
///   property would fight, and the loser would be a silent no-op;
/// * a `scalar` track targeting `"key_light"` needs at least one light
///   in the scene (`lights` already includes the environment preset's
///   synthetic sun, so a preset-only scene still has a light to drive);
/// * a `scalar` track targeting `"camera"` is the fov in RADIANS (the
///   Bevy `PerspectiveProjection.fov` unit, passed through unchanged;
///   the default camera fov is 45 degrees = 0.78539816 rad): every
///   keyframe value must be finite and in (0, pi) — 0 or pi is a
///   degenerate projection, outside that range Bevy would build a
///   meaningless projection matrix. (A value like 90 almost certainly
///   means degrees — it is rejected here, loudly, instead of rendering
///   nonsense.)
/// * a `translation` / `rotation_euler` track must be the only track of
///   its kind on its target — two translation tracks on one entity
///   would fight, and the loser would be a silent no-op (same class as
///   the duplicate-scalar rule above). Camera tracks are exempt: several
///   `camera_position` tracks sharing target `"camera"` are the cut
///   mechanism, distinguished by name, not by target.
/// `translation` / `rotation_euler` targets must name an entity in the
/// scene (checked while converting).
pub(super) fn validate_tracks_effective(
    timeline: &Timeline,
    lights: &[SceneLight],
    source: &str,
) -> Result<(), String> {
    let camera_tracks: Vec<&str> = timeline
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::CameraPosition)
        .map(|t| t.name.as_str())
        .collect();
    let reachable = timeline.reachable_camera_track_names();
    // Named cameras: every camera must be active at some frame, and
    // each has at most one position and one look-at track (the
    // legacy pairing rules below do not apply — tracks name their
    // camera by target).
    if !timeline.cameras.is_empty() {
        for cam in &timeline.cameras {
            if !reachable.contains(&cam.as_str()) {
                return Err(format!(
                    "{source}: [[camera]] {cam:?} is never active: it is not the first [[camera]] (or a [[cut]] at frame 0 already switches away from it) and no [[cut]] selects it — add a [[cut]] with camera = {cam:?}, or remove the camera; cameras: {}",
                    timeline.cameras.join(", ")
                ));
            }
        }
        for kind in [TrackKind::CameraPosition, TrackKind::CameraLookAt] {
            let mut seen: Vec<(&str, &str)> = Vec::new();
            for t in timeline.tracks.iter().filter(|t| t.kind == kind) {
                if let Some((_, other)) = seen.iter().find(|(tg, _)| *tg == t.target.as_str()) {
                    return Err(format!(
                        "{source}: track {:?} ({kind:?}) also drives {:?}, which track {other:?} already drives — at most one {kind:?} track per camera (two tracks would fight, and the loser would silently do nothing); remove or merge one of them",
                        t.name, t.target
                    ));
                }
                seen.push((t.target.as_str(), t.name.as_str()));
            }
        }
    }
    for track in &timeline.tracks {
        if !timeline.cameras.is_empty() {
            break;
        }
        if track.kind == TrackKind::CameraPosition && !reachable.contains(&track.name.as_str()) {
            return Err(format!(
                "{source}: camera_position track {:?} never drives the camera: it is not the first camera track (or a [[cut]] at frame 0 already switches away from it) and no [[cut]] names it (add a [[cut]] naming it, or remove the track); camera tracks: {}",
                track.name,
                if camera_tracks.is_empty() {
                    "(none)".to_string()
                } else {
                    camera_tracks.join(", ")
                }
            ));
        }
    }
    let look_ats: Vec<&Track> = timeline
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::CameraLookAt)
        .collect();
    for track in &look_ats {
        let paired = track
            .name
            .strip_suffix("_target")
            .map(|base| reachable.contains(&base))
            .unwrap_or(false);
        if !paired && look_ats.len() != 1 && timeline.cameras.is_empty() {
            return Err(format!(
                "{source}: camera_look_at track {:?} never aims the camera: no reachable camera_position track is named {:?} (a look-at pairs with its camera as \"<camera>_target\"), and it is not the only look-at track in the scene — rename it to \"<camera>_target\" for a camera track in this scene, or remove it; camera tracks: {}",
                track.name,
                track.name.strip_suffix("_target").unwrap_or(&track.name),
                if camera_tracks.is_empty() {
                    "(none)".to_string()
                } else {
                    camera_tracks.join(", ")
                }
            ));
        }
    }
    let mut scalar_targets: Vec<&str> = Vec::new();
    for track in &timeline.tracks {
        if track.kind != TrackKind::Scalar {
            continue;
        }
        if scalar_targets.contains(&track.target.as_str()) {
            return Err(format!(
                "{source}: scalar track {:?} also targets {:?}, which scalar track {:?} already drives — at most one scalar track per target (two tracks driving one property would fight, and the loser would silently do nothing); remove or merge one of them",
                track.name,
                track.target,
                timeline
                    .tracks
                    .iter()
                    .find(|t| t.kind == TrackKind::Scalar && t.target == track.target)
                    .map(|t| t.name.as_str())
                    .unwrap_or("?")
            ));
        }
        scalar_targets.push(track.target.as_str());
        if track.target == "key_light" && lights.is_empty() {
            return Err(format!(
                "{source}: scalar track {:?} targets \"key_light\" but this scene has no [[light]] and no [environment] preset (so there is no light to drive) — add a light, or remove the track",
                track.name
            ));
        }
        if track.target == "camera" {
            for keyframe in &track.keyframes {
                let v = match keyframe.value {
                    TrackValue::Scalar(v) => v,
                    _ => continue,
                };
                camera_fov_check(
                    &format!(
                        "{source}: scalar track {:?} (camera fov, in radians) keyframe at frame {}",
                        track.name, keyframe.frame
                    ),
                    v,
                )?;
            }
            // With a noise layer the value moves between keys too:
            // every rendered frame must stay a valid fov.
            if track.noise.is_some() {
                for f in 0..timeline.duration_frames {
                    if let TrackValue::Scalar(v) = track.sample(f) {
                        camera_fov_check(
                            &format!(
                                "{source}: scalar track {:?} (camera fov, in radians) at frame {f} (keyed value plus noise)",
                                track.name
                            ),
                            v,
                        )?;
                    }
                }
            }
        }
    }
    // One translation / rotation_euler track per (kind, target): two
    // tracks writing the same property of one entity would fight, and
    // the loser would silently do nothing.
    let mut driven: Vec<(TrackKind, &str)> = Vec::new();
    for track in &timeline.tracks {
        if !matches!(
            track.kind,
            TrackKind::Translation | TrackKind::RotationEuler
        ) {
            continue;
        }
        if driven.contains(&(track.kind, track.target.as_str())) {
            return Err(format!(
                "{source}: track {:?} (kind {:?}) also drives {:?}, which track {:?} already drives — at most one {:?} track per target (two tracks writing one property would fight, and the loser would silently do nothing); remove or merge one of them",
                track.name,
                track.kind,
                track.target,
                timeline
                    .tracks
                    .iter()
                    .find(|t| t.kind == track.kind && t.target == track.target)
                    .map(|t| t.name.as_str())
                    .unwrap_or("?"),
                track.kind
            ));
        }
        driven.push((track.kind, track.target.as_str()));
    }
    Ok(())
}

/// Camera fov in radians: finite and in (0, pi). `context` is the
/// message prefix naming the track and frame. Shared by the legacy
/// `scalar` / `"camera"` track and by `param` tracks on `camera.fov`.
pub(super) fn camera_fov_check(context: &str, v: f32) -> Result<f32, String> {
    if !v.is_finite() || v <= 0.0 || v >= PI {
        return Err(format!(
            "{context}: value {v} is outside (0, pi) — 0 or pi is a degenerate projection; use a fov between 0 and pi radians (the default camera fov is 45 degrees = 0.78539816 rad; a value like 90 almost certainly means degrees — divide by 57.29578)"
        ));
    }
    Ok(v)
}
