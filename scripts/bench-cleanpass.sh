#!/usr/bin/env bash
# bench-cleanpass.sh — MEASUREMENT ONLY (loop 4, Engineer C), PASS 2.
#
# Clean re-run of the headline preview numbers after pass 1
# (bench-coldpreview.sh) was polluted by a concurrent full Bevy debug
# build in ~/workspace/director-gltf-spike (load 4-10, swap pressure)
# and by two manual probe renders run mid-matrix.
#
# Differences vs pass 1:
#   - separate log (bench-log-clean.csv) and separate cache/out dirs
#     (clean-cache/, out-clean/) so pass-1 rows are preserved untouched;
#   - a load gate before each run: if 1-min load > 2.5, wait up to 60 s
#     for it to drop (3 x 20 s), then proceed anyway; load1 is logged
#     per run so any still-polluted run is identifiable;
#   - film cells additionally get prev48 (--frames 48 --preview, 12
#     frames) cold x1 + warm x1, i.e. the 10 s bar as literally defined
#     for a 48-frame preview, since a full film --preview saves 45 frames.
#
# Per cell: preview cold x3, preview warm-up + warm x3, full24 cold x1,
# full24 warm x1. Film cells add prev48 cold x1 + warm x1.
# Re-runnable: combos already in bench-log-clean.csv are skipped.
# The real cache (~/.cache/mesa_shader_cache) is never touched: every
# render runs with MESA_GLSL_CACHE_DIR pointed at a scratch dir.
set -u
cd "$(dirname "$0")/.."

BIN="$PWD/target/release/director"
ROOT="$PWD/renders/bench-coldpreview"
CACHE_ROOT="$ROOT/clean-cache"
SCENE_ROOT="$ROOT/scenes"
OUT_ROOT="$ROOT/out-clean"
LOG="$ROOT/bench-log-clean.csv"
REAL_CACHE="$HOME/.cache/mesa_shader_cache"
export PATH="$HOME/.rust/bin:$PATH"

SCENES="orbit forest village meadow film-shot1-forest film-shot2-village film-shot3-meadow film-shot4-night"
STYLES="pbr toon flat wire"

mkdir -p "$CACHE_ROOT" "$SCENE_ROOT" "$OUT_ROOT"
[ -f "$LOG" ] || echo "cell,mode,temp,run,seconds,rc,frames,cache_files,cache_mb,new_files,load1" > "$LOG"

real_files() { find "$REAL_CACHE" -type f 2>/dev/null | wc -l; }
echo "real cache files before: $(real_files) (must be unchanged at end)"

cache_stats() {
  local n kb
  n=$(find "$1" -type f 2>/dev/null | wc -l)
  kb=$(du -sk "$1" 2>/dev/null | awk '{print $1}')
  awk -v n="$n" -v kb="$kb" 'BEGIN{printf "%d %.2f", n, kb/1024}'
}

logged() { grep -q "^$1,$2,$3,$4," "$LOG"; }

# Wait for a quiet moment (another loop-4 engineer is building in
# ~/workspace/director-gltf-spike). At most 60 s per run, then proceed
# anyway and let the load1 column flag the run.
wait_quiet() {
  local tries=0 load
  while [ "$tries" -lt 3 ]; do
    load=$(awk '{print $1}' /proc/loadavg)
    awk -v l="$load" 'BEGIN{exit (l <= 2.5) ? 0 : 1}' && return 0
    sleep 20; tries=$((tries+1))
  done
  return 0
}

run_render() { # $1=cell $2=mode $3=temp $4=run $5=cache_dir $6=scene_file
  local cell="$1" mode="$2" temp="$3" run="$4" cdir="$5" scene="$6"
  local out="$OUT_ROOT/$cell/$mode/$temp/$run"
  mkdir -p "$out" "$cdir"
  wait_quiet
  local f0 m0 f1 m1
  read -r f0 m0 <<< "$(cache_stats "$cdir")"
  local flags=()
  case "$mode" in
    preview) flags=(--preview) ;;
    full24)  flags=(--frames 24) ;;
    prev48)  flags=(--frames 48 --preview) ;;
  esac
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
  for i in 1 2 3; do
    logged "$cell" preview cold "$i" && { echo "  $cell preview cold#$i: already logged, skip"; continue; }
    cdir="$CACHE_ROOT/cold-$cell-p$i"
    rm -rf "$cdir"
    run_render "$cell" preview cold "$i" "$cdir" "$scene_file"
  done
  wdir="$CACHE_ROOT/warm-$cell"
  if ! logged "$cell" preview warm 0; then
    rm -rf "$wdir"
    run_render "$cell" preview warm 0 "$wdir" "$scene_file"
  else
    echo "  $cell preview warm#0 (warm-up): already logged, skip"
  fi
  for i in 1 2 3; do
    logged "$cell" preview warm "$i" && { echo "  $cell preview warm#$i: already logged, skip"; continue; }
    run_render "$cell" preview warm "$i" "$wdir" "$scene_file"
  done
  if ! logged "$cell" full24 cold 1; then
    cdir="$CACHE_ROOT/cold-$cell-f24"
    rm -rf "$cdir"
    run_render "$cell" full24 cold 1 "$cdir" "$scene_file"
  else echo "  $cell full24 cold#1: already logged, skip"; fi
  if ! logged "$cell" full24 warm 1; then
    run_render "$cell" full24 warm 1 "$wdir" "$scene_file"
  else echo "  $cell full24 warm#1: already logged, skip"; fi
  case "$cell" in
    film-shot*)
      if ! logged "$cell" prev48 cold 1; then
        cdir="$CACHE_ROOT/cold-$cell-p48"
        rm -rf "$cdir"
        run_render "$cell" prev48 cold 1 "$cdir" "$scene_file"
      else echo "  $cell prev48 cold#1: already logged, skip"; fi
      if ! logged "$cell" prev48 warm 1; then
        run_render "$cell" prev48 warm 1 "$wdir" "$scene_file"
      else echo "  $cell prev48 warm#1: already logged, skip"; fi
      ;;
  esac
done

REAL_AFTER=$(real_files)
echo "real cache files after: $REAL_AFTER"
echo "log: $LOG"
