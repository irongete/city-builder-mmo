//! Art catalog: which model or shape each thing in the game uses.
//!
//! Read from `web/assets/catalog.json`. No code needs to change to change the art:
//! just edit that file or replace the `.glb` files it points to. Each entry is
//! a glTF model (`model`) or, while there is no art, a colored box (`box`).

use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize, Clone, Debug)]
pub struct Catalog {
    /// Variants per building kind: residential, shop, office, school, gateway.
    pub buildings: HashMap<String, Vec<Visual>>,
    /// Building under construction.
    pub construction: Visual,
    /// Free lot (only visible with the zoning tools).
    pub empty_lot: Visual,
    /// Bridge pillar (optional; otherwise a gray column from the ground to the deck).
    #[serde(default)]
    pub bridge_pillar: Option<Visual>,
    /// Flames on top of a burning building.
    #[serde(default = "default_fire")]
    pub fire: Visual,
    pub roads: HashMap<String, RoadStyle>,
    pub vehicles: Vec<Visual>,
    /// Trucks that carry goods from factories to shops (if missing, cars are
    /// used).
    #[serde(default)]
    pub trucks: Vec<Visual>,
    /// Props placed automatically along the streets (street lamps, bins...).
    #[serde(default)]
    pub street_props: Vec<StreetProp>,
    pub terrain: Terrain,
}

/// A visible shape: glTF model or placeholder box.
#[derive(Deserialize, Clone, Debug)]
pub struct Visual {
    /// Path inside `assets/`, for example `models/house_a.glb#Scene0`.
    #[serde(default)]
    pub model: Option<String>,
    /// Placeholder box: width, height and depth in meters.
    #[serde(default = "default_box")]
    pub r#box: [f32; 3],
    #[serde(default = "default_color")]
    pub color: String,
    /// Opacity (1 = opaque).
    #[serde(default = "one")]
    pub alpha: f32,
    #[serde(default = "one")]
    pub scale: f32,
    /// Extra rotation in degrees, in case the model does not face +Z.
    #[serde(default)]
    pub yaw_deg: f32,
    /// Extra placeholder boxes (trees, benches...), placed relative to the main one.
    /// Ignored if there is a `model`.
    #[serde(default)]
    pub parts: Vec<Part>,
}

/// Extra box of a placeholder shape: `offset` = [right, base height, forward].
#[derive(Deserialize, Clone, Debug)]
pub struct Part {
    #[serde(default)]
    pub round: bool,
    #[serde(default)]
    pub tilt_deg: f32,
    /// Fraction of width and depth kept on the top face.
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
    /// Road width in meters.
    pub width: f32,
    pub color: String,
    /// Width of each sidewalk.
    pub sidewalk: f32,
    pub sidewalk_color: String,
    /// Center line (empty = no line).
    #[serde(default)]
    pub line_color: String,
    /// Image of the road and the sidewalk (path inside `assets/`; empty = plain color).
    /// On the road, the image spans from sidewalk to sidewalk.
    #[serde(default)]
    pub texture: String,
    #[serde(default)]
    pub sidewalk_texture: String,
    /// How many meters before the image repeats along the street (0 = the width).
    #[serde(default)]
    pub texture_length_m: f32,
    /// Modelled street piece that repeats and bends along the curve. If present, it replaces
    /// the colored strips.
    #[serde(default)]
    pub segment: Option<RoadSegment>,
    /// Piece placed at each junction (otherwise a disc in the road color).
    #[serde(default)]
    pub junction: Option<Visual>,
}

/// Mesh of a street segment: x from side to side (0 in the center), y up and z
/// lengthwise, from 0 to `length_m`. Example: `models/street.glb#Mesh0/Primitive0` and
/// `models/street.glb#Material0`.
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
    /// One every so many meters, on each side.
    pub every_m: f32,
    /// On which streets: "local", "avenue" or "all".
    #[serde(default = "all")]
    pub on: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Terrain {
    pub color: String,
    #[serde(default = "default_outside")]
    pub outside_color: String,
    /// Shores and water bed.
    #[serde(default = "default_sand")]
    pub sand_color: String,
    /// High areas.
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

/// Fallback catalog, the same one shipped in `web/assets/catalog.json`.
pub const DEFAULT: &str = include_str!("../../../web/assets/catalog.json");

pub fn parse(s: &str) -> Result<Catalog, String> {
    serde_json::from_str(s).map_err(|e| e.to_string())
}

/// "#rrggbb" → (r, g, b) in 0..1.
pub fn rgb(hex: &str) -> (f32, f32, f32) {
    let h = hex.trim_start_matches('#');
    let p = |i: usize| {
        u8::from_str_radix(h.get(i..i + 2).unwrap_or("cc"), 16).unwrap_or(204) as f32 / 255.0
    };
    (p(0), p(2), p(4))
}
