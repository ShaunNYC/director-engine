//! WP-K K1 gate: repeat renders of the same scene give the same bytes.
//! `scenes/determinism-instance-ties.toml` draws 256 coplanar tiles in
//! one multi-draw batch set, where the draw order decides each
//! equal-depth pixel. Without `[output] stable_instance_order` the GPU
//! instance path orders them with atomic adds and lavapipe's threads
//! make most repeat runs differ (WP-K: 12 of 20 runs differed from the
//! majority, 10 distinct hashes); with the key every run must agree.
//! Runs the release binary (`cargo test --release`).

use std::path::PathBuf;
use std::process::Command;

fn render_hash(scene: &str, tag: &str, run: u32) -> String {
    let out: PathBuf =
        std::env::temp_dir().join(format!("director-wpk-{tag}-{}-{run}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let o = Command::new(env!("CARGO_BIN_EXE_director"))
        .args(["render", scene, "--hash", "--out"])
        .arg(&out)
        .output()
        .expect("run director");
    let _ = std::fs::remove_dir_all(&out);
    assert!(o.status.success(), "render {scene} failed: {}", String::from_utf8_lossy(&o.stderr));
    let stdout = String::from_utf8_lossy(&o.stdout).into_owned();
    let hashes: Vec<&str> = stdout
        .split_whitespace()
        .filter(|w| w.len() == 64 && w.bytes().all(|b| b.is_ascii_hexdigit()))
        .collect();
    assert!(!hashes.is_empty(), "no frame hash in the output of {scene}: {stdout}");
    hashes.join(" ")
}

#[test]
fn stable_instance_order_repeat_renders_are_identical() {
    let scene = "scenes/determinism-instance-ties.toml";
    let first = render_hash(scene, "ties", 0);
    for run in 1..8 {
        assert_eq!(
            render_hash(scene, "ties", run),
            first,
            "{scene}: run {run} differs from run 0 with [output] stable_instance_order = true"
        );
    }
}
