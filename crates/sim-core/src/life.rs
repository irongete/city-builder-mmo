//! Familia y ciclo de vida: los vecinos cumplen años, se emparejan, tienen hijos, se
//! independizan y mueren. Todo pasa con personas y casas reales:
//! - Un bebé nace en la vivienda de su familia (no hace falta casa nueva).
//! - Un joven solo se independiza si hay una vivienda libre de verdad.
//! - Una pareja nueva se va a vivir a una de las dos casas y deja la otra libre.
//! - Al morir, su dinero pasa a su familia o, si no queda nadie, a la ciudad; si era el
//!   último de la casa, la vivienda queda libre.
//!
//! Solo en las ciudades que crecen (las de los jugadores). Módulo enganchado a la
//! simulación: los cumpleaños y las muertes, por la noche al acostarse (en casa, sin nada
//! a medias); las parejas, nacimientos y mudanzas, una vez al día a medianoche.

use crate::city::{
    gid, BuildingKind, ADULT_AGE, FLAG_AWAY, FLAG_FREE, FLAG_VISITOR, NONE, RETIRE_AGE,
};
use crate::rng::{hash3, Rng};
use crate::sim::{Action, Sim, State};
use crate::time::{GameTime, DAY, MINUTE};
use std::collections::HashMap;

/// Días reales que dura un año de vida. Como las obras, la vida va acelerada: con 1, un
/// bebé va al colegio a los 4 días, trabaja a los 18 y una vida entera dura unos 3 meses.
pub const DAYS_PER_YEAR: u32 = 1;
/// Probabilidad por año de tener un hijo (pareja con una mujer en edad fértil).
pub const BIRTH_CHANCE: f32 = 0.12;
/// Probabilidad por año de que un adulto sin pareja la busque, y de que un joven que vive
/// con sus padres se independice si hay casa libre.
pub const PAIR_CHANCE: f32 = 0.2;
pub const MOVE_OUT_CHANCE: f32 = 0.25;
pub const MAX_HOUSEHOLD: usize = 6;

/// Probabilidad de morir en un año, según la edad.
pub fn death_chance(age: u8) -> f32 {
    let a = age as f32;
    if age == 0 {
        0.003
    } else if a < 40.0 {
        0.0008
    } else {
        (0.0008 * (0.095 * (a - 40.0)).exp()).min(1.0)
    }
}

/// Sexo, derivado del id global (igual en cualquier ciudad). Va con el nombre.
pub fn is_female(gid: u64) -> bool {
    hash3(0x5E_C5, gid, 1) % 2 == 0
}

/// Una familia vista desde su ciudad: los que viven en la misma casa.
pub(crate) struct Family {
    pub hh: u32,
    pub home: u32,
    pub members: Vec<u32>,
    pub adults: u8,
    pub kids: u8,
    pub fertile: bool,
    /// Todos están en la ciudad (nadie de viaje por otra).
    pub all_here: bool,
}

impl Sim {
    /// Al acostarse: cumpleaños, cambios de etapa y, a veces, la muerte. Devuelve si ha
    /// muerto (no hay que programarle nada más).
    pub(crate) fn life_night(&mut self, c: u32, t: GameTime) -> bool {
        let _m = crate::metrics::medir(crate::metrics::Medida::CiudadVidaNoche);
        let i = c as usize;
        self.health_night(i);
        let city = &mut self.city;
        let day = t / DAY;
        let birthday = (day as u64 + hash3(0xB1_27, city.c_gid[i], 0)) % DAYS_PER_YEAR as u64 == 0;
        if !birthday {
            return false;
        }
        let age = city.c_age[i].saturating_add(1).min(120);
        city.c_age[i] = age;
        let job = city.c_job[i];
        let local_school = job != NONE
            && city.c_job_hex[i] == city.hex
            && city.b_kind[job as usize] == BuildingKind::School as u8;
        if (age == ADULT_AGE && local_school) || (age == RETIRE_AGE && job != NONE) {
            // Deja el colegio (buscará trabajo) o se jubila.
            self.release_seat(i);
            if age == RETIRE_AGE {
                self.stats.retirements += 1;
            }
        }
        let mut rng = Rng::new(hash3(self.city.seed, self.city.c_gid[i], t as u64 ^ 0xDEAD));
        // Con mala salud se muere antes (hasta el triple de probable).
        let frail = 1.0 + 2.0 * (1.0 - self.city.health(i) as f32 / 255.0);
        if rng.chance(death_chance(age) * frail) {
            self.die(i);
            return true;
        }
        false
    }

    /// Cada noche la salud cambia según la vida que lleva: la edad la desgasta, el hambre
    /// y el aburrimiento también; dormir, divertirse y vivir cerca de un parque la cuidan.
    fn health_night(&mut self, i: usize) {
        let c = &self.city;
        let age = c.c_age[i];
        let mut d: i32 = match age {
            0..=12 => -2,
            13..=59 => -3,
            60..=74 => -6,
            _ => -10,
        };
        d += 4; // dormir
        if c.c_fun[i] < 60 {
            d -= 4;
        } else if c.c_fun[i] > 170 {
            d += 3;
        }
        if c.c_hunger[i] > 200 {
            d -= 4;
        }
        let home = c.c_home[i];
        if home != NONE && c.has_park_near(home) {
            d += 3;
        }
        let h = (c.health(i) as i32 + d).clamp(0, 255) as u8;
        self.city.set_health(i, h);
    }

    fn die(&mut self, i: usize) {
        self.release_seat(i);
        let city = &mut self.city;
        let (hh, home, hex) = (city.c_household[i], city.c_home[i], city.hex);
        let same_home = |city: &crate::City, j: usize| {
            j != i
                && city.c_household[j] == hh
                && city.c_home[j] == home
                && city.c_home_hex[j] == hex
                && city.c_flags[j] & (FLAG_FREE | FLAG_VISITOR) == 0
        };
        // Herencia: a alguien de la familia que esté aquí (mejor un adulto); si no, a la
        // ciudad. El dinero no sale del mundo.
        let mut heir = NONE as usize;
        let mut anyone = false;
        for j in 0..city.num_citizens() {
            if same_home(city, j) {
                anyone = true;
                if city.c_flags[j] == 0
                    && (heir == NONE as usize
                        || (city.c_age[heir] < ADULT_AGE && city.c_age[j] >= ADULT_AGE))
                {
                    heir = j;
                }
            }
        }
        let money = city.c_money[i];
        if heir != NONE as usize {
            city.c_money[heir] += money;
        } else {
            city.treasury += money;
        }
        if !anyone && home != NONE {
            city.b_used[home as usize] = city.b_used[home as usize].saturating_sub(1);
        }
        city.c_money[i] = 0;
        city.c_flags[i] = FLAG_FREE;
        city.c_home[i] = NONE;
        city.c_household[i] = NONE;
        city.c_job[i] = NONE;
        city.c_next_time[i] = u32::MAX;
        city.free_slots.push(i as u32);
        self.stats.deaths += 1;
    }

    /// Una vez al día, a medianoche: nacimientos, jóvenes que se independizan y parejas.
    /// Cada familia vive como mucho uno de estos cambios al día.
    pub(crate) fn life_day(&mut self, t: GameTime) {
        let families = self.families();
        let mut rng = Rng::new(hash3(
            self.city.seed,
            self.city.hex as u64 | 0x11FE_0000_0000,
            t as u64,
        ));
        let mut lookers: Vec<usize> = Vec::new();
        let mut moves_left = 1 + self.city.num_citizens() / 200;
        for (k, f) in families.iter().enumerate() {
            if self.city.closing.contains(&f.home) {
                continue;
            }
            if f.adults >= 2
                && f.fertile
                && f.kids < 4
                && f.members.len() < MAX_HOUSEHOLD
                && rng.chance(BIRTH_CHANCE)
            {
                self.born(f.home, f.hh, t, &mut rng);
                continue;
            }
            if f.adults >= 2 && f.all_here && moves_left > 0 {
                // ¿Hay un hijo mayor que quiera irse? Solo si queda una casa libre.
                let kid = f.members.iter().copied().find(|&m| {
                    let a = self.city.c_age[m as usize];
                    (20..=35).contains(&a)
                        && f.members
                            .iter()
                            .any(|&p| self.city.c_age[p as usize] >= a + 16)
                });
                if let Some(m) = kid {
                    if rng.chance(MOVE_OUT_CHANCE) {
                        let new = self.city.find_free_home();
                        if new != NONE {
                            moves_left -= 1;
                            let hh = self.city.next_household;
                            self.city.next_household += 1;
                            self.city.b_used[new as usize] += 1;
                            self.move_into(m as usize, new, hh);
                            self.stats.moved_out += 1;
                            continue;
                        }
                    }
                }
            }
            if f.adults == 1 && f.all_here {
                let adult = f
                    .members
                    .iter()
                    .copied()
                    .find(|&m| self.city.c_age[m as usize] >= ADULT_AGE);
                if let Some(a) = adult {
                    if (20..=50).contains(&self.city.c_age[a as usize]) && rng.chance(PAIR_CHANCE) {
                        lookers.push(k);
                    }
                }
            }
        }
        // Se emparejan de dos en dos, en orden al azar. La familia que se muda deja su
        // vivienda libre.
        for n in (1..lookers.len()).rev() {
            lookers.swap(n, rng.below(n as u32 + 1) as usize);
        }
        for pair in lookers.chunks_exact(2) {
            let (a, b) = (&families[pair[0]], &families[pair[1]]);
            if a.members.len() + b.members.len() > MAX_HOUSEHOLD {
                continue;
            }
            for &m in &b.members {
                self.move_into(m as usize, a.home, a.hh);
            }
            self.city.b_used[b.home as usize] = self.city.b_used[b.home as usize].saturating_sub(1);
            self.stats.couples += 1;
        }
    }

    fn move_into(&mut self, i: usize, home: u32, hh: u32) {
        let city = &mut self.city;
        let at_home =
            city.c_state[i] == State::Sleeping as u8 || city.c_state[i] == State::AtHome as u8;
        if at_home && city.c_loc[i] == city.c_home[i] {
            city.c_loc[i] = home;
        }
        city.c_home[i] = home;
        city.c_household[i] = hh;
    }

    fn born(&mut self, home: u32, hh: u32, t: GameTime, rng: &mut Rng) {
        let city = &mut self.city;
        city.push_empty_slot();
        let i = city.c_gid.len() - 1;
        city.c_gid[i] = gid(city.hex, i as u32);
        city.c_flags[i] = 0;
        city.c_home[i] = home;
        city.c_home_hex[i] = city.hex;
        city.c_household[i] = hh;
        city.c_age[i] = 0;
        city.c_hunger[i] = 60;
        city.c_energy[i] = 255;
        city.c_fun[i] = 128;
        city.c_loc[i] = home;
        city.c_state[i] = State::Sleeping as u8;
        city.c_wake_min[i] = rng.range(6 * 60 + 30, 8 * 60 + 30) as u16;
        city.c_traits[i] = crate::city::with_health(rng.next_u64() as u32, 240);
        city.c_last_update[i] = t;
        let wake = t - t % DAY + city.c_wake_min[i] as u32 * MINUTE;
        let wake = if wake <= t { wake + DAY } else { wake };
        self.schedule(i as u32, wake, Action::WakeUp);
        self.stats.births += 1;
    }

    /// Familias de residentes, en orden de aparición (determinista).
    pub(crate) fn families(&self) -> Vec<Family> {
        let c = &self.city;
        let mut index: HashMap<(u32, u32), usize> = HashMap::new();
        let mut out: Vec<Family> = Vec::new();
        for i in 0..c.num_citizens() {
            let f = c.c_flags[i];
            if f & (FLAG_FREE | FLAG_VISITOR) != 0
                || c.c_home_hex[i] != c.hex
                || c.c_home[i] == NONE
            {
                continue;
            }
            let key = (c.c_household[i], c.c_home[i]);
            let k = *index.entry(key).or_insert_with(|| {
                out.push(Family {
                    hh: key.0,
                    home: key.1,
                    members: Vec::new(),
                    adults: 0,
                    kids: 0,
                    fertile: false,
                    all_here: true,
                });
                out.len() - 1
            });
            let fam = &mut out[k];
            fam.members.push(i as u32);
            let age = c.c_age[i];
            if age >= ADULT_AGE {
                fam.adults += 1;
                if (ADULT_AGE..=42).contains(&age) && is_female(c.c_gid[i]) {
                    fam.fertile = true;
                }
            } else {
                fam.kids += 1;
            }
            if f & FLAG_AWAY != 0 {
                fam.all_here = false;
            }
        }
        out
    }
}

/// Viviendas cuyo número de hogares ocupados (`b_used`) no coincide con las familias que
/// viven en ellas. Los que ya se van del mundo (su casa se derribó) no cuentan. Debe ser 0.
pub fn home_mismatches(c: &crate::City) -> u32 {
    use crate::sim::Purpose;
    let mut seen: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
    let mut count = vec![0u32; c.num_buildings()];
    for i in 0..c.num_citizens() {
        if c.c_flags[i] & (FLAG_FREE | FLAG_VISITOR) != 0
            || c.c_home_hex[i] != c.hex
            || c.c_home[i] == NONE
            || (c.c_state[i] == State::Traveling as u8
                && c.c_purpose[i] == Purpose::Emigrate as u8
                && c.c_next_action[i] == Action::ExitCity as u8)
        {
            continue;
        }
        if seen.insert((c.c_household[i], c.c_home[i])) {
            count[c.c_home[i] as usize] += 1;
        }
    }
    (0..c.num_buildings())
        .filter(|&b| c.b_kind[b] == BuildingKind::Residential as u8 && count[b] != c.b_used[b])
        .count() as u32
}
