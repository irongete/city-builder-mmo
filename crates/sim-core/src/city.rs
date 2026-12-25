//! State of a city: buildings and citizens in columns (SoA).
//!
//! In the prototype each grid junction has exactly one building, so the
//! building id matches the node id in the street network.

use crate::rng::{hash3, Rng};
use crate::roads::{bezier, curve_len, RoadBuilt, Roads, P};
use protocol::terrain::{Landscape, Profile, Terrain, MAX_BRIDGE_M};
use std::collections::HashSet;

pub const NONE: u32 = u32::MAX;

/// Bits of `c_flags`.
pub const FLAG_AWAY: u8 = 1; // resident away: only the absence record remains here
pub const FLAG_VISITOR: u8 = 2; // citizen of another city who is here
pub const FLAG_FREE: u8 = 4; // free slot for visitors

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
    /// Shops: provide jobs and leisure (stores, restaurants).
    Shop = 1,
    /// Offices and industry: jobs only.
    Office = 2,
    School = 3,
    /// Empty lot along a street: nothing has been built yet.
    Empty = 4,
    /// Entrance and exit of the city (connection to other hexagons).
    Gateway = 5,
    /// Lot that was voided (for example, a new street goes over it).
    Void = 6,
    /// Park: free leisure paid by the city.
    Park = 7,
    /// Fire station: jobs paid by the city; puts out nearby fires.
    FireStation = 8,
    /// Clinic: doctors paid by the city; treats residents who fall ill.
    Clinic = 9,
    /// Police station: officers paid by the city; they stop nearby robberies.
    PoliceStation = 10,
    /// Factory: makes one type of product with its staff and sells it to shops.
    Factory = 11,
}
pub const NUM_KINDS: usize = 12;

impl BuildingKind {
    /// Does it provide jobs for adults?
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
/// Tax on the daily profit of businesses (shops, offices, factories).
pub const BUSINESS_TAX_PCT: u8 = 10;
/// Maximum rate the mayor can set.
pub const MAX_TAX_PCT: u8 = 30;

/// City budget lines (cents; expenses are negative).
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

/// How far firefighters arrive in time (m).
pub const FIRE_COVER_M: f32 = 1500.0;
/// Chance that a building catches fire in a day.
pub const FIRE_CHANCE_PER_DAY: f32 = 1.0 / 300.0;
/// Fixed daily cost of a fire station on top of wages (cents).
pub const FIRE_STATION_UPKEEP_DAY: i64 = 10_000;

/// How far a patrol arrives in time to stop a robbery (m).
pub const POLICE_COVER_M: f32 = 1500.0;
/// Chance that an unemployed adult robs a shop in a day.
pub const CRIME_CHANCE_PER_DAY: f32 = 1.0 / 20.0;
pub const POLICE_STATION_UPKEEP_DAY: i64 = 8_000;
/// How far a sick resident goes to their clinic (m).
pub const CLINIC_COVER_M: f32 = 2000.0;
pub const CLINIC_UPKEEP_DAY: i64 = 15_000;

/// Chance of waking up ill on a given day by age.
/// Chance of waking up ill by health (0-255): almost never in good health
/// (1 in 150 days), almost half of the days in poor health.
pub fn sick_chance(health: u8) -> f32 {
    let bad = (220.0 - health as f32).max(0.0) / 220.0;
    0.004 + 0.45 * bad * bad
}

/// Health a newcomer arrives with (immigrant or newborn).
pub fn initial_health(rng: &mut Rng) -> u8 {
    rng.range(190, 250) as u8
}

/// Traits (`c_traits`) hold the personality in the low 24 bits and health
/// (0-255) in the high byte: it travels with the citizen and is saved without new columns.
#[inline]
pub fn with_health(traits: u32, health: u8) -> u32 {
    traits & 0x00FF_FFFF | (health as u32) << 24
}

/// Distance people are willing to walk to a park (m).
pub const PARK_WALK_M: f32 = 600.0;
/// Daily cost of a park (gardening and cleaning, cents).
pub const PARK_UPKEEP_DAY: i64 = 5_000;

/// Part of each sale (after tax) that the shop pays offices for their
/// services: accounting, advertising, IT... So offices earn from real customers.
pub const SERVICE_PCT: i64 = 40;

/// Minimum and maximum wage businesses set when adjusting (cents per day).
pub const MIN_WAGE: u32 = 3_000;
pub const MAX_WAGE: u32 = 40_000;

/// A building fits on the lot centered at `c`: no water and no more than 3 m of slope.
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

/// Daily street maintenance: 1% of what they cost (cents per meter and day).
pub const ROAD_UPKEEP_PER_M_DAY: i64 = 10;
/// Daily cost of a school: fixed plus a part per student (cents).
pub const SCHOOL_UPKEEP_DAY: i64 = 10_000;
pub const SCHOOL_UPKEEP_PER_STUDENT_DAY: i64 = 500;

/// City accounts: taxes set by the player and what was collected and spent today and yesterday.
#[derive(Clone, Debug, PartialEq)]
pub struct Budget {
    pub income_tax_pct: u8,
    pub sales_tax_pct: u8,
    pub business_tax_pct: u8,
    pub today: [i64; BUDGET_LINES],
    pub yesterday: [i64; BUDGET_LINES],
    /// Outings that could not happen (shop full, no shop or no money).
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
        // The business tax goes in the second byte of the first value (+1, so that an
        // old snapshot, with 0, uses the default).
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
        // `v` is followed by what the shops owe (see snapshot): the lines present
        // (old snapshots have fewer) are read and the rest stay at zero.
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
    /// Id of the hexagon the city occupies.
    pub hex: u32,
    /// Start as a village (a few homes, one street) and grow with what the player
    /// builds. `citizens` is then the maximum size for which land is reserved.
    pub small: bool,
    /// Landscape of the planet hexagon (coast, river, hills).
    pub landscape: Landscape,
}

/// Construction in progress: (end time, building).
pub type PendingBuild = (u32, u32);

pub struct City {
    pub seed: u64,
    pub hex: u32,
    /// Special building used to enter and leave the city.
    pub gateway: u32,
    /// Side of the city's land, in meters.
    pub size: f32,
    pub roads: Roads,

    // --- Buildings and lots ---
    pub b_kind: Vec<u8>,
    /// Junction from which the building is reached (routes go from junction to junction).
    pub b_node: Vec<u32>,
    /// Center of the lot, in meters.
    pub b_pos: Vec<P>,
    /// Orientation (radians): where the facade faces.
    pub b_rot: Vec<f32>,
    /// Street segment the lot faces (`NONE` in grid cities) and point of
    /// the street in front of the facade.
    pub b_edge: Vec<u32>,
    pub b_front: Vec<P>,
    /// Position of the door along the curve of `b_edge` (0..1).
    pub b_t: Vec<f32>,
    /// Homes, jobs or school places, depending on the kind.
    pub b_capacity: Vec<u32>,
    /// How many of those places are taken.
    pub b_used: Vec<u32>,
    /// Leisure capacity (shops only) and visitors present now.
    pub b_leisure_cap: Vec<u16>,
    pub b_visitors: Vec<u16>,
    /// Price of a leisure visit, in cents.
    pub b_price: Vec<u32>,
    /// Gross daily wage per job, in cents.
    pub b_wage: Vec<u32>,
    pub b_cash: Vec<i64>,
    /// Cash at the start of the day: businesses compare to know if they win or lose.
    pub b_cash_prev: Vec<i64>,

    /// City treasury, in cents.
    pub treasury: i64,

    // --- Citizens ---
    pub c_home: Vec<u32>,
    pub c_household: Vec<u32>,
    /// Work building (adults) or school (children). `NONE` if none.
    pub c_job: Vec<u32>,
    pub c_age: Vec<u8>,
    pub c_money: Vec<i64>,
    pub c_hunger: Vec<u8>,
    pub c_energy: Vec<u8>,
    pub c_fun: Vec<u8>,
    pub c_state: Vec<u8>,
    /// Building where they are, or destination if traveling.
    pub c_loc: Vec<u32>,
    pub c_next_action: Vec<u8>,
    pub c_next_time: Vec<u32>,
    pub c_last_update: Vec<u32>,
    /// Usual wake-up time, in minutes from midnight.
    pub c_wake_min: Vec<u16>,
    /// Packed personality traits; the name derives from the id and the seed.
    pub c_traits: Vec<u32>,
    /// Stable global id: hexagon of residence + slot in their city.
    pub c_gid: Vec<u64>,
    pub c_home_hex: Vec<u32>,
    pub c_job_hex: Vec<u32>,
    pub c_flags: Vec<u8>,
    /// Why they travel when crossing to another city (see `Purpose`).
    pub c_purpose: Vec<u8>,
    pub c_dest_hex: Vec<u32>,
    /// Transfer number: increases on each departure and is used to discard duplicates.
    pub c_seq: Vec<u32>,

    /// Free slots to host visitors.
    pub free_slots: Vec<u32>,
    /// Transfers already received (gid, seq), so receiving twice duplicates nobody.
    pub seen: HashSet<(u64, u32)>,

    // --- Growth ---
    /// The city grows: immigration, job hunting and construction.
    pub growth: bool,
    /// Landscape of the terrain (comes from the planet hexagon; kept in the snapshot so
    /// that a city's terrain never changes).
    pub landscape: Landscape,
    pub pending_builds: Vec<PendingBuild>,
    /// Money that came into the world minus what left it (immigrants bringing
    /// savings, initial grant, capital of new businesses, construction payments).
    /// `total_money() - external_net` is constant: the ledger stays closed.
    pub external_net: i64,
    pub next_household: u32,
    /// Buildings being demolished: they admit nobody new and are torn down once empty.
    pub closing: Vec<u32>,
    /// Fires in progress: (building, time it is put out or collapses, put out in time).
    pub fires: Vec<(u32, u32, bool)>,
    /// Job openings in neighboring cities, as of the last job market.
    pub jobs_nearby: u32,
    pub budget: Budget,
    /// What shops owe offices for their services (cents), waiting to be
    /// split every hour among offices in the city or in a neighbor.
    pub services_owed: i64,
    /// Shops (derived from `b_kind`, not saved).
    pub shops: Vec<u32>,
    /// Open parks (derived, not saved).
    pub parks: Vec<u32>,
    /// Built fire stations (derived, not saved).
    pub fire_stations: Vec<u32>,
    /// Built clinics and police stations (derived, not saved).
    pub clinics: Vec<u32>,
    pub police_stations: Vec<u32>,
    /// Trade with products: stock, factories and trucks (see `goods`).
    pub goods: crate::goods::Goods,
    /// Game time at which the city was abandoned (`NONE` if not): see `abandon`.
    pub abandoned_at: u32,
    /// Neighboring city with the most vacant homes and how many (as of the last market): where
    /// leaving families move to.
    pub homes_nearby: (u32, u32),
    /// Vacant homes in each neighboring city (as of the last market).
    pub homes_in: Vec<(u32, u32)>,
    /// Families moving in from another city: (origin hexagon, household there,
    /// home here, household here, time). Those who arrive later go to the same home.
    pub arrivals: Vec<[u32; 5]>,
}

/// Full record of a citizen while traveling between cities.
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

    /// Bytes per citizen in the state columns.
    pub const CITIZEN_BYTES: usize =
        4 + 4 + 4 + 1 + 8 + 1 + 1 + 1 + 1 + 4 + 1 + 4 + 4 + 2 + 4 + 8 + 4 + 4 + 1 + 1 + 4 + 4;

    /// Citizens physically present (residents at home or around, and visitors).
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

    /// Takes a citizen out of this city: returns their record and leaves an absence record
    /// (residents) or a free slot (visitors). Their money travels with them.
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

    /// Receives a citizen. Returns the slot they take, or `None` if it is a duplicate.
    pub fn import(&mut self, r: &CitizenRecord) -> Option<usize> {
        if !self.seen.insert((r.gid, r.seq)) {
            return None;
        }
        let i = if gid_hex(r.gid) == self.hex {
            let i = gid_slot(r.gid) as usize;
            assert!(
                self.c_flags[i] & FLAG_AWAY != 0,
                "a resident who was not away is coming back"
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
        // A resident's home is decided by their city (they may have moved while
        // away); a visitor's comes in their record.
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

    /// Total money: citizens + businesses + treasury. Must be constant (closed ledger).
    pub fn total_money(&self) -> i64 {
        self.c_money.iter().sum::<i64>()
            + self.b_cash.iter().sum::<i64>()
            + self.treasury
            + self.services_owed
    }

    /// Health of citizen `i` (0-255; see `with_health`).
    #[inline]
    pub fn health(&self, i: usize) -> u8 {
        (self.c_traits[i] >> 24) as u8
    }

    #[inline]
    pub fn set_health(&mut self, i: usize, h: u8) {
        self.c_traits[i] = with_health(self.c_traits[i], h);
    }

    /// Deterministic name, without storing anything in memory.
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
        // The name comes from the global id (the same in any city) and goes with the sex
        // (`life::is_female`): the even names are women's.
        let h = hash3(0x5E_C5, self.c_gid[c as usize], 1);
        // The surname comes from the household, so the family shares it.
        let hh = hash3(self.seed, self.c_household[c as usize] as u64, 2);
        format!("{} {}", FIRST[(h % 16) as usize], LAST[(hh % 16) as usize])
    }

    pub fn generate(p: &CityParams) -> (City, GenReport) {
        if p.small {
            return Self::generate_small(p);
        }
        let mut rng = Rng::new(hash3(p.seed, p.hex as u64, 0));
        // Each junction holds about 40 people on average; with 30 per junction, 25%
        // of homes are left vacant so the city can grow.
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

        // --- Households: citizens are only created where there is real housing ---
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

        // --- Real jobs and school places, scaled to the population ---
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
                    // Initial cash: 60 days of payroll.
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
            // Looks among several offers with a free place and keeps the nearest.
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

        // One building per junction, and the entrance as a separate building.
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

    /// Money in the closed ledger: what there is minus what came from outside the world.
    pub fn ledger_money(&self) -> i64 {
        self.total_money() - self.external_net
    }

    /// City terrain: comes from the seed, not saved. Only cities that grow
    /// with the player have relief.
    pub fn terrain(&self) -> Terrain {
        Terrain::with(
            self.seed ^ (self.hex as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
            self.size,
            self.growth,
            self.landscape,
        )
    }

    /// Height profile of an existing segment.
    pub fn edge_profile(&self, e: usize) -> Profile {
        let r = &self.roads;
        let (a, c, b) = (r.pos(r.edge_a[e]), r.edge_ctrl[e], r.pos(r.edge_b[e]));
        Profile::of(&self.terrain(), [a.x, a.y], [c.x, c.y], [b.x, b.y])
    }

    /// Recomputes the derived data that is not kept in the snapshot.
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

    /// Where the building is entered from in the street network.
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

    /// Nearest open park to `b` within walking distance, if any has room.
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

    /// Nearest staffed fire station to `b` within its reach.
    pub fn fire_station_near(&self, b: u32) -> u32 {
        self.staffed_near(&self.fire_stations, b, FIRE_COVER_M, false)
    }

    /// Nearest staffed police station to `b` within its reach.
    pub fn police_near(&self, b: u32) -> u32 {
        self.staffed_near(&self.police_stations, b, POLICE_COVER_M, false)
    }

    /// Nearest clinic to `b` with doctors and a free place within its reach
    /// (with `any`, even if it is full).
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

    /// Is there a park within walking distance of `b` (full or not)?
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

    /// Empty city: land of `size` meters with the entrance on the west edge.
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

    /// Finishes a building: sets homes, jobs or places. A business's initial
    /// capital comes from investors outside the world.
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
                // Patients at a time.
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

    /// The free job (or school place) nearest to building `near`, in this city.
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
                // Emergency services (fire, police, health) hire before
                // anyone else: without staff they are useless.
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

    /// Gives a job (adults) or school (children) to a resident without one. Returns whether it
    /// succeeded. There are only real jobs: if none is free, they go on without.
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

    /// Vacant home nearest to the entrance, if any.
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

    /// Creates an immigrant household in home `home`. They arrive with their savings (money
    /// from outside the world) and look for real jobs and schools. Returns the new slots.
    /// With `need_job`, nobody comes unless there is at least one job opening for an adult.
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
            // No job here: they come only if there is work in a neighboring city (they
            // will get it at the next job market).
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

    /// Every few minutes: residents present without a job or school look for one.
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

    // --- Lots along the streets, like Skylines zone cells ---

    /// Is there any building (built or under construction) in the way of this curve?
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

    /// After building a street: reassigns the lots of split segments, voids
    /// the empty ones left underneath and creates new lots on both sides.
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
                // Not in the water, nor on a steep slope, nor next to a bridge.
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
                    // The facade faces the street.
                    let rot = (-ny).atan2(-nx);
                    let node = self.nearest_end(e, p);
                    self.push_building(BuildingKind::Empty, node, c, rot, e, p, t);
                }
            }
        }
    }

    /// Builds a street (checking that it does not go over buildings) and creates its
    /// lots. Changes nothing if it returns an error.
    pub fn build_road(
        &mut self,
        p0: P,
        ctrl: Option<P>,
        p1: P,
        kind: u8,
    ) -> Result<RoadBuilt, String> {
        for p in [p0, p1] {
            if p.x < 0.0 || p.y < 0.0 || p.x > self.size || p.y > self.size {
                return Err("Outside the city limits".into());
            }
        }
        let c = ctrl.unwrap_or(P::new((p0.x + p1.x) / 2.0, (p0.y + p1.y) / 2.0));
        if self.road_blocked_by_building(p0, c, p1) {
            return Err("There are buildings in the way".into());
        }
        let terrain = self.terrain();
        if terrain.is_water(p0.x, p0.y) || terrain.is_water(p1.x, p1.y) {
            return Err("A street can't start or end in the water".into());
        }
        let profile = Profile::of(&terrain, [p0.x, p0.y], [c.x, c.y], [p1.x, p1.y]);
        if profile.bridge_m() > MAX_BRIDGE_M {
            return Err(format!(
                "Bridge too long: {} m (maximum {} m)",
                profile.bridge_m().round(),
                MAX_BRIDGE_M
            ));
        }
        // Another street can't be crossed over water (there is nowhere to put the junction).
        let n = profile.elev.len() - 1;
        for i in 0..=n {
            let q = bezier(p0, c, p1, i as f32 / n as f32);
            if terrain.is_water(q.x, q.y)
                && (0..self.roads.num_edges())
                    .any(|o| !self.roads.is_dead(o) && self.roads.dist_to_edge(q, o).0 < 6.0)
            {
                return Err("Streets can't cross over water".into());
            }
        }
        let r = self.roads.build_road(p0, ctrl, p1, kind)?;
        self.on_road_built(&r);
        Ok(r)
    }

    /// Demolish a building. If there are people inside, it stops admitting anyone and is torn
    /// down once empty: residents move or leave, and employees lose their jobs.
    pub fn demolish_lot(&mut self, b: u32) -> Result<String, String> {
        let i = b as usize;
        if i >= self.num_buildings() {
            return Err("Invalid building".into());
        }
        match BuildingKind::from_u8(self.b_kind[i]) {
            BuildingKind::Empty | BuildingKind::Void => {
                return Err("There is nothing to demolish there".into())
            }
            BuildingKind::Gateway => return Err("The city entrance can't be demolished".into()),
            _ => {}
        }
        if let Some(k) = self.pending_builds.iter().position(|&(_, x)| x == b) {
            self.pending_builds.remove(k);
            self.b_kind[i] = BuildingKind::Empty as u8;
            return Ok("Construction cancelled".into());
        }
        if self.closing.contains(&b) {
            return Err("It is already being demolished".into());
        }
        let users = self.b_used[i];
        self.b_capacity[i] = 0;
        self.b_leisure_cap[i] = 0;
        self.closing.push(b);
        self.finish_closings();
        Ok(if users == 0 {
            "Building demolished".into()
        } else if self.b_kind[i] == BuildingKind::Residential as u8 {
            format!("Demolition under way: {users} households will move or leave the city")
        } else {
            format!("Demolition under way: {users} people lose their place")
        })
    }

    /// Tears down the closing buildings that are now empty. Returns whether there were any.
    pub fn finish_closings(&mut self) -> bool {
        let mut any = false;
        let mut k = 0;
        while k < self.closing.len() {
            let b = self.closing[k] as usize;
            if self.b_used[b] == 0 && self.b_visitors[b] == 0 {
                // Whatever cash is left goes to the owners, who are from outside.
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

    /// Demolish a street segment, if no building faces it and nobody is cut off.
    /// Returns the demolished length.
    pub fn demolish_road(&mut self, e: u32) -> Result<f32, String> {
        let ei = e as usize;
        if ei >= self.roads.num_edges() || self.roads.is_dead(ei) {
            return Err("There is no street there".into());
        }
        let blocked = (0..self.num_buildings()).any(|b| {
            self.b_edge[b] == e
                && !matches!(
                    BuildingKind::from_u8(self.b_kind[b]),
                    BuildingKind::Empty | BuildingKind::Void
                )
        });
        if blocked {
            return Err("There are buildings on this street: demolish them first".into());
        }
        // Every building must still reach the entrance from some end of its street.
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
            return Err("It would cut buildings off from the city entrance".into());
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

    /// A village: an avenue from the entrance and a street crossing it, a few
    /// homes, a shop and an office, and a few residents. The rest is free land.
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
        .expect("initial avenue");
        c.build_road(
            P::new(300.0, y0 - 200.0),
            None,
            P::new(300.0, y0 + 200.0),
            crate::roads::KIND_LOCAL,
        )
        .expect("initial street");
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
        // Skips every other lot so the village is not cramped.
        for (k, &kind) in start.iter().enumerate() {
            let b = lots[k * 2];
            c.b_kind[b as usize] = kind as u8;
            c.finish_building(b);
            report.buildings_by_kind[kind as usize] += 1;
        }
        // Initial government grant: it comes from outside the world.
        c.treasury += START_GRANT;
        c.external_net += START_GRANT;
        // The first residents: immigrants from off the map.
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

/// Initial grant for a new city, in cents.
pub const START_GRANT: i64 = 500_000 * 100;
/// Frontage of each lot along the street.
pub const LOT_W_M: f32 = 20.0;
/// Distance from the street axis to the center of the lot.
pub const LOT_OFFSET_M: f32 = 18.0;
/// Minimum distance from the center of a lot to any other street.
pub const LOT_CLEAR_M: f32 = 16.0;
/// Minimum distance between lot centers.
pub const LOT_SEP_M: f32 = 19.0;
/// Gap without lots at each end of a segment (the junctions).
pub const LOT_END_GAP_M: f32 = 8.0;
