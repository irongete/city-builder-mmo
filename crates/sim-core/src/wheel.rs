//! Time wheel: one bucket per second. O(1) insertion and extraction.
//!
//! Each citizen has exactly one pending event and never more than two days ahead,
//! so a wheel of 2 × 86,400 buckets is enough. The wheel does not need to be saved in the
//! snapshot: it is rebuilt from the citizens' `next_time` column.

use crate::time::{GameTime, DAY};

pub const SPAN: u32 = 2 * DAY;

pub struct EventWheel {
    buckets: Vec<Vec<u32>>,
    /// Instant of the next second not yet processed.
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
        assert!(at >= self.now, "event in the past");
        assert!(at - self.now < SPAN, "event too far ahead");
        self.buckets[(at % SPAN) as usize].push(id);
        self.len += 1;
    }

    /// Takes the events of the current second into `out` and advances one second.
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

    /// Approximate memory of the wheel in bytes.
    pub fn heap_bytes(&self) -> usize {
        self.buckets.iter().map(|b| b.capacity() * 4).sum::<usize>()
            + self.buckets.capacity() * std::mem::size_of::<Vec<u32>>()
    }
}
