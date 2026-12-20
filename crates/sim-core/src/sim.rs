//! Bucle de simulación por eventos y rutinas diarias de los ciudadanos.

use crate::city::{
    CitizenRecord, City, ADULT_AGE, BUDGET_INCOME_TAX, BUDGET_PARKS, BUDGET_ROADS,
    BUDGET_SALES_TAX, BUDGET_SCHOOLS, FLAG_AWAY, FLAG_FREE, FLAG_VISITOR, NONE, RETIRE_AGE,
    ROAD_UPKEEP_PER_M_DAY, SCHOOL_UPKEEP_DAY, SCHOOL_UPKEEP_PER_STUDENT_DAY,
};
use crate::metrics::{medir, Medida as M};
use crate::rng::{hash3, Rng};
use crate::time::{GameTime, DAY, HOUR, MINUTE};
use crate::wheel::EventWheel;
use std::time::{Duration, Instant};

/// Qué hará el ciudadano cuando llegue su próxima cita.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    WakeUp = 0,
    LeaveForWork = 1,
    ArriveWork = 2,
    EndWork = 3,
    ArriveLeisure = 4,
    EndLeisure = 5,
    ArriveHome = 6,
    Sleep = 7,
    FreeTime = 8,
    /// Llega al punto de salida de la ciudad: su registro pasa a otra ciudad.
    ExitCity = 9,
    /// Entra en esta ciudad desde otra por el punto de paso.
    EnterCity = 10,
    /// Llega enfermo al centro de salud.
    ArriveClinic = 11,
    /// Sale del centro de salud ya atendido.
    EndClinic = 12,
}
pub const NUM_ACTIONS: usize = 13;
pub const ACTION_NAMES: [&str; NUM_ACTIONS] = [
    "Despertarse",
    "Salir al trabajo/colegio",
    "Llegar al trabajo/colegio",
    "Terminar jornada",
    "Llegar a ocio",
    "Terminar ocio",
    "Llegar a casa",
    "Dormir",
    "Tiempo libre",
    "Salir de la ciudad",
    "Entrar en la ciudad",
    "Llegar al centro de salud",
    "Salir del centro de salud",
];

/// Motivo de un viaje a otra ciudad.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    Work = 0,
    Leisure = 1,
    Home = 2,
    /// Se va del mundo (su casa se ha derribado y no hay otra libre).
    Emigrate = 3,
    /// Se muda a otra ciudad (`dest_hex`) con su familia: allí buscará casa.
    Migrate = 4,
}

/// Mensajes entre ciudades que no son personas: el mercado de trabajo y los puestos
/// que se liberan. Viajan por el coordinador como los traspasos y se aplican al
/// principio del paso siguiente, así que el resultado sigue siendo determinista.
#[derive(Clone, Debug, PartialEq)]
pub enum CityMsg {
    /// Alguien de otra ciudad deja su puesto aquí.
    ReleaseSeat { to_hex: u32, building: u32 },
    /// El mercado pide reservar aquí un puesto para un vecino de `home_hex`.
    ReserveSeat {
        to_hex: u32,
        building: u32,
        gid: u64,
        home_hex: u32,
    },
    /// Puesto reservado en `job_hex`: el vecino `gid` ya tiene trabajo allí.
    SeatReserved {
        to_hex: u32,
        gid: u64,
        job_hex: u32,
        building: u32,
    },
    /// Puestos libres que quedan en las ciudades vecinas.
    JobsNearby { to_hex: u32, free: u32 },
    /// Pago de las tiendas de otra ciudad a las oficinas de esta (céntimos).
    ServicePayment {
        to_hex: u32,
        from_hex: u32,
        cents: i64,
    },
    /// Qué ciudad vecina tiene más existencias de cada producto en sus fábricas.
    GoodsNearby {
        to_hex: u32,
        sources: [(u32, u32); 3],
    },
    /// Una tienda de `from_hex` pide `units` unidades y paga por adelantado `cents`.
    GoodsOrder {
        to_hex: u32,
        from_hex: u32,
        shop: u32,
        product: u8,
        units: u32,
        cents: i64,
    },
    /// Respuesta a un pedido: lo que sale en camión y lo que se devuelve de lo pagado.
    GoodsShipped {
        to_hex: u32,
        from_hex: u32,
        shop: u32,
        ordered: u32,
        shipped: u32,
        refund: i64,
    },
    /// Ciudad vecina con más viviendas libres (para las familias que se mudan).
    HomesNearby { to_hex: u32, hex: u32, free: u32 },
    /// Una ciudad ha desaparecido: quien trabajaba allí se queda sin puesto.
    CityGone { to_hex: u32, gone: u32 },
    /// Viviendas libres en cada ciudad vecina (las que tienen alguna).
    HomesIn { to_hex: u32, homes: Vec<(u32, u32)> },
}

impl CityMsg {
    pub fn to_hex(&self) -> u32 {
        match *self {
            CityMsg::ReleaseSeat { to_hex, .. }
            | CityMsg::ReserveSeat { to_hex, .. }
            | CityMsg::SeatReserved { to_hex, .. }
            | CityMsg::JobsNearby { to_hex, .. }
            | CityMsg::ServicePayment { to_hex, .. }
            | CityMsg::GoodsNearby { to_hex, .. }
            | CityMsg::GoodsOrder { to_hex, .. }
            | CityMsg::GoodsShipped { to_hex, .. }
            | CityMsg::HomesNearby { to_hex, .. }
            | CityMsg::CityGone { to_hex, .. }
            | CityMsg::HomesIn { to_hex, .. } => to_hex,
        }
    }
    fn order_key(&self) -> (u8, u64, u32) {
        match *self {
            CityMsg::ReleaseSeat { building, .. } => (0, 0, building),
            CityMsg::ReserveSeat { building, gid, .. } => (1, gid, building),
            CityMsg::SeatReserved { gid, building, .. } => (2, gid, building),
            CityMsg::JobsNearby { free, .. } => (3, 0, free),
            CityMsg::ServicePayment { from_hex, .. } => (4, from_hex as u64, 0),
            CityMsg::GoodsNearby { .. } => (5, 0, 0),
            CityMsg::GoodsOrder { from_hex, shop, .. } => (6, from_hex as u64, shop),
            CityMsg::GoodsShipped { from_hex, shop, .. } => (7, from_hex as u64, shop),
            CityMsg::HomesNearby { hex, .. } => (8, hex as u64, 0),
            CityMsg::CityGone { gone, .. } => (9, gone as u64, 0),
            CityMsg::HomesIn { .. } => (10, 0, 0),
        }
    }

    /// Dinero que viaja con el mensaje (céntimos).
    pub fn money(&self) -> i64 {
        match *self {
            CityMsg::ServicePayment { cents, .. } | CityMsg::GoodsOrder { cents, .. } => cents,
            CityMsg::GoodsShipped { refund, .. } => refund,
            _ => 0,
        }
    }
}

/// Lo que una ciudad ofrece al mercado de trabajo: parados y puestos libres.
#[derive(Clone, Debug, Default)]
pub struct MarketOffer {
    pub hex: u32,
    pub unemployed: Vec<u64>,
    pub seats: Vec<(u32, u32)>,
    /// Puestos en oficinas que funcionan (para elegir a quién comprar servicios).
    pub office_jobs: u32,
    /// Existencias en fábricas por producto (para que las vecinas sepan a quién pedir).
    pub goods_supply: [u32; 3],
    /// Viviendas libres (abiertas) y si la ciudad está abandonada.
    pub free_homes: u32,
    pub abandoned: bool,
}

/// Tiempo por carretera entre dos ciudades vecinas, de punto de paso a punto de paso.
/// También es el margen ("lookahead") que permite a los workers avanzar sin esperarse.
pub const INTERCITY_TRAVEL_S: u32 = 15 * MINUTE;

/// Un viaje dentro de la ciudad, para enseñarlo en el cliente.
#[derive(Clone, Debug)]
pub struct TripOut {
    pub gid: u64,
    pub depart: GameTime,
    pub arrive: GameTime,
    /// Cruces por los que pasa (puede estar vacía si va por el mismo tramo).
    pub path: Vec<u32>,
    /// Edificios de salida y llegada (para dibujar el trozo hasta la puerta).
    pub from: u32,
    pub to: u32,
    /// Tramo por la carretera entre ciudades: 1 = saliendo, -1 = llegando, 0 = no.
    pub highway: i8,
    /// Ciudad de destino (saliendo) o de origen (llegando).
    pub other_hex: u32,
    /// 0 = coche de un vecino, 1 = camión (`goods::TRUCK`).
    pub vehicle: u8,
}

/// Un ciudadano que sale hacia otra ciudad.
#[derive(Clone, Debug)]
pub struct Transfer {
    pub to_hex: u32,
    pub arrive_at: GameTime,
    pub record: CitizenRecord,
}

impl Action {
    fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::WakeUp,
            1 => Self::LeaveForWork,
            2 => Self::ArriveWork,
            3 => Self::EndWork,
            4 => Self::ArriveLeisure,
            5 => Self::EndLeisure,
            6 => Self::ArriveHome,
            7 => Self::Sleep,
            8 => Self::FreeTime,
            9 => Self::ExitCity,
            11 => Self::ArriveClinic,
            12 => Self::EndClinic,
            _ => Self::EnterCity,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Sleeping = 0,
    AtHome = 1,
    Traveling = 2,
    AtWork = 3,
    AtLeisure = 4,
}

#[derive(Default, Clone, Debug)]
pub struct SimStats {
    pub events: u64,
    pub events_by_action: [u64; NUM_ACTIONS],
    pub trips: u64,
    pub trip_seconds_total: u64,
    pub leisure_visits: u64,
    pub leisure_full: u64,
    pub leisure_no_venue: u64,
    pub wages_paid: i64,
    pub wages_unpaid: u64,
    pub exits: u64,
    pub entries: u64,
    pub duplicates_ignored: u64,
    pub immigrants: u64,
    pub emigrants: u64,
    pub relocations: u64,
    pub layoffs: u64,
    /// Vecinos de esta ciudad contratados en otra por el mercado de trabajo.
    pub hired_elsewhere: u64,
    pub tourist_trips: u64,
    pub park_visits: u64,
    pub fires: u64,
    pub fires_put_out: u64,
    pub buildings_burned: u64,
    /// Vecinos que se levantaron enfermos: atendidos en un centro de salud o no.
    pub sick_treated: u64,
    pub sick_untreated: u64,
    /// Robos en tiendas: los que se llevaron el dinero y los que paró la policía.
    pub crimes: u64,
    pub crimes_stopped: u64,
    /// Unidades producidas, vendidas a tiendas de la ciudad, traídas de fuera, vendidas
    /// a los vecinos y perdidas (la tienda cerró con el camión en camino).
    pub goods_produced: u64,
    pub goods_local: u64,
    pub goods_imported: u64,
    pub goods_sold: u64,
    pub goods_lost: u64,
    /// Unidades pedidas a ciudades vecinas, recibidas de ellas y servidas a ellas.
    pub goods_ordered_out: u64,
    pub goods_from_neighbors: u64,
    pub goods_exported: u64,
    /// Visitas a una tienda sin existencias.
    pub out_of_stock: u64,
    /// Ciclo de vida: nacimientos, muertes, parejas nuevas, jóvenes que se independizan
    /// y jubilaciones.
    pub births: u64,
    pub deaths: u64,
    pub couples: u64,
    pub moved_out: u64,
    pub retirements: u64,
    pub sales: i64,
    pub taxes: i64,
    /// Impuesto a empresas cobrado (céntimos).
    pub business_tax: u64,
    /// Personas que han llegado mudándose de otra ciudad y que se han ido a vivir a otra.
    pub moved_in: u64,
    pub moved_away: u64,
    /// Llegaron mudándose pero ya no había casa libre: se fueron del mundo.
    pub migrants_turned_away: u64,
    /// Personas que se han mudado a la ciudad donde trabajaban.
    pub moved_for_work: u64,
    /// Qué eligen en su tiempo libre: casa, comer, compras, parque, turismo
    /// (ver `needs::CHOICE_NAMES`).
    pub choices: [u64; 6],
    pub sim_wall: Duration,
}

pub struct Sim {
    pub city: City,
    pub wheel: EventWheel,
    pub stats: SimStats,
    /// Cada cuántos segundos de juego se refresca la congestión.
    pub congestion_refresh: u32,
    /// Hexágonos vecinos a los que se puede viajar.
    pub neighbors: Vec<u32>,
    /// Probabilidad de que un adulto con tiempo libre haga turismo en una ciudad vecina.
    pub tourism_chance: f32,
    /// Ciudadanos que han salido de la ciudad desde la última recogida.
    pub outbox: Vec<Transfer>,
    /// Si alguien está mirando la ciudad, se guardan los viajes con su ruta.
    pub record_trips: bool,
    pub trips_out: Vec<TripOut>,
    /// La ciudad ha cambiado (obras, calles): hay que volver a mandar el plano.
    pub layout_dirty: bool,
    /// Mensajes para otras ciudades desde la última recogida.
    pub msg_out: Vec<CityMsg>,
    buf: Vec<u32>,
}

/// Ejecuta `f` midiendo su tiempo como `m`.
#[inline(always)]
fn medido<R>(m: M, f: impl FnOnce() -> R) -> R {
    let _g = medir(m);
    f()
}

#[inline]
fn day_start(t: GameTime) -> GameTime {
    t - t % DAY
}

impl Sim {
    /// Empieza con todos durmiendo en casa y su despertador puesto.
    pub fn new(mut city: City, start: GameTime, congestion_refresh: u32) -> Self {
        let mut wheel = EventWheel::new(start);
        for c in 0..city.num_citizens() {
            if !city.is_active(c) {
                continue;
            }
            let mut wake = day_start(start) + city.c_wake_min[c] as u32 * MINUTE;
            if wake <= start {
                wake += DAY;
            }
            city.c_state[c] = State::Sleeping as u8;
            city.c_next_action[c] = Action::WakeUp as u8;
            city.c_next_time[c] = wake;
            city.c_last_update[c] = start;
            wheel.schedule(wake, c as u32);
        }
        Sim::with(city, wheel, congestion_refresh)
    }

    fn with(city: City, wheel: EventWheel, congestion_refresh: u32) -> Self {
        Sim {
            city,
            wheel,
            stats: SimStats::default(),
            congestion_refresh,
            neighbors: Vec::new(),
            tourism_chance: 0.0,
            outbox: Vec::new(),
            record_trips: false,
            trips_out: Vec::new(),
            layout_dirty: false,
            msg_out: Vec::new(),
            buf: Vec::new(),
        }
    }

    /// Reconstruye la simulación a partir del estado guardado (sin repetir nada).
    pub fn resume(city: City, now: GameTime, congestion_refresh: u32) -> Self {
        let mut wheel = EventWheel::new(now);
        for c in 0..city.num_citizens() {
            if city.is_active(c) {
                wheel.schedule(city.c_next_time[c], c as u32);
            }
        }
        Sim::with(city, wheel, congestion_refresh)
    }

    /// Recibe ciudadanos que llegan de otras ciudades. Se aplican en orden determinista.
    pub fn deliver(&mut self, mut incoming: Vec<Transfer>) {
        let _m = medir(M::CiudadEntregar);
        incoming.sort_by_key(|tr| (tr.arrive_at, tr.record.gid, tr.record.seq));
        for tr in incoming {
            debug_assert_eq!(tr.to_hex, self.city.hex);
            match self.city.import(&tr.record) {
                Some(i) => {
                    assert!(
                        tr.arrive_at >= self.wheel.now(),
                        "un traspaso llegó tarde: falta margen"
                    );
                    self.city.c_state[i] = State::Traveling as u8;
                    self.schedule(i as u32, tr.arrive_at, Action::EnterCity);
                    if self.record_trips {
                        // Y la segunda mitad, llegando por la carretera de esta ciudad.
                        let gw = self.city.gateway;
                        self.trips_out.push(TripOut {
                            gid: tr.record.gid,
                            depart: tr.arrive_at - INTERCITY_TRAVEL_S / 2,
                            arrive: tr.arrive_at,
                            path: Vec::new(),
                            from: gw,
                            to: gw,
                            highway: -1,
                            // Viene de su casa, o vuelve a casa (del trabajo o de turismo).
                            other_hex: if tr.record.home_hex != self.city.hex {
                                tr.record.home_hex
                            } else if tr.record.job_hex != self.city.hex {
                                tr.record.job_hex
                            } else {
                                crate::city::gid_hex(tr.record.gid)
                            },
                            vehicle: 0,
                        });
                    }
                }
                None => self.stats.duplicates_ignored += 1,
            }
        }
    }

    /// Aplica mensajes de otras ciudades, en orden determinista.
    pub fn deliver_msgs(&mut self, mut msgs: Vec<CityMsg>) {
        let _m = medir(M::CiudadEntregar);
        msgs.sort_by_key(|m| m.order_key());
        let hex = self.city.hex;
        for m in msgs {
            match m {
                CityMsg::ServicePayment { cents, .. } => self.city.services_owed += cents,
                CityMsg::ReleaseSeat { building, .. } => {
                    let b = building as usize;
                    self.city.b_used[b] = self.city.b_used[b].saturating_sub(1);
                }
                CityMsg::ReserveSeat {
                    building,
                    gid,
                    home_hex,
                    ..
                } => {
                    let b = building as usize;
                    if self.city.b_used[b] < self.city.b_capacity[b] {
                        self.city.b_used[b] += 1;
                        self.msg_out.push(CityMsg::SeatReserved {
                            to_hex: home_hex,
                            gid,
                            job_hex: hex,
                            building,
                        });
                    }
                }
                CityMsg::SeatReserved {
                    gid,
                    job_hex,
                    building,
                    ..
                } => {
                    let i = crate::city::gid_slot(gid) as usize;
                    let c = &mut self.city;
                    let ok = i < c.num_citizens()
                        && c.c_gid[i] == gid
                        && c.c_flags[i] == 0
                        && c.c_job[i] == NONE
                        && (ADULT_AGE..RETIRE_AGE).contains(&c.c_age[i]);
                    if ok {
                        c.c_job[i] = building;
                        c.c_job_hex[i] = job_hex;
                        self.stats.hired_elsewhere += 1;
                    } else {
                        // Ya no lo necesita: el puesto vuelve a quedar libre.
                        self.msg_out.push(CityMsg::ReleaseSeat {
                            to_hex: job_hex,
                            building,
                        });
                    }
                }
                CityMsg::JobsNearby { free, .. } => self.city.jobs_nearby = free,
                CityMsg::GoodsNearby { sources, .. } => self.city.goods.sources = sources,
                CityMsg::GoodsOrder {
                    from_hex,
                    shop,
                    product,
                    units,
                    cents,
                    ..
                } => self.goods_order(from_hex, shop, product, units, cents),
                CityMsg::GoodsShipped {
                    from_hex,
                    shop,
                    ordered,
                    shipped,
                    refund,
                    ..
                } => self.goods_shipped(from_hex, shop, ordered, shipped, refund),
                CityMsg::HomesNearby { hex, free, .. } => self.city.homes_nearby = (hex, free),
                CityMsg::HomesIn { homes, .. } => self.city.homes_in = homes,
                CityMsg::CityGone { gone, .. } => {
                    let c = &mut self.city;
                    for i in 0..c.num_citizens() {
                        if c.c_job_hex[i] == gone && c.c_flags[i] & FLAG_FREE == 0 {
                            c.c_job[i] = NONE;
                            c.c_job_hex[i] = c.hex;
                        }
                    }
                }
            }
        }
    }

    /// Parados presentes y puestos libres, para el mercado de trabajo entre ciudades.
    pub fn market_offer(&self) -> MarketOffer {
        let c = &self.city;
        let unemployed = (0..c.num_citizens())
            .filter(|&i| {
                c.c_flags[i] == 0
                    && c.c_job[i] == NONE
                    && c.c_home_hex[i] == c.hex
                    && (ADULT_AGE..RETIRE_AGE).contains(&c.c_age[i])
            })
            .take(500)
            .map(|i| c.c_gid[i])
            .collect();
        let seats = (0..c.num_buildings())
            .filter(|&b| {
                crate::city::BuildingKind::from_u8(c.b_kind[b]).is_workplace()
                    && c.b_used[b] < c.b_capacity[b]
            })
            .map(|b| (b as u32, c.b_capacity[b] - c.b_used[b]))
            .collect();
        MarketOffer {
            hex: c.hex,
            unemployed,
            seats,
            office_jobs: self.working_offices().map(|b| c.b_capacity[b]).sum(),
            goods_supply: c.goods.supply(),
            free_homes: (0..c.num_buildings())
                .filter(|&b| c.b_kind[b] == crate::city::BuildingKind::Residential as u8)
                .map(|b| c.b_capacity[b].saturating_sub(c.b_used[b]))
                .sum(),
            abandoned: c.abandoned_at != NONE,
        }
    }

    /// Deja libre el puesto o la plaza de un ciudadano (aquí o en otra ciudad).
    pub(crate) fn release_seat(&mut self, i: usize) {
        let j = self.city.c_job[i];
        if j == NONE {
            return;
        }
        if self.city.c_job_hex[i] == self.city.hex {
            let b = j as usize;
            self.city.b_used[b] = self.city.b_used[b].saturating_sub(1);
        } else {
            self.msg_out.push(CityMsg::ReleaseSeat {
                to_hex: self.city.c_job_hex[i],
                building: j,
            });
        }
        self.city.c_job[i] = NONE;
        self.city.c_job_hex[i] = self.city.hex;
    }

    fn is_closing(&self, b: u32) -> bool {
        b != NONE && self.city.b_capacity[b as usize] == 0 && self.city.closing.contains(&b)
    }

    /// Su casa se derriba: el hogar se muda a otra vivienda libre o, si no hay, se va
    /// del mundo cuando estén todos en casa. Devuelve si este ciudadano ya se va.
    fn rehome(&mut self, c: u32, t: GameTime) -> bool {
        let i = c as usize;
        let (hh, old, hex) = (self.city.c_household[i], self.city.c_home[i], self.city.hex);
        let members: Vec<usize> = (0..self.city.num_citizens())
            .filter(|&j| {
                self.city.c_household[j] == hh
                    && self.city.c_home[j] == old
                    && self.city.c_home_hex[j] == hex
                    && self.city.c_flags[j] & (FLAG_FREE | FLAG_VISITOR) == 0
            })
            .collect();
        // En una ciudad abandonada nadie se queda: se van todos.
        let new = if self.city.abandoned_at == NONE {
            self.city.find_free_home()
        } else {
            NONE
        };
        if new != NONE {
            for &j in &members {
                self.city.c_home[j] = new;
            }
            self.city.b_used[old as usize] -= 1;
            self.city.b_used[new as usize] += 1;
            self.stats.relocations += 1;
            return false;
        }
        let all_home = members.iter().all(|&j| {
            self.city.c_flags[j] == 0
                && (self.city.c_state[j] == State::AtHome as u8
                    || self.city.c_state[j] == State::Sleeping as u8)
        });
        if !all_home {
            return false;
        }
        self.city.b_used[old as usize] -= 1;
        // A la ciudad vecina con más casas libres, si la hay; si no, fuera del mundo.
        let (dest, purpose) = match self.city.homes_nearby {
            (h, n) if h != NONE && n > 0 && self.neighbors.contains(&h) => {
                self.city.homes_nearby.1 -= 1;
                (h, Purpose::Migrate)
            }
            _ => (NONE, Purpose::Emigrate),
        };
        for &j in &members {
            // Un puesto en la ciudad de destino se conserva: allí seguirá yendo a trabajar.
            if purpose == Purpose::Emigrate || self.city.c_job_hex[j] != dest {
                self.release_seat(j);
            }
            self.leave_city(j as u32, t, old, dest, purpose);
        }
        true
    }

    pub fn now(&self) -> GameTime {
        self.wheel.now()
    }

    /// Simula hasta `end` (exclusivo) tan rápido como pueda.
    pub fn run_until(&mut self, end: GameTime) {
        let t0 = Instant::now();
        let mut buf = std::mem::take(&mut self.buf);
        let _m = medir(M::CiudadSimular);
        while self.wheel.now() < end {
            let m = medir(M::CiudadRueda);
            let t = self.wheel.pop_second(&mut buf);
            // Orden fijo dentro de cada segundo: el resultado no depende de cómo se
            // reconstruyó la cola (por ejemplo, tras mover la ciudad de worker).
            buf.sort_unstable();
            buf.dedup();
            drop(m);
            if !buf.is_empty() {
                let _m = medir(M::CiudadEventos);
                for &c in &buf {
                    // Citas viejas: el ciudadano cambió de plan (por ejemplo, se va de la
                    // ciudad) y su cita anterior sigue en la rueda. Se ignoran.
                    if self.city.c_next_time[c as usize] != t || !self.city.is_active(c as usize) {
                        continue;
                    }
                    self.handle(c, t);
                }
            }
            if self.congestion_refresh > 0 && t > 0 && t % self.congestion_refresh == 0 {
                let _m = medir(M::CiudadCongestion);
                self.city.roads.refresh_congestion(self.congestion_refresh);
            }
            if t % MINUTE == 0 && !self.city.closing.is_empty() {
                let _m = medir(M::CiudadCierres);
                if self.city.finish_closings() {
                    self.layout_dirty = true;
                }
            }
            if t > 0 && t % DAY == 0 {
                medido(M::CiudadDiaImpuestoEmpresas, || self.business_tax());
                medido(M::CiudadDiaCierre, || {
                    self.city.budget.roll_day();
                    self.city.goods.roll_day();
                });
                medido(M::CiudadDiaSalarios, || self.review_wages());
            }
            if t % HOUR == 0 {
                medido(M::CiudadHoraServicios, || self.pay_services());
            }
            if self.city.growth {
                if t % HOUR == 0 {
                    medido(M::CiudadHoraMantenimiento, || self.pay_upkeep());
                    medido(M::CiudadHoraIncendios, || self.start_fires(t));
                    medido(M::CiudadHoraDelitos, || self.crimes(t));
                    medido(M::CiudadHoraProduccion, || self.produce_goods());
                    medido(M::CiudadHoraReponer, || self.restock_shops(t));
                }
                if t % MINUTE == 0 && !self.city.goods.deliveries.is_empty() {
                    medido(M::CiudadMinutoEntregas, || self.finish_deliveries(t));
                }
                if t % MINUTE == 0 && !self.city.fires.is_empty() {
                    medido(M::CiudadMinutoIncendios, || self.finish_fires(t));
                }
                if t % MINUTE == 0 && !self.city.pending_builds.is_empty() {
                    medido(M::CiudadMinutoObras, || self.finish_builds(t));
                }
                if t > 0 && t % DAY == 0 {
                    medido(M::CiudadDiaAbandono, || self.abandon_day(t));
                    if self.city.abandoned_at == NONE {
                        medido(M::CiudadDiaVida, || self.life_day(t));
                        medido(M::CiudadDiaMudanzas, || self.move_for_work(t));
                    }
                }
                if t > 0 && t % crate::build::GROWTH_TICK_S == 0 {
                    medido(M::CiudadCrecimiento, || self.growth_tick(t));
                }
            }
        }
        self.buf = buf;
        self.stats.sim_wall += t0.elapsed();
    }

    /// Gastos fijos de la ciudad, cobrados cada hora: mantenimiento de calles y colegios.
    /// El dinero sale del mundo (contratistas de fuera), así que se apunta como externo.
    fn pay_upkeep(&mut self) {
        let r = &self.city.roads;
        let mut roads = 0i64;
        for e in 0..r.num_edges() {
            if r.is_dead(e) {
                continue;
            }
            let len = r.edge_len[e] as i64;
            let mult = if r.edge_kind[e] == crate::roads::KIND_AVENUE {
                2
            } else {
                1
            };
            roads += len * ROAD_UPKEEP_PER_M_DAY * mult;
        }
        let mut schools = 0i64;
        for b in 0..self.city.num_buildings() {
            if self.city.b_kind[b] == crate::city::BuildingKind::School as u8
                && !self.city.is_under_construction(b as u32)
            {
                schools +=
                    SCHOOL_UPKEEP_DAY + SCHOOL_UPKEEP_PER_STUDENT_DAY * self.city.b_used[b] as i64;
            }
        }
        let parks = self.city.parks.len() as i64 * crate::city::PARK_UPKEEP_DAY;
        let (roads, schools, parks) = (roads / 24, schools / 24, parks / 24);
        let c = &mut self.city;
        c.treasury -= roads + schools + parks;
        c.external_net -= roads + schools + parks;
        c.budget.today[BUDGET_ROADS] -= roads;
        c.budget.today[BUDGET_SCHOOLS] -= schools;
        c.budget.today[BUDGET_PARKS] -= parks;
        // Bomberos, policía y sanidad: la ciudad pone en su caja los sueldos de la gente
        // contratada (dinero que se queda en el mundo) y paga aparte el mantenimiento del
        // edificio (sale fuera).
        use crate::city::{
            BuildingKind, BUDGET_FIRE, BUDGET_HEALTH, BUDGET_POLICE, CLINIC_UPKEEP_DAY,
            FIRE_STATION_UPKEEP_DAY, POLICE_STATION_UPKEEP_DAY,
        };
        for (kind, line, upkeep) in [
            (
                BuildingKind::FireStation,
                BUDGET_FIRE,
                FIRE_STATION_UPKEEP_DAY,
            ),
            (
                BuildingKind::PoliceStation,
                BUDGET_POLICE,
                POLICE_STATION_UPKEEP_DAY,
            ),
            (BuildingKind::Clinic, BUDGET_HEALTH, CLINIC_UPKEEP_DAY),
        ] {
            let list = match kind {
                BuildingKind::FireStation => c.fire_stations.clone(),
                BuildingKind::PoliceStation => c.police_stations.clone(),
                _ => c.clinics.clone(),
            };
            for b in list {
                let b = b as usize;
                if c.b_capacity[b] > 0 {
                    let payroll = c.b_used[b] as i64 * c.b_wage[b] as i64 / 24;
                    let fixed = upkeep / 24;
                    c.treasury -= payroll + fixed;
                    c.b_cash[b] += payroll;
                    c.external_net -= fixed;
                    c.budget.today[line] -= payroll + fixed;
                }
            }
        }
    }

    /// Cada hora puede empezar a arder algún edificio. Si hay bomberos con gente a menos de
    /// FIRE_COVER_M, llegan por la calle y lo apagan; si no, el edificio se pierde.
    fn start_fires(&mut self, t: GameTime) {
        use crate::city::{BuildingKind, FIRE_CHANCE_PER_DAY};
        let mut rng = Rng::new(hash3(
            self.city.seed,
            self.city.hex as u64 | 0xF1_0000_0000,
            t as u64,
        ));
        for b in 0..self.city.num_buildings() as u32 {
            let k = BuildingKind::from_u8(self.city.b_kind[b as usize]);
            let flammable = matches!(
                k,
                BuildingKind::Residential
                    | BuildingKind::Shop
                    | BuildingKind::Office
                    | BuildingKind::School
            );
            if !flammable || !rng.chance(FIRE_CHANCE_PER_DAY / 24.0) {
                continue;
            }
            let c = &self.city;
            if c.is_under_construction(b)
                || c.closing.contains(&b)
                || c.fires.iter().any(|f| f.0 == b)
            {
                continue;
            }
            let s = c.fire_station_near(b);
            let fire = if s != NONE {
                // Salen del parque y van por la calle: lo apagan 15 min después de llegar.
                let (from, to) = (c.access(s), c.access(b));
                let drive = self.city.roads.route_access(from, to).min(30 * MINUTE);
                (b, t + 5 * MINUTE + drive + 15 * MINUTE, true)
            } else {
                (b, t + 30 * MINUTE, false)
            };
            self.city.fires.push(fire);
            self.stats.fires += 1;
            self.layout_dirty = true;
        }
    }

    /// Un vecino se levanta enfermo: va al centro de salud más cercano con sitio (lo
    /// reserva al salir) o, si no hay ninguno a su alcance, pasa el día en casa sin
    /// atender. En los dos casos pierde el día de trabajo o de colegio.
    fn fall_sick(&mut self, c: u32, t: GameTime) {
        let i = c as usize;
        let home = self.city.c_home[i];
        let cl = self.city.clinic_near(home, false);
        if cl == NONE {
            self.stats.sick_untreated += 1;
            // Un día de reposo en casa ayuda algo.
            let h = self.city.health(i).saturating_add(25);
            self.city.set_health(i, h);
            self.arrive_home(c, t);
            return;
        }
        self.city.b_visitors[cl as usize] += 1;
        self.travel(c, t, home, cl, Action::ArriveClinic);
    }

    /// Cada hora, algún vecino en paro puede intentar robar en una tienda de la ciudad.
    /// Si hay una comisaría con policías a su alcance, lo paran; si no, el dinero pasa
    /// de verdad de la caja de la tienda al bolsillo del ladrón.
    fn crimes(&mut self, t: GameTime) {
        use crate::city::CRIME_CHANCE_PER_DAY;
        if self.city.shops.is_empty() {
            return;
        }
        let mut rng = Rng::new(hash3(
            self.city.seed,
            self.city.hex as u64 | 0xC4_0000_0000,
            t as u64,
        ));
        for i in 0..self.city.num_citizens() {
            let c = &self.city;
            if c.c_flags[i] != 0
                || c.c_home_hex[i] != c.hex
                || c.c_job[i] != NONE
                || !(ADULT_AGE..RETIRE_AGE).contains(&c.c_age[i])
                || c.c_state[i] == State::Traveling as u8
                || !rng.chance(CRIME_CHANCE_PER_DAY / 24.0)
            {
                continue;
            }
            let shop = c.shops[rng.below(c.shops.len() as u32) as usize];
            let s = shop as usize;
            if c.b_cash[s] <= 0 || c.closing.contains(&shop) {
                continue;
            }
            if c.police_near(shop) != NONE {
                self.stats.crimes_stopped += 1;
                continue;
            }
            let amount = c.b_cash[s].min(rng.range(5_000, 30_000) as i64);
            self.city.b_cash[s] -= amount;
            self.city.c_money[i] += amount;
            self.stats.crimes += 1;
        }
    }

    /// Termina los incendios cuya hora ha llegado: apagados o con el edificio perdido.
    fn finish_fires(&mut self, t: GameTime) {
        let mut k = 0;
        while k < self.city.fires.len() {
            let (b, at, saved) = self.city.fires[k];
            if at > t {
                k += 1;
                continue;
            }
            self.city.fires.swap_remove(k);
            self.layout_dirty = true;
            if saved {
                self.stats.fires_put_out += 1;
            } else {
                // Se pierde: quien viva o trabaje allí se muda, se va o queda sin puesto.
                let c = &self.city;
                if !c.is_under_construction(b) && !c.closing.contains(&b) {
                    self.stats.buildings_burned += 1;
                    let _ = self.city.demolish_lot(b);
                }
            }
        }
    }

    /// Cada empresa mira cada noche cómo le ha ido el día: si pierde dinero baja sueldos
    /// un 3 %; si gana y tiene colchón (30 días de nómina) los sube. Así los sueldos se
    /// ajustan a lo que de verdad venden, sin fijarlos a mano.
    /// Al cerrar el día, cada empresa (tienda, oficina, fábrica) que ha ganado dinero paga
    /// a su ciudad un porcentaje de ese beneficio: lo que ha crecido su caja en el día,
    /// después de sueldos y compras. Las que pierden no pagan.
    fn business_tax(&mut self) {
        use crate::city::{BuildingKind, BUDGET_BUSINESS_TAX};
        let c = &mut self.city;
        let pct = c.budget.business_tax_pct as i64;
        for b in 0..c.num_buildings() {
            let firm = matches!(
                BuildingKind::from_u8(c.b_kind[b]),
                BuildingKind::Shop | BuildingKind::Office | BuildingKind::Factory
            );
            let profit = c.b_cash[b] - c.b_cash_prev[b];
            if firm && profit > 0 {
                let tax = profit * pct / 100;
                c.b_cash[b] -= tax;
                c.treasury += tax;
                c.budget.today[BUDGET_BUSINESS_TAX] += tax;
                self.stats.taxes += tax;
                self.stats.business_tax += tax as u64;
            }
        }
    }

    fn review_wages(&mut self) {
        use crate::city::{BuildingKind, MAX_WAGE, MIN_WAGE};
        let c = &mut self.city;
        for b in 0..c.num_buildings() {
            let firm = matches!(
                BuildingKind::from_u8(c.b_kind[b]),
                BuildingKind::Shop | BuildingKind::Office
            );
            if firm && c.b_capacity[b] > 0 && c.b_used[b] > 0 {
                let payroll = c.b_used[b] as i64 * c.b_wage[b] as i64;
                let delta = c.b_cash[b] - c.b_cash_prev[b];
                let w = c.b_wage[b];
                if delta < -payroll / 20 {
                    c.b_wage[b] = (w - w * 3 / 100).max(MIN_WAGE);
                } else if delta > payroll / 20 && c.b_cash[b] > 30 * payroll {
                    c.b_wage[b] = (w + w * 3 / 100).min(MAX_WAGE);
                }
            }
            c.b_cash_prev[b] = c.b_cash[b];
        }
    }

    /// Oficinas construidas y abiertas.
    fn working_offices(&self) -> impl Iterator<Item = usize> + '_ {
        let c = &self.city;
        (0..c.num_buildings()).filter(move |&b| {
            c.b_kind[b] == crate::city::BuildingKind::Office as u8
                && c.b_capacity[b] > 0
                && !c.is_under_construction(b as u32)
        })
    }

    /// Reparte lo que deben las tiendas entre las oficinas de la ciudad, según su plantilla.
    /// Si no hay ninguna, el dinero espera a que el mercado lo mande a una vecina.
    fn pay_services(&mut self) {
        let owed = self.city.services_owed;
        if owed <= 0 {
            return;
        }
        let offices: Vec<usize> = self.working_offices().collect();
        let staff: i64 = offices
            .iter()
            .map(|&b| self.city.b_capacity[b] as i64)
            .sum();
        if staff == 0 {
            return;
        }
        let mut left = owed;
        for (k, &b) in offices.iter().enumerate() {
            let share = if k + 1 == offices.len() {
                left
            } else {
                owed * self.city.b_capacity[b] as i64 / staff
            };
            self.city.b_cash[b] += share;
            left -= share;
        }
        self.city.services_owed = 0;
    }

    /// Lo que se debe a oficinas de fuera porque aquí no hay ninguna (lo saca de la ciudad).
    pub fn take_services_export(&mut self) -> i64 {
        if self.working_offices().next().is_some() {
            return 0;
        }
        std::mem::take(&mut self.city.services_owed)
    }

    #[inline]
    pub(crate) fn schedule(&mut self, c: u32, at: GameTime, action: Action) {
        let i = c as usize;
        self.city.c_next_action[i] = action as u8;
        self.city.c_next_time[i] = at;
        self.wheel.schedule(at, c);
    }

    /// Actualiza las necesidades por el tiempo transcurrido, sin haberlas tocado antes.
    #[inline]
    fn update_needs(&mut self, i: usize, t: GameTime) {
        let dt = t - self.city.c_last_update[i];
        let city = &mut self.city;
        city.c_hunger[i] = (city.c_hunger[i] as u32 + dt / 400).min(255) as u8;
        city.c_fun[i] = (city.c_fun[i] as u32).saturating_sub(dt / 600) as u8;
        if city.c_state[i] != State::Sleeping as u8 {
            city.c_energy[i] = (city.c_energy[i] as u32).saturating_sub(dt / 300) as u8;
        }
        city.c_last_update[i] = t;
    }

    pub(crate) fn travel(&mut self, c: u32, t: GameTime, from: u32, to: u32, arrive: Action) {
        let (fa, ta) = (self.city.access(from), self.city.access(to));
        let secs = if from == to {
            crate::roads::TRIP_OVERHEAD_S
        } else {
            let _m = medir(M::CiudadRutas);
            self.city.roads.route_access(fa, ta)
        };
        if self.record_trips && from != to {
            self.trips_out.push(TripOut {
                gid: self.city.c_gid[c as usize],
                depart: t,
                arrive: t + secs,
                path: self.city.roads.last_path().to_vec(),
                from,
                to,
                highway: 0,
                other_hex: self.city.hex,
                vehicle: 0,
            });
        }
        self.stats.trips += 1;
        self.stats.trip_seconds_total += secs as u64;
        let i = c as usize;
        self.city.c_state[i] = State::Traveling as u8;
        self.city.c_loc[i] = to;
        self.schedule(c, t + secs, arrive);
    }

    /// Viaja hasta el punto de paso y, al llegar, sale hacia `dest_hex`.
    pub(crate) fn leave_city(
        &mut self,
        c: u32,
        t: GameTime,
        from: u32,
        dest_hex: u32,
        purpose: Purpose,
    ) {
        let i = c as usize;
        self.city.c_purpose[i] = purpose as u8;
        self.city.c_dest_hex[i] = dest_hex;
        let gw = self.city.gateway;
        self.travel(c, t, from, gw, Action::ExitCity);
    }

    /// Vuelve a casa, esté en su ciudad o en otra.
    pub(crate) fn go_home(&mut self, c: u32, t: GameTime, from: u32) {
        let i = c as usize;
        if self.city.c_home_hex[i] == self.city.hex {
            let home = self.city.c_home[i];
            if from == home {
                self.arrive_home(c, t);
            } else {
                self.travel(c, t, from, home, Action::ArriveHome);
            }
        } else {
            let hh = self.city.c_home_hex[i];
            self.leave_city(c, t, from, hh, Purpose::Home);
        }
    }

    /// Tiempo libre desde `from`: lo decide por sus necesidades (ver `needs`).
    fn leisure_or_home(&mut self, c: u32, t: GameTime, from: u32, rng: &mut Rng, _p: f32) {
        self.free_time(c, t, from, rng);
    }

    fn arrive_home(&mut self, c: u32, t: GameTime) {
        let i = c as usize;
        self.city.c_state[i] = State::AtHome as u8;
        self.city.c_loc[i] = self.city.c_home[i];
        // Se acuesta unas 16 h después de su hora de levantarse.
        let mut bed = day_start(t) + self.city.c_wake_min[i] as u32 * MINUTE + 16 * HOUR;
        if bed < t + 30 * MINUTE {
            bed = t + 30 * MINUTE;
        }
        self.schedule(c, bed, Action::Sleep);
    }

    fn handle(&mut self, c: u32, t: GameTime) {
        let i = c as usize;
        let action = Action::from_u8(self.city.c_next_action[i]);
        let _m = medir(M::evento(action as u8));
        self.stats.events += 1;
        self.stats.events_by_action[action as usize] += 1;
        self.update_needs(i, t);
        let mut rng = Rng::new(hash3(self.city.seed, self.city.c_gid[i], t as u64));
        let age = self.city.c_age[i];
        match action {
            Action::WakeUp => {
                self.city.c_state[i] = State::AtHome as u8;
                if self.city.c_home_hex[i] == self.city.hex
                    && self.is_closing(self.city.c_home[i])
                    && self.rehome(c, t)
                {
                    return;
                }
                self.city.c_energy[i] = 255;
                self.city.c_hunger[i] = self.city.c_hunger[i].saturating_sub(120); // desayuno
                                                                                   // Algunos días se levanta enfermo: no va a trabajar ni al colegio.
                if self.city.growth
                    && self.city.c_home_hex[i] == self.city.hex
                    && rng.chance(crate::city::sick_chance(self.city.health(i)))
                {
                    self.fall_sick(c, t);
                    return;
                }
                if self.city.c_job[i] != NONE {
                    self.schedule(c, t + rng.range(30, 75) * MINUTE, Action::LeaveForWork);
                } else if age >= 4 {
                    self.schedule(c, t + rng.range(60, 180) * MINUTE, Action::FreeTime);
                } else {
                    // Los más pequeños se quedan en casa con la familia.
                    self.arrive_home(c, t);
                }
            }
            Action::LeaveForWork => {
                let (home, job) = (self.city.c_home[i], self.city.c_job[i]);
                if job == NONE {
                    // Su puesto era de una ciudad que ha desaparecido: día libre.
                    self.leisure_or_home(c, t, home, &mut rng, 0.6);
                    return;
                }
                if self.city.c_job_hex[i] == self.city.hex {
                    self.travel(c, t, home, job, Action::ArriveWork);
                } else {
                    let jh = self.city.c_job_hex[i];
                    self.leave_city(c, t, home, jh, Purpose::Work);
                }
            }
            Action::ArriveWork => {
                let job = self.city.c_job[i];
                if self.is_closing(job) {
                    // Lo han cerrado: se queda sin puesto y vuelve a casa.
                    self.release_seat(i);
                    self.stats.layoffs += 1;
                    self.go_home(c, t, job);
                    return;
                }
                self.city.c_state[i] = State::AtWork as u8;
                let shift = if age >= ADULT_AGE {
                    9 * HOUR
                } else {
                    6 * HOUR + 30 * MINUTE
                };
                self.schedule(c, t + shift, Action::EndWork);
            }
            Action::EndWork => {
                let job = self.city.c_job[i];
                if age >= ADULT_AGE && age < RETIRE_AGE {
                    // El sueldo sale de la caja real de la empresa.
                    let j = job as usize;
                    let wage = (self.city.b_wage[j] as i64).min(self.city.b_cash[j].max(0));
                    if wage < self.city.b_wage[j] as i64 {
                        self.stats.wages_unpaid += 1;
                    }
                    let tax = wage * self.city.budget.income_tax_pct as i64 / 100;
                    self.city.b_cash[j] -= wage;
                    self.city.c_money[i] += wage - tax;
                    self.city.treasury += tax;
                    self.city.budget.today[BUDGET_INCOME_TAX] += tax;
                    self.stats.wages_paid += wage;
                    self.stats.taxes += tax;
                }
                self.city.c_hunger[i] = self.city.c_hunger[i].saturating_sub(40); // bocadillo en el trabajo
                self.leisure_or_home(c, t, job, &mut rng, 0.5);
            }
            Action::ArriveLeisure => {
                let v = self.city.c_loc[i] as usize;
                if self.city.b_price[v] == 0 && self.city.b_visitors[v] < self.city.b_leisure_cap[v]
                {
                    // Parque: no se paga nada.
                    self.stats.park_visits += 1;
                    self.city.b_visitors[v] += 1;
                    self.city.c_fun[i] = self.city.c_fun[i].saturating_add(150);
                    self.city.c_state[i] = State::AtLeisure as u8;
                    self.schedule(c, t + rng.range(30, 120) * MINUTE, Action::EndLeisure);
                } else if self.city.b_visitors[v] < self.city.b_leisure_cap[v]
                    && (!self.uses_goods() || self.city.goods.stock.get(v).is_some_and(|&s| s > 0))
                {
                    // Cuánto compra depende de lo que tiene ahorrado: con más ahorros, más
                    // cosas (hasta 20). Así el gasto sigue a los ingresos y el dinero circula.
                    // Con productos, no puede llevarse más de lo que hay en la tienda.
                    let unit = self.city.b_price[v] as i64;
                    let mut items = (self.city.c_money[i] / (unit * 8)).clamp(1, 20);
                    let fee_pct = if self.uses_goods() {
                        items = items.min(self.city.goods.stock[v] as i64);
                        self.city.goods.stock[v] -= items as u32;
                        self.stats.goods_sold += items as u64;
                        crate::goods::SERVICE_PCT_WITH_GOODS
                    } else {
                        crate::city::SERVICE_PCT
                    };
                    let price = unit * items;
                    let tax = price * self.city.budget.sales_tax_pct as i64 / 100;
                    let fee = (price - tax) * fee_pct / 100;
                    self.city.c_money[i] -= price;
                    self.city.b_cash[v] += price - tax - fee;
                    self.city.services_owed += fee;
                    self.city.treasury += tax;
                    self.city.budget.today[BUDGET_SALES_TAX] += tax;
                    self.stats.sales += price;
                    self.stats.taxes += tax;
                    self.stats.leisure_visits += 1;
                    self.city.b_visitors[v] += 1;
                    // Comer quita el hambre; ropa y cosas de casa divierten más. Sin
                    // productos, cada tienda da un poco de las dos cosas.
                    let (fun, food) = match self.city.goods.product.get(v) {
                        Some(&p) if self.uses_goods() && p == crate::needs::FOOD_PRODUCT => {
                            (50, 160)
                        }
                        Some(_) if self.uses_goods() => (160, 20),
                        _ => (120, 80),
                    };
                    self.city.c_fun[i] = self.city.c_fun[i].saturating_add(fun);
                    self.city.c_hunger[i] = self.city.c_hunger[i].saturating_sub(food);
                    self.city.c_state[i] = State::AtLeisure as u8;
                    self.schedule(c, t + rng.range(45, 150) * MINUTE, Action::EndLeisure);
                } else {
                    // Lleno o sin existencias: se vuelve a casa. El aforo es real.
                    if self.city.b_visitors[v] < self.city.b_leisure_cap[v] {
                        self.stats.out_of_stock += 1;
                    }
                    self.stats.leisure_full += 1;
                    self.city.budget.unmet_leisure[0] += 1;
                    self.go_home(c, t, v as u32);
                }
            }
            Action::ArriveClinic => {
                // El sitio ya lo tenía reservado desde que salió de casa.
                self.city.c_state[i] = State::AtLeisure as u8;
                self.stats.sick_treated += 1;
                // El médico le cura (o le pone en tratamiento).
                let h = self.city.health(i).saturating_add(100);
                self.city.set_health(i, h);
                self.schedule(c, t + rng.range(45, 120) * MINUTE, Action::EndClinic);
            }
            Action::EndClinic => {
                let v = self.city.c_loc[i];
                self.city.b_visitors[v as usize] -= 1;
                self.go_home(c, t, v);
            }
            Action::EndLeisure => {
                let v = self.city.c_loc[i];
                self.city.b_visitors[v as usize] -= 1;
                self.go_home(c, t, v);
            }
            Action::ExitCity => {
                if self.city.c_purpose[i] == Purpose::Emigrate as u8 {
                    // Se va del mundo con su dinero.
                    let city = &mut self.city;
                    city.external_net -= city.c_money[i];
                    city.c_money[i] = 0;
                    city.c_flags[i] = FLAG_FREE;
                    city.c_home[i] = NONE;
                    city.c_job[i] = NONE;
                    city.c_next_time[i] = u32::MAX;
                    city.free_slots.push(c);
                    self.stats.emigrants += 1;
                    return;
                }
                let record = self.city.export(i);
                self.stats.exits += 1;
                if record.purpose == Purpose::Migrate as u8 && self.city.c_flags[i] == FLAG_AWAY {
                    // Se muda: aquí no vuelve, su hueco queda libre.
                    let city = &mut self.city;
                    city.c_flags[i] = FLAG_FREE;
                    city.c_home[i] = NONE;
                    city.c_household[i] = NONE;
                    city.c_job[i] = NONE;
                    city.c_next_time[i] = u32::MAX;
                    city.free_slots.push(c);
                    self.stats.moved_away += 1;
                }
                if self.record_trips {
                    // La primera mitad del viaje se ve en la carretera que sale de aquí.
                    let gw = self.city.gateway;
                    self.trips_out.push(TripOut {
                        gid: record.gid,
                        depart: t,
                        arrive: t + INTERCITY_TRAVEL_S / 2,
                        path: Vec::new(),
                        from: gw,
                        to: gw,
                        highway: 1,
                        other_hex: record.dest_hex,
                        vehicle: 0,
                    });
                }
                self.outbox.push(Transfer {
                    to_hex: record.dest_hex,
                    arrive_at: t + INTERCITY_TRAVEL_S,
                    record,
                });
            }
            Action::EnterCity => {
                self.stats.entries += 1;
                let gw = self.city.gateway;
                match self.city.c_purpose[i] {
                    p if p == Purpose::Work as u8 => {
                        let job = self.city.c_job[i];
                        self.travel(c, t, gw, job, Action::ArriveWork);
                    }
                    p if p == Purpose::Migrate as u8 => self.settle(i, t),
                    p if p == Purpose::Leisure as u8 => {
                        // Busca un comercio de la ciudad que visita.
                        let v = self.find_shop(&mut rng, gw, None);
                        if v != NONE && self.city.c_money[i] >= self.city.b_price[v as usize] as i64
                        {
                            self.travel(c, t, gw, v, Action::ArriveLeisure);
                        } else {
                            self.stats.leisure_no_venue += 1;
                            self.go_home(c, t, gw);
                        }
                    }
                    _ => self.go_home(c, t, gw),
                }
            }
            Action::ArriveHome => self.arrive_home(c, t),
            Action::Sleep => {
                self.city.c_state[i] = State::Sleeping as u8;
                if self.city.growth
                    && self.city.c_home_hex[i] == self.city.hex
                    && self.life_night(c, t)
                {
                    return;
                }
                let mut wake = day_start(t) + self.city.c_wake_min[i] as u32 * MINUTE;
                while wake < t + 5 * HOUR {
                    wake += DAY;
                }
                self.schedule(c, wake, Action::WakeUp);
            }
            Action::FreeTime => {
                let home = self.city.c_home[i];
                self.leisure_or_home(c, t, home, &mut rng, 0.6);
            }
        }
    }
}
