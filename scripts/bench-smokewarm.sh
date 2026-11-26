#!/usr/bin/env bash
# bench-smokewarm.sh — MEASUREMENT ONLY (loop 4, Engineer C).
#
# Does setup.sh's 6-frame orbit smoke render warm the cache for OTHER
# scenes/styles? Per cell: fresh cache dir -> orbit 6f smoke -> one
# preview of the cell -> count NEW cache files the preview created
# beyond the smoke's, and the preview wall time.
#
# Usage: ./scripts/bench-smokewarm.sh [cell ...]
# Cells are "<scene>-<style>" as in bench-coldpreview.sh; no args runs
# the full 32-cell matrix. Re-runnable: cells already in
# renders/bench-coldpreview/smokewarm-log.csv are skipped.
# Log columns: cell,smoke_seconds,smoke_files,preview_seconds,preview_new_files,preview_total_files,rc,load1
set -u
cd "$(dirname "$0")/.."

BIN="$PWD/target/release/director"
ROOT="$PWD/renders/bench-coldpreview"
CACHE_ROOT="$ROOT/cache-smoke"
SCENE_ROOT="$ROOT/scenes"
OUT_ROOT="$ROOT/out-smoke"
LOG="$ROOT/smokewarm-log.csv"
REAL_CACHE="$HOME/.cache/mesa_shader_cache"
export PATH="$HOME/.rust/bin:$PATH"

SCENES="orbit forest village meadow film-shot1-forest film-shot2-village film-shot3-meadow film-shot4-night"
STYLES="pbr toon flat wire"

mkdir -p "$CACHE_ROOT" "$SCENE_ROOT" "$OUT_ROOT"
[ -f "$LOG" ] || echo "cell,smoke_seconds,smoke_files,preview_seconds,preview_new_files,preview_total_files,rc,load1" > "$LOG"

cache_files() { find "$1" -type f 2>/dev/null | wc -l; }

CELLS=""
if [ "$#" -gt 0 ]; then
  CELLS="$*"
else
  for scene in $SCENES; do
    for style in $STYLES; do
      CELLS="$CELLS $scene-$style"
    done
  done
fi

echo "real cache files before: $(find "$REAL_CACHE" -type f 2>/dev/null | wc -l)"
for cell in $CELLS; do
  grep -q "^$cell," "$LOG" && { echo "  $cell: already logged, skip"; continue; }
  scene_file="$SCENE_ROOT/$cell.toml"
  [ -f "$scene_file" ] || { echo "no scene file for cell $cell, skipping"; continue; }
  cdir="$CACHE_ROOT/$cell"
  rm -rf "$cdir"; mkdir -p "$cdir"
  out="$OUT_ROOT/$cell"; mkdir -p "$out"
  # smoke: 6-frame orbit, native pbr scene file
  s0=$(date +%s.%N)
  MESA_GLSL_CACHE_DIR="$cdir" "$BIN" render scenes/orbit.toml --frames 6 --out "$out/smoke" \
    >"$out/smoke.log" 2>&1
  s1=$(date +%s.%N)
  smoke_secs=$(awk -v a="$s0" -v b="$s1" 'BEGIN{printf "%.2f", b-a}')
  smoke_files=$(cache_files "$cdir")
  rm -f "$out"/smoke/*.png
  # preview of the cell in the smoke-warmed dir
  p0=$(date +%s.%N)
  MESA_GLSL_CACHE_DIR="$cdir" "$BIN" render "$scene_file" --preview --out "$out/preview" \
    >"$out/preview.log" 2>&1
  rc=$?
  p1=$(date +%s.%N)
  load1=$(awk '{print $1}' /proc/loadavg)
  prev_secs=$(awk -v a="$p0" -v b="$p1" 'BEGIN{printf "%.2f", b-a}')
  total_files=$(cache_files "$cdir")
  rm -f "$out"/preview/*.png
  echo "$cell,$smoke_secs,$smoke_files,$prev_secs,$((total_files-smoke_files)),$total_files,$rc,$load1" >> "$LOG"
  echo "  $cell: smoke ${smoke_secs}s/${smoke_files}f -> preview ${prev_secs}s, +$((total_files-smoke_files)) new files (total $total_files), rc=$rc load1=$load1"
done
echo "real cache files after: $(find "$REAL_CACHE" -type f 2>/dev/null | wc -l)"
echo "log: $LOG"
