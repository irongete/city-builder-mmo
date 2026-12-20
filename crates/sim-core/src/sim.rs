//! Bucle de simulación por eventos y rutinas diarias de los ciudadanos.

use crate::city::{BuildingKind, City, ADULT_AGE, INCOME_TAX_PCT, NONE, RETIRE_AGE, SALES_TAX_PCT};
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
}
pub const NUM_ACTIONS: usize = 9;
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
];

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
            _ => Self::FreeTime,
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
        Sim {
            city,
            wheel,
            stats: SimStats::default(),
            congestion_refresh,
            buf: Vec::new(),
        }
    }

    /// Reconstruye la simulación a partir del estado guardado (sin repetir nada).
    pub fn resume(city: City, now: GameTime, congestion_refresh: u32) -> Self {
        let mut wheel = EventWheel::new(now);
        for c in 0..city.num_citizens() {
            wheel.schedule(city.c_next_time[c], c as u32);
        }
        Sim {
            city,
            wheel,
            stats: SimStats::default(),
            congestion_refresh,
            buf: Vec::new(),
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
            for &c in &buf {
                self.handle(c, t);
            }
            if self.congestion_refresh > 0 && t > 0 && t % self.congestion_refresh == 0 {
                self.city.roads.refresh_congestion(self.congestion_refresh);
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

    fn travel(&mut self, c: u32, t: GameTime, from: u32, to: u32, arrive: Action) {
        let secs = self.city.roads.route(from, to);
        self.stats.trips += 1;
        self.stats.trip_seconds_total += secs as u64;
        let i = c as usize;
        self.city.c_state[i] = State::Traveling as u8;
        self.city.c_loc[i] = to;
        self.schedule(c, t + secs, arrive);
    }

    /// Busca un comercio real con aforo libre cerca de `near`.
    fn find_venue(&self, rng: &mut Rng, near: u32) -> u32 {
        let roads = &self.city.roads;
        let (x, y) = roads.xy(near);
        for _ in 0..16 {
            let nx = (x as i64 + rng.range(0, 30) as i64 - 15).clamp(0, roads.w as i64 - 1) as u32;
            let ny = (y as i64 + rng.range(0, 30) as i64 - 15).clamp(0, roads.h as i64 - 1) as u32;
            let b = roads.node(nx, ny) as usize;
            if self.city.b_kind[b] == BuildingKind::Shop as u8
                && self.city.b_visitors[b] < self.city.b_leisure_cap[b]
                && self.city.b_price[b] > 0
            {
                return b as u32;
            }
        }
        NONE
    }

    /// Decide si va a hacer algo de ocio desde `from` o vuelve a casa.
    fn leisure_or_home(&mut self, c: u32, t: GameTime, from: u32, rng: &mut Rng, p: f32) {
        let i = c as usize;
        let wants = self.city.c_age[i] >= ADULT_AGE
            && (self.city.c_fun[i] < 150 || self.city.c_hunger[i] > 150)
            && rng.chance(p);
        if wants {
            let v = self.find_venue(rng, from);
            if v != NONE && self.city.c_money[i] >= self.city.b_price[v as usize] as i64 {
                self.travel(c, t, from, v, Action::ArriveLeisure);
                return;
            }
            self.stats.leisure_no_venue += 1;
        }
        let home = self.city.c_home[i];
        if from == home {
            self.arrive_home(c, t);
        } else {
            self.travel(c, t, from, home, Action::ArriveHome);
        }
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
        let mut rng = Rng::new(hash3(self.city.seed, c as u64, t as u64));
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
                self.travel(c, t, home, job, Action::ArriveWork);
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
                    let home = self.city.c_home[i];
                    self.travel(c, t, v as u32, home, Action::ArriveHome);
                }
            }
            Action::EndLeisure => {
                let v = self.city.c_loc[i];
                self.city.b_visitors[v as usize] -= 1;
                let home = self.city.c_home[i];
                self.travel(c, t, v, home, Action::ArriveHome);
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
