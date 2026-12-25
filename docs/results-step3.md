# Step 3: results with several cities and workers

Measured on 20 December 2026 in a container with 4 cores, with
`cargo run --release -p bench --bin world -- 8 200000 4 2`. Full output in
[bench-step3-8x200k.txt](bench-step3-8x200k.txt).

## Conclusion

The model "a citizen belongs to the city they are in" works across workers. With 1.6 million
citizens in 8 cities and 4 workers, almost 800,000 transfers between cities in 2 days neither
duplicated nor lost anyone, the money adds up to the cent, and moving a city of 200,000 people to
another worker at rush hour took **172 ms**. The final result is **identical** to that of the same
world on a single worker without migrations.

## What was built

- **Stable global id** per citizen (hexagon of residence + slot), an absence record in their city
  while they are away, and reusable slots for visitors.
- **Trips between cities** through a gateway. On reaching the exit, the citizen's full record
  (with their money) is exported; the destination city imports it and decides everything they do
  there. The trip between gateways takes 15 min.
- **Real jobs in another city:** 15% of employees swap their job with someone from a neighboring
  city. They are paid by the business in the city where they work, in that city.
- **Sightseeing:** some adults with free time go to a neighboring city, buy in real shops there
  (with capacity) and pay the sales tax there.
- **Workers** as threads owning several cities, with a **coordinator** that keeps the
  hexagon → worker directory (with an epoch) and routes the transfers.
- **Synchronized advance in 60 s steps.** Since a trip between cities takes 15 min, whoever
  leaves in one step always arrives in a later one: workers do not wait for each other within a
  step and the simulation is deterministic.
- **Live migration:** between two steps, the source worker releases the city as a snapshot, the
  destination adopts it and the directory moves to a new epoch. Travelers on their way are
  delivered to the new owner.
- **Idempotent transfers:** each departure carries a sequence number; the destination discards
  what it already received. The test injects 1 duplicate in every 500 transfers on purpose.
- Automatic test (`cargo test`) with 3 cities, 2 workers, 2 migrations and duplicates.

## Figures (8 cities × 200,000, 4 workers, 2 days)

| Measure | Result |
| --- | --- |
| Population | 1,600,000; 120,080 work in a neighboring city |
| Events | 20.1 million (6.3 per citizen and day) |
| Departures and arrivals between cities | 794,958 each; 157,319 sightseeing trips |
| Duplicates injected / discarded | 1,623 / 1,623 |
| Visitors in each city at 13:00 | about 15,300 (7.6%) |
| Speed | 1,670× real time with 4 workers; 103.5 s for 2 days |
| Slowest worker per 60 s game step | median 22 ms, worst 184 ms (the real-time budget is 60,000 ms) |
| Migration of a city of 200,000 at rush hour | 172 ms in total, 3.9 MB snapshot, 76 travelers rerouted |
| Migration at noon | 239 ms, 4.9 MB snapshot |
| People and money (13:00 and midnight) | add up exactly, counting those on the road |
| Same world on 1 worker, without migrations or duplicates | final state identical city by city |

## What we learned

1. **The margin of the trip between cities is what makes distribution cheap.** Workers only
   synchronize every step, and any network latency below the trip (15 game minutes) goes
   unnoticed.
2. **4 workers were 2.4× faster than 1, not 4×.** After the migrations one worker ended up with 3
   cities and another with 1, and everyone waits for the slowest in each step. The coordinator
   will have to balance by measured load, not by number of cities.
3. **Sorting each second's events by slot** was needed for a city rebuilt after migrating to give
   exactly the same result.

## Pending for production

- A real network between machines instead of channels: acknowledgement and retry of transfers (the
  destination is already idempotent) and forwarding from the old worker during a migration.
- Balancing by measured load and automatic migrations.
- The log of received transfers grows without limit; it has to be pruned by age.
- Gateways per real connection (road, train, airport) instead of one per city.
- Families coordinated across cities (for example, moving together).
