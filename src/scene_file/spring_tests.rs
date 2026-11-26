//! WP-J1: parse-time rules for `[[spring]]`. These read the sample
//! models (Fox, RiggedSimple, CesiumMan): run `scripts/fetch-models.sh`
//! first. Every test name contains `model`, so the model gate runs them.

use super::*;

fn scene(extra: &str) -> String {
    format!(
        r#"name = "spring-test"
style = "pbr"
duration_frames = 24

[[light]]
kind = "point"
position = [4.0, 8.0, 4.0]
intensity = 600.0

[[entity]]
name = "fox"
model = "models/Fox.glb"
position = [0, 0, 0]
scale = [0.01, 0.01, 0.01]

[[entity]]
name = "rod"
model = "models/RiggedSimple.glb"
position = [2, 0, 0]
scale = [0.1, 0.1, 0.1]
{extra}"#
    )
}

fn err_of(text: &str) -> String {
    match parse_scene_text(text, "test") {
        Ok(_) => panic!("scene should fail:\n{text}"),
        Err(e) => e,
    }
}

#[test]
fn spring_model_chain_from_root_walks_single_children() {
    let s = parse_scene_text(&scene("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\n"), "test").expect("parses");
    let sp = &s.rig.springs[0];
    assert_eq!(sp.joints, vec!["b_Tail01_012", "b_Tail02_013", "b_Tail03_014"]);
    assert_eq!(sp.simulated().len(), 2);
    assert_eq!((sp.stiffness, sp.damping, sp.gravity), (1.0, 0.4, 0.0));
    // The spring's model resets its rest pose every frame.
    assert!(s.rig.models.iter().any(|m| m.model == "fox" && m.reset));
}

#[test]
fn spring_model_scene_without_springs_is_unchanged() {
    let s = parse_scene_text(&scene(""), "test").expect("parses");
    assert!(s.rig.is_empty());
}

#[test]
fn spring_model_explicit_list_and_colliders() {
    let s = parse_scene_text(
        &scene(
            r#"[[spring]]
model = "rod"
chain = ["Bone", "Bone.001"]
gravity = 1.0
gravity_dir = [0, 0, -2]
radius = 0.05
colliders = [{ node = "Armature", offset = [0, 1, 0], radius = 0.2 }, { node = "fox/b_Head_05", radius = 0.1, tail = [10, 0, 0] }]
"#,
        ),
        "test",
    )
    .expect("parses");
    let sp = &s.rig.springs[0];
    assert_eq!(sp.gravity_dir, Vec3::new(0.0, 0.0, -1.0));
    assert_eq!(sp.colliders[0].model, "rod");
    assert_eq!(sp.colliders[1].model, "fox");
    assert_eq!(sp.colliders[1].node, "b_Head_05");
    assert!(s.rig.models.iter().any(|m| m.model == "fox" && !m.reset));
}

#[test]
fn spring_model_refusals() {
    let cases: &[(&str, &str)] = &[
        ("[[spring]]\nmodel = \"nope\"\nchain = \"x\"\n", "not a glTF model entity"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Hip_01\"\n", "child nodes"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail03_014\"\n", "at least 2"),
        ("[[spring]]\nmodel = \"fox\"\nchain = [\"b_Tail01_012\", \"b_Tail03_014\"]\n", "not a child of"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\ndamping = 0.0\n", "damping = 0 is out of range"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\nstiffness = 40\n", "stiffness = 40 is out of range"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\ngravity_dir = [1, 0, 0]\n", "gravity is 0"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\ngravity = 1\ngravity_dir = [0, 0, 0]\n", "non-zero"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\nradius = 0.1\n", "without colliders"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\nwind_turbulence = 0.5\n", "without wind"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\nwind = [1, 0, 0]\nwind_seed = 3\n", "wind_turbulence 0"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\ngravity_dir = [0, -1, 0, 0]\n", ""),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\nstiffnes = 1\n", "unknown field"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\n\n[[spring]]\nmodel = \"fox\"\nchain = [\"b_Tail02_013\", \"b_Tail03_014\"]\n", "already simulated"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\ncolliders = [{ node = \"b_Tail02_013\", radius = 0.1 }]\n", "colliders must sit on kinematic nodes"),
        ("[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\ncolliders = [{ node = \"b_Hip_01\", radius = 0.0 }]\n", "radius = 0 is out of range"),
    ];
    for (extra, want) in cases {
        let e = err_of(&scene(extra));
        assert!(e.contains(want), "{extra}\n=> {e}\n(want {want:?})");
    }
}

#[test]
fn spring_model_bone_track_on_joint_is_one_driver_too_many() {
    let e = err_of(&scene(
        r#"[[spring]]
model = "fox"
chain = "b_Tail01_012"

[[track]]
kind = "param"
target = "entity.fox.bone.b_Tail02_013.rotation"
keyframes = [{ frame = 0, value = [0, 0, 0] }, { frame = 10, value = [0, 0, 30] }]
"#,
    ));
    assert!(e.contains("one driver per value"), "{e}");
    // A rotation track on the chain's parent is the normal way to move it.
    parse_scene_text(
        &scene(
            r#"[[spring]]
model = "fox"
chain = "b_Tail01_012"

[[track]]
kind = "param"
target = "entity.fox.bone.b_Hip_01.rotation"
keyframes = [{ frame = 0, value = [0, 0, 0] }, { frame = 10, value = [0, 0, 30] }]
"#,
        ),
        "test",
    )
    .expect("a track on the parent is fine");
}

#[test]
fn spring_model_physics_is_refused() {
    let e = err_of(&scene(
        "[physics]\n\n[[entity]]\nname = \"ball\"\nshape = \"sphere\"\nsize = [0.2]\nposition = [0, 2, 0]\ncolor = [200, 50, 50]\n[entity.collider]\nshape = \"ball\"\n[entity.rigid-body]\nkind = \"dynamic\"\n\n[[spring]]\nmodel = \"fox\"\nchain = \"b_Tail01_012\"\n",
    ));
    assert!(e.contains("cannot be combined with [physics]"), "{e}");
}
