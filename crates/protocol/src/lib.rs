//! Mensajes entre servidor y cliente. El mismo crate se compila para el servidor y para
//! el cliente wasm, así que los dos lados nunca se desincronizan en formato.
//!
//! Formato en el cable: postcard (binario compacto) dentro de mensajes binarios de WebSocket.

use serde::{Deserialize, Serialize};

/// Tiempo de juego en segundos desde el inicio del mundo.
pub type GameTime = u32;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CityInfo {
    pub hex: u32,
    pub w: u32,
    pub h: u32,
    pub population: u32,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Trip {
    pub gid: u64,
    pub depart: GameTime,
    pub arrive: GameTime,
    /// Cruces por los que pasa (id de nodo = y * w + x).
    pub path: Vec<u32>,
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
}

/// Tipos de edificio en `Layout::kinds` (bit 0x80 = en obras).
pub mod kind {
    pub const RESIDENTIAL: u8 = 0;
    pub const SHOP: u8 = 1;
    pub const OFFICE: u8 = 2;
    pub const SCHOOL: u8 = 3;
    pub const EMPTY: u8 = 4;
    pub const UNDER_CONSTRUCTION: u8 = 0x80;
}

/// Lo que un jugador pide construir. El servidor decide si se puede.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Order {
    /// Calle recta entre dos cruces de la misma fila o columna.
    Road { from: u32, to: u32 },
    /// Zonificar un solar con un tipo de `kind`.
    Zone { node: u32, kind: u8 },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ServerMsg {
    /// Al conectar: ciudades del mundo y reloj.
    Hello {
        cities: Vec<CityInfo>,
        /// Segundos de juego por segundo real.
        speed: f32,
        time: GameTime,
    },
    /// Plano de una ciudad: tipo de edificio en cada cruce.
    Layout {
        hex: u32,
        w: u32,
        h: u32,
        gateway: u32,
        kinds: Vec<u8>,
        /// 1 por tramo construido: primero los horizontales (fila a fila, `w-1` por fila),
        /// luego los verticales (`w` por fila, `h-1` filas).
        roads: Vec<u8>,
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
    Stats {
        cities: Vec<CityStats>,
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
            }],
        };
        assert_eq!(decode::<ServerMsg>(&encode(&m)), Some(m));
    }
}
