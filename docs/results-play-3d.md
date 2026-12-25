# Play: building in 3D (free-form streets and Bevy client)

First playable milestone. Each city starts as a village of about 10 residents and grows with what
the player builds from the browser, in 3D. The server is still the only one that decides.

![Straight and curved streets](screenshot-3d-curved-streets.png)

## How to try it

```sh
# once
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130

./scripts/build-client3d.sh        # Linux/macOS
.\scripts\build-client3d.ps1       # Windows (PowerShell)

cargo run --release -p server      # and open http://localhost:8080
```

`--big` starts with the large grid cities of step 4 instead of villages.
The earlier 2D view is still at http://localhost:8080/2d.html (useful for debugging).

**Controls:** right button or Q/E to rotate, wheel to zoom, WASD or drag (in Look mode) to move.
Tools from the bottom bar or keys 0-9: Look (1), Street (2, €10/m), Avenue (3, €20/m), Curve (4:
click start, click curve point, click end), Grid (5: click corner, click length, click depth;
96 m blocks), Homes, Shops, Offices (6-8, drag to paint lots), School (9, €50,000, one click) and
Demolish (0: aim at a building or, if there is none, at a street). Streets chain as in Skylines:
the next one starts where the last one ended. Esc cancels, Ctrl turns snapping off.

## What the server has

- **Free-form street network.** A graph of junctions with a position in meters and curved segments
  (quadratic Bézier). A new street snaps to nearby junctions or segments (8 m) and, where it crosses
  another street, creates a junction and splits the segments. The grid of the large cities is just a
  special case of the same graph.
- **Routes.** The same CCH as before, now on any network: the order comes from a geometric nested
  dissection (splitting at the median of the long axis). The structure is rebuilt when the shape of
  the network changes; traffic is still applied with customization alone.
- **Doors, not junctions.** Each building faces a street segment at a specific position. A trip
  tries leaving from each end of the origin segment and entering from each end of the destination
  one, and keeps the fastest combination. If both are on the same segment, it goes straight.
- **Lots as in Skylines.** Building a street creates 20 m lots on both sides, facing the street. If
  a new street goes over an empty lot, the lot is voided; if it goes over a building, the order is
  rejected.
- **Real growth.** Zoning is free (outside investors build it); the city pays for the school.
  Construction is accelerated (homes 30 game minutes, shops and offices 45 min, school 1 h). Every
  15 game minutes immigrants arrive, only if there is a vacant home and at least one job opening for
  an adult, and residents without a job or school look for one.
- **Ledger.** Money that enters or leaves the world (initial grant, immigrants' savings, capital of
  new businesses, construction payments) is recorded separately, so the ledger still adds up:
  `total money − external money` never changes.
- **Determinism.** Orders are applied between steps. The test `small_cities_grow_with_what_is_built`
  builds streets, curves and zones, simulates a day and checks that it gives the same world with 1
  or 2 workers and after moving the city to another worker.

- **Demolishing.** A demolished building closes (capacity 0): its residents move to another vacant
  home when they wake up or, if there is none, the whole family leaves the city through the entrance
  (they really emigrate, with their money); its workers are laid off when they arrive at work. Once
  empty it is torn down and the lot becomes free. A street can only be removed if no building faces
  it and everything stays connected to the entrance; it refunds 25%.
- **Jobs between neighboring cities.** Every game hour the coordinator gathers the unemployed people
  and the job openings of all the cities and matches them by distance: the job's city reserves the
  place and replies; if the resident no longer needs it, it is released. It is deterministic with
  any spread over workers (messages are delivered between steps, sorted). Also, a city with vacant
  homes but no jobs accepts immigrants if a neighbor has work. Test
  `demolish_and_work_in_the_neighbor_city`: 341 residents hired in the city next door, 76 emigrated
  when their homes were demolished, no building left half demolished at the end.

- **City economy.** The player sets the income tax (taken from each real wage) and the sales tax
  (from each real purchase), from 0 to 30%. Every hour the city pays for the maintenance of its
  streets (1% a day of what they cost) and its schools (€100 a day plus €5 per pupil); that money
  leaves the world and is recorded as external, so the ledger still adds up. Each family from outside
  decides whether to come depending on the taxes: with 25% income and 20% sales tax, the test
  `taxes_pay_for_roads_and_schools` ends with 118 residents against 567 with the starting rates,
  although it collects more per euro of wages.
- **Offices earn from real customers.** Each shop sale (after tax) pays 40% for services to offices
  (accounting, advertising, IT…). Every hour that money is split among the city's offices by their
  staff; if the city has none, the market sends it to the neighbor with the most office jobs, as a
  deterministic message (money on its way counts in the ledger).
- **Spending follows income.** On each shop visit people buy more or fewer things depending on their
  savings (1 to 20 units). From day 10 to 20 of the test, residents spend practically everything they
  earn in shops (it used to be 6%).
- **Wages that adjust by themselves.** Every night each business compares its cash with the previous
  day's: if it loses money it lowers wages by 3%, if it earns and has a cushion of 30 days of payroll
  it raises them by 3% (between €30 and €400 a day). In a city with many offices and few shops, office
  wages go down, which is the signal to zone shops.
- **Real demand**, in people and not in an index: homes = job openings waiting for a resident because
  there is no home left; shops = outings that found no shop (full, none or no money); jobs =
  unemployed people without any job opening.

- **Parks.** They cost €10,000 and €50 a day. A resident who is not hungry sometimes prefers a stroll
  in a park less than 600 m away (free) to going shopping, and arriving families prefer homes with a
  park nearby. Demand: residents without a park within walking distance.
- **Firefighters and real fires.** The fire station costs €40,000 and provides 12-20 jobs whose wages
  are paid by the city (plus €100 a day). Each building can catch fire (once every 300 days on
  average). If there is a staffed fire station less than 1.5 km away, they come by street and put it
  out; if not, the building is lost and its residents move or leave. In the test, the city with
  firefighters put out 6 of 7 fires and the one without them lost all 6.
- **Health care with real patients.** The clinic costs €60,000 and provides 8-16 jobs for doctors
  (wages and €150 a day are paid by the city) and room for 20-40 patients at a time. Some days a
  resident wakes up ill (children and the elderly more often): if there is a clinic with doctors and
  room less than 2 km from home, they go by street, are treated for 45-120 minutes and go back home;
  if not, they spend the day at home without a doctor. Either way they do not go to work or school
  that day, so they are not paid.
- **Police and real robberies.** The police station costs €35,000 and provides 10-18 jobs (plus €80 a
  day). Every hour an unemployed resident may try to rob a shop in the city: if there is a staffed
  police station less than 1.5 km from the shop, they are stopped; if not, the money really goes from
  the shop's cash to their pocket (the ledger stays closed). In the test, when the offices of two
  villages closed, the one with a police station stopped all 28 attempts and the other suffered 31
  robberies.
- **Emergency services hire first.** Fire stations, police and clinics take job seekers before anyone
  else, because without staff they are useless.
- Arriving families prefer homes with a police station and a clinic nearby, as with parks and
  firefighters. Demand: residents without a police station / a clinic within reach.
- **Trade with products** (`sim-core/src/goods.rs`, a module that hooks into the city simulation). A
  new zone, "Industry" (key I): each factory makes one type of product (food, clothes or household),
  6 units per hour for each worker inside, and keeps it in its storage (up to 3,000). Each shop sells
  one product and has real stock: each purchase uses up units and without stock it does not sell.
  Every hour, a shop with fewer than 150 units orders until full (300), paying in advance:
  - from the nearest factory of its product in the city (at 45% of the sale price): a truck leaves the
    factory and arrives by street at the shop's door;
  - if there is none, from the neighboring city with the most stock of that product: the order travels
    as a message with the money, the neighbor serves it from its factories, the truck leaves on its
    highway, arrives on the shop's and crosses the city; what cannot be served is refunded;
  - failing that, from a wholesaler off the map (at 65%): the money leaves the world and the truck
    comes in on the highway. Those units are the industry demand in the panel.
  Since the shop now pays for the goods, it gives offices 20% of each sale instead of 40%. The large
  test cities (`--big`) still sell without stock.
  In the test, the village with industry made 56,000 units, supplied its own shops and sold 15,000 to
  the shops of its neighbor, which only brought from outside what nobody made nearby.
- **Highway between cities.** From the entrance a highway leads to the neighbors, with a sign that
  says which ones and how many people are leaving and arriving. Trips to another city are seen leaving
  on that highway and arriving on the other city's.
- **Layout changes only.** Whoever is already watching a city receives only what changed (junctions,
  segments and lots by index, with a version number); if a version is missing, they ask for the full
  layout. Newcomers receive the full layout.
- **Relief, river and bridges.** Each new city has hills, a lake or two and a river crossing it from
  north to south. The terrain comes from a seed (`crates/protocol/src/terrain.rs`): server and client
  compute it the same way, so it takes no space on the server or the network. Streets follow the
  terrain with a maximum slope of 14%: where more would be needed, they are raised on an embankment or
  a viaduct. To cross water a bridge is built (deck 5 m above the water, up to 500 m long) and each
  bridge meter costs 5 times more. A street cannot start or end in the water, two streets cannot cross
  over the water, and no lots appear on a bridge, in the water or on a slope of more than 3 m. The
  initial village is on flat ground. The large test cities (`--big`) are still flat.

## What the client has (`crates/client3d`)

- Bevy 0.20 compiled to wasm, with WebGL2 (works in any modern browser).
- Streets as meshes generated along each curve (sidewalk, road, center line on avenues) and discs at
  the junctions. Cars that follow the curves from the departure door to the arrival one, driving on
  the right.
- The interface (panel, toolbar, notices) is HTML with `web/theme.css`.

### Changing the art without touching code

Everything visible comes from [`web/assets/catalog.json`](../web/assets/catalog.json):

| Entry | What it is |
| --- | --- |
| `buildings.residential` / `shop` / `office` / `school` / `gateway` | Variants of each building kind. Each lot picks a fixed one. |
| `construction` | Building under construction |
| `empty_lot` | Free lot (only visible with the zoning tools) |
| `roads.local` / `roads.avenue` | Width and colors of the road, sidewalks and center line |
| `vehicles` | Car variants |
| `street_props` | Props along the sidewalks (street lamps, bins...), one every `every_m` meters |
| `terrain` | Ground colors: `color` (grass), `sand_color` (shores), `high_color` (peaks), `outside_color` (outside the city) and `water_color` |
| `bridge_pillar` | Pillar of bridges and viaducts (optional; if missing, a gray pillar), one every ~24 m |

Each entry is a placeholder box (`box`, `color`) or a model: set
`"model": "models/my_house.glb#Scene0"` and put the file in `web/assets/models/`. Models must face +Z
(the facade towards the street); if not, `yaw_deg` fixes it, and `scale` adjusts the size. The catalog
is read when the page loads: no rebuild needed.

The toolbar icons are `<img>` in `web/index.html` (empty for now) and the panel colors are in
`web/theme.css`.


**Streets.** Each `roads` style in the catalog accepts, besides colors:
- `texture` and `sidewalk_texture`: images that repeat along the street every `texture_length_m`
  meters (the width of the image spans from sidewalk to sidewalk). Examples included:
  `textures/road.png`, `textures/avenue.png` and `textures/sidewalk.png`.
- `segment`: a glTF piece (`mesh`, `material`, `length_m`) modelled with x from side to side, y up and
  z lengthwise (from 0 to `length_m`). It repeats and bends along each curve. There is an example in
  `models/example_boulevard.gltf`: in the catalog, rename `_segment` to `segment` in the avenue to see
  it.
- `junction`: a shape (box or model) placed at each junction.

Placeholder shapes accept `parts`: extra boxes with `offset` (park trees, fire station tower), so the
placeholder is readable until the real art arrives.

![Textured streets](screenshot-3d-textures.png)

**Relief.** While building, the preview says how many meters will be bridge and the price with the
bridge included, and warns before the click if the street cannot be built (outside the city, starts in
the water, bridge too long, not enough money). Cars go up and down with the street. For screenshots or
to link to a view, `#cam=x,z,distance,yaw,pitch` in the address sets the camera (for example
`http://localhost:8080/#cam=1700,1300,300,2.2,0.2`).

![River and street with a bridge seen from above](screenshot-3d-river.png)

![Bridge over the river, with the village in the background](screenshot-3d-bridge.png)

## Numbers

- The client is 32 MB of wasm (7.7 MB compressed with gzip, which is what the server sends).
- Large test city (`--big`, 16,000 people): ~200 cars at once at rush hour, smooth in a normal
  browser. It also works, more slowly, on the test machine without a GPU (software rendering).
- Benchmark of a city of 200,000 after the network change: 0.017% of a core, no noticeable changes.

![Painting zones](screenshot-3d-zones.png)

![Grid of 2×2 blocks crossing the avenue](screenshot-3d-grid.png)

![Budget and demand](screenshot-3d-budget.png)

![Large city in 3D](screenshot-3d-large-city.png)

## Pending

- Other services residents ask for (public transport, waste...).
- Trade: raw materials for the factories, more products and prices that change with supply and demand.
- Specific products and supply chains between businesses (trade module).
- Relief: flattening or digging terrain by hand, tunnels and arch or suspension bridges.

## Family and life cycle

Module `sim-core/src/life.rs`, only in growing cities. Life is accelerated like construction:
`DAYS_PER_YEAR = 1` (one year of life per real day; a life lasts about 3 months).

- Birthdays and deaths at bedtime, at home: at 18 they leave school and look for a job, at 67 they
  retire. The chance of dying rises with age (life expectancy ≈ 85). Their money goes to the family
  or, if nobody is left, to the city; if they were the last in the household, the home becomes vacant.
- At midnight: couples with a woman of childbearing age have children in their own home (up to 6 per
  household); young people aged 20-35 move out only if there is a real vacant home; adults without a
  partner pair up and one of the two households leaves its home vacant.
- Sex and first name come from the global id, so they are the same in any city; the surname is that
  of the household.
- No new columns: worlds saved earlier load the same.
- Test `citizens_are_born_pair_up_move_out_and_die`: in 40 days, 708 births, 636 deaths, 123 couples,
  72 moved out, 569 retirements; stable population (≈1,750) and all homes add up every day.

## Business tax

At the end of each day, each shop, office and factory that made money (its cash grew during the day,
after wages and purchases) pays its city a percentage of that profit (`BUSINESS_TAX_PCT`, 10% by
default, adjustable from 0 to 30% in the budget panel). Those that lose money do not pay. Since it is
collected at closing time, it appears in the "Yesterday" column. Less cash also makes the business
raise wages less (`review_wages`). The rate is kept in the snapshot without changing the format (second
byte of the first budget value); cities saved earlier start at 10%.
Test (`taxes_pay_for_roads_and_schools`): at 10%, €5,317 were collected on €475,967 of sales; at 25%,
€9,173 on €549,280.

## Abandoned cities

If a city's owner goes `--abandon-days` game days (7 by default) without logging in or giving orders,
the city is abandoned (`World::abandon`, module `sim-core/src/abandon.rs`):
- It is left without an owner (the player can found another) and no longer accepts orders.
- Businesses, schools and services close at once; whoever worked there, even from another city, loses
  the job.
- Each midnight a third of the remaining homes close. Each family without a home moves together to the
  neighboring city with the most vacant homes (according to the hourly market) and takes a real vacant
  home there, with a new id; if none is left, they leave the world. The same applies to homes
  demolished in any city with no other vacant one.
- No more immigrants arrive and nobody is born. The other cities stop counting it as a neighbor
  (sightseeing, jobs, products, services).
- When nobody is left (no residents, no visitors, nobody on the way with money), the world deletes it:
  whatever cash was left leaves the world, its hexagon becomes free to found another city and clients
  receive `CityGone`.
Test `abandoned_city_empties_into_its_neighbors_and_frees_the_hex`: of 1,180 residents, 933 move to
the neighbors (904 get a home) and 222 leave the world; the city is deleted on day 12 (8 days later)
and the hexagon is founded again. Money and people add up.

## Moving for work

Each midnight, a family whose working adults all have their jobs in the same neighboring city moves
there (0.2 chance per day) if that city has vacant homes according to the hourly market
(`CityMsg::HomesIn`). They leave together when everyone is home, keep their job in the destination city
and the children look for a school there. Since the job market already places unemployed people in the
neighbors' openings, someone who finds work outside ends up living where they work. Moves caused by
abandonment or demolition now also keep a job in the destination city.
Test `families_move_to_the_city_where_they_work`: a village with homes and no work next to one with
offices; when the second builds homes, 340 people move there in 5 days (336 get a home; 4 arrive when
an immigrant had already taken it and leave the world).

## Decisions by needs

Module `sim-core/src/needs.rs`. In their free time (after work or school, or on a day off) each
resident scores the real options at hand and picks the most useful:
- Home: tiredness, and more so at night (before 7 or from 21).
- Eat: hunger; only a food shop with stock and free capacity.
- Shopping (clothes, household): lack of fun; with money to pay for it.
- Park: lack of fun, free; worse when very hungry. Also children from age 6.
- Sightseeing in a neighbor: lack of fun, with savings; it occurs to them with the city's sightseeing
  chance and competes with the rest.
Distance (0.25 per km) and not being able to spend much subtract; each personality trait (`c_traits`)
multiplies the taste for each option between 0.7 and 1.3; a bit of chance keeps everyone from choosing
alike. What is bought has an effect: eating satisfies a lot of hunger, clothes and household goods are
more fun. At work they only have a sandwich, so people come out really hungry. The panel shows the
split of what they choose.

## Health as a need

Each resident has a health from 0 to 255, kept in the high byte of `c_traits` (it travels with them
between cities and is saved without new columns; old worlds start with a random health that adjusts
over time). It changes every night: age wears it down (−2 children, −3 adults, −6 from 60, −10 from 75),
sleeping adds 4, having a lot of fun adds 3 and being bored subtracts 4, strong hunger subtracts 4 and
living less than 600 m from a park adds 3.
- Waking up ill depends on health (1 in 150 days in good health, almost half in very poor health), no
  longer only on age.
- The doctor raises health by 100; a day of rest at home without a doctor, by 25.
- People in poor health die sooner (up to three times as likely).
- In their free time, whoever feels ill (health < 55%) may choose to see the doctor if there is a clinic
  with room (the "doctor" option in `needs`).
- The panel shows the residents' average health.
