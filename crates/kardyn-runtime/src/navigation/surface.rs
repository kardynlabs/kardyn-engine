//! Authored walkable cells and triangle portals share the same A* search.
use glam::{Vec2, Vec3, Vec3Swizzles};
use kardyn_script::navigation::SurfaceSpec;
use std::collections::{BTreeMap, BinaryHeap};

enum Domain {
    Grid {
        origin: Vec2,
        width: usize,
        step: f32,
        blocked: Vec<bool>,
    },
    Mesh(Vec<[Vec3; 3]>),
}

#[derive(Clone, Copy)]
struct Portal {
    to: usize,
    middle: Vec3,
    width: f32,
}

pub struct Surface {
    domain: Domain,
    centers: Vec<Vec3>,
    links: Vec<Vec<Portal>>,
}

#[derive(Clone, Copy, PartialEq)]
struct Candidate {
    estimate: f32,
    cost: f32,
    node: usize,
}
impl Eq for Candidate {}
impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .estimate
            .total_cmp(&self.estimate)
            .then_with(|| self.cost.total_cmp(&other.cost))
            .then_with(|| other.node.cmp(&self.node))
    }
}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

const MAX_NODES: usize = 262_144;

impl Surface {
    pub fn build(spec: SurfaceSpec, is_2d: bool) -> Option<Self> {
        match spec {
            SurfaceSpec::Grid {
                origin,
                size: [width, height],
                cell_size: step,
                blocked,
            } if is_2d => {
                let count = width.checked_mul(height)?;
                let origin = Vec2::from(origin);
                if !(1..=MAX_NODES).contains(&count)
                    || !origin.is_finite()
                    || !step.is_finite()
                    || step <= 0.0
                {
                    return None;
                }
                let mut closed = vec![false; count];
                for [x, y] in blocked {
                    if x >= width || y >= height {
                        return None;
                    }
                    closed[y * width + x] = true;
                }
                let centers = (0..count)
                    .map(|i| {
                        let cell = Vec2::new((i % width) as f32, (i / width) as f32);
                        (origin + (cell + 0.5) * step).extend(0.)
                    })
                    .collect::<Vec<_>>();
                if centers.iter().any(|p| !p.is_finite()) {
                    return None;
                }
                let mut links = vec![vec![]; count];
                for i in 0..count {
                    if closed[i] {
                        continue;
                    }
                    for j in [
                        ((i + 1) % width != 0).then_some(i + 1),
                        (i + width < count).then_some(i + width),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if closed[j] {
                            continue;
                        }
                        links[i].push(Portal {
                            to: j,
                            middle: centers[j],
                            width: step,
                        });
                        links[j].push(Portal {
                            to: i,
                            middle: centers[i],
                            width: step,
                        });
                    }
                }
                Some(Self {
                    domain: Domain::Grid {
                        origin,
                        width,
                        step,
                        blocked: closed,
                    },
                    centers,
                    links,
                })
            }
            SurfaceSpec::Mesh {
                vertices,
                triangles,
            } if !is_2d => {
                if triangles.is_empty() || triangles.len() > MAX_NODES {
                    return None;
                }
                let vertices: Vec<_> = vertices.into_iter().map(Vec3::from).collect();
                if vertices.iter().any(|p| !p.is_finite()) {
                    return None;
                }
                let mut faces = Vec::with_capacity(triangles.len());
                let mut links = vec![vec![]; triangles.len()];
                let mut centers = Vec::with_capacity(triangles.len());
                let mut edges: BTreeMap<(usize, usize), Option<usize>> = BTreeMap::new();
                for (i, [a, b, c]) in triangles.into_iter().enumerate() {
                    let (u, v, w) = (*vertices.get(a)?, *vertices.get(b)?, *vertices.get(c)?);
                    let area = (v - u).xz().perp_dot((w - u).xz());
                    if !area.is_finite() || area.abs() < 1e-7 {
                        return None;
                    }
                    faces.push([u, v, w]);
                    centers.push((u + v + w) / 3.);
                    for (l, r) in [(a, b), (b, c), (c, a)] {
                        let key = (l.min(r), l.max(r));
                        if let Some(neighbor) = edges.get_mut(&key) {
                            // A third face sharing an edge is ambiguous.
                            let j = neighbor.take()?;
                            let middle = (vertices[l] + vertices[r]) * 0.5;
                            let width = vertices[l].xz().distance(vertices[r].xz());
                            links[i].push(Portal {
                                to: j,
                                middle,
                                width,
                            });
                            links[j].push(Portal {
                                to: i,
                                middle,
                                width,
                            });
                        } else {
                            edges.insert(key, Some(i));
                        }
                    }
                }
                Some(Self {
                    domain: Domain::Mesh(faces),
                    centers,
                    links,
                })
            }
            _ => None,
        }
    }

    // Select the closest floor in height when walkable triangles overlap in XZ.
    fn locate(&self, point: Vec3) -> Option<(usize, Vec3)> {
        if !point.is_finite() {
            return None;
        }
        match &self.domain {
            Domain::Grid {
                origin,
                width,
                step,
                blocked,
            } => {
                let cell = ((point.xy() - *origin) / *step).floor();
                if cell.min_element() < 0.
                    || cell.x >= *width as f32
                    || cell.y >= (blocked.len() / width) as f32
                {
                    return None;
                }
                let id = cell.y as usize * width + cell.x as usize;
                (!blocked[id]).then_some((id, point.xy().extend(0.)))
            }
            Domain::Mesh(faces) => faces
                .iter()
                .enumerate()
                .filter_map(|(i, &[a, b, c])| {
                    let u = (b - a).xz();
                    let v = (c - a).xz();
                    let p = (point - a).xz();
                    let det = u.perp_dot(v);
                    let s = p.perp_dot(v) / det;
                    let t = u.perp_dot(p) / det;
                    if s < -1e-5 || t < -1e-5 || s + t > 1.00001 {
                        return None;
                    }
                    Some((i, a + s * (b - a) + t * (c - a)))
                })
                .min_by(|a, b| (a.1.y - point.y).abs().total_cmp(&(b.1.y - point.y).abs())),
        }
    }

    /// Grid paths follow cell centers. Mesh paths cross shared edges at
    /// their midpoints so each segment stays in its own 3D triangle.
    pub fn path(&self, start: Vec3, goal: Vec3, radius: f32) -> Option<Vec<Vec3>> {
        if !radius.is_finite() || radius < 0. {
            return None;
        }
        if matches!(self.domain,Domain::Grid{step,..} if radius*2.>step) {
            return None;
        }
        let (first, from) = self.locate(start)?;
        let (last, to) = self.locate(goal)?;
        let lift = if matches!(self.domain, Domain::Mesh(_)) {
            Vec3::Y * (start.y - from.y)
        } else {
            Vec3::ZERO
        };
        let mut frontier = BinaryHeap::new();
        let mut dist = vec![f32::INFINITY; self.links.len()];
        let mut parent = vec![None; self.links.len()];
        let estimate = |i: usize| self.centers[i].distance(self.centers[last]);
        dist[first] = 0.;
        frontier.push(Candidate {
            node: first,
            cost: 0.,
            estimate: estimate(first),
        });
        while let Some(Candidate { node, cost, .. }) = frontier.pop() {
            if cost > dist[node] {
                continue;
            }
            if node == last {
                let mut path = vec![to + lift];
                let mut i = last;
                while i != first {
                    let (prev, p): (usize, Vec3) = parent[i]?;
                    if path.last()?.distance_squared(p + lift) > 1e-10 {
                        path.push(p + lift);
                    }
                    i = prev;
                }
                path.reverse();
                return Some(path);
            }
            for edge in &self.links[node] {
                if edge.width < radius * 2. {
                    continue;
                }
                let next = edge.to;
                let g = cost + self.centers[node].distance(self.centers[next]);
                if g < dist[next] {
                    dist[next] = g;
                    parent[next] = Some((node, edge.middle));
                    frontier.push(Candidate {
                        node: next,
                        cost: g,
                        estimate: g + estimate(next),
                    });
                }
            }
        }
        None
    }
}
