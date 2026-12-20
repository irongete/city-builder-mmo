//! Customizable Contraction Hierarchies (CCH), versión básica para grafos no dirigidos.
//!
//! La idea clave, la misma del documento de diseño:
//! - **Estructura** (orden de nodos + atajos): depende solo de la forma de la red de
//!   calles. Se calcula al construir o demoler calles.
//! - **Personalización** (pesos de los atajos): depende de los tiempos de recorrido.
//!   Es una pasada lineal sobre los triángulos de la estructura, así que refrescar el
//!   tráfico cuesta siempre lo mismo, haya atasco o no.
//!
//! A diferencia de una CH clásica, el coste de refrescar no se dispara cuando la
//! congestión cambia mucho los pesos.

pub const INF: u32 = u32::MAX / 4;
const NONE: u32 = u32::MAX;

pub struct Cch {
    n: usize,
    rank_of: Vec<u32>,
    node_of: Vec<u32>,
    /// CSR por rango: vecinos de rango superior, ordenados.
    first: Vec<u32>,
    head: Vec<u32>,
    /// Padre en el árbol de eliminación (el vecino superior de menor rango).
    parent: Vec<u32>,
    /// Para cada arista de entrada, el arco que la representa.
    edge_arc: Vec<u32>,
    // --- Métrica ---
    w: Vec<u32>,
    /// Nodo intermedio que da el peso del arco (NONE = tramo original).
    mid: Vec<u32>,
    // --- Memoria de consulta reutilizable ---
    ds: Vec<u32>,
    dt: Vec<u32>,
    ps: Vec<u32>,
    pt: Vec<u32>,
    chain_s: Vec<u32>,
    chain_t: Vec<u32>,
}

impl Cch {
    /// `edges` son pares de nodos (no dirigidos); `order[rango] = nodo`.
    pub fn build(n: usize, edges: &[(u32, u32)], order: &[u32]) -> Self {
        assert_eq!(order.len(), n);
        let mut rank_of = vec![0u32; n];
        for (r, &v) in order.iter().enumerate() {
            rank_of[v as usize] = r as u32;
        }
        let mut up: Vec<Vec<u32>> = vec![Vec::new(); n];
        for &(a, b) in edges {
            let (ra, rb) = (rank_of[a as usize], rank_of[b as usize]);
            let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
            up[lo as usize].push(hi);
        }
        // Contracción simbólica: los vecinos superiores de cada nodo quedan unidos entre sí.
        for v in 0..n {
            let mut ns = std::mem::take(&mut up[v]);
            ns.sort_unstable();
            ns.dedup();
            for i in 0..ns.len() {
                let a = ns[i] as usize;
                up[a].extend_from_slice(&ns[i + 1..]);
            }
            up[v] = ns;
        }
        let mut first = Vec::with_capacity(n + 1);
        let mut head = Vec::new();
        let mut parent = vec![NONE; n];
        first.push(0u32);
        for v in 0..n {
            if let Some(&p) = up[v].first() {
                parent[v] = p;
            }
            head.extend_from_slice(&up[v]);
            first.push(head.len() as u32);
        }
        drop(up);
        let mut cch = Cch {
            n,
            rank_of,
            node_of: order.to_vec(),
            first,
            w: vec![INF; head.len()],
            mid: vec![NONE; head.len()],
            head,
            parent,
            edge_arc: Vec::with_capacity(edges.len()),
            ds: vec![INF; n],
            dt: vec![INF; n],
            ps: vec![NONE; n],
            pt: vec![NONE; n],
            chain_s: Vec::new(),
            chain_t: Vec::new(),
        };
        for &(a, b) in edges {
            let (ra, rb) = (cch.rank_of[a as usize], cch.rank_of[b as usize]);
            let arc = cch.arc(ra.min(rb), ra.max(rb));
            cch.edge_arc.push(arc);
        }
        cch
    }

    pub fn num_arcs(&self) -> usize {
        self.head.len()
    }

    pub fn order(&self) -> &[u32] {
        &self.node_of
    }

    #[inline]
    fn arc(&self, lo: u32, hi: u32) -> u32 {
        let s = self.first[lo as usize] as usize;
        let e = self.first[lo as usize + 1] as usize;
        match self.head[s..e].binary_search(&hi) {
            Ok(i) => (s + i) as u32,
            Err(_) => panic!("arco inexistente {lo}->{hi}"),
        }
    }

    /// Aplica nuevos pesos (uno por arista de entrada).
    pub fn customize(&mut self, edge_w: &[u32]) {
        self.w.fill(INF);
        self.mid.fill(NONE);
        for (e, &arc) in self.edge_arc.iter().enumerate() {
            let a = arc as usize;
            self.w[a] = self.w[a].min(edge_w[e]);
        }
        for v in 0..self.n {
            let s = self.first[v] as usize;
            let e = self.first[v + 1] as usize;
            for i in s..e {
                let wa = self.w[i];
                if wa >= INF {
                    continue;
                }
                let a = self.head[i];
                // Arcos de `a` hacia arriba, para buscar (a, b) con un recorrido de mezcla.
                let mut k = self.first[a as usize] as usize;
                let ke = self.first[a as usize + 1] as usize;
                for j in i + 1..e {
                    let wb = self.w[j];
                    if wb >= INF {
                        continue;
                    }
                    let b = self.head[j];
                    while self.head[k] < b {
                        k += 1;
                    }
                    debug_assert!(k < ke && self.head[k] == b);
                    let sum = wa + wb;
                    if sum < self.w[k] {
                        self.w[k] = sum;
                        self.mid[k] = v as u32;
                    }
                }
                let _ = ke;
            }
        }
    }

    fn walk(&mut self, start: u32, forward: bool) {
        let (d, p, chain) = if forward {
            (&mut self.ds, &mut self.ps, &mut self.chain_s)
        } else {
            (&mut self.dt, &mut self.pt, &mut self.chain_t)
        };
        chain.clear();
        d[start as usize] = 0;
        let mut v = start;
        while v != NONE {
            chain.push(v);
            let dv = d[v as usize];
            if dv < INF {
                for i in self.first[v as usize] as usize..self.first[v as usize + 1] as usize {
                    let u = self.head[i] as usize;
                    let nd = dv + self.w[i];
                    if nd < d[u] {
                        d[u] = nd;
                        p[u] = v;
                    }
                }
            }
            v = self.parent[v as usize];
        }
    }

    fn unpack(&self, from: u32, to: u32, out: &mut Vec<u32>) {
        let (lo, hi) = if from < to { (from, to) } else { (to, from) };
        let m = self.mid[self.arc(lo, hi) as usize];
        if m == NONE {
            out.push(self.node_of[to as usize]);
        } else {
            self.unpack(from, m, out);
            self.unpack(m, to, out);
        }
    }

    /// Solo la distancia, sin reconstruir la ruta.
    pub fn distance(&mut self, s: u32, t: u32) -> u32 {
        let (rs, rt) = (self.rank_of[s as usize], self.rank_of[t as usize]);
        self.walk(rs, true);
        self.walk(rt, false);
        let mut best = INF;
        for &x in &self.chain_s {
            best = best.min(self.ds[x as usize].saturating_add(self.dt[x as usize]));
        }
        for &x in &self.chain_s {
            self.ds[x as usize] = INF;
            self.ps[x as usize] = NONE;
        }
        for &x in &self.chain_t {
            self.dt[x as usize] = INF;
            self.pt[x as usize] = NONE;
        }
        best
    }

    /// Ruta más corta de `s` a `t` (ids de nodo originales). Devuelve el peso y llena `path`.
    pub fn query(&mut self, s: u32, t: u32, path: &mut Vec<u32>) -> Option<u32> {
        path.clear();
        let (rs, rt) = (self.rank_of[s as usize], self.rank_of[t as usize]);
        self.walk(rs, true);
        self.walk(rt, false);
        let mut best = INF;
        let mut meet = NONE;
        for &x in &self.chain_s {
            let sum = self.ds[x as usize].saturating_add(self.dt[x as usize]);
            if sum < best {
                best = sum;
                meet = x;
            }
        }
        if meet != NONE {
            // Subida de s hasta el punto de encuentro, y bajada hasta t.
            let mut up_s = vec![meet];
            let mut v = meet;
            while v != rs {
                v = self.ps[v as usize];
                up_s.push(v);
            }
            path.push(s);
            for k in (1..up_s.len()).rev() {
                self.unpack(up_s[k], up_s[k - 1], path);
            }
            let mut v = meet;
            while v != rt {
                let p = self.pt[v as usize];
                self.unpack(v, p, path);
                v = p;
            }
        }
        for &x in &self.chain_s {
            self.ds[x as usize] = INF;
            self.ps[x as usize] = NONE;
        }
        for &x in &self.chain_t {
            self.dt[x as usize] = INF;
            self.pt[x as usize] = NONE;
        }
        // Los nodos tocados que no están en la cadena también se limpian: en una CCH
        // todos los vecinos superiores son ancestros, así que la cadena los cubre.
        (meet != NONE).then_some(best)
    }
}

/// Orden por disección anidada para una rejilla W×H: se parte por la mitad, primero
/// las dos mitades y al final la línea separadora.
pub fn grid_nested_dissection(w: u32, h: u32) -> Vec<u32> {
    fn rec(x0: u32, x1: u32, y0: u32, y1: u32, w: u32, out: &mut Vec<u32>) {
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        if (x1 - x0) * (y1 - y0) <= 4 {
            for y in y0..y1 {
                for x in x0..x1 {
                    out.push(y * w + x);
                }
            }
            return;
        }
        if x1 - x0 >= y1 - y0 {
            let m = (x0 + x1) / 2;
            rec(x0, m, y0, y1, w, out);
            rec(m + 1, x1, y0, y1, w, out);
            for y in y0..y1 {
                out.push(y * w + m);
            }
        } else {
            let m = (y0 + y1) / 2;
            rec(x0, x1, y0, m, w, out);
            rec(x0, x1, m + 1, y1, w, out);
            for x in x0..x1 {
                out.push(m * w + x);
            }
        }
    }
    let mut out = Vec::with_capacity((w * h) as usize);
    rec(0, w, 0, h, w, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dijkstra(n: usize, edges: &[(u32, u32)], w: &[u32], s: u32, t: u32) -> u32 {
        let mut adj = vec![Vec::new(); n];
        for (e, &(a, b)) in edges.iter().enumerate() {
            adj[a as usize].push((b, w[e]));
            adj[b as usize].push((a, w[e]));
        }
        let mut d = vec![INF; n];
        let mut h = std::collections::BinaryHeap::new();
        d[s as usize] = 0;
        h.push(std::cmp::Reverse((0u32, s)));
        while let Some(std::cmp::Reverse((dv, v))) = h.pop() {
            if dv > d[v as usize] {
                continue;
            }
            for &(u, wu) in &adj[v as usize] {
                if dv + wu < d[u as usize] {
                    d[u as usize] = dv + wu;
                    h.push(std::cmp::Reverse((dv + wu, u)));
                }
            }
        }
        d[t as usize]
    }

    #[test]
    fn matches_dijkstra_on_grid() {
        let (gw, gh) = (23u32, 17u32);
        let mut edges = Vec::new();
        for y in 0..gh {
            for x in 0..gw {
                let n = y * gw + x;
                if x + 1 < gw {
                    edges.push((n, n + 1));
                }
                if y + 1 < gh {
                    edges.push((n, n + gw));
                }
            }
        }
        let n = (gw * gh) as usize;
        let order = grid_nested_dissection(gw, gh);
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(sorted, (0..n as u32).collect::<Vec<_>>());
        let mut cch = Cch::build(n, &edges, &order);
        let mut rng = crate::rng::Rng::new(7);
        let mut path = Vec::new();
        for round in 0..3 {
            let w: Vec<u32> = edges
                .iter()
                .map(|_| rng.range(1, if round == 0 { 10 } else { 500 }))
                .collect();
            cch.customize(&w);
            for _ in 0..300 {
                let s = rng.below(n as u32);
                let t = rng.below(n as u32);
                let got = cch.query(s, t, &mut path).unwrap();
                assert_eq!(got, dijkstra(n, &edges, &w, s, t));
                // La ruta desempaquetada es un camino real con ese mismo peso.
                assert_eq!(path[0], s);
                assert_eq!(*path.last().unwrap(), t);
                let mut sum = 0;
                for p in path.windows(2) {
                    let e = edges
                        .iter()
                        .position(|&(a, b)| (a, b) == (p[0], p[1]) || (b, a) == (p[0], p[1]))
                        .unwrap();
                    sum += w[e];
                }
                assert_eq!(sum, got);
            }
        }
    }
}
