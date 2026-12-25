//! Vista del planeta: la esfera de hexágonos con las ciudades. Se llega alejando la
//! cámara desde una ciudad (o con la tecla M) y se vuelve acercándose a una.
//!
//! Lejos se ve el globo entero (tierra y mar desde la semilla del planeta). Cerca se
//! dibujan los hexágonos de alrededor: ciudades, huecos donde se puede fundar una ciudad
//! nueva y los que aún están cerrados.

use bevy::asset::RenderAssetUsages;
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use protocol::planet::h3o::{self, CellIndex};
use protocol::planet::{self, Planet};
use protocol::CityInfo;
use std::collections::HashSet;

use crate::web;

/// Radio del globo en unidades de dibujo (km de la rejilla H3).
pub const R: f64 = 6371.0;
/// Por debajo de esta altura se dibujan los hexágonos uno a uno.
const PATCH_ALT: f32 = 70.0;
const MIN_ALT: f32 = 2.5;
const MAX_ALT: f32 = 22_000.0;
/// Altura al salir de una ciudad.
pub const ENTER_ALT: f32 = 30.0;

#[derive(Resource)]
pub struct Globe {
    /// Mirando el planeta (si no, una ciudad).
    pub on: bool,
    applied: Option<bool>,
    pub planet: Option<Planet>,
    /// Punto del globo al que mira la cámara (vector unitario).
    pub focus: [f64; 3],
    pub alt: f32,
    pub yaw: f32,
    pub cities: Vec<CityInfo>,
    /// Sube cada vez que cambia la lista de ciudades.
    pub version: u64,
    offered: HashSet<u64>,
    offered_version: u64,
    /// Hexágonos dibujados: centro, radio en anillos, resolución y versión de la lista.
    patch: Option<(u64, u32, u8, u64)>,
    sphere_built: bool,
    labels_version: u64,
    pub selected: Option<u64>,
    pub pending_found: Option<u64>,
    press: Option<Vec2>,
    moved: f32,
    /// Ciudad en la que entrar (la atiende el resto del cliente).
    pub enter_request: Option<u32>,
}

impl Default for Globe {
    fn default() -> Self {
        Globe {
            on: false,
            applied: None,
            planet: None,
            focus: [1.0, 0.0, 0.0],
            alt: ENTER_ALT,
            yaw: 0.0,
            cities: Vec::new(),
            version: 1,
            offered: HashSet::new(),
            offered_version: 0,
            patch: None,
            sphere_built: false,
            labels_version: 0,
            selected: None,
            pending_found: None,
            press: None,
            moved: 0.0,
            enter_request: None,
        }
    }
}

impl Globe {
    pub fn set_cities(&mut self, cities: Vec<CityInfo>) {
        self.cities = cities;
        self.version += 1;
    }

    pub fn add_city(&mut self, c: CityInfo) {
        self.cities.retain(|x| x.hex != c.hex);
        self.cities.push(c);
        self.version += 1;
    }

    pub fn remove_city(&mut self, hex: u32) {
        self.cities.retain(|x| x.hex != hex);
        self.version += 1;
    }

    pub fn name(&self, hex: u32) -> String {
        self.cities
            .iter()
            .find(|c| c.hex == hex)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("Ciudad {hex}"))
    }

    /// Pasa a ver el planeta, encima de la ciudad `hex`.
    pub fn enter(&mut self, hex: Option<u32>) {
        if let Some(c) = hex.and_then(|h| self.cities.iter().find(|c| c.hex == h)) {
            if let Some(cell) = planet::cell(c.cell) {
                self.focus = planet::unit(cell);
            }
        }
        self.alt = ENTER_ALT;
        self.on = true;
        self.selected = None;
    }

    fn city_at(&self, cell: u64) -> Option<&CityInfo> {
        self.cities.iter().find(|c| c.cell == cell)
    }
}

/// The player who owns the city, on its own line; nothing if it has no owner.
fn owner_line(c: &CityInfo) -> String {
    if c.owner.is_empty() {
        String::new()
    } else {
        format!("<span class='nick'>{}</span>", crate::esc(&c.owner))
    }
}

#[derive(Component)]
pub struct PlanetPart;
#[derive(Component)]
pub struct PatchPart;
#[derive(Component)]
pub struct CityMarker(u32);

/// Coordenadas del planeta (z hacia el norte) a las de Bevy (y hacia arriba).
fn to_world(p: [f64; 3], r: f64) -> Vec3 {
    Vec3::new((p[0] * r) as f32, (p[2] * r) as f32, (-p[1] * r) as f32)
}

fn from_world(v: Vec3) -> [f64; 3] {
    [v.x as f64, -v.z as f64, v.y as f64]
}

fn norm(p: [f64; 3]) -> [f64; 3] {
    let l = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-12);
    [p[0] / l, p[1] / l, p[2] / l]
}

/// Ejes locales en un punto: arriba, este y norte (en coordenadas de Bevy).
fn frame(f: [f64; 3]) -> (Vec3, Vec3, Vec3) {
    let up = to_world(f, 1.0).normalize();
    let pole = Vec3::Y;
    let east = pole.cross(up).try_normalize().unwrap_or(Vec3::X);
    let north = up.cross(east);
    (up, east, north)
}

fn land_color(e: f32) -> [f32; 4] {
    let lerp = |a: [f32; 3], b: [f32; 3], t: f32| {
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            1.0,
        ]
    };
    if e <= 0.0 {
        lerp(
            [0.28, 0.55, 0.85],
            [0.07, 0.20, 0.45],
            (-e / 0.6).clamp(0.0, 1.0),
        )
    } else if e < 0.6 {
        lerp([0.40, 0.66, 0.30], [0.62, 0.57, 0.36], e / 0.6)
    } else {
        lerp(
            [0.62, 0.57, 0.36],
            [0.93, 0.93, 0.93],
            ((e - 0.6) / 0.4).clamp(0.0, 1.0),
        )
    }
}

fn tint(c: [f32; 4], t: [f32; 3], k: f32) -> [f32; 4] {
    [
        c[0] + (t[0] - c[0]) * k,
        c[1] + (t[1] - c[1]) * k,
        c[2] + (t[2] - c[2]) * k,
        1.0,
    ]
}

fn unlit(mats: &mut Assets<StandardMaterial>) -> Handle<StandardMaterial> {
    mats.add(StandardMaterial {
        base_color: Color::WHITE,
        unlit: true,
        cull_mode: None,
        ..default()
    })
}

/// Hexágono bajo el cursor (rayo contra la esfera).
fn pick(window: &Window, cam: (&Camera, &GlobalTransform)) -> Option<CellIndex> {
    let c = window.cursor_position()?;
    let ray = cam.0.viewport_to_world(cam.1, c).ok()?;
    let (o, d) = (ray.origin.as_dvec3(), ray.direction.as_vec3().as_dvec3());
    // |o + t d|² = R²
    let b = o.dot(d);
    let cc = o.length_squared() - R * R;
    let disc = b * b - cc;
    if disc < 0.0 {
        return None;
    }
    let t = -b - disc.sqrt();
    if t < 0.0 {
        return None;
    }
    let p = (o + d * t).as_vec3();
    Some(planet::cell_at(from_world(p)))
}

#[allow(clippy::too_many_arguments)]
pub fn planet_system(
    mut commands: Commands,
    mut globe: ResMut<Globe>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut clear: ResMut<ClearColor>,
    windows: Query<&Window>,
    mut cams: Query<(&Camera, &GlobalTransform, &mut Transform, &mut Projection), With<Camera3d>>,
    mut vis: ParamSet<(
        Query<&mut Visibility, With<crate::CityPart>>,
        Query<&mut Visibility, With<crate::Car>>,
        Query<&mut Visibility, Or<(With<PlanetPart>, With<PatchPart>, With<CityMarker>)>>,
    )>,
    patch_q: Query<Entity, With<PatchPart>>,
    mut markers: Query<(Entity, &CityMarker, &mut Transform), Without<Camera3d>>,
    keys: Res<ButtonInput<KeyCode>>,
    buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    mut gizmos: Gizmos,
) {
    // Mostrar u ocultar lo de cada vista al cambiar.
    if globe.applied != Some(globe.on) {
        let on = globe.on;
        globe.applied = Some(on);
        let city_vis = if on {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        for mut v in vis.p0().iter_mut() {
            *v = city_vis;
        }
        if on {
            for mut v in vis.p1().iter_mut() {
                *v = Visibility::Hidden;
            }
        }
        for mut v in vis.p2().iter_mut() {
            *v = if on {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }
        clear.0 = if on {
            Color::srgb(0.02, 0.03, 0.07)
        } else {
            Color::srgb(0.53, 0.70, 0.86)
        };
        for id in ["budget", "toolbar", "exit-label"] {
            web::set_visible(id, !on);
        }
        web::set_visible("planet-labels", on);
        web::set_visible("planet-help", on);
        web::set_visible("help", !on);
        web::set_visible("found", false);
        web::set_visible("tip", false);
        if let Ok((_, _, _, mut proj)) = cams.single_mut() {
            if let Projection::Perspective(p) = &mut *proj {
                if !on {
                    p.near = 1.0;
                    p.far = 60_000.0;
                }
            }
        }
    }
    if !globe.on {
        return;
    }
    let Some(pl) = globe.planet else { return };

    // Globo entero, una vez.
    if !globe.sphere_built {
        globe.sphere_built = true;
        // Un poco por debajo: de fondo, para que los hexágonos queden siempre encima.
        let mut mesh = Sphere::new(R as f32 - 8.0)
            .mesh()
            .ico(48)
            .expect("icosfera");
        let colors: Vec<[f32; 4]> = match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
            Some(bevy::mesh::VertexAttributeValues::Float32x3(v)) => v
                .iter()
                .map(|p| land_color(pl.elevation_lod(norm(from_world(Vec3::from(*p))), 2)))
                .collect(),
            _ => Vec::new(),
        };
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
        commands.spawn((
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(unlit(&mut mats)),
            Transform::default(),
            PlanetPart,
        ));
    }
    if globe.offered_version != globe.version {
        let cells: Vec<u64> = globe.cities.iter().map(|c| c.cell).collect();
        globe.offered = pl.offered(&cells).into_iter().collect();
        globe.offered_version = globe.version;
    }

    // Cámara: arrastrar mueve el globo, la rueda acerca y el botón derecho gira.
    let mut enter_city = None;
    let (_, east, north) = frame(globe.focus);
    let (sy, cy) = globe.yaw.sin_cos();
    let fwd = north * cy + east * sy;
    let right = east * cy - north * sy;
    if scroll.delta.y != 0.0 {
        let k = if scroll.delta.y > 0.0 {
            0.85
        } else {
            1.0 / 0.85
        };
        globe.alt = (globe.alt * k).clamp(MIN_ALT, MAX_ALT);
        // Al acercarse del todo a una ciudad, se entra en ella.
        if scroll.delta.y > 0.0 && globe.alt <= MIN_ALT {
            let here = planet::cell_at(globe.focus);
            if let Some(c) = globe.city_at(u64::from(here)) {
                enter_city = Some(c.hex);
            }
        }
    }
    if buttons.just_pressed(MouseButton::Left) {
        globe.press = windows.single().ok().and_then(|w| w.cursor_position());
        globe.moved = 0.0;
    }
    if buttons.pressed(MouseButton::Left) && globe.press.is_some() {
        globe.moved += motion.delta.length();
        let k = (globe.alt as f64 + 1.0) / R * 0.0016;
        let d = -right * motion.delta.x + fwd * motion.delta.y;
        let f = to_world(globe.focus, 1.0) + d * k as f32;
        globe.focus = norm(from_world(f));
    }
    if buttons.pressed(MouseButton::Right) || buttons.pressed(MouseButton::Middle) {
        globe.yaw -= motion.delta.x * 0.005;
    }
    let step = globe.alt / R as f32 * 1.2;
    let mut mv = Vec3::ZERO;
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
    if mv != Vec3::ZERO {
        let f = to_world(globe.focus, 1.0) + mv * step * 0.03;
        globe.focus = norm(from_world(f));
    }
    // Inclinación: mirando hacia abajo desde lejos, de lado al acercarse.
    let (lo, hi) = (40f32.ln(), 3000f32.ln());
    let k = ((globe.alt.ln() - lo) / (hi - lo)).clamp(0.0, 1.0);
    let tilt = 0.85 * (1.0 - k * k * (3.0 - 2.0 * k));
    let (up, _, _) = frame(globe.focus);
    let target = up * R as f32;
    let cam_pos = target + (up * tilt.cos() - fwd * tilt.sin()) * globe.alt;
    let Ok((cam, cam_gt, mut cam_tf, mut proj)) = cams.single_mut() else {
        globe.enter_request = enter_city;
        return;
    };
    *cam_tf = Transform::from_translation(cam_pos).looking_at(target, fwd);
    if let Projection::Perspective(p) = &mut *proj {
        p.near = (globe.alt * 0.02).max(0.02);
        p.far = globe.alt + 2.2 * R as f32;
    }

    // Hexágonos de alrededor, más grandes cuanto más lejos (niveles de detalle de la
    // propia rejilla H3: resolución 7 de cerca, 5, 3 y 2 de lejos).
    let (res, spacing) = match globe.alt {
        a if a < PATCH_ALT => (7u8, 2.65f32),
        a if a < 600.0 => (5, 18.5),
        a if a < 4000.0 => (3, 130.0),
        _ => (2, 345.0),
    };
    let center = planet::cell_at(globe.focus);
    let center_r = center
        .parent(h3o::Resolution::try_from(res).expect("resolución"))
        .unwrap_or(center);
    let want_k = ((globe.alt * 1.6 / spacing) as u32 + 4).min(if res == 2 { 24 } else { 40 });
    let need = match globe.patch {
        None => true,
        Some((c, k, r, v)) => {
            r != res
                || v != globe.version
                || k < want_k
                || k > want_k * 2 + 4
                || planet::cell(c)
                    .and_then(|c| c.grid_distance(center_r).ok())
                    .is_none_or(|d| d as u32 * 3 > k)
        }
    };
    if need {
        for e in &patch_q {
            commands.entity(e).despawn();
        }
        let k = want_k + want_k / 2;
        let (fill, lines) = patch_meshes(&globe, &pl, center_r, k, res, spacing);
        let mat = unlit(&mut mats);
        commands.spawn((
            Mesh3d(meshes.add(fill)),
            MeshMaterial3d(mat.clone()),
            Transform::default(),
            PatchPart,
        ));
        commands.spawn((
            Mesh3d(meshes.add(lines)),
            MeshMaterial3d(mat),
            Transform::default(),
            PatchPart,
        ));
        globe.patch = Some((u64::from(center_r), k, res, globe.version));
    }

    // Una columna por ciudad, más alta cuanto más lejos se mira (para verla siempre).
    let mut have: HashSet<u32> = HashSet::new();
    let h = (globe.alt * 0.05).clamp(0.8, 400.0);
    for (e, m, mut tf) in &mut markers {
        let Some(c) = globe.cities.iter().find(|c| c.hex == m.0) else {
            commands.entity(e).despawn();
            continue;
        };
        have.insert(m.0);
        let Some(cell) = planet::cell(c.cell) else {
            continue;
        };
        let n = to_world(planet::unit(cell), 1.0);
        let grow = 1.0 + (c.population as f32 + 1.0).log10() * 0.5;
        let hh = h * grow;
        *tf = Transform::from_translation(n * (R as f32 + hh / 2.0))
            .with_rotation(Quat::from_rotation_arc(Vec3::Y, n))
            .with_scale(Vec3::new(h * 0.45, hh, h * 0.45));
    }
    let cyl = globe
        .cities
        .iter()
        .any(|c| !have.contains(&c.hex))
        .then(|| meshes.add(Cylinder::new(0.5, 1.0)));
    if let Some(cyl) = cyl {
        let mat = mats.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.55, 0.2),
            unlit: true,
            ..default()
        });
        for c in globe.cities.iter().filter(|c| !have.contains(&c.hex)) {
            commands.spawn((
                Mesh3d(cyl.clone()),
                MeshMaterial3d(mat.clone()),
                Transform::default(),
                CityMarker(c.hex),
            ));
        }
    }

    // Nombres de las ciudades encima de su columna.
    if globe.labels_version != globe.version {
        globe.labels_version = globe.version;
        let mut html = String::new();
        for c in &globe.cities {
            html.push_str(&format!(
                "<button class='plabel' id='pl-{}' data-hex='{}'>{}{}<small id='pl-{}-n'></small></button>",
                c.hex,
                c.hex,
                crate::esc(&c.name),
                owner_line(c),
                c.hex
            ));
        }
        web::set_html("planet-labels", &html);
    }
    let cam_world = cam_gt.translation();
    for c in &globe.cities {
        let id = format!("pl-{}", c.hex);
        let Some(cell) = planet::cell(c.cell) else {
            continue;
        };
        let n = to_world(planet::unit(cell), 1.0);
        let base = n * R as f32;
        let top = n * (R as f32 + h * (1.0 + (c.population as f32 + 1.0).log10() * 0.5));
        // Oculto si queda al otro lado del globo.
        let facing = (cam_world - base).dot(n) > 0.0;
        match cam.world_to_viewport(cam_gt, top) {
            Ok(px) if facing => {
                web::set_style(&id, "left", &format!("{}px", px.x));
                web::set_style(&id, "top", &format!("{}px", px.y));
                web::set_visible(&id, true);
                web::set_html(
                    &format!("{id}-n"),
                    &format!("{} hab.", crate::thousands(c.population as i64)),
                );
            }
            _ => web::set_visible(&id, false),
        }
    }

    // Hexágono bajo el cursor: qué es y qué se puede hacer.
    let Ok(window) = windows.single() else {
        globe.enter_request = enter_city;
        return;
    };
    let hover = pick(window, (cam, cam_gt));
    let cursor_px = window.cursor_position().unwrap_or_default();
    if let Some(hc) = hover.filter(|_| globe.alt < PATCH_ALT * 3.0) {
        let id = u64::from(hc);
        let corners: Vec<Vec3> = planet::corners(hc)
            .iter()
            .map(|p| to_world(*p, R + 0.05))
            .collect();
        let mut ring = corners.clone();
        ring.push(corners[0]);
        gizmos.linestrip(ring, Color::WHITE);
        let tip = if let Some(c) = globe.city_at(id) {
            format!(
                "<b>{}</b>{}<div>{} hab.</div>Clic: entrar en la ciudad",
                crate::esc(&c.name),
                owner_line(c),
                crate::thousands(c.population as i64)
            )
        } else if globe.offered.contains(&id) {
            format!(
                "Hexágono libre · clic: fundar <b>{}</b> aquí",
                crate::esc(&pl.city_name(id))
            )
        } else if !pl.is_land(hc) {
            "Agua".to_string()
        } else if hc.is_pentagon() {
            "Zona especial: no se puede construir".to_string()
        } else {
            "Aún cerrado: se abre cuando haya una ciudad a 2 hexágonos o menos".to_string()
        };
        web::set_html("tip", &tip);
        web::place("tip", cursor_px.x, cursor_px.y);
        web::set_visible("tip", true);
        // Clic (sin arrastrar): entrar en una ciudad o elegir dónde fundar.
        if buttons.just_released(MouseButton::Left) && globe.moved < 6.0 && globe.press.is_some() {
            if let Some(c) = globe.city_at(id) {
                enter_city = Some(c.hex);
            } else if globe.offered.contains(&id) {
                globe.selected = Some(id);
                web::set_html(
                    "found",
                    &format!(
                        "<div class='title'>Fundar {}</div>\
                         <p>Una ciudad nueva en este hexágono. Empieza como un pueblo con \
                         unos pocos vecinos y crece con lo que construyas. Será vecina de las \
                         ciudades que tenga a 2 hexágonos o menos.</p>\
                         <button data-act='found'>Fundar</button> \
                         <button data-act='found-cancel'>Cancelar</button>",
                        crate::esc(&pl.city_name(id))
                    ),
                );
                web::set_visible("found", true);
            }
        }
    } else {
        web::set_visible("tip", false);
    }
    if buttons.just_released(MouseButton::Left) {
        globe.press = None;
    }
    if let Some(sel) = globe.selected.and_then(planet::cell) {
        let corners: Vec<Vec3> = planet::corners(sel)
            .iter()
            .map(|p| to_world(*p, R + 0.06))
            .collect();
        let mut ring = corners.clone();
        ring.push(corners[0]);
        gizmos.linestrip(ring, Color::srgb(1.0, 0.85, 0.2));
    }
    globe.enter_request = enter_city;
}

/// Relleno de cada hexágono (con su color) y sus bordes.
fn patch_meshes(
    globe: &Globe,
    pl: &Planet,
    center: CellIndex,
    k: u32,
    res: u8,
    spacing: f32,
) -> (Mesh, Mesh) {
    let cells: Vec<CellIndex> = center.grid_disk(k);
    let fine = res == 7;
    // De lejos, solo las capas grandes del relieve; y los hexágonos grandes se levantan
    // un poco para que su centro plano no quede por debajo de la esfera.
    let octaves = match res {
        7 => 5,
        5 => 4,
        3 => 3,
        _ => 2,
    };
    let lift = 0.01 + (spacing as f64).powi(2) / (4.0 * R);
    let mut pos = Vec::new();
    let mut col = Vec::new();
    let mut nrm = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    let mut lpos = Vec::new();
    let mut lcol = Vec::new();
    let mut lnrm = Vec::new();
    for c in cells {
        let id = u64::from(c);
        let e = pl.elevation_lod(planet::unit(c), octaves);
        let land = e > 0.0;
        let mut color = land_color(e);
        if !fine {
        } else if globe.city_at(id).is_some() {
            color = [1.0, 0.55, 0.2, 1.0];
        } else if globe.offered.contains(&id) {
            color = tint(color, [1.0, 0.93, 0.55], 0.55);
        } else if land {
            color = tint(color, [0.35, 0.38, 0.33], 0.35);
        }
        let u = planet::unit(c);
        let n = to_world(u, 1.0);
        let base = pos.len() as u32;
        pos.push(to_world(u, R + lift).to_array());
        col.push(color);
        nrm.push(n.to_array());
        let corners = planet::corners(c);
        for p in &corners {
            pos.push(to_world(*p, R + lift).to_array());
            col.push(color);
            nrm.push(n.to_array());
        }
        let m = corners.len() as u32;
        for i in 0..m {
            idx.extend_from_slice(&[base, base + 1 + i, base + 1 + (i + 1) % m]);
        }
        if land && fine {
            let edge = [0.12, 0.16, 0.12, 1.0];
            for i in 0..corners.len() {
                for p in [corners[i], corners[(i + 1) % corners.len()]] {
                    lpos.push(to_world(p, R + 0.03).to_array());
                    lcol.push(edge);
                    lnrm.push(n.to_array());
                }
            }
        }
    }
    let fill = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, nrm)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, col)
    .with_inserted_indices(Indices::U32(idx));
    let lines = Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, lpos)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, lnrm)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, lcol);
    (fill, lines)
}
