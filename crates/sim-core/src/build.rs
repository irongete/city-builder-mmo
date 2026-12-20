//! Construir y crecer: órdenes del jugador, obras aceleradas e inmigración.
//!
//! Todo pasa por el servidor: el cliente solo pide ("construye una calle de A a B") y la
//! ciudad comprueba que es posible y que hay dinero. El crecimiento es real: llega gente
//! solo si hay vivienda libre y un puesto de trabajo libre para ella.

use crate::city::{BuildingKind, NONE};
use crate::rng::{hash3, Rng};
use crate::sim::{Action, Sim, State};
use crate::time::{GameTime, HOUR, MINUTE};

/// Precio de 100 m de calle, en céntimos.
pub const ROAD_COST: i64 = 1_000 * 100;
pub const SCHOOL_COST: i64 = 50_000 * 100;
/// Tramo más largo que se puede pedir de una vez.
pub const MAX_ROAD_LEN: u32 = 64;
/// Cada cuánto llegan inmigrantes y se busca trabajo.
pub const GROWTH_TICK_S: u32 = 15 * MINUTE;

#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// Calle recta entre dos cruces de la misma fila o columna.
    Road { from: u32, to: u32 },
    /// Zonificar un solar (viviendas, comercio, oficinas) o construir un colegio.
    Zone { node: u32, kind: BuildingKind },
}

/// Duración de cada obra (acelerada respecto al tiempo real del juego).
pub fn build_time(kind: BuildingKind) -> u32 {
    match kind {
        BuildingKind::Residential => 30 * MINUTE,
        BuildingKind::Shop | BuildingKind::Office => 45 * MINUTE,
        BuildingKind::School => HOUR,
        BuildingKind::Empty => 0,
    }
}

fn eur(c: i64) -> String {
    let s = (c / 100).to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(ch);
    }
    out + " €"
}

impl Sim {
    /// Aplica una orden del jugador. Devuelve un texto para enseñarle, o el motivo del rechazo.
    pub fn apply_order(&mut self, order: &Order) -> Result<String, String> {
        let now = self.now();
        let c = &mut self.city;
        let n = c.roads.num_nodes();
        match *order {
            Order::Road { from, to } => {
                if from >= n || to >= n || from == to {
                    return Err("Tramo no válido".into());
                }
                let (fx, fy) = c.roads.xy(from);
                let (tx, ty) = c.roads.xy(to);
                if fx != tx && fy != ty {
                    return Err("Las calles van en línea recta (misma fila o columna)".into());
                }
                let len = fx.abs_diff(tx) + fy.abs_diff(ty);
                if len > MAX_ROAD_LEN {
                    return Err(format!("Como mucho {MAX_ROAD_LEN} tramos de una vez"));
                }
                let (dx, dy) = (
                    (tx as i64 - fx as i64).signum(),
                    (ty as i64 - fy as i64).signum(),
                );
                let mut edges = Vec::new();
                let mut a = from;
                for _ in 0..len {
                    let (ax, ay) = c.roads.xy(a);
                    let b = c
                        .roads
                        .node((ax as i64 + dx) as u32, (ay as i64 + dy) as u32);
                    let e = c.roads.edge_between(a, b).expect("vecinos");
                    if !c.roads.is_built(e) {
                        edges.push(e);
                    }
                    a = b;
                }
                if edges.is_empty() {
                    return Err("Esa calle ya existe".into());
                }
                let cost = edges.len() as i64 * ROAD_COST;
                if c.treasury < cost {
                    return Err(format!(
                        "Faltan fondos: cuesta {} y hay {}",
                        eur(cost),
                        eur(c.treasury)
                    ));
                }
                c.treasury -= cost;
                c.external_net -= cost; // se paga a constructoras de fuera del mundo
                c.roads.build_edges(&edges);
                self.layout_dirty = true;
                Ok(format!(
                    "Calle construida: {} m por {}",
                    edges.len() * 100,
                    eur(cost)
                ))
            }
            Order::Zone { node, kind } => {
                if node >= n || kind == BuildingKind::Empty {
                    return Err("Solar no válido".into());
                }
                if c.b_kind[node as usize] != BuildingKind::Empty as u8 {
                    return Err("Ese solar ya está ocupado".into());
                }
                if !c.roads.touches_road(node) {
                    return Err("El solar tiene que dar a una calle".into());
                }
                let gw = c.gateway;
                if !c.roads.reachable(gw, node) {
                    return Err("Esa calle no está conectada con la entrada de la ciudad".into());
                }
                let cost = if kind == BuildingKind::School {
                    SCHOOL_COST
                } else {
                    0
                };
                if c.treasury < cost {
                    return Err(format!(
                        "Faltan fondos: cuesta {} y hay {}",
                        eur(cost),
                        eur(c.treasury)
                    ));
                }
                c.treasury -= cost;
                c.external_net -= cost;
                c.b_kind[node as usize] = kind as u8;
                let ready = now + build_time(kind);
                c.pending_builds.push((ready, node));
                self.layout_dirty = true;
                let what = match kind {
                    BuildingKind::Residential => "Viviendas",
                    BuildingKind::Shop => "Comercio",
                    BuildingKind::Office => "Oficinas",
                    BuildingKind::School => "Colegio",
                    BuildingKind::Empty => unreachable!(),
                };
                let paid = if cost > 0 {
                    format!(" por {}", eur(cost))
                } else {
                    String::new()
                };
                Ok(format!(
                    "{what} en obras{paid}: listas en {} min",
                    build_time(kind) / 60
                ))
            }
        }
    }

    /// Termina las obras cuya hora ha llegado.
    pub(crate) fn finish_builds(&mut self, t: GameTime) {
        let mut done = Vec::new();
        self.city.pending_builds.retain(|&(at, b)| {
            if at <= t {
                done.push(b);
                false
            } else {
                true
            }
        });
        for b in done {
            self.city.finish_building(b);
            self.layout_dirty = true;
        }
    }

    /// Búsqueda de empleo e inmigración.
    pub(crate) fn growth_tick(&mut self, t: GameTime) {
        self.city.match_seats();
        let mut rng = Rng::new(hash3(
            self.city.seed,
            self.city.hex as u64 | 0x6_0000_0000,
            t as u64,
        ));
        let residents = self.city.num_citizens() as u32;
        let tries = 1 + residents / 300;
        let gw = self.city.gateway;
        for _ in 0..tries {
            if !rng.chance(0.7) {
                continue;
            }
            let home = self.city.find_free_home();
            if home == NONE {
                break;
            }
            let new = self.city.add_household(home, &mut rng, true);
            if new.is_empty() {
                break; // no hay trabajo para nadie más
            }
            for i in new {
                self.stats.immigrants += 1;
                let c = &mut self.city;
                c.c_last_update[i] = t;
                c.c_state[i] = State::Traveling as u8;
                self.travel(i as u32, t, gw, home, Action::ArriveHome);
            }
        }
    }
}
