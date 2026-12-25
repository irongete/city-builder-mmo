//! Family and life cycle: residents have birthdays, pair up, have children, move
//! out and die. It all happens with real people and homes:
//! - A baby is born in its family's home (no new home needed).
//! - A young person only moves out if there really is a vacant home.
//! - A new couple goes to live in one of the two homes and leaves the other vacant.
//! - When someone dies, their money goes to their family or, if nobody is left, to the city; if
//!   they were the last in the household, the home becomes vacant.
//!
//! Only in growing cities (the players' ones). Module hooked into the
//! simulation: birthdays and deaths, at night at bedtime (at home, with nothing
//! half done); couples, births and moves, once a day at midnight.

use crate::city::{
    gid, BuildingKind, ADULT_AGE, FLAG_AWAY, FLAG_FREE, FLAG_VISITOR, NONE, RETIRE_AGE,
};
use crate::rng::{hash3, Rng};
use crate::sim::{Action, Sim, State};
use crate::time::{GameTime, DAY, MINUTE};
use std::collections::HashMap;

/// Real days a year of life lasts. Like construction, life is accelerated: with 1, a
/// baby goes to school after 4 days, works after 18 and a whole life lasts about 3 months.
pub const DAYS_PER_YEAR: u32 = 1;
/// Yearly chance of having a child (couple with a woman of childbearing age).
pub const BIRTH_CHANCE: f32 = 0.12;
/// Yearly chance that a single adult looks for a partner, and that a young person living
/// with their parents moves out if there is a vacant home.
pub const PAIR_CHANCE: f32 = 0.2;
pub const MOVE_OUT_CHANCE: f32 = 0.25;
pub const MAX_HOUSEHOLD: usize = 6;

/// Chance of dying within a year, by age.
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

/// Sex, derived from the global id (the same in any city). It goes with the name.
pub fn is_female(gid: u64) -> bool {
    hash3(0x5E_C5, gid, 1) % 2 == 0
}

/// A family as seen from its city: those who live in the same home.
pub(crate) struct Family {
    pub hh: u32,
    pub home: u32,
    pub members: Vec<u32>,
    pub adults: u8,
    pub kids: u8,
    pub fertile: bool,
    /// Everyone is in the city (nobody traveling elsewhere).
    pub all_here: bool,
}

impl Sim {
    /// At bedtime: birthdays, stage changes and, sometimes, death. Returns whether they
    /// died (nothing more needs scheduling).
    pub(crate) fn life_night(&mut self, c: u32, t: GameTime) -> bool {
        let _m = crate::metrics::measure(crate::metrics::Metric::CityNightLife);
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
            // Leaves school (will look for a job) or retires.
            self.release_seat(i);
            if age == RETIRE_AGE {
                self.stats.retirements += 1;
            }
        }
        let mut rng = Rng::new(hash3(self.city.seed, self.city.c_gid[i], t as u64 ^ 0xDEAD));
        // People in poor health die sooner (up to three times as likely).
        let frail = 1.0 + 2.0 * (1.0 - self.city.health(i) as f32 / 255.0);
        if rng.chance(death_chance(age) * frail) {
            self.die(i);
            return true;
        }
        false
    }

    /// Every night health changes with the life they lead: age wears it down, and so do hunger
    /// and boredom; sleeping, having fun and living near a park look after it.
    fn health_night(&mut self, i: usize) {
        let c = &self.city;
        let age = c.c_age[i];
        let mut d: i32 = match age {
            0..=12 => -2,
            13..=59 => -3,
            60..=74 => -6,
            _ => -10,
        };
        d += 4; // sleeping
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
        // Inheritance: to someone in the family who is here (preferably an adult); otherwise to
        // the city. The money does not leave the world.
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

    /// Once a day, at midnight: births, young people moving out and couples.
    /// Each family goes through at most one of these changes a day.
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
                // Is there a grown child who wants to leave? Only if a vacant home is left.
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
        // They pair up two by two, in random order. The family that moves leaves its
        // home vacant.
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

    /// Families of residents, in order of appearance (deterministic).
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

/// Homes whose number of occupying households (`b_used`) does not match the families
/// living in them. Those already leaving the world (home torn down) don't count. Must be 0.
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
