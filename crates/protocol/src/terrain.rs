//! Terreno procedural: colinas y un río a partir de una semilla. Servidor y cliente lo
//! calculan igual, así que no se guarda ni se manda nada más que la semilla.

/// Nivel del agua (m). Donde el terreno queda por debajo, hay agua.
pub const WATER_LEVEL: f32 = 0.0;
/// Altura mínima del tablero de un puente sobre el agua (m).
pub const BRIDGE_CLEARANCE: f32 = 5.0;
/// Pendiente máxima de una calle (subida por metro).
pub const MAX_GRADE: f32 = 0.14;
/// Un metro en puente cuesta esto veces un metro de calle normal.
pub const BRIDGE_COST_MULT: i64 = 5;
/// Puente más largo que se puede construir (m).
pub const MAX_BRIDGE_M: f32 = 500.0;
/// Cada cuánto se mira el terreno a lo largo de una calle (m).
pub const PROFILE_STEP_M: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Terrain {
    pub seed: u64,
    pub size: f32,
    /// Sin relieve: todo llano y sin agua (ciudades grandes de prueba).
    pub relief: bool,
}

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

impl Terrain {
    pub fn new(seed: u64, size: f32, relief: bool) -> Self {
        Terrain { seed, size, relief }
    }

    /// Valor pseudoaleatorio en [-1, 1] en un punto de la rejilla `k` de la capa `layer`.
    fn lattice(&self, layer: u64, i: i64, j: i64) -> f32 {
        let h = mix(self.seed ^ mix(layer ^ mix((i as u64) ^ mix(j as u64).rotate_left(17))));
        (h >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    }

    fn noise(&self, layer: u64, x: f32, y: f32, wave: f32) -> f32 {
        let (fx, fy) = (x / wave, y / wave);
        let (i, j) = (fx.floor() as i64, fy.floor() as i64);
        let (u, v) = (smooth(fx - i as f32), smooth(fy - j as f32));
        let a = self.lattice(layer, i, j);
        let b = self.lattice(layer, i + 1, j);
        let c = self.lattice(layer, i, j + 1);
        let d = self.lattice(layer, i + 1, j + 1);
        let top = a + (b - a) * u;
        let bot = c + (d - c) * u;
        top + (bot - top) * v
    }

    /// Centro del río a la altura `y` (el río corre de norte a sur).
    pub fn river_x(&self, y: f32) -> f32 {
        let p1 = (mix(self.seed ^ 11) % 1000) as f32 / 1000.0 * 6.283;
        let p2 = (mix(self.seed ^ 12) % 1000) as f32 / 1000.0 * 6.283;
        let center = (self.size * 0.55).max(1350.0);
        center + 220.0 * (y / 530.0 + p1).sin() + 110.0 * (y / 210.0 + p2).sin()
    }

    /// Altura del terreno (m) en un punto.
    pub fn height(&self, x: f32, y: f32) -> f32 {
        if !self.relief {
            return 2.0;
        }
        let hills = 12.0
            + 18.0 * self.noise(1, x, y, 900.0)
            + 7.0 * self.noise(2, x, y, 400.0)
            + 2.5 * self.noise(3, x, y, 180.0);
        // El pueblo inicial y la entrada quedan en llano.
        let town = (300.0, self.size / 2.0);
        let dt = ((x - town.0).powi(2) + (y - town.1).powi(2)).sqrt();
        let flat = smooth(((dt - 450.0) / 400.0).clamp(0.0, 1.0));
        let mut h = 5.0 + (hills - 5.0) * flat;
        // El río: cauce de 70 m de ancho con orillas que suben poco a poco.
        let d = (x - self.river_x(y)).abs();
        if d < 220.0 {
            let bed = WATER_LEVEL - 4.0;
            let k = smooth(((d - 35.0) / 185.0).clamp(0.0, 1.0));
            h = bed + (h - bed) * k;
        }
        h
    }

    pub fn is_water(&self, x: f32, y: f32) -> bool {
        self.height(x, y) < WATER_LEVEL
    }
}

fn bezier(a: [f32; 2], c: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    let u = 1.0 - t;
    [
        u * u * a[0] + 2.0 * u * t * c[0] + t * t * b[0],
        u * u * a[1] + 2.0 * u * t * c[1] + t * t * b[1],
    ]
}

/// Perfil de una calle: altura a lo largo de la curva (muestras uniformes en t) y si cada
/// muestra va en puente. Sobre el agua, el tablero va en línea recta entre las dos orillas,
/// al menos a `BRIDGE_CLEARANCE` sobre el agua.
#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub elev: Vec<f32>,
    pub bridge: Vec<bool>,
    /// Longitud aproximada de la curva (m).
    pub len: f32,
}

impl Profile {
    pub fn of(t: &Terrain, a: [f32; 2], c: [f32; 2], b: [f32; 2]) -> Profile {
        let mut len = 0.0;
        let mut prev = a;
        for i in 1..=32 {
            let p = bezier(a, c, b, i as f32 / 32.0);
            len += ((p[0] - prev[0]).powi(2) + (p[1] - prev[1]).powi(2)).sqrt();
            prev = p;
        }
        let n = ((len / PROFILE_STEP_M).ceil() as usize).clamp(2, 2000);
        let step = len / n as f32;
        let mut ground = Vec::with_capacity(n + 1);
        let mut elev = Vec::with_capacity(n + 1);
        for i in 0..=n {
            let p = bezier(a, c, b, i as f32 / n as f32);
            let h = t.height(p[0], p[1]);
            ground.push(h);
            // Sobre el agua, tablero de puente.
            elev.push(h.max(WATER_LEVEL + BRIDGE_CLEARANCE * (h < WATER_LEVEL) as u8 as f32));
        }
        // Terraplenes: se rellena (nunca se excava) hasta que ninguna subida ni bajada
        // pase de la pendiente máxima. Así las calles nunca quedan bajo tierra.
        let r = MAX_GRADE * step;
        for i in 1..=n {
            elev[i] = elev[i].max(elev[i - 1] - r);
        }
        for i in (0..n).rev() {
            elev[i] = elev[i].max(elev[i + 1] - r);
        }
        // Va en puente (con pilares) sobre el agua o donde queda muy por encima del suelo.
        let bridge = (0..=n)
            .map(|i| ground[i] < WATER_LEVEL || elev[i] - ground[i] > 1.5)
            .collect();
        Profile { elev, bridge, len }
    }

    /// Altura en el parámetro `t` de la curva (0..1).
    pub fn at(&self, t: f32) -> f32 {
        let n = self.elev.len() - 1;
        let f = (t.clamp(0.0, 1.0) * n as f32).min(n as f32);
        let i = (f.floor() as usize).min(n.saturating_sub(1));
        let k = f - i as f32;
        self.elev[i] + (self.elev[(i + 1).min(n)] - self.elev[i]) * k
    }

    /// Metros que van en puente.
    pub fn bridge_m(&self) -> f32 {
        let n = (self.elev.len() - 1) as f32;
        self.bridge.iter().filter(|&&b| b).count() as f32 * self.len / n
    }

    /// Mayor pendiente del perfil (subida por metro).
    pub fn max_grade(&self) -> f32 {
        let step = self.len / (self.elev.len() - 1) as f32;
        self.elev
            .windows(2)
            .map(|w| (w[1] - w[0]).abs() / step.max(0.01))
            .fold(0.0, f32::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn river_bridges_and_gentle_roads() {
        for seed in 0..20u64 {
            let t = Terrain::new(seed * 7919, 2600.0, true);
            // El pueblo inicial está en llano y seco.
            for x in [0.0, 300.0, 600.0] {
                assert!((t.height(x, 1300.0) - 5.0).abs() < 0.01);
            }
            // Una calle que cruza el río necesita puente, y ninguna calle pasa de la
            // pendiente máxima.
            let y = 1300.0;
            let rx = t.river_x(y);
            assert!(t.is_water(rx, y));
            let p = Profile::of(&t, [rx - 400.0, y], [rx, y], [rx + 400.0, y]);
            let b = p.bridge_m();
            assert!(b > 60.0 && b < MAX_BRIDGE_M, "puente de {b} m");
            assert!(
                p.max_grade() <= MAX_GRADE + 1e-3,
                "pendiente {}",
                p.max_grade()
            );
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for i in 0..50 {
                for j in 0..50 {
                    let h = t.height(i as f32 * 52.0, j as f32 * 52.0);
                    lo = lo.min(h);
                    hi = hi.max(h);
                }
            }
            if seed == 0 {
                eprintln!("alturas {lo:.1}..{hi:.1} m, puente {b:.0} m");
            }
        }
    }
}
