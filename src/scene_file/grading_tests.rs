//! WP-B1 validation tests: `[color-grading]`, `[[camera]]` exposure,
//! `[post] lens_distortion_*`, `[aa] sharpening_*`, their param tracks
//! and the cross-table rules (tonemapping, styles, exr, transparent
//! background, DoF aperture).

use super::*;

const BASE: &str = r#"name = "b1-test"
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

fn err_in(style: &str, extra: &str, want: &[&str]) {
    let e = scene_in(style, extra).expect_err("expected a hard error");
    for w in want {
        assert!(e.contains(w), "missing {w:?} in: {e}");
    }
}

fn err(extra: &str, want: &[&str]) {
    err_in("pbr", extra, want)
}

/// One param track, keys at frames 0 and 23.
fn track(name: &str, target: &str, v0: &str, v1: &str) -> String {
    format!(
        "[[track]]\nname = \"{name}\"\nkind = \"param\"\ntarget = \"{target}\"\n[[track.keyframes]]\nframe = 0\nvalue = {v0}\n[[track.keyframes]]\nframe = 23\nvalue = {v1}\n"
    )
}

// ---------------------------------------------------------------- defaults

#[test]
fn absent_keys_change_nothing() {
    let p = scene("").unwrap();
    assert!(p.post.color_grading.is_none());
    assert!(p.post.lens_distortion.is_none());
    assert!(p.aa.cas.is_none());
    assert!(p.cameras.is_empty());
    // A [[camera]] without exposure keys does not touch Exposure.
    let p = scene("[[camera]]\nfocal_length = 35.0\n").unwrap();
    assert!(!p.cameras[0].uses_exposure());
    // Strength / intensity 0 is "off", exactly like absent.
    let p = scene("[post]\nlens_distortion_intensity = 0.0\n[aa]\nsharpening_strength = 0.0\n").unwrap();
    assert!(p.post.lens_distortion.is_none());
    assert!(p.aa.cas.is_none());
}

// ---------------------------------------------------------------- grading

#[test]
fn color_grading_resolves_with_bevy_defaults_and_names() {
    let p = scene(
        "[color-grading]\nexposure = 0.5\ntemperature = 0.02\ntint = -0.01\nhue = -0.5\npost_saturation = 1.2\nmidtones_range = [0.1, 0.8]\n[color-grading.shadows]\nlift = -0.02\n[color-grading.highlights]\ngain = 1.1\ngamma = 0.9\n",
    )
    .unwrap();
    let g = p.post.color_grading.as_ref().unwrap();
    assert_eq!(g.global.exposure, 0.5);
    assert_eq!(g.global.temperature, 0.02);
    assert_eq!(g.global.tint, -0.01);
    // Negative hue normalised into [0, 2 pi).
    assert!((g.global.hue - (std::f32::consts::TAU - 0.5)).abs() < 1e-6);
    assert_eq!(g.global.post_saturation, 1.2);
    assert_eq!(g.global.midtones_range, 0.1..0.8);
    assert_eq!(g.shadows.lift, -0.02);
    assert_eq!(g.highlights.gain, 1.1);
    assert_eq!(g.highlights.gamma, 0.9);
    // Untouched section = Bevy's default.
    assert_eq!(g.midtones, ColorGradingSection::default());
    // An empty table is identity grading (and still opts in).
    let p = scene("[color-grading]\n").unwrap();
    assert_eq!(p.post.color_grading, Some(ColorGrading::default()));
}

#[test]
fn color_grading_range_errors() {
    err("[color-grading]\nexposure = inf\n", &["[color-grading] exposure must be finite"]);
    err("[color-grading]\npost_saturation = -0.1\n", &["post_saturation must be finite and >= 0"]);
    err("[color-grading.midtones]\nsaturation = -1.0\n", &["midtones.saturation must be finite and >= 0"]);
    err("[color-grading.shadows]\ncontrast = -1.0\n", &["shadows.contrast must be finite and >= 0"]);
    err("[color-grading.highlights]\ngamma = 0.0\n", &["highlights.gamma must be finite and > 0"]);
    err("[color-grading.highlights]\ngain = -2.0\n", &["highlights.gain must be finite and >= 0"]);
    err("[color-grading]\nmidtones_range = [0.7, 0.2]\n", &["midtones_range must be [low, high] with 0 <= low < high"]);
    err("[color-grading]\nmidtones_range = [-0.1, 0.2]\n", &["0 <= low < high"]);
    err("[color-grading]\ntint = -0.4\n", &["is not a valid white"]);
    err("[color-grading]\ntemperature = 0.4\n", &["is not a valid white"]);
    err("[color-grading]\nsaturation = 0.5\n", &["unknown field `saturation`"]);
    err("[color-grading.shadows]\nexposure = 0.5\n", &["unknown field `exposure`"]);
    err("[color-grading]\nenabled = false\nexposure = 1.0\n", &["enabled = false contradicts"]);
    // enabled = false alone = off.
    assert!(scene("[color-grading]\nenabled = false\n").unwrap().post.color_grading.is_none());
}

#[test]
fn white_balance_rule_matches_bevy_matrix() {
    // Accepted values give a finite balance matrix in Bevy's own
    // conversion; the boundary is where it stops being one.
    for (t, n) in [(0.0, 0.0), (0.1, 0.0), (-0.1, 0.05), (0.2, -0.2)] {
        assert!(white_balance_check("t", t, n).is_ok(), "{t} {n}");
        let mut g = ColorGrading::default();
        g.global.temperature = t;
        g.global.tint = n;
        let u = bevy::render::view::ColorGradingUniform::from(g);
        assert!(u.balance.is_finite(), "{t} {n}");
    }
    assert!(white_balance_check("t", 0.0, -0.33).is_err());
    assert!(white_balance_check("t", 0.32, 0.0).is_err());
}

#[test]
fn color_grading_needs_a_tonemapper_and_png() {
    err(
        "[post]\ntonemapping = \"none\"\n[color-grading]\nexposure = 1.0\n",
        &["[color-grading] needs a tonemapper", "tonemapping = \"none\""],
    );
    // Every enabled tonemapper grades.
    for t in ["linear", "reinhard", "aces-fitted", "agx", "tony-mc-mapface", "blender-filmic", "khronos-pbr-neutral"] {
        scene(&format!("[post]\ntonemapping = \"{t}\"\n[color-grading]\nexposure = 1.0\n")).expect(t);
    }
    err(
        "[output]\nformat = \"exr\"\n[color-grading]\nexposure = 1.0\n",
        &["format = \"exr\"", "[color-grading]"],
    );
    scene("[output]\nformat = \"png16\"\n[color-grading]\nexposure = 1.0\n").expect("png16 grades");
}

#[test]
fn color_grading_works_in_every_style() {
    for style in ["pbr", "toon", "flat", "wire"] {
        let p = scene_in(style, "[color-grading.midtones]\nsaturation = 0.0\n").expect(style);
        assert!(p.post.color_grading.is_some());
    }
}

#[test]
fn color_grading_transparent_background_rule() {
    err(
        "[output]\ntransparent_background = true\n[color-grading.shadows]\nlift = 0.05\n",
        &["transparent_background", "shadows.lift"],
    );
    err(
        "[output]\ntransparent_background = true\n[color-grading.midtones]\ncontrast = 0.8\n",
        &["midtones.contrast"],
    );
    // Black stays black under exposure / saturation / gain / hue.
    scene("[output]\ntransparent_background = true\n[color-grading]\nexposure = 1.0\nhue = 1.0\n[color-grading.midtones]\nsaturation = 0.2\ngain = 1.3\n")
        .expect("black-preserving grading");
    err(
        &format!(
            "[output]\ntransparent_background = true\n[color-grading.highlights]\ngain = 1.05\n{}",
            track("l", "color-grading.highlights.lift", "0.0", "0.1")
        ),
        &["highlights.lift (track \"l\")"],
    );
}

#[test]
fn color_grading_tracks_bind_and_check() {
    let p = scene(&format!(
        "[color-grading]\nhue = 0.1\n[color-grading.shadows]\nsaturation = 0.9\n{}{}{}",
        track("e", "color-grading.exposure", "0.0", "1.5"),
        track("h", "color-grading.hue", "0.1", "3.0"),
        track("s", "color-grading.midtones.saturation", "1.0", "0.2"),
    ))
    .expect("grading tracks");
    assert_eq!(p.params.len(), 3);
    assert_eq!(p.params[2].prop, crate::scene_file::params::ParamProp::GradingSection(1, 0));
    // No table: the track has nothing to drive.
    err(&track("e", "color-grading.exposure", "0.0", "1.0"), &["there is no [color-grading] table"]);
    // Range at every frame.
    err(
        &format!("[color-grading]\n{}", track("g", "color-grading.highlights.gamma", "1.0", "0.0")),
        &["highlights.gamma must be finite and > 0"],
    );
    // Frozen keys.
    err(
        &format!("[color-grading]\n{}", track("m", "color-grading.midtones_range", "0.2", "0.3")),
        &["`midtones_range` is not animatable"],
    );
    err(&format!("[color-grading]\n{}", track("x", "color-grading.shadows.wobble", "1.0", "2.0")), &["`shadows.wobble` is not a property"]);
}

#[test]
fn color_grading_pipeline_variant_must_not_switch() {
    // Hue 0 -> 1: the HUE_ROTATE variant switches on after frame 0.
    err(
        &format!("[color-grading]\n{}", track("h", "color-grading.hue", "0.0", "1.0")),
        &["hue rotation switches on at frame 1", "track \"h\""],
    );
    // Sections: every value at its default on frame 0 (static table
    // has none), not afterwards.
    err(
        &format!("[color-grading]\n{}", track("s", "color-grading.shadows.saturation", "1.0", "0.0")),
        &["sectional grading switches on at frame 1"],
    );
    // ...unless another section value keeps the variant on throughout.
    scene(&format!(
        "[color-grading.highlights]\ngain = 1.05\n{}",
        track("s", "color-grading.shadows.saturation", "1.0", "0.0")
    ))
    .expect("sections stay on");
    // White balance: tint moves away from 0 while temperature is 0.
    err(
        &format!("[color-grading]\n{}", track("t", "color-grading.tint", "0.0", "0.05")),
        &["white balance switches on"],
    );
    scene(&format!("[color-grading]\ntemperature = 0.01\n{}", track("t", "color-grading.tint", "0.0", "0.05")))
        .expect("temperature keeps white balance on");
    // Exposure and post_saturation select no variant.
    scene(&format!(
        "[color-grading]\n{}{}",
        track("e", "color-grading.exposure", "0.0", "2.0"),
        track("p", "color-grading.post_saturation", "1.0", "0.0"),
    ))
    .expect("no variant knobs");
    // White point checked with both animated values at each frame.
    err(
        &format!("[color-grading]\ntemperature = 0.01\n{}", track("t", "color-grading.tint", "0.0", "-0.4")),
        &["is not a valid white", "at frame"],
    );
}

// ---------------------------------------------------------------- exposure

#[test]
fn camera_exposure_forms() {
    let p = scene("[[camera]]\nev100 = 12.0\n").unwrap();
    let c = &p.cameras[0];
    assert!(c.uses_exposure() && !c.uses_physical());
    assert_eq!(c.exposure_at(&p.timeline, 0, None).ev100, 12.0);
    // Physical form through Bevy's own formula; unset fields take
    // Bevy's PhysicalCameraParameters defaults.
    let p = scene("[[camera]]\naperture_f_stops = 16.0\n").unwrap();
    let e = p.cameras[0].exposure_at(&p.timeline, 0, None).ev100;
    let want = bevy::camera::PhysicalCameraParameters { aperture_f_stops: 16.0, ..Default::default() }.ev100();
    assert_eq!(e, want);
    // log2(16^2 * 100 / (1/125 * 100)) = log2(32000).
    assert!((e - 32000f32.log2()).abs() < 1e-4, "{e}");
    // No exposure key: Bevy's default 9.7.
    let p = scene("[[camera]]\nroll = 3.0\n").unwrap();
    assert_eq!(p.cameras[0].exposure_at(&p.timeline, 0, None).ev100, bevy::camera::Exposure::EV100_BLENDER);
}

#[test]
fn camera_exposure_errors() {
    err("[[camera]]\nev100 = 10.0\naperture_f_stops = 2.8\n", &["`ev100` and `aperture_f_stops` both set the exposure"]);
    err("[[camera]]\nev100 = nan\n", &["ev100 must be finite"]);
    err("[[camera]]\nshutter_speed_s = 0.0\n", &["shutter_speed_s must be finite and > 0"]);
    err("[[camera]]\nsensitivity_iso = -100.0\n", &["sensitivity_iso must be finite and > 0"]);
    err("[[camera]]\nexposure = 1.0\n", &["unknown field `exposure`"]);
    // Track vs static of the other form.
    err(
        &format!("[[camera]]\nev100 = 10.0\n{}", track("a", "camera.aperture_f_stops", "2.0", "4.0")),
        &["static `ev100` and track \"a\" (aperture_f_stops) both set the exposure"],
    );
    err(
        &format!("[[camera]]\nshutter_speed_s = 0.01\n{}", track("e", "camera.ev100", "9.0", "11.0")),
        &["track \"e\" (ev100) and static `shutter_speed_s`"],
    );
    err(
        &format!("[[camera]]\n{}", track("e", "camera.ev100", "9.0", "inf")),
        &["ev100 must be finite"],
    );
}

#[test]
fn camera_exposure_tracks_add_the_camera_system() {
    let p = scene(&track("e", "camera.ev100", "9.0", "12.0")).unwrap();
    assert_eq!(p.cameras.len(), 1);
    let c = &p.cameras[0];
    assert_eq!(c.ev100_track.as_deref(), Some("e"));
    assert_eq!(c.exposure_at(&p.timeline, 23, None).ev100, 12.0);
    let p = scene(&format!("[[camera]]\nsensitivity_iso = 400.0\n{}", track("a", "camera.aperture_f_stops", "1.4", "8.0"))).unwrap();
    let c = &p.cameras[0];
    let want = bevy::camera::PhysicalCameraParameters { aperture_f_stops: 8.0, sensitivity_iso: 400.0, ..Default::default() }.ev100();
    assert_eq!(c.exposure_at(&p.timeline, 23, None).ev100, want);
}

#[test]
fn camera_exposure_styles() {
    err_in("wire", "[[camera]]\nev100 = 12.0\n", &["style \"wire\" is unlit"]);
    err_in("wire", &track("e", "camera.ev100", "9.0", "12.0"), &["style \"wire\" is unlit"]);
    // Toon / flat: exposure only reaches their scene light loop, so it
    // switches the loop on.
    for style in ["toon", "flat"] {
        let p = scene_in(style, "[[camera]]\nev100 = 12.0\n").expect(style);
        assert!(p.style_params.light_loop, "{style}");
        err_in(
            style,
            "[style-params]\nlights = \"key\"\n[[camera]]\nev100 = 12.0\n",
            &["lights = \"key\"", "sets an exposure"],
        );
    }
    // pbr: no light loop involved.
    assert!(!scene("[[camera]]\nev100 = 12.0\n").unwrap().style_params.light_loop);
}

#[test]
fn physical_aperture_drives_dof() {
    err(
        "[[camera]]\naperture_f_stops = 2.8\n[dof]\nfocal_distance = 3.0\naperture_f_stops = 1.4\n",
        &["[dof] aperture_f_stops is set, but a [[camera]] uses the physical exposure form"],
    );
    err(
        &format!("[[camera]]\naperture_f_stops = 2.8\n[dof]\nfocal_distance = 3.0\n{}", track("d", "dof.aperture_f_stops", "1.0", "2.0")),
        &["animates dof.aperture_f_stops", "physical exposure form"],
    );
    let p = scene("[[camera]]\naperture_f_stops = 2.8\n[dof]\nfocal_distance = 3.0\n").unwrap();
    let sc = crate::scene_camera::SceneCameras::build(p.cameras.clone(), &p.timeline, p.dof.sensor_height)
        .with_dof_aperture(p.dof.aperture_f_stops);
    assert!(sc.physical_dof && sc.exposure_any);
    // ev100 form leaves [dof] aperture alone.
    scene("[[camera]]\nev100 = 11.0\n[dof]\nfocal_distance = 3.0\naperture_f_stops = 1.4\n").expect("ev100 + dof aperture");
}

// ---------------------------------------------------------------- lens distortion

#[test]
fn lens_distortion_resolves_and_errors() {
    let p = scene("[post]\nlens_distortion_intensity = -0.3\nlens_distortion_scale = 1.2\nlens_distortion_multiplier = [1.0, 0.5]\nlens_distortion_center = [0.4, 0.5]\nlens_distortion_edge_curvature = 0.2\n").unwrap();
    let l = p.post.lens_distortion_component().unwrap();
    assert_eq!((l.intensity, l.scale, l.edge_curvature), (-0.3, 1.2, 0.2));
    assert_eq!(l.multiplier, Vec2::new(1.0, 0.5));
    assert_eq!(l.center, Vec2::new(0.4, 0.5));
    // Defaults are Bevy's.
    let p = scene("[post]\nlens_distortion_intensity = 0.5\n").unwrap();
    let l = p.post.lens_distortion_component().unwrap();
    let d = LensDistortion::default();
    assert_eq!((l.scale, l.multiplier, l.center, l.edge_curvature), (d.scale, d.multiplier, d.center, d.edge_curvature));
    err("[post]\nlens_distortion_scale = 1.2\n", &["lens_distortion_scale is set but lens_distortion_intensity is off"]);
    err("[post]\nlens_distortion_intensity = 0.00005\n", &["|intensity| > 1e-4"]);
    err("[post]\nlens_distortion_intensity = 0.5\nlens_distortion_scale = 0.0\n", &["lens_distortion_scale must be finite and > 0"]);
    err("[post]\nlens_distortion_intensity = 0.5\nlens_distortion_multiplier = [0.0, 0.0]\n", &["not both 0"]);
    err("[post]\nlens_distortion_intensity = 0.5\nlens_distortion_center = [1.5, 0.5]\n", &["each in [0, 1]"]);
    err("[post]\nlens_distortion_intensity = 0.5\nlens_distortion_edge_curvature = nan\n", &["lens_distortion_edge_curvature must be finite"]);
    err("[post]\nlens_distortion_intensity = 0.5\n[output]\ntransparent_background = true\n", &["[post] lens_distortion"]);
    // Pre-tonemap effect: exr keeps it.
    scene("[post]\nlens_distortion_intensity = 0.5\n[output]\nformat = \"exr\"\n").expect("exr + lens distortion");
}

#[test]
fn lens_distortion_tracks() {
    // Animated frames may cross 0 (Bevy then skips the effect on that
    // frame: the undistorted image).
    scene(&format!(
        "[post]\nlens_distortion_intensity = 0.3\n{}{}",
        track("i", "post.lens_distortion_intensity", "0.3", "-0.3"),
        track("s", "post.lens_distortion_scale", "1.0", "1.3"),
    ))
    .expect("lens tracks");
    err(&track("i", "post.lens_distortion_intensity", "0.3", "0.5"), &["lens distortion is off"]);
    err(
        &format!("[post]\nlens_distortion_intensity = 0.3\n{}", track("s", "post.lens_distortion_scale", "1.0", "0.0")),
        &["lens_distortion_scale must be finite and > 0"],
    );
    err(
        &format!("[post]\nlens_distortion_intensity = 0.3\n{}", track("c", "post.lens_distortion_center", "0.5", "0.6")),
        &["`lens_distortion_center` is not animatable"],
    );
}

// ---------------------------------------------------------------- sharpening

#[test]
fn sharpening_resolves_and_errors() {
    let p = scene("[aa]\nsharpening_strength = 0.8\nsharpening_denoise = true\n").unwrap();
    let c = p.aa.cas_component().unwrap();
    assert!(c.enabled && c.denoise);
    assert_eq!(c.sharpening_strength, 0.8);
    err("[aa]\nsharpening_strength = 1.5\n", &["sharpening_strength must be finite and in (0, 1]"]);
    err("[aa]\nsharpening_strength = -0.1\n", &["sharpening_strength must be finite and in (0, 1]"]);
    err("[aa]\nsharpening_denoise = true\n", &["sharpening_denoise is set but sharpening_strength is off"]);
    err("[aa]\nsharpening = 0.5\n", &["unknown field `sharpening`"]);
    err("[aa]\nsharpening_strength = 0.5\n[output]\nformat = \"exr\"\n", &["sharpening_strength (contrast adaptive sharpening runs after tonemapping)"]);
    err("[aa]\nsharpening_strength = 0.5\n[output]\ntransparent_background = true\n", &["[aa] sharpening_strength"]);
    // Works with FXAA and in every style.
    for style in ["pbr", "toon", "flat", "wire"] {
        scene_in(style, "[aa]\nmsaa = 0\nfxaa = true\nsharpening_strength = 0.5\n").expect(style);
    }
}

#[test]
fn sharpening_tracks() {
    scene(&format!("[aa]\nsharpening_strength = 0.2\n{}", track("s", "aa.sharpening_strength", "0.2", "1.0"))).expect("cas track");
    err(&track("s", "aa.sharpening_strength", "0.2", "1.0"), &["sharpening is off"]);
    err(
        &format!("[aa]\nsharpening_strength = 0.2\n{}", track("s", "aa.sharpening_strength", "0.2", "0.0")),
        &["sharpening_strength must be finite and in (0, 1]"],
    );
    // The rest of [aa] stays frozen.
    err(
        &format!("[aa]\nsharpening_strength = 0.2\n{}", track("m", "aa.msaa", "0.0", "4.0")),
        &["`msaa` is not animatable"],
    );
}

// WP-J2: `[color-grading.channels]`.

#[test]
fn channels_parse_and_default_off() {
    let s = scene("[color-grading]\n[color-grading.channels]\nlift = [0, 0.01, 0.05]\ngain = [1.1, 1, 0.9]\n").expect("parses");
    let c = s.post.channel_grade.expect("channel grade");
    assert_eq!(c.lift, [0.0, 0.01, 0.05]);
    assert_eq!(c.gamma, [1.0; 3]);
    assert_eq!(c.gain, [1.1, 1.0, 0.9]);
    assert!(s.post.color_grading.is_some());
    let s = scene("[color-grading]\nexposure = 0.5\n").expect("parses");
    assert!(s.post.channel_grade.is_none(), "no channel pass without the table");
}

#[test]
fn channels_refusals() {
    err_in("pbr", "[color-grading]\n[color-grading.channels]\n", &["identity", "do nothing"]);
    err_in("pbr", "[color-grading]\n[color-grading.channels]\ngain = [1, 1, 1]\n", &["identity"]);
    err_in("pbr", "[color-grading]\n[color-grading.channels]\ngain = [1, 5, 1]\n", &["gain g = 5", "[0, 4]"]);
    err_in("pbr", "[color-grading]\n[color-grading.channels]\nlift = [0.6, 0, 0]\n", &["lift r = 0.6"]);
    err_in("pbr", "[color-grading]\n[color-grading.channels]\ngamma = [0, 1, 1]\n", &["gamma r = 0"]);
    err_in("pbr", "[color-grading]\n[color-grading.channels]\ngamma = [1, 1]\n", &[]);
    err_in("pbr", "[color-grading]\n[color-grading.channels]\nlift = [0, 0, 0, 0]\n", &[]);
    err_in("pbr", "[color-grading]\n[color-grading.channels]\nslope = [1, 1, 1]\n", &["unknown field"]);
    err_in("pbr", "[color-grading]\nenabled = false\n[color-grading.channels]\ngain = [1.1, 1, 1]\n", &["enabled = false"]);
    err_in(
        "pbr",
        "[output]\ntransparent_background = true\n\n[color-grading]\n[color-grading.channels]\nlift = [0, 0, 0.05]\n",
        &["channels.lift"],
    );
}
