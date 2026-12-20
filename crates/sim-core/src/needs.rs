//! Decisiones por necesidades (utilidad). En su tiempo libre, cada vecino mira las
//! opciones reales que tiene a mano y puntúa cada una según lo que necesita:
//! - Volver a casa: cansancio y hora (de noche apetece más).
//! - Comer: hambre (solo en una tienda de alimentación con género y aforo libre).
//! - Ir de compras (ropa, hogar): falta de diversión y dinero para gastar.
//! - Pasear por un parque: falta de diversión; gratis, pero no quita el hambre.
//! - Hacer turismo en una ciudad vecina: falta de diversión, si tiene ahorros.
//! - Ir al médico: si se encuentra mal (salud baja) y hay un centro de salud con sitio.
//!
//! La distancia y el precio restan. La personalidad (`c_traits`) cambia cuánto le gusta
//! cada cosa, y un poco de azar hace que no todos elijan igual. Gana la puntuación más
//! alta. Solo se consideran sitios que existen y tienen sitio: si no hay ninguno, la
//! necesidad queda sin cubrir y cuenta como demanda de comercio.

use crate::city::{ADULT_AGE, NONE};
use crate::rng::Rng;
use crate::sim::{Action, Purpose, Sim};
use crate::time::{GameTime, DAY, HOUR};

/// Opciones de tiempo libre, en el orden de `SimStats::choices`.
pub const CHOICE_NAMES: [&str; 6] = ["casa", "comer", "compras", "parque", "turismo", "médico"];
const HOME: usize = 0;
const FOOD: usize = 1;
const SHOP: usize = 2;
const PARK: usize = 3;
const TRIP: usize = 4;
const DOCTOR: usize = 5;

/// Producto de las tiendas de comida (ver `goods::PRODUCTS`).
pub const FOOD_PRODUCT: u8 = 0;

/// Gusto por cada opción según la personalidad: entre 0,7 y 1,3.
#[inline]
fn taste(traits: u32, k: u32) -> f32 {
    0.7 + ((traits >> (k * 4)) & 15) as f32 / 15.0 * 0.6
}

impl Sim {
    /// Decide qué hace con su tiempo libre desde el edificio `from`.
    pub(crate) fn free_time(&mut self, c: u32, t: GameTime, from: u32, rng: &mut Rng) {
        let _m = crate::metrics::medir(crate::metrics::Medida::CiudadDecidirOcio);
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
            // Tiendas reales con aforo libre (y género, si la ciudad vende productos).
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
                // Sin productos, cada tienda sirve para las dos cosas.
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
            // Turismo: se le ocurre a veces (según la ciudad) y compite con lo demás.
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
        // Parque: también para los niños a partir de 6 años.
        if age >= 6 {
            let p = self.city.park_near(from);
            if p != NONE {
                let hungry = if hunger > 0.7 { 0.3 } else { 0.0 };
                let u = 0.9 * bored * taste(traits, 3) - 0.25 * km(p) - hungry + noise(rng);
                consider(PARK, p, u, &mut best);
            }
        }
        // Médico: cuanto peor salud, más ganas; solo si hay un centro de salud con sitio.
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
                // Reserva su sitio en la consulta, como quien va enfermo.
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

    /// Una tienda real cerca de `near` con aforo libre (y género): mira unas cuantas al
    /// azar y se queda con la más cercana. `food`: solo de comida, solo de otras cosas o
    /// cualquiera (`None`).
    pub(crate) fn find_shop(&self, rng: &mut Rng, near: u32, food: Option<bool>) -> u32 {
        let _m = crate::metrics::medir(crate::metrics::Medida::CiudadBuscarTienda);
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
