//! Feedback for the author of a render: "look at it" (frames returned as
//! images, contact sheets) and "measure it" (probes). Native only (CLI +
//! MCP); the pass / probe machinery inside the render App lives in
//! `passes.rs` / `probe.rs`.
//!
//! Frame selection (shared by `render_scene return_frames`,
//! `get_frames`, `probe_scene`, `director sheet` and `director probe`):
//! a list of frame numbers, or a comma-separated spec whose items are
//! * `N` — that frame (must be available),
//! * `A-B` — every available frame in A..=B (at least one),
//! * `first`, `last`, `all`,
//! * `every:N` — every Nth AVAILABLE frame, starting with the first
//!   (indices 0, N, 2N, ... of the available list).
//! The result is sorted and de-duplicated; an empty result, an unknown
//! item or a frame that is not available is a hard error naming the
//! available frames.

use image::{imageops, RgbImage, RgbaImage};
use schemars::JsonSchema;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::headless::{RenderConfig, RenderExtras, SceneKind};
use crate::passes::{Legend, PassKind};
use crate::scene_file::ParsedScene;

/// Default long-edge limit for returned images (pixels).
pub const DEFAULT_MAX_EDGE: u32 = 512;
/// Hard cap on `max_edge`.
pub const MAX_EDGE_CAP: u32 = 2048;
/// Smallest accepted `max_edge`.
pub const MIN_EDGE: u32 = 16;
/// Most images one call returns.
pub const MAX_RETURN_FRAMES: usize = 16;
/// Most tiles one contact sheet holds.
pub const MAX_SHEET_TILES: usize = 100;
/// Most frames one probe call measures.
pub const MAX_PROBE_FRAMES: usize = 64;
/// Default luminance histogram bin count.
pub const DEFAULT_HISTOGRAM_BINS: u32 = 32;

// ---------------------------------------------------------------------------
// Frame selection
// ---------------------------------------------------------------------------

/// A frame selection: explicit numbers, or a spec string (module docs).
#[derive(Debug, Clone, Deserialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum FrameSelection {
    List(Vec<u32>),
    Spec(String),
}

fn describe_available(available: &[u32]) -> String {
    if available.is_empty() {
        return "none".to_string();
    }
    let contiguous = available.windows(2).all(|w| w[1] == w[0] + 1);
    if contiguous && available.len() > 2 {
        format!("{}-{} ({} frames)", available[0], available[available.len() - 1], available.len())
    } else if available.len() <= 12 {
        available.iter().map(|f| f.to_string()).collect::<Vec<_>>().join(", ")
    } else {
        format!(
            "{}, ... {} ({} frames)",
            available[..6].iter().map(|f| f.to_string()).collect::<Vec<_>>().join(", "),
            available[available.len() - 1],
            available.len()
        )
    }
}

impl FrameSelection {
    /// Resolve against the available frames (sorted, unique).
    pub fn select(&self, available: &[u32]) -> Result<Vec<u32>, String> {
        if available.is_empty() {
            return Err("frame selection: no frames are available".to_string());
        }
        let avail_set: BTreeSet<u32> = available.iter().copied().collect();
        let missing = |f: u32| {
            format!(
                "frame selection: frame {f} is not available; available frames: {}",
                describe_available(available)
            )
        };
        let mut out = BTreeSet::new();
        match self {
            FrameSelection::List(list) => {
                if list.is_empty() {
                    return Err("frame selection: the list is empty".to_string());
                }
                for f in list {
                    if !avail_set.contains(f) {
                        return Err(missing(*f));
                    }
                    out.insert(*f);
                }
            }
            FrameSelection::Spec(spec) => {
                let items: Vec<&str> = spec.split(',').map(|s| s.trim()).collect();
                for item in items {
                    if item.is_empty() {
                        return Err(format!(
                            "frame selection {spec:?}: empty item; give e.g. \"0,12\", \"first,last\", \"every:4\" or \"0-23\""
                        ));
                    }
                    match item {
                        "first" => {
                            out.insert(available[0]);
                        }
                        "last" => {
                            out.insert(available[available.len() - 1]);
                        }
                        "all" => out.extend(available.iter().copied()),
                        _ => {
                            if let Some(n) = item.strip_prefix("every:") {
                                let n: usize = n.parse().ok().filter(|n| *n >= 1).ok_or_else(|| {
                                    format!("frame selection item {item:?}: every:N needs an integer N >= 1")
                                })?;
                                out.extend(available.iter().step_by(n).copied());
                            } else if let Some((a, b)) = item.split_once('-') {
                                let (Ok(a), Ok(b)) = (a.trim().parse::<u32>(), b.trim().parse::<u32>())
                                else {
                                    return Err(format!(
                                        "frame selection item {item:?}: a range is A-B with integers A <= B"
                                    ));
                                };
                                if a > b {
                                    return Err(format!(
                                        "frame selection item {item:?}: range start {a} is after its end {b}"
                                    ));
                                }
                                let hit: Vec<u32> = avail_set.range(a..=b).copied().collect();
                                if hit.is_empty() {
                                    return Err(format!(
                                        "frame selection item {item:?}: no available frame in {a}-{b}; available frames: {}",
                                        describe_available(available)
                                    ));
                                }
                                out.extend(hit);
                            } else if let Ok(f) = item.parse::<u32>() {
                                if !avail_set.contains(&f) {
                                    return Err(missing(f));
                                }
                                out.insert(f);
                            } else {
                                return Err(format!(
                                    "frame selection item {item:?} is not understood; items are N, A-B, first, last, all, every:N (comma-separated)"
                                ));
                            }
                        }
                    }
                }
            }
        }
        Ok(out.into_iter().collect())
    }
}

/// Validate a requested `max_edge` (None = default).
pub fn validate_max_edge(max_edge: Option<u32>) -> Result<u32, String> {
    let m = max_edge.unwrap_or(DEFAULT_MAX_EDGE);
    if !(MIN_EDGE..=MAX_EDGE_CAP).contains(&m) {
        return Err(format!(
            "max_edge must be in {MIN_EDGE}..={MAX_EDGE_CAP} pixels, got {m}"
        ));
    }
    Ok(m)
}

/// Check a selection against a count cap.
pub fn check_count(frames: &[u32], cap: usize, what: &str) -> Result<(), String> {
    if frames.len() > cap {
        return Err(format!(
            "{what}: {} frames selected, at most {cap} per call; narrow the selection (e.g. \"every:N\" or a range)",
            frames.len()
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Frames on disk
// ---------------------------------------------------------------------------

/// Which image of a frame: the colour frame or one pass.
pub fn parse_image_kind(name: Option<&str>) -> Result<Option<PassKind>, String> {
    match name {
        None | Some("color") | Some("colour") => Ok(None),
        Some(other) => PassKind::from_name(other).map(Some).map_err(|e| {
            format!("{e} (or \"color\" for the colour frame)")
        }),
    }
}

/// The file of a frame's colour image or pass image: the PNG when it
/// exists, else the EXR (png16 / exr renders), else the PNG path.
pub fn frame_path(dir: &Path, frame: u32, pass: Option<PassKind>) -> PathBuf {
    match pass {
        None => crate::frame_format::find_colour_frame(dir, frame),
        Some(p) => {
            let png = dir.join(p.file_name(frame));
            let exr = dir.join(p.file_for(frame, crate::frame_format::FrameFormat::Exr));
            if !png.is_file() && exr.is_file() {
                exr
            } else {
                png
            }
        }
    }
}

/// Frame numbers present in `dir` for the colour frames or one pass.
pub fn available_frames(dir: &Path, pass: Option<PassKind>) -> Result<Vec<u32>, String> {
    let read = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: cannot read directory: {e}", dir.display()))?;
    let suffixes = match pass {
        None => [".png".to_string(), ".exr".to_string()],
        Some(p) => [format!(".{}.png", p.name()), format!(".{}.exr", p.name())],
    };
    let mut out = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix("frame_") else { continue };
        let Some(num) = suffixes.iter().find_map(|s| rest.strip_suffix(s.as_str())) else { continue };
        if num.len() == 6 && num.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(n) = num.parse() {
                out.push(n);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Load a frame for viewing as RGBA8. Colour, normal and object-id
/// images are returned as stored. A 16-bit depth image is shown with
/// near = white: the nearest and farthest non-background depth of that
/// image map to 255 and 32, background (65535) to 0 (display only; the
/// file keeps its linear mapping).
///
/// WP-A2: a png16 / exr colour frame is shown through
/// `frame_format::load_colour_rgba8` (png16 `round(v / 257)`; EXR
/// clamped to [0, 1] and sRGB-encoded, a preview). An EXR depth pass
/// (f32 metres, background +inf) is shown like the PNG one (near =
/// white); an EXR normal pass as `0.5 + 0.5 * n` in 8 bits.
pub fn load_display_image(path: &Path, pass: Option<PassKind>) -> Result<RgbaImage, String> {
    if pass.is_none() {
        return crate::frame_format::load_colour_rgba8(path);
    }
    if crate::frame_format::is_exr(path) {
        let img = crate::frame_format::read_exr(path)?;
        let mut out = RgbaImage::new(img.width, img.height);
        if pass == Some(PassKind::Depth) {
            let z = img.channel_f32("Z")?;
            let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
            for &v in z.iter().filter(|v| v.is_finite()) {
                lo = lo.min(v);
                hi = hi.max(v);
            }
            for (v, o) in z.iter().zip(out.pixels_mut()) {
                let g = if !v.is_finite() {
                    0u8
                } else if hi <= lo {
                    255
                } else {
                    (255.0 - (v - lo) / (hi - lo) * 223.0).round() as u8
                };
                *o = image::Rgba([g, g, g, 255]);
            }
        } else {
            let (r, g, b) = (img.channel_f32("R")?, img.channel_f32("G")?, img.channel_f32("B")?);
            let enc = |v: f32| ((0.5 + 0.5 * v).clamp(0.0, 1.0) * 255.0).round() as u8;
            for (i, o) in out.pixels_mut().enumerate() {
                let bg = r[i] == 0.0 && g[i] == 0.0 && b[i] == 0.0;
                *o = if bg { image::Rgba([0, 0, 0, 255]) } else { image::Rgba([enc(r[i]), enc(g[i]), enc(b[i]), 255]) };
            }
        }
        return Ok(out);
    }
    let img = image::open(path).map_err(|e| format!("{}: cannot read image: {e}", path.display()))?;
    if pass != Some(PassKind::Depth) {
        return Ok(img.to_rgba8());
    }
    let d = img.to_luma16();
    let (mut lo, mut hi) = (u16::MAX, 0u16);
    for p in d.pixels() {
        if p[0] != u16::MAX {
            lo = lo.min(p[0]);
            hi = hi.max(p[0]);
        }
    }
    let mut out = RgbaImage::new(d.width(), d.height());
    for (p, o) in d.pixels().zip(out.pixels_mut()) {
        let v = if p[0] == u16::MAX {
            0u8
        } else if hi == lo {
            255
        } else {
            let t = (p[0] - lo) as f32 / (hi - lo) as f32;
            (255.0 - t * 223.0).round() as u8
        };
        *o = image::Rgba([v, v, v, 255]);
    }
    Ok(out)
}

/// Downscale so the long edge is at most `max_edge` (never upscales;
/// aspect kept, Triangle filter — the `director diff` thumbnail filter).
pub fn downscale(img: &RgbaImage, max_edge: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let long = w.max(h);
    if long <= max_edge {
        return img.clone();
    }
    let s = max_edge as f64 / long as f64;
    let nw = ((w as f64 * s).round() as u32).max(1);
    let nh = ((h as f64 * s).round() as u32).max(1);
    imageops::resize(img, nw, nh, imageops::FilterType::Triangle)
}

/// PNG-encode (image crate defaults; deterministic).
pub fn encode_png(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| format!("cannot encode PNG: {e}"))?;
    Ok(out)
}

/// One image ready to return.
pub struct EncodedImage {
    pub frame: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub png: Vec<u8>,
}

impl EncodedImage {
    pub fn info(&self) -> serde_json::Value {
        serde_json::json!({
            "frame": self.frame,
            "width": self.width,
            "height": self.height,
            "png_bytes": self.png.len(),
            "png_sha256": crate::manifest::sha256_hex(&self.png),
        })
    }
}

/// The selected frames of `dir`, downscaled and PNG-encoded, in frame order.
pub fn encode_frames(
    dir: &Path,
    frames: &[u32],
    pass: Option<PassKind>,
    max_edge: u32,
) -> Result<Vec<EncodedImage>, String> {
    let mut out = Vec::with_capacity(frames.len());
    for f in frames {
        let img = downscale(&load_display_image(&frame_path(dir, *f, pass), pass)?, max_edge);
        out.push(EncodedImage {
            frame: Some(*f),
            width: img.width(),
            height: img.height(),
            png: encode_png(&img)?,
        });
    }
    Ok(out)
}

/// A contact sheet of the selected frames: row-major, `ceil(sqrt(n))`
/// columns, every tile the same size, the whole sheet's long edge at
/// most `max_edge`. The engine has no CPU text rendering, so frame
/// numbers are not drawn: the returned grid JSON names the frame in
/// every cell (null = empty cell).
pub fn contact_sheet(
    dir: &Path,
    frames: &[u32],
    pass: Option<PassKind>,
    max_edge: u32,
) -> Result<(RgbaImage, serde_json::Value), String> {
    if frames.is_empty() {
        return Err("contact sheet: no frames selected".to_string());
    }
    let n = frames.len() as u32;
    let cols = (n as f64).sqrt().ceil() as u32;
    let rows = n.div_ceil(cols);
    let mut tiles = Vec::with_capacity(frames.len());
    let mut tile_wh = (0u32, 0u32);
    for (i, f) in frames.iter().enumerate() {
        let img = load_display_image(&frame_path(dir, *f, pass), pass)?;
        if i == 0 {
            let (w, h) = img.dimensions();
            let s = (max_edge as f64 / (cols * w).max(rows * h) as f64).min(1.0);
            tile_wh = (
                ((w as f64 * s).floor() as u32).max(1),
                ((h as f64 * s).floor() as u32).max(1),
            );
        }
        let tile = if img.dimensions() == tile_wh {
            img
        } else {
            imageops::resize(&img, tile_wh.0, tile_wh.1, imageops::FilterType::Triangle)
        };
        tiles.push(tile);
    }
    let sheet = crate::diff::tile_sheet(&tiles, cols);
    let cells: Vec<Vec<Option<u32>>> = (0..rows)
        .map(|r| {
            (0..cols)
                .map(|c| frames.get((r * cols + c) as usize).copied())
                .collect()
        })
        .collect();
    let grid = serde_json::json!({
        "layout": "row-major",
        "cols": cols,
        "rows": rows,
        "tile_width": tile_wh.0,
        "tile_height": tile_wh.1,
        "width": sheet.width(),
        "height": sheet.height(),
        "cells": cells,
    });
    Ok((sheet, grid))
}

// ---------------------------------------------------------------------------
// Image statistics
// ---------------------------------------------------------------------------

/// Knobs for [`image_stats`].
#[derive(Clone, Copy, Debug)]
pub struct StatsOptions {
    /// Histogram bins over the 256 luma levels (1..=256).
    pub bins: u32,
    /// A pixel is clipped at black when all of R, G, B <= this.
    pub clip_black: u8,
    /// A pixel is clipped at white when all of R, G, B >= this.
    pub clip_white: u8,
}

impl Default for StatsOptions {
    fn default() -> Self {
        StatsOptions {
            bins: DEFAULT_HISTOGRAM_BINS,
            clip_black: 0,
            clip_white: 255,
        }
    }
}

impl StatsOptions {
    pub fn validate(self) -> Result<Self, String> {
        if !(1..=256).contains(&self.bins) {
            return Err(format!("histogram bins must be in 1..=256, got {}", self.bins));
        }
        if self.clip_black >= self.clip_white {
            return Err(format!(
                "clip_black ({}) must be below clip_white ({})",
                self.clip_black, self.clip_white
            ));
        }
        Ok(self)
    }

    pub fn describe(&self) -> serde_json::Value {
        serde_json::json!({
            "luma": "Y = 0.2126 R + 0.7152 G + 0.0722 B on the stored 8-bit sRGB-encoded values (Rec. 709 weights, the `director diff` formula), 0..255; level = round(Y)",
            "histogram": format!("{} bins over levels 0..=255; bin = floor(level * {} / 256); counts are pixel fractions", self.bins, self.bins),
            "mean": "mean of Y (unrounded)",
            "median": "smallest level L with at least half of the pixels at levels <= L",
            "clipped_black": format!("fraction of pixels with R, G and B all <= {}", self.clip_black),
            "clipped_white": format!("fraction of pixels with R, G and B all >= {}", self.clip_white),
            "channel_clipped_white": format!("per channel [R, G, B]: fraction of pixels with that channel >= {}", self.clip_white),
            "channel_means": "mean of R, G, B (0..255, sRGB-encoded values)",
            "alpha": "only on frames with alpha < 255 somewhere ([output] transparent_background): fractions of pixels with alpha 0 (transparent) and 0 < alpha < 255 (partial); every statistic above counts all pixels, transparent ones as their stored straight-alpha RGB (0, 0, 0)",
        })
    }
}

/// Luminance / exposure statistics of one colour frame (see
/// [`StatsOptions::describe`] for the exact definitions).
pub fn image_stats(img: &RgbaImage, opts: &StatsOptions) -> serde_json::Value {
    let n = (img.width() as u64 * img.height() as u64).max(1);
    let mut levels = [0u64; 256];
    let mut sum_y = 0f64;
    let mut sum_c = [0u64; 3];
    let mut black = 0u64;
    let mut white = 0u64;
    let mut ch_white = [0u64; 3];
    let (mut transparent, mut partial) = (0u64, 0u64);
    for p in img.pixels() {
        match p[3] {
            0 => transparent += 1,
            255 => {}
            _ => partial += 1,
        }
        let y = crate::diff::luminance(&p.0);
        sum_y += y;
        levels[(y.round() as usize).min(255)] += 1;
        for c in 0..3 {
            sum_c[c] += p[c] as u64;
            if p[c] >= opts.clip_white {
                ch_white[c] += 1;
            }
        }
        if p[0] <= opts.clip_black && p[1] <= opts.clip_black && p[2] <= opts.clip_black {
            black += 1;
        }
        if p[0] >= opts.clip_white && p[1] >= opts.clip_white && p[2] >= opts.clip_white {
            white += 1;
        }
    }
    let mut hist = vec![0u64; opts.bins as usize];
    for (l, c) in levels.iter().enumerate() {
        hist[l * opts.bins as usize / 256] += c;
    }
    let mut cum = 0u64;
    let mut median = 255u32;
    for (l, c) in levels.iter().enumerate() {
        cum += c;
        if cum * 2 >= n {
            median = l as u32;
            break;
        }
    }
    let frac = |c: u64| ((c as f64 / n as f64) * 1e6).round() / 1e6;
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let mut out = serde_json::json!({
        "pixels": n,
        "mean_luma": r2(sum_y / n as f64),
        "median_luma": median,
        "histogram": hist.iter().map(|c| frac(*c)).collect::<Vec<_>>(),
        "clipped_black": frac(black),
        "clipped_white": frac(white),
        "channel_clipped_white": ch_white.iter().map(|c| frac(*c)).collect::<Vec<_>>(),
        "channel_means": sum_c.iter().map(|c| r2(*c as f64 / n as f64)).collect::<Vec<_>>(),
    });
    // `[output] transparent_background` frames: alpha coverage. Absent
    // on opaque frames (every pixel alpha 255).
    if transparent + partial > 0 {
        out["alpha"] = serde_json::json!({
            "transparent": frac(transparent),
            "partial": frac(partial),
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Visibility from an object-id image
// ---------------------------------------------------------------------------

/// Per-id visible pixel count and pixel box (`[xmin, ymin, xmax, ymax]`
/// in pixel-edge coordinates, i.e. the last covered pixel + 1).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IdStats {
    pub pixels: u64,
    pub bbox: [u32; 4],
}

/// Count every id's pixels in an object-id image. Returns per-id stats
/// and the number of pixels whose colour is not in the legend.
pub fn id_visibility(img: &RgbImage, legend: &[(u32, [u8; 3])]) -> (BTreeMap<u32, IdStats>, u64) {
    let by_color: std::collections::HashMap<[u8; 3], u32> =
        legend.iter().map(|(id, c)| (*c, *id)).collect();
    let mut out: BTreeMap<u32, IdStats> = BTreeMap::new();
    let mut unknown = 0u64;
    for (x, y, p) in img.enumerate_pixels() {
        if p.0 == [0, 0, 0] {
            continue;
        }
        let Some(id) = by_color.get(&p.0) else {
            unknown += 1;
            continue;
        };
        let s = out.entry(*id).or_insert(IdStats {
            pixels: 0,
            bbox: [x, y, x + 1, y + 1],
        });
        s.pixels += 1;
        s.bbox[0] = s.bbox[0].min(x);
        s.bbox[1] = s.bbox[1].min(y);
        s.bbox[2] = s.bbox[2].max(x + 1);
        s.bbox[3] = s.bbox[3].max(y + 1);
    }
    (out, unknown)
}

// ---------------------------------------------------------------------------
// Probe orchestration
// ---------------------------------------------------------------------------

/// A probe request (CLI `director probe` / MCP `probe_scene`).
pub struct ProbeArgs {
    pub scene: ParsedScene,
    pub scene_label: String,
    pub scene_file: Option<PathBuf>,
    pub scene_hash: Option<String>,
    pub selection: FrameSelection,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Where to render when `render_dir` is None.
    pub out_dir: PathBuf,
    /// Read colour (and object-id) frames from this existing render
    /// instead of rendering them.
    pub render_dir: Option<PathBuf>,
    /// Add exact per-object visibility from the object-id pass.
    pub visibility: bool,
    pub stats: StatsOptions,
    /// MCP: no stdout output from renders.
    pub quiet: bool,
}

/// Render config for a feedback run of a scene file.
#[allow(clippy::too_many_arguments)]
pub fn scene_config(
    scene: &ParsedScene,
    out_dir: PathBuf,
    width: u32,
    height: u32,
    frames: u32,
    frame_range: Option<(u32, u32)>,
    stride: u32,
    scene_file: Option<PathBuf>,
    scene_hash: Option<String>,
    quiet: bool,
) -> RenderConfig {
    RenderConfig {
        frames,
        out_dir,
        width,
        height,
        pre_roll: 10,
        print_hash: false,
        trace_path: None,
        stride,
        frame_range,
        quiet,
        scene_file,
        scene_hash,
        style: Some(scene.style_name.clone()),
        print_manifest: false,
        fixed_step: false,
        seed: scene.seed.map(|s| s.to_string()),
        includes: scene.includes.clone(),
        images: scene.images.clone(),
        behaviours: scene.behaviours.iter().map(|b| b.name.clone()).collect(),
        run_mode: "render".to_string(),
        input_log: None,
        input_log_hash: None,
        save_at: None,
        save_scene_hash: None,
        load_snapshot: None,
    }
}

/// The render runs that cover a frame set: `(frames, frame_range,
/// stride)` per run. One run when the set is an arithmetic progression,
/// else one run per frame; a `[gameplay]` scene (history-dependent, no
/// range / stride allowed) renders 0..=max in one run.
pub fn plan_runs(selected: &[u32], gameplay: bool, scene_len: u32) -> Vec<(u32, Option<(u32, u32)>, u32)> {
    let Some(&last) = selected.last() else { return Vec::new() };
    if gameplay {
        return vec![(last + 1, None, 1)];
    }
    let first = selected[0];
    if selected.len() == 1 {
        return vec![(scene_len, Some((first, first)), 1)];
    }
    let step = selected[1] - selected[0];
    if step > 0 && selected.windows(2).all(|w| w[1] - w[0] == step) {
        return vec![(scene_len, Some((first, last)), step)];
    }
    selected.iter().map(|f| (scene_len, Some((*f, *f)), 1)).collect()
}

/// What a probe will measure: frame size, the directory holding the
/// colour frames, and the selected frames.
pub struct ProbePlan {
    pub width: u32,
    pub height: u32,
    pub colour_dir: PathBuf,
    pub selected: Vec<u32>,
}

/// Every check a probe can fail before rendering anything (bad
/// arguments, not render failures): stats knobs, game-system scenes,
/// the frame selection and its cap, a render_dir's frame size. MCP maps
/// these to -32602.
pub fn probe_preflight(args: &ProbeArgs) -> Result<ProbePlan, String> {
    args.stats.validate()?;
    let scene = &args.scene;
    let has_game_systems = scene
        .input
        .as_ref()
        .is_some_and(|i| !i.events.is_empty() || i.mouse_look)
        || scene.character.is_some()
        || !scene.behaviours.is_empty()
        || !scene.zones.is_empty();
    if has_game_systems {
        return Err("probe: this scene declares game systems ([input] events, [character], [[behaviour]] or [[zone]]) that only run under `director run`; probes cover the `director render` path".to_string());
    }
    Legend::from_scene(scene)?;
    let scene_len = scene.duration_frames;
    // Frame size and the frames available to select from.
    let (width, height, available, colour_dir) = match &args.render_dir {
        Some(dir) => {
            let available = available_frames(dir, None)?;
            let first = available.first().ok_or_else(|| {
                format!("{}: no frame_NNNNNN.png files", dir.display())
            })?;
            let dims = image::image_dimensions(frame_path(dir, *first, None))
                .map_err(|e| format!("{}: cannot read frame size: {e}", dir.display()))?;
            if args.width.is_some_and(|w| w != dims.0) || args.height.is_some_and(|h| h != dims.1) {
                return Err(format!(
                    "probe: width/height {:?}x{:?} disagree with the frames in {} ({}x{}); omit them with render_dir",
                    args.width, args.height, dir.display(), dims.0, dims.1
                ));
            }
            if args.visibility && !dir.join(crate::passes::LEGEND_FILE).is_file() {
                return Err(format!(
                    "probe: visibility with render_dir needs the object_id pass in {} (render it with `--passes object_id` / passes: [\"object_id\"]), or probe without render_dir",
                    dir.display()
                ));
            }
            (dims.0, dims.1, available, dir.clone())
        }
        None => (
            args.width.unwrap_or(scene.width),
            args.height.unwrap_or(scene.height),
            (0..scene_len).collect::<Vec<u32>>(),
            args.out_dir.clone(),
        ),
    };
    if width == 0 || height == 0 {
        return Err("probe: width and height must be >= 1".to_string());
    }
    let selected = args.selection.select(&available)?;
    check_count(&selected, MAX_PROBE_FRAMES, "probe")?;
    if let Some(max) = selected.last() {
        if *max >= scene_len {
            return Err(format!(
                "probe: frame {max} is beyond the scene length ({scene_len} frames)"
            ));
        }
    }
    Ok(ProbePlan {
        width,
        height,
        colour_dir,
        selected,
    })
}

/// Run a probe; returns the probe JSON.
pub fn run_probe(args: ProbeArgs) -> Result<serde_json::Value, String> {
    let ProbePlan {
        width,
        height,
        colour_dir,
        selected,
    } = probe_preflight(&args)?;
    let stats = args.stats;
    let scene = &args.scene;
    let scene_len = scene.duration_frames;
    let legend = Arc::new(Legend::from_scene(scene)?);

    // Geometry (and, without render_dir, the colour frames themselves).
    let results = Arc::new(Mutex::new(BTreeMap::new()));
    let gameplay = scene.gameplay.is_some();
    let runs = plan_runs(&selected, gameplay, scene_len);
    for (frames, range, stride) in &runs {
        let cfg = scene_config(
            scene,
            colour_dir.clone(),
            width,
            height,
            *frames,
            *range,
            *stride,
            args.scene_file.clone(),
            args.scene_hash.clone(),
            args.quiet,
        );
        let req = crate::probe::ProbeRequest {
            frames: selected.iter().copied().collect(),
            coverage: args.visibility,
            legend: legend.clone(),
            results: results.clone(),
        };
        let exit = crate::headless::run_unified_ext(
            cfg,
            SceneKind::SceneFile(scene.clone()),
            None,
            RenderExtras {
                probe: Some(req),
                discard_colour: args.render_dir.is_some(),
                ..Default::default()
            },
        );
        let code = crate::headless::app_exit_code(exit);
        if code != 0 {
            return Err(format!("probe render exited with code {code}"));
        }
    }
    // Object ids: rendered now (same runs), or read from render_dir.
    let mut id_legend: Option<Vec<(u32, [u8; 3])>> = None;
    if args.visibility {
        if args.render_dir.is_none() {
            for (frames, range, stride) in &runs {
                let cfg = scene_config(
                    scene,
                    colour_dir.clone(),
                    width,
                    height,
                    *frames,
                    *range,
                    *stride,
                    args.scene_file.clone(),
                    args.scene_hash.clone(),
                    true,
                );
                crate::passes::run_passes(&cfg, scene, &[PassKind::ObjectId], None)?;
            }
        }
        let on_disk = crate::passes::load_legend(&colour_dir)?;
        let same = on_disk.len() == legend.entries.len()
            && on_disk
                .iter()
                .zip(legend.entries.iter())
                .all(|(a, b)| a.0 == b.id && a.1 == b.name);
        if !same {
            return Err(format!(
                "probe: {} in {} does not match this scene's objects; re-render the object_id pass for this scene",
                crate::passes::LEGEND_FILE,
                colour_dir.display()
            ));
        }
        id_legend = Some(on_disk.iter().map(|e| (e.0, e.3)).collect());
    }

    let mut geometry = results.lock().expect("probe results lock").clone();
    let mut frames_json = Vec::new();
    for f in &selected {
        let mut frame = geometry.remove(f).ok_or_else(|| {
            format!("probe: frame {f} was rendered but not recorded (internal error)")
        })?;
        let colour = crate::frame_format::load_colour_rgba8(&frame_path(&colour_dir, *f, None))
            .map_err(|e| format!("frame {f}: cannot read colour frame: {e}"))?;
        frame["image"] = image_stats(&colour, &stats);
        // Scene time of this frame at the scene's fps (exact rational
        // seconds = frame * den / num, rounded to 6 decimals here).
        frame["time_s"] = (((*f as f64) * scene.fps.den as f64 / scene.fps.num as f64 * 1e6).round() / 1e6).into();
        if let Some(lg) = &id_legend {
            let id_path = frame_path(&colour_dir, *f, Some(PassKind::ObjectId));
            let id_img = image::open(&id_path)
                .map_err(|e| format!("{}: cannot read object-id frame: {e}", id_path.display()))?
                .to_rgb8();
            let (vis, unknown) = id_visibility(&id_img, lg);
            if unknown > 0 {
                return Err(format!(
                    "{}: {unknown} pixels have colours outside the legend",
                    id_path.display()
                ));
            }
            if let Some(objs) = frame.get_mut("objects").and_then(|o| o.as_array_mut()) {
                for o in objs.iter_mut() {
                    let id = o.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                    let v = vis.get(&id).cloned().unwrap_or_default();
                    o["visible_pixels"] = v.pixels.into();
                    o["visible_box"] = if v.pixels > 0 {
                        serde_json::json!(v.bbox)
                    } else {
                        serde_json::Value::Null
                    };
                    let cov = o.get("coverage_pixels").and_then(|c| c.as_u64()).unwrap_or(0);
                    o["occluded_fraction"] = if cov > 0 {
                        let f = (1.0 - v.pixels as f64 / cov as f64).clamp(0.0, 1.0);
                        ((f * 1e4).round() / 1e4).into()
                    } else {
                        serde_json::Value::Null
                    };
                }
            }
        }
        frames_json.push(frame);
    }
    let mut conventions = serde_json::json!({
        "pixels": "origin top-left, x right, y down; boxes are [xmin, ymin, xmax, ymax] in pixel-edge units (pixel (i, j) spans [i, i+1] x [j, j+1])",
        "world_bounds": "axis-aligned box of the object's mesh vertices in world space (skinned / morphed meshes: bind pose)",
        "screen_box": "projection of the object's triangles clipped to the near plane; may extend outside the frame; null = nothing in front of the camera",
        "screen_box_clipped": "screen_box intersected with the frame; null = outside the frame",
        "in_frame": "none / partial / full, from the geometric screen box (occlusion not considered)",
        "frame_fraction": "area of screen_box_clipped / frame area",
        "distance": "camera position to the centre of world_bounds (metres)",
        "depth_range": "min / max linear view-space depth of the object's vertices (metres; negative = behind the camera)",
        "behind_camera": "every vertex is behind the camera plane",
        "hidden": "the object is not visible (Visibility::Hidden on it or an ancestor, e.g. a visible=false param track)",
        "lights": "in scene order; screen = Camera::world_to_viewport_with_depth of the light position (directional: of a point 1e4 m toward the light); null = not in front of the camera",
        "image": stats.describe(),
    });
    if args.visibility {
        conventions["visible_pixels"] = "pixels of the object-id pass showing this object (exact, occlusion included)".into();
        conventions["visible_box"] = "pixel box of visible_pixels, same units as screen_box".into();
        conventions["coverage_pixels"] = "pixels whose centre lies inside one of the object's front-facing triangles with the object ALONE (CPU rasterization of the same triangles, no occluders)".into();
        conventions["occluded_fraction"] = "1 - visible_pixels / coverage_pixels, clamped to [0, 1]; null when coverage_pixels is 0".into();
    }
    conventions["time_s"] = "frame / fps in seconds (the scene's fps, default 24), rounded to 6 decimals".into();
    if !scene.cameras.is_empty() {
        conventions["camera"] = "the camera this frame is shot through: name (the active [[camera]] per [[cut]]; null = unnamed), projection, fov_y_deg (perspective; the lens form's 2 atan(sensor_height / 2 focal_length)), focal_length_mm (lens form only), ortho_height (orthographic: world units visible vertically), near / far; position / look / up include roll. Screen boxes and the object-id pass use this camera's projection".into();
    }
    Ok(serde_json::json!({
        "scene": args.scene_label,
        "fps": [scene.fps.num, scene.fps.den],
        "width": width,
        "height": height,
        "render_dir": colour_dir.to_string_lossy(),
        "frames": frames_json,
        "conventions": conventions,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(s: &str) -> FrameSelection {
        FrameSelection::Spec(s.to_string())
    }

    #[test]
    fn selection_specs() {
        let all: Vec<u32> = (0..48).collect();
        assert_eq!(spec("first,last").select(&all).unwrap(), vec![0, 47]);
        assert_eq!(spec("every:12").select(&all).unwrap(), vec![0, 12, 24, 36]);
        assert_eq!(spec("3-5, 10").select(&all).unwrap(), vec![3, 4, 5, 10]);
        assert_eq!(spec("all").select(&[2, 4]).unwrap(), vec![2, 4]);
        assert_eq!(spec("12,0,12").select(&all).unwrap(), vec![0, 12]);
        assert_eq!(FrameSelection::List(vec![5, 1]).select(&all).unwrap(), vec![1, 5]);
        // every:N counts AVAILABLE frames (a strided render).
        let strided = [0, 4, 8, 12, 16];
        assert_eq!(spec("every:2").select(&strided).unwrap(), vec![0, 8, 16]);
        assert_eq!(spec("1-7").select(&strided).unwrap(), vec![4]);
    }

    #[test]
    fn selection_errors() {
        let all: Vec<u32> = (0..10).collect();
        assert!(spec("99").select(&all).unwrap_err().contains("not available"));
        assert!(spec("every:0").select(&all).unwrap_err().contains(">= 1"));
        assert!(spec("5-2").select(&all).unwrap_err().contains("after its end"));
        assert!(spec("middle").select(&all).unwrap_err().contains("not understood"));
        assert!(spec("1,,2").select(&all).unwrap_err().contains("empty item"));
        assert!(FrameSelection::List(vec![]).select(&all).is_err());
        assert!(spec("first").select(&[]).is_err());
        assert!(spec("20-30").select(&all).unwrap_err().contains("no available frame"));
    }

    #[test]
    fn max_edge_and_caps() {
        assert_eq!(validate_max_edge(None).unwrap(), DEFAULT_MAX_EDGE);
        assert!(validate_max_edge(Some(4096)).is_err());
        assert!(validate_max_edge(Some(8)).is_err());
        assert!(check_count(&[1; 17], MAX_RETURN_FRAMES, "x").is_err());
        assert!(check_count(&[1; 16], MAX_RETURN_FRAMES, "x").is_ok());
    }

    #[test]
    fn downscale_keeps_aspect_and_never_upscales() {
        let img = RgbaImage::new(1920, 1080);
        let d = downscale(&img, 512);
        assert_eq!(d.dimensions(), (512, 288));
        let small = RgbaImage::new(100, 50);
        assert_eq!(downscale(&small, 512).dimensions(), (100, 50));
    }

    #[test]
    fn histogram_maths() {
        // 4 pixels: black, white, mid grey (128), pure green.
        let mut img = RgbaImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgba([0, 0, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([255, 255, 255, 255]));
        img.put_pixel(0, 1, image::Rgba([128, 128, 128, 255]));
        img.put_pixel(1, 1, image::Rgba([0, 255, 0, 255]));
        let opts = StatsOptions { bins: 4, ..Default::default() };
        let s = image_stats(&img, &opts);
        // Green luma = 0.7152 * 255 = 182.4 -> level 182 -> bin 2.
        assert_eq!(s["histogram"], serde_json::json!([0.25, 0.0, 0.5, 0.25]));
        assert_eq!(s["clipped_black"], 0.25);
        assert_eq!(s["clipped_white"], 0.25);
        assert_eq!(s["channel_clipped_white"], serde_json::json!([0.25, 0.5, 0.25]));
        // Mean luma = (0 + 255 + 128 + 182.376) / 4.
        assert_eq!(s["mean_luma"], 141.34);
        // Levels sorted 0, 128, 182, 255: half (2 of 4) reached at 128.
        assert_eq!(s["median_luma"], 128);
        assert_eq!(s["channel_means"], serde_json::json!([95.75, 159.5, 95.75]));
        assert!(StatsOptions { bins: 0, ..Default::default() }.validate().is_err());
        assert!(StatsOptions { clip_black: 9, clip_white: 9, ..Default::default() }.validate().is_err());
    }

    #[test]
    fn id_visibility_counts_and_boxes() {
        let mut img = RgbImage::new(4, 3);
        let c1 = crate::passes::id_color(1);
        let c2 = crate::passes::id_color(2);
        img.put_pixel(1, 0, image::Rgb(c1));
        img.put_pixel(2, 2, image::Rgb(c1));
        img.put_pixel(3, 1, image::Rgb(c2));
        img.put_pixel(0, 0, image::Rgb([1, 2, 3]));
        let (v, unknown) = id_visibility(&img, &[(1, c1), (2, c2)]);
        assert_eq!(unknown, 1);
        assert_eq!(v[&1], IdStats { pixels: 2, bbox: [1, 0, 3, 3] });
        assert_eq!(v[&2], IdStats { pixels: 1, bbox: [3, 1, 4, 2] });
    }

    #[test]
    fn run_planning() {
        assert_eq!(plan_runs(&[5], false, 48), vec![(48, Some((5, 5)), 1)]);
        assert_eq!(plan_runs(&[0, 12, 24], false, 48), vec![(48, Some((0, 24)), 12)]);
        assert_eq!(
            plan_runs(&[0, 1, 7], false, 48),
            vec![(48, Some((0, 0)), 1), (48, Some((1, 1)), 1), (48, Some((7, 7)), 1)]
        );
        assert_eq!(plan_runs(&[3, 9], true, 48), vec![(10, None, 1)]);
    }

    #[test]
    fn contact_sheet_grid_is_row_major() {
        let dir = std::env::temp_dir().join(format!("director-sheet-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in [0u32, 4, 8, 12, 16] {
            let img = RgbaImage::from_pixel(64, 36, image::Rgba([f as u8 * 10, 0, 0, 255]));
            img.save(frame_path(&dir, f, None)).unwrap();
        }
        let frames = available_frames(&dir, None).unwrap();
        assert_eq!(frames, vec![0, 4, 8, 12, 16]);
        let (sheet, grid) = contact_sheet(&dir, &frames, None, 512).unwrap();
        assert_eq!(grid["cols"], 3);
        assert_eq!(grid["rows"], 2);
        assert_eq!(grid["cells"], serde_json::json!([[0, 4, 8], [12, 16, null]]));
        assert_eq!(sheet.dimensions(), (192, 72));
        // Tile (1, 0) is frame 4.
        assert_eq!(sheet.get_pixel(64 + 5, 5)[0], 40);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
