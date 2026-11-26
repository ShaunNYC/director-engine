//! `director finish` — encode a rendered PNG sequence into a video.
//!
//! Rust twin of `scripts/finish.sh` (which keeps working unchanged):
//! an ffmpeg encode of `frame_%06d.png`, then ffprobe verification —
//! frame count == PNG count, duration == frames/fps within 0.05 s.
//! Same clear errors on missing dir / no frames / bad args /
//! verification mismatch, exit 1.
//!
//! What it encodes comes from the render directory's `manifest.json`
//! (the scene's `fps` and `[output]` table, recorded at render time)
//! with per-call overrides on top (CLI flags / MCP arguments):
//!
//! * fps: the explicit argument, else the manifest's `render.fps`,
//!   else 24 (a manifest written before `fps` existed). An argument
//!   that contradicts the manifest wins, with a one-line warning.
//! * encode: `[output.video]` (codec / crf / preset / pix_fmt /
//!   profile / container / audio / audio_bitrate) merged field by
//!   field with the overrides, validated against the per-codec
//!   allowlists (`scene_file::plan_encode`) and against the local
//!   ffmpeg's encoder list. No settings at all = the legacy command
//!   (libx264, yuv420p, `+faststart`), byte-for-byte the old one.
//! * alpha: a render with `transparent_background` must be encoded
//!   to an alpha-capable pix_fmt (prores yuva444p10le / vp9
//!   yuva420p); anything else is a hard error.
//! * audio: `--audio-bed` (the film's lavfi bed: brown noise lowpassed
//!   at 300 Hz + a soft C-major pad, 2 s fades, limiter 0.8) or a supplied file (`[output.video] audio`
//!   / `--audio`), never both. A supplied file is padded with silence
//!   when shorter than the video and trimmed when longer (`apad`,
//!   `atrim=duration=<video duration>`), so the audio stream is
//!   exactly as long as the video.
//!
//! Frames must be the complete sequence 0..N-1 (N = the manifest's
//! scene length, or the highest frame number + 1 without a manifest):
//! a directory with gaps is refused with the exact missing frame
//! numbers (ffmpeg's image2 demuxer would otherwise stop at the first
//! gap, or a partially rendered directory would finish short).

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::scene_file::{plan_encode, AudioInput, Fps, VideoSettings};

/// Per-call options (CLI flags / MCP arguments).
#[derive(Debug, Clone, Default)]
pub struct FinishOptions {
    /// Explicit frame rate (`None` = the manifest's, else 24).
    pub fps: Option<Fps>,
    /// Mix in the lavfi audio bed.
    pub audio_bed: bool,
    /// Encode overrides, field by field over `[output.video]`. Its
    /// `audio` holds an override path (resolved here, `sha256` empty).
    pub video: VideoSettings,
    /// Drop the manifest's `[output.video] audio` for this call.
    pub no_audio: bool,
}

/// Result of a successful finish: what the video contains.
#[derive(Debug, Clone)]
pub struct FinishResult {
    /// Number of PNG frames encoded.
    pub frames: u32,
    /// Video duration in seconds (frames / fps).
    pub duration: f64,
    /// Output path, as given.
    pub out: PathBuf,
    /// True when the lavfi audio bed was muxed in.
    pub audio_bed: bool,
    /// The frame rate used.
    pub fps: Fps,
    /// Codec / encoder / pix_fmt asked for, and what ffprobe reports.
    pub codec: String,
    pub encoder: String,
    pub pix_fmt: String,
    pub probed_codec: String,
    pub probed_pix_fmt: String,
    /// True when the encode carries alpha.
    pub alpha: bool,
    /// The supplied audio file muxed in (canonical path), if any.
    pub audio: Option<String>,
    /// Non-fatal notes (fps contradicting the manifest, extra frames).
    pub warnings: Vec<String>,
}

/// Encode `renders_dir` into `out`, then verify with ffprobe. Returns
/// the verified result, or a human-readable error (the caller prints
/// it and exits 1).
pub fn run_finish(renders_dir: &Path, out: &Path, opts: &FinishOptions) -> Result<FinishResult, String> {
    for tool in ["ffmpeg", "ffprobe"] {
        if which(tool).is_none() {
            return Err(format!(
                "error: {tool} not found (install it or run ./scripts/setup.sh)"
            ));
        }
    }
    if !renders_dir.is_dir() {
        return Err(format!(
            "error: no such directory: {}",
            renders_dir.display()
        ));
    }
    let mut warnings = Vec::new();
    // The manifest is optional (a directory of PNGs from elsewhere
    // still finishes), but an unreadable one is an error: its fps and
    // encode settings would otherwise be silently ignored.
    let manifest = if renders_dir.join(crate::manifest::MANIFEST_FILE).is_file() {
        Some(crate::manifest::load_manifest(renders_dir).map_err(|e| format!("error: {e}"))?)
    } else {
        None
    };
    let manifest_fps = manifest
        .as_ref()
        .and_then(|m| m.render.fps)
        .map(|[n, d]| Fps::new(n, d))
        .transpose()
        .map_err(|e| format!("error: manifest.json render.fps: {e}"))?;
    let fps = match (opts.fps, manifest_fps) {
        (Some(f), Some(m)) if f != m => {
            warnings.push(format!(
                "warning: fps {f} given, but this render's manifest records fps {m} (the scene's fps); encoding at {f} — knobs in seconds (particles, fog scroll, glTF clips) were rendered at {m}"
            ));
            f
        }
        (Some(f), _) => f,
        (None, Some(m)) => m,
        (None, None) => Fps::default(),
    };

    // WP-A2: EXR frames are scene-linear HDR, not a video signal —
    // refused, never tonemapped or clipped silently into an encode.
    let frame_format = manifest
        .as_ref()
        .map(crate::manifest::manifest_frame_format)
        .unwrap_or_default();
    let has_exr_frames = std::fs::read_dir(renders_dir)
        .map(|rd| {
            rd.flatten().any(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.ends_with(".exr") && crate::frame_format::colour_frame_number(&name).is_some()
            })
        })
        .unwrap_or(false);
    if frame_format == crate::frame_format::FrameFormat::Exr || has_exr_frames {
        return Err(format!(
            "error: {} holds EXR frames ([output] format = \"exr\": scene-linear HDR before tonemapping); finish encodes display-referred frames only and does not tonemap or clip them — render the scene with format = \"png8\" or \"png16\" for video",
            renders_dir.display()
        ));
    }
    // Frame set: complete 0..N-1, N = the manifest's scene length (or
    // the highest frame number + 1 without a manifest).
    let mut numbers: Vec<u32> = Vec::new();
    let read = std::fs::read_dir(renders_dir)
        .map_err(|e| format!("error: cannot read {}: {e}", renders_dir.display()))?;
    for entry in read.flatten() {
        let name = entry.file_name();
        if let Some(n) = crate::manifest::frame_number(&name.to_string_lossy()) {
            numbers.push(n);
        }
    }
    numbers.sort();
    if numbers.is_empty() {
        return Err(format!(
            "error: no frame_*.png files in {}",
            renders_dir.display()
        ));
    }
    let n = match &manifest {
        Some(m) => m.render.frames,
        None => numbers.last().unwrap() + 1,
    };
    let missing = crate::manifest::missing_frames(renders_dir, n, None);
    if !missing.is_empty() {
        return Err(format!(
            "error: {} is missing {} of {} frames: {} — finish needs every frame 0..{}; render the missing ones into the same directory (CLI `director render <scene> --frame-range START END --out {}`, MCP render_scene frame_range / resume)",
            renders_dir.display(),
            missing.len(),
            n,
            crate::manifest::format_frame_list(&missing),
            n.saturating_sub(1),
            renders_dir.display()
        ));
    }
    let extras: Vec<u32> = numbers.iter().copied().filter(|&k| k >= n).collect();
    if !extras.is_empty() {
        warnings.push(format!(
            "warning: {} holds frame files beyond the render's {n} frames ({}); they are not encoded",
            renders_dir.display(),
            crate::manifest::format_frame_list(&extras)
        ));
    }
    let duration = fps.secs_f64(n as f64);

    // Encode settings: manifest [output.video] + per-call overrides.
    let output = manifest.as_ref().and_then(|m| m.render.output.clone());
    let transparent = output.as_ref().is_some_and(|o| o.transparent_background);
    let base = output.and_then(|o| o.video).unwrap_or_default();
    let mut video = base.overridden_by(&opts.video);
    if opts.no_audio {
        if opts.video.audio.is_some() {
            return Err("error: --no-audio contradicts --audio — pass one".to_string());
        }
        video.audio = None;
        video.audio_bitrate = None;
    }
    let audio = match (&opts.video.audio, &video.audio) {
        // Override path: resolve it now (relative to the CWD).
        (Some(o), _) => Some(resolve_override_audio(&o.path)?),
        // From the manifest: the file must still be the one rendered
        // with (same rule as every other recorded input).
        (None, Some(m)) => {
            let p = crate::manifest::resolve_manifest_input(&m.path, renders_dir).ok_or_else(|| {
                format!(
                    "error: [output.video] audio {} (recorded in manifest.json) not found — restore it, pass --audio <file>, or --no-audio",
                    m.path
                )
            })?;
            let got = crate::manifest::hash_file(&p).map_err(|e| format!("error: {e}"))?;
            if got != m.sha256 {
                return Err(format!(
                    "error: [output.video] audio {} changed since the render (sha256 {got:.12}… != manifest {:.12}…) — pass --audio <file> to use it anyway, or --no-audio",
                    m.path, m.sha256
                ));
            }
            Some(AudioInput { path: p.to_string_lossy().into_owned(), sha256: got })
        }
        (None, None) => None,
    };
    video.audio = audio.clone();
    if opts.audio_bed && audio.is_some() {
        return Err(
            "error: --audio-bed and an audio file ([output.video] audio / --audio) are mutually exclusive — use --no-audio to drop the file, or omit --audio-bed".to_string(),
        );
    }
    let ext = out
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let plan = plan_encode(&video, transparent, &ext).map_err(|e| format!("error: {e}"))?;
    // WP-A2: 16-bit frames into an 8-bit pix_fmt that nobody chose
    // would drop half the precision silently; an explicit pix_fmt
    // (scene [output.video] or this call) is a choice and is honoured.
    if frame_format == crate::frame_format::FrameFormat::Png16
        && video.pix_fmt.is_none()
        && !pix_fmt_is_high_depth(&plan.pix_fmt)
    {
        return Err(format!(
            "error: {} holds 16-bit PNG frames ([output] format = \"png16\"), but the encode would default to the 8-bit pix_fmt {:?} ({}); name the pix_fmt explicitly — a 10-bit one keeps the depth (codec h265 with yuv420p10le / yuv422p10le / yuv444p10le, or prores with yuv422p10le / yuv444p10le), or {:?} to accept 8 bits",
            renders_dir.display(),
            plan.pix_fmt,
            plan.codec,
            plan.pix_fmt
        ));
    }
    let mut needed = vec![plan.encoder.as_str()];
    if audio.is_some() || opts.audio_bed {
        needed.push(plan.audio_codec);
    }
    check_encoders(&needed)?;

    let pattern = renders_dir.join("frame_%06d.png");
    let pattern = pattern.to_string_lossy().into_owned();
    let out_str = out.to_string_lossy().into_owned();
    let fps_arg = fps.ffmpeg();
    let mut args: Vec<String> = ["-y", "-v", "error", "-framerate", &fps_arg, "-i", &pattern]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let dur = format!("{duration:.3}");
    if opts.audio_bed {
        // The film's audio bed, rebuilt with lavfi inputs (no audio
        // files): brown noise lowpassed at 300 Hz at volume 0.35, plus
        // a soft C-major pad — sines 130.81 / 164.81 / 196.00 / 261.63
        // Hz at volumes 0.10 / 0.08 / 0.08 / 0.05 — mixed, 2 s fade
        // in, 2 s fade out at the end, `alimiter` 0.8. Each source runs
        // exactly `duration` seconds; `-shortest` is the belt under
        // the braces. A sub-2 s clip clamps the fade-out start at 0.
        let fade_out_start = (duration - 2.0).max(0.0);
        for src in [
            format!("anoisesrc=color=brown:duration={dur}"),
            format!("sine=frequency=130.81:duration={dur}"),
            format!("sine=frequency=164.81:duration={dur}"),
            format!("sine=frequency=196.00:duration={dur}"),
            format!("sine=frequency=261.63:duration={dur}"),
        ] {
            args.extend(["-f".to_string(), "lavfi".to_string(), "-i".to_string(), src]);
        }
        let filter = format!(
            "[1:a]lowpass=f=300,volume=0.35[noise];\
             [2:a]volume=0.10[pad1];[3:a]volume=0.08[pad2];\
             [4:a]volume=0.08[pad3];[5:a]volume=0.05[pad4];\
             [noise][pad1][pad2][pad3][pad4]amix=inputs=5:duration=longest,\
             afade=t=in:st=0:d=2,afade=t=out:st={fade_out_start:.3}:d=2,\
             alimiter=limit=0.8[aout]"
        );
        args.extend(["-filter_complex".to_string(), filter]);
        args.extend(["-map", "0:v", "-map", "[aout]"].iter().map(|s| s.to_string()));
    } else if let Some(a) = &audio {
        args.extend(["-i".to_string(), a.path.clone()]);
        // Pad with silence when short, trim when long: the audio
        // stream is exactly the video's duration.
        args.extend([
            "-filter_complex".to_string(),
            format!("[1:a]apad,atrim=duration={dur}[aout]"),
        ]);
        args.extend(["-map", "0:v", "-map", "[aout]"].iter().map(|s| s.to_string()));
    }
    args.extend(["-c:v".to_string(), plan.encoder.clone()]);
    args.extend(plan.video_args.iter().cloned());
    if !extras.is_empty() {
        args.extend(["-frames:v".to_string(), n.to_string()]);
    }
    if opts.audio_bed {
        args.extend(["-c:a", plan.audio_codec, "-b:a", "128k", "-shortest"].iter().map(|s| s.to_string()));
    } else if audio.is_some() {
        args.extend([
            "-c:a".to_string(),
            plan.audio_codec.to_string(),
            "-b:a".to_string(),
            format!("{}k", plan.audio_bitrate_kbps),
        ]);
    }
    args.extend(plan.mux_args.iter().cloned());
    args.push(out_str);
    let status = Command::new("ffmpeg")
        .args(&args)
        .status()
        .map_err(|e| format!("error: failed to run ffmpeg: {e}"))?;
    if !status.success() {
        return Err(format!(
            "error: ffmpeg failed (exit {}) while encoding {} frames from {} ({} / {}){}",
            status.code().unwrap_or(-1),
            n,
            renders_dir.display(),
            plan.encoder,
            plan.pix_fmt,
            if opts.audio_bed { " with the audio bed" } else if audio.is_some() { " with the audio file" } else { "" }
        ));
    }

    let (probed_codec, probed_pix_fmt) = verify(out, n, fps, duration, plan.alpha)?;
    Ok(FinishResult {
        frames: n,
        duration,
        out: out.to_path_buf(),
        audio_bed: opts.audio_bed,
        fps,
        codec: plan.codec,
        encoder: plan.encoder,
        pix_fmt: plan.pix_fmt,
        probed_codec,
        probed_pix_fmt,
        alpha: plan.alpha,
        audio: audio.map(|a| a.path),
        warnings,
    })
}

/// An `--audio` override: must exist; canonicalized for the record.
fn resolve_override_audio(path: &str) -> Result<AudioInput, String> {
    let canonical = std::fs::canonicalize(path)
        .map_err(|e| format!("error: audio file {path:?}: {e}"))?;
    let sha256 = crate::manifest::hash_file(&canonical).map_err(|e| format!("error: {e}"))?;
    Ok(AudioInput { path: canonical.to_string_lossy().into_owned(), sha256 })
}

/// Fail clearly when the local ffmpeg lacks an encoder.
fn check_encoders(names: &[&str]) -> Result<(), String> {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .map_err(|e| format!("error: failed to run ffmpeg: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let have: Vec<&str> = text
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .collect();
    for name in names {
        if !have.contains(name) {
            return Err(format!(
                "error: this ffmpeg has no {name} encoder (`ffmpeg -encoders` does not list it) — install an ffmpeg built with it, or choose another codec"
            ));
        }
    }
    Ok(())
}

fn ffprobe(out: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("ffprobe")
        .args(["-v", "error"])
        .args(args)
        .arg(out)
        .output()
        .map_err(|e| format!("error: failed to run ffprobe: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "error: ffprobe failed while verifying {}",
            out.display()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Verify with ffprobe: video frame count == PNG count and container
/// duration == frames/fps within 0.05 s (the finish.sh tolerances),
/// and — for an alpha encode — that the stream really carries alpha
/// (prores: a `yuva` pix_fmt; vp9: the `alpha_mode=1` stream tag,
/// since ffprobe reports VP9 alpha as yuv420p). Returns the probed
/// (codec_name, pix_fmt).
fn verify(out: &Path, n: u32, fps: Fps, expected_dur: f64, alpha: bool) -> Result<(String, String), String> {
    let frames = ffprobe(out, &[
        "-select_streams", "v:0", "-count_frames",
        "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0",
    ])?;
    let got_frames: u32 = frames.parse().map_err(|_| {
        format!(
            "error: ffprobe returned an unreadable frame count for {}: {frames:?}",
            out.display()
        )
    })?;
    if got_frames != n {
        return Err(format!(
            "error: frame count mismatch: ffprobe={got_frames} png={n}"
        ));
    }
    let dur = ffprobe(out, &["-show_entries", "format=duration", "-of", "csv=p=0"])?;
    let got_dur: f64 = dur.parse().map_err(|_| {
        format!(
            "error: ffprobe returned an unreadable duration for {}: {dur:?}",
            out.display()
        )
    })?;
    if (got_dur - expected_dur).abs() >= 0.05 {
        return Err(format!(
            "error: duration mismatch: ffprobe={got_dur} expected={expected_dur:.3} ({n} frames @ {fps} fps)"
        ));
    }
    let info = ffprobe(out, &[
        "-select_streams", "v:0",
        "-show_entries", "stream=codec_name,pix_fmt:stream_tags=alpha_mode",
        "-of", "default=nw=1",
    ])?;
    let field = |k: &str| {
        info.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .unwrap_or("")
            .to_string()
    };
    let codec = field("codec_name");
    let pix_fmt = field("pix_fmt");
    if alpha {
        let has_alpha = pix_fmt.starts_with("yuva")
            || info.lines().any(|l| l.eq_ignore_ascii_case("TAG:alpha_mode=1"));
        if !has_alpha {
            return Err(format!(
                "error: alpha check failed: {} has no alpha channel (ffprobe: codec {codec}, pix_fmt {pix_fmt})",
                out.display()
            ));
        }
    }
    Ok((codec, pix_fmt))
}

/// Minimal `which`: search PATH for an executable file. (No extra crate
/// for one PATH scan.)
fn which(tool: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(tool))
        .find(|p| p.is_file() && is_executable(p))
}

/// Executable bit check (Unix). A non-executable file of the right name
/// is not a usable ffmpeg.
#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(p: &Path) -> bool {
    p.is_file()
}

/// CLI entry for `director finish` (parsed by clap in main.rs).
/// Returns the process exit code: 0 on a verified video, 1 on any
/// error (message on stderr).
pub fn run_finish_cli(renders_dir: &Path, out: &Path, opts: &FinishOptions) -> i32 {
    match run_finish(renders_dir, out, opts) {
        Ok(result) => {
            for w in &result.warnings {
                eprintln!("{w}");
            }
            let mut extra = String::new();
            if !(result.codec == "h264" && result.pix_fmt == "yuv420p") {
                extra.push_str(&format!(" [{} {}]", result.codec, result.pix_fmt));
            }
            if result.audio_bed {
                extra.push_str(" (with audio bed)");
            }
            if let Some(a) = &result.audio {
                extra.push_str(&format!(" (with audio {a})"));
            }
            if result.fps != Fps::default() {
                extra.push_str(&format!(" at {} fps", result.fps));
            }
            println!(
                "finish: OK — {} frames @ {:.3}s -> {}{}",
                result.frames,
                result.duration,
                result.out.display(),
                extra
            );
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// True for the pix_fmts that carry more than 8 bits per sample.
fn pix_fmt_is_high_depth(pix_fmt: &str) -> bool {
    pix_fmt.contains("10le") || pix_fmt.contains("12le") || pix_fmt.contains("16le")
}
