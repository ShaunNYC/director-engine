//! Director — library crate for the loop 11 web (WASM) target.
//!
//! The native binary (`src/main.rs`) declares these same modules for
//! itself; this crate exists so the wasm build can reuse the render
//! modules without the native-only ones. Deliberately NOT included:
//! * `mcp` — tokio multi-thread + rmcp stdio; `mio` has no wasm target.
//! * `finish` — `std::process::Command` (ffmpeg) + `std::os::unix`.
//! * `diff` — filesystem reads of render directories.
//! * `main` — clap argv; there is no argv in a browser.
//!
//! Included but never reached on web: `shader_patch` and `manifest`
//! (their `std::fs` / `std::process` paths run only from
//! `headless::run_unified`, which the web runner never calls);
//! they are declared here because `headless` references them and
//! the lib crate must compile whole on native too.
//!
//! `texture::decode_file`, the include reader, the glTF checker, and
//! the audio clip checker fail fast with a pinned error on wasm (no
//! filesystem); the gates fire at the parse boundary, and no
//! file-backed data reaches setup or render.
//!
//! The web entry point lives in `web.rs` (`cfg(target_arch =
//! "wasm32")` only) and is the only consumer of this crate on wasm.
//! On native this crate is a cdylib that changes no native behaviour.
//!
//! Deliberately NOT included here: `physics` — Avian + `std::fs` trace
//! writes are native-only (the web build has no physics plugin); see
//! `src/main.rs` for the native declaration.

pub mod animation;
pub mod rig;
pub mod spring;
pub mod channel_grade;
pub mod asset_order;
pub mod audio;
pub mod game;
pub mod gi;
pub mod gameplay;
pub mod geometry;
pub mod gltf_spike;
pub mod headless;
pub mod manifest;
pub mod material;
pub mod particles;
pub mod particle_sim;
pub mod passes;
pub mod bake;
pub mod probe;
pub mod many_lights;
pub mod fog_noise;
pub mod frame_format;

pub mod pattern;
pub mod reflector;
#[cfg(not(target_arch = "wasm32"))]
pub mod physics;
pub mod post;
pub mod relief;
pub mod cookie;
pub mod scene;
pub mod scene_camera;
pub mod scene_file;
pub mod shader_patch;
pub mod sky;
pub mod style;
pub mod terrain;
pub mod texture;
pub mod timeline;
pub mod water;

#[cfg(target_arch = "wasm32")]
pub mod web;
