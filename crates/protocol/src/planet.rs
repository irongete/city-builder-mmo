//! El planeta: una esfera de hexágonos (rejilla H3, resolución 7, unos 98,8 millones de
//! celdas). En el juego cada celda representa unos 100 km; la rejilla es abstracta.
//!
//! Tierra y mar salen de una semilla: servidor y cliente lo calculan igual, así que un
//! hexágono vacío no ocupa nada ni en disco ni en la red. Solo se guardan las ciudades.

pub use h3o;
use h3o::{CellIndex, LatLng, Resolution};

pub const RES: Resolution = Resolution::Seven;
/// Dos ciudades a esta distancia (en hexágonos) o menos son vecinas: las une una
/// carretera y comparten mercado de trabajo.
pub const NEIGHBOR_DIST: u32 = 2;
/// Se puede fundar una ciudad nueva en un hexágono libre a esta distancia o menos de
/// una ciudad que ya existe: el mundo se abre poco a poco alrededor de lo habitado.
pub const OFFER_DIST: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Planet {
    pub seed: u64,
}

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

pub fn cell(id: u64) -> Option<CellIndex> {
    CellIndex::try_from(id).ok()
}

/// Centro de un hexágono como vector unitario (x, y, z), con z hacia el polo norte.
pub fn unit(c: CellIndex) -> [f64; 3] {
    ll_unit(LatLng::from(c))
}

pub fn ll_unit(ll: LatLng) -> [f64; 3] {
    let (la, lo) = (ll.lat_radians(), ll.lng_radians());
    [la.cos() * lo.cos(), la.cos() * lo.sin(), la.sin()]
}

/// Esquinas de un hexágono como vectores unitarios.
pub fn corners(c: CellIndex) -> Vec<[f64; 3]> {
    c.boundary().iter().map(|ll| ll_unit(*ll)).collect()
}

/// Hexágono que contiene un punto de la esfera (vector, no hace falta que sea unitario).
pub fn cell_at(p: [f64; 3]) -> CellIndex {
    let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-12);
    let lat = (p[2] / r).clamp(-1.0, 1.0).asin();
    let lng = p[1].atan2(p[0]);
    LatLng::from_radians(lat, lng)
        .expect("coordenadas válidas")
        .to_cell(RES)
}

impl Planet {
    pub fn new(seed: u64) -> Self {
        Planet { seed }
    }

    fn lattice(&self, layer: u64, i: i64, j: i64, k: i64) -> f64 {
        let h = mix(self.seed ^ mix(layer ^ mix(i as u64 ^ mix(j as u64 ^ mix(k as u64)))));
        (h >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }

    /// Ruido de valor en 3D sobre la esfera; `freq` = ondas por radio.
    fn noise(&self, layer: u64, p: [f64; 3], freq: f64) -> f64 {
        let q = [p[0] * freq, p[1] * freq, p[2] * freq];
        let f = [q[0].floor(), q[1].floor(), q[2].floor()];
        let (i, j, k) = (f[0] as i64, f[1] as i64, f[2] as i64);
        let u = [
            smooth(q[0] - f[0]),
            smooth(q[1] - f[1]),
            smooth(q[2] - f[2]),
        ];
        let l = |a, b, c| self.lattice(layer, i + a, j + b, k + c);
        let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
        let x00 = lerp(l(0, 0, 0), l(1, 0, 0), u[0]);
        let x10 = lerp(l(0, 1, 0), l(1, 1, 0), u[0]);
        let x01 = lerp(l(0, 0, 1), l(1, 0, 1), u[0]);
        let x11 = lerp(l(0, 1, 1), l(1, 1, 1), u[0]);
        lerp(lerp(x00, x10, u[1]), lerp(x01, x11, u[1]), u[2])
    }

    /// Altura relativa en un punto de la esfera: mayor que 0 es tierra. Continentes de
    /// miles de kilómetros, con costas, islas y lagos a la escala de unos pocos hexágonos.
    pub fn elevation_at(&self, p: [f64; 3]) -> f32 {
        self.elevation_lod(p, 5)
    }

    /// Como `elevation_at` pero solo con las `octaves` capas más grandes (0-5): para
    /// dibujar de lejos sin el detalle fino.
    pub fn elevation_lod(&self, p: [f64; 3], octaves: u8) -> f32 {
        const LAYERS: [(f64, f64); 5] = [
            (1.0, 3.0),
            (0.5, 9.0),
            (0.25, 40.0),
            (0.14, 220.0),
            (0.08, 900.0),
        ];
        let mut e = 0.04;
        for (i, &(amp, freq)) in LAYERS.iter().enumerate().take(octaves as usize) {
            e += amp * self.noise(i as u64 + 1, p, freq);
        }
        e as f32
    }

    pub fn elevation(&self, c: CellIndex) -> f32 {
        self.elevation_at(unit(c))
    }

    pub fn is_land(&self, c: CellIndex) -> bool {
        self.elevation(c) > 0.0
    }

    /// Se puede fundar una ciudad: tierra y no es uno de los 12 pentágonos.
    pub fn buildable(&self, c: CellIndex) -> bool {
        !c.is_pentagon() && self.is_land(c)
    }

    /// Hexágono de la primera ciudad: tierra rodeada sobre todo de tierra.
    pub fn start_cell(&self) -> CellIndex {
        for n in 0u64.. {
            let h = mix(self.seed ^ mix(0x57A27 + n));
            // Latitudes templadas.
            let lat = ((h >> 32) as f64 / u32::MAX as f64 - 0.5) * 100.0;
            let lng = ((h & 0xFFFF_FFFF) as f64 / u32::MAX as f64 - 0.5) * 360.0;
            let c = LatLng::new(lat, lng).expect("latlng").to_cell(RES);
            if !self.buildable(c) {
                continue;
            }
            let disk: Vec<CellIndex> = c.grid_disk(4);
            let land = disk.iter().filter(|d| self.is_land(**d)).count();
            if land * 10 >= disk.len() * 8 {
                return c;
            }
        }
        unreachable!()
    }

    /// Hexágonos de las `n` primeras ciudades: la primera en `start_cell` y las demás
    /// alrededor, cada una en el hexágono libre más cercano.
    pub fn initial_cells(&self, n: u32) -> Vec<u64> {
        let start = self.start_cell();
        let mut out = Vec::new();
        let mut k = 1;
        while (out.len() as u32) < n {
            let mut ring: Vec<(CellIndex, u32)> = start.grid_disk_distances(k);
            ring.sort_by_key(|&(c, d)| (d, u64::from(c)));
            out.clear();
            for (c, _) in ring {
                if self.buildable(c) && out.len() < n as usize {
                    out.push(u64::from(c));
                }
            }
            k += 1;
        }
        out
    }

    /// Hexágonos libres donde se puede fundar una ciudad, dadas las que ya existen.
    pub fn offered(&self, cities: &[u64]) -> Vec<u64> {
        let taken: std::collections::HashSet<u64> = cities.iter().copied().collect();
        let mut v: Vec<u64> = cities
            .iter()
            .filter_map(|&id| cell(id))
            .flat_map(|c| c.grid_disk::<Vec<CellIndex>>(OFFER_DIST))
            .filter(|c| self.buildable(*c))
            .map(u64::from)
            .filter(|id| !taken.contains(id))
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Nombre de la ciudad que se funde en un hexágono (siempre el mismo).
    pub fn city_name(&self, c: u64) -> String {
        const A: [&str; 16] = [
            "Val", "Mon", "Sant", "Al", "Cas", "Ro", "Bel", "Mar", "Ter", "Vi", "Or", "Lu", "Bra",
            "Es", "Fon", "Cal",
        ];
        const B: [&str; 16] = [
            "de", "ri", "ta", "ve", "lo", "ma", "ne", "sa", "ga", "bo", "", "le", "ci", "ra", "",
            "do",
        ];
        const C: [&str; 16] = [
            "lla", "na", "ra", "do", "jo", "sa", "res", "ba", "nar", "lia", "vo", "rez", "nes",
            "ca", "mar", "ver",
        ];
        let h = mix(self.seed ^ mix(c));
        let p = |s: u32| (h >> s) as usize & 15;
        format!("{}{}{}", A[p(0)], B[p(4)], C[p(8)])
    }
}

/// Distancia en hexágonos (None si no se puede calcular, p. ej. muy lejos).
pub fn distance(a: u64, b: u64) -> Option<u32> {
    let (a, b) = (cell(a)?, cell(b)?);
    a.grid_distance(b).ok().map(|d| d as u32)
}

/// Ciudades vecinas de `me` entre `all` (id de ciudad, hexágono).
pub fn neighbors(me: u32, all: &[(u32, u64)]) -> Vec<u32> {
    let Some(&(_, mine)) = all.iter().find(|(h, _)| *h == me) else {
        return Vec::new();
    };
    let mut v: Vec<u32> = all
        .iter()
        .filter(|&&(h, c)| h != me && distance(mine, c).is_some_and(|d| d <= NEIGHBOR_DIST))
        .map(|&(h, _)| h)
        .collect();
    v.sort_unstable();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planet_has_land_sea_and_a_place_to_start() {
        let p = Planet::new(42);
        // Proporción de tierra en una muestra de puntos de la esfera.
        let mut land = 0;
        let n = 4000;
        for i in 0..n {
            let h = mix(i as u64);
            let z = (h >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0;
            let a = (mix(h) >> 11) as f64 / (1u64 << 53) as f64 * std::f64::consts::TAU;
            let r = (1.0 - z * z).sqrt();
            if p.elevation_at([r * a.cos(), r * a.sin(), z]) > 0.0 {
                land += 1;
            }
        }
        let frac = land as f64 / n as f64;
        assert!((0.25..0.65).contains(&frac), "tierra: {frac}");
        let cells = p.initial_cells(5);
        assert_eq!(cells.len(), 5);
        let all: Vec<(u32, u64)> = cells
            .iter()
            .enumerate()
            .map(|(i, &c)| (i as u32, c))
            .collect();
        // Las primeras ciudades quedan juntas: todas tienen alguna vecina.
        for i in 0..5 {
            assert!(!neighbors(i, &all).is_empty());
        }
        let offered = p.offered(&cells);
        assert!(offered.len() > 5);
        assert!(offered.iter().all(|c| !cells.contains(c)));
        assert!(!p.city_name(cells[0]).is_empty());
        println!(
            "tierra {:.0} %, inicio {:x}, {} hexágonos ofrecidos, nombres: {:?}",
            frac * 100.0,
            cells[0],
            offered.len(),
            cells.iter().map(|&c| p.city_name(c)).collect::<Vec<_>>()
        );
    }
}
