//! Decisions by needs (utility). In their free time, each resident looks at the
//! real options at hand and scores each one by what they need:
//! - Go home: tiredness and time of day (more appealing at night).
//! - Eat: hunger (only at a food shop with stock and free capacity).
//! - Go shopping (clothes, household): lack of fun and money to spend.
//! - Stroll in a park: lack of fun; free, but it does not satisfy hunger.
//! - Go sightseeing in a neighboring city: lack of fun, if they have savings.
//! - See the doctor: if they feel ill (low health) and there is a clinic with room.
//!
//! Distance and price subtract. Personality (`c_traits`) changes how much they like
//! each thing, and a bit of chance keeps everyone from choosing alike. The highest
//! score wins. Only places that exist and have room are considered: if there are none, the
//! need stays unmet and counts as shop demand.

use crate::city::{ADULT_AGE, NONE};
use crate::rng::Rng;
use crate::sim::{Action, Purpose, Sim};
use crate::time::{GameTime, DAY, HOUR};

/// Free-time options, in the order of `SimStats::choices`.
pub const CHOICE_NAMES: [&str; 6] = ["home", "eat", "shopping", "park", "sightseeing", "doctor"];
const HOME: usize = 0;
const FOOD: usize = 1;
const SHOP: usize = 2;
const PARK: usize = 3;
const TRIP: usize = 4;
const DOCTOR: usize = 5;

/// Product of the food shops (see `goods::PRODUCTS`).
pub const FOOD_PRODUCT: u8 = 0;

/// Taste for each option by personality: between 0.7 and 1.3.
#[inline]
fn taste(traits: u32, k: u32) -> f32 {
    0.7 + ((traits >> (k * 4)) & 15) as f32 / 15.0 * 0.6
}

impl Sim {
    /// Decides what to do with their free time from building `from`.
    pub(crate) fn free_time(&mut self, c: u32, t: GameTime, from: u32, rng: &mut Rng) {
        let _m = crate::metrics::measure(crate::metrics::Metric::CityChooseLeisure);
        let i = c as usize;
        let city = &self.city;
        let age = city.c_age[i];
        let hunger = city.c_hunger[i] as f32 / 255.0;
        let bored = (255 - city.c_fun[i]) as f32 / 255.0;
        let tired = (255 - city.c_energy[i]) as f32 / 255.0;
        let money = city.c_money[i];
        let traits = city.c_traits[i];
        let hour = (t % DAY) / HOUR;
        let km = |b: u32| city.bdist(from, b) / 1000.0;
        let noise = |rng: &mut Rng| rng.below(1000) as f32 / 1000.0 * 0.2;

        let mut best = (
            HOME,
            NONE,
            0.35 + 0.8 * tired + if !(7..21).contains(&hour) { 0.6 } else { 0.0 } + noise(rng),
        );
        let consider = |opt: usize, venue: u32, u: f32, best: &mut (usize, u32, f32)| {
            if u > best.2 {
                *best = (opt, venue, u);
            }
        };
        let adult = age >= ADULT_AGE;
        let goods = self.uses_goods();
        let mut wanted_shop = false;
        if adult {
            // Real shops with free capacity (and stock, if the city sells products).
            let food = self.find_shop(rng, from, Some(true));
            let other = if goods {
                self.find_shop(rng, from, Some(false))
            } else {
                NONE
            };
            let city = &self.city;
            let affordable = |v: u32| v != NONE && money >= city.b_price[v as usize] as i64;
            let price_pen = |v: u32| {
                if money < city.b_price[v as usize] as i64 * 4 {
                    0.3
                } else {
                    0.0
                }
            };
            let u_food = 1.3 * hunger * taste(traits, 0);
            let u_shop = 1.0 * bored * taste(traits, 1);
            if goods {
                if affordable(food) {
                    consider(
                        FOOD,
                        food,
                        u_food - 0.25 * km(food) - price_pen(food) + noise(rng),
                        &mut best,
                    );
                }
                if affordable(other) {
                    consider(
                        SHOP,
                        other,
                        u_shop - 0.25 * km(other) - price_pen(other) + noise(rng),
                        &mut best,
                    );
                }
            } else if affordable(food) {
                // Without products, any shop serves both purposes.
                let (opt, u) = if u_food >= u_shop {
                    (FOOD, u_food)
                } else {
                    (SHOP, u_shop)
                };
                consider(
                    opt,
                    food,
                    u - 0.25 * km(food) - price_pen(food) + noise(rng),
                    &mut best,
                );
            }
            wanted_shop = (hunger > 0.6 || bored > 0.5) && !affordable(food) && !affordable(other);
            // Sightseeing: it occurs to them sometimes (depending on the city) and competes with the rest.
            if self.city.c_home_hex[i] == self.city.hex
                && !self.neighbors.is_empty()
                && money > 2_000
                && rng.chance(self.tourism_chance)
            {
                consider(
                    TRIP,
                    NONE,
                    0.9 * bored * taste(traits, 2) - 0.2 + noise(rng),
                    &mut best,
                );
            }
        }
        // Park: also for children from age 6.
        if age >= 6 {
            let p = self.city.park_near(from);
            if p != NONE {
                let hungry = if hunger > 0.7 { 0.3 } else { 0.0 };
                let u = 0.9 * bored * taste(traits, 3) - 0.25 * km(p) - hungry + noise(rng);
                consider(PARK, p, u, &mut best);
            }
        }
        // Doctor: the worse their health, the keener; only if there is a clinic with room.
        let health = self.city.health(i) as f32 / 255.0;
        if health < 0.55 {
            let cl = self.city.clinic_near(from, false);
            if cl != NONE {
                let u =
                    1.6 * (1.0 - health) - 0.25 * self.city.bdist(from, cl) / 1000.0 + noise(rng);
                consider(DOCTOR, cl, u, &mut best);
            }
        }
        if wanted_shop {
            self.stats.leisure_no_venue += 1;
            self.city.budget.unmet_leisure[0] += 1;
        }
        self.stats.choices[best.0] += 1;
        match best.0 {
            FOOD | SHOP | PARK => self.travel(c, t, from, best.1, Action::ArriveLeisure),
            DOCTOR => {
                // Reserves their place at the clinic, like someone going there ill.
                self.city.b_visitors[best.1 as usize] += 1;
                self.travel(c, t, from, best.1, Action::ArriveClinic);
            }
            TRIP => {
                let dest = self.neighbors[rng.below(self.neighbors.len() as u32) as usize];
                self.stats.tourist_trips += 1;
                self.leave_city(c, t, from, dest, Purpose::Leisure);
            }
            _ => self.go_home(c, t, from),
        }
    }

    /// A real shop near `near` with free capacity (and stock): looks at a few at
    /// random and keeps the nearest. `food`: only food, only other things or
    /// any (`None`).
    pub(crate) fn find_shop(&self, rng: &mut Rng, near: u32, food: Option<bool>) -> u32 {
        let _m = crate::metrics::measure(crate::metrics::Metric::CityFindShop);
        let c = &self.city;
        if c.shops.is_empty() {
            return NONE;
        }
        let goods = self.uses_goods();
        let mut best = NONE;
        let mut best_d = f32::MAX;
        for _ in 0..16 {
            let b = c.shops[rng.below(c.shops.len() as u32) as usize];
            let i = b as usize;
            if c.b_visitors[i] >= c.b_leisure_cap[i] || c.b_price[i] == 0 {
                continue;
            }
            if goods {
                let is_food = c.goods.product.get(i) == Some(&FOOD_PRODUCT);
                if food.is_some_and(|f| f != is_food)
                    || c.goods.stock.get(i).is_none_or(|&s| s == 0)
                {
                    continue;
                }
            }
            let d = c.bdist(near, b);
            if d < best_d {
                best = b;
                best_d = d;
            }
        }
        best
    }
}
