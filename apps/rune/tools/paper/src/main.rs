//! Crumples a sheet of paper in a simulation, lets it open again on a desk, and saves the opening
//! with its light, for Matilde's first launch. See README.md.

mod bake;
mod bvh;
mod light;
mod sheet;

use glam::Vec3;
use sheet::*;
use std::path::Path;

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Patches spread evenly around the ball, turned for every new hold; more or less flat.
fn hold(turn: u32, flat: f32) -> Vec<(Vec3, f32)> {
    let spin = glam::Quat::from_euler(glam::EulerRot::XYZ, turn as f32 * 1.9, turn as f32 * 2.7 + 0.4, turn as f32 * 1.1);
    let count = 13;
    (0..count)
        .map(|i| {
            let z = 1.0 - 2.0 * (i as f32 + 0.5) / count as f32;
            let a = i as f32 * 2.39996;
            let from = spin * Vec3::new((1.0 - z * z).sqrt() * a.cos(), (1.0 - z * z).sqrt() * a.sin(), z);
            let far = 0.84 + 0.12 * (i as f32 * 5.7 + turn as f32 * 3.3).sin();
            (from, 1.0 + (far - 1.0) * flat)
        })
        .collect()
}

fn main() {
    let arg = |name: &str| {
        let args: Vec<String> = std::env::args().collect();
        args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
    };
    let look = arg("--look");
    let mut s = Sheet::new(11);
    eprintln!("{} points, {} drawn, {} faces", s.x.len(), s.drawn.len(), s.faces.len());

    // Two hands close around the sheet, pressing now from one side, now another, and then squeeze.
    let steps = 330;
    for f in 0..steps {
        let t = f as f32 / 300.0;
        let r = 1.95 + (BALL - 1.95) * smooth(0.0, 0.9, t).powf(0.8);
        let axis = Vec3::new((t * 17.0).sin(), (t * 23.0 + 1.0).cos(), (t * 13.0 + 2.0).sin()).normalize();
        let press = 1.0 - 0.16 * smooth(0.3, 0.7, t) * (1.0 - smooth(0.85, 1.0, t));
        let palms = if t > 0.86 { hold(((t - 0.86) / 0.08) as u32, smooth(0.86, 0.95, t)) } else { Vec::new() };
        for _ in 0..12 {
            s.step(&Hold::Ball { r, axis, press, palms: palms.clone() });
        }
        if let (Some(dir), 0) = (&look, f % 60) {
            light::picture(&s, Path::new(dir).join(format!("a{f:03}.png")).as_path());
        }
    }
    let wide = s.x.iter().map(|p| p.length()).fold(0.0, f32::max);
    eprintln!("ball {wide:.3}, stretch {:?}", s.stretch());
    s.still();
    for _ in 0..360 {
        s.step(&Hold::Free);
    }
    if let Some(dir) = &look {
        light::picture(&s, Path::new(dir).join("a999.png").as_path());
    }
    let floor = s.x.iter().map(|p| p.z).fold(f32::MAX, f32::min);
    for p in s.x.iter_mut() {
        p.z -= floor;
    }
    s.still();

    let mut frames: Vec<Vec<Vec3>> = vec![s.x.clone()];
    let open = OPEN_FRAMES;
    for f in 1..=open {
        let t = f as f32 / open as f32;
        let hold = Hold::Open {
            pull: 6.0 + 260.0 * smooth(-0.15, 0.7, t).powi(2),
            inner: smooth(0.35, 0.9, t),
            ease: 0.045 * smooth(0.45, 1.0, t),
        };
        for _ in 0..16 {
            s.step(&hold);
        }
        frames.push(s.x.clone());
        if let (Some(dir), 0) = (&look, f % 9) {
            light::picture(&s, Path::new(dir).join(format!("b{f:03}.png")).as_path());
        }
    }
    let stretch = s.stretch();
    eprintln!("stretch at the end: mean {:.4}, worst {:.3}", stretch.0, stretch.1);
    if let Some(out) = arg("--out") {
        std::fs::write(out, bake::bake(&s, &frames)).unwrap();
    }
}
