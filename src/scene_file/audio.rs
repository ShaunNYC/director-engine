use super::*;

/// The `[audio]` table (loop 12, Team 4): named clips + tick triggers
/// + listener/global-volume knobs. Every field is optional except the
/// clip/trigger rows themselves; each defaults independently (see
/// [`crate::audio::AudioSettings`]). Unknown keys are a hard error
/// (`deny_unknown_fields`, like `[gi]` / `[ao]` — a silently ignored
/// knob would be a silently unplayed sound). The table is inert in the
/// headless render except for the trigger log: it changes no pixels
/// (verified by the no-audio twin in `check_audio`).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct AudioDto {
    /// Global volume, linear 0..=1. Default
    /// [`crate::audio::DEFAULT_GLOBAL_VOLUME`] (1.0). Windowed
    /// playback only — the headless log records per-trigger volumes.
    #[serde(default)]
    global_volume: Option<FlexF32>,
    /// `SpatialListener` ear gap in metres. Default
    /// [`crate::audio::DEFAULT_LISTENER_GAP`] (4.0, Bevy's own).
    #[serde(default)]
    listener_gap: Option<FlexF32>,
    /// Named clips (`[[audio.clip]]`). At least one is required when
    /// the table is present (see `resolve_audio`).
    #[serde(default)]
    clip: Vec<AudioClipDto>,
    /// Triggers (`[[audio.trigger]]`). Each names a clip and a tick.
    #[serde(default)]
    trigger: Vec<AudioTriggerDto>,
}

/// One `[[audio.clip]]` row (loop 12): a named sound file. `name`
/// and `file` are required; `mode` defaults to `"once"`, `volume`
/// to 1.0. The file must end in `.wav` or `.ogg` (only those two
/// decoders are enabled) and must exist under `assets/` — both are
/// parse-time hard errors (the glTF `.glb` precedent). There is no
/// clip-level `spatial` flag on purpose: spatialness lives on the
/// trigger (`at` / `entity`), so one clip can fire spatially once
/// and plainly another time.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct AudioClipDto {
    name: String,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_AUDIO_MODES))))]
    mode: Option<String>,
    #[serde(default)]
    volume: Option<FlexF32>,
}

/// One `[[audio.trigger]]` row (loop 12): fire `clip` at exactly
/// `tick`. `clip` and `tick` are required; `tick` must be <
/// duration_frames. `volume` overrides the clip volume (effective
/// volume = clip × override). `pan` is a declared stereo pan
/// (-1..=1); `at` is a fixed world position, `entity` follows a
/// named `[[entity]]` / model — `at` + `entity` together is a hard
/// error, and `pan` + a spatial source together is a hard error (the
/// pan would be ambiguous: declared vs geometry-computed).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct AudioTriggerDto {
    clip: String,
    tick: u32,
    #[serde(default)]
    volume: Option<FlexF32>,
    #[serde(default)]
    pan: Option<FlexF32>,
    #[serde(default)]
    at: Option<[FlexF32; 3]>,
    #[serde(default)]
    entity: Option<String>,
}

/// Valid playback modes for `[[audio.clip]] mode`.
pub(super) const VALID_AUDIO_MODES: &str = "once, loop";

/// Resolve the `[audio]` table (loop 12, Team 4) to the
/// [`crate::audio::AudioSettings`] the trigger log and the windowed
/// playback plugin read. `None` = no table (no clips, no triggers,
/// no log). Every failure mode is a hard error naming the problem
/// (the loop-8 lesson — a silently ignored sound is a silently
/// wrong scene): unknown trigger clip, tick outside the duration,
/// unknown mode, non-wav/ogg file, missing file under `assets/`,
/// out-of-range volume/pan, `at` + `entity` together, `pan` + a
/// spatial source together, unknown trigger entity, and a clip no
/// trigger ever fires (dead authoring).
/// On the web build any `[audio.clip]` file fails here, before any
/// filesystem probe, with `wasm_no_audio_clip_error`. On native the
/// clip must exist under the asset root at parse time (glTF
/// precedent — clips are never downloaded at render time).
#[cfg(target_arch = "wasm32")]
fn check_audio_clip_file(source: &str, name: &str, file: &str) -> Result<(), String> {
    Err(wasm_no_audio_clip_error(source, name, file))
}

#[cfg(not(target_arch = "wasm32"))]
fn check_audio_clip_file(source: &str, name: &str, file: &str) -> Result<(), String> {
    // glTF precedent: the clip must exist under the asset root
    // at parse time — clips are never downloaded at render time.
    let full = crate::gltf_spike::asset_root().join("assets").join(file);
    if !full.is_file() {
        return Err(format!(
            "{source}: [audio.clip] {name:?}: file {file:?} not found under the asset root ({}); copy the clip into assets/ first — clips are never downloaded at render time",
            full.display()
        ));
    }
    Ok(())
}

/// The error an `[audio.clip]` file returns on the web build. Same
/// testability pattern as M1 (W10).
#[cfg(any(target_arch = "wasm32", test))]
pub(super) fn wasm_no_audio_clip_error(source: &str, name: &str, file: &str) -> String {
    format!(
        "{source}: [audio.clip] {name:?}: file {file:?} cannot be checked on the web build (no filesystem in a browser); audio is not supported in the browser preview — remove the [audio] table, or render this scene natively"
    )
}

pub(super) fn resolve_audio(
    dto: Option<AudioDto>,
    source: &str,
    duration_frames: u32,
    entities: &[SceneEntity],
    models: &[GltfModelEntity],
) -> Result<Option<crate::audio::AudioSettings>, String> {
    use crate::audio::{AudioClip, AudioSettings, AudioTrigger, ClipMode, TriggerSource};
    let Some(dto) = dto else {
        return Ok(None);
    };
    let global_volume = dto
        .global_volume
        .map(|f| f.0)
        .unwrap_or(crate::audio::DEFAULT_GLOBAL_VOLUME);
    if !global_volume.is_finite() || !(0.0..=1.0).contains(&global_volume) {
        return Err(format!(
            "{source}: [audio] global_volume must be finite and in [0, 1], got {global_volume}"
        ));
    }
    let listener_gap = dto
        .listener_gap
        .map(|f| f.0)
        .unwrap_or(crate::audio::DEFAULT_LISTENER_GAP);
    if !listener_gap.is_finite() || listener_gap <= 0.0 {
        return Err(format!(
            "{source}: [audio] listener_gap must be finite and > 0 (metres between the listener's ears), got {listener_gap}"
        ));
    }
    if dto.clip.is_empty() {
        return Err(format!(
            "{source}: [audio] declares no [[audio.clip]] — an [audio] table with no clips is dead authoring; declare at least one clip or remove the table"
        ));
    }
    let mut clips: Vec<AudioClip> = Vec::new();
    for c in &dto.clip {
        if c.name.trim().is_empty() {
            return Err(format!(
                "{source}: [audio.clip] name must be non-empty"
            ));
        }
        if clips.iter().any(|x| x.name == c.name) {
            return Err(format!(
                "{source}: [audio.clip] duplicate clip name {:?}",
                c.name
            ));
        }
        let Some(file) = c.file.clone() else {
            return Err(format!(
                "{source}: [audio.clip] {:?}: missing `file` (asset-relative path, e.g. \"audio/chime.wav\")",
                c.name
            ));
        };
        if !(file.ends_with(".wav") || file.ends_with(".ogg")) {
            return Err(format!(
                "{source}: [audio.clip] {:?}: file {:?} must end in .wav or .ogg (only the wav + vorbis decoders are enabled — see docs/mechanisms.md §20)",
                c.name, file
            ));
        }
        // glTF precedent: the clip must exist under the asset root
        // at parse time — clips are never downloaded at render time.
        check_audio_clip_file(source, &c.name, &file)?;
        let mode = match c.mode.as_deref() {
            None | Some("once") => ClipMode::Once,
            Some("loop") => ClipMode::Loop,
            Some(other) => {
                return Err(format!(
                    "{source}: [audio.clip] {:?}: unknown mode {other:?}; valid modes: {VALID_AUDIO_MODES}",
                    c.name
                ));
            }
        };
        let volume = c.volume.map(|f| f.0).unwrap_or(1.0);
        if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
            return Err(format!(
                "{source}: [audio.clip] {:?}: volume must be finite and in [0, 1], got {volume}",
                c.name
            ));
        }
        clips.push(AudioClip {
            name: c.name.clone(),
            file,
            mode,
            volume,
        });
    }
    // Names a trigger `entity` may follow: `[[entity]]` + models
    // (both carry a TimelineTarget, so both can be tracked).
    let entity_names: Vec<&str> = entities
        .iter()
        .map(|e| e.name.as_str())
        .chain(models.iter().map(|m| m.name.as_str()))
        .collect();
    let mut triggers: Vec<AudioTrigger> = Vec::new();
    for t in &dto.trigger {
        if !clips.iter().any(|c| c.name == t.clip) {
            let declared: Vec<&str> = clips.iter().map(|c| c.name.as_str()).collect();
            return Err(format!(
                "{source}: [audio.trigger] at tick {}: clip {:?} is not a declared [[audio.clip]]; declared clips: {}",
                t.tick,
                t.clip,
                declared.join(", ")
            ));
        }
        if t.tick >= duration_frames {
            return Err(format!(
                "{source}: [audio.trigger] for clip {:?}: tick {} is outside duration_frames {} (this scene renders frames 0..{})",
                t.clip,
                t.tick,
                duration_frames,
                duration_frames - 1
            ));
        }
        let volume = match t.volume.map(|f| f.0) {
            Some(v) if !v.is_finite() || !(0.0..=1.0).contains(&v) => {
                return Err(format!(
                    "{source}: [audio.trigger] for clip {:?} at tick {}: volume must be finite and in [0, 1], got {v}",
                    t.clip, t.tick
                ));
            }
            v => v,
        };
        let pan = match t.pan.map(|f| f.0) {
            Some(p) if !p.is_finite() || !(-1.0..=1.0).contains(&p) => {
                return Err(format!(
                    "{source}: [audio.trigger] for clip {:?} at tick {}: pan must be finite and in [-1, 1], got {p}",
                    t.clip, t.tick
                ));
            }
            p => p,
        };
        let trigger_source = match (&t.at, &t.entity) {
            (Some(_), Some(_)) => {
                return Err(format!(
                    "{source}: [audio.trigger] for clip {:?} at tick {}: give exactly one of `at` (fixed position) or `entity` (follow an entity), not both",
                    t.clip, t.tick
                ));
            }
            (Some(p), None) => Some(TriggerSource::Fixed([p[0].0, p[1].0, p[2].0])),
            (None, Some(name)) => {
                if !entity_names.contains(&name.as_str()) {
                    return Err(format!(
                        "{source}: [audio.trigger] for clip {:?} at tick {}: entity {:?} is not an [[entity]] or model in this scene; entities: {}",
                        t.clip,
                        t.tick,
                        name,
                        if entity_names.is_empty() {
                            "(none)".to_string()
                        } else {
                            entity_names.join(", ")
                        }
                    ));
                }
                Some(TriggerSource::Entity(name.clone()))
            }
            (None, None) => None,
        };
        if trigger_source.is_some() && pan.is_some() {
            return Err(format!(
                "{source}: [audio.trigger] for clip {:?} at tick {}: `pan` and a spatial source (`at` / `entity`) conflict — the pan is computed from the source/listener geometry, so remove `pan` or remove the source",
                t.clip, t.tick
            ));
        }
        triggers.push(AudioTrigger {
            clip: t.clip.clone(),
            tick: t.tick,
            volume,
            pan,
            source: trigger_source,
        });
    }
    // Dead authoring: every clip must be triggered at least once, or
    // it never plays and the declaration is a typo waiting to happen.
    for clip in &clips {
        if !triggers.iter().any(|t| t.clip == clip.name) {
            return Err(format!(
                "{source}: [audio.clip] {:?} is never triggered — a clip with no [[audio.trigger]] never plays; add a trigger or remove the clip",
                clip.name
            ));
        }
    }
    Ok(Some(AudioSettings {
        clips,
        triggers,
        global_volume,
        listener_gap,
    }))
}
