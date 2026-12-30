//! Finds what a ray meets among triangles.

use glam::Vec3;

struct Node {
    lo: Vec3,
    hi: Vec3,
    /// The first child, or the first triangle of a leaf.
    at: u32,
    count: u32,
}

pub struct Bvh {
    nodes: Vec<Node>,
    tris: Vec<(Vec3, Vec3, Vec3, u32)>,
}

pub struct Hit {
    pub t: f32,
    pub face: u32,
    pub u: f32,
    pub v: f32,
}

impl Bvh {
    pub fn new(x: &[Vec3], faces: &[[u32; 3]]) -> Self {
        let mut tris: Vec<_> = faces.iter().enumerate().map(|(i, f)| (x[f[0] as usize], x[f[1] as usize], x[f[2] as usize], i as u32)).collect();
        let mut nodes = vec![Node { lo: Vec3::ZERO, hi: Vec3::ZERO, at: 0, count: 0 }];
        build(&mut nodes, &mut tris, 0, 0);
        Self { nodes, tris }
    }

    pub fn hit(&self, from: Vec3, dir: Vec3, far: f32, any: bool) -> Option<Hit> {
        let inv = dir.recip();
        let mut best: Option<Hit> = None;
        let mut far = far;
        let mut stack = [0u32; 48];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let node = &self.nodes[stack[top] as usize];
            let (a, b) = ((node.lo - from) * inv, (node.hi - from) * inv);
            let near = a.min(b).max_element().max(0.0);
            if near > a.max(b).min_element().min(far) {
                continue;
            }
            if node.count == 0 {
                stack[top] = node.at;
                stack[top + 1] = node.at + 1;
                top += 2;
                continue;
            }
            for (p, q, r, face) in &self.tris[node.at as usize..(node.at + node.count) as usize] {
                let (e1, e2) = (*q - *p, *r - *p);
                let h = dir.cross(e2);
                let det = e1.dot(h);
                if det.abs() < 1e-14 {
                    continue;
                }
                let s = from - *p;
                let u = s.dot(h) / det;
                let c = s.cross(e1);
                let v = dir.dot(c) / det;
                let t = e2.dot(c) / det;
                if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 1e-5 && t < far {
                    far = t;
                    best = Some(Hit { t, face: *face, u, v });
                    if any {
                        return best;
                    }
                }
            }
        }
        best
    }
}

fn build(nodes: &mut Vec<Node>, tris: &mut [(Vec3, Vec3, Vec3, u32)], node: usize, at: usize) {
    let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
    let (mut clo, mut chi) = (Vec3::MAX, Vec3::MIN);
    for (a, b, c, _) in tris.iter() {
        lo = lo.min(*a).min(*b).min(*c);
        hi = hi.max(*a).max(*b).max(*c);
        let m = *a + *b + *c;
        clo = clo.min(m);
        chi = chi.max(m);
    }
    nodes[node].lo = lo - 1e-5;
    nodes[node].hi = hi + 1e-5;
    if tris.len() <= 4 {
        nodes[node].at = at as u32;
        nodes[node].count = tris.len() as u32;
        return;
    }
    let size = chi - clo;
    let axis = if size.x > size.y && size.x > size.z { 0 } else if size.y > size.z { 1 } else { 2 };
    let half = tris.len() / 2;
    tris.select_nth_unstable_by(half, |p, q| (p.0 + p.1 + p.2)[axis].total_cmp(&(q.0 + q.1 + q.2)[axis]));
    let first = nodes.len();
    for _ in 0..2 {
        nodes.push(Node { lo: Vec3::ZERO, hi: Vec3::ZERO, at: 0, count: 0 });
    }
    nodes[node].at = first as u32;
    let (a, b) = tris.split_at_mut(half);
    build(nodes, a, first, at);
    build(nodes, b, first + 1, at + half);
}
