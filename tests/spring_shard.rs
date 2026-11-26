//! WP-J1: spring-bone chains are a pure function of the frame index.
//! A `--frame-range` shard, a `--stride` render and a `--preview` render
//! re-simulate the skipped frames on the CPU (no rendering) and must
//! equal the same frames of the full render; the step response must lag
//! and then settle (damped, not exploding), also at the extremes of the
//! legal parameter ranges. Runs the release binary (`cargo test
//! --release`) on the sample models (`scripts/fetch-models.sh`).

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_director")
}

fn out_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("director-wpj1-{tag}-{}", std::process::id()));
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
    assert!(o.status.success(), "render {scene} {extra:?} failed: {}", String::from_utf8_lossy(&o.stderr));
}

fn sha(dir: &Path, n: u32) -> String {
    let p = dir.join(format!("frame_{n:06}.png"));
    let bytes = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    format!("{:x}", Sha256::digest(&bytes))
}

fn saved(dir: &Path) -> Vec<u32> {
    let mut v: Vec<u32> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| {
            let n = e.ok()?.file_name().into_string().ok()?;
            n.strip_prefix("frame_")?.strip_suffix(".png")?.parse().ok()
        })
        .collect();
    v.sort();
    v
}

fn same_frames(a: &Path, b: &Path, what: &str) {
    let frames = saved(b);
    assert!(!frames.is_empty(), "{what}: no frames");
    for n in frames {
        assert_eq!(sha(a, n), sha(b, n), "{what}: frame {n} differs from the full render");
    }
}

const STEP: &str = "scenes/gltf/spring-fox-step.toml";

#[test]
fn spring_model_step_shard_stride_preview_equal_full() {
    let full = out_dir("full");
    render(STEP, &full, &[]);
    let again = out_dir("again");
    render(STEP, &again, &[]);
    same_frames(&full, &again, "second full render");
    let shard = out_dir("shard");
    render(STEP, &shard, &["--frame-range", "9", "14"]);
    assert_eq!(saved(&shard), (9..=14).collect::<Vec<_>>());
    same_frames(&full, &shard, "--frame-range 9 14");
    let stride = out_dir("stride");
    render(STEP, &stride, &["--stride", "5"]);
    same_frames(&full, &stride, "--stride 5");
    let preview = out_dir("preview");
    render(STEP, &preview, &["--preview"]);
    same_frames(&full, &preview, "--preview");

    // The step response: frames 0-7 (before the hip turns) and the
    // settled frames equal the scene without the spring; in between the
    // tail lags.
    let off = out_dir("off");
    render("scenes/gltf/spring-fox-step-off.toml", &off, &[]);
    for n in 0..8 {
        assert_eq!(sha(&full, n), sha(&off, n), "frame {n}: the chain is not at rest before the step");
    }
    for n in 8..15 {
        assert_ne!(sha(&full, n), sha(&off, n), "frame {n}: no lag after the step");
    }
    for n in 36..48 {
        assert_eq!(sha(&full, n), sha(&off, n), "frame {n}: the chain has not settled");
    }
    for d in [full, again, shard, stride, preview, off] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn spring_model_extremes_settle() {
    for scene in ["scenes/gltf/spring-fox-step-extreme.toml", "scenes/gltf/spring-fox-step-heavy.toml"] {
        let full = out_dir("extreme");
        render(scene, &full, &["--stride", "4"]);
        // The motion dies out: the last frames are identical.
        let last: Vec<String> = (72..96).step_by(4).map(|n| sha(&full, n)).collect();
        assert!(last.windows(2).all(|w| w[0] == w[1]), "{scene}: still moving at the end");
        assert_ne!(sha(&full, 4), sha(&full, 8), "{scene}: no motion at the step");
        let shard = out_dir("extreme-shard");
        render(scene, &shard, &["--frame-range", "10", "12"]);
        let full1 = out_dir("extreme-full1");
        render(scene, &full1, &["--frames", "13"]);
        same_frames(&full1, &shard, scene);
        for d in [full, shard, full1] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

#[test]
fn spring_model_walk_with_probe_and_reflector_shard_equals_full() {
    // World-space chain on a model moving along a track, wind noise, a
    // marker attached to the tip, a planar reflector and a probe baked
    // at frame 12 (the bake run re-simulates frames 0..11).
    let scene = "scenes/gltf/spring-fox-walk.toml";
    let full = out_dir("walk-full");
    render(scene, &full, &["--frames", "24"]);
    let shard = out_dir("walk-shard");
    render(scene, &shard, &["--frames", "24", "--frame-range", "17", "19"]);
    same_frames(&full, &shard, "walk --frame-range 17 19");
    let rod_full = out_dir("rod-full");
    render("scenes/gltf/spring-rod-collider.toml", &rod_full, &["--frames", "24"]);
    let rod = out_dir("rod-stride");
    render("scenes/gltf/spring-rod-collider.toml", &rod, &["--frames", "24", "--stride", "7"]);
    same_frames(&rod_full, &rod, "rod --stride 7");
    for d in [full, shard, rod_full, rod] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// The preview contract with a spring (WP-G render plan): render the
/// scene in full (12 frames, small) and every sampled variant; each
/// sampled frame must equal the full render's. Motion blur makes the
/// plan render an unsaved frame N - 1 before each saved N, so the
/// spring sees ticks both consecutive (from the prelude) and jumping
/// (between plan entries), and must neither double-step nor skip.
fn assert_spring_sampled_equal_full(tag: &str, scene: &str) {
    let size = ["--width", "320", "--height", "180", "--frames", "12"];
    let full = out_dir(&format!("{tag}-full"));
    render(scene, &full, &size);
    let variants: [(&str, Vec<&str>, Vec<u32>); 4] = [
        ("stride5", vec!["--stride", "5"], vec![0, 5, 10]),
        ("preview", vec!["--preview"], vec![0, 4, 8]),
        ("shard", vec!["--frame-range", "7", "9"], vec![7, 8, 9]),
        ("shard-stride", vec!["--frame-range", "3", "11", "--stride", "4"], vec![3, 7, 11]),
    ];
    for (name, args, frames) in variants {
        let dir = out_dir(&format!("{tag}-{name}"));
        let mut all: Vec<&str> = size.to_vec();
        all.extend(args.iter().copied());
        render(scene, &dir, &all);
        assert_eq!(saved(&dir), frames, "{scene} {name}: saved frames");
        same_frames(&full, &dir, &format!("{scene} {name} {args:?}"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    // Not trivially equal: the tail moves across the sampled frames.
    assert_ne!(sha(&full, 4), sha(&full, 8), "{scene}: no motion");
    let _ = std::fs::remove_dir_all(&full);
}

#[test]
fn spring_model_with_motion_blur_and_grain_sampled_equal_full() {
    assert_spring_sampled_equal_full("blur-grain", "scenes/gltf/spring-fox-blur-grain.toml");
}

#[test]
fn spring_model_tip_carrying_entity_light_sampled_equal_full() {
    assert_spring_sampled_equal_full("tip-light", "scenes/gltf/spring-fox-tip-light.toml");
}
