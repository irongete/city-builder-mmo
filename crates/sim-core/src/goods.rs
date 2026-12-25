//! Trade with products: factories that produce, shops with stock and trucks that
//! carry the goods. It is a module that hooks into the city simulation (see `Sim`):
//! every hour it produces and restocks, and every minute it delivers what arrives.
//!
//! Everything is real: a factory only produces while its staff is working inside;
//! each sale uses up units in the shop; and each restock is a specific truck that leaves
//! a specific factory (or comes in on the highway from off the map, if there is
//! none) and arrives at the shop's door. The shop pays when ordering: the money
//! goes to the factory's cash, or leaves the world if the goods come from outside.
//!
//! Between cities: every hour the world tells each city which neighbor has the most
//! stock of each product. A shop without a nearby factory in stock sends it a prepaid
//! order; the neighbor loads it onto a truck that leaves on its highway and
//! refunds what it could not supply. If there is no neighbor either, it comes from off the map.
//!
//! Only cities that grow with the player use products; the large test
//! cities still sell without stock.

use crate::city::{BuildingKind, NONE};
use crate::rng::{hash3, Rng};
use crate::sim::{CityMsg, Sim, State, TripOut, INTERCITY_TRAVEL_S};
use crate::time::{GameTime, MINUTE};

/// Product types. Each factory makes one and each shop sells one.
pub const PRODUCTS: [&str; 3] = ["food", "clothes", "household"];
/// Maximum stock of a shop and the level at which it orders more (units).
pub const SHOP_STOCK_CAP: u32 = 300;
pub const SHOP_REORDER_AT: u32 = 150;
/// Stock a new shop opens with (the owner brings it from outside).
pub const SHOP_OPENING_STOCK: u32 = 60;
/// Maximum storage of a factory (units).
pub const FACTORY_STORE_CAP: u32 = 3000;
/// Units each worker produces per hour inside the factory.
pub const UNITS_PER_WORKER_HOUR: u32 = 6;
/// Purchase price from a factory in the city and from an outside wholesaler, as a
/// percentage of the shop's sale price.
pub const WHOLESALE_PCT: i64 = 45;
pub const IMPORT_PCT: i64 = 65;
/// Part of each sale that goes to offices when the shop already pays for its goods.
pub const SERVICE_PCT_WITH_GOODS: i64 = 20;
/// Loading and unloading a truck (on top of the drive).
pub const LOADING_S: u32 = 10 * MINUTE;
/// `TripOut::vehicle` of a truck.
pub const TRUCK: u8 = 1;

/// A truck on its way: it arrives at `shop` with `units` units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Delivery {
    pub arrive: GameTime,
    pub shop: u32,
    pub units: u32,
}

/// State of a city's trade. Columns are per building (like `b_*` in
/// `City`) and extend by themselves when buildings are added.
#[derive(Clone, Debug, Default)]
pub struct Goods {
    /// Product it sells (shop) or makes (factory).
    pub product: Vec<u8>,
    /// Units in the shop or in the factory's storage.
    pub stock: Vec<u32>,
    /// Units ordered that are still coming by truck (shops).
    pub incoming: Vec<u32>,
    pub deliveries: Vec<Delivery>,
    /// Units brought from off the map: today and yesterday (industry demand).
    pub imported: [u32; 2],
    /// Per product, the neighbor with the most stock and how much (as known from the last
    /// hour; what has already been ordered from it is subtracted).
    pub sources: [(u32, u32); 3],
    /// Built factories (derived, not saved).
    pub factories: Vec<u32>,
}

impl Goods {
    /// Extends the columns up to `n` buildings.
    pub fn fit(&mut self, n: usize) {
        if self.product.len() < n {
            self.product.resize(n, 0);
            self.stock.resize(n, 0);
            self.incoming.resize(n, 0);
        }
    }

    /// Stock in factories by product.
    pub fn supply(&self) -> [u32; 3] {
        let mut s = [0u32; 3];
        for &f in &self.factories {
            let p = self.product[f as usize] as usize;
            s[p] += self.stock[f as usize];
        }
        s
    }

    pub fn roll_day(&mut self) {
        self.imported = [0, self.imported[0]];
    }
}

impl Sim {
    /// Does this city sell from stock?
    pub(crate) fn uses_goods(&self) -> bool {
        self.city.growth
    }

    /// Every hour: factories produce with the people working inside.
    pub(crate) fn produce_goods(&mut self) {
        let c = &mut self.city;
        c.goods.fit(c.num_buildings());
        if c.goods.factories.is_empty() {
            return;
        }
        let mut at_work = vec![0u32; c.num_buildings()];
        for i in 0..c.num_citizens() {
            if c.c_state[i] == State::AtWork as u8 && c.c_job_hex[i] == c.hex {
                let j = c.c_job[i];
                if j != NONE && (j as usize) < at_work.len() {
                    at_work[j as usize] += 1;
                }
            }
        }
        for k in 0..c.goods.factories.len() {
            let f = c.goods.factories[k] as usize;
            let made = (at_work[f] * UNITS_PER_WORKER_HOUR)
                .min(FACTORY_STORE_CAP.saturating_sub(c.goods.stock[f]));
            c.goods.stock[f] += made;
            self.stats.goods_produced += made as u64;
        }
    }

    /// Every hour: shops low on stock order from the nearest factory of their
    /// product that has some, or from an outside wholesaler if there is none.
    pub(crate) fn restock_shops(&mut self, t: GameTime) {
        let n = self.city.num_buildings();
        self.city.goods.fit(n);
        let mut rng = Rng::new(hash3(
            self.city.seed,
            self.city.hex as u64 | 0x600D_0000_0000,
            t as u64,
        ));
        for k in 0..self.city.shops.len() {
            let s = self.city.shops[k];
            let si = s as usize;
            let c = &self.city;
            if c.is_under_construction(s) || c.closing.contains(&s) {
                continue;
            }
            let have = c.goods.stock[si] + c.goods.incoming[si];
            if have >= SHOP_REORDER_AT {
                continue;
            }
            let want = SHOP_STOCK_CAP - have;
            let product = c.goods.product[si];
            // Factory of this product with stock, the nearest one.
            let mut best = (f32::MAX, NONE);
            for &f in &c.goods.factories {
                if c.goods.product[f as usize] == product
                    && c.goods.stock[f as usize] > 0
                    && !c.closing.contains(&f)
                {
                    let d = c.bdist(s, f);
                    if d < best.0 {
                        best = (d, f);
                    }
                }
            }
            let (src_hex, src_units) = c.goods.sources[product as usize];
            let neighbor = best.1 == NONE && src_hex != c.hex && src_units > 0;
            let (from, pct) = if best.1 != NONE || neighbor {
                (best.1, WHOLESALE_PCT)
            } else {
                (c.gateway, IMPORT_PCT)
            };
            // Pays in advance what its cash allows (at most half of the cash).
            let unit = (c.b_price[si] as i64 * pct / 100).max(1);
            let afford = (c.b_cash[si].max(0) / 2 / unit) as u32;
            if neighbor {
                // Order to the neighbor: it sends the truck when it receives the order.
                let units = want.min(afford).min(src_units);
                if units == 0 {
                    continue;
                }
                let cents = unit * units as i64;
                let hex = c.hex;
                let c = &mut self.city;
                c.b_cash[si] -= cents;
                c.goods.incoming[si] += units;
                c.goods.sources[product as usize].1 -= units;
                self.stats.goods_ordered_out += units as u64;
                self.msg_out.push(CityMsg::GoodsOrder {
                    to_hex: src_hex,
                    from_hex: hex,
                    shop: s,
                    product,
                    units,
                    cents,
                });
                continue;
            }
            let mut units = want.min(afford);
            if from != c.gateway {
                units = units.min(c.goods.stock[from as usize]);
            }
            if units == 0 {
                continue;
            }
            let cost = unit * units as i64;
            let c = &mut self.city;
            c.b_cash[si] -= cost;
            if from == c.gateway {
                // Goods from off the map: the money leaves the world.
                c.external_net -= cost;
                c.goods.imported[0] += units;
                self.stats.goods_imported += units as u64;
            } else {
                c.b_cash[from as usize] += cost;
                c.goods.stock[from as usize] -= units;
                self.stats.goods_local += units as u64;
            }
            c.goods.incoming[si] += units;
            let depart = t + rng.range(0, 30) * MINUTE;
            let (fa, ta) = (c.access(from), c.access(s));
            let drive = c.roads.route_access(fa, ta);
            let arrive = depart + LOADING_S + drive;
            if self.record_trips {
                self.trips_out.push(TripOut {
                    gid: TRUCK_GID | ((self.city.hex as u64) << 32) | s as u64,
                    depart: depart + LOADING_S / 2,
                    arrive: arrive - LOADING_S / 2,
                    path: self.city.roads.last_path().to_vec(),
                    from,
                    to: s,
                    highway: 0,
                    other_hex: self.city.hex,
                    vehicle: TRUCK,
                });
            }
            self.city.goods.deliveries.push(Delivery {
                arrive,
                shop: s,
                units,
            });
        }
    }

    /// Every minute: arriving trucks unload at the shop. If the shop no longer
    /// exists, the goods are lost (they were already paid for).
    pub(crate) fn finish_deliveries(&mut self, t: GameTime) {
        let mut k = 0;
        while k < self.city.goods.deliveries.len() {
            let d = self.city.goods.deliveries[k];
            if d.arrive > t {
                k += 1;
                continue;
            }
            self.city.goods.deliveries.swap_remove(k);
            let g = &mut self.city.goods;
            let s = d.shop as usize;
            g.incoming[s] = g.incoming[s].saturating_sub(d.units);
            if self.city.b_kind[s] == BuildingKind::Shop as u8 {
                self.city.goods.stock[s] += d.units;
            } else {
                self.stats.goods_lost += d.units as u64;
            }
        }
    }
}

impl Sim {
    /// Order from a shop in another city: served from the factories of that product (the
    /// ones closest to the exit first), each one gets its share and the rest is refunded.
    pub(crate) fn goods_order(
        &mut self,
        from_hex: u32,
        shop: u32,
        product: u8,
        units: u32,
        cents: i64,
    ) {
        let t = self.now();
        let c = &mut self.city;
        c.goods.fit(c.num_buildings());
        let gw = c.gateway;
        let mut facs: Vec<u32> = c
            .goods
            .factories
            .iter()
            .copied()
            .filter(|&f| c.goods.product[f as usize] == product && !c.closing.contains(&f))
            .collect();
        facs.sort_by(|&a, &b| c.bdist(gw, a).total_cmp(&c.bdist(gw, b)).then(a.cmp(&b)));
        let unit = cents / units.max(1) as i64;
        let mut shipped = 0;
        let mut paid = 0;
        for f in facs {
            if shipped == units {
                break;
            }
            let fi = f as usize;
            let take = (units - shipped).min(self.city.goods.stock[fi]);
            if take == 0 {
                continue;
            }
            self.city.goods.stock[fi] -= take;
            self.city.b_cash[fi] += unit * take as i64;
            paid += unit * take as i64;
            shipped += take;
            // The truck goes from the factory to the exit and on along the highway.
            let (fa, ga) = (self.city.access(f), self.city.access(gw));
            let drive = self.city.roads.route_access(fa, ga);
            if self.record_trips {
                let gid = TRUCK_GID | ((self.city.hex as u64) << 32) | f as u64;
                let path = self.city.roads.last_path().to_vec();
                let (d0, d1) = (t + LOADING_S, t + LOADING_S + drive);
                self.trips_out.push(TripOut {
                    gid,
                    depart: d0,
                    arrive: d1,
                    path,
                    from: f,
                    to: gw,
                    highway: 0,
                    other_hex: self.city.hex,
                    vehicle: TRUCK,
                });
                self.trips_out.push(TripOut {
                    gid,
                    depart: d1,
                    arrive: d1 + INTERCITY_TRAVEL_S / 2,
                    path: Vec::new(),
                    from: gw,
                    to: gw,
                    highway: 1,
                    other_hex: from_hex,
                    vehicle: TRUCK,
                });
            }
        }
        self.stats.goods_exported += shipped as u64;
        self.msg_out.push(CityMsg::GoodsShipped {
            to_hex: from_hex,
            from_hex: self.city.hex,
            shop,
            ordered: units,
            shipped,
            refund: cents - paid,
        });
    }

    /// Reply from the neighbor: refunds the shop for what was not supplied and waits for the truck,
    /// which arrives on the highway and crosses the city to the shop.
    pub(crate) fn goods_shipped(
        &mut self,
        from_hex: u32,
        shop: u32,
        ordered: u32,
        shipped: u32,
        refund: i64,
    ) {
        let t = self.now();
        let c = &mut self.city;
        c.goods.fit(c.num_buildings());
        let s = shop as usize;
        c.b_cash[s] += refund;
        c.goods.incoming[s] = c.goods.incoming[s].saturating_sub(ordered - shipped);
        if shipped == 0 {
            return;
        }
        self.stats.goods_from_neighbors += shipped as u64;
        let gw = c.gateway;
        let (ga, sa) = (c.access(gw), c.access(shop));
        let drive = c.roads.route_access(ga, sa);
        let at_gate = t + LOADING_S + INTERCITY_TRAVEL_S / 2;
        let arrive = at_gate + drive;
        if self.record_trips {
            let gid = TRUCK_GID | ((from_hex as u64) << 32) | shop as u64;
            let path = self.city.roads.last_path().to_vec();
            self.trips_out.push(TripOut {
                gid,
                depart: at_gate - INTERCITY_TRAVEL_S / 2,
                arrive: at_gate,
                path: Vec::new(),
                from: gw,
                to: gw,
                highway: -1,
                other_hex: from_hex,
                vehicle: TRUCK,
            });
            self.trips_out.push(TripOut {
                gid,
                depart: at_gate,
                arrive,
                path,
                from: gw,
                to: shop,
                highway: 0,
                other_hex: self.city.hex,
                vehicle: TRUCK,
            });
        }
        self.city.goods.deliveries.push(Delivery {
            arrive,
            shop,
            units: shipped,
        });
    }
}

/// Marker for truck `gid`s (citizens never get that high).
pub const TRUCK_GID: u64 = 1 << 63;
