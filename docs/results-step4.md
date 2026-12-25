# Step 4: the world in the browser

From this version on, the server simulates several cities in real time (sped up for the demo) and
a web client in Rust/wasm shows them live.

![Whole city](screenshot-client-city.png)

![Zoomed in](screenshot-client-zoom.png)

## How to start it

```sh
cargo run --release -p server
# and open http://localhost:8080
```

Options: `--cities 3 --citizens 30000 --workers 2 --speed 60 --start 6.5 --port 8080`.
`--speed 60` means one game minute lasts one real second; `--speed 1` is real time, as in the
final game. `--start 6.5` starts the world at 6:30, just before rush hour.

The compiled client is in `web/pkg`, so nothing but Rust has to be installed.
To rebuild it: `scripts/build-client.sh` (requires the `wasm32-unknown-unknown` target and
`wasm-bindgen-cli` 0.2.130).

## What you see

- The city layout: streets, avenues every 1 km and each building colored by kind.
- Each dot is a real citizen on a real trip (from home to work, to school, to a shop, or towards
  the gateway to go to another city). At rush hour you can see the avenues full and the queue at
  the exit to other cities.
- A panel with the game time, who is in the city, visitors from other cities, residents who are
  away, treasury, sales and which worker is simulating the city at that moment (it changes when
  the coordinator moves it because of load).
- Buttons to switch city, drag to move and wheel to zoom.

## How it works

- **`protocol` crate**, shared by server and client: binary messages with postcard.
- **Server (`crates/server`)**: a thread advances the world by one 60 s game step every 60/speed
  real seconds. Trips that start are sent with their route over WebSocket only to those watching
  that city. Whoever starts watching a city receives the layout and the trips under way. It also
  serves the client files.
- **Client (`crates/client`)**: read-only replica. With the route, the departure time and the
  arrival time it animates each citizen by itself: the server does not send positions frame by
  frame, just as the design planned. It draws with Canvas 2D; the design plans wgpu later on.

With 3 cities of 20,000 to 28,000 people at ×60 speed, about 300 citizens move at once on screen
at rush hour and the server sends about 4 KB per second and watched city.

## Also in this version

- **Load balancing:** every game hour the coordinator measures the CPU of each city and moves
  cities from the busiest worker to the least busy one. With 8 cities of varying size and 4
  workers, the speedup over 1 worker went from 2.91× to 3.07×
  ([details](bench-load-balancing.txt)). A modest improvement: with similar cities the imbalance
  was already low. The result of the simulation is identical in every case.
- **Routes:** measured with `cargo run --release -p bench --bin routes`. Of the 160 µs per query,
  almost everything is the search in the CCH structure, not rebuilding the route. Optimizing it
  (pruning the search or perfect customization) is postponed because today it costs 0.33% of a
  core per city of one million.
