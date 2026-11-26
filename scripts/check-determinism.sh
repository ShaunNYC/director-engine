#!/usr/bin/env bash
# Determinism check: render the same frame range twice into two
# directories and compare SHA-256 hashes frame by frame, IN ORDER.
# Exit 0 only if every frame is byte-identical between the two runs.
#
# Tolerance mode (--tolerance MAX_MEAN_ABS_DIFF): exact-hash-only checking
# is brittle against a 1-pixel flicker (lavapipe once differed in exactly
# 1 pixel by +/-1 in 1 of 180 frames: true mean abs diff ~0.0000011 at
# 640x360). When the exact check fails, fall back to `director diff`'s
# per-frame mean abs diff table (per-channel, 0-255 over RGBA) and pass iff
# every frame's mean abs diff is <= the tolerance. Scale: 1 pixel differing
# by 1 in one channel at 640x360 is ~0.0000011; 1 pixel fully flipped (255)
# is ~0.00028; 0.01 allows ~36 fully-flipped pixels (or ~9000 +/-1 pixels)
# per frame — flicker-scale, still far below any visible change. Suggested
# tolerance for flicker: 0.01. Note the table prints 4 decimals, so the
# comparison uses the printed value (smallest nonzero step 0.0001); a
# 1-pixel +/-1 flicker prints as 0.0000.
#
# --compare-only: skip the two renders and compare the existing OUT_A /
# OUT_B directories (exact via sha256sum of the PNGs, then tolerance via
# `director diff`). Useful for re-checking old runs and for demonstrating
# tolerance mode on a deliberately perturbed pair.
#
# BIN: set DIRECTOR_BIN to use a different binary (default
# ./target/release/director; ./target/debug/director for iteration).
#
# Usage: check-determinism.sh [--help] [FRAMES] [OUT_A] [OUT_B]
#                              [--tolerance MAX_MEAN_ABS_DIFF] [--compare-only]
set -euo pipefail
cd "$(dirname "$0")/.."

# Per-invocation scratch dir: the old fixed /tmp/director-hash-*.txt paths
# raced when two checks ran at once (parallel engineers in one checkout:
# interleaved lines + NUL bytes in the shared files, and a silent rc=1
# when `grep ^frame_` matched nothing after a clobber). mktemp isolates
# each run; the trap removes the dir on exit.
TMPD="$(mktemp -d /tmp/director-check.XXXXXXXX)"
trap 'rm -rf "$TMPD"' EXIT
HASH_A="$TMPD/hash-a.txt"; HASH_B="$TMPD/hash-b.txt"
NORM_A="$TMPD/hash-a.norm"; NORM_B="$TMPD/hash-b.norm"
DIFF_OUT="$TMPD/diff-out.txt"; DIFF_SHEET="$TMPD/diff-sheet.png"

FRAMES="24"
OUT_A="renders/check-a"
OUT_B="renders/check-b"
TOLERANCE=""
COMPARE_ONLY=0
BIN="${DIRECTOR_BIN:-./target/release/director}"
# macOS before 15 ships `shasum -a 256` but no `sha256sum`; same output format.
if command -v sha256sum >/dev/null 2>&1; then SHA256="sha256sum"; else SHA256="shasum -a 256"; fi

usage() {
  sed -n '2,/^set -euo pipefail/{/^set -euo pipefail/!p}' "$0" | sed 's/^# \?//'
}

POS=0
while [ $# -gt 0 ]; do
  case "$1" in
    --help|-h) usage; exit 0 ;;
    --tolerance)
      if [ $# -lt 2 ]; then echo "error: --tolerance needs a value" >&2; exit 1; fi
      TOLERANCE="$2"; shift 2 ;;
    --tolerance=*) TOLERANCE="${1#--tolerance=}"; shift ;;
    --compare-only) COMPARE_ONLY=1; shift ;;
    --) shift; break ;;
    -*) echo "error: unknown option '$1' (see --help)" >&2; exit 1 ;;
    *)
      POS=$((POS + 1))
      case "$POS" in
        1) FRAMES="$1" ;;
        2) OUT_A="$1" ;;
        3) OUT_B="$1" ;;
        *) echo "error: unexpected argument '$1' (see --help)" >&2; exit 1 ;;
      esac
      shift ;;
  esac
done

case "$TOLERANCE" in
  "") ;;
  *[!0-9.]*|*.*.*|.) echo "error: --tolerance needs a non-negative number, got '$TOLERANCE'" >&2; exit 1 ;;
esac

if [ "$COMPARE_ONLY" -eq 0 ]; then
  "$BIN" render --frames "$FRAMES" --out "$OUT_A" --hash > "$HASH_A"
  "$BIN" render --frames "$FRAMES" --out "$OUT_B" --hash > "$HASH_B"

  # Hash lines print "<out_dir>/frame_NNNNNN.png  <sha256>", in frame order.
  # Strip the differing out-dir prefix and drop the "render complete" summary
  # line (it names the out dir), so the two files are directly comparable.
  sed "s|$OUT_A/||" "$HASH_A" | grep '^frame_' > "$NORM_A"
  sed "s|$OUT_B/||" "$HASH_B" | grep '^frame_' > "$NORM_B"
else
  # Compare-only: hash the PNG files directly (same order, same names).
  for d in "$OUT_A" "$OUT_B"; do
    if [ ! -d "$d" ]; then echo "error: --compare-only: $d: not a directory" >&2; exit 1; fi
    if ! ls "$d"/frame_*.png >/dev/null 2>&1; then echo "error: --compare-only: $d: no frame_*.png files" >&2; exit 1; fi
  done
  (cd "$OUT_A" && $SHA256 frame_*.png | awk '{print $2"  "$1}') | sort > "$NORM_A"
  (cd "$OUT_B" && $SHA256 frame_*.png | awk '{print $2"  "$1}') | sort > "$NORM_B"
fi

N_FRAMES="$(wc -l < "$NORM_A" | tr -d ' ')"
if diff -q "$NORM_A" "$NORM_B" >/dev/null; then
  echo "DETERMINISM OK: $N_FRAMES frames identical across two runs (in order)"
  exit 0
fi

# Exact check failed. With no tolerance this is the verdict (unchanged
# behavior: show which frames differ, then fail).
if [ -z "$TOLERANCE" ]; then
  diff -u "$NORM_A" "$NORM_B" || true
  echo "DETERMINISM FAILED: frames differ between runs"
  exit 1
fi

# Tolerance mode: `director diff` per-frame mean abs diff table (the sheet
# goes to the scratch dir, not the repo root).
if ! "$BIN" diff "$OUT_A" "$OUT_B" --out "$DIFF_SHEET" > "$DIFF_OUT"; then
  echo "DETERMINISM FAILED: could not diff $OUT_A vs $OUT_B"
  cat "$DIFF_OUT"
  exit 1
fi
cat "$DIFF_OUT"
# Counts come from diff's own summary line (its identical count uses the
# true float mean, not the 4-decimal printed value — a 1-pixel +/-1 frame
# prints 0.0000 but is not identical). The differing frame names come from
# the exact-hash comparison, which localizes sub-print-precision flicker.
DIFF_FRAMES="$(diff "$NORM_A" "$NORM_B" | awk '/^</ {print $2}' | paste -sd' ' - || true)"
read -r MAX_MEAN WORST_FRAME N_IDENTICAL N_COMPARED <<< "$(awk '
  /^frame_/ { n++; if (n == 1 || $2+0 > max+0) { max=$2+0; worst=$1 } }
  /^diff summary:/ { compared=$3; identical=substr($6, 2) }
  END { printf "%.4f %s %d %d", max+0, worst, identical+0, compared+0 }' "$DIFF_OUT")"
if awk -v m="$MAX_MEAN" -v t="$TOLERANCE" 'BEGIN { exit !(m <= t) }'; then
  echo "TOLERANCE OK: $N_COMPARED frames compared ($N_IDENTICAL identical), max mean_abs_diff $MAX_MEAN ($WORST_FRAME) <= tolerance $TOLERANCE; differing frames: $DIFF_FRAMES"
else
  echo "TOLERANCE FAILED: max mean_abs_diff $MAX_MEAN ($WORST_FRAME) > tolerance $TOLERANCE ($N_COMPARED frames, $N_IDENTICAL identical); differing frames: $DIFF_FRAMES"
  exit 1
fi
