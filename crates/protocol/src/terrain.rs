//! Procedural terrain: hills, river and coast from a seed and the landscape of the
//! planet's hexagon (`Landscape`). Server and client compute it the same way, so nothing
//! but the seed and the landscape is stored or sent.

use crate::planet::{self, h3o::CellIndex, Planet};
use serde::{Deserialize, Serialize};

/// Water level (m). Where the ground is below it, there is water.
pub const WATER_LEVEL: f32 = 0.0;
/// Minimum height of a bridge deck above the water (m).
pub const BRIDGE_CLEARANCE: f32 = 5.0;
/// Maximum street grade (rise per meter).
pub const MAX_GRADE: f32 = 0.14;
/// A meter of bridge costs this many times a meter of normal street.
pub const BRIDGE_COST_MULT: i64 = 5;
/// Longest bridge that can be built (m).
pub const MAX_BRIDGE_M: f32 = 500.0;
/// How often the terrain is sampled along a street (m).
pub const PROFILE_STEP_M: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Terrain {
    pub seed: u64,
    pub size: f32,
    /// No relief: all flat and without water (large test cities).
    pub relief: bool,
    pub land: Landscape,
}

/// What the planet hexagon under the city is like. The city map is always oriented
/// with the entrance (and the initial village) to the west, so the sea, if any, is
/// to the east: the city starts inland and grows towards the coast.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Landscape {
    /// Hill height (1 = normal, less = plain, more = mountain).
    pub hills: f32,
    /// Fraction of the map side (from the west) where the sea begins; 0 = no sea.
    pub sea: f32,
    /// A river crosses the city from north to south.
    pub river: bool,
}

impl Default for Landscape {
    /// The one for cities from before terrain came from the planet.
    fn default() -> Self {
        Landscape {
            hills: 1.0,
            sea: 0.0,
            river: true,
        }
    }
}

impl Landscape {
    /// Landscape of a hexagon: coast if there is sea around it, mountain or plain depending
    /// on the planet's height, and a river in most inland hexagons.
    pub fn of_cell(planet: &Planet, cell: CellIndex) -> Landscape {
        let e = planet.elevation(cell);
        // Sea in the surrounding ring (6 hexagons).
        let ring: Vec<CellIndex> = cell.grid_disk::<Vec<_>>(1);
        let sea_n = ring
            .iter()
            .filter(|c| **c != cell && !planet.is_land(**c))
            .count();
        let hills = (0.45 + e * 5.0).clamp(0.45, 2.2);
        let r = mix(planet.seed ^ mix(u64::from(cell)));
        let (sea, river) = match sea_n {
            0 => (0.0, r % 4 != 0),
            1 | 2 => (0.82, r % 3 != 0),
            _ => (0.55, false),
        };
        Landscape {
            // The coast is flat.
            hills: if sea_n > 0 { hills.min(1.0) } else { hills },
            sea,
            river,
        }
    }

    /// Landscape of cell `cell` (H3 number), or the classic one if it is not valid.
    pub fn of_cell_id(planet: &Planet, cell: u64) -> Landscape {
        planet::cell(cell)
            .map(|c| Landscape::of_cell(planet, c))
            .unwrap_or_default()
    }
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
        Terrain::with(seed, size, relief, Landscape::default())
    }

    pub fn with(seed: u64, size: f32, relief: bool, land: Landscape) -> Self {
        Terrain {
            seed,
            size,
            relief,
            land,
        }
    }

    /// Where the sea begins at height `y` (x of the shore), if there is sea.
    pub fn coast_x(&self, y: f32) -> Option<f32> {
        if self.land.sea <= 0.0 {
            return None;
        }
        let p1 = (mix(self.seed ^ 21) % 1000) as f32 / 1000.0 * 6.283;
        let p2 = (mix(self.seed ^ 22) % 1000) as f32 / 1000.0 * 6.283;
        // Never less than 1.1 km from the initial village.
        let base = (self.size * self.land.sea).max(1100.0);
        Some(base + 120.0 * (y / 470.0 + p1).sin() + 55.0 * (y / 160.0 + p2).sin())
    }

    /// Pseudorandom value in [-1, 1] at a grid point `k` of layer `layer`.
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

    /// River center at height `y` (the river runs from north to south).
    pub fn river_x(&self, y: f32) -> f32 {
        let p1 = (mix(self.seed ^ 11) % 1000) as f32 / 1000.0 * 6.283;
        let p2 = (mix(self.seed ^ 12) % 1000) as f32 / 1000.0 * 6.283;
        let center = (self.size * 0.55).max(1350.0);
        center + 220.0 * (y / 530.0 + p1).sin() + 110.0 * (y / 210.0 + p2).sin()
    }

    /// Ground height (m) at a point.
    pub fn height(&self, x: f32, y: f32) -> f32 {
        if !self.relief {
            return 2.0;
        }
        let k = self.land.hills;
        let hills = 5.0
            + k * (7.0
                + 18.0 * self.noise(1, x, y, 900.0)
                + 7.0 * self.noise(2, x, y, 400.0)
                + 2.5 * self.noise(3, x, y, 180.0));
        // The initial village and the entrance are on flat ground.
        let town = (300.0, self.size / 2.0);
        let dt = ((x - town.0).powi(2) + (y - town.1).powi(2)).sqrt();
        let flat = smooth(((dt - 450.0) / 400.0).clamp(0.0, 1.0));
        let mut h = 5.0 + (hills - 5.0) * flat;
        // The river: a 70 m wide bed with gently rising banks.
        if self.land.river {
            let d = (x - self.river_x(y)).abs();
            if d < 220.0 {
                let bed = WATER_LEVEL - 4.0;
                let k = smooth(((d - 35.0) / 185.0).clamp(0.0, 1.0));
                h = bed + (h - bed) * k;
            }
        }
        // The sea: the land slopes down to the shore (a beach of about 250 m) and then drops.
        if let Some(cx) = self.coast_x(y) {
            let d = x - cx;
            if d > -250.0 {
                let shore = smooth(((-d) / 250.0).clamp(0.0, 1.0));
                let beach = 1.5 + (h - 1.5) * shore;
                h = if d < 0.0 {
                    beach
                } else {
                    WATER_LEVEL - 1.0 - 8.0 * smooth((d / 200.0).min(1.0))
                };
            }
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

/// Profile of a street: height along the curve (uniform samples in t) and whether each
/// sample is on a bridge. Over water, the deck runs straight between the two banks,
/// at least `BRIDGE_CLEARANCE` above the water.
#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub elev: Vec<f32>,
    pub bridge: Vec<bool>,
    /// Approximate length of the curve (m).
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
            // Over water, a bridge deck.
            elev.push(h.max(WATER_LEVEL + BRIDGE_CLEARANCE * (h < WATER_LEVEL) as u8 as f32));
        }
        // Embankments: fill in (never dig) until no rise or fall
        // exceeds the maximum grade. That way streets are never underground.
        let r = MAX_GRADE * step;
        for i in 1..=n {
            elev[i] = elev[i].max(elev[i - 1] - r);
        }
        for i in (0..n).rev() {
            elev[i] = elev[i].max(elev[i + 1] - r);
        }
        // It is a bridge (with pillars) over water or where it is well above the ground.
        let bridge = (0..=n)
            .map(|i| ground[i] < WATER_LEVEL || elev[i] - ground[i] > 1.5)
            .collect();
        Profile { elev, bridge, len }
    }

    /// Height at parameter `t` of the curve (0..1).
    pub fn at(&self, t: f32) -> f32 {
        let n = self.elev.len() - 1;
        let f = (t.clamp(0.0, 1.0) * n as f32).min(n as f32);
        let i = (f.floor() as usize).min(n.saturating_sub(1));
        let k = f - i as f32;
        self.elev[i] + (self.elev[(i + 1).min(n)] - self.elev[i]) * k
    }

    /// Meters that are on a bridge.
    pub fn bridge_m(&self) -> f32 {
        let n = (self.elev.len() - 1) as f32;
        self.bridge.iter().filter(|&&b| b).count() as f32 * self.len / n
    }

    /// Steepest grade of the profile (rise per meter).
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
            // The initial village is flat and dry.
            for x in [0.0, 300.0, 600.0] {
                assert!((t.height(x, 1300.0) - 5.0).abs() < 0.01);
            }
            // A street that crosses the river needs a bridge, and no street exceeds the
            // maximum grade.
            let y = 1300.0;
            let rx = t.river_x(y);
            assert!(t.is_water(rx, y));
            let p = Profile::of(&t, [rx - 400.0, y], [rx, y], [rx + 400.0, y]);
            let b = p.bridge_m();
            assert!(b > 60.0 && b < MAX_BRIDGE_M, "bridge of {b} m");
            assert!(p.max_grade() <= MAX_GRADE + 1e-3, "slope {}", p.max_grade());
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for i in 0..50 {
                for j in 0..50 {
                    let h = t.height(i as f32 * 52.0, j as f32 * 52.0);
                    lo = lo.min(h);
                    hi = hi.max(h);
                }
            }
            if seed == 0 {
                eprintln!("heights {lo:.1}..{hi:.1} m, bridge {b:.0} m");
            }
        }
    }
}

#[cfg(test)]
mod landscape_tests {
    use super::*;

    #[test]
    fn landscapes_from_planet() {
        let pl = Planet::new(42);
        let start = pl.start_cell();
        let (mut coast, mut river, mut n) = (0, 0, 0);
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for c in start.grid_disk::<Vec<_>>(30) {
            if !pl.buildable(c) {
                continue;
            }
            let l = Landscape::of_cell(&pl, c);
            n += 1;
            coast += (l.sea > 0.0) as u32;
            river += l.river as u32;
            lo = lo.min(l.hills);
            hi = hi.max(l.hills);
            // The initial village and the entrance are still flat and dry.
            let t = Terrain::with(u64::from(c), 2600.0, true, l);
            for x in [0.0, 300.0, 600.0] {
                assert!(!t.is_water(x, 1300.0));
            }
        }
        eprintln!("{n} hexagons: {coast} with coast, {river} with a river, hills {lo:.2}..{hi:.2}");
        assert!(coast > 0 && coast < n);
        // The default landscape is the classic terrain.
        let a = Terrain::new(7, 2600.0, true);
        assert_eq!(a.land, Landscape::default());
    }
}
