//! WP-H1 validation tests: `[[entity]]` rows take the `[[light]]` row
//! placement grammar (`many_lights::layout`), the original entity
//! layouts stay as they were, and the two never mix.

use super::*;

const BASE: &str = r#"name = "h1-test"
style = "pbr"
duration_frames = 1
width = 64
height = 36

[[light]]
kind = "point"
position = [2.0, 4.0, 2.0]
intensity = 800.0
"#;

fn parse(extra: &str) -> Result<ParsedScene, String> {
    parse_scene_text(&format!("{BASE}\n{extra}"), "t")
}

fn ok(extra: &str) -> ParsedScene {
    parse(extra).unwrap_or_else(|e| panic!("expected a valid scene: {e}"))
}

fn err(extra: &str, needle: &str) {
    match parse(extra) {
        Ok(_) => panic!("expected an error containing {needle:?}"),
        Err(e) => assert!(e.contains(needle), "error {e:?} does not contain {needle:?}"),
    }
}

fn row(keys: &str) -> String {
    format!(
        "[[entity]]\nname = \"p\"\nshape = \"cube\"\nsize = [0.2, 0.2, 0.2]\nposition = [1.0, 2.0, 3.0]\ncolor = [200, 200, 200]\n{keys}\n"
    )
}

fn positions(p: &ParsedScene, prefix: &str) -> Vec<[f32; 3]> {
    p.entities
        .iter()
        .filter(|e| e.name.starts_with(prefix))
        .map(|e| e.position)
        .collect()
}

#[test]
fn line_grid_ring_follow_the_light_row_layout() {
    let p = ok(&row("count = 3\nplacement = \"line\"\nstep = [0.0, 1.0, 2.0]"));
    assert_eq!(positions(&p, "p#"), vec![[1.0, 1.0, 1.0], [1.0, 2.0, 3.0], [1.0, 3.0, 5.0]]);
    let p = ok(&row("count = 5\nplacement = \"grid\"\ncolumns = 3\ngrid_spacing = [1.0, 2.0]"));
    assert_eq!(
        positions(&p, "p#"),
        vec![[0.0, 2.0, 2.0], [1.0, 2.0, 2.0], [2.0, 2.0, 2.0], [0.0, 2.0, 4.0], [1.0, 2.0, 4.0]]
    );
    let p = ok(&row("count = 4\nplacement = \"ring\"\nring_radius = 2.0\nring_align = true"));
    let e: Vec<&SceneEntity> = p.entities.iter().filter(|e| e.name.starts_with("p#")).collect();
    for (i, e) in e.iter().enumerate() {
        let a = (90.0 * i as f32).to_radians();
        assert!((e.position[0] - (1.0 + 2.0 * a.cos())).abs() < 1e-5);
        assert_eq!(e.position[1], 2.0);
        assert!((e.position[2] - (3.0 + 2.0 * a.sin())).abs() < 1e-5);
        // ring_align: yaw = -angle, so local +X points outward.
        assert_eq!(e.rotation_euler_deg[1], -90.0 * i as f32);
        assert_eq!(e.scale, [1.0; 3]);
    }
}

/// An entity row and a light row with the same position, count,
/// scatter_size and seed land on exactly the same points.
#[test]
fn scatter_matches_the_light_row_with_the_same_seed() {
    let p = ok(&format!(
        "[lighting]\nmax_shadowed_point_lights = 0\n[[light]]\nkind = \"point\"\nposition = [1.0, 2.0, 3.0]\nintensity = 10.0\ncount = 20\nplacement = \"scatter\"\nscatter_size = [4.0, 2.0, 6.0]\nseed = 9\n{}",
        row("count = 20\nplacement = \"scatter\"\nscatter_size = [4.0, 2.0, 6.0]\nseed = 9")
    ));
    let lights: Vec<[f32; 3]> = p.lights.iter().skip(1).map(|l| l.position.unwrap()).collect();
    assert_eq!(lights.len(), 20);
    assert_eq!(positions(&p, "p#"), lights);
    // No random yaw or scale unless asked for.
    assert!(p.entities.iter().all(|e| e.scale == [0.2 / 0.2; 3] && e.rotation_euler_deg == [0.0; 3]));
}

#[test]
fn variations_are_bounded_and_seeded() {
    let p = ok(&row("count = 30\nplacement = \"line\"\nstep = [1.0, 0.0, 0.0]\nscale_variation = 0.5\nyaw_variation = 30.0\nseed = 3"));
    for e in &p.entities {
        assert!(e.scale[0] >= 0.5 && e.scale[0] <= 1.5 && e.scale[0] == e.scale[1]);
        assert!(e.rotation_euler_deg[1].abs() <= 30.0);
    }
    let q = ok(&row("count = 30\nplacement = \"line\"\nstep = [1.0, 0.0, 0.0]\nscale_variation = 0.5\nyaw_variation = 30.0\nseed = 4"));
    assert_ne!(
        p.entities.iter().map(|e| e.scale[0]).collect::<Vec<_>>(),
        q.entities.iter().map(|e| e.scale[0]).collect::<Vec<_>>()
    );
}

/// The original layouts are untouched (same numbers as `instance_placement`).
#[test]
fn original_layouts_are_unchanged() {
    let p = ok(&row("count = 3\nplacement = \"line\"\nspacing = 2.0"));
    assert_eq!(positions(&p, "p#"), vec![[-1.0, 2.0, 3.0], [1.0, 2.0, 3.0], [3.0, 2.0, 3.0]]);
    let p = ok(&row("count = 4"));
    assert_eq!(positions(&p, "p#"), vec![[0.0, 2.0, 2.0], [2.0, 2.0, 2.0], [0.0, 2.0, 4.0], [2.0, 2.0, 4.0]]);
    let p = ok(&row("count = 5\nplacement = \"scatter\"\narea = [4.0, 4.0]\nseed = 2"));
    assert!(p.entities.iter().all(|e| e.position[1] == 2.0));
}

#[test]
fn contradictions_and_inert_keys_are_errors() {
    err(&row("count = 4\nplacement = \"line\"\nstep = [1.0, 0.0, 0.0]\nspacing = 1.0"), "`spacing` belongs to the original entity layouts");
    err(&row("count = 4\nplacement = \"scatter\"\nscatter_size = [1.0, 1.0, 1.0]\narea = [2.0, 2.0]"), "`area` belongs to the original entity layouts");
    err(&row("count = 4\nplacement = \"ring\""), "needs `ring_radius`");
    err(&row("count = 4\nstep = [1.0, 0.0, 0.0]"), "needs `placement`");
    err(&row("placement = \"line\"\nstep = [1.0, 0.0, 0.0]"), "needs `count` > 1");
    err(&row("count = 4\nplacement = \"line\"\nstep = [1.0, 0.0, 0.0]\nring_radius = 2.0"), "`ring_radius` does not apply to placement \"line\"");
    err(&row("count = 4\nplacement = \"ring\"\nring_radius = 1.0\nring_align = false"), "`ring_align = false` is the default");
    err(&row("count = 4\nplacement = \"line\"\nstep = [1.0, 0.0, 0.0]\nscale_variation = 1.0"), "`scale_variation` must be in 0..1");
    err(&row("count = 4\nplacement = \"line\"\nstep = [1.0, 0.0, 0.0]\nyaw_variation = 200.0"), "`yaw_variation` must be in 0..=180");
    err(&row("count = 4\nplacement = \"line\"\nstep = [1.0, 0.0, 0.0]\nyaw_variation = 0.0"), "`yaw_variation = 0` is the default");
    err(&row("count = 4\nplacement = \"spiral\"\nstep = [1.0, 0.0, 0.0]"), "unknown placement \"spiral\"");
    err(&row("count = 5\nplacement = \"line\"\nstep = [3e38, 0.0, 0.0]"), "non-finite");
    err(
        "[[light]]\nkind = \"point\"\nposition = [0.0, 1.0, 0.0]\nintensity = 1.0\ncount = 4\nplacement = \"ring\"\nring_radius = 1.0\nring_align = true\n",
        "a point light has no orientation",
    );
    err(
        "[[entity]]\nname = \"s\"\nkind = \"particles\"\nposition = [0.0, 0.0, 0.0]\nstep = [1.0, 0.0, 0.0]\n[entity.emitter]\nrate = 1.0\n",
        "a simulated emitter is one emitter",
    );
}

/// Kits and preset particle emitters take the same layouts.
#[test]
fn kits_and_preset_particles_take_the_row_layouts() {
    let p = ok("[[entity]]\nname = \"t\"\nkind = \"tree\"\nposition = [0.0, 0.0, 0.0]\ncount = 3\nplacement = \"line\"\nstep = [0.0, 1.0, 4.0]\n");
    let trunks: Vec<[f32; 3]> = p.entities.iter().filter(|e| e.name.ends_with("_trunk")).map(|e| e.position).collect();
    assert_eq!(trunks.len(), 3);
    assert!(trunks[0][2] < trunks[1][2] && trunks[1][2] < trunks[2][2] && trunks[0][1] < trunks[2][1]);
    let p = ok("[[entity]]\nname = \"rain\"\nkind = \"particles\"\nposition = [0.0, 5.0, 0.0]\narea = [2.0, 2.0]\ncount = 2\nplacement = \"line\"\nstep = [6.0, 0.0, 0.0]\n[entity.particles]\nparticles = 4\n");
    assert_eq!(p.particles.len(), 2);
    assert_eq!(p.particles[0].origin, [-3.0, 5.0, 0.0]);
    assert_eq!(p.particles[1].origin, [3.0, 5.0, 0.0]);
    assert_eq!(p.particles[0].area, [2.0, 2.0]);
}

/// A spot row with `ring_align` turns each cone axis outward.
#[test]
fn spot_ring_align_turns_the_axis() {
    let p = ok("[[light]]\nkind = \"spot\"\nposition = [0.0, 3.0, 0.0]\ndirection = [1.0, 0.0, 0.0]\nintensity = 100.0\ncount = 4\nplacement = \"ring\"\nring_radius = 1.0\nring_align = true\n");
    for (i, l) in p.lights.iter().skip(1).enumerate() {
        let a = (90.0 * i as f32).to_radians();
        let d = l.direction.unwrap();
        assert!((d[0] - a.cos()).abs() < 1e-5 && (d[2] - a.sin()).abs() < 1e-5, "{i}: {d:?}");
    }
}

#[test]
fn layout_arrays_need_their_exact_length() {
    // A TOML array with extra values must not silently drop them.
    err(
        &row("count = 4\nplacement = \"grid\"\ncolumns = 2\ngrid_spacing = [1.0, 0.0, 2.0]"),
        "`grid_spacing` takes 2 values [x, z], got 3",
    );
    err(&row("count = 3\nplacement = \"line\"\nstep = [1.0, 0.0]"), "`step` takes 3 values");
    err(
        &row("count = 3\nplacement = \"scatter\"\nscatter_size = [1.0, 0.0, 1.0, 1.0]"),
        "`scatter_size` takes 3 values",
    );
    // The same rule on a [[light]] row (one grammar).
    err(
        "[[light]]\nkind = \"point\"\nposition = [0.0, 1.0, 0.0]\nintensity = 10.0\ncount = 4\nplacement = \"grid\"\ncolumns = 2\ngrid_spacing = [1.0, 0.0, 2.0]\n",
        "`grid_spacing` takes 2 values",
    );
}
