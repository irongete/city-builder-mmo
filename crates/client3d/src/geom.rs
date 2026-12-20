//! Geometría: curvas de las calles y mallas de calzada.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, Mesh, PrimitiveTopology};
use protocol::terrain::{Profile, Terrain, WATER_LEVEL};
use protocol::Edge;

pub type V2 = bevy::math::Vec2;

pub fn bezier(a: V2, c: V2, b: V2, t: f32) -> V2 {
    a.lerp(c, t).lerp(c.lerp(b, t), t)
}

pub fn curve_len(a: V2, c: V2, b: V2) -> f32 {
    let mut len = 0.0;
    let mut prev = a;
    for i in 1..=16 {
        let p = bezier(a, c, b, i as f32 / 16.0);
        len += prev.distance(p);
        prev = p;
    }
    len
}

/// Punto de la curva más cercano a `p`: (distancia, punto).
pub fn closest_on_curve(a: V2, c: V2, b: V2, p: V2) -> (f32, V2) {
    let mut best = (f32::MAX, a);
    let n = 48;
    let mut prev = a;
    for i in 1..=n {
        let q = bezier(a, c, b, i as f32 / n as f32);
        let d = q - prev;
        let l2 = d.length_squared();
        let t = if l2 > 0.0 {
            ((p - prev).dot(d) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let x = prev + d * t;
        let dist = x.distance(p);
        if dist < best.0 {
            best = (dist, x);
        }
        prev = q;
    }
    best
}

/// Una tira de `width` metros a lo largo de cada tramo, a altura `y`. La textura se
/// repite cada `v_len` metros a lo largo (u = 0 a un lado y 1 al otro).
pub fn road_mesh(
    nodes: &[V2],
    edges: &[&Edge],
    profiles: &[&Profile],
    width: f32,
    y: f32,
    v_len: f32,
) -> Mesh {
    let mut pos: Vec<[f32; 3]> = Vec::new();
    let mut nrm: Vec<[f32; 3]> = Vec::new();
    let mut uv: Vec<[f32; 2]> = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    for (e, prof) in edges.iter().zip(profiles) {
        let (a, c, b) = (
            nodes[e.a as usize],
            V2::new(e.ctrl[0], e.ctrl[1]),
            nodes[e.b as usize],
        );
        let len = curve_len(a, c, b);
        let k = ((len / 4.0).ceil() as usize).clamp(1, 400);
        let base = pos.len() as u32;
        for i in 0..=k {
            let t = i as f32 / k as f32;
            let p = bezier(a, c, b, t);
            let d = (bezier(a, c, b, (t + 0.01).min(1.0)) - bezier(a, c, b, (t - 0.01).max(0.0)))
                .normalize_or(V2::X);
            let n = V2::new(-d.y, d.x) * (width / 2.0);
            for s in [1.0, -1.0] {
                let q = p + n * s;
                pos.push([q.x, prof.at(t) + y, q.y]);
                nrm.push([0.0, 1.0, 0.0]);
                uv.push([if s > 0.0 { 0.0 } else { 1.0 }, t * len / v_len.max(0.1)]);
            }
        }
        for i in 0..k as u32 {
            let (l0, r0, l1, r1) = (
                base + 2 * i,
                base + 2 * i + 1,
                base + 2 * i + 2,
                base + 2 * i + 3,
            );
            // Cara superior hacia +Y para recibir la misma luz que los cruces.
            idx.extend_from_slice(&[l0, l1, r0, r0, l1, r1]);
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, nrm)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uv)
    .with_inserted_indices(Indices::U32(idx))
}

/// Copia una pieza de calle modelada (x = de lado a lado, y = arriba, z = a lo largo, de 0
/// a `seg_len`) tantas veces como quepa en cada tramo y la dobla siguiendo la curva. Cada
/// copia se estira un poco para que el tramo quede justo. Devuelve `None` si a la malla le
/// faltan posiciones o índices.
pub fn deform_along(
    nodes: &[V2],
    edges: &[&Edge],
    profiles: &[&Profile],
    src: &Mesh,
    seg_len: f32,
) -> Option<Mesh> {
    let sp = src.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3()?;
    let sn = src
        .attribute(Mesh::ATTRIBUTE_NORMAL)
        .and_then(|a| a.as_float3());
    let suv = src.attribute(Mesh::ATTRIBUTE_UV_0).and_then(|a| match a {
        bevy::mesh::VertexAttributeValues::Float32x2(v) => Some(v.as_slice()),
        _ => None,
    });
    let sidx: Vec<u32> = match src.indices()? {
        Indices::U16(v) => v.iter().map(|&i| i as u32).collect(),
        Indices::U32(v) => v.clone(),
    };
    let seg_len = seg_len.max(0.5);
    let (mut pos, mut nrm, mut uv, mut idx) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (e, prof) in edges.iter().zip(profiles) {
        let (a, c, b) = (
            nodes[e.a as usize],
            V2::new(e.ctrl[0], e.ctrl[1]),
            nodes[e.b as usize],
        );
        // Tabla de longitud acumulada para pasar de metros a parámetro t.
        const N: usize = 64;
        let mut acc = [0f32; N + 1];
        let mut prev = a;
        for i in 1..=N {
            let p = bezier(a, c, b, i as f32 / N as f32);
            acc[i] = acc[i - 1] + prev.distance(p);
            prev = p;
        }
        let len = acc[N];
        if len < 0.1 {
            continue;
        }
        let t_at = |d: f32| -> f32 {
            let d = d.clamp(0.0, len);
            let k = acc.partition_point(|&x| x < d).clamp(1, N);
            let (d0, d1) = (acc[k - 1], acc[k]);
            ((k - 1) as f32 + (d - d0) / (d1 - d0).max(1e-6)) / N as f32
        };
        let copies = ((len / seg_len).round() as usize).max(1);
        let stretch = len / (copies as f32 * seg_len);
        for i in 0..copies {
            let base = pos.len() as u32;
            for (v, p) in sp.iter().enumerate() {
                let d = (i as f32 * seg_len + p[2]) * stretch;
                let t = t_at(d);
                let q = bezier(a, c, b, t);
                let dir = (bezier(a, c, b, (t + 0.01).min(1.0))
                    - bezier(a, c, b, (t - 0.01).max(0.0)))
                .normalize_or(V2::X);
                // Lado derecho de la marcha.
                let side = V2::new(-dir.y, dir.x);
                let w = q + side * p[0];
                pos.push([w.x, prof.at(t) + p[1], w.y]);
                let n = sn.map(|n| n[v]).unwrap_or([0.0, 1.0, 0.0]);
                let nw = side * n[0] + dir * n[2];
                nrm.push([nw.x, n[1], nw.y]);
                uv.push(suv.map(|u| u[v]).unwrap_or([0.0, 0.0]));
            }
            idx.extend(sidx.iter().map(|&k| base + k));
        }
    }
    Some(
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, nrm)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uv)
        .with_inserted_indices(Indices::U32(idx)),
    )
}

/// Malla del terreno: rejilla de `n`×`n` celdas sobre el cuadrado [x0, x0 + side], con
/// colores por altura (arena junto al agua, hierba, monte).
/// `hole`: cuadrado [0, hole] que se deja sin tapar (lo cubre otra malla más fina).
pub fn terrain_mesh(
    t: &Terrain,
    x0: f32,
    side: f32,
    n: usize,
    colors: [[f32; 4]; 3],
    hole: Option<f32>,
) -> Mesh {
    let cell = side / n as f32;
    let h = |i: usize, j: usize| t.height(x0 + i as f32 * cell, x0 + j as f32 * cell);
    let mut pos = Vec::with_capacity((n + 1) * (n + 1));
    let mut nrm = Vec::with_capacity((n + 1) * (n + 1));
    let mut col = Vec::with_capacity((n + 1) * (n + 1));
    for j in 0..=n {
        for i in 0..=n {
            let y = h(i, j);
            pos.push([x0 + i as f32 * cell, y, x0 + j as f32 * cell]);
            let dx = h((i + 1).min(n), j) - h(i.saturating_sub(1), j);
            let dz = h(i, (j + 1).min(n)) - h(i, j.saturating_sub(1));
            let nv = bevy::math::Vec3::new(-dx, 2.0 * cell, -dz).normalize();
            nrm.push([nv.x, nv.y, nv.z]);
            let [sand, grass, high] = colors;
            let mixc = |a: [f32; 4], b: [f32; 4], k: f32| {
                [
                    a[0] + (b[0] - a[0]) * k,
                    a[1] + (b[1] - a[1]) * k,
                    a[2] + (b[2] - a[2]) * k,
                    1.0,
                ]
            };
            let c = if !t.relief {
                grass
            } else if y < WATER_LEVEL + 1.5 {
                sand
            } else if y < WATER_LEVEL + 3.0 {
                mixc(sand, grass, (y - WATER_LEVEL - 1.5) / 1.5)
            } else {
                mixc(grass, high, ((y - 12.0) / 18.0).clamp(0.0, 1.0))
            };
            // Variación suave en coordenadas mundiales, también en mapas planos.
            let x = x0 + i as f32 * cell;
            let z = x0 + j as f32 * cell;
            let light = 0.88
                + 0.13 * (x * 0.057 + z * 0.019).sin()
                + 0.09 * (z * 0.11 - x * 0.043).cos()
                + 0.08 * (x * 0.24 + z * 0.16).sin();
            col.push([c[0] * light, c[1] * light, c[2] * light, 1.0]);
        }
    }
    let mut idx = Vec::with_capacity(n * n * 6);
    for j in 0..n as u32 {
        for i in 0..n as u32 {
            let a = j * (n as u32 + 1) + i;
            let b = a + 1;
            let c = a + n as u32 + 1;
            let d = c + 1;
            if let Some(hs) = hole {
                let (cx0, cz0) = (x0 + i as f32 * cell, x0 + j as f32 * cell);
                if cx0 >= 0.0 && cz0 >= 0.0 && cx0 + cell <= hs && cz0 + cell <= hs {
                    continue;
                }
            }
            idx.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, nrm)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, col)
    .with_inserted_indices(Indices::U32(idx))
}
