//! WP-G validation tests: the static ambient light (`[lighting]
//! ambient_color / ambient_brightness`) and its one-driver rule with
//! the `environment.ambient_brightness` track, the fragment rules for
//! inert keys, the preset-sun message, and the post knobs Bevy already
//! had (anamorphic bloom, vignette shape, DoF max depth).

use super::*;

const BASE: &str = r#"name = "g-test"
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
name = "ball"
shape = "sphere"
size = [0.5]
position = [0.0, 1.0, 0.0]
color = [200, 180, 160]
"#;

fn scene_in(style: &str, extra: &str) -> Result<ParsedScene, String> {
    parse_scene_text(&format!("{}\n{extra}", BASE.replace("STYLE", style)), "t")
}

fn ok(extra: &str) -> ParsedScene {
    scene_in("pbr", extra).unwrap_or_else(|e| panic!("expected a valid scene: {e}"))
}

fn err_in(style: &str, extra: &str, want: &[&str]) {
    let e = scene_in(style, extra).expect_err("expected a hard error");
    for w in want {
        assert!(e.contains(w), "missing {w:?} in: {e}");
    }
}

fn err(extra: &str, want: &[&str]) {
    err_in("pbr", extra, want)
}

const AMBIENT_TRACK: &str = r#"
[[track]]
name = "amb"
kind = "param"
target = "environment.ambient_brightness"
[[track.keyframes]]
frame = 0
value = 10.0
[[track.keyframes]]
frame = 3
value = 40.0
"#;

// ---------------------------------------------------------------- ambient

#[test]
fn ambient_absent_changes_nothing() {
    let p = ok("");
    assert!(p.lighting.is_none());
    let p = ok("[lighting]\nmax_shadowed_point_lights = 1\n");
    let l = p.lighting.unwrap();
    assert!(!l.sets_ambient());
    assert_eq!((l.ambient_color, l.ambient_brightness), (None, None));
}

#[test]
fn ambient_keys_parse_without_a_preset() {
    let p = ok("[lighting]\nambient_color = [40, 50, 80]\nambient_brightness = 12.5\n");
    let l = p.lighting.unwrap();
    assert!(l.sets_ambient());
    assert_eq!(l.ambient_color, Some([40, 50, 80]));
    assert_eq!(l.ambient_brightness, Some(12.5));
    assert!(p.environment.is_none());
    // 0 is valid: no flat ambient at all.
    ok("[lighting]\nambient_brightness = 0\n");
    // With a preset and with toon / flat too.
    ok("[environment]\npreset = \"night\"\n[lighting]\nambient_brightness = 3\n");
    scene_in("toon", "[lighting]\nambient_color = [255, 200, 150]\n").unwrap();
    scene_in("flat", "[lighting]\nambient_brightness = 30\n").unwrap();
}

#[test]
fn ambient_brightness_must_be_finite_and_non_negative() {
    err("[lighting]\nambient_brightness = -1\n", &["ambient_brightness must be finite and >= 0", "-1"]);
    err("[lighting]\nambient_colour = [1, 2, 3]\n", &["ambient_colour"]);
}

#[test]
fn ambient_refused_on_wire() {
    err_in("wire", "[lighting]\nambient_brightness = 5\n", &["ambient_color / ambient_brightness", "\"wire\""]);
}

#[test]
fn ambient_track_one_driver_per_value() {
    // Static brightness + the track: two drivers, refused.
    err(
        &format!("[lighting]\nambient_brightness = 5\n{AMBIENT_TRACK}"),
        &["one driver per value", "[lighting] ambient_brightness"],
    );
    // The static colour alone gives the track a light to drive, with
    // or without a preset.
    ok(&format!("[lighting]\nambient_color = [255, 255, 255]\n{AMBIENT_TRACK}"));
    ok(&format!("[environment]\npreset = \"night\"\n{AMBIENT_TRACK}"));
    // Nothing to drive: no preset and no [lighting] ambient.
    err(AMBIENT_TRACK, &["no camera ambient light to drive", "[lighting] ambient_color"]);
}

// ------------------------------------------------------ fragments / inert

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("director-wpg-unit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const SPOT_VOLUMETRIC: &str = r#"
[[light]]
name = "shaft"
kind = "spot"
position = [0.0, 5.0, 0.0]
direction = [0.0, -1.0, 0.0]
intensity = 250000.0
volumetric = true
"#;

#[test]
fn volumetrics_enabled_false_switches_volumetric_lights_off() {
    // The documented off switch now works next to a volumetric light:
    // the markers are switched off with the fog.
    let p = ok(&format!("{SPOT_VOLUMETRIC}\n[volumetrics]\nenabled = false\n"));
    assert!(p.volumetrics.is_none());
    assert!(p.lights.iter().all(|l| !l.volumetric));
    // An absent table next to a marker is still refused, and the
    // message now names the off switch.
    err(SPOT_VOLUMETRIC, &["no [volumetrics] table", "enabled = false"]);
    // An enabled table still needs a volumetric light.
    err("[volumetrics]\ndensity = 0.2\n", &["no light has `volumetric = true`"]);
}

#[test]
fn volumetrics_off_switch_from_a_fragment_light() {
    let d = temp_dir("vol");
    std::fs::write(d.join("frag.toml"), SPOT_VOLUMETRIC).unwrap();
    let root = d.join("root.toml");
    let head = BASE.replace("STYLE", "pbr");
    std::fs::write(&root, format!("{head}\n[[include]]\npath = \"frag.toml\"\n[volumetrics]\nenabled = false\n")).unwrap();
    let p = load_scene_file(&root).expect("fragment volumetric light + off switch parses");
    assert!(p.lights.iter().all(|l| !l.volumetric));
    std::fs::write(&root, format!("{head}\n[[include]]\npath = \"frag.toml\"\n")).unwrap();
    let e = load_scene_file(&root).expect_err("absent table refused");
    assert!(e.contains("no [volumetrics] table"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}

const REFLECTOR_FOG: &str = r#"
[[entity]]
name = "mirror"
shape = "plane"
size = [6.0, 6.0]
position = [0.0, 0.01, 0.0]
color = [40, 40, 45]
[entity.reflector]
strength = 0.9
volumetrics = true
"#;

#[test]
fn volumetrics_off_switch_covers_reflector_fog() {
    // Consistent with the lights: `enabled = false` switches the
    // reflector's fog off too (and the volumes are inert) ...
    let p = ok(&format!(
        "{SPOT_VOLUMETRIC}{REFLECTOR_FOG}\n[volumetrics]\nenabled = false\n[[volumetrics.volumes]]\ncenter = [0.0, 1.0, 0.0]\nsize = [2.0, 2.0, 2.0]\n"
    ));
    assert!(p.volumetrics.is_none());
    assert!(p.reflectors.iter().all(|r| !r.volumetrics));
    // ... the enabled table still puts it into the reflection ...
    let p = ok(&format!("{SPOT_VOLUMETRIC}{REFLECTOR_FOG}\n[volumetrics]\ndensity = 0.2\n"));
    assert!(p.reflectors.iter().all(|r| r.volumetrics));
    // ... and an absent table is still refused, naming the table.
    err(REFLECTOR_FOG, &["no enabled [volumetrics] table"]);
}

const FOX_FRAGMENT: &str = r#"
[[entity]]
name = "fox"
model = "models/Fox.glb"
position = [0, 0, 0]
scale = [0.01, 0.01, 0.01]
bone_mode = "add"
morph_mode = "add"
"#;

#[test]
fn model_pose_modes_from_a_fragment_may_go_unused() {
    let d = temp_dir("modes");
    std::fs::write(d.join("fox.toml"), FOX_FRAGMENT).unwrap();
    let root = d.join("root.toml");
    let head = BASE.replace("STYLE", "pbr");
    // Included, no tracks: legal (the fragment declares the model).
    std::fs::write(&root, format!("{head}\n[[include]]\npath = \"fox.toml\"\n")).unwrap();
    let p = load_scene_file(&root).expect("unused modes from a fragment parse");
    assert!(p.rig.models.iter().all(|m| m.bone_tracks.is_empty()));
    // Included and animated: the fragment's mode applies.
    std::fs::write(
        &root,
        format!(
            "{head}\n[[include]]\npath = \"fox.toml\"\n[[track]]\nname = \"n\"\nkind = \"param\"\ntarget = \"entity.fox.bone.b_Neck_04.rotation\"\n[[track.keyframes]]\nframe = 0\nvalue = [0, 0, 0]\n[[track.keyframes]]\nframe = 3\nvalue = [0, 0, 20]\n"
        ),
    )
    .unwrap();
    let p = load_scene_file(&root).expect("animated fragment model parses");
    assert!(p.rig.models[0].bone_add);
    // The same unused mode written in the root file is still refused.
    let inline = format!("{head}\n{FOX_FRAGMENT}");
    let e = parse_scene_text(&inline, "t").expect_err("root-file unused mode refused");
    assert!(e.contains("bone_mode is set but no param track"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn preset_sun_error_names_the_light() {
    // BASE's first light is the point light "key".
    let e = scene_in(
        "pbr",
        "[environment]\npreset = \"night\"\n",
    );
    assert!(e.is_ok(), "{e:?}");
    let colored = BASE
        .replace("STYLE", "pbr")
        .replace("intensity = 800.0\n", "intensity = 800.0\ncolor = [255, 0, 0]\n");
    let e = parse_scene_text(&format!("{colored}\n[environment]\npreset = \"night\"\n"), "t").unwrap_err();
    for w in ["[[light]] name = \"key\"", "kind \"point\"", "at [2, 4, 2]", "merged order", "preset's sun colour"] {
        assert!(e.contains(w), "missing {w:?} in: {e}");
    }
}

// ------------------------------------------------------------ post knobs

#[test]
fn bloom_scale_parses_and_defaults_to_natural() {
    let p = ok("[post]\nbloom = true\n");
    assert_eq!(p.post.bloom.unwrap().scale, [1.0, 1.0]);
    let p = ok("[post]\nbloom = true\nbloom_scale = [4.0, 1]\n");
    assert_eq!(p.post.bloom.unwrap().scale, [4.0, 1.0]);
    let c = p.post.bloom_component().unwrap();
    assert_eq!((c.scale.x, c.scale.y), (4.0, 1.0));
    err("[post]\nbloom_scale = [4.0, 1.0]\n", &["bloom_scale is set but bloom is off"]);
    err("[post]\nbloom = true\nbloom_scale = [0.0, 1.0]\n", &["bloom_scale", "> 0"]);
    err("[post]\nbloom = true\nbloom_scale = [4.0]\n", &["bloom_scale"]);
}

#[test]
fn vignette_shape_needs_the_strength_and_positive_values() {
    let p = ok("[post]\nvignette_strength = 0.4\n");
    let v = p.post.vignette_component().unwrap();
    let d = bevy::post_process::effect_stack::Vignette::default();
    assert_eq!((v.radius, v.smoothness, v.roundness), (d.radius, d.smoothness, d.roundness));
    let p = ok("[post]\nvignette_strength = 0.4\nvignette_radius = 0.5\nvignette_smoothness = 2\nvignette_roundness = 1.5\n");
    let v = p.post.vignette_component().unwrap();
    assert_eq!((v.intensity, v.radius, v.smoothness, v.roundness), (0.4, 0.5, 2.0, 1.5));
    for key in ["vignette_radius", "vignette_smoothness", "vignette_roundness"] {
        err(&format!("[post]\n{key} = 0.5\n"), &[key, "vignette is off", "vignette_strength"]);
        err(&format!("[post]\nvignette_strength = 0\n{key} = 0.5\n"), &[key, "vignette is off"]);
        err(&format!("[post]\nvignette_strength = 0.3\n{key} = 0\n"), &[key, "finite and > 0"]);
    }
}

#[test]
fn dof_max_depth_parses_and_defaults_to_infinity() {
    let p = ok("[dof]\nfocal_distance = 2\n");
    assert!(p.dof.max_depth.is_infinite());
    assert!(p.dof.dof_component().unwrap().max_depth.is_infinite());
    let p = ok("[dof]\nfocal_distance = 2\nmax_depth = 6.5\n");
    assert_eq!(p.dof.dof_component().unwrap().max_depth, 6.5);
    err("[dof]\nmax_depth = -1\n", &["[dof] max_depth must be finite and > 0", "-1"]);
}

#[test]
fn new_static_knobs_name_why_they_are_not_animatable() {
    for (target, want) in [
        ("post.bloom_scale", "bloom_scale"),
        ("post.vignette_radius", "vignette shape is fixed"),
        ("dof.max_depth", "max_depth"),
        ("lighting.ambient_brightness", "environment.ambient_brightness track"),
    ] {
        let t = format!(
            "[post]\nbloom = true\nvignette_strength = 0.3\n[dof]\nfocal_distance = 2\n[lighting]\nambient_color = [1, 2, 3]\n[[track]]\nname = \"x\"\nkind = \"param\"\ntarget = \"{target}\"\n[[track.keyframes]]\nframe = 0\nvalue = 1.0\n"
        );
        err(&t, &[want]);
    }
}
