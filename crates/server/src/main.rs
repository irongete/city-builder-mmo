//! Game server: the world simulates in (multiples of) real time and web clients
//! watch it over WebSocket. It also serves the client files from `web/`.
//!
//! Usage: cargo run --release -p server -- [--cities 3] [--citizens 30000] [--workers 2]
//!                                         [--speed 60] [--start 6.5] [--port 8080] [--web web]
//!                                         [--big] [--save world.bin] [--new]
//!                                         [--abandon-days 7] [--base /path]
//!
//! `--base /city-builder-mmo` serves the game under that subpath (behind a proxy that does
//! not strip it), as on irongete.com. See `docs/deployment.md`.
//!
//! By default each city starts as a village of about 10 residents and grows with what is
//! built from the browser. `--citizens` is then the maximum size of the land.
//! With `--big` cities start already built, as in step 4.
//!
//! The world is saved to `--save` (`world.bin` by default) every game hour and on
//! Ctrl+C, and loaded from there at startup. `--new` starts a new world
//! (the file is overwritten on save). With `--big` nothing is saved unless a file is
//! given with `--save`.
//!
//! Metrics: in development builds (feature `metrics`, on by default) every block of
//! the simulation is measured and exposed at `/metrics` for Prometheus (see
//! `observability/`). Production: `cargo build --release -p server --no-default-features`.
//!
//! Accounts (`accounts`): each city has at most one owner, the only one who can
//! build in it. They are saved in the same file as the world.

mod accounts;

use accounts::Accounts;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Redirect};
use axum::routing::get;
use axum::Router;
use protocol::{decode, encode, CityInfo, CityStats, ClientMsg, Edge, Lot, Order, ServerMsg, Trip};
use sim_core::build;
use sim_core::city::BuildingKind;
use sim_core::metrics::{self, measure, Metric as M};
use sim_core::roads::P;
use sim_core::time::{fmt, DAY, HOUR, MINUTE};
use sim_core::world::{CityLayout, World, WorldParams};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tower_http::services::ServeDir;
use tower_http::set_header::SetResponseHeaderLayer;

/// An already encoded message, with the city it refers to (None = for everyone).
type Outgoing = Arc<(Option<u32>, Vec<u8>)>;

struct Shared {
    hello: Mutex<ServerMsg>,
    layouts: Mutex<HashMap<u32, Vec<u8>>>,
    /// Player orders for the simulation thread, with their reply channel.
    orders: Mutex<mpsc::Sender<PendingOrder>>,
    /// Trips in progress per city, for whoever starts watching it.
    active: Mutex<HashMap<u32, Vec<Trip>>>,
    last_stats: Mutex<Option<Vec<u8>>>,
    tx: broadcast::Sender<Outgoing>,
}

enum Request {
    Order {
        hex: u32,
        order: Order,
        player: Option<usize>,
    },
    Found {
        cell: u64,
        player: Option<usize>,
    },
    Claim {
        hex: u32,
        player: Option<usize>,
    },
    Register {
        name: String,
    },
    Login {
        token: String,
    },
    SaveAndExit,
}

/// Reply from the simulation thread to a client: the message to send and, if it
/// logged into an account, which one.
struct Answer {
    msg: ServerMsg,
    player: Option<usize>,
}

impl Answer {
    fn result(r: Result<String, String>) -> Answer {
        Answer {
            msg: ServerMsg::OrderResult {
                ok: r.is_ok(),
                message: r.unwrap_or_else(|e| e),
            },
            player: None,
        }
    }
}

struct PendingOrder {
    req: Request,
    reply: tokio::sync::oneshot::Sender<Answer>,
}

/// Save file: this header, the world and the accounts. A file that starts directly
/// with the world (previous version) is loaded without accounts.
const SAVE_MAGIC: &[u8; 8] = b"CBMSv001";

/// Layout in protocol format, to send it whole or compare it with the previous one.
#[derive(Clone)]
struct SentLayout {
    version: u32,
    size: f32,
    gateway: u32,
    nodes: Vec<[f32; 2]>,
    edges: Vec<Edge>,
    lots: Vec<Lot>,
    neighbors: Vec<u32>,
    terrain: protocol::terrain::Terrain,
}

impl SentLayout {
    fn new(l: CityLayout, version: u32) -> Self {
        SentLayout {
            version,
            size: l.size,
            gateway: l.gateway,
            nodes: l.nodes.iter().map(|p| [p.x, p.y]).collect(),
            edges: l
                .edges
                .iter()
                .map(|&(a, b, c, kind)| Edge {
                    a,
                    b,
                    ctrl: [c.x, c.y],
                    kind,
                })
                .collect(),
            lots: l
                .lots
                .iter()
                .map(|&(p, rot, kind, edge, t)| Lot {
                    pos: [p.x, p.y],
                    rot,
                    kind,
                    edge,
                    t,
                })
                .collect(),
            neighbors: l.neighbors,
            terrain: l.terrain,
        }
    }

    fn full(&self, hex: u32) -> Vec<u8> {
        encode(&ServerMsg::Layout {
            hex,
            size: self.size,
            gateway: self.gateway,
            nodes: self.nodes.clone(),
            edges: self.edges.clone(),
            lots: self.lots.clone(),
            neighbors: self.neighbors.clone(),
            version: self.version,
            terrain: self.terrain,
        })
    }

    /// What changed from `self` to `new` (it only grows: nothing is deleted).
    fn delta(&self, new: &SentLayout, hex: u32) -> Vec<u8> {
        fn changed<T: Clone + PartialEq>(old: &[T], new: &[T]) -> Vec<(u32, T)> {
            new.iter()
                .enumerate()
                .filter(|(i, x)| old.get(*i) != Some(*x))
                .map(|(i, x)| (i as u32, x.clone()))
                .collect()
        }
        encode(&ServerMsg::LayoutDelta {
            hex,
            base: self.version,
            version: new.version,
            nodes: changed(&self.nodes, &new.nodes),
            edges: changed(&self.edges, &new.edges),
            lots: changed(&self.lots, &new.lots),
        })
    }
}

fn to_core(o: &Order) -> Option<build::Order> {
    Some(match *o {
        Order::Road {
            from,
            ctrl,
            to,
            avenue,
        } => {
            let ok = |p: [f32; 2]| p[0].is_finite() && p[1].is_finite();
            if !ok(from) || !ok(to) || ctrl.is_some_and(|c| !ok(c)) {
                return None;
            }
            build::Order::Road {
                from: P::new(from[0], from[1]),
                ctrl: ctrl.map(|c| P::new(c[0], c[1])),
                to: P::new(to[0], to[1]),
                avenue,
            }
        }
        Order::DemolishLot { lot } => build::Order::DemolishLot { lot },
        Order::DemolishRoad { edge } => build::Order::DemolishRoad { edge },
        Order::SetTaxes {
            income,
            sales,
            business,
        } => build::Order::SetTaxes {
            income,
            sales,
            business,
        },
        Order::Zone { lot, kind } => {
            if kind > 3 && !matches!(kind, 7..=11) {
                return None;
            }
            build::Order::Zone {
                lot,
                kind: BuildingKind::from_u8(kind),
            }
        }
    })
}

struct Args {
    cities: u32,
    citizens: u32,
    workers: u32,
    speed: f32,
    start_h: f32,
    port: u16,
    web: String,
    /// Large ready-made cities (as in step 4) instead of growing villages.
    big: bool,
    save: Option<String>,
    fresh: bool,
    /// Game days without logging in after which a city is abandoned.
    abandon_days: f32,
    /// Public subpath without trailing slash ("/city-builder-mmo"), or empty for the root.
    base: String,
}

fn args() -> Args {
    let mut a = Args {
        cities: 3,
        citizens: 30_000,
        workers: 2,
        speed: 60.0,
        start_h: 6.5,
        port: 8080,
        web: "web".into(),
        big: false,
        save: None,
        fresh: false,
        abandon_days: 7.0,
        base: String::new(),
    };
    let v: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < v.len() {
        if v[i] == "--big" || v[i] == "--new" {
            if v[i] == "--big" {
                a.big = true;
            } else {
                a.fresh = true;
            }
            i += 1;
            continue;
        }
        let val = v.get(i + 1).expect("an option is missing its value");
        match v[i].as_str() {
            "--cities" => a.cities = val.parse().expect("--cities"),
            "--citizens" => a.citizens = val.parse().expect("--citizens"),
            "--workers" => a.workers = val.parse().expect("--workers"),
            "--speed" => a.speed = val.parse().expect("--speed"),
            "--start" => a.start_h = val.parse().expect("--start"),
            "--port" => a.port = val.parse().expect("--port"),
            "--web" => a.web = val.clone(),
            "--save" => a.save = Some(val.clone()),
            "--abandon-days" => a.abandon_days = val.parse().expect("--abandon-days"),
            "--base" => {
                let b = val.trim_matches('/');
                a.base = if b.is_empty() {
                    String::new()
                } else {
                    format!("/{b}")
                };
            }
            other => panic!("unknown option: {other}"),
        }
        i += 2;
    }
    if a.save.is_none() && !a.big {
        a.save = Some(DEFAULT_SAVE.into());
    }
    a
}

/// Save file used unless `--save` says otherwise.
const DEFAULT_SAVE: &str = "world.bin";
/// Name the save file had in older versions.
const OLD_SAVE: &str = "mundo.bin";

/// Worlds saved by older versions were called `mundo.bin`: if there is one next to `path` and
/// no `world.bin` yet, it takes the new name.
fn adopt_old_save(path: &str) {
    let new = std::path::Path::new(path);
    if new.file_name().is_none_or(|n| n != DEFAULT_SAVE) || new.exists() {
        return;
    }
    let old = new.with_file_name(OLD_SAVE);
    if old.exists() {
        std::fs::rename(&old, new).expect("could not rename the old world file");
        println!("{} is now {path}", old.display());
    }
}

/// Splits the save file into world and accounts.
fn split_save(d: &[u8]) -> Result<(&[u8], Accounts), String> {
    if d.len() < 16 || &d[..8] != SAVE_MAGIC {
        return Ok((d, Accounts::default()));
    }
    let n = u64::from_le_bytes(d[8..16].try_into().unwrap()) as usize;
    let w = d.get(16..16 + n).ok_or("file cut short")?;
    Ok((w, Accounts::from_bytes(&d[16 + n..])?))
}

/// Saves the world and accounts to `path` without ever leaving a half-written file.
fn save_world(world: &World, acc: &Accounts, path: &str) {
    let t0 = Instant::now();
    let w = world.save();
    let mut data = Vec::with_capacity(w.len() + 1024);
    data.extend_from_slice(SAVE_MAGIC);
    data.extend_from_slice(&(w.len() as u64).to_le_bytes());
    data.extend_from_slice(&w);
    data.extend_from_slice(&acc.to_bytes());
    let tmp = format!("{path}.tmp");
    let r = std::fs::write(&tmp, &data).and_then(|_| std::fs::rename(&tmp, path));
    match r {
        Ok(()) => println!(
            "World saved to {path} ({} KB, {} ms)",
            data.len() / 1024,
            t0.elapsed().as_millis()
        ),
        Err(e) => eprintln!("Could not save the world to {path}: {e}"),
    }
}

fn main() {
    let a = args();
    let params = WorldParams {
        cities: a.cities,
        citizens_per_city: a.citizens,
        workers: a.workers.max(1),
        seed: 42,
        commute_share: 0.15,
        tourism_chance: 0.15,
        step_s: 60,
        congestion_refresh_s: 15 * MINUTE,
        duplicate_every: 0,
        rebalance_every_s: HOUR,
        size_variation: 0.4,
        record_trips: true,
        small_start: !a.big,
    };
    let saved = match &a.save {
        Some(path) if !a.fresh => {
            adopt_old_save(path);
            match std::fs::read(path) {
                Ok(d) => Some(d),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => panic!("could not read the world in {path}: {e}"),
            }
        }
        _ => None,
    };
    let mut acc = Accounts::default();
    let loaded = saved.as_deref().map(|d| {
        let (w, a) = split_save(d)?;
        let w = World::load(params.clone(), w)?;
        acc = a;
        Ok::<World, String>(w)
    });
    let mut world = match loaded {
        Some(Ok(w)) => {
            println!("{} players", acc.players.len());
            println!(
                "World loaded from {}: {} cities, {}",
                a.save.as_deref().unwrap_or(""),
                w.cells.len(),
                fmt(w.now)
            );
            w
        }
        other => {
            if let Some(Err(e)) = other {
                eprintln!("Could not load the world ({e}); starting a new one");
                // The new world will be saved over it: keep a copy of the one we can't read.
                if let Some(p) = &a.save {
                    let secs = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs());
                    let copy = format!("{p}.unreadable-{secs}");
                    std::fs::copy(p, &copy).expect("could not copy the previous world");
                    eprintln!("The previous file is kept in {copy}");
                }
            }
            println!("Generating {} cities...", a.cities);
            let mut w = World::new(params);
            let start = (a.start_h * HOUR as f32) as u32;
            w.run_until(start);
            w
        }
    };
    world.trips.clear();
    world.dirty_layouts.clear();
    let mut layouts = HashMap::new();
    let mut sent = HashMap::new();
    let mut cities = Vec::new();
    let rep = world.report();
    for hex in 0..world.cells.len() as u32 {
        let Some(cell) = world.cell_of(hex) else {
            continue; // abandoned city that already disappeared
        };
        let l = world.layout(hex);
        cities.push(CityInfo {
            hex,
            cell,
            name: world.planet.city_name(cell),
            size: l.size,
            population: rep
                .iter()
                .find(|r| r.hex == hex)
                .map_or(0, |r| r.residents as u32),
            owner: acc.owner_name(hex),
        });
        let land = l.terrain.land;
        println!(
            "  {}: hills ×{:.1}{}{}",
            world.planet.city_name(cell),
            land.hills,
            if land.sea > 0.0 { ", coast" } else { "" },
            if land.river { ", river" } else { "" }
        );
        let s = SentLayout::new(l, 1);
        layouts.insert(hex, s.full(hex));
        sent.insert(hex, s);
    }
    let (otx, orx) = mpsc::channel::<PendingOrder>();
    let (tx, _) = broadcast::channel::<Outgoing>(1024);
    let shared = Arc::new(Shared {
        hello: Mutex::new(ServerMsg::Hello {
            cities,
            planet_seed: world.planet.seed,
            speed: a.speed,
            time: world.now,
        }),
        layouts: Mutex::new(layouts),
        orders: Mutex::new(otx),
        active: Mutex::new(HashMap::new()),
        last_stats: Mutex::new(None),
        tx,
    });

    // Simulation thread: one 60 s game step every 60/speed real seconds.
    let sh = shared.clone();
    let speed = a.speed;
    let save_path = a.save.clone();
    let abandon_s = (a.abandon_days * DAY as f32) as u32;
    std::thread::spawn(move || simulate(world, acc, sh, speed, orx, sent, save_path, abandon_s));

    let rt = tokio::runtime::Runtime::new().unwrap();
    // Ctrl+C: save the world before exiting.
    let stop = shared.orders.lock().unwrap().clone();
    rt.spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            let (reply, _rrx) = tokio::sync::oneshot::channel();
            let _ = stop.send(PendingOrder {
                req: Request::SaveAndExit,
                reply,
            });
        }
    });
    rt.block_on(async move {
        let mut app = Router::new().route("/ws", get(ws_handler));
        if metrics::ENABLED {
            // For Prometheus (see observability/). Does not exist in production builds.
            app = app.route("/metrics", get(|| async { metrics::prometheus() }));
            println!(
                "Metrics for Prometheus at http://localhost:{}/metrics",
                a.port
            );
        }
        let app = app
            .fallback_service(ServeDir::new(&a.web).precompressed_gzip())
            // The browser always asks whether there is a new version: the .js and the .wasm must
            // come from the same build. `private` stops Cloudflare from storing it and replacing
            // the header with its own 4-hour expiry.
            .layer(SetResponseHeaderLayer::if_not_present(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-cache"),
            ))
            .with_state(shared);
        let app = under_base(app, &a.base);
        let addr = SocketAddr::from(([0, 0, 0, 0], a.port));
        println!(
            "Ready: open http://localhost:{}{}/ in the browser",
            a.port, a.base
        );
        let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
        axum::serve(listener, app).await.unwrap();
    });
}

/// Hangs the game under `base`. Without the trailing slash it redirects, because the
/// page's paths are relative.
fn under_base(app: Router, base: &str) -> Router {
    if base.is_empty() {
        return app;
    }
    let bare = base.to_string();
    Router::new()
        .nest_service(base, app)
        .layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let to = (req.uri().path() == bare).then(|| format!("{bare}/"));
                async move {
                    match to {
                        Some(to) => Redirect::temporary(&to).into_response(),
                        None => next.run(req).await,
                    }
                }
            },
        ))
}

fn simulate(
    mut world: World,
    mut acc: Accounts,
    sh: Arc<Shared>,
    speed: f32,
    orders: mpsc::Receiver<PendingOrder>,
    mut sent: HashMap<u32, SentLayout>,
    save_path: Option<String>,
    abandon_s: u32,
) {
    let step_real = Duration::from_secs_f32(world.params.step_s as f32 / speed);
    let mut next = Instant::now();
    let mut n = 0u64;
    loop {
        let cycle_t0 = Instant::now();
        let cycle = measure(M::ServerCycle);
        world.step();
        let now = world.now;
        // Layouts that changed (finished construction, streets, new lots).
        let m = measure(M::ServerLayouts);
        let mut dirty = std::mem::take(&mut world.dirty_layouts);
        dirty.sort_unstable();
        dirty.dedup();
        for hex in dirty {
            if !world.directory.contains_key(&hex) {
                continue; // already disappeared
            }
            // Whoever is already watching the city only gets the changes; the full layout
            // is kept for whoever arrives later.
            let old = &sent[&hex];
            let new = SentLayout::new(world.layout(hex), old.version + 1);
            let delta = old.delta(&new, hex);
            sh.layouts.lock().unwrap().insert(hex, new.full(hex));
            let _ = sh.tx.send(Arc::new((Some(hex), delta)));
            sent.insert(hex, new);
        }
        drop(m);
        // New trips, by city.
        let m = measure(M::ServerTrips);
        let mut by_hex: HashMap<u32, Vec<Trip>> = HashMap::new();
        for (hex, t) in world.trips.drain(..) {
            by_hex.entry(hex).or_default().push(Trip {
                gid: t.gid,
                depart: t.depart,
                arrive: t.arrive,
                path: t.path,
                from_lot: t.from,
                to_lot: t.to,
                highway: t.highway,
                other_hex: t.other_hex,
                vehicle: t.vehicle,
            });
        }
        {
            let mut active = sh.active.lock().unwrap();
            for v in active.values_mut() {
                v.retain(|t| t.arrive > now);
            }
            for (hex, trips) in &by_hex {
                active
                    .entry(*hex)
                    .or_default()
                    .extend(trips.iter().cloned());
            }
        }
        for (hex, trips) in by_hex {
            let _ = sh.tx.send(Arc::new((
                Some(hex),
                encode(&ServerMsg::Trips { hex, trips }),
            )));
        }
        let _ = sh
            .tx
            .send(Arc::new((None, encode(&ServerMsg::Clock { time: now }))));
        if let ServerMsg::Hello { time, .. } = &mut *sh.hello.lock().unwrap() {
            *time = now;
        }
        drop(m);
        if n % 5 == 0 {
            let _m = measure(M::ServerStats);
            let rep = world.report();
            if metrics::ENABLED {
                publish_cities(&world, &rep);
            }
            let stats: Vec<CityStats> = rep
                .iter()
                .map(|r| CityStats {
                    hex: r.hex,
                    present: r.present as u32,
                    visitors: r.visitors as u32,
                    away: r.away as u32,
                    treasury_cents: r.treasury,
                    sales_cents: r.stats.sales,
                    worker: world.directory[&r.hex].0,
                    residents: r.residents as u32,
                    free_homes: r.free_homes as u32,
                    free_jobs: r.free_jobs as u32,
                    free_school_seats: r.free_school_seats as u32,
                    unemployed: r.unemployed,
                    immigrants: r.stats.immigrants as u32,
                    emigrants: r.stats.emigrants as u32,
                    hired_elsewhere: r.stats.hired_elsewhere as u32,
                    income_tax_pct: r.budget.income_tax_pct,
                    sales_tax_pct: r.budget.sales_tax_pct,
                    business_tax_pct: r.budget.business_tax_pct,
                    budget_today: r.budget.today,
                    budget_yesterday: r.budget.yesterday,
                    demand_homes: r.demand_homes,
                    demand_shops: r.demand_shops,
                    demand_jobs: r.demand_jobs,
                    demand_parks: r.demand_parks,
                    demand_fire: r.demand_fire,
                    fires: r.stats.fires as u32,
                    fires_put_out: r.stats.fires_put_out as u32,
                    buildings_burned: r.stats.buildings_burned as u32,
                    demand_police: r.demand_police,
                    demand_health: r.demand_health,
                    crimes: r.stats.crimes as u32,
                    crimes_stopped: r.stats.crimes_stopped as u32,
                    sick_treated: r.stats.sick_treated as u32,
                    sick_untreated: r.stats.sick_untreated as u32,
                    demand_industry: r.demand_industry,
                    goods_produced: r.stats.goods_produced,
                    goods_sold: r.stats.goods_sold,
                    goods_from_neighbors: r.stats.goods_from_neighbors,
                    goods_exported: r.stats.goods_exported,
                    goods_imported: r.stats.goods_imported,
                    births: r.stats.births as u32,
                    deaths: r.stats.deaths as u32,
                    couples: r.stats.couples as u32,
                    moved_out: r.stats.moved_out as u32,
                    ages: r.ages,
                    abandoned: r.abandoned,
                    moved_in: r.stats.moved_in as u32,
                    moved_away: r.stats.moved_away as u32,
                    choices: r.stats.choices.map(|n| n as u32),
                    health: r.health,
                })
                .collect();
            let bytes = encode(&ServerMsg::Stats { cities: stats });
            *sh.last_stats.lock().unwrap() = Some(bytes.clone());
            let _ = sh.tx.send(Arc::new((None, bytes)));
        }
        // Cities whose owner has not logged in for days: they are abandoned.
        let m = measure(M::ServerAbandonments);
        if now % HOUR == 0 {
            for hex in acc.inactive(now, abandon_s) {
                let name = world.planet.city_name(world.cells[hex as usize]);
                acc.take_away(hex);
                match world.abandon(hex) {
                    Ok(_) => println!("{name} has been abandoned: its residents are leaving"),
                    Err(e) => eprintln!("Could not abandon {name}: {e}"),
                }
                set_owner(&sh, hex, String::new());
            }
        }
        // Abandoned cities that have emptied out: they disappear.
        for hex in std::mem::take(&mut world.destroyed) {
            sent.remove(&hex);
            sh.layouts.lock().unwrap().remove(&hex);
            sh.active.lock().unwrap().remove(&hex);
            if let ServerMsg::Hello { cities, .. } = &mut *sh.hello.lock().unwrap() {
                cities.retain(|c| c.hex != hex);
            }
            let _ = sh
                .tx
                .send(Arc::new((None, encode(&ServerMsg::CityGone { hex }))));
            println!("An abandoned city has emptied out and disappeared (free hexagon)");
        }
        drop(m);
        // Save every game hour.
        if now % HOUR == 0 {
            if let Some(p) = &save_path {
                let _m = measure(M::ServerSave);
                save_world(&world, &acc, p);
            }
        }
        drop(cycle);
        if metrics::ENABLED {
            let used = cycle_t0.elapsed().as_secs_f64();
            metrics::set(
                "sim_cycle_budget_usage",
                "Fraction of a step's real time spent simulating it (over 1: the simulation can't keep up).",
                String::new(),
                used / step_real.as_secs_f64(),
            );
            metrics::set(
                "sim_game_clock_seconds",
                "World clock (game seconds).",
                String::new(),
                now as f64,
            );
            metrics::set(
                "sim_connected_clients",
                "Clients connected over WebSocket.",
                String::new(),
                sh.tx.receiver_count() as f64,
            );
            metrics::flush();
        }
        if n % 60 == 0 {
            println!(
                "{} · {} clients connected",
                fmt(now),
                sh.tx.receiver_count()
            );
        }
        n += 1;
        next += step_real;
        // Until the next step is due, handle player orders. They are applied
        // between steps, so the simulation stays deterministic.
        loop {
            let now_i = Instant::now();
            if next <= now_i {
                if metrics::ENABLED {
                    metrics::set(
                        "sim_cycle_delay_seconds",
                        "How late the step starts compared to its due time (0 if on time).",
                        String::new(),
                        (now_i - next).as_secs_f64(),
                    );
                    if now_i - next > step_real {
                        metrics::add(
                            "sim_cycle_late_steps_total",
                            "Steps that started more than one step late (real time was lost).",
                            String::new(),
                            1.0,
                        );
                    }
                }
                if now_i - next > step_real {
                    next = now_i; // we are late: don't accumulate delay
                }
                break;
            }
            match orders.recv_timeout(next - now_i) {
                Ok(o) => {
                    let command = measure(M::ServerCommand);
                    let r = match o.req {
                        Request::Order { hex, order, player } => Answer::result(
                            acc.check_owner(player, hex)
                                .inspect(|_| acc.touch(player.unwrap(), world.now))
                                .and_then(|_| match to_core(&order) {
                                    Some(core) => world.order(hex, core),
                                    None => Err("Invalid order".into()),
                                }),
                        ),
                        Request::Found { cell, player } => Answer::result(found(
                            &mut world, &mut acc, &sh, &mut sent, cell, player,
                        )),
                        Request::Claim { hex, player } => {
                            Answer::result(claim(&world, &mut acc, &sh, hex, player))
                        }
                        Request::Register { name } => match acc.register(&name, world.now) {
                            Ok(id) => {
                                println!("New player: {}", acc.player(id).name);
                                account(&acc, id)
                            }
                            Err(e) => Answer::result(Err(e)),
                        },
                        Request::Login { token } => match acc.login(&token, world.now) {
                            Some(id) => account(&acc, id),
                            None => Answer {
                                msg: ServerMsg::LoginFailed {
                                    message: "Your account does not exist in this world".into(),
                                },
                                player: None,
                            },
                        },
                        Request::SaveAndExit => {
                            if let Some(p) = &save_path {
                                save_world(&world, &acc, p);
                            }
                            std::process::exit(0);
                        }
                    };
                    drop(command);
                    metrics::flush();
                    let _ = o.reply.send(r);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => std::thread::sleep(next - now_i),
            }
        }
    }
}

/// Per-city indicators for Prometheus (only with metrics).
fn publish_cities(world: &World, rep: &[sim_core::world::CityReport]) {
    for r in rep {
        let lab = || {
            format!(
                "hex=\"{}\",city=\"{}\"",
                r.hex,
                metrics::label(&world.planet.city_name(world.cells[r.hex as usize]))
            )
        };
        metrics::set(
            "sim_city_residents",
            "Residents registered in the city.",
            lab(),
            r.residents as f64,
        );
        metrics::set(
            "sim_city_present",
            "People currently in the city (residents and visitors).",
            lab(),
            r.present as f64,
        );
        metrics::set(
            "sim_city_visitors",
            "Visitors from other cities.",
            lab(),
            r.visitors as f64,
        );
        metrics::counter(
            "sim_city_events_total",
            "Citizen events handled in the city.",
            lab(),
            r.stats.events as f64,
        );
        metrics::counter(
            "sim_city_trips_total",
            "Trips computed inside the city.",
            lab(),
            r.stats.trips as f64,
        );
        metrics::set(
            "sim_city_worker",
            "Worker that simulates the city.",
            lab(),
            world.directory[&r.hex].0 as f64,
        );
        metrics::set(
            "sim_city_congestion_mean_seconds",
            "Mean time to refresh congestion (CCH) in the city.",
            lab(),
            r.cch_refresh_avg.as_secs_f64(),
        );
    }
}

/// Account data, for whoever just logged in.
fn account(acc: &Accounts, id: usize) -> Answer {
    let p = acc.player(id);
    Answer {
        msg: ServerMsg::Account {
            name: p.name.clone(),
            token: p.token.clone(),
            cities: p.cities.clone(),
        },
        player: Some(id),
    }
}

/// A player claims a city without an owner.
fn claim(
    world: &World,
    acc: &mut Accounts,
    sh: &Shared,
    hex: u32,
    player: Option<usize>,
) -> Result<String, String> {
    let id = player.ok_or("Enter your name to claim a city")?;
    if world.cell_of(hex).is_none() {
        return Err("That city does not exist".into());
    }
    if world.abandoned.contains(&hex) {
        return Err("This city is abandoned: its residents are leaving".into());
    }
    if let Some(o) = acc.owner(hex) {
        return Err(format!(
            "This city already belongs to {}",
            acc.player(o).name
        ));
    }
    acc.can_take(id)?;
    acc.give(id, hex);
    let owner = acc.player(id).name.clone();
    set_owner(sh, hex, owner.clone());
    let name = world.planet.city_name(world.cells[hex as usize]);
    println!("{owner} now runs {name}");
    Ok(format!("{name} is yours"))
}

/// Changes a city's owner in the greeting and tells everyone.
fn set_owner(sh: &Shared, hex: u32, owner: String) {
    if let ServerMsg::Hello { cities, .. } = &mut *sh.hello.lock().unwrap() {
        if let Some(c) = cities.iter_mut().find(|c| c.hex == hex) {
            c.owner = owner.clone();
        }
    }
    let _ = sh.tx.send(Arc::new((
        None,
        encode(&ServerMsg::CityOwner { hex, owner }),
    )));
}

/// Founds a city and announces it to everyone.
fn found(
    world: &mut World,
    acc: &mut Accounts,
    sh: &Shared,
    sent: &mut HashMap<u32, SentLayout>,
    cell: u64,
    player: Option<usize>,
) -> Result<String, String> {
    let id = player.ok_or("Enter your name to found a city")?;
    acc.can_take(id)?;
    let hex = world.found_city(cell)?;
    acc.give(id, hex);
    let l = SentLayout::new(world.layout(hex), 1);
    let name = world.planet.city_name(cell);
    let info = CityInfo {
        hex,
        cell,
        name: name.clone(),
        size: l.size,
        population: 0,
        owner: acc.player(id).name.clone(),
    };
    sh.layouts.lock().unwrap().insert(hex, l.full(hex));
    sent.insert(hex, l);
    if let ServerMsg::Hello { cities, .. } = &mut *sh.hello.lock().unwrap() {
        cities.push(info.clone());
    }
    let _ = sh.tx.send(Arc::new((
        None,
        encode(&ServerMsg::CityFounded { city: info }),
    )));
    println!("City founded: {name} (hexagon {cell:x})");
    Ok(format!("{name} founded"))
}

async fn ws_handler(ws: WebSocketUpgrade, State(sh): State<Arc<Shared>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| client(socket, sh))
}

async fn client(mut socket: WebSocket, sh: Arc<Shared>) {
    let mut rx = sh.tx.subscribe();
    let hello = encode(&*sh.hello.lock().unwrap());
    if socket.send(Message::Binary(hello.into())).await.is_err() {
        return;
    }
    let stats = sh.last_stats.lock().unwrap().clone();
    if let Some(b) = stats {
        let _ = socket.send(Message::Binary(b.into())).await;
    }
    let mut watching: Option<u32> = None;
    // Account this client is logged into (None: only watching).
    let mut player: Option<usize> = None;
    loop {
        tokio::select! {
            msg = socket.recv() => {
                let Some(Ok(msg)) = msg else { break };
                if let Message::Binary(b) = msg {
                    let m = decode::<ClientMsg>(&b);
                    let req = match &m {
                        Some(ClientMsg::Order { hex, order }) => Some(Request::Order { hex: *hex, order: order.clone(), player }),
                        Some(ClientMsg::FoundCity { cell }) => Some(Request::Found { cell: *cell, player }),
                        Some(ClientMsg::ClaimCity { hex }) => Some(Request::Claim { hex: *hex, player }),
                        Some(ClientMsg::Register { name }) => Some(Request::Register { name: name.clone() }),
                        Some(ClientMsg::Login { token }) => Some(Request::Login { token: token.clone() }),
                        _ => None,
                    };
                    if let Some(req) = req {
                        let (reply, rrx) = tokio::sync::oneshot::channel();
                        let _ = sh.orders.lock().unwrap().send(PendingOrder { req, reply });
                        let a = rrx.await.unwrap_or_else(|_| Answer::result(Err("The server is not responding".into())));
                        if a.player.is_some() {
                            player = a.player;
                        }
                        if socket.send(Message::Binary(encode(&a.msg).into())).await.is_err() { break; }
                    } else if let Some(ClientMsg::Watch { hex }) = m {
                        let Some(layout) = sh.layouts.lock().unwrap().get(&hex).cloned() else { continue };
                        watching = Some(hex);
                        if socket.send(Message::Binary(layout.into())).await.is_err() { break; }
                        let trips = sh.active.lock().unwrap().get(&hex).cloned().unwrap_or_default();
                        let m = encode(&ServerMsg::Trips { hex, trips });
                        if socket.send(Message::Binary(m.into())).await.is_err() { break; }
                    }
                }
            }
            out = rx.recv() => {
                match out {
                    Ok(m) => {
                        let (hex, bytes) = &*m;
                        if hex.is_none() || *hex == watching {
                            if socket.send(Message::Binary(bytes.clone().into())).await.is_err() { break; }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        }
    }
}
