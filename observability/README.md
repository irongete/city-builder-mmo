# Measuring the simulation's performance

In development builds the server measures every block of the simulation and exposes it at
`http://localhost:8080/metrics` (Prometheus format). None of this exists in production: the
measuring code is not even compiled.

## Getting started

1. The game, as usual: `npm run start` (development build, with metrics).
2. Prometheus and Grafana (requires Docker Desktop): in this folder, `docker compose up -d`.
3. Open <http://localhost:3000>: it goes straight to the **Simulation · performance** dashboard.

Prometheus is at <http://localhost:9090> and keeps 15 days. To stop them:
`docker compose down` (with `-v` it also deletes the data).

![Grafana dashboard](../docs/screenshot-grafana-simulation.png)

## What is measured

Each block has a histogram `sim_block_seconds{block, parent}`. Times are inclusive (a block
includes its children) and `parent` says where each one belongs:

- **server.cycle**: one cycle of the simulation thread. Children: `world.step`, `server.layouts`,
  `server.trips`, `server.stats`, `server.abandonments`, `server.save`.
- **world.step**: handing travelers out to workers, waiting for the workers, job market,
  empty cities, rebalancing and migrations.
- **worker.step** → **city.step** → `city.deliver` and `city.simulate`.
- **city.simulate**: appointment wheel, `city.events`, congestion, closures, and each periodic
  task (`city.day.*`, `city.hour.*`, `city.minute.*`, `city.growth`).
- **city.events**: one block per citizen action (`city.event.wake_up`, ...).
- Work that spans several actions (parent `city.events:inside`): `city.routes` (CCH),
  `city.choose_leisure`, `city.find_shop`, `city.nightly_life`, `city.settle_in`.
- Other commands to the workers: report, layout, market, save, release/adopt a city.

Also: `sim_cycle_budget_usage` (fraction of a step's real time spent simulating it; above 1 it
can't keep up), `sim_cycle_delay_seconds`, CPU per city and per worker, events and residents
per city.

In the dashboard, the **Parent** variable at the top drills down: choose `city.simulate` or
`city.events` to see their children.

## Adding a measuring point

1. Add a line to the `metrics!` list in `crates/sim-core/src/metrics.rs`
   (dotted name, parent and description).
2. In the code: `let _m = metrics::measure(Metric::TheNewOne);` at the start of the block.

Without the `metrics` feature, `measure` returns an empty type and the compiler removes it.

## Cost

Measuring costs ~20 ns per point (two clock reads and an addition in a per-thread table,
without locks). In the 200,000-citizen benchmark the difference is within the noise (±2%).

## Builds

| Build | How | Metrics |
|---|---|---|
| Development | `npm run start` / `cargo run --release -p server` | yes, `/metrics` |
| Production | `npm run start -- --production` / `cargo build --release -p server --no-default-features` | no |
| Benchmark | `cargo run --release -p bench` | table of times at the end (`--no-default-features` removes it) |
