//! Event-driven simulation loop and the citizens' daily routines.

use crate::city::{
    CitizenRecord, City, ADULT_AGE, BUDGET_INCOME_TAX, BUDGET_PARKS, BUDGET_ROADS,
    BUDGET_SALES_TAX, BUDGET_SCHOOLS, FLAG_AWAY, FLAG_FREE, FLAG_VISITOR, NONE, RETIRE_AGE,
    ROAD_UPKEEP_PER_M_DAY, SCHOOL_UPKEEP_DAY, SCHOOL_UPKEEP_PER_STUDENT_DAY,
};
use crate::metrics::{measure, Metric as M};
use crate::rng::{hash3, Rng};
use crate::time::{GameTime, DAY, HOUR, MINUTE};
use crate::wheel::EventWheel;
use std::time::{Duration, Instant};

/// What the citizen will do when their next appointment comes.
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
    /// Reaches the exit of the city: their record moves to another city.
    ExitCity = 9,
    /// Enters this city from another one through the gateway.
    EnterCity = 10,
    /// Arrives ill at the clinic.
    ArriveClinic = 11,
    /// Leaves the clinic after being treated.
    EndClinic = 12,
}
pub const NUM_ACTIONS: usize = 13;
pub const ACTION_NAMES: [&str; NUM_ACTIONS] = [
    "Wake up",
    "Leave for work/school",
    "Arrive at work/school",
    "Finish work",
    "Arrive at leisure",
    "Finish leisure",
    "Arrive home",
    "Sleep",
    "Free time",
    "Leave the city",
    "Enter the city",
    "Arrive at the clinic",
    "Leave the clinic",
];

/// Reason for a trip to another city.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    Work = 0,
    Leisure = 1,
    Home = 2,
    /// Leaves the world (their home was torn down and there is no other vacant one).
    Emigrate = 3,
    /// Moves to another city (`dest_hex`) with their family: they will look for a home there.
    Migrate = 4,
}

/// Messages between cities that are not people: the job market and the jobs that
/// open up. They travel through the coordinator like transfers and are applied at the
/// start of the next step, so the result stays deterministic.
#[derive(Clone, Debug, PartialEq)]
pub enum CityMsg {
    /// Someone from another city leaves their job here.
    ReleaseSeat { to_hex: u32, building: u32 },
    /// The market asks to reserve a job here for a resident of `home_hex`.
    ReserveSeat {
        to_hex: u32,
        building: u32,
        gid: u64,
        home_hex: u32,
    },
    /// Job reserved in `job_hex`: resident `gid` now has work there.
    SeatReserved {
        to_hex: u32,
        gid: u64,
        job_hex: u32,
        building: u32,
    },
    /// Job openings left in the neighboring cities.
    JobsNearby { to_hex: u32, free: u32 },
    /// Payment from another city's shops to the offices of this one (cents).
    ServicePayment {
        to_hex: u32,
        from_hex: u32,
        cents: i64,
    },
    /// Which neighboring city has the most stock of each product in its factories.
    GoodsNearby {
        to_hex: u32,
        sources: [(u32, u32); 3],
    },
    /// A shop in `from_hex` orders `units` units and pays `cents` in advance.
    GoodsOrder {
        to_hex: u32,
        from_hex: u32,
        shop: u32,
        product: u8,
        units: u32,
        cents: i64,
    },
    /// Reply to an order: what leaves by truck and what is refunded of what was paid.
    GoodsShipped {
        to_hex: u32,
        from_hex: u32,
        shop: u32,
        ordered: u32,
        shipped: u32,
        refund: i64,
    },
    /// Neighboring city with the most vacant homes (for families moving out).
    HomesNearby { to_hex: u32, hex: u32, free: u32 },
    /// A city has disappeared: whoever worked there loses the job.
    CityGone { to_hex: u32, gone: u32 },
    /// Vacant homes in each neighboring city (those that have any).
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

    /// Money traveling with the message (cents).
    pub fn money(&self) -> i64 {
        match *self {
            CityMsg::ServicePayment { cents, .. } | CityMsg::GoodsOrder { cents, .. } => cents,
            CityMsg::GoodsShipped { refund, .. } => refund,
            _ => 0,
        }
    }
}

/// What a city offers to the job market: unemployed people and job openings.
#[derive(Clone, Debug, Default)]
pub struct MarketOffer {
    pub hex: u32,
    pub unemployed: Vec<u64>,
    pub seats: Vec<(u32, u32)>,
    /// Jobs in working offices (to choose who to buy services from).
    pub office_jobs: u32,
    /// Stock in factories by product (so neighbors know who to order from).
    pub goods_supply: [u32; 3],
    /// Vacant homes (open) and whether the city is abandoned.
    pub free_homes: u32,
    pub abandoned: bool,
}

/// Road time between two neighboring cities, from gateway to gateway.
/// It is also the lookahead that lets workers advance without waiting for each other.
pub const INTERCITY_TRAVEL_S: u32 = 15 * MINUTE;

/// A trip inside the city, to show it in the client.
#[derive(Clone, Debug)]
pub struct TripOut {
    pub gid: u64,
    pub depart: GameTime,
    pub arrive: GameTime,
    /// Junctions it goes through (may be empty if it stays on the same segment).
    pub path: Vec<u32>,
    /// Origin and destination buildings (to draw the bit up to the door).
    pub from: u32,
    pub to: u32,
    /// Stretch on the intercity highway: 1 = leaving, -1 = arriving, 0 = no.
    pub highway: i8,
    /// Destination city (leaving) or origin city (arriving).
    pub other_hex: u32,
    /// 0 = a resident's car, 1 = truck (`goods::TRUCK`).
    pub vehicle: u8,
}

/// A citizen leaving for another city.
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
    /// Residents of this city hired in another one by the job market.
    pub hired_elsewhere: u64,
    pub tourist_trips: u64,
    pub park_visits: u64,
    pub fires: u64,
    pub fires_put_out: u64,
    pub buildings_burned: u64,
    /// Residents who woke up ill: treated at a clinic or not.
    pub sick_treated: u64,
    pub sick_untreated: u64,
    /// Shop robberies: those who got away with the money and those stopped by the police.
    pub crimes: u64,
    pub crimes_stopped: u64,
    /// Units produced, sold to shops in the city, brought from outside, sold
    /// to neighbors and lost (the shop closed with the truck on its way).
    pub goods_produced: u64,
    pub goods_local: u64,
    pub goods_imported: u64,
    pub goods_sold: u64,
    pub goods_lost: u64,
    /// Units ordered from neighboring cities, received from them and supplied to them.
    pub goods_ordered_out: u64,
    pub goods_from_neighbors: u64,
    pub goods_exported: u64,
    /// Visits to a shop with no stock.
    pub out_of_stock: u64,
    /// Life cycle: births, deaths, new couples, young people moving out
    /// and retirements.
    pub births: u64,
    pub deaths: u64,
    pub couples: u64,
    pub moved_out: u64,
    pub retirements: u64,
    pub sales: i64,
    pub taxes: i64,
    /// Business tax collected (cents).
    pub business_tax: u64,
    /// People who have moved in from another city and who have left to live in another.
    pub moved_in: u64,
    pub moved_away: u64,
    /// Moved in but there was no vacant home left: they left the world.
    pub migrants_turned_away: u64,
    /// People who have moved to the city where they worked.
    pub moved_for_work: u64,
    /// What they choose in their free time: home, eat, shopping, park, sightseeing
    /// (see `needs::CHOICE_NAMES`).
    pub choices: [u64; 6],
    pub sim_wall: Duration,
}

pub struct Sim {
    pub city: City,
    pub wheel: EventWheel,
    pub stats: SimStats,
    /// How many game seconds between congestion refreshes.
    pub congestion_refresh: u32,
    /// Neighboring hexagons people can travel to.
    pub neighbors: Vec<u32>,
    /// Chance that an adult with free time goes sightseeing in a neighboring city.
    pub tourism_chance: f32,
    /// Citizens who have left the city since the last collection.
    pub outbox: Vec<Transfer>,
    /// If someone is watching the city, trips are kept with their route.
    pub record_trips: bool,
    pub trips_out: Vec<TripOut>,
    /// The city has changed (constructions, streets): the layout must be sent again.
    pub layout_dirty: bool,
    /// Messages for other cities since the last collection.
    pub msg_out: Vec<CityMsg>,
    buf: Vec<u32>,
}

/// Runs `f`, measuring its time as `m`.
#[inline(always)]
fn timed<R>(m: M, f: impl FnOnce() -> R) -> R {
    let _g = measure(m);
    f()
}

#[inline]
fn day_start(t: GameTime) -> GameTime {
    t - t % DAY
}

impl Sim {
    /// Starts with everyone asleep at home with their alarm set.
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

    /// Rebuilds the simulation from the saved state (without repeating anything).
    pub fn resume(city: City, now: GameTime, congestion_refresh: u32) -> Self {
        let mut wheel = EventWheel::new(now);
        for c in 0..city.num_citizens() {
            if city.is_active(c) {
                wheel.schedule(city.c_next_time[c], c as u32);
            }
        }
        Sim::with(city, wheel, congestion_refresh)
    }

    /// Receives citizens arriving from other cities. Applied in deterministic order.
    pub fn deliver(&mut self, mut incoming: Vec<Transfer>) {
        let _m = measure(M::CityDeliver);
        incoming.sort_by_key(|tr| (tr.arrive_at, tr.record.gid, tr.record.seq));
        for tr in incoming {
            debug_assert_eq!(tr.to_hex, self.city.hex);
            match self.city.import(&tr.record) {
                Some(i) => {
                    assert!(
                        tr.arrive_at >= self.wheel.now(),
                        "a transfer arrived late: not enough margin"
                    );
                    self.city.c_state[i] = State::Traveling as u8;
                    self.schedule(i as u32, tr.arrive_at, Action::EnterCity);
                    if self.record_trips {
                        // And the second half, arriving on this city's highway.
                        let gw = self.city.gateway;
                        self.trips_out.push(TripOut {
                            gid: tr.record.gid,
                            depart: tr.arrive_at - INTERCITY_TRAVEL_S / 2,
                            arrive: tr.arrive_at,
                            path: Vec::new(),
                            from: gw,
                            to: gw,
                            highway: -1,
                            // Comes from home, or goes back home (from work or sightseeing).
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

    /// Applies messages from other cities, in deterministic order.
    pub fn deliver_msgs(&mut self, mut msgs: Vec<CityMsg>) {
        let _m = measure(M::CityDeliver);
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
                        // No longer needed: the job is open again.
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

    /// Unemployed people present and job openings, for the intercity job market.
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

    /// Frees a citizen's job or school place (here or in another city).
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

    /// Their home is being torn down: the household moves to another vacant home or, if there is
    /// none, leaves the world once everyone is home. Returns whether this citizen is leaving now.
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
        // Nobody stays in an abandoned city: everyone leaves.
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
        // To the neighboring city with the most vacant homes, if any; otherwise, out of the world.
        let (dest, purpose) = match self.city.homes_nearby {
            (h, n) if h != NONE && n > 0 && self.neighbors.contains(&h) => {
                self.city.homes_nearby.1 -= 1;
                (h, Purpose::Migrate)
            }
            _ => (NONE, Purpose::Emigrate),
        };
        for &j in &members {
            // A job in the destination city is kept: they will go on working there.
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

    /// Simulates up to `end` (exclusive) as fast as it can.
    pub fn run_until(&mut self, end: GameTime) {
        let t0 = Instant::now();
        let mut buf = std::mem::take(&mut self.buf);
        let _m = measure(M::CitySimulate);
        while self.wheel.now() < end {
            let m = measure(M::CityWheel);
            let t = self.wheel.pop_second(&mut buf);
            // Fixed order within each second: the result does not depend on how the queue
            // was rebuilt (for example, after moving the city to another worker).
            buf.sort_unstable();
            buf.dedup();
            drop(m);
            if !buf.is_empty() {
                let _m = measure(M::CityEvents);
                for &c in &buf {
                    // Stale appointments: the citizen changed plans (for example, they leave the
                    // city) and their previous appointment is still in the wheel. They are ignored.
                    if self.city.c_next_time[c as usize] != t || !self.city.is_active(c as usize) {
                        continue;
                    }
                    self.handle(c, t);
                }
            }
            if self.congestion_refresh > 0 && t > 0 && t % self.congestion_refresh == 0 {
                let _m = measure(M::CityCongestion);
                self.city.roads.refresh_congestion(self.congestion_refresh);
            }
            if t % MINUTE == 0 && !self.city.closing.is_empty() {
                let _m = measure(M::CityClosures);
                if self.city.finish_closings() {
                    self.layout_dirty = true;
                }
            }
            if t > 0 && t % DAY == 0 {
                timed(M::CityDayBusinessTax, || self.business_tax());
                timed(M::CityDayClose, || {
                    self.city.budget.roll_day();
                    self.city.goods.roll_day();
                });
                timed(M::CityDayWages, || self.review_wages());
            }
            if t % HOUR == 0 {
                timed(M::CityHourServices, || self.pay_services());
            }
            if self.city.growth {
                if t % HOUR == 0 {
                    timed(M::CityHourUpkeep, || self.pay_upkeep());
                    timed(M::CityHourFires, || self.start_fires(t));
                    timed(M::CityHourCrime, || self.crimes(t));
                    timed(M::CityHourProduction, || self.produce_goods());
                    timed(M::CityHourRestock, || self.restock_shops(t));
                }
                if t % MINUTE == 0 && !self.city.goods.deliveries.is_empty() {
                    timed(M::CityMinuteDeliveries, || self.finish_deliveries(t));
                }
                if t % MINUTE == 0 && !self.city.fires.is_empty() {
                    timed(M::CityMinuteFires, || self.finish_fires(t));
                }
                if t % MINUTE == 0 && !self.city.pending_builds.is_empty() {
                    timed(M::CityMinuteConstruction, || self.finish_builds(t));
                }
                if t > 0 && t % DAY == 0 {
                    timed(M::CityDayAbandon, || self.abandon_day(t));
                    if self.city.abandoned_at == NONE {
                        timed(M::CityDayLife, || self.life_day(t));
                        timed(M::CityDayJobMoves, || self.move_for_work(t));
                    }
                }
                if t > 0 && t % crate::build::GROWTH_TICK_S == 0 {
                    timed(M::CityGrowth, || self.growth_tick(t));
                }
            }
        }
        self.buf = buf;
        self.stats.sim_wall += t0.elapsed();
    }

    /// Fixed city expenses, charged every hour: street and school maintenance.
    /// The money leaves the world (outside contractors), so it is recorded as external.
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
        // Fire, police and health: the city puts into their cash the wages of the people
        // hired (money that stays in the world) and pays the building's maintenance
        // separately (it goes outside).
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

    /// Every hour a building may catch fire. If there are staffed firefighters within
    /// FIRE_COVER_M, they come by street and put it out; if not, the building is lost.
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
                // They leave the station and go by street: it is out 15 min after they arrive.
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

    /// A resident wakes up ill: they go to the nearest clinic with room (reserving the
    /// place when leaving) or, if there is none within reach, spend the day at home
    /// untreated. Either way they miss the day of work or school.
    fn fall_sick(&mut self, c: u32, t: GameTime) {
        let i = c as usize;
        let home = self.city.c_home[i];
        let cl = self.city.clinic_near(home, false);
        if cl == NONE {
            self.stats.sick_untreated += 1;
            // A day of rest at home helps a bit.
            let h = self.city.health(i).saturating_add(25);
            self.city.set_health(i, h);
            self.arrive_home(c, t);
            return;
        }
        self.city.b_visitors[cl as usize] += 1;
        self.travel(c, t, home, cl, Action::ArriveClinic);
    }

    /// Every hour, an unemployed resident may try to rob a shop in the city.
    /// If a staffed police station is within reach, they are stopped; if not, the money
    /// really goes from the shop's cash to the robber's pocket.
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

    /// Ends the fires whose time has come: put out or with the building lost.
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
                // It is lost: whoever lives or works there moves, leaves or loses the job.
                let c = &self.city;
                if !c.is_under_construction(b) && !c.closing.contains(&b) {
                    self.stats.buildings_burned += 1;
                    let _ = self.city.demolish_lot(b);
                }
            }
        }
    }

    /// Each night every business looks at how its day went: if it loses money it lowers wages
    /// by 3%; if it earns and has a cushion (30 days of payroll) it raises them. So wages
    /// adjust to what is really sold, without setting them by hand.
    /// At the end of the day, each business (shop, office, factory) that made money pays
    /// its city a percentage of that profit: how much its cash grew during the day,
    /// after wages and purchases. Those that lose money don't pay.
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

    /// Built and open offices.
    fn working_offices(&self) -> impl Iterator<Item = usize> + '_ {
        let c = &self.city;
        (0..c.num_buildings()).filter(move |&b| {
            c.b_kind[b] == crate::city::BuildingKind::Office as u8
                && c.b_capacity[b] > 0
                && !c.is_under_construction(b as u32)
        })
    }

    /// Splits what the shops owe among the city's offices, by their staff.
    /// If there are none, the money waits for the market to send it to a neighbor.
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

    /// What is owed to outside offices because there are none here (takes it out of the city).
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

    /// Updates needs for the time elapsed, without having touched them before.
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
            let _m = measure(M::CityRoutes);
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

    /// Travels to the gateway and, on arrival, leaves for `dest_hex`.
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

    /// Goes back home, whether in their city or in another.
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

    /// Free time from `from`: decided by their needs (see `needs`).
    fn leisure_or_home(&mut self, c: u32, t: GameTime, from: u32, rng: &mut Rng, _p: f32) {
        self.free_time(c, t, from, rng);
    }

    fn arrive_home(&mut self, c: u32, t: GameTime) {
        let i = c as usize;
        self.city.c_state[i] = State::AtHome as u8;
        self.city.c_loc[i] = self.city.c_home[i];
        // Goes to bed about 16 h after their wake-up time.
        let mut bed = day_start(t) + self.city.c_wake_min[i] as u32 * MINUTE + 16 * HOUR;
        if bed < t + 30 * MINUTE {
            bed = t + 30 * MINUTE;
        }
        self.schedule(c, bed, Action::Sleep);
    }

    fn handle(&mut self, c: u32, t: GameTime) {
        let i = c as usize;
        let action = Action::from_u8(self.city.c_next_action[i]);
        let _m = measure(M::event(action as u8));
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
                self.city.c_hunger[i] = self.city.c_hunger[i].saturating_sub(120); // breakfast
                                                                                   // Some days they wake up ill: no work or school.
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
                    // The youngest stay home with the family.
                    self.arrive_home(c, t);
                }
            }
            Action::LeaveForWork => {
                let (home, job) = (self.city.c_home[i], self.city.c_job[i]);
                if job == NONE {
                    // Their job was in a city that has disappeared: day off.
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
                    // It has been closed: they lose the job and go back home.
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
                    // The wage comes out of the business's real cash.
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
                self.city.c_hunger[i] = self.city.c_hunger[i].saturating_sub(40); // sandwich at work
                self.leisure_or_home(c, t, job, &mut rng, 0.5);
            }
            Action::ArriveLeisure => {
                let v = self.city.c_loc[i] as usize;
                if self.city.b_price[v] == 0 && self.city.b_visitors[v] < self.city.b_leisure_cap[v]
                {
                    // Park: nothing to pay.
                    self.stats.park_visits += 1;
                    self.city.b_visitors[v] += 1;
                    self.city.c_fun[i] = self.city.c_fun[i].saturating_add(150);
                    self.city.c_state[i] = State::AtLeisure as u8;
                    self.schedule(c, t + rng.range(30, 120) * MINUTE, Action::EndLeisure);
                } else if self.city.b_visitors[v] < self.city.b_leisure_cap[v]
                    && (!self.uses_goods() || self.city.goods.stock.get(v).is_some_and(|&s| s > 0))
                {
                    // How much they buy depends on what they have saved: more savings, more
                    // things (up to 20). So spending follows income and money circulates.
                    // With products, they can't take more than what the shop has.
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
                    // Eating satisfies hunger; clothes and household goods are more fun. Without
                    // products, each shop gives a bit of both.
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
                    // Full or out of stock: they go back home. The capacity is real.
                    if self.city.b_visitors[v] < self.city.b_leisure_cap[v] {
                        self.stats.out_of_stock += 1;
                    }
                    self.stats.leisure_full += 1;
                    self.city.budget.unmet_leisure[0] += 1;
                    self.go_home(c, t, v as u32);
                }
            }
            Action::ArriveClinic => {
                // They had the place reserved since they left home.
                self.city.c_state[i] = State::AtLeisure as u8;
                self.stats.sick_treated += 1;
                // The doctor cures them (or starts a treatment).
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
                    // Leaves the world with their money.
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
                    // They move out: they won't come back, so their slot is freed.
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
                    // The first half of the trip is seen on the highway leaving from here.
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
                        // Looks for a shop in the city they are visiting.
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
