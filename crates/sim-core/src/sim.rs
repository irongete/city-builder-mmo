//! Bucle de simulación por eventos y rutinas diarias de los ciudadanos.

use crate::city::{
    CitizenRecord, City, ADULT_AGE, INCOME_TAX_PCT, NONE, RETIRE_AGE, SALES_TAX_PCT,
};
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
}
pub const NUM_ACTIONS: usize = 11;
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
];

/// Motivo de un viaje a otra ciudad.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    Work = 0,
    Leisure = 1,
    Home = 2,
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
    pub tourist_trips: u64,
    pub sales: i64,
    pub taxes: i64,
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
    buf: Vec<u32>,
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
                }
                None => self.stats.duplicates_ignored += 1,
            }
        }
    }

    pub fn now(&self) -> GameTime {
        self.wheel.now()
    }

    /// Simula hasta `end` (exclusivo) tan rápido como pueda.
    pub fn run_until(&mut self, end: GameTime) {
        let t0 = Instant::now();
        let mut buf = std::mem::take(&mut self.buf);
        while self.wheel.now() < end {
            let t = self.wheel.pop_second(&mut buf);
            // Orden fijo dentro de cada segundo: el resultado no depende de cómo se
            // reconstruyó la cola (por ejemplo, tras mover la ciudad de worker).
            buf.sort_unstable();
            for &c in &buf {
                self.handle(c, t);
            }
            if self.congestion_refresh > 0 && t > 0 && t % self.congestion_refresh == 0 {
                self.city.roads.refresh_congestion(self.congestion_refresh);
            }
            if self.city.growth {
                if t % MINUTE == 0 && !self.city.pending_builds.is_empty() {
                    self.finish_builds(t);
                }
                if t > 0 && t % crate::build::GROWTH_TICK_S == 0 {
                    self.growth_tick(t);
                }
            }
        }
        self.buf = buf;
        self.stats.sim_wall += t0.elapsed();
    }

    #[inline]
    fn schedule(&mut self, c: u32, at: GameTime, action: Action) {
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
    fn leave_city(&mut self, c: u32, t: GameTime, from: u32, dest_hex: u32, purpose: Purpose) {
        let i = c as usize;
        self.city.c_purpose[i] = purpose as u8;
        self.city.c_dest_hex[i] = dest_hex;
        let gw = self.city.gateway;
        self.travel(c, t, from, gw, Action::ExitCity);
    }

    /// Vuelve a casa, esté en su ciudad o en otra.
    fn go_home(&mut self, c: u32, t: GameTime, from: u32) {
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

    /// Busca un comercio real con aforo libre cerca del edificio `near`: mira unos
    /// cuantos al azar y se queda con el más cercano.
    fn find_venue(&self, rng: &mut Rng, near: u32) -> u32 {
        let c = &self.city;
        if c.shops.is_empty() {
            return NONE;
        }
        let mut best = NONE;
        let mut best_d = f32::MAX;
        for _ in 0..16 {
            let b = c.shops[rng.below(c.shops.len() as u32) as usize];
            let i = b as usize;
            if c.b_visitors[i] < c.b_leisure_cap[i] && c.b_price[i] > 0 {
                let d = c.bdist(near, b);
                if d < best_d {
                    best = b;
                    best_d = d;
                }
            }
        }
        best
    }

    /// Decide si va a hacer algo de ocio desde `from` o vuelve a casa.
    fn leisure_or_home(&mut self, c: u32, t: GameTime, from: u32, rng: &mut Rng, p: f32) {
        let i = c as usize;
        let wants = self.city.c_age[i] >= ADULT_AGE
            && (self.city.c_fun[i] < 150 || self.city.c_hunger[i] > 150)
            && rng.chance(p);
        if wants {
            // Turismo: solo desde su propia ciudad, hacia una vecina.
            if self.city.c_home_hex[i] == self.city.hex
                && !self.neighbors.is_empty()
                && rng.chance(self.tourism_chance)
            {
                let dest = self.neighbors[rng.below(self.neighbors.len() as u32) as usize];
                self.stats.tourist_trips += 1;
                self.leave_city(c, t, from, dest, Purpose::Leisure);
                return;
            }
            let v = self.find_venue(rng, from);
            if v != NONE && self.city.c_money[i] >= self.city.b_price[v as usize] as i64 {
                self.travel(c, t, from, v, Action::ArriveLeisure);
                return;
            }
            self.stats.leisure_no_venue += 1;
        }
        self.go_home(c, t, from);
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
        self.stats.events += 1;
        self.stats.events_by_action[action as usize] += 1;
        self.update_needs(i, t);
        let mut rng = Rng::new(hash3(self.city.seed, self.city.c_gid[i], t as u64));
        let age = self.city.c_age[i];
        match action {
            Action::WakeUp => {
                self.city.c_state[i] = State::AtHome as u8;
                self.city.c_energy[i] = 255;
                self.city.c_hunger[i] = self.city.c_hunger[i].saturating_sub(120); // desayuno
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
                if self.city.c_job_hex[i] == self.city.hex {
                    self.travel(c, t, home, job, Action::ArriveWork);
                } else {
                    let jh = self.city.c_job_hex[i];
                    self.leave_city(c, t, home, jh, Purpose::Work);
                }
            }
            Action::ArriveWork => {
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
                    let tax = wage * INCOME_TAX_PCT / 100;
                    self.city.b_cash[j] -= wage;
                    self.city.c_money[i] += wage - tax;
                    self.city.treasury += tax;
                    self.stats.wages_paid += wage;
                    self.stats.taxes += tax;
                }
                self.city.c_hunger[i] = self.city.c_hunger[i].saturating_sub(100); // comida en el trabajo
                self.leisure_or_home(c, t, job, &mut rng, 0.5);
            }
            Action::ArriveLeisure => {
                let v = self.city.c_loc[i] as usize;
                if self.city.b_visitors[v] < self.city.b_leisure_cap[v] {
                    let price = self.city.b_price[v] as i64;
                    let tax = price * SALES_TAX_PCT / 100;
                    self.city.c_money[i] -= price;
                    self.city.b_cash[v] += price - tax;
                    self.city.treasury += tax;
                    self.stats.sales += price;
                    self.stats.taxes += tax;
                    self.stats.leisure_visits += 1;
                    self.city.b_visitors[v] += 1;
                    self.city.c_fun[i] = self.city.c_fun[i].saturating_add(120);
                    self.city.c_hunger[i] = self.city.c_hunger[i].saturating_sub(80);
                    self.city.c_state[i] = State::AtLeisure as u8;
                    self.schedule(c, t + rng.range(45, 150) * MINUTE, Action::EndLeisure);
                } else {
                    // Lleno: se vuelve a casa. El aforo es real.
                    self.stats.leisure_full += 1;
                    self.go_home(c, t, v as u32);
                }
            }
            Action::EndLeisure => {
                let v = self.city.c_loc[i];
                self.city.b_visitors[v as usize] -= 1;
                self.go_home(c, t, v);
            }
            Action::ExitCity => {
                let record = self.city.export(i);
                self.stats.exits += 1;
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
                    p if p == Purpose::Leisure as u8 => {
                        // Busca un comercio de la ciudad que visita.
                        let v = self.find_venue(&mut rng, gw);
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
