# Imagen de producción: cliente 3D (wasm) + servidor sin medidas. Ver docs/despliegue.md.
FROM rust:1-bookworm AS build
ARG WASM_BINDGEN=0.2.130
RUN rustup target add wasm32-unknown-unknown \
 && curl -fsSL "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/${WASM_BINDGEN}/wasm-bindgen-${WASM_BINDGEN}-x86_64-unknown-linux-musl.tar.gz" \
  | tar -xz --strip-components=1 -C /usr/local/bin "wasm-bindgen-${WASM_BINDGEN}-x86_64-unknown-linux-musl/wasm-bindgen"
WORKDIR /src
# Solo el código y el catálogo (va dentro del cliente): cambiar el resto del arte de web/ no
# obliga a recompilar. Sin cachés de BuildKit
# porque el Docker del servidor usa el constructor antiguo.
COPY Cargo.toml Cargo.lock ./
COPY scripts ./scripts
COPY crates ./crates
COPY web/assets/catalog.json ./web/assets/catalog.json
RUN sh scripts/build-client3d.sh \
 && cargo build --release --locked -p server --no-default-features \
 && mv target/release/server /server \
 && rm -rf target /usr/local/cargo/registry

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 juego && install -d -o juego /data
COPY --from=build /server /usr/local/bin/server
COPY web /web
COPY --from=build /src/web/pkg3d /web/pkg3d
USER juego
VOLUME /data
EXPOSE 8080
# El servidor guarda el mundo al recibir SIGINT (Ctrl+C).
STOPSIGNAL SIGINT
ENTRYPOINT ["server", "--web", "/web", "--mundo", "/data/mundo.bin"]
