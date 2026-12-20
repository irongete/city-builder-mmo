//! Servidor de juego: el mundo simula en (múltiplos del) tiempo real y los clientes web
//! lo miran por WebSocket. También sirve los ficheros del cliente desde `web/`.
//!
//! Uso: cargo run --release -p server -- [--cities 3] [--citizens 30000] [--workers 2]
//!                                       [--speed 60] [--start 6.5] [--port 8080] [--web web]

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use protocol::{decode, encode, CityInfo, CityStats, ClientMsg, ServerMsg, Trip};
use sim_core::time::{fmt, HOUR, MINUTE};
use sim_core::world::{World, WorldParams};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tower_http::services::ServeDir;

/// Un mensaje ya codificado, con la ciudad a la que se refiere (None = para todos).
type Outgoing = Arc<(Option<u32>, Vec<u8>)>;

struct Shared {
    hello: Mutex<ServerMsg>,
    layouts: HashMap<u32, Vec<u8>>,
    /// Viajes en curso por ciudad, para quien empieza a mirarla.
    active: Mutex<HashMap<u32, Vec<Trip>>>,
    last_stats: Mutex<Option<Vec<u8>>>,
    tx: broadcast::Sender<Outgoing>,
}

struct Args {
    cities: u32,
    citizens: u32,
    workers: u32,
    speed: f32,
    start_h: f32,
    port: u16,
    web: String,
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
    };
    let v: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i + 1 < v.len() {
        let val = &v[i + 1];
        match v[i].as_str() {
            "--cities" => a.cities = val.parse().expect("--cities"),
            "--citizens" => a.citizens = val.parse().expect("--citizens"),
            "--workers" => a.workers = val.parse().expect("--workers"),
            "--speed" => a.speed = val.parse().expect("--speed"),
            "--start" => a.start_h = val.parse().expect("--start"),
            "--port" => a.port = val.parse().expect("--port"),
            "--web" => a.web = val.clone(),
            other => panic!("opción desconocida: {other}"),
        }
        i += 2;
    }
    a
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
    };
    println!("Generando {} ciudades...", a.cities);
    let mut world = World::new(params);
    let start = (a.start_h * HOUR as f32) as u32;
    world.run_until(start);
    world.trips.clear();
    let mut layouts = HashMap::new();
    let mut cities = Vec::new();
    for hex in 0..a.cities {
        let l = world.layout(hex);
        cities.push(CityInfo {
            hex,
            w: l.w,
            h: l.h,
            population: world.params.city_size(hex),
        });
        layouts.insert(
            hex,
            encode(&ServerMsg::Layout {
                hex,
                w: l.w,
                h: l.h,
                gateway: l.gateway,
                kinds: l.kinds,
            }),
        );
    }
    let (tx, _) = broadcast::channel::<Outgoing>(1024);
    let shared = Arc::new(Shared {
        hello: Mutex::new(ServerMsg::Hello {
            cities,
            speed: a.speed,
            time: world.now,
        }),
        layouts,
        active: Mutex::new(HashMap::new()),
        last_stats: Mutex::new(None),
        tx,
    });

    // Hilo de simulación: un paso de 60 s de juego cada 60/speed segundos reales.
    let sh = shared.clone();
    let speed = a.speed;
    std::thread::spawn(move || simulate(world, sh, speed));

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async move {
        let app = Router::new()
            .route("/ws", get(ws_handler))
            .fallback_service(ServeDir::new(&a.web))
            .with_state(shared);
        let addr = SocketAddr::from(([0, 0, 0, 0], a.port));
        println!("Listo: abre http://localhost:{} en el navegador", a.port);
        let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
        axum::serve(listener, app).await.unwrap();
    });
}

fn simulate(mut world: World, sh: Arc<Shared>, speed: f32) {
    let step_real = Duration::from_secs_f32(world.params.step_s as f32 / speed);
    let mut next = Instant::now();
    let mut n = 0u64;
    loop {
        world.step();
        let now = world.now;
        // Viajes nuevos, por ciudad.
        let mut by_hex: HashMap<u32, Vec<Trip>> = HashMap::new();
        for (hex, t) in world.trips.drain(..) {
            by_hex.entry(hex).or_default().push(Trip {
                gid: t.gid,
                depart: t.depart,
                arrive: t.arrive,
                path: t.path,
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
        if n % 5 == 0 {
            let stats: Vec<CityStats> = world
                .report()
                .iter()
                .map(|r| CityStats {
                    hex: r.hex,
                    present: r.present as u32,
                    visitors: r.visitors as u32,
                    away: r.away as u32,
                    treasury_cents: r.treasury,
                    sales_cents: r.stats.sales,
                    worker: world.directory[&r.hex].0,
                })
                .collect();
            let bytes = encode(&ServerMsg::Stats { cities: stats });
            *sh.last_stats.lock().unwrap() = Some(bytes.clone());
            let _ = sh.tx.send(Arc::new((None, bytes)));
        }
        if n % 60 == 0 {
            println!(
                "{} · {} clientes conectados",
                fmt(now),
                sh.tx.receiver_count()
            );
        }
        n += 1;
        next += step_real;
        let now_i = Instant::now();
        if next > now_i {
            std::thread::sleep(next - now_i);
        } else {
            next = now_i; // vamos tarde: no acumular retraso
        }
    }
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
    loop {
        tokio::select! {
            msg = socket.recv() => {
                let Some(Ok(msg)) = msg else { break };
                if let Message::Binary(b) = msg {
                    if let Some(ClientMsg::Watch { hex }) = decode::<ClientMsg>(&b) {
                        let Some(layout) = sh.layouts.get(&hex) else { continue };
                        watching = Some(hex);
                        if socket.send(Message::Binary(layout.clone().into())).await.is_err() { break; }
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
