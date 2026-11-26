//! WP-B2 validation tests: the `StandardMaterial` scalar knobs of
//! `[entity.material]` (clearcoat, anisotropy, emissive, reflectance /
//! specular tint, culling, unlit, fog), their inert / contradiction
//! rules, the style refusals, their param tracks, and the glTF model
//! overrides and extension allow-list.

use super::*;

const BASE: &str = r#"name = "b2-test"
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
name = "ball"
shape = "sphere"
size = [1.0]
position = [0.0, 1.0, 0.0]
color = [200, 60, 50]
"#;

/// The sphere with `[entity.material]` = `material`, plus `extra`
/// after it (tracks, other tables).
fn scene_in(style: &str, material: &str, extra: &str) -> Result<ParsedScene, String> {
    let table = if material.is_empty() {
        String::new()
    } else {
        format!("[entity.material]\n{material}\n")
    };
    parse_scene_text(
        &format!("{}{table}\n{extra}", BASE.replace("STYLE", style)),
        "t",
    )
}

fn scene(material: &str) -> Result<ParsedScene, String> {
    scene_in("pbr", material, "")
}

fn err_in(style: &str, material: &str, extra: &str, want: &[&str]) {
    let e = scene_in(style, material, extra).expect_err("expected a hard error");
    for w in want {
        assert!(e.contains(w), "missing {w:?} in: {e}");
    }
}

fn err(material: &str, want: &[&str]) {
    err_in("pbr", material, "", want)
}

fn knobs(material: &str) -> crate::material::StandardKnobs {
    scene(material).expect("scene parses").entities[0].material.standard.clone()
}

/// One param track on the ball, keys at frames 0 and 23.
fn track(key: &str, v0: &str, v1: &str) -> String {
    format!(
        "[[track]]\nname = \"t_{key}\"\nkind = \"param\"\ntarget = \"entity.ball.material.{key}\"\n[[track.keyframes]]\nframe = 0\nvalue = {v0}\n[[track.keyframes]]\nframe = 23\nvalue = {v1}\n"
    )
}

// ---------------------------------------------------------------- defaults

#[test]
fn absent_keys_change_nothing() {
    let p = scene("").unwrap();
    assert!(p.entities[0].material.standard.is_empty());
    assert!(p.entities[0].material.is_default());
    // A table with only an existing knob keeps the new ones unset.
    let p = scene("roughness = 0.4").unwrap();
    assert!(p.entities[0].material.standard.is_empty());
    // Unset knobs leave every StandardMaterial field at Bevy's value.
    let mut m = StandardMaterial::default();
    crate::material::StandardKnobs::default().apply(&mut m);
    let d = StandardMaterial::default();
    assert_eq!(m.clearcoat, d.clearcoat);
    assert_eq!(m.reflectance, d.reflectance);
    assert_eq!(m.cull_mode, d.cull_mode);
    assert_eq!(m.fog_enabled, d.fog_enabled);
    assert_eq!(m.emissive, d.emissive);
}

#[test]
fn every_knob_parses_and_applies() {
    let k = knobs(
        "clearcoat = 0.8\nclearcoat_perceptual_roughness = 0.1\nemissive = [2.0, 1, 0.5]\nemissive_exposure_weight = 0.25\nreflectance = 0.3\nspecular_tint = [255, 200, 100]\ncull_mode = \"none\"\ndouble_sided = true\nfog_enabled = false",
    );
    assert_eq!(k.clearcoat, Some(0.8));
    assert_eq!(k.clearcoat_perceptual_roughness, Some(0.1));
    assert_eq!(k.emissive, Some([2.0, 1.0, 0.5]));
    assert_eq!(k.cull_mode, Some(crate::material::CullMode::None));
    let mut m = StandardMaterial::default();
    k.apply(&mut m);
    assert_eq!(m.clearcoat, 0.8);
    assert_eq!(m.clearcoat_perceptual_roughness, 0.1);
    assert_eq!(m.emissive, LinearRgba::rgb(2.0, 1.0, 0.5));
    assert_eq!(m.emissive_exposure_weight, 0.25);
    assert_eq!(m.reflectance, 0.3);
    assert_eq!(m.specular_tint, Color::srgb_u8(255, 200, 100));
    assert_eq!(m.cull_mode, None);
    assert!(m.double_sided);
    assert!(!m.fog_enabled);
    let k = knobs("unlit = true");
    let mut m = StandardMaterial::default();
    k.apply(&mut m);
    assert!(m.unlit);
    let k = knobs("anisotropy_strength = 0.7\nanisotropy_rotation = 1.2");
    assert_eq!(k.anisotropy_strength, Some(0.7));
    assert_eq!(k.anisotropy_rotation, Some(1.2));
    // Anisotropy asks for mesh tangents.
    let p = scene("anisotropy_strength = 0.7").unwrap();
    assert!(p.entities[0].material.needs_tangents());
    assert!(!p.entities[0].material.needs_normal_map());
}

#[test]
fn ranges_are_hard_errors() {
    err("clearcoat = 1.5", &["clearcoat", "[0, 1]", "1.5"]);
    err("clearcoat = -0.1", &["clearcoat", "[0, 1]"]);
    err("clearcoat = 1.0\nclearcoat_perceptual_roughness = 2", &["clearcoat_perceptual_roughness", "[0, 1]"]);
    err("anisotropy_strength = 1.01", &["anisotropy_strength", "[0, 1]"]);
    err("anisotropy_strength = 0.5\nanisotropy_rotation = 45", &["anisotropy_rotation", "RADIANS", "[-2 pi, 2 pi]"]);
    err("emissive = [1, -1, 0]", &["emissive", "LINEAR", "[0, 100000]"]);
    err("emissive = [1, 1, 200000]", &["emissive", "[0, 100000]"]);
    err("emissive = [1, 1, 1]\nemissive_exposure_weight = 1.5", &["emissive_exposure_weight", "[0, 1]"]);
    err("reflectance = 1.2", &["reflectance", "[0, 1]"]);
    err("cull_mode = \"both\"", &["unknown cull_mode \"both\"", "back, front, none"]);
    // Unknown keys stay hard errors.
    err("clearcoat_roughness = 0.2", &["clearcoat_roughness"]);
    err("specular_tint = [1.5, 2, 3]", &["specular_tint"]);
}

#[test]
fn inert_and_contradictory_keys_are_hard_errors() {
    err("clearcoat_perceptual_roughness = 0.2", &["clearcoat_perceptual_roughness is inert", "clearcoat > 0"]);
    err("clearcoat = 0\nclearcoat_perceptual_roughness = 0.2", &["clearcoat_perceptual_roughness is inert"]);
    err("anisotropy_rotation = 0.5", &["anisotropy_rotation is inert", "anisotropy_strength > 0"]);
    err("emissive_exposure_weight = 0.5", &["emissive_exposure_weight is inert", "emission"]);
    err("emissive = [0, 0, 0]\nemissive_exposure_weight = 0.5", &["emissive_exposure_weight is inert"]);
    err("double_sided = true", &["double_sided = true is inert", "cull_mode"]);
    err("double_sided = true\ncull_mode = \"back\"", &["double_sided = true is inert"]);
    assert!(scene("double_sided = true\ncull_mode = \"front\"").is_ok());
    err("metalness = 1.0\nreflectance = 0.2", &["inert with metalness = 1"]);
    err("metalness = 1.0\nspecular_tint = [255, 0, 0]", &["inert with metalness = 1"]);
    assert!(scene("metalness = 0.9\nreflectance = 0.2").is_ok());
    err("unlit = true\nroughness = 0.2", &["unlit = true", "roughness"]);
    err("unlit = true\nclearcoat = 1.0", &["unlit = true", "clearcoat"]);
    err("unlit = true\nemissive = [1, 1, 1]", &["unlit = true", "emissive"]);
    err("unlit = true\ndouble_sided = true\ncull_mode = \"none\"", &["unlit = true", "double_sided"]);
    assert!(scene("unlit = true\ncull_mode = \"none\"\nfog_enabled = false\nalbedo_noise = 0.5").is_ok());
    // An emissive map and the emissive factor are one slot.
    err(
        "emissive = [1, 1, 1]\n[entity.material.pattern]\nkind = \"grid\"\n[entity.material.maps.emissive]\npattern = \"color\"",
        &["emissive and [entity.material.maps.emissive]"],
    );
    // ...while the map alone is an emission for the exposure weight.
    assert!(scene(
        "emissive_exposure_weight = 1.0\n[entity.material.pattern]\nkind = \"grid\"\n[entity.material.maps.emissive]\npattern = \"color\""
    )
    .is_ok());
}

#[test]
fn non_pbr_styles_refuse_every_knob() {
    for key in [
        "clearcoat = 1.0",
        "anisotropy_strength = 0.5",
        "emissive = [1, 1, 1]",
        "reflectance = 0.2",
        "specular_tint = [255, 0, 0]",
        "cull_mode = \"none\"",
        "unlit = true",
        "fog_enabled = false",
    ] {
        let name = key.split(' ').next().unwrap();
        for style in ["toon", "flat"] {
            err_in(style, key, "", &[name, "only applies to style \"pbr\""]);
        }
        err_in("wire", key, "", &["does not apply to style \"wire\""]);
    }
}

// ---------------------------------------------------------------- tracks

#[test]
fn tracks_follow_the_static_rules() {
    let ok = |m: &str, t: &str| scene_in("pbr", m, t).expect("track parses");
    let bad = |m: &str, t: &str, want: &[&str]| err_in("pbr", m, t, want);
    ok("clearcoat = 0.5", &track("clearcoat", "0.2", "1.0"));
    ok("clearcoat = 0.5", &track("clearcoat_perceptual_roughness", "0.0", "0.6"));
    bad("", &track("clearcoat", "0.2", "1.0"), &["static [entity.material] clearcoat > 0"]);
    bad("clearcoat = 0.5", &track("clearcoat", "0.0", "1.0"), &["(0, 1]", "shader variant"]);
    bad("", &track("clearcoat_perceptual_roughness", "0.2", "0.4"), &["clearcoat > 0"]);
    ok("anisotropy_strength = 0.5", &track("anisotropy_rotation", "0.0", "3.0"));
    bad("anisotropy_strength = 0.5", &track("anisotropy_rotation", "0.0", "90.0"), &["RADIANS"]);
    bad("", &track("anisotropy_strength", "0.2", "0.4"), &["anisotropy_strength > 0"]);
    ok("", &track("emissive", "[0, 0, 0]", "[5, 2, 1]"));
    bad("", &track("emissive", "[0, 0, 0]", "[-1, 2, 1]"), &["emissive", "[0, 100000]"]);
    ok("emissive = [2, 2, 2]", &track("emissive_exposure_weight", "0", "1"));
    bad("", &track("emissive_exposure_weight", "0", "1"), &["static emission"]);
    ok("", &track("reflectance", "0", "1"));
    bad("", &track("reflectance", "0", "1.5"), &["reflectance", "[0, 1]"]);
    bad("metalness = 1.0", &track("specular_tint", "[255, 0, 0]", "[0, 0, 255]"), &["metalness = 1"]);
    ok("", &track("specular_tint", "[255, 0, 0]", "[0, 0, 255]"));
    bad("unlit = true", &track("reflectance", "0", "1"), &["unlit = true"]);
    // Frozen knobs name their reason.
    bad("cull_mode = \"none\"", &track("cull_mode", "1", "2"), &["cull_mode"]);
    bad("", &track("unlit", "true", "false"), &["unlit"]);
    // Non-pbr styles refuse every material track.
    err_in("toon", "", &track("reflectance", "0", "1"), &["style \"pbr\" only"]);
}

// ---------------------------------------------------------------- glTF

fn model_scene(style: &str, model: &str, material: &str) -> Result<ParsedScene, String> {
    let table = if material.is_empty() {
        String::new()
    } else {
        format!("[entity.material]\n{material}\n")
    };
    parse_scene_text(
        &format!(
            "name = \"b2-model\"\nstyle = \"{style}\"\nduration_frames = 1\n\n[[light]]\nkind = \"point\"\nposition = [2, 4, 2]\nintensity = 800.0\n\n[[entity]]\nname = \"m\"\nmodel = \"{model}\"\nposition = [0, 0, 0]\n{table}"
        ),
        "t",
    )
}

fn model_err(style: &str, model: &str, material: &str, want: &[&str]) {
    let e = model_scene(style, model, material).expect_err("expected a hard error");
    for w in want {
        assert!(e.contains(w), "missing {w:?} in: {e}");
    }
}

#[test]
fn model_material_overrides() {
    let p = model_scene("pbr", "models/Box.glb", "clearcoat = 1.0\nreflectance = 0.8\nspecular_tint = [255, 0, 0]").unwrap();
    assert_eq!(p.models[0].material.all.knobs.clearcoat, Some(1.0));
    assert_eq!(p.models[0].material.all.knobs.reflectance, Some(0.8));
    // No table: no overrides.
    assert!(model_scene("pbr", "models/Box.glb", "").unwrap().models[0].material.is_empty());
    // Keys the file owns are refused, naming the accepted set.
    for key in ["emissive = [1, 1, 1]", "cull_mode = \"none\"", "transmission = 1.0", "albedo_noise = 0.5"] {
        let name = key.split(' ').next().unwrap();
        model_err("pbr", "models/Box.glb", key, &[name, "does not apply to a glTF model", "base_color, base_color_texture, roughness"]);
    }
    // Toon / flat take the base-colour keys only.
    model_err("toon", "models/Box.glb", "clearcoat = 1.0", &["only applies to style \"pbr\"", "base_color, base_color_texture, per_material"]);
    model_err("flat", "models/Box.glb", "roughness = 0.2", &["only applies to style \"pbr\""]);
    assert!(model_scene("toon", "models/Box.glb", "base_color = [10, 20, 30]").is_ok());
    // Box has neither clearcoat nor emission of its own.
    model_err("pbr", "models/Box.glb", "clearcoat_perceptual_roughness = 0.2", &["clearcoat_perceptual_roughness is inert"]);
    model_err("pbr", "models/Box.glb", "emissive_exposure_weight = 1.0", &["emissive_exposure_weight is inert"]);
    // Box has no tangents and no normal texture: no anisotropy.
    model_err("pbr", "models/Box.glb", "anisotropy_strength = 0.5", &["needs mesh tangents", "mesh[0].primitive[0]"]);
    model_err("pbr", "models/Box.glb", "unlit = true\nclearcoat = 1.0", &["unlit = true", "clearcoat"]);
    assert!(model_scene("pbr", "models/Box.glb", "unlit = true\nfog_enabled = false").is_ok());
    // A model's material animates through colour / roughness / metalness only.
    let e = parse_scene_text(
        &format!(
            "name = \"b2-model\"\nstyle = \"pbr\"\nduration_frames = 24\n\n[[light]]\nkind = \"point\"\nposition = [2, 4, 2]\nintensity = 800.0\n\n[[entity]]\nname = \"m\"\nmodel = \"models/Box.glb\"\nposition = [0, 0, 0]\n[entity.material]\nclearcoat = 0.5\n\n[[track]]\nname = \"t\"\nkind = \"param\"\ntarget = \"entity.m.material.clearcoat\"\n[[track.keyframes]]\nframe = 0\nvalue = 0.2\n[[track.keyframes]]\nframe = 23\nvalue = 1.0\n"
        ),
        "t",
    )
    .expect_err("model material track refused");
    assert!(e.contains("glTF model") && e.contains("material.roughness"), "{e}");
}

/// WP-I1: base colour / roughness / metalness factors, texture drops and
/// per-material targeting on glTF models.
#[test]
fn model_material_factors() {
    use crate::material::FactorOverride;
    let p = model_scene("pbr", "models/Box.glb", "base_color = [20, 30, 40]\nroughness = 0.3\nmetalness = 1.0").unwrap();
    let f = &p.models[0].material.all.factors;
    assert_eq!(f.base_color, Some([20, 30, 40]));
    assert_eq!(f.roughness, Some(0.3));
    assert_eq!(f.metalness, Some(1.0));
    model_err("pbr", "models/Box.glb", "roughness = 1.5", &["roughness", "[0, 1]"]);
    // Box has no textures: dropping one is inert.
    model_err("pbr", "models/Box.glb", "base_color_texture = \"drop\"", &["base_color_texture", "does nothing"]);
    model_err("pbr", "models/Box.glb", "metallic_roughness_texture = \"drop\"", &["metallic_roughness_texture", "does nothing"]);
    // CesiumMan has a base-colour texture, no metallic-roughness texture.
    let p = model_scene("pbr", "models/CesiumMan.glb", "base_color = [60, 60, 70]\nbase_color_texture = \"drop\"").unwrap();
    assert_eq!(p.models[0].material.all.factors.drop_base_color_texture, Some(true));
    model_err("pbr", "models/CesiumMan.glb", "base_color_texture = \"strip\"", &["unknown base_color_texture", "keep, drop"]);
    // Per material, by name and by index, over the table-wide keys.
    let p = model_scene(
        "pbr",
        "models/CompareClearcoat.glb",
        "roughness = 0.9\n[entity.material.per_material.\"green rough\"]\nbase_color = [200, 10, 10]\n[entity.material.per_material.\"#2\"]\nroughness = 0.1\nmetallic_roughness_texture = \"drop\"",
    )
    .unwrap();
    let m = &p.models[0].material;
    assert_eq!(m.per_material.len(), 2);
    assert_eq!(m.for_material(Some(0)).factors, FactorOverride { roughness: Some(0.9), ..Default::default() });
    assert_eq!(m.for_material(Some(1)).factors.base_color, Some([200, 10, 10]));
    assert_eq!(m.for_material(Some(1)).factors.roughness, Some(0.9));
    assert_eq!(m.for_material(Some(2)).factors.roughness, Some(0.1));
    assert_eq!(m.for_material(Some(2)).factors.drop_metallic_roughness_texture, Some(true));
    // Unknown names list the valid ones.
    model_err(
        "pbr",
        "models/CompareClearcoat.glb",
        "[entity.material.per_material.\"green\"]\nroughness = 0.2",
        &["names no material \"green\"", "\"green glossy\" (#0)", "\"green clearcoat\" (#2)"],
    );
    model_err("pbr", "models/CompareClearcoat.glb", "[entity.material.per_material.\"#3\"]\nroughness = 0.2", &["names no material \"#3\""]);
    // A name and its index are the same material.
    model_err(
        "pbr",
        "models/CompareClearcoat.glb",
        "[entity.material.per_material.\"#0\"]\nroughness = 0.2\n[entity.material.per_material.\"green glossy\"]\nmetalness = 1.0",
        &["already targets"],
    );
    model_err("pbr", "models/CompareClearcoat.glb", "[entity.material.per_material.\"#0\"]", &["is empty"]);
    model_err(
        "pbr",
        "models/CompareClearcoat.glb",
        "[entity.material.per_material.\"#0\"]\nroughness = 0.2\n[entity.material.per_material.\"#0\".per_material.\"#1\"]\nroughness = 0.3",
        &["cannot nest per_material"],
    );
    // Toon: per-material base colour is fine, roughness is not.
    assert!(model_scene("toon", "models/Box.glb", "[entity.material.per_material.\"#0\"]\nbase_color = [1, 2, 3]").is_ok());
    model_err("flat", "models/Box.glb", "[entity.material.per_material.\"#0\"]\nroughness = 0.3", &["only applies to style \"pbr\""]);
    // Model-only keys on a shape.
    let e = parse_scene_text(
        "name = \"s\"\nstyle = \"pbr\"\nduration_frames = 1\n[[light]]\nkind = \"point\"\nposition = [2, 4, 2]\nintensity = 800.0\n[[entity]]\nname = \"c\"\nshape = \"cube\"\nposition = [0, 0, 0]\n[entity.material]\nbase_color = [1, 2, 3]\n",
        "t",
    )
    .unwrap_err();
    assert!(e.contains("base_color only applies to a glTF model") && e.contains("entity `color`"), "{e}");
}

/// WP-I1: colour / roughness / metalness tracks on a model.
#[test]
fn model_material_tracks() {
    let scene = |material: &str, target: &str, a: &str, b: &str, style: &str| {
        parse_scene_text(
            &format!(
                "name = \"m\"\nstyle = \"{style}\"\nduration_frames = 24\n[[light]]\nkind = \"point\"\nposition = [2, 4, 2]\nintensity = 800.0\n[[entity]]\nname = \"m\"\nmodel = \"models/Box.glb\"\nposition = [0, 0, 0]\n{material}\n[[track]]\nname = \"t\"\nkind = \"param\"\ntarget = \"{target}\"\n[[track.keyframes]]\nframe = 0\nvalue = {a}\n[[track.keyframes]]\nframe = 23\nvalue = {b}\n"
            ),
            "t",
        )
    };
    let p = scene("", "entity.m.material.roughness", "0.1", "0.9", "pbr").unwrap();
    assert!(p.models[0].material.animated && !p.models[0].material.is_empty());
    assert!(scene("", "entity.m.material.metalness", "0.0", "1.0", "pbr").is_ok());
    assert!(scene("", "entity.m.color", "[255, 0, 0]", "[0, 0, 255]", "pbr").is_ok());
    let e = scene("[entity.material]\nroughness = 0.5", "entity.m.material.roughness", "0.1", "0.9", "pbr").unwrap_err();
    assert!(e.contains("static [entity.material] roughness"), "{e}");
    let e = scene("[entity.material]\nbase_color = [1, 2, 3]", "entity.m.color", "[255, 0, 0]", "[0, 0, 255]", "pbr").unwrap_err();
    assert!(e.contains("static [entity.material] base_color"), "{e}");
    let e = scene("[entity.material]\nunlit = true", "entity.m.material.metalness", "0.1", "0.9", "pbr").unwrap_err();
    assert!(e.contains("unlit"), "{e}");
    let e = scene("", "entity.m.material.roughness", "0.1", "0.9", "toon").unwrap_err();
    assert!(e.contains("style \"pbr\" only"), "{e}");
}

#[test]
fn model_extension_allow_list() {
    let loaded: Vec<&str> = crate::gltf_spike::LOADED_MATERIAL_EXTENSIONS
        .iter()
        .map(|(n, _)| *n)
        .collect();
    for ext in [
        "KHR_materials_anisotropy",
        "KHR_materials_clearcoat",
        "KHR_materials_emissive_strength",
        "KHR_materials_ior",
        "KHR_materials_specular",
        "KHR_materials_transmission",
        "KHR_materials_volume",
    ] {
        assert!(loaded.contains(&ext), "{ext}");
    }
    for ext in ["KHR_texture_transform", "KHR_materials_sheen", "KHR_materials_iridescence", "KHR_materials_variants", "KHR_draco_mesh_compression"] {
        assert!(!loaded.contains(&ext), "{ext}");
    }
    assert_eq!(crate::gltf_spike::TOON_FLAT_MATERIAL_EXTENSIONS, &["KHR_materials_emissive_strength"]);
}

/// Write a minimal .glb (JSON chunk only) and inspect it.
fn synthetic_glb(tag: &str, json: &str) -> crate::gltf_spike::GltfFileInfo {
    let mut body = json.as_bytes().to_vec();
    while body.len() % 4 != 0 {
        body.push(b' ');
    }
    let total = 12 + 8 + body.len();
    let mut data = Vec::new();
    data.extend_from_slice(b"glTF");
    data.extend_from_slice(&2u32.to_le_bytes());
    data.extend_from_slice(&(total as u32).to_le_bytes());
    data.extend_from_slice(&(body.len() as u32).to_le_bytes());
    data.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    data.extend_from_slice(&body);
    let dir = std::env::temp_dir().join(format!("director-b2-glb-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("m.glb");
    std::fs::write(&path, &data).unwrap();
    let info = crate::gltf_spike::inspect_gltf_file(&path).expect("synthetic glb inspects");
    let _ = std::fs::remove_dir_all(&dir);
    info
}

#[test]
fn extension_check_on_synthetic_files() {
    let check = |info: &crate::gltf_spike::GltfFileInfo| check_model_extensions(info, "models/x.glb", "t");
    // Scalars of loaded extensions pass and are recorded.
    let info = synthetic_glb(
        "ok",
        r#"{"asset":{"version":"2.0"},"extensionsUsed":["KHR_materials_clearcoat","KHR_materials_transmission","KHR_materials_emissive_strength"],
            "materials":[{"emissiveFactor":[1,0,0],"extensions":{"KHR_materials_clearcoat":{"clearcoatFactor":1},"KHR_materials_transmission":{"transmissionFactor":0.5},"KHR_materials_emissive_strength":{"emissiveStrength":4}}}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1},"material":0}]}]}"#,
    );
    assert!(check(&info).is_ok());
    assert!(info.has_clearcoat && info.has_transmission && info.has_emission && !info.has_anisotropy);
    assert_eq!(info.primitives_without_tangents, vec!["mesh[0].primitive[0]".to_string()]);
    // An extension outside the list is named.
    let info = synthetic_glb(
        "tt",
        r#"{"asset":{"version":"2.0"},"extensionsUsed":["KHR_materials_ior","KHR_texture_transform"]}"#,
    );
    let e = check(&info).unwrap_err();
    assert!(e.contains("KHR_texture_transform") && e.contains("does not load") && !e.contains("uses glTF extension(s) KHR_materials_ior"), "{e}");
    // Clearcoat textures load (pbr_multi_layer_material_textures is on).
    let info = synthetic_glb(
        "tex",
        r#"{"asset":{"version":"2.0"},"extensionsUsed":["KHR_materials_clearcoat"],
            "materials":[{"extensions":{"KHR_materials_clearcoat":{"clearcoatFactor":1,"clearcoatTexture":{"index":0},"clearcoatNormalTexture":{"index":1}}}}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}]}"#,
    );
    assert!(check(&info).is_ok());
    // A clearcoat normal texture makes the loader generate tangents.
    assert!(info.primitives_without_tangents.is_empty());
    // Anisotropy on a primitive without tangents is refused, naming it.
    let info = synthetic_glb(
        "aniso",
        r#"{"asset":{"version":"2.0"},"extensionsUsed":["KHR_materials_anisotropy"],
            "materials":[{"extensions":{"KHR_materials_anisotropy":{"anisotropyStrength":0.6}}},{}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0},{"attributes":{"POSITION":0,"TANGENT":2},"material":0},{"attributes":{"POSITION":0},"material":1}]}]}"#,
    );
    assert!(info.has_anisotropy);
    assert_eq!(info.anisotropic_without_tangents, vec!["mesh[0].primitive[0]".to_string()]);
    let e = check(&info).unwrap_err();
    assert!(e.contains("KHR_materials_anisotropy") && e.contains("mesh[0].primitive[0]") && e.contains("tangents"), "{e}");
    let info = synthetic_glb(
        "vol",
        r#"{"asset":{"version":"2.0"},"extensionsUsed":["KHR_materials_volume"],
            "materials":[{"extensions":{"KHR_materials_volume":{"thicknessFactor":1,"thicknessTexture":{"index":0}}}}]}"#,
    );
    // Transmission / volume / specular textures load too (all four
    // pbr_* texture features are on): no gated field is left.
    assert!(check(&info).is_ok());
    assert!(crate::gltf_spike::LOADED_MATERIAL_EXTENSIONS
        .iter()
        .all(|(_, gated)| gated.is_empty()));
    // A normal-mapped primitive gets loader tangents.
    let info = synthetic_glb(
        "nm",
        r#"{"asset":{"version":"2.0"},"materials":[{"normalTexture":{"index":0}}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0},{"attributes":{"POSITION":0,"TANGENT":2}}]}]}"#,
    );
    assert!(info.primitives_without_tangents.is_empty());
}
