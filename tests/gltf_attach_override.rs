//! WP-K K3 gate: a glTF model attached to another model's joint keeps
//! its own materials. `scenes/gltf/gltf-attach-override.toml` gives the
//! fox a green `base_color` override and attaches the red `Box.glb` to
//! the fox's right hand. Before WP-K the override walk descended into
//! the attached model and turned the box green (no red pixel left, the
//! log said "2 model mesh(es)"). Runs the release binary
//! (`cargo test --release`).

use std::process::Command;

#[test]
fn attached_model_keeps_its_own_materials() {
    let scene = "scenes/gltf/gltf-attach-override.toml";
    let out = std::env::temp_dir().join(format!("director-wpk-attach-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let o = Command::new(env!("CARGO_BIN_EXE_director"))
        .args(["render", scene, "--out"])
        .arg(&out)
        .output()
        .expect("run director");
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "render {scene} failed: {stderr}");
    assert!(
        stderr.contains("gltf material overrides: 1 model mesh(es)"),
        "the fox's override must reach only the fox's one mesh: {stderr}"
    );
    let img = image::open(out.join("frame_000000.png")).expect("frame 0").to_rgb8();
    let red = img
        .pixels()
        .filter(|p| p[0] as i32 > p[1] as i32 + 80 && p[0] as i32 > p[2] as i32 + 80)
        .count();
    let _ = std::fs::remove_dir_all(&out);
    // The box is the only red object in the scene (WP-K: 256 pixels).
    assert!(red > 100, "the attached box lost its red material: {red} red pixels");
}
