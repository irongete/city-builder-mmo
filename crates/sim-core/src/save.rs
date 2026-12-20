//! Guardar y cargar el mundo entero: las ciudades (cada una con su snapshot), quién va
//! por la carretera entre ciudades, los mensajes pendientes y los contadores.
//!
//! Se guarda entre dos pasos, así que no hay nada a medias: al cargar, la simulación
//! sigue exactamente donde estaba.

use crate::city::CitizenRecord;
use crate::sim::{CityMsg, SimStats, Transfer, NUM_ACTIONS};

pub const WORLD_MAGIC: &[u8; 8] = b"CBMWv002";
/// Versión anterior (se sigue pudiendo cargar).
pub const WORLD_MAGIC_V1: &[u8; 8] = b"CBMWv001";

#[derive(Default)]
pub struct W(pub Vec<u8>);

impl W {
    pub fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    pub fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn bytes(&mut self, b: &[u8]) {
        self.u64(b.len() as u64);
        self.0.extend_from_slice(b);
    }
}

pub struct R<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> R<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        R { buf, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.buf.len() {
            return Err("fichero del mundo cortado".into());
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    pub fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    pub fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    pub fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub fn i64(&mut self) -> Result<i64, String> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub fn bytes(&mut self) -> Result<&'a [u8], String> {
        let n = self.u64()? as usize;
        self.take(n)
    }
}

/// Contadores de `SimStats` en el orden en que se guardan. Los nuevos van al final:
/// un fichero antiguo trae menos y los que faltan quedan a cero.
fn counters(s: &mut SimStats) -> [&mut u64; 49] {
    let [c0, c1, c2, c3, c4, c5] = &mut s.choices;
    [
        &mut s.events,
        &mut s.trips,
        &mut s.trip_seconds_total,
        &mut s.leisure_visits,
        &mut s.leisure_full,
        &mut s.leisure_no_venue,
        &mut s.wages_unpaid,
        &mut s.exits,
        &mut s.entries,
        &mut s.duplicates_ignored,
        &mut s.immigrants,
        &mut s.emigrants,
        &mut s.relocations,
        &mut s.layoffs,
        &mut s.hired_elsewhere,
        &mut s.tourist_trips,
        &mut s.park_visits,
        &mut s.fires,
        &mut s.fires_put_out,
        &mut s.buildings_burned,
        &mut s.sick_treated,
        &mut s.sick_untreated,
        &mut s.crimes,
        &mut s.crimes_stopped,
        &mut s.goods_produced,
        &mut s.goods_local,
        &mut s.goods_imported,
        &mut s.goods_sold,
        &mut s.goods_lost,
        &mut s.out_of_stock,
        &mut s.goods_ordered_out,
        &mut s.goods_from_neighbors,
        &mut s.goods_exported,
        &mut s.births,
        &mut s.deaths,
        &mut s.couples,
        &mut s.moved_out,
        &mut s.retirements,
        &mut s.business_tax,
        &mut s.moved_in,
        &mut s.moved_away,
        &mut s.migrants_turned_away,
        &mut s.moved_for_work,
        c0,
        c1,
        c2,
        c3,
        c4,
        c5,
    ]
}

pub fn put_stats(w: &mut W, s: &SimStats) {
    let mut s = s.clone();
    w.u32(NUM_ACTIONS as u32);
    for v in s.events_by_action {
        w.u64(v);
    }
    let c = counters(&mut s);
    w.u32(c.len() as u32);
    for v in c {
        w.u64(*v);
    }
    for v in [s.wages_paid, s.sales, s.taxes] {
        w.i64(v);
    }
}

/// `version` 1: 11 acciones y 20 contadores sin longitud delante.
pub fn get_stats(r: &mut R, version: u8) -> Result<SimStats, String> {
    let mut s = SimStats::default();
    let na = if version == 1 { 11 } else { r.u32()? as usize };
    for i in 0..na {
        let v = r.u64()?;
        if i < NUM_ACTIONS {
            s.events_by_action[i] = v;
        }
    }
    let nc = if version == 1 { 20 } else { r.u32()? as usize };
    let mut vals = Vec::with_capacity(nc);
    for _ in 0..nc {
        vals.push(r.u64()?);
    }
    for (f, v) in counters(&mut s).into_iter().zip(vals) {
        *f = v;
    }
    s.wages_paid = r.i64()?;
    s.sales = r.i64()?;
    s.taxes = r.i64()?;
    Ok(s)
}

pub fn put_transfer(w: &mut W, t: &Transfer) {
    w.u32(t.to_hex);
    w.u32(t.arrive_at);
    let c = &t.record;
    w.u64(c.gid);
    for v in [c.seq, c.home_hex, c.home, c.household, c.job_hex, c.job] {
        w.u32(v);
    }
    w.u8(c.age);
    w.i64(c.money);
    for v in [c.hunger, c.energy, c.fun] {
        w.u8(v);
    }
    w.u32(c.wake_min as u32);
    w.u32(c.traits);
    w.u8(c.purpose);
    w.u32(c.dest_hex);
    w.u32(c.last_update);
}

pub fn get_transfer(r: &mut R) -> Result<Transfer, String> {
    let to_hex = r.u32()?;
    let arrive_at = r.u32()?;
    let gid = r.u64()?;
    let (seq, home_hex, home, household, job_hex, job) =
        (r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?);
    let age = r.u8()?;
    let money = r.i64()?;
    let (hunger, energy, fun) = (r.u8()?, r.u8()?, r.u8()?);
    let wake_min = r.u32()? as u16;
    let traits = r.u32()?;
    let purpose = r.u8()?;
    let dest_hex = r.u32()?;
    let last_update = r.u32()?;
    Ok(Transfer {
        to_hex,
        arrive_at,
        record: CitizenRecord {
            gid,
            seq,
            home_hex,
            home,
            household,
            job_hex,
            job,
            age,
            money,
            hunger,
            energy,
            fun,
            wake_min,
            traits,
            purpose,
            dest_hex,
            last_update,
        },
    })
}

pub fn put_msg(w: &mut W, m: &CityMsg) {
    match *m {
        CityMsg::ReleaseSeat { to_hex, building } => {
            w.u8(0);
            w.u32(to_hex);
            w.u32(building);
        }
        CityMsg::ReserveSeat {
            to_hex,
            building,
            gid,
            home_hex,
        } => {
            w.u8(1);
            w.u32(to_hex);
            w.u32(building);
            w.u64(gid);
            w.u32(home_hex);
        }
        CityMsg::SeatReserved {
            to_hex,
            gid,
            job_hex,
            building,
        } => {
            w.u8(2);
            w.u32(to_hex);
            w.u64(gid);
            w.u32(job_hex);
            w.u32(building);
        }
        CityMsg::JobsNearby { to_hex, free } => {
            w.u8(3);
            w.u32(to_hex);
            w.u32(free);
        }
        CityMsg::ServicePayment {
            to_hex,
            from_hex,
            cents,
        } => {
            w.u8(4);
            w.u32(to_hex);
            w.u32(from_hex);
            w.i64(cents);
        }
        CityMsg::GoodsNearby { to_hex, sources } => {
            w.u8(5);
            w.u32(to_hex);
            for (h, u) in sources {
                w.u32(h);
                w.u32(u);
            }
        }
        CityMsg::GoodsOrder {
            to_hex,
            from_hex,
            shop,
            product,
            units,
            cents,
        } => {
            w.u8(6);
            w.u32(to_hex);
            w.u32(from_hex);
            w.u32(shop);
            w.u8(product);
            w.u32(units);
            w.i64(cents);
        }
        CityMsg::GoodsShipped {
            to_hex,
            from_hex,
            shop,
            ordered,
            shipped,
            refund,
        } => {
            w.u8(7);
            w.u32(to_hex);
            w.u32(from_hex);
            w.u32(shop);
            w.u32(ordered);
            w.u32(shipped);
            w.i64(refund);
        }
        CityMsg::HomesNearby { to_hex, hex, free } => {
            w.u8(8);
            w.u32(to_hex);
            w.u32(hex);
            w.u32(free);
        }
        CityMsg::CityGone { to_hex, gone } => {
            w.u8(9);
            w.u32(to_hex);
            w.u32(gone);
        }
        CityMsg::HomesIn { to_hex, ref homes } => {
            w.u8(10);
            w.u32(to_hex);
            w.u32(homes.len() as u32);
            for &(h, n) in homes {
                w.u32(h);
                w.u32(n);
            }
        }
    }
}

pub fn get_msg(r: &mut R) -> Result<CityMsg, String> {
    Ok(match r.u8()? {
        0 => CityMsg::ReleaseSeat {
            to_hex: r.u32()?,
            building: r.u32()?,
        },
        1 => CityMsg::ReserveSeat {
            to_hex: r.u32()?,
            building: r.u32()?,
            gid: r.u64()?,
            home_hex: r.u32()?,
        },
        2 => CityMsg::SeatReserved {
            to_hex: r.u32()?,
            gid: r.u64()?,
            job_hex: r.u32()?,
            building: r.u32()?,
        },
        3 => CityMsg::JobsNearby {
            to_hex: r.u32()?,
            free: r.u32()?,
        },
        4 => CityMsg::ServicePayment {
            to_hex: r.u32()?,
            from_hex: r.u32()?,
            cents: r.i64()?,
        },
        5 => {
            let to_hex = r.u32()?;
            let mut sources = [(0, 0); 3];
            for s in &mut sources {
                *s = (r.u32()?, r.u32()?);
            }
            CityMsg::GoodsNearby { to_hex, sources }
        }
        6 => CityMsg::GoodsOrder {
            to_hex: r.u32()?,
            from_hex: r.u32()?,
            shop: r.u32()?,
            product: r.u8()?,
            units: r.u32()?,
            cents: r.i64()?,
        },
        7 => CityMsg::GoodsShipped {
            to_hex: r.u32()?,
            from_hex: r.u32()?,
            shop: r.u32()?,
            ordered: r.u32()?,
            shipped: r.u32()?,
            refund: r.i64()?,
        },
        8 => CityMsg::HomesNearby {
            to_hex: r.u32()?,
            hex: r.u32()?,
            free: r.u32()?,
        },
        9 => CityMsg::CityGone {
            to_hex: r.u32()?,
            gone: r.u32()?,
        },
        10 => {
            let to_hex = r.u32()?;
            let n = r.u32()? as usize;
            let mut homes = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                homes.push((r.u32()?, r.u32()?));
            }
            CityMsg::HomesIn { to_hex, homes }
        }
        t => return Err(format!("mensaje desconocido {t}")),
    })
}
