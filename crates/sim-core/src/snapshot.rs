//! Snapshot de una ciudad: todas las columnas en binario, comprimido con zstd.
//!
//! Es lo que viajaría de un worker a otro al mover la ciudad. La cola de eventos no se
//! guarda: se reconstruye desde `c_next_time` / `c_next_action`.

use crate::city::City;
use crate::rng::mix64;
use crate::roads::Roads;
use bytemuck::Pod;
use std::time::{Duration, Instant};

const MAGIC: &[u8; 8] = b"CBMMOv10";

fn put<T: Pod>(out: &mut Vec<u8>, col: &[T]) {
    out.extend_from_slice(&(col.len() as u64).to_le_bytes());
    out.extend_from_slice(bytemuck::cast_slice(col));
}

fn take<T: Pod>(buf: &[u8], pos: &mut usize) -> Vec<T> {
    let n = u64::from_le_bytes(buf[*pos..*pos + 8].try_into().unwrap()) as usize;
    *pos += 8;
    let bytes = n * std::mem::size_of::<T>();
    let v = bytemuck::pod_collect_to_vec(&buf[*pos..*pos + bytes]);
    *pos += bytes;
    v
}

pub struct SnapshotReport {
    pub raw_bytes: usize,
    pub compressed_bytes: usize,
    pub serialize: Duration,
    pub compress: Duration,
}

pub fn save(city: &City, now: u32) -> (Vec<u8>, SnapshotReport) {
    let t0 = Instant::now();
    let mut raw = Vec::with_capacity(city.num_citizens() * City::CITIZEN_BYTES * 2);
    raw.extend_from_slice(MAGIC);
    put(
        &mut raw,
        &[
            city.seed,
            city.roads.w as u64,
            city.roads.h as u64,
            now as u64,
            city.hex as u64,
            city.gateway as u64,
            city.growth as u64,
            city.next_household as u64,
            city.size.to_bits() as u64,
            city.jobs_nearby as u64,
            city.landscape.hills.to_bits() as u64,
            city.landscape.sea.to_bits() as u64,
            city.landscape.river as u64,
        ],
    );
    put(&mut raw, &[city.treasury, city.external_net]);
    let mut bv = city.budget.to_vec();
    bv.push(city.services_owed);
    put(&mut raw, &bv);
    let pending: Vec<u32> = city
        .pending_builds
        .iter()
        .flat_map(|&(t, b)| [t, b])
        .collect();
    put(&mut raw, &pending);
    put(&mut raw, &city.closing);
    let fires: Vec<u32> = city
        .fires
        .iter()
        .flat_map(|&(b, t, ok)| [b, t, ok as u32])
        .collect();
    put(&mut raw, &fires);
    let r = &city.roads;
    put(&mut raw, &r.node_pos);
    put(&mut raw, &r.edge_a);
    put(&mut raw, &r.edge_b);
    put(&mut raw, &r.edge_ctrl);
    put(&mut raw, &r.edge_kind);
    put(&mut raw, r.weights());
    put(&mut raw, r.loads());
    put(&mut raw, r.order());
    put(&mut raw, &city.b_kind);
    put(&mut raw, &city.b_node);
    put(&mut raw, &city.b_pos);
    put(&mut raw, &city.b_rot);
    put(&mut raw, &city.b_edge);
    put(&mut raw, &city.b_front);
    put(&mut raw, &city.b_t);
    put(&mut raw, &city.b_capacity);
    put(&mut raw, &city.b_used);
    put(&mut raw, &city.b_leisure_cap);
    put(&mut raw, &city.b_visitors);
    put(&mut raw, &city.b_price);
    put(&mut raw, &city.b_wage);
    put(&mut raw, &city.b_cash);
    put(&mut raw, &city.b_cash_prev);
    put(&mut raw, &city.c_home);
    put(&mut raw, &city.c_household);
    put(&mut raw, &city.c_job);
    put(&mut raw, &city.c_age);
    put(&mut raw, &city.c_money);
    put(&mut raw, &city.c_hunger);
    put(&mut raw, &city.c_energy);
    put(&mut raw, &city.c_fun);
    put(&mut raw, &city.c_state);
    put(&mut raw, &city.c_loc);
    put(&mut raw, &city.c_next_action);
    put(&mut raw, &city.c_next_time);
    put(&mut raw, &city.c_last_update);
    put(&mut raw, &city.c_wake_min);
    put(&mut raw, &city.c_traits);
    put(&mut raw, &city.c_gid);
    put(&mut raw, &city.c_home_hex);
    put(&mut raw, &city.c_job_hex);
    put(&mut raw, &city.c_flags);
    put(&mut raw, &city.c_purpose);
    put(&mut raw, &city.c_dest_hex);
    put(&mut raw, &city.c_seq);
    put(&mut raw, &city.free_slots);
    let mut seen: Vec<u64> = Vec::with_capacity(city.seen.len() * 2);
    let mut sorted: Vec<_> = city.seen.iter().copied().collect();
    sorted.sort_unstable();
    for (g, q) in sorted {
        seen.push(g);
        seen.push(q as u64);
    }
    put(&mut raw, &seen);
    // Comercio (añadido después: los snapshots antiguos acaban antes).
    let g = &city.goods;
    put(&mut raw, &g.product);
    put(&mut raw, &g.stock);
    put(&mut raw, &g.incoming);
    let dl: Vec<u32> = g
        .deliveries
        .iter()
        .flat_map(|d| [d.arrive, d.shop, d.units])
        .collect();
    put(&mut raw, &dl);
    put(&mut raw, &g.imported);
    let src: Vec<u32> = g.sources.iter().flat_map(|&(h, u)| [h, u]).collect();
    put(&mut raw, &src);
    let mut ab: Vec<u64> = vec![
        city.abandoned_at as u64,
        city.homes_nearby.0 as u64,
        city.homes_nearby.1 as u64,
    ];
    ab.extend(city.arrivals.iter().flatten().map(|&x| x as u64));
    put(&mut raw, &ab);
    let hi: Vec<u32> = city.homes_in.iter().flat_map(|&(h, n)| [h, n]).collect();
    put(&mut raw, &hi);
    let serialize = t0.elapsed();
    let t1 = Instant::now();
    let compressed = zstd::encode_all(&raw[..], 3).expect("zstd");
    let compress = t1.elapsed();
    let report = SnapshotReport {
        raw_bytes: raw.len(),
        compressed_bytes: compressed.len(),
        serialize,
        compress,
    };
    (compressed, report)
}

pub struct LoadReport {
    pub decompress: Duration,
    pub deserialize: Duration,
    pub roads_prepare: Duration,
}

pub fn load(data: &[u8]) -> (City, u32, LoadReport) {
    let t0 = Instant::now();
    let raw = zstd::decode_all(data).expect("zstd");
    let decompress = t0.elapsed();
    let t1 = Instant::now();
    assert_eq!(&raw[..8], MAGIC, "formato de snapshot desconocido");
    let mut p = 8;
    let hdr: Vec<u64> = take(&raw, &mut p);
    let (seed, w, h, now) = (hdr[0], hdr[1] as u32, hdr[2] as u32, hdr[3] as u32);
    let (hex, gateway) = (hdr[4] as u32, hdr[5] as u32);
    let (growth, next_household) = (hdr[6] != 0, hdr[7] as u32);
    // Los snapshots de antes del paisaje no lo llevan: terreno de siempre.
    let landscape = if hdr.len() >= 13 {
        protocol::terrain::Landscape {
            hills: f32::from_bits(hdr[10] as u32),
            sea: f32::from_bits(hdr[11] as u32),
            river: hdr[12] != 0,
        }
    } else {
        protocol::terrain::Landscape::default()
    };
    let treasury: Vec<i64> = take(&raw, &mut p);
    let budget_v: Vec<i64> = take(&raw, &mut p);
    let pending: Vec<u32> = take(&raw, &mut p);
    let pending_builds = pending.chunks(2).map(|c| (c[0], c[1])).collect();
    let closing = take(&raw, &mut p);
    let fires_v: Vec<u32> = take(&raw, &mut p);
    let fires = fires_v.chunks(3).map(|c| (c[0], c[1], c[2] != 0)).collect();
    let jobs_nearby = hdr[9] as u32;
    let size = f32::from_bits(hdr[8] as u32);
    let node_pos = take(&raw, &mut p);
    let edge_a = take(&raw, &mut p);
    let edge_b = take(&raw, &mut p);
    let edge_ctrl = take(&raw, &mut p);
    let edge_kind = take(&raw, &mut p);
    let weights: Vec<u32> = take(&raw, &mut p);
    let loads: Vec<u32> = take(&raw, &mut p);
    let order: Vec<u32> = take(&raw, &mut p);
    let b_kind = take(&raw, &mut p);
    let b_node = take(&raw, &mut p);
    let b_pos = take(&raw, &mut p);
    let b_rot = take(&raw, &mut p);
    let b_edge = take(&raw, &mut p);
    let b_front = take(&raw, &mut p);
    let b_t = take(&raw, &mut p);
    let b_capacity = take(&raw, &mut p);
    let b_used = take(&raw, &mut p);
    let b_leisure_cap = take(&raw, &mut p);
    let b_visitors = take(&raw, &mut p);
    let b_price = take(&raw, &mut p);
    let b_wage = take(&raw, &mut p);
    let b_cash = take(&raw, &mut p);
    let b_cash_prev = take(&raw, &mut p);
    let c_home = take(&raw, &mut p);
    let c_household = take(&raw, &mut p);
    let c_job = take(&raw, &mut p);
    let c_age = take(&raw, &mut p);
    let c_money = take(&raw, &mut p);
    let c_hunger = take(&raw, &mut p);
    let c_energy = take(&raw, &mut p);
    let c_fun = take(&raw, &mut p);
    let c_state = take(&raw, &mut p);
    let c_loc = take(&raw, &mut p);
    let c_next_action = take(&raw, &mut p);
    let c_next_time = take(&raw, &mut p);
    let c_last_update = take(&raw, &mut p);
    let c_wake_min = take(&raw, &mut p);
    let c_traits = take(&raw, &mut p);
    let c_gid = take(&raw, &mut p);
    let c_home_hex = take(&raw, &mut p);
    let c_job_hex = take(&raw, &mut p);
    let c_flags = take(&raw, &mut p);
    let c_purpose = take(&raw, &mut p);
    let c_dest_hex = take(&raw, &mut p);
    let c_seq = take(&raw, &mut p);
    let free_slots = take(&raw, &mut p);
    let seen_flat: Vec<u64> = take(&raw, &mut p);
    let seen = seen_flat.chunks(2).map(|c| (c[0], c[1] as u32)).collect();
    let goods = if p < raw.len() {
        let product = take(&raw, &mut p);
        let stock = take(&raw, &mut p);
        let incoming = take(&raw, &mut p);
        let dl: Vec<u32> = take(&raw, &mut p);
        let imp: Vec<u32> = take(&raw, &mut p);
        let src: Vec<u32> = take(&raw, &mut p);
        crate::goods::Goods {
            product,
            stock,
            incoming,
            deliveries: dl
                .chunks(3)
                .map(|c| crate::goods::Delivery {
                    arrive: c[0],
                    shop: c[1],
                    units: c[2],
                })
                .collect(),
            imported: [imp[0], imp[1]],
            sources: [(src[0], src[1]), (src[2], src[3]), (src[4], src[5])],
            factories: Vec::new(),
        }
    } else {
        // Snapshot de antes del comercio: cada tienda con un producto y algo de género.
        let mut g = crate::goods::Goods::default();
        g.fit(b_kind.len());
        for (b, &k) in b_kind.iter().enumerate() {
            if k == crate::city::BuildingKind::Shop as u8 {
                g.product[b] = (b % crate::goods::PRODUCTS.len()) as u8;
                g.stock[b] = crate::goods::SHOP_STOCK_CAP / 2;
            }
        }
        g
    };
    // Abandono (añadido después).
    let ab: Vec<u64> = if p < raw.len() {
        take(&raw, &mut p)
    } else {
        vec![crate::city::NONE as u64, crate::city::NONE as u64, 0]
    };
    let hi: Vec<u32> = if p < raw.len() {
        take(&raw, &mut p)
    } else {
        Vec::new()
    };
    assert_eq!(p, raw.len(), "bytes sobrantes en el snapshot");
    let deserialize = t1.elapsed();
    let t2 = Instant::now();
    let roads = Roads::from_parts(
        w,
        h,
        node_pos,
        edge_a,
        edge_b,
        edge_ctrl,
        edge_kind,
        Some(weights),
        Some(loads),
        Some(order),
    );
    let roads_prepare = t2.elapsed();
    let mut city = City {
        seed,
        hex,
        gateway,
        size,
        roads,
        b_kind,
        b_node,
        b_pos,
        b_rot,
        b_edge,
        b_front,
        b_t,
        b_capacity,
        b_used,
        b_leisure_cap,
        b_visitors,
        b_price,
        b_wage,
        b_cash,
        b_cash_prev,
        treasury: treasury[0],
        c_home,
        c_household,
        c_job,
        c_age,
        c_money,
        c_hunger,
        c_energy,
        c_fun,
        c_state,
        c_loc,
        c_next_action,
        c_next_time,
        c_last_update,
        c_wake_min,
        c_traits,
        c_gid,
        c_home_hex,
        c_job_hex,
        c_flags,
        c_purpose,
        c_dest_hex,
        c_seq,
        free_slots,
        seen,
        growth,
        landscape,
        pending_builds,
        external_net: treasury[1],
        next_household,
        closing,
        fires,
        jobs_nearby,
        abandoned_at: ab[0] as u32,
        homes_nearby: (ab[1] as u32, ab[2] as u32),
        homes_in: hi.chunks(2).map(|c| (c[0], c[1])).collect(),
        arrivals: ab[3..]
            .chunks(5)
            .map(|c| {
                [
                    c[0] as u32,
                    c[1] as u32,
                    c[2] as u32,
                    c[3] as u32,
                    c[4] as u32,
                ]
            })
            .collect(),
        budget: crate::city::Budget::from_vec(&budget_v),
        services_owed: budget_v[budget_v.len() - 1],
        shops: Vec::new(),
        parks: Vec::new(),
        fire_stations: Vec::new(),
        clinics: Vec::new(),
        police_stations: Vec::new(),
        goods,
    };
    city.derive_caches();
    (
        city,
        now,
        LoadReport {
            decompress,
            deserialize,
            roads_prepare,
        },
    )
}

/// Huella del estado completo, para comprobar que dos ciudades son idénticas.
pub fn fingerprint(city: &City) -> u64 {
    fn fold<T: Pod>(h: u64, col: &[T]) -> u64 {
        let bytes: &[u8] = bytemuck::cast_slice(col);
        let mut h = mix64(h ^ bytes.len() as u64);
        for chunk in bytes.chunks(8) {
            let mut b = [0u8; 8];
            b[..chunk.len()].copy_from_slice(chunk);
            h = mix64(h ^ u64::from_le_bytes(b));
        }
        h
    }
    let mut h = fold(city.seed, &[city.treasury, city.external_net]);
    h = fold(h, &city.budget.to_vec());
    h = fold(h, &[city.services_owed]);
    h = fold(h, &city.b_kind);
    h = fold(h, &city.roads.node_pos);
    h = fold(h, &city.b_pos);
    h = fold(h, &city.b_capacity);
    h = fold(h, city.roads.weights());
    h = fold(h, &city.b_cash);
    h = fold(h, &city.b_wage);
    h = fold(h, &city.b_visitors);
    h = fold(h, &city.b_used);
    h = fold(h, &city.goods.stock);
    h = fold(h, &city.goods.incoming);
    h = fold(h, &city.c_job);
    h = fold(h, &city.c_money);
    h = fold(h, &city.c_hunger);
    h = fold(h, &city.c_energy);
    h = fold(h, &city.c_fun);
    h = fold(h, &city.c_state);
    h = fold(h, &city.c_loc);
    h = fold(h, &city.c_next_action);
    h = fold(h, &city.c_next_time);
    h = fold(h, &city.c_last_update);
    h = fold(h, &city.c_gid);
    h = fold(h, &city.c_flags);
    h = fold(h, &city.c_seq);
    h = fold(h, &[city.abandoned_at]);
    h
}
