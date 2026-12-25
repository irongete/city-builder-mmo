//! Game time: seconds since the start of the world. One game day = one real day.

pub type GameTime = u32;

pub const MINUTE: u32 = 60;
pub const HOUR: u32 = 3600;
pub const DAY: u32 = 86_400;

pub fn fmt(t: GameTime) -> String {
    let d = t / DAY;
    let s = t % DAY;
    format!("day {} {:02}:{:02}", d, s / HOUR, (s % HOUR) / MINUTE)
}
