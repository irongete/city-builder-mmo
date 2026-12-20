//! Geometría: curvas de las calles y mallas de calzada.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, Mesh, PrimitiveTopology};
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

/// Una tira de `width` metros a lo largo de cada tramo, a altura `y`.
pub fn road_mesh(nodes: &[V2], edges: &[&Edge], width: f32, y: f32) -> Mesh {
    let mut pos: Vec<[f32; 3]> = Vec::new();
    let mut nrm: Vec<[f32; 3]> = Vec::new();
    let mut uv: Vec<[f32; 2]> = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    for e in edges {
        let (a, c, b) = (
            nodes[e.a as usize],
            V2::new(e.ctrl[0], e.ctrl[1]),
            nodes[e.b as usize],
        );
        let len = curve_len(a, c, b);
        let k = ((len / 4.0).ceil() as usize).clamp(1, 200);
        let base = pos.len() as u32;
        for i in 0..=k {
            let t = i as f32 / k as f32;
            let p = bezier(a, c, b, t);
            let d = (bezier(a, c, b, (t + 0.01).min(1.0)) - bezier(a, c, b, (t - 0.01).max(0.0)))
                .normalize_or(V2::X);
            let n = V2::new(-d.y, d.x) * (width / 2.0);
            for s in [1.0, -1.0] {
                let q = p + n * s;
                pos.push([q.x, y, q.y]);
                nrm.push([0.0, 1.0, 0.0]);
                uv.push([if s > 0.0 { 0.0 } else { 1.0 }, t * len / width]);
            }
        }
        for i in 0..k as u32 {
            let (l0, r0, l1, r1) = (
                base + 2 * i,
                base + 2 * i + 1,
                base + 2 * i + 2,
                base + 2 * i + 3,
            );
            // El material de las calles se dibuja por las dos caras.
            idx.extend_from_slice(&[l0, r0, l1, r0, r1, l1]);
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
