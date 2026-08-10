#!/usr/bin/env bash
set -euo pipefail

cargo build --release --target wasm32-unknown-unknown
rm -rf pkg
wasm-bindgen target/wasm32-unknown-unknown/release/wasm_audio_tool.wasm --target web --out-dir pkg --out-name wasm_audio_tool
