#!/usr/bin/env bash
# bench-quietpass.sh — MEASUREMENT ONLY (loop 4, Engineer C), PASS 3.
#
# Post-reboot quiet re-run of the contention-suspect preview cells
# (director's follow-up: re-run suspect cells once the VM is quiet,
# keep both numbers labelled). The VM rebooted ~21:32 UTC (up 11 min
# at 21:43), which wiped lavapipe (reinstalled 25.2.8 via dpkg) and cleared the pre-reboot memory/swap
# pressure that inflated pass 1 and most of pass 2. This pass runs
# only AFTER that reboot, on the quiet box.
#
# Preview only (cold x3 + warm-up + warm x3 per cell); separate log
# (bench-log-quiet.csv) and separate cache/out dirs (quiet-cache/,
# out-quiet/) so passes 1–2 are preserved untouched. Same load gate
# as pass 2 (waits up to 60 s for load1 <= 2.5 before each run).
#
# Usage: ./scripts/bench-quietpass.sh <cell> [<cell> ...]
# Cells are "<scene>-<style>". Re-runnable: combos already in
# bench-log-quiet.csv are skipped.
set -u
cd "$(dirname "$0")/.."

BIN="$PWD/target/release/director"
ROOT="$PWD/renders/bench-coldpreview"
CACHE_ROOT="$ROOT/quiet-cache"
SCENE_ROOT="$ROOT/scenes"
OUT_ROOT="$ROOT/out-quiet"
LOG="$ROOT/bench-log-quiet.csv"
REAL_CACHE="$HOME/.cache/mesa_shader_cache"
export PATH="$HOME/.rust/bin:$PATH"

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
  local start end secs rc nframes load1
  start=$(date +%s.%N)
  MESA_GLSL_CACHE_DIR="$cdir" "$BIN" render "$scene" --preview --out "$out" \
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

[ "$#" -gt 0 ] || { echo "usage: $0 <cell> [<cell> ...]"; exit 1; }
for cell in "$@"; do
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
done

echo "real cache files after: $(real_files)"
echo "log: $LOG"
