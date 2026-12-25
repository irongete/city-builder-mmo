//! Abandoned cities. When its owner stops playing, the city closes little by little:
//! - Businesses, schools and services close at once (whoever worked there, including
//!   people from another city, loses the job on arrival).
//! - Each midnight part of the homes close. Each family left without a home
//!   moves together to the neighboring city with the most vacant homes, or leaves the world if
//!   there are none. There it takes a real vacant home; if none is left, it leaves the world.
//! - Nobody new arrives and nobody is born.
//!
//! When nobody is left, the world deletes the city and the hexagon becomes free
//! (`World::step`).

use crate::city::{gid, BuildingKind, FLAG_FREE, NONE};
use crate::sim::{Purpose, Sim};
use crate::time::{GameTime, DAY};

impl Sim {
    /// Starts the abandonment: closes everything that is not housing and the first batch of homes.
    pub(crate) fn abandon(&mut self, now: GameTime) -> String {
        self.city.abandoned_at = now;
        for b in 0..self.city.num_buildings() {
            let k = BuildingKind::from_u8(self.city.b_kind[b]);
            if !matches!(
                k,
                BuildingKind::Residential
                    | BuildingKind::Gateway
                    | BuildingKind::Empty
                    | BuildingKind::Void
            ) {
                let _ = self.city.demolish_lot(b as u32);
            }
        }
        self.close_homes();
        self.layout_dirty = true;
        "City abandoned: it is closing and its residents are leaving".into()
    }

    /// Each midnight: another batch of closed homes and cleanup of old arrivals.
    pub(crate) fn abandon_day(&mut self, t: GameTime) {
        self.city.arrivals.retain(|a| a[4] + DAY > t);
        if self.city.abandoned_at != NONE {
            self.close_homes();
        }
    }

    /// Closes a third of the open homes (at least one): families leave when they
    /// wake up, once everyone is home.
    fn close_homes(&mut self) {
        let c = &self.city;
        let open: Vec<u32> = (0..c.num_buildings() as u32)
            .filter(|&b| {
                c.b_kind[b as usize] == BuildingKind::Residential as u8 && !c.closing.contains(&b)
            })
            .collect();
        let n = 1 + open.len() / 3;
        for &b in open.iter().take(n) {
            let _ = self.city.demolish_lot(b);
        }
        if !open.is_empty() {
            self.layout_dirty = true;
        }
    }

    /// Someone moving here from another city arrives at the entrance. Their family takes a
    /// vacant home (the same for everyone from the same household) and becomes a
    /// resident of this city, with a new id. If no home is left, they leave the world.
    pub(crate) fn settle(&mut self, i: usize, t: GameTime) {
        let _m = crate::metrics::measure(crate::metrics::Metric::CitySettleIn);
        let gw = self.city.gateway;
        let c = &mut self.city;
        let key = (c.c_home_hex[i], c.c_household[i]);
        let known = c
            .arrivals
            .iter()
            .find(|a| a[0] == key.0 && a[1] == key.1)
            .map(|a| (a[2], a[3]));
        let (home, hh) = match known {
            Some(x) => x,
            None => {
                let home = if c.abandoned_at == NONE {
                    c.find_free_home()
                } else {
                    NONE
                };
                if home == NONE {
                    self.stats.migrants_turned_away += 1;
                    self.leave_city(i as u32, t, gw, NONE, Purpose::Emigrate);
                    return;
                }
                let hh = c.next_household;
                c.next_household += 1;
                c.b_used[home as usize] += 1;
                c.arrivals.push([key.0, key.1, home, hh, t]);
                (home, hh)
            }
        };
        c.push_empty_slot();
        let j = c.c_gid.len() - 1;
        c.c_gid[j] = gid(c.hex, j as u32);
        c.c_flags[j] = 0;
        c.c_home[j] = home;
        c.c_home_hex[j] = c.hex;
        c.c_household[j] = hh;
        // If they already worked here (or in another city), they keep the job.
        let keeps_job = c.c_job[i] != NONE;
        if keeps_job {
            c.c_job[j] = c.c_job[i];
            c.c_job_hex[j] = c.c_job_hex[i];
        } else {
            c.c_job_hex[j] = c.hex;
        }
        c.c_age[j] = c.c_age[i];
        c.c_money[j] = c.c_money[i];
        c.c_hunger[j] = c.c_hunger[i];
        c.c_energy[j] = c.c_energy[i];
        c.c_fun[j] = c.c_fun[i];
        c.c_wake_min[j] = c.c_wake_min[i];
        c.c_traits[j] = c.c_traits[i];
        c.c_last_update[j] = t;
        c.c_loc[j] = gw;
        // The visitor slot is freed.
        c.c_money[i] = 0;
        c.c_flags[i] = FLAG_FREE;
        c.c_home[i] = NONE;
        c.c_household[i] = NONE;
        c.c_job[i] = NONE;
        c.c_next_time[i] = u32::MAX;
        c.free_slots.push(i as u32);
        self.stats.moved_in += 1;
        self.travel(j as u32, t, gw, home, crate::sim::Action::ArriveHome);
        if !keeps_job {
            let _ = self.city.assign_seat(j);
        }
    }
}

/// Daily chance that a family that all works in another city moves there.
pub const MOVE_FOR_WORK_CHANCE: f32 = 0.2;

impl Sim {
    /// Each midnight: families whose working adults all have their jobs in the same
    /// neighboring city move there if vacant homes are left (they keep the job; the
    /// children look for a school there). So an unemployed person who found work next door ends up
    /// living where they work. They leave together, if everyone is home.
    pub(crate) fn move_for_work(&mut self, t: GameTime) {
        use crate::city::{ADULT_AGE, FLAG_AWAY};
        use crate::sim::State;
        if self.city.homes_in.is_empty() {
            return;
        }
        let families = self.families();
        let mut rng = crate::rng::Rng::new(crate::rng::hash3(
            self.city.seed,
            self.city.hex as u64 | 0x40BE_0000_0000,
            t as u64,
        ));
        let hex = self.city.hex;
        for f in families {
            let c = &self.city;
            if !f.all_here || f.adults == 0 || c.closing.contains(&f.home) {
                continue;
            }
            let mut dest = NONE;
            let mut ok = true;
            for &m in &f.members {
                let m = m as usize;
                let at_home =
                    c.c_state[m] == State::AtHome as u8 || c.c_state[m] == State::Sleeping as u8;
                if !at_home || c.c_flags[m] & FLAG_AWAY != 0 {
                    ok = false;
                    break;
                }
                if c.c_age[m] >= ADULT_AGE && c.c_job[m] != NONE {
                    let jh = c.c_job_hex[m];
                    if jh == hex || (dest != NONE && jh != dest) {
                        ok = false; // someone works here, or in two different cities
                        break;
                    }
                    dest = jh;
                }
            }
            if !ok || dest == NONE || !self.neighbors.contains(&dest) {
                continue;
            }
            let Some(k) = self
                .city
                .homes_in
                .iter()
                .position(|&(h, n)| h == dest && n > 0)
            else {
                continue;
            };
            if !rng.chance(MOVE_FOR_WORK_CHANCE) {
                continue;
            }
            self.city.homes_in[k].1 -= 1;
            self.city.b_used[f.home as usize] -= 1;
            for &m in &f.members {
                let j = m as usize;
                if self.city.c_job_hex[j] != dest {
                    self.release_seat(j);
                }
                self.leave_city(m, t, f.home, dest, Purpose::Migrate);
                self.stats.moved_for_work += 1;
            }
        }
    }
}
