# The planet of hexagons

The world is a sphere divided with the H3 grid at resolution 7: about 98.8 million hexagons. In
the game each one represents about 100 km. Each city takes up one.

## How to try it

```sh
./scripts/build-client3d.sh   # Windows: .\scripts\build-client3d.ps1
cargo run --release -p server # http://localhost:8080
```

Inside a city, press **M** (or the *Planet* button), or zoom all the way out.
- Drag or use WASD to move around the globe, the wheel to zoom and the right button to rotate.
- Zooming all the way into a city enters it; you can also enter by clicking its hexagon, its name
  or the list on the right.
- The light hexagons are the ones that can be founded. A click opens the panel to found a new
  city there; the server creates it as a village and you enter it.

## What there is

- **Procedural planet** (`crates/protocol/src/planet.rs`). Land and sea come from 3D noise on the
  sphere, from the world's seed: continents thousands of km wide with coasts, islands and lakes at
  the scale of a few hexagons. About 50% is land. Server and client compute it the same way, so an
  empty hexagon takes no space on disk or on the network: only the seed and the list of cities
  travel.
- **Cities on real hexagons.** The first ones are placed together around a land hexagon surrounded
  by land. Each city has a name (derived from the hexagon).
- **Neighbors by distance.** Two cities 2 hexagons apart or less are neighbors: the highway links
  them and they share the job market and services. They used to be a fixed ring.
- **Founding cities.** A city can be founded on land, on a free hexagon 2 hexagons or less from an
  existing city (regions open little by little around what is inhabited). The 12 pentagons of the
  sphere are special areas where nothing can be built. The new city goes to the worker with the
  fewest cities and its neighbors see it at once. The money and population it brings go into the
  ledger, which still adds up (test `found_a_city_next_to_the_others`).
- **Planet view in the client** (`crates/client3d/src/planet_view.rs`), with levels of detail that
  use the H3 grid itself: up close, the resolution 7 hexagons with their border (cities in orange,
  the ones that can be founded in light, the closed ones darker and the water in blue) and from far
  away hexagons of resolution 5, 3 and 2 until the whole globe is visible. Each city is a column
  with its name and population.

![Region: the cities and the hexagons where one can be founded](screenshot-planet-region.png)

![Founding a city](screenshot-planet-found.png)

![The globe](screenshot-planet-globe.png)

## Saving the world

The server saves the whole world (planet seed, clock, cities with their citizens, messages and
transfers under way) to `world.bin` every game hour and on Ctrl+C, and loads it at startup. It
writes `world.bin.tmp` first and renames it, so an interruption does not leave a half-written
file. On load, cities are spread over whatever workers there are, even if their number differs
from when it was saved; the test `save_and_load_continue_the_same_world` checks that the loaded
world goes on exactly like the original.

## Player accounts

You enter by typing a name (top right). The server creates the account and gives a random 128-bit
key that the browser keeps in `localStorage`, so reloading logs back in automatically. There is no
password yet: the account lives in that browser.

- Each city has at most one owner, and only they can build, demolish or change taxes; the server
  rejects everyone else's orders. Others can watch it (the toolbar only allows "Look" and
  "Planet").
- A player runs one city (`accounts::MAX_CITIES`): they found it on the planet or claim one without
  an owner with the "Claim it" button.
- Accounts are saved in `world.bin` along with the world; an older save file loads with every city
  without an owner.
- The last time each player logged in is kept, for the abandonment of cities.

## Terrain from the planet

Each city's terrain comes from the planet hexagon it is on
(`protocol::terrain::Landscape::of_cell`):

- **Coast:** if any of the 6 surrounding hexagons is sea, the city has sea with a beach. With 1-2
  sea neighbors the shore is at 82% of the map; with 3 or more, at half of it and with no river.
  The map is always oriented with the entrance to the west, so the sea is to the east and the
  initial village is always inland (1.1 km or more from the water).
- **Hills:** their height depends on the height of the hexagon on the planet (×0.45 on plains up to
  ×2.2 in mountains; the coast never goes over ×1).
- **River:** in about 3 out of 4 inland cities and 2 out of 3 on the coast.

The landscape is kept in the city's snapshot, so a city's terrain never changes even if the
formula does; cities saved before this change keep their terrain (hills ×1 and a river). The
`Layout` message sends the whole `Terrain` (seed, relief and landscape).

## Pending

- Trains, airports and ports between hexagons.
