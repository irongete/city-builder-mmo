//! Construir y crecer: órdenes del jugador, obras aceleradas e inmigración.
//!
//! Todo pasa por el servidor: el cliente solo pide ("construye una calle de A a B") y la
//! ciudad comprueba que es posible y que hay dinero. El crecimiento es real: llega gente
//! solo si hay vivienda libre y un puesto de trabajo libre para ella.

use crate::city::{BuildingKind, NONE};
use crate::rng::{hash3, Rng};
use crate::roads::{curve_len, KIND_AVENUE, KIND_LOCAL, P};
use crate::sim::{Action, Sim, State};
use crate::time::{GameTime, HOUR, MINUTE};

/// Precio de un metro de calle, en céntimos (las avenidas cuestan el doble).
pub const ROAD_COST_PER_M: i64 = 10 * 100;
pub const SCHOOL_COST: i64 = 50_000 * 100;
pub const PARK_COST: i64 = 10_000 * 100;
pub const FIRE_STATION_COST: i64 = 40_000 * 100;
pub const POLICE_STATION_COST: i64 = 35_000 * 100;
pub const CLINIC_COST: i64 = 60_000 * 100;
/// Cada cuánto llegan inmigrantes y se busca trabajo.
pub const GROWTH_TICK_S: u32 = 15 * MINUTE;

#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// Calle de `from` a `to` (en metros). Con `ctrl`, curva con ese punto de control.
    Road {
        from: P,
        ctrl: Option<P>,
        to: P,
        avenue: bool,
    },
    /// Zonificar un solar (viviendas, comercio, oficinas) o construir un colegio en él.
    Zone { lot: u32, kind: BuildingKind },
    /// Demoler un edificio (o cancelar su obra).
    DemolishLot { lot: u32 },
    /// Demoler un tramo de calle. Se devuelve una parte de lo que costó.
    DemolishRoad { edge: u32 },
    /// Fijar los impuestos de la ciudad (porcentajes).
    SetTaxes { income: u8, sales: u8, business: u8 },
    /// El dueño ha dejado la ciudad: cierra y sus vecinos se van (ver `abandon`). La da
    /// el servidor, no un jugador.
    Abandon,
}

/// Cuánto le apetece a una familia de fuera mudarse aquí según los impuestos (1 con los
/// tipos de partida). Es una decisión de cada familia que llega, no un número inventado:
/// solo cambia la probabilidad de que una familia concreta se decida.
pub fn tax_appeal(income_pct: u8, sales_pct: u8) -> f32 {
    let d = 0.04 * (income_pct as f32 - crate::city::INCOME_TAX_PCT as f32)
        + 0.02 * (sales_pct as f32 - crate::city::SALES_TAX_PCT as f32);
    (1.0 - d).clamp(0.1, 1.3)
}

/// Parte del coste de una calle que se recupera al demolerla.
pub const ROAD_REFUND_PCT: i64 = 25;

/// Un metro de puente cuesta esto veces lo que un metro de calle.
pub use protocol::terrain::BRIDGE_COST_MULT;

/// Duración de cada obra (acelerada respecto al tiempo real del juego).
pub fn build_time(kind: BuildingKind) -> u32 {
    match kind {
        BuildingKind::Residential => 30 * MINUTE,
        BuildingKind::Shop | BuildingKind::Office => 45 * MINUTE,
        BuildingKind::School => HOUR,
        BuildingKind::Park => 20 * MINUTE,
        BuildingKind::FireStation | BuildingKind::PoliceStation => HOUR,
        BuildingKind::Clinic => HOUR + 30 * MINUTE,
        BuildingKind::Factory => HOUR,
        _ => 0,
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
        if self.city.abandoned_at != crate::city::NONE {
            return Err("Esta ciudad está abandonada: sus vecinos se están yendo".into());
        }
        if let Order::Abandon = order {
            return Ok(self.abandon(now));
        }
        let c = &mut self.city;
        match *order {
            Order::SetTaxes {
                income,
                sales,
                business,
            } => {
                let max = crate::city::MAX_TAX_PCT;
                if income > max || sales > max || business > max {
                    return Err(format!("El máximo es un {max} %"));
                }
                c.budget.income_tax_pct = income;
                c.budget.sales_tax_pct = sales;
                c.budget.business_tax_pct = business;
                Ok(format!(
                    "Impuestos: renta {income} %, ventas {sales} %, empresas {business} %"
                ))
            }
            Order::Abandon => unreachable!(),
            Order::Road {
                from,
                ctrl,
                to,
                avenue,
            } => {
                let cm = ctrl.unwrap_or(P::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0));
                let len = curve_len(from, cm, to);
                let per_m = if avenue {
                    2 * ROAD_COST_PER_M
                } else {
                    ROAD_COST_PER_M
                };
                // Los metros en puente cuestan BRIDGE_COST_MULT veces más.
                let bridge = protocol::terrain::Profile::of(
                    &c.terrain(),
                    [from.x, from.y],
                    [cm.x, cm.y],
                    [to.x, to.y],
                )
                .bridge_m()
                .min(len);
                let cost = ((len - bridge) as i64 + bridge as i64 * BRIDGE_COST_MULT) * per_m;
                if c.treasury < cost {
                    return Err(format!(
                        "Faltan fondos: cuesta {} y hay {}",
                        eur(cost),
                        eur(c.treasury)
                    ));
                }
                let kind = if avenue { KIND_AVENUE } else { KIND_LOCAL };
                let r = c.build_road(from, ctrl, to, kind)?;
                c.treasury -= cost;
                c.external_net -= cost; // se paga a constructoras de fuera del mundo
                self.layout_dirty = true;
                let span = if bridge > 0.0 {
                    format!(" ({} m en puente)", bridge.round())
                } else {
                    String::new()
                };
                Ok(format!(
                    "{} construida: {} m{span} por {}",
                    if avenue { "Avenida" } else { "Calle" },
                    r.length_m.round(),
                    eur(cost)
                ))
            }
            Order::DemolishLot { lot } => {
                let r = c.demolish_lot(lot)?;
                self.layout_dirty = true;
                Ok(r)
            }
            Order::DemolishRoad { edge } => {
                let avenue = (edge as usize) < c.roads.num_edges()
                    && c.roads.edge_kind[edge as usize] == KIND_AVENUE;
                let len = c.demolish_road(edge)?;
                let per_m = if avenue {
                    2 * ROAD_COST_PER_M
                } else {
                    ROAD_COST_PER_M
                };
                let refund = len as i64 * per_m * ROAD_REFUND_PCT / 100;
                c.treasury += refund;
                c.external_net += refund;
                self.layout_dirty = true;
                Ok(format!("Calle demolida: se recuperan {}", eur(refund)))
            }
            Order::Zone { lot, kind } => {
                if lot as usize >= c.num_buildings()
                    || !matches!(
                        kind,
                        BuildingKind::Residential
                            | BuildingKind::Shop
                            | BuildingKind::Office
                            | BuildingKind::School
                            | BuildingKind::Park
                            | BuildingKind::FireStation
                            | BuildingKind::Clinic
                            | BuildingKind::PoliceStation
                            | BuildingKind::Factory
                    )
                {
                    return Err("Solar no válido".into());
                }
                if c.b_kind[lot as usize] != BuildingKind::Empty as u8 {
                    return Err("Ese solar ya está ocupado".into());
                }
                let (gw, node) = (c.bnode(c.gateway), c.bnode(lot));
                if !c.roads.reachable(gw, node) {
                    return Err("Esa calle no está conectada con la entrada de la ciudad".into());
                }
                let cost = match kind {
                    BuildingKind::School => SCHOOL_COST,
                    BuildingKind::Park => PARK_COST,
                    BuildingKind::FireStation => FIRE_STATION_COST,
                    BuildingKind::PoliceStation => POLICE_STATION_COST,
                    BuildingKind::Clinic => CLINIC_COST,
                    _ => 0,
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
                c.b_kind[lot as usize] = kind as u8;
                let ready = now + build_time(kind);
                c.pending_builds.push((ready, lot));
                self.layout_dirty = true;
                let what = match kind {
                    BuildingKind::Residential => "Viviendas",
                    BuildingKind::Shop => "Comercio",
                    BuildingKind::Office => "Oficinas",
                    BuildingKind::Park => "Parque",
                    BuildingKind::FireStation => "Parque de bomberos",
                    BuildingKind::PoliceStation => "Comisaría",
                    BuildingKind::Clinic => "Centro de salud",
                    BuildingKind::Factory => "Industria",
                    _ => "Colegio",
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
        if self.city.abandoned_at != NONE {
            return; // nadie quiere venir a vivir aquí
        }
        let mut rng = Rng::new(hash3(
            self.city.seed,
            self.city.hex as u64 | 0x6_0000_0000,
            t as u64,
        ));
        let residents = self.city.num_citizens() as u32;
        let tries = 1 + residents / 300;
        let gw = self.city.gateway;
        for _ in 0..tries {
            let home = self.city.find_free_home();
            if home == NONE {
                break;
            }
            // Cada familia mira la casa concreta: impuestos y si tiene un parque cerca.
            let b = &self.city.budget;
            let park = if self.city.has_park_near(home) {
                1.25
            } else {
                1.0
            };
            let fire = if self.city.fire_station_near(home) != NONE {
                1.15
            } else {
                1.0
            };
            let police = if self.city.police_near(home) != NONE {
                1.1
            } else {
                1.0
            };
            let health = if self.city.clinic_near(home, true) != NONE {
                1.15
            } else {
                1.0
            };
            let services = park * fire * police * health;
            if !rng.chance(0.7 * services * tax_appeal(b.income_tax_pct, b.sales_tax_pct)) {
                continue;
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
