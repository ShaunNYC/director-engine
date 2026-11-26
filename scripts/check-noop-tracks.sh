#!/usr/bin/env bash
# Regression test for the loop-8 silent no-op tracks.
#
# Root causes (both confirmed by the loop-7 fresh-agent acceptance test and
# reproduced by the loop-8 director on the final accept-a scene):
#  (i)  `apply_timeline` only collected a `camera_look_at` track when its
#       name was exactly "<active camera>_target", and only APPLIED it
#       when a camera_position track was also active — so a look-at track
#       with any other name (or with no position track at all) validated
#       rc=0 and changed zero pixels.
#  (ii) The scalar camera fov track was only applied inside the
#       (position AND look-at) branch, so a scene with a position track
#       but no look-at track validated rc=0 and the fov value (e.g. 90)
#       changed zero pixels.
# The fix wires all three camera properties up independently (position,
# look-at, fov) and rejects at load time every track that still cannot
# take effect (unpaired look-at, unreachable camera_position, duplicate
# scalar per target, key_light scalar with no light, fov outside
# (0, pi) radians, duplicate translation/rotation_euler per target).
#
# Every case below FAILS on the pre-fix binary and PASSES on the fix:
#  - rogue-look:      unpaired look-at behind the camera — pre-fix rc=0,
#    frame-0 hash == orbit pin (bit-identical); post-fix rc=1 (hard error).
#  - sole-look:       a lone look-at track, no position track — pre-fix
#    rc=0, hash == its own base; post-fix rc=0, hash differs (aims).
#  - fov-narrow:      scalar fov 0.6 rad, position track only — pre-fix
#    rc=0, hash == its base; post-fix rc=0, hash differs (narrows).
#  - fov-default:     scalar fov 0.78539816 rad (= the 45-degree default)
#    — hash == base on BOTH binaries; the control proving the track is
#    live (a different value changes pixels, the default value doesn't).
#  - fov-90:          scalar fov 90 (the loop-7 repro value; almost
#    certainly degrees) — pre-fix rc=0, hash == base; post-fix rc=1,
#    fov is in radians, valid range (0, pi).
#  - unreachable-cam: a second camera_position track no cut ever selects
#    — pre-fix rc=0; post-fix rc=1.
#  - dup-scalar:      two scalar tracks on key_light — pre-fix rc=0 (the
#    loser silently does nothing); post-fix rc=1.
#  - no-light-scalar: key_light scalar in a scene with no light — pre-fix
#    rc=0; post-fix rc=1.
#  - dup-translation: two translation tracks on one entity — pre-fix rc=0
#    (the loser silently does nothing); post-fix rc=1.
#  - orbit-pin:       orbit frame-0 raw hash still equals the pinned
#    lavapipe value (the fix changes no shipped scene's pixels).
#
# Passes only if every case behaves as above. Usage:
#   ./scripts/check-noop-tracks.sh
# BIN: set DIRECTOR_BIN to use a different binary (default
# ./target/release/director) — e.g. DIRECTOR_BIN=/tmp/director-prefix
# ./scripts/check-noop-tracks.sh must FAIL (that is the pre-fix check).
set -euo pipefail
cd "$(dirname "$0")/.."

BIN="${DIRECTOR_BIN:-./target/release/director}"
PINNED_ORBIT_F0="4c1a8334f28e6aed5bab6f848333dab4c562f182c3acb035931928b4bba6f515"

TMPD="$(mktemp -d /tmp/director-noop-tracks.XXXXXXXX)"
trap 'rm -rf "$TMPD"' EXIT
# The binary may live outside the repo (DIRECTOR_BIN override): point
# asset lookup at this checkout so pbr/toon renders behave identically.
export CARGO_MANIFEST_DIR="$PWD"

# --- Generate the probe scenes from scenes/orbit.toml (the committed base).
python3 - "$TMPD" <<'PYEOF'
import re, sys
d = sys.argv[1]
orbit = open('scenes/orbit.toml').read()

def strip(text, drop_kinds=(), drop_names=(), drop_cuts=False):
    parts = re.split(r'(?=\[\[track\]\]|\[\[cut\]\])', text)
    out = []
    for p in parts:
        if p.startswith('[[track]]'):
            kind = re.search(r'kind = "([^"]+)"', p)
            name = re.search(r'name = "([^"]+)"', p)
            if kind and kind.group(1) in drop_kinds:
                continue
            if name and name.group(1) in drop_names:
                continue
        if p.startswith('[[cut]]') and drop_cuts:
            continue
        out.append(p)
    return ''.join(out)

def w(name, text):
    open(f'{d}/{name}.toml', 'w').write(text)

# (i) unpaired look-at behind the camera (director's loop-7 repro).
w('rogue-look', orbit + '''
[[track]]
name = "rogue_look"
kind = "camera_look_at"
target = "camera"
[[track.keyframes]]
frame = 0
value = [0.0, 0.0, 50.0]
''')

# (i) sole look-at, no position track at all; plus its control base.
sole_base = strip(orbit, drop_kinds={'camera_position', 'camera_look_at'}, drop_cuts=True)
w('sole-look-base', sole_base)
w('sole-look', sole_base + '''
[[track]]
name = "look"
kind = "camera_look_at"
target = "camera"
[[track.keyframes]]
frame = 0
value = [0.0, 0.0, 50.0]
''')

# (ii) position track only (cam_a) + scalar fov; plus its control base.
fov_base = strip(orbit, drop_kinds={'camera_look_at'}, drop_names={'cam_b'}, drop_cuts=True)
w('fov-base', fov_base)
for tag, val in [('fov-narrow', 0.6), ('fov-default', 0.78539816), ('fov-90', 90)]:
    w(tag, fov_base + f'''
[[track]]
name = "{tag}"
kind = "scalar"
target = "camera"
[[track.keyframes]]
frame = 0
value = {val}
''')

# Unreachable second camera: keep cam_a + cam_b, drop look-ats + cut.
w('unreachable-cam', strip(orbit, drop_kinds={'camera_look_at'}, drop_cuts=True))

# Two scalar tracks on key_light.
w('dup-scalar', orbit + '''
[[track]]
name = "second_swell"
kind = "scalar"
target = "key_light"
[[track.keyframes]]
frame = 0
value = 700.0
''')

# key_light scalar with no light in the scene.
no_light = re.sub(
    r'\[\[light\]\]\nkind = "point"\nposition = \[4\.0, 8\.0, 4\.0\]\nintensity = 600\.0\n',
    '', orbit)
w('no-light-scalar', no_light)

# Two translation tracks on one entity.
w('dup-translation', orbit + '''
[[track]]
name = "cube_slide_again"
kind = "translation"
target = "cube"
[[track.keyframes]]
frame = 0
value = [0.0, 0.5, 0.0]
''')
print("probe scenes generated")
PYEOF

# --- Render helper: prints "<rc> <frame-0 hash or '-'>" for one scene.
run_case() { # $1 = scene name (in $TMPD)
    local scene="$TMPD/$1.toml" out="$TMPD/out-$1" rc=0 hash="-" txt
    if txt="$("$BIN" render "$scene" --frames 1 --out "$out" --pre-roll 0 --hash 2>&1)"; then
        rc=0
    else
        rc=$?
    fi
    hash="$(printf '%s' "$txt" | awk '$1 ~ /frame_000000\.png$/ {print $2}')"
    printf '%s %s\n' "$rc" "${hash:- -}"
    printf '%s' "$txt" > "$TMPD/log-$1.txt"
}

fail() { echo "NOOP-TRACKS FAILED: $*"; exit 1; }

# --- Case results: "rc hash" per scene. orbit-pin renders the committed
# scene, not a probe scene, so it is rendered explicitly here.
ORBIT_RC=0; ORBIT_HASH="-"
if ORBIT_TXT="$("$BIN" render scenes/orbit.toml --frames 1 --out "$TMPD/out-orbit-pin" --pre-roll 0 --hash 2>&1)"; then
    ORBIT_RC=0
else
    ORBIT_RC=$?
fi
ORBIT_HASH="$(printf '%s' "$ORBIT_TXT" | awk '$1 ~ /frame_000000\.png$/ {print $2}')"
ROGUE="$(run_case rogue-look)"
SOLE_BASE="$(run_case sole-look-base)"
SOLE="$(run_case sole-look)"
FOV_BASE="$(run_case fov-base)"
FOV_NARROW="$(run_case fov-narrow)"
FOV_DEFAULT="$(run_case fov-default)"
FOV90="$(run_case fov-90)"
UNREACH="$(run_case unreachable-cam)"
DUPSCALAR="$(run_case dup-scalar)"
NOLIGHT="$(run_case no-light-scalar)"
DUPTRANSL="$(run_case dup-translation)"

rc_of() { printf '%s' "$1" | awk '{print $1}'; }
hash_of() { printf '%s' "$1" | awk '{print $2}'; }

echo "orbit-pin:       rc=$(rc_of "$ORBIT_RC") hash=$(printf '%s' "$ORBIT_HASH")"
echo "rogue-look:      $ROGUE"
echo "sole-look-base:  $SOLE_BASE"
echo "sole-look:       $SOLE"
echo "fov-base:        $FOV_BASE"
echo "fov-narrow:      $FOV_NARROW"
echo "fov-default:     $FOV_DEFAULT"
echo "fov-90:          $FOV90"
echo "unreachable-cam: $UNREACH"
echo "dup-scalar:      $DUPSCALAR"
echo "no-light-scalar: $NOLIGHT"
echo "dup-translation: $DUPTRANSL"

# --- Verdicts.
[ "$ORBIT_RC" = "0" ] || fail "orbit render rc=$ORBIT_RC (see $TMPD/log-orbit-pin.txt)"
[ "$ORBIT_HASH" = "$PINNED_ORBIT_F0" ] || fail "orbit frame 0 hash ${ORBIT_HASH:-<none>} != pinned $PINNED_ORBIT_F0"
[ "$(rc_of "$ROGUE")" != "0" ] || fail "rogue-look validated rc=0 (pre-fix behavior) — hash $(hash_of "$ROGUE")"
[ "$(rc_of "$SOLE_BASE")" = "0" ] || fail "sole-look-base rc=$(rc_of "$SOLE_BASE")"
[ "$(rc_of "$SOLE")" = "0" ] || fail "sole-look rc=$(rc_of "$SOLE")"
[ "$(hash_of "$SOLE")" != "$(hash_of "$SOLE_BASE")" ] || fail "sole-look hash == base hash $(hash_of "$SOLE_BASE") (pre-fix behavior: look-at is a no-op)"
[ "$(rc_of "$FOV_BASE")" = "0" ] || fail "fov-base rc=$(rc_of "$FOV_BASE")"
[ "$(rc_of "$FOV_NARROW")" = "0" ] || fail "fov-narrow rc=$(rc_of "$FOV_NARROW")"
[ "$(hash_of "$FOV_NARROW")" != "$(hash_of "$FOV_BASE")" ] || fail "fov-narrow hash == base hash $(hash_of "$FOV_BASE") (pre-fix behavior: fov is a no-op)"
[ "$(rc_of "$FOV_DEFAULT")" = "0" ] || fail "fov-default rc=$(rc_of "$FOV_DEFAULT")"
[ "$(hash_of "$FOV_DEFAULT")" = "$(hash_of "$FOV_BASE")" ] || fail "fov-default hash $(hash_of "$FOV_DEFAULT") != base hash $(hash_of "$FOV_BASE") (0.78539816 rad must equal the default fov)"
[ "$(rc_of "$FOV90")" != "0" ] || fail "fov-90 validated rc=0 (pre-fix behavior) — hash $(hash_of "$FOV90")"
[ "$(rc_of "$UNREACH")" != "0" ] || fail "unreachable-cam validated rc=0 (pre-fix behavior)"
[ "$(rc_of "$DUPSCALAR")" != "0" ] || fail "dup-scalar validated rc=0 (pre-fix behavior)"
[ "$(rc_of "$NOLIGHT")" != "0" ] || fail "no-light-scalar validated rc=0 (pre-fix behavior)"
[ "$(rc_of "$DUPTRANSL")" != "0" ] || fail "dup-translation validated rc=0 (pre-fix behavior)"

echo "NOOP-TRACKS OK: look-at + fov tracks take effect (sole-look $(hash_of "$SOLE_BASE") -> $(hash_of "$SOLE"); fov-narrow $(hash_of "$FOV_BASE") -> $(hash_of "$FOV_NARROW")); dead tracks fail loudly; orbit pin holds"
