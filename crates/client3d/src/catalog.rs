//! Catálogo de arte: qué modelo o forma usa cada cosa del juego.
//!
//! Se lee de `web/assets/catalog.json`. Para cambiar el arte no hace falta tocar código:
//! basta con editar ese fichero o sustituir los `.glb` a los que apunta. Cada entrada es
//! un modelo glTF (`model`) o, mientras no haya arte, una caja de color (`box`).

use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize, Clone, Debug)]
pub struct Catalog {
    /// Variantes por tipo de edificio: residential, shop, office, school, gateway.
    pub buildings: HashMap<String, Vec<Visual>>,
    /// Edificio en obras.
    pub construction: Visual,
    /// Solar libre (se ve solo con las herramientas de zona).
    pub empty_lot: Visual,
    /// Pilar de puente (opcional; si no, una columna gris que llega del suelo al tablero).
    #[serde(default)]
    pub bridge_pillar: Option<Visual>,
    /// Llamas encima de un edificio que arde.
    #[serde(default = "default_fire")]
    pub fire: Visual,
    pub roads: HashMap<String, RoadStyle>,
    pub vehicles: Vec<Visual>,
    /// Camiones que llevan productos de las fábricas a las tiendas (si no hay, se usan
    /// los coches).
    #[serde(default)]
    pub trucks: Vec<Visual>,
    /// Decoración que se coloca sola a lo largo de las calles (farolas, papeleras...).
    #[serde(default)]
    pub street_props: Vec<StreetProp>,
    pub terrain: Terrain,
}

/// Una forma visible: modelo glTF o caja de relleno.
#[derive(Deserialize, Clone, Debug)]
pub struct Visual {
    /// Ruta dentro de `assets/`, por ejemplo `models/casa_a.glb#Scene0`.
    #[serde(default)]
    pub model: Option<String>,
    /// Caja de relleno: ancho, alto y fondo en metros.
    #[serde(default = "default_box")]
    pub r#box: [f32; 3],
    #[serde(default = "default_color")]
    pub color: String,
    /// Opacidad (1 = opaco).
    #[serde(default = "one")]
    pub alpha: f32,
    #[serde(default = "one")]
    pub scale: f32,
    /// Giro extra en grados, por si el modelo no mira hacia +Z.
    #[serde(default)]
    pub yaw_deg: f32,
    /// Cajas extra de relleno (árboles, bancos...), colocadas respecto a la principal.
    /// Se ignoran si hay `model`.
    #[serde(default)]
    pub parts: Vec<Part>,
}

/// Caja extra de una forma de relleno: `offset` = [derecha, altura de la base, delante].
#[derive(Deserialize, Clone, Debug)]
pub struct Part {
    #[serde(default)]
    pub round: bool,
    #[serde(default)]
    pub tilt_deg: f32,
    /// Fracción de ancho y fondo conservada en la cara superior.
    #[serde(default)]
    pub top: Option<[f32; 2]>,
    #[serde(default = "default_box")]
    pub r#box: [f32; 3],
    #[serde(default = "default_color")]
    pub color: String,
    #[serde(default)]
    pub offset: [f32; 3],
}

#[derive(Deserialize, Clone, Debug)]
pub struct RoadStyle {
    /// Ancho de la calzada en metros.
    pub width: f32,
    pub color: String,
    /// Ancho de cada acera.
    pub sidewalk: f32,
    pub sidewalk_color: String,
    /// Línea central (vacío = sin línea).
    #[serde(default)]
    pub line_color: String,
    /// Imagen de la calzada y de la acera (ruta dentro de `assets/`; vacío = color liso).
    /// En la calzada, el ancho de la imagen va de acera a acera.
    #[serde(default)]
    pub texture: String,
    #[serde(default)]
    pub sidewalk_texture: String,
    /// Cada cuántos metros se repite la imagen a lo largo de la calle (0 = el ancho).
    #[serde(default)]
    pub texture_length_m: f32,
    /// Pieza de calle modelada que se repite y se dobla por la curva. Si está, sustituye a
    /// las tiras de colores.
    #[serde(default)]
    pub segment: Option<RoadSegment>,
    /// Pieza que se pone en cada cruce (si no, un disco del color de la calzada).
    #[serde(default)]
    pub junction: Option<Visual>,
}

/// Malla de un tramo de calle: x de lado a lado (0 en el centro), y hacia arriba y z a lo
/// largo, de 0 a `length_m`. Ejemplo: `models/calle.glb#Mesh0/Primitive0` y
/// `models/calle.glb#Material0`.
#[derive(Deserialize, Clone, Debug)]
pub struct RoadSegment {
    pub mesh: String,
    #[serde(default)]
    pub material: String,
    pub length_m: f32,
}

#[derive(Deserialize, Clone, Debug)]
#[allow(dead_code)]
pub struct StreetProp {
    pub name: String,
    pub visual: Visual,
    /// Una cada tantos metros, a cada lado.
    pub every_m: f32,
    /// En qué calles: "local", "avenue" o "all".
    #[serde(default = "all")]
    pub on: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Terrain {
    pub color: String,
    #[serde(default = "default_outside")]
    pub outside_color: String,
    /// Orillas y fondo del agua.
    #[serde(default = "default_sand")]
    pub sand_color: String,
    /// Zonas altas.
    #[serde(default = "default_high")]
    pub high_color: String,
    #[serde(default = "default_water")]
    pub water_color: String,
}

fn default_sand() -> String {
    "#c9b98a".into()
}
fn default_high() -> String {
    "#7d8a5a".into()
}
fn default_water() -> String {
    "#3d7fb8".into()
}

fn default_fire() -> Visual {
    serde_json::from_str(r##"{ "box": [17, 16, 17], "color": "#ff6a1a", "alpha": 0.55 }"##).unwrap()
}

fn default_box() -> [f32; 3] {
    [10.0, 10.0, 10.0]
}
fn default_color() -> String {
    "#cccccc".into()
}
fn default_outside() -> String {
    "#2b3a2a".into()
}
fn one() -> f32 {
    1.0
}
fn all() -> String {
    "all".into()
}

/// Catálogo de reserva, el mismo que trae `web/assets/catalog.json`.
pub const DEFAULT: &str = include_str!("../../../web/assets/catalog.json");

pub fn parse(s: &str) -> Result<Catalog, String> {
    serde_json::from_str(s).map_err(|e| e.to_string())
}

/// "#rrggbb" → (r, g, b) en 0..1.
pub fn rgb(hex: &str) -> (f32, f32, f32) {
    let h = hex.trim_start_matches('#');
    let p = |i: usize| {
        u8::from_str_radix(h.get(i..i + 2).unwrap_or("cc"), 16).unwrap_or(204) as f32 / 255.0
    };
    (p(0), p(2), p(4))
}
