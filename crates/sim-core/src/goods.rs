//! Comercio con productos: fábricas que producen, tiendas con existencias y camiones que
//! los llevan. Es un módulo que se engancha a la simulación de la ciudad (ver `Sim`):
//! cada hora produce y repone, y cada minuto entrega lo que llega.
//!
//! Todo es real: una fábrica solo produce mientras su plantilla está trabajando dentro;
//! cada venta gasta unidades de la tienda; y cada reposición es un camión concreto que sale
//! de una fábrica concreta (o entra por la carretera desde fuera del mapa, si no hay
//! ninguna) y llega a la puerta de la tienda. La tienda paga al hacer el pedido: el dinero
//! pasa a la caja de la fábrica, o sale del mundo si la mercancía viene de fuera.
//!
//! Entre ciudades: cada hora el mundo le dice a cada ciudad qué vecina tiene más
//! existencias de cada producto. Una tienda sin fábrica cerca que tenga le hace un pedido
//! pagado por adelantado; la vecina lo carga en un camión que sale por su carretera y le
//! devuelve lo que no haya podido servir. Si tampoco hay vecina, viene de fuera del mapa.
//!
//! Solo las ciudades que crecen con el jugador usan productos; las ciudades grandes de
//! prueba siguen vendiendo sin existencias.

use crate::city::{BuildingKind, NONE};
use crate::rng::{hash3, Rng};
use crate::sim::{CityMsg, Sim, State, TripOut, INTERCITY_TRAVEL_S};
use crate::time::{GameTime, MINUTE};

/// Tipos de producto. Cada fábrica produce uno y cada tienda vende uno.
pub const PRODUCTS: [&str; 3] = ["alimentación", "ropa", "hogar"];
/// Existencias máximas de una tienda y nivel al que pide más (unidades).
pub const SHOP_STOCK_CAP: u32 = 300;
pub const SHOP_REORDER_AT: u32 = 150;
/// Existencias con las que abre una tienda nueva (las trae de fuera el dueño).
pub const SHOP_OPENING_STOCK: u32 = 60;
/// Almacén máximo de una fábrica (unidades).
pub const FACTORY_STORE_CAP: u32 = 3000;
/// Unidades que produce cada trabajador por hora dentro de la fábrica.
pub const UNITS_PER_WORKER_HOUR: u32 = 6;
/// Precio de compra a una fábrica de la ciudad y a un mayorista de fuera, en porcentaje
/// del precio de venta en la tienda.
pub const WHOLESALE_PCT: i64 = 45;
pub const IMPORT_PCT: i64 = 65;
/// Parte de cada venta que va a las oficinas cuando la tienda ya paga la mercancía.
pub const SERVICE_PCT_WITH_GOODS: i64 = 20;
/// Carga y descarga de un camión (además del trayecto).
pub const LOADING_S: u32 = 10 * MINUTE;
/// `TripOut::vehicle` de un camión.
pub const TRUCK: u8 = 1;

/// Un camión en camino: llega a `shop` con `units` unidades.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Delivery {
    pub arrive: GameTime,
    pub shop: u32,
    pub units: u32,
}

/// Estado del comercio de una ciudad. Las columnas van por edificio (como `b_*` en
/// `City`) y se alargan solas cuando se añaden edificios.
#[derive(Clone, Debug, Default)]
pub struct Goods {
    /// Producto que vende (tienda) o produce (fábrica).
    pub product: Vec<u8>,
    /// Unidades en la tienda o en el almacén de la fábrica.
    pub stock: Vec<u32>,
    /// Unidades pedidas que aún vienen en camión (tiendas).
    pub incoming: Vec<u32>,
    pub deliveries: Vec<Delivery>,
    /// Unidades traídas de fuera del mapa: hoy y ayer (demanda de industria).
    pub imported: [u32; 2],
    /// Por producto, la vecina con más existencias y cuántas (lo que se sabe de la última
    /// hora; se descuenta lo que ya se le ha pedido).
    pub sources: [(u32, u32); 3],
    /// Fábricas construidas (derivado, no se guarda).
    pub factories: Vec<u32>,
}

impl Goods {
    /// Alarga las columnas hasta `n` edificios.
    pub fn fit(&mut self, n: usize) {
        if self.product.len() < n {
            self.product.resize(n, 0);
            self.stock.resize(n, 0);
            self.incoming.resize(n, 0);
        }
    }

    /// Existencias en fábricas por producto.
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
    /// ¿Esta ciudad vende con existencias?
    pub(crate) fn uses_goods(&self) -> bool {
        self.city.growth
    }

    /// Cada hora: las fábricas producen con la gente que está trabajando dentro.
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

    /// Cada hora: las tiendas con pocas existencias piden a la fábrica más cercana de su
    /// producto que tenga, o a un mayorista de fuera si no hay ninguna.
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
            // Fábrica de este producto con existencias, la más cercana.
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
            // Paga por adelantado lo que su caja permita (como mucho la mitad de la caja).
            let unit = (c.b_price[si] as i64 * pct / 100).max(1);
            let afford = (c.b_cash[si].max(0) / 2 / unit) as u32;
            if neighbor {
                // Pedido a la vecina: el camión lo manda ella cuando lo reciba.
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
                // Mercancía de fuera del mapa: el dinero sale del mundo.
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

    /// Cada minuto: los camiones que llegan descargan en la tienda. Si la tienda ya no
    /// existe, la mercancía se pierde (ya estaba pagada).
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
    /// Pedido de una tienda de otra ciudad: se sirve de las fábricas de ese producto (las
    /// más cercanas a la salida primero), cada una cobra lo suyo y se devuelve el resto.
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
            // El camión va de la fábrica a la salida y sigue por la carretera.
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

    /// Respuesta de la vecina: devuelve a la tienda lo no servido y espera el camión, que
    /// llega por la carretera y cruza la ciudad hasta la tienda.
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

/// Marca de los `gid` de camiones (los ciudadanos nunca llegan tan alto).
pub const TRUCK_GID: u64 = 1 << 63;
