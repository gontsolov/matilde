//! The whole opening as held poses, like stop motion: where the paper is, and the light on both of
//! its sides and on the desk.
//!
//! The file is deflated, little endian, and the bytes of every column are kept together:
//! counts (points, corners, faces, poses, keys, desk columns, desk rows) as u32; the point of every
//! corner, then the corners of every face, as u16; poses as i16 in 1/8192 of the sheet's half height,
//! each as the difference from the one before; then per key its time, pose, turn and place as f32; the light at every corner as u8 (lamp and sky from
//! above, lamp and sky from below) and the desk's as u8, each as the difference from the key before.

use crate::bvh::Bvh;
use crate::light;
use crate::sheet::*;
use glam::{Quat, Vec3};
use rayon::prelude::*;
use std::io::Write;

const UNIT: f32 = 8192.0;
const DESK: (usize, usize) = (144, 96);
/// Poses for each second.
const RATE: f32 = 10.0;
/// The ball turns a little while it appears, and begins to open before it is done.
const OPEN: f32 = 0.2;
const FLAT: f32 = 1.6;
const RAYS: u32 = 144;

struct Key {
    time: f32,
    pose: usize,
    turn: Quat,
    place: Vec3,
}

/// Turning to a stop on the desk.
fn turning(time: f32, ball: &[Vec3]) -> (Quat, Vec3) {
    let left = (1.0 - time / OPEN).powi(2);
    let turn = Quat::from_rotation_z(-0.7 * left) * Quat::from_rotation_x(-0.5 * left);
    let low = ball.iter().map(|p| (turn * *p).z).fold(f32::MAX, f32::min);
    (turn, Vec3::new(0.0, 0.0, -low))
}

fn lit(x: &[Vec3], faces: &[[u32; 3]], near: &[Vec<u32>]) -> (Vec<[u8; 4]>, Vec<u8>) {
    let b = Bvh::new(x, faces);
    let ns = light::normals(x, faces);
    let raw: Vec<[f32; 4]> = (0..x.len())
        .into_par_iter()
        .map(|i| {
            let mut seed = i as u32 * 7919 + 13;
            let up = light::at(&b, x, faces, x[i], ns[i], RAYS, &mut seed);
            let down = light::at(&b, x, faces, x[i], -ns[i], RAYS, &mut seed);
            [up.0, up.1, down.0, down.1]
        })
        .collect();
    let light = raw
        .iter()
        .enumerate()
        .map(|(i, own)| {
            std::array::from_fn(|k| {
                let around = near[i].iter().map(|j| raw[*j as usize][k]).sum::<f32>() / near[i].len() as f32;
                let v = own[k] * 0.55 + around * 0.45;
                // Sky can pass 1 where paper lights paper.
                ((if k % 2 == 1 { v / 1.25 } else { v }).clamp(0.0, 1.0) * 255.0).round() as u8
            })
        })
        .collect();
    let (w, h) = DESK;
    let mut desk: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let mut seed = i as u32 * 6841 + 3;
            let at = Vec3::new(((i % w) as f32 / (w - 1) as f32 * 2.0 - 1.0) * HALF[0], 1.0 - (i / w) as f32 / (h - 1) as f32 * 2.0, -0.002);
            1.0 - light::desk(&b, at, &mut seed)
        })
        .collect();
    // The last grain of the tracing.
    for step in [1, w, 1, w] {
        desk = (0..w * h)
            .map(|i| {
                let side = |j: Option<usize>| j.filter(|j| *j < w * h && (step == w || j / w == i / w)).map_or(desk[i], |j| desk[j]);
                0.5 * desk[i] + 0.25 * (side(i.checked_sub(step)) + side(Some(i + step)))
            })
            .collect();
    }
    let desk = desk.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
    (light, desk)
}

fn split(out: &mut Vec<u8>, values: &[i16]) {
    let zigzag = |v: i16| ((v << 1) ^ (v >> 15)) as u16;
    out.extend(values.iter().map(|v| zigzag(*v) as u8));
    out.extend(values.iter().map(|v| (zigzag(*v) >> 8) as u8));
}

pub fn bake(s: &Sheet, frames: &[Vec<Vec3>]) -> Vec<u8> {
    // The ball turns around its middle, which rests at the origin.
    let middle = frames[0].iter().sum::<Vec3>() / frames[0].len() as f32;
    let ball: Vec<Vec3> = frames[0].iter().map(|p| *p - middle).collect();
    let mut poses: Vec<Vec<Vec3>> = vec![ball.clone()];
    let mut keys = Vec::new();
    let turns = (OPEN * RATE).round() as usize;
    let rest = turning(OPEN, &ball).1;
    for k in 0..=turns {
        let time = k as f32 / RATE;
        let (turn, place) = turning(time, &ball);
        keys.push(Key { time, pose: 0, turn, place });
    }
    let opening = ((FLAT - OPEN) * RATE).round() as usize;
    for k in 1..=opening {
        let t = k as f32 / opening as f32;
        // It springs open, then the last of it settles slowly.
        let at = (1.0 - (1.0 - t).powf(1.35)) * (frames.len() - 1) as f32;
        let i = (at as usize).min(frames.len() - 2);
        let settle = ((t - 0.66) / 0.34).clamp(0.0, 1.0);
        let settle = settle * settle * (3.0 - 2.0 * settle) * 0.80;
        let still = 1.0 - ((t - 0.0) / 0.35).clamp(0.0, 1.0);
        let shift = middle * still * still;
        let mut pose: Vec<Vec3> =
            (0..s.x.len())
                .map(|j| (frames[i][j].lerp(frames[i + 1][j], at - i as f32) - Vec3::new(shift.x, shift.y, 0.0)).lerp(s.flat[j], settle))
                .collect();
        // Opening lifts it in the simulation; on the desk it always lies on something.
        let low = pose.iter().map(|p| p.z).fold(f32::MAX, f32::min);
        pose.iter_mut().for_each(|p| p.z -= low);
        poses.push(pose);
        keys.push(Key { time: OPEN + k as f32 / RATE, pose: k, turn: Quat::IDENTITY, place: Vec3::ZERO });
    }
    assert!((rest.z - middle.z).abs() < 0.02, "the ball rests where it opens: {} {}", rest.z, middle.z);

    let mut near = vec![Vec::new(); s.drawn.len()];
    for f in &s.faces {
        for k in 0..3 {
            near[f[k] as usize].extend([f[(k + 1) % 3], f[(k + 2) % 3]]);
        }
    }
    let mut out = Vec::new();
    for n in [s.x.len(), s.drawn.len(), s.faces.len(), poses.len(), keys.len(), DESK.0, DESK.1] {
        out.extend((n as u32).to_le_bytes());
    }
    assert!(s.drawn.len() <= 65536);
    for column in [s.drawn.clone(), s.faces.iter().flatten().copied().collect()] {
        out.extend(column.iter().map(|i| *i as u8));
        out.extend(column.iter().map(|i| (*i >> 8) as u8));
    }
    let whole: Vec<Vec<i16>> = poses.iter().map(|pose| (0..3).flat_map(|a| pose.iter().map(move |p| (p[a] * UNIT).round() as i16)).collect()).collect();
    for (i, pose) in whole.iter().enumerate() {
        let left: Vec<i16> = (0..pose.len())
            .map(|j| {
                let before = if i == 0 { 0 } else { whole[i - 1][j] };
                pose[j].wrapping_sub(before)
            })
            .collect();
        split(&mut out, &left);
    }
    let mut before = (vec![[0u8; 4]; s.drawn.len()], vec![0u8; DESK.0 * DESK.1]);
    for (n, key) in keys.iter().enumerate() {
        eprint!("\rlight {}/{}", n + 1, keys.len());
        for v in [key.time, key.pose as f32, key.turn.x, key.turn.y, key.turn.z, key.turn.w, key.place.x, key.place.y, key.place.z] {
            out.extend(v.to_le_bytes());
        }
        let x: Vec<Vec3> = s.shown(&poses[key.pose]).iter().map(|p| key.turn * *p + key.place).collect();
        let now = lit(&x, &s.faces, &near);
        for k in 0..4 {
            out.extend(now.0.iter().zip(&before.0).map(|(a, b)| a[k].wrapping_sub(b[k])));
        }
        out.extend(now.1.iter().zip(&before.1).map(|(a, b)| a.wrapping_sub(*b)));
        before = now;
    }
    eprintln!("\n{} bytes, {} keys", out.len(), keys.len());
    let mut file = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    file.write_all(&out).unwrap();
    file.finish().unwrap()
}
