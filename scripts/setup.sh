#!/usr/bin/env bash
# Director environment setup — reproduces the working dev/render environment
# from a bare VM with no manual steps. Idempotent: a second run skips every
# step that is already satisfied (no reinstall spam; cargo just reports
# "Finished" and the smoke render re-runs as the verification step).
#
# What it does:
#   1. Rust 1.99.1 at $HOME/.rust/bin — standalone toolchain tarball.
#      rustup is NEVER used here: rustup-init restores file ownership on
#      extraction and this VM's overlayfs rejects chown ("Operation not
#      permitted"), so rustup fails. The tarball + install.sh path works.
#   2. mesa-vulkan-drivers 25.2.8 via direct .deb + dpkg -i, then verifies
#      the lavapipe ICD + library exist. apt-get update is NEVER relied on:
#      it hung >12 min on the azure/cogent mirrors.
#   3. ffmpeg/ffprobe presence check (fails with an actionable message).
#   4. cargo build --release (CARGO_BUILD_JOBS=2, PATH including $HOME/.rust/bin).
#      Release is the default render binary: ~4x faster than debug on this VM
#      (measured 2026-11-08: orbit 48f 18.25 s -> 4.39 s, 720p 27.10 s -> 6.78 s);
#      debug stays available via plain `cargo build` for iteration.
#   5. 6-frame orbit smoke render; frame 0 raw-pixel SHA-256 must equal the
#      pinned lavapipe value (hashes are driver-dependent).
#
# Usage: ./scripts/setup.sh   (safe to run from any directory)
set -euo pipefail
cd "$(dirname "$0")/.."

# Linux x86_64 only: every install step below is a Linux artifact (the
# x86_64-unknown-linux-gnu toolchain tarball, an Ubuntu .deb + dpkg).
# On any other host, stop before downloading anything and print the
# native steps instead (docs/real-gpu-test.md).
if [ "$(uname -s)" != "Linux" ] || [ "$(uname -m)" != "x86_64" ]; then
    echo "setup: this script supports Linux x86_64 only (found $(uname -s) $(uname -m))."
    echo "On macOS / Windows no Vulkan driver is needed (wgpu uses Metal / DirectX 12). Instead:"
    echo "  rustup toolchain install 1.99.1 && rustup override set 1.99.1"
    echo "  cargo build --release && ./target/release/director doctor"
    exit 1
fi

RUST_VERSION="1.99.1"
RUST_CHANNEL_DATE="2026-10-15"
RUST_TARBALL="rust-${RUST_VERSION}-x86_64-unknown-linux-gnu.tar.gz"
RUST_URL="https://static.rust-lang.org/dist/${RUST_CHANNEL_DATE}/${RUST_TARBALL}"

MESA_VERSION="25.2.8-0ubuntu0.24.04.4"
MESA_DEB="mesa-vulkan-drivers_${MESA_VERSION}_amd64.deb"
MESA_URL="http://archive.ubuntu.com/ubuntu/pool/main/m/mesa/${MESA_DEB}"

# Pinned determinism: orbit scene, lavapipe, frame 0 raw-pixel SHA-256.
# The pin is host-bound (lavapipe compiles shaders for the host CPU), so it
# is only enforced on the reference host CPU (docs/reference-host.md).
PINNED_FRAME0="4c1a8334f28e6aed5bab6f848333dab4c562f182c3acb035931928b4bba6f515"
REFERENCE_CPU="AMD EPYC 9D25"

ICD_JSON="/usr/share/vulkan/icd.d/lvp_icd.json"
LVP_LIB="/usr/lib/x86_64-linux-gnu/libvulkan_lvp.so"

# Download/work dir: under $HOME, NOT /tmp — /tmp is a 512 MB tmpfs on this
# VM and has filled up during builds before. Removed on exit.
WORKDIR="$(mktemp -d "$HOME/.director-setup-XXXXXX")"
trap 'rm -rf "$WORKDIR"' EXIT

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || {
        echo "setup: missing required command '$1' — install it, then re-run ./scripts/setup.sh"
        exit 1
    }
}

# --- 1. Rust toolchain -------------------------------------------------------
echo "== Rust toolchain =="
if [ -x "$HOME/.rust/bin/cargo" ] \
    && [ "$("$HOME/.rust/bin/cargo" --version 2>/dev/null | awk '{print $2}')" = "$RUST_VERSION" ]; then
    echo "Rust $RUST_VERSION already installed at \$HOME/.rust/bin — skipping."
else
    need_cmd curl
    echo "Installing Rust $RUST_VERSION from the standalone tarball:"
    echo "  $RUST_URL"
    echo "  (rustup is deliberately NOT used: it fails on this VM's overlayfs chown.)"
    curl -fsSL -o "$WORKDIR/$RUST_TARBALL" "$RUST_URL"
    tar -xzf "$WORKDIR/$RUST_TARBALL" -C "$WORKDIR" --no-same-owner --no-same-permissions
    "$WORKDIR/rust-${RUST_VERSION}-x86_64-unknown-linux-gnu/install.sh" --prefix="$HOME/.rust"
    "$HOME/.rust/bin/cargo" --version
    "$HOME/.rust/bin/rustc" --version
fi

# --- 2. lavapipe (mesa-vulkan-drivers) ----------------------------------------
echo "== lavapipe (mesa-vulkan-drivers) =="
# Any Ubuntu revision of upstream Mesa 25.2.8 is accepted: the revision suffix
# (-0ubuntu0.24.04.N) changes when Ubuntu republishes, and old .debs are pulled
# from the archive (the .4 URL returned 404 on 2026-11-21).
MESA_UPSTREAM="${MESA_VERSION%%-*}"
if dpkg-query -W -f='${Status} ${Version}\n' mesa-vulkan-drivers 2>/dev/null \
        | grep -q "^install ok installed ${MESA_UPSTREAM}-" \
    && [ -f "$ICD_JSON" ] && [ -f "$LVP_LIB" ]; then
    echo "mesa-vulkan-drivers $MESA_VERSION already installed — skipping."
else
    need_cmd curl
    if [ "$(id -u)" -ne 0 ]; then
        if command -v sudo >/dev/null 2>&1; then SUDO="sudo"; else
            echo "setup: need root to install mesa-vulkan-drivers — re-run as root or with sudo"
            exit 1
        fi
    else
        SUDO=""
    fi
    echo "Installing mesa-vulkan-drivers $MESA_VERSION via direct .deb:"
    echo "  $MESA_URL"
    echo "  (apt-get update is deliberately NOT used: it hung >12 min on the mirrors.)"
    if curl -fsSL -o "$WORKDIR/$MESA_DEB" "$MESA_URL"; then
        $SUDO dpkg -i "$WORKDIR/$MESA_DEB"
    else
        # The pinned revision is gone from the archive: fall back to apt, but
        # only to a revision of the same upstream Mesa version.
        APT_MESA="$(apt-cache madison mesa-vulkan-drivers 2>/dev/null \
            | awk -F'|' '{gsub(/ /, "", $2); print $2}' \
            | grep "^${MESA_UPSTREAM}-" | head -n 1 || true)"
        if [ -z "$APT_MESA" ]; then
            echo "setup: $MESA_URL is unavailable and apt offers no mesa-vulkan-drivers ${MESA_UPSTREAM}-*"
            echo "  (run 'sudo apt-get update' and re-run, or fetch a ${MESA_UPSTREAM} .deb by hand)"
            exit 1
        fi
        echo "  pinned .deb unavailable; installing mesa-vulkan-drivers=$APT_MESA via apt"
        $SUDO apt-get install -y "mesa-vulkan-drivers=$APT_MESA"
    fi
fi
if [ -f "$ICD_JSON" ] && [ -f "$LVP_LIB" ]; then
    echo "lavapipe OK: $ICD_JSON + $LVP_LIB present."
else
    echo "setup: lavapipe install did not produce $ICD_JSON and $LVP_LIB — aborting."
    exit 1
fi

# --- 3. ffmpeg / ffprobe ------------------------------------------------------
echo "== ffmpeg / ffprobe =="
for tool in ffmpeg ffprobe; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "setup: '$tool' is missing. Install it, then re-run ./scripts/setup.sh"
        echo "  e.g. sudo apt-get install -y ffmpeg"
        echo "  (if apt is slow, fetch the ffmpeg .deb directly the same way as mesa-vulkan-drivers above)"
        exit 1
    fi
done
echo "ffmpeg/ffprobe OK: $(command -v ffmpeg), $(command -v ffprobe)"

# --- 4. Build -----------------------------------------------------------------
echo "== cargo build --release =="
export PATH="$HOME/.rust/bin:$PATH"
export CARGO_BUILD_JOBS=2
cargo build --release

# --- 5. Smoke render + pinned-hash check --------------------------------------
echo "== smoke render (orbit, 6 frames) =="
./target/release/director render scenes/orbit.toml --frames 6 --out renders/setup-check --hash \
    > "$WORKDIR/smoke-hash.txt"
cat "$WORKDIR/smoke-hash.txt"
FRAME0="$(awk '$1 ~ /frame_000000\.png$/ {print $2}' "$WORKDIR/smoke-hash.txt")"
HOST_CPU="$(awk -F': *' '/^model name/ {print $2; exit}' /proc/cpuinfo 2>/dev/null || true)"
if [ -z "$FRAME0" ]; then
    echo "setup: FAIL — the smoke render printed no frame 0 hash"
    exit 1
elif [ "$FRAME0" = "$PINNED_FRAME0" ]; then
    echo "setup: OK — frame 0 raw hash matches pinned $PINNED_FRAME0"
elif [[ "$HOST_CPU" == *"$REFERENCE_CPU"* ]]; then
    echo "setup: FAIL — frame 0 raw hash $FRAME0 != pinned $PINNED_FRAME0"
    echo "  (this is the reference host CPU, $REFERENCE_CPU, so the pin must match)"
    exit 1
else
    echo "setup: WARN — frame 0 raw hash $FRAME0 != pinned $PINNED_FRAME0"
    echo "  This host's CPU (${HOST_CPU:-unknown}) is not the reference host CPU"
    echo "  ($REFERENCE_CPU). Pinned hashes are host-bound: lavapipe compiles"
    echo "  shaders for the host CPU, so a different CPU renders different raw"
    echo "  pixels. This is not a failure; see docs/reference-host.md. To check"
    echo "  determinism on this host, run scripts/check-determinism.sh."
fi
echo "setup: all done."
