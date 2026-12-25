# Step 2: results of the worker prototype

Measured on 20 December 2026 in a container with 4 cores and 15 GB, **on a single thread**,
with `cargo run --release -p bench -- 1000000 2 15`. Full output in
[bench-1m-2days.txt](bench-1m-2days.txt) and hourly progress in
[bench-1m-hourly-progress.txt](bench-1m-hourly-progress.txt).

## Conclusion

A city of 1 million real citizens costs, in real time, **0.33% of a core on average and about
1% at rush hour**, takes up **about 220 MB** and moves to another worker in **less than a
second**. The design holds. Almost all the cost is in the routes (96%), which is the next thing
to optimize.

## What it simulates

- An 18.3 × 18.3 km city on a street grid of 183 × 183 junctions, with avenues every 1 km.
- 25,246 housing buildings (568,076 units, 75% occupied), 3,593 shops, 3,062 offices and
  industries and 1,588 schools.
- 1,000,000 citizens in 425,246 households: 533,545 with a real job, 235,177 pupils with a real
  school place, 139,606 retired. First name and family name derived from the seed (0 bytes).
- Event-based daily routine: wake up, have breakfast, go to work or school, working day, optional
  leisure in a real shop with capacity and price, go back home, sleep.
- Closed-ledger economy: wages paid from each business's cash, purchases, 10% income tax and 8%
  sales tax to the treasury. **Total money is identical before and after** (checked).
- Traffic: each real trip adds load to the segments it covers; every 15 game minutes the load
  is turned into travel times (BPR curve) and later routes avoid the jams.

## Figures (1 million citizens, 2 game days)

| Measure | Result |
| --- | --- |
| Events per citizen and day | 6 (11.5 million in 2 days) |
| Trips per citizen and day | 1.9, of 8.4 min on average |
| Simulation speed | 299× real time, about 20,000 events/s on one thread |
| CPU in real time, daily average | 0.33% of a core |
| CPU in real time, rush hour (8 to 9 h) | about 37 s per game hour, 1% of a core |
| Route query | 145 µs on average, 58 segments per route |
| Congestion refresh | 107 ms, the same with or without jams |
| State per citizen | 44 B → 44 MB |
| Total process memory | 219 MB (83 MB are the event wheel) |
| Snapshot | 45.6 MB raw, 17.1 MB with zstd |
| Save snapshot | 19 ms serialize + 162 ms compress |
| Load snapshot | 62 ms decompress + 10 ms read + 534 ms rebuild the street structure |
| State after loading | identical (fingerprint checked) |

With 20,000 and 200,000 citizens it was also checked that the migrated copy and the original stay
identical after 6 more game hours: the simulation is deterministic.

## What we learned

1. **Decisions are cheap; routes are not.** 96% of the time goes to route queries.
2. **A classic CH does not work with dynamic traffic.** The first version used the `fast_paths`
   crate re-prepared with a fixed order. At rush hour, with ×10 congestion, a refresh went from
   0.2 s to 237 s and queries from 6 µs to 274 µs. With our own CCH (nested dissection +
   customization), the refresh always costs the same, 107 ms. This confirms the decision in the
   design document.
3. **The generated city gets jammed at rush hour** (×10 congestion on some segments): half a
   million people drive at once on a network with few avenues. It is a gameplay problem (public
   transport, staggered schedules), not a performance one.
4. **Migrating a city costs less than 1 s**, and most of it is rebuilding the street structure at
   the destination. It can be avoided by keeping the CCH structure in the snapshot.

## Next optimizations

- Routes: CCH queries with pruning (today the whole elimination tree is walked) and reusing each
  citizen's usual route when traffic has not changed much. Goal: from 145 µs to under 20 µs.
- Event wheel: compact the buckets (83 MB is almost twice the citizens' state).
- Snapshot: include the CCH structure so that loading does not rebuild it.
- Parallelism: a worker will run many cities in parallel, one per thread.

## Simplifications in the prototype

- Regular street grid and one building per junction.
- All trips are by car; there is no public transport or walking.
- No weekends, births, deaths or moves.
- Offices only pay wages (no income of their own): 60 days of initial cash is enough.
