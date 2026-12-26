#!/usr/bin/env bash
# Build the browser (WebAssembly + WebGPU) version into dist_web/.
set -euo pipefail
cd "$(dirname "$0")/.."

wanted=$(sed -n 's/^wasm-bindgen = "=\(.*\)"$/\1/p' Cargo.toml)
if [ "$(wasm-bindgen --version 2>/dev/null)" != "wasm-bindgen $wanted" ]; then
  echo "error: needs the matching CLI: cargo install wasm-bindgen-cli --version $wanted --locked" >&2
  exit 1
fi

# A cargo from Homebrew or a distro often lacks the wasm target; prefer rustup's in that case.
if [ ! -d "$(rustc --print sysroot 2>/dev/null)/lib/rustlib/wasm32-unknown-unknown" ]; then
  PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
fi

cargo build --target wasm32-unknown-unknown --release --lib --locked
rm -rf dist_web
mkdir -p dist_web
wasm-bindgen --target web --no-typescript --out-dir dist_web/pkg target/wasm32-unknown-unknown/release/survive.wasm
cp web/play.html dist_web/index.html
cp web/hud.css web/hud.js web/web_audio.js dist_web/
cp -R assets dist_web/
echo "built dist_web/ - try: python3 -m http.server 8080 --directory dist_web"
