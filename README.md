# City Builder MMO

Massively multiplayer web city builder in Rust. The whole simulation lives on the server: each
citizen is a real person with a specific home, job or school and money.

Technical design: see the project's "City Builder MMO" technical design document.

## Play in the browser (3D)

```sh
# once
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130
# build the 3D client and start the server (requires Node.js)
npm run start                        # npm run start -- --big for the large city
```

`npm run start` does the same as `./scripts/build-client3d.sh` (on Windows
`.\scripts\build-client3d.ps1`) followed by `cargo run --release -p server`. `npm run build`
only builds the client.

Then open http://localhost:8080. Each city starts as a village and grows with what you build:
straight and curved streets, zones and schools. All the art is changed in
`web/assets/catalog.json`. More in [docs/results-play-3d.md](docs/results-play-3d.md).

The world is saved to `world.bin` (every game hour and when closing with Ctrl+C) and loaded at
startup. `npm run start -- --new` starts a new world; `--save <path>` uses another file. A
`mundo.bin` from an older version is renamed to `world.bin` automatically.

To build you have to enter with a name (top right) and claim a city without an owner or found
one on the planet. Other players' cities can only be watched.

## Publishing

The game is at <https://irongete.com/city-builder-mmo/>. To publish a new version, see
[docs/deployment.md](docs/deployment.md).

## Measuring performance

Development builds measure every block of the simulation and expose it at
http://localhost:8080/metrics. With Docker, `docker compose up -d` in `observability/` starts
Prometheus and Grafana (http://localhost:3000) with the dashboard ready. Production, without
metrics: `npm run start -- --production`. More in
[observability/README.md](observability/README.md).

## Status

- Step 2: **prototype of a worker** that simulates one city (one hexagon).
  Results in [docs/results-step2.md](docs/results-step2.md).
- Step 3: **several cities on several workers**, with trips between them and live migration.
  Results in [docs/results-step3.md](docs/results-step3.md).
- Step 4: **real-time server and web client** in Rust/wasm, and load balancing of cities.
  Details in [docs/results-step4.md](docs/results-step4.md).
- Play: **building in 3D** with free-form streets (curves, automatic junctions), lots,
  construction, real immigration and a Bevy client. Details in
  [docs/results-play-3d.md](docs/results-play-3d.md).
- Planet: **a sphere of hexagons** where cities are founded. Details in
  [docs/results-planet.md](docs/results-planet.md).

## Structure

| Path | Contents |
| --- | --- |
| `crates/sim-core` | Core: city in columns, event wheel, routines, routes (CCH), snapshot, world with workers |
| `crates/bench` | Measuring binaries: `bench` (one city), `world` (several cities and workers), `balance` (load balancing), `routes` (routes) |
| `crates/protocol` | Messages between server and client, shared by both |
| `crates/server` | Game server: real-time world + WebSocket + client files |
| `crates/client3d` | 3D client (Bevy → wasm); built into `web/pkg3d` with `scripts/build-client3d.sh` |
| `crates/client` | 2D debug view (Rust → wasm); built into `web/pkg`, at `/2d.html` |
| `observability/` | Prometheus + Grafana (Docker) with the simulation performance dashboard |
| `web/` | Client pages, theme (`theme.css`) and art catalog (`assets/catalog.json`) |

## Usage

```sh
cargo test --release
# citizens, game days, minutes between traffic refreshes
cargo run --release -p bench -- 1000000 2 15
# progress hour by hour
PROGRESS=1 cargo run --release -p bench -- 200000 1 15
# cities, citizens per city, workers, days
cargo run --release -p bench --bin world -- 8 200000 4 2
```
