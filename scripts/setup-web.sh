#!/usr/bin/env bash
# Loop 11 (web): one-time machine setup for the Director web build.
#
# Installs, idempotently:
#   1. The wasm32-unknown-unknown std library for this VM's standalone
#      Rust 1.99.1 toolchain (rustup is NEVER used here — see
#      scripts/setup.sh for why). Official component tarball for the
#      toolchain's channel date (2026-10-15), installed with its own
#      install.sh --prefix=$HOME/.rust.
#   2. wasm-bindgen-cli 0.2.130, from the local cargo cache if possible
#      (--offline). The CLI version MUST match the wasm-bindgen lib
#      crate in Cargo.toml (0.2.130) exactly.
#
# Then builds the wasm library and generates the JS glue into web/pkg/:
#   ./scripts/setup-web.sh            (setup + build + glue)
#   ./scripts/setup-web.sh --no-build (setup only)
#
# Serve with:  cd web && python3 -m http.server 8000
# Open:        http://localhost:8000/
set -euo pipefail
cd "$(dirname "$0")/.."

export PATH="$HOME/.rust/bin:$HOME/.cargo/bin:$PATH"

RUST_VERSION="1.99.1"
RUST_CHANNEL_DATE="2026-10-15"
STD_TARBALL="rust-std-${RUST_VERSION}-wasm32-unknown-unknown.tar.gz"
STD_URL="https://static.rust-lang.org/dist/${RUST_CHANNEL_DATE}/${STD_TARBALL}"
WASM_BINDGEN_VERSION="0.2.130"

# --- 1. wasm std ------------------------------------------------------------
if [ -d "$HOME/.rust/lib/rustlib/wasm32-unknown-unknown" ]; then
    echo "wasm32-unknown-unknown std already installed — skipping."
else
    echo "== Installing wasm32-unknown-unknown std ($RUST_VERSION) =="
    WORKDIR="$(mktemp -d "$HOME/.director-web-setup-XXXXXX")"
    trap 'rm -rf "$WORKDIR"' EXIT
    curl -sL -o "$WORKDIR/$STD_TARBALL" "$STD_URL"
    tar xzf "$WORKDIR/$STD_TARBALL" -C "$WORKDIR"
    "$WORKDIR/rust-std-${RUST_VERSION}-wasm32-unknown-unknown/install.sh" --prefix="$HOME/.rust"
    trap - EXIT
    rm -rf "$WORKDIR"
    echo "wasm std installed."
fi

# --- 2. wasm-bindgen CLI ----------------------------------------------------
if command -v wasm-bindgen >/dev/null 2>&1 \
    && [ "$(wasm-bindgen --version | awk '{print $2}')" = "$WASM_BINDGEN_VERSION" ]; then
    echo "wasm-bindgen $WASM_BINDGEN_VERSION already installed — skipping."
else
    echo "== Installing wasm-bindgen-cli $WASM_BINDGEN_VERSION =="
    # The crate is in the local cargo cache (it ships in the Bevy dep
    # tree), so --offline normally works; fall back to the network.
    cargo install --offline wasm-bindgen-cli --version "$WASM_BINDGEN_VERSION" \
        || cargo install wasm-bindgen-cli --version "$WASM_BINDGEN_VERSION"
fi

if [ "${1:-}" = "--no-build" ]; then
    echo "setup-web: setup done (--no-build, skipping build)."
    exit 0
fi

# --- 3. Build + glue --------------------------------------------------------
echo "== Building director_web for wasm32-unknown-unknown =="
cargo build --release --target wasm32-unknown-unknown --lib
echo "== Generating JS glue into web/pkg/ =="
wasm-bindgen --target web --out-dir web/pkg \
    target/wasm32-unknown-unknown/release/director_web.wasm
ls -lh web/pkg/
echo "setup-web: done. Serve from the repo root: python3 -m http.server 8000 — preview at http://localhost:8000/web/"
