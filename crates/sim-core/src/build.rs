//! Building and growing: player orders, accelerated construction and immigration.
//!
//! Everything goes through the server: the client only asks ("build a street from A to B") and
//! the city checks that it is possible and that there is money. Growth is real: people come
//! only if there is a vacant home and a job opening for them.

use crate::city::{BuildingKind, NONE};
use crate::rng::{hash3, Rng};
use crate::roads::{curve_len, KIND_AVENUE, KIND_LOCAL, P};
use crate::sim::{Action, Sim, State};
use crate::time::{GameTime, HOUR, MINUTE};

/// Price of a meter of street, in cents (avenues cost twice as much).
pub const ROAD_COST_PER_M: i64 = 10 * 100;
pub const SCHOOL_COST: i64 = 50_000 * 100;
pub const PARK_COST: i64 = 10_000 * 100;
pub const FIRE_STATION_COST: i64 = 40_000 * 100;
pub const POLICE_STATION_COST: i64 = 35_000 * 100;
pub const CLINIC_COST: i64 = 60_000 * 100;
/// How often immigrants arrive and jobs are sought.
pub const GROWTH_TICK_S: u32 = 15 * MINUTE;

#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// Street from `from` to `to` (in meters). With `ctrl`, a curve with that control point.
    Road {
        from: P,
        ctrl: Option<P>,
        to: P,
        avenue: bool,
    },
    /// Zone a lot (homes, shops, offices) or build a school on it.
    Zone { lot: u32, kind: BuildingKind },
    /// Demolish a building (or cancel its construction).
    DemolishLot { lot: u32 },
    /// Demolish a street segment. Part of what it cost is refunded.
    DemolishRoad { edge: u32 },
    /// Set the city's taxes (percentages).
    SetTaxes { income: u8, sales: u8, business: u8 },
    /// The owner has left the city: it closes and its residents leave (see `abandon`). It is
    /// given by the server, not by a player.
    Abandon,
}

/// How much a family from outside likes to move here depending on taxes (1 with the
/// starting rates). It is a decision by each arriving family, not a made-up number:
/// it only changes the chance that a particular family makes up its mind.
pub fn tax_appeal(income_pct: u8, sales_pct: u8) -> f32 {
    let d = 0.04 * (income_pct as f32 - crate::city::INCOME_TAX_PCT as f32)
        + 0.02 * (sales_pct as f32 - crate::city::SALES_TAX_PCT as f32);
    (1.0 - d).clamp(0.1, 1.3)
}

/// Part of a street's cost recovered when demolishing it.
pub const ROAD_REFUND_PCT: i64 = 25;

/// A meter of bridge costs this many times a meter of street.
pub use protocol::terrain::BRIDGE_COST_MULT;

/// Duration of each construction (accelerated relative to the game's real time).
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
    let s = (c / 100).abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{}€{out}", if c / 100 < 0 { "−" } else { "" })
}

impl Sim {
    /// Applies a player order. Returns a text to show them, or the reason for the rejection.
    pub fn apply_order(&mut self, order: &Order) -> Result<String, String> {
        let now = self.now();
        if self.city.abandoned_at != crate::city::NONE {
            return Err("This city is abandoned: its residents are leaving".into());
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
                    return Err(format!("The maximum is {max}%"));
                }
                c.budget.income_tax_pct = income;
                c.budget.sales_tax_pct = sales;
                c.budget.business_tax_pct = business;
                Ok(format!(
                    "Taxes: income {income}%, sales {sales}%, business {business}%"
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
                // Bridge meters cost BRIDGE_COST_MULT times more.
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
                        "Not enough money: it costs {} and you have {}",
                        eur(cost),
                        eur(c.treasury)
                    ));
                }
                let kind = if avenue { KIND_AVENUE } else { KIND_LOCAL };
                let r = c.build_road(from, ctrl, to, kind)?;
                c.treasury -= cost;
                c.external_net -= cost; // paid to builders from outside the world
                self.layout_dirty = true;
                let span = if bridge > 0.0 {
                    format!(" ({} m of bridge)", bridge.round())
                } else {
                    String::new()
                };
                Ok(format!(
                    "{} built: {} m{span} for {}",
                    if avenue { "Avenue" } else { "Street" },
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
                Ok(format!("Street demolished: {} refunded", eur(refund)))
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
                    return Err("Invalid lot".into());
                }
                if c.b_kind[lot as usize] != BuildingKind::Empty as u8 {
                    return Err("That lot is already taken".into());
                }
                let (gw, node) = (c.bnode(c.gateway), c.bnode(lot));
                if !c.roads.reachable(gw, node) {
                    return Err("That street is not connected to the city entrance".into());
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
                        "Not enough money: it costs {} and you have {}",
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
                    BuildingKind::Residential => "Homes",
                    BuildingKind::Shop => "Shop",
                    BuildingKind::Office => "Offices",
                    BuildingKind::Park => "Park",
                    BuildingKind::FireStation => "Fire station",
                    BuildingKind::PoliceStation => "Police station",
                    BuildingKind::Clinic => "Clinic",
                    BuildingKind::Factory => "Factory",
                    _ => "School",
                };
                let paid = if cost > 0 {
                    format!(" for {}", eur(cost))
                } else {
                    String::new()
                };
                Ok(format!(
                    "{what} under construction{paid}: ready in {} min",
                    build_time(kind) / 60
                ))
            }
        }
    }

    /// Finishes the constructions whose time has come.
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

    /// Job hunting and immigration.
    pub(crate) fn growth_tick(&mut self, t: GameTime) {
        self.city.match_seats();
        if self.city.abandoned_at != NONE {
            return; // nobody wants to come and live here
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
            // Each family looks at the specific home: taxes and whether there is a park nearby.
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
                break; // there is no work for anyone else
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
