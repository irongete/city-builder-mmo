//! Benchmark del paso 3: varias ciudades en varios workers, con viajes entre ellas y
//! una ciudad movida de worker en caliente.
//!
//! Uso: cargo run --release -p bench --bin world -- [ciudades] [ciudadanos_por_ciudad] [workers] [días]

use sim_core::sim::ACTION_NAMES;
use sim_core::time::{DAY, HOUR, MINUTE};
use sim_core::world::{World, WorldParams};

fn n(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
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
        "- Personas {}: {} presentes + {} en la carretera entre ciudades = {} (población {}) → {}",
        when,
        n(present as u64),
        n(transit_n as u64),
        n((present + transit_n) as u64),
        n(w.total_population as u64),
        if present + transit_n == w.total_population {
            "nadie duplicado ni perdido"
        } else {
            "ERROR"
        }
    ) + &format!(
        "\n- Dinero {}: {} céntimos (incluido el que viaja con la gente) vs {} al inicio → {}",
        when,
        money,
        w.initial_money,
        if money == w.initial_money {
            "cuadra"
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
        "# Paso 3: {} ciudades × {} ciudadanos en {} workers, {} días\n",
        cities,
        n(per_city as u64),
        workers,
        days
    );

    // --- Mundo A: con migraciones en caliente ---
    let mut w = World::new(params(cities, per_city, workers));
    println!("## Mundo");
    println!(
        "- Población total: {} en {} ciudades (anillo de hexágonos vecinos)",
        n(w.total_population as u64),
        cities
    );
    println!(
        "- Personas con empleo en una ciudad vecina: {} ({:.1}% de la población)",
        n(w.cross_jobs as u64),
        100.0 * w.cross_jobs as f64 / w.total_population as f64
    );
    println!(
        "- Generación en paralelo: {:.2} s\n",
        w.gen_time.as_secs_f64()
    );

    // Migraciones: a las 7:30 del primer día (hora punta, con gente cruzando) se mueve la
    // ciudad 0 a otro worker, y a mediodía del segundo día la 1.
    let plan = [(7 * HOUR + 30 * MINUTE, 0u32), (DAY + 12 * HOUR, 1u32)];
    for &(at, hex) in &plan {
        if at < days * DAY && hex < cities && workers > 1 {
            w.run_until(at);
            let (from, _) = w.directory[&hex];
            w.migrate(hex, (from + 1) % workers);
        }
    }
    // Foto a las 13:00 del último día: mucha gente trabajando o de turismo en otra ciudad.
    let noon = (days - 1) * DAY + 13 * HOUR;
    w.run_until(noon);
    let rep_noon = w.report();
    let check_noon = check(&w, &rep_noon, "a las 13:00 del último día");
    w.run_until(days * DAY);
    let rep = w.report();

    println!("## Simulación");
    let wall = w.wall.as_secs_f64();
    println!(
        "- Tiempo real: {:.1} s para {} días → {:.0}× tiempo real",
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
    println!("- Pasos de 60 s de juego: {}; el worker más lento tarda {:.1} ms de mediana y {:.0} ms en el peor paso (en tiempo real hay 60.000 ms)",
        n(w.steps), busy[busy.len() / 2], busy[busy.len() - 1]);
    let total_events: u64 = rep.iter().map(|r| r.stats.events).sum();
    let mut by_action = [0u64; ACTION_NAMES.len()];
    for r in &rep {
        for (k, v) in r.stats.events_by_action.iter().enumerate() {
            by_action[k] += v;
        }
    }
    println!(
        "- Eventos: {} ({:.1} por ciudadano y día)",
        n(total_events),
        total_events as f64 / w.total_population as f64 / days as f64
    );
    println!(
        "- Salidas hacia otra ciudad: {} · Entradas: {}",
        n(by_action[9]),
        n(by_action[10])
    );
    let tourist: u64 = rep.iter().map(|r| r.stats.tourist_trips).sum();
    let dups: u64 = rep.iter().map(|r| r.stats.duplicates_ignored).sum();
    println!("- Viajes de turismo a otra ciudad: {}", n(tourist));
    println!("- Traspasos encaminados: {} (incluye {} duplicados inyectados a propósito; {} descartados por el destino)",
        n(w.transfers_routed), n(w.duplicates_injected), n(dups));
    println!();

    println!("## Ciudades a las 13:00 del último día");
    println!("| Ciudad | Worker | Presentes | Visitantes | Residentes fuera | Ventas acumuladas | Impuestos acumulados | Refresco de tráfico |");
    println!("| --- | --- | --- | --- | --- | --- | --- | --- |");
    for r in &rep_noon {
        println!(
            "| {} | {} | {} | {} | {} | {} € | {} € | {:.0} ms |",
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

    println!("## Migraciones en caliente");
    for m in &w.migrations {
        println!("- Ciudad {} del worker {} al {} ({}): {:.0} ms en total (guardar {:.0} ms, snapshot {:.1} MB, cargar {:.0} ms de los que {:.0} ms son la estructura de calles); {} viajeros en camino hacia ella redirigidos al nuevo worker",
            m.hex, m.from, m.to, sim_core::time::fmt(m.at), m.total.as_secs_f64() * 1e3,
            (m.save.serialize + m.save.compress).as_secs_f64() * 1e3, m.save.compressed_bytes as f64 / 1e6,
            (m.load.decompress + m.load.deserialize + m.load.roads_prepare).as_secs_f64() * 1e3, m.load.roads_prepare.as_secs_f64() * 1e3,
            n(m.in_flight_rerouted as u64));
    }
    println!();

    println!("## Invariantes");
    println!("{}", check_noon);
    println!("{}", check(&w, &rep, "a medianoche, al final"));
    let fp_a: Vec<u64> = rep.iter().map(|r| r.fingerprint).collect();
    drop(w);

    // --- Mundo B: mismo mundo con un solo worker y sin migraciones ---
    let mut b = World::new(WorldParams {
        duplicate_every: 0,
        ..params(cities, per_city, 1)
    });
    b.run_until(days * DAY);
    let fp_b: Vec<u64> = b.report().iter().map(|r| r.fingerprint).collect();
    println!(
        "- Mismo mundo en 1 worker, sin migraciones ni duplicados: estado final {}",
        if fp_a == fp_b {
            "idéntico ciudad a ciudad (las migraciones y los duplicados no alteran nada)"
        } else {
            "DISTINTO"
        }
    );
    println!(
        "- Tiempo con 1 worker: {:.1} s (con {} workers: {:.1} s)",
        b.wall.as_secs_f64(),
        workers,
        wall
    );
    assert_eq!(fp_a, fp_b);

    // Con la feature `metricas` (por defecto en el benchmark): tiempo por bloque.
    sim_core::metrics::volcar();
    let tabla = sim_core::metrics::tabla();
    if !tabla.is_empty() {
        println!("\n## Tiempo por bloque (métricas)\n\n{tabla}");
    }
}
