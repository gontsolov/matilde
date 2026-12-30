//! Light on the sheet, traced: a soft lamp from the top left, light from all around, and light
//! that paper throws onto paper.

use crate::bvh::Bvh;
use crate::sheet::*;
use glam::Vec3;
use rayon::prelude::*;
use std::path::Path;

pub const LAMP: Vec3 = Vec3::new(-0.50, 0.58, 0.64);
const SPREAD: f32 = 0.10;

pub fn normals(x: &[Vec3], faces: &[[u32; 3]]) -> Vec<Vec3> {
    let mut n = vec![Vec3::ZERO; x.len()];
    for f in faces {
        let [a, b, c] = f.map(|i| i as usize);
        let m = (x[b] - x[a]).cross(x[c] - x[a]);
        for i in [a, b, c] {
            n[i] += m;
        }
    }
    n.iter().map(|n| n.normalize_or(Vec3::Z)).collect()
}

fn dice(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(747796405).wrapping_add(2891336453);
    let w = ((*seed >> ((*seed >> 28) + 4)) ^ *seed).wrapping_mul(277803737);
    ((w >> 22) ^ w) as f32 / u32::MAX as f32
}

fn around(n: Vec3, seed: &mut u32) -> Vec3 {
    let z = 1.0 - 2.0 * dice(seed);
    let a = std::f32::consts::TAU * dice(seed);
    let r = (1.0 - z * z).max(0.0).sqrt();
    (n * 1.001 + Vec3::new(r * a.cos(), r * a.sin(), z)).normalize()
}

fn lamp(seed: &mut u32) -> Vec3 {
    let z = 1.0 - 2.0 * dice(seed);
    let a = std::f32::consts::TAU * dice(seed);
    let r = (1.0 - z * z).max(0.0).sqrt();
    (LAMP.normalize() + SPREAD * Vec3::new(r * a.cos(), r * a.sin(), z)).normalize()
}

/// How much of the lamp reaches a point, and the light from everywhere else.
pub fn at(b: &Bvh, x: &[Vec3], faces: &[[u32; 3]], p: Vec3, n: Vec3, rays: u32, seed: &mut u32) -> (f32, f32) {
    let from = p + n * 0.004;
    let mut seen = 0.0;
    for _ in 0..rays / 2 {
        seen += b.hit(from, lamp(seed), 9.0, true).is_none() as u32 as f32;
    }
    let mut sky = 0.0;
    for _ in 0..rays {
        let d = around(n, seed);
        match b.hit(from, d, 9.0, false) {
            None => sky += if d.z > 0.0 { 1.0 } else { 0.45 },
            Some(h) => {
                let f = faces[h.face as usize].map(|i| x[i as usize]);
                let mut m = (f[1] - f[0]).cross(f[2] - f[0]).normalize_or(Vec3::Z);
                if m.dot(d) > 0.0 {
                    m = -m;
                }
                let q = from + d * h.t + m * 0.004;
                let l = lamp(seed);
                let direct = m.dot(l).max(0.0) * b.hit(q, l, 9.0, true).is_none() as u32 as f32;
                let up = around(m, seed);
                let open = b.hit(q, up, 9.0, true).is_none() as u32 as f32 * if up.z > 0.0 { 1.0 } else { 0.45 };
                // Paper is white, so most of what falls on it comes back.
                sky += 0.72 * (direct * 1.25 + open * 0.42);
            }
        }
    }
    (seen / (rays / 2) as f32, sky / rays as f32)
}

/// How bright the desk is under the paper; 1 with nothing on it.
pub fn desk(b: &Bvh, p: Vec3, seed: &mut u32) -> f32 {
    let clear = |d: Vec3| b.hit(p, d, 9.0, true).is_none() as u32 as f32;
    let lamp = (0..256).map(|_| clear(lamp(seed))).sum::<f32>() / 256.0;
    let sky = (0..256).map(|_| clear(around(Vec3::Z, seed))).sum::<f32>() / 256.0;
    0.62 * lamp + 0.38 * sky
}

pub fn picture(s: &Sheet, to: &Path) {
    // As close as the paper allows.
    let near = s.x.iter().map(|p| (p.x.abs() / HALF[0]).max(p.y.abs())).fold(0.0, f32::max).min(1.0) * 1.1;
    let (w, h) = (620usize, 410usize);
    let x = s.shown(&s.x);
    let b = Bvh::new(&x, &s.faces);
    let ns = normals(&x, &s.faces);
    let at_x = x;
    let px: Vec<u8> = (0..h * w)
        .into_par_iter()
        .flat_map_iter(|i| {
            let mut seed = i as u32 * 9781 + 7;
            let mut c = 0.0;
            for _ in 0..4 {
                let x = ((i % w) as f32 + dice(&mut seed)) / w as f32 * 2.0 - 1.0;
                let y = 1.0 - ((i / w) as f32 + dice(&mut seed)) / h as f32 * 2.0;
                let eye = Vec3::new(0.0, 0.0, 6.0);
                let to = Vec3::new(x * HALF[0], y, 0.0) * near;
                let d = (to - eye).normalize();
                c += match b.hit(eye, d, 20.0, false) {
                    Some(hit) => {
                        let f = s.faces[hit.face as usize].map(|i| ns[i as usize]);
                        let mut n = (f[0] * (1.0 - hit.u - hit.v) + f[1] * hit.u + f[2] * hit.v).normalize();
                        if n.dot(d) > 0.0 {
                            n = -n;
                        }
                        let (seen, sky) = at(&b, &at_x, &s.faces, eye + d * hit.t, n, 8, &mut seed);
                        0.62 * (seen * n.dot(LAMP.normalize()).max(0.0) / LAMP.normalize().z * 0.62 + sky * 0.62 / 1.0) / 0.78
                    }
                    None => 0.16,
                };
            }
            let v = ((c / 4.0).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
            [v, (v as f32 * 0.985) as u8, (v as f32 * 0.95) as u8]
        })
        .collect();
    let mut out = format!("P6 {w} {h} 255\n").into_bytes();
    out.extend(px);
    std::fs::write(to.with_extension("ppm"), out).unwrap();
}

