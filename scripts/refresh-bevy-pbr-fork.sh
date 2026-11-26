#!/usr/bin/env bash
# Maintain the vendored bevy_pbr fork (vendor/bevy_pbr) as
# "registry crate + one patch file", so the fork can be checked for drift
# and re-created on a new Bevy version without hand-copying hunks.
#
# The fork delta lives in vendor/bevy_pbr-fork/:
#   bevy_pbr.patch   the complete diff (registry crate -> vendor/bevy_pbr),
#                    applied with `patch -p1 --fuzz=0`
#   upstream.sha256  sha256 of every file of the pristine registry crate,
#                    used by the offline check
#   BASE             base version and the .crate sha256 (crates.io checksum)
# vendor/bevy_pbr/FORK.md is the only file in vendor/bevy_pbr that is not
# registry + patch; every command below ignores it and keeps it.
#
# Usage:
#   scripts/refresh-bevy-pbr-fork.sh check
#       Fetch the BASE registry crate (checksum-verified), check the
#       manifest against it, apply the patch to a fresh copy and require the
#       result to equal vendor/bevy_pbr exactly. Exit 1 on any difference.
#   scripts/refresh-bevy-pbr-fork.sh check --offline
#       No network: reverse-apply the patch to a copy of vendor/bevy_pbr and
#       require the result to match upstream.sha256 exactly.
#   scripts/refresh-bevy-pbr-fork.sh rebuild [VERSION]
#       Re-create the tree from the registry crate VERSION (default: BASE
#       version) plus the patch, in a scratch directory. For the BASE version
#       the result must equal the committed tree (nothing is written). For a
#       new version the scratch tree replaces vendor/bevy_pbr only after the
#       patch applied cleanly; the patch, manifest and BASE are then
#       regenerated for the new version. Any rejected hunk aborts with the
#       rejects printed and vendor/bevy_pbr untouched; the half-patched tree
#       is kept in target/bevy_pbr-fork-rebase/ for a hand rebase.
#   scripts/refresh-bevy-pbr-fork.sh adopt VERSION TREE
#       After fixing the rejected hunks in TREE by hand: regenerate the patch
#       from registry VERSION to TREE, check that it rebuilds TREE exactly,
#       and swap it in as rebuild does.
#   scripts/refresh-bevy-pbr-fork.sh write-patch
#       After deliberately editing vendor/bevy_pbr: regenerate bevy_pbr.patch
#       from the BASE registry crate and the edited tree.
#
# The crate is taken from $BEVY_PBR_CRATE (a path to a .crate file), else
# from the cargo registry cache, else downloaded from static.crates.io. It is
# always verified against the expected sha256 before use.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VENDOR="$ROOT/vendor/bevy_pbr"
FORKDIR="$ROOT/vendor/bevy_pbr-fork"
PATCH="$FORKDIR/bevy_pbr.patch"
MANIFEST="$FORKDIR/upstream.sha256"
BASE="$FORKDIR/BASE"

die() { echo "refresh-bevy-pbr-fork: error: $*" >&2; exit 1; }
note() { echo "refresh-bevy-pbr-fork: $*"; }

for tool in patch sha256sum tar git; do
    command -v "$tool" >/dev/null || die "$tool not found"
done
[ -f "$PATCH" ] || die "missing $PATCH"
[ -f "$MANIFEST" ] || die "missing $MANIFEST"
[ -f "$BASE" ] || die "missing $BASE"
[ -d "$VENDOR" ] || die "missing $VENDOR"

base_field() { awk -v k="$1" '$1 == k { print $2 }' "$BASE"; }
BASE_VERSION="$(base_field version)"
BASE_SHA256="$(base_field sha256)"
[ -n "$BASE_VERSION" ] && [ -n "$BASE_SHA256" ] || die "$BASE must hold 'version <v>' and 'sha256 <hex>' lines"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/bevy-pbr-fork.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

# sha256 of every file under $1 except a top-level FORK.md, as relative
# paths in byte order (stable across machines and locales).
manifest_of() {
    (cd "$1" && find . -type f ! -path ./FORK.md -print0 | LC_ALL=C sort -z | xargs -0 sha256sum)
}

# Expected .crate sha256 for a version: BASE for the base version, else the
# crates.io sparse index entry.
expected_sha256() {
    local version="$1"
    if [ "$version" = "$BASE_VERSION" ]; then
        echo "$BASE_SHA256"
        return
    fi
    command -v curl >/dev/null || die "curl not found (needed to read the crates.io index for $version)"
    curl -fsSL https://index.crates.io/be/vy/bevy_pbr | python3 -c '
import json, sys
want = sys.argv[1]
for line in sys.stdin:
    entry = json.loads(line)
    if entry["vers"] == want:
        print(entry["cksum"])
        break
else:
    sys.exit("bevy_pbr " + want + " is not in the crates.io index")
' "$version"
}

# Unpack the verified registry crate for $1 into $2/bevy_pbr-$1.
fetch_crate() {
    local version="$1" dest="$2" crate="$WORK/bevy_pbr-$1.crate" want got cached
    want="$(expected_sha256 "$version")"
    cached="$(ls "${CARGO_HOME:-$HOME/.cargo}"/registry/cache/*/"bevy_pbr-$version.crate" 2>/dev/null | head -n 1 || true)"
    if [ -n "${BEVY_PBR_CRATE:-}" ]; then
        cp "$BEVY_PBR_CRATE" "$crate"
    elif [ -n "$cached" ]; then
        cp "$cached" "$crate"
    else
        command -v curl >/dev/null || die "curl not found and bevy_pbr-$version.crate is not cached; set BEVY_PBR_CRATE"
        curl -fsSL -o "$crate" "https://static.crates.io/crates/bevy_pbr/bevy_pbr-$version.crate" \
            || die "download of bevy_pbr-$version.crate failed (offline? use 'check --offline' or set BEVY_PBR_CRATE)"
    fi
    got="$(sha256sum "$crate" | awk '{ print $1 }')"
    [ "$got" = "$want" ] || die "bevy_pbr-$version.crate sha256 $got, expected $want"
    mkdir -p "$dest"
    tar -xzf "$crate" -C "$dest"
    [ -d "$dest/bevy_pbr-$version" ] || die "crate did not unpack to bevy_pbr-$version/"
}

# Apply the patch to tree $1 (strict: no fuzz). On failure print patch's
# output and every rejected hunk, keep the half-patched tree in $2 (if
# given) for a hand rebase, then exit 1.
apply_patch() {
    local tree="$1" keep="${2:-}" log="$WORK/patch.log" rej="$WORK/rejects.rej"
    if ! patch -d "$tree" -p1 --fuzz=0 --forward --batch --no-backup-if-mismatch \
            -r "$rej" < "$PATCH" > "$log" 2>&1; then
        cat "$log" >&2
        if [ -s "$rej" ]; then
            echo "---- rejected hunks ----" >&2
            cat "$rej" >&2
        fi
        if [ -n "$keep" ]; then
            rm -rf "$keep"
            mkdir -p "$(dirname "$keep")"
            cp -a "$tree" "$keep"
            [ -s "$rej" ] && cp "$rej" "$keep.rej"
            echo "refresh-bevy-pbr-fork: the half-patched tree is kept in $keep (rejects in $keep.rej)." >&2
            echo "refresh-bevy-pbr-fork: apply the rejected hunks there by hand (vendor/bevy_pbr/FORK.md section 2), then run: $0 adopt <version> $keep" >&2
        fi
        die "the fork patch does not apply to $(basename "$tree"); vendor/bevy_pbr is unchanged."
    fi
    if grep -q "offset" "$log"; then
        note "patch applied with line offsets:"
        sed 's/^/    /' "$log"
    fi
}

# Require trees $1 and $2 to be identical, ignoring a top-level FORK.md.
same_tree() {
    local out="$WORK/tree.diff"
    if ! diff -r --exclude=FORK.md "$1" "$2" > "$out" 2>&1; then
        cat "$out" >&2
        return 1
    fi
}

make_patch() {
    local upstream="$1" tree="$2" out="$3" rc=0
    rm -rf "$WORK/a" "$WORK/b"
    cp -a "$upstream" "$WORK/a"
    cp -a "$tree" "$WORK/b"
    rm -f "$WORK/b/FORK.md"
    # Paths come out as a/<file> and b/<file>, for patch -p1.
    (cd "$WORK" && git -c core.quotepath=off diff --no-index --no-color --no-ext-diff \
        --no-renames --diff-algorithm=myers -U3 --src-prefix= --dst-prefix= a b) > "$out" || rc=$?
    rm -rf "$WORK/a" "$WORK/b"
    [ "$rc" -le 1 ] || die "git diff failed"
}

# Replace vendor/bevy_pbr with tree $3 (bevy_pbr $1, pristine copy in $2),
# keeping FORK.md, and regenerate the patch, manifest and BASE.
swap_in() {
    local version="$1" pristine="$2" tree="$3" want
    want="$(expected_sha256 "$version")"
    cp "$VENDOR/FORK.md" "$WORK/FORK.md"
    make_patch "$pristine" "$tree" "$WORK/new.patch"
    manifest_of "$pristine" > "$WORK/new.manifest"
    # Swap in only now that everything succeeded.
    rm -rf "$VENDOR"
    cp -a "$tree" "$VENDOR"
    cp "$WORK/FORK.md" "$VENDOR/FORK.md"
    cp "$WORK/new.patch" "$PATCH"
    cp "$WORK/new.manifest" "$MANIFEST"
    printf 'version %s\nsha256 %s\n' "$version" "$want" > "$BASE"
    note "vendor/bevy_pbr is now bevy_pbr $version + the fork patch; patch, manifest and BASE regenerated."
    note "next: bump bevy in Cargo.toml, build, run the checks in vendor/bevy_pbr/FORK.md section 5, update FORK.md."
}

cmd="${1:-check}"
case "$cmd" in
check)
    if [ "${2:-}" = "--offline" ]; then
        mkdir -p "$WORK/tree"
        cp -a "$VENDOR/." "$WORK/tree"
        rm -f "$WORK/tree/FORK.md"
        if ! patch -d "$WORK/tree" -p1 -R --fuzz=0 --batch --no-backup-if-mismatch \
                -r "$WORK/rejects.rej" < "$PATCH" > "$WORK/patch.log" 2>&1; then
            cat "$WORK/patch.log" >&2
            [ -s "$WORK/rejects.rej" ] && cat "$WORK/rejects.rej" >&2
            die "DRIFT: vendor/bevy_pbr no longer contains the fork patch (reverse apply failed)"
        fi
        manifest_of "$WORK/tree" > "$WORK/manifest"
        if ! diff -u "$MANIFEST" "$WORK/manifest" >&2; then
            die "DRIFT: vendor/bevy_pbr minus the fork patch is not the pristine bevy_pbr $BASE_VERSION (see the manifest diff above)"
        fi
        note "OK (offline): vendor/bevy_pbr == bevy_pbr $BASE_VERSION (manifest) + bevy_pbr.patch"
    else
        fetch_crate "$BASE_VERSION" "$WORK/reg"
        up="$WORK/reg/bevy_pbr-$BASE_VERSION"
        manifest_of "$up" > "$WORK/manifest"
        diff -u "$MANIFEST" "$WORK/manifest" >&2 \
            || die "upstream.sha256 does not describe the registry crate bevy_pbr $BASE_VERSION"
        apply_patch "$up"
        same_tree "$up" "$VENDOR" \
            || die "DRIFT: vendor/bevy_pbr differs from registry bevy_pbr $BASE_VERSION + bevy_pbr.patch (see the diff above)"
        note "OK: vendor/bevy_pbr == registry bevy_pbr $BASE_VERSION (sha256 $BASE_SHA256) + bevy_pbr.patch"
    fi
    ;;
rebuild)
    version="${2:-$BASE_VERSION}"
    fetch_crate "$version" "$WORK/reg"
    new="$WORK/reg/bevy_pbr-$version"
    cp -a "$new" "$WORK/pristine"
    if [ "$version" = "$BASE_VERSION" ]; then
        apply_patch "$new"
        same_tree "$new" "$VENDOR" \
            || die "rebuilt tree differs from the committed vendor/bevy_pbr (see the diff above)"
        note "OK: rebuilt bevy_pbr $version + patch is identical to the committed vendor/bevy_pbr; nothing written"
        exit 0
    fi
    apply_patch "$new" "$ROOT/target/bevy_pbr-fork-rebase/bevy_pbr-$version"
    swap_in "$version" "$WORK/pristine" "$new"
    ;;
adopt)
    # Take a tree whose rejected hunks were fixed by hand (see rebuild).
    version="${2:-}"; tree="${3:-}"
    [ -n "$version" ] && [ -d "$tree" ] || die "usage: $0 adopt <version> <tree>"
    [ "$version" != "$BASE_VERSION" ] || die "adopt is for a new version; $version is already the base"
    leftovers="$(find "$tree" -name '*.rej' | head -n 5)"
    [ -z "$leftovers" ] || die "the tree still holds .rej files: $leftovers"
    fetch_crate "$version" "$WORK/reg"
    pristine="$WORK/reg/bevy_pbr-$version"
    make_patch "$pristine" "$tree" "$WORK/adopt.patch"
    # Round trip: the regenerated patch must rebuild the tree exactly.
    cp -a "$pristine" "$WORK/roundtrip"
    patch -d "$WORK/roundtrip" -p1 --fuzz=0 --batch --no-backup-if-mismatch < "$WORK/adopt.patch" > /dev/null \
        || die "the regenerated patch does not apply to the pristine crate"
    same_tree "$WORK/roundtrip" "$tree" || die "the regenerated patch does not rebuild $tree"
    cp "$WORK/adopt.patch" "$PATCH"
    swap_in "$version" "$pristine" "$WORK/roundtrip"
    ;;
write-patch)
    fetch_crate "$BASE_VERSION" "$WORK/reg"
    up="$WORK/reg/bevy_pbr-$BASE_VERSION"
    manifest_of "$up" > "$WORK/manifest"
    diff -u "$MANIFEST" "$WORK/manifest" >&2 \
        || die "upstream.sha256 does not describe the registry crate bevy_pbr $BASE_VERSION"
    make_patch "$up" "$VENDOR" "$WORK/new.patch"
    cp "$WORK/new.patch" "$PATCH"
    note "wrote $PATCH ($(grep -c '' "$PATCH") lines)"
    ;;
*)
    die "unknown command '$cmd' (check [--offline] | rebuild [VERSION] | adopt VERSION TREE | write-patch)"
    ;;
esac
