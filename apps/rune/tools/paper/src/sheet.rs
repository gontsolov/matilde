//! The sheet: stiff flat pieces of every size that hinge along straight creases, keep a crease once
//! it is bent, and can't pass through each other.

use glam::Vec3;

/// Half the sheet's width and height; the height is the unit.
pub const HALF: [f32; 2] = [1.512, 1.0];
const THICK: f32 = 0.0175;
const SPACED: f32 = 0.018;
pub const BALL: f32 = 0.285;
pub const OPEN_FRAMES: usize = 90;
const DT: f32 = 1.0 / 720.0;
/// Each piece is drawn, and touches other paper, at this many points along its sides.
const SPLIT: usize = 5;
/// The narrowest and widest a piece is, about.
const PIECE: [f32; 2] = [0.06, 0.17];
/// How flat a piece stays under pressure.
const RIGID: f32 = 0.62;
/// How far a crease bends before it stays, and how much of the rest stays each step.
const YIELD: f32 = 0.10;
const SET: f32 = 0.12;
/// How much of a bend springs back each step.
const STIFF: f32 = 0.06;
/// The same where the paper isn't creased yet, and how many places that is.
const WHOLE: [f32; 2] = [0.75, 0.40];
const WHOLE_SHARE: f32 = 0.5;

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
    /// Not creased yet: the pieces beside it bend as one until they are forced.
    whole: bool,
}

/// One flat piece between creases.
struct Piece {
    corners: [usize; 3],
    /// Its other points, and what share of each corner they have.
    points: Vec<(usize, [f32; 3])>,
}

pub struct Sheet {
    pub flat: Vec<Vec3>,
    pub x: Vec<Vec3>,
    v: Vec<Vec3>,
    /// What is drawn: pieces share no corners, so every crease is sharp.
    pub drawn: Vec<u32>,
    pub faces: Vec<[u32; 3]>,
    pieces: Vec<Piece>,
    /// Points that touch other paper, spread evenly over the sheet.
    touching: Vec<u32>,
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
        // Where creases meet: close together in some places, far apart in others.
        let room = |p: Vec3| {
            let wave = (p.x * 3.1 + p.y * 1.7).sin() * (p.y * 3.9 - p.x * 1.3 + 0.6).cos();
            let t = (0.5 + 0.5 * wave).powf(0.9);
            PIECE[0] + (PIECE[1] - PIECE[0]) * t
        };
        let mut flat = Vec::new();
        for i in 0..4 {
            flat.push(Vec3::new(HALF[0] * if i % 2 == 0 { -1.0 } else { 1.0 }, HALF[1] * if i < 2 { -1.0 } else { 1.0 }, 0.0));
        }
        for try_ in 0..60000 {
            let mut p = Vec3::new((rng(&mut seed) * 2.0 - 1.0) * HALF[0], (rng(&mut seed) * 2.0 - 1.0) * HALF[1], 0.0);
            if try_ < 6000 {
                if rng(&mut seed) < HALF[0] / (HALF[0] + HALF[1]) {
                    p.y = HALF[1] * p.y.signum();
                } else {
                    p.x = HALF[0] * p.x.signum();
                }
            }
            let own = room(p) * (0.55 + 0.75 * rng(&mut seed));
            if flat.iter().all(|q: &Vec3| q.distance(p) > own) && (try_ < 6000 || (HALF[0] - p.x.abs()).min(HALF[1] - p.y.abs()) > own * 0.45) {
                flat.push(p);
            }
        }
        let whole = pieces_between(&flat);
        let mut pieces = Vec::new();
        let mut drawn = Vec::new();
        let mut faces = Vec::new();
        let mut between = std::collections::BTreeMap::<(usize, usize, usize), usize>::new();
        let mut sides = std::collections::BTreeMap::<(usize, usize), Vec<usize>>::new();
        let mut shared = std::collections::BTreeMap::<usize, u32>::new();
        let salt = seed;
        let is_whole = |a: usize, b: usize| {
            let mut own = (salt ^ (a.min(b) as u32 * 7919 + a.max(b) as u32 * 104729)).wrapping_mul(2654435761) | 1;
            rng(&mut own);
            rng(&mut own) < WHOLE_SHARE
        };
        for c in &whole {
            for k in 0..3 {
                let (a, b) = (c[k], c[(k + 1) % 3]);
                sides.entry((a.min(b), a.max(b))).or_default().push(c[(k + 2) % 3]);
            }
            let mut points = Vec::new();
            let mut own = Vec::new();
            for i in 0..=SPLIT {
                for j in 0..=SPLIT - i {
                    let n = [SPLIT - i - j, j, i];
                    let share = n.map(|n| n as f32 / SPLIT as f32);
                    let at = flat[c[0]] * share[0] + flat[c[1]] * share[1] + flat[c[2]] * share[2];
                    let zeros = n.iter().filter(|n| **n == 0).count();
                    let id = if zeros == 2 {
                        c[n.iter().position(|n| *n > 0).unwrap()]
                    } else if zeros == 1 {
                        let z = n.iter().position(|n| *n == 0).unwrap();
                        let (a, b) = ((z + 1) % 3, (z + 2) % 3);
                        let (a, b) = if c[a] < c[b] { (a, b) } else { (b, a) };
                        *between.entry((c[a], c[b], n[a])).or_insert_with(|| {
                            flat.push(at);
                            flat.len() - 1
                        })
                    } else {
                        flat.push(at);
                        flat.len() - 1
                    };
                    if zeros < 2 {
                        points.push((id, share));
                    }
                    // Beside a piece it bends with, the light runs on without an edge.
                    let mut new = || {
                        drawn.push(id as u32);
                        drawn.len() as u32 - 1
                    };
                    let side = n.iter().position(|n| *n == 0).map(|z| (c[(z + 1) % 3], c[(z + 2) % 3]));
                    own.push(match side {
                        Some((a, b)) if zeros == 1 && is_whole(a, b) => *shared.entry(id).or_insert_with(new),
                        _ => new(),
                    });
                }
            }
            let row = |i: usize| (0..i).map(|i| (SPLIT + 1 - i) as u32).sum::<u32>();
            let mut face = |f: [u32; 3]| faces.push(f.map(|i| own[i as usize]));
            for i in 0..SPLIT {
                for j in 0..(SPLIT - i) as u32 {
                    face([row(i) + j, row(i) + j + 1, row(i + 1) + j]);
                    if j + 1 < (SPLIT - i) as u32 {
                        face([row(i) + j + 1, row(i + 1) + j + 1, row(i + 1) + j]);
                    }
                }
            }
            pieces.push(Piece { corners: *c, points });
        }
        let mut edges = Vec::new();
        let mut hinges = Vec::new();
        for ((a, b), over) in &sides {
            edges.push((*a, *b, flat[*a].distance(flat[*b])));
            if let [c, d] = over[..] {
                // It has been creased before, a little, all over.
                let whole = is_whole(*a, *b);
                let rest = if whole { 0.0 } else { (rng(&mut seed) + rng(&mut seed) - 1.0) * 0.7 };
                hinges.push(Hinge { p: [*a, *b, c, d], rest, whole });
            }
        }
        let mut touching: Vec<u32> = Vec::new();
        for (i, p) in flat.iter().enumerate() {
            if touching.iter().all(|j| flat[*j as usize].distance_squared(*p) > SPACED * SPACED) {
                touching.push(i as u32);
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
                let wave = (p.x * 2.1 + p.y * 1.3).sin() * 0.05 + (p.x * 3.7 - p.y * 2.9 + 1.0).sin() * 0.03 + (p.x * -1.7 + p.y * 5.3).cos() * 0.02 + (p.x * 9.1 + p.y * 4.3).sin() * (p.y * 8.3 - p.x * 5.9).cos() * 0.035;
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
        Self { v: vec![Vec3::ZERO; x.len()], flat, x, drawn, faces, pieces, touching, edges, hinges, rim }
    }

    pub fn still(&mut self) {
        self.v.fill(Vec3::ZERO);
    }

    /// The points as they are drawn.
    pub fn shown(&self, x: &[Vec3]) -> Vec<Vec3> {
        self.drawn.iter().map(|i| x[*i as usize]).collect()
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
            for piece in &self.pieces {
                stay_flat(&mut self.x, piece);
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
        let n = self.touching.len();
        let mut start = vec![0u32; (1 << BITS) + 1];
        let hs: Vec<u32> = self.touching.iter().map(|i| hash(key(self.x[*i as usize]))).collect();
        for h in &hs {
            start[*h as usize + 1] += 1;
        }
        for i in 0..1 << BITS {
            start[i + 1] += start[i];
        }
        let mut at = start.clone();
        let mut order = vec![0u32; n];
        for (i, h) in hs.iter().enumerate() {
            order[at[*h as usize] as usize] = self.touching[i];
            at[*h as usize] += 1;
        }
        for i in self.touching.iter().map(|i| *i as usize) {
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
                            if len2 >= THICK * THICK || len2 < 1e-14 || self.flat[i].distance_squared(self.flat[j]) < 0.04 * 0.04 {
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

/// Pull a piece back towards the plane through its corners, and the corners towards it.
fn stay_flat(x: &mut [Vec3], piece: &Piece) {
    let c = piece.corners.map(|i| x[i]);
    let mut back = [(Vec3::ZERO, 0.0f32); 3];
    for (i, share) in &piece.points {
        let to = c[0] * share[0] + c[1] * share[1] + c[2] * share[2];
        let off = x[*i] - to;
        x[*i] -= off * RIGID;
        for k in 0..3 {
            back[k].0 += off * share[k];
            back[k].1 += share[k];
        }
    }
    for k in 0..3 {
        x[piece.corners[k]] += back[k].0 / back[k].1 * 0.7;
    }
}

/// The triangles between points on the flat sheet, none of them needlessly thin.
fn pieces_between(at: &[Vec3]) -> Vec<[usize; 3]> {
    let mut p: Vec<[f64; 2]> = at.iter().map(|p| [p.x as f64, p.y as f64]).collect();
    let n = p.len();
    p.extend([[-60.0, -50.0], [60.0, -50.0], [0.0, 70.0]]);
    let turn = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let mut all = vec![[n, n + 1, n + 2]];
    for i in 0..n {
        let inside = |t: &[usize; 3]| {
            let [a, b, c] = t.map(|k| [p[k][0] - p[i][0], p[k][1] - p[i][1]]);
            let l = |v: [f64; 2]| v[0] * v[0] + v[1] * v[1];
            let x = |a: [f64; 2], b: [f64; 2]| a[0] * b[1] - a[1] * b[0];
            l(a) * x(b, c) + l(b) * x(c, a) + l(c) * x(a, b) > 0.0
        };
        let (gone, kept): (Vec<_>, Vec<_>) = all.into_iter().partition(inside);
        all = kept;
        for t in &gone {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let shared = gone.iter().any(|o| (0..3).any(|k| o[k] == b && o[(k + 1) % 3] == a));
                if !shared && turn(p[a], p[b], p[i]) > 1e-9 {
                    all.push([a, b, i]);
                }
            }
        }
    }
    all.into_iter().filter(|t| t.iter().all(|i| *i < n)).collect()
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
        let most = if h.whole { WHOLE[0] } else { YIELD };
        if over.abs() > most {
            h.rest += (over - most * over.signum()) * SET;
            h.whole = false;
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
    let k = over / w * (if h.whole { WHOLE[1] } else { STIFF } + ease);
    let limit = 0.006;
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
            let mut x = vec![Vec3::ZERO, Vec3::X * 0.1, Vec3::new(0.5, 0.9, z) * 0.1, Vec3::new(0.5, -0.9, z) * 0.1];
            let read = |x: &[Vec3]| (x[2].z + x[3].z - x[0].z - x[1].z).abs();
            let before = read(&x);
            let mut h = Hinge { p: [0, 1, 2, 3], rest: 0.0, whole: false };
            for _ in 0..5 {
                bend(&mut x, &mut h, false, 0.0);
            }
            assert!(read(&x) < before, "{} {}", read(&x), before);
        }
    }
}
