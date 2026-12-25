# Production image: 3D client (wasm) + server without metrics. See docs/deployment.md.
FROM rust:1-bookworm AS build
ARG WASM_BINDGEN=0.2.130
RUN rustup target add wasm32-unknown-unknown \
 && curl -fsSL "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/${WASM_BINDGEN}/wasm-bindgen-${WASM_BINDGEN}-x86_64-unknown-linux-musl.tar.gz" \
  | tar -xz --strip-components=1 -C /usr/local/bin "wasm-bindgen-${WASM_BINDGEN}-x86_64-unknown-linux-musl/wasm-bindgen"
WORKDIR /src
# Only the code and the catalog (built into the client): changing the rest of the art in web/
# does not force a rebuild. No BuildKit caches because Docker on the server uses the legacy
# builder.
COPY Cargo.toml Cargo.lock ./
COPY scripts ./scripts
COPY crates ./crates
COPY web/assets/catalog.json ./web/assets/catalog.json
RUN sh scripts/build-client3d.sh \
 && cargo build --release --locked -p server --no-default-features \
 && mv target/release/server /server \
 && rm -rf target /usr/local/cargo/registry

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 game && install -d -o game /data
COPY --from=build /server /usr/local/bin/server
COPY web /web
COPY --from=build /src/web/pkg3d /web/pkg3d
USER game
VOLUME /data
EXPOSE 8080
# The server saves the world when it receives SIGINT (Ctrl+C).
STOPSIGNAL SIGINT
ENTRYPOINT ["server", "--web", "/web", "--save", "/data/world.bin"]
