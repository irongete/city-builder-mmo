#!/usr/bin/env sh
# Compiles the web client to wasm and generates web/pkg. Requires:
#   rustup target add wasm32-unknown-unknown
#   cargo install wasm-bindgen-cli --version 0.2.130
set -e
cd "$(dirname "$0")/.."
cargo build -p client --release --target wasm32-unknown-unknown
wasm-bindgen --target web --no-typescript --out-dir web/pkg \
  target/wasm32-unknown-unknown/release/client.wasm
ls -la web/pkg
