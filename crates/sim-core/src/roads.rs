//! Red de calles de un hexágono y cálculo de rutas.
//!
//! Prototipo: rejilla de W×H cruces separados 100 m. Una de cada 10 calles es avenida
//! (60 km/h), el resto calles locales (30 km/h).
//!
//! Rutas en tres capas, como dice el diseño:
//! 1. Estructura CCH (orden de disección anidada + atajos). Se rehace al construir calles.
//! 2. Consultas de ruta sobre esa estructura.
//! 3. Congestión: cada viaje real suma carga a sus tramos. Cada pocos minutos de juego
//!    la carga se convierte en nuevos tiempos de recorrido y se aplican a la CCH con una
//!    personalización, cuyo coste no depende de cuánto atasco haya.
//!
//! Nota: una primera versión usaba una CH clásica (crate `fast_paths`) re-preparada con
//! orden fijo. Con 1 millón de habitantes, en hora punta (congestión ×10) un refresco
//! pasó de 0,2 s a 237 s y las consultas de 6 µs a 274 µs. De ahí la CCH.

use crate::cch::{self, Cch};
use std::time::{Duration, Instant};

/// Pesos en décimas de segundo.
const ARTERIAL_DS: u32 = 60;
const LOCAL_DS: u32 = 120;
const ARTERIAL_CAP_PER_HOUR: u32 = 1800;
const LOCAL_CAP_PER_HOUR: u32 = 600;
/// Tiempo fijo por viaje (salir, aparcar, caminar), en segundos.
pub const TRIP_OVERHEAD_S: u32 = 120;

pub struct Roads {
    pub w: u32,
    pub h: u32,
    base: Vec<u32>,
    cap_per_hour: Vec<u32>,
    /// Viajes que han pasado por cada tramo en la ventana actual.
    load: Vec<u32>,
    weight: Vec<u32>,
    /// 1 si el tramo está construido. La estructura CCH cubre toda la rejilla posible, así
    /// que construir una calle es solo cambiar un peso de "infinito" a su valor real.
    built: Vec<u8>,
    cch: Cch,
    path: Vec<u32>,
    pub stats: RoadStats,
}

#[derive(Default, Clone, Debug)]
pub struct RoadStats {
    /// Construir la estructura CCH (pasaría al construir o demoler calles).
    pub structure_build: Duration,
    /// Primera personalización con los pesos iniciales.
    pub initial_prepare: Duration,
    pub cch_arcs: usize,
    pub refreshes: u32,
    pub refresh_total: Duration,
    pub refresh_max: Duration,
    pub queries: u64,
    pub query_total: Duration,
    pub path_edges_total: u64,
    pub max_congestion_factor: f32,
}

impl Roads {
    fn layout(w: u32, h: u32) -> (Vec<u32>, Vec<u32>) {
        let n = ((w - 1) * h + w * (h - 1)) as usize;
        let mut base = Vec::with_capacity(n);
        let mut cap = Vec::with_capacity(n);
        for y in 0..h {
            for _x in 0..w - 1 {
                let art = y % 10 == 0;
                base.push(if art { ARTERIAL_DS } else { LOCAL_DS });
                cap.push(if art {
                    ARTERIAL_CAP_PER_HOUR
                } else {
                    LOCAL_CAP_PER_HOUR
                });
            }
        }
        for _y in 0..h - 1 {
            for x in 0..w {
                let art = x % 10 == 0;
                base.push(if art { ARTERIAL_DS } else { LOCAL_DS });
                cap.push(if art {
                    ARTERIAL_CAP_PER_HOUR
                } else {
                    LOCAL_CAP_PER_HOUR
                });
            }
        }
        (base, cap)
    }

    fn edges(w: u32, h: u32) -> Vec<(u32, u32)> {
        let mut e = Vec::with_capacity(((w - 1) * h + w * (h - 1)) as usize);
        for y in 0..h {
            for x in 0..w - 1 {
                let n = y * w + x;
                e.push((n, n + 1));
            }
        }
        for y in 0..h - 1 {
            for x in 0..w {
                let n = y * w + x;
                e.push((n, n + w));
            }
        }
        e
    }

    /// Crea la rejilla y la prepara desde cero (lo que pasaría al construir calles).
    pub fn grid(w: u32, h: u32) -> Self {
        let (base, _) = Self::layout(w, h);
        let order = cch::grid_nested_dissection(w, h);
        Self::from_parts(
            w,
            h,
            base,
            vec![0; ((w - 1) * h + w * (h - 1)) as usize],
            order,
        )
    }

    /// Reconstruye la red a partir de un snapshot: pesos, carga y orden de nodos guardados.
    pub fn from_parts(w: u32, h: u32, weight: Vec<u32>, load: Vec<u32>, order: Vec<u32>) -> Self {
        let (base, cap) = Self::layout(w, h);
        let edges = Self::edges(w, h);
        debug_assert!(edges
            .iter()
            .enumerate()
            .all(|(i, &(a, b))| Self::edge_id(w, h, a, b) == i));
        let t0 = Instant::now();
        let mut cch = Cch::build((w * h) as usize, &edges, &order);
        let structure_build = t0.elapsed();
        let t1 = Instant::now();
        cch.customize(&weight);
        let initial_prepare = t1.elapsed();
        let cch_arcs = cch.num_arcs();
        let built = weight.iter().map(|&w| (w < cch::INF) as u8).collect();
        Roads {
            built,
            w,
            h,
            base,
            cap_per_hour: cap,
            load,
            weight,
            cch,
            path: Vec::new(),
            stats: RoadStats {
                structure_build,
                initial_prepare,
                cch_arcs,
                ..Default::default()
            },
        }
    }

    pub fn num_nodes(&self) -> u32 {
        self.w * self.h
    }

    pub fn num_edges(&self) -> usize {
        self.base.len()
    }

    #[inline]
    pub fn node(&self, x: u32, y: u32) -> u32 {
        y * self.w + x
    }

    #[inline]
    pub fn xy(&self, n: u32) -> (u32, u32) {
        (n % self.w, n / self.w)
    }

    #[inline]
    fn edge_id(w: u32, h: u32, a: u32, b: u32) -> usize {
        let (ax, ay) = (a % w, a / w);
        let (bx, by) = (b % w, b / w);
        if ay == by {
            (ay * (w - 1) + ax.min(bx)) as usize
        } else {
            ((w - 1) * h + ay.min(by) * w + ax) as usize
        }
    }

    /// Calcula la ruta, suma su carga al tráfico y devuelve la duración del viaje en segundos.
    pub fn route(&mut self, from: u32, to: u32) -> u32 {
        if from == to {
            return TRIP_OVERHEAD_S;
        }
        let t0 = Instant::now();
        let mut path = std::mem::take(&mut self.path);
        let secs = match self.cch.query(from, to, &mut path) {
            Some(weight) => {
                for pair in path.windows(2) {
                    let e = Self::edge_id(self.w, self.h, pair[0], pair[1]);
                    self.load[e] += 1;
                }
                self.stats.path_edges_total += (path.len().saturating_sub(1)) as u64;
                weight / 10 + TRIP_OVERHEAD_S
            }
            None => TRIP_OVERHEAD_S,
        };
        self.path = path;
        self.stats.query_total += t0.elapsed();
        self.stats.queries += 1;
        secs
    }

    /// Convierte la carga de la ventana en tiempos nuevos (curva BPR) y vuelve a preparar.
    pub fn refresh_congestion(&mut self, window_secs: u32) {
        let t0 = Instant::now();
        let hours = window_secs as f32 / 3600.0;
        let mut max_f = 1.0f32;
        for e in 0..self.base.len() {
            let cap = self.cap_per_hour[e] as f32 * hours;
            let vc = self.load[e] as f32 / cap;
            let f = (1.0 + 0.15 * vc.powi(4)).min(10.0);
            max_f = max_f.max(f);
            self.weight[e] = if self.built[e] != 0 {
                (self.base[e] as f32 * f) as u32
            } else {
                cch::INF
            };
            self.load[e] = 0;
        }
        self.cch.customize(&self.weight);
        let dt = t0.elapsed();
        self.stats.refreshes += 1;
        self.stats.refresh_total += dt;
        self.stats.refresh_max = self.stats.refresh_max.max(dt);
        self.stats.max_congestion_factor = self.stats.max_congestion_factor.max(max_f);
    }

    pub fn weights(&self) -> &[u32] {
        &self.weight
    }

    /// Rejilla en la que solo están construidos los tramos marcados.
    pub fn grid_partial(w: u32, h: u32, built: &[u8]) -> Self {
        let (base, _) = Self::layout(w, h);
        let weight = base
            .iter()
            .zip(built)
            .map(|(&b, &k)| if k != 0 { b } else { cch::INF })
            .collect();
        let order = cch::grid_nested_dissection(w, h);
        Self::from_parts(w, h, weight, vec![0; base.len()], order)
    }

    pub fn is_built(&self, e: usize) -> bool {
        self.built[e] != 0
    }

    pub fn built(&self) -> &[u8] {
        &self.built
    }

    /// Id del tramo entre dos cruces vecinos, si lo son.
    pub fn edge_between(&self, a: u32, b: u32) -> Option<usize> {
        let (ax, ay) = self.xy(a);
        let (bx, by) = self.xy(b);
        if a >= self.num_nodes() || b >= self.num_nodes() || ax.abs_diff(bx) + ay.abs_diff(by) != 1
        {
            return None;
        }
        Some(Self::edge_id(self.w, self.h, a, b))
    }

    /// Construye tramos y actualiza las rutas al momento: la estructura CCH no cambia,
    /// basta con una personalización.
    pub fn build_edges(&mut self, edges: &[usize]) {
        for &e in edges {
            self.built[e] = 1;
            self.weight[e] = self.base[e];
        }
        self.cch.customize(&self.weight);
    }

    /// ¿Tiene el cruce algún tramo construido?
    pub fn touches_road(&self, n: u32) -> bool {
        let (x, y) = self.xy(n);
        let mut nb = Vec::with_capacity(4);
        if x > 0 {
            nb.push(n - 1);
        }
        if x + 1 < self.w {
            nb.push(n + 1);
        }
        if y > 0 {
            nb.push(n - self.w);
        }
        if y + 1 < self.h {
            nb.push(n + self.w);
        }
        nb.into_iter()
            .any(|m| self.edge_between(n, m).is_some_and(|e| self.built[e] != 0))
    }

    pub fn reachable(&mut self, a: u32, b: u32) -> bool {
        a == b || self.cch.distance(a, b) < cch::INF
    }

    /// Nodos de la última ruta calculada.
    pub fn last_path(&self) -> &[u32] {
        &self.path
    }

    pub fn loads(&self) -> &[u32] {
        &self.load
    }

    pub fn order(&self) -> &[u32] {
        self.cch.order()
    }
}
