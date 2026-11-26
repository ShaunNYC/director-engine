//! WP-B4 validation tests: `[entity.material]` alpha_mode / alpha /
//! alpha_cutoff / depth_bias and the `[transparency]` table (OIT and
//! screen-space transmission settings), their inert and contradiction
//! rules, and what the parsed scene carries.

use super::*;
use crate::material::AlphaModeKnob;

const BASE: &str = r#"name = "b4-test"
style = "STYLE"
duration_frames = 4
width = 64
height = 36

[[light]]
name = "key"
kind = "point"
position = [2.0, 4.0, 2.0]
intensity = 800.0

[[entity]]
name = "pane"
shape = "cube"
size = [1.0, 1.0, 0.05]
position = [0.0, 1.0, 0.0]
color = [120, 180, 255]
"#;

fn scene_in(style: &str, material: &str, extra: &str) -> Result<ParsedScene, String> {
    let table = if material.is_empty() {
        String::new()
    } else {
        format!("[entity.material]\n{material}\n")
    };
    parse_scene_text(&format!("{}{table}\n{extra}", BASE.replace("STYLE", style)), "t")
}

fn ok(material: &str, extra: &str) -> ParsedScene {
    scene_in("pbr", material, extra).unwrap_or_else(|e| panic!("expected a valid scene: {e}"))
}

fn err_in(style: &str, material: &str, extra: &str, want: &[&str]) {
    let e = scene_in(style, material, extra).expect_err("expected a hard error");
    for w in want {
        assert!(e.contains(w), "missing {w:?} in: {e}");
    }
}

fn err(material: &str, extra: &str, want: &[&str]) {
    err_in("pbr", material, extra, want)
}

const BLEND: &str = "alpha_mode = \"blend\"\nalpha = 0.4";
const OIT: &str = "[transparency]\norder_independent = true\n";

// ------------------------------------------------------------- materials

#[test]
fn absent_keys_change_nothing() {
    let p = ok("", "");
    assert!(p.entities[0].material.is_default());
    assert_eq!(p.transparency, TransparencySettings::default());
    assert!(p.transparency.oit_component().is_none());
}

#[test]
fn alpha_modes_parse_and_apply() {
    for (name, want) in [
        ("opaque", AlphaModeKnob::Opaque),
        ("mask", AlphaModeKnob::Mask(0.5)),
        ("blend", AlphaModeKnob::Blend),
        ("premultiplied", AlphaModeKnob::Premultiplied),
        ("alpha_to_coverage", AlphaModeKnob::AlphaToCoverage),
        ("add", AlphaModeKnob::Add),
        ("multiply", AlphaModeKnob::Multiply),
    ] {
        let p = ok(&format!("alpha_mode = {name:?}"), "");
        let k = &p.entities[0].material.standard;
        assert_eq!(k.alpha_mode, Some(want), "{name}");
        let mut std = StandardMaterial::default();
        k.apply(&mut std);
        assert_eq!(std.alpha_mode, want.bevy(), "{name}");
    }
    let p = ok("alpha_mode = \"mask\"\nalpha_cutoff = 0.25\nalpha = 0.3\ndepth_bias = 2.5", "");
    let k = &p.entities[0].material.standard;
    assert_eq!(k.alpha_mode, Some(AlphaModeKnob::Mask(0.25)));
    let mut std = StandardMaterial::from(Color::srgb(1.0, 0.5, 0.0));
    k.apply(&mut std);
    assert_eq!(std.base_color.alpha(), 0.3);
    assert_eq!(std.depth_bias, 2.5);
    let d = k.describe();
    assert_eq!(d["alpha_mode"], "mask");
    assert_eq!(d["alpha_cutoff"], 0.25);
}

#[test]
fn material_rules() {
    err("alpha_mode = \"glass\"", "", &["unknown alpha_mode \"glass\"", "valid: opaque, mask"]);
    err("alpha = 0.5", "", &["alpha is inert with alpha_mode \"opaque\""]);
    err("alpha_mode = \"opaque\"\nalpha = 0.5", "", &["alpha is inert"]);
    err("alpha_mode = \"blend\"\nalpha = 1.5", "", &["alpha must be finite and in [0, 1]"]);
    err("alpha_mode = \"blend\"\nalpha_cutoff = 0.5", "", &["alpha_cutoff is the alpha_mode = \"mask\" threshold", "\"blend\""]);
    err("alpha_mode = \"mask\"\nalpha_cutoff = 0.0", "", &["alpha_cutoff must be finite and in (0, 1]"]);
    err("depth_bias = 1e9", "", &["depth_bias must be finite and in [-100000, 100000]"]);
    // unlit keeps alpha working (Bevy's unlit path still blends).
    ok("unlit = true\nalpha_mode = \"blend\"\nalpha = 0.5\ndepth_bias = 1.0", "");
}

#[test]
fn material_keys_are_pbr_only() {
    for style in ["toon", "flat"] {
        err_in(style, BLEND, "", &["alpha_mode only applies to style \"pbr\""]);
        err_in(style, "depth_bias = 1.0", "", &["depth_bias only applies to style \"pbr\""]);
    }
}

#[test]
fn alpha_to_coverage_needs_msaa() {
    ok("alpha_mode = \"alpha_to_coverage\"", "");
    err("alpha_mode = \"alpha_to_coverage\"", "[aa]\nmsaa = 0\n", &["needs MSAA", "[aa] msaa = 0"]);
    err("alpha_mode = \"alpha_to_coverage\"", "[ao]\n", &["needs MSAA", "[ao]"]);
}

#[test]
fn transparent_background_refuses_non_coverage_modes() {
    let out = "[output]\ntransparent_background = true\n";
    ok(BLEND, out);
    for mode in ["add", "premultiplied", "multiply"] {
        err(&format!("alpha_mode = {mode:?}"), out, &[&format!("alpha_mode = \"{mode}\"")]);
    }
}

// ------------------------------------------------------------ [transparency]

#[test]
fn oit_defaults_follow_bevy() {
    let p = ok(BLEND, OIT);
    let k = p.transparency.oit.expect("oit on");
    let bevy_default = bevy::core_pipeline::oit::OrderIndependentTransparencySettings::default();
    assert_eq!(k.layers, bevy_default.sorted_fragment_max_count);
    assert_eq!(k.fragments_per_pixel, bevy_default.fragments_per_pixel_average);
    assert_eq!(k.alpha_threshold, bevy_default.alpha_threshold);
    let p = ok(BLEND, "[transparency]\norder_independent = true\noit_layers = 12\noit_fragments_per_pixel = 6\noit_alpha_threshold = 0.01\n");
    let c = p.transparency.oit_component().unwrap();
    assert_eq!(c.sorted_fragment_max_count, 12);
    assert_eq!(c.fragments_per_pixel_average, 6.0);
    assert_eq!(c.alpha_threshold, 0.01);
}

#[test]
fn oit_table_rules() {
    err(BLEND, "[transparency]\n", &["[transparency] sets nothing"]);
    err(BLEND, "[transparency]\noit_layers = 4\n", &["oit_layers only configure order-independent transparency, which is off"]);
    err(BLEND, "[transparency]\norder_independent = false\noit_alpha_threshold = 0.1\n", &["oit_alpha_threshold"]);
    err(BLEND, "[transparency]\norder_independent = true\noit_layers = 0\n", &["oit_layers", "1..=32"]);
    err(BLEND, "[transparency]\norder_independent = true\noit_layers = 33\n", &["1..=32"]);
    err(BLEND, "[transparency]\norder_independent = true\noit_fragments_per_pixel = 0\n", &["(0, 16]"]);
    err(BLEND, "[transparency]\norder_independent = true\noit_fragments_per_pixel = 17\n", &["(0, 16]"]);
    err(BLEND, "[transparency]\norder_independent = true\noit_alpha_threshold = -0.1\n", &["[0, 1]"]);
    err(BLEND, "[transparency]\norder_independent = true\nlayers = 4\n", &["unknown field `layers`"]);
}

#[test]
fn oit_cross_rules() {
    err("", OIT, &["order_independent = true is inert: no material takes part"]);
    err("alpha_mode = \"mask\"", OIT, &["is inert"]);
    err(BLEND, &format!("{OIT}[aa]\nmsaa = 4\n"), &["[aa] msaa = 4", "MSAA is not supported"]);
    ok(BLEND, &format!("{OIT}[aa]\nmsaa = 0\n"));
    err("alpha_mode = \"multiply\"", OIT, &["\"multiply\" cannot take part in order-independent transparency"]);
    err("alpha_mode = \"alpha_to_coverage\"", OIT, &["needs MSAA", "order_independent"]);
    err(
        "alpha_mode = \"blend\"\ntransmission = 1.0",
        OIT,
        &["combines transmission > 0 with alpha_mode = \"blend\""],
    );
    for style in ["toon", "flat"] {
        err_in(style, "", OIT, &["order_independent = true only applies to style \"pbr\""]);
    }
    err_in("wire", "", OIT, &["only applies to style \"pbr\""]);
    // Premultiplied and add take part too.
    ok("alpha_mode = \"premultiplied\"", OIT);
    ok("alpha_mode = \"add\"", OIT);
}

const EMITTER: &str = r#"
[[entity]]
name = "puff"
kind = "particles"
position = [0.0, 0.5, 0.0]

[entity.emitter]
rate = 20.0
lifetime = [1.0, 1.0]
speed = [0.5, 0.5]
blend = "BLEND"
"#;

#[test]
fn oit_with_emitters() {
    // An alpha-blended emitter is a participant on its own.
    ok("", &format!("{}{OIT}", EMITTER.replace("BLEND", "alpha")));
    ok("", &format!("{}{OIT}", EMITTER.replace("BLEND", "additive")));
    err("", &format!("{}{OIT}", EMITTER.replace("BLEND", "opaque")), &["is inert"]);
    err(
        BLEND,
        &format!("{}soft_distance = 0.5\n{OIT}", EMITTER.replace("BLEND", "alpha")),
        &["soft particles cannot take part in order-independent transparency"],
    );
}

#[test]
fn transmission_settings() {
    let glass = "transmission = 1.0";
    let p = ok(glass, "[transparency]\ntransmission_steps = 3\ntransmission_quality = \"high\"\n");
    let t = p.transparency.transmission_component();
    assert_eq!(t.steps, 3);
    assert_eq!(t.quality, bevy::pbr::ScreenSpaceTransmissionQuality::High);
    // Absent table: Bevy's default component.
    let d = TransparencySettings::default().transmission_component();
    let b = bevy::pbr::ScreenSpaceTransmission::default();
    assert_eq!((d.steps, d.quality), (b.steps, b.quality));
    err(BLEND, "[transparency]\ntransmission_steps = 2\n", &["no material uses it"]);
    err(glass, "[transparency]\ntransmission_steps = 17\n", &["0..=16"]);
    err(glass, "[transparency]\ntransmission_quality = \"best\"\n", &["unknown transmission_quality \"best\"", "low, medium, high, ultra"]);
}

#[test]
fn reflector_stays_opaque() {
    let s = r#"
[[entity]]
name = "floor"
shape = "plane"
size = [4.0, 4.0]
position = [0.0, 0.0, 0.0]
color = [80, 80, 80]

[entity.material]
alpha_mode = "blend"
alpha = 0.5

[entity.reflector]
strength = 0.5
"#;
    err("", s, &["[entity.reflector] table and [entity.material] alpha_mode = \"blend\""]);
}
