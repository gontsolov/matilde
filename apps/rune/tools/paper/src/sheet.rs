//! The sheet: points on a jittered triangle lattice that keep their distances, hinges that resist
//! bending and keep a crease once bent too far, and layers that can't pass through each other.

use glam::Vec3;

/// Half the sheet's width and height; the height is the unit.
pub const HALF: [f32; 2] = [1.512, 1.0];
const H: f32 = 0.0245;
const THICK: f32 = 0.0165;
pub const BALL: f32 = 0.285;
pub const OPEN_FRAMES: usize = 90;
const DT: f32 = 1.0 / 720.0;
/// How far a fold bends before it stays, and how much of the rest stays each step.
const YIELD: f32 = 0.22;
const SET: f32 = 0.12;
/// How much of a bend springs back each step.
const STIFF: f32 = 0.10;

pub enum Hold {
    /// Hands around it, closer along one axis; then palms and fingers, flat patches each at its
    /// own distance.
    Ball { r: f32, axis: Vec3, press: f32, palms: Vec<(Vec3, f32)> },
    /// Let go: the paper pushes itself apart as far as its creases allow.
    Free,
    Open { pull: f32, inner: f32, ease: f32 },
}

pub struct Hinge {
    p: [usize; 4],
    rest: f32,
}

pub struct Sheet {
    pub flat: Vec<Vec3>,
    pub x: Vec<Vec3>,
    v: Vec<Vec3>,
    pub faces: Vec<[u32; 3]>,
    edges: Vec<(usize, usize, f32)>,
    pub hinges: Vec<Hinge>,
    rim: Vec<f32>,
}

fn rng(seed: &mut u32) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    (*seed as f64 / u32::MAX as f64) as f32
}

fn smooth_step(x: f32) -> f32 {
    let t = ((x - 0.05) / 0.2).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Sheet {
    pub fn new(seed: u32) -> Self {
        let mut seed = seed.wrapping_mul(2654435761) | 1;
        let rows = (2.0 * HALF[1] / (H * 0.866)).round() as usize;
        let cols = (2.0 * HALF[0] / H).round() as usize;
        let id = |r: usize, c: usize| (r * (cols + 1) + c) as u32;
        let (dx, dy) = (2.0 * HALF[0] / cols as f32, 2.0 * HALF[1] / rows as f32);
        let mut flat = Vec::new();
        for r in 0..=rows {
            for c in 0..=cols {
                let side = c == 0 || c == cols;
                let end = r == 0 || r == rows;
                let shift = if r % 2 == 1 && !side { 0.5 } else { 0.0 };
                let jx = if side { 0.0 } else { (rng(&mut seed) - 0.5) * 0.36 };
                let jy = if end { 0.0 } else { (rng(&mut seed) - 0.5) * 0.36 };
                let x = ((c as f32 + shift + jx) * dx).min(2.0 * HALF[0]) - HALF[0];
                flat.push(Vec3::new(x, (r as f32 + jy) * dy - HALF[1], 0.0));
            }
        }
        let mut faces = Vec::new();
        for r in 0..rows {
            for c in 0..cols {
                let (a, b, d, e) = (id(r, c), id(r, c + 1), id(r + 1, c), id(r + 1, c + 1));
                if r % 2 == 0 {
                    faces.extend([[a, b, d], [b, e, d]]);
                } else {
                    faces.extend([[a, e, d], [a, b, e]]);
                }
            }
        }
        let mut sides = std::collections::BTreeMap::<(u32, u32), Vec<u32>>::new();
        for f in &faces {
            for k in 0..3 {
                let (a, b, c) = (f[k], f[(k + 1) % 3], f[(k + 2) % 3]);
                sides.entry((a.min(b), a.max(b))).or_default().push(c);
            }
        }
        let mut edges = Vec::new();
        let mut hinges = Vec::new();
        for ((a, b), over) in &sides {
            let (a, b) = (*a as usize, *b as usize);
            edges.push((a, b, flat[a].distance(flat[b])));
            if let [c, d] = over[..] {
                hinges.push(Hinge { p: [a, b, c as usize, d as usize], rest: 0.0 });
            }
        }
        // A fixed shuffle, so the solver has no favourite direction.
        for i in (1..edges.len()).rev() {
            edges.swap(i, (rng(&mut seed) * i as f32) as usize);
        }
        for i in (1..hinges.len()).rev() {
            hinges.swap(i, (rng(&mut seed) * i as f32) as usize);
        }
        let x = flat
            .iter()
            .map(|p| {
                let wave = (p.x * 2.1 + p.y * 1.3).sin() * 0.05 + (p.x * 3.7 - p.y * 2.9 + 1.0).sin() * 0.03 + (p.x * -1.7 + p.y * 5.3).cos() * 0.02;
                *p + Vec3::Z * (wave + (rng(&mut seed) - 0.5) * 0.002)
            })
            .collect::<Vec<_>>();
        let rim = flat
            .iter()
            .map(|p| {
                let d = (HALF[0] - p.x.abs()).min(HALF[1] - p.y.abs());
                let corner = (HALF[0] - p.x.abs()).hypot(HALF[1] - p.y.abs());
                (-d / 0.10).exp() * 0.5 + (-corner / 0.22).exp()
            })
            .collect();
        Self { v: vec![Vec3::ZERO; x.len()], flat, x, faces, edges, hinges, rim }
    }

    pub fn still(&mut self) {
        self.v.fill(Vec3::ZERO);
    }

    pub fn stretch(&self) -> (f32, f32) {
        let s: Vec<f32> = self.edges.iter().map(|&(a, b, l)| (self.x[a].distance(self.x[b]) / l - 1.0).abs()).collect();
        (s.iter().sum::<f32>() / s.len() as f32, s.iter().cloned().fold(0.0, f32::max))
    }

    pub fn step(&mut self, hold: &Hold) {
        let n = self.x.len();
        let old = self.x.clone();
        if let Hold::Open { pull, inner, .. } = hold {
            for i in 0..n {
                let to = self.flat[i] * 1.0 - self.x[i];
                let w = self.rim[i].max(*inner * 0.5);
                let flat = Vec3::new(to.x, to.y, to.z * (0.3 + inner));
                self.v[i] += flat * (*pull * w * DT);
                // What is still far from its place is lifted over the rest rather than dragged
                // through it.
                let far = to.truncate().length();
                self.v[i].z += (22.0 * far.min(0.5) * smooth_step(far) - 1.5) * DT;
            }
        }
        for i in 0..n {
            self.v[i] = self.v[i].clamp_length_max(9.0);
            self.x[i] += self.v[i] * DT;
        }
        let ease = if let Hold::Open { ease, .. } = hold { *ease } else { 0.0 };
        for turn in 0..3 {
            for h in self.hinges.iter_mut() {
                bend(&mut self.x, h, turn == 0, ease);
            }
            for &(a, b, l) in &self.edges {
                let d = self.x[b] - self.x[a];
                let len = d.length().max(1e-9);
                let c = d * (0.5 * (len - l) / len);
                self.x[a] += c;
                self.x[b] -= c;
            }
            if !matches!(hold, Hold::Open { inner, .. } if *inner > 0.7) {
                self.layers(if matches!(hold, Hold::Open { .. }) { 0.0 } else { 0.10 });
            }
            match hold {
                Hold::Ball { r, axis, press, palms } => {
                    for p in self.x.iter_mut() {
                        for (from, far) in palms {
                            let over = p.dot(*from) - r * far;
                            if over > 0.0 {
                                *p -= *from * over;
                            }
                        }
                        let along = p.dot(*axis);
                        let q = *p + *axis * (along / press - along);
                        let len = q.length();
                        if len > *r {
                            let q = q * (r / len);
                            let along = q.dot(*axis);
                            *p = q + *axis * (along * press - along);
                        }
                    }
                }
                Hold::Free => {}
                Hold::Open { .. } => {
                    for p in self.x.iter_mut() {
                        p.z = p.z.max(0.0);
                    }
                }
            }
        }
        let drag = if !matches!(hold, Hold::Open { .. }) { 0.96 } else { 0.985 };
        for i in 0..n {
            self.v[i] = (self.x[i] - old[i]) / DT * drag;
        }
    }

    fn layers(&mut self, rub: f32) {
        let cell = THICK;
        let key = |p: Vec3| ((p.x / cell).floor() as i32, (p.y / cell).floor() as i32, (p.z / cell).floor() as i32);
        const BITS: u32 = 16;
        let hash = |k: (i32, i32, i32)| {
            ((k.0 as u32).wrapping_mul(73856093) ^ (k.1 as u32).wrapping_mul(19349663) ^ (k.2 as u32).wrapping_mul(83492791)).wrapping_mul(2654435761) >> (32 - BITS)
        };
        let n = self.x.len();
        let mut start = vec![0u32; (1 << BITS) + 1];
        let hs: Vec<u32> = self.x.iter().map(|p| hash(key(*p))).collect();
        for h in &hs {
            start[*h as usize + 1] += 1;
        }
        for i in 0..1 << BITS {
            start[i + 1] += start[i];
        }
        let mut at = start.clone();
        let mut order = vec![0u32; n];
        for (i, h) in hs.iter().enumerate() {
            order[at[*h as usize] as usize] = i as u32;
            at[*h as usize] += 1;
        }
        for i in 0..n {
            let k = key(self.x[i]);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        let h = hash((k.0 + dx, k.1 + dy, k.2 + dz)) as usize;
                        for &j in &order[start[h] as usize..start[h + 1] as usize] {
                            let j = j as usize;
                            if j <= i {
                                continue;
                            }
                            let d = self.x[j] - self.x[i];
                            let len2 = d.length_squared();
                            if len2 >= THICK * THICK || len2 < 1e-14 || self.flat[i].distance_squared(self.flat[j]) < (H * 1.6) * (H * 1.6) {
                                continue;
                            }
                            let len = len2.sqrt();
                            let c = d * (0.5 * (THICK - len) / len * 0.8);
                            self.x[i] -= c;
                            self.x[j] += c;
                            // Paper rubs on paper.
                            let slip = (self.v[j] - self.v[i]) * (DT * rub);
                            self.x[i] += slip;
                            self.x[j] -= slip;
                        }
                    }
                }
            }
        }
    }
}

/// Keep the angle between two faces near its rest, and move the rest once it is bent past YIELD.
fn bend(x: &mut [Vec3], h: &mut Hinge, set: bool, ease: f32) {
    let [a, b, c, d] = h.p;
    let (p1, p2, p3, p4) = (x[a], x[b], x[c], x[d]);
    let e = p2 - p1;
    let len = e.length();
    if len < 1e-7 {
        return;
    }
    let n1 = (p3 - p1).cross(p3 - p2);
    let n2 = (p4 - p2).cross(p4 - p1);
    let (l1, l2) = (n1.length_squared(), n2.length_squared());
    if l1 < 1e-14 || l2 < 1e-14 {
        return;
    }
    let (u1, u2) = (n1 / l1.sqrt(), n2 / l2.sqrt());
    let angle = u1.cross(u2).dot(e / len).atan2(u1.dot(u2));
    if set {
        let over = angle - h.rest;
        if over.abs() > YIELD {
            h.rest += (over - YIELD * over.signum()) * SET;
        }
        h.rest *= 1.0 - ease * 0.12;
    }
    let g3 = n1 * (len / l1);
    let g4 = n2 * (len / l2);
    let g1 = n1 * ((p3 - p2).dot(e) / (len * l1)) + n2 * ((p4 - p2).dot(e) / (len * l2));
    let g2 = -(g1 + g3 + g4);
    let w = g1.length_squared() + g2.length_squared() + g3.length_squared() + g4.length_squared();
    if w < 1e-12 {
        return;
    }
    let mut over = angle - h.rest;
    if over > std::f32::consts::PI {
        over -= std::f32::consts::TAU;
    } else if over < -std::f32::consts::PI {
        over += std::f32::consts::TAU;
    }
    let k = over / w * (STIFF + ease);
    let limit = H * 0.2;
    for (i, g) in [(a, g1), (b, g2), (c, g3), (d, g4)] {
        x[i] += (g * k).clamp_length_max(limit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_hinge_moves_towards_its_rest() {
        for z in [0.3f32, -0.3] {
            let mut x = vec![Vec3::ZERO, Vec3::X * H, Vec3::new(0.5, 0.9, z) * H, Vec3::new(0.5, -0.9, z) * H];
            let read = |x: &[Vec3]| (x[2].z + x[3].z - x[0].z - x[1].z).abs();
            let before = read(&x);
            let mut h = Hinge { p: [0, 1, 2, 3], rest: 0.0 };
            for _ in 0..5 {
                bend(&mut x, &mut h, false, 0.0);
            }
            assert!(read(&x) < before, "{} {}", read(&x), before);
        }
    }
}
