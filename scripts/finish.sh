#!/usr/bin/env bash
# Director finish step — mux a rendered PNG sequence into a playable MP4.
# Thin wrapper around ffmpeg (the plan's architecture: "PNG 序列合成、音频
# 对位、MP4 输出，一行 ffmpeg 命令解决，不自己写编码器"). No engine code.
#
# Usage: ./scripts/finish.sh <renders-dir> <out.mp4> [fps]
#   renders-dir: directory of frame_%06d.png files (as produced by
#                `director render --out <dir>`)
#   out.mp4:     output path (created/overwritten)
#   fps:         frames per second, default 24
#
# Verifies with ffprobe: frame count == PNG count and duration == frames/fps.
# Exits non-zero on any failure (missing dir, no frames, ffmpeg/ffprobe error,
# verification mismatch). Audio is NOT handled here — the film item adds an
# ffmpeg-synthesized bed at finish time; this script is video-only.
set -euo pipefail

if [ "$#" -lt 2 ] || [ "$#" -gt 3 ]; then
    echo "usage: $0 <renders-dir> <out.mp4> [fps]" >&2
    exit 1
fi

RENDER_DIR="$1"
OUT="$2"
FPS="${3:-24}"

command -v ffmpeg >/dev/null || { echo "error: ffmpeg not found (install it or run ./scripts/setup.sh)" >&2; exit 1; }
command -v ffprobe >/dev/null || { echo "error: ffprobe not found (install it or run ./scripts/setup.sh)" >&2; exit 1; }
[ -d "$RENDER_DIR" ] || { echo "error: no such directory: $RENDER_DIR" >&2; exit 1; }

# Count input frames (frame_%06d.png, the renderer's naming).
shopt -s nullglob
FRAMES=( "$RENDER_DIR"/frame_*.png )
N="${#FRAMES[@]}"
[ "$N" -gt 0 ] || { echo "error: no frame_*.png files in $RENDER_DIR" >&2; exit 1; }

ffmpeg -y -v error -framerate "$FPS" -i "$RENDER_DIR/frame_%06d.png" \
    -c:v libx264 -pix_fmt yuv420p -movflags +faststart "$OUT"

# Verify: frame count == PNG count, duration == frames/fps (within rounding).
GOT_FRAMES="$(ffprobe -v error -select_streams v:0 -count_frames -show_entries stream=nb_read_frames -of csv=p=0 "$OUT")"
GOT_DUR="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$OUT")"
python3 - "$GOT_FRAMES" "$GOT_DUR" "$N" "$FPS" "$OUT" <<'PYEOF'
import sys
got_frames, got_dur, n, fps, out = sys.argv[1], float(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]), sys.argv[5]
expected_dur = n / fps
assert int(got_frames) == n, f"frame count mismatch: ffprobe={got_frames} png={n}"
assert abs(got_dur - expected_dur) < 0.05, f"duration mismatch: ffprobe={got_dur} expected={expected_dur:.3f}"
print(f"finish: OK — {n} frames @ {expected_dur:.3f}s -> {out}")
PYEOF
echo "finish: $N frames -> $OUT (${FPS} fps, verified)"
