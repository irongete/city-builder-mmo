//! Red de calles de un hexágono y cálculo de rutas.
//!
//! La red es un grafo libre, como en Cities: Skylines. Cada cruce es un nodo con posición
//! en metros y cada tramo une dos cruces con una curva (Bézier cuadrática: un punto de
//! control; si está en el centro, el tramo es recto). Al construir una calle que cruza
//! otra se crea un cruce nuevo y se parten los tramos.
//!
//! Las ciudades grandes de prueba se generan como una rejilla de 100 m, que es solo un
//! caso particular del mismo grafo.
//!
//! Rutas en tres capas, como dice el diseño:
//! 1. Estructura CCH (orden de disección anidada + atajos). Se rehace al cambiar la forma
//!    de la red (construir o demoler calles).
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

/// Velocidades en m/s.
const AVENUE_SPEED: f32 = 60.0 / 3.6;
const LOCAL_SPEED: f32 = 30.0 / 3.6;
const AVENUE_CAP_PER_HOUR: u32 = 1800;
const LOCAL_CAP_PER_HOUR: u32 = 600;
/// Tiempo fijo por viaje (salir, aparcar, caminar), en segundos.
pub const TRIP_OVERHEAD_S: u32 = 120;
/// Distancia a la que un extremo de calle se engancha a un cruce o tramo existente.
pub const SNAP_M: f32 = 8.0;
/// Tramo más corto permitido.
pub const MIN_EDGE_M: f32 = 12.0;
/// Calle más larga que se puede pedir de una vez.
pub const MAX_ROAD_M: f32 = 3000.0;

pub const KIND_LOCAL: u8 = 0;
pub const KIND_AVENUE: u8 = 1;
/// Tramo demolido. Se queda en las listas para no cambiar los ids de los demás.
pub const KIND_DEAD: u8 = 255;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct P {
    pub x: f32,
    pub y: f32,
}

impl P {
    pub fn new(x: f32, y: f32) -> Self {
        P { x, y }
    }
    pub fn dist(self, o: P) -> f32 {
        ((self.x - o.x).powi(2) + (self.y - o.y).powi(2)).sqrt()
    }
    fn lerp(self, o: P, t: f32) -> P {
        P::new(self.x + (o.x - self.x) * t, self.y + (o.y - self.y) * t)
    }
}

/// Punto de una Bézier cuadrática.
#[inline]
pub fn bezier(a: P, c: P, b: P, t: f32) -> P {
    a.lerp(c, t).lerp(c.lerp(b, t), t)
}

/// Punto de control del trozo [t0, t1] de una Bézier cuadrática (blossom).
fn sub_ctrl(a: P, c: P, b: P, t0: f32, t1: f32) -> P {
    let k0 = (1.0 - t0) * (1.0 - t1);
    let k1 = (1.0 - t0) * t1 + t0 * (1.0 - t1);
    let k2 = t0 * t1;
    P::new(
        k0 * a.x + k1 * c.x + k2 * b.x,
        k0 * a.y + k1 * c.y + k2 * b.y,
    )
}

/// Longitud aproximada de la curva.
pub fn curve_len(a: P, c: P, b: P) -> f32 {
    let mut len = 0.0;
    let mut prev = a;
    for i in 1..=16 {
        let p = bezier(a, c, b, i as f32 / 16.0);
        len += prev.dist(p);
        prev = p;
    }
    len
}

/// Intersección de los segmentos p1-p2 y p3-p4: parámetros (s, u) en [0, 1].
fn seg_intersect(p1: P, p2: P, p3: P, p4: P) -> Option<(f32, f32)> {
    let d = (p2.x - p1.x) * (p4.y - p3.y) - (p2.y - p1.y) * (p4.x - p3.x);
    if d.abs() < 1e-6 {
        return None;
    }
    let s = ((p3.x - p1.x) * (p4.y - p3.y) - (p3.y - p1.y) * (p4.x - p3.x)) / d;
    let u = ((p3.x - p1.x) * (p2.y - p1.y) - (p3.y - p1.y) * (p2.x - p1.x)) / d;
    ((0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&u)).then_some((s, u))
}

/// Distancia de `p` al segmento a-b y parámetro del punto más cercano.
fn seg_dist(p: P, a: P, b: P) -> (f32, f32) {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p.dist(a.lerp(b, t)), t)
}

fn samples_for(len: f32) -> usize {
    ((len / 10.0).ceil() as usize).clamp(1, 64)
}

/// Desde dónde sale o adónde llega un viaje: un cruce, o un punto de un tramo (la
/// puerta de un edificio que da a esa calle).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Access {
    Node(u32),
    /// Tramo y posición en la curva (0 = cruce `a`, 1 = cruce `b`).
    Edge(u32, f32),
}

pub struct Roads {
    /// Si la red se generó como rejilla, su tamaño (solo informativo).
    pub w: u32,
    pub h: u32,
    pub node_pos: Vec<P>,
    pub edge_a: Vec<u32>,
    pub edge_b: Vec<u32>,
    /// Punto de control de la curva de cada tramo.
    pub edge_ctrl: Vec<P>,
    pub edge_kind: Vec<u8>,
    pub edge_len: Vec<f32>,
    /// Tiempo libre de cada tramo, en décimas de segundo.
    base: Vec<u32>,
    cap_per_hour: Vec<u32>,
    /// Viajes que han pasado por cada tramo en la ventana actual.
    load: Vec<u32>,
    weight: Vec<u32>,
    /// Vecinos de cada nodo: (nodo, tramo).
    adj: Vec<Vec<(u32, u32)>>,
    cch: Cch,
    path: Vec<u32>,
    pub stats: RoadStats,
}

#[derive(Default, Clone, Debug)]
pub struct RoadStats {
    /// Construir la estructura CCH (pasa al construir o demoler calles).
    pub structure_build: Duration,
    /// Primera personalización con los pesos iniciales.
    pub initial_prepare: Duration,
    pub cch_arcs: usize,
    pub rebuilds: u32,
    pub refreshes: u32,
    pub refresh_total: Duration,
    pub refresh_max: Duration,
    pub queries: u64,
    pub query_total: Duration,
    pub path_edges_total: u64,
    pub max_congestion_factor: f32,
}

/// Resultado de construir una calle.
#[derive(Debug, Default)]
pub struct RoadBuilt {
    pub new_edges: Vec<u32>,
    /// Tramos existentes que se han partido: (tramo original, tramo nuevo con la otra mitad).
    pub split: Vec<(u32, u32)>,
    pub length_m: f32,
}

impl Roads {
    fn edge_props(len: f32, kind: u8) -> (u32, u32) {
        let speed = if kind == KIND_AVENUE {
            AVENUE_SPEED
        } else {
            LOCAL_SPEED
        };
        let cap = if kind == KIND_AVENUE {
            AVENUE_CAP_PER_HOUR
        } else {
            LOCAL_CAP_PER_HOUR
        };
        (((len / speed) * 10.0).round().max(1.0) as u32, cap)
    }

    /// Red sin calles: solo los nodos dados (por ejemplo, el punto de entrada).
    pub fn empty(nodes: &[P]) -> Self {
        Self::from_parts(
            0,
            0,
            nodes.to_vec(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
            None,
            None,
        )
    }

    /// Rejilla de W×H cruces separados 100 m; una de cada 10 calles es avenida.
    pub fn grid(w: u32, h: u32) -> Self {
        let mut pos = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                pos.push(P::new(x as f32 * 100.0, y as f32 * 100.0));
            }
        }
        let (mut ea, mut eb, mut ec, mut ek) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut push = |a: u32, b: u32, avenue: bool| {
            ea.push(a);
            eb.push(b);
            ec.push(pos[a as usize].lerp(pos[b as usize], 0.5));
            ek.push(if avenue { KIND_AVENUE } else { KIND_LOCAL });
        };
        for y in 0..h {
            for x in 0..w - 1 {
                let n = y * w + x;
                push(n, n + 1, y % 10 == 0);
            }
        }
        for y in 0..h - 1 {
            for x in 0..w {
                let n = y * w + x;
                push(n, n + w, x % 10 == 0);
            }
        }
        let order = cch::grid_nested_dissection(w, h);
        Self::from_parts(w, h, pos, ea, eb, ec, ek, None, None, Some(order))
    }

    /// Reconstruye la red (también desde un snapshot, con pesos, carga y orden guardados).
    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        w: u32,
        h: u32,
        node_pos: Vec<P>,
        edge_a: Vec<u32>,
        edge_b: Vec<u32>,
        edge_ctrl: Vec<P>,
        edge_kind: Vec<u8>,
        weight: Option<Vec<u32>>,
        load: Option<Vec<u32>>,
        order: Option<Vec<u32>>,
    ) -> Self {
        let ne = edge_a.len();
        let mut r = Roads {
            w,
            h,
            node_pos,
            edge_a,
            edge_b,
            edge_ctrl,
            edge_kind,
            edge_len: Vec::with_capacity(ne),
            base: Vec::with_capacity(ne),
            cap_per_hour: Vec::with_capacity(ne),
            load: load.unwrap_or_else(|| vec![0; ne]),
            weight: Vec::new(),
            adj: Vec::new(),
            cch: Cch::build(0, &[], &[]),
            path: Vec::new(),
            stats: RoadStats::default(),
        };
        for e in 0..ne {
            let len = curve_len(
                r.node_pos[r.edge_a[e] as usize],
                r.edge_ctrl[e],
                r.node_pos[r.edge_b[e] as usize],
            );
            let (base, cap) = Self::edge_props(len, r.edge_kind[e]);
            r.edge_len.push(len);
            r.base.push(base);
            r.cap_per_hour.push(cap);
        }
        r.weight = weight.unwrap_or_else(|| r.base.clone());
        r.rebuild(order);
        r.stats.rebuilds = 0;
        r
    }

    /// Rehace adyacencias y estructura CCH tras cambiar la forma de la red.
    fn rebuild(&mut self, order: Option<Vec<u32>>) {
        let n = self.node_pos.len();
        self.adj = vec![Vec::new(); n];
        for e in 0..self.edge_a.len() {
            if self.edge_kind[e] == KIND_DEAD {
                continue;
            }
            let (a, b) = (self.edge_a[e], self.edge_b[e]);
            self.adj[a as usize].push((b, e as u32));
            self.adj[b as usize].push((a, e as u32));
        }
        let order = order.unwrap_or_else(|| geometric_nested_dissection(&self.node_pos, &self.adj));
        let edges: Vec<(u32, u32)> = self
            .edge_a
            .iter()
            .zip(&self.edge_b)
            .map(|(&a, &b)| (a, b))
            .collect();
        let t0 = Instant::now();
        self.cch = Cch::build(n, &edges, &order);
        self.stats.structure_build = t0.elapsed();
        let t1 = Instant::now();
        self.cch.customize(&self.weight);
        self.stats.initial_prepare = t1.elapsed();
        self.stats.cch_arcs = self.cch.num_arcs();
        self.stats.rebuilds += 1;
    }

    pub fn num_nodes(&self) -> u32 {
        self.node_pos.len() as u32
    }

    pub fn num_edges(&self) -> usize {
        self.edge_a.len()
    }

    /// Nodo (x, y) de una red generada como rejilla.
    #[inline]
    pub fn node(&self, x: u32, y: u32) -> u32 {
        y * self.w + x
    }

    pub fn is_dead(&self, e: usize) -> bool {
        self.edge_kind[e] == KIND_DEAD
    }

    /// Cruces a los que se llega desde `from` sin pasar por el tramo `skip`.
    pub fn reached_without(&self, from: u32, skip: u32) -> Vec<bool> {
        let mut seen = vec![false; self.node_pos.len()];
        let mut stack = vec![from];
        seen[from as usize] = true;
        while let Some(v) = stack.pop() {
            for &(u, e) in &self.adj[v as usize] {
                if e != skip && !seen[u as usize] {
                    seen[u as usize] = true;
                    stack.push(u);
                }
            }
        }
        seen
    }

    /// Demuele un tramo: deja de existir para las rutas y para el dibujo.
    pub fn remove_edge(&mut self, e: usize) {
        self.edge_kind[e] = KIND_DEAD;
        self.weight[e] = cch::INF;
        self.load[e] = 0;
        self.rebuild(None);
    }

    pub fn pos(&self, n: u32) -> P {
        self.node_pos[n as usize]
    }

    /// Puntos de la curva de un tramo (incluye los dos extremos).
    pub fn edge_points(&self, e: usize) -> Vec<P> {
        let (a, b) = (
            self.node_pos[self.edge_a[e] as usize],
            self.node_pos[self.edge_b[e] as usize],
        );
        let k = samples_for(self.edge_len[e]);
        (0..=k)
            .map(|i| bezier(a, self.edge_ctrl[e], b, i as f32 / k as f32))
            .collect()
    }

    /// Distancia de `p` al tramo `e`, con el parámetro aproximado del punto más cercano.
    pub fn dist_to_edge(&self, p: P, e: usize) -> (f32, f32) {
        let pts = self.edge_points(e);
        let k = (pts.len() - 1) as f32;
        let mut best = (f32::MAX, 0.0);
        for (i, w) in pts.windows(2).enumerate() {
            let (d, t) = seg_dist(p, w[0], w[1]);
            if d < best.0 {
                best = (d, (i as f32 + t) / k);
            }
        }
        best
    }

    fn edge_between(&self, a: u32, b: u32) -> Option<u32> {
        self.adj[a as usize]
            .iter()
            .find(|&&(m, _)| m == b)
            .map(|&(_, e)| e)
    }

    /// Calcula la ruta, suma su carga al tráfico y devuelve la duración del viaje en segundos.
    pub fn route(&mut self, from: u32, to: u32) -> u32 {
        if from == to {
            return TRIP_OVERHEAD_S;
        }
        let t0 = Instant::now();
        let mut path = std::mem::take(&mut self.path);
        let secs = match self.cch.query(from, to, &mut path) {
            Some(weight) if weight < cch::INF => {
                for pair in path.windows(2) {
                    if let Some(e) = self.edge_between(pair[0], pair[1]) {
                        self.load[e as usize] += 1;
                    }
                }
                self.stats.path_edges_total += (path.len().saturating_sub(1)) as u64;
                weight / 10 + TRIP_OVERHEAD_S
            }
            _ => {
                path.clear();
                TRIP_OVERHEAD_S
            }
        };
        self.path = path;
        self.stats.query_total += t0.elapsed();
        self.stats.queries += 1;
        secs
    }

    /// Ruta entre dos puntos de acceso: se prueba a salir por cada extremo del tramo de
    /// origen y a entrar por cada extremo del de destino, y se queda la más rápida. Si
    /// los dos están en el mismo tramo, puede ir directo sin pasar por ningún cruce
    /// (entonces `last_path` queda vacía).
    pub fn route_access(&mut self, from: Access, to: Access) -> u32 {
        let ends = |r: &Roads, a: Access| -> [(u32, u32); 2] {
            match a {
                Access::Node(n) => [(n, 0), (u32::MAX, 0)],
                Access::Edge(e, t) => {
                    let w = r.weight[e as usize] as f32;
                    [
                        (r.edge_a[e as usize], (w * t) as u32),
                        (r.edge_b[e as usize], (w * (1.0 - t)) as u32),
                    ]
                }
            }
        };
        if let (Access::Node(a), Access::Node(b)) = (from, to) {
            return self.route(a, b);
        }
        let t0 = Instant::now();
        let mut best = (cch::INF, u32::MAX, u32::MAX, 0u32, 0u32);
        if let (Access::Edge(e1, t1), Access::Edge(e2, t2)) = (from, to) {
            if e1 == e2 {
                let d = (self.weight[e1 as usize] as f32 * (t1 - t2).abs()) as u32;
                best = (d, u32::MAX, u32::MAX, 0, 0);
            }
        }
        let (fa, ta) = (ends(self, from), ends(self, to));
        for &(n1, c1) in fa.iter().filter(|x| x.0 != u32::MAX) {
            for &(n2, c2) in ta.iter().filter(|x| x.0 != u32::MAX) {
                let d = if n1 == n2 {
                    0
                } else {
                    self.cch.distance(n1, n2)
                };
                if d < cch::INF && c1 + d + c2 < best.0 {
                    best = (c1 + d + c2, n1, n2, c1, c2);
                }
            }
        }
        self.stats.query_total += t0.elapsed();
        if best.0 >= cch::INF {
            self.path.clear();
            return TRIP_OVERHEAD_S;
        }
        if best.1 == u32::MAX {
            // Directo por el mismo tramo.
            if let Access::Edge(e, _) = from {
                self.load[e as usize] += 1;
            }
            self.path.clear();
            return best.0 / 10 + TRIP_OVERHEAD_S;
        }
        for (acc, n) in [(from, best.1), (to, best.2)] {
            if let Access::Edge(e, _) = acc {
                let _ = n;
                self.load[e as usize] += 1;
            }
        }
        if best.1 == best.2 {
            self.path.clear();
            self.path.push(best.1);
            return best.0 / 10 + TRIP_OVERHEAD_S;
        }
        let mid = self.route(best.1, best.2) - TRIP_OVERHEAD_S;
        mid + (best.3 + best.4) / 10 + TRIP_OVERHEAD_S
    }

    /// Convierte la carga de la ventana en tiempos nuevos (curva BPR) y vuelve a preparar.
    pub fn refresh_congestion(&mut self, window_secs: u32) {
        let t0 = Instant::now();
        let hours = window_secs as f32 / 3600.0;
        let mut max_f = 1.0f32;
        for e in 0..self.base.len() {
            if self.edge_kind[e] == KIND_DEAD {
                continue;
            }
            let cap = self.cap_per_hour[e] as f32 * hours;
            let vc = self.load[e] as f32 / cap;
            let f = (1.0 + 0.15 * vc.powi(4)).min(10.0);
            max_f = max_f.max(f);
            self.weight[e] = (self.base[e] as f32 * f) as u32;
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

    /// El cruce existente más cercano a `p`, si está a menos de `r` metros.
    pub fn nearest_node(&self, p: P, r: f32) -> Option<u32> {
        let mut best = None;
        let mut bd = r;
        for (i, &q) in self.node_pos.iter().enumerate() {
            let d = q.dist(p);
            if d <= bd && (!self.adj[i].is_empty() || best.is_none()) {
                bd = d;
                best = Some(i as u32);
            }
        }
        best
    }

    fn add_node(&mut self, p: P) -> u32 {
        self.node_pos.push(p);
        self.adj.push(Vec::new());
        (self.node_pos.len() - 1) as u32
    }

    fn push_edge(&mut self, a: u32, b: u32, ctrl: P, kind: u8) -> u32 {
        let len = curve_len(self.node_pos[a as usize], ctrl, self.node_pos[b as usize]);
        let (base, cap) = Self::edge_props(len, kind);
        self.edge_a.push(a);
        self.edge_b.push(b);
        self.edge_ctrl.push(ctrl);
        self.edge_kind.push(kind);
        self.edge_len.push(len);
        self.base.push(base);
        self.cap_per_hour.push(cap);
        self.load.push(0);
        self.weight.push(base);
        let e = (self.edge_a.len() - 1) as u32;
        self.adj[a as usize].push((b, e));
        self.adj[b as usize].push((a, e));
        e
    }

    /// Parte el tramo `e` en `t` con un cruce nuevo. El tramo `e` se queda con la primera
    /// mitad; devuelve (cruce, tramo con la segunda mitad).
    fn split_edge(&mut self, e: usize, t: f32) -> (u32, u32) {
        let (a, b) = (self.edge_a[e], self.edge_b[e]);
        let (pa, pc, pb) = (
            self.node_pos[a as usize],
            self.edge_ctrl[e],
            self.node_pos[b as usize],
        );
        let m = self.add_node(bezier(pa, pc, pb, t));
        let c2 = sub_ctrl(pa, pc, pb, t, 1.0);
        let kind = self.edge_kind[e];
        // Primera mitad: reusa el id del tramo.
        self.edge_b[e] = m;
        self.edge_ctrl[e] = sub_ctrl(pa, pc, pb, 0.0, t);
        let len = curve_len(pa, self.edge_ctrl[e], self.node_pos[m as usize]);
        let (base, _) = Self::edge_props(len, kind);
        self.edge_len[e] = len;
        self.base[e] = base;
        self.weight[e] = base;
        self.adj[b as usize].retain(|&(_, x)| x != e as u32);
        for x in self.adj[a as usize].iter_mut() {
            if x.1 == e as u32 {
                x.0 = m;
            }
        }
        self.adj[m as usize].push((a, e as u32));
        let e2 = self.push_edge(m, b, c2, kind);
        (m, e2)
    }

    /// Construye una calle de `p0` a `p1` (curva si `ctrl` no está en el centro). Engancha
    /// los extremos a cruces o tramos cercanos y crea cruces donde corta otras calles.
    /// No cambia nada si devuelve error.
    pub fn build_road(
        &mut self,
        p0: P,
        ctrl: Option<P>,
        p1: P,
        kind: u8,
    ) -> Result<RoadBuilt, String> {
        let ctrl = ctrl.unwrap_or(p0.lerp(p1, 0.5));
        let total = curve_len(p0, ctrl, p1);
        if total < MIN_EDGE_M {
            return Err("La calle es demasiado corta".into());
        }
        if total > MAX_ROAD_M {
            return Err(format!("Como mucho {} m de una vez", MAX_ROAD_M as u32));
        }
        // Puntos de corte a lo largo de la calle nueva: (t, qué hay ahí).
        #[derive(Clone, Copy)]
        enum Hit {
            Node(u32),
            Edge(u32, f32),
            Free,
        }
        let snap = |r: &Roads, p: P| -> Hit {
            if let Some(n) = r.nearest_node(p, SNAP_M) {
                return Hit::Node(n);
            }
            let mut best = (SNAP_M, None);
            for e in 0..r.num_edges() {
                if r.is_dead(e) {
                    continue;
                }
                let (d, t) = r.dist_to_edge(p, e);
                if d < best.0 {
                    best = (d, Some((e as u32, t)));
                }
            }
            match best.1 {
                Some((e, t)) => Hit::Edge(e, t),
                None => Hit::Free,
            }
        };
        let mut hits: Vec<(f32, Hit)> = vec![(0.0, snap(self, p0)), (1.0, snap(self, p1))];
        let k = samples_for(total);
        let pts: Vec<P> = (0..=k)
            .map(|i| bezier(p0, ctrl, p1, i as f32 / k as f32))
            .collect();
        for e in 0..self.num_edges() {
            if self.is_dead(e) {
                continue;
            }
            let other = self.edge_points(e);
            let ko = (other.len() - 1) as f32;
            for (i, s) in pts.windows(2).enumerate() {
                for (j, o) in other.windows(2).enumerate() {
                    if let Some((u, v)) = seg_intersect(s[0], s[1], o[0], o[1]) {
                        let t = (i as f32 + u) / k as f32;
                        let te = (j as f32 + v) / ko;
                        let p = bezier(p0, ctrl, p1, t);
                        // Cerca de un extremo de la calle nueva ya lo cubre el enganche.
                        if p.dist(p0) < SNAP_M || p.dist(p1) < SNAP_M {
                            continue;
                        }
                        let hit = match self.nearest_node(p, SNAP_M) {
                            Some(n) => Hit::Node(n),
                            None => Hit::Edge(e as u32, te),
                        };
                        hits.push((t, hit));
                    }
                }
            }
        }
        // Cruces existentes por los que pasa la calle sin cortar ningún tramo.
        for n in 0..self.num_nodes() {
            let q = self.node_pos[n as usize];
            if q.dist(p0) < SNAP_M || q.dist(p1) < SNAP_M || self.adj[n as usize].is_empty() {
                continue;
            }
            let mut best = (f32::MAX, 0.0);
            for (i, s) in pts.windows(2).enumerate() {
                let (d, u) = seg_dist(q, s[0], s[1]);
                if d < best.0 {
                    best = (d, (i as f32 + u) / k as f32);
                }
            }
            if best.0 < SNAP_M {
                hits.push((best.1, Hit::Node(n)));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Juntar cortes muy cercanos (el mismo cruce visto desde dos tramos).
        let mut merged: Vec<(f32, Hit)> = Vec::new();
        for h in hits {
            if let Some(last) = merged.last() {
                let pa = bezier(p0, ctrl, p1, last.0);
                let pb = bezier(p0, ctrl, p1, h.0);
                if pa.dist(pb) < MIN_EDGE_M {
                    // Gana un cruce existente frente a un corte nuevo, y los extremos.
                    let keep_last = matches!(last.1, Hit::Node(_)) || last.0 == 0.0;
                    if !keep_last || h.0 == 1.0 {
                        let l = merged.len() - 1;
                        merged[l] = h;
                    }
                    continue;
                }
            }
            merged.push(h);
        }
        if merged.len() < 2 || merged[0].0 != 0.0 {
            return Err("La calle es demasiado corta".into());
        }
        let mut built = RoadBuilt {
            length_m: total,
            ..Default::default()
        };
        // Aplicar: resolver cada corte a un cruce.
        let mut nodes: Vec<(f32, u32)> = Vec::with_capacity(merged.len());
        let mut pending_splits: Vec<(u32, f32, f32)> = Vec::new(); // (tramo, t en tramo, t nuevo)
        for &(t, h) in &merged {
            match h {
                Hit::Node(n) => nodes.push((t, n)),
                Hit::Free => {
                    let n = self.add_node(bezier(p0, ctrl, p1, t));
                    nodes.push((t, n));
                }
                Hit::Edge(e, te) => {
                    pending_splits.push((e, te, t));
                    nodes.push((t, u32::MAX));
                }
            }
        }
        // Partir tramos. Un mismo tramo puede cortarse varias veces: se parte de mayor a
        // menor t para que los parámetros sigan valiendo sobre la primera mitad.
        pending_splits.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
        let mut prev: Option<(u32, f32)> = None;
        for &(e, te, t) in &pending_splits {
            // Si el tramo ya se partió más arriba, ahora solo cubre [0, t_anterior].
            let scaled = match prev {
                Some((pe, pt)) if pe == e => te / pt,
                _ => te,
            };
            prev = Some((e, te));
            let te = scaled.clamp(0.02, 0.98);
            let (m, e2) = self.split_edge(e as usize, te);
            built.split.push((e, e2));
            let slot = nodes
                .iter_mut()
                .find(|x| x.0 == t && x.1 == u32::MAX)
                .unwrap();
            slot.1 = m;
        }
        for w in nodes.windows(2) {
            let ((t0, a), (t1, b)) = (w[0], w[1]);
            if a == b {
                continue;
            }
            if self.edge_between(a, b).is_some() {
                continue;
            }
            let c = sub_ctrl(p0, ctrl, p1, t0, t1);
            // Los extremos pueden haberse movido al engancharse: se mantiene la curva.
            let e = self.push_edge(a, b, c, kind);
            built.new_edges.push(e);
        }
        if built.new_edges.is_empty() {
            return Err("Esa calle ya existe".into());
        }
        self.rebuild(None);
        Ok(built)
    }
}

/// Orden por disección anidada para cualquier red plana: se parte el conjunto de cruces
/// por la mediana del eje más largo, se ordenan las dos mitades y al final los cruces
/// del separador (un extremo de cada tramo cortado).
pub fn geometric_nested_dissection(pos: &[P], adj: &[Vec<(u32, u32)>]) -> Vec<u32> {
    let n = pos.len();
    let mut side = vec![0u8; n];
    let mut out = Vec::with_capacity(n);
    fn rec(
        mut nodes: Vec<u32>,
        pos: &[P],
        adj: &[Vec<(u32, u32)>],
        side: &mut [u8],
        out: &mut Vec<u32>,
    ) {
        if nodes.len() <= 8 {
            out.extend_from_slice(&nodes);
            return;
        }
        let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for &v in &nodes {
            let p = pos[v as usize];
            x0 = x0.min(p.x);
            x1 = x1.max(p.x);
            y0 = y0.min(p.y);
            y1 = y1.max(p.y);
        }
        let by_x = x1 - x0 >= y1 - y0;
        let key = |v: u32| {
            let p = pos[v as usize];
            if by_x {
                (p.x, p.y, v)
            } else {
                (p.y, p.x, v)
            }
        };
        nodes.sort_by(|&a, &b| {
            let (ka, kb) = (key(a), key(b));
            ka.0.total_cmp(&kb.0)
                .then(ka.1.total_cmp(&kb.1))
                .then(ka.2.cmp(&kb.2))
        });
        let half = nodes.len() / 2;
        for (i, &v) in nodes.iter().enumerate() {
            side[v as usize] = if i < half { 1 } else { 2 };
        }
        // Separador: los nodos de la izquierda con algún vecino a la derecha.
        let mut sep = Vec::new();
        let mut left = Vec::with_capacity(half);
        for &v in &nodes[..half] {
            if adj[v as usize].iter().any(|&(u, _)| side[u as usize] == 2) {
                sep.push(v);
            } else {
                left.push(v);
            }
        }
        let right = nodes[half..].to_vec();
        for &v in &nodes {
            side[v as usize] = 0;
        }
        rec(left, pos, adj, side, out);
        rec(right, pos, adj, side, out);
        out.extend_from_slice(&sep);
    }
    rec((0..n as u32).collect(), pos, adj, &mut side, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_roads_make_a_junction_and_routes_follow_curves() {
        let mut r = Roads::empty(&[P::new(0.0, 500.0)]);
        // Avenida desde la entrada hacia el este.
        let a = r
            .build_road(P::new(0.0, 500.0), None, P::new(1000.0, 500.0), KIND_AVENUE)
            .unwrap();
        assert_eq!(a.new_edges.len(), 1);
        // Calle norte-sur que la cruza: un cruce nuevo y la avenida partida.
        let b = r
            .build_road(P::new(400.0, 200.0), None, P::new(400.0, 800.0), KIND_LOCAL)
            .unwrap();
        assert_eq!(b.split.len(), 1);
        assert_eq!(b.new_edges.len(), 2);
        assert_eq!(r.num_nodes(), 1 + 1 + 2 + 1);
        // Curva que sale de un extremo y engancha en la calle norte-sur.
        let c = r
            .build_road(
                P::new(1000.0, 500.0),
                Some(P::new(1000.0, 800.0)),
                P::new(403.0, 800.0),
                KIND_LOCAL,
            )
            .unwrap();
        assert!(c.length_m > 700.0);
        let gw = 0;
        let end = r.nearest_node(P::new(400.0, 800.0), 1.0).unwrap();
        assert!(r.reachable(gw, end));
        let secs = r.route(gw, end);
        assert!(secs > TRIP_OVERHEAD_S);
        let path = r.last_path().to_vec();
        assert_eq!(path[0], gw);
        assert_eq!(*path.last().unwrap(), end);
        // Repetir la misma calle no hace nada.
        assert!(r
            .build_road(P::new(0.0, 500.0), None, P::new(400.0, 500.0), KIND_AVENUE)
            .is_err());
        // Una calle suelta no conecta.
        r.build_road(
            P::new(2000.0, 2000.0),
            None,
            P::new(2100.0, 2000.0),
            KIND_LOCAL,
        )
        .unwrap();
        let lone = r.nearest_node(P::new(2000.0, 2000.0), 1.0).unwrap();
        assert!(!r.reachable(gw, lone));
    }

    #[test]
    fn grid_matches_old_weights() {
        let r = Roads::grid(12, 12);
        assert_eq!(r.num_edges(), 2 * 11 * 12);
        assert_eq!(r.weights()[0], 60); // avenida (fila 0), 100 m a 60 km/h = 6 s
        assert_eq!(r.weights()[11], 120); // fila 1, calle local
    }
}
