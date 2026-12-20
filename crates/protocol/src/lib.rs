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
    Watch { hex: u32 },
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
