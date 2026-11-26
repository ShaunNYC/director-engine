//! WP-A2: `[output] format = "png16" | "exr"` end to end, through the
//! release binary (`cargo test --release`): the files decode, carry the
//! right depth, EXR holds values above 1.0, a frame rendered twice is
//! byte-identical, a frame-range shard equals the full render, the pass
//! files follow the format, verify-manifest accepts the directories and
//! `director finish` refuses what it cannot encode faithfully.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

const PNG16: &str = "scenes/output-format-png16.toml";
const EXR: &str = "scenes/output-format-exr.toml";

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_director")
}

fn out_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("director-wpa2-{tag}-{}", std::process::id()));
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

fn file_sha(p: &Path) -> String {
    let bytes = std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    format!("{:x}", Sha256::digest(&bytes))
}

fn exr_channels(p: &Path) -> Vec<(String, Vec<f32>, &'static str)> {
    use exr::prelude::*;
    let img = read_first_flat_layer_from_file(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    img.layer_data
        .channel_data
        .list
        .into_iter()
        .map(|c| {
            let kind = match &c.sample_data {
                FlatSamples::F16(_) => "f16",
                FlatSamples::F32(_) => "f32",
                FlatSamples::U32(_) => "u32",
            };
            (c.name.to_string(), c.sample_data.values_as_f32().collect(), kind)
        })
        .collect()
}

fn verify_manifest(dir: &Path) {
    let o = Command::new(bin()).arg("verify-manifest").arg(dir).output().unwrap();
    assert_eq!(
        o.status.code(),
        Some(0),
        "verify-manifest {}: {}{}",
        dir.display(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
}

#[test]
fn png16_decodes_is_deterministic_and_matches_png8() {
    let a = out_dir("png16-a");
    let b = out_dir("png16-b");
    let p8 = out_dir("png16-as-png8");
    render(PNG16, &a, &["--frames", "1"]);
    render(PNG16, &b, &["--frames", "1"]);
    render(PNG16, &p8, &["--frames", "1", "--format", "png8"]);
    let f = "frame_000000.png";
    assert_eq!(file_sha(&a.join(f)), file_sha(&b.join(f)), "png16 rendered twice differs");
    let img = image::open(a.join(f)).unwrap();
    assert_eq!(img.color(), image::ColorType::Rgba16);
    let v16 = img.to_rgba16();
    let v8 = image::open(p8.join(f)).unwrap();
    assert_eq!(v8.color(), image::ColorType::Rgba8);
    let v8 = v8.to_rgba8();
    // The transfer relation: round(v16 / 257) is the png8 value up to
    // one code (half-float readback vs the GPU's own 8-bit sRGB store).
    let mut max = 0i32;
    for (x, y) in v16.as_raw().iter().zip(v8.as_raw()) {
        let q = ((*x as u32 + 128) / 257) as i32;
        max = max.max((q - *y as i32).abs());
    }
    assert!(max <= 1, "round(png16 / 257) differs from png8 by {max}");
    // More than 256 distinct levels in some channel: real 16-bit data.
    let mut levels: Vec<u16> = v16.as_raw().chunks(4).map(|p| p[1]).collect();
    levels.sort();
    levels.dedup();
    let mut levels8: Vec<u8> = v8.as_raw().chunks(4).map(|p| p[1]).collect();
    levels8.sort();
    levels8.dedup();
    assert!(levels.len() > levels8.len(), "{} 16-bit levels vs {} 8-bit", levels.len(), levels8.len());
    verify_manifest(&a);
    let m: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(a.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(m["render"]["output"]["format"], "png");
    assert_eq!(m["render"]["output"]["bit_depth"], 16);
    assert_eq!(m["render"]["output"]["transfer"], "srgb");
    // finish refuses a silent 8-bit default for 16-bit frames.
    let o = Command::new(bin()).args(["finish"]).arg(&a).arg(a.join("x.mp4")).output().unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("16-bit"), "{}", String::from_utf8_lossy(&o.stderr));
    for d in [a, b, p8] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn exr_is_linear_hdr_deterministic_and_shards_match() {
    let full = out_dir("exr-full");
    let again = out_dir("exr-again");
    let shard = out_dir("exr-shard");
    render(EXR, &full, &["--frames", "4"]);
    render(EXR, &again, &["--frames", "4"]);
    render(EXR, &shard, &["--frames", "4", "--frame-range", "2", "3"]);
    for n in 0..4 {
        let f = format!("frame_{n:06}.exr");
        assert_eq!(file_sha(&full.join(&f)), file_sha(&again.join(&f)), "{f} rendered twice differs");
        assert!(!full.join(format!("frame_{n:06}.png")).exists());
    }
    for n in 2..4 {
        let f = format!("frame_{n:06}.exr");
        assert_eq!(file_sha(&full.join(&f)), file_sha(&shard.join(&f)), "{f}: shard != full");
    }
    let ch = exr_channels(&full.join("frame_000000.exr"));
    let names: Vec<&str> = ch.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(names, ["A", "B", "G", "R"]);
    assert!(ch.iter().all(|c| c.2 == "f16"));
    let r = &ch[3].1;
    let max = r.iter().cloned().fold(0.0f32, f32::max);
    assert!(max > 1.0, "the sunlit white cube must exceed 1.0 in scene-linear EXR, max R = {max}");
    assert!(r.iter().all(|v| v.is_finite() && *v >= 0.0));
    // Any EXR reader decodes it (the image crate here).
    let via_image = image::open(full.join("frame_000000.exr")).unwrap();
    assert_eq!((via_image.width(), via_image.height()), (320, 180));
    verify_manifest(&full);
    let m: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(full.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(m["render"]["output"]["format"], "exr");
    assert_eq!(m["frames"][0]["file"], "frame_000000.exr");
    // finish refuses EXR frames.
    let o = Command::new(bin()).args(["finish"]).arg(&full).arg(full.join("x.mp4")).output().unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("EXR"), "{}", String::from_utf8_lossy(&o.stderr));
    for d in [full, again, shard] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn exr_passes_are_float_and_object_id_stays_exact() {
    let a = out_dir("exr-passes-a");
    let b = out_dir("exr-passes-b");
    let args = ["--frames", "1", "--passes", "depth,normal,object_id"];
    render(EXR, &a, &args);
    render(EXR, &b, &args);
    for f in ["frame_000000.depth.exr", "frame_000000.normal.exr", "frame_000000.object_id.png", "frame_000000.exr"] {
        assert_eq!(file_sha(&a.join(f)), file_sha(&b.join(f)), "{f} rendered twice differs");
    }
    let depth = exr_channels(&a.join("frame_000000.depth.exr"));
    assert_eq!(depth.len(), 1);
    assert_eq!((depth[0].0.as_str(), depth[0].2), ("Z", "f32"));
    let z = &depth[0].1;
    let finite: Vec<f32> = z.iter().cloned().filter(|v| v.is_finite()).collect();
    assert!(!finite.is_empty() && finite.len() < z.len(), "geometry and background both present");
    assert!(finite.iter().all(|&v| v > 0.5 && v < 50.0), "depth in metres");
    assert!(z.iter().filter(|v| !v.is_finite()).all(|v| *v == f32::INFINITY));
    let normal = exr_channels(&a.join("frame_000000.normal.exr"));
    let names: Vec<&str> = normal.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(names, ["B", "G", "R"]);
    let (bb, gg, rr) = (&normal[0].1, &normal[1].1, &normal[2].1);
    let mut unit = 0;
    for i in 0..rr.len() {
        let l = (rr[i] * rr[i] + gg[i] * gg[i] + bb[i] * bb[i]).sqrt();
        if l > 0.0 {
            assert!((l - 1.0).abs() < 1e-5, "normal length {l}");
            unit += 1;
        }
        // Geometry in the normal pass is exactly the finite depth.
        assert_eq!(l > 0.0, z[i].is_finite(), "pixel {i}");
    }
    assert!(unit > 0);
    let id = image::open(a.join("frame_000000.object_id.png")).unwrap();
    assert_eq!(id.color(), image::ColorType::Rgb8);
    verify_manifest(&a);
    // depth_range normalizes the PNG depth only: contradictory with exr.
    let o = Command::new(bin())
        .args(["render", EXR, "--frames", "1", "--passes", "depth", "--depth-range", "0.1", "10", "--out"])
        .arg(out_dir("exr-depth-range"))
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("depth-range"));
    for d in [a, b] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn png16_normal_pass_is_16_bit() {
    let a = out_dir("png16-passes");
    render(PNG16, &a, &["--frames", "1", "--passes", "depth,normal"]);
    let n = image::open(a.join("frame_000000.normal.png")).unwrap();
    assert_eq!(n.color(), image::ColorType::Rgb16);
    let d = image::open(a.join("frame_000000.depth.png")).unwrap();
    assert_eq!(d.color(), image::ColorType::L16);
    verify_manifest(&a);
    let _ = std::fs::remove_dir_all(a);
}

#[test]
fn format_flag_errors() {
    let o = Command::new(bin())
        .args(["render", PNG16, "--frames", "1", "--format", "tiff", "--out"])
        .arg(out_dir("bad-format"))
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("png8, png16, exr"));
    // exr with a post-tonemap pass is refused before rendering.
    let o = Command::new(bin())
        .args(["render", "scenes/aa-fxaa.toml", "--frames", "1", "--format", "exr", "--out"])
        .arg(out_dir("exr-fxaa"))
        .output()
        .unwrap();
    if Path::new("scenes/aa-fxaa.toml").is_file() {
        assert!(!o.status.success());
        assert!(String::from_utf8_lossy(&o.stderr).contains("after tonemapping"));
    }
}
