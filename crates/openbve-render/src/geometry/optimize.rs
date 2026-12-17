//! Deterministic post-transform cache ordering and short-edge decimation.
//! Each invocation works within one material and controller boundary.
use super::Packed;
use std::collections::{HashMap, HashSet};

type Triangle = [u32; 3];
type Fan = HashMap<u32, Vec<usize>>;

fn adjacency(faces: &[Triangle]) -> Fan {
    let mut fan = Fan::new();
    for (i, face) in faces.iter().enumerate() {
        for &vertex in face {
            fan.entry(vertex).or_default().push(i);
        }
    }
    fan
}

#[derive(Default)]
struct Cache {
    recent: Vec<u32>,
    misses: usize,
}

impl Cache {
    fn visit(&mut self, face: Triangle) {
        for v in face {
            if let Some(i) = self.recent.iter().position(|&c| c == v) {
                self.recent.remove(i);
            } else {
                self.misses += 1;
            }
            self.recent.insert(0, v);
            self.recent.truncate(16);
        }
    }
}

pub(super) fn misses(faces: &[Triangle]) -> usize {
    let mut cache = Cache::default();
    for &face in faces {
        cache.visit(face)
    }
    cache.misses
}

pub(super) fn reorder(faces: &mut [Triangle]) {
    if faces.len() < 3 {
        return;
    }
    let mut fans = adjacency(faces);
    let mut cache = Cache::default();
    let mut done = vec![false; faces.len()];
    let mut ordered = Vec::with_capacity(faces.len());
    let mut cursor = 0;
    while ordered.len() < faces.len() {
        while done[cursor] {
            cursor += 1
        }
        let mut next = cursor;
        let mut best = 0;
        // Examine the next incident triangle per cached vertex. Stale
        // entries are popped only once, even for very high-valence fans.
        for v in &cache.recent {
            if let Some(fan) = fans.get_mut(v) {
                while fan.last().is_some_and(|&i| done[i]) {
                    fan.pop();
                }
                if let Some(&i) = fan.last() {
                    let score = faces[i].iter().filter(|v| cache.recent.contains(v)).count();
                    if score > best {
                        best = score;
                        next = i;
                    }
                }
            }
        }
        done[next] = true;
        cache.visit(faces[next]);
        ordered.push(faces[next]);
    }
    if cache.misses < misses(faces) {
        faces.copy_from_slice(&ordered)
    }
}

// Identify interior vertices via a closed one-ring. Pin open rims, including
// UV/normal seams and batch borders, so adjacent LODs can meet without cracks.
fn ring(v: u32, fan: &[usize], faces: &[Triangle]) -> Option<Vec<u32>> {
    if fan.len() < 3 || fan.len() > 64 {
        return None;
    }
    // Follow the oriented link cycle. Merely counting pairs of edges would
    // classify two disjoint fans sharing a single vertex as a safe collapse.
    let mut edges = Vec::with_capacity(fan.len());
    for &i in fan {
        let face = faces[i];
        let k = face.iter().position(|&x| x == v)?;
        let a = face[(k + 1) % 3];
        let b = face[(k + 2) % 3];
        if a == v || b == v || a == b || edges.iter().any(|&(x, _)| x == a) {
            return None;
        }
        edges.push((a, b));
    }
    let start = edges[0].0;
    let mut next = start;
    let mut neighbors = Vec::with_capacity(fan.len());
    while !edges.is_empty() {
        neighbors.push(next);
        let k = edges.iter().position(|&(a, _)| a == next)?;
        next = edges.swap_remove(k).1;
    }
    (next == start).then_some(neighbors)
}

fn decimate(faces: &[Triangle], packed: &[Packed], target: usize) -> Vec<Triangle> {
    let position = |v: u32| packed[v as usize].position().as_dvec3();
    let normal = |[a, b, c]: Triangle| (position(b) - position(a)).cross(position(c) - position(a));
    let fans = adjacency(faces);
    let mut candidates = vec![];
    for (&v, fan) in &fans {
        let Some(neighbors) = ring(v, fan, faces) else {
            continue;
        };
        for to in neighbors {
            let length = position(v).distance_squared(position(to));
            candidates.push((length, v, to));
        }
    }
    candidates.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut fixed = HashSet::new();
    let mut remap = HashMap::new();
    for (_, v, to) in candidates {
        if faces.len() - remap.len() * 2 <= target {
            break;
        }
        if fixed.contains(&v) || fixed.contains(&to) {
            continue;
        }
        let fan = &fans[&v];
        if fans[&to].len() > 64 {
            continue;
        }
        // Link condition excludes pinching across a fold. Reject inversions,
        // collapsed neighbors and changes of face normal beyond 60 degrees.
        let neighbors = fan
            .iter()
            .flat_map(|&i| faces[i])
            .filter(|&u| u != v && u != to)
            .collect::<HashSet<_>>();
        let common = fans[&to]
            .iter()
            .flat_map(|&i| faces[i])
            .filter(|u| neighbors.contains(u))
            .collect::<HashSet<_>>();
        // A tetrahedron has two common vertices but also shares the edge
        // between them. Collapsing it would leave two coincident triangles.
        if common.len() != 2
            || (fan.len() == 3
                && fans[&to]
                    .iter()
                    .any(|&i| faces[i].iter().filter(|u| common.contains(u)).count() == 2))
            || fan.iter().any(|&i| {
                let face = faces[i];
                if face.contains(&to) {
                    return false;
                }
                let old = normal(face);
                let new = normal(face.map(|u| if u == v { to } else { u }));
                old.dot(new) <= 0.5 * old.length() * new.length()
            })
        {
            continue;
        }
        remap.insert(v, to);
        fixed.insert(v);
        fixed.insert(to);
        fixed.extend(neighbors);
    }
    faces
        .iter()
        .filter_map(|face| {
            let [a, b, c] = face.map(|v| remap.get(&v).copied().unwrap_or(v));
            (a != b && b != c && c != a).then_some([a, b, c])
        })
        .collect()
}

pub(super) fn simplify(faces: &[Triangle], packed: &[Packed]) -> Vec<Triangle> {
    let target = faces.len().div_ceil(2);
    let mut level = faces.to_vec();
    for _ in 0..4 {
        if level.len() <= target {
            break;
        }
        let next = decimate(&level, packed, target);
        if next.len() >= level.len() || next.is_empty() {
            break;
        }
        level = next;
    }
    level
}
