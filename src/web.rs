//! Loop 11 (web): the WASM entry point — render/preview-only.
//!
//! This is NOT the headless renderer. `headless::run_unified` cannot run
//! in a browser: it writes PNGs to `std::fs`, drives the app with
//! `ScheduleRunnerPlugin`, disables the window, copies frames back with
//! a blocking `map_async` poll, and exits the process. None of that
//! exists on `wasm32-unknown-unknown`.
//!
//! The web app instead:
//! * runs a normal windowed Bevy app on `<canvas id="director">`
//!   (WinitPlugin enabled, Bevy's winit event loop = requestAnimationFrame),
//! * renders the camera straight to that window — the scene setup
//!   functions take `Option<Res<RenderJob>>` and, with no `RenderJob`
//!   inserted, return no offscreen render target
//!   (`headless::camera_render_target`),
//! * advances `FrameTick` once per rendered frame in `PostUpdate` and
//!   wraps it at the scene length, so the preview loops. Animation is
//!   still a pure function of `FrameTick`, so frame N shows the same
//!   *scene* as native frame N — only the pixels are not
//!   hash-comparable (see the `web.determinism` registry entry).
//! * requests `BROWSER_WEBGPU | GL` backends, so WebGPU is preferred
//!   and WebGL2 is the fallback candidate (whether wgpu actually falls
//!   back when `navigator.gpu` is absent is unverified without a
//!   browser — open item).
//!
//! Exports (called from `web/index.html` via the wasm-bindgen glue):
//! * `director_start_demo()` — the M1 spinning-cube demo, 48 frames looped.
//! * `director_start(toml)` — parse a TOML scene with the same
//!   `scene_file::parse_scene_text` the CLI uses and preview it. A bad
//!   scene returns an `Err(JsValue)` with the CLI's error text instead
//!   of rendering. `.glb` models are NOT supported on web: a scene
//!   with a model fails at parse time (the file cannot be checked
//!   without a filesystem) — procedural scenes are the supported
//!   demo. File-backed images (`[entity.material.maps] path`,
//!   `[light.cookie] path`), `[[include]]`, and `[audio.clip]` files
//!   fail the same way, with a pinned error naming the remedy;
//!   pattern sources work. For console checks the page exposes
//!   `director_start` on `window` (see `web/index.html`).
//!
//! No MCP, no CLI, no filesystem, no PNGs, no hashes on this target —
//! by verdict, not by omission.

use crate::headless::FrameTick;
use crate::scene_file::{parse_scene_text, SceneFileData};
use crate::style::{style_by_name, ActiveStyle, FlatMaterial, ToonMaterial};
use bevy::pbr::wireframe::WireframePlugin;
use bevy::pbr::MaterialPlugin;
use bevy::prelude::*;
use bevy::render::settings::{Backends, RenderCreation, WgpuSettings};
use bevy::render::RenderPlugin;
use bevy::window::{ExitCondition, Window, WindowPlugin};
use wasm_bindgen::prelude::*;

/// How many frames the current preview loops over (scene length).
#[derive(Resource)]
struct WebLoop {
    duration_frames: u32,
}

/// Advance the frame clock once per rendered frame, in `PostUpdate` —
/// the same place the native path advances it (there, inside
/// `save_captured_frames`). The frame *rendered* on a tick therefore
/// shows that tick's content, and the next tick is already queued.
/// Wraps at the scene length so the preview loops instead of running
/// off the end of the timeline.
fn advance_web_tick(mut tick: ResMut<FrameTick>, web_loop: Res<WebLoop>) {
    tick.0 += 1;
    if tick.0 >= web_loop.duration_frames.max(1) {
        tick.0 = 0;
    }
}

/// The embedded default scene: `scenes/orbit.toml`, the same sample
/// scene the CLI renders. Embedded at build time so the demo page works
/// with no fetch at all.
const DEFAULT_SCENE_TOML: &str = include_str!("../scenes/orbit.toml");

/// Start the M1 demo scene (spinning cube, PBR, 48 frames, looped).
#[wasm_bindgen]
pub fn director_start_demo() {
    console_error_panic_hook::set_once();
    let mut app = build_web_app(640, 360, 48, Color::srgb_u8(24, 24, 32), None);
    app.add_systems(Startup, crate::scene::setup_demo_scene)
        .add_systems(Update, crate::scene::animate_by_frame_tick);
    app.run();
}

/// Start a TOML scene passed in as text (from JS, e.g. fetched from the
/// server or pasted). Returns the parse error as a JS exception on a bad
/// scene — the same error text the CLI prints for the same file.
#[wasm_bindgen]
pub fn director_start(scene_toml: &str) -> Result<(), JsValue> {
    console_error_panic_hook::set_once();
    let parsed = parse_scene_text(scene_toml, "web scene")
        .map_err(|e| JsValue::from_str(&e))?;
    // pbr only: toon/flat/wire shaders do not read Bevy's clustered
    // lights, so the 204 cap says nothing about them.
    if parsed.style_name == "pbr" {
        if let Some(warning) = parsed.webgl2_cluster_warning() {
            web_sys::console::warn_1(&JsValue::from_str(&warning));
        }
    }
    let pack = style_by_name(&parsed.style_name)
        .ok_or_else(|| JsValue::from_str(&format!("unknown style {:?}", parsed.style_name)))?;
    let (width, height, duration) = (parsed.width, parsed.height, parsed.duration_frames);
    let clear = pack.clear_color();
    let ssr = parsed.reflections.ssr;
    let mut app = build_web_app(width, height, duration, clear, Some(pack.name()));
    // WP8 soft particles: registered only when the scene uses them
    // (see headless.rs).
    if crate::particle_sim::scene_uses_soft_particles(&parsed.sim_emitters) {
        app.add_plugins(crate::particle_sim::SoftParticlePlugin);
    }
    // WP-D1 planar reflection: registered only for reflector scenes
    // (see headless.rs).
    if crate::reflector::scene_uses_reflectors(&parsed.reflectors) {
        crate::reflector::install(&mut app, &parsed);
    }
    app.insert_resource(SceneFileData(parsed))
        .insert_resource(crate::gltf_spike::GltfLoadGate {
            ready: true,
            ..Default::default()
        })
        .insert_resource(crate::gltf_spike::GltfAnims::default());
    if ssr {
        app.insert_resource(bevy::pbr::DefaultOpaqueRendererMethod::deferred());
    }
    app.add_systems(Startup, crate::scene_file::setup_scene_file)
        .add_systems(
            Update,
            (
                crate::gltf_spike::poll_gltf_gate,
                crate::gltf_spike::rematerialize_gltf,
                crate::gltf_spike::apply_gltf_material_overrides,
                crate::gltf_spike::attach_gltf_animations,
                crate::timeline::apply_timeline,
                crate::scene_file::apply_param_tracks,
                crate::scene_camera::apply_scene_cameras,
                crate::gltf_spike::drive_gltf_animation,
                crate::water::update_water,
                crate::particles::animate_particles,
                crate::particle_sim::simulate_particles,
                crate::fog_noise::scroll_density,
            )
                .chain(),
        );
    app.run();
    Ok(())
}

/// Start the embedded default scene (`scenes/orbit.toml`).
#[wasm_bindgen]
pub fn director_start_default_scene() -> Result<(), JsValue> {
    director_start(DEFAULT_SCENE_TOML)
}

fn build_web_app(
    width: u32,
    height: u32,
    duration_frames: u32,
    clear: Color,
    style_name: Option<&'static str>,
) -> App {
    let mut app = App::new();
    app.insert_resource(ClearColor(clear))
        .insert_resource(FrameTick(0))
        .insert_resource(WebLoop { duration_frames })
        .add_plugins(
            // WebGPU preferred, WebGL2 fallback candidate.
            // WgpuSettings is not a Resource in Bevy 0.20 — it travels
            // inside RenderPlugin::render_creation. No COOP/COEP needed:
            // single-threaded, no SharedArrayBuffer.
            DefaultPlugins
                .set(RenderPlugin {
                    render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
                        backends: Some(Backends::BROWSER_WEBGPU | Backends::GL),
                        ..default()
                    })),
                    ..default()
                })
                .set(WindowPlugin {
                primary_window: Some(Window {
                    canvas: Some("#director".into()),
                    resolution: (width, height).into(),
                    fit_canvas_to_parent: true,
                    ..default()
                }),
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
                // Loop 12 (Team 4, audio): the web build is
                // preview-only and has no `director run` — live audio
                // is a windowed-native-run surface, so the plugin
                // stays out of the web App too (same gating rule as
                // the headless render in `headless.rs`).
                .disable::<bevy::audio::AudioPlugin>(),
        )
        .add_plugins(MaterialPlugin::<ToonMaterial>::default())
        .add_plugins(MaterialPlugin::<FlatMaterial>::default())
        .add_plugins(crate::asset_order::CanonicalMaterialOrderPlugin::<ToonMaterial>::default())
        .add_plugins(crate::asset_order::CanonicalMaterialOrderPlugin::<FlatMaterial>::default())
        .add_plugins(WireframePlugin::default())
        .add_plugins(crate::post::DirectorPostPlugin)
        .add_systems(PostUpdate, advance_web_tick);
    if let Some(name) = style_name {
        app.insert_resource(ActiveStyle(name));
    }
    app
}
