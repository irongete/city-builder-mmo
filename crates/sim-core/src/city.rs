//! Estado de una ciudad: edificios y ciudadanos en columnas (SoA).
//!
//! En el prototipo cada cruce de la rejilla tiene exactamente un edificio, así que el
//! id de edificio coincide con el id de nodo de la red de calles.

use crate::rng::{hash3, Rng};
use crate::roads::Roads;
use std::collections::HashSet;

pub const NONE: u32 = u32::MAX;

/// Bits de `c_flags`.
pub const FLAG_AWAY: u8 = 1; // residente fuera: aquí solo queda la ficha de ausente
pub const FLAG_VISITOR: u8 = 2; // ciudadano de otra ciudad que está aquí
pub const FLAG_FREE: u8 = 4; // hueco libre para visitantes

#[inline]
pub fn gid(hex: u32, slot: u32) -> u64 {
    ((hex as u64) << 32) | slot as u64
}
#[inline]
pub fn gid_hex(g: u64) -> u32 {
    (g >> 32) as u32
}
#[inline]
pub fn gid_slot(g: u64) -> u32 {
    g as u32
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BuildingKind {
    Residential = 0,
    /// Comercio: da empleo y ocio (tiendas, restaurantes).
    Shop = 1,
    /// Oficinas e industria: solo empleo.
    Office = 2,
    School = 3,
    /// Solar vacío: aún no se ha construido nada.
    Empty = 4,
}
pub const NUM_KINDS: usize = 5;

impl BuildingKind {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Residential,
            1 => Self::Shop,
            2 => Self::Office,
            3 => Self::School,
            _ => Self::Empty,
        }
    }
}

pub const ADULT_AGE: u8 = 18;
pub const RETIRE_AGE: u8 = 67;
pub const INCOME_TAX_PCT: i64 = 10;
pub const SALES_TAX_PCT: i64 = 8;

#[derive(Clone, Debug)]
pub struct CityParams {
    pub citizens: u32,
    pub seed: u64,
    /// Id del hexágono que ocupa la ciudad.
    pub hex: u32,
    /// Empezar como un pueblo (unas pocas casas, una calle) y crecer con lo que construya
    /// el jugador. `citizens` es entonces el tamaño máximo para el que se reserva terreno.
    pub small: bool,
}

/// Obras en curso: (hora de fin, edificio).
pub type PendingBuild = (u32, u32);

pub struct City {
    pub seed: u64,
    pub hex: u32,
    /// Cruce por el que se entra y se sale de la ciudad (conexión con otros hexágonos).
    pub gateway: u32,
    pub roads: Roads,

    // --- Edificios (uno por nodo) ---
    pub b_kind: Vec<u8>,
    /// Viviendas, puestos de trabajo o plazas escolares, según el tipo.
    pub b_capacity: Vec<u32>,
    /// Cuántas de esas plazas están ocupadas.
    pub b_used: Vec<u32>,
    /// Aforo de ocio (solo comercios) y visitantes presentes ahora.
    pub b_leisure_cap: Vec<u16>,
    pub b_visitors: Vec<u16>,
    /// Precio de una visita de ocio, en céntimos.
    pub b_price: Vec<u32>,
    /// Sueldo diario bruto por puesto, en céntimos.
    pub b_wage: Vec<u32>,
    pub b_cash: Vec<i64>,

    /// Tesorería de la ciudad, en céntimos.
    pub treasury: i64,

    // --- Ciudadanos ---
    pub c_home: Vec<u32>,
    pub c_household: Vec<u32>,
    /// Edificio de trabajo (adultos) o colegio (niños). `NONE` si no tiene.
    pub c_job: Vec<u32>,
    pub c_age: Vec<u8>,
    pub c_money: Vec<i64>,
    pub c_hunger: Vec<u8>,
    pub c_energy: Vec<u8>,
    pub c_fun: Vec<u8>,
    pub c_state: Vec<u8>,
    /// Edificio donde está, o destino si está de viaje.
    pub c_loc: Vec<u32>,
    pub c_next_action: Vec<u8>,
    pub c_next_time: Vec<u32>,
    pub c_last_update: Vec<u32>,
    /// Hora habitual de levantarse, en minutos desde medianoche.
    pub c_wake_min: Vec<u16>,
    /// Rasgos de personalidad empaquetados; el nombre se deriva del id y la semilla.
    pub c_traits: Vec<u32>,
    /// Id global estable: hexágono de residencia + hueco en su ciudad.
    pub c_gid: Vec<u64>,
    pub c_home_hex: Vec<u32>,
    pub c_job_hex: Vec<u32>,
    pub c_flags: Vec<u8>,
    /// Para qué viaja cuando cruza a otra ciudad (ver `Purpose`).
    pub c_purpose: Vec<u8>,
    pub c_dest_hex: Vec<u32>,
    /// Número de traspaso: se incrementa en cada salida y sirve para descartar duplicados.
    pub c_seq: Vec<u32>,

    /// Huecos libres para alojar visitantes.
    pub free_slots: Vec<u32>,
    /// Traspasos ya recibidos (gid, seq), para que recibir dos veces no duplique a nadie.
    pub seen: HashSet<(u64, u32)>,

    // --- Crecimiento ---
    /// La ciudad crece: inmigración, búsqueda de empleo y obras.
    pub growth: bool,
    pub pending_builds: Vec<PendingBuild>,
    /// Dinero que ha entrado de fuera del mundo menos el que ha salido (inmigrantes que
    /// traen ahorros, subvención inicial, capital de empresas nuevas, pagos de obras).
    /// `total_money() - external_net` es constante: el libro sigue cerrado.
    pub external_net: i64,
    pub next_household: u32,
}

/// Registro completo de un ciudadano mientras viaja entre ciudades.
#[derive(Clone, Debug, PartialEq)]
pub struct CitizenRecord {
    pub gid: u64,
    pub seq: u32,
    pub home_hex: u32,
    pub home: u32,
    pub household: u32,
    pub job_hex: u32,
    pub job: u32,
    pub age: u8,
    pub money: i64,
    pub hunger: u8,
    pub energy: u8,
    pub fun: u8,
    pub wake_min: u16,
    pub traits: u32,
    pub purpose: u8,
    pub dest_hex: u32,
    pub last_update: u32,
}

pub struct GenReport {
    pub buildings_by_kind: [u32; NUM_KINDS],
    pub housing_units: u64,
    pub occupied_units: u64,
    pub households: u32,
    pub adults_of_working_age: u32,
    pub employed: u32,
    pub children: u32,
    pub schooled: u32,
    pub retired: u32,
}

impl City {
    pub fn num_citizens(&self) -> usize {
        self.c_home.len()
    }

    pub fn num_buildings(&self) -> usize {
        self.b_kind.len()
    }

    /// Bytes por ciudadano en las columnas de estado.
    pub const CITIZEN_BYTES: usize =
        4 + 4 + 4 + 1 + 8 + 1 + 1 + 1 + 1 + 4 + 1 + 4 + 4 + 2 + 4 + 8 + 4 + 4 + 1 + 1 + 4 + 4;

    /// Ciudadanos físicamente presentes (residentes en casa o por aquí, y visitantes).
    pub fn present(&self) -> usize {
        self.c_flags
            .iter()
            .filter(|&&f| f & (FLAG_AWAY | FLAG_FREE) == 0)
            .count()
    }

    pub fn visitors(&self) -> usize {
        self.c_flags
            .iter()
            .filter(|&&f| f & FLAG_VISITOR != 0)
            .count()
    }

    pub fn away(&self) -> usize {
        self.c_flags.iter().filter(|&&f| f & FLAG_AWAY != 0).count()
    }

    #[inline]
    pub fn is_active(&self, i: usize) -> bool {
        self.c_flags[i] & (FLAG_AWAY | FLAG_FREE) == 0
    }

    /// Saca a un ciudadano de esta ciudad: devuelve su registro y deja ficha de ausente
    /// (residentes) o hueco libre (visitantes). Su dinero viaja con él.
    pub fn export(&mut self, i: usize) -> CitizenRecord {
        self.c_seq[i] += 1;
        let r = CitizenRecord {
            gid: self.c_gid[i],
            seq: self.c_seq[i],
            home_hex: self.c_home_hex[i],
            home: self.c_home[i],
            household: self.c_household[i],
            job_hex: self.c_job_hex[i],
            job: self.c_job[i],
            age: self.c_age[i],
            money: self.c_money[i],
            hunger: self.c_hunger[i],
            energy: self.c_energy[i],
            fun: self.c_fun[i],
            wake_min: self.c_wake_min[i],
            traits: self.c_traits[i],
            purpose: self.c_purpose[i],
            dest_hex: self.c_dest_hex[i],
            last_update: self.c_last_update[i],
        };
        self.c_money[i] = 0;
        if self.c_flags[i] & FLAG_VISITOR != 0 {
            self.c_flags[i] = FLAG_FREE;
            self.free_slots.push(i as u32);
        } else {
            self.c_flags[i] = FLAG_AWAY;
        }
        r
    }

    /// Recibe un ciudadano. Devuelve el hueco que ocupa, o `None` si es un duplicado.
    pub fn import(&mut self, r: &CitizenRecord) -> Option<usize> {
        if !self.seen.insert((r.gid, r.seq)) {
            return None;
        }
        let i = if gid_hex(r.gid) == self.hex {
            let i = gid_slot(r.gid) as usize;
            assert!(
                self.c_flags[i] & FLAG_AWAY != 0,
                "vuelve un residente que no estaba fuera"
            );
            self.c_flags[i] = 0;
            i
        } else {
            let i = match self.free_slots.pop() {
                Some(i) => i as usize,
                None => {
                    self.push_empty_slot();
                    self.c_gid.len() - 1
                }
            };
            self.c_flags[i] = FLAG_VISITOR;
            i
        };
        self.c_gid[i] = r.gid;
        self.c_seq[i] = r.seq;
        self.c_home_hex[i] = r.home_hex;
        self.c_home[i] = r.home;
        self.c_household[i] = r.household;
        self.c_job_hex[i] = r.job_hex;
        self.c_job[i] = r.job;
        self.c_age[i] = r.age;
        self.c_money[i] = r.money;
        self.c_hunger[i] = r.hunger;
        self.c_energy[i] = r.energy;
        self.c_fun[i] = r.fun;
        self.c_wake_min[i] = r.wake_min;
        self.c_traits[i] = r.traits;
        self.c_purpose[i] = r.purpose;
        self.c_dest_hex[i] = r.dest_hex;
        self.c_last_update[i] = r.last_update;
        self.c_loc[i] = self.gateway;
        Some(i)
    }

    pub(crate) fn push_empty_slot(&mut self) {
        self.c_home.push(NONE);
        self.c_household.push(NONE);
        self.c_job.push(NONE);
        self.c_age.push(0);
        self.c_money.push(0);
        self.c_hunger.push(0);
        self.c_energy.push(0);
        self.c_fun.push(0);
        self.c_state.push(0);
        self.c_loc.push(NONE);
        self.c_next_action.push(0);
        self.c_next_time.push(0);
        self.c_last_update.push(0);
        self.c_wake_min.push(0);
        self.c_traits.push(0);
        self.c_gid.push(0);
        self.c_home_hex.push(NONE);
        self.c_job_hex.push(NONE);
        self.c_flags.push(FLAG_FREE);
        self.c_purpose.push(0);
        self.c_dest_hex.push(NONE);
        self.c_seq.push(0);
    }
    pub const BUILDING_BYTES: usize = 1 + 4 + 4 + 2 + 2 + 4 + 4 + 8;

    /// Dinero total: ciudadanos + empresas + tesorería. Debe ser constante (libro cerrado).
    pub fn total_money(&self) -> i64 {
        self.c_money.iter().sum::<i64>() + self.b_cash.iter().sum::<i64>() + self.treasury
    }

    /// Nombre determinista, sin guardar nada en memoria.
    pub fn citizen_name(&self, c: u32) -> String {
        const FIRST: [&str; 16] = [
            "Lucía", "Hugo", "Martina", "Mateo", "Sofía", "Leo", "Julia", "Daniel", "Paula",
            "Pablo", "Valeria", "Álvaro", "Emma", "Manuel", "Carla", "Martín",
        ];
        const LAST: [&str; 16] = [
            "García",
            "Rodríguez",
            "González",
            "Fernández",
            "López",
            "Martínez",
            "Sánchez",
            "Pérez",
            "Gómez",
            "Martín",
            "Jiménez",
            "Ruiz",
            "Hernández",
            "Díaz",
            "Moreno",
            "Álvarez",
        ];
        let h = hash3(self.seed, c as u64, 1);
        // El apellido sale del hogar, así la familia comparte apellido.
        let hh = hash3(self.seed, self.c_household[c as usize] as u64, 2);
        format!("{} {}", FIRST[(h % 16) as usize], LAST[(hh % 16) as usize])
    }

    pub fn generate(p: &CityParams) -> (City, GenReport) {
        if p.small {
            return Self::generate_small(p);
        }
        let mut rng = Rng::new(hash3(p.seed, p.hex as u64, 0));
        // Cada cruce da para unas 40 personas de media; con 30 por cruce queda un 25 %
        // de viviendas libres para que la ciudad pueda crecer.
        let side = ((p.citizens as f64 / 30.0).sqrt().ceil() as u32).max(20);
        let roads = Roads::grid(side, side);
        let nb = (side * side) as usize;

        let mut b_kind = vec![0u8; nb];
        let mut b_capacity = vec![0u32; nb];
        let mut b_leisure_cap = vec![0u16; nb];
        let mut b_price = vec![0u32; nb];
        let mut b_wage = vec![0u32; nb];
        let mut weight = vec![0u32; nb];
        let mut report = GenReport {
            buildings_by_kind: [0; NUM_KINDS],
            housing_units: 0,
            occupied_units: 0,
            households: 0,
            adults_of_working_age: 0,
            employed: 0,
            children: 0,
            schooled: 0,
            retired: 0,
        };

        let c = (side as f32 - 1.0) / 2.0;
        for n in 0..nb as u32 {
            let (x, y) = roads.xy(n);
            let d = (((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt()) / c;
            let r = rng.below(100);
            let kind = if d < 0.2 {
                match r {
                    0..=19 => BuildingKind::Residential,
                    20..=54 => BuildingKind::Shop,
                    _ => BuildingKind::Office,
                }
            } else if d < 0.6 {
                match r {
                    0..=69 => BuildingKind::Residential,
                    70..=84 => BuildingKind::Shop,
                    85..=94 => BuildingKind::Office,
                    _ => BuildingKind::School,
                }
            } else {
                match r {
                    0..=79 => BuildingKind::Residential,
                    80..=87 => BuildingKind::Shop,
                    88..=94 => BuildingKind::Office,
                    _ => BuildingKind::School,
                }
            };
            let i = n as usize;
            b_kind[i] = kind as u8;
            report.buildings_by_kind[kind as usize] += 1;
            match kind {
                BuildingKind::Residential => {
                    b_capacity[i] = rng.range(5, 40);
                    report.housing_units += b_capacity[i] as u64;
                }
                BuildingKind::Shop => {
                    weight[i] = rng.range(5, 40);
                    b_leisure_cap[i] = rng.range(20, 200) as u16;
                    b_price[i] = rng.range(500, 3000);
                    b_wage[i] = rng.range(7000, 12000);
                }
                BuildingKind::Office => {
                    weight[i] = rng.range(20, 200);
                    b_wage[i] = rng.range(9000, 20000);
                }
                BuildingKind::School => {
                    weight[i] = rng.range(200, 1000);
                }
                BuildingKind::Empty => {}
            }
        }

        // --- Hogares: solo se crean ciudadanos donde hay vivienda real ---
        let mut res: Vec<u32> = (0..nb as u32)
            .filter(|&n| b_kind[n as usize] == BuildingKind::Residential as u8)
            .collect();
        for i in (1..res.len()).rev() {
            let j = rng.below(i as u32 + 1) as usize;
            res.swap(i, j);
        }
        let mut b_used = vec![0u32; nb];
        let mut c_home = Vec::with_capacity(p.citizens as usize);
        let mut c_household = Vec::with_capacity(p.citizens as usize);
        let mut c_age = Vec::with_capacity(p.citizens as usize);
        let mut household: u32 = 0;
        'outer: for &b in &res {
            for _unit in 0..b_capacity[b as usize] {
                if c_home.len() as u32 >= p.citizens {
                    break 'outer;
                }
                let size = match rng.below(100) {
                    0..=29 => 1,
                    30..=59 => 2,
                    60..=79 => 3,
                    80..=94 => 4,
                    _ => 5,
                };
                let adults = if size == 1 {
                    1
                } else if size == 2 && rng.chance(0.2) {
                    1
                } else {
                    2.min(size)
                };
                let elderly = rng.chance(0.2);
                for k in 0..size {
                    if c_home.len() as u32 >= p.citizens {
                        break;
                    }
                    let age = if k < adults {
                        if elderly {
                            rng.range(67, 90)
                        } else {
                            rng.range(18, 66)
                        }
                    } else {
                        rng.range(0, 17)
                    };
                    c_home.push(b);
                    c_household.push(household);
                    c_age.push(age as u8);
                }
                b_used[b as usize] += 1;
                report.occupied_units += 1;
                household += 1;
            }
        }
        report.households = household;
        let n_cit = c_home.len();

        // --- Puestos de trabajo y plazas escolares reales, a escala de la población ---
        let workers = c_age
            .iter()
            .filter(|&&a| (ADULT_AGE..RETIRE_AGE).contains(&a))
            .count() as u64;
        let pupils = c_age
            .iter()
            .filter(|&&a| (4..ADULT_AGE).contains(&a))
            .count() as u64;
        let job_w: u64 = (0..nb)
            .filter(|&i| b_kind[i] == 1 || b_kind[i] == 2)
            .map(|i| weight[i] as u64)
            .sum();
        let school_w: u64 = (0..nb)
            .filter(|&i| b_kind[i] == 3)
            .map(|i| weight[i] as u64)
            .sum();
        let job_target = workers * 95 / 100;
        let seat_target = pupils * 105 / 100;
        let mut b_cash = vec![0i64; nb];
        for i in 0..nb {
            match BuildingKind::from_u8(b_kind[i]) {
                BuildingKind::Shop | BuildingKind::Office => {
                    b_capacity[i] = ((weight[i] as u64 * job_target).div_ceil(job_w.max(1))) as u32;
                    // Caja inicial: 60 días de nóminas.
                    b_cash[i] = b_capacity[i] as i64 * b_wage[i] as i64 * 60;
                }
                BuildingKind::School => {
                    b_capacity[i] =
                        ((weight[i] as u64 * seat_target).div_ceil(school_w.max(1))) as u32;
                }
                BuildingKind::Residential | BuildingKind::Empty => {}
            }
        }

        let jobs: Vec<u32> = (0..nb as u32)
            .filter(|&i| matches!(b_kind[i as usize], 1 | 2))
            .collect();
        let schools: Vec<u32> = (0..nb as u32)
            .filter(|&i| b_kind[i as usize] == 3)
            .collect();
        let mut c_job = vec![NONE; n_cit];
        let manhattan = |a: u32, b: u32| {
            let (ax, ay) = (a % side, a / side);
            let (bx, by) = (b % side, b / side);
            ax.abs_diff(bx) + ay.abs_diff(by)
        };
        for ci in 0..n_cit {
            let age = c_age[ci];
            let pool = if (ADULT_AGE..RETIRE_AGE).contains(&age) {
                report.adults_of_working_age += 1;
                &jobs
            } else if (4..ADULT_AGE).contains(&age) {
                report.children += 1;
                &schools
            } else {
                if age >= RETIRE_AGE {
                    report.retired += 1;
                }
                continue;
            };
            if pool.is_empty() {
                continue;
            }
            // Busca entre varias ofertas con plaza libre y se queda con la más cercana.
            let mut best = NONE;
            let mut best_d = u32::MAX;
            for attempt in 0..64 {
                let b = pool[rng.below(pool.len() as u32) as usize];
                if b_used[b as usize] < b_capacity[b as usize] {
                    let d = manhattan(c_home[ci], b);
                    if d < best_d {
                        best = b;
                        best_d = d;
                    }
                }
                if best != NONE && attempt >= 8 {
                    break;
                }
            }
            if best != NONE {
                b_used[best as usize] += 1;
                c_job[ci] = best;
                if age >= ADULT_AGE {
                    report.employed += 1;
                } else {
                    report.schooled += 1;
                }
            }
        }

        let mut c_money = Vec::with_capacity(n_cit);
        let mut c_wake_min = Vec::with_capacity(n_cit);
        let mut c_traits = Vec::with_capacity(n_cit);
        for ci in 0..n_cit {
            c_money.push(if c_age[ci] >= ADULT_AGE {
                rng.range(50_000, 500_000) as i64
            } else {
                0
            });
            c_wake_min.push(rng.range(5 * 60 + 30, 9 * 60) as u16);
            c_traits.push(rng.next_u64() as u32);
        }

        let gateway = roads.node(0, side / 2);
        let city = City {
            seed: p.seed,
            hex: p.hex,
            gateway,
            roads,
            b_kind,
            b_capacity,
            b_used,
            b_visitors: vec![0; nb],
            b_leisure_cap,
            b_price,
            b_wage,
            b_cash,
            treasury: 0,
            c_home: c_home.clone(),
            c_household,
            c_job,
            c_age,
            c_money,
            c_hunger: vec![60; n_cit],
            c_energy: vec![255; n_cit],
            c_fun: vec![128; n_cit],
            c_state: vec![0; n_cit],
            c_loc: c_home,
            c_next_action: vec![0; n_cit],
            c_next_time: vec![0; n_cit],
            c_last_update: vec![0; n_cit],
            c_wake_min,
            c_traits,
            c_gid: (0..n_cit as u32).map(|i| gid(p.hex, i)).collect(),
            c_home_hex: vec![p.hex; n_cit],
            c_job_hex: vec![p.hex; n_cit],
            c_flags: vec![0; n_cit],
            c_purpose: vec![0; n_cit],
            c_dest_hex: vec![NONE; n_cit],
            c_seq: vec![0; n_cit],
            free_slots: Vec::new(),
            seen: HashSet::new(),
            growth: false,
            pending_builds: Vec::new(),
            external_net: 0,
            next_household: household,
        };
        (city, report)
    }

    /// Dinero del libro cerrado: lo que hay menos lo que entró de fuera del mundo.
    pub fn ledger_money(&self) -> i64 {
        self.total_money() - self.external_net
    }

    /// Ciudad vacía: toda la rejilla es terreno edificable, sin calles ni habitantes.
    fn empty(seed: u64, hex: u32, side: u32) -> City {
        let roads = Roads::grid_partial(side, side, &vec![0; ((side - 1) * side * 2) as usize]);
        let nb = (side * side) as usize;
        City {
            seed,
            hex,
            gateway: roads.node(0, side / 2),
            roads,
            b_kind: vec![BuildingKind::Empty as u8; nb],
            b_capacity: vec![0; nb],
            b_used: vec![0; nb],
            b_leisure_cap: vec![0; nb],
            b_visitors: vec![0; nb],
            b_price: vec![0; nb],
            b_wage: vec![0; nb],
            b_cash: vec![0; nb],
            treasury: 0,
            c_home: Vec::new(),
            c_household: Vec::new(),
            c_job: Vec::new(),
            c_age: Vec::new(),
            c_money: Vec::new(),
            c_hunger: Vec::new(),
            c_energy: Vec::new(),
            c_fun: Vec::new(),
            c_state: Vec::new(),
            c_loc: Vec::new(),
            c_next_action: Vec::new(),
            c_next_time: Vec::new(),
            c_last_update: Vec::new(),
            c_wake_min: Vec::new(),
            c_traits: Vec::new(),
            c_gid: Vec::new(),
            c_home_hex: Vec::new(),
            c_job_hex: Vec::new(),
            c_flags: Vec::new(),
            c_purpose: Vec::new(),
            c_dest_hex: Vec::new(),
            c_seq: Vec::new(),
            free_slots: Vec::new(),
            seen: HashSet::new(),
            growth: true,
            pending_builds: Vec::new(),
            external_net: 0,
            next_household: 0,
        }
    }

    /// Termina un edificio: fija viviendas, puestos o plazas. El capital inicial de un
    /// negocio llega de inversores de fuera del mundo.
    pub fn finish_building(&mut self, n: u32) {
        let i = n as usize;
        let mut rng = Rng::new(hash3(self.seed, (self.hex as u64) << 32 | n as u64, 7));
        match BuildingKind::from_u8(self.b_kind[i]) {
            BuildingKind::Residential => self.b_capacity[i] = rng.range(4, 12),
            BuildingKind::Shop => {
                self.b_capacity[i] = rng.range(3, 10);
                self.b_leisure_cap[i] = rng.range(20, 80) as u16;
                self.b_price[i] = rng.range(500, 3000);
                self.b_wage[i] = rng.range(7000, 12000);
            }
            BuildingKind::Office => {
                self.b_capacity[i] = rng.range(8, 30);
                self.b_wage[i] = rng.range(9000, 20000);
            }
            BuildingKind::School => self.b_capacity[i] = rng.range(150, 300),
            BuildingKind::Empty => {}
        }
        if matches!(
            BuildingKind::from_u8(self.b_kind[i]),
            BuildingKind::Shop | BuildingKind::Office
        ) {
            let capital = self.b_capacity[i] as i64 * self.b_wage[i] as i64 * 60;
            self.b_cash[i] += capital;
            self.external_net += capital;
        }
    }

    pub fn is_under_construction(&self, n: u32) -> bool {
        self.pending_builds.iter().any(|&(_, b)| b == n)
    }

    /// El puesto (o plaza escolar) libre más cercano a `near`, en esta ciudad.
    pub fn find_free_seat(&self, near: u32, school: bool) -> u32 {
        let w = self.roads.w;
        let (nx, ny) = (near % w, near / w);
        let mut best = NONE;
        let mut best_d = u32::MAX;
        for b in 0..self.num_buildings() {
            let ok = match BuildingKind::from_u8(self.b_kind[b]) {
                BuildingKind::Shop | BuildingKind::Office => !school,
                BuildingKind::School => school,
                _ => false,
            };
            if ok && self.b_used[b] < self.b_capacity[b] {
                let (x, y) = (b as u32 % w, b as u32 / w);
                let d = x.abs_diff(nx) + y.abs_diff(ny);
                if d < best_d {
                    best = b as u32;
                    best_d = d;
                }
            }
        }
        best
    }

    /// Da trabajo (adultos) o colegio (niños) a un residente que no tiene. Devuelve si lo
    /// ha conseguido. Solo hay puestos reales: si no queda ninguno libre, sigue sin.
    pub fn assign_seat(&mut self, i: usize) -> bool {
        let age = self.c_age[i];
        let school = if (ADULT_AGE..RETIRE_AGE).contains(&age) {
            false
        } else if (4..ADULT_AGE).contains(&age) {
            true
        } else {
            return false;
        };
        let b = self.find_free_seat(self.c_home[i], school);
        if b == NONE {
            return false;
        }
        self.b_used[b as usize] += 1;
        self.c_job[i] = b;
        self.c_job_hex[i] = self.hex;
        true
    }

    /// Vivienda libre más cercana al punto de entrada, si hay alguna.
    pub fn find_free_home(&self) -> u32 {
        let w = self.roads.w;
        let (gx, gy) = (self.gateway % w, self.gateway / w);
        let mut best = NONE;
        let mut best_d = u32::MAX;
        for b in 0..self.num_buildings() {
            if self.b_kind[b] == BuildingKind::Residential as u8
                && self.b_used[b] < self.b_capacity[b]
            {
                let d = (b as u32 % w).abs_diff(gx) + (b as u32 / w).abs_diff(gy);
                if d < best_d {
                    best = b as u32;
                    best_d = d;
                }
            }
        }
        best
    }

    /// Crea un hogar de inmigrantes en la vivienda `home`. Llegan con sus ahorros (dinero
    /// de fuera del mundo) y buscan trabajo y colegio reales. Devuelve los nuevos huecos.
    /// Con `need_job`, no viene nadie si no hay al menos un puesto libre para un adulto.
    pub fn add_household(&mut self, home: u32, rng: &mut Rng, need_job: bool) -> Vec<usize> {
        let size = match rng.below(100) {
            0..=29 => 1,
            30..=59 => 2,
            60..=79 => 3,
            80..=94 => 4,
            _ => 5,
        };
        let adults = if size == 1 || (size == 2 && rng.chance(0.2)) {
            1
        } else {
            2
        };
        let elderly = rng.chance(0.15);
        if need_job && !elderly && self.find_free_seat(home, false) == NONE {
            return Vec::new();
        }
        let household = self.next_household;
        self.next_household += 1;
        self.b_used[home as usize] += 1;
        let mut out = Vec::with_capacity(size);
        for k in 0..size {
            self.push_empty_slot();
            let i = self.c_gid.len() - 1;
            let age = if k < adults {
                if elderly {
                    rng.range(67, 85)
                } else {
                    rng.range(20, 60)
                }
            } else {
                rng.range(0, 17)
            } as u8;
            self.c_gid[i] = gid(self.hex, i as u32);
            self.c_flags[i] = 0;
            self.c_home[i] = home;
            self.c_home_hex[i] = self.hex;
            self.c_household[i] = household;
            self.c_age[i] = age;
            self.c_hunger[i] = 60;
            self.c_energy[i] = 255;
            self.c_fun[i] = 128;
            self.c_loc[i] = home;
            self.c_wake_min[i] = rng.range(5 * 60 + 30, 9 * 60) as u16;
            self.c_traits[i] = rng.next_u64() as u32;
            if age >= ADULT_AGE {
                let savings = rng.range(50_000, 500_000) as i64;
                self.c_money[i] = savings;
                self.external_net += savings;
            }
            self.assign_seat(i);
            out.push(i);
        }
        out
    }

    /// Cada pocos minutos: los residentes presentes sin trabajo o sin colegio buscan uno.
    pub fn match_seats(&mut self) -> u32 {
        let mut n = 0;
        for i in 0..self.num_citizens() {
            if self.c_flags[i] == 0
                && self.c_job[i] == NONE
                && self.c_age[i] >= 4
                && self.c_age[i] < RETIRE_AGE
            {
                n += self.assign_seat(i) as u32;
            }
        }
        n
    }

    /// Un pueblo: una calle desde el punto de entrada, unas casas, un comercio y una
    /// oficina, y unos pocos vecinos. El resto del hexágono es terreno por construir.
    fn generate_small(p: &CityParams) -> (City, GenReport) {
        let mut rng = Rng::new(hash3(p.seed, p.hex as u64, 0));
        let side = ((p.citizens as f64 / 30.0).sqrt().ceil() as u32).max(24);
        let mut c = City::empty(p.seed, p.hex, side);
        let y0 = side / 2;
        // Calle principal desde el punto de entrada y una transversal.
        let mut edges = Vec::new();
        for x in 0..10 {
            edges.push(
                c.roads
                    .edge_between(c.roads.node(x, y0), c.roads.node(x + 1, y0))
                    .unwrap(),
            );
        }
        for y in y0 - 2..y0 + 2 {
            edges.push(
                c.roads
                    .edge_between(c.roads.node(5, y), c.roads.node(5, y + 1))
                    .unwrap(),
            );
        }
        c.roads.build_edges(&edges);
        // En la rejilla cada edificio ocupa un cruce: estos están sobre la calle principal.
        let start: [(u32, BuildingKind); 6] = [
            (2, BuildingKind::Residential),
            (3, BuildingKind::Residential),
            (4, BuildingKind::Residential),
            (6, BuildingKind::Shop),
            (7, BuildingKind::Office),
            (8, BuildingKind::Residential),
        ];
        let mut report = GenReport {
            buildings_by_kind: [0; NUM_KINDS],
            housing_units: 0,
            occupied_units: 0,
            households: 0,
            adults_of_working_age: 0,
            employed: 0,
            children: 0,
            schooled: 0,
            retired: 0,
        };
        for &(x, kind) in &start {
            let n = c.roads.node(x, y0);
            c.b_kind[n as usize] = kind as u8;
            c.finish_building(n);
            report.buildings_by_kind[kind as usize] += 1;
        }
        // Subvención inicial del gobierno: viene de fuera del mundo.
        const GRANT: i64 = 500_000 * 100;
        c.treasury += GRANT;
        c.external_net += GRANT;
        // Los primeros vecinos: inmigrantes llegados de fuera del mapa.
        for _ in 0..3 {
            let home = c.find_free_home();
            if home == NONE {
                break;
            }
            c.add_household(home, &mut rng, true);
        }
        report.households = c.next_household;
        for i in 0..c.num_citizens() {
            let a = c.c_age[i];
            if (ADULT_AGE..RETIRE_AGE).contains(&a) {
                report.adults_of_working_age += 1;
                report.employed += (c.c_job[i] != NONE) as u32;
            } else if a >= RETIRE_AGE {
                report.retired += 1;
            } else if a >= 4 {
                report.children += 1;
                report.schooled += (c.c_job[i] != NONE) as u32;
            }
        }
        report.housing_units = (0..c.num_buildings())
            .filter(|&b| c.b_kind[b] == 0)
            .map(|b| c.b_capacity[b] as u64)
            .sum();
        report.occupied_units = c.next_household as u64;
        (c, report)
    }
}
