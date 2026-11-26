#!/usr/bin/env bash
# bench-coldpreview.sh — MEASUREMENT ONLY (loop 4, Engineer C).
#
# Cold vs warm preview/full-render wall time for every scene x style cell,
# with the mesa on-disk shader cache redirected via MESA_GLSL_CACHE_DIR.
#
#   cold : a FRESH empty cache dir per run (full cold cost).
#   warm : one cache dir per cell, primed by one warm-up render of that
#          cell, then 3 timed runs in the same dir.
#
# The REAL cache (~/.cache/mesa_shader_cache) is NEVER touched: every
# render runs with MESA_GLSL_CACHE_DIR pointed at a scratch dir under
# renders/bench-coldpreview/cache/. The script records the real cache's
# file count before/after and reports it; it never rm's or mv's it.
#
# Usage:
#   ./scripts/bench-coldpreview.sh [cell ...]
# With no args, runs the full matrix (8 scenes x 4 styles). A cell is
# "<scene>-<style>", e.g. orbit-pbr. Re-runnable: combos already present
# in renders/bench-coldpreview/bench-log.csv are skipped.
#
# Per cell: preview cold x3, preview warm-up + warm x3, full24 cold x1,
# full24 warm x1. Preview = --preview (stride 4); full24 = --frames 24.
# Render PNGs are counted then deleted (scratch only); stdout/stderr
# logs are kept under renders/bench-coldpreview/out/.
set -u
cd "$(dirname "$0")/.."

BIN="$PWD/target/release/director"
ROOT="$PWD/renders/bench-coldpreview"
CACHE_ROOT="$ROOT/cache"
SCENE_ROOT="$ROOT/scenes"
OUT_ROOT="$ROOT/out"
LOG="$ROOT/bench-log.csv"
REAL_CACHE="$HOME/.cache/mesa_shader_cache"
export PATH="$HOME/.rust/bin:$PATH"

SCENES="orbit forest village meadow film-shot1-forest film-shot2-village film-shot3-meadow film-shot4-night"
STYLES="pbr toon flat wire"

mkdir -p "$CACHE_ROOT" "$SCENE_ROOT" "$OUT_ROOT"
[ -f "$LOG" ] || echo "cell,mode,temp,run,seconds,rc,frames,cache_files,cache_mb,new_files,load1" > "$LOG"

real_files() { find "$REAL_CACHE" -type f 2>/dev/null | wc -l; }
REAL_BEFORE=$(real_files)
echo "real cache files before: $REAL_BEFORE (must be unchanged at end)"

cache_stats() { # $1=dir -> "count mb"
  local n kb
  n=$(find "$1" -type f 2>/dev/null | wc -l)
  kb=$(du -sk "$1" 2>/dev/null | awk '{print $1}')
  awk -v n="$n" -v kb="$kb" 'BEGIN{printf "%d %.2f", n, kb/1024}'
}

logged() { # $1=cell $2=mode $3=temp $4=run -> 0 if already in LOG
  grep -q "^$1,$2,$3,$4," "$LOG"
}

run_render() { # $1=cell $2=mode $3=temp $4=run $5=cache_dir $6=scene_file
  local cell="$1" mode="$2" temp="$3" run="$4" cdir="$5" scene="$6"
  local out="$OUT_ROOT/$cell/$mode/$temp/$run"
  mkdir -p "$out" "$cdir"
  local f0 m0 f1 m1
  read -r f0 m0 <<< "$(cache_stats "$cdir")"
  local flags=()
  if [ "$mode" = preview ]; then flags=(--preview); else flags=(--frames 24); fi
  local start end secs rc nframes load1
  start=$(date +%s.%N)
  MESA_GLSL_CACHE_DIR="$cdir" "$BIN" render "$scene" "${flags[@]}" --out "$out" \
    >"$out/stdout.log" 2>"$out/stderr.log"
  rc=$?
  end=$(date +%s.%N)
  load1=$(awk '{print $1}' /proc/loadavg)
  secs=$(awk -v a="$start" -v b="$end" 'BEGIN{printf "%.2f", b-a}')
  read -r f1 m1 <<< "$(cache_stats "$cdir")"
  nframes=$(find "$out" -name '*.png' 2>/dev/null | wc -l)
  rm -f "$out"/*.png
  echo "$cell,$mode,$temp,$run,$secs,$rc,$nframes,$f1,$m1,$((f1-f0)),$load1" >> "$LOG"
  echo "  $cell $mode $temp#$run: ${secs}s rc=$rc frames=$nframes cache=${f1}f (+$((f1-f0))) ${m1}MB load1=$load1"
  [ "$rc" -eq 0 ] || echo "  !! non-zero rc for $cell $mode $temp#$run — see $out/stderr.log"
}

# Build style-variant scene files (scene file's style wins, so --style
# cannot override it; a temp copy with the style field swapped is the
# only way to render a scene in a non-native style). Scratch only,
# under renders/ (gitignored); scenes/*.toml untouched.
for scene in $SCENES; do
  for style in $STYLES; do
    sed "s/^style = .*/style = \"$style\"/" "scenes/$scene.toml" \
      > "$SCENE_ROOT/$scene-$style.toml"
  done
done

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

for cell in $CELLS; do
  scene_file="$SCENE_ROOT/$cell.toml"
  [ -f "$scene_file" ] || { echo "no scene file for cell $cell, skipping"; continue; }
  echo "== cell $cell =="
  # --- preview, cold x3 (fresh cache dir per run) ---
  for i in 1 2 3; do
    logged "$cell" preview cold "$i" && { echo "  $cell preview cold#$i: already logged, skip"; continue; }
    cdir="$CACHE_ROOT/cold-$cell-p$i"
    rm -rf "$cdir"
    run_render "$cell" preview cold "$i" "$cdir" "$scene_file"
  done
  # --- preview, warm: one warm-up render, then x3 in the same dir ---
  wdir="$CACHE_ROOT/warm-$cell"
  if ! logged "$cell" preview warm 0; then
    rm -rf "$wdir"
    run_render "$cell" preview warm 0 "$wdir" "$scene_file"  # warm-up (run 0)
  else
    echo "  $cell preview warm#0 (warm-up): already logged, skip"
  fi
  for i in 1 2 3; do
    logged "$cell" preview warm "$i" && { echo "  $cell preview warm#$i: already logged, skip"; continue; }
    run_render "$cell" preview warm "$i" "$wdir" "$scene_file"
  done
  # --- full 24-frame render, cold x1 + warm x1 ---
  if ! logged "$cell" full24 cold 1; then
    cdir="$CACHE_ROOT/cold-$cell-f24"
    rm -rf "$cdir"
    run_render "$cell" full24 cold 1 "$cdir" "$scene_file"
  else echo "  $cell full24 cold#1: already logged, skip"; fi
  if ! logged "$cell" full24 warm 1; then
    run_render "$cell" full24 warm 1 "$wdir" "$scene_file"
  else echo "  $cell full24 warm#1: already logged, skip"; fi
done

REAL_AFTER=$(real_files)
echo "real cache files after: $REAL_AFTER (before: $REAL_BEFORE)"
[ "$REAL_BEFORE" = "$REAL_AFTER" ] || echo "!! WARNING: real cache file count changed"
echo "log: $LOG"
