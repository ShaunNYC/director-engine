//! WP-G gate: the preview contract. A strided render (`--stride N`,
//! `--preview`) and a `--frame-range` shard must save the same bytes as
//! the same-named frames of the full render, also with film grain
//! (keyed on the frame index) and motion blur (which reads the previous
//! rendered frame), alone and together. Runs the release binary
//! (`cargo test --release`).

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_director")
}

fn out_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("director-wpg-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn render(scene: &str, out: &Path, extra: &[&str]) {
    let o = Command::new(bin())
        .args(["render", scene, "--out"])
        .arg(out)
        .args(extra)
        .output()
        .expect("run director");
    assert!(
        o.status.success(),
        "render {scene} {extra:?} failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn frame_sha(dir: &Path, frame: u32) -> String {
    let p = dir.join(format!("frame_{frame:06}.png"));
    let bytes = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    format!("{:x}", Sha256::digest(&bytes))
}

/// Render `scene` in full (9 frames, small size) and every sampled
/// variant, then check each sampled frame against the full render.
fn assert_sampled_equal_full(tag: &str, scene: &str) {
    let size = ["--width", "320", "--height", "180", "--frames", "9"];
    let full = out_dir(&format!("{tag}-full"));
    render(scene, &full, &size);
    let variants: [(&str, Vec<&str>, Vec<u32>); 4] = [
        ("stride4", vec!["--stride", "4"], vec![0, 4, 8]),
        ("preview", vec!["--preview"], vec![0, 4, 8]),
        ("shard", vec!["--frame-range", "5", "8"], vec![5, 6, 7, 8]),
        ("shard-stride", vec!["--frame-range", "3", "8", "--stride", "5"], vec![3, 8]),
    ];
    for (name, args, frames) in variants {
        let dir = out_dir(&format!("{tag}-{name}"));
        let mut all: Vec<&str> = size.to_vec();
        all.extend(args.iter().copied());
        render(scene, &dir, &all);
        for f in &frames {
            assert_eq!(
                frame_sha(&dir, *f),
                frame_sha(&full, *f),
                "{scene}: frame {f} of the {name} render ({args:?}) differs from the full render's frame {f}"
            );
        }
        // Only the sampled frames are saved (motion-blur prelude
        // frames are rendered, never written).
        let saved = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".png"))
            .count();
        assert_eq!(saved, frames.len(), "{scene} {name}: saved {saved} frames, expected {frames:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    let _ = std::fs::remove_dir_all(&full);
}

#[test]
fn film_grain_stride_and_shards_equal_full_render() {
    assert_sampled_equal_full("grain", "scenes/post-film-grain.toml");
}

#[test]
fn motion_blur_stride_and_shards_equal_full_render() {
    assert_sampled_equal_full("mblur", "scenes/motion-blur.toml");
}

#[test]
fn grain_and_motion_blur_stride_and_shards_equal_full_render() {
    assert_sampled_equal_full("both", "scenes/preview-grain-motion-blur.toml");
}

#[test]
fn particle_lights_grain_and_motion_blur_stride_and_shards_equal_full_render() {
    assert_sampled_equal_full("plights", "scenes/preview-particle-lights-blur.toml");
}

#[test]
fn entity_light_on_animated_carrier_motion_blur_stride_and_shards_equal_full_render() {
    assert_sampled_equal_full("elight", "scenes/preview-entity-light-blur.toml");
}

#[test]
fn physics_motion_blur_and_grain_stride_and_shards_equal_full_render() {
    assert_sampled_equal_full("phys", "scenes/preview-physics-blur-grain.toml");
}

// WP-K K2 gates. Each scene failed the shard comparison before its fix.

#[test]
fn transparent_ties_under_a_panning_camera_stride_and_shards_equal_full_render() {
    // Tied depth-sort keys: the blend order must not depend on which
    // tiles left the view in earlier frames (fork hunk F6).
    assert_sampled_equal_full("ties", "scenes/preview-transparent-ties.toml");
}

#[test]
fn channel_grade_with_a_reflector_stride_and_shards_equal_full_render() {
    // The grade pass runs on its own camera's view only
    // (src/channel_grade.rs).
    assert_sampled_equal_full("cgrade", "scenes/preview-reflector-channel-grade.toml");
}

#[test]
fn auto_exposure_with_a_reflector_stride_and_shards_equal_full_render() {
    // The auto-exposure pass runs on its own camera's view only
    // (src/post.rs).
    assert_sampled_equal_full("aexp", "scenes/preview-reflector-auto-exposure.toml");
}

#[test]
fn fabrik_ik_stride_and_shards_equal_full_render() {
    // WP-K K3: FABRIK starts every frame from the rest chain, not
    // from last frame's solve (src/animation.rs).
    assert_sampled_equal_full("fabrik", "scenes/anim-ik-fabrik.toml");
}
