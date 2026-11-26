#!/usr/bin/env bash
# Fetch the glTF sample models that the tests and scenes reference into
# assets/models/ (ignored by git: models are never committed).
#
# Source: KhronosGroup/glTF-Sample-Assets at a pinned commit (COMMIT
# below; license rules in docs/models.md). Every file is checked against a
# pinned SHA-256; any mismatch is a hard failure (exit 1) and the bad
# file is not installed.
#
# Idempotent: a model already present with the right hash is left alone
# and nothing is downloaded for it. A present file with a wrong hash is
# downloaded again and replaced only if the new download verifies.
#
# Usage:
#   ./scripts/fetch-models.sh           download what is missing, verify all
#   ./scripts/fetch-models.sh --check   verify only, no network (exit 1 if
#                                       any model is missing or wrong)
#
# Licenses: see ATTRIBUTION.md (the list below must stay in step with it).
set -euo pipefail
cd "$(dirname "$0")/.."

COMMIT="8f492390ddc7a2ae221a1369ef560589cf8c70fb"
BASE="https://raw.githubusercontent.com/KhronosGroup/glTF-Sample-Assets/${COMMIT}/Models"
DEST="assets/models"

# name  sha256  bytes  (role)
MODELS=(
    "Box ed52f7192b8311d700ac0ce80644e3852cd01537e4d62241b9acba023da3d54e 1664"                  # static, untextured
    "Avocado ccc9c3ce56423720b09399c2351537207cd5a65f859f9e6e2f30922762f3abd4 8110040"           # static, textured
    "BoomBox f8b918445ebdd006768232205a62f5182d2208ca57f84c6ccc084943c0bc8f15 10614184"          # static, full PBR textures
    "Fox d97044e701822bac5a62696459b27d7b375aada5de8574ed4362edbba94771f7 162852"                # skinned + 3 clips
    "CesiumMan b7001eaeea8254bd44773bcd247e78696d94169388fbb2a1800fc69434e777d9 438044"          # skinned + 1 unnamed clip
    "AnimatedMorphCube 214ee56160a50dbf22543a1d66dbf860986e87f0efac3d89feac1359d0e6aeab 6752"    # 2 morph targets + weights clip
    # WP-B2 (material extensions; all OPAQUE, no extension textures the
    # engine leaves unread):
    "CompareClearcoat 9dc6879f797c7dd9dd1322dc6a392ff66952855f329ac5239b9c58a68f804a88 193920"   # KHR_materials_clearcoat + ior
    "CompareEmissiveStrength e40d8e1d98345ae16211814bab097307c8710f1ae4f9399fe14e01049f3e7bd8 111796"  # KHR_materials_emissive_strength
    "IORTestGrid 863cf24d0e48892ec830a7c712e4eb8bf5c0fd6cc2ae2f34d213b216f0bd6c12 2628524"        # transmission + volume + specular + ior
    "AnisotropyStrengthTest 306321ff8214727b145188ceb56d96d2882b393d0b596fa089fd20b07e959834 94444"  # KHR_materials_anisotropy (has TANGENT)
    # WP-E (characters):
    "MorphStressTest 005f1d9dd938c553a506d6bf3d21830fc3f2ec3a199d9332e9a625baf7342bef 575900"     # 8 named morph targets, 3 weight clips
    "RiggedSimple 3a79dabb67bb0cd598a18d08b954d9d357c27c30672f82ef5d3f4e7fe6ca3401 15104"          # 2-bone skin ("Bone", "Bone.001"), 1 unnamed clip
)

CHECK_ONLY=0
case "${1:-}" in
    "") ;;
    --check) CHECK_ONLY=1 ;;
    *) echo "usage: $0 [--check]" >&2; exit 2 ;;
esac

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

mkdir -p "$DEST"
failed=0
for entry in "${MODELS[@]}"; do
    read -r name want size <<<"$entry"
    file="$DEST/$name.glb"
    if [ -f "$file" ] && [ "$(sha256_of "$file")" = "$want" ]; then
        echo "ok       $file"
        continue
    fi
    if [ "$CHECK_ONLY" = 1 ]; then
        if [ -f "$file" ]; then
            echo "MISMATCH $file (sha256 $(sha256_of "$file"), want $want)" >&2
        else
            echo "MISSING  $file (run ./scripts/fetch-models.sh)" >&2
        fi
        failed=1
        continue
    fi
    tmp="$file.part"
    url="$BASE/$name/glTF-Binary/$name.glb"
    if ! curl -fsSL --retry 3 -o "$tmp" "$url"; then
        echo "FAILED   $file (download error: $url)" >&2
        rm -f "$tmp"
        failed=1
        continue
    fi
    got="$(sha256_of "$tmp")"
    if [ "$got" != "$want" ]; then
        echo "MISMATCH $file (downloaded sha256 $got, want $want; $(wc -c <"$tmp") bytes, want $size)" >&2
        rm -f "$tmp"
        failed=1
        continue
    fi
    mv -f "$tmp" "$file"
    echo "fetched  $file"
done

if [ "$failed" != 0 ]; then
    echo "fetch-models: FAILED (see above)" >&2
    exit 1
fi
echo "fetch-models: all ${#MODELS[@]} models present and verified (glTF-Sample-Assets ${COMMIT:0:12})"
