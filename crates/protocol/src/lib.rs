//! Messages between server and client. The same crate is compiled for the server and for
//! the wasm client, so the two sides never get out of sync in format.
//!
//! Wire format: postcard (compact binary) inside binary WebSocket messages.

use serde::{Deserialize, Serialize};

pub mod planet;
pub mod terrain;

/// Game time in seconds since the start of the world.
pub type GameTime = u32;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CityInfo {
    pub hex: u32,
    /// Hexagon on the planet (H3 cell, see `planet`).
    pub cell: u64,
    pub name: String,
    /// Side of the land, in meters.
    pub size: f32,
    pub population: u32,
    /// Name of the player who runs it (empty: no owner, view only).
    pub owner: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Trip {
    pub gid: u64,
    pub depart: GameTime,
    pub arrive: GameTime,
    /// Junctions it passes through (indices into `Layout::nodes`). Empty if it goes straight
    /// along the same segment.
    pub path: Vec<u32>,
    /// Origin and destination buildings (indices into `Layout::lots`): the trip starts and
    /// ends at their doors.
    pub from_lot: u32,
    pub to_lot: u32,
    /// Leg on the intercity highway: 1 = leaving, -1 = arriving, 0 = inside.
    pub highway: i8,
    /// Destination city (leaving) or origin city (arriving).
    pub other_hex: u32,
    /// 0 = a resident's car, 1 = truck with goods.
    pub vehicle: u8,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CityStats {
    pub hex: u32,
    pub present: u32,
    pub visitors: u32,
    pub away: u32,
    pub treasury_cents: i64,
    pub sales_cents: i64,
    pub worker: u32,
    /// Population: residents (at home or away).
    pub residents: u32,
    pub free_homes: u32,
    pub free_jobs: u32,
    pub free_school_seats: u32,
    pub unemployed: u32,
    pub immigrants: u32,
    pub emigrants: u32,
    /// Residents who work in another city thanks to the job market.
    pub hired_elsewhere: u32,
    pub income_tax_pct: u8,
    pub sales_tax_pct: u8,
    pub business_tax_pct: u8,
    /// Budget in cents: income, sales, streets, schools, parks, fire,
    /// police, health, business (expenses are negative).
    pub budget_today: [i64; 9],
    pub budget_yesterday: [i64; 9],
    /// Demand, in real people: jobs waiting for a resident because there is no vacant home,
    /// outings without a shop (yesterday) and unemployed people with no job opening.
    pub demand_homes: u32,
    pub demand_shops: u32,
    pub demand_jobs: u32,
    /// Residents with no park within walking distance of home.
    pub demand_parks: u32,
    /// Residents whose home is out of the fire stations' reach.
    pub demand_fire: u32,
    pub fires: u32,
    pub fires_put_out: u32,
    pub buildings_burned: u32,
    /// Residents with no police station / no clinic within reach.
    pub demand_police: u32,
    pub demand_health: u32,
    /// Shop robberies that succeeded and that the police stopped.
    pub crimes: u32,
    pub crimes_stopped: u32,
    /// Residents who fell ill and were treated / stayed home without a doctor.
    pub sick_treated: u32,
    pub sick_untreated: u32,
    /// Trade: units the shops brought from off the map (today or yesterday).
    pub demand_industry: u32,
    /// Units made, sold to residents, received from neighboring cities,
    /// sent to them and imported from off the map (since the city began).
    pub goods_produced: u64,
    pub goods_sold: u64,
    pub goods_from_neighbors: u64,
    pub goods_exported: u64,
    pub goods_imported: u64,
    /// Life cycle (since the city began): births, deaths, new couples and
    /// young people who left the family home.
    pub births: u32,
    pub deaths: u32,
    pub couples: u32,
    pub moved_out: u32,
    /// Residents by age: children, working age and retired.
    pub ages: [u32; 3],
    /// The city is abandoned (its owner stopped playing) and is emptying out.
    pub abandoned: bool,
    /// People who moved in from another city / who moved away to live in another.
    pub moved_in: u32,
    pub moved_away: u32,
    /// What residents choose in their free time (since the city began): home,
    /// dining, shopping, park, tourism, doctor.
    pub choices: [u32; 6],
    /// Average health of the residents present (0-100).
    pub health: u8,
}

/// Building kinds in `Lot::kind` (bit 0x80 = under construction).
pub mod kind {
    pub const RESIDENTIAL: u8 = 0;
    pub const SHOP: u8 = 1;
    pub const OFFICE: u8 = 2;
    pub const SCHOOL: u8 = 3;
    /// Free lot along a street.
    pub const EMPTY: u8 = 4;
    pub const GATEWAY: u8 = 5;
    /// Voided lot (not drawn).
    pub const VOID: u8 = 6;
    pub const PARK: u8 = 7;
    pub const FIRE_STATION: u8 = 8;
    pub const CLINIC: u8 = 9;
    pub const POLICE: u8 = 10;
    /// Factory (industrial zone).
    pub const INDUSTRY: u8 = 11;
    /// On fire right now.
    pub const FIRE: u8 = 0x20;
    /// Status bits (not part of the kind).
    pub const FLAGS: u8 = UNDER_CONSTRUCTION | CLOSING | FIRE;
    pub const UNDER_CONSTRUCTION: u8 = 0x80;
    /// Being demolished: torn down once it is empty.
    pub const CLOSING: u8 = 0x40;
    /// `Edge::kind` of a demolished segment (not drawn).
    pub const DEAD_ROAD: u8 = 255;
}

/// Street segment: quadratic Bézier curve from `a` to `b` with control point `ctrl`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Edge {
    pub a: u32,
    pub b: u32,
    pub ctrl: [f32; 2],
    /// 0 = street, 1 = avenue.
    pub kind: u8,
}

/// Building or lot.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Lot {
    pub pos: [f32; 2],
    /// Facing of the facade, in radians.
    pub rot: f32,
    pub kind: u8,
    /// Segment the door faces (`u32::MAX` if none) and position on its curve (0..1).
    pub edge: u32,
    pub t: f32,
}

/// What a player asks to build. The server decides whether it is possible.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Order {
    /// Street from `from` to `to` (meters). With `ctrl`, a curve with that control point.
    Road {
        from: [f32; 2],
        ctrl: Option<[f32; 2]>,
        to: [f32; 2],
        avenue: bool,
    },
    /// Zone a lot (index into `Layout::lots`) with one of the `kind` types.
    Zone { lot: u32, kind: u8 },
    /// Demolish a building (or cancel its construction).
    DemolishLot { lot: u32 },
    /// Demolish a street segment (index into `Layout::edges`).
    DemolishRoad { edge: u32 },
    /// Set the city's taxes, in percent (0-30).
    SetTaxes { income: u8, sales: u8, business: u8 },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ServerMsg {
    /// On connect: the world's cities and clock.
    Hello {
        cities: Vec<CityInfo>,
        /// Planet seed (land and sea, see `planet::Planet`).
        planet_seed: u64,
        /// Game seconds per real second.
        speed: f32,
        time: GameTime,
    },
    /// Layout of a city: junctions, street segments and lots.
    Layout {
        hex: u32,
        size: f32,
        /// Index of the lot that is the entrance.
        gateway: u32,
        nodes: Vec<[f32; 2]>,
        edges: Vec<Edge>,
        lots: Vec<Lot>,
        /// Neighboring cities, linked by the highway that leaves the entrance.
        neighbors: Vec<u32>,
        /// Layout version: changes (`LayoutDelta`) start from a specific version.
        version: u32,
        /// Terrain (see `terrain::Terrain`): seed, relief and landscape.
        terrain: terrain::Terrain,
    },
    /// Layout changes since version `base`: junctions, segments and lots that are new or
    /// changed, by index (never deleted; demolished ones change kind). If the
    /// client does not have version `base`, it must ask for the full layout with `Watch`.
    LayoutDelta {
        hex: u32,
        base: u32,
        version: u32,
        nodes: Vec<(u32, [f32; 2])>,
        edges: Vec<(u32, Edge)>,
        lots: Vec<(u32, Lot)>,
    },
    /// Reply to an order from this client.
    OrderResult {
        ok: bool,
        message: String,
    },
    /// Trips that start (or are in progress, when starting to watch a city).
    Trips {
        hex: u32,
        trips: Vec<Trip>,
    },
    Clock {
        time: GameTime,
    },
    /// Someone founded a new city.
    CityFounded {
        city: CityInfo,
    },
    Stats {
        cities: Vec<CityStats>,
    },
    /// You logged in (or registered): your name, the key the browser stores
    /// to log back in, and the cities you run.
    Account {
        name: String,
        token: String,
        cities: Vec<u32>,
    },
    /// The stored key is not valid (for example, the world was started over).
    LoginFailed {
        message: String,
    },
    /// A city changed owner (empty: it no longer has one).
    CityOwner {
        hex: u32,
        owner: String,
    },
    /// An abandoned city emptied out and disappeared: its hexagon is
    /// free again.
    CityGone {
        hex: u32,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ClientMsg {
    /// Start watching a city (stops watching the previous one).
    Watch {
        hex: u32,
    },
    Order {
        hex: u32,
        order: Order,
    },
    /// Found a city on a free hexagon (one of those in `planet::Planet::offered`).
    FoundCity {
        cell: u64,
    },
    /// Create an account with this name.
    Register {
        name: String,
    },
    /// Log back in with the key given by `ServerMsg::Account`.
    Login {
        token: String,
    },
    /// Claim a city without an owner.
    ClaimCity {
        hex: u32,
    },
}

pub fn encode<T: Serialize>(m: &T) -> Vec<u8> {
    postcard::to_allocvec(m).expect("serialize")
}

pub fn decode<'a, T: Deserialize<'a>>(b: &'a [u8]) -> Option<T> {
    postcard::from_bytes(b).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let m = ServerMsg::Trips {
            hex: 3,
            trips: vec![Trip {
                gid: 1 << 40,
                depart: 100,
                arrive: 400,
                path: vec![1, 2, 3],
                from_lot: 4,
                to_lot: 5,
                highway: 1,
                other_hex: 2,
                vehicle: 1,
            }],
        };
        assert_eq!(decode::<ServerMsg>(&encode(&m)), Some(m));
    }
}
