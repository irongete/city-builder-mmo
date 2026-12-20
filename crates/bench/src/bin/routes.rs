//! Microbenchmark de rutas CCH sobre la rejilla de una ciudad de 1M.
use sim_core::cch::{grid_nested_dissection, Cch};
use sim_core::rng::Rng;
use std::time::Instant;

fn main() {
    let side: u32 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(183);
    let mut edges = Vec::new();
    for y in 0..side {
        for x in 0..side - 1 {
            let n = y * side + x;
            edges.push((n, n + 1));
        }
    }
    for y in 0..side - 1 {
        for x in 0..side {
            let n = y * side + x;
            edges.push((n, n + side));
        }
    }
    let n = (side * side) as usize;
    let order = grid_nested_dissection(side, side);
    let t = Instant::now();
    let mut cch = Cch::build(n, &edges, &order);
    println!("estructura: {:?}, {} arcos", t.elapsed(), cch.num_arcs());
    let mut rng = Rng::new(1);
    let w: Vec<u32> = edges.iter().map(|_| rng.range(60, 600)).collect();
    let t = Instant::now();
    cch.customize(&w);
    println!("personalización: {:?}", t.elapsed());
    let q: Vec<(u32, u32)> = (0..200_000)
        .map(|_| (rng.below(n as u32), rng.below(n as u32)))
        .collect();
    let mut path = Vec::new();
    let t = Instant::now();
    let mut s = 0u64;
    for &(a, b) in &q {
        s += cch.distance(a, b) as u64;
    }
    println!(
        "solo distancia: {:.2} µs",
        t.elapsed().as_secs_f64() * 1e6 / q.len() as f64
    );
    let t = Instant::now();
    let mut len = 0;
    for &(a, b) in &q {
        s += cch.query(a, b, &mut path).unwrap() as u64;
        len += path.len();
    }
    println!(
        "con ruta: {:.2} µs, {:.0} nodos por ruta ({})",
        t.elapsed().as_secs_f64() * 1e6 / q.len() as f64,
        len as f64 / q.len() as f64,
        s % 7
    );
}
