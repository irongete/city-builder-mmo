//! Cliente 3D (Rust → wasm con Bevy). Réplica de la ciudad que se mira: recibe del
//! servidor el plano (cruces, calles curvas, solares) y los viajes, y los dibuja en 3D.
//! Las herramientas de construcción solo envían órdenes: el servidor decide.
//!
//! Todo el arte sale de `web/assets/catalog.json` (ver `catalog.rs`) y la interfaz es
//! HTML + `web/theme.css`, así que se puede cambiar sin tocar este código.

mod catalog;
mod geom;
mod planet_view;
mod web;

use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::prelude::*;
use catalog::{rgb, Catalog, Visual};
use geom::{bezier, V2};
use planet_view::Globe;
use protocol::terrain::{Profile, Terrain, BRIDGE_COST_MULT, MAX_BRIDGE_M, WATER_LEVEL};
use protocol::{kind, CityInfo, CityStats, ClientMsg, Edge, Lot, Order, ServerMsg, Trip};
use std::collections::{HashMap, HashSet};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    web::start()?;
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                canvas: Some("#game".into()),
                fit_canvas_to_parent: true,
                prevent_default_event_handling: true,
                ..default()
            }),
            ..default()
        }))
        .insert_resource(ClearColor(Color::srgb(0.53, 0.70, 0.86)))
        .init_resource::<View>()
        .init_resource::<Rig>()
        .init_resource::<ToolState>()
        .init_resource::<WaitingAssets>()
        .init_resource::<Cars>()
        .init_resource::<Globe>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                load_catalog,
                network,
                ui_events,
                account_ui,
                mode_switch,
                planet_view::planet_system,
                rebuild_city,
                camera_control,
                tools,
                cars,
                exit_label,
                hud,
            )
                .chain(),
        )
        .run();
    Ok(())
}

// ---------------------------------------------------------------------------
// Estado
// ---------------------------------------------------------------------------

#[derive(Resource)]
struct Art(Catalog);

/// Piezas del catálogo que se esperan para redibujar la ciudad.
#[derive(Resource, Default)]
struct WaitingAssets(Vec<UntypedHandle>);

struct LayoutData {
    size: f32,
    gateway: u32,
    nodes: Vec<V2>,
    edges: Vec<Edge>,
    lots: Vec<Lot>,
    /// (cruce, cruce) → (tramo, al revés)
    edge_of: HashMap<(u32, u32), (usize, bool)>,
    edge_len: Vec<f32>,
    neighbors: Vec<u32>,
    /// Carretera hacia las ciudades vecinas: de la entrada hacia fuera del terreno.
    highway: Option<(V2, V2)>,
    version: u32,
    terrain: Terrain,
    /// Perfil de altura de cada tramo (y el de la carretera entre ciudades).
    profiles: Vec<Profile>,
    hw_profile: Option<Profile>,
    /// Altura de cada cruce (la más alta de los tramos que llegan).
    node_elev: Vec<f32>,
}

impl LayoutData {
    #[allow(clippy::too_many_arguments)]
    fn new(
        size: f32,
        gateway: u32,
        nodes: Vec<V2>,
        edges: Vec<Edge>,
        lots: Vec<Lot>,
        neighbors: Vec<u32>,
        version: u32,
        terrain: Terrain,
    ) -> Self {
        let mut l = LayoutData {
            terrain,
            profiles: Vec::new(),
            hw_profile: None,
            node_elev: Vec::new(),
            size,
            gateway,
            nodes,
            edges,
            lots,
            edge_of: HashMap::new(),
            edge_len: Vec::new(),
            neighbors,
            highway: None,
            version,
        };
        l.derive();
        l
    }

    /// Datos que se calculan a partir del plano (al recibirlo o al aplicar cambios).
    fn derive(&mut self) {
        self.edge_of.clear();
        self.edge_len.clear();
        for (i, e) in self.edges.iter().enumerate() {
            self.edge_of.insert((e.a, e.b), (i, false));
            self.edge_of.insert((e.b, e.a), (i, true));
            self.edge_len.push(geom::curve_len(
                self.nodes[e.a as usize],
                V2::new(e.ctrl[0], e.ctrl[1]),
                self.nodes[e.b as usize],
            ));
        }
        self.highway = highway_of(self.size, self.gateway, &self.lots, &self.neighbors);
        let pr =
            |a: V2, c: V2, b: V2| Profile::of(&self.terrain, [a.x, a.y], [c.x, c.y], [b.x, b.y]);
        self.profiles = self
            .edges
            .iter()
            .map(|e| {
                pr(
                    self.nodes[e.a as usize],
                    V2::new(e.ctrl[0], e.ctrl[1]),
                    self.nodes[e.b as usize],
                )
            })
            .collect();
        self.hw_profile = self.highway.map(|(a, b)| pr(a, (a + b) / 2.0, b));
        self.node_elev = self
            .nodes
            .iter()
            .map(|p| self.terrain.height(p.x, p.y))
            .collect();
        for (e, p) in self.edges.iter().zip(&self.profiles) {
            if e.kind == kind::DEAD_ROAD {
                continue;
            }
            let (ha, hb) = (p.elev[0], *p.elev.last().unwrap());
            let na = &mut self.node_elev[e.a as usize];
            *na = na.max(ha);
            let nb = &mut self.node_elev[e.b as usize];
            *nb = nb.max(hb);
        }
    }

    /// Altura del suelo donde se apoya un edificio (la más baja de sus esquinas, para que
    /// no quede flotando).
    fn lot_ground(&self, p: V2) -> f32 {
        [
            (-8.0, -8.0),
            (8.0, -8.0),
            (-8.0, 8.0),
            (8.0, 8.0),
            (0.0, 0.0),
        ]
        .iter()
        .map(|(dx, dy)| self.terrain.height(p.x + dx, p.y + dy))
        .fold(f32::MAX, f32::min)
    }
}

/// Pone `x` en la posición `i`, alargando la lista si hace falta.
fn set_at<T: Clone>(v: &mut Vec<T>, i: u32, x: T) {
    let i = i as usize;
    if i >= v.len() {
        v.resize(i + 1, x.clone());
    }
    v[i] = x;
}

/// Largo de la carretera entre ciudades que se dibuja fuera del terreno (m).
const HIGHWAY_M: f32 = 1200.0;

fn highway_of(size: f32, gateway: u32, lots: &[Lot], neighbors: &[u32]) -> Option<(V2, V2)> {
    if neighbors.is_empty() {
        return None;
    }
    let g = lots.get(gateway as usize)?;
    let a = V2::new(g.pos[0], g.pos[1]);
    let dir = (a - V2::splat(size / 2.0)).normalize_or(V2::NEG_X);
    Some((a, a + dir * HIGHWAY_M))
}

#[derive(Resource, Default)]
struct View {
    hex: Option<u32>,
    /// Impuestos recién pedidos (renta, ventas, cuándo), hasta que el servidor los confirme.
    tax_sent: Option<(u8, u8, u8, f64)>,
    layout: Option<LayoutData>,
    dirty: bool,
    trips: Vec<Trip>,
    server_time: f64,
    clock_at_ms: f64,
    speed: f64,
    stats: Vec<CityStats>,
    /// (id, habitantes, nombre)
    cities: Vec<(u32, u32, String)>,
    toast_until: f64,
    last_hud: f64,
    /// Tu cuenta: nombre y ciudades que gobiernas (None: solo miras).
    me: Option<String>,
    my_cities: Vec<u32>,
    /// Dueño de cada ciudad (vacío: sin dueño).
    owners: std::collections::HashMap<u32, String>,
    /// Lo último puesto en el panel del dueño, para no reescribirlo sin cambios.
    owner_panel: String,
}

impl View {
    fn game_time(&self) -> f64 {
        let ahead = (web::now_ms() - self.clock_at_ms) / 1000.0 * self.speed;
        self.server_time + ahead.clamp(0.0, 90.0)
    }
    /// ¿Puedes construir en la ciudad que miras?
    fn can_build(&self) -> bool {
        self.hex.is_some_and(|h| self.my_cities.contains(&h))
    }
    fn my_stats(&self) -> Option<&CityStats> {
        self.stats.iter().find(|s| Some(s.hex) == self.hex)
    }
}

/// Cámara tipo city builder: gira alrededor de un punto del suelo.
#[derive(Resource)]
struct Rig {
    focus: Vec2,
    yaw: f32,
    pitch: f32,
    dist: f32,
    centered: bool,
}

impl Default for Rig {
    fn default() -> Self {
        Rig {
            focus: Vec2::ZERO,
            yaw: 3.75,
            pitch: 0.65,
            dist: 700.0,
            centered: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Tool {
    #[default]
    Look,
    Road,
    Avenue,
    Curve,
    Grid,
    Zone(u8),
    Demolish,
}

/// Lado de manzana de la herramienta de rejilla (m).
const GRID_STEP: f32 = 96.0;

impl Tool {
    fn from_name(s: &str) -> Tool {
        match s {
            "road" => Tool::Road,
            "avenue" => Tool::Avenue,
            "curve" => Tool::Curve,
            "grid" => Tool::Grid,
            "demolish" => Tool::Demolish,
            "residential" => Tool::Zone(kind::RESIDENTIAL),
            "shop" => Tool::Zone(kind::SHOP),
            "office" => Tool::Zone(kind::OFFICE),
            "school" => Tool::Zone(kind::SCHOOL),
            "park" => Tool::Zone(kind::PARK),
            "fire" => Tool::Zone(kind::FIRE_STATION),
            "police" => Tool::Zone(kind::POLICE),
            "clinic" => Tool::Zone(kind::CLINIC),
            "industry" => Tool::Zone(kind::INDUSTRY),
            _ => Tool::Look,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Tool::Look => "look",
            Tool::Road => "road",
            Tool::Avenue => "avenue",
            Tool::Curve => "curve",
            Tool::Grid => "grid",
            Tool::Demolish => "demolish",
            Tool::Zone(kind::RESIDENTIAL) => "residential",
            Tool::Zone(kind::SHOP) => "shop",
            Tool::Zone(kind::OFFICE) => "office",
            Tool::Zone(kind::PARK) => "park",
            Tool::Zone(kind::FIRE_STATION) => "fire",
            Tool::Zone(kind::POLICE) => "police",
            Tool::Zone(kind::CLINIC) => "clinic",
            Tool::Zone(kind::INDUSTRY) => "industry",
            Tool::Zone(_) => "school",
        }
    }
}

#[derive(Resource, Default)]
struct ToolState {
    tool: Tool,
    /// Puntos ya fijados de la calle en curso (inicio, y control si es curva).
    points: Vec<V2>,
    /// Solares ya pedidos en este trazo de pintura de zona.
    painted: HashSet<u32>,
}

#[derive(Component)]
struct CityPart;
#[derive(Component)]
struct EmptyLotMark;
#[derive(Component)]
struct Car;

#[derive(Resource, Default)]
struct Cars {
    /// Coches y camiones (cada uno con su forma del catálogo), por `Trip::vehicle`.
    pools: [Vec<Entity>; 2],
    /// Formas ya creadas de cada tipo, para no rehacer mallas por cada vehículo.
    models: [Vec<Shape>; 2],
}

// ---------------------------------------------------------------------------
// Arranque
// ---------------------------------------------------------------------------

fn setup(mut commands: Commands) {
    commands.spawn((
        Camera3d::default(),
        // Plano cercano a 1 m: más precisión de profundidad para capas finas (calles).
        Projection::Perspective(PerspectiveProjection {
            near: 1.0,
            far: 60_000.0,
            ..default()
        }),
        Transform::from_xyz(0.0, 500.0, 500.0),
    ));
    commands.spawn((
        DirectionalLight {
            color: Color::srgb(1.0, 0.94, 0.84),
            illuminance: 11_200.0,
            shadow_maps_enabled: true,
            ..default()
        },
        bevy::light::CascadeShadowConfigBuilder {
            first_cascade_far_bound: 55.0,
            maximum_distance: 300.0,
            ..default()
        }
        .build(),
        Transform::from_xyz(510.0, 590.0, -425.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.82, 0.91, 1.0),
        brightness: 710.0,
        ..default()
    });
}

fn load_catalog(mut commands: Commands, art: Option<Res<Art>>, mut view: ResMut<View>) {
    if let Some(text) = web::take_catalog() {
        let cat = catalog::parse(&text).unwrap_or_else(|e| {
            web::set_html(
                "status",
                &format!("catalog.json no es válido ({e}); uso el de reserva"),
            );
            catalog::parse(catalog::DEFAULT).expect("catálogo de reserva")
        });
        commands.insert_resource(Art(cat));
        view.dirty = true;
    }
    let _ = art;
}

// ---------------------------------------------------------------------------
// Red
// ---------------------------------------------------------------------------

fn network(mut view: ResMut<View>, mut tool: ResMut<ToolState>, mut globe: ResMut<Globe>) {
    for m in web::take_messages() {
        match m {
            ServerMsg::Hello {
                cities,
                planet_seed,
                speed,
                time,
            } => {
                view.cities = cities
                    .iter()
                    .map(|c| (c.hex, c.population, c.name.clone()))
                    .collect();
                view.owners = cities.iter().map(|c| (c.hex, c.owner.clone())).collect();
                // Volver a entrar con la cuenta de la última vez.
                if let Some(token) = web::stored(TOKEN_KEY) {
                    web::send(&ClientMsg::Login { token });
                }
                globe.planet = Some(protocol::planet::Planet::new(planet_seed));
                globe.set_cities(cities);
                view.speed = speed as f64;
                view.server_time = time as f64;
                view.clock_at_ms = web::now_ms();
                render_city_buttons(&view);
                if view.hex.is_none() {
                    if let Some(&(h, _, _)) = view.cities.first() {
                        watch(&mut view, h);
                    }
                }
            }
            ServerMsg::Layout {
                hex,
                size,
                gateway,
                nodes,
                edges,
                lots,
                neighbors,
                version,
                terrain,
            } => {
                if Some(hex) != view.hex {
                    continue;
                }
                let nodes: Vec<V2> = nodes.iter().map(|p| V2::new(p[0], p[1])).collect();
                view.layout = Some(LayoutData::new(
                    size, gateway, nodes, edges, lots, neighbors, version, terrain,
                ));
                view.dirty = true;
                tool.painted.clear();
            }
            ServerMsg::LayoutDelta {
                hex,
                base,
                version,
                nodes,
                edges,
                lots,
            } => {
                if Some(hex) != view.hex {
                    continue;
                }
                match view.layout.as_mut() {
                    Some(l) if l.version == base => {
                        for (i, p) in nodes {
                            set_at(&mut l.nodes, i, V2::new(p[0], p[1]));
                        }
                        for (i, e) in edges {
                            set_at(&mut l.edges, i, e);
                        }
                        for (i, x) in lots {
                            set_at(&mut l.lots, i, x);
                        }
                        l.version = version;
                        l.derive();
                        view.dirty = true;
                    }
                    // Nos falta algún cambio: pedir el plano entero.
                    _ => web::send(&ClientMsg::Watch { hex }),
                }
            }
            ServerMsg::Trips { hex, trips } => {
                if Some(hex) == view.hex {
                    view.trips.extend(trips);
                }
            }
            ServerMsg::Clock { time } => {
                view.server_time = time as f64;
                view.clock_at_ms = web::now_ms();
            }
            ServerMsg::Stats { cities } => {
                for c in &cities {
                    if let Some(x) = view.cities.iter_mut().find(|x| x.0 == c.hex) {
                        x.1 = c.residents;
                    }
                    if let Some(x) = globe.cities.iter_mut().find(|x| x.hex == c.hex) {
                        x.population = c.residents;
                    }
                }
                view.stats = cities;
                render_city_buttons(&view);
            }
            ServerMsg::CityFounded { city } => {
                view.cities
                    .push((city.hex, city.population, city.name.clone()));
                view.owners.insert(city.hex, city.owner.clone());
                if view.me.as_deref() == Some(city.owner.as_str()) {
                    view.my_cities.push(city.hex);
                }
                // Si la hemos fundado nosotros, entramos en ella.
                if globe.pending_found == Some(city.cell) {
                    globe.pending_found = None;
                    globe.enter_request = Some(city.hex);
                }
                globe.add_city(city);
                render_city_buttons(&view);
            }
            ServerMsg::OrderResult { ok, message } => toast(&mut view, ok, &message),
            ServerMsg::Account {
                name,
                token,
                cities,
            } => {
                let first = view.me.is_none();
                web::store(TOKEN_KEY, Some(&token));
                // Al entrar, ir a tu ciudad.
                if first && !globe.on {
                    if let Some(&h) = cities.first() {
                        if view.hex != Some(h) {
                            watch(&mut view, h);
                        }
                    }
                }
                view.me = Some(name);
                view.my_cities = cities;
                render_city_buttons(&view);
            }
            ServerMsg::LoginFailed { message } => {
                web::store(TOKEN_KEY, None);
                toast(&mut view, false, &message);
            }
            ServerMsg::CityOwner { hex, owner } => {
                if view.me.as_deref() == Some(owner.as_str()) && !view.my_cities.contains(&hex) {
                    view.my_cities.push(hex);
                }
                if let Some(c) = globe.cities.iter().find(|c| c.hex == hex).cloned() {
                    globe.add_city(CityInfo {
                        owner: owner.clone(),
                        ..c
                    });
                }
                view.owners.insert(hex, owner);
                render_city_buttons(&view);
            }
            ServerMsg::CityGone { hex } => {
                let name = globe.name(hex);
                view.cities.retain(|c| c.0 != hex);
                view.owners.remove(&hex);
                view.my_cities.retain(|&c| c != hex);
                view.stats.retain(|s| s.hex != hex);
                globe.remove_city(hex);
                if view.hex == Some(hex) {
                    if let Some(&(h, _, _)) = view.cities.first() {
                        watch(&mut view, h);
                    }
                }
                render_city_buttons(&view);
                toast(
                    &mut view,
                    true,
                    &format!(
                        "{name} se ha quedado vacía y ha desaparecido: su hexágono está libre"
                    ),
                );
            }
        }
    }
}

/// Clave de la cuenta en el almacenamiento del navegador.
const TOKEN_KEY: &str = "cbmmo-token";

fn toast(view: &mut View, ok: bool, message: &str) {
    let cls = if ok { "ok" } else { "err" };
    web::set_html(
        "toast",
        &format!("<div class='{cls}'>{}</div>", esc(message)),
    );
    web::set_visible("toast", true);
    view.toast_until = web::now_ms() + 3500.0;
}

/// Panel de la cuenta y del dueño de la ciudad que miras; sin permiso para construir,
/// la barra solo deja mirar (lo decide `theme.css` con la clase `readonly`).
fn account_ui(mut view: ResMut<View>, mut tool: ResMut<ToolState>, globe: Res<Globe>) {
    let can = view.can_build();
    web::body_class("readonly", !can);
    if !can && tool.tool != Tool::Look {
        set_tool(&mut tool, Tool::Look);
    }
    let me = view.me.clone();
    let owner = view
        .hex
        .and_then(|h| view.owners.get(&h).cloned())
        .unwrap_or_default();
    let abandoned = view.my_stats().is_some_and(|s| s.abandoned);
    let html = match (&me, view.hex) {
        (_, None) => String::new(),
        _ if globe.on => String::new(),
        _ if abandoned => {
            "Ciudad abandonada: su dueño dejó de jugar y los vecinos se mudan a las ciudades de al lado"
                .into()
        }
        _ if can => String::new(),
        (Some(_), Some(_)) if owner.is_empty() && view.my_cities.is_empty() => {
            "Esta ciudad no tiene dueño. <button data-act='claim'>Quedármela</button>".into()
        }
        (None, Some(_)) if owner.is_empty() => {
            "Esta ciudad no tiene dueño: entra con tu nombre (arriba a la derecha) para quedártela"
                .into()
        }
        _ if owner.is_empty() => "Ciudad sin dueño · solo puedes mirar".into(),
        _ => format!("Ciudad de <b>{}</b> · solo puedes mirar", esc(&owner)),
    };
    let account = match &me {
        Some(n) => format!("<span class='me'>{}</span>", esc(n)),
        None => "<form id='login'><input id='account-name' maxlength='20' \
                 placeholder='Tu nombre' autocomplete='off'>\
                 <button data-act='register'>Entrar</button></form>"
            .to_string(),
    };
    let key = format!("{html}|{account}");
    if key != view.owner_panel {
        web::set_html("owner", &html);
        web::set_visible("owner", !html.is_empty());
        web::set_html("account", &account);
        view.owner_panel = key;
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn watch(view: &mut View, hex: u32) {
    view.hex = Some(hex);
    view.layout = None;
    view.trips.clear();
    view.dirty = true;
    web::send(&ClientMsg::Watch { hex });
    render_city_buttons(view);
}

fn render_city_buttons(view: &View) {
    let mut html = String::new();
    for (hex, pop, name) in &view.cities {
        let (hex, pop) = (*hex, *pop);
        let mut cls = if Some(hex) == view.hex {
            "city on".to_string()
        } else {
            "city".to_string()
        };
        if view.my_cities.contains(&hex) {
            cls.push_str(" mine");
        }
        let owner = match view.owners.get(&hex).map(String::as_str) {
            None | Some("") => String::new(),
            Some(o) => format!(" · {}", esc(o)),
        };
        html.push_str(&format!(
            "<button class='{cls}' data-hex='{hex}'>{}<small>{} hab.{owner}</small></button>",
            esc(name),
            thousands(pop as i64)
        ));
    }
    web::set_html("cities", &html);
}

fn ui_events(mut view: ResMut<View>, mut tool: ResMut<ToolState>, mut globe: ResMut<Globe>) {
    for (k, v) in web::take_ui_events() {
        match k.as_str() {
            "tool" => set_tool(&mut tool, Tool::from_name(&v)),
            "city" => {
                if let Ok(h) = v.parse() {
                    if globe.on || view.hex != Some(h) {
                        globe.enter_request = Some(h);
                    }
                }
            }
            "act" if v == "planet" => {
                set_tool(&mut tool, Tool::Look);
                let hex = view.hex;
                globe.enter(hex);
            }
            "act" if v == "found" => {
                if let Some(cell) = globe.selected.take() {
                    web::send(&ClientMsg::FoundCity { cell });
                    globe.pending_found = Some(cell);
                }
                web::set_visible("found", false);
            }
            "act" if v == "register" => {
                let name = web::input_value("account-name");
                if name.trim().is_empty() {
                    toast(&mut view, false, "Escribe tu nombre");
                } else {
                    web::send(&ClientMsg::Register { name });
                }
            }
            "act" if v == "claim" => {
                if let Some(hex) = view.hex {
                    web::send(&ClientMsg::ClaimCity { hex });
                }
            }
            "act" if v == "found-cancel" => {
                globe.selected = None;
                web::set_visible("found", false);
            }
            "act" => {
                // Botones de impuestos: +1 / −1 punto sobre lo que dice el servidor.
                if let (Some(hex), Some(st)) = (view.hex, view.my_stats()) {
                    // Clics seguidos: se suma sobre lo último pedido, no sobre lo que aún
                    // no ha llegado del servidor.
                    let (mut income, mut sales, mut business) = match view.tax_sent {
                        Some((i, s, b, at)) if web::now_ms() - at < 3000.0 => (i, s, b),
                        _ => (st.income_tax_pct, st.sales_tax_pct, st.business_tax_pct),
                    };
                    match v.as_str() {
                        "income+" => income = (income + 1).min(30),
                        "income-" => income = income.saturating_sub(1),
                        "sales+" => sales = (sales + 1).min(30),
                        "sales-" => sales = sales.saturating_sub(1),
                        "business+" => business = (business + 1).min(30),
                        "business-" => business = business.saturating_sub(1),
                        _ => continue,
                    }
                    web::send(&ClientMsg::Order {
                        hex,
                        order: Order::SetTaxes {
                            income,
                            sales,
                            business,
                        },
                    });
                    view.tax_sent = Some((income, sales, business, web::now_ms()));
                    web::set_html("tax-income", &format!("{income} %"));
                    web::set_html("tax-sales", &format!("{sales} %"));
                    web::set_html("tax-business", &format!("{business} %"));
                }
            }
            _ => {}
        }
    }
    if view.toast_until > 0.0 && web::now_ms() > view.toast_until {
        web::set_visible("toast", false);
        view.toast_until = 0.0;
    }
}

/// Cambios entre la vista del planeta y la de una ciudad.
fn mode_switch(
    keys: Res<ButtonInput<KeyCode>>,
    mut view: ResMut<View>,
    mut globe: ResMut<Globe>,
    mut rig: ResMut<Rig>,
    mut tool: ResMut<ToolState>,
) {
    if keys.just_pressed(KeyCode::KeyM) {
        if globe.on {
            if view.hex.is_some() {
                globe.on = false;
                rig.dist = rig.dist.min(3000.0);
            }
        } else {
            set_tool(&mut tool, Tool::Look);
            let hex = view.hex;
            globe.enter(hex);
        }
    }
    if let Some(hex) = globe.enter_request.take() {
        globe.on = false;
        if view.hex != Some(hex) {
            watch(&mut view, hex);
            rig.centered = false;
        }
        // Al entrar desde el planeta, la cámara empieza lejos, como si bajara.
        rig.dist = rig.dist.clamp(1500.0, 3000.0);
    }
}

fn set_tool(tool: &mut ToolState, t: Tool) {
    tool.tool = t;
    tool.points.clear();
    tool.painted.clear();
    web::mark_active("toolbar", "data-tool", t.name());
    web::set_visible("tip", false);
}

// ---------------------------------------------------------------------------
// Construir la escena a partir del plano
// ---------------------------------------------------------------------------

fn color(c: &str, alpha: f32) -> Color {
    let (r, g, b) = rgb(c);
    Color::srgba(r, g, b, alpha)
}

/// Material para superficies planas sobre el suelo (calles): por las dos caras.
/// Material con imagen que se repite (para calzadas y aceras).
fn textured_material(
    mats: &mut Assets<StandardMaterial>,
    assets: &AssetServer,
    path: &str,
) -> Handle<StandardMaterial> {
    use bevy::image::{ImageAddressMode, ImageLoaderSettings};
    let img: Handle<Image> = assets
        .load_builder()
        .with_settings(|s: &mut ImageLoaderSettings| {
            s.sampler
                .get_or_init_descriptor()
                .set_address_mode(ImageAddressMode::Repeat);
        })
        .load(path.to_string());
    mats.add(StandardMaterial {
        base_color_texture: Some(img),
        perceptual_roughness: 0.95,
        cull_mode: None,
        double_sided: true,
        ..default()
    })
}

fn flat_material(mats: &mut Assets<StandardMaterial>, c: &str) -> Handle<StandardMaterial> {
    mats.add(StandardMaterial {
        base_color: color(c, 1.0),
        perceptual_roughness: 0.95,
        cull_mode: None,
        double_sided: true,
        ..default()
    })
}

fn material(mats: &mut Assets<StandardMaterial>, c: &str, alpha: f32) -> Handle<StandardMaterial> {
    mats.add(StandardMaterial {
        base_color: color(c, alpha),
        perceptual_roughness: 0.9,
        alpha_mode: if alpha < 1.0 {
            AlphaMode::Blend
        } else {
            AlphaMode::Opaque
        },
        ..default()
    })
}

/// Lo necesario para colocar una forma del catálogo muchas veces sin repetir recursos.
enum Shape {
    Model(Handle<WorldAsset>, f32, f32),
    Solid(Handle<Mesh>, Handle<StandardMaterial>, f32),
}

// Una sola malla por variante. Los colores de vértice de Bevy son lineales.
fn painted(mut mesh: Mesh, tint: &str) -> Mesh {
    let rgba = color(tint, 1.0).to_linear().to_f32_array();
    // Gradiente de sombra desde el pie de cada volumen hasta el alero.
    let mut colors = vec![rgba; mesh.count_vertices()];
    if let Some(bevy::mesh::VertexAttributeValues::Float32x3(points)) =
        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    {
        let (lo, hi) = points.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p[1]), hi.max(p[1]))
        });
        let depth = (hi - lo).max(0.01);
        for (p, c) in points.iter().zip(&mut colors) {
            let shade = 1.0 - 0.52 * ((hi - p[1]) / depth) * (depth / 2.0).min(1.0);
            c[0] *= shade;
            c[1] *= shade;
            c[2] *= 0.15 + shade * 0.85;
        }
    }
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh
}

fn shape(
    v: &Visual,
    assets: &AssetServer,
    meshes: &mut Assets<Mesh>,
    mats: &mut Assets<StandardMaterial>,
) -> Shape {
    match &v.model {
        Some(path) => Shape::Model(assets.load(path.clone()), v.scale, v.yaw_deg.to_radians()),
        None => {
            let [w, h, d] = v.r#box;
            let mut mesh = painted(Cuboid::new(w, h, d).into(), &v.color);
            for part in &v.parts {
                let [x, y, z] = part.offset;
                let [a, b, c] = part.r#box;
                let piece = if part.round {
                    // Caras independientes para que las copas conserven sus facetas.
                    let mut crown = Sphere::new(0.5).mesh().ico(0).unwrap();
                    crown.duplicate_vertices();
                    crown.compute_flat_normals();
                    crown.insert_indices(bevy::mesh::Indices::U32(
                        (0..crown.count_vertices() as u32).collect(),
                    ));
                    crown
                } else if let Some([sx, sz]) = part.top {
                    let mut roof = Mesh::from(Cuboid::default());
                    if let Some(bevy::mesh::VertexAttributeValues::Float32x3(points)) =
                        roof.attribute_mut(Mesh::ATTRIBUTE_POSITION)
                    {
                        for [x, y, z] in points {
                            if *y > 0.0 {
                                *x *= sx;
                                *z *= sz;
                            }
                        }
                    }
                    roof.compute_normals();
                    roof
                } else {
                    Cuboid::default().into()
                };
                let transform = Transform::from_xyz(x, y + (b - h) * 0.5, z)
                    .with_rotation(Quat::from_rotation_z(part.tilt_deg.to_radians()))
                    .with_scale(Vec3::new(a, b, c));
                mesh.merge(&painted(piece.transformed_by(transform), &part.color))
                    .expect("primitivas triangulares con normales y UV");
            }
            Shape::Solid(meshes.add(mesh), material(mats, "#ffffff", v.alpha), h)
        }
    }
}

/// Coloca una forma en el suelo, en (x, y) del plano, con la fachada mirando a `rot`.
fn place(commands: &mut Commands, s: &Shape, p: V2, y: f32, rot: f32, extra: impl Bundle) {
    // Los modelos miran hacia +Z: girarlos para que +Z apunte a (cos rot, sin rot).
    let yaw = std::f32::consts::FRAC_PI_2 - rot;
    match s {
        Shape::Model(h, scale, yaw0) => {
            commands.spawn((
                WorldAssetRoot(h.clone()),
                Transform::from_xyz(p.x, y, p.y)
                    .with_rotation(Quat::from_rotation_y(yaw + yaw0))
                    .with_scale(Vec3::splat(*scale)),
                CityPart,
                extra,
            ));
        }
        Shape::Solid(m, mat, h) => {
            let rot = Quat::from_rotation_y(yaw);
            commands.spawn((
                Mesh3d(m.clone()),
                MeshMaterial3d(mat.clone()),
                Transform::from_xyz(p.x, y + h / 2.0, p.y).with_rotation(rot),
                CityPart,
                extra,
            ));
        }
    }
}

/// Grupos decorativos en las inmediaciones de las calles. La cuadrícula sólo
/// existe durante el redibujado y nunca interviene en la colocación de solares.
fn plant_groves(
    commands: &mut Commands,
    l: &LayoutData,
    nodes: &[V2],
    highway: Option<&Edge>,
    groves: &[Shape],
) {
    const CELL: f32 = 12.0;
    let cell = |p: V2| (p / CELL).floor().as_ivec2();
    let mut blocked = HashSet::new();
    let mut strips = HashSet::new();
    for lot in &l.lots {
        if lot.kind & !kind::FLAGS != kind::VOID {
            blocked.insert(cell(V2::from_array(lot.pos)));
        }
    }
    for e in l
        .edges
        .iter()
        .filter(|e| e.kind != kind::DEAD_ROAD)
        .chain(highway)
    {
        let (a, c, b) = (
            nodes[e.a as usize],
            V2::from_array(e.ctrl),
            nodes[e.b as usize],
        );
        let steps = ((a.distance(c) + c.distance(b)) / 5.0).ceil().max(1.0) as usize;
        for i in 0..=steps {
            let p = cell(bezier(a, c, b, i as f32 / steps as f32));
            blocked.insert(p);
            strips.insert(p.div_euclid(IVec2::splat(6)));
        }
    }
    let mut regions = HashSet::new();
    for strip in strips {
        for x in -1..=1 {
            for z in -1..=1 {
                regions.insert(strip + IVec2::new(x, z));
            }
        }
    }
    for region in regions {
        let mut seed =
            (region.x as u32).wrapping_mul(73856093) ^ (region.y as u32).wrapping_mul(19349663);
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / 16777216.0
        };
        for _ in 0..5 {
            let p = (region.as_vec2() + V2::new(random(), random())) * (6.0 * CELL);
            let rot = random() * std::f32::consts::TAU;
            let pick = (random() * groves.len() as f32) as usize;
            if p.min_element() < 0.0 || p.max_element() > l.size {
                continue;
            }
            let key = cell(p);
            if (-2..=2).any(|x| (-2..=2).any(|z| blocked.contains(&(key + IVec2::new(x, z))))) {
                continue;
            }
            let h = l.terrain.height(p.x, p.y);
            if l.terrain.relief
                && (h < WATER_LEVEL + 2.0
                    || [V2::X, V2::Y, -V2::X, -V2::Y].iter().any(|d| {
                        let q = p + *d * 7.0;
                        (l.terrain.height(q.x, q.y) - h).abs() > 1.3
                    }))
            {
                continue;
            }
            place(commands, &groves[pick], p, h - 0.8, rot, ());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rebuild_city(
    mut commands: Commands,
    mut view: ResMut<View>,
    art: Option<Res<Art>>,
    old: Query<Entity, With<CityPart>>,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut rig: ResMut<Rig>,
    tool: Res<ToolState>,
    mut waiting: ResMut<WaitingAssets>,
    gltf_mats: Res<Assets<bevy::gltf::GltfMaterial>>,
    globe: Res<Globe>,
) {
    // Mirando el planeta no se redibuja la ciudad (queda pendiente para la vuelta).
    if globe.on {
        return;
    }
    let Some(art) = art else { return };
    // Piezas del catálogo que aún se están cargando: al llegar, se redibuja la ciudad.
    if !waiting.0.is_empty()
        && waiting
            .0
            .iter()
            .all(|h| assets.is_loaded_with_dependencies(h.id()))
    {
        waiting.0.clear();
        view.dirty = true;
    }
    if !view.dirty {
        return;
    }
    if view.layout.is_none() {
        return;
    }
    view.dirty = false;
    let l = view.layout.as_ref().unwrap();
    let cat = &art.0;
    for e in &old {
        commands.entity(e).despawn();
    }

    // Terreno de la ciudad y alrededores.
    let size = l.size;
    let rgba = |c: &str| {
        let (r, g, b) = rgb(c);
        [r, g, b, 1.0]
    };
    let tc = &cat.terrain;
    let colors = [rgba(&tc.sand_color), rgba(&tc.color), rgba(&tc.high_color)];
    // El terreno de la ciudad con detalle y los alrededores más bastos.
    commands.spawn((
        Mesh3d(meshes.add(geom::terrain_mesh(&l.terrain, 0.0, size, 200, colors, None))),
        MeshMaterial3d(mats.add(StandardMaterial {
            perceptual_roughness: 0.95,
            cull_mode: None,
            double_sided: true,
            ..default()
        })),
        CityPart,
    ));
    let out = [
        rgba(&tc.sand_color),
        rgba(&tc.outside_color),
        rgba(&tc.high_color),
    ];
    commands.spawn((
        Mesh3d(meshes.add(geom::terrain_mesh(
            &l.terrain,
            -size * 2.0,
            size * 5.0,
            150,
            out,
            Some(size),
        ))),
        MeshMaterial3d(mats.add(StandardMaterial {
            perceptual_roughness: 0.95,
            cull_mode: None,
            double_sided: true,
            ..default()
        })),
        CityPart,
    ));
    if l.terrain.relief {
        commands.spawn((
            Mesh3d(meshes.add(Plane3d::default().mesh().size(size * 5.0, size * 5.0))),
            MeshMaterial3d(material(&mut mats, &tc.water_color, 0.85)),
            Transform::from_xyz(size / 2.0, WATER_LEVEL - 0.2, size / 2.0),
            CityPart,
        ));
    }

    // La carretera hacia las vecinas se dibuja como una avenida más, con dos cruces extra.
    let mut all_nodes = l.nodes.clone();
    let hw_edge = l.highway.map(|(a, b)| {
        let n = all_nodes.len() as u32;
        all_nodes.push(a);
        all_nodes.push(b);
        let m = (a + b) / 2.0;
        Edge {
            a: n,
            b: n + 1,
            ctrl: [m.x, m.y],
            kind: 1,
        }
    });
    let nodes = &all_nodes;

    // Calles: aceras, calzada y línea central, como mallas a lo largo de cada curva.
    for (k, style) in [
        (0u8, cat.roads.get("local")),
        (1u8, cat.roads.get("avenue")),
    ] {
        let Some(style) = style else { continue };
        let idxs: Vec<usize> = (0..l.edges.len())
            .filter(|&i| l.edges[i].kind == k)
            .collect();
        let mut edges: Vec<&Edge> = idxs.iter().map(|&i| &l.edges[i]).collect();
        let mut profs: Vec<&Profile> = idxs.iter().map(|&i| &l.profiles[i]).collect();
        if k == 1 {
            if let (Some(e), Some(p)) = (&hw_edge, &l.hw_profile) {
                edges.push(e);
                profs.push(p);
            }
        }
        if edges.is_empty() {
            continue;
        }
        // Pieza modelada del catálogo, si la hay y ya está cargada.
        let mut modelled = false;
        if let Some(seg) = &style.segment {
            let h: Handle<Mesh> = assets.load(seg.mesh.clone());
            let src = meshes.get(&h).cloned();
            match src.and_then(|m| geom::deform_along(nodes, &edges, &profs, &m, seg.length_m)) {
                Some(mesh) => {
                    // El material del glTF se copia a uno estándar cuando ha cargado.
                    let gm = (!seg.material.is_empty())
                        .then(|| assets.load::<bevy::gltf::GltfMaterial>(seg.material.clone()));
                    let mat = match gm.as_ref().and_then(|h| gltf_mats.get(h)) {
                        Some(g) => mats.add(StandardMaterial {
                            base_color: g.base_color,
                            base_color_texture: g.base_color_texture.clone(),
                            perceptual_roughness: g.perceptual_roughness,
                            metallic: g.metallic,
                            cull_mode: None,
                            double_sided: true,
                            ..default()
                        }),
                        None => {
                            if let Some(h) = gm {
                                waiting.0.push(h.untyped());
                            }
                            flat_material(&mut mats, &style.color)
                        }
                    };
                    commands.spawn((Mesh3d(meshes.add(mesh)), MeshMaterial3d(mat), CityPart));
                    modelled = true;
                }
                None => waiting.0.push(h.untyped()),
            }
        }
        let v_len = if style.texture_length_m > 0.0 {
            style.texture_length_m
        } else {
            style.width
        };
        let layers = [
            (
                style.width + 2.0 * style.sidewalk,
                0.15,
                style.sidewalk_color.as_str(),
                style.sidewalk_texture.as_str(),
            ),
            (
                style.width,
                0.35,
                style.color.as_str(),
                style.texture.as_str(),
            ),
        ];
        for (w, y, c, tex) in layers {
            if modelled {
                break;
            }
            let mesh = geom::road_mesh(nodes, &edges, &profs, w, y, v_len);
            let mat = if tex.is_empty() {
                flat_material(&mut mats, c)
            } else {
                textured_material(&mut mats, &assets, tex)
            };
            commands.spawn((Mesh3d(meshes.add(mesh)), MeshMaterial3d(mat), CityPart));
        }
        if !style.line_color.is_empty() && !modelled && style.texture.is_empty() {
            let mesh = geom::road_mesh(nodes, &edges, &profs, 0.3, 0.5, v_len);
            commands.spawn((
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(flat_material(&mut mats, &style.line_color)),
                CityPart,
            ));
        }
        // Decoración a lo largo de las aceras.
        for prop in &cat.street_props {
            if prop.on != "all" && prop.on != if k == 1 { "avenue" } else { "local" } {
                continue;
            }
            let s = shape(&prop.visual, &assets, &mut meshes, &mut mats);
            for (e, prof) in edges.iter().zip(&profs) {
                let (a, c, b) = (
                    nodes[e.a as usize],
                    V2::new(e.ctrl[0], e.ctrl[1]),
                    nodes[e.b as usize],
                );
                let len = geom::curve_len(a, c, b);
                let n = (len / prop.every_m).floor() as i32;
                for i in 1..n {
                    let t = i as f32 / n as f32;
                    let p = bezier(a, c, b, t);
                    let d = (bezier(a, c, b, (t + 0.01).min(1.0))
                        - bezier(a, c, b, (t - 0.01).max(0.0)))
                    .normalize_or_zero();
                    let nrm = V2::new(-d.y, d.x);
                    let off = style.width / 2.0 + style.sidewalk * 0.6;
                    for side in [1.0, -1.0] {
                        place(
                            &mut commands,
                            &s,
                            p + nrm * off * side,
                            prof.at(t) + 0.15,
                            (-side * nrm.y).atan2(-side * nrm.x),
                            (),
                        );
                    }
                }
            }
        }
    }
    // Puentes: pilares cada 24 m donde la calle va en alto, del suelo (o del fondo del
    // agua) al tablero.
    let pillar = cat
        .bridge_pillar
        .as_ref()
        .map(|v| shape(v, &assets, &mut meshes, &mut mats));
    let pillar_mat = material(&mut mats, "#9a9690", 1.0);
    let pillar_mesh = meshes.add(Cuboid::new(1.6, 1.0, 1.6));
    let mut bridge_edges: Vec<(&Edge, &Profile)> = l
        .edges
        .iter()
        .zip(&l.profiles)
        .filter(|(e, _)| e.kind != kind::DEAD_ROAD)
        .collect();
    if let (Some(e), Some(p)) = (&hw_edge, &l.hw_profile) {
        bridge_edges.push((e, p));
    }
    for (e, prof) in bridge_edges {
        if !prof.bridge.iter().any(|&b| b) {
            continue;
        }
        let (a, c, b) = (
            nodes[e.a as usize],
            V2::new(e.ctrl[0], e.ctrl[1]),
            nodes[e.b as usize],
        );
        let n = prof.bridge.len() - 1;
        let every = ((24.0 / (prof.len / n as f32)).round() as usize).max(1);
        for i in (0..=n).step_by(every) {
            if !prof.bridge[i] {
                continue;
            }
            let t = i as f32 / n as f32;
            let p = bezier(a, c, b, t);
            let top = prof.elev[i];
            let bottom = l.terrain.height(p.x, p.y);
            if let Some(s) = &pillar {
                place(&mut commands, s, p, bottom, 0.0, ());
                continue;
            }
            let h = (top - bottom).max(0.1);
            commands.spawn((
                Mesh3d(pillar_mesh.clone()),
                MeshMaterial3d(pillar_mat.clone()),
                Transform::from_xyz(p.x, bottom + h / 2.0, p.y).with_scale(Vec3::new(1.0, h, 1.0)),
                CityPart,
            ));
        }
    }

    // Cruces: un disco para tapar la unión de los tramos.
    let mut joint_w: HashMap<u32, f32> = HashMap::new();
    for e in l.edges.iter().filter(|e| e.kind != kind::DEAD_ROAD) {
        let w = cat
            .roads
            .get(if e.kind == 1 { "avenue" } else { "local" })
            .map(|s| s.width)
            .unwrap_or(8.0);
        for n in [e.a, e.b] {
            let x = joint_w.entry(n).or_insert(0.0);
            *x = x.max(w);
        }
    }
    let joint_style = cat.roads.get("local");
    if let Some(js) = joint_style {
        let mat_side = flat_material(&mut mats, &js.sidewalk_color);
        let mat_road = material(&mut mats, &js.color, 1.0);
        let piece = js
            .junction
            .as_ref()
            .map(|v| shape(v, &assets, &mut meshes, &mut mats));
        for (&n, &w) in &joint_w {
            let p = l.nodes[n as usize];
            if let Some(s) = &piece {
                place(&mut commands, s, p, l.node_elev[n as usize], 0.0, ());
                continue;
            }
            let y = l.node_elev[n as usize];
            commands.spawn((
                Mesh3d(meshes.add(Cylinder::new(w / 2.0 + js.sidewalk, 0.3))),
                MeshMaterial3d(mat_side.clone()),
                Transform::from_xyz(p.x, y, p.y),
                CityPart,
            ));
            commands.spawn((
                Mesh3d(meshes.add(Cylinder::new(w / 2.0, 0.78))),
                MeshMaterial3d(mat_road.clone()),
                Transform::from_xyz(p.x, y, p.y),
                CityPart,
            ));
        }
    }

    // Edificios y solares.
    let names = ["residential", "shop", "office", "school"];
    let mut variants: HashMap<&str, Vec<Shape>> = HashMap::new();
    for (name, list) in &cat.buildings {
        variants.insert(
            name.as_str(),
            list.iter()
                .map(|v| shape(v, &assets, &mut meshes, &mut mats))
                .collect(),
        );
    }
    if let Some(groves) = variants.get("grove").filter(|v| !v.is_empty()) {
        plant_groves(&mut commands, l, nodes, hw_edge.as_ref(), groves);
    }
    let construction = shape(&cat.construction, &assets, &mut meshes, &mut mats);
    let flames = shape(&cat.fire, &assets, &mut meshes, &mut mats);
    let empty = shape(&cat.empty_lot, &assets, &mut meshes, &mut mats);
    let show_empty = matches!(tool.tool, Tool::Zone(_));
    for lot in &l.lots {
        let k = lot.kind & !kind::FLAGS;
        let p = V2::new(lot.pos[0], lot.pos[1]);
        if k == kind::VOID {
            continue;
        }
        let ground = l.lot_ground(p);
        if k == kind::EMPTY {
            let vis = if show_empty {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            place(
                &mut commands,
                &empty,
                p,
                ground,
                lot.rot,
                (EmptyLotMark, vis),
            );
            continue;
        }
        if lot.kind & (kind::UNDER_CONSTRUCTION | kind::CLOSING) != 0 {
            place(&mut commands, &construction, p, ground, lot.rot, ());
            continue;
        }
        if lot.kind & kind::FIRE != 0 {
            // Llamas: una forma del catálogo que envuelve el edificio.
            place(&mut commands, &flames, p, ground, lot.rot, ());
        }
        let name = if k == kind::GATEWAY {
            "gateway"
        } else if k == kind::PARK {
            "park"
        } else if k == kind::FIRE_STATION {
            "fire_station"
        } else if k == kind::POLICE {
            "police"
        } else if k == kind::CLINIC {
            "clinic"
        } else if k == kind::INDUSTRY {
            "factory"
        } else {
            names.get(k as usize).copied().unwrap_or("residential")
        };
        if let Some(v) = variants.get(name).filter(|v| !v.is_empty()) {
            // Las parcelas miden 20 m. Alternar a lo largo de la calle sin
            // depender del orden de construcción ni del índice del servidor.
            // En diagonales descendentes x+z es constante. Usar la otra
            // diagonal si la fachada apunta hacia el primer o tercer cuadrante.
            let (sin, cos) = lot.rot.sin_cos();
            let along = if sin * cos > 0.01 {
                p.x - p.y
            } else {
                p.x + p.y
            };
            let pick = ((along / 20.0).round() as i32 - 2).rem_euclid(v.len() as i32) as usize;
            place(&mut commands, &v[pick], p, ground, lot.rot, ());
        }
    }

    if !rig.centered {
        // Empezar sobre un barrio visible incluso en ciudades con largas vías de acceso.
        let occupied = || {
            l.lots
                .iter()
                .filter(|lot| {
                    !matches!(
                        lot.kind & !kind::FLAGS,
                        kind::VOID | kind::EMPTY | kind::GATEWAY
                    )
                })
                .map(|lot| V2::from_array(lot.pos))
        };
        let mut lo = V2::splat(f32::MAX);
        let mut hi = V2::splat(f32::MIN);
        for p in occupied() {
            lo = lo.min(p);
            hi = hi.max(p);
        }
        if lo.x > hi.x {
            lo = V2::ZERO;
            hi = V2::splat(l.size);
            if let Some(first) = l.nodes.first() {
                lo = *first;
                hi = *first;
                for &p in &l.nodes {
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
        }
        rig.focus = (lo + hi) / 2.0;
        rig.dist = ((hi - lo).length() * 1.25).clamp(125.0, 6000.0);
        if rig.dist > 220.0 {
            let center = rig.focus;
            if let Some(p) = occupied().min_by(|a, b| {
                a.distance_squared(center)
                    .total_cmp(&b.distance_squared(center))
            }) {
                rig.focus = p;
                rig.dist = 200.0;
            }
        }
        rig.centered = true;
        // `#cam=x,z,distancia,giro,inclinación` fija la cámara (para capturas y enlaces).
        if let Some(v) = web::location_hash().strip_prefix("cam=") {
            let n: Vec<f32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
            if n.len() == 5 {
                rig.focus = V2::new(n[0], n[1]);
                rig.dist = n[2].clamp(30.0, 12_000.0);
                rig.yaw = n[3];
                rig.pitch = n[4].clamp(0.15, 1.5);
            }
        }
    }
    let _ = l.gateway;
}

// ---------------------------------------------------------------------------
// Cámara
// ---------------------------------------------------------------------------

fn camera_control(
    mut rig: ResMut<Rig>,
    keys: Res<ButtonInput<KeyCode>>,
    buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    time: Res<Time>,
    tool: Res<ToolState>,
    view: Res<View>,
    mut globe: ResMut<Globe>,
    mut cam: Query<&mut Transform, With<Camera3d>>,
) {
    if globe.on {
        return;
    }
    let dt = time.delta_secs();
    // Girar: botón derecho (o central) arrastrando, o Q/E.
    if buttons.pressed(MouseButton::Right) || buttons.pressed(MouseButton::Middle) {
        rig.yaw -= motion.delta.x * 0.005;
        rig.pitch = (rig.pitch + motion.delta.y * 0.004).clamp(0.15, 1.5);
    }
    if keys.pressed(KeyCode::KeyQ) {
        rig.yaw += 1.5 * dt;
    }
    if keys.pressed(KeyCode::KeyE) {
        rig.yaw -= 1.5 * dt;
    }
    // Acercar con la rueda.
    if scroll.delta.y != 0.0 {
        let k = if scroll.delta.y > 0.0 {
            0.88
        } else {
            1.0 / 0.88
        };
        // Alejándose del todo, se sale al planeta.
        if scroll.delta.y < 0.0 && rig.dist >= 12_000.0 {
            globe.enter(view.hex);
            return;
        }
        rig.dist = (rig.dist * k).clamp(30.0, 12_000.0);
    }
    // Desplazar: WASD / flechas, o arrastrar con el izquierdo en el modo mirar.
    let fwd = Vec2::new(-rig.yaw.sin(), -rig.yaw.cos());
    let right = Vec2::new(fwd.y * -1.0, fwd.x);
    let mut mv = Vec2::ZERO;
    if keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp) {
        mv += fwd;
    }
    if keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown) {
        mv -= fwd;
    }
    if keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight) {
        mv += right;
    }
    if keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft) {
        mv -= right;
    }
    let pan_speed = rig.dist * 0.9;
    rig.focus += mv * pan_speed * dt;
    if tool.tool == Tool::Look && buttons.pressed(MouseButton::Left) {
        let k = rig.dist * 0.0016;
        rig.focus += (-right * motion.delta.x + fwd * motion.delta.y) * k;
    }
    let Ok(mut t) = cam.single_mut() else { return };
    // El foco sigue al terreno, para no meter la cámara dentro de una colina.
    let ground = view
        .layout
        .as_ref()
        .filter(|l| l.terrain.relief)
        .map(|l| l.terrain.height(rig.focus.x, rig.focus.y).max(WATER_LEVEL))
        .unwrap_or(0.0);
    let f = Vec3::new(rig.focus.x, ground, rig.focus.y);
    let off = Vec3::new(
        rig.pitch.cos() * rig.yaw.sin(),
        rig.pitch.sin(),
        rig.pitch.cos() * rig.yaw.cos(),
    ) * rig.dist;
    *t = Transform::from_translation(f + off).looking_at(f, Vec3::Y);
}

// ---------------------------------------------------------------------------
// Herramientas de construcción
// ---------------------------------------------------------------------------

fn cursor_ground(
    window: &Window,
    cam: (&Camera, &GlobalTransform),
    terrain: &Terrain,
) -> Option<V2> {
    let c = window.cursor_position()?;
    let ray = cam.0.viewport_to_world(cam.1, c).ok()?;
    if !terrain.relief {
        let p = ray.plane_intersection_point(Vec3::ZERO, InfinitePlane3d::new(Vec3::Y))?;
        return Some(V2::new(p.x, p.z));
    }
    // Avanza por el rayo hasta quedar bajo el terreno (o el agua) y afina por bisección.
    let ground = |v: Vec3| terrain.height(v.x, v.z).max(WATER_LEVEL);
    let dir = *ray.direction;
    let (mut lo, mut t) = (0.0f32, 0.0f32);
    let step = 8.0;
    let mut hit = false;
    while t < 20000.0 {
        let v = ray.origin + dir * t;
        if v.y <= ground(v) {
            hit = true;
            break;
        }
        lo = t;
        t += step;
    }
    if !hit {
        return None;
    }
    let mut hi = t;
    for _ in 0..12 {
        let m = (lo + hi) / 2.0;
        let v = ray.origin + dir * m;
        if v.y <= ground(v) {
            hi = m;
        } else {
            lo = m;
        }
    }
    let p = ray.origin + dir * hi;
    Some(V2::new(p.x, p.z))
}

/// Engancha el cursor a un cruce o a un tramo cercano, y si no al ángulo de 15° más
/// cercano desde el punto anterior.
fn snap(l: &LayoutData, p: V2, from: Option<V2>, free: bool) -> (V2, bool) {
    if free {
        return (p, false);
    }
    let r = 12.0;
    if let Some(n) = l
        .nodes
        .iter()
        .enumerate()
        .filter(|(i, q)| {
            q.distance(p) < r
                && l.edges
                    .iter()
                    .any(|e| e.kind != kind::DEAD_ROAD && (e.a == *i as u32 || e.b == *i as u32))
        })
        .min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p)))
    {
        return (*n.1, true);
    }
    let mut best = (r * 0.7, None);
    for e in l.edges.iter().filter(|e| e.kind != kind::DEAD_ROAD) {
        let (a, c, b) = (
            l.nodes[e.a as usize],
            V2::new(e.ctrl[0], e.ctrl[1]),
            l.nodes[e.b as usize],
        );
        let (d, q) = geom::closest_on_curve(a, c, b, p);
        if d < best.0 {
            best = (d, Some(q));
        }
    }
    if let Some(q) = best.1 {
        return (q, true);
    }
    if let Some(f) = from {
        let d = p - f;
        let ang = d.y.atan2(d.x);
        let step = std::f32::consts::PI / 12.0;
        let snapped = (ang / step).round() * step;
        if (snapped - ang).abs() < 0.07 {
            let len = (d.length() / 4.0).round() * 4.0;
            return (f + V2::new(snapped.cos(), snapped.sin()) * len, false);
        }
    }
    (p, false)
}

#[allow(clippy::too_many_arguments)]
fn tools(
    mut tool: ResMut<ToolState>,
    view: Res<View>,
    windows: Query<&Window>,
    cams: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
    buttons: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut gizmos: Gizmos,
    mut empties: Query<&mut Visibility, With<EmptyLotMark>>,
    mut last_tool: Local<Option<Tool>>,
    globe: Res<Globe>,
) {
    if globe.on {
        // Al volver a la ciudad hay que aplicar otra vez qué solares se ven.
        *last_tool = None;
        return;
    }
    // Mostrar los solares libres solo con las herramientas de zona.
    if *last_tool != Some(tool.tool) {
        let show = matches!(tool.tool, Tool::Zone(_));
        for mut v in &mut empties {
            *v = if show {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }
        *last_tool = Some(tool.tool);
    }
    // Atajos de teclado.
    let shortcuts = [
        (KeyCode::Digit1, Tool::Look),
        (KeyCode::Digit2, Tool::Road),
        (KeyCode::Digit3, Tool::Avenue),
        (KeyCode::Digit4, Tool::Curve),
        (KeyCode::Digit5, Tool::Grid),
        (KeyCode::Digit6, Tool::Zone(kind::RESIDENTIAL)),
        (KeyCode::Digit7, Tool::Zone(kind::SHOP)),
        (KeyCode::Digit8, Tool::Zone(kind::OFFICE)),
        (KeyCode::Digit9, Tool::Zone(kind::SCHOOL)),
        (KeyCode::Digit0, Tool::Demolish),
        (KeyCode::KeyP, Tool::Zone(kind::PARK)),
        (KeyCode::KeyB, Tool::Zone(kind::FIRE_STATION)),
        (KeyCode::KeyC, Tool::Zone(kind::POLICE)),
        (KeyCode::KeyH, Tool::Zone(kind::CLINIC)),
        (KeyCode::KeyI, Tool::Zone(kind::INDUSTRY)),
    ];
    for (k, t) in shortcuts {
        if keys.just_pressed(k) && (view.can_build() || t == Tool::Look) {
            set_tool(&mut tool, t);
        }
    }
    if keys.just_pressed(KeyCode::Escape) {
        if tool.points.is_empty() {
            set_tool(&mut tool, Tool::Look);
        } else {
            tool.points.clear();
        }
    }
    let (Ok(window), Ok(cam), Some(l), Some(hex)) = (
        windows.single(),
        cams.single(),
        view.layout.as_ref(),
        view.hex,
    ) else {
        return;
    };
    let Some(raw) = cursor_ground(window, cam, &l.terrain) else {
        web::set_visible("tip", false);
        return;
    };
    let cursor_px = window.cursor_position().unwrap_or_default();
    let free = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let treasury = view.my_stats().map(|s| s.treasury_cents).unwrap_or(0);
    let terrain = l.terrain;
    let g = move |p: V2| Vec3::new(p.x, terrain.height(p.x, p.y).max(WATER_LEVEL) + 0.6, p.y);

    match tool.tool {
        Tool::Look => web::set_visible("tip", false),
        Tool::Road | Tool::Avenue | Tool::Curve => {
            let avenue = tool.tool == Tool::Avenue;
            let from = tool.points.first().copied();
            let (p, snapped) = snap(l, raw, tool.points.last().copied(), free);
            let ring = if snapped {
                Color::srgb(0.3, 0.9, 1.0)
            } else {
                Color::WHITE
            };
            gizmos.circle(
                Isometry3d::new(g(p), Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                5.0,
                ring,
            );
            if let Some(a) = from {
                let ctrl = if tool.tool == Tool::Curve && tool.points.len() == 2 {
                    Some(tool.points[1])
                } else {
                    None
                };
                let c = ctrl.unwrap_or((a + p) / 2.0);
                let len = geom::curve_len(a, c, p);
                let prof = Profile::of(&l.terrain, a.into(), c.into(), p.into());
                let bridge = prof.bridge_m();
                let per_m = if avenue { 2000 } else { 1000 };
                // Igual que el servidor (build.rs).
                let cost = ((len - bridge) as i64 + bridge as i64 * BRIDGE_COST_MULT) * per_m;
                // Los mismos motivos por los que el servidor la rechazaría, para avisar antes.
                let inside = |q: V2| q.x >= 0.0 && q.y >= 0.0 && q.x <= l.size && q.y <= l.size;
                let problem = if !inside(a) || !inside(p) {
                    Some("Fuera del terreno de la ciudad".to_string())
                } else if l.terrain.is_water(a.x, a.y) || l.terrain.is_water(p.x, p.y) {
                    Some("No puede empezar ni acabar en el agua".to_string())
                } else if bridge > MAX_BRIDGE_M {
                    Some(format!("Puente demasiado largo (máximo {MAX_BRIDGE_M} m)"))
                } else if cost > treasury {
                    Some("Faltan fondos".to_string())
                } else {
                    None
                };
                let ok = (12.0..=3000.0).contains(&len) && problem.is_none();
                let col = if ok {
                    Color::srgb(0.3, 0.95, 0.4)
                } else {
                    Color::srgb(1.0, 0.3, 0.3)
                };
                let pts: Vec<Vec3> = (0..=32)
                    .map(|i| {
                        let u = i as f32 / 32.0;
                        let q = bezier(a, c, p, u);
                        Vec3::new(q.x, prof.at(u) + 0.6, q.y)
                    })
                    .collect();
                gizmos.linestrip(pts, col);
                if tool.tool == Tool::Curve && tool.points.len() == 1 {
                    gizmos.line(g(a), g(p), Color::srgba(1.0, 1.0, 1.0, 0.4));
                }
                let mut text = if bridge > 0.5 {
                    format!(
                        "{} m ({} m en puente) · {} €",
                        len.round(),
                        bridge.round(),
                        thousands(cost / 100)
                    )
                } else {
                    format!("{} m · {} €", len.round(), thousands(cost / 100))
                };
                if let Some(why) = problem {
                    text = format!("{text}<br>{why}");
                }
                web::set_html("tip", &text);
                web::place("tip", cursor_px.x, cursor_px.y);
                web::set_visible("tip", true);
            } else {
                web::set_html(
                    "tip",
                    if tool.tool == Tool::Curve {
                        "Clic: inicio · clic: curva · clic: final"
                    } else {
                        "Clic: inicio de la calle"
                    },
                );
                web::place("tip", cursor_px.x, cursor_px.y);
                web::set_visible("tip", true);
            }
            if buttons.just_pressed(MouseButton::Right) {
                tool.points.clear();
            }
            if buttons.just_pressed(MouseButton::Left) {
                let need = if tool.tool == Tool::Curve { 2 } else { 1 };
                if tool.points.len() < need {
                    tool.points.push(p);
                } else {
                    let a = tool.points[0];
                    let ctrl = if tool.tool == Tool::Curve {
                        Some([tool.points[1].x, tool.points[1].y])
                    } else {
                        None
                    };
                    web::send(&ClientMsg::Order {
                        hex,
                        order: Order::Road {
                            from: [a.x, a.y],
                            ctrl,
                            to: [p.x, p.y],
                            avenue,
                        },
                    });
                    // Como en Skylines: la siguiente calle empieza donde acaba esta.
                    tool.points.clear();
                    tool.points.push(p);
                }
            }
        }
        Tool::Grid => {
            // Tres clics: esquina, largo (fija la dirección) y fondo.
            let (p, _) = snap(l, raw, tool.points.last().copied(), free);
            gizmos.circle(
                Isometry3d::new(g(p), Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                5.0,
                Color::WHITE,
            );
            let segs = match tool.points.len() {
                0 => Vec::new(),
                1 => grid_roads(tool.points[0], p, None),
                _ => grid_roads(tool.points[0], tool.points[1], Some(p)),
            };
            let len: f32 = segs.iter().map(|(a, b)| a.distance(*b)).sum();
            let cost = len as i64 * 1000;
            let col = if cost <= treasury {
                Color::srgb(0.3, 0.95, 0.4)
            } else {
                Color::srgb(1.0, 0.3, 0.3)
            };
            for (a, b) in &segs {
                gizmos.line(g(*a), g(*b), col);
            }
            let tip = match tool.points.len() {
                0 => "Rejilla · clic: primera esquina".to_string(),
                1 => format!("Clic: largo · {} m", len.round()),
                _ => format!(
                    "{} calles · {} m · {} € · clic: construir",
                    segs.len(),
                    len.round(),
                    thousands(cost / 100)
                ),
            };
            web::set_html("tip", &tip);
            web::place("tip", cursor_px.x, cursor_px.y);
            web::set_visible("tip", true);
            if buttons.just_pressed(MouseButton::Right) {
                tool.points.clear();
            }
            if buttons.just_pressed(MouseButton::Left) {
                if tool.points.len() < 2 {
                    if tool.points.len() == 1 && tool.points[0].distance(p) < GRID_STEP * 0.5 {
                        return;
                    }
                    tool.points.push(p);
                } else {
                    for (a, b) in segs {
                        web::send(&ClientMsg::Order {
                            hex,
                            order: Order::Road {
                                from: [a.x, a.y],
                                ctrl: None,
                                to: [b.x, b.y],
                                avenue: false,
                            },
                        });
                    }
                    tool.points.clear();
                }
            }
        }
        Tool::Demolish => {
            let red = Color::srgb(1.0, 0.25, 0.2);
            // Primero edificios (más concretos); si no hay ninguno cerca, calles.
            let lot = pick_building(l, window, cam);
            if let Some((i, _)) = lot {
                let x = &l.lots[i];
                gizmos.rect(
                    Isometry3d::new(
                        Vec3::new(x.pos[0], 0.6, x.pos[1]),
                        Quat::from_rotation_y(-x.rot)
                            * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
                    ),
                    Vec2::splat(18.0),
                    red,
                );
                web::set_html("tip", "Derribar edificio · sus vecinos se mudan o se van");
                if buttons.just_pressed(MouseButton::Left) {
                    web::send(&ClientMsg::Order {
                        hex,
                        order: Order::DemolishLot { lot: i as u32 },
                    });
                }
            } else {
                let mut best: Option<(usize, f32)> = None;
                for (i, e) in l.edges.iter().enumerate() {
                    if e.kind == kind::DEAD_ROAD {
                        continue;
                    }
                    let (a, c, b) = (
                        l.nodes[e.a as usize],
                        V2::new(e.ctrl[0], e.ctrl[1]),
                        l.nodes[e.b as usize],
                    );
                    let (d, _) = geom::closest_on_curve(a, c, b, raw);
                    if d < 8.0 && best.is_none_or(|(_, bd)| d < bd) {
                        best = Some((i, d));
                    }
                }
                if let Some((i, _)) = best {
                    let e = &l.edges[i];
                    let (a, c, b) = (
                        l.nodes[e.a as usize],
                        V2::new(e.ctrl[0], e.ctrl[1]),
                        l.nodes[e.b as usize],
                    );
                    let pts: Vec<Vec3> = (0..=32)
                        .map(|k| g(bezier(a, c, b, k as f32 / 32.0)))
                        .collect();
                    gizmos.linestrip(pts, red);
                    let len = geom::curve_len(a, c, b);
                    let per_m = if e.kind == 1 { 2000 } else { 1000 };
                    let refund = len as i64 * per_m * 25 / 100;
                    web::set_html(
                        "tip",
                        &format!(
                            "Quitar calle · {} m · devuelve {} €",
                            len.round(),
                            thousands(refund / 100)
                        ),
                    );
                    if buttons.just_pressed(MouseButton::Left) {
                        web::send(&ClientMsg::Order {
                            hex,
                            order: Order::DemolishRoad { edge: i as u32 },
                        });
                    }
                } else {
                    web::set_html("tip", "Derribar · apunta a un edificio o a una calle");
                }
            }
            web::place("tip", cursor_px.x, cursor_px.y);
            web::set_visible("tip", true);
        }
        Tool::Zone(k) => {
            let r = 14.0;
            gizmos.circle(
                Isometry3d::new(g(raw), Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                r,
                Color::WHITE,
            );
            let tip = match k {
                kind::RESIDENTIAL => "Viviendas · arrastra para pintar solares",
                kind::SHOP => "Comercio · arrastra para pintar solares",
                kind::OFFICE => "Oficinas · arrastra para pintar solares",
                kind::INDUSTRY => {
                    "Industria · fábricas que abastecen a las tiendas · arrastra para pintar"
                }
                kind::PARK => "Parque (10.000 €) · clic en un solar",
                kind::FIRE_STATION => "Bomberos (40.000 €) · cubren 1,5 km · clic en un solar",
                kind::POLICE => "Comisaría (35.000 €) · cubre 1,5 km · clic en un solar",
                kind::CLINIC => "Centro de salud (60.000 €) · atiende a 2 km · clic en un solar",
                _ => "Colegio (50.000 €) · clic en un solar",
            };
            web::set_html("tip", tip);
            web::place("tip", cursor_px.x, cursor_px.y);
            web::set_visible("tip", true);
            let under: Vec<u32> = l
                .lots
                .iter()
                .enumerate()
                .filter(|(_, lot)| {
                    lot.kind == kind::EMPTY && V2::new(lot.pos[0], lot.pos[1]).distance(raw) < r
                })
                .map(|(i, _)| i as u32)
                .collect();
            for &i in &under {
                let lot = &l.lots[i as usize];
                gizmos.rect(
                    Isometry3d::new(
                        Vec3::new(
                            lot.pos[0],
                            l.lot_ground(V2::new(lot.pos[0], lot.pos[1])) + 0.4,
                            lot.pos[1],
                        ),
                        Quat::from_rotation_y(-lot.rot)
                            * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
                    ),
                    Vec2::splat(17.0),
                    Color::srgb(1.0, 0.9, 0.3),
                );
            }
            if buttons.just_released(MouseButton::Left) {
                tool.painted.clear();
            }
            if buttons.pressed(MouseButton::Left) {
                // Un colegio por clic; las zonas se pintan arrastrando.
                let only_one = !matches!(
                    k,
                    kind::RESIDENTIAL | kind::SHOP | kind::OFFICE | kind::INDUSTRY
                );
                if only_one && !buttons.just_pressed(MouseButton::Left) {
                    return;
                }
                for i in under {
                    if tool.painted.insert(i) {
                        web::send(&ClientMsg::Order {
                            hex,
                            order: Order::Zone { lot: i, kind: k },
                        });
                        if only_one {
                            break;
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Coches: cada viaje del servidor se anima siguiendo las curvas de su ruta
// ---------------------------------------------------------------------------

const MAX_CARS: usize = 4000;

fn cars(
    mut commands: Commands,
    mut view: ResMut<View>,
    mut pool: ResMut<Cars>,
    art: Option<Res<Art>>,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut q: Query<(&mut Transform, &mut Visibility), With<Car>>,
    globe: Res<Globe>,
) {
    let Some(art) = art else { return };
    if globe.on {
        return;
    }
    let t = view.game_time();
    view.trips.retain(|tr| tr.arrive as f64 > t);
    let Some(l) = &view.layout else {
        for e in pool.pools.iter().flatten() {
            if let Ok((_, mut v)) = q.get_mut(*e) {
                *v = Visibility::Hidden;
            }
        }
        return;
    };
    let mut used = [0usize; 2];
    for tr in &view.trips {
        if used[0] + used[1] >= MAX_CARS {
            break;
        }
        let k = tr.vehicle.min(1) as usize;
        let (d, a) = (tr.depart as f64, tr.arrive as f64);
        if t < d || tr.path.iter().any(|&n| n as usize >= l.nodes.len()) {
            continue;
        }
        // Parte del viaje recorrida, repartida por longitud de tramo. Los primeros y
        // últimos 2 minutos son salir y aparcar (TRIP_OVERHEAD_S en el servidor).
        let mut hw_pos = None;
        if tr.highway != 0 {
            // Por la carretera entre ciudades, a velocidad constante.
            let Some((ha, hb)) = l.highway else { continue };
            let f = ((t - d) / (a - d).max(1.0)).clamp(0.0, 1.0) as f32;
            let (from, to) = if tr.highway > 0 { (ha, hb) } else { (hb, ha) };
            let dir = (to - from).normalize_or(V2::X);
            hw_pos = Some((from.lerp(to, f) + V2::new(-dir.y, dir.x) * 3.0, dir));
        }
        let drive = ((a - d) - 120.0).max(1.0);
        let frac = (((t - d) - 60.0) / drive).clamp(0.0, 1.0) as f32;
        let segs = if hw_pos.is_some() {
            vec![(0, 0.0, 0.0, 1.0)]
        } else {
            pieces(l, tr)
        };
        let total: f32 = segs.iter().map(|s| s.3).sum();
        if segs.is_empty() || total <= 0.0 {
            continue;
        }
        let mut target = frac * total;
        let (mut pos, mut dir) = hw_pos.unwrap_or((V2::ZERO, V2::X));
        let mut y = 1.0;
        if hw_pos.is_some() {
            let f = ((t - d) / (a - d).max(1.0)).clamp(0.0, 1.0) as f32;
            let f = if tr.highway > 0 { f } else { 1.0 - f };
            y = l.hw_profile.as_ref().map(|p| p.at(f)).unwrap_or(0.0) + 1.0;
        }
        for &(e, t0, t1, len) in segs.iter().filter(|_| hw_pos.is_none()) {
            if target <= len + 1e-3 {
                let ed = &l.edges[e];
                let (pa, c, pb) = (
                    l.nodes[ed.a as usize],
                    V2::new(ed.ctrl[0], ed.ctrl[1]),
                    l.nodes[ed.b as usize],
                );
                let u = t0 + (t1 - t0) * (target / len.max(1e-3)).clamp(0.0, 1.0);
                pos = bezier(pa, c, pb, u);
                y = l.profiles.get(e).map(|p| p.at(u)).unwrap_or(0.0) + 1.0;
                let step = if t1 >= t0 { 0.02 } else { -0.02 };
                let ahead = bezier(pa, c, pb, (u + step).clamp(0.0, 1.0));
                let behind = bezier(pa, c, pb, (u - step).clamp(0.0, 1.0));
                dir = (ahead - behind).normalize_or(dir);
                let width = if ed.kind == 1 { 14.0 } else { 8.0 };
                // Circular por la derecha.
                pos += V2::new(-dir.y, dir.x) * (width * 0.22);
                break;
            }
            target -= len;
        }
        if used[k] == pool.pools[k].len() {
            let vs = if k == 1 && !art.0.trucks.is_empty() {
                &art.0.trucks
            } else {
                &art.0.vehicles
            };
            if pool.models[k].is_empty() {
                pool.models[k] = vs
                    .iter()
                    .map(|v| shape(v, &assets, &mut meshes, &mut mats))
                    .collect();
            }
            let s = &pool.models[k][(tr.gid % vs.len() as u64) as usize];
            let e = match s {
                Shape::Solid(m, mat, _) => commands
                    .spawn((
                        Mesh3d(m.clone()),
                        MeshMaterial3d(mat.clone()),
                        Transform::default(),
                        Car,
                    ))
                    .id(),
                Shape::Model(h, sc, _) => commands
                    .spawn((
                        WorldAssetRoot(h.clone()),
                        Transform::default().with_scale(Vec3::splat(*sc)),
                        Car,
                    ))
                    .id(),
            };
            pool.pools[k].push(e);
            used[k] += 1;
            continue;
        }
        if let Ok((mut tf, mut vis)) = q.get_mut(pool.pools[k][used[k]]) {
            let yaw = dir.x.atan2(dir.y);
            *tf = Transform::from_xyz(pos.x, y, pos.y)
                .with_rotation(Quat::from_rotation_y(yaw))
                .with_scale(tf.scale);
            *vis = Visibility::Inherited;
        }
        used[k] += 1;
    }
    for k in 0..2 {
        for e in &pool.pools[k][used[k].min(pool.pools[k].len())..] {
            if let Ok((_, mut v)) = q.get_mut(*e) {
                *v = Visibility::Hidden;
            }
        }
    }
}

/// Edificio bajo el cursor: recorre el rayo de la cámara de arriba abajo y devuelve el
/// primer solar construido cuya caja aproximada atraviesa.
fn pick_building(
    l: &LayoutData,
    window: &Window,
    cam: (&Camera, &GlobalTransform),
) -> Option<(usize, f32)> {
    let c = window.cursor_position()?;
    let ray = cam.0.viewport_to_world(cam.1, c).ok()?;
    if ray.direction.y > -1e-3 {
        return None;
    }
    let mut best: Option<(usize, f32)> = None;
    let base = if l.terrain.relief { 40.0 } else { 0.0 };
    for h in (0..=30 + base as i32).rev().step_by(2) {
        let t = (h as f32 - ray.origin.y) / ray.direction.y;
        let p = ray.origin + *ray.direction * t;
        for (i, x) in l.lots.iter().enumerate() {
            let k = x.kind & !kind::FLAGS;
            if k == kind::EMPTY
                || k == kind::VOID
                || k == kind::GATEWAY
                || x.kind & kind::CLOSING != 0
            {
                continue;
            }
            // Altura aproximada por tipo (las oficinas son torres), sobre su suelo.
            let ground = l.lot_ground(V2::new(x.pos[0], x.pos[1]));
            let top = if k == kind::OFFICE { 30.0 } else { 10.0 };
            if h as f32 > ground + top || (h as f32) < ground - 2.0 {
                continue;
            }
            let d = V2::new(p.x - x.pos[0], p.z - x.pos[1]);
            let (sn, cs) = x.rot.sin_cos();
            let local = V2::new(d.x * cs - d.y * sn, d.x * sn + d.y * cs);
            if local.x.abs() < 9.0 && local.y.abs() < 9.0 {
                let dist = d.length();
                if best.is_none_or(|(_, b)| dist < b) {
                    best = Some((i, dist));
                }
            }
        }
        if best.is_some() {
            return best;
        }
    }
    None
}

/// Rellena el panel de presupuesto y demanda (estructura fija en index.html).
fn budget_panel(st: &CityStats) {
    let money = |c: i64| {
        let cls = if c < 0 { " class='neg'" } else { "" };
        let sign = if c < 0 { "−" } else { "" };
        format!("<span{cls}>{sign}{} €</span>", thousands(c.abs() / 100))
    };
    web::set_html("tax-income", &format!("{} %", st.income_tax_pct));
    web::set_html("tax-sales", &format!("{} %", st.sales_tax_pct));
    web::set_html("tax-business", &format!("{} %", st.business_tax_pct));
    for i in 0..9 {
        web::set_html(&format!("b{i}t"), &money(st.budget_today[i]));
        web::set_html(&format!("b{i}y"), &money(st.budget_yesterday[i]));
    }
    web::set_html("btt", &money(st.budget_today.iter().sum()));
    web::set_html("bty", &money(st.budget_yesterday.iter().sum()));
    // Barras relativas al tamaño de la ciudad: llenas cuando falta para un 20 % más.
    let scale = (st.residents as f32 * 0.2).max(10.0);
    for (id, n) in [
        ("d-homes", st.demand_homes),
        ("d-shops", st.demand_shops),
        ("d-jobs", st.demand_jobs),
        ("d-parks", st.demand_parks),
        ("d-fire", st.demand_fire),
        ("d-police", st.demand_police),
        ("d-health", st.demand_health),
        ("d-industry", st.demand_industry),
    ] {
        let w = (n as f32 / scale).min(1.0) * 100.0;
        web::set_style(id, "width", &format!("{w:.0}%"));
        web::set_html(&format!("{id}-n"), &thousands(n as i64));
    }
}

/// Calles de una rejilla: `a` esquina, `b` marca el largo (y la dirección) y `depth`
/// el fondo hacia un lado. Los lados se redondean a manzanas de GRID_STEP.
fn grid_roads(a: V2, b: V2, depth: Option<V2>) -> Vec<(V2, V2)> {
    let d = b - a;
    let n_u = ((d.length() / GRID_STEP).round() as i32).clamp(1, 20);
    let u = d.normalize_or(V2::X) * GRID_STEP;
    let Some(c) = depth else {
        return vec![(a, a + u * n_u as f32)];
    };
    let perp = V2::new(-u.y, u.x);
    let h = (c - a).dot(perp) / GRID_STEP;
    let n_v = ((h.abs() / GRID_STEP).round() as i32).clamp(1, 20);
    let v = perp * h.signum();
    let mut out = Vec::new();
    for j in 0..=n_v {
        let o = a + v * j as f32;
        out.push((o, o + u * n_u as f32));
    }
    for i in 0..=n_u {
        let o = a + u * i as f32;
        out.push((o, o + v * n_v as f32));
    }
    out
}

/// Trozos de curva que recorre un viaje: (tramo, t inicial, t final, longitud). Empieza
/// en la puerta del edificio de salida y acaba en la del de llegada.
fn pieces(l: &LayoutData, tr: &Trip) -> Vec<(usize, f32, f32, f32)> {
    let mut out = Vec::new();
    let lot = |i: u32| {
        l.lots
            .get(i as usize)
            .filter(|x| (x.edge as usize) < l.edges.len())
    };
    let mut push = |e: usize, t0: f32, t1: f32| {
        let len = l.edge_len[e] * (t1 - t0).abs();
        if len > 0.01 {
            out.push((e, t0, t1, len));
        }
    };
    let (from, to) = (lot(tr.from_lot), lot(tr.to_lot));
    if tr.path.is_empty() {
        if let (Some(a), Some(b)) = (from, to) {
            if a.edge == b.edge {
                push(a.edge as usize, a.t, b.t);
            }
        }
        return out;
    }
    let end_t = |e: usize, n: u32| if l.edges[e].a == n { 0.0 } else { 1.0 };
    if let Some(a) = from {
        let e = a.edge as usize;
        push(e, a.t, end_t(e, tr.path[0]));
    }
    for w in tr.path.windows(2) {
        if let Some(&(e, rev)) = l.edge_of.get(&(w[0], w[1])) {
            if rev {
                push(e, 1.0, 0.0);
            } else {
                push(e, 0.0, 1.0);
            }
        }
    }
    if let Some(b) = to {
        let e = b.edge as usize;
        push(e, end_t(e, *tr.path.last().unwrap()), b.t);
    }
    out
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

fn fmt_time(t: f64) -> String {
    let t = t.max(0.0) as u64;
    let s = t % 86_400;
    format!(
        "Día {} · {:02}:{:02}",
        t / 86_400 + 1,
        s / 3600,
        (s % 3600) / 60
    )
}

fn thousands(v: i64) -> String {
    let s = v.abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(ch);
    }
    if v < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// Cartel al final de la carretera entre ciudades: a qué ciudades lleva y cuánta gente
/// va o viene por ella ahora mismo.
fn exit_label(
    view: Res<View>,
    globe: Res<Globe>,
    cams: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
) {
    if globe.on {
        return;
    }
    let (Some(l), Ok((cam, tf))) = (view.layout.as_ref(), cams.single()) else {
        web::set_visible("exit-label", false);
        return;
    };
    let Some((_, end)) = l.highway else {
        web::set_visible("exit-label", false);
        return;
    };
    let p = Vec3::new(end.x, 12.0, end.y);
    let Ok(px) = cam.world_to_viewport(tf, p) else {
        web::set_visible("exit-label", false);
        return;
    };
    let t = view.game_time();
    let on_road = |dir: i8| {
        view.trips
            .iter()
            .filter(|tr| tr.highway == dir && tr.depart as f64 <= t && (tr.arrive as f64) > t)
            .count()
    };
    let names: Vec<String> = l.neighbors.iter().map(|h| esc(&globe.name(*h))).collect();
    web::set_html(
        "exit-label",
        &format!(
            "Hacia {}<small>{} saliendo · {} llegando</small>",
            names.join(" · "),
            on_road(1),
            on_road(-1)
        ),
    );
    web::place("exit-label", px.x - 16.0, px.y - 16.0);
    web::set_visible("exit-label", true);
}

fn hud(mut view: ResMut<View>) {
    let now = web::now_ms();
    if now - view.last_hud < 300.0 {
        return;
    }
    view.last_hud = now;
    let t = view.game_time();
    let mut html = format!(
        "<div class='time'>{}</div><div class='speed'>×{} tiempo real</div>",
        fmt_time(t),
        view.speed
    );
    if let Some(st) = view.my_stats() {
        let row = |k: &str, v: String| format!("<tr><td>{k}</td><td>{v}</td></tr>");
        html.push_str("<table>");
        html.push_str(&row(
            "Tesorería",
            format!("{} €", thousands(st.treasury_cents / 100)),
        ));
        html.push_str(&row("Habitantes", thousands(st.residents as i64)));
        html.push_str(&row(
            "Niños / adultos / jubilados",
            format!(
                "{} / {} / {}",
                thousands(st.ages[0] as i64),
                thousands(st.ages[1] as i64),
                thousands(st.ages[2] as i64)
            ),
        ));
        html.push_str(&row(
            "Nacimientos / defunciones",
            format!(
                "{} / {}",
                thousands(st.births as i64),
                thousands(st.deaths as i64)
            ),
        ));
        let ch = st.choices;
        let total = ch.iter().sum::<u32>().max(1) as f32;
        let pct = |k: usize| (ch[k] as f32 * 100.0 / total).round();
        html.push_str(&row(
            "Ocio: casa/comer/compras/parque/viaje/médico",
            format!(
                "{}/{}/{}/{}/{}/{} %",
                pct(0),
                pct(1),
                pct(2),
                pct(3),
                pct(4),
                pct(5)
            ),
        ));
        html.push_str(&row("Salud media", format!("{} %", st.health)));
        html.push_str(&row(
            "Llegados de otra ciudad / idos a otra",
            format!("{} / {}", st.moved_in, st.moved_away),
        ));
        html.push_str(&row(
            "Parejas nuevas / se independizan",
            format!("{} / {}", st.couples, st.moved_out),
        ));
        html.push_str(&row("Viviendas libres", thousands(st.free_homes as i64)));
        html.push_str(&row(
            "Puestos de trabajo libres",
            thousands(st.free_jobs as i64),
        ));
        html.push_str(&row(
            "Plazas de colegio libres",
            thousands(st.free_school_seats as i64),
        ));
        html.push_str(&row("En paro", thousands(st.unemployed as i64)));
        html.push_str(&row(
            "Incendios apagados / perdidos",
            format!("{} / {}", st.fires_put_out, st.buildings_burned),
        ));
        html.push_str(&row(
            "Robos parados / robos",
            format!("{} / {}", st.crimes_stopped, st.crimes),
        ));
        html.push_str(&row(
            "Productos fabricados / vendidos",
            format!(
                "{} / {}",
                thousands(st.goods_produced as i64),
                thousands(st.goods_sold as i64)
            ),
        ));
        html.push_str(&row(
            "Género de la vecina / de fuera",
            format!(
                "{} / {}",
                thousands(st.goods_from_neighbors as i64),
                thousands(st.goods_imported as i64)
            ),
        ));
        html.push_str(&row(
            "Enfermos atendidos / sin médico",
            format!("{} / {}", st.sick_treated, st.sick_untreated),
        ));
        html.push_str(&row(
            "Inmigrantes llegados",
            thousands(st.immigrants as i64),
        ));
        html.push_str(&row(
            "Se han ido de la ciudad",
            thousands(st.emigrants as i64),
        ));
        html.push_str(&row(
            "Trabajan en otra ciudad",
            thousands(st.hired_elsewhere as i64),
        ));
        html.push_str(&row(
            "Visitantes de otras ciudades",
            thousands(st.visitors as i64),
        ));
        html.push_str(&row("Vecinos fuera ahora", thousands(st.away as i64)));
        html.push_str(&row(
            "Coches en la calle",
            thousands(view.trips.iter().filter(|x| x.depart as f64 <= t).count() as i64),
        ));
        html.push_str("</table>");
        budget_panel(st);
        if let Some((i, s, b, at)) = view.tax_sent {
            if now - at < 3000.0 {
                web::set_html("tax-income", &format!("{i} %"));
                web::set_html("tax-sales", &format!("{s} %"));
                web::set_html("tax-business", &format!("{b} %"));
            }
        }
    }
    web::set_html("hud-data", &html);
    if web::connected() {
        web::set_html("status", "");
    }
}
