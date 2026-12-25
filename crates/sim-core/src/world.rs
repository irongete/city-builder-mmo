//! Several cities spread over workers, with a coordinator.
//!
//! - Each worker is a thread that owns several cities. In production it would be a machine;
//!   here they talk over channels, with the same messages that would go over the network.
//! - Synchronized advance in steps (`step_s`). A trip between cities takes
//!   `INTERCITY_TRAVEL_S`, much longer than a step, so a citizen who leaves during a
//!   step always arrives in a later step: workers never wait for each other
//!   within a step and the result is deterministic.
//! - The coordinator keeps the hexagon → worker directory and routes the transfers.
//! - Moving a city: the source worker releases it as a snapshot, the destination adopts it and
//!   the directory moves to a new epoch. Pending transfers go to the new owner.

use crate::build::Order;
use crate::city::{BuildingKind, City, CityParams, ADULT_AGE, NONE, RETIRE_AGE};
use crate::metrics::{self, measure, Metric as M};
use crate::rng::{hash3, Rng};
use crate::roads::P;
use crate::sim::{CityMsg, MarketOffer, Sim, SimStats, Transfer, TripOut, INTERCITY_TRAVEL_S};
use crate::snapshot;
use crate::time::{GameTime, HOUR};
use protocol::terrain::Landscape;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct WorldParams {
    pub cities: u32,
    pub citizens_per_city: u32,
    pub workers: u32,
    pub seed: u64,
    /// Share of employees who work in a neighboring city.
    pub commute_share: f32,
    pub tourism_chance: f32,
    pub step_s: u32,
    pub congestion_refresh_s: u32,
    /// One in N transfers is sent twice, to prove that nobody is duplicated.
    pub duplicate_every: u32,
    /// How many game seconds between load checks and balancing by the coordinator (0 = never).
    pub rebalance_every_s: u32,
    /// Size variation between cities: 0.5 → between 50% and 150% of `citizens_per_city`.
    pub size_variation: f32,
    /// Keep trips with their route to show them in the client.
    pub record_trips: bool,
    /// Cities start as villages and grow with what the player builds.
    pub small_start: bool,
}

/// What the client needs to draw a city.
#[derive(Clone, Debug)]
pub struct CityLayout {
    pub hex: u32,
    /// Side of the land, in meters.
    pub size: f32,
    /// Building that acts as the gateway.
    pub gateway: u32,
    /// Position of each junction (trips are lists of junctions).
    pub nodes: Vec<P>,
    /// Segments: (junction, junction, curve control point, street kind).
    pub edges: Vec<(u32, u32, P, u8)>,
    /// Buildings and lots, by id: (center, orientation, kind with 0x80 if under construction,
    /// segment the door faces or `NONE`, position of the door on that segment).
    pub lots: Vec<(P, f32, u8, u32, f32)>,
    /// Neighboring cities, linked by the highway that leaves from the entrance.
    pub neighbors: Vec<u32>,
    pub terrain: protocol::terrain::Terrain,
}

pub const KIND_UNDER_CONSTRUCTION: u8 = 0x80;
/// Bit of `CityLayout::lots`: being demolished (waiting to be empty).
pub const KIND_CLOSING: u8 = 0x40;
pub const KIND_FIRE: u8 = 0x20;

impl WorldParams {
    pub fn city_size(&self, hex: u32) -> u32 {
        let frac = (hash3(self.seed, hex as u64, 0x512E) % 1000) as f32 / 999.0;
        let f = 1.0 - self.size_variation + 2.0 * self.size_variation * frac;
        ((self.citizens_per_city as f32) * f).max(1000.0) as u32
    }
}

/// Neighboring cities of `hex`: those at `planet::NEIGHBOR_DIST` hexagons or less.
pub fn neighbors(hex: u32, cells: &[u64]) -> Vec<u32> {
    let all: Vec<(u32, u64)> = cells
        .iter()
        .enumerate()
        .map(|(h, &c)| (h as u32, c))
        .collect();
    protocol::planet::neighbors(hex, &all)
}

enum Cmd {
    Adopt {
        sim: Box<Sim>,
    },
    AdoptSnapshot {
        data: Vec<u8>,
        neighbors: Vec<u32>,
        tourism: f32,
        refresh: u32,
        stats: SimStats,
        record_trips: bool,
    },
    Step {
        until: GameTime,
        inbox: Vec<Transfer>,
        msgs: Vec<CityMsg>,
    },
    Market,
    SetNeighbors {
        hex: u32,
        neighbors: Vec<u32>,
    },
    Release {
        hex: u32,
    },
    Layout {
        hex: u32,
    },
    Report,
    /// Snapshot of all its cities, without releasing them.
    Save,
    Order {
        hex: u32,
        order: Order,
    },
    Stop,
}

pub struct CityReport {
    pub hex: u32,
    pub fingerprint: u64,
    pub money: i64,
    pub treasury: i64,
    pub present: usize,
    pub residents: usize,
    pub visitors: usize,
    pub away: usize,
    pub free_homes: u64,
    pub free_jobs: u64,
    pub free_school_seats: u64,
    /// Working-age adults, present, without a job.
    pub unemployed: u32,
    pub stats: SimStats,
    pub cch_refresh_avg: Duration,
    pub budget: crate::city::Budget,
    /// Cash of businesses by kind (homes, shops, offices, schools) and savings
    /// of the residents present, in cents.
    pub cash_by_kind: [i64; 4],
    pub citizen_money: i64,
    /// See `protocol::CityStats`.
    pub demand_homes: u32,
    pub demand_shops: u32,
    pub demand_jobs: u32,
    pub demand_parks: u32,
    /// Residents whose home is out of reach of the firefighters.
    pub demand_fire: u32,
    /// Residents whose home is out of reach of a police station / a clinic.
    pub demand_police: u32,
    pub demand_health: u32,
    /// Units the shops have had to bring from off the map (today or yesterday, the
    /// larger): what the city's industry could produce.
    pub demand_industry: u32,
    /// Residents by age: children (< 18), working age and retired.
    pub ages: [u32; 3],
    /// Homes whose household counter does not match the families living in them
    /// (must be 0; see `life::home_mismatches`).
    pub home_mismatch: u32,
    pub abandoned: bool,
    /// Average health of the residents present (0-100).
    pub health: u8,
}

enum Reply {
    Adopted {
        load: snapshot::LoadReport,
    },
    Stepped {
        outbox: Vec<Transfer>,
        busy: Duration,
        /// CPU time of each city in this step: the load the coordinator uses.
        city_busy: Vec<(u32, Duration)>,
        trips: Vec<(u32, TripOut)>,
        /// Cities whose layout has changed.
        dirty: Vec<u32>,
        msgs: Vec<CityMsg>,
    },
    Market(Vec<(MarketOffer, i64)>),
    Layout(CityLayout),
    OrderResult(Result<String, String>),
    Released {
        data: Vec<u8>,
        stats: SimStats,
        save: snapshot::SnapshotReport,
    },
    Report(Vec<CityReport>),
    Saved(Vec<(u32, Vec<u8>, SimStats)>),
}

fn seats(c: &City, kind: BuildingKind) -> u64 {
    (0..c.num_buildings())
        .filter(|&b| c.b_kind[b] == kind as u8)
        .map(|b| c.b_capacity[b].saturating_sub(c.b_used[b]) as u64)
        .sum()
}

fn worker_loop(rx: Receiver<Cmd>, tx: Sender<Reply>) {
    let mut sims: HashMap<u32, Sim> = HashMap::new();
    for cmd in rx {
        let metric = match &cmd {
            Cmd::Step { .. } => Some(M::WorkerStep),
            Cmd::Market => Some(M::WorkerMarket),
            Cmd::Report => Some(M::WorkerReport),
            Cmd::Layout { .. } => Some(M::WorkerLayout),
            Cmd::Order { .. } => Some(M::WorkerCommand),
            Cmd::Release { .. } => Some(M::WorkerRelease),
            Cmd::AdoptSnapshot { .. } => Some(M::WorkerAdopt),
            Cmd::Save => Some(M::WorkerSave),
            _ => None,
        };
        let guard = metric.map(measure);
        match cmd {
            Cmd::Adopt { sim } => {
                sims.insert(sim.city.hex, *sim);
            }
            Cmd::AdoptSnapshot {
                data,
                neighbors,
                tourism,
                refresh,
                stats,
                record_trips,
            } => {
                let (city, now, load) = snapshot::load(&data);
                let hex = city.hex;
                let mut sim = Sim::resume(city, now, refresh);
                sim.record_trips = record_trips;
                sim.neighbors = neighbors;
                sim.tourism_chance = tourism;
                sim.stats = stats;
                sims.insert(hex, sim);
                tx.send(Reply::Adopted { load }).unwrap();
            }
            Cmd::Step { until, inbox, msgs } => {
                let t0 = Instant::now();
                let mut by_hex: HashMap<u32, Vec<Transfer>> = HashMap::new();
                for tr in inbox {
                    by_hex.entry(tr.to_hex).or_default().push(tr);
                }
                let mut msgs_by_hex: HashMap<u32, Vec<CityMsg>> = HashMap::new();
                for m in msgs {
                    msgs_by_hex.entry(m.to_hex()).or_default().push(m);
                }
                let mut msgs_out = Vec::new();
                let mut outbox = Vec::new();
                let mut hexes: Vec<u32> = sims.keys().copied().collect();
                hexes.sort_unstable();
                let mut city_busy = Vec::with_capacity(hexes.len());
                let mut trips = Vec::new();
                let mut dirty = Vec::new();
                for hex in hexes {
                    let tc = Instant::now();
                    let _m = measure(M::CityStep);
                    let sim = sims.get_mut(&hex).unwrap();
                    if let Some(v) = msgs_by_hex.remove(&hex) {
                        sim.deliver_msgs(v);
                    }
                    if let Some(v) = by_hex.remove(&hex) {
                        sim.deliver(v);
                    }
                    sim.run_until(until);
                    outbox.append(&mut sim.outbox);
                    msgs_out.append(&mut sim.msg_out);
                    trips.extend(sim.trips_out.drain(..).map(|t| (hex, t)));
                    if std::mem::take(&mut sim.layout_dirty) {
                        dirty.push(hex);
                    }
                    city_busy.push((hex, tc.elapsed()));
                }
                assert!(
                    by_hex.is_empty(),
                    "transfer sent to a worker that does not have that city"
                );
                tx.send(Reply::Stepped {
                    outbox,
                    busy: t0.elapsed(),
                    city_busy,
                    trips,
                    dirty,
                    msgs: msgs_out,
                })
                .unwrap();
            }
            Cmd::Market => {
                let mut v: Vec<(MarketOffer, i64)> = sims
                    .values_mut()
                    .map(|s| (s.market_offer(), s.take_services_export()))
                    .collect();
                v.sort_by_key(|o| o.0.hex);
                tx.send(Reply::Market(v)).unwrap();
            }
            Cmd::SetNeighbors { hex, neighbors } => {
                if let Some(sim) = sims.get_mut(&hex) {
                    sim.neighbors = neighbors.clone();
                    // The layout includes the neighbors (the exit highway).
                    sim.layout_dirty = true;
                }
            }
            Cmd::Release { hex } => {
                let sim = sims.remove(&hex).expect("city is not on this worker");
                let (data, save) = snapshot::save(&sim.city, sim.now());
                tx.send(Reply::Released {
                    data,
                    stats: sim.stats.clone(),
                    save,
                })
                .unwrap();
            }
            Cmd::Layout { hex } => {
                let c = &sims[&hex].city;
                let r = &c.roads;
                let mut kinds = c.b_kind.clone();
                for &(_, b) in &c.pending_builds {
                    kinds[b as usize] |= KIND_UNDER_CONSTRUCTION;
                }
                for &b in &c.closing {
                    kinds[b as usize] |= KIND_CLOSING;
                }
                for &(b, _, _) in &c.fires {
                    kinds[b as usize] |= KIND_FIRE;
                }
                tx.send(Reply::Layout(CityLayout {
                    hex,
                    size: c.size,
                    gateway: c.gateway,
                    nodes: r.node_pos.clone(),
                    edges: (0..r.num_edges())
                        .map(|e| (r.edge_a[e], r.edge_b[e], r.edge_ctrl[e], r.edge_kind[e]))
                        .collect(),
                    lots: (0..c.num_buildings())
                        .map(|b| (c.b_pos[b], c.b_rot[b], kinds[b], c.b_edge[b], c.b_t[b]))
                        .collect(),
                    neighbors: sims[&hex].neighbors.clone(),
                    terrain: c.terrain(),
                }))
                .unwrap();
            }
            Cmd::Order { hex, order } => {
                let r = sims
                    .get_mut(&hex)
                    .expect("city is not on this worker")
                    .apply_order(&order);
                tx.send(Reply::OrderResult(r)).unwrap();
            }
            Cmd::Report => {
                let mut v: Vec<CityReport> = sims
                    .values()
                    .map(|s| {
                        let c = &s.city;
                        let rs = &c.roads.stats;
                        let free_homes = seats(c, BuildingKind::Residential);
                        let free_jobs = seats(c, BuildingKind::Shop)
                            + seats(c, BuildingKind::Office)
                            + seats(c, BuildingKind::FireStation)
                            + seats(c, BuildingKind::Clinic)
                            + seats(c, BuildingKind::PoliceStation)
                            + seats(c, BuildingKind::Factory);
                        let unemployed = (0..c.num_citizens())
                            .filter(|&i| {
                                c.c_flags[i] == 0
                                    && c.c_job[i] == NONE
                                    && (ADULT_AGE..RETIRE_AGE).contains(&c.c_age[i])
                            })
                            .count() as u32;
                        CityReport {
                            hex: c.hex,
                            fingerprint: snapshot::fingerprint(c),
                            money: c.ledger_money(),
                            treasury: c.treasury,
                            present: c.present(),
                            residents: c
                                .c_flags
                                .iter()
                                .filter(|&&f| {
                                    f & crate::city::FLAG_VISITOR == 0
                                        && f & crate::city::FLAG_FREE == 0
                                })
                                .count(),
                            visitors: c.visitors(),
                            away: c.away(),
                            free_homes,
                            free_jobs,
                            free_school_seats: seats(c, BuildingKind::School),
                            unemployed,
                            stats: s.stats.clone(),
                            cch_refresh_avg: rs.refresh_total / rs.refreshes.max(1),
                            budget: c.budget.clone(),
                            cash_by_kind: {
                                let mut k = [0i64; 4];
                                for b in 0..c.num_buildings() {
                                    if (c.b_kind[b] as usize) < 4 {
                                        k[c.b_kind[b] as usize] += c.b_cash[b];
                                    }
                                }
                                k
                            },
                            citizen_money: c.c_money.iter().sum(),
                            demand_homes: if free_homes == 0 {
                                (free_jobs + c.jobs_nearby as u64) as u32
                            } else {
                                0
                            },
                            demand_shops: c.budget.unmet_leisure[0].max(c.budget.unmet_leisure[1]),
                            demand_jobs: unemployed.saturating_sub(free_jobs as u32),
                            demand_fire: uncovered(c, |b| c.fire_station_near(b) != NONE),
                            demand_police: uncovered(c, |b| c.police_near(b) != NONE),
                            demand_health: uncovered(c, |b| c.clinic_near(b, true) != NONE),
                            demand_industry: c.goods.imported[0].max(c.goods.imported[1]),
                            home_mismatch: crate::life::home_mismatches(c),
                            abandoned: c.abandoned_at != NONE,
                            health: {
                                let (mut sum, mut n) = (0u64, 0u64);
                                for i in 0..c.num_citizens() {
                                    if c.c_flags[i] == 0 {
                                        sum += c.health(i) as u64;
                                        n += 1;
                                    }
                                }
                                (sum * 100 / (255 * n.max(1))) as u8
                            },
                            ages: {
                                let mut a = [0u32; 3];
                                for i in 0..c.num_citizens() {
                                    let f = c.c_flags[i];
                                    if f & (crate::city::FLAG_VISITOR | crate::city::FLAG_FREE) == 0
                                    {
                                        let age = c.c_age[i];
                                        a[if age < ADULT_AGE {
                                            0
                                        } else if age < RETIRE_AGE {
                                            1
                                        } else {
                                            2
                                        }] += 1;
                                    }
                                }
                                a
                            },
                            demand_parks: {
                                let near: Vec<bool> = (0..c.num_buildings() as u32)
                                    .map(|b| {
                                        c.b_kind[b as usize] == BuildingKind::Residential as u8
                                            && c.has_park_near(b)
                                    })
                                    .collect();
                                (0..c.num_citizens())
                                    .filter(|&i| {
                                        c.c_flags[i] & crate::city::FLAG_VISITOR == 0
                                            && c.c_flags[i] & crate::city::FLAG_FREE == 0
                                            && c.c_home_hex[i] == c.hex
                                            && (c.c_home[i] as usize) < near.len()
                                            && !near[c.c_home[i] as usize]
                                    })
                                    .count() as u32
                            },
                        }
                    })
                    .collect();
                v.sort_by_key(|r| r.hex);
                tx.send(Reply::Report(v)).unwrap();
            }
            Cmd::Save => {
                let mut v: Vec<(u32, Vec<u8>, SimStats)> = sims
                    .iter()
                    .map(|(&h, s)| (h, snapshot::save(&s.city, s.now()).0, s.stats.clone()))
                    .collect();
                v.sort_by_key(|x| x.0);
                tx.send(Reply::Saved(v)).unwrap();
            }
            Cmd::Stop => break,
        }
        drop(guard);
        metrics::flush();
    }
}

struct WorkerHandle {
    tx: Sender<Cmd>,
    rx: Receiver<Reply>,
    join: Option<JoinHandle<()>>,
}

pub struct MigrationReport {
    pub hex: u32,
    pub from: u32,
    pub to: u32,
    pub at: GameTime,
    pub save: snapshot::SnapshotReport,
    pub load: snapshot::LoadReport,
    pub total: Duration,
    pub in_flight_rerouted: usize,
}

pub struct World {
    pub params: WorldParams,
    pub planet: protocol::planet::Planet,
    /// Hexagon (H3 cell) of each city, by city id.
    pub cells: Vec<u64>,
    workers: Vec<WorkerHandle>,
    /// Directory: hexagon → worker, and epoch (goes up with each migration).
    pub directory: HashMap<u32, (u32, u64)>,
    /// Transfers waiting to be delivered in the next step.
    in_flight: Vec<Transfer>,
    /// Messages between cities waiting to be delivered in the next step.
    msgs_in_flight: Vec<CityMsg>,
    /// Payments for services from one city's shops to another's offices (cents).
    pub services_between_cities: i64,
    /// Hires proposed by the intercity job market.
    pub market_proposals: u64,
    pub now: GameTime,
    pub initial_money: i64,
    pub total_population: usize,
    pub step_busy_max: Vec<Duration>,
    pub steps: u64,
    pub duplicates_injected: u64,
    pub transfers_routed: u64,
    pub wall: Duration,
    pub migrations: Vec<MigrationReport>,
    pub gen_time: Duration,
    pub cross_jobs: usize,
    /// CPU accumulated per city since the last balancing.
    pub city_cost: HashMap<u32, f64>,
    last_rebalance: GameTime,
    pub rebalances: Vec<RebalanceReport>,
    /// Trips recorded since the last collection (if `record_trips`).
    pub trips: Vec<(u32, TripOut)>,
    /// Cities whose layout has changed since the last collection.
    pub dirty_layouts: Vec<u32>,
    /// Abandoned cities still emptying out (derived from the cities).
    pub abandoned: HashSet<u32>,
    /// Cities deleted since the last collection (their hexagon becomes free).
    pub destroyed: Vec<u32>,
}

pub struct RebalanceReport {
    pub at: GameTime,
    /// Load of the busiest worker divided by the average, before and after.
    pub imbalance_before: f64,
    pub imbalance_after: f64,
    pub moves: Vec<(u32, u32, u32)>,
}

fn spawn_workers(n: u32) -> Vec<WorkerHandle> {
    let mut workers = Vec::new();
    for _ in 0..n {
        let (ctx, crx) = channel();
        let (rtx, rrx) = channel();
        let join = std::thread::spawn(move || worker_loop(crx, rtx));
        workers.push(WorkerHandle {
            tx: ctx,
            rx: rrx,
            join: Some(join),
        });
    }
    workers
}

/// Residents of `c` whose home does not meet `covered` (for example, no firefighters nearby).
fn uncovered(c: &City, covered: impl Fn(u32) -> bool) -> u32 {
    let ok: Vec<bool> = (0..c.num_buildings() as u32)
        .map(|b| c.b_kind[b as usize] == BuildingKind::Residential as u8 && covered(b))
        .collect();
    (0..c.num_citizens())
        .filter(|&i| {
            c.c_flags[i] == 0
                && c.c_home_hex[i] == c.hex
                && (c.c_home[i] as usize) < ok.len()
                && !ok[c.c_home[i] as usize]
        })
        .count() as u32
}

impl World {
    /// The whole world in binary (see `save`). Called between two steps.
    pub fn save(&self) -> Vec<u8> {
        use crate::save::*;
        let _m = measure(M::WorldSave);
        let mut w = W::default();
        w.0.extend_from_slice(WORLD_MAGIC);
        w.u64(self.params.seed);
        w.u32(self.now);
        w.i64(self.initial_money);
        w.u64(self.total_population as u64);
        w.i64(self.services_between_cities);
        w.u32(self.cells.len() as u32);
        for &c in &self.cells {
            w.u64(c);
        }
        w.u32(self.in_flight.len() as u32);
        for t in &self.in_flight {
            put_transfer(&mut w, t);
        }
        w.u32(self.msgs_in_flight.len() as u32);
        for m in &self.msgs_in_flight {
            put_msg(&mut w, m);
        }
        for wk in &self.workers {
            wk.tx.send(Cmd::Save).unwrap();
        }
        let mut cities = Vec::new();
        for wk in &self.workers {
            match wk.rx.recv().unwrap() {
                Reply::Saved(v) => cities.extend(v),
                _ => unreachable!(),
            }
        }
        cities.sort_by_key(|c| c.0);
        w.u32(cities.len() as u32);
        for (hex, data, stats) in &cities {
            w.u32(*hex);
            w.bytes(data);
            put_stats(&mut w, stats);
        }
        w.0
    }

    /// Loads a world saved with `save`. Of the parameters, the simulation ones are used
    /// (workers, sightseeing...); the seed, the clock and the cities come from the file.
    pub fn load(mut p: WorldParams, data: &[u8]) -> Result<Self, String> {
        use crate::save::*;
        let t0 = Instant::now();
        let version = match data.get(..8) {
            Some(m) if m == WORLD_MAGIC => 2,
            Some(m) if m == WORLD_MAGIC_V1 => 1,
            _ => return Err("not a world file (or from another version)".into()),
        };
        let mut r = R::new(&data[8..]);
        p.seed = r.u64()?;
        let now = r.u32()?;
        let initial_money = r.i64()?;
        let total_population = r.u64()? as usize;
        let services_between_cities = r.i64()?;
        let n = r.u32()? as usize;
        let mut cells = Vec::with_capacity(n);
        for _ in 0..n {
            cells.push(r.u64()?);
        }
        p.cities = n as u32;
        let nt = r.u32()? as usize;
        let mut in_flight = Vec::with_capacity(nt);
        for _ in 0..nt {
            in_flight.push(get_transfer(&mut r)?);
        }
        let nm = r.u32()? as usize;
        let mut msgs_in_flight = Vec::with_capacity(nm);
        for _ in 0..nm {
            msgs_in_flight.push(get_msg(&mut r)?);
        }
        let nc = r.u32()? as usize;
        if nc > n {
            return Err(format!("{nc} cities saved but {n} hexagons"));
        }
        let workers = spawn_workers(p.workers);
        let mut directory = HashMap::new();
        for _ in 0..nc {
            let hex = r.u32()?;
            let snap = r.bytes()?.to_vec();
            let stats = get_stats(&mut r, version)?;
            let w = hex % p.workers;
            workers[w as usize]
                .tx
                .send(Cmd::AdoptSnapshot {
                    data: snap,
                    neighbors: neighbors(hex, &cells),
                    tourism: p.tourism_chance,
                    refresh: p.congestion_refresh_s,
                    stats,
                    record_trips: p.record_trips,
                })
                .unwrap();
            match workers[w as usize].rx.recv().unwrap() {
                Reply::Adopted { .. } => {}
                _ => unreachable!(),
            }
            directory.insert(hex, (w, 0));
        }
        let mut world = World {
            planet: protocol::planet::Planet::new(p.seed),
            params: p,
            cells,
            workers,
            directory,
            in_flight,
            msgs_in_flight,
            services_between_cities,
            market_proposals: 0,
            now,
            initial_money,
            total_population,
            step_busy_max: Vec::new(),
            steps: 0,
            duplicates_injected: 0,
            transfers_routed: 0,
            wall: Duration::ZERO,
            migrations: Vec::new(),
            gen_time: t0.elapsed(),
            cross_jobs: 0,
            city_cost: HashMap::new(),
            last_rebalance: now,
            rebalances: Vec::new(),
            trips: Vec::new(),
            dirty_layouts: Vec::new(),
            abandoned: HashSet::new(),
            destroyed: Vec::new(),
        };
        // Abandoned cities still emptying out: kept off the neighbor lists.
        world.abandoned = world
            .report()
            .iter()
            .filter(|r| r.abandoned)
            .map(|r| r.hex)
            .collect();
        if !world.abandoned.is_empty() {
            let all: Vec<u32> = world.directory.keys().copied().collect();
            world.refresh_neighbors(&all);
        }
        Ok(world)
    }

    pub fn new(p: WorldParams) -> Self {
        assert!(
            p.step_s < INTERCITY_TRAVEL_S,
            "the step must be shorter than the trip between cities"
        );
        let t0 = Instant::now();
        let planet = protocol::planet::Planet::new(p.seed);
        let cells = planet.initial_cells(p.cities);
        // Generate the cities in parallel.
        let mut cities: Vec<City> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..p.cities)
                .map(|hex| {
                    let cp = CityParams {
                        citizens: p.city_size(hex),
                        seed: p.seed,
                        hex,
                        small: p.small_start,
                        landscape: Landscape::of_cell_id(&planet, cells[hex as usize]),
                    };
                    s.spawn(move || City::generate(&cp).0)
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        // Intercity job market: some of the employees swap jobs with someone
        // from the neighboring city. The jobs are still the same real ones.
        let mut cross_jobs = 0;
        if p.cities > 1 {
            let mut rng = Rng::new(hash3(p.seed, 0xC0FFEE, 0));
            for a in 0..p.cities as usize {
                // With the next neighbor (by id); the last one has none.
                let Some(b) = neighbors(a as u32, &cells)
                    .into_iter()
                    .find(|&b| b as usize > a)
                    .map(|b| b as usize)
                else {
                    continue;
                };
                let pick = |c: &City, rng: &mut Rng| -> Vec<usize> {
                    let mut v: Vec<usize> = (0..c.num_citizens())
                        .filter(|&i| {
                            (ADULT_AGE..RETIRE_AGE).contains(&c.c_age[i])
                                && c.c_job[i] != NONE
                                && c.c_job_hex[i] == c.hex
                        })
                        .collect();
                    for i in (1..v.len()).rev() {
                        let j = rng.below(i as u32 + 1) as usize;
                        v.swap(i, j);
                    }
                    v
                };
                let va = pick(&cities[a], &mut rng);
                let vb = pick(&cities[b], &mut rng);
                // Each pair of neighbors provides half of each city's quota.
                let k = ((va.len().min(vb.len()) as f32) * p.commute_share / 2.0) as usize;
                for n in 0..k {
                    let (ia, ib) = (va[n], vb[n]);
                    let (ja, jb) = (cities[a].c_job[ia], cities[b].c_job[ib]);
                    let (ha, hb) = (cities[a].hex, cities[b].hex);
                    cities[a].c_job[ia] = jb;
                    cities[a].c_job_hex[ia] = hb;
                    cities[b].c_job[ib] = ja;
                    cities[b].c_job_hex[ib] = ha;
                }
                cross_jobs += 2 * k;
            }
        }
        let initial_money = cities.iter().map(|c| c.ledger_money()).sum();
        let total_population = cities.iter().map(|c| c.num_citizens()).sum();
        let gen_time = t0.elapsed();

        let workers = spawn_workers(p.workers);
        let mut directory = HashMap::new();
        for city in cities {
            let hex = city.hex;
            let w = hex % p.workers;
            let mut sim = Sim::new(city, 0, p.congestion_refresh_s);
            sim.neighbors = neighbors(hex, &cells);
            sim.tourism_chance = p.tourism_chance;
            sim.record_trips = p.record_trips;
            workers[w as usize]
                .tx
                .send(Cmd::Adopt { sim: Box::new(sim) })
                .unwrap();
            directory.insert(hex, (w, 0));
        }
        World {
            params: p,
            planet,
            cells,
            workers,
            directory,
            in_flight: Vec::new(),
            msgs_in_flight: Vec::new(),
            services_between_cities: 0,
            market_proposals: 0,
            now: 0,
            initial_money,
            total_population,
            step_busy_max: Vec::new(),
            steps: 0,
            duplicates_injected: 0,
            transfers_routed: 0,
            wall: Duration::ZERO,
            migrations: Vec::new(),
            gen_time,
            cross_jobs,
            city_cost: HashMap::new(),
            last_rebalance: 0,
            rebalances: Vec::new(),
            trips: Vec::new(),
            dirty_layouts: Vec::new(),
            abandoned: HashSet::new(),
            destroyed: Vec::new(),
        }
    }

    /// Advances one step: all workers in parallel, and then the transfers are routed.
    pub fn step(&mut self) {
        self.step_inner();
        // This thread's timings go to the global table (the workers already do it).
        metrics::flush();
    }

    fn step_inner(&mut self) {
        let _m = measure(M::WorldStep);
        let t0 = Instant::now();
        let dispatch = measure(M::WorldDispatch);
        let until = self.now + self.params.step_s;
        let mut inboxes: Vec<Vec<Transfer>> = (0..self.workers.len()).map(|_| Vec::new()).collect();
        for mut tr in std::mem::take(&mut self.in_flight) {
            if !self.directory.contains_key(&tr.to_hex) {
                // They were going to a city that no longer exists: back home (without that job).
                let r = &mut tr.record;
                if r.job_hex == tr.to_hex {
                    r.job = NONE;
                    r.job_hex = r.home_hex;
                }
                r.purpose = crate::sim::Purpose::Home as u8;
                r.dest_hex = r.home_hex;
                tr.to_hex = r.home_hex;
                if !self.directory.contains_key(&tr.to_hex) {
                    self.initial_money -= tr.record.money;
                    continue;
                }
            }
            let (w, _) = self.directory[&tr.to_hex];
            inboxes[w as usize].push(tr);
        }
        let mut msg_boxes: Vec<Vec<CityMsg>> =
            (0..self.workers.len()).map(|_| Vec::new()).collect();
        for m in self.msgs_in_flight.drain(..) {
            if let Some(&(w, _)) = self.directory.get(&m.to_hex()) {
                msg_boxes[w as usize].push(m);
            } else {
                // To a city that no longer exists: any money it carried leaves the world.
                self.initial_money -= m.money();
            }
        }
        drop(dispatch);
        let wait = measure(M::WorldWaitWorkers);
        for ((w, inbox), msgs) in inboxes.into_iter().enumerate().zip(msg_boxes) {
            self.workers[w]
                .tx
                .send(Cmd::Step { until, inbox, msgs })
                .unwrap();
        }
        let mut busy_max = Duration::ZERO;
        let mut out = Vec::new();
        for (wi, w) in self.workers.iter().enumerate() {
            match w.rx.recv().unwrap() {
                Reply::Stepped {
                    mut outbox,
                    busy,
                    city_busy,
                    trips,
                    dirty,
                    msgs,
                } => {
                    self.msgs_in_flight.extend(msgs);
                    self.trips.extend(trips);
                    self.dirty_layouts.extend(dirty);
                    busy_max = busy_max.max(busy);
                    out.append(&mut outbox);
                    if metrics::ENABLED {
                        metrics::add(
                            "sim_worker_busy_seconds_total",
                            "CPU time each worker spends simulating its cities.",
                            format!("worker=\"{wi}\""),
                            busy.as_secs_f64(),
                        );
                    }
                    for (hex, d) in city_busy {
                        *self.city_cost.entry(hex).or_default() += d.as_secs_f64();
                        if metrics::ENABLED {
                            metrics::add(
                                "sim_city_seconds_total",
                                "CPU time it takes to simulate each city.",
                                format!("hex=\"{hex}\""),
                                d.as_secs_f64(),
                            );
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
        drop(wait);
        let collect = measure(M::WorldCollect);
        // Robustness test: some transfers arrive twice, as in a network with
        // retries. The destination must discard the duplicate.
        if self.params.duplicate_every > 0 {
            let mut dups = Vec::new();
            for tr in &out {
                if hash3(tr.record.gid, tr.record.seq as u64, 7)
                    % self.params.duplicate_every as u64
                    == 0
                {
                    dups.push(tr.clone());
                }
            }
            self.duplicates_injected += dups.len() as u64;
            out.extend(dups);
        }
        self.transfers_routed += out.len() as u64;
        self.in_flight = out;
        self.now = until;
        self.steps += 1;
        self.step_busy_max.push(busy_max);
        self.wall += t0.elapsed();
        drop(collect);
        if self.now % HOUR == 0 && self.params.cities > 1 {
            self.job_market();
        }
        if self.now % HOUR == 0 && !self.abandoned.is_empty() {
            self.destroy_empty();
        }
        let every = self.params.rebalance_every_s;
        if every > 0 && self.now - self.last_rebalance >= every {
            self.rebalance();
            self.last_rebalance = self.now;
            self.city_cost.clear();
        }
    }

    /// Job market between neighboring cities, every game hour: each unemployed person is
    /// offered a real opening in a neighbor. The job's city reserves it if it is still
    /// open and tells the person's city, which hires them (or returns it if no longer needed).
    fn job_market(&mut self) {
        let _m = measure(M::WorldJobMarket);
        for w in &self.workers {
            w.tx.send(Cmd::Market).unwrap();
        }
        let mut both: Vec<(MarketOffer, i64)> = Vec::new();
        for w in &self.workers {
            match w.rx.recv().unwrap() {
                Reply::Market(v) => both.extend(v),
                _ => unreachable!(),
            }
        }
        both.sort_by_key(|o| o.0.hex);
        let (mut offers, exports): (Vec<MarketOffer>, Vec<i64>) = both.into_iter().unzip();
        // An abandoned city offers nothing and seeks no work outside: it is emptying out.
        for o in offers.iter_mut().filter(|o| o.abandoned) {
            o.unemployed.clear();
            o.seats.clear();
            o.office_jobs = 0;
            o.goods_supply = [0; 3];
            o.free_homes = 0;
        }
        // Services: a city without offices pays the neighbor with the most office jobs.
        // If there is none, the money goes back to its city and waits for the next hour.
        for (a, &cents) in exports.iter().enumerate() {
            if cents == 0 {
                continue;
            }
            let hex = offers[a].hex;
            let best = self
                .nbs(hex)
                .iter()
                .filter_map(|h| offers.iter().find(|o| o.hex == *h))
                .filter(|o| o.office_jobs > 0)
                .max_by_key(|o| (o.office_jobs, std::cmp::Reverse(o.hex)))
                .map(|o| o.hex)
                .unwrap_or(hex);
            if best != hex {
                self.services_between_cities += cents;
            }
            self.msgs_in_flight.push(CityMsg::ServicePayment {
                to_hex: best,
                from_hex: hex,
                cents,
            });
        }
        let idx: HashMap<u32, usize> = offers.iter().enumerate().map(|(i, o)| (o.hex, i)).collect();
        // Jobs left in each city, in order.
        let mut seats: Vec<Vec<(u32, u32)>> = offers.iter().map(|o| o.seats.clone()).collect();
        for a in 0..offers.len() {
            let hex = offers[a].hex;
            let nbs: Vec<usize> = self
                .nbs(hex)
                .iter()
                .filter_map(|h| idx.get(h).copied())
                .collect();
            if nbs.is_empty() {
                continue;
            }
            let mut k = 0;
            for &gid in &offers[a].unemployed {
                // Taking turns among the neighbors that still have jobs.
                let mut placed = false;
                for step in 0..nbs.len() {
                    let b = nbs[(k + step) % nbs.len()];
                    if let Some(seat) = seats[b].iter_mut().find(|s| s.1 > 0) {
                        seat.1 -= 1;
                        self.msgs_in_flight.push(CityMsg::ReserveSeat {
                            to_hex: offers[b].hex,
                            building: seat.0,
                            gid,
                            home_hex: hex,
                        });
                        self.market_proposals += 1;
                        placed = true;
                        k += step + 1;
                        break;
                    }
                }
                if !placed {
                    break;
                }
            }
        }
        // Products: each city is told which neighbor has the most stock of each one.
        for o in &offers {
            let mut sources = [(o.hex, 0u32); 3];
            for h in self.nbs(o.hex) {
                if let Some(&b) = idx.get(&h) {
                    for (p, src) in sources.iter_mut().enumerate() {
                        let units = offers[b].goods_supply[p];
                        if units > src.1 {
                            *src = (h, units);
                        }
                    }
                }
            }
            self.msgs_in_flight.push(CityMsg::GoodsNearby {
                to_hex: o.hex,
                sources,
            });
        }
        // Neighbor with the most vacant homes: where families left without a home move
        // to (for example, from an abandoned city).
        for o in &offers {
            let best = self
                .nbs(o.hex)
                .iter()
                .filter_map(|h| idx.get(h))
                .map(|&b| (offers[b].free_homes, std::cmp::Reverse(offers[b].hex)))
                .max();
            let (free, hex) = match best {
                Some((f, std::cmp::Reverse(h))) if f > 0 => (f, h),
                _ => (0, NONE),
            };
            self.msgs_in_flight.push(CityMsg::HomesNearby {
                to_hex: o.hex,
                hex,
                free,
            });
        }
        // Vacant homes of each neighbor: whoever works in one can move there.
        for o in &offers {
            let homes: Vec<(u32, u32)> = self
                .nbs(o.hex)
                .iter()
                .filter_map(|h| idx.get(h))
                .map(|&b| (offers[b].hex, offers[b].free_homes))
                .filter(|&(_, n)| n > 0)
                .collect();
            self.msgs_in_flight.push(CityMsg::HomesIn {
                to_hex: o.hex,
                homes,
            });
        }
        // How many jobs are left near each city: used to let immigrants come
        // even if there is no work in their city.
        for o in &offers {
            let free: u32 = self
                .nbs(o.hex)
                .iter()
                .filter_map(|h| idx.get(h))
                .map(|&b| seats[b].iter().map(|s| s.1).sum::<u32>())
                .sum();
            self.msgs_in_flight.push(CityMsg::JobsNearby {
                to_hex: o.hex,
                free,
            });
        }
    }

    fn worker_loads(&self) -> Vec<f64> {
        let mut loads = vec![0.0; self.workers.len()];
        for (hex, &(w, _)) in &self.directory {
            loads[w as usize] += self.city_cost.get(hex).copied().unwrap_or(0.0);
        }
        loads
    }

    /// Balancing by measured load: moves cities from the busiest worker to the least busy
    /// as long as that lowers the maximum load noticeably.
    pub fn rebalance(&mut self) {
        let _m = measure(M::WorldRebalance);
        let before = self.worker_loads();
        let total: f64 = before.iter().sum();
        if total <= 0.0 || self.workers.len() < 2 {
            return;
        }
        let avg = total / before.len() as f64;
        let mut loads = before.clone();
        let mut assign: HashMap<u32, u32> =
            self.directory.iter().map(|(&h, &(w, _))| (h, w)).collect();
        let mut moves = Vec::new();
        for _ in 0..self.workers.len() {
            let (hi, &hl) = loads
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap();
            let (lo, &ll) = loads
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(b.1))
                .unwrap();
            // The city of the busiest worker that leaves the pair most balanced.
            let mut best: Option<(u32, f64)> = None;
            let mut cands: Vec<u32> = assign
                .iter()
                .filter(|(_, &w)| w as usize == hi)
                .map(|(&h, _)| h)
                .collect();
            cands.sort_unstable();
            for h in cands {
                let c = self.city_cost.get(&h).copied().unwrap_or(0.0);
                let new_max = (hl - c).max(ll + c);
                if new_max < hl * 0.9 && best.is_none_or(|(_, m)| new_max < m) {
                    best = Some((h, new_max));
                }
            }
            let Some((h, _)) = best else { break };
            let c = self.city_cost.get(&h).copied().unwrap_or(0.0);
            loads[hi] -= c;
            loads[lo] += c;
            assign.insert(h, lo as u32);
            moves.push((h, hi as u32, lo as u32));
        }
        for &(h, _, to) in &moves {
            self.migrate(h, to);
        }
        let max = |v: &Vec<f64>| v.iter().cloned().fold(0.0, f64::max);
        self.rebalances.push(RebalanceReport {
            at: self.now,
            imbalance_before: max(&before) / avg,
            imbalance_after: max(&loads) / avg,
            moves,
        });
    }

    pub fn run_until(&mut self, t: GameTime) {
        while self.now < t {
            self.step();
        }
    }

    /// Moves a city to another worker between two steps.
    pub fn migrate(&mut self, hex: u32, to: u32) {
        let _m = measure(M::WorldMigrate);
        let t0 = Instant::now();
        let (from, epoch) = self.directory[&hex];
        assert_ne!(from, to);
        self.workers[from as usize]
            .tx
            .send(Cmd::Release { hex })
            .unwrap();
        let (data, stats, save) = match self.workers[from as usize].rx.recv().unwrap() {
            Reply::Released { data, stats, save } => (data, stats, save),
            _ => unreachable!(),
        };
        self.workers[to as usize]
            .tx
            .send(Cmd::AdoptSnapshot {
                data,
                neighbors: self.nbs(hex),
                tourism: self.params.tourism_chance,
                refresh: self.params.congestion_refresh_s,
                stats,
                record_trips: self.params.record_trips,
            })
            .unwrap();
        let load = match self.workers[to as usize].rx.recv().unwrap() {
            Reply::Adopted { load, .. } => load,
            _ => unreachable!(),
        };
        self.directory.insert(hex, (to, epoch + 1));
        let in_flight_rerouted = self.in_flight.iter().filter(|tr| tr.to_hex == hex).count();
        let total = t0.elapsed();
        self.wall += total;
        self.migrations.push(MigrationReport {
            hex,
            from,
            to,
            at: self.now,
            save,
            load,
            total,
            in_flight_rerouted,
        });
    }

    /// Founds a new city on a free hexagon near the existing ones. It starts as a
    /// village, on the worker with the fewest cities, and becomes a neighbor of those around it.
    pub fn found_city(&mut self, cell: u64) -> Result<u32, String> {
        let Some(c) = protocol::planet::cell(cell) else {
            return Err("Invalid hexagon".into());
        };
        if self.cells.contains(&cell) {
            return Err("That hexagon already has a city".into());
        }
        if !self.planet.buildable(c) {
            return Err("You can't found a city there (water or special area)".into());
        }
        if !self.planet.offered(&self.cells).contains(&cell) {
            return Err("That hexagon is not open yet: it has to be near another city".into());
        }
        let hex = self.cells.len() as u32;
        let cp = CityParams {
            citizens: self.params.city_size(hex),
            seed: self.params.seed,
            hex,
            small: true,
            landscape: Landscape::of_cell(&self.planet, c),
        };
        let city = City::generate(&cp).0;
        self.initial_money += city.ledger_money();
        self.total_population += city.num_citizens();
        self.cells.push(cell);
        self.params.cities += 1;
        let mut per_worker = vec![0u32; self.workers.len()];
        for &(w, _) in self.directory.values() {
            per_worker[w as usize] += 1;
        }
        let w = (0..self.workers.len())
            .min_by_key(|&w| (per_worker[w], w))
            .unwrap() as u32;
        let mut sim = Sim::new(city, self.now, self.params.congestion_refresh_s);
        sim.neighbors = self.nbs(hex);
        sim.tourism_chance = self.params.tourism_chance;
        sim.record_trips = self.params.record_trips;
        let nbs = sim.neighbors.clone();
        self.workers[w as usize]
            .tx
            .send(Cmd::Adopt { sim: Box::new(sim) })
            .unwrap();
        self.directory.insert(hex, (w, 0));
        for n in nbs {
            let (nw, _) = self.directory[&n];
            self.workers[nw as usize]
                .tx
                .send(Cmd::SetNeighbors {
                    hex: n,
                    neighbors: self.nbs(n),
                })
                .unwrap();
        }
        self.dirty_layouts.push(hex);
        Ok(hex)
    }

    /// Neighboring cities of `hex` that are still alive (without the abandoned ones).
    fn nbs(&self, hex: u32) -> Vec<u32> {
        let mut v = neighbors(hex, &self.cells);
        v.retain(|h| !self.abandoned.contains(h));
        v
    }

    /// Tells each city its current neighbors.
    fn refresh_neighbors(&self, hexes: &[u32]) {
        for &n in hexes {
            if let Some(&(w, _)) = self.directory.get(&n) {
                self.workers[w as usize]
                    .tx
                    .send(Cmd::SetNeighbors {
                        hex: n,
                        neighbors: self.nbs(n),
                    })
                    .unwrap();
            }
        }
    }

    /// Abandons a city (its owner no longer plays): it closes, its residents move to the
    /// cities next door and, once empty, it disappears (see `abandon`).
    pub fn abandon(&mut self, hex: u32) -> Result<String, String> {
        let r = self.order(hex, Order::Abandon)?;
        self.abandoned.insert(hex);
        let mut touched = neighbors(hex, &self.cells);
        touched.push(hex);
        self.refresh_neighbors(&touched);
        Ok(r)
    }

    /// Deletes the abandoned cities with nobody left (no residents, no visitors
    /// and nobody on the way) and frees their hexagon.
    fn destroy_empty(&mut self) {
        let _m = measure(M::WorldDestroyEmpty);
        let rep = self.report();
        let mut gone = Vec::new();
        for r in rep.iter().filter(|r| self.abandoned.contains(&r.hex)) {
            let busy = r.residents > 0
                || r.visitors > 0
                || self.in_flight.iter().any(|t| t.to_hex == r.hex)
                || self
                    .msgs_in_flight
                    .iter()
                    .any(|m| m.to_hex() == r.hex && m.money() != 0);
            if !busy {
                gone.push((r.hex, r.money));
            }
        }
        if gone.is_empty() {
            return;
        }
        for (hex, money) in gone {
            let (w, _) = self.directory[&hex];
            self.workers[w as usize]
                .tx
                .send(Cmd::Release { hex })
                .unwrap();
            match self.workers[w as usize].rx.recv().unwrap() {
                Reply::Released { .. } => {}
                _ => unreachable!(),
            }
            // Whatever cash was left (treasury, businesses) leaves the world with it.
            self.initial_money -= money;
            let nbs = neighbors(hex, &self.cells);
            self.directory.remove(&hex);
            self.abandoned.remove(&hex);
            self.city_cost.remove(&hex);
            self.cells[hex as usize] = 0;
            let mut alive: Vec<u32> = self.directory.keys().copied().collect();
            alive.sort_unstable();
            for h in alive {
                self.msgs_in_flight.push(CityMsg::CityGone {
                    to_hex: h,
                    gone: hex,
                });
            }
            self.refresh_neighbors(&nbs);
            self.destroyed.push(hex);
        }
        let pop: usize = self.report().iter().map(|r| r.residents).sum();
        self.total_population = self.total_population.min(pop);
    }

    /// Hexagon (H3 cell) of the city, or `None` if it no longer exists.
    pub fn cell_of(&self, hex: u32) -> Option<u64> {
        self.cells.get(hex as usize).copied().filter(|&c| c != 0)
    }

    pub fn neighbors_of(&self, hex: u32) -> Vec<u32> {
        self.nbs(hex)
    }

    pub fn layout(&self, hex: u32) -> CityLayout {
        let _m = measure(M::WorldLayout);
        let (w, _) = self.directory[&hex];
        self.workers[w as usize]
            .tx
            .send(Cmd::Layout { hex })
            .unwrap();
        match self.workers[w as usize].rx.recv().unwrap() {
            Reply::Layout(l) => l,
            _ => unreachable!(),
        }
    }

    /// A player's order for a city. It is applied between two steps, so the result
    /// is as deterministic as the rest of the simulation.
    pub fn order(&mut self, hex: u32, order: Order) -> Result<String, String> {
        let Some(&(w, _)) = self.directory.get(&hex) else {
            return Err("That city does not exist".into());
        };
        self.workers[w as usize]
            .tx
            .send(Cmd::Order { hex, order })
            .unwrap();
        match self.workers[w as usize].rx.recv().unwrap() {
            Reply::OrderResult(r) => r,
            _ => unreachable!(),
        }
    }

    pub fn report(&self) -> Vec<CityReport> {
        let _m = measure(M::WorldReport);
        let mut all = Vec::new();
        for w in &self.workers {
            w.tx.send(Cmd::Report).unwrap();
        }
        for w in &self.workers {
            match w.rx.recv().unwrap() {
                Reply::Report(mut v) => all.append(&mut v),
                _ => unreachable!(),
            }
        }
        all.sort_by_key(|r| r.hex);
        all
    }

    /// Money and people currently on the road between cities
    /// (not counting the test duplicates).
    pub fn in_transit(&self) -> (usize, i64) {
        let mut seen = std::collections::HashSet::new();
        let mut n = 0;
        let mut money = 0;
        for tr in &self.in_flight {
            if seen.insert((tr.record.gid, tr.record.seq)) {
                n += 1;
                money += tr.record.money;
            }
        }
        for m in &self.msgs_in_flight {
            money += m.money();
        }
        (n, money)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for w in &mut self.workers {
            let _ = w.tx.send(Cmd::Stop);
            if let Some(j) = w.join.take() {
                let _ = j.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{DAY, HOUR};

    fn p(workers: u32, dup: u32) -> WorldParams {
        WorldParams {
            cities: 3,
            citizens_per_city: 3_000,
            workers,
            seed: 9,
            commute_share: 0.2,
            tourism_chance: 0.3,
            step_s: 60,
            congestion_refresh_s: 900,
            duplicate_every: dup,
            rebalance_every_s: 0,
            size_variation: 0.0,
            record_trips: false,
            small_start: false,
        }
    }

    fn check(w: &World) -> Vec<u64> {
        let rep = w.report();
        let (tn, tm) = w.in_transit();
        let present: usize = rep.iter().map(|r| r.present).sum();
        let population: usize = rep.iter().map(|r| r.residents).sum();
        assert!(population >= w.total_population);
        assert_eq!(present + tn, population, "someone was duplicated or lost");
        assert_eq!(
            rep.iter().map(|r| r.money).sum::<i64>() + tm,
            w.initial_money,
            "the money does not add up"
        );
        rep.iter().map(|r| r.fingerprint).collect()
    }

    #[test]
    fn migration_and_duplicates_do_not_change_the_world() {
        let mut a = World::new(p(2, 50));
        a.run_until(8 * HOUR);
        check(&a);
        a.migrate(0, 1);
        a.run_until(DAY + 9 * HOUR);
        check(&a);
        a.migrate(2, 1);
        a.run_until(2 * DAY);
        let fa = check(&a);
        assert!(a.duplicates_injected > 0);

        let mut b = World::new(p(1, 0));
        b.run_until(2 * DAY);
        assert_eq!(fa, check(&b));

        // With automatic load balancing and cities of different sizes, the result
        // does not depend on where each city runs either.
        let mut c = World::new(WorldParams {
            rebalance_every_s: 3600,
            size_variation: 0.6,
            ..p(3, 0)
        });
        c.run_until(DAY);
        let fc = check(&c);
        let mut d = World::new(WorldParams {
            size_variation: 0.6,
            ..p(1, 0)
        });
        d.run_until(DAY);
        assert_eq!(fc, check(&d));
    }

    #[test]
    fn small_cities_grow_with_what_is_built() {
        let params = WorldParams {
            cities: 2,
            citizens_per_city: 20_000,
            small_start: true,
            ..p(2, 0)
        };
        let orders = |w: &mut World| -> Vec<Result<String, String>> {
            let l = w.layout(0);
            let y0 = l.size / 2.0;
            let mut out = vec![
                // North-south street crossing the avenue, and a curve.
                w.order(
                    0,
                    Order::Road {
                        from: P::new(500.0, y0 - 300.0),
                        ctrl: None,
                        to: P::new(500.0, y0 + 300.0),
                        avenue: false,
                    },
                ),
                w.order(
                    0,
                    Order::Road {
                        from: P::new(500.0, y0 + 300.0),
                        ctrl: Some(P::new(800.0, y0 + 300.0)),
                        to: P::new(800.0, y0),
                        avenue: false,
                    },
                ),
                // Outside the land: rejected.
                w.order(
                    0,
                    Order::Road {
                        from: P::new(-50.0, 10.0),
                        ctrl: None,
                        to: P::new(100.0, 10.0),
                        avenue: false,
                    },
                ),
            ];
            let l = w.layout(0);
            // Loose street, not connected: its lot can't be zoned.
            let lone = w.order(
                0,
                Order::Road {
                    from: P::new(1500.0, 300.0),
                    ctrl: None,
                    to: P::new(1700.0, 300.0),
                    avenue: false,
                },
            );
            assert!(lone.is_ok(), "{lone:?}");
            let l2 = w.layout(0);
            let lone_lot = (l.lots.len()..l2.lots.len())
                .find(|&b| l2.lots[b].2 == BuildingKind::Empty as u8)
                .unwrap();
            out.push(w.order(
                0,
                Order::Zone {
                    lot: lone_lot as u32,
                    kind: BuildingKind::Residential,
                },
            ));
            // Zone the empty lots along the new street.
            let empty: Vec<u32> = (0..l.lots.len() as u32)
                .filter(|&b| {
                    l.lots[b as usize].2 == BuildingKind::Empty as u8
                        && (l.lots[b as usize].0.x - 500.0).abs() < 30.0
                })
                .collect();
            assert!(empty.len() >= 10, "lots along the street: {}", empty.len());
            for (k, &b) in empty.iter().take(12).enumerate() {
                let kind = [
                    BuildingKind::Residential,
                    BuildingKind::Office,
                    BuildingKind::Shop,
                ][k % 3];
                out.push(w.order(0, Order::Zone { lot: b, kind }));
            }
            out.push(w.order(
                0,
                Order::Zone {
                    lot: empty[12],
                    kind: BuildingKind::School,
                },
            ));
            out.push(w.order(
                0,
                Order::Zone {
                    lot: empty[12],
                    kind: BuildingKind::Shop,
                },
            ));
            out
        };
        let mut w = World::new(params.clone());
        check(&w);
        let pop0 = w.total_population;
        assert!((1..=20).contains(&pop0), "initial village of {pop0}");
        let res = orders(&mut w);
        assert!(res[0].is_ok() && res[1].is_ok(), "{res:?}");
        assert!(res[2].is_err());
        assert!(res[3].is_err(), "lot without connection: {:?}", res[3]);
        assert!(res[4..res.len() - 1].iter().all(|r| r.is_ok()), "{res:?}");
        assert!(res.last().unwrap().is_err());
        let l = w.layout(0);
        assert!(l.lots.iter().any(|x| x.2 & KIND_UNDER_CONSTRUCTION != 0));
        // The north-south street splits the avenue: there is a junction at (500, y0).
        assert!(l
            .nodes
            .iter()
            .any(|q| q.dist(P::new(500.0, l.size / 2.0)) < 1.0));
        w.run_until(DAY);
        let rep = w.report();
        check(&w);
        eprintln!(
            "initial village {pop0}; after one day: city 0 = {} (immigrants {}, unemployed {}, vacant homes {}, job openings {}), city 1 = {}",
            rep[0].residents, rep[0].stats.immigrants, rep[0].unemployed, rep[0].free_homes, rep[0].free_jobs, rep[1].residents
        );
        assert!(
            rep[0].residents > rep[1].residents,
            "the city with constructions grows more"
        );
        assert!(rep[0].stats.immigrants > 0);
        let l = w.layout(0);
        assert!(l.lots.iter().all(|x| x.2 & KIND_UNDER_CONSTRUCTION == 0));
        assert!(!w.dirty_layouts.is_empty());

        // Orders are deterministic: repeating them with other balancing gives the same world,
        // also after moving the city to another worker (snapshot with the free-form network).
        let mut b = World::new(WorldParams {
            workers: 1,
            ..params.clone()
        });
        orders(&mut b);
        b.run_until(DAY);
        assert_eq!(check(&b), check(&w));
        let mut c = World::new(params);
        orders(&mut c);
        c.run_until(8 * HOUR);
        c.migrate(0, 1);
        c.run_until(DAY);
        assert_eq!(check(&c), check(&w));
    }

    #[test]
    fn taxes_pay_for_roads_and_schools() {
        // Two identical villages; one with high taxes. Same layout in both.
        let params = WorldParams {
            cities: 2,
            citizens_per_city: 20_000,
            small_start: true,
            ..p(2, 0)
        };
        let mut w = World::new(params);
        let y0 = w.layout(0).size / 2.0;
        assert!(w
            .order(
                0,
                Order::SetTaxes {
                    income: 31,
                    sales: 8,
                    business: 10,
                }
            )
            .is_err());
        w.order(
            1,
            Order::SetTaxes {
                income: 25,
                sales: 20,
                business: 25,
            },
        )
        .unwrap();
        for hex in 0..2 {
            w.order(
                hex,
                Order::Road {
                    from: P::new(450.0, y0 - 300.0),
                    ctrl: None,
                    to: P::new(450.0, y0 + 300.0),
                    avenue: false,
                },
            )
            .unwrap();
            let l = w.layout(hex);
            let lots: Vec<u32> = (0..l.lots.len() as u32)
                .filter(|&b| {
                    l.lots[b as usize].2 == BuildingKind::Empty as u8
                        && (l.lots[b as usize].0.x - 450.0).abs() < 30.0
                })
                .collect();
            for (k, &b) in lots[..lots.len() - 5].iter().enumerate() {
                let kind = match k % 4 {
                    0 | 1 => BuildingKind::Residential,
                    2 => BuildingKind::Office,
                    _ => BuildingKind::Shop,
                };
                w.order(hex, Order::Zone { lot: b, kind }).unwrap();
            }
            w.order(
                hex,
                Order::Zone {
                    lot: *lots.last().unwrap(),
                    kind: BuildingKind::School,
                },
            )
            .unwrap();
            w.order(
                hex,
                Order::Zone {
                    lot: lots[lots.len() - 2],
                    kind: BuildingKind::Park,
                },
            )
            .unwrap();
            // Only city 0 has a fire station, a police station and a clinic.
            if hex == 0 {
                for (k, kind) in [
                    BuildingKind::FireStation,
                    BuildingKind::PoliceStation,
                    BuildingKind::Clinic,
                ]
                .into_iter()
                .enumerate()
                {
                    w.order(
                        hex,
                        Order::Zone {
                            lot: lots[lots.len() - 3 - k],
                            kind,
                        },
                    )
                    .unwrap();
                }
            }
        }
        let mut last = (0i64, 0i64);
        for d in [1u32, 2, 3, 6, 10, 20] {
            w.run_until(d * DAY + HOUR);
            let r = &w.report()[0];
            if d == 20 {
                // From day 10 to 20 residents spend most of what they earn in shops
                // (part of their leisure is the park, which is free).
                let (dw, ds) = (r.stats.wages_paid - last.0, r.stats.sales - last.1);
                eprintln!(
                    "  shop spending from day 10 to 20: {:.0}% of wages",
                    100.0 * ds as f64 / dw as f64
                );
                assert!(ds as f64 > 0.6 * dw as f64, "they spend {ds} of {dw}");
            }
            last = (r.stats.wages_paid, r.stats.sales);
            eprintln!(
                "day {d}: pop {} · shop cash €{} · offices €{} · residents €{} · wages €{} · sales €{}",
                r.residents, r.cash_by_kind[1] / 100, r.cash_by_kind[2] / 100, r.citizen_money / 100,
                r.stats.wages_paid / 100, r.stats.sales / 100
            );
        }
        check(&w);
        let rep = w.report();
        for r in &rep {
            let b = &r.budget;
            eprintln!(
                "city {}: income {}%, sales {}%; yesterday: income €{}, sales €{}, streets €{}, schools €{}; population {}; demand homes {} shops {} jobs {}",
                r.hex, b.income_tax_pct, b.sales_tax_pct,
                b.yesterday[0] / 100, b.yesterday[1] / 100, b.yesterday[2] / 100, b.yesterday[3] / 100,
                r.residents, r.demand_homes, r.demand_shops, r.demand_jobs
            );
            eprintln!(
                "  park: {} visits; no park nearby: {}",
                r.stats.park_visits, r.demand_parks
            );
            assert!(b.yesterday[crate::city::BUDGET_INCOME_TAX] > 0);
            assert!(b.yesterday[crate::city::BUDGET_ROADS] < 0);
            // (In the city without firefighters the school may have burned down.)
            assert!(r.hex == 1 || b.yesterday[crate::city::BUDGET_SCHOOLS] < 0);
            assert!(b.yesterday[crate::city::BUDGET_PARKS] < 0);
            assert!(r.stats.park_visits > 0, "nobody goes to the park");
        }
        for r in &rep {
            eprintln!(
                "  city {}: fires {}, put out {}, buildings lost {}; no firefighters nearby {}",
                r.hex,
                r.stats.fires,
                r.stats.fires_put_out,
                r.stats.buildings_burned,
                r.demand_fire
            );
        }
        assert!(
            rep[0].stats.fires_put_out > 0,
            "the firefighters put nothing out"
        );
        // (One may be lost before the fire station has staff.)
        assert!(rep[0].stats.fires_put_out > 3 * rep[0].stats.buildings_burned);
        assert!(
            rep[1].stats.buildings_burned > 0,
            "without firefighters nothing burns"
        );
        assert!(rep[0].budget.yesterday[crate::city::BUDGET_FIRE] < 0);
        for r in &rep {
            eprintln!(
                "  city {}: sick treated {}, without a doctor {}; robberies {}, stopped by the police {}; no police station {}, no clinic {}",
                r.hex, r.stats.sick_treated, r.stats.sick_untreated, r.stats.crimes,
                r.stats.crimes_stopped, r.demand_police, r.demand_health
            );
        }
        assert!(rep[0].stats.sick_treated > 0, "nobody goes to the clinic");
        assert!(rep[0].stats.sick_treated > rep[0].stats.sick_untreated);
        assert_eq!(rep[1].stats.sick_treated, 0);
        assert!(rep[1].stats.sick_untreated > 0);
        assert_eq!(rep[0].demand_police + rep[0].demand_health, 0);
        assert!(rep[1].demand_police > 0 && rep[1].demand_health > 0);
        assert!(rep[0].budget.yesterday[crate::city::BUDGET_POLICE] < 0);
        assert!(rep[0].budget.yesterday[crate::city::BUDGET_HEALTH] < 0);
        // With police, almost no robbery succeeds (maybe one before it has staff).
        assert!(rep[0].stats.crimes <= rep[0].stats.crimes_stopped);
        // With high taxes more is collected per euro of wages.
        let per_wage =
            |r: &CityReport| r.budget.yesterday[0] as f64 / r.stats.wages_paid.max(1) as f64;
        assert!(per_wage(&rep[1]) > per_wage(&rep[0]));
        // Business tax: both collect it; the one at 25% gets more out of each euro
        // sold.
        for r in &rep {
            eprintln!(
                "  city {}: business {}% → collected €{} (yesterday €{}), sales €{}",
                r.hex,
                r.budget.business_tax_pct,
                r.stats.business_tax / 100,
                r.budget.yesterday[crate::city::BUDGET_BUSINESS_TAX] / 100,
                r.stats.sales / 100
            );
            assert!(r.stats.business_tax > 0, "no business pays");
            let mut v = r.budget.to_vec();
            v.push(0);
            assert_eq!(crate::city::Budget::from_vec(&v), r.budget);
        }
        // Free time by needs: all the real options get chosen.
        for r in &rep {
            eprintln!(
                "  city {}: free time {:?} = {:?}",
                r.hex,
                crate::needs::CHOICE_NAMES,
                r.stats.choices
            );
            assert!(
                r.stats.choices[..5].iter().all(|&n| n > 0),
                "some option is never chosen"
            );
        }
        // Health: with a clinic (city 0) people see the doctor when they feel ill; without
        // one (city 1) they don't, and the average health ends up worse.
        eprintln!("  average health: {}% / {}%", rep[0].health, rep[1].health);
        assert!(rep[0].stats.choices[5] > 0, "nobody sees the doctor");
        assert_eq!(rep[1].stats.choices[5], 0);
        assert!(rep[0].health > rep[1].health);
        let per_sale = |r: &CityReport| r.stats.business_tax as f64 / r.stats.sales.max(1) as f64;
        assert!(per_sale(&rep[1]) > per_sale(&rep[0]));
    }

    #[test]
    fn police_stops_robberies_by_the_unemployed() {
        // Two identical villages; only 0 has a police station. When the offices close, people
        // lose their jobs and some rob the shops.
        let params = WorldParams {
            cities: 2,
            citizens_per_city: 20_000,
            small_start: true,
            ..p(2, 0)
        };
        let mut w = World::new(params);
        let y0 = w.layout(0).size / 2.0;
        let mut offices = vec![Vec::new(), Vec::new()];
        for hex in 0..2 {
            w.order(
                hex,
                Order::Road {
                    from: P::new(450.0, y0 - 300.0),
                    ctrl: None,
                    to: P::new(450.0, y0 + 300.0),
                    avenue: false,
                },
            )
            .unwrap();
            let l = w.layout(hex);
            let lots: Vec<u32> = (0..l.lots.len() as u32)
                .filter(|&b| {
                    l.lots[b as usize].2 == BuildingKind::Empty as u8
                        && (l.lots[b as usize].0.x - 450.0).abs() < 30.0
                })
                .collect();
            for (k, &b) in lots[..lots.len() - 1].iter().enumerate() {
                let kind = match k % 3 {
                    0 => BuildingKind::Residential,
                    1 => BuildingKind::Office,
                    _ => BuildingKind::Shop,
                };
                if kind == BuildingKind::Office {
                    offices[hex as usize].push(b);
                }
                w.order(hex, Order::Zone { lot: b, kind }).unwrap();
            }
            if hex == 0 {
                w.order(
                    hex,
                    Order::Zone {
                        lot: *lots.last().unwrap(),
                        kind: BuildingKind::PoliceStation,
                    },
                )
                .unwrap();
            }
        }
        w.run_until(4 * DAY);
        for hex in 0..2 {
            for &b in &offices[hex as usize] {
                // (One may have burned down already.)
                let _ = w.order(hex, Order::DemolishLot { lot: b });
            }
        }
        w.run_until(10 * DAY);
        check(&w);
        let rep = w.report();
        for r in &rep {
            eprintln!(
                "  city {}: unemployed {}, robberies {}, stopped by the police {}",
                r.hex, r.unemployed, r.stats.crimes, r.stats.crimes_stopped
            );
        }
        assert!(rep[1].stats.crimes > 0, "without police nobody robs");
        assert!(rep[0].stats.crimes_stopped > 0, "the police stop nothing");
        assert!(rep[0].stats.crimes < rep[0].stats.crimes_stopped);
        assert!(rep[0].budget.yesterday[crate::city::BUDGET_POLICE] < 0);
    }

    #[test]
    fn citizens_are_born_pair_up_move_out_and_die() {
        // A village with homes, offices, shops, a school and a clinic. In 40 days
        // (40 years of life) there must be births, couples, young people moving out of
        // their parents' home, retirements and deaths, without losing money or homes.
        let params = WorldParams {
            cities: 1,
            citizens_per_city: 20_000,
            small_start: true,
            ..p(1, 0)
        };
        let mut w = World::new(params);
        let y0 = w.layout(0).size / 2.0;
        for x in [450.0, 650.0] {
            w.order(
                0,
                Order::Road {
                    from: P::new(x, y0 - 400.0),
                    ctrl: None,
                    to: P::new(x, y0 + 400.0),
                    avenue: false,
                },
            )
            .unwrap();
        }
        let l = w.layout(0);
        let lots: Vec<u32> = (0..l.lots.len() as u32)
            .filter(|&b| l.lots[b as usize].2 == BuildingKind::Empty as u8)
            .collect();
        for (k, &b) in lots.iter().enumerate() {
            let kind = match k {
                0 => BuildingKind::School,
                1 => BuildingKind::Clinic,
                _ => match k % 4 {
                    0 | 1 => BuildingKind::Residential,
                    2 => BuildingKind::Office,
                    _ => BuildingKind::Shop,
                },
            };
            let _ = w.order(0, Order::Zone { lot: b, kind });
        }
        let mut last = 0;
        for day in 1..=40 {
            w.run_until(day * DAY + HOUR);
            let r = &w.report()[0];
            assert_eq!(r.home_mismatch, 0, "day {day}: homes that do not add up");
            if day % 10 == 0 {
                eprintln!(
                    "  day {day}: residents {} (children {}, adults {}, retired {}), \
                     born {}, dead {}, couples {}, moved out {}, retired {}, \
                     immigrants {}, vacant homes {}",
                    r.residents,
                    r.ages[0],
                    r.ages[1],
                    r.ages[2],
                    r.stats.births,
                    r.stats.deaths,
                    r.stats.couples,
                    r.stats.moved_out,
                    r.stats.retirements,
                    r.stats.immigrants,
                    r.free_homes
                );
                assert!(r.residents > last / 2, "the city has lost its population");
                last = r.residents;
            }
        }
        check(&w);
        let r = &w.report()[0];
        assert!(r.stats.births > 0, "nobody is born");
        assert!(r.stats.deaths > 0, "nobody dies");
        assert!(r.stats.couples > 0, "nobody pairs up");
        assert!(r.stats.moved_out > 0, "nobody moves out");
        assert!(r.stats.retirements > 0, "nobody retires");
        // Without parks or neighbors, nobody chooses the park or sightseeing.
        assert_eq!(r.stats.choices[3] + r.stats.choices[4], 0);
        assert!(r.stats.choices[1] > 0 && r.stats.choices[2] > 0);
    }

    #[test]
    fn abandoned_city_empties_into_its_neighbors_and_frees_the_hex() {
        // Three neighboring villages with homes, jobs and shops. Number 0 is abandoned: its families
        // move to real vacant homes in the other two (or leave the world), the city
        // disappears and its hexagon is free again. Neither money nor people are lost.
        let params = WorldParams {
            cities: 3,
            citizens_per_city: 20_000,
            small_start: true,
            ..p(1, 0)
        };
        let mut w = World::new(params);
        for hex in 0..3 {
            let y0 = w.layout(hex).size / 2.0;
            for x in [450.0, 650.0] {
                w.order(
                    hex,
                    Order::Road {
                        from: P::new(x, y0 - 400.0),
                        ctrl: None,
                        to: P::new(x, y0 + 400.0),
                        avenue: false,
                    },
                )
                .unwrap();
            }
            let l = w.layout(hex);
            let lots: Vec<u32> = (0..l.lots.len() as u32)
                .filter(|&b| l.lots[b as usize].2 == BuildingKind::Empty as u8)
                .collect();
            for (k, &b) in lots.iter().enumerate() {
                // The neighbors have spare homes (there are no jobs to fill them).
                let homes = if hex == 0 { 2 } else { 3 };
                let kind = match k {
                    0 => BuildingKind::School,
                    _ if k % 5 < homes => BuildingKind::Residential,
                    _ if k % 5 == 4 => BuildingKind::Shop,
                    _ => BuildingKind::Office,
                };
                let _ = w.order(hex, Order::Zone { lot: b, kind });
            }
        }
        w.run_until(4 * DAY);
        check(&w);
        let before = w.report();
        eprintln!(
            "  before: population {} / {} / {}; vacant homes in the neighbors {} / {}",
            before[0].residents,
            before[1].residents,
            before[2].residents,
            before[1].free_homes,
            before[2].free_homes
        );
        assert!(before[0].residents > 100);
        assert!(w
            .order(
                0,
                Order::SetTaxes {
                    income: 5,
                    sales: 5,
                    business: 5
                }
            )
            .is_ok());
        let cell = w.cells[0];
        w.abandon(0).unwrap();
        assert!(w
            .order(
                0,
                Order::SetTaxes {
                    income: 5,
                    sales: 5,
                    business: 5
                }
            )
            .is_err());
        let mut day = 4;
        while !w.destroyed.contains(&0) {
            day += 1;
            assert!(day < 30, "the abandoned city does not empty out");
            w.run_until(day * DAY);
            if w.directory.contains_key(&0) {
                let r = &w.report()[0];
                eprintln!(
                    "  day {day}: {} residents and {} visitors left; {} have moved, {} have left the world",
                    r.residents, r.visitors, r.stats.moved_away, r.stats.emigrants
                );
                assert_eq!(r.home_mismatch, 0);
            }
        }
        w.run_until((day + 1) * DAY);
        check(&w);
        let rep = w.report();
        assert_eq!(rep.len(), 2);
        let moved_in: u64 = rep.iter().map(|r| r.stats.moved_in).sum();
        eprintln!(
            "  city deleted on day {day}; moved in {moved_in}; population now {} / {}",
            rep[0].residents, rep[1].residents
        );
        assert!(moved_in > 0, "nobody has moved to the neighbors");
        for r in &rep {
            assert_eq!(r.home_mismatch, 0);
        }
        assert!(w.cell_of(0).is_none());
        assert_eq!(w.neighbors_of(1).contains(&0), false);
        // The hexagon is free again for a new player.
        let hex = w.found_city(cell).unwrap();
        w.run_until((day + 2) * DAY);
        check(&w);
        assert!(w.directory.contains_key(&hex));
    }

    #[test]
    fn families_move_to_the_city_where_they_work() {
        // Village 0 has homes but almost no jobs; village 1 has many jobs. The unemployed
        // people of 0 get jobs in 1 through the market and, when 1 has vacant
        // homes, they move there with their family without losing the job.
        let params = WorldParams {
            cities: 2,
            citizens_per_city: 20_000,
            small_start: true,
            ..p(1, 0)
        };
        let mut w = World::new(params);
        let mut lots_of = vec![Vec::new(), Vec::new()];
        for hex in 0..2 {
            let y0 = w.layout(hex).size / 2.0;
            for x in [450.0, 650.0] {
                w.order(
                    hex,
                    Order::Road {
                        from: P::new(x, y0 - 400.0),
                        ctrl: None,
                        to: P::new(x, y0 + 400.0),
                        avenue: false,
                    },
                )
                .unwrap();
            }
            let l = w.layout(hex);
            lots_of[hex as usize] = (0..l.lots.len() as u32)
                .filter(|&b| l.lots[b as usize].2 == BuildingKind::Empty as u8)
                .collect();
        }
        for (k, &b) in lots_of[0].iter().enumerate() {
            let kind = match k {
                0 => BuildingKind::School,
                _ if k % 8 == 0 => BuildingKind::Shop,
                _ => BuildingKind::Residential,
            };
            let _ = w.order(0, Order::Zone { lot: b, kind });
        }
        let half = lots_of[1].len() / 2;
        for (k, &b) in lots_of[1][..half].iter().enumerate() {
            let kind = match k {
                0 => BuildingKind::School,
                _ if k % 3 == 0 => BuildingKind::Shop,
                _ => BuildingKind::Office,
            };
            let _ = w.order(1, Order::Zone { lot: b, kind });
        }
        w.run_until(5 * DAY);
        let r = w.report();
        eprintln!(
            "  day 5: working in the neighbor {}; population {} / {}",
            r[0].stats.hired_elsewhere, r[0].residents, r[1].residents
        );
        assert!(r[0].stats.hired_elsewhere > 0);
        // Now 1 builds homes.
        for &b in &lots_of[1][half..] {
            let _ = w.order(
                1,
                Order::Zone {
                    lot: b,
                    kind: BuildingKind::Residential,
                },
            );
        }
        w.run_until(10 * DAY);
        check(&w);
        let r = w.report();
        eprintln!(
            "  day 10: moving for work {}; arriving in 1 {}; population {} / {}; unemployed {} / {}",
            r[0].stats.moved_for_work, r[1].stats.moved_in, r[0].residents, r[1].residents,
            r[0].unemployed, r[1].unemployed
        );
        assert!(
            r[0].stats.moved_for_work > 0,
            "nobody moves to where they work"
        );
        assert!(r[1].stats.moved_in > 0);
        // An immigrant may take a vacant home first: only a few arrive
        // and no longer find it.
        assert!(r[1].stats.migrants_turned_away * 20 < r[1].stats.moved_in);
        for x in &r {
            assert_eq!(x.home_mismatch, 0);
        }
    }

    #[test]
    fn factories_supply_shops_by_truck() {
        // Two neighboring villages; only 0 has industry. The shops of 1 buy from
        // it (by truck on the highway) and what it lacks they bring from off the map.
        let params = WorldParams {
            cities: 2,
            citizens_per_city: 20_000,
            small_start: true,
            ..p(2, 0)
        };
        let mut w = World::new(params);
        let y0 = w.layout(0).size / 2.0;
        for hex in 0..2 {
            w.order(
                hex,
                Order::Road {
                    from: P::new(450.0, y0 - 300.0),
                    ctrl: None,
                    to: P::new(450.0, y0 + 300.0),
                    avenue: false,
                },
            )
            .unwrap();
            let l = w.layout(hex);
            let lots: Vec<u32> = (0..l.lots.len() as u32)
                .filter(|&b| {
                    l.lots[b as usize].2 == BuildingKind::Empty as u8
                        && (l.lots[b as usize].0.x - 450.0).abs() < 30.0
                })
                .collect();
            for (k, &b) in lots.iter().enumerate() {
                let kind = match k % 4 {
                    0 | 1 => BuildingKind::Residential,
                    2 => BuildingKind::Shop,
                    _ if hex == 0 => BuildingKind::Factory,
                    _ => BuildingKind::Office,
                };
                w.order(hex, Order::Zone { lot: b, kind }).unwrap();
            }
        }
        w.run_until(8 * DAY);
        check(&w);
        let rep = w.report();
        for r in &rep {
            let s = &r.stats;
            eprintln!(
                "  city {}: produced {}, to shops in the city {}, from outside {}, from the neighbor {}, to the neighbor {}, sold {}, out of stock {}, industry demand {}",
                r.hex, s.goods_produced, s.goods_local, s.goods_imported, s.goods_from_neighbors,
                s.goods_exported, s.goods_sold, s.out_of_stock, r.demand_industry
            );
        }
        let (a, b) = (&rep[0].stats, &rep[1].stats);
        assert!(a.goods_produced > 0, "the factories do not produce");
        assert!(a.goods_local > 0, "no shop buys from the factories");
        assert!(a.goods_sold > 0 && b.goods_sold > 0);
        assert_eq!(b.goods_produced + b.goods_local, 0);
        // City 1 buys from its neighbor's factories (and the rest, from outside).
        assert!(
            b.goods_from_neighbors > 0,
            "nothing arrives from the neighbor"
        );
        assert!(a.goods_exported >= b.goods_from_neighbors);
        assert!(b.goods_from_neighbors <= b.goods_ordered_out);
        // What was sold comes from what reached the shops (plus what they had when opening).
        assert!(a.goods_sold <= a.goods_local + a.goods_imported + 60 * 40);
    }

    #[test]
    fn river_needs_bridges() {
        let params = WorldParams {
            cities: 1,
            citizens_per_city: 20_000,
            small_start: true,
            ..p(1, 0)
        };
        let mut w = World::new(params);
        let l = w.layout(0);
        let t = l.terrain;
        let y = l.size / 2.0 + 300.0;
        let rx = t.river_x(y);
        // Ending in the water: no.
        assert!(w
            .order(
                0,
                Order::Road {
                    from: P::new(rx - 300.0, y),
                    ctrl: None,
                    to: P::new(rx, y),
                    avenue: false
                }
            )
            .is_err());
        // Crossing the river: yes, with a bridge and more expensive.
        let r = w
            .order(
                0,
                Order::Road {
                    from: P::new(rx - 400.0, y),
                    ctrl: None,
                    to: P::new(rx + 400.0, y),
                    avenue: false,
                },
            )
            .unwrap();
        eprintln!("{r}");
        assert!(r.contains("of bridge"), "{r}");
        // No lot in the water or on a steep slope.
        let l = w.layout(0);
        for lot in &l.lots {
            if lot.2 == BuildingKind::Empty as u8 {
                assert!(!t.is_water(lot.0.x, lot.0.y));
            }
        }
        // Crossing another street over the water: no.
        assert!(w
            .order(
                0,
                Order::Road {
                    from: P::new(rx, y - 300.0),
                    ctrl: None,
                    to: P::new(rx, y + 300.0),
                    avenue: false
                }
            )
            .is_err());
    }

    #[test]
    fn demolish_and_work_in_the_neighbor_city() {
        let params = WorldParams {
            cities: 2,
            citizens_per_city: 20_000,
            small_start: true,
            ..p(2, 0)
        };
        let lots_near = |w: &World, hex: u32, x: f32| -> Vec<u32> {
            let l = w.layout(hex);
            (0..l.lots.len() as u32)
                .filter(|&b| {
                    l.lots[b as usize].2 == BuildingKind::Empty as u8
                        && (l.lots[b as usize].0.x - x).abs() < 30.0
                })
                .collect()
        };
        let script = |w: &mut World| {
            let y0 = w.layout(0).size / 2.0;
            for hex in 0..2 {
                w.order(
                    hex,
                    Order::Road {
                        from: P::new(450.0, y0 - 400.0),
                        ctrl: None,
                        to: P::new(450.0, y0 + 400.0),
                        avenue: false,
                    },
                )
                .unwrap();
            }
            // City 0: only offices. City 1: only homes, and its only office is
            // demolished. The people of 1 will have to work in 0, and its shops will pay
            // the offices of 0 for services.
            let l1 = w.layout(1);
            for b in 0..l1.lots.len() as u32 {
                if l1.lots[b as usize].2 == BuildingKind::Office as u8 {
                    w.order(1, Order::DemolishLot { lot: b }).unwrap();
                }
            }
            for b in lots_near(w, 0, 450.0) {
                w.order(
                    0,
                    Order::Zone {
                        lot: b,
                        kind: BuildingKind::Office,
                    },
                )
                .unwrap();
            }
            for b in lots_near(w, 1, 450.0) {
                w.order(
                    1,
                    Order::Zone {
                        lot: b,
                        kind: BuildingKind::Residential,
                    },
                )
                .unwrap();
            }
            w.run_until(DAY);
            // Demolish the initial homes of city 0 (with people inside).
            let l = w.layout(0);
            let homes: Vec<u32> = (0..l.lots.len() as u32)
                .filter(|&b| l.lots[b as usize].2 == BuildingKind::Residential as u8)
                .collect();
            for &b in &homes {
                let r = w.order(0, Order::DemolishLot { lot: b });
                assert!(r.is_ok(), "{r:?}");
            }
            assert!(w.order(0, Order::DemolishLot { lot: homes[0] }).is_err());
            let l = w.layout(0);
            assert!(l.lots[homes[0] as usize].2 & KIND_CLOSING != 0);
            w.run_until(3 * DAY);
            homes
        };
        let mut w = World::new(params.clone());
        let homes = script(&mut w);
        let rep = w.report();
        check(&w);
        let l = w.layout(0);
        let left = homes
            .iter()
            .filter(|&&b| l.lots[b as usize].2 != BuildingKind::Empty as u8)
            .count();
        eprintln!(
            "hired in the neighbor: {}; city 0: emigrated {}, moves {}, to the neighbor {}, laid off {}, buildings not torn down {left}; proposals {}",
            rep[1].stats.hired_elsewhere, rep[0].stats.emigrants, rep[0].stats.relocations, rep[0].stats.moved_away, rep[0].stats.layoffs, w.market_proposals
        );
        assert!(
            rep[1].stats.hired_elsewhere > 0,
            "nobody from city 1 works in 0"
        );
        // With no vacant home in their city, they move to the neighbor (or leave the world).
        assert!(rep[0].stats.emigrants + rep[0].stats.relocations + rep[0].stats.moved_away > 0);
        eprintln!(
            "services paid to offices in another city: €{}",
            w.services_between_cities / 100
        );
        assert!(w.services_between_cities > 0);
        assert_eq!(left, 0, "empty homes are torn down");

        // Streets: one with buildings can't be removed; a loose one can, with a refund.
        let l = w.layout(0);
        let busy = l
            .lots
            .iter()
            .find(|x| x.2 == BuildingKind::Office as u8)
            .unwrap()
            .3;
        assert!(w.order(0, Order::DemolishRoad { edge: busy }).is_err());
        w.order(
            0,
            Order::Road {
                from: P::new(1500.0, 300.0),
                ctrl: None,
                to: P::new(1700.0, 300.0),
                avenue: false,
            },
        )
        .unwrap();
        let lone = w.layout(0).edges.len() as u32 - 1;
        let r = w.order(0, Order::DemolishRoad { edge: lone });
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(w.layout(0).edges[lone as usize].3, crate::roads::KIND_DEAD);
        check(&w);

        // Deterministic with a different spread over workers.
        let mut b = World::new(WorldParams {
            workers: 1,
            ..params
        });
        script(&mut b);
        let fw: Vec<u64> = World::report(&b).iter().map(|r| r.fingerprint).collect();
        let mut a = World::new(WorldParams {
            workers: 2,
            ..w.params.clone()
        });
        script(&mut a);
        assert_eq!(
            fw,
            a.report().iter().map(|r| r.fingerprint).collect::<Vec<_>>()
        );
    }

    #[test]
    fn found_a_city_next_to_the_others() {
        let params = WorldParams {
            cities: 2,
            citizens_per_city: 20_000,
            small_start: true,
            ..p(2, 0)
        };
        let mut w = World::new(params);
        w.run_until(8 * HOUR);
        assert!(
            w.neighbors_of(0).contains(&1),
            "the first two are neighbors"
        );
        // Water, taken or far away: rejected.
        assert!(w.found_city(w.cells[0]).is_err());
        let far = protocol::planet::Planet::new(1234).start_cell();
        assert!(w.found_city(u64::from(far)).is_err());
        let offered = w.planet.offered(&w.cells);
        let cell = offered[offered.len() / 2];
        let hex = w.found_city(cell).expect("found");
        assert_eq!(hex, 2);
        assert!(!w.neighbors_of(2).is_empty(), "the new one has neighbors");
        for n in w.neighbors_of(2) {
            assert!(w.neighbors_of(n).contains(&2));
        }
        check(&w);
        w.run_until(2 * DAY + 8 * HOUR);
        check(&w);
        let rep = w.report();
        assert_eq!(rep.len(), 3);
        assert!(rep[2].residents > 0, "the new city has residents");
        assert!(w.layout(2).neighbors.len() == w.neighbors_of(2).len());
    }

    #[test]
    fn save_and_load_continue_the_same_world() {
        let params = WorldParams {
            cities: 2,
            citizens_per_city: 20_000,
            small_start: true,
            ..p(2, 0)
        };
        let mut a = World::new(params.clone());
        a.run_until(9 * HOUR);
        let offered = a.planet.offered(&a.cells);
        a.found_city(offered[0]).expect("found");
        a.run_until(DAY + 8 * HOUR);
        let data = a.save();
        // A different spread over workers on load: the result must be the same.
        let mut b = World::load(
            WorldParams {
                workers: 1,
                ..params
            },
            &data,
        )
        .expect("load");
        assert_eq!(b.now, a.now);
        assert_eq!(b.cells, a.cells);
        assert_eq!(check(&b), check(&a));
        a.run_until(2 * DAY + 8 * HOUR);
        b.run_until(2 * DAY + 8 * HOUR);
        assert_eq!(check(&a), check(&b), "after loading, the world is the same");
        let ra = a.report();
        let rb = b.report();
        for (x, y) in ra.iter().zip(&rb) {
            assert_eq!(x.stats.immigrants, y.stats.immigrants);
            assert_eq!(x.treasury, y.treasury);
        }
        println!("world saved: {} KB", data.len() / 1024);
    }
}
