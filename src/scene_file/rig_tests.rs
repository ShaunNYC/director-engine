//! WP-E: parse-time rules for clips (envelopes, masks, clip tracks),
//! morph and bone tracks, pose modes and node attachments. These read
//! the sample models (Fox, MorphStressTest, RiggedSimple): run
//! `scripts/fetch-models.sh` first. Every test name contains `model`,
//! so `cargo test --release model` (the model gate) runs them.

use super::*;

fn fox_scene(extra: &str) -> String {
    format!(
        r#"name = "rig-test"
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
{extra}"#
    )
}

fn err_of(text: &str) -> String {
    match parse_scene_text(text, "test") {
        Ok(_) => panic!("scene should fail:\n{text}"),
        Err(e) => e,
    }
}

const SURVEY_WALK_FADE: &str = r#"
[[animation]]
target = "fox"
clip = "Survey"
stop_frame = 6
fade_out = 6

[[animation]]
target = "fox"
clip = "Walk"
start_frame = 6
fade_in = 6
"#;

#[test]
fn rig_model_crossfade_parses_and_weights_sum_to_one() {
    let scene = parse_scene_text(&fox_scene(SURVEY_WALK_FADE), "test").expect("cross-fade parses");
    let (a, b) = (&scene.animations[0], &scene.animations[1]);
    for f in 0..24 {
        let sum = a.weight_at(f) + b.weight_at(f);
        assert!((sum - 1.0).abs() < 1e-6, "frame {f}: weights sum to {sum}");
    }
    assert_eq!(a.weight_at(5), 1.0);
    assert_eq!(b.weight_at(5), 0.0);
    assert_eq!(a.weight_at(12), 0.0);
    assert_eq!(b.weight_at(12), 1.0);
    assert!((b.weight_at(9) - 0.5).abs() < 1e-6);
    // A varying weight makes the model reset its rest pose each frame.
    assert_eq!(scene.rig.models.len(), 1);
    assert!(scene.rig.models[0].reset);
}

#[test]
fn rig_model_legacy_entries_stay_legacy() {
    let scene = parse_scene_text(
        &fox_scene("[[animation]]\ntarget = \"fox\"\nclip = \"Walk\"\nstart_frame = 3\n"),
        "test",
    )
    .expect("parses");
    assert!(!scene.animations[0].is_extended());
    assert!(scene.rig.is_empty(), "no rig work for a loop-12 scene");
}

#[test]
fn rig_model_envelope_rules() {
    let e = err_of(&fox_scene("[[animation]]\ntarget = \"fox\"\nclip = \"Walk\"\nfade_out = 3\n"));
    assert!(e.contains("fade_out needs stop_frame"), "{e}");
    let e = err_of(&fox_scene("[[animation]]\ntarget = \"fox\"\nclip = \"Walk\"\nstart_frame = 4\nfade_in = 6\nstop_frame = 8\n"));
    assert!(e.contains("before start_frame + fade_in = 10"), "{e}");
    let e = err_of(&fox_scene("[[animation]]\ntarget = \"fox\"\nclip = \"Walk\"\nstop_frame = 24\n"));
    assert!(e.contains("stop_frame 24 is outside duration_frames 24"), "{e}");
    let e = err_of(&fox_scene("[[animation]]\ntarget = \"fox\"\nclip = \"Walk\"\ntime_offset = 99.0\n"));
    assert!(e.contains("time_offset must be finite and in [0,"), "{e}");
}

#[test]
fn rig_model_mask_rules() {
    let ok = "[[animation]]\ntarget = \"fox\"\nclip = \"Run\"\nexclude_bones = [\"b_Spine02_03\"]\n[[animation]]\ntarget = \"fox\"\nclip = \"Survey\"\nbones = [\"b_Spine02_03\"]\n";
    parse_scene_text(&fox_scene(ok), "test").expect("mask parses");
    let e = err_of(&fox_scene("[[animation]]\ntarget = \"fox\"\nclip = \"Run\"\nbones = [\"b_Nope\"]\n"));
    assert!(e.contains("no node named \"b_Nope\"") && e.contains("\"b_Head_05\""), "lists the valid nodes: {e}");
    let e = err_of(&fox_scene("[[animation]]\ntarget = \"fox\"\nclip = \"Run\"\nbones = [\"b_Head_05\"]\nexclude_bones = [\"b_Head_05\"]\n"));
    assert!(e.contains("in both bones and exclude_bones"), "{e}");
    let e = err_of(&fox_scene("[[animation]]\ntarget = \"fox\"\nclip = \"Run\"\nbones = [\"b_Head_05\"]\nexclude_bones = [\"b_Tail01_012\"]\n"));
    assert!(e.contains("not under any node in bones"), "{e}");
    let e = err_of(&fox_scene("[[animation]]\ntarget = \"fox\"\nclip = \"Run\"\nbones = []\n"));
    assert!(e.contains("masks out every node"), "{e}");
}

fn param(name: &str, target: &str, keys: &[(u32, &str)]) -> String {
    let mut s = format!("\n[[track]]\nname = \"{name}\"\nkind = \"param\"\ntarget = \"{target}\"\n");
    for (f, v) in keys {
        s.push_str(&format!("[[track.keyframes]]\nframe = {f}\nvalue = {v}\n"));
    }
    s
}

#[test]
fn rig_model_clip_track_rules() {
    let walk = "[[animation]]\ntarget = \"fox\"\nclip = \"Walk\"\n";
    // A track needs an entry for its clip.
    let e = err_of(&fox_scene(&param("w", "entity.fox.clip.Run.weight", &[(0, "0.5")])));
    assert!(e.contains("no [[animation]] entry plays clip \"Run\""), "{e}");
    // Unknown clip lists the clips.
    let e = err_of(&fox_scene(&format!("{walk}{}", param("w", "entity.fox.clip.Jump.weight", &[(0, "0.5")]))));
    assert!(e.contains("has no clip \"Jump\"; clips: Survey, Walk, Run"), "{e}");
    // Weight range is checked on every frame.
    let e = err_of(&fox_scene(&format!("{walk}{}", param("w", "entity.fox.clip.Walk.weight", &[(0, "0.5"), (10, "1.5")]))));
    assert!(e.contains("clip weight must be finite and in [0, 1]"), "{e}");
    // Static weight + weight track: two drivers.
    let e = err_of(&fox_scene(&format!("{walk}weight = 0.5\n{}", param("w", "entity.fox.clip.Walk.weight", &[(0, "0.5")]))));
    assert!(e.contains("also gives a static weight"), "{e}");
    // Time track: range = the clip's duration; speed / mode on the entry refused.
    let e = err_of(&fox_scene(&format!("{walk}{}", param("t", "entity.fox.clip.Walk.time", &[(0, "0.0"), (10, "50.0")]))));
    assert!(e.contains("clip time must be finite and in [0,"), "{e}");
    let e = err_of(&fox_scene(&format!("{walk}mode = \"once\"\n{}", param("t", "entity.fox.clip.Walk.time", &[(0, "0.2")]))));
    assert!(e.contains("`mode` on the [[animation]] entry would do nothing"), "{e}");
    let e = err_of(&fox_scene(&format!(
        "{walk}{}{}",
        param("t", "entity.fox.clip.Walk.time", &[(0, "0.2")]),
        param("s", "entity.fox.clip.Walk.speed", &[(0, "1.0")])
    )));
    assert!(e.contains("time track"), "{e}");
    // Speed track: integrated into a clock that is a pure function of the frame.
    let scene = parse_scene_text(
        &fox_scene(&format!("{walk}{}", param("s", "entity.fox.clip.Walk.speed", &[(0, "2.0"), (23, "2.0")]))),
        "test",
    )
    .expect("speed track parses");
    let clock = scene.animations[0].speed_clock.as_ref().expect("speed clock");
    assert_eq!(clock[0], 0.0);
    assert!((clock[12] - 1.0).abs() < 1e-5, "12 frames at speed 2 = 1 s, got {}", clock[12]);
}

#[test]
fn rig_model_bone_track_rules_and_modes() {
    let scene = parse_scene_text(
        &fox_scene(&format!("bone_mode = \"add\"\n{}", param("r", "entity.fox.bone.b_Neck_04.rotation", &[(0, "[0, 0, 0]"), (10, "[0, 0, 40]")]))),
        "test",
    )
    .expect("bone track parses");
    let m = &scene.rig.models[0];
    assert!(m.bone_add && m.reset && m.bone_tracks.len() == 1);
    let e = err_of(&fox_scene(&param("r", "entity.fox.bone.b_Nope.rotation", &[(0, "[0, 0, 0]")])));
    assert!(e.contains("no node named \"b_Nope\""), "{e}");
    let e = err_of(&fox_scene(&param("r", "entity.fox.bone.b_Neck_04.twist", &[(0, "1.0")])));
    assert!(e.contains("`twist` is not a property"), "{e}");
    let e = err_of(&fox_scene("bone_mode = \"add\"\n"));
    assert!(e.contains("bone_mode is set but no param track"), "{e}");
    let e = err_of(&fox_scene("morph_mode = \"blend\"\n"));
    assert!(e.contains("not a mode; valid: override, add"), "{e}");
    // Two tracks on one bone property fight.
    let e = err_of(&fox_scene(&format!(
        "{}{}",
        param("a", "entity.fox.bone.b_Neck_04.rotation", &[(0, "[0, 0, 0]")]),
        param("b", "entity.fox.bone.b_Neck_04.rotation", &[(0, "[0, 0, 0]")])
    )));
    assert!(e.contains("already driven by param track"), "{e}");
}

fn morph_scene(extra: &str) -> String {
    format!(
        r#"name = "morph-test"
style = "toon"
duration_frames = 12

[[entity]]
name = "cube"
model = "models/MorphStressTest.glb"
position = [0, 0, 0]
{extra}"#
    )
}

#[test]
fn rig_model_morph_addressing() {
    let scene = parse_scene_text(
        &morph_scene(&format!(
            "{}{}{}",
            param("a", "entity.cube.morph.Key 1", &[(0, "0.0"), (11, "1.0")]),
            param("b", "entity.cube.morph.Main/Key 5", &[(0, "0.5")]),
            param("c", "entity.cube.morph.7", &[(0, "1.0")])
        )),
        "test",
    )
    .expect("morph tracks parse");
    let t: Vec<(String, usize)> = scene.rig.models[0].morph_tracks.iter().map(|m| (m.node.clone(), m.index)).collect();
    assert_eq!(t, vec![("Main".to_string(), 0), ("Main".to_string(), 4), ("Main".to_string(), 7)]);
    assert!(!scene.rig.models[0].reset, "override tracks need no rest reset");
    let e = err_of(&morph_scene(&param("a", "entity.cube.morph.Key 9", &[(0, "0.0")])));
    assert!(e.contains("no morph target \"Key 9\"") && e.contains("\"Key 8\""), "lists the targets: {e}");
    let e = err_of(&morph_scene(&param("a", "entity.cube.morph.Key 1", &[(0, "0.0"), (5, "1.5")])));
    assert!(e.contains("morph target weight must be finite and in [-1, 1]"), "{e}");
    // Same target by name and by index: one driver per weight.
    let e = err_of(&morph_scene(&format!(
        "{}{}",
        param("a", "entity.cube.morph.Key 1", &[(0, "0.0")]),
        param("b", "entity.cube.morph.0", &[(0, "0.0")])
    )));
    assert!(e.contains("already driven by param track"), "{e}");
    // Fox has no morph targets.
    let e = err_of(&fox_scene(&param("m", "entity.fox.morph.smile", &[(0, "0.0")])));
    assert!(e.contains("no morph targets to address"), "{e}");
}

#[test]
fn rig_model_attachment_rules() {
    let shape = |parent: &str| {
        format!("\n[[entity]]\nname = \"m\"\nshape = \"sphere\"\nsize = [5.0]\nposition = [0, 0, 0]\ncolor = [255, 0, 0]\nparent = \"{parent}\"\n")
    };
    let scene = parse_scene_text(&fox_scene(&shape("fox/b_Head_05")), "test").expect("attachment parses");
    assert_eq!(scene.rig.attachments.len(), 1);
    assert_eq!(scene.rig.attachments[0].node, "b_Head_05");
    let e = err_of(&fox_scene(&shape("fox/b_Hat")));
    assert!(e.contains("no node named \"b_Hat\"") && e.contains("\"b_Tail03_014\""), "lists nodes: {e}");
    // A model hangs from another model's node, not from its own.
    let e = err_of(&fox_scene("parent = \"fox/b_Head_05\"\n"));
    assert!(e.contains("cannot hang from its own skeleton"), "{e}");
    // A model attached to a node of a model attached to it loops.
    let two = format!(
        "parent = \"fox2/b_Head_05\"\n\n[[entity]]\nname = \"fox2\"\nmodel = \"models/Fox.glb\"\nposition = [0, 0, 0]\nparent = \"fox/b_Head_05\"\n"
    );
    let e = err_of(&fox_scene(&two));
    assert!(e.contains("parent chain loops"), "{e}");
    // A child of a node is a child: world-space readers refuse it.
    let ik = format!(
        "{}\n[[entity]]\nname = \"t\"\nshape = \"sphere\"\nsize = [0.1]\nposition = [1, 1, 0]\ncolor = [255, 0, 0]\n[[entity]]\nname = \"a\"\nshape = \"sphere\"\nsize = [0.1]\nposition = [0, 1, 0]\ncolor = [255, 0, 0]\n[[entity]]\nname = \"b\"\nshape = \"sphere\"\nsize = [0.1]\nposition = [0, 2, 0]\ncolor = [255, 0, 0]\n[[ik]]\nname = \"c\"\nkind = \"fabrik\"\njoints = [\"a\", \"b\"]\ntarget_entity = \"m\"\n",
        shape("fox/b_Head_05")
    );
    let e = err_of(&fox_scene(&ik));
    assert!(e.contains("which is a child"), "{e}");
}

#[test]
fn rig_model_unnamed_clip_by_index() {
    let text = r##"name = "rig-test"
style = "pbr"
duration_frames = 6

[[entity]]
name = "rig"
model = "models/RiggedSimple.glb"
position = [0, 0, 0]

[[animation]]
target = "rig"
clip = "#0"
stop_frame = 3
fade_out = 2
"##;
    let scene = parse_scene_text(text, "test").expect("#0 names the unnamed clip");
    assert_eq!(scene.animations[0].clip_index, 0);
    let e = err_of(&text.replace("#0", "#1"));
    assert!(e.contains("has no animation clip \"#1\""), "{e}");
}

#[test]
fn rig_model_node_names_with_dots() {
    let text = r#"name = "rig-test"
style = "pbr"
duration_frames = 6

[[entity]]
name = "rig"
model = "models/RiggedSimple.glb"
position = [0, 0, 0]

[[track]]
name = "bend"
kind = "param"
target = "entity.rig.bone.Bone.001.rotation"
[[track.keyframes]]
frame = 0
value = [0, 0, 0]
"#;
    let scene = parse_scene_text(text, "test").expect("dotted node name parses");
    assert_eq!(scene.rig.models[0].bone_tracks[0].node, "Bone.001");
}

#[test]
fn rig_model_clip_window_factor_is_pure() {
    use crate::animation::ClipWindow;
    let w = ClipWindow { start: 4, fade_in: 4, stop: Some(10), fade_out: 2 };
    let want = [0.0, 0.0, 0.0, 0.0, 0.0, 0.25, 0.5, 0.75, 1.0, 1.0, 1.0, 0.5, 0.0, 0.0];
    for (f, v) in want.iter().enumerate() {
        assert!((w.factor(f as u32) - v).abs() < 1e-6, "frame {f}: {} != {v}", w.factor(f as u32));
    }
    let cut = ClipWindow { start: 3, fade_in: 0, stop: Some(5), fade_out: 0 };
    assert_eq!((cut.factor(2), cut.factor(3), cut.factor(4), cut.factor(5)), (0.0, 1.0, 1.0, 0.0));
}
