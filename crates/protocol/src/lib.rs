//! Mensajes entre servidor y cliente. El mismo crate se compila para el servidor y para
//! el cliente wasm, así que los dos lados nunca se desincronizan en formato.
//!
//! Formato en el cable: postcard (binario compacto) dentro de mensajes binarios de WebSocket.

use serde::{Deserialize, Serialize};

pub mod planet;
pub mod terrain;

/// Tiempo de juego en segundos desde el inicio del mundo.
pub type GameTime = u32;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CityInfo {
    pub hex: u32,
    /// Hexágono del planeta (celda H3, ver `planet`).
    pub cell: u64,
    pub name: String,
    /// Lado del terreno, en metros.
    pub size: f32,
    pub population: u32,
    /// Nombre del jugador que la gobierna (vacío: sin dueño, solo se puede mirar).
    pub owner: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Trip {
    pub gid: u64,
    pub depart: GameTime,
    pub arrive: GameTime,
    /// Cruces por los que pasa (índices de `Layout::nodes`). Vacía si va directo por
    /// el mismo tramo.
    pub path: Vec<u32>,
    /// Edificios de salida y llegada (índices de `Layout::lots`): el viaje empieza y
    /// acaba en su puerta.
    pub from_lot: u32,
    pub to_lot: u32,
    /// Tramo por la carretera entre ciudades: 1 = saliendo, -1 = llegando, 0 = dentro.
    pub highway: i8,
    /// Ciudad de destino (saliendo) o de origen (llegando).
    pub other_hex: u32,
    /// 0 = coche de un vecino, 1 = camión con productos.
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
    /// Población: residentes (estén en casa o fuera).
    pub residents: u32,
    pub free_homes: u32,
    pub free_jobs: u32,
    pub free_school_seats: u32,
    pub unemployed: u32,
    pub immigrants: u32,
    pub emigrants: u32,
    /// Vecinos que trabajan en otra ciudad gracias al mercado de trabajo.
    pub hired_elsewhere: u32,
    pub income_tax_pct: u8,
    pub sales_tax_pct: u8,
    pub business_tax_pct: u8,
    /// Presupuesto en céntimos: renta, ventas, calles, colegios, parques, bomberos,
    /// policía, sanidad, empresas (gastos en negativo).
    pub budget_today: [i64; 9],
    pub budget_yesterday: [i64; 9],
    /// Demanda, en personas reales: puestos que esperan vecino porque no hay casa libre,
    /// ratos de ocio sin tienda (ayer) y parados sin ningún puesto libre.
    pub demand_homes: u32,
    pub demand_shops: u32,
    pub demand_jobs: u32,
    /// Vecinos sin ningún parque a distancia de paseo de su casa.
    pub demand_parks: u32,
    /// Vecinos cuya casa queda fuera del alcance de los bomberos.
    pub demand_fire: u32,
    pub fires: u32,
    pub fires_put_out: u32,
    pub buildings_burned: u32,
    /// Vecinos sin comisaría / sin centro de salud a su alcance.
    pub demand_police: u32,
    pub demand_health: u32,
    /// Robos en tiendas que salieron bien y que paró la policía.
    pub crimes: u32,
    pub crimes_stopped: u32,
    /// Vecinos que enfermaron y fueron atendidos / se quedaron en casa sin médico.
    pub sick_treated: u32,
    pub sick_untreated: u32,
    /// Comercio: unidades que las tiendas trajeron de fuera del mapa (hoy o ayer).
    pub demand_industry: u32,
    /// Unidades fabricadas, vendidas a los vecinos, recibidas de ciudades vecinas,
    /// enviadas a ellas y traídas de fuera del mapa (desde que empezó la ciudad).
    pub goods_produced: u64,
    pub goods_sold: u64,
    pub goods_from_neighbors: u64,
    pub goods_exported: u64,
    pub goods_imported: u64,
    /// Ciclo de vida (desde que empezó la ciudad): nacimientos, muertes, parejas nuevas y
    /// jóvenes que se han independizado.
    pub births: u32,
    pub deaths: u32,
    pub couples: u32,
    pub moved_out: u32,
    /// Residentes por edad: niños, en edad de trabajar y jubilados.
    pub ages: [u32; 3],
    /// La ciudad está abandonada (su dueño dejó de jugar) y se está vaciando.
    pub abandoned: bool,
    /// Personas que han llegado mudándose de otra ciudad / que se han ido a vivir a otra.
    pub moved_in: u32,
    pub moved_away: u32,
    /// Qué eligen los vecinos en su tiempo libre (desde que empezó la ciudad): casa,
    /// comer, compras, parque, turismo, médico.
    pub choices: [u32; 6],
    /// Salud media de los vecinos presentes (0-100).
    pub health: u8,
}

/// Tipos de edificio en `Lot::kind` (bit 0x80 = en obras).
pub mod kind {
    pub const RESIDENTIAL: u8 = 0;
    pub const SHOP: u8 = 1;
    pub const OFFICE: u8 = 2;
    pub const SCHOOL: u8 = 3;
    /// Solar libre junto a una calle.
    pub const EMPTY: u8 = 4;
    pub const GATEWAY: u8 = 5;
    /// Solar anulado (no se dibuja).
    pub const VOID: u8 = 6;
    pub const PARK: u8 = 7;
    pub const FIRE_STATION: u8 = 8;
    pub const CLINIC: u8 = 9;
    pub const POLICE: u8 = 10;
    /// Fábrica (zona de industria).
    pub const INDUSTRY: u8 = 11;
    /// Ardiendo ahora mismo.
    pub const FIRE: u8 = 0x20;
    /// Bits de estado (no forman parte del tipo).
    pub const FLAGS: u8 = UNDER_CONSTRUCTION | CLOSING | FIRE;
    pub const UNDER_CONSTRUCTION: u8 = 0x80;
    /// En demolición: se derriba cuando se vacía.
    pub const CLOSING: u8 = 0x40;
    /// `Edge::kind` de un tramo demolido (no se dibuja).
    pub const DEAD_ROAD: u8 = 255;
}

/// Tramo de calle: curva Bézier cuadrática de `a` a `b` con punto de control `ctrl`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Edge {
    pub a: u32,
    pub b: u32,
    pub ctrl: [f32; 2],
    /// 0 = calle, 1 = avenida.
    pub kind: u8,
}

/// Edificio o solar.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Lot {
    pub pos: [f32; 2],
    /// Orientación de la fachada, en radianes.
    pub rot: f32,
    pub kind: u8,
    /// Tramo al que da la puerta (`u32::MAX` si ninguno) y posición en su curva (0..1).
    pub edge: u32,
    pub t: f32,
}

/// Lo que un jugador pide construir. El servidor decide si se puede.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Order {
    /// Calle de `from` a `to` (metros). Con `ctrl`, curva con ese punto de control.
    Road {
        from: [f32; 2],
        ctrl: Option<[f32; 2]>,
        to: [f32; 2],
        avenue: bool,
    },
    /// Zonificar un solar (índice de `Layout::lots`) con un tipo de `kind`.
    Zone { lot: u32, kind: u8 },
    /// Demoler un edificio (o cancelar su obra).
    DemolishLot { lot: u32 },
    /// Demoler un tramo de calle (índice de `Layout::edges`).
    DemolishRoad { edge: u32 },
    /// Fijar los impuestos de la ciudad, en porcentaje (0-30).
    SetTaxes { income: u8, sales: u8, business: u8 },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ServerMsg {
    /// Al conectar: ciudades del mundo y reloj.
    Hello {
        cities: Vec<CityInfo>,
        /// Semilla del planeta (tierra y mar, ver `planet::Planet`).
        planet_seed: u64,
        /// Segundos de juego por segundo real.
        speed: f32,
        time: GameTime,
    },
    /// Plano de una ciudad: cruces, tramos de calle y solares.
    Layout {
        hex: u32,
        size: f32,
        /// Índice del solar que es el punto de entrada.
        gateway: u32,
        nodes: Vec<[f32; 2]>,
        edges: Vec<Edge>,
        lots: Vec<Lot>,
        /// Ciudades vecinas, unidas por la carretera que sale de la entrada.
        neighbors: Vec<u32>,
        /// Versión del plano: los cambios (`LayoutDelta`) parten de una versión concreta.
        version: u32,
        /// Terreno (ver `terrain::Terrain`): semilla, relieve y paisaje.
        terrain: terrain::Terrain,
    },
    /// Cambios del plano desde la versión `base`: cruces, tramos y solares nuevos o
    /// cambiados, por índice (nunca se borran; los demolidos cambian de tipo). Si el
    /// cliente no tiene la versión `base`, debe pedir el plano entero con `Watch`.
    LayoutDelta {
        hex: u32,
        base: u32,
        version: u32,
        nodes: Vec<(u32, [f32; 2])>,
        edges: Vec<(u32, Edge)>,
        lots: Vec<(u32, Lot)>,
    },
    /// Respuesta a una orden de este cliente.
    OrderResult {
        ok: bool,
        message: String,
    },
    /// Viajes que empiezan (o están en curso, al empezar a mirar una ciudad).
    Trips {
        hex: u32,
        trips: Vec<Trip>,
    },
    Clock {
        time: GameTime,
    },
    /// Alguien ha fundado una ciudad nueva.
    CityFounded {
        city: CityInfo,
    },
    Stats {
        cities: Vec<CityStats>,
    },
    /// Has entrado (o te has registrado): tu nombre, la clave que el navegador guarda
    /// para volver a entrar y las ciudades que gobiernas.
    Account {
        name: String,
        token: String,
        cities: Vec<u32>,
    },
    /// La clave guardada no vale (por ejemplo, el mundo se ha empezado de nuevo).
    LoginFailed {
        message: String,
    },
    /// Una ciudad ha cambiado de dueño (vacío: ya no tiene).
    CityOwner {
        hex: u32,
        owner: String,
    },
    /// Una ciudad abandonada se ha quedado vacía y ha desaparecido: su hexágono vuelve a
    /// estar libre.
    CityGone {
        hex: u32,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ClientMsg {
    /// Empezar a mirar una ciudad (deja de mirar la anterior).
    Watch {
        hex: u32,
    },
    Order {
        hex: u32,
        order: Order,
    },
    /// Fundar una ciudad en un hexágono libre (de los que ofrece `planet::Planet::offered`).
    FoundCity {
        cell: u64,
    },
    /// Crear una cuenta con este nombre.
    Register {
        name: String,
    },
    /// Volver a entrar con la clave que dio `ServerMsg::Account`.
    Login {
        token: String,
    },
    /// Quedarse una ciudad sin dueño.
    ClaimCity {
        hex: u32,
    },
}

pub fn encode<T: Serialize>(m: &T) -> Vec<u8> {
    postcard::to_allocvec(m).expect("serializar")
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
