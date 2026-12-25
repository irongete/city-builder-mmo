//! Step 3 benchmark: several cities on several workers, with trips between them and
//! a city moved to another worker live.
//!
//! Usage: cargo run --release -p bench --bin world -- [cities] [citizens_per_city] [workers] [days]

use sim_core::sim::ACTION_NAMES;
use sim_core::time::{DAY, HOUR, MINUTE};
use sim_core::world::{World, WorldParams};

fn n(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn check(w: &World, rep: &[sim_core::world::CityReport], when: &str) -> String {
    let (transit_n, transit_money) = w.in_transit();
    let present: usize = rep.iter().map(|r| r.present).sum();
    let money: i64 = rep.iter().map(|r| r.money).sum::<i64>() + transit_money;
    let out = format!(
        "- People {}: {} present + {} on the road between cities = {} (population {}) → {}",
        when,
        n(present as u64),
        n(transit_n as u64),
        n((present + transit_n) as u64),
        n(w.total_population as u64),
        if present + transit_n == w.total_population {
            "nobody duplicated or lost"
        } else {
            "ERROR"
        }
    ) + &format!(
        "\n- Money {}: {} cents (including what travels with people) vs {} at the start → {}",
        when,
        money,
        w.initial_money,
        if money == w.initial_money {
            "balanced"
        } else {
            "ERROR"
        }
    );
    assert_eq!(present + transit_n, w.total_population);
    assert_eq!(money, w.initial_money);
    out
}

fn params(cities: u32, per_city: u32, workers: u32) -> WorldParams {
    WorldParams {
        cities,
        citizens_per_city: per_city,
        workers,
        seed: 42,
        commute_share: 0.15,
        tourism_chance: 0.15,
        step_s: 60,
        congestion_refresh_s: 15 * MINUTE,
        duplicate_every: 500,
        rebalance_every_s: 0,
        size_variation: 0.5,
        record_trips: false,
        small_start: false,
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let cities: u32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(6);
    let per_city: u32 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(100_000);
    let workers: u32 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(3);
    let days: u32 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(2);

    println!(
        "# Step 3: {} cities × {} citizens on {} workers, {} days\n",
        cities,
        n(per_city as u64),
        workers,
        days
    );

    // --- World A: with live migrations ---
    let mut w = World::new(params(cities, per_city, workers));
    println!("## World");
    println!(
        "- Total population: {} in {} cities (ring of neighboring hexagons)",
        n(w.total_population as u64),
        cities
    );
    println!(
        "- People employed in a neighboring city: {} ({:.1}% of the population)",
        n(w.cross_jobs as u64),
        100.0 * w.cross_jobs as f64 / w.total_population as f64
    );
    println!("- Parallel generation: {:.2} s\n", w.gen_time.as_secs_f64());

    // Migrations: at 7:30 on the first day (rush hour, with people crossing) city 0 moves
    // to another worker, and at noon on the second day city 1 does.
    let plan = [(7 * HOUR + 30 * MINUTE, 0u32), (DAY + 12 * HOUR, 1u32)];
    for &(at, hex) in &plan {
        if at < days * DAY && hex < cities && workers > 1 {
            w.run_until(at);
            let (from, _) = w.directory[&hex];
            w.migrate(hex, (from + 1) % workers);
        }
    }
    // Picture at 13:00 on the last day: many people working or sightseeing in another city.
    let noon = (days - 1) * DAY + 13 * HOUR;
    w.run_until(noon);
    let rep_noon = w.report();
    let check_noon = check(&w, &rep_noon, "at 13:00 on the last day");
    w.run_until(days * DAY);
    let rep = w.report();

    println!("## Simulation");
    let wall = w.wall.as_secs_f64();
    println!(
        "- Real time: {:.1} s for {} days → {:.0}× real time",
        wall,
        days,
        (days * DAY) as f64 / wall
    );
    let mut busy: Vec<f64> = w
        .step_busy_max
        .iter()
        .map(|d| d.as_secs_f64() * 1e3)
        .collect();
    busy.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("- 60 s game steps: {}; the slowest worker takes a median of {:.1} ms and {:.0} ms in the worst step (in real time there are 60,000 ms)",
        n(w.steps), busy[busy.len() / 2], busy[busy.len() - 1]);
    let total_events: u64 = rep.iter().map(|r| r.stats.events).sum();
    let mut by_action = [0u64; ACTION_NAMES.len()];
    for r in &rep {
        for (k, v) in r.stats.events_by_action.iter().enumerate() {
            by_action[k] += v;
        }
    }
    println!(
        "- Events: {} ({:.1} per citizen and day)",
        n(total_events),
        total_events as f64 / w.total_population as f64 / days as f64
    );
    println!(
        "- Departures to another city: {} · Arrivals: {}",
        n(by_action[9]),
        n(by_action[10])
    );
    let tourist: u64 = rep.iter().map(|r| r.stats.tourist_trips).sum();
    let dups: u64 = rep.iter().map(|r| r.stats.duplicates_ignored).sum();
    println!("- Sightseeing trips to another city: {}", n(tourist));
    println!("- Transfers routed: {} (includes {} duplicates injected on purpose; {} discarded by the destination)",
        n(w.transfers_routed), n(w.duplicates_injected), n(dups));
    println!();

    println!("## Cities at 13:00 on the last day");
    println!("| City | Worker | Present | Visitors | Residents away | Total sales | Total taxes | Traffic refresh |");
    println!("| --- | --- | --- | --- | --- | --- | --- | --- |");
    for r in &rep_noon {
        println!(
            "| {} | {} | {} | {} | {} | €{} | €{} | {:.0} ms |",
            r.hex,
            w.directory[&r.hex].0,
            n(r.present as u64),
            n(r.visitors as u64),
            n(r.away as u64),
            n((r.stats.sales / 100) as u64),
            n((r.stats.taxes / 100) as u64),
            r.cch_refresh_avg.as_secs_f64() * 1e3
        );
    }
    println!();

    println!("## Live migrations");
    for m in &w.migrations {
        println!("- City {} from worker {} to {} ({}): {:.0} ms in total (save {:.0} ms, snapshot {:.1} MB, load {:.0} ms of which {:.0} ms are the street structure); {} travelers on their way to it rerouted to the new worker",
            m.hex, m.from, m.to, sim_core::time::fmt(m.at), m.total.as_secs_f64() * 1e3,
            (m.save.serialize + m.save.compress).as_secs_f64() * 1e3, m.save.compressed_bytes as f64 / 1e6,
            (m.load.decompress + m.load.deserialize + m.load.roads_prepare).as_secs_f64() * 1e3, m.load.roads_prepare.as_secs_f64() * 1e3,
            n(m.in_flight_rerouted as u64));
    }
    println!();

    println!("## Invariants");
    println!("{}", check_noon);
    println!("{}", check(&w, &rep, "at midnight, at the end"));
    let fp_a: Vec<u64> = rep.iter().map(|r| r.fingerprint).collect();
    drop(w);

    // --- World B: same world with a single worker and no migrations ---
    let mut b = World::new(WorldParams {
        duplicate_every: 0,
        ..params(cities, per_city, 1)
    });
    b.run_until(days * DAY);
    let fp_b: Vec<u64> = b.report().iter().map(|r| r.fingerprint).collect();
    println!(
        "- Same world on 1 worker, without migrations or duplicates: final state {}",
        if fp_a == fp_b {
            "identical city by city (migrations and duplicates change nothing)"
        } else {
            "DIFFERENT"
        }
    );
    println!(
        "- Time with 1 worker: {:.1} s (with {} workers: {:.1} s)",
        b.wall.as_secs_f64(),
        workers,
        wall
    );
    assert_eq!(fp_a, fp_b);

    // With the `metrics` feature (on by default in the benchmark): time per block.
    sim_core::metrics::flush();
    let table = sim_core::metrics::table();
    if !table.is_empty() {
        println!("\n## Time per block (metrics)\n\n{table}");
    }
}
