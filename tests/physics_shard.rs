//! WP-I2: a `--frame-range` shard of a physics scene equals the same
//! frames of the full render. The solver state at frame S depends on
//! the steps 0..S, so the shard steps the solver from frame 0 (rendering
//! and dropping the frames before S) instead of jumping the tick to S
//! (which rendered the spawn pose at S). Runs the release binary
//! (`cargo test --release`).

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

const SCENE: &str = "scenes/phys-drop.toml";

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_director")
}

fn out_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("director-wpi2-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn render(out: &Path, extra: &[&str]) -> String {
    let o = Command::new(bin())
        .args(["render", SCENE, "--out"])
        .arg(out)
        .args(extra)
        .output()
        .expect("run director");
    assert!(o.status.success(), "render {extra:?} failed: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn frame_sha(dir: &Path, n: u32) -> String {
    let p = dir.join(format!("frame_{n:06}.png"));
    let bytes = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    format!("{:x}", Sha256::digest(&bytes))
}

fn trace_lines(p: &Path, from_tick: u32) -> Vec<String> {
    std::fs::read_to_string(p)
        .unwrap_or_else(|e| panic!("{}: {e}", p.display()))
        .lines()
        .filter(|l| {
            l.strip_prefix("tick ")
                .and_then(|r| r.split(' ').next())
                .and_then(|t| t.parse::<u32>().ok())
                .is_some_and(|t| t >= from_tick)
        })
        .map(str::to_string)
        .collect()
}

#[test]
fn physics_shard_equals_full_render() {
    let full = out_dir("full");
    let shard = out_dir("shard");
    let full_trace = full.with_extension("trace");
    let shard_trace = shard.with_extension("trace");
    render(&full, &["--frames", "6", "--trace", full_trace.to_str().unwrap()]);
    render(&shard, &["--frames", "6", "--frame-range", "3", "5", "--trace", shard_trace.to_str().unwrap()]);
    // The shard writes exactly its own frames.
    for n in 0..3 {
        assert!(!shard.join(format!("frame_{n:06}.png")).exists(), "shard wrote frame {n}");
    }
    for n in 3..=5 {
        assert_eq!(frame_sha(&full, n), frame_sha(&shard, n), "frame {n}: shard != full render");
    }
    // The bodies moved (otherwise the comparison proves nothing).
    assert_ne!(frame_sha(&full, 0), frame_sha(&full, 5), "phys-drop does not move by frame 5");
    // The state trace of the shard is the full trace's ticks 3..5.
    let want = trace_lines(&full_trace, 3);
    let got = trace_lines(&shard_trace, 0);
    assert!(!want.is_empty());
    assert_eq!(got, want, "shard trace != full trace from tick 3");
}

#[test]
fn physics_shard_with_stride_equals_full_render() {
    let full = out_dir("full-s2");
    let shard = out_dir("shard-s2");
    render(&full, &["--frames", "9", "--stride", "2"]);
    render(&shard, &["--frames", "9", "--stride", "2", "--frame-range", "4", "8"]);
    assert!(!shard.join("frame_000002.png").exists(), "shard wrote frame 2");
    for n in [4, 6, 8] {
        assert_eq!(frame_sha(&full, n), frame_sha(&shard, n), "frame {n}: stride-2 shard != full render");
    }
}

/// WP-G: the render plan renders every frame from 0 on a strided or
/// sharded physics render, so a shard whose start is not a multiple of
/// the stride is no longer refused: it saves the full stride-1 render's
/// frames (WP-I2 refused it because a stride-N render stepped dt =
/// N/60 and no full render reached that frame).
#[test]
fn physics_shard_off_stride_equals_full_render() {
    let full = out_dir("full-s1");
    let shard = out_dir("off-stride");
    render(&full, &["--frames", "9"]);
    render(&shard, &["--frames", "9", "--stride", "2", "--frame-range", "3", "7"]);
    for n in [0, 1, 2, 4, 6] {
        assert!(!shard.join(format!("frame_{n:06}.png")).exists(), "shard wrote frame {n}");
    }
    for n in [3, 5, 7] {
        assert_eq!(frame_sha(&full, n), frame_sha(&shard, n), "frame {n}: off-stride shard != full render");
    }
}
