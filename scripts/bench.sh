#!/usr/bin/env bash
# bench.sh — repeatable benchmark driver for Director performance work.
# Usage:
#   ./scripts/bench.sh render <scene> <frames> <out> [extra render args...]
#       Timed render; prints wall seconds + s/frame (and frame count).
#   ./scripts/bench.sh shard-check <full-dir> <shard-dir> [<shard-dir>...]
#       Verifies every frame in each shard dir is byte-identical to the
#       same-named frame in the full render dir. Exit 0 iff all match.
#   ./scripts/bench.sh preview5
#       5 consecutive --preview 48-frame orbit runs; prints each wall time
#       and whether all 5 are under the 10 s bar.
#   ./scripts/bench.sh encode <png-path> [reps]
#       PNG-encode timing via the standalone probe (same `image` 0.25
#       encoder as the engine). Probe lives at
#       ~/workspace/png-encode-probe (kept out of this repo on purpose:
#       it is a measurement scratch tool, not engine code).
# All timings are wall-clock on this VM (lavapipe, 4 CPU). Re-run when
# another engineer is rendering/building and the numbers will be
# contention-polluted — note that next to the result, don't hide it.
set -u
cd "$(dirname "$0")/.."
BIN="${BIN:-./target/release/director}"

cmd_render() {
    local scene="$1" frames="$2" out="$3"; shift 3
    local start end wall n
    start=$(date +%s.%N)
    "$BIN" render "$scene" --frames "$frames" --out "$out" "$@"
    local rc=$?
    end=$(date +%s.%N)
    n=$(ls "$out"/frame_*.png 2>/dev/null | wc -l)
    wall=$(awk -v s="$start" -v e="$end" 'BEGIN { printf "%.2f", e - s }')
    echo "bench render: scene=$scene frames=$frames out=$out rc=$rc wall=${wall}s saved=$n s/frame=$(awk -v w="$wall" -v f="$frames" 'BEGIN { printf "%.3f", w / f }')"
    return $rc
}

cmd_shard_check() {
    local full="$1"; shift
    local fail=0
    for shard in "$@"; do
        for f in "$shard"/frame_*.png; do
            [ -e "$f" ] || continue
            local base
            base=$(basename "$f")
            if [ ! -f "$full/$base" ]; then
                echo "MISSING in full render: $base (shard $shard)"; fail=1
            elif ! cmp -s "$f" "$full/$base"; then
                echo "DIFFERS from full render: $base (shard $shard)"; fail=1
            fi
        done
        echo "shard-check: $shard vs $full: $(ls "$shard"/frame_*.png | wc -l) frames compared"
    done
    if [ "$fail" -eq 0 ]; then echo "SHARD-CHECK OK: all shard frames byte-identical to full render"; else echo "SHARD-CHECK FAILED"; fi
    return $fail
}

cmd_preview5() {
    local i wall pass=0
    for i in 1 2 3 4 5; do
        local start end
        start=$(date +%s.%N)
        "$BIN" render scenes/orbit.toml --frames 48 --out "renders/bench-preview-$i" --preview >/dev/null
        end=$(date +%s.%N)
        wall=$(awk -v s="$start" -v e="$end" 'BEGIN { printf "%.2f", e - s }')
        local verdict=FAIL
        if awk -v w="$wall" 'BEGIN { exit !(w < 10) }'; then verdict=PASS; pass=$((pass + 1)); fi
        echo "preview run $i: ${wall}s (frames: $(ls renders/bench-preview-$i/frame_*.png | wc -l)) [$verdict vs 10s bar]"
    done
    echo "preview5: $pass/5 under 10 s"
    [ "$pass" -eq 5 ]
}

case "${1:-}" in
    render) shift; cmd_render "$@" ;;
    shard-check) shift; cmd_shard_check "$@" ;;
    preview5) cmd_preview5 ;;
    encode)
        PROBE="$HOME/workspace/png-encode-probe/target/release/png-encode-probe"
        if [ ! -x "$PROBE" ]; then echo "encode probe not built: $PROBE (an external PNG-encode benchmark, not part of this repo)"; exit 1; fi
        "$PROBE" "$2" "${3:-30}"
        ;;
    *) echo "usage: $0 {render <scene> <frames> <out> [args...] | shard-check <full> <shard>... | preview5 | encode <png> [reps]}"; exit 1 ;;
esac
