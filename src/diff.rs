//! Item 5: `director diff <dir-a> <dir-b>` — compare two render
//! directories frame by frame.
//!
//! For every `frame_*.png` in A, the same-named frame in B is decoded
//! (the `image` crate, already a dependency — no new crates) and two
//! metrics are computed over the raw RGBA pixels:
//!
//! * **mean abs diff** — mean absolute per-channel difference, 0–255.
//!   0.0 means the frames are pixel-identical.
//! * **% differing pixels** — share of pixels where any channel differs.
//!
//! Loop 11 (Team T) adds a third, perceptual metric, and a verdict
//! command on top of it:
//!
//! * **SSIM** — structural similarity on luminance (Rec. 709), mean
//!   over non-overlapping 8×8 windows, C1 = (0.01·255)²,
//!   C2 = (0.03·255)² (the Wang et al. constants). 1.0 means
//!   identical; the cross-host / web story needs "looks the same",
//!   not "is the same", so SSIM is the deciding metric and mean abs
//!   diff is the guardrail.
//! * **`director verify <dir-a> <dir-b>`** — PASS iff every compared
//!   frame has SSIM >= `--ssim-min` (default 0.99) AND mean abs diff
//!   <= `--mean-abs-max` (default 1.0), with no missing/mismatched
//!   frames. Exit 0 on PASS, 1 on FAIL. `director diff --perceptual`
//!   prints the same SSIM column and verdict line but keeps diff's
//!   exit contract (a diff is a report, not a test).
//!
//! Threshold justification (measured, see docs/mechanisms.md
//! §trust.perceptual-verify): identical renders score SSIM 1.0 /
//! mean_abs 0.0; ±1 LSB noise on 10% of pixels scores SSIM 0.998384 /
//! mean_abs 0.0748 (PASS — the size of lavapipe cross-host rounding);
//! ±2 LSB on every pixel scores SSIM 0.939074 / mean_abs 1.5000
//! (FAIL on both metrics); PBR vs toon of the same scene scores
//! SSIM 0.243387 / mean_abs 155.0295 (FAIL by a wide margin).
//! 0.99 / 1.0 sits between the two with roughly an order of magnitude
//! of margin on each side.
//!
//! Output is a per-frame table on stdout plus a contact sheet PNG
//! (320×180 thumbnails, A on the left / B on the right, two pairs per
//! row, row-major in frame order) written to `--out`
//! (default `<dir_b>/diff-contact-sheet.png`, next to the B frames;
//! never the working directory).
//!
//! Exit code: 0 iff every frame in A has a same-named, same-size match
//! in B; 1 if any frame is missing, size-mismatched, or a directory
//! holds no frames. (Differing pixels alone do NOT fail the run — a
//! diff is a report, not a test; use the table to decide.)

use image::{imageops, RgbaImage};
use std::path::{Path, PathBuf};

/// Default perceptual thresholds for `director verify` (see docs).
pub const DEFAULT_SSIM_MIN: f64 = 0.99;
/// Default mean-abs-diff ceiling for `director verify` (0–255 scale).
pub const DEFAULT_MEAN_ABS_MAX: f64 = 1.0;

/// Thumbnail size for one frame inside the contact sheet.
const THUMB_W: u32 = 320;
const THUMB_H: u32 = 180;
/// Frame pairs per contact-sheet row.
const PAIRS_PER_ROW: u32 = 2;

/// One compared frame pair.
struct FrameDiff {
    mean_abs: f64,
    pct_diff: f64,
    /// Mean SSIM over 8×8 luminance windows (1.0 = identical).
    ssim: f64,
}

/// Luminance (Rec. 709) of one RGBA pixel, 0–255.
pub fn luminance(px: &[u8]) -> f64 {
    0.2126 * px[0] as f64 + 0.7152 * px[1] as f64 + 0.0722 * px[2] as f64
}

/// SSIM of one window of luminance samples (Wang et al.).
/// `a` / `b` are equal-length luminance slices.
fn ssim_window(a: &[f64], b: &[f64]) -> f64 {
    const C1: f64 = 6.5025; // (0.01 * 255)^2
    const C2: f64 = 58.5225; // (0.03 * 255)^2
    let n = a.len() as f64;
    let mean_a = a.iter().sum::<f64>() / n;
    let mean_b = b.iter().sum::<f64>() / n;
    let (mut var_a, mut var_b, mut cov) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b.iter()) {
        let da = x - mean_a;
        let db = y - mean_b;
        var_a += da * da;
        var_b += db * db;
        cov += da * db;
    }
    var_a /= n;
    var_b /= n;
    cov /= n;
    let num = (2.0 * mean_a * mean_b + C1) * (2.0 * cov + C2);
    let den = (mean_a * mean_a + mean_b * mean_b + C1) * (var_a + var_b + C2);
    if den == 0.0 {
        1.0
    } else {
        num / den
    }
}

/// Mean SSIM over non-overlapping 8×8 windows of the two frames'
/// luminance. Windows that would run off the edge are skipped; if an
/// image is smaller than one full window, the whole image is one
/// window. 1.0 = identical.
fn ssim(a: &RgbaImage, b: &RgbaImage) -> f64 {
    let (w, h) = a.dimensions();
    let w = w as usize;
    let h = h as usize;
    let raw_a = a.as_raw();
    let raw_b = b.as_raw();
    let mut sum = 0.0;
    let mut count = 0usize;
    let mut win_a = Vec::with_capacity(64);
    let mut win_b = Vec::with_capacity(64);
    let mut y = 0usize;
    while y + 8 <= h {
        let mut x = 0usize;
        while x + 8 <= w {
            win_a.clear();
            win_b.clear();
            for dy in 0..8 {
                for dx in 0..8 {
                    let off = ((y + dy) * w + (x + dx)) * 4;
                    win_a.push(luminance(&raw_a[off..off + 4]));
                    win_b.push(luminance(&raw_b[off..off + 4]));
                }
            }
            sum += ssim_window(&win_a, &win_b);
            count += 1;
            x += 8;
        }
        y += 8;
    }
    if count == 0 {
        // Tiny image: one window over the whole frame.
        let lum_a: Vec<f64> = raw_a
            .chunks_exact(4)
            .map(|px| luminance(px))
            .collect();
        let lum_b: Vec<f64> = raw_b
            .chunks_exact(4)
            .map(|px| luminance(px))
            .collect();
        return ssim_window(&lum_a, &lum_b);
    }
    sum / count as f64
}

fn frame_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let read = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: cannot read directory: {e}", dir.display()))?;
    let mut files = Vec::new();
    for entry in read {
        let entry = entry.map_err(|e| format!("{}: cannot list directory: {e}", dir.display()))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        // Colour frames only: `frame_NNNNNN.png`. Feedback pass images
        // (`frame_NNNNNN.depth.png`, ...) carry a second dot and are
        // not frames.
        if path.is_file()
            && name.starts_with("frame_")
            && name.ends_with(".png")
            && name.matches('.').count() == 1
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn compare_pair(a: &Path, b: &Path) -> Result<FrameDiff, String> {
    let img_a = image::open(a)
        .map_err(|e| format!("{}: cannot decode PNG: {e}", a.display()))?
        .to_rgba8();
    let img_b = image::open(b)
        .map_err(|e| format!("{}: cannot decode PNG: {e}", b.display()))?
        .to_rgba8();
    let (w, h) = img_a.dimensions();
    if img_b.dimensions() != (w, h) {
        return Err(format!(
            "{} vs {}: size mismatch ({}x{} vs {}x{})",
            a.display(),
            b.display(),
            w,
            h,
            img_b.width(),
            img_b.height()
        ));
    }
    let raw_a = img_a.as_raw();
    let raw_b = img_b.as_raw();
    let mut abs_sum: u64 = 0;
    let mut diff_pixels: u64 = 0;
    for (px_a, px_b) in raw_a.chunks_exact(4).zip(raw_b.chunks_exact(4)) {
        let mut px_diff = false;
        for c in 0..4 {
            let d = px_a[c].abs_diff(px_b[c]);
            abs_sum += d as u64;
            if d != 0 {
                px_diff = true;
            }
        }
        if px_diff {
            diff_pixels += 1;
        }
    }
    let n_pixels = (w as u64) * (h as u64);
    let mean_abs = abs_sum as f64 / (n_pixels as f64 * 4.0);
    let pct_diff = diff_pixels as f64 / n_pixels as f64 * 100.0;
    let ssim = ssim(&img_a, &img_b);
    Ok(FrameDiff {
        mean_abs,
        pct_diff,
        ssim,
    })
}

/// Lay equal-size tiles out row-major, `cols` per row (tile size = the
/// first tile's; empty cells stay transparent black). Shared by the
/// `diff` contact sheet and `director sheet` / MCP `get_frames`.
pub fn tile_sheet(tiles: &[RgbaImage], cols: u32) -> RgbaImage {
    let Some(first) = tiles.first() else {
        return RgbaImage::new(0, 0);
    };
    let (tw, th) = first.dimensions();
    let cols = cols.max(1);
    let rows_n = (tiles.len() as u32).div_ceil(cols);
    let mut sheet = RgbaImage::new(cols * tw, rows_n * th);
    for (i, t) in tiles.iter().enumerate() {
        let col = (i as u32) % cols;
        let row = (i as u32) / cols;
        imageops::overlay(&mut sheet, t, (col * tw) as i64, (row * th) as i64);
    }
    sheet
}

fn thumbnail(img: &RgbaImage) -> RgbaImage {
    imageops::resize(img, THUMB_W, THUMB_H, imageops::FilterType::Triangle)
}

/// Where `director diff` writes its contact sheet without `--out`:
/// `<dir_b>/diff-contact-sheet.png`.
pub fn default_sheet_path(dir_b: &Path) -> PathBuf {
    dir_b.join("diff-contact-sheet.png")
}

/// Compare two render directories; print the per-frame table and write
/// the contact sheet. Returns the process exit code (0 = all frames
/// matched 1:1; 1 = missing/mismatched/empty). With `perceptual`, the
/// table gains an SSIM column and a `verify:` verdict line (same
/// thresholds as `run_verify`), but the exit contract is unchanged —
/// a diff is a report, not a test.
pub fn run_diff(dir_a: &Path, dir_b: &Path, out: Option<PathBuf>, perceptual: bool) -> i32 {
    // WP-G: the default lands next to the frames it describes (inside
    // B, the newer render), never in whatever directory the command was
    // started from. `frame_files` only reads `frame_*.png`, so the sheet
    // never becomes a frame of a later diff.
    let out_path = out.unwrap_or_else(|| default_sheet_path(dir_b));

    let files_a = match frame_files(dir_a) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    if files_a.is_empty() {
        eprintln!(
            "error: {}: no frame_*.png files found (expected a render directory)",
            dir_a.display()
        );
        return 1;
    }
    if !dir_b.is_dir() {
        eprintln!("error: {}: not a directory", dir_b.display());
        return 1;
    }

    if perceptual {
        println!("frame  mean_abs_diff  pct_diff  ssim");
    } else {
        println!("frame  mean_abs_diff  pct_diff");
    }
    let mut rows: Vec<FrameDiff> = Vec::new();
    let mut failures = 0usize;
    // Decoded thumbnails for the contact sheet, in frame order; a pair
    // is kept only when both sides decoded at the same size.
    let mut sheet_pairs: Vec<(RgbaImage, RgbaImage)> = Vec::new();
    for path_a in &files_a {
        let name = path_a
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path_b = dir_b.join(&name);
        if !path_b.is_file() {
            println!("{name}  MISSING in {}", dir_b.display());
            failures += 1;
            continue;
        }
        match compare_pair(path_a, &path_b) {
            Ok(row) => {
                if perceptual {
                    println!(
                        "{name}  {:.4}  {:.2}%  {:.6}",
                        row.mean_abs, row.pct_diff, row.ssim
                    );
                } else {
                    println!("{name}  {:.4}  {:.2}%", row.mean_abs, row.pct_diff);
                }
                // Thumbnails for the sheet (decode again — cheap at
                // 640×360, and it keeps `compare_pair` pure metrics).
                if let (Ok(ia), Ok(ib)) = (image::open(path_a), image::open(&path_b)) {
                    sheet_pairs.push((thumbnail(&ia.to_rgba8()), thumbnail(&ib.to_rgba8())));
                }
                rows.push(row);
            }
            Err(e) => {
                println!("{name}  ERROR: {e}");
                failures += 1;
            }
        }
    }

    let compared = rows.len();
    let max_mean = rows.iter().map(|r| r.mean_abs).fold(0.0f64, f64::max);
    let mean_of_means = if compared > 0 {
        rows.iter().map(|r| r.mean_abs).sum::<f64>() / compared as f64
    } else {
        0.0
    };
    let min_ssim = rows.iter().map(|r| r.ssim).fold(1.0f64, f64::min);
    let identical = rows.iter().filter(|r| r.mean_abs == 0.0).count();
    println!(
        "diff summary: {compared} frames compared ({identical} identical), \
         max mean_abs_diff {max_mean:.4}, mean mean_abs_diff {mean_of_means:.4}, \
         {failures} missing/mismatched"
    );
    if perceptual {
        let pass = failures == 0
            && compared > 0
            && min_ssim >= DEFAULT_SSIM_MIN
            && max_mean <= DEFAULT_MEAN_ABS_MAX;
        println!(
            "verify: {} (min SSIM {min_ssim:.6} >= {DEFAULT_SSIM_MIN}, \
             max mean_abs_diff {max_mean:.4} <= {DEFAULT_MEAN_ABS_MAX})",
            if pass { "PASS" } else { "FAIL" }
        );
    }

    // Contact sheet: A left, B right, 2 pairs per row, row-major.
    if !sheet_pairs.is_empty() {
        let tiles: Vec<RgbaImage> = sheet_pairs
            .iter()
            .map(|(ta, tb)| tile_sheet(&[ta.clone(), tb.clone()], 2))
            .collect();
        let sheet = tile_sheet(&tiles, PAIRS_PER_ROW);
        match sheet.save(&out_path) {
            Ok(()) => println!(
                "contact sheet: {} ({} pairs, left={} right={})",
                out_path.display(),
                sheet_pairs.len(),
                dir_a.display(),
                dir_b.display()
            ),
            Err(e) => {
                eprintln!("error: cannot write {}: {e}", out_path.display());
                return 1;
            }
        }
    } else {
        println!("contact sheet: none written (no comparable pairs)");
    }

    if failures > 0 {
        1
    } else {
        0
    }
}

/// `director verify <dir-a> <dir-b>` — the perceptual verdict: PASS
/// iff every frame in A has a same-named, same-size match in B AND
/// every compared frame has SSIM >= `ssim_min` AND mean abs diff <=
/// `mean_abs_max`. No contact sheet is written (a verify is a test,
/// not a report — use `diff --perceptual` for the sheet). Exit 0 on
/// PASS, 1 on FAIL (including missing/mismatched/empty, which are
/// structural failures, not perceptual ones).
pub fn run_verify(dir_a: &Path, dir_b: &Path, ssim_min: f64, mean_abs_max: f64) -> i32 {
    let files_a = match frame_files(dir_a) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    if files_a.is_empty() {
        eprintln!(
            "error: {}: no frame_*.png files found (expected a render directory)",
            dir_a.display()
        );
        return 1;
    }
    if !dir_b.is_dir() {
        eprintln!("error: {}: not a directory", dir_b.display());
        return 1;
    }
    println!("frame  mean_abs_diff  pct_diff  ssim");
    let mut compared = 0usize;
    let mut failures = 0usize;
    let mut max_mean = 0.0f64;
    let mut min_ssim = 1.0f64;
    for path_a in &files_a {
        let name = path_a
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path_b = dir_b.join(&name);
        if !path_b.is_file() {
            println!("{name}  MISSING in {}", dir_b.display());
            failures += 1;
            continue;
        }
        match compare_pair(path_a, &path_b) {
            Ok(row) => {
                println!(
                    "{name}  {:.4}  {:.2}%  {:.6}",
                    row.mean_abs, row.pct_diff, row.ssim
                );
                compared += 1;
                max_mean = max_mean.max(row.mean_abs);
                min_ssim = min_ssim.min(row.ssim);
            }
            Err(e) => {
                println!("{name}  ERROR: {e}");
                failures += 1;
            }
        }
    }
    let pass = failures == 0
        && compared > 0
        && min_ssim >= ssim_min
        && max_mean <= mean_abs_max;
    println!(
        "verify: {} ({} frames compared, min SSIM {min_ssim:.6} >= {ssim_min}, \
         max mean_abs_diff {max_mean:.4} <= {mean_abs_max}, {failures} missing/mismatched)",
        if pass { "PASS" } else { "FAIL" },
        compared
    );
    if pass {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod wpg_tests {
    #[test]
    fn default_sheet_goes_into_dir_b_not_the_working_directory() {
        let p = super::default_sheet_path(std::path::Path::new("renders/b"));
        assert_eq!(p, std::path::Path::new("renders/b/diff-contact-sheet.png"));
    }
}
