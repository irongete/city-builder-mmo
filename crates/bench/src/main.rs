//! Benchmark del prototipo: una ciudad (un hexágono) en un solo hilo.
//!
//! Uso: cargo run --release -p bench -- [ciudadanos] [días] [minutos_refresco_tráfico]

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
            out.push('.');
        }
        out.push(ch);
    }
    out
}

fn eur(c: i64) -> String {
    format!("{} €", n((c / 100).max(0) as u64))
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
        "# Prototipo de worker: {} ciudadanos, {} días, refresco de tráfico cada {} min\n",
        n(citizens as u64),
        days,
        refresh_min
    );

    // --- Generación ---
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
    println!("## Ciudad generada");
    println!(
        "- Rejilla de calles: {}×{} cruces ({} nodos, {} tramos), {:.1} km de lado",
        city.roads.w,
        city.roads.h,
        n(city.roads.num_nodes() as u64),
        n(city.roads.num_edges() as u64),
        city.roads.w as f64 / 10.0
    );
    println!(
        "- Edificios: {} viviendas, {} comercios, {} oficinas/industria, {} colegios",
        n(rep.buildings_by_kind[BuildingKind::Residential as usize] as u64),
        n(rep.buildings_by_kind[BuildingKind::Shop as usize] as u64),
        n(rep.buildings_by_kind[BuildingKind::Office as usize] as u64),
        n(rep.buildings_by_kind[BuildingKind::School as usize] as u64)
    );
    println!(
        "- Viviendas: {} unidades, {} ocupadas por {} hogares",
        n(rep.housing_units),
        n(rep.occupied_units),
        n(rep.households as u64)
    );
    println!("- Ciudadanos: {} ({} en edad de trabajar, {} con empleo; {} en edad escolar, {} con plaza; {} jubilados)",
        n(nc as u64), n(rep.adults_of_working_age as u64), n(rep.employed as u64), n(rep.children as u64), n(rep.schooled as u64), n(rep.retired as u64));
    println!(
        "- Ejemplo: ciudadano 0 = {}, ciudadano 1 = {}",
        city.citizen_name(0),
        city.citizen_name(1)
    );
    println!("- Tiempo de generación: {:.2} s (de ellos, estructura CCH de calles {:.2} s con {} arcos, primera personalización {:.0} ms)\n",
        gen.as_secs_f64(), city.roads.stats.structure_build.as_secs_f64(), n(city.roads.stats.cch_arcs as u64), city.roads.stats.initial_prepare.as_secs_f64() * 1e3);

    let money0 = city.total_money();
    let mut sim = Sim::new(city, 0, refresh_min * MINUTE);

    // --- Simulación ---
    let verbose = std::env::var("PROGRESS").is_ok();
    for h in 1..=days * 24 {
        sim.run_until(h * 3600);
        if verbose {
            let rs = &sim.city.roads.stats;
            eprintln!("  {:>3} h juego | {:>7.1} s reales | {} eventos | rutas {:.1} µs | refresco medio {:.0} ms máx {:.0} ms | congestión máx ×{:.1}",
                h, sim.stats.sim_wall.as_secs_f64(), sim.stats.events,
                rs.query_total.as_secs_f64() * 1e6 / rs.queries.max(1) as f64,
                rs.refresh_total.as_secs_f64() * 1e3 / rs.refreshes.max(1) as f64, rs.refresh_max.as_secs_f64() * 1e3, rs.max_congestion_factor);
        }
    }
    let st = sim.stats.clone();
    let rs = sim.city.roads.stats.clone();
    let wall = st.sim_wall.as_secs_f64();
    let sim_secs = (days * DAY) as f64;
    println!("## Simulación ({} días de juego)", days);
    println!(
        "- Tiempo real empleado: {:.2} s → {:.0}× más rápido que tiempo real",
        wall,
        sim_secs / wall
    );
    println!(
        "- Eventos procesados: {} ({:.0} por ciudadano y día)",
        n(st.events),
        st.events as f64 / nc as f64 / days as f64
    );
    println!("- Rendimiento: {} eventos/s en un hilo (en tiempo real esta ciudad solo necesita {:.0} eventos/s)",
        n((st.events as f64 / wall) as u64), st.events as f64 / sim_secs);
    for (k, name) in ACTION_NAMES.iter().enumerate() {
        println!("    - {}: {}", name, n(st.events_by_action[k]));
    }
    println!(
        "- Viajes: {} ({:.1} por ciudadano y día), duración media {:.1} min",
        n(st.trips),
        st.trips as f64 / nc as f64 / days as f64,
        st.trip_seconds_total as f64 / st.trips.max(1) as f64 / 60.0
    );
    println!("- Rutas: {} consultas, {:.1} µs de media, {:.0} tramos por ruta; {:.0}% del tiempo de simulación",
        n(rs.queries), rs.query_total.as_secs_f64() * 1e6 / rs.queries.max(1) as f64, rs.path_edges_total as f64 / rs.queries.max(1) as f64,
        100.0 * rs.query_total.as_secs_f64() / wall);
    println!("- Refrescos de congestión: {} ({:.0} ms de media, {:.0} ms máx.); {:.0}% del tiempo de simulación; factor de congestión máximo ×{:.1}",
        rs.refreshes, rs.refresh_total.as_secs_f64() * 1e3 / rs.refreshes.max(1) as f64, rs.refresh_max.as_secs_f64() * 1e3,
        100.0 * rs.refresh_total.as_secs_f64() / wall, rs.max_congestion_factor);
    let cpu_day = wall / days as f64;
    let ev_wall = wall - rs.refresh_total.as_secs_f64();
    println!(
        "- Eventos y rutas sin contar los refrescos: {} eventos/s",
        n((st.events as f64 / ev_wall) as u64)
    );
    println!("- **Coste en tiempo real:** {:.1} s de CPU por día de juego → {:.4}% de un núcleo para mantener esta ciudad viva",
        cpu_day, 100.0 * cpu_day / DAY as f64);
    println!(
        "- Ocio: {} visitas; {} veces el local estaba lleno; {} veces no encontró sitio cerca",
        n(st.leisure_visits),
        n(st.leisure_full),
        n(st.leisure_no_venue)
    );
    println!("- Economía: sueldos {}, ventas {}, impuestos {} (tesorería: {}); {} nóminas sin pagar por falta de caja",
        eur(st.wages_paid), eur(st.sales), eur(st.taxes), eur(sim.city.treasury), n(st.wages_unpaid));
    let money1 = sim.city.total_money();
    println!(
        "- Libro contable: dinero total antes {} / después {} → {}\n",
        money0,
        money1,
        if money0 == money1 {
            "cuadra, no se ha creado ni perdido dinero"
        } else {
            "NO CUADRA"
        }
    );
    assert_eq!(money0, money1);

    // --- Memoria ---
    let col_c = nc * City::CITIZEN_BYTES;
    let col_b = nb * City::BUILDING_BYTES;
    println!("## Memoria");
    println!(
        "- Estado por ciudadano: {} B → {:.1} MB para {} ciudadanos",
        City::CITIZEN_BYTES,
        col_c as f64 / 1e6,
        n(nc as u64)
    );
    println!(
        "- Edificios: {} B cada uno → {:.1} MB",
        City::BUILDING_BYTES,
        col_b as f64 / 1e6
    );
    println!(
        "- Cola de eventos: {:.1} MB",
        sim.wheel.heap_bytes() as f64 / 1e6
    );
    println!(
        "- Memoria total del proceso (incluye red de calles preprocesada): {:.0} MB\n",
        rss_mb()
    );

    // --- Snapshot y migración ---
    let now = sim.now();
    let before = snapshot::fingerprint(&sim.city);
    let (data, sr) = snapshot::save(&sim.city, now);
    let (city2, now2, lr) = snapshot::load(&data);
    let after = snapshot::fingerprint(&city2);
    println!("## Snapshot (lo que viaja al mover la ciudad de worker)");
    println!(
        "- Tamaño: {:.1} MB sin comprimir, {:.1} MB con zstd",
        sr.raw_bytes as f64 / 1e6,
        sr.compressed_bytes as f64 / 1e6
    );
    println!(
        "- Guardar: {:.0} ms serializar + {:.0} ms comprimir",
        sr.serialize.as_secs_f64() * 1e3,
        sr.compress.as_secs_f64() * 1e3
    );
    println!("- Cargar: {:.0} ms descomprimir + {:.0} ms deserializar + {:.0} ms reconstruir la red de calles",
        lr.decompress.as_secs_f64() * 1e3, lr.deserialize.as_secs_f64() * 1e3, lr.roads_prepare.as_secs_f64() * 1e3);
    println!(
        "- A 10 Gbit/s la transferencia tarda unos {:.0} ms",
        sr.compressed_bytes as f64 * 8.0 / 10e9 * 1e3
    );
    println!(
        "- Estado idéntico tras cargar: {}",
        if before == after && now == now2 {
            "sí"
        } else {
            "NO"
        }
    );
    assert_eq!(before, after);

    // Reanudar en el "nuevo worker" y comprobar que sigue igual que el original.
    let mut resumed = Sim::resume(city2, now2, refresh_min * MINUTE);
    resumed.run_until(now2 + 6 * 3600);
    sim.run_until(now + 6 * 3600);
    let same = snapshot::fingerprint(&resumed.city) == snapshot::fingerprint(&sim.city);
    println!(
        "- Tras 6 h más de juego, la copia migrada y la original coinciden: {}",
        if same {
            "sí (simulación determinista)"
        } else {
            "no"
        }
    );

    // Con la feature `metricas` (por defecto en el benchmark): tiempo por bloque.
    sim_core::metrics::volcar();
    let tabla = sim_core::metrics::tabla();
    if !tabla.is_empty() {
        println!("\n## Tiempo por bloque (métricas)\n\n{tabla}");
    }
}
