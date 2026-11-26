//! `[[probe]]` validation rules (docs/mechanisms.md "Light probes").
use super::*;

fn image(name: &str) -> String {
    format!("{}/assets/textures/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn scene(style: &str, extra: &str, probes: &str) -> String {
    format!(
        r#"name = "probe-test"
style = "{style}"
duration_frames = 4
width = 64
height = 64
{extra}
[[entity]]
name = "ball"
shape = "sphere"
size = [0.5]
position = [0.0, 0.0, 0.0]
color = [200, 200, 200]

[[camera]]
position = [0.0, 1.0, 4.0]
look_at = [0.0, 0.0, 0.0]

{probes}"#
    )
}

fn reflection(name: &str) -> String {
    format!(
        "[[probe]]\nname = \"{name}\"\nkind = \"reflection\"\npath = \"{}\"\nlayout = \"stack\"\nposition = [0.0, 1.0, 0.0]\nsize = [2.0, 2.0, 2.0]\n",
        image("test-sky-stack.png")
    )
}

fn volume(name: &str) -> String {
    format!(
        "[[probe]]\nname = \"{name}\"\nkind = \"irradiance\"\npath = \"{}\"\nresolution = [1, 1, 1]\nposition = [0.0, 1.0, 0.0]\nsize = [2.0, 2.0, 2.0]\n",
        image("test-irradiance-volume.png")
    )
}

fn err(text: &str) -> String {
    parse_scene_text(text, "test").expect_err("scene must be refused")
}

fn assert_err(text: &str, needle: &str) {
    let e = err(text);
    assert!(e.contains(needle), "expected {needle:?} in: {e}");
}

#[test]
fn file_probes_parse() {
    let s = parse_scene_text(&scene("pbr", "", &(reflection("a") + &volume("b"))), "test").expect("parses");
    assert_eq!(s.probes.len(), 2);
    let r = &s.probes[0];
    assert_eq!(r.kind, ProbeKind::Reflection);
    assert_eq!(r.intensity, 1000.0);
    assert_eq!(r.falloff, [0.0; 3]);
    match r.content.as_ref().expect("file content") {
        ProbeContent::Cubemap(c) => assert!(c.face_size.is_power_of_two()),
        _ => panic!("reflection probe must hold a cubemap"),
    }
    let v = &s.probes[1];
    match v.content.as_ref().expect("file content") {
        // 1 x 2 x 3 texels, Rgba16Float.
        ProbeContent::Volume { resolution, data } => {
            assert_eq!(*resolution, [1, 1, 1]);
            assert_eq!(data.len(), 6 * 8);
        }
        _ => panic!("irradiance probe must hold a volume"),
    }
}

#[test]
fn probes_need_pbr() {
    for style in ["toon", "flat"] {
        assert_err(&scene(style, "", &reflection("a")), "only applies to style \"pbr\"");
    }
}

#[test]
fn unknown_kind_and_keys() {
    assert_err(&scene("pbr", "", &reflection("a").replace("\"reflection\"", "\"sphere\"")), "unknown kind \"sphere\"");
    assert_err(&scene("pbr", "", &(reflection("a") + "radius = 2.0\n")), "radius");
    assert_err(&scene("pbr", "", &reflection("a").replace("kind = \"reflection\"\n", "")), "kind");
}

#[test]
fn names_unique_without_dots() {
    assert_err(&scene("pbr", "", &(reflection("a") + &reflection("a"))), "two probes have this name");
    assert_err(&scene("pbr", "", &reflection("a.b")), "contain no '.'");
}

#[test]
fn ranges_are_checked() {
    assert_err(&scene("pbr", "", &(reflection("a") + "falloff = [0.2, 1.5, 0.0]\n")), "falloff must be in [0, 1]");
    assert_err(&scene("pbr", "", &reflection("a").replace("size = [2.0, 2.0, 2.0]", "size = [2.0, 0.0, 2.0]")), "size must be finite and > 0");
    assert_err(&scene("pbr", "", &(reflection("a") + "intensity = -1.0\n")), "intensity must be finite and >= 0");
}

#[test]
fn kind_specific_keys() {
    assert_err(&scene("pbr", "", &(reflection("a") + "resolution = [2, 2, 2]\n")), "resolution only applies to kind = \"irradiance\"");
    assert_err(&scene("pbr", "", &(volume("a") + "parallax = \"box\"\n")), "only apply to kind = \"reflection\"");
    assert_err(&scene("pbr", "", &(reflection("a") + "parallax = \"none\"\nparallax_size = [3.0, 3.0, 3.0]\n")), "parallax_size needs parallax = \"box\"");
    assert_err(&scene("pbr", "", &volume("a").replace("resolution = [1, 1, 1]\n", "")), "needs resolution");
    assert_err(&scene("pbr", "", &volume("a").replace("[1, 1, 1]", "[2, 1, 1]")), "needs an image of 2 x 6");
}

#[test]
fn file_source_needs_path() {
    let no_path = reflection("a").lines().filter(|l| !l.starts_with("path")).collect::<Vec<_>>().join("\n") + "\n";
    assert_err(&scene("pbr", "", &no_path), "needs path");
}

#[test]
fn at_most_eight_per_kind() {
    let many: String = (0..9).map(|i| reflection(&format!("r{i}"))).collect();
    assert_err(&scene("pbr", "", &many), "Bevy uses at most 8 per view");
    let eight: String = (0..8).map(|i| volume(&format!("v{i}"))).collect();
    parse_scene_text(&scene("pbr", "", &eight), "test").expect("eight volumes parse");
}

#[test]
fn intensity_track_targets_known_probe() {
    let track = "[[track]]\nname = \"fade\"\nkind = \"param\"\ntarget = \"probe.nope.intensity\"\n[[track.keyframes]]\nframe = 0\nvalue = 1.0\n";
    assert_err(&scene("pbr", "", &(reflection("a") + track)), "nope");
    let ok = track.replace("nope", "a");
    parse_scene_text(&scene("pbr", "", &(reflection("a") + &ok)), "test").expect("track on a known probe parses");
    let bad = ok.replace("value = 1.0", "value = -2.0");
    assert_err(&scene("pbr", "", &(reflection("a") + &bad)), "intensity must be finite and >= 0");
}

#[test]
fn volume_next_to_environment_light_warns() {
    let sky = format!(
        "[skybox]\npath = \"{}\"\nenvironment_light = true\n",
        image("test-sky-equirect.png")
    );
    let s = parse_scene_text(&scene("pbr", &sky, &volume("v")), "test").expect("parses: a warning, not an error");
    let w = probe_warnings(&s);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("[skybox] environment_light") && w[0].contains("NO diffuse light"), "{w:?}");
    let s = parse_scene_text(&scene("pbr", "", &(volume("v") + &reflection("r"))), "test").expect("parses");
    assert!(probe_warnings(&s)[0].contains("[[probe]] kind = \"reflection\""));
    let s = parse_scene_text(&scene("pbr", "", &volume("v")), "test").expect("parses");
    assert!(probe_warnings(&s).is_empty());
    let s = parse_scene_text(&scene("pbr", &sky, &reflection("r")), "test").expect("parses");
    assert!(probe_warnings(&s).is_empty());
}

#[test]
fn composes_with_legacy_reflection_probe() {
    let legacy = "[reflections.probe]\npreset = \"sunset\"\n";
    let s = parse_scene_text(&scene("pbr", legacy, &reflection("r")), "test").expect("the two compose");
    assert_eq!(s.probes.len(), 1);
    assert!(s.reflections.probe.is_some());
    let seven: String = (0..7).map(|i| reflection(&format!("r{i}"))).collect();
    parse_scene_text(&scene("pbr", legacy, &seven), "test").expect("7 + the legacy probe = 8");
    let eight: String = (0..8).map(|i| reflection(&format!("r{i}"))).collect();
    assert_err(&scene("pbr", legacy, &eight), "plus [reflections.probe]");
}

// ---- source = "bake" (WP-C2) ----

fn baked(name: &str, kind: &str, extra: &str) -> String {
    let res = if kind == "irradiance" { "resolution = [2, 2, 2]\n" } else { "" };
    format!("[[probe]]\nname = \"{name}\"\nkind = \"{kind}\"\nsource = \"bake\"\nposition = [0.0, 1.0, 0.0]\nsize = [2.0, 2.0, 2.0]\n{res}{extra}")
}

#[test]
fn bake_probes_parse_with_defaults() {
    let s = parse_scene_text(&scene("pbr", "", &(baked("r", "reflection", "") + &baked("v", "irradiance", ""))), "test").expect("parses");
    let r = s.probes[0].bake.expect("bake");
    assert_eq!((r.size, r.frame, r.bounces), (128, 0, 1));
    assert_eq!(s.probes[0].intensity, 1.0);
    assert!(s.probes[0].content.is_none(), "a bake fills content before the render");
    let v = s.probes[1].bake.expect("bake");
    assert_eq!(v.size, 16);
}

#[test]
fn bake_rules() {
    assert_err(&scene("pbr", "", &baked("r", "sphere", "")), "unknown kind");
    assert_err(&scene("pbr", "", &baked("r", "reflection", "").replace("\"bake\"", "\"live\"")), "unknown source \"live\"");
    assert_err(&scene("pbr", "", &baked("r", "reflection", "path = \"x.png\"\n")), "only apply to source = \"file\"");
    assert_err(&scene("pbr", "", &(reflection("a") + "bake_size = 64\n")), "need source = \"bake\"");
    assert_err(&scene("pbr", "", &baked("r", "reflection", "bake_size = 100\n")), "power of two in 16..=512");
    assert_err(&scene("pbr", "", &baked("r", "irradiance", "bake_size = 256\n")), "power of two in 8..=128");
    assert_err(&scene("pbr", "", &baked("r", "reflection", "bake_frame = 4\n")), "outside duration_frames 4");
    assert_err(&scene("pbr", "", &baked("r", "reflection", "bounces = 0\n")), "bounces must be 1..=4");
    assert_err(&scene("pbr", "", &baked("v", "irradiance", "").replace("[2, 2, 2]", "[17, 16, 16]")), "at most 4096 voxels");
}

#[test]
fn bake_budget_wp_h4() {
    // 16^3 = 4096 voxels at the default bake_size 16 is allowed (WP-H4).
    let big = baked("v", "irradiance", "").replace("[2, 2, 2]", "[16, 16, 16]");
    parse_scene_text(&scene("pbr", "", &big), "test").expect("4096 voxels parse");
    // The same volume at bake_size 128: 24576 views x 128^2 texels.
    assert_err(&scene("pbr", "", &baked("v", "irradiance", "bake_size = 128\n").replace("[2, 2, 2]", "[16, 16, 16]")), "texels per bake pass");
    // Two 4096-voxel volumes: 49152 views per pass.
    let two = big.clone() + &big.replace("name = \"v\"", "name = \"w\"");
    assert_err(&scene("pbr", "", &two), "capture views per bake pass");
    // The largest pre-WP-H4 bake (512 voxels at bake_size 128) still fits.
    let old_max = baked("v", "irradiance", "bake_size = 128\n").replace("[2, 2, 2]", "[8, 8, 8]");
    parse_scene_text(&scene("pbr", "", &old_max), "test").expect("512 voxels at 128 parse");
}

#[test]
fn baked_probes_share_frame_and_bounces() {
    let text = scene("pbr", "", &(baked("a", "reflection", "bake_frame = 1\n") + &baked("b", "irradiance", "bake_frame = 2\n")));
    assert_err(&text, "must share bake_frame and bounces");
}

#[test]
fn bake_refuses_history_tables() {
    let text = scene("pbr", "[physics]\n", &baked("r", "reflection", "")).replace(
        "color = [200, 200, 200]\n",
        "color = [200, 200, 200]\n[entity.collider]\nshape = \"ball\"\n[entity.rigid-body]\nkind = \"dynamic\"\n",
    );
    assert_err(&text, "cannot be used with [physics]");
}
