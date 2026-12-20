//! Rueda de tiempo: una cubeta por segundo. Inserción y extracción O(1).
//!
//! Cada ciudadano tiene exactamente un evento pendiente y nunca a más de dos días vista,
//! así que una rueda de 2 × 86.400 cubetas basta. La rueda no necesita guardarse en el
//! snapshot: se reconstruye a partir de la columna `next_time` de los ciudadanos.

use crate::time::{GameTime, DAY};

pub const SPAN: u32 = 2 * DAY;

pub struct EventWheel {
    buckets: Vec<Vec<u32>>,
    /// Instante del próximo segundo aún no procesado.
    now: GameTime,
    len: usize,
}

impl EventWheel {
    pub fn new(start: GameTime) -> Self {
        EventWheel {
            buckets: (0..SPAN).map(|_| Vec::new()).collect(),
            now: start,
            len: 0,
        }
    }

    pub fn now(&self) -> GameTime {
        self.now
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn schedule(&mut self, at: GameTime, id: u32) {
        assert!(at >= self.now, "evento en el pasado");
        assert!(at - self.now < SPAN, "evento demasiado lejano");
        self.buckets[(at % SPAN) as usize].push(id);
        self.len += 1;
    }

    /// Saca los eventos del segundo actual en `out` y avanza un segundo.
    #[inline]
    pub fn pop_second(&mut self, out: &mut Vec<u32>) -> GameTime {
        let t = self.now;
        let b = &mut self.buckets[(t % SPAN) as usize];
        out.clear();
        std::mem::swap(b, out);
        self.len -= out.len();
        self.now += 1;
        t
    }

    /// Memoria aproximada de la rueda en bytes.
    pub fn heap_bytes(&self) -> usize {
        self.buckets.iter().map(|b| b.capacity() * 4).sum::<usize>()
            + self.buckets.capacity() * std::mem::size_of::<Vec<u32>>()
    }
}
