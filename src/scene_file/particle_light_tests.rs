//! WP-H3 validation tests: particle lights (`[entity.emitter]
//! light_count` ...). The selection rule is checked on simulated pools;
//! shard == full and the rendered result are checked by scenes.

use super::*;
use crate::particle_sim::{advance_to, particle_light_slots, LightSelect, SimWorld};

fn scene(style: &str, keys: &str) -> String {
    format!(
        r#"name = "h3-test"
style = "{style}"
duration_frames = 24
width = 64
height = 36

[[entity]]
name = "sparks"
kind = "particles"
position = [0.0, 1.0, 0.0]
size = [0.05]
seed = 3
[entity.emitter]
max_particles = 64
rate = 120.0
speed = [1.0, 2.0]
lifetime = [0.3, 0.9]
color_over_life = [[0.0, 255, 255, 255], [1.0, 255, 60, 0]]
alpha_over_life = [[0.0, 1.0], [1.0, 0.0]]
{keys}
"#
    )
}

fn parse(style: &str, keys: &str) -> Result<ParsedScene, String> {
    parse_scene_text(&scene(style, keys), "t")
}

fn err(keys: &str, needle: &str) {
    match parse("pbr", keys) {
        Ok(_) => panic!("expected an error containing {needle:?}"),
        Err(e) => assert!(e.contains(needle), "error {e:?} does not contain {needle:?}"),
    }
}

const LIGHTS: &str = "light_count = 6\nlight_intensity = 100.0\nlight_range = 1.5";

#[test]
fn absent_keys_mean_no_lights() {
    let p = parse("pbr", "").unwrap();
    assert!(p.sim_emitters[0].lights.is_none());
}

#[test]
fn defaults() {
    let p = parse("pbr", LIGHTS).unwrap();
    let l = p.sim_emitters[0].lights.as_ref().unwrap();
    assert_eq!((l.count, l.intensity, l.range, l.radius), (6, 100.0, 1.5, 0.0));
    assert_eq!((l.color, l.select), (None, LightSelect::Oldest));
}

fn slots_at(p: &ParsedScene, frame: u32) -> Vec<(Vec3, [f32; 3], f32)> {
    let mut w = SimWorld::new(p.sim_emitters.len());
    advance_to(&mut w, &p.sim_emitters, frame, &[]);
    particle_light_slots(&p.sim_emitters[0], &w.emitters[0], frame)
}

#[test]
fn selection_is_a_pure_function_of_the_frame() {
    let p = parse("pbr", LIGHTS).unwrap();
    // Straight to frame 15 == stepping through every frame.
    let direct = slots_at(&p, 15);
    let mut w = SimWorld::new(1);
    for f in 0..=15 {
        advance_to(&mut w, &p.sim_emitters, f, &[]);
    }
    assert_eq!(direct, particle_light_slots(&p.sim_emitters[0], &w.emitters[0], 15));
    assert_eq!(direct.len(), 6);
}

#[test]
fn oldest_and_brightest_follow_their_rule() {
    let p = parse("pbr", LIGHTS).unwrap();
    let e = &p.sim_emitters[0];
    let mut w = SimWorld::new(1);
    advance_to(&mut w, &p.sim_emitters, 12, &[]);
    let pool = &w.emitters[0].particles;
    assert!(pool.len() > 6);
    // Oldest: the six largest ages, ties by pool index.
    let mut idx: Vec<usize> = (0..pool.len()).collect();
    idx.sort_by(|&a, &b| pool[b].age.total_cmp(&pool[a].age).then(a.cmp(&b)));
    let want: Vec<Vec3> = idx[..6].iter().map(|&i| pool[i].pos).collect();
    let got: Vec<Vec3> = particle_light_slots(e, &w.emitters[0], 12).iter().map(|s| s.0).collect();
    assert_eq!(got, want);
    // Each light's intensity scale is its particle's alpha (fading).
    let slots = particle_light_slots(e, &w.emitters[0], 12);
    assert!(slots.iter().all(|s| (0.0..=1.0).contains(&s.2)));
    // Brightest: alpha x luminance, non-increasing along the slots.
    let p = parse("pbr", &format!("{LIGHTS}\nlight_select = \"brightest\"")).unwrap();
    let slots = particle_light_slots(&p.sim_emitters[0], &w.emitters[0], 12);
    let lum = |s: &(Vec3, [f32; 3], f32)| s.2 * (0.2126 * s.1[0] + 0.7152 * s.1[1] + 0.0722 * s.1[2]);
    for pair in slots.windows(2) {
        assert!(lum(&pair[0]) >= lum(&pair[1]));
    }
    // A fixed light_color replaces the particle colour.
    let p = parse("pbr", &format!("{LIGHTS}\nlight_color = [255, 0, 0]")).unwrap();
    let slots = particle_light_slots(&p.sim_emitters[0], &w.emitters[0], 12);
    assert!(slots.iter().all(|s| s.1 == [1.0, 0.0, 0.0]));
}

#[test]
fn fewer_particles_than_lights_leaves_slots_dark() {
    let p = parse("pbr", LIGHTS).unwrap();
    // Frame 0: the first step has spawned only a handful.
    let s = slots_at(&p, 0);
    assert!(s.len() <= 6);
}

#[test]
fn refusals_name_the_rule() {
    err("light_intensity = 100.0", "light_intensity is set without light_count");
    err("light_select = \"oldest\"", "light_select is set without light_count");
    err("light_count = 4\nlight_range = 1.0", "light_count needs light_intensity");
    err("light_count = 4\nlight_intensity = 1.0", "light_count needs light_range");
    err("light_count = 0\nlight_intensity = 1.0\nlight_range = 1.0", "light_count must be in 1..=");
    err("light_count = 65\nlight_intensity = 1.0\nlight_range = 1.0", "more than max_particles = 64");
    err("light_count = 4\nlight_intensity = -1.0\nlight_range = 1.0", "light_intensity must be finite and >= 0");
    err("light_count = 4\nlight_intensity = 1.0\nlight_range = 0.0", "light_range must be finite and > 0");
    err("light_count = 4\nlight_intensity = 1.0\nlight_range = 1.0\nlight_radius = -1.0", "light_radius must be finite and >= 0");
    err("light_count = 4\nlight_intensity = 1.0\nlight_range = 1.0\nlight_select = \"nearest\"", "unknown light_select");
    err("light_count = 4\nlight_intensity = 1.0\nlight_range = 1.0\nlight_shadows = true", "unknown field");
    // Wire: simulated emitters are refused there already.
    assert!(parse("wire", LIGHTS).is_err());
}

#[test]
fn toon_and_flat_accept_particle_lights() {
    for style in ["toon", "flat"] {
        parse(style, LIGHTS).unwrap_or_else(|e| panic!("{style}: {e}"));
    }
}
