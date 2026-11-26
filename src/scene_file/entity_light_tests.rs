//! WP-H2 validation tests: `[entity.light]` (lights carried by
//! geometry). Rendering behaviour (the light follows an animated
//! entity in the same frame) is checked by the entity-lights-follow /
//! -follow-ref scene pair; these tests cover parsing, expansion order,
//! the local transform and every refusal.

use super::*;

const BASE: &str = r#"name = "h2-test"
style = "pbr"
duration_frames = 1
width = 64
height = 36
"#;

fn parse_style(style: &str, extra: &str) -> Result<ParsedScene, String> {
    parse_scene_text(
        &format!("{}\n{extra}", BASE.replace("\"pbr\"", &format!("{style:?}"))),
        "t",
    )
}

fn ok(extra: &str) -> ParsedScene {
    parse_style("pbr", extra).unwrap_or_else(|e| panic!("expected a valid scene: {e}"))
}

fn err_style(style: &str, extra: &str, needle: &str) {
    match parse_style(style, extra) {
        Ok(_) => panic!("expected an error containing {needle:?}"),
        Err(e) => assert!(e.contains(needle), "error {e:?} does not contain {needle:?}"),
    }
}

fn err(extra: &str, needle: &str) {
    err_style("pbr", extra, needle)
}

fn cube(name: &str, keys: &str, light: &str) -> String {
    format!(
        "[[entity]]\nname = {name:?}\nshape = \"cube\"\nsize = [0.2, 0.2, 0.2]\nposition = [0.0, 1.0, 0.0]\ncolor = [200, 200, 200]\n{keys}\n[entity.light]\n{light}\n"
    )
}

const POINT: &str = "kind = \"point\"\nintensity = 400.0";

#[test]
fn absent_table_spawns_nothing() {
    let p = ok("[[entity]]\nname = \"c\"\nshape = \"cube\"\nsize = [0.2, 0.2, 0.2]\nposition = [0.0, 1.0, 0.0]\ncolor = [200, 200, 200]\n");
    assert!(p.entity_lights.is_empty());
}

#[test]
fn every_instance_carries_one_light_in_instance_order() {
    let p = ok(&cube("c", "count = 5\nplacement = \"line\"\nstep = [1.0, 0.0, 0.0]", POINT));
    let targets: Vec<&str> = p.entity_lights.iter().map(|a| a.target.as_str()).collect();
    assert_eq!(targets, ["c#0", "c#1", "c#2", "c#3", "c#4"]);
    assert!(p.entity_lights.iter().all(|a| !a.on_model && !a.disc_base && !a.shadows));
    // One resolved light shared by the row.
    assert!(std::sync::Arc::ptr_eq(&p.entity_lights[0].light, &p.entity_lights[4].light));
    // Rows keep declaration order.
    let p = ok(&format!("{}{}", cube("b", "", POINT), cube("a", "", POINT)));
    let targets: Vec<&str> = p.entity_lights.iter().map(|a| a.target.as_str()).collect();
    assert_eq!(targets, ["b", "a"]);
}

#[test]
fn defaults_and_spot_axis() {
    let p = ok(&cube("c", "", POINT));
    let l = &p.entity_lights[0].light;
    assert_eq!(l.offset, [0.0; 3]);
    assert_eq!(l.color, [1.0; 3]);
    assert_eq!((l.range, l.radius, l.direction, l.shadows), (None, None, None, false));

    let p = ok(&cube(
        "s",
        "",
        "kind = \"spot\"\nintensity = 1000.0\noffset = [0.0, 0.0, 0.25]\ndirection = [0.0, -0.6, 1.0]",
    ));
    let a = &p.entity_lights[0];
    assert_eq!((a.light.outer_angle, a.light.inner_angle), (45.0, 0.0));
    let t = entity_light::local_transform(a);
    assert_eq!(t.translation, Vec3::new(0.0, 0.0, 0.25));
    let axis = t.rotation * Vec3::NEG_Z;
    let want = Vec3::new(0.0, -0.6, 1.0).normalize();
    assert!((axis - want).length() < 1e-5, "{axis:?} vs {want:?}");
}

#[test]
fn disc_base_rotation_is_undone() {
    let p = ok("[[entity]]\nname = \"d\"\nshape = \"disc\"\nsize = [1.0]\nposition = [0.0, 0.0, 0.0]\ncolor = [200, 200, 200]\n[entity.light]\nkind = \"spot\"\nintensity = 10.0\noffset = [0.0, 0.5, 0.0]\ndirection = [0.0, -1.0, 0.0]\n");
    let a = &p.entity_lights[0];
    assert!(a.disc_base);
    // The disc entity's own transform is rot_x(-90 deg) (no user rotation).
    let disc = Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2));
    let world = disc * entity_light::local_transform(a);
    assert!((world.translation - Vec3::new(0.0, 0.5, 0.0)).length() < 1e-5, "{:?}", world.translation);
    assert!((world.rotation * Vec3::NEG_Z - Vec3::NEG_Y).length() < 1e-5);
}

#[test]
fn shadows_opt_in_and_budget() {
    let p = ok(&cube("c", "", "kind = \"point\"\nintensity = 400.0\nshadows = true"));
    assert!(p.entity_lights[0].shadows);
    err(&cube("c", "", "kind = \"point\"\nintensity = 400.0\nshadows = false"), "`shadows = false` is the default");
    // 17 shadowed entity point lights exceed the 16 default without a budget.
    err(
        &cube("c", "count = 17\nplacement = \"line\"\nstep = [1.0, 0.0, 0.0]", "kind = \"point\"\nintensity = 400.0\nshadows = true"),
        "max_shadowed_point_lights",
    );
    // With a budget, the first N (declaration / instance order) keep theirs.
    let p = ok(&format!(
        "[lighting]\nmax_shadowed_point_lights = 2\n{}",
        cube("c", "count = 4\nplacement = \"line\"\nstep = [1.0, 0.0, 0.0]", "kind = \"point\"\nintensity = 400.0\nshadows = true")
    ));
    let kept: Vec<bool> = p.entity_lights.iter().map(|a| a.shadows).collect();
    assert_eq!(kept, [true, true, false, false]);
    // Shadowed spot lights are capped once an entity spot casts one.
    err(
        &cube(
            "s",
            "count = 17\nplacement = \"line\"\nstep = [1.0, 0.0, 0.0]",
            "kind = \"spot\"\nintensity = 10.0\ndirection = [0.0, -1.0, 0.0]\nshadows = true",
        ),
        "shadowed spot lights",
    );
}

#[test]
fn refusals_name_the_rule() {
    err_style("wire", &cube("c", "", POINT), "does not apply to style \"wire\"");
    err(&cube("c", "", "kind = \"directional\"\nintensity = 1.0"), "valid kinds: point, spot");
    err(&cube("c", "", "kind = \"spot\"\nintensity = 1.0"), "needs `direction`");
    err(&cube("c", "", "kind = \"point\"\nintensity = 1.0\ndirection = [0.0, -1.0, 0.0]"), "only valid on kind = \"spot\"");
    err(&cube("c", "", "kind = \"point\"\nintensity = 1.0\nouter_angle = 30.0"), "only valid on kind = \"spot\"");
    err(&cube("c", "", "kind = \"spot\"\nintensity = 1.0\ndirection = [0.0, 0.0, 0.0]"), "not a usable direction");
    err(&cube("c", "", "kind = \"spot\"\nintensity = 1.0\ndirection = [0.0, -1.0, 0.0]\nouter_angle = 90.0"), "`outer_angle` must be in (0, 90)");
    err(
        &cube("c", "", "kind = \"spot\"\nintensity = 1.0\ndirection = [0.0, -1.0, 0.0]\nouter_angle = 20.0\ninner_angle = 30.0"),
        "`inner_angle` must be in [0, outer_angle",
    );
    err(&cube("c", "", "kind = \"point\"\nintensity = -1.0"), "`intensity` must be finite and >= 0");
    err(&cube("c", "", "kind = \"point\"\nintensity = 1.0\nrange = 0.0"), "`range` must be finite and > 0");
    err(&cube("c", "", "kind = \"point\"\nintensity = 1.0\nradius = -0.1"), "`radius` must be finite and >= 0");
    err(&cube("c", "", "kind = \"point\"\nintensity = 1.0\noffset = [0.0, 1.0]"), "`offset` takes 3 values");
    err(&cube("c", "", "kind = \"point\"\nintensity = 1.0\noffset = [0.0, 1.0, 0.0, 2.0]"), "`offset` takes 3 values");
    err(&cube("c", "", "kind = \"point\"\nintensity = 1.0\ncast_shadows = true"), "unknown field");
    // Kits and particle emitters cannot carry a light.
    err(
        "[[entity]]\nname = \"k\"\nkind = \"tree\"\nposition = [0.0, 0.0, 0.0]\n[entity.light]\nkind = \"point\"\nintensity = 1.0\n",
        "kit",
    );
    err(
        "[[entity]]\nname = \"e\"\nkind = \"particles\"\nposition = [0.0, 0.0, 0.0]\n[entity.emitter]\nrate = 10.0\n[entity.light]\nkind = \"point\"\nintensity = 1.0\n",
        "light_count",
    );
}

#[test]
fn toon_and_flat_take_the_light_loop() {
    for style in ["toon", "flat"] {
        let p = parse_style(style, &cube("c", "", POINT)).unwrap_or_else(|e| panic!("{style}: {e}"));
        assert_eq!(p.entity_lights.len(), 1, "{style}");
    }
}
