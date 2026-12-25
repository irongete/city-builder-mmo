//! Prototype benchmark: one city (one hexagon) on a single thread.
//!
//! Usage: cargo run --release -p bench -- [citizens] [days] [traffic_refresh_minutes]

use sim_core::city::{BuildingKind, City, CityParams};
use sim_core::sim::{Sim, ACTION_NAMES};
use sim_core::snapshot;
use sim_core::time::{DAY, MINUTE};
use std::time::Instant;

fn rss_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| {
                l.split_whitespace()
                    .nth(1)
                    .and_then(|v| v.parse::<f64>().ok())
            })
        })
        .map(|kb| kb / 1024.0)
        .unwrap_or(f64::NAN)
}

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

fn eur(c: i64) -> String {
    format!("€{}", n((c / 100).max(0) as u64))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let citizens: u32 = args
        .get(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1_000_000);
    let days: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(2);
    let refresh_min: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(15);
    let seed = 42;

    println!(
        "# Worker prototype: {} citizens, {} days, traffic refresh every {} min\n",
        n(citizens as u64),
        days,
        refresh_min
    );

    // --- Generation ---
    let t0 = Instant::now();
    let (city, rep) = City::generate(&CityParams {
        citizens,
        seed,
        hex: 0,
        small: false,
        landscape: Default::default(),
    });
    let gen = t0.elapsed();
    let nc = city.num_citizens();
    let nb = city.num_buildings();
    println!("## Generated city");
    println!(
        "- Street grid: {}×{} junctions ({} nodes, {} segments), {:.1} km per side",
        city.roads.w,
        city.roads.h,
        n(city.roads.num_nodes() as u64),
        n(city.roads.num_edges() as u64),
        city.roads.w as f64 / 10.0
    );
    println!(
        "- Buildings: {} homes, {} shops, {} offices/industry, {} schools",
        n(rep.buildings_by_kind[BuildingKind::Residential as usize] as u64),
        n(rep.buildings_by_kind[BuildingKind::Shop as usize] as u64),
        n(rep.buildings_by_kind[BuildingKind::Office as usize] as u64),
        n(rep.buildings_by_kind[BuildingKind::School as usize] as u64)
    );
    println!(
        "- Homes: {} units, {} occupied by {} households",
        n(rep.housing_units),
        n(rep.occupied_units),
        n(rep.households as u64)
    );
    println!("- Citizens: {} ({} of working age, {} employed; {} of school age, {} with a place; {} retired)",
        n(nc as u64), n(rep.adults_of_working_age as u64), n(rep.employed as u64), n(rep.children as u64), n(rep.schooled as u64), n(rep.retired as u64));
    println!(
        "- Example: citizen 0 = {}, citizen 1 = {}",
        city.citizen_name(0),
        city.citizen_name(1)
    );
    println!("- Generation time: {:.2} s (of which, CCH street structure {:.2} s with {} arcs, first customization {:.0} ms)\n",
        gen.as_secs_f64(), city.roads.stats.structure_build.as_secs_f64(), n(city.roads.stats.cch_arcs as u64), city.roads.stats.initial_prepare.as_secs_f64() * 1e3);

    let money0 = city.total_money();
    let mut sim = Sim::new(city, 0, refresh_min * MINUTE);

    // --- Simulation ---
    let verbose = std::env::var("PROGRESS").is_ok();
    for h in 1..=days * 24 {
        sim.run_until(h * 3600);
        if verbose {
            let rs = &sim.city.roads.stats;
            eprintln!("  {:>3} h game | {:>7.1} s real | {} events | routes {:.1} µs | refresh mean {:.0} ms max {:.0} ms | max congestion ×{:.1}",
                h, sim.stats.sim_wall.as_secs_f64(), sim.stats.events,
                rs.query_total.as_secs_f64() * 1e6 / rs.queries.max(1) as f64,
                rs.refresh_total.as_secs_f64() * 1e3 / rs.refreshes.max(1) as f64, rs.refresh_max.as_secs_f64() * 1e3, rs.max_congestion_factor);
        }
    }
    let st = sim.stats.clone();
    let rs = sim.city.roads.stats.clone();
    let wall = st.sim_wall.as_secs_f64();
    let sim_secs = (days * DAY) as f64;
    println!("## Simulation ({} game days)", days);
    println!(
        "- Real time taken: {:.2} s → {:.0}× faster than real time",
        wall,
        sim_secs / wall
    );
    println!(
        "- Events processed: {} ({:.0} per citizen and day)",
        n(st.events),
        st.events as f64 / nc as f64 / days as f64
    );
    println!("- Throughput: {} events/s on one thread (in real time this city only needs {:.0} events/s)",
        n((st.events as f64 / wall) as u64), st.events as f64 / sim_secs);
    for (k, name) in ACTION_NAMES.iter().enumerate() {
        println!("    - {}: {}", name, n(st.events_by_action[k]));
    }
    println!(
        "- Trips: {} ({:.1} per citizen and day), mean duration {:.1} min",
        n(st.trips),
        st.trips as f64 / nc as f64 / days as f64,
        st.trip_seconds_total as f64 / st.trips.max(1) as f64 / 60.0
    );
    println!("- Routes: {} queries, {:.1} µs on average, {:.0} segments per route; {:.0}% of simulation time",
        n(rs.queries), rs.query_total.as_secs_f64() * 1e6 / rs.queries.max(1) as f64, rs.path_edges_total as f64 / rs.queries.max(1) as f64,
        100.0 * rs.query_total.as_secs_f64() / wall);
    println!("- Congestion refreshes: {} ({:.0} ms on average, {:.0} ms max.); {:.0}% of simulation time; maximum congestion factor ×{:.1}",
        rs.refreshes, rs.refresh_total.as_secs_f64() * 1e3 / rs.refreshes.max(1) as f64, rs.refresh_max.as_secs_f64() * 1e3,
        100.0 * rs.refresh_total.as_secs_f64() / wall, rs.max_congestion_factor);
    let cpu_day = wall / days as f64;
    let ev_wall = wall - rs.refresh_total.as_secs_f64();
    println!(
        "- Events and routes without the refreshes: {} events/s",
        n((st.events as f64 / ev_wall) as u64)
    );
    println!("- **Real-time cost:** {:.1} s of CPU per game day → {:.4}% of a core to keep this city alive",
        cpu_day, 100.0 * cpu_day / DAY as f64);
    println!(
        "- Leisure: {} visits; {} times the place was full; {} times no place was found nearby",
        n(st.leisure_visits),
        n(st.leisure_full),
        n(st.leisure_no_venue)
    );
    println!(
        "- Economy: wages {}, sales {}, taxes {} (treasury: {}); {} wages unpaid for lack of cash",
        eur(st.wages_paid),
        eur(st.sales),
        eur(st.taxes),
        eur(sim.city.treasury),
        n(st.wages_unpaid)
    );
    let money1 = sim.city.total_money();
    println!(
        "- Ledger: total money before {} / after {} → {}\n",
        money0,
        money1,
        if money0 == money1 {
            "balanced, no money was created or lost"
        } else {
            "NOT BALANCED"
        }
    );
    assert_eq!(money0, money1);

    // --- Memory ---
    let col_c = nc * City::CITIZEN_BYTES;
    let col_b = nb * City::BUILDING_BYTES;
    println!("## Memory");
    println!(
        "- State per citizen: {} B → {:.1} MB for {} citizens",
        City::CITIZEN_BYTES,
        col_c as f64 / 1e6,
        n(nc as u64)
    );
    println!(
        "- Buildings: {} B each → {:.1} MB",
        City::BUILDING_BYTES,
        col_b as f64 / 1e6
    );
    println!(
        "- Event queue: {:.1} MB",
        sim.wheel.heap_bytes() as f64 / 1e6
    );
    println!(
        "- Total process memory (includes the preprocessed street network): {:.0} MB\n",
        rss_mb()
    );

    // --- Snapshot and migration ---
    let now = sim.now();
    let before = snapshot::fingerprint(&sim.city);
    let (data, sr) = snapshot::save(&sim.city, now);
    let (city2, now2, lr) = snapshot::load(&data);
    let after = snapshot::fingerprint(&city2);
    println!("## Snapshot (what travels when the city moves to another worker)");
    println!(
        "- Size: {:.1} MB uncompressed, {:.1} MB with zstd",
        sr.raw_bytes as f64 / 1e6,
        sr.compressed_bytes as f64 / 1e6
    );
    println!(
        "- Save: {:.0} ms serialize + {:.0} ms compress",
        sr.serialize.as_secs_f64() * 1e3,
        sr.compress.as_secs_f64() * 1e3
    );
    println!(
        "- Load: {:.0} ms decompress + {:.0} ms deserialize + {:.0} ms rebuild the street network",
        lr.decompress.as_secs_f64() * 1e3,
        lr.deserialize.as_secs_f64() * 1e3,
        lr.roads_prepare.as_secs_f64() * 1e3
    );
    println!(
        "- At 10 Gbit/s the transfer takes about {:.0} ms",
        sr.compressed_bytes as f64 * 8.0 / 10e9 * 1e3
    );
    println!(
        "- Identical state after loading: {}",
        if before == after && now == now2 {
            "yes"
        } else {
            "NO"
        }
    );
    assert_eq!(before, after);

    // Resume on the "new worker" and check that it goes on exactly like the original.
    let mut resumed = Sim::resume(city2, now2, refresh_min * MINUTE);
    resumed.run_until(now2 + 6 * 3600);
    sim.run_until(now + 6 * 3600);
    let same = snapshot::fingerprint(&resumed.city) == snapshot::fingerprint(&sim.city);
    println!(
        "- After 6 more game hours, the migrated copy and the original match: {}",
        if same {
            "yes (deterministic simulation)"
        } else {
            "no"
        }
    );

    // With the `metrics` feature (on by default in the benchmark): time per block.
    sim_core::metrics::flush();
    let table = sim_core::metrics::table();
    if !table.is_empty() {
        println!("\n## Time per block (metrics)\n\n{table}");
    }
}
