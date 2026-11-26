use super::*;

const SKELETON: &str = r#"name = "spot-volumetric-test"
style = "pbr"
duration_frames = 1
width = 640
height = 360

[environment]
preset = "night"

[volumetrics]
density = 0.35

[[light]]
kind = "spot"
position = [0.0, 5.5, 0.0]
direction = [0.0, -1.0, 0.0]
intensity = 250000.0
volumetric = true
"#;

const COOKIE_LIGHT: &str = r#"
[[light]]
kind = "point"
position = [0.0, 3.0, 0.0]
intensity = 6000.0
count = COUNT
placement = "ring"
ring_radius = 2.0

[light.cookie]
resolution = 64

[light.cookie.pattern]
kind = "grid"
cells = [4, 4]
resolution = 64
"#;

fn cookie_rows(rows: usize, count: usize) -> String {
    let mut text = String::from(
        "name = \"cookie-cap-test\"\nstyle = \"pbr\"\nduration_frames = 1\nwidth = 640\nheight = 360\n",
    );
    for _ in 0..rows {
        let row = COOKIE_LIGHT.replace("COUNT", &count.to_string());
        // `placement` needs count > 1.
        let row = if count > 1 { row } else { row.replace("placement = \"ring\"\nring_radius = 2.0\n", "") };
        text.push_str(&row);
    }
    text
}

#[test]
fn eight_distinct_cookies_parse() {
    // Instances of one row share one cookie: 8 rows of 2 is 8 cookies.
    let scene = parse_scene_text(&cookie_rows(8, 2), "test").expect("8 cookies parse");
    assert_eq!(scene.lights.len(), 16);
    let scene = parse_scene_text(&cookie_rows(1, 12), "test").expect("one shared cookie");
    assert_eq!(scene.lights.len(), 12);
}

#[test]
fn nine_distinct_cookies_error() {
    let err = parse_scene_text(&cookie_rows(9, 1), "test").unwrap_err();
    assert!(err.contains("9 distinct light cookies, more than 8"), "unexpected error: {err}");
}

#[test]
fn spot_rows_over_shadow_cap_error() {
    let text = SKELETON.replace(
        "volumetric = true\n",
        "volumetric = true\ncount = 17\nplacement = \"line\"\nstep = [0.2, 0.0, 0.0]\n",
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("17 spot lights would each render a shadow map"), "unexpected error: {err}");
    let ok = SKELETON.replace(
        "volumetric = true\n",
        "volumetric = true\ncount = 16\nplacement = \"line\"\nstep = [0.2, 0.0, 0.0]\n",
    );
    assert_eq!(parse_scene_text(&ok, "test").expect("16 spots parse").lights.len(), 16);
}

#[test]
fn spot_volumetric_parses() {
    let scene = parse_scene_text(SKELETON, "test").expect("skeleton parses");
    assert_eq!(scene.lights.len(), 1);
    assert!(scene.lights[0].volumetric);
}

#[test]
fn volumetric_jitter_parses_and_defaults_off() {
    let scene = parse_scene_text(SKELETON, "test").expect("skeleton parses");
    assert_eq!(scene.volumetrics.as_ref().expect("table").jitter, 0.0);
    let text = SKELETON.replace("[volumetrics]\ndensity = 0.35\n", "[volumetrics]\ndensity = 0.35\njitter = 0.5\n");
    let scene = parse_scene_text(&text, "test").expect("jitter parses");
    assert_eq!(scene.volumetrics.as_ref().expect("table").jitter, 0.5);
    for (val, want) in [
        ("0.0", "jitter = 0 is the default"),
        ("1.5", "jitter = 1.5 is out of range"),
        ("-0.2", "jitter = -0.2 is out of range"),
    ] {
        let text = SKELETON.replace(
            "[volumetrics]\ndensity = 0.35\n",
            &format!("[volumetrics]\ndensity = 0.35\njitter = {val}\n"),
        );
        let err = parse_scene_text(&text, "test").unwrap_err();
        assert!(err.contains(want), "jitter = {val}: {err}");
    }
    // `enabled = false` is the table's off switch: like its sibling keys
    // (density, step_count, ...) jitter is then kept, not validated, so
    // the table can be toggled without editing it.
    let text = SKELETON.replace(
        "[volumetrics]\ndensity = 0.35\n",
        "[volumetrics]\nenabled = false\ndensity = -1.0\njitter = 1.5\n",
    );
    let scene = parse_scene_text(&text, "test").expect("disabled table parses");
    assert!(scene.volumetrics.is_none());
}

#[test]
fn spot_volumetric_without_table_errors() {
    let text = SKELETON.replace("[volumetrics]\ndensity = 0.35\n\n", "");
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(
        err.contains("has `volumetric = true` but there is no [volumetrics] table"),
        "unexpected error: {err}"
    );
}

#[test]
fn spot_volumetric_scattering_asymmetry_errors() {
    let text = SKELETON.replace(
        "[volumetrics]\ndensity = 0.35\n",
        "[volumetrics]\ndensity = 0.35\nscattering_asymmetry = 0.8\n",
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(
        err.contains("scattering_asymmetry only shapes directional-light shafts (Bevy's point/spot-light fog scattering is isotropic)"),
        "unexpected error: {err}"
    );
}

#[test]
fn spot_shadows_errors() {
    let text = SKELETON.replace("volumetric = true\n", "volumetric = true\nshadows = true\n");
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(
        err.contains("`shadows` is only valid on a directional light"),
        "unexpected error: {err}"
    );
}

#[test]
fn spot_shadows_error_not_suppressed_by_volumetric() {
    // `volumetric = true` is already set in the skeleton; adding
    // `shadows = true` must still error on `shadows`.
    let text = SKELETON.replace("volumetric = true\n", "shadows = true\nvolumetric = true\n");
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(
        err.contains("`shadows` is only valid on a directional light"),
        "unexpected error: {err}"
    );
}

#[test]
fn enabled_table_without_volumetric_light_errors() {
    let text = SKELETON.replace("volumetric = true\n", "");
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(
        err.contains("no light has `volumetric = true`"),
        "unexpected error: {err}"
    );
}

#[test]
fn spot_count_row_shares_volumetric_flag() {
    let text = SKELETON.replace(
        "intensity = 250000.0\nvolumetric = true\n",
        "intensity = 250000.0\ncount = 2\nplacement = \"line\"\nstep = [4.0, 0.0, 0.0]\nvolumetric = true\n",
    );
    let scene = parse_scene_text(&text, "test").expect("count skeleton parses");
    assert_eq!(scene.lights.len(), 2);
    assert!(scene.lights.iter().all(|l| l.volumetric));
    assert_eq!(scene.lights[0].position, Some([-2.0, 5.5, 0.0]));
    assert_eq!(scene.lights[1].position, Some([2.0, 5.5, 0.0]));
}

// -- Particle collision with scene entities, steps 1-2 --
// Standard simulated emitter: the §4 rain emitter minus
// collide_ground, with `extra` as its trailing [entity.emitter]
// lines (collide_with / collide_ground / hand-written colliders).
fn sim_emitter(name: &str, extra: &str) -> String {
    format!(
        "[[entity]]\nname = \"{name}\"\nkind = \"particles\"\nposition = [0, 5, 0]\nsize = [0.1]\ncolor = [200, 220, 255]\nseed = 11\n[entity.emitter]\nshape = \"point\"\ndirection = [0, -1, 0]\nspread = 15.0\nspeed = [1.5, 2.5]\nrate = 40\nlifetime = [2.0, 3.0]\nmax_particles = 200\ngravity = [0, -9.81, 0]\ndrag = 0.0\nbounce = 0.5\nfriction = 0.1\n{extra}"
    )
}

fn colliders_of(scene: &ParsedScene, i: usize) -> &Vec<crate::particle_sim::SimCollider> {
    &scene.sim_emitters[i]
        .collision
        .as_ref()
        .expect("emitter has a Collision")
        .colliders
}

fn assert_box(col: &crate::particle_sim::SimCollider, center: [f32; 3], half: [f32; 3]) {
    match col {
        crate::particle_sim::SimCollider::Box { center: c, half: h, rotation } => {
            assert_eq!(c.to_array(), center, "box centre");
            assert_eq!(h.to_array(), half, "box half extents");
            assert_eq!(rotation.to_array(), [0.0, 0.0, 0.0, 1.0], "box rotation is identity");
        }
        other => panic!("expected Box, got {other:?}"),
    }
}

fn assert_sphere(col: &crate::particle_sim::SimCollider, center: [f32; 3], radius: f32) {
    match col {
        crate::particle_sim::SimCollider::Sphere { center: c, radius: r } => {
            assert_eq!(c.to_array(), center, "sphere centre");
            assert_eq!(*r, radius, "sphere radius");
        }
        other => panic!("expected Sphere, got {other:?}"),
    }
}

fn entity_position(scene: &ParsedScene, name: &str) -> [f32; 3] {
    scene
        .entities
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("no entity named {name}"))
        .position
}

fn cube_block(name: &str, size: &str, position: &str, extra: &str) -> String {
    format!(
        "[[entity]]\nname = \"{name}\"\nshape = \"cube\"\nsize = {size}\nposition = {position}\ncolor = [200, 200, 200]\n{extra}"
    )
}

#[test]
fn s1_unknown_collide_with_name_errors() {
    // (a) A name that exists nowhere.
    let text = format!("{SKELETON}\n{}", sim_emitter("rain", "collide_with = [\"nope\"]\n"));
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("no entity"), "{err}");
    // (b) A bare kit-instance group prefix matches no part.
    let text = format!(
        "{SKELETON}\n{}\n[[entity]]\nname = \"tree\"\nkind = \"tree\"\nposition = [0, 0, 0]\nsize = [1.0]\n",
        sim_emitter("rain", "collide_with = [\"tree#0\"]\n")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("no entity"), "{err}");
}

#[test]
fn s2_disc_plane_target_no_volume() {
    // (a) Disc.
    let text = format!(
        "{SKELETON}\n{}\n[[entity]]\nname = \"base\"\nshape = \"disc\"\nsize = [1.0]\nposition = [0, 0.5, 0]\ncolor = [200, 200, 200]\n",
        sim_emitter("rain", "collide_with = [\"base\"]\n")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("has no volume"), "{err}");
    // (b) Plane.
    let text = format!(
        "{SKELETON}\n{}\n[[entity]]\nname = \"base\"\nshape = \"plane\"\nsize = [1.0]\nposition = [0, 0.5, 0]\ncolor = [200, 200, 200]\n",
        sim_emitter("rain", "collide_with = [\"base\"]\n")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("has no volume"), "{err}");
}

#[test]
fn s3_dynamic_kinematic_body_errors() {
    for (kind, want) in [("dynamic", "physics-driven (rigid-body kind Dynamic)"), ("kinematic", "physics-driven (rigid-body kind Kinematic)")] {
        let text = format!(
            "{SKELETON}\n{}\n{}\n[physics]\ngravity = [0.0, -9.81, 0.0]\n",
            sim_emitter("rain", "collide_with = [\"base\"]\n"),
            cube_block(
                "base",
                "[1, 1, 1]",
                "[0, 0.5, 0]",
                &format!("[entity.collider]\nshape = \"cuboid\"\nsize = [1, 1, 1]\n[entity.rigid-body]\nkind = \"{kind}\"\n")
            )
        );
        let err = parse_scene_text(&text, "test").unwrap_err();
        assert!(err.contains(want), "{err}");
    }
}

#[test]
fn s4_track_driven_target_errors() {
    let track = |kind: &str, target: &str, end: &str| {
        format!(
            "[[track]]\nkind = \"{kind}\"\ntarget = \"{target}\"\n[[track.keyframes]]\nframe = 0\nvalue = [0.0, 0.0, 0.0]\n[[track.keyframes]]\nframe = 47\nvalue = {end}\n"
        )
    };
    // (a) Translation track on the single entity.
    let text = format!(
        "{SKELETON}\n{}\n{}\n{}",
        sim_emitter("rain", "collide_with = [\"base\"]\n"),
        cube_block("base", "[2, 2, 2]", "[0, 1, 0]", ""),
        track("translation", "base", "[1.0, 0.0, 0.0]")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("driven by a track"), "{err}");
    // (b) Translation track on one instance of a count = 2 target.
    let text = format!(
        "{SKELETON}\n{}\n{}\n{}",
        sim_emitter("rain", "collide_with = [\"base\"]\n"),
        cube_block("base", "[2, 2, 2]", "[0, 1, 0]", "count = 2\n"),
        track("translation", "base#0", "[1.0, 0.0, 0.0]")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("driven by a track"), "{err}");
    // (c) RotationEuler track on the single entity.
    let text = format!(
        "{SKELETON}\n{}\n{}\n{}",
        sim_emitter("rain", "collide_with = [\"base\"]\n"),
        cube_block("base", "[2, 2, 2]", "[0, 1, 0]", ""),
        track("rotation_euler", "base", "[0.0, 90.0, 0.0]")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("driven by a track"), "{err}");
}

#[test]
fn s5_count_two_resolves_both_instances() {
    // The emitter is declared FIRST, the target AFTER it (D1 proof).
    let text = format!(
        "{SKELETON}\n{}\n{}",
        sim_emitter("rain", "collide_with = [\"base\"]\n"),
        cube_block("base", "[2, 2, 2]", "[0, 1, 0]", "count = 2\n")
    );
    let scene = parse_scene_text(&text, "test").expect("s5 parses");
    let cols = colliders_of(&scene, 0);
    assert_eq!(cols.len(), 2);
    for (i, name) in ["base#0", "base#1"].iter().enumerate() {
        assert_box(&cols[i], entity_position(&scene, name), [1.0, 1.0, 1.0]);
    }
}

#[test]
fn s6_static_rigid_body_allowed() {
    let text = format!(
        "{SKELETON}\n{}\n{}",
        sim_emitter("rain", "collide_with = [\"base\"]\n"),
        cube_block(
            "base",
            "[1, 1, 1]",
            "[0, 0.5, 0]",
            "[entity.collider]\nshape = \"cuboid\"\nsize = [1, 1, 1]\n[entity.rigid-body]\nkind = \"static\"\n"
        )
    );
    let scene = parse_scene_text(&text, "test").expect("s6 parses");
    let cols = colliders_of(&scene, 0);
    assert_eq!(cols.len(), 1);
    assert_box(&cols[0], [0.0, 0.5, 0.0], [0.5, 0.5, 0.5]);
}

#[test]
fn s7_overlap_dedup_and_single_instance() {
    // (a) ["base", "base#1"] with count = 3 -> three colliders,
    // base#1 exactly once (first-wins dedup).
    let text = format!(
        "{SKELETON}\n{}\n{}",
        sim_emitter("rain", "collide_with = [\"base\", \"base#1\"]\n"),
        cube_block("base", "[2, 2, 2]", "[0, 1, 0]", "count = 3\n")
    );
    let scene = parse_scene_text(&text, "test").expect("s7(a) parses");
    let cols = colliders_of(&scene, 0);
    assert_eq!(cols.len(), 3);
    let mut centres: Vec<[f32; 3]> = Vec::new();
    for (i, name) in ["base#0", "base#1", "base#2"].iter().enumerate() {
        let pos = entity_position(&scene, name);
        assert_box(&cols[i], pos, [1.0, 1.0, 1.0]);
        centres.push(pos);
    }
    let once = centres.iter().filter(|c| **c == entity_position(&scene, "base#1")).count();
    assert_eq!(once, 1, "base#1 centre occurs exactly once");
    // (b) ["base#1"] alone -> exactly one collider.
    let text = format!(
        "{SKELETON}\n{}\n{}",
        sim_emitter("rain", "collide_with = [\"base#1\"]\n"),
        cube_block("base", "[2, 2, 2]", "[0, 1, 0]", "count = 3\n")
    );
    let scene = parse_scene_text(&text, "test").expect("s7(b) parses");
    let cols = colliders_of(&scene, 0);
    assert_eq!(cols.len(), 1);
    assert_box(&cols[0], entity_position(&scene, "base#1"), [1.0, 1.0, 1.0]);
}

#[test]
fn s8_emitter_target_errors() {
    // (a) Self-reference.
    let text = format!("{SKELETON}\n{}", sim_emitter("rain", "collide_with = [\"rain\"]\n"));
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("an emitter entity has no shape to collide with"), "{err}");
    // (b) A second emitter naming the first.
    let text = format!(
        "{SKELETON}\n{}\n{}",
        sim_emitter("rain", "collide_ground = true\n"),
        sim_emitter("rain2", "collide_with = [\"rain\"]\n")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("an emitter entity has no shape to collide with"), "{err}");
}

#[test]
fn s9_heightmap_target_errors() {
    let text = format!(
        "{SKELETON}\n{}\n[[entity]]\nname = \"base\"\nkind = \"heightmap\"\nposition = [0, 0, 0]\n\n[entity.heightmap]\n",
        sim_emitter("rain", "collide_with = [\"base\"]\n")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("step 3"), "{err}");
}

#[test]
fn s10_model_target_errors() {
    let text = format!(
        "{SKELETON}\n{}\n[[entity]]\nname = \"base\"\nmodel = \"models/Fox.glb\"\nposition = [0, 0, 0]\n",
        sim_emitter("rain", "collide_with = [\"base\"]\n")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("glTF model entities have no analytic shape"), "{err}");
}

#[test]
fn s11_explicit_collider_wins() {
    // (a) Disc visual + cuboid collider -> Box from the collider.
    let text = format!(
        "{SKELETON}\n{}\n[[entity]]\nname = \"base\"\nshape = \"disc\"\nsize = [1.0]\nposition = [0, 0.5, 0]\ncolor = [200, 200, 200]\n[entity.collider]\nshape = \"cuboid\"\nsize = [2, 1, 1]\n[entity.rigid-body]\nkind = \"static\"\n",
        sim_emitter("rain", "collide_with = [\"base\"]\n")
    );
    let scene = parse_scene_text(&text, "test").expect("s11(a) parses");
    let cols = colliders_of(&scene, 0);
    assert_eq!(cols.len(), 1);
    assert_box(&cols[0], [0.0, 0.5, 0.0], [1.0, 0.5, 0.5]);
    // (b) Sphere visual + ball collider -> Sphere from the collider.
    let text = format!(
        "{SKELETON}\n{}\n[[entity]]\nname = \"base\"\nshape = \"sphere\"\nsize = [1.0]\nposition = [0, 0.5, 0]\ncolor = [200, 200, 200]\n[entity.collider]\nshape = \"ball\"\nsize = [0.5]\n[entity.rigid-body]\nkind = \"static\"\n",
        sim_emitter("rain", "collide_with = [\"base\"]\n")
    );
    let scene = parse_scene_text(&text, "test").expect("s11(b) parses");
    let cols = colliders_of(&scene, 0);
    assert_eq!(cols.len(), 1);
    assert_sphere(&cols[0], [0.0, 0.5, 0.0], 0.5);
}

#[test]
fn s12_tree_kit_resolves_parts() {
    let tree = "[[entity]]\nname = \"tree\"\nkind = \"tree\"\nposition = [0, 0, 0]\nsize = [1.0]\n";
    // (a) The whole kit -> trunk, foliage, top in order.
    let text = format!("{SKELETON}\n{}\n{tree}", sim_emitter("rain", "collide_with = [\"tree\"]\n"));
    let scene = parse_scene_text(&text, "test").expect("s12(a) parses");
    let cols = colliders_of(&scene, 0);
    assert_eq!(cols.len(), 3);
    assert_box(&cols[0], [0.0, 0.45, 0.0], [0.09, 0.45, 0.09]);
    assert_sphere(&cols[1], [0.0, 1.35, 0.0], 0.7);
    assert_sphere(&cols[2], [0.12, 1.9, 0.0], 0.45);
    // (b) A single kit part.
    let text = format!("{SKELETON}\n{}\n{tree}", sim_emitter("rain", "collide_with = [\"tree#0_trunk\"]\n"));
    let scene = parse_scene_text(&text, "test").expect("s12(b) parses");
    let cols = colliders_of(&scene, 0);
    assert_eq!(cols.len(), 1);
    assert_box(&cols[0], [0.0, 0.45, 0.0], [0.09, 0.45, 0.09]);
}

#[test]
fn s13_sensor_collider_errors() {
    let text = format!(
        "{SKELETON}\n{}\n{}\n[physics]\ngravity = [0.0, -9.81, 0.0]\n",
        sim_emitter("rain", "collide_with = [\"base\"]\n"),
        cube_block(
            "base",
            "[1, 1, 1]",
            "[0, 0.5, 0]",
            "[entity.collider]\nshape = \"cuboid\"\nsensor = true\nsize = [1, 1, 1]\n[entity.rigid-body]\nkind = \"static\"\n"
        )
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("has a sensor [entity.collider]"), "{err}");
}

#[test]
fn s14_capsule_cylinder_collider_errors() {
    for (shape, want) in [("capsule", "Capsule"), ("cylinder", "Cylinder")] {
        let text = format!(
            "{SKELETON}\n{}\n{}",
            sim_emitter("rain", "collide_with = [\"base\"]\n"),
            cube_block(
                "base",
                "[1, 1, 1]",
                "[0, 0.5, 0]",
                &format!("[entity.collider]\nshape = \"{shape}\"\nsize = [0.25, 0.5]\n[entity.rigid-body]\nkind = \"static\"\n")
            )
        );
        let err = parse_scene_text(&text, "test").unwrap_err();
        assert!(err.contains(want), "{err}");
    }
}

#[test]
fn s15_character_kit_errors() {
    let text = format!(
        "{SKELETON}\n{}\n[[entity]]\nname = \"player\"\nkind = \"character\"\nposition = [0, 0, 0]\nsize = [1.0]\n",
        sim_emitter("rain", "collide_with = [\"player\"]\n")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("character-kit"), "{err}");
}

#[test]
fn s16_character_part_and_group_errors() {
    let character = "[[entity]]\nname = \"player\"\nkind = \"character\"\nposition = [0, 0, 0]\nsize = [1.0]\n";
    // (a) A kit part name.
    let text = format!("{SKELETON}\n{}\n{character}", sim_emitter("rain", "collide_with = [\"player#0_body\"]\n"));
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("character-kit"), "{err}");
    // (b) The bare group name.
    let text = format!("{SKELETON}\n{}\n{character}", sim_emitter("rain", "collide_with = [\"player#0\"]\n"));
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("character-kit entities move under the character controller"), "{err}");
}

#[test]
fn s17_terrain_kit_errors() {
    let text = format!(
        "{SKELETON}\n{}\n[[entity]]\nname = \"field\"\nkind = \"terrain\"\nposition = [0, 0, 0]\nsize = [1.0]\n",
        sim_emitter("rain", "collide_with = [\"field\"]\n")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("has no volume"), "{err}");
}

#[test]
fn s18_hand_written_and_derived_order() {
    let block = cube_block("block", "[2, 2, 2]", "[0, 1, 0]", "");
    let block2 = cube_block("block2", "[1, 1, 1]", "[-5, 1, 0]", "");
    let text = format!(
        "{SKELETON}\n{}\n{}\n{}\n{}",
        sim_emitter(
            "rain",
            "collide_ground = true\ncollide_with = [\"block\"]\n[[entity.emitter.collider]]\nshape = \"box\"\ncenter = [5, 1, 0]\nsize = [1, 1, 1]\n"
        ),
        block,
        block2,
        sim_emitter("rain2", "collide_ground = true\ncollide_with = [\"block2\", \"block\"]\n")
    );
    let scene = parse_scene_text(&text, "test").expect("s18 parses");
    // rain: [ground plane, hand-written box, derived block box].
    let cols = colliders_of(&scene, 0);
    assert_eq!(cols.len(), 3);
    match &cols[0] {
        crate::particle_sim::SimCollider::Plane { point, normal } => {
            assert_eq!(point.to_array(), [0.0, 0.0, 0.0]);
            assert_eq!(normal.to_array(), [0.0, 1.0, 0.0]);
        }
        other => panic!("expected ground Plane first, got {other:?}"),
    }
    assert_box(&cols[1], [5.0, 1.0, 0.0], [0.5, 0.5, 0.5]);
    assert_box(&cols[2], [0.0, 1.0, 0.0], [1.0, 1.0, 1.0]);
    // rain2: [ground plane, block2, block] — list order, not spawn order.
    let cols = colliders_of(&scene, 1);
    assert_eq!(cols.len(), 3);
    match &cols[0] {
        crate::particle_sim::SimCollider::Plane { point, normal } => {
            assert_eq!(point.to_array(), [0.0, 0.0, 0.0]);
            assert_eq!(normal.to_array(), [0.0, 1.0, 0.0]);
        }
        other => panic!("expected ground Plane first, got {other:?}"),
    }
    assert_box(&cols[1], [-5.0, 1.0, 0.0], [0.5, 0.5, 0.5]);
    assert_box(&cols[2], [0.0, 1.0, 0.0], [1.0, 1.0, 1.0]);
}

#[test]
fn s19_two_emitters_share_target() {
    let text = format!(
        "{SKELETON}\n{}\n{}\n{}",
        sim_emitter("rain", "collide_with = [\"block\"]\n"),
        sim_emitter("rain2", "collide_with = [\"block\"]\n"),
        cube_block("block", "[2, 2, 2]", "[0, 1, 0]", "")
    );
    let scene = parse_scene_text(&text, "test").expect("s19 parses");
    for i in 0..2 {
        let cols = colliders_of(&scene, i);
        assert_eq!(cols.len(), 1);
        assert_box(&cols[0], [0.0, 1.0, 0.0], [1.0, 1.0, 1.0]);
    }
}

#[test]
fn s20_particle_mesh_name_errors() {
    let text = format!("{SKELETON}\n{}", sim_emitter("rain", "collide_with = [\"rain#p0\"]\n"));
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("an emitter entity has no shape to collide with"), "{err}");
}

#[test]
fn s21_preset_emitter_errors() {
    let preset = "[[entity]]\nname = \"preset\"\nkind = \"particles\"\nposition = [0, 0, 0]\nseed = 7\narea = [10.0, 10.0]\n\n[entity.particles]\neffect = \"rain\"\nparticles = 80\nheight = 6.0\n";
    // (a) The preset base name.
    let text = format!("{SKELETON}\n{}\n{preset}", sim_emitter("rain", "collide_with = [\"preset\"]\n"));
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("an emitter entity has no shape to collide with"), "{err}");
    // (b) A preset particle-mesh name.
    let text = format!("{SKELETON}\n{}\n{preset}", sim_emitter("rain", "collide_with = [\"preset#p0\"]\n"));
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("an emitter entity has no shape to collide with"), "{err}");
}

#[test]
fn s22_digit_rules() {
    // (a) base#plant is NOT an expansion of base.
    let text = format!(
        "{SKELETON}\n{}\n{}",
        sim_emitter("rain", "collide_with = [\"base\"]\n"),
        cube_block("base#plant", "[2, 2, 2]", "[0, 1, 0]", "")
    );
    let err = parse_scene_text(&text, "test").unwrap_err();
    assert!(err.contains("no entity"), "{err}");
    // (b) rain#plant resolves exactly (emitter FIRST: the
    // duplicate check rejects `rain` after `rain#plant`).
    let text = format!(
        "{SKELETON}\n{}\n{}",
        sim_emitter("rain", "collide_with = [\"rain#plant\"]\n"),
        cube_block("rain#plant", "[2, 2, 2]", "[0, 1, 0]", "")
    );
    let scene = parse_scene_text(&text, "test").expect("s22(b) parses");
    let cols = colliders_of(&scene, 0);
    assert_eq!(cols.len(), 1);
    assert_box(&cols[0], [0.0, 1.0, 0.0], [1.0, 1.0, 1.0]);
}

// Loop 14 — parse-level image-manifest tests (P1–P12).
use std::sync::atomic::{AtomicU64, Ordering};

/// Full SHA-256 of the committed test images (verified by `sha256sum`
/// at base).
const TILES_HASH: &str =
    "f7637c886ccd5a82bed7e323b7614cc17ae4b0298b397427954bc8f71a78d4c8";
const BUMPS_HASH: &str =
    "cb408b28b25e3f44a61e7e163b3641fbece16d49e1a3ff41fd427f11674eaea2";
const STRIPES_HASH: &str =
    "3e4c6adcf34f4dfba63a34eb020c8f7b18d2408a1b575b12a67d4e9485aa97ad";

fn ptest_dir(tag: &str) -> PathBuf {
    static PCOUNTER: AtomicU64 = AtomicU64::new(0);
    let n = PCOUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir()
        .join(format!("director-item5-p-{tag}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn repo_image_bytes(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/textures")
            .join(name),
    )
    .unwrap()
}

/// (canonical path, SHA-256) of a committed test image.
fn repo_canonical(name: &str) -> (String, String) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets/textures")
        .join(name);
    let canonical = std::fs::canonicalize(&path).unwrap();
    let hash = crate::manifest::hash_file(&canonical).unwrap();
    (canonical.to_string_lossy().into_owned(), hash)
}

fn write_scene(dir: &Path, rel: &str, text: &str) -> PathBuf {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, text).unwrap();
    path
}

fn copy_test_image(dir: &Path, rel: &str, name: &str) -> PathBuf {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, repo_image_bytes(name)).unwrap();
    path
}

#[test]
fn texture_maps_images() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scenes/texture-maps.toml");
    let parsed = load_scene_file(&path).expect("texture-maps parses");
    let (bumps_key, bumps_hash) = repo_canonical("test-bumps.png");
    let (stripes_key, stripes_hash) = repo_canonical("test-stripes.png");
    let (tiles_key, tiles_hash) = repo_canonical("test-tiles.png");
    assert_eq!(bumps_hash, BUMPS_HASH);
    assert_eq!(stripes_hash, STRIPES_HASH);
    assert_eq!(tiles_hash, TILES_HASH);
    assert_eq!(
        parsed.images,
        vec![
            (bumps_key, BUMPS_HASH.to_string()),
            (stripes_key, STRIPES_HASH.to_string()),
            (tiles_key, TILES_HASH.to_string()),
        ]
    );
}

#[test]
fn light_cookie_images() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scenes/light-cookie.toml");
    let parsed = load_scene_file(&path).expect("light-cookie parses");
    let (stripes_key, stripes_hash) = repo_canonical("test-stripes.png");
    assert_eq!(stripes_hash, STRIPES_HASH);
    assert_eq!(
        parsed.images,
        vec![(stripes_key, STRIPES_HASH.to_string())]
    );
}

#[test]
fn pattern_cells_images_empty() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scenes/pattern-cells.toml");
    let parsed = load_scene_file(&path).expect("pattern-cells parses");
    assert!(parsed.images.is_empty());
}

#[test]
fn texture_maps_off_images_empty() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scenes/texture-maps-off.toml");
    let parsed = load_scene_file(&path).expect("texture-maps-off parses");
    assert!(parsed.images.is_empty());
}

#[test]
fn light_cookie_off_images_empty() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scenes/light-cookie-off.toml");
    let parsed = load_scene_file(&path).expect("light-cookie-off parses");
    assert!(parsed.images.is_empty());
}

#[test]
fn heightmap_material_map_collected() {
    let dir = ptest_dir("p6");
    copy_test_image(&dir, "assets/textures/test-tiles.png", "test-tiles.png");
    let scene = write_scene(
        &dir,
        "scenes/p6.toml",
        r#"name = "heightmap-material-map"
style = "pbr"
duration_frames = 1
width = 640
height = 360

[environment]
preset = "day"

[[entity]]
name = "hills"
kind = "heightmap"
position = [0.0, 0.0, 0.0]
seed = 7
size = [20.0, 20.0]

[entity.heightmap]
amplitude = 1.5
resolution = 48
noise_scale = 4
noise_octaves = 3

[entity.material.maps.base_color]
path = "../assets/textures/test-tiles.png"
"#,
    );
    let parsed = load_scene_file(&scene).expect("p6 parses");
    let key = std::fs::canonicalize(dir.join("assets/textures/test-tiles.png"))
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(parsed.images, vec![(key, TILES_HASH.to_string())]);
}

#[test]
fn kit_parts_share_one_entry() {
    let dir = ptest_dir("p7");
    copy_test_image(&dir, "assets/textures/test-tiles.png", "test-tiles.png");
    let scene = write_scene(
        &dir,
        "scenes/p7.toml",
        r#"name = "house-material-map"
style = "pbr"
duration_frames = 1
width = 640
height = 360

[environment]
preset = "day"

[[entity]]
name = "house"
kind = "house"
position = [0.0, 0.0, 0.0]
color = [235, 220, 190]

[entity.material.maps.base_color]
path = "../assets/textures/test-tiles.png"
"#,
    );
    let parsed = load_scene_file(&scene).expect("p7 parses");
    // The house expands to several part entities sharing one material.
    assert!(parsed.entities.len() >= 3, "house parts: {}", parsed.entities.len());
    let key = std::fs::canonicalize(dir.join("assets/textures/test-tiles.png"))
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(parsed.images, vec![(key, TILES_HASH.to_string())]);
}

#[test]
fn cross_slot_and_cookie_dedup() {
    let dir = ptest_dir("p8");
    copy_test_image(&dir, "assets/textures/test-tiles.png", "test-tiles.png");
    let scene = write_scene(
        &dir,
        "scenes/p8.toml",
        r#"name = "cross-slot-cookie-dedup"
style = "pbr"
duration_frames = 1
width = 640
height = 360

[environment]
preset = "day"

[[light]]
kind = "spot"
position = [0.0, 5.0, 0.5]
direction = [0.0, -1.0, -0.1]
intensity = 250000.0
range = 20.0
inner_angle = 20.0
outer_angle = 28.0

[light.cookie]
path = "../assets/textures/test-tiles.png"
channel = "luma"

[[entity]]
name = "cube"
shape = "cube"
size = [1.4, 1.4, 1.4]
position = [0.0, 0.7, 0.0]
color = [255, 255, 255]

[entity.material.maps.base_color]
path = "../assets/textures/test-tiles.png"

[entity.material.maps.emissive]
path = "../assets/textures/test-tiles.png"
"#,
    );
    let parsed = load_scene_file(&scene).expect("p8 parses");
    let key = std::fs::canonicalize(dir.join("assets/textures/test-tiles.png"))
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(parsed.images, vec![(key, TILES_HASH.to_string())]);
}

#[test]
fn two_spellings_one_entry() {
    let dir = ptest_dir("p9");
    copy_test_image(&dir, "assets/textures/test-tiles.png", "test-tiles.png");
    let scene = write_scene(
        &dir,
        "scenes/p9.toml",
        r#"name = "two-spellings"
style = "pbr"
duration_frames = 1
width = 640
height = 360

[environment]
preset = "day"

[[entity]]
name = "a"
shape = "cube"
size = [1.0, 1.0, 1.0]
position = [-1.0, 0.5, 0.0]
color = [255, 255, 255]

[entity.material.maps.base_color]
path = "../assets/textures/test-tiles.png"

[[entity]]
name = "b"
shape = "cube"
size = [1.0, 1.0, 1.0]
position = [1.0, 0.5, 0.0]
color = [255, 255, 255]

[entity.material.maps.base_color]
path = "../assets/textures/../textures/test-tiles.png"
"#,
    );
    let parsed = load_scene_file(&scene).expect("p9 parses");
    let key = std::fs::canonicalize(dir.join("assets/textures/test-tiles.png"))
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(parsed.images, vec![(key, TILES_HASH.to_string())]);
}

#[test]
fn include_image_resolves_against_including_file() {
    // WP8: a fragment's image paths resolve against the fragment's own
    // directory (like its [[include]] paths), not the root scene's.
    // Before WP8 this test pinned the root-relative behaviour (the frag
    // path was "../assets/..." from scenes/sub/).
    let dir = ptest_dir("p10");
    copy_test_image(&dir, "assets/textures/test-tiles.png", "test-tiles.png");
    let root = write_scene(
        &dir,
        "scenes/root.toml",
        r#"name = "include-root"
style = "pbr"
duration_frames = 1
width = 640
height = 360

[environment]
preset = "day"

[[include]]
path = "sub/frag.toml"

[[include]]
path = "../outside/frag.toml"
"#,
    );
    let frag = |name: &str, x: f32| {
        format!(
            "[[entity]]\nname = \"{name}\"\nshape = \"cube\"\nsize = [1.0, 1.0, 1.0]\nposition = [{x}, 0.5, 0.0]\ncolor = [255, 255, 255]\n\n[entity.material.maps.base_color]\npath = \"../../assets/textures/test-tiles.png\"\n"
        )
    };
    // Below the root's directory (rebased to a relative path) ...
    write_scene(&dir, "scenes/sub/frag.toml", &frag("cube", 0.0));
    // ... and outside it (rebased to an absolute path); `outside/x/..`
    // keeps the same "../../" depth.
    write_scene(&dir, "outside/frag.toml", &frag("cube2", 2.0).replace("../../assets", "../assets"));
    let parsed = load_scene_file(&root).expect("p10 parses");
    let key = std::fs::canonicalize(dir.join("assets/textures/test-tiles.png"))
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(parsed.images, vec![(key, TILES_HASH.to_string())]);
    assert!(parsed
        .includes
        .iter()
        .any(|(p, _)| p.ends_with("sub/frag.toml")));
    // The old root-relative spelling now misses, naming the fragment-relative rule.
    write_scene(&dir, "scenes/sub/frag.toml", &frag("cube", 0.0).replace("../../assets", "../assets"));
    let err = load_scene_file(&root).expect_err("root-relative path from a fragment");
    assert!(err.contains("relative to the directory of the file that declares them"), "{err}");
}

#[test]
fn include_next_to_root_keeps_its_paths() {
    // A fragment beside the root file: nothing to rebase.
    let dir = ptest_dir("p10b");
    copy_test_image(&dir, "scenes/test-tiles.png", "test-tiles.png");
    let root = write_scene(
        &dir,
        "scenes/root.toml",
        "name = \"r\"\nstyle = \"pbr\"\nduration_frames = 1\n[environment]\npreset = \"day\"\n[[include]]\npath = \"frag.toml\"\n",
    );
    write_scene(
        &dir,
        "scenes/frag.toml",
        "[[light]]\nkind = \"spot\"\nposition = [0, 3, 0]\ndirection = [0.0, -1.0, 0.0]\nintensity = 100\n[light.cookie]\npath = \"test-tiles.png\"\n[[entity]]\nname = \"c\"\nshape = \"cube\"\nsize = [1, 1, 1]\nposition = [0, 0.5, 0]\ncolor = [255, 255, 255]\n[entity.material.maps.base_color]\npath = \"test-tiles.png\"\n",
    );
    let parsed = load_scene_file(&root).expect("p10b parses");
    assert_eq!(parsed.images.len(), 1, "{:?}", parsed.images);
}

#[test]
fn inline_scene_base_dir_none() {
    let parsed = parse_scene_text(
        r#"name = "inline-base-dir-none"
style = "pbr"
duration_frames = 1
width = 640
height = 360

[environment]
preset = "day"

[[entity]]
name = "cube"
shape = "cube"
size = [1.0, 1.0, 1.0]
position = [0.0, 0.5, 0.0]
color = [255, 255, 255]

[entity.material.maps.base_color]
path = "assets/textures/test-tiles.png"
"#,
        "inline",
    )
    .expect("inline scene parses");
    let (key, hash) = repo_canonical("test-tiles.png");
    assert_eq!(hash, TILES_HASH);
    assert_eq!(parsed.images, vec![(key, TILES_HASH.to_string())]);
}

#[test]
fn spawn_templates_carry_no_images() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scenes/level-two-file.toml");
    let parsed = load_scene_file(&path).expect("level-two-file parses");
    assert!(parsed.images.is_empty());
    assert!(parsed.spawn_templates.contains_key("marker"));
}

// Wasm build check: the wasm-only helpers' exact
// strings, and the native arms they gate, are the contract.
// (W5 is not a new test: the native include path is already pinned
// by `include_image_resolves_against_including_file` above.)

#[test]
fn wasm_no_includes_error_exact_text() {
    assert_eq!(
        wasm_no_includes_error("web scene"),
        "web scene: [[include]] is not supported on the web build (no filesystem in a browser); inline the fragment into the scene text, or render this scene natively"
    );
}

#[test]
fn wasm_no_model_error_exact_text() {
    assert_eq!(
        wasm_no_model_error("web scene", "models/Fox.glb"),
        "web scene: model \"models/Fox.glb\" cannot be checked on the web build (no filesystem in a browser); .glb models are not supported in the browser preview yet — remove the model, or render this scene natively"
    );
}

#[test]
fn model_scene_validates_natively() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scenes/gltf/gltf-fox.toml");
    let parsed = load_scene_file(&path).expect("gltf-fox parses");
    assert_eq!(parsed.models.len(), 1);
    assert_eq!(parsed.models[0].model.path, "models/Fox.glb");
}

#[test]
fn many_lights_clusterable_count_is_237() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scenes/many-lights.toml");
    let parsed = load_scene_file(&path).expect("many-lights parses");
    assert_eq!(parsed.clusterable_light_count(), 237);
    assert_eq!(
        parsed.webgl2_cluster_warning().as_deref(),
        Some("web preview: this scene has 237 point/spot lights; on WebGL2 only the first 204 are uploaded (Bevy MAX_UNIFORM_BUFFER_CLUSTERABLE_OBJECTS) and the rest do not light the scene — use WebGPU, or reduce the light count")
    );
}

#[test]
fn orbit_scene_has_no_cluster_warning() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scenes/orbit.toml");
    let parsed = load_scene_file(&path).expect("orbit parses");
    assert_eq!(parsed.webgl2_cluster_warning(), None);
}

#[test]
fn wasm_no_audio_clip_error_exact_text() {
    assert_eq!(
        wasm_no_audio_clip_error("web scene", "chime", "audio/chime.wav"),
        "web scene: [audio.clip] \"chime\": file \"audio/chime.wav\" cannot be checked on the web build (no filesystem in a browser); audio is not supported in the browser preview — remove the [audio] table, or render this scene natively"
    );
}

#[test]
fn audio_scene_parses_natively() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scenes/audio-trigger-log.toml");
    load_scene_file(&path).expect("audio-trigger-log parses");
}

/// A valid scene touching every table the unknown-key tests mutate.
const UNKNOWN_KEY_BASE: &str = r#"name = "unknown-key-test"
style = "toon"
duration_frames = 4

[outline]
width = 1.1

[post]
bloom = true

[[light]]
kind = "point"
position = [3.0, 5.0, 3.0]
intensity = 4000.0

[[entity]]
name = "box"
shape = "cube"
size = [1.0, 1.0, 1.0]
position = [0.0, 0.5, 0.0]
color = [200, 80, 60]

[[track]]
name = "camera"
kind = "camera_position"
target = "camera"
keyframes = [ { frame = 0, value = [6.0, 4.0, 6.0] }, { frame = 3, value = [5.0, 4.0, 6.0] } ]

[[track]]
kind = "translation"
target = "box"

[[track.keyframes]]
frame = 0
value = [0.0, 0.5, 0.0]

[[track.keyframes]]
frame = 3
value = [1.0, 0.5, 0.0]

[[cut]]
frame = 0
camera = "camera"
"#;

/// `UNKNOWN_KEY_BASE` with `find` replaced by `with` (exactly once).
fn unknown_key_err(find: &str, with: &str) -> String {
    assert_eq!(UNKNOWN_KEY_BASE.matches(find).count(), 1, "{find}");
    let text = UNKNOWN_KEY_BASE.replacen(find, with, 1);
    parse_scene_text(&text, "test").expect_err("unknown key must be a hard error")
}

fn assert_names(err: &str, key: &str, table: &str) {
    assert!(err.contains(&format!("unknown field `{key}`")), "{err}");
    assert!(err.ends_with(&format!("(in {table})\n")), "{err}");
}

#[test]
fn unknown_key_base_parses() {
    let scene = parse_scene_text(UNKNOWN_KEY_BASE, "test").expect("base parses");
    assert_eq!(scene.entities.len(), 1);
}

#[test]
fn unknown_top_level_table_is_rejected() {
    let err = unknown_key_err("[post]\n", "[motionblur]\nshutter_angle = 0.5\n\n[post]\n");
    assert_names(&err, "motionblur", "the top-level table");
    let err = unknown_key_err("duration_frames = 4\n", "duration_frames = 4\nduraton = 4\n");
    assert_names(&err, "duraton", "the top-level table");
}

#[test]
fn unknown_entity_key_is_rejected() {
    let err = unknown_key_err("color = [200, 80, 60]\n", "color = [200, 80, 60]\nrotaton = [0.0, 45.0, 0.0]\n");
    assert_names(&err, "rotaton", "[[entity]]");
    // A misspelled sub-table header is an unknown key of the entity.
    let err = unknown_key_err("color = [200, 80, 60]\n", "color = [200, 80, 60]\n\n[entity.particle]\neffect = \"fire\"\n");
    assert_names(&err, "particle", "[[entity]]");
}

#[test]
fn unknown_track_key_is_rejected() {
    let err = unknown_key_err("target = \"box\"\n", "target = \"box\"\ntaget = \"box\"\n");
    assert_names(&err, "taget", "[[track]]");
}

#[test]
fn unknown_keyframe_key_is_rejected() {
    // Inline keyframes and [[track.keyframes]] tables.
    let err = unknown_key_err("{ frame = 3, value = [5.0", "{ frame = 3, valeu = [5.0");
    assert_names(&err, "valeu", "[[track.keyframes]]");
    let err = unknown_key_err("frame = 3\nvalue", "frame = 3\neasng = \"linear\"\nvalue");
    assert_names(&err, "easng", "[[track.keyframes]]");
}

#[test]
fn unknown_cut_key_is_rejected() {
    let err = unknown_key_err("camera = \"camera\"\n", "camera = \"camera\"\nfrmae = 2\n");
    assert_names(&err, "frmae", "[[cut]]");
}

#[test]
fn unknown_outline_key_is_rejected() {
    let err = unknown_key_err("width = 1.1\n", "width = 1.1\nwidht = 1.2\n");
    assert_names(&err, "widht", "[outline]");
}

#[test]
fn unknown_post_key_is_rejected() {
    let err = unknown_key_err("bloom = true\n", "bloom = true\nblom = true\n");
    assert_names(&err, "blom", "[post]");
}

#[test]
fn unknown_key_in_neighbour_table_names_it_too() {
    // The context line is generic: tables that already denied unknown
    // keys get it as well.
    let err = unknown_key_err("[post]\n", "[style-params]\nbogus = 1.0\n\n[post]\n");
    assert_names(&err, "bogus", "[style-params]");
    // A dotted key: the segments before the unknown one are tables.
    let err = unknown_key_err("color = [200, 80, 60]\n", "color = [200, 80, 60]\nmaterial.roughnes = 0.5\n");
    assert_names(&err, "roughnes", "[entity.material]");
    let err = unknown_key_err("color = [200, 80, 60]\n", "color = [200, 80, 60]\nmaterl.roughness = 0.5\n");
    assert_names(&err, "materl", "[[entity]]");
    // Other parse errors are unchanged (no context line).
    let err = unknown_key_err("duration_frames = 4\n", "duration_frames = \"x\"\n");
    assert!(!err.contains("(in "), "{err}");
}

#[test]
fn unknown_key_in_fragment_is_rejected() {
    let dir = ptest_dir("unknown-key-fragment");
    let cases = [
        ("[[entity]]\nname = \"f\"\nshape = \"cube\"\nsize = [1.0, 1.0, 1.0]\nposition = [0.0, 0.0, 0.0]\ncolor = [1, 2, 3]\nrotaton = [0.0, 0.0, 0.0]\n", "rotaton", "[[entity]]"),
        ("[[track]]\nkind = \"translation\"\ntarget = \"box\"\ntaget = \"box\"\nkeyframes = []\n", "taget", "[[track]]"),
        ("[[track]]\nkind = \"translation\"\ntarget = \"box\"\nkeyframes = [ { frame = 0, valeu = [0.0, 0.0, 0.0] } ]\n", "valeu", "[[track.keyframes]]"),
        ("[[cut]]\nframe = 0\ncamera = \"camera\"\nfrmae = 1\n", "frmae", "[[cut]]"),
        ("[[template]]\nname = \"t\"\nshape = \"cube\"\nrotaton = [0.0, 0.0, 0.0]\n", "rotaton", "[[template]]"),
    ];
    for (i, (frag, key, table)) in cases.iter().enumerate() {
        write_scene(&dir, &format!("frag{i}.toml"), frag);
        let root = UNKNOWN_KEY_BASE.replacen(
            "[outline]",
            &format!("[[include]]\npath = \"frag{i}.toml\"\n\n[outline]"),
            1,
        );
        let path = write_scene(&dir, &format!("root{i}.toml"), &root);
        let err = load_scene_file(&path).expect_err("unknown key in a fragment must be a hard error");
        assert!(err.contains("[[include]]"), "{err}");
        assert_names(&err, key, table);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unknown_key_in_template_is_rejected() {
    let err = unknown_key_err(
        "[[entity]]\n",
        "[[template]]\nname = \"t\"\nshape = \"cube\"\nrotaton = [0.0, 0.0, 0.0]\n\n[[entity]]\n",
    );
    assert_names(&err, "rotaton", "[[template]]");
}

#[test]
fn gamepad_axis_name_is_an_exact_match() {
    for axis in schema_enum(VALID_GAMEPAD_AXES) {
        validate_gamepad_axis_name(&format!("gamepad:{axis}"), "test", "[input] move_x_axis")
            .unwrap_or_else(|e| panic!("{axis}: {e}"));
    }
    // Truncated, partial, empty and list-shaped names are not axes.
    for bad in ["gamepad:Left", "gamepad:StickX", "gamepad:X", "gamepad:", "gamepad:LeftStickX, LeftStickY"] {
        let err = validate_gamepad_axis_name(bad, "test", "[input] move_x_axis")
            .expect_err(bad);
        assert_eq!(
            err,
            format!("test: [input] move_x_axis {bad:?} must be \"gamepad:<Axis>\" with <Axis> in {VALID_GAMEPAD_AXES}, got {bad:?}")
        );
    }
}

#[test]
fn truncated_gamepad_axis_in_a_scene_is_rejected() {
    let text = "name = \"gp\"\nstyle = \"pbr\"\nduration_frames = 4\n\n[[entity]]\nname = \"player\"\nshape = \"cube\"\nsize = [1.0, 1.0, 1.0]\nposition = [0.0, 0.5, 0.0]\ncolor = [200, 80, 60]\n\n[input]\nplayer = \"player\"\nmove_x_axis = \"gamepad:Left\"\n";
    let err = parse_scene_text(text, "test").expect_err("gamepad:Left is not an axis");
    assert!(err.contains("move_x_axis \"gamepad:Left\" must be \"gamepad:<Axis>\""), "{err}");
    let ok = text.replace("gamepad:Left", "gamepad:LeftStickX");
    parse_scene_text(&ok, "test").expect("gamepad:LeftStickX is an axis");
}

// ---------------------------------------------------------------------------
// Geometry primitives, generators and hierarchy
// ---------------------------------------------------------------------------

const GEOM_HEAD: &str = "name = \"geom-test\"\nstyle = \"pbr\"\nduration_frames = 2\n";

fn geom_scene(body: &str) -> Result<ParsedScene, String> {
    parse_scene_text(&format!("{GEOM_HEAD}{body}"), "test")
}

fn geom_err(body: &str, needles: &[&str]) {
    let err = geom_scene(body).expect_err("must be a hard error");
    for n in needles {
        assert!(err.contains(n), "error {err:?} does not mention {n:?}");
    }
}

fn entity(shape: &str, extra: &str) -> String {
    format!("[[entity]]\nname = \"e\"\nshape = \"{shape}\"\nposition = [0, 0, 0]\ncolor = [200, 100, 50]\n{extra}\n")
}

#[test]
fn round_primitives_build_valid_meshes() {
    for (shape, size, closed) in [
        ("cylinder", "[0.5, 1.0]", true),
        ("cone", "[0.5, 1.0]", true),
        ("cone", "[0.5, 1.0, 0.2]", true),
        ("capsule", "[0.3, 1.0]", true),
        ("torus", "[1.0, 0.25]", true),
    ] {
        let p = geom_scene(&entity(shape, &format!("size = {size}\n[entity.geometry]\nsegments = 12\nrings = 4"))).unwrap();
        let g = p.entities[0].geometry.as_ref().expect("new shapes carry a mesh");
        crate::geometry::tests::check_invariants(&g.mesh);
        assert_eq!(g.closed, closed, "{shape}");
        assert!(p.entities[0].default_outline(), "{shape}");
    }
    // Segment counts reach Bevy's builders: a 12-segment cylinder with
    // 4 height segments has 5 rings of 13 vertices plus 2 caps of 12.
    let p = geom_scene(&entity("cylinder", "size = [0.5, 1.0]\n[entity.geometry]\nsegments = 12\nrings = 4")).unwrap();
    assert_eq!(crate::geometry::counts(&p.entities[0].geometry.as_ref().unwrap().mesh).0, 5 * 13 + 2 * 12);
    // Defaults apply without a table.
    let p = geom_scene(&entity("torus", "size = [1.0, 0.25]")).unwrap();
    assert_eq!(crate::geometry::counts(&p.entities[0].geometry.as_ref().unwrap().mesh).0, 33 * 25);
}

#[test]
fn geometry_validation_errors_name_the_key() {
    geom_err(&entity("cylinder", "size = [0.5]"), &["size needs 2 values [radius, height]"]);
    geom_err(&entity("cylinder", "size = [0.5, -1.0]"), &["finite and > 0"]);
    geom_err(&entity("torus", "size = [0.5, 0.5]"), &["minor_radius < major_radius"]);
    geom_err(&entity("cylinder", "size = [0.5, 1.0]\n[entity.geometry]\nsegments = 2"), &["segments", "3..=256"]);
    geom_err(&entity("cylinder", "size = [0.5, 1.0]\n[entity.geometry]\nsegments = 1000"), &["segments", "3..=256"]);
    geom_err(&entity("capsule", "size = [0.5, 1.0]\n[entity.geometry]\nrings = 5"), &["even"]);
    geom_err(&entity("cylinder", "size = [0.5, 1.0]\n[entity.geometry]\ndepth = 1.0"), &["`depth` does not apply", "segments, rings"]);
    geom_err(&entity("cube", "size = [1, 1, 1]\n[entity.geometry]\nsegments = 8"), &["does not apply to cube"]);
    geom_err(&entity("cylinder", "size = [0.5, 1.0]\n[entity.geometry]\nsegmentz = 8"), &["unknown field `segmentz`", "entity.geometry"]);
    geom_err(&entity("extrude", "size = [1.0]\n[entity.geometry]\npoints = [[0,0],[1,0],[0,1]]\ndepth = 1"), &["`size` does not apply", "scale"]);
    geom_err(&entity("extrude", "[entity.geometry]\npoints = [[0,0],[1,0],[0,1]]"), &["`depth` is required"]);
    geom_err(&entity("extrude", "[entity.geometry]\npoints = [[0,0],[1,1],[1,0],[0,1]]\ndepth = 1"), &["crosses"]);
    geom_err(&entity("extrude", "[entity.geometry]\npoints = [[0,0],[1,0],[0,1]]\ndepth = 1\nbevel_segments = 2"), &["bevel_segments needs bevel > 0"]);
    geom_err(&entity("lathe", "[entity.geometry]\npoints = [[1,0],[1,1]]\nangle = 400"), &["angle"]);
    geom_err(&entity("lathe", "outline = true\n[entity.geometry]\npoints = [[1,0],[1,1]]"), &["outline = true", "open edges"]);
    geom_err(&entity("tube", "[entity.geometry]\npath = [[0,0,0],[1,0,0]]"), &["`radius` is required"]);
    geom_err(&entity("tube", "[entity.geometry]\npath = [[0,0,0],[1,0,0]]\nradius = 0.1\ncurve = \"bezier\""), &["unknown curve", "catmull_rom"]);
    geom_err(&entity("mesh", "[entity.geometry]\npositions = [[0,0,0],[1,0,0],[0,1,0]]\nindices = [0, 1, 7]"), &["indices[2] = 7", "out of range"]);
    geom_err(&entity("mesh", "[entity.geometry]\npositions = [[0,0,0],[1,0,0],[0,1,0]]\nindices = [0, 1]"), &["multiple of 3"]);
    geom_err(&entity("mesh", "[entity.geometry]\npositions = [[0,0,0],[1,0,0],[0,1,0]]\nindices = [0, 1, 2]\nnormals = [[0,0,1]]"), &["normals needs one"]);
    geom_err("[[entity]]\nname = \"t\"\nkind = \"tree\"\nposition = [0, 0, 0]\n[entity.geometry]\nsegments = 8\n", &["only valid on plain `shape` entities"]);
    geom_err(&entity("cylinder", "size = [0.5, 1.0]\n[entity.material.displacement]\nsubdivisions = 8\nscale = 0.1\n[entity.material.maps.height]\npattern = \"height\"\n[entity.material.pattern]\nkind = \"grid\"\ncells = [2, 2]"), &["triangles on this cylinder"]);
}

#[test]
fn displacement_budget_is_scene_wide() {
    // A cube at subdivisions 8 is 12 * 4^8 = 786432 triangles, under the
    // per-entity limit; six instances (each builds its own mesh) pass the
    // scene-wide limit, five do not.
    let disp = |count: u32| entity("cube", &format!("size = [1, 1, 1]\ncount = {count}\nplacement = \"line\"\nspacing = 2.0\n[entity.material.displacement]\nsubdivisions = 8\nscale = 0.1\n[entity.material.maps.height]\npattern = \"height\"\n[entity.material.pattern]\nkind = \"grid\"\ncells = [2, 2]"));
    assert!(geom_scene(&disp(5)).is_ok());
    geom_err(&disp(6), &["scene-wide", "lower subdivisions or count"]);
}

#[test]
fn pattern_bakes_are_budgeted_scene_wide() {
    // Rows bake once each; five 2048^2 bakes pass the four-bake budget.
    // The check runs before a row's bake, so the error costs four bakes.
    let row = |i: u32| format!("[[entity]]\nname = \"e{i}\"\nshape = \"cube\"\nsize = [1, 1, 1]\nposition = [{i}, 0, 0]\ncolor = [200, 100, 50]\n[entity.material.maps.base_color]\npattern = \"color\"\n[entity.material.pattern]\nkind = \"grid\"\nresolution = 2048\n");
    let four: String = (0..4).map(row).collect();
    let mut five = four.clone();
    five.push_str(&row(4));
    geom_err(&five, &["scene-wide", "pattern bakes", "resolution"]);
    // A row without a pattern costs nothing.
    assert!(geom_scene(&format!("{four}{}", entity("cube", "size = [1, 1, 1]"))).is_ok());
}

#[test]
fn noise_normal_v_validation() {
    let m = |extra: &str| entity("sphere", &format!("size = [1.0]\n[entity.material]\n{extra}"));
    let p = geom_scene(&m("normal_strength = 1.0\nnoise_normal_v = \"height\"")).unwrap();
    assert!(p.entities[0].material.normal_v_from_height);
    let p = geom_scene(&m("normal_strength = 1.0\nnoise_normal_v = \"legacy\"")).unwrap();
    assert!(!p.entities[0].material.normal_v_from_height);
    let p = geom_scene(&m("normal_strength = 1.0")).unwrap();
    assert!(!p.entities[0].material.normal_v_from_height, "absent = legacy");
    geom_err(&m("noise_normal_v = \"height\""), &["noise_normal_v", "normal_strength > 0"]);
    geom_err(&m("normal_strength = 1.0\nnoise_normal_v = \"up\""), &["unknown noise_normal_v", "legacy, height"]);
}

#[test]
fn generators_parse_and_build() {
    let p = geom_scene(&entity("extrude", "[entity.geometry]\npoints = [[0,0],[2,0],[2,1],[1,1],[1,2],[0,2]]\ndepth = 0.5\nbevel = 0.05")).unwrap();
    let g = p.entities[0].geometry.as_ref().unwrap();
    crate::geometry::tests::check_invariants(&g.mesh);
    assert!(g.closed && p.entities[0].size.is_empty());
    let p = geom_scene(&entity("lathe", "[entity.geometry]\npoints = [[0,0],[1,0],[0.5,1],[0,1.2]]\nsegments = 24")).unwrap();
    assert!(p.entities[0].geometry.as_ref().unwrap().closed);
    let p = geom_scene(&entity("lathe", "[entity.geometry]\npoints = [[1,0],[1,1]]")).unwrap();
    assert!(!p.entities[0].default_outline(), "an open lathe has no outline by default");
    let p = geom_scene(&entity("tube", "[entity.geometry]\npath = [[1,0,0],[0,0,1],[-1,0,0],[0,0,-1]]\nradius = 0.1\nclosed = true")).unwrap();
    crate::geometry::tests::check_invariants(&p.entities[0].geometry.as_ref().unwrap().mesh);
    let p = geom_scene(&entity("mesh", "[entity.geometry]\npositions = [[0,0,0],[1,0,0],[0,1,0],[0,0,1]]\nindices = [0,2,1, 0,1,3, 0,3,2, 1,2,3]")).unwrap();
    assert!(p.entities[0].geometry.as_ref().unwrap().closed);
    // A template can carry a generated shape.
    let p = geom_scene("[[template]]\nname = \"post\"\nshape = \"cylinder\"\nsize = [0.1, 1.0]\ncolor = [1, 2, 3]\n[template.geometry]\nsegments = 6\n\n[[entity]]\nname = \"a\"\ntemplate = \"post\"\nposition = [0, 0, 0]\n").unwrap();
    assert_eq!(crate::geometry::counts(&p.entities[0].geometry.as_ref().unwrap().mesh).0, 2 * 7 + 2 * 6);
}

fn two(parent_of_b: &str, extra: &str) -> String {
    format!(
        "[[entity]]\nname = \"a\"\nshape = \"cube\"\nsize = [1, 1, 1]\nposition = [0, 0, 0]\ncolor = [1, 2, 3]\n{extra}\n[[entity]]\nname = \"b\"\nshape = \"sphere\"\nsize = [0.5]\nposition = [1, 0, 0]\ncolor = [1, 2, 3]\nparent = \"{parent_of_b}\"\n"
    )
}

#[test]
fn hierarchy_validation() {
    let p = geom_scene(&two("a", "")).unwrap();
    assert_eq!(p.entities[1].parent.as_deref(), Some("a"));
    geom_err(&two("nope", ""), &["parent = \"nope\" is not a shape entity", "a, b"]);
    geom_err(&two("b", ""), &["is the entity itself"]);
    geom_err(&two("a", "parent = \"b\""), &["parent chain loops", "->"]);
    geom_err(&two("a", "[entity.collider]\nshape = \"cuboid\"\n[entity.rigid-body]\nkind = \"static\""), &["is a physics body"]);
    geom_err("[[entity]]\nname = \"t\"\nkind = \"tree\"\nposition = [0, 0, 0]\nparent = \"x\"\n", &["`parent` is", "plain `shape` entities"]);
    // Instanced parent: name one instance.
    geom_err(
        "[[entity]]\nname = \"a\"\nshape = \"cube\"\nsize = [1, 1, 1]\nposition = [0, 0, 0]\ncolor = [1, 2, 3]\ncount = 2\n[[entity]]\nname = \"b\"\nshape = \"cube\"\nsize = [1, 1, 1]\nposition = [0, 0, 0]\ncolor = [1, 2, 3]\nparent = \"a\"\n",
        &["it is instanced", "a#0"],
    );
    let ok = "[[entity]]\nname = \"a\"\nshape = \"cube\"\nsize = [1, 1, 1]\nposition = [0, 0, 0]\ncolor = [1, 2, 3]\ncount = 2\n[[entity]]\nname = \"b\"\nshape = \"cube\"\nsize = [1, 1, 1]\nposition = [0, 0, 0]\ncolor = [1, 2, 3]\nparent = \"a#1\"\n";
    assert!(geom_scene(ok).is_ok());
    // A feature that reads world-space transforms refuses a child.
    geom_err(&format!("{}[[zone]]\nname = \"z\"\nentity = \"b\"\ncenter = [0, 0, 0]\nradius = 1.0\n", two("a", "")), &["[[zone]] \"z\"", "is a child"]);
    // ...but accepts the parent.
    assert!(geom_scene(&format!("{}[[zone]]\nname = \"z\"\nentity = \"a\"\ncenter = [0, 0, 0]\nradius = 1.0\n", two("a", ""))).is_ok());
}
