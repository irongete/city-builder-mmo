#!/usr/bin/env sh
# Compila el cliente 3D (Bevy) a wasm y genera web/pkg3d. Necesita:
#   rustup target add wasm32-unknown-unknown
#   cargo install wasm-bindgen-cli --version 0.2.130
# Opcional: wasm-opt (binaryen) reduce bastante el tamaño si está instalado.
set -e
cd "$(dirname "$0")/.."
cargo build -p client3d --profile web --target wasm32-unknown-unknown
wasm-bindgen --target web --no-typescript --out-dir web/pkg3d \
  target/wasm32-unknown-unknown/web/client3d.wasm
if command -v wasm-opt >/dev/null 2>&1; then
  wasm-opt -Os --enable-bulk-memory --enable-nontrapping-float-to-int -o web/pkg3d/client3d_bg.wasm web/pkg3d/client3d_bg.wasm
fi
ls -la web/pkg3d
gzip -k -9 -f web/pkg3d/client3d_bg.wasm && ls -la web/pkg3d
