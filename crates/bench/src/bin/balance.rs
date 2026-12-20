//! Compara el mismo mundo con y sin reparto automático por carga.
//!
//! Uso: cargo run --release -p bench --bin balance -- [ciudades] [ciudadanos_por_ciudad] [workers] [días]

use sim_core::time::{fmt, DAY, HOUR, MINUTE};
use sim_core::world::{World, WorldParams};

fn params(cities: u32, per_city: u32, workers: u32, rebalance: bool) -> WorldParams {
    WorldParams {
        cities,
        citizens_per_city: per_city,
        workers,
        seed: 42,
        commute_share: 0.15,
        tourism_chance: 0.15,
        step_s: 60,
        congestion_refresh_s: 15 * MINUTE,
        duplicate_every: 0,
        rebalance_every_s: if rebalance { HOUR } else { 0 },
        size_variation: 0.5,
        record_trips: false,
        small_start: false,
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let cities: u32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(8);
    let per_city: u32 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(150_000);
    let workers: u32 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(4);
    let days: u32 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(1);
    let p = params(cities, per_city, workers, false);
    println!(
        "# Reparto por carga: {} ciudades de tamaño variable ({}), {} workers, {} día(s)\n",
        cities,
        (0..cities)
            .map(|h| p.city_size(h).to_string())
            .collect::<Vec<_>>()
            .join(", "),
        workers,
        days
    );

    let mut fps = Vec::new();
    let mut rows = Vec::new();
    for (label, w, rb) in [
        ("1 worker", 1, false),
        ("reparto fijo", workers, false),
        ("reparto por carga", workers, true),
    ] {
        let mut world = World::new(params(cities, per_city, w, rb));
        world.run_until(days * DAY);
        let fp: Vec<u64> = world.report().iter().map(|r| r.fingerprint).collect();
        fps.push(fp);
        let mut busy: Vec<f64> = world
            .step_busy_max
            .iter()
            .map(|d| d.as_secs_f64() * 1e3)
            .collect();
        busy.sort_by(|a, b| a.partial_cmp(b).unwrap());
        rows.push((
            label,
            w,
            world.wall.as_secs_f64(),
            busy[busy.len() * 99 / 100],
            world.migrations.len(),
        ));
        if rb {
            println!("## Repartos");
            for r in &world.rebalances {
                if !r.moves.is_empty() {
                    let mv: Vec<String> = r
                        .moves
                        .iter()
                        .map(|(h, f, t)| format!("ciudad {} del worker {} al {}", h, f, t))
                        .collect();
                    println!(
                        "- {}: desequilibrio {:.2} → {:.2} ({})",
                        fmt(r.at),
                        r.imbalance_before,
                        r.imbalance_after,
                        mv.join("; ")
                    );
                }
            }
            let tail: Vec<String> = world
                .rebalances
                .iter()
                .rev()
                .take(4)
                .map(|r| format!("{:.2}", r.imbalance_before))
                .collect();
            println!(
                "- Desequilibrio en las últimas revisiones: {}\n",
                tail.join(", ")
            );
        }
    }
    println!("## Resultado");
    println!(
        "| Configuración | Workers | Tiempo | Aceleración vs 1 worker | Paso p99 | Migraciones |"
    );
    println!("| --- | --- | --- | --- | --- | --- |");
    let base = rows[0].2;
    for (label, w, t, p99, m) in &rows {
        println!(
            "| {} | {} | {:.1} s | {:.2}× | {:.0} ms | {} |",
            label,
            w,
            t,
            base / t,
            p99,
            m
        );
    }
    let same = fps.iter().all(|f| f == &fps[0]);
    println!(
        "\n- Estado final idéntico en las tres configuraciones: {}",
        if same { "sí" } else { "NO" }
    );
    assert!(same);
}
