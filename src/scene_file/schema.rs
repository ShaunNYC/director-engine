//! Machine-readable JSON Schema (draft 2020-12) of the scene TOML
//! grammar: `director schema [--table <name>]` and the MCP tool
//! `get_scene_schema`.
//!
//! The schema is derived from the serde DTOs that actually parse a
//! scene (`SceneFileDto` and everything under it; `schemars::JsonSchema`
//! is derived next to `Deserialize` on each of them), so keys, nesting,
//! optionality and types cannot drift from the parser. Field
//! descriptions are the DTOs' own `///` doc comments. String fields
//! that `convert` checks against a `VALID_*` list carry that list as
//! `enum`, read from the same constant through [`schema_enum`] (a
//! `#[schemars(extend("enum" = ...))]` attribute on the field).
//!
//! What the derive cannot see is fixed up mechanically in [`finish`]:
//! TOML has no null, so the `null` branch schemars adds for `Option`
//! (and the `default: null` an omitted `Option` reports) is removed.
//! Value ranges and cross-field rules are deliberately NOT transcribed;
//! the `x-director` note at the root says where they live.
//!
//! Output is deterministic: `serde_json::Map` is a `BTreeMap` here (no
//! `preserve_order` feature), so every object's keys come out sorted.

use super::{FragmentDto, SceneFileDto};
use serde_json::{Map, Value};

/// The one-sentence note stored under `x-director.note`.
const NOTE: &str = "Value ranges, defaults and cross-field rules are not part of this schema: they are enforced by validate_scene (the same loader as director render) and documented per mechanism by describe_mechanism.";

/// Split a `VALID_*` list (`"a, b, c"` or `"a | b | c"`) into the
/// values the validator accepts, in the constant's order.
pub fn schema_enum(list: &str) -> Vec<&str> {
    list.split([',', '|'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

/// `"gamepad:<Axis>"` for every axis of `VALID_GAMEPAD_AXES`: the exact
/// values `validate_gamepad_axis_name` accepts.
pub fn gamepad_axis_names() -> Vec<String> {
    schema_enum(crate::scene_file::VALID_GAMEPAD_AXES)
        .into_iter()
        .map(|a| format!("gamepad:{a}"))
        .collect()
}

/// The `anyOf` of a field that names a declared `[input]` axis or a
/// gamepad axis: any string that does not start with `gamepad:`
/// (whether it is declared is a cross-field rule, left to
/// validate_scene), or exactly one of [`gamepad_axis_names`] (the
/// loader routes every `gamepad:` name to that exact check).
pub fn declared_or_gamepad_axis() -> Value {
    serde_json::json!([
        { "not": { "pattern": "^gamepad:" } },
        { "enum": gamepad_axis_names() },
    ])
}

/// The full schema document for one scene file.
fn scene_schema() -> Value {
    let mut generator = schemars::generate::SchemaSettings::draft2020_12().into_generator();
    // Registers `FragmentDto` (an `[[include]]` file) in `$defs`; the
    // root schema does not reference it, `x-director.fragment` does.
    let _ = generator.subschema_for::<FragmentDto>();
    let root = generator.into_root_schema_for::<SceneFileDto>();
    let mut value = root.to_value();
    finish(&mut value);
    let obj = value.as_object_mut().expect("root schema is an object");
    obj.insert("title".into(), Value::from("Director scene file"));
    let mut x = Map::new();
    x.insert("note".into(), Value::from(NOTE));
    x.insert("fragment".into(), Value::from("#/$defs/FragmentDto"));
    // `kind = "param"` track addresses, generated from the table in
    // `params.rs` (the same table the loader validates against).
    x.insert("animatable".into(), super::animatable_json());
    obj.insert("x-director".into(), Value::Object(x));
    value
}

/// The TOML table names `--table` accepts: the root properties whose
/// schema refers to a table definition (`[env]` or `[[entity]]`), in
/// sorted order. Scalar keys (`name`, `style`, ...) are not tables.
fn table_names(root: &Value) -> Vec<String> {
    root["properties"]
        .as_object()
        .map(|props| {
            props
                .iter()
                .filter(|(_, s)| !collect_refs(s).is_empty())
                .map(|(k, _)| k.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The subschema of one top-level table (`entity`, `light`, `post`,
/// `motion-blur`, ...) exactly as it sits under the root's
/// `properties`, as a standalone document carrying only the `$defs`
/// it reaches. An unknown name is an error listing the valid names.
fn scene_schema_table(name: &str) -> Result<Value, String> {
    let root = scene_schema();
    let tables = table_names(&root);
    if !tables.iter().any(|t| t == name) {
        return Err(format!(
            "unknown table {name:?}; valid tables: {}",
            tables.join(", ")
        ));
    }
    let sub = root["properties"][name].clone();
    let all_defs = root["$defs"].as_object().cloned().unwrap_or_default();
    // Transitive closure of `$ref`s, starting from the table itself.
    let mut wanted: Vec<String> = collect_refs(&sub);
    let mut defs = Map::new();
    while let Some(def) = wanted.pop() {
        if defs.contains_key(&def) {
            continue;
        }
        if let Some(schema) = all_defs.get(&def) {
            wanted.extend(collect_refs(schema));
            defs.insert(def, schema.clone());
        }
    }
    let mut out = Map::new();
    out.insert("$schema".into(), root["$schema"].clone());
    out.insert("title".into(), Value::from(format!("Director scene file: {name}")));
    if let Value::Object(fields) = sub {
        for (k, v) in fields {
            out.insert(k, v);
        }
    }
    if !defs.is_empty() {
        out.insert("$defs".into(), Value::Object(defs));
    }
    let mut x = Map::new();
    x.insert("note".into(), Value::from(NOTE));
    x.insert("table".into(), Value::from(name));
    out.insert("x-director".into(), Value::Object(x));
    Ok(Value::Object(out))
}

/// The schema (whole file, or one table) as pretty JSON with a
/// trailing newline — what `director schema` prints and what
/// `get_scene_schema` returns.
pub fn scene_schema_json(table: Option<&str>) -> Result<String, String> {
    let value = match table {
        None => scene_schema(),
        Some(name) => scene_schema_table(name)?,
    };
    let mut text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
    text.push('\n');
    Ok(text)
}

/// `director schema --animatable`: the `param` track address table
/// alone (the same value as the root's `x-director.animatable`), as
/// pretty JSON with a trailing newline.
pub fn animatable_schema_json() -> String {
    let mut text = serde_json::to_string_pretty(&super::animatable_json())
        .expect("animatable table serializes");
    text.push('\n');
    text
}

/// `$defs` names referenced anywhere under `v` (`#/$defs/<name>`).
fn collect_refs(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    walk_refs(v, &mut out);
    out
}

fn walk_refs(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            if let Some(Value::String(r)) = m.get("$ref") {
                if let Some(name) = r.strip_prefix("#/$defs/") {
                    out.push(name.to_string());
                }
            }
            for child in m.values() {
                walk_refs(child, out);
            }
        }
        Value::Array(a) => {
            for child in a {
                walk_refs(child, out);
            }
        }
        _ => {}
    }
}

/// Mechanical fix-ups over the derived schema: TOML has no null, so
/// drop the `null` alternative schemars adds for `Option<T>` (a
/// `"type": [T, "null"]` array or an `anyOf` branch) and the
/// `"default": null` of an omitted `Option`.
fn finish(v: &mut Value) {
    match v {
        Value::Object(m) => {
            if m.get("default") == Some(&Value::Null) {
                m.remove("default");
            }
            if let Some(Value::Array(types)) = m.get_mut("type") {
                types.retain(|t| t != "null");
                if types.len() == 1 {
                    let only = types.remove(0);
                    m.insert("type".into(), only);
                }
            }
            for key in ["anyOf", "oneOf"] {
                if let Some(Value::Array(branches)) = m.get_mut(key) {
                    branches.retain(|b| !is_null_schema(b));
                    if branches.len() == 1 {
                        let only = branches.remove(0);
                        m.remove(key);
                        if let Value::Object(fields) = only {
                            for (k, val) in fields {
                                m.entry(k).or_insert(val);
                            }
                        }
                    }
                }
            }
            for child in m.values_mut() {
                finish(child);
            }
        }
        Value::Array(a) => {
            for child in a {
                finish(child);
            }
        }
        _ => {}
    }
}

fn is_null_schema(v: &Value) -> bool {
    match v {
        Value::Object(m) => m.len() == 1 && m.get("type") == Some(&Value::from("null")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::{scene_schema, scene_schema_json, scene_schema_table, schema_enum, table_names};
    use serde::de::{self, Visitor};
    use serde_json::Value;

    /// A deserializer that records the field list serde's derive hands
    /// to `deserialize_struct` (the TOML key names, renames applied)
    /// and then bails out. It reads the parser's own view of a DTO,
    /// independently of schemars.
    struct Capture<'a>(&'a mut Option<&'static [&'static str]>);

    impl<'de> serde::Deserializer<'de> for Capture<'_> {
        type Error = de::value::Error;

        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(de::Error::custom("not a struct"))
        }

        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, Self::Error> {
            *self.0 = Some(fields);
            Err(de::Error::custom("captured"))
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct map enum identifier ignored_any
        }
    }

    fn serde_fields<T: for<'de> Deserialize<'de>>() -> Vec<String> {
        let mut out = None;
        let _ = T::deserialize(Capture(&mut out));
        let mut v: Vec<String> = out.expect("deserialize_struct called").iter().map(|s| s.to_string()).collect();
        v.sort();
        v
    }

    fn keys(v: &Value) -> Vec<String> {
        v.as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default()
    }

    fn pointer<'a>(root: &'a Value, ptr: &str) -> &'a Value {
        root.pointer(ptr).unwrap_or_else(|| panic!("schema has no {ptr}"))
    }

    #[test]
    fn schema_is_deterministic() {
        assert_eq!(scene_schema_json(None).unwrap(), scene_schema_json(None).unwrap());
        assert_eq!(
            scene_schema_json(Some("light")).unwrap(),
            scene_schema_json(Some("light")).unwrap()
        );
        let text = scene_schema_json(None).unwrap();
        assert!(text.ends_with("}\n"), "pretty JSON with a trailing newline");
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), scene_schema());
    }

    #[test]
    fn root_has_every_scene_file_field_under_its_toml_name() {
        let root = scene_schema();
        let fields = serde_fields::<SceneFileDto>();
        assert!(fields.contains(&"motion-blur".to_string()));
        assert!(fields.contains(&"style-params".to_string()));
        assert!(fields.contains(&"shader-patch".to_string()));
        assert_eq!(keys(&root["properties"]), fields);
        assert_eq!(root["$schema"], "https://json-schema.org/draft/2020-12/schema");
        assert!(root["x-director"]["note"].as_str().unwrap().contains("validate_scene"));
    }

    #[test]
    fn table_properties_match_the_serde_field_lists() {
        let root = scene_schema();
        let defs = &root["$defs"];
        let cases: Vec<(&str, Vec<String>)> = vec![
            ("FragmentDto", serde_fields::<FragmentDto>()),
            ("EntityDto", serde_fields::<EntityDto>()),
            ("TemplateDto", serde_fields::<TemplateDto>()),
            ("MaterialDto", serde_fields::<MaterialDto>()),
            ("EnvironmentDto", serde_fields::<EnvironmentDto>()),
            ("PostDto", serde_fields::<PostDto>()),
            ("AaDto", serde_fields::<AaDto>()),
            ("MotionBlurDto", serde_fields::<MotionBlurDto>()),
            ("InputDto", serde_fields::<InputDto>()),
            ("TrackDto", serde_fields::<TrackDto>()),
            ("KeyframeDto", serde_fields::<KeyframeDto>()),
            ("CutDto", serde_fields::<CutDto>()),
            ("EmitterDto", serde_fields::<crate::particle_sim::EmitterDto>()),
            ("LightingDto", serde_fields::<crate::many_lights::LightingDto>()),
        ];
        for (def, fields) in cases {
            assert_eq!(keys(&defs[def]["properties"]), fields, "{def}");
        }
        // `[[light]]` flattens the many-lights keys and a catch-all map:
        // its properties are LightDto's own fields plus LightKeysDto's,
        // and the catch-all never shows up.
        let light = keys(&defs["LightDto"]["properties"]);
        for k in serde_fields::<crate::many_lights::LightKeysDto>() {
            assert!(light.contains(&k), "LightDto lacks flattened key {k}");
        }
        assert!(!light.contains(&"unknown".to_string()));
        assert!(light.contains(&"outer_angle".to_string()));
        assert!(light.contains(&"cookie".to_string()));
    }

    #[test]
    fn unknown_key_policy_matches_the_parser() {
        let root = scene_schema();
        let defs = &root["$defs"];
        // deny_unknown_fields (or LightDto's rejected catch-all).
        for def in [
            "LightDto", "EnvironmentDto", "StyleParamsDto", "MaterialDto", "AoDto",
            "MotionBlurDto", "FragmentDto", "TemplateDto", "EmitterDto", "MapDto",
            "EntityDto", "PostDto", "TrackDto", "KeyframeDto", "CutDto", "OutlineDto",
        ] {
            assert_eq!(defs[def]["additionalProperties"], false, "{def}");
        }
        assert_eq!(root["additionalProperties"], false);
        // Every table object in the document rejects unknown keys; the
        // only open maps are the user-named ones ([state] values,
        // [shader-patch] uniforms), which carry a value schema instead.
        fn walk(v: &Value, path: &str, out: &mut Vec<String>) {
            match v {
                Value::Object(m) => {
                    if m.contains_key("properties") && m.get("additionalProperties") != Some(&Value::Bool(false)) {
                        out.push(path.to_string());
                    }
                    for (k, c) in m {
                        walk(c, &format!("{path}/{k}"), out);
                    }
                }
                Value::Array(a) => {
                    for (i, c) in a.iter().enumerate() {
                        walk(c, &format!("{path}/{i}"), out);
                    }
                }
                _ => {}
            }
        }
        let mut open = Vec::new();
        walk(&root, "", &mut open);
        assert!(open.is_empty(), "tables without additionalProperties: false: {open:?}");
        // TOML has no null: no type or branch admits it.
        assert!(!scene_schema_json(None).unwrap().contains("\"null\""));
    }

    #[test]
    fn enums_equal_their_validator_constants() {
        let root = scene_schema();
        let d = "/$defs";
        let input_event = "/$defs/BehaviourConditionDto/oneOf/3/properties";
        let gamepad = gamepad_axis_names();
        let gamepad: Vec<&str> = gamepad.iter().map(String::as_str).collect();
        let cases: Vec<(String, Vec<&str>)> = vec![
            ("/properties/style".into(), crate::style::available_styles().to_vec()),
            (format!("{d}/ShaderPatchDto/properties/hook"), crate::shader_patch::KNOWN_HOOKS.to_vec()),
            (format!("{d}/PostDto/properties/tonemapping"), schema_enum(post::VALID_TONEMAPPINGS)),
            (format!("{d}/PostDto/properties/bloom_composite"), schema_enum(post::VALID_BLOOM_COMPOSITES)),
            (format!("{d}/AoDto/properties/quality"), schema_enum(post::VALID_AO_QUALITIES)),
            (format!("{d}/DofDto/properties/mode"), schema_enum(post::VALID_DOF_MODES)),
            (format!("{d}/CameraDto/properties/projection"), schema_enum(camera::VALID_PROJECTIONS)),
            (format!("{d}/AaDto/properties/fxaa_sensitivity"), schema_enum(post::VALID_FXAA_SENSITIVITY)),
            (format!("{d}/AaDto/properties/smaa_preset"), schema_enum(post::VALID_SMAA_PRESET)),
            (format!("{d}/ColliderDto/properties/shape"), schema_enum(physics::VALID_COLLIDER_SHAPES)),
            (format!("{d}/RigidBodyDto/properties/kind"), schema_enum(physics::VALID_RIGID_BODY_KINDS)),
            (format!("{d}/EnvironmentDto/properties/preset"), schema_enum(VALID_PRESETS)),
            (format!("{d}/ProbeDto/properties/preset"), schema_enum(VALID_PRESETS)),
            (format!("{d}/ParticlesDto/properties/effect"), schema_enum(crate::particles::VALID_EFFECTS)),
            (format!("{d}/EntityDto/properties/shape"), schema_enum(VALID_SHAPES)),
            (format!("{d}/EntityDto/properties/kind"), schema_enum(VALID_KINDS)),
            (format!("{d}/EntityDto/properties/placement"), schema_enum(VALID_PLACEMENTS)),
            (format!("{d}/EntityDto/properties/morph_mode"), schema_enum(crate::scene_file::hierarchy::VALID_POSE_MODES)),
            (format!("{d}/EntityDto/properties/bone_mode"), schema_enum(crate::scene_file::hierarchy::VALID_POSE_MODES)),
            (format!("{d}/TemplateDto/properties/shape"), schema_enum(VALID_SHAPES)),
            (format!("{d}/GeometryDto/properties/curve"), schema_enum(crate::geometry::VALID_TUBE_CURVES)),
            (format!("{d}/TemplateDto/properties/kind"), schema_enum(VALID_KINDS)),
            (format!("{d}/TrackDto/properties/kind"), schema_enum(VALID_TRACK_KINDS)),
            (format!("{d}/EasingSchema/anyOf/0"), schema_enum(VALID_EASINGS)),
            (format!("{d}/EasingCurveSchema/properties/jump"), schema_enum(VALID_JUMPS)),
            (format!("{d}/TrackDto/properties/interpolation"), schema_enum(VALID_INTERPOLATIONS)),
            (format!("{d}/LightDto/properties/kind"), schema_enum(VALID_LIGHT_KINDS)),
            (format!("{d}/AudioClipDto/properties/mode"), schema_enum(audio::VALID_AUDIO_MODES)),
            ("/$defs/BehaviourConditionDto/oneOf/0/properties/op".into(), schema_enum(VALID_COMPARE_OPS)),
            ("/$defs/BehaviourConditionDto/oneOf/1/properties/on".into(), schema_enum(VALID_ZONE_EDGES)),
            (format!("{input_event}/key"), VALID_KEY_NAMES.to_vec()),
            (format!("{input_event}/button"), schema_enum(VALID_MOUSE_BUTTONS)),
            (format!("{input_event}/action"), schema_enum(VALID_PRESS_ACTIONS)),
            (format!("{input_event}/gamepad_button"), VALID_GAMEPAD_BUTTONS.to_vec()),
            (format!("{input_event}/gamepad_axis"), gamepad.clone()),
            (format!("{input_event}/axis/anyOf/1"), gamepad.clone()),
            (format!("{d}/InputDto/properties/move_x_axis/anyOf/1"), gamepad.clone()),
            (format!("{d}/InputDto/properties/move_z_axis/anyOf/1"), gamepad.clone()),
            (format!("{d}/InputDto/properties/jump_key"), VALID_KEY_NAMES.to_vec()),
            (format!("{d}/InputDto/properties/jump_button"), VALID_GAMEPAD_BUTTONS.to_vec()),
            (format!("{d}/InputDto/properties/axis_curve"), schema_enum(VALID_AXIS_CURVES)),
            (format!("{d}/InputEventDto/properties/key"), VALID_KEY_NAMES.to_vec()),
            (format!("{d}/InputEventDto/properties/button"), schema_enum(VALID_MOUSE_BUTTONS)),
            (format!("{d}/InputEventDto/properties/gamepad_button"), VALID_GAMEPAD_BUTTONS.to_vec()),
            (format!("{d}/InputEventDto/properties/gamepad_axis"), schema_enum(VALID_GAMEPAD_AXES)),
            (format!("{d}/InputEventDto/properties/action"), schema_enum(VALID_PRESS_ACTIONS)),
            (format!("{d}/PatternDto/properties/kind"), schema_enum(crate::pattern::VALID_KINDS)),
            (format!("{d}/MapDto/properties/pattern"), schema_enum(crate::pattern::VALID_OUTPUTS)),
            (format!("{d}/CookieDto/properties/output"), schema_enum(crate::pattern::VALID_OUTPUTS)),
            (format!("{d}/CookieDto/properties/layout"), schema_enum(crate::cookie::VALID_COOKIE_LAYOUTS)),
            (format!("{d}/MaterialDto/properties/noise_normal_v"), schema_enum(crate::scene_file::material::VALID_NOISE_NORMAL_V)),
            (format!("{d}/MaterialDto/properties/cull_mode"), schema_enum(crate::material::CullMode::VALID)),
            (format!("{d}/MaterialDto/properties/alpha_mode"), schema_enum(crate::material::AlphaModeKnob::VALID)),
            (format!("{d}/MaterialDto/properties/base_color_texture"), schema_enum(crate::scene_file::material::VALID_TEXTURE_MODES)),
            (format!("{d}/MaterialDto/properties/metallic_roughness_texture"), schema_enum(crate::scene_file::material::VALID_TEXTURE_MODES)),
            (format!("{d}/TransparencyDto/properties/transmission_quality"), schema_enum(crate::scene_file::transparency::VALID_TRANSMISSION_QUALITY)),
            (format!("{d}/EmitterDto/properties/shape"), schema_enum(crate::particle_sim::VALID_SHAPES)),
            (format!("{d}/EmitterDto/properties/blend"), schema_enum(crate::particle_sim::VALID_BLENDS)),
            (format!("{d}/EmitterDto/properties/sprite"), schema_enum(crate::particle_sim::VALID_SPRITES)),
            (format!("{d}/EmitterDto/properties/render"), schema_enum(crate::particle_sim::VALID_RENDERS)),
            (format!("{d}/EmitterDto/properties/ribbon_source"), schema_enum(crate::particle_sim::VALID_RIBBON_SOURCES)),
            (format!("{d}/EmitterDto/properties/ribbon_facing"), schema_enum(crate::particle_sim::VALID_RIBBON_FACINGS)),
            (format!("{d}/EmitterColliderDto/properties/shape"), schema_enum(crate::particle_sim::VALID_COLLIDER_SHAPES)),
            (format!("{d}/SubEmitterDto/properties/on"), schema_enum(crate::particle_sim::VALID_SUB_ON)),
            (format!("{d}/EmitterDto/properties/follow_space"), schema_enum(crate::particle_sim::VALID_FOLLOW_SPACES)),
            (format!("{d}/EmitterDto/properties/flipbook_mode"), schema_enum(crate::particle_sim::VALID_FLIPBOOK_MODES)),
            (format!("{d}/EmitterDto/properties/light_select"), schema_enum(crate::particle_sim::VALID_LIGHT_SELECTS)),
            (format!("{d}/EntityLightDto/properties/kind"), schema_enum(crate::scene_file::entity_light::VALID_ENTITY_LIGHT_KINDS)),
            (format!("{d}/OutputDto/properties/format"), schema_enum(crate::scene_file::VALID_FRAME_FORMATS)),
            (format!("{d}/VideoDto/properties/codec"), schema_enum(crate::scene_file::VALID_VIDEO_CODECS)),
            (format!("{d}/VideoDto/properties/preset"), schema_enum(crate::scene_file::VALID_X26X_PRESETS)),
            (format!("{d}/VideoDto/properties/pix_fmt"), schema_enum(crate::scene_file::VALID_PIX_FMTS)),
            (format!("{d}/VideoDto/properties/profile"), schema_enum(crate::scene_file::VALID_PRORES_PROFILES)),
            (format!("{d}/VideoDto/properties/container"), schema_enum(crate::scene_file::VALID_CONTAINERS)),
            (format!("{d}/StyleParamsDto/properties/lights"), schema_enum(crate::scene_file::style::VALID_STYLE_LIGHTS)),
            (format!("{d}/ShadowsDto/properties/filter"), schema_enum(crate::scene_file::lights_sky::VALID_SHADOW_FILTERS)),
            (format!("{d}/SkyboxDto/properties/layout"), schema_enum(crate::scene_file::lights_sky::VALID_SKYBOX_LAYOUTS)),
            (format!("{d}/AtmosphereDto/properties/rendering"), schema_enum(crate::scene_file::lights_sky::VALID_ATMOSPHERE_RENDERING)),
            (format!("{d}/LightProbeDto/properties/kind"), schema_enum(crate::scene_file::probes::VALID_PROBE_KINDS)),
            (format!("{d}/LightProbeDto/properties/source"), schema_enum(crate::scene_file::probes::VALID_PROBE_SOURCES)),
            (format!("{d}/LightProbeDto/properties/layout"), schema_enum(crate::scene_file::lights_sky::VALID_SKYBOX_LAYOUTS)),
            (format!("{d}/LightProbeDto/properties/parallax"), schema_enum(crate::scene_file::probes::VALID_PROBE_PARALLAX)),
        ];
        // Every `enum` in the document is one of the cases above.
        fn count_enums(v: &Value) -> usize {
            match v {
                Value::Object(m) => {
                    usize::from(m.contains_key("enum")) + m.values().map(count_enums).sum::<usize>()
                }
                Value::Array(a) => a.iter().map(count_enums).sum(),
                _ => 0,
            }
        }
        // `$defs` holds each definition once; the root holds `style`.
        // Plus one integer enum, checked on its own below.
        assert_eq!(count_enums(&root), cases.len() + 1);
        let depths: Vec<u32> = schema_enum(crate::scene_file::VALID_BIT_DEPTHS).iter().map(|s| s.parse().unwrap()).collect();
        assert_eq!(&pointer(&root, &format!("{d}/OutputDto/properties/bit_depth"))["enum"], &serde_json::json!(depths));
        for (ptr, want) in &cases {
            let got = &pointer(&root, ptr)["enum"];
            assert_eq!(got, &serde_json::json!(want), "{ptr}");
            assert!(!want.is_empty() && want.iter().all(|s| !s.contains([',', '|', ' '])), "{ptr}: {want:?}");
        }
        // The two lists not taken from a VALID_* string are still the
        // lists the loader accepts.
        for s in crate::style::available_styles() {
            assert!(crate::style::style_by_name(s).is_some(), "style {s}");
        }
    }

    #[test]
    fn table_subschema_and_unknown_table() {
        let root = scene_schema();
        let names = table_names(&root);
        for t in ["entity", "light", "track", "cut", "environment", "post", "motion-blur", "style-params"] {
            assert!(names.iter().any(|n| n == t), "{t} is a table");
        }
        for scalar in ["name", "style", "duration_frames", "width", "height", "seed"] {
            assert!(!names.iter().any(|n| n == scalar), "{scalar} is not a table");
        }
        let light = scene_schema_table("light").unwrap();
        assert_eq!(light["type"], "array");
        assert_eq!(light["items"]["$ref"], "#/$defs/LightDto");
        let defs = keys(&light["$defs"]);
        assert!(defs.contains(&"LightDto".to_string()) && defs.contains(&"CookieDto".to_string()));
        assert!(defs.contains(&"PatternDto".to_string()), "transitive $defs are kept");
        assert!(!defs.contains(&"EntityDto".to_string()), "unreachable $defs are dropped");
        let mb = scene_schema_table("motion-blur").unwrap();
        assert_eq!(mb["$ref"], "#/$defs/MotionBlurDto");
        let err = scene_schema_table("motionblur").unwrap_err();
        assert!(err.contains("unknown table \"motionblur\""), "{err}");
        assert!(err.contains("motion-blur") && err.contains("entity"), "{err}");
        assert!(scene_schema_json(Some("name")).is_err(), "scalar keys are not tables");
    }
}
