#!/usr/bin/env bash
# Regression test for the `--pre-roll 0` hang (with no warm-up frame,
# capture never armed; pre-roll is now clamped to at least 4).
#
# Root cause: `capturing` is set true at exactly one site, inside the
# `pre_roll_left > 0` decrement branch of `save_captured_frames`
# (src/headless.rs). With `pre_roll = 0` and no clamp, that branch never
# runs, capture never arms, every buffer is dropped, and the render spins
# forever with 0 files saved. The clamp `cfg.pre_roll.max(4)` in
# `RenderJob::new` closes it. If the clamp is ever removed, this test
# fails: the run hangs and the 60 s timeout kills it (rc=124), or the
# 60 s watchdog fires first (rc=2) — either way, non-zero.
#
# Passes only if: rc=0, 6/6 files saved, and frame-0 raw hash equals the
# pinned lavapipe value. Usage: ./scripts/check-preroll0.sh [OUT_DIR]
# BIN: set DIRECTOR_BIN to use a different binary (default
# ./target/release/director).
set -euo pipefail
cd "$(dirname "$0")/.."

BIN="${DIRECTOR_BIN:-./target/release/director}"
PINNED_FRAME0="4c1a8334f28e6aed5bab6f848333dab4c562f182c3acb035931928b4bba6f515"
OUT="${1:-renders/check-preroll0}"

TMPD="$(mktemp -d /tmp/director-preroll0.XXXXXXXX)"
trap 'rm -rf "$TMPD"' EXIT
HASH_TXT="$TMPD/hash.txt"

rm -rf "$OUT"
timeout 60 "$BIN" render scenes/orbit.toml --frames 6 --out "$OUT" --pre-roll 0 --hash \
    > "$HASH_TXT" 2> "$TMPD/stderr.txt"
N_FILES="$(ls "$OUT"/frame_*.png 2>/dev/null | wc -l | tr -d ' ')"
if [ "$N_FILES" != "6" ]; then
    echo "PREROLL0 FAILED: expected 6 files in $OUT, found $N_FILES"
    exit 1
fi
FRAME0="$(awk '$1 ~ /frame_000000\.png$/ {print $2}' "$HASH_TXT")"
if [ "$FRAME0" != "$PINNED_FRAME0" ]; then
    echo "PREROLL0 FAILED: frame 0 raw hash ${FRAME0:-<none>} != pinned $PINNED_FRAME0"
    exit 1
fi
echo "PREROLL0 OK: --pre-roll 0 rendered 6/6 frames, frame 0 hash matches pinned value"
