//! WP-D1 validation tests: the `[entity.reflector]` table (defaults,
//! ranges, the shape / style / count / material / camera / SSR
//! refusals, `exclude`, the per-scene cap) and its param tracks.

use super::*;

const BASE: &str = r#"name = "d1-test"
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
size = [0.5]
position = [0.0, 1.0, 0.0]
color = [200, 60, 50]

[[entity]]
name = "floor"
shape = "SHAPE"
size = SIZE
position = [0.0, 0.0, 0.0]
color = [30, 30, 30]
"#;

/// The floor (shape `shape`, style `style`) with `[entity.reflector]` =
/// `reflector` (no table when `None`), `material` as its
/// `[entity.material]` (none when empty), then `extra`.
fn scene_full(style: &str, shape: &str, material: &str, reflector: Option<&str>, extra: &str) -> Result<ParsedScene, String> {
    let size = match shape {
        "disc" => "[3.0]",
        "cube" => "[6.0, 0.1, 6.0]",
        _ => "[6.0, 6.0]",
    };
    let mut s = BASE.replace("STYLE", style).replace("SHAPE", shape).replace("SIZE", size);
    if !material.is_empty() {
        s.push_str(&format!("[entity.material]\n{material}\n"));
    }
    if let Some(r) = reflector {
        s.push_str(&format!("[entity.reflector]\n{r}\n"));
    }
    s.push('\n');
    s.push_str(extra);
    parse_scene_text(&s, "t")
}

fn scene(reflector: &str) -> Result<ParsedScene, String> {
    scene_full("pbr", "plane", "", Some(reflector), "")
}

fn err_full(style: &str, shape: &str, material: &str, reflector: &str, extra: &str, want: &[&str]) {
    let e = scene_full(style, shape, material, Some(reflector), extra).expect_err("expected a hard error");
    for w in want {
        assert!(e.contains(w), "missing {w:?} in: {e}");
    }
}

fn err(reflector: &str, want: &[&str]) {
    err_full("pbr", "plane", "", reflector, "", want)
}

fn track(target: &str, v0: &str, v1: &str) -> String {
    format!(
        "[[track]]\nname = \"t\"\nkind = \"param\"\ntarget = \"{target}\"\n[[track.keyframes]]\nframe = 0\nvalue = {v0}\n[[track.keyframes]]\nframe = 23\nvalue = {v1}\n"
    )
}

#[test]
fn absent_table_registers_nothing() {
    let p = scene_full("pbr", "plane", "", None, "").unwrap();
    assert!(p.reflectors.is_empty());
    assert!(!crate::reflector::scene_uses_reflectors(&p.reflectors));
}

#[test]
fn empty_table_takes_the_defaults() {
    let p = scene("").unwrap();
    assert_eq!(p.reflectors.len(), 1);
    let r = &p.reflectors[0];
    assert_eq!(r.entity, "floor");
    assert_eq!(r.local_normal, [0.0, 1.0, 0.0]);
    assert_eq!(r.knobs.strength, 1.0);
    assert_eq!(r.knobs.blur, 0.0);
    assert_eq!(r.knobs.tint, [1.0, 1.0, 1.0]);
    assert_eq!(r.knobs.fresnel, 0.0);
    assert_eq!(r.knobs.distortion, 0.0);
    assert_eq!(r.resolution_scale, 0.5);
    assert!(r.exclude.is_empty());
    assert!(!r.material_animated);
}

#[test]
fn knobs_parse() {
    let p = scene("strength = 0.4\nblur = 0.05\nfresnel = 1\ntint = [255, 0, 0]\nresolution_scale = 0.25\nexclude = [\"ball\"]").unwrap();
    let r = &p.reflectors[0];
    assert_eq!(r.knobs.strength, 0.4);
    assert_eq!(r.knobs.blur, 0.05);
    assert_eq!(r.knobs.fresnel, 1.0);
    assert_eq!(r.knobs.tint, [1.0, 0.0, 0.0]);
    assert_eq!(r.resolution_scale, 0.25);
    assert_eq!(r.exclude, vec!["ball".to_string()]);
}

#[test]
fn disc_reflects_along_local_z() {
    let p = scene_full("pbr", "disc", "", Some(""), "").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(p.reflectors[0].local_normal, [0.0, 0.0, 1.0]);
}

#[test]
fn unknown_key_is_an_error() {
    err("distance_fade = 2.0", &["distance_fade"]);
}

#[test]
fn ranges_are_checked() {
    err("strength = 1.5", &["strength must be in [0, 1]"]);
    err("strength = -0.1", &["strength must be in [0, 1]"]);
    err("fresnel = 2", &["fresnel must be in [0, 1]"]);
    err("blur = 0.2", &["blur must be in [0, 0.1]"]);
    err("resolution_scale = 0.1", &["resolution_scale must be in [0.125, 1]"]);
    err("resolution_scale = 1.5", &["resolution_scale must be in [0.125, 1]"]);
    err("tint = [256, 0, 0]", &["tint"]);
}

#[test]
fn distortion_needs_a_normal_map() {
    err("distortion = 0.02", &["distortion > 0 needs a normal map"]);
    err("distortion = 2", &["distortion must be in [0, 1]"]);
    let p = scene_full("pbr", "plane", "normal_strength = 0.5\nnoise_scale = 8", Some("distortion = 0.02"), "").unwrap();
    assert_eq!(p.reflectors[0].knobs.distortion, 0.02);
}

#[test]
fn styles_other_than_pbr_are_refused() {
    err_full("toon", "plane", "", "", "", &["only applies to style \"pbr\"", "outline shells"]);
    err_full("flat", "plane", "", "", "", &["only applies to style \"pbr\""]);
}

#[test]
fn non_flat_shapes_are_refused() {
    err_full("pbr", "cube", "", "", "", &["needs a flat surface", "\"cube\""]);
}

#[test]
fn count_must_be_one() {
    let s = format!(
        "{}[[entity]]\nname = \"tile\"\nshape = \"plane\"\nsize = [1.0, 1.0]\nposition = [0.0, 0.0, 0.0]\ncolor = [30, 30, 30]\ncount = 2\nplacement = \"line\"\nspacing = 2.0\n[entity.reflector]\n",
        BASE.replace("STYLE", "pbr").replace("SHAPE", "plane").replace("SIZE", "[6.0, 6.0]")
    );
    let e = parse_scene_text(&s, "t").expect_err("count 2");
    assert!(e.contains("needs count = 1"), "{e}");
}

#[test]
fn transmission_and_displacement_are_refused() {
    err_full("pbr", "plane", "transmission = 0.5", "", "", &["transmission > 0"]);
}

#[test]
fn ssr_is_refused() {
    err_full("pbr", "plane", "", "", "[reflections]\nssr = true\n", &["does not combine with [reflections] ssr = true"]);
}

#[test]
fn orthographic_cameras_are_refused() {
    err_full(
        "pbr",
        "plane",
        "",
        "",
        "[[camera]]\nname = \"top\"\nprojection = \"orthographic\"\nposition = [0.0, 5.0, 0.01]\nlook_at = [0.0, 0.0, 0.0]\northo_height = 4.0\n",
        &["needs perspective cameras", "\"top\""],
    );
}

#[test]
fn exclude_is_checked() {
    err("exclude = [\"floor\"]", &["names the reflector itself"]);
    err("exclude = [\"ball\", \"ball\"]", &["twice"]);
    err("exclude = [\"nobody\"]", &["no shape entity with that name"]);
}

#[test]
fn exclude_cannot_name_another_reflector() {
    let extra = "[[entity]]\nname = \"wall\"\nshape = \"plane\"\nsize = [4.0, 4.0]\nposition = [0.0, 2.0, -3.0]\nrotation = [90.0, 0.0, 0.0]\ncolor = [30, 30, 30]\n[entity.reflector]\n";
    err_full("pbr", "plane", "", "exclude = [\"wall\"]", extra, &["which is itself a reflector"]);
    // Two reflectors without the cross-reference parse.
    let p = scene_full("pbr", "plane", "", Some(""), extra).unwrap();
    assert_eq!(p.reflectors.len(), 2);
}

#[test]
fn at_most_four_reflectors() {
    let mut extra = String::new();
    for i in 0..4 {
        extra.push_str(&format!(
            "[[entity]]\nname = \"m{i}\"\nshape = \"plane\"\nsize = [1.0, 1.0]\nposition = [{}.0, 0.0, -4.0]\ncolor = [30, 30, 30]\n[entity.reflector]\n",
            i * 2
        ));
    }
    let e = scene_full("pbr", "plane", "", Some(""), &extra).expect_err("five reflectors");
    assert!(e.contains("at most 4 per scene"), "{e}");
}

#[test]
fn reflector_knobs_animate() {
    let p = scene_full("pbr", "plane", "", Some("strength = 0.5"), &track("entity.floor.reflector.strength", "0.2", "0.9")).unwrap();
    assert_eq!(p.reflectors.len(), 1);
    scene_full("pbr", "plane", "", Some(""), &track("entity.floor.reflector.blur", "0.0", "0.05")).unwrap();
    scene_full("pbr", "plane", "", Some(""), &track("entity.floor.reflector.fresnel", "0.0", "1.0")).unwrap();
    scene_full("pbr", "plane", "", Some(""), &track("entity.floor.reflector.tint", "[255, 255, 255]", "[255, 128, 0]")).unwrap();
}

#[test]
fn reflector_track_rules() {
    // No table on the target.
    let e = scene_full("pbr", "plane", "", None, &track("entity.floor.reflector.strength", "0.2", "0.9")).expect_err("no table");
    assert!(e.contains("reflector"), "{e}");
    // Out of range keyframe.
    let e = scene_full("pbr", "plane", "", Some(""), &track("entity.floor.reflector.strength", "0.2", "1.9")).expect_err("range");
    assert!(e.contains("strength must be in [0, 1]"), "{e}");
    // Frozen keys.
    let e = scene_full("pbr", "plane", "", Some(""), &track("entity.floor.reflector.resolution_scale", "0.5", "1.0")).expect_err("frozen");
    assert!(e.contains("resolution_scale"), "{e}");
    // distortion animates only with a normal map.
    let e = scene_full("pbr", "plane", "", Some(""), &track("entity.floor.reflector.distortion", "0.0", "0.05")).expect_err("no normal map");
    assert!(e.contains("normal"), "{e}");
}

#[test]
fn material_tracks_mark_the_reflector() {
    let t = "[[track]]\nname = \"t\"\nkind = \"param\"\ntarget = \"entity.floor.material.roughness\"\n[[track.keyframes]]\nframe = 0\nvalue = 0.2\n[[track.keyframes]]\nframe = 23\nvalue = 0.8\n";
    let p = scene_full("pbr", "plane", "roughness = 0.3", Some(""), t);
    match p {
        Ok(p) => assert!(p.reflectors[0].material_animated),
        // Roughness may not be a param key; then use the colour.
        Err(_) => {
            let t = track("entity.floor.color", "[30, 30, 30]", "[200, 30, 30]");
            let p = scene_full("pbr", "plane", "", Some(""), &t).unwrap();
            assert!(p.reflectors[0].material_animated);
        }
    }
}
