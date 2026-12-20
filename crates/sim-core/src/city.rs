//! Estado de una ciudad: edificios y ciudadanos en columnas (SoA).
//!
//! En el prototipo cada cruce de la rejilla tiene exactamente un edificio, así que el
//! id de edificio coincide con el id de nodo de la red de calles.

use crate::rng::{hash3, Rng};
use crate::roads::{bezier, curve_len, RoadBuilt, Roads, P};
use protocol::terrain::{Landscape, Profile, Terrain, MAX_BRIDGE_M};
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
    /// Solar vacío junto a una calle: aún no se ha construido nada.
    Empty = 4,
    /// Punto de entrada y salida de la ciudad (conexión con otros hexágonos).
    Gateway = 5,
    /// Solar que ha quedado anulado (por ejemplo, una calle nueva pasa por encima).
    Void = 6,
    /// Parque: ocio gratis que paga la ciudad.
    Park = 7,
    /// Parque de bomberos: puestos pagados por la ciudad; apaga los incendios cercanos.
    FireStation = 8,
    /// Centro de salud: médicos pagados por la ciudad; atiende a los vecinos que enferman.
    Clinic = 9,
    /// Comisaría: policías pagados por la ciudad; paran los robos cercanos.
    PoliceStation = 10,
    /// Fábrica: produce un tipo de producto con su plantilla y lo vende a las tiendas.
    Factory = 11,
}
pub const NUM_KINDS: usize = 12;

impl BuildingKind {
    /// ¿Da puestos de trabajo a adultos?
    pub fn is_workplace(self) -> bool {
        matches!(
            self,
            Self::Shop
                | Self::Office
                | Self::FireStation
                | Self::Clinic
                | Self::PoliceStation
                | Self::Factory
        )
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Residential,
            1 => Self::Shop,
            2 => Self::Office,
            3 => Self::School,
            4 => Self::Empty,
            5 => Self::Gateway,
            7 => Self::Park,
            8 => Self::FireStation,
            9 => Self::Clinic,
            10 => Self::PoliceStation,
            11 => Self::Factory,
            _ => Self::Void,
        }
    }
}

pub const ADULT_AGE: u8 = 18;
pub const RETIRE_AGE: u8 = 67;
pub const INCOME_TAX_PCT: u8 = 10;
pub const SALES_TAX_PCT: u8 = 8;
/// Impuesto sobre el beneficio diario de las empresas (tiendas, oficinas, fábricas).
pub const BUSINESS_TAX_PCT: u8 = 10;
/// Tipo máximo que puede fijar el alcalde.
pub const MAX_TAX_PCT: u8 = 30;

/// Partidas del presupuesto municipal (céntimos; gastos en negativo).
pub const BUDGET_INCOME_TAX: usize = 0;
pub const BUDGET_SALES_TAX: usize = 1;
pub const BUDGET_ROADS: usize = 2;
pub const BUDGET_SCHOOLS: usize = 3;
pub const BUDGET_PARKS: usize = 4;
pub const BUDGET_FIRE: usize = 5;
pub const BUDGET_POLICE: usize = 6;
pub const BUDGET_HEALTH: usize = 7;
pub const BUDGET_BUSINESS_TAX: usize = 8;
pub const BUDGET_LINES: usize = 9;

/// Hasta dónde llegan a tiempo los bomberos (m).
pub const FIRE_COVER_M: f32 = 1500.0;
/// Probabilidad de que un edificio empiece a arder en un día.
pub const FIRE_CHANCE_PER_DAY: f32 = 1.0 / 300.0;
/// Coste fijo diario de un parque de bomberos además de los sueldos (céntimos).
pub const FIRE_STATION_UPKEEP_DAY: i64 = 10_000;

/// Hasta dónde llega una patrulla a tiempo de parar un robo (m).
pub const POLICE_COVER_M: f32 = 1500.0;
/// Probabilidad de que un adulto en paro robe en una tienda en un día.
pub const CRIME_CHANCE_PER_DAY: f32 = 1.0 / 20.0;
pub const POLICE_STATION_UPKEEP_DAY: i64 = 8_000;
/// Hasta dónde va un vecino enfermo a su centro de salud (m).
pub const CLINIC_COVER_M: f32 = 2000.0;
pub const CLINIC_UPKEEP_DAY: i64 = 15_000;

/// Probabilidad de levantarse enfermo un día según la edad.
/// Probabilidad de levantarse enfermo según la salud (0-255): con buena salud casi
/// nunca (1 de cada 150 días), con mala salud casi la mitad de los días.
pub fn sick_chance(health: u8) -> f32 {
    let bad = (220.0 - health as f32).max(0.0) / 220.0;
    0.004 + 0.45 * bad * bad
}

/// Salud con la que llega alguien nuevo (inmigrante o recién nacido).
pub fn initial_health(rng: &mut Rng) -> u8 {
    rng.range(190, 250) as u8
}

/// Los rasgos (`c_traits`) guardan la personalidad en los 24 bits bajos y la salud
/// (0-255) en el byte alto: así viaja con el ciudadano y se guarda sin columnas nuevas.
#[inline]
pub fn with_health(traits: u32, health: u8) -> u32 {
    traits & 0x00FF_FFFF | (health as u32) << 24
}

/// Distancia que la gente está dispuesta a andar hasta un parque (m).
pub const PARK_WALK_M: f32 = 600.0;
/// Coste diario de un parque (jardinería y limpieza, céntimos).
pub const PARK_UPKEEP_DAY: i64 = 5_000;

/// Parte de cada venta (ya sin impuesto) que la tienda paga a las oficinas por sus
/// servicios: gestoría, publicidad, informática... Así las oficinas cobran de clientes reales.
pub const SERVICE_PCT: i64 = 40;

/// Sueldo mínimo y máximo que fijan las empresas al ajustar (céntimos al día).
pub const MIN_WAGE: u32 = 3_000;
pub const MAX_WAGE: u32 = 40_000;

/// Un edificio cabe en el solar de centro `c`: ni agua ni más de 3 m de desnivel.
fn lot_ground_ok(t: &Terrain, c: P) -> bool {
    let mut lo = f32::MAX;
    let mut hi = f32::MIN;
    for (dx, dy) in [
        (-9.0, -9.0),
        (9.0, -9.0),
        (-9.0, 9.0),
        (9.0, 9.0),
        (0.0, 0.0),
    ] {
        let h = t.height(c.x + dx, c.y + dy);
        if h < protocol::terrain::WATER_LEVEL + 0.5 {
            return false;
        }
        lo = lo.min(h);
        hi = hi.max(h);
    }
    hi - lo <= 3.0
}

/// Mantenimiento diario de calles: 1 % de lo que costaron (céntimos por metro y día).
pub const ROAD_UPKEEP_PER_M_DAY: i64 = 10;
/// Coste diario de un colegio: fijo más una parte por alumno (céntimos).
pub const SCHOOL_UPKEEP_DAY: i64 = 10_000;
pub const SCHOOL_UPKEEP_PER_STUDENT_DAY: i64 = 500;

/// Cuentas de la ciudad: impuestos que fija el jugador y lo cobrado y gastado hoy y ayer.
#[derive(Clone, Debug, PartialEq)]
pub struct Budget {
    pub income_tax_pct: u8,
    pub sales_tax_pct: u8,
    pub business_tax_pct: u8,
    pub today: [i64; BUDGET_LINES],
    pub yesterday: [i64; BUDGET_LINES],
    /// Ratos de ocio que no se pudieron hacer (tienda llena, ninguna tienda o sin dinero).
    pub unmet_leisure: [u32; 2],
}

impl Default for Budget {
    fn default() -> Self {
        Budget {
            income_tax_pct: INCOME_TAX_PCT,
            sales_tax_pct: SALES_TAX_PCT,
            business_tax_pct: BUSINESS_TAX_PCT,
            today: [0; BUDGET_LINES],
            yesterday: [0; BUDGET_LINES],
            unmet_leisure: [0; 2],
        }
    }
}

impl Budget {
    pub fn roll_day(&mut self) {
        self.yesterday = self.today;
        self.today = [0; BUDGET_LINES];
        self.unmet_leisure = [0, self.unmet_leisure[0]];
    }
    pub fn to_vec(&self) -> Vec<i64> {
        // El impuesto a empresas va en el segundo byte del primer valor (+1, para que un
        // snapshot antiguo, con 0, use el de por defecto).
        let first = self.income_tax_pct as i64 | (self.business_tax_pct as i64 + 1) << 8;
        let mut v = vec![first, self.sales_tax_pct as i64];
        v.extend_from_slice(&self.today);
        v.extend_from_slice(&self.yesterday);
        v.extend(self.unmet_leisure.iter().map(|&x| x as i64));
        v
    }
    pub fn from_vec(v: &[i64]) -> Self {
        let mut b = Budget {
            income_tax_pct: v[0] as u8,
            sales_tax_pct: v[1] as u8,
            ..Budget::default()
        };
        let business = (v[0] >> 8) & 0xFF;
        if business > 0 {
            b.business_tax_pct = (business - 1) as u8;
        }
        // `v` lleva detrás lo que deben las tiendas (ver snapshot): las partidas que haya
        // (los snapshots antiguos tienen menos) se leen y el resto queda a cero.
        let n = (v.len() - 5) / 2;
        let k = n.min(BUDGET_LINES);
        b.today[..k].copy_from_slice(&v[2..2 + k]);
        b.yesterday[..k].copy_from_slice(&v[2 + n..2 + n + k]);
        b.unmet_leisure = [v[2 + 2 * n] as u32, v[3 + 2 * n] as u32];
        b
    }
}

#[derive(Clone, Debug)]
pub struct CityParams {
    pub citizens: u32,
    pub seed: u64,
    /// Id del hexágono que ocupa la ciudad.
    pub hex: u32,
    /// Empezar como un pueblo (unas pocas casas, una calle) y crecer con lo que construya
    /// el jugador. `citizens` es entonces el tamaño máximo para el que se reserva terreno.
    pub small: bool,
    /// Paisaje del hexágono del planeta (costa, río, colinas).
    pub landscape: Landscape,
}

/// Obras en curso: (hora de fin, edificio).
pub type PendingBuild = (u32, u32);

pub struct City {
    pub seed: u64,
    pub hex: u32,
    /// Edificio especial por el que se entra y se sale de la ciudad.
    pub gateway: u32,
    /// Lado del terreno de la ciudad, en metros.
    pub size: f32,
    pub roads: Roads,

    // --- Edificios y solares ---
    pub b_kind: Vec<u8>,
    /// Cruce por el que se llega al edificio (las rutas van de cruce a cruce).
    pub b_node: Vec<u32>,
    /// Centro del solar, en metros.
    pub b_pos: Vec<P>,
    /// Orientación (radianes): hacia dónde mira la fachada.
    pub b_rot: Vec<f32>,
    /// Tramo de calle al que da el solar (`NONE` en las ciudades en rejilla) y punto de
    /// la calle frente a la fachada.
    pub b_edge: Vec<u32>,
    pub b_front: Vec<P>,
    /// Posición de la puerta a lo largo de la curva de `b_edge` (0..1).
    pub b_t: Vec<f32>,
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
    /// Caja al empezar el día: las empresas comparan para saber si ganan o pierden.
    pub b_cash_prev: Vec<i64>,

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
    /// Paisaje del terreno (sale del hexágono del planeta; se guarda en el snapshot para
    /// que el terreno de una ciudad no cambie nunca).
    pub landscape: Landscape,
    pub pending_builds: Vec<PendingBuild>,
    /// Dinero que ha entrado de fuera del mundo menos el que ha salido (inmigrantes que
    /// traen ahorros, subvención inicial, capital de empresas nuevas, pagos de obras).
    /// `total_money() - external_net` es constante: el libro sigue cerrado.
    pub external_net: i64,
    pub next_household: u32,
    /// Edificios en demolición: no admiten a nadie nuevo y se derriban cuando se vacían.
    pub closing: Vec<u32>,
    /// Incendios en curso: (edificio, hora a la que se apaga o se derrumba, apagado a tiempo).
    pub fires: Vec<(u32, u32, bool)>,
    /// Puestos libres en las ciudades vecinas, según el último mercado de trabajo.
    pub jobs_nearby: u32,
    pub budget: Budget,
    /// Lo que las tiendas deben a las oficinas por sus servicios (céntimos), pendiente de
    /// repartir cada hora entre las oficinas de la ciudad o de una vecina.
    pub services_owed: i64,
    /// Comercios (derivado de `b_kind`, no se guarda).
    pub shops: Vec<u32>,
    /// Parques abiertos (derivado, no se guarda).
    pub parks: Vec<u32>,
    /// Parques de bomberos construidos (derivado, no se guarda).
    pub fire_stations: Vec<u32>,
    /// Centros de salud y comisarías construidos (derivado, no se guarda).
    pub clinics: Vec<u32>,
    pub police_stations: Vec<u32>,
    /// Comercio con productos: existencias, fábricas y camiones (ver `goods`).
    pub goods: crate::goods::Goods,
    /// Hora de juego a la que se abandonó la ciudad (`NONE` si no): ver `abandon`.
    pub abandoned_at: u32,
    /// Ciudad vecina con más viviendas libres y cuántas (según el último mercado): adonde
    /// se mudan las familias que se van.
    pub homes_nearby: (u32, u32),
    /// Viviendas libres en cada ciudad vecina (según el último mercado).
    pub homes_in: Vec<(u32, u32)>,
    /// Familias que llegan mudándose de otra ciudad: (hexágono de origen, hogar allí,
    /// vivienda aquí, hogar aquí, hora). Los que llegan después van a la misma casa.
    pub arrivals: Vec<[u32; 5]>,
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
        // La casa de un residente la decide su ciudad (puede haberse mudado mientras
        // estaba fuera); la de un visitante viene en su registro.
        if gid_hex(r.gid) != self.hex {
            self.c_home[i] = r.home;
            self.c_household[i] = r.household;
        }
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
        self.c_money.iter().sum::<i64>()
            + self.b_cash.iter().sum::<i64>()
            + self.treasury
            + self.services_owed
    }

    /// Salud del ciudadano `i` (0-255; ver `with_health`).
    #[inline]
    pub fn health(&self, i: usize) -> u8 {
        (self.c_traits[i] >> 24) as u8
    }

    #[inline]
    pub fn set_health(&mut self, i: usize, h: u8) {
        self.c_traits[i] = with_health(self.c_traits[i], h);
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
        // El nombre sale del id global (igual en cualquier ciudad) y va con el sexo
        // (`life::is_female`): los nombres pares son de mujer.
        let h = hash3(0x5E_C5, self.c_gid[c as usize], 1);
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
            let (x, y) = (n % side, n / side);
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
                _ => {}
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
                _ => {}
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
            let tr = rng.next_u64() as u32;
            c_traits.push(with_health(tr, initial_health(&mut rng)));
        }

        // Un edificio por cruce, y el punto de entrada como edificio aparte.
        let gw_node = roads.node(0, side / 2);
        let mut b_node: Vec<u32> = (0..nb as u32).collect();
        let mut b_pos: Vec<P> = roads.node_pos.clone();
        b_kind.push(BuildingKind::Gateway as u8);
        b_node.push(gw_node);
        b_pos.push(roads.pos(gw_node));
        for v in [&mut b_capacity, &mut b_used, &mut b_price, &mut b_wage] {
            v.push(0);
        }
        b_leisure_cap.push(0);
        b_cash.push(0);
        let gateway = nb as u32;
        let nb = nb + 1;
        let mut city = City {
            seed: p.seed,
            hex: p.hex,
            gateway,
            size: side as f32 * 100.0,
            b_rot: vec![0.0; nb],
            b_edge: vec![NONE; nb],
            b_front: b_pos.clone(),
            b_t: vec![0.0; nb],
            b_node,
            b_pos,
            roads,
            b_kind,
            b_capacity,
            b_used,
            b_visitors: vec![0; nb],
            b_leisure_cap,
            b_price,
            b_wage,
            b_cash_prev: b_cash.clone(),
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
            shops: Vec::new(),
            parks: Vec::new(),
            fire_stations: Vec::new(),
            clinics: Vec::new(),
            police_stations: Vec::new(),
            goods: Default::default(),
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
            landscape: p.landscape,
            pending_builds: Vec::new(),
            external_net: 0,
            next_household: household,
            closing: Vec::new(),
            fires: Vec::new(),
            jobs_nearby: 0,
            abandoned_at: NONE,
            homes_nearby: (NONE, 0),
            homes_in: Vec::new(),
            arrivals: Vec::new(),
            budget: Budget::default(),
            services_owed: 0,
        };
        city.derive_caches();
        (city, report)
    }

    /// Dinero del libro cerrado: lo que hay menos lo que entró de fuera del mundo.
    pub fn ledger_money(&self) -> i64 {
        self.total_money() - self.external_net
    }

    /// Terreno de la ciudad: sale de la semilla, no se guarda. Solo las ciudades que crecen
    /// con el jugador tienen relieve.
    pub fn terrain(&self) -> Terrain {
        Terrain::with(
            self.seed ^ (self.hex as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
            self.size,
            self.growth,
            self.landscape,
        )
    }

    /// Perfil de altura de un tramo existente.
    pub fn edge_profile(&self, e: usize) -> Profile {
        let r = &self.roads;
        let (a, c, b) = (r.pos(r.edge_a[e]), r.edge_ctrl[e], r.pos(r.edge_b[e]));
        Profile::of(&self.terrain(), [a.x, a.y], [c.x, c.y], [b.x, b.y])
    }

    /// Recalcula los datos derivados que no se guardan en el snapshot.
    pub fn derive_caches(&mut self) {
        self.shops = (0..self.num_buildings() as u32)
            .filter(|&b| self.b_kind[b as usize] == BuildingKind::Shop as u8)
            .collect();
        let built = |k: BuildingKind| -> Vec<u32> {
            (0..self.num_buildings() as u32)
                .filter(|&b| self.b_kind[b as usize] == k as u8)
                .filter(|&b| !self.is_under_construction(b))
                .collect()
        };
        let (f, h, p) = (
            built(BuildingKind::FireStation),
            built(BuildingKind::Clinic),
            built(BuildingKind::PoliceStation),
        );
        let fac = built(BuildingKind::Factory);
        self.fire_stations = f;
        self.clinics = h;
        self.police_stations = p;
        self.goods.factories = fac;
        self.goods.fit(self.num_buildings());
        self.parks = (0..self.num_buildings() as u32)
            .filter(|&b| {
                self.b_kind[b as usize] == BuildingKind::Park as u8
                    && self.b_leisure_cap[b as usize] > 0
            })
            .collect();
    }

    #[inline]
    pub fn bnode(&self, b: u32) -> u32 {
        self.b_node[b as usize]
    }

    /// Por dónde se entra al edificio desde la red de calles.
    #[inline]
    pub fn access(&self, b: u32) -> crate::roads::Access {
        let i = b as usize;
        if self.b_edge[i] == NONE {
            crate::roads::Access::Node(self.b_node[i])
        } else {
            crate::roads::Access::Edge(self.b_edge[i], self.b_t[i])
        }
    }

    #[inline]
    pub fn bdist(&self, a: u32, b: u32) -> f32 {
        self.b_pos[a as usize].dist(self.b_pos[b as usize])
    }

    /// Parque abierto más cercano a `b` a distancia de paseo, si hay alguno con sitio.
    pub fn park_near(&self, b: u32) -> u32 {
        let mut best = (PARK_WALK_M, NONE);
        for &p in &self.parks {
            let d = self.bdist(b, p);
            if d < best.0 && self.b_visitors[p as usize] < self.b_leisure_cap[p as usize] {
                best = (d, p);
            }
        }
        best.1
    }

    /// Parque de bomberos con gente contratada más cercano a `b` dentro de su alcance.
    pub fn fire_station_near(&self, b: u32) -> u32 {
        self.staffed_near(&self.fire_stations, b, FIRE_COVER_M, false)
    }

    /// Comisaría con policías contratados más cercana a `b` dentro de su alcance.
    pub fn police_near(&self, b: u32) -> u32 {
        self.staffed_near(&self.police_stations, b, POLICE_COVER_M, false)
    }

    /// Centro de salud con médicos y sitio libre más cercano a `b` dentro de su alcance
    /// (con `any`, aunque esté lleno).
    pub fn clinic_near(&self, b: u32, any: bool) -> u32 {
        self.staffed_near(&self.clinics, b, CLINIC_COVER_M, !any)
    }

    fn staffed_near(&self, list: &[u32], b: u32, range: f32, need_room: bool) -> u32 {
        let mut best = (range, NONE);
        for &s in list {
            let i = s as usize;
            if self.b_used[i] > 0
                && self.b_capacity[i] > 0
                && (!need_room || self.b_visitors[i] < self.b_leisure_cap[i])
            {
                let d = self.bdist(b, s);
                if d < best.0 {
                    best = (d, s);
                }
            }
        }
        best.1
    }

    /// ¿Hay algún parque a distancia de paseo de `b` (lleno o no)?
    pub fn has_park_near(&self, b: u32) -> bool {
        self.parks.iter().any(|&p| self.bdist(b, p) < PARK_WALK_M)
    }

    #[allow(clippy::too_many_arguments)]
    fn push_building(
        &mut self,
        kind: BuildingKind,
        node: u32,
        pos: P,
        rot: f32,
        edge: u32,
        front: P,
        t: f32,
    ) -> u32 {
        self.b_kind.push(kind as u8);
        self.b_node.push(node);
        self.b_pos.push(pos);
        self.b_rot.push(rot);
        self.b_edge.push(edge);
        self.b_front.push(front);
        self.b_t.push(t);
        self.b_capacity.push(0);
        self.b_used.push(0);
        self.b_leisure_cap.push(0);
        self.b_visitors.push(0);
        self.b_price.push(0);
        self.b_wage.push(0);
        self.b_cash.push(0);
        self.b_cash_prev.push(0);
        (self.b_kind.len() - 1) as u32
    }

    /// Ciudad vacía: terreno de `size` metros con el punto de entrada en el borde oeste.
    fn empty(seed: u64, hex: u32, size: f32) -> City {
        let gw = P::new(0.0, size / 2.0);
        let mut c = City {
            seed,
            hex,
            gateway: 0,
            size,
            roads: Roads::empty(&[gw]),
            b_kind: Vec::new(),
            b_node: Vec::new(),
            b_pos: Vec::new(),
            b_rot: Vec::new(),
            b_edge: Vec::new(),
            b_front: Vec::new(),
            b_t: Vec::new(),
            b_capacity: Vec::new(),
            b_used: Vec::new(),
            b_leisure_cap: Vec::new(),
            b_visitors: Vec::new(),
            b_price: Vec::new(),
            b_wage: Vec::new(),
            b_cash: Vec::new(),
            b_cash_prev: Vec::new(),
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
            landscape: Landscape::default(),
            pending_builds: Vec::new(),
            external_net: 0,
            next_household: 0,
            closing: Vec::new(),
            fires: Vec::new(),
            jobs_nearby: 0,
            abandoned_at: NONE,
            homes_nearby: (NONE, 0),
            homes_in: Vec::new(),
            arrivals: Vec::new(),
            budget: Budget::default(),
            services_owed: 0,
            shops: Vec::new(),
            parks: Vec::new(),
            fire_stations: Vec::new(),
            clinics: Vec::new(),
            police_stations: Vec::new(),
            goods: Default::default(),
        };
        c.gateway = c.push_building(BuildingKind::Gateway, 0, gw, 0.0, NONE, gw, 0.0);
        c
    }

    /// Termina un edificio: fija viviendas, puestos o plazas. El capital inicial de un
    /// negocio llega de inversores de fuera del mundo.
    pub fn finish_building(&mut self, n: u32) {
        let i = n as usize;
        let mut rng = Rng::new(hash3(self.seed, ((self.hex as u64) << 32) | n as u64, 7));
        match BuildingKind::from_u8(self.b_kind[i]) {
            BuildingKind::Residential => self.b_capacity[i] = rng.range(4, 12),
            BuildingKind::Shop => {
                self.b_capacity[i] = rng.range(3, 10);
                self.b_leisure_cap[i] = rng.range(20, 80) as u16;
                self.b_price[i] = rng.range(500, 3000);
                self.b_wage[i] = rng.range(7000, 12000);
                self.shops.push(n);
                self.goods.fit(i + 1);
                self.goods.product[i] = rng.below(crate::goods::PRODUCTS.len() as u32) as u8;
                self.goods.stock[i] = crate::goods::SHOP_OPENING_STOCK;
            }
            BuildingKind::Factory => {
                self.b_capacity[i] = rng.range(10, 40);
                self.b_wage[i] = rng.range(9000, 15000);
                self.goods.fit(i + 1);
                self.goods.product[i] = rng.below(crate::goods::PRODUCTS.len() as u32) as u8;
                self.goods.stock[i] = 0;
                self.goods.factories.push(n);
            }
            BuildingKind::Office => {
                self.b_capacity[i] = rng.range(8, 30);
                self.b_wage[i] = rng.range(9000, 20000);
            }
            BuildingKind::School => self.b_capacity[i] = rng.range(150, 300),
            BuildingKind::Park => {
                self.b_leisure_cap[i] = rng.range(60, 150) as u16;
                self.parks.push(n);
            }
            BuildingKind::FireStation => {
                self.b_capacity[i] = rng.range(12, 20);
                self.b_wage[i] = rng.range(11000, 15000);
                self.fire_stations.push(n);
            }
            BuildingKind::Clinic => {
                self.b_capacity[i] = rng.range(8, 16);
                self.b_wage[i] = rng.range(14000, 20000);
                // Pacientes a la vez.
                self.b_leisure_cap[i] = rng.range(20, 40) as u16;
                self.clinics.push(n);
            }
            BuildingKind::PoliceStation => {
                self.b_capacity[i] = rng.range(10, 18);
                self.b_wage[i] = rng.range(11000, 15000);
                self.police_stations.push(n);
            }
            _ => {}
        }
        if matches!(
            BuildingKind::from_u8(self.b_kind[i]),
            BuildingKind::Shop | BuildingKind::Office | BuildingKind::Factory
        ) {
            let capital = self.b_capacity[i] as i64 * self.b_wage[i] as i64 * 60;
            self.b_cash[i] += capital;
            self.external_net += capital;
            self.b_cash_prev[i] = self.b_cash[i];
        }
    }

    pub fn is_under_construction(&self, n: u32) -> bool {
        self.pending_builds.iter().any(|&(_, b)| b == n)
    }

    /// El puesto (o plaza escolar) libre más cercano al edificio `near`, en esta ciudad.
    pub fn find_free_seat(&self, near: u32, school: bool) -> u32 {
        let mut best = NONE;
        let mut best_d = f32::MAX;
        for b in 0..self.num_buildings() {
            let ok = match BuildingKind::from_u8(self.b_kind[b]) {
                k if k.is_workplace() => !school,
                BuildingKind::School => school,
                _ => false,
            };
            if ok && self.b_used[b] < self.b_capacity[b] {
                let mut d = self.bdist(near, b as u32);
                // Los servicios de emergencia (bomberos, policía, sanidad) contratan antes
                // que nadie: sin plantilla no sirven de nada.
                if matches!(
                    BuildingKind::from_u8(self.b_kind[b]),
                    BuildingKind::FireStation | BuildingKind::PoliceStation | BuildingKind::Clinic
                ) && !self.is_under_construction(b as u32)
                {
                    d -= 10_000.0;
                }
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
        let mut best = NONE;
        let mut best_d = f32::MAX;
        for b in 0..self.num_buildings() {
            if self.b_kind[b] == BuildingKind::Residential as u8
                && self.b_used[b] < self.b_capacity[b]
            {
                let d = self.bdist(self.gateway, b as u32);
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
            // Sin puesto aquí: vienen solo si hay trabajo en una ciudad vecina (lo
            // conseguirán en el próximo mercado de trabajo).
            if self.jobs_nearby == 0 {
                return Vec::new();
            }
            self.jobs_nearby -= 1;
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
            let tr = rng.next_u64() as u32;
            self.c_traits[i] = with_health(tr, initial_health(rng));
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

    // --- Solares a lo largo de las calles, como las celdas de zona de Skylines ---

    /// ¿Hay algún edificio (construido o en obras) en el camino de esta curva?
    pub fn road_blocked_by_building(&self, p0: P, ctrl: P, p1: P) -> bool {
        let k = ((curve_len(p0, ctrl, p1) / 5.0).ceil() as usize).clamp(2, 600);
        let pts: Vec<P> = (0..=k)
            .map(|i| bezier(p0, ctrl, p1, i as f32 / k as f32))
            .collect();
        (0..self.num_buildings()).any(|b| {
            let kind = BuildingKind::from_u8(self.b_kind[b]);
            !matches!(
                kind,
                BuildingKind::Empty | BuildingKind::Void | BuildingKind::Gateway
            ) && pts.iter().any(|q| q.dist(self.b_pos[b]) < LOT_CLEAR_M)
        })
    }

    /// Después de construir una calle: recoloca los solares de los tramos partidos, anula
    /// los vacíos que han quedado debajo y crea solares nuevos a ambos lados.
    pub fn on_road_built(&mut self, r: &RoadBuilt) {
        for &(e1, e2) in &r.split {
            for b in 0..self.num_buildings() {
                if self.b_edge[b] == e1 {
                    let f = self.b_front[b];
                    let (d1, t1) = self.roads.dist_to_edge(f, e1 as usize);
                    let (d2, t2) = self.roads.dist_to_edge(f, e2 as usize);
                    let (e, t) = if d2 < d1 { (e2, t2) } else { (e1, t1) };
                    self.b_edge[b] = e;
                    self.b_t[b] = t;
                    self.b_node[b] = self.nearest_end(e, f);
                }
            }
        }
        for &e in &r.new_edges {
            for b in 0..self.num_buildings() {
                if self.b_kind[b] == BuildingKind::Empty as u8
                    && self.roads.dist_to_edge(self.b_pos[b], e as usize).0 < LOT_CLEAR_M
                {
                    self.b_kind[b] = BuildingKind::Void as u8;
                }
            }
        }
        for &e in &r.new_edges {
            self.add_lots(e);
        }
    }

    fn nearest_end(&self, e: u32, p: P) -> u32 {
        let (a, b) = (self.roads.edge_a[e as usize], self.roads.edge_b[e as usize]);
        if self.roads.pos(a).dist(p) <= self.roads.pos(b).dist(p) {
            a
        } else {
            b
        }
    }

    fn add_lots(&mut self, e: u32) {
        let ei = e as usize;
        let (a, b) = (self.roads.edge_a[ei], self.roads.edge_b[ei]);
        let (pa, pc, pb) = (
            self.roads.pos(a),
            self.roads.edge_ctrl[ei],
            self.roads.pos(b),
        );
        let len = self.roads.edge_len[ei];
        let n = ((len - 2.0 * LOT_END_GAP_M) / LOT_W_M).floor() as i32;
        if n <= 0 {
            return;
        }
        let used = n as f32 * LOT_W_M;
        let terrain = self.terrain();
        let profile = self.edge_profile(ei);
        for side in [1.0f32, -1.0] {
            for i in 0..n {
                let d = (len - used) / 2.0 + LOT_W_M * (i as f32 + 0.5);
                let t = d / len;
                let p = bezier(pa, pc, pb, t);
                let q = bezier(pa, pc, pb, (t + 0.01).min(1.0));
                let q0 = bezier(pa, pc, pb, (t - 0.01).max(0.0));
                let (tx, ty) = (q.x - q0.x, q.y - q0.y);
                let tl = (tx * tx + ty * ty).sqrt().max(1e-6);
                let (nx, ny) = (-ty / tl * side, tx / tl * side);
                let c = P::new(p.x + nx * LOT_OFFSET_M, p.y + ny * LOT_OFFSET_M);
                if c.x < 0.0 || c.y < 0.0 || c.x > self.size || c.y > self.size {
                    continue;
                }
                // Ni en el agua, ni en cuesta fuerte, ni junto a un puente.
                let k = (t * (profile.bridge.len() - 1) as f32).round() as usize;
                if terrain.relief && (profile.bridge[k] || !lot_ground_ok(&terrain, c)) {
                    continue;
                }
                let clear_roads = (0..self.roads.num_edges())
                    .filter(|&o| o != ei && !self.roads.is_dead(o))
                    .all(|o| self.roads.dist_to_edge(c, o).0 >= LOT_CLEAR_M);
                let clear_lots = (0..self.num_buildings()).all(|o| {
                    self.b_kind[o] == BuildingKind::Void as u8 || self.b_pos[o].dist(c) >= LOT_SEP_M
                });
                if clear_roads && clear_lots {
                    // La fachada mira a la calle.
                    let rot = (-ny).atan2(-nx);
                    let node = self.nearest_end(e, p);
                    self.push_building(BuildingKind::Empty, node, c, rot, e, p, t);
                }
            }
        }
    }

    /// Construye una calle (comprobando que no pasa por encima de edificios) y crea sus
    /// solares. No cambia nada si devuelve error.
    pub fn build_road(
        &mut self,
        p0: P,
        ctrl: Option<P>,
        p1: P,
        kind: u8,
    ) -> Result<RoadBuilt, String> {
        for p in [p0, p1] {
            if p.x < 0.0 || p.y < 0.0 || p.x > self.size || p.y > self.size {
                return Err("Fuera del terreno de la ciudad".into());
            }
        }
        let c = ctrl.unwrap_or(P::new((p0.x + p1.x) / 2.0, (p0.y + p1.y) / 2.0));
        if self.road_blocked_by_building(p0, c, p1) {
            return Err("Hay edificios en medio".into());
        }
        let terrain = self.terrain();
        if terrain.is_water(p0.x, p0.y) || terrain.is_water(p1.x, p1.y) {
            return Err("Una calle no puede empezar ni acabar en el agua".into());
        }
        let profile = Profile::of(&terrain, [p0.x, p0.y], [c.x, c.y], [p1.x, p1.y]);
        if profile.bridge_m() > MAX_BRIDGE_M {
            return Err(format!(
                "Puente demasiado largo: {} m (máximo {} m)",
                profile.bridge_m().round(),
                MAX_BRIDGE_M
            ));
        }
        // No se puede cruzar otra calle encima del agua (no hay dónde poner el cruce).
        let n = profile.elev.len() - 1;
        for i in 0..=n {
            let q = bezier(p0, c, p1, i as f32 / n as f32);
            if terrain.is_water(q.x, q.y)
                && (0..self.roads.num_edges())
                    .any(|o| !self.roads.is_dead(o) && self.roads.dist_to_edge(q, o).0 < 6.0)
            {
                return Err("No se pueden cruzar calles encima del agua".into());
            }
        }
        let r = self.roads.build_road(p0, ctrl, p1, kind)?;
        self.on_road_built(&r);
        Ok(r)
    }

    /// Demoler un edificio. Si hay gente dentro, deja de admitir a nadie y se derriba cuando
    /// se vacía: los vecinos se mudan o se van, y los empleados se quedan sin trabajo.
    pub fn demolish_lot(&mut self, b: u32) -> Result<String, String> {
        let i = b as usize;
        if i >= self.num_buildings() {
            return Err("Edificio no válido".into());
        }
        match BuildingKind::from_u8(self.b_kind[i]) {
            BuildingKind::Empty | BuildingKind::Void => {
                return Err("Ahí no hay nada que demoler".into())
            }
            BuildingKind::Gateway => {
                return Err("La entrada de la ciudad no se puede demoler".into())
            }
            _ => {}
        }
        if let Some(k) = self.pending_builds.iter().position(|&(_, x)| x == b) {
            self.pending_builds.remove(k);
            self.b_kind[i] = BuildingKind::Empty as u8;
            return Ok("Obra cancelada".into());
        }
        if self.closing.contains(&b) {
            return Err("Ya se está demoliendo".into());
        }
        let users = self.b_used[i];
        self.b_capacity[i] = 0;
        self.b_leisure_cap[i] = 0;
        self.closing.push(b);
        self.finish_closings();
        Ok(if users == 0 {
            "Edificio demolido".into()
        } else if self.b_kind[i] == BuildingKind::Residential as u8 {
            format!("Demolición en marcha: {users} hogares se mudarán o se irán de la ciudad")
        } else {
            format!("Demolición en marcha: {users} personas pierden su plaza")
        })
    }

    /// Derriba los edificios en demolición que ya se han quedado vacíos. Devuelve si alguno.
    pub fn finish_closings(&mut self) -> bool {
        let mut any = false;
        let mut k = 0;
        while k < self.closing.len() {
            let b = self.closing[k] as usize;
            if self.b_used[b] == 0 && self.b_visitors[b] == 0 {
                // Lo que quede en caja se lo llevan los dueños, que son de fuera.
                self.external_net -= self.b_cash[b];
                self.b_cash[b] = 0;
                if self.b_kind[b] == BuildingKind::Shop as u8 {
                    self.shops.retain(|&x| x as usize != b);
                }
                self.parks.retain(|&x| x as usize != b);
                self.fire_stations.retain(|&x| x as usize != b);
                self.clinics.retain(|&x| x as usize != b);
                self.police_stations.retain(|&x| x as usize != b);
                self.goods.factories.retain(|&x| x as usize != b);
                if b < self.goods.stock.len() {
                    self.goods.stock[b] = 0;
                }
                self.b_kind[b] = BuildingKind::Empty as u8;
                self.b_price[b] = 0;
                self.b_wage[b] = 0;
                self.closing.swap_remove(k);
                any = true;
            } else {
                k += 1;
            }
        }
        any
    }

    /// Demoler un tramo de calle, si ningún edificio da a él y nadie se queda aislado.
    /// Devuelve la longitud demolida.
    pub fn demolish_road(&mut self, e: u32) -> Result<f32, String> {
        let ei = e as usize;
        if ei >= self.roads.num_edges() || self.roads.is_dead(ei) {
            return Err("Ahí no hay calle".into());
        }
        let blocked = (0..self.num_buildings()).any(|b| {
            self.b_edge[b] == e
                && !matches!(
                    BuildingKind::from_u8(self.b_kind[b]),
                    BuildingKind::Empty | BuildingKind::Void
                )
        });
        if blocked {
            return Err("Hay edificios que dan a esta calle: demuélelos antes".into());
        }
        // Cada edificio debe seguir llegando a la entrada por algún extremo de su calle.
        let seen = self.roads.reached_without(self.bnode(self.gateway), e);
        let ok = (0..self.num_buildings()).all(|b| {
            if matches!(
                BuildingKind::from_u8(self.b_kind[b]),
                BuildingKind::Empty | BuildingKind::Void | BuildingKind::Gateway
            ) {
                return true;
            }
            match self.access(b as u32) {
                crate::roads::Access::Node(n) => seen[n as usize],
                crate::roads::Access::Edge(x, _) => {
                    seen[self.roads.edge_a[x as usize] as usize]
                        || seen[self.roads.edge_b[x as usize] as usize]
                }
            }
        });
        if !ok {
            return Err("Dejaría edificios sin acceso a la entrada de la ciudad".into());
        }
        let len = self.roads.edge_len[ei];
        for b in 0..self.num_buildings() {
            if self.b_edge[b] == e && self.b_kind[b] == BuildingKind::Empty as u8 {
                self.b_kind[b] = BuildingKind::Void as u8;
            }
        }
        self.roads.remove_edge(ei);
        Ok(len)
    }

    /// Un pueblo: una avenida desde el punto de entrada y una calle que la cruza, unas
    /// casas, un comercio y una oficina, y unos pocos vecinos. El resto es terreno libre.
    fn generate_small(p: &CityParams) -> (City, GenReport) {
        let mut rng = Rng::new(hash3(p.seed, p.hex as u64, 0));
        let side = ((p.citizens as f64 / 30.0).sqrt().ceil() as u32).max(24);
        let size = side as f32 * 100.0;
        let mut c = City::empty(p.seed, p.hex, size);
        c.landscape = p.landscape;
        let y0 = size / 2.0;
        c.build_road(
            P::new(0.0, y0),
            None,
            P::new(600.0, y0),
            crate::roads::KIND_AVENUE,
        )
        .expect("avenida inicial");
        c.build_road(
            P::new(300.0, y0 - 200.0),
            None,
            P::new(300.0, y0 + 200.0),
            crate::roads::KIND_LOCAL,
        )
        .expect("calle inicial");
        let mut lots: Vec<u32> = (0..c.num_buildings() as u32)
            .filter(|&b| c.b_kind[b as usize] == BuildingKind::Empty as u8)
            .collect();
        let gw = c.gateway;
        lots.sort_by(|&a, &b| c.bdist(gw, a).total_cmp(&c.bdist(gw, b)).then(a.cmp(&b)));
        let start = [
            BuildingKind::Residential,
            BuildingKind::Residential,
            BuildingKind::Shop,
            BuildingKind::Residential,
            BuildingKind::Office,
            BuildingKind::Residential,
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
        // Se salta uno de cada dos solares para que el pueblo no quede apelotonado.
        for (k, &kind) in start.iter().enumerate() {
            let b = lots[k * 2];
            c.b_kind[b as usize] = kind as u8;
            c.finish_building(b);
            report.buildings_by_kind[kind as usize] += 1;
        }
        // Subvención inicial del gobierno: viene de fuera del mundo.
        c.treasury += START_GRANT;
        c.external_net += START_GRANT;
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

/// Subvención inicial de una ciudad nueva, en céntimos.
pub const START_GRANT: i64 = 500_000 * 100;
/// Frente de cada solar a lo largo de la calle.
pub const LOT_W_M: f32 = 20.0;
/// Distancia del eje de la calle al centro del solar.
pub const LOT_OFFSET_M: f32 = 18.0;
/// Distancia mínima del centro de un solar a cualquier otra calle.
pub const LOT_CLEAR_M: f32 = 16.0;
/// Distancia mínima entre centros de solares.
pub const LOT_SEP_M: f32 = 19.0;
/// Hueco sin solares en cada extremo de un tramo (los cruces).
pub const LOT_END_GAP_M: f32 = 8.0;
