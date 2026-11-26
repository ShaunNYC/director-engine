#!/usr/bin/env bash
# loop10-surface timing harness (NOT bench-coldpreview.sh: that script
# runs the full 8-scene x 4-style matrix; this one measures only the
# two cells this round cares about, before AND after the code change,
# with identical cache handling so the numbers compare).
#
# Usage: ./scripts/bench-surface.sh <before|after>
#   before: film-shot1-forest --preview warm x3 + cold x2,
#           forest --preview warm x3, frame-0 hashes (orbit, film-shot1).
#   after:  same, plus culling-film --preview warm x3 + cold x2 and the
#           culling-film frame-0 hash.
# Outputs under renders/loop10-surface/bench/<before|after>/, one dir per
# run with stdout/stderr logs and (kept) PNGs; timings appended to
# bench-log.csv. The REAL mesa cache is never touched: warm runs share
# one scratch cache dir per cell (primed by the first run), cold runs
# get a FRESH empty cache dir per run.
set -u
cd "$(dirname "$0")/.."
BIN="$PWD/target/release/director"
ROOT="$PWD/renders/loop10-surface/bench"
MODE="${1:?usage: bench-surface.sh <before|after>}"
OUT="$ROOT/$MODE"
CACHE="$ROOT/cache-$MODE"
LOG="$ROOT/bench-log.csv"
mkdir -p "$OUT" "$CACHE"
[ -f "$LOG" ] || echo "mode,cell,temp,run,seconds,rc,frames" > "$LOG"

run_preview() { # $1=scene $2=temp $3=run $4=cache_dir
  local scene="$1"
  local temp="$2"
  local run="$3"
  local cdir="$4"
  local out="$OUT/$scene-$temp-$run"
  mkdir -p "$out" "$cdir"
  local start end secs rc nframes
  start=$(date +%s.%N)
  MESA_GLSL_CACHE_DIR="$cdir" "$BIN" render "scenes/$scene.toml" --preview --out "$out" \
    >"$out/stdout.log" 2>"$out/stderr.log"
  rc=$?
  end=$(date +%s.%N)
  secs=$(awk -v a="$start" -v b="$end" 'BEGIN{printf "%.2f", b-a}')
  nframes=$(find "$out" -name 'frame_*.png' 2>/dev/null | wc -l)
  echo "$MODE,$scene,$temp,$run,$secs,$rc,$nframes" >> "$LOG"
  echo "  $MODE $scene $temp#$run: ${secs}s rc=$rc frames=$nframes"
}

frame0_hash() { # $1=scene -> prints hash
  local scene="$1"
  local out="$OUT/$scene-frame0"
  mkdir -p "$out"
  "$BIN" render "scenes/$scene.toml" --frames 1 --out "$out" --hash >"$out/hash.log" 2>"$out/stderr.log"
  grep -oE '[0-9a-f]{64}' "$out/hash.log" | head -1
}

echo "== $MODE: frame-0 hashes =="
echo "orbit frame0: $(frame0_hash orbit)"
echo "film-shot1-forest frame0: $(frame0_hash film-shot1-forest)"
if [ "$MODE" = "after" ]; then
  echo "culling-film frame0: $(frame0_hash culling-film)"
fi

echo "== $MODE: film-shot1-forest --preview warm x3 =="
WDIR="$CACHE/warm-film-shot1-forest"
for i in 1 2 3; do run_preview film-shot1-forest warm "$i" "$WDIR"; done
echo "== $MODE: film-shot1-forest --preview cold x2 =="
for i in 1 2; do
  CDIR="$CACHE/cold-film-shot1-forest-$i"; rm -rf "$CDIR"
  run_preview film-shot1-forest cold "$i" "$CDIR"
done
echo "== $MODE: forest --preview warm x3 (control) =="
WDIR2="$CACHE/warm-forest"
for i in 1 2 3; do run_preview forest warm "$i" "$WDIR2"; done
if [ "$MODE" = "after" ]; then
  echo "== after: culling-film --preview warm x3 =="
  WDIR3="$CACHE/warm-culling-film"
  for i in 1 2 3; do run_preview culling-film warm "$i" "$WDIR3"; done
  echo "== after: culling-film --preview cold x2 =="
  for i in 1 2; do
    CDIR="$CACHE/cold-culling-film-$i"; rm -rf "$CDIR"
    run_preview culling-film cold "$i" "$CDIR"
  done
fi
echo "log: $LOG"
