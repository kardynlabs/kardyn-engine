//! Fixed-tick steering over authored routes. All movers read the same
//! position snapshot before applying movement in stable entity order.
mod npc;
mod surface;

use super::*;
use glam::Vec3Swizzles;
use kardyn_script::navigation::{Reply, Request};
use surface::Surface;

#[derive(Default)]
pub(super) struct Navigation {
    surface: Option<Surface>,
    npcs: BTreeMap<EntityId, npc::Npc>,
    pub(super) movers: BTreeMap<EntityId, Mover>,
}

pub(super) struct Mover {
    path: Vec<Vec3>,
    next: usize,
    radius: f32,
    speed: f32,
    status: &'static str,
    stalled: u32,
}

impl Navigation {
    pub(super) fn mover_status(&self, id: EntityId) -> &'static str {
        self.movers.get(&id).map_or("idle", |m| m.status)
    }

    fn route(&mut self, id: EntityId, start: Vec3, goal: Vec3, speed: f32, radius: f32) -> bool {
        let path = self
            .surface
            .as_ref()
            .and_then(|s| s.path(start, goal, radius));
        let found = path.is_some();
        self.movers.insert(
            id,
            Mover {
                path: path.unwrap_or_default(),
                next: 0,
                radius,
                speed,
                status: if found { "moving" } else { "unreachable" },
                stalled: 0,
            },
        );
        found
    }
}

impl SimCore {
    pub(super) fn navigate(&mut self, request: Request) -> Reply {
        let entity = |name: &str| self.name_to_idx.get(name).map(|&i| &self.entities[i]);
        match request {
            Request::ConfigureNpc { name, spec } => {
                Reply::Success(self.configure_npc(&name, *spec))
            }
            Request::StopNpc { name } => Reply::Success(self.stop_npc(&name)),
            Request::NpcState { name } => entity(&name)
                .and_then(|rec| self.navigation.npc_state(rec.id))
                .cloned()
                .map_or(Reply::Unavailable, Reply::Npc),
            Request::Configure { surface } => {
                let Some(surface) =
                    Surface::build(surface, self.physics.mode() == PhysicsMode::Mode2D)
                else {
                    return Reply::Success(false);
                };
                self.navigation.surface = Some(surface);
                self.navigation.movers.clear();
                Reply::Success(true)
            }
            Request::Path {
                start,
                goal,
                radius,
            } => {
                let path = self
                    .navigation
                    .surface
                    .as_ref()
                    .and_then(|s| s.path(start.into(), goal.into(), radius));
                path.map_or(Reply::Unavailable, |points| {
                    Reply::Path(points.into_iter().map(|p| p.to_array()).collect())
                })
            }
            Request::Destination {
                name,
                goal,
                speed,
                radius,
            } => {
                let Some(rec) = entity(&name) else {
                    return Reply::Success(false);
                };
                if self.navigation.npcs.contains_key(&rec.id)
                    || rec.body_type != Some(BodyType::Kinematic)
                    || rec.parent.is_some()
                    || !speed.is_finite()
                    || speed <= 0.
                    || !radius.is_finite()
                    || radius <= 0.
                {
                    return Reply::Success(false);
                }
                let id = rec.id;
                let Some(state) = self.physics.body_state(id) else {
                    return Reply::Success(false);
                };
                Reply::Success(self.navigation.route(
                    id,
                    state.position,
                    goal.into(),
                    speed,
                    radius,
                ))
            }
            Request::Status { name } => Reply::Status(
                entity(&name)
                    .and_then(|rec| self.navigation.movers.get(&rec.id))
                    .map_or("idle", |m| m.status),
            ),
            Request::Stop { name } => {
                let Some(id) = entity(&name).map(|rec| rec.id) else {
                    return Reply::Success(false);
                };
                Reply::Success(
                    !self.navigation.npcs.contains_key(&id)
                        && self.navigation.movers.remove(&id).is_some(),
                )
            }
        }
    }

    pub(super) fn step_navigation(&mut self, dt: f32) {
        if self.navigation.movers.is_empty() {
            return;
        }
        let plane = self.physics.mode() == PhysicsMode::Mode2D;
        let mut actors = Vec::with_capacity(self.navigation.movers.len());
        for (&id, mover) in &mut self.navigation.movers {
            if mover.status != "moving" {
                continue;
            }
            let Some(body) = self.physics.body_state(id) else {
                continue;
            };
            let pos = body.position;
            while mover
                .path
                .get(mover.next)
                .is_some_and(|p| p.distance_squared(pos) < 0.0004)
            {
                mover.next += 1;
                mover.stalled = 0;
            }
            let Some(&goal) = mover.path.get(mover.next) else {
                mover.status = "arrived";
                continue;
            };
            actors.push(Actor {
                id,
                pos,
                goal,
                radius: mover.radius,
                step: mover.speed * dt,
            });
        }
        let deltas = steer(&actors, plane);
        for (actor, delta) in actors.into_iter().zip(deltas) {
            let Some(&idx) = self.id_to_idx.get(&actor.id) else {
                continue;
            };
            let name = self.entities[idx].name.clone();
            let result = self.move_character(
                &name,
                delta.to_array(),
                CharacterMoveOptionsSpec {
                    skin_width: 0.001,
                    step_height: 0.,
                    ..Default::default()
                },
            );
            if self.navigation.npcs.contains_key(&actor.id)
                && let Some(motion) = &result
            {
                self.face_npc(&name, Vec3::from(motion.position) - actor.pos);
            }
            let mover = self.navigation.movers.get_mut(&actor.id).unwrap();
            let Some(result) = result else {
                mover.status = "blocked";
                continue;
            };
            if Vec3::from(result.position).distance(actor.goal) + 1e-5
                < actor.pos.distance(actor.goal)
            {
                mover.stalled = 0;
            } else {
                mover.stalled += 1;
                if mover.stalled >= 120 {
                    mover.status = "blocked";
                }
            }
        }
    }
}

struct Actor {
    id: EntityId,
    pos: Vec3,
    goal: Vec3,
    radius: f32,
    step: f32,
}

const BUCKET_LIMIT: usize = 16;

// At most nine buckets of sixteen occupants are visited per mover, even
// when a crowd bunches up. Insertion order follows generational handles.
fn steer(actors: &[Actor], plane: bool) -> Vec<Vec3> {
    let cell = actors.iter().map(|a| a.radius * 3.).fold(0.001, f32::max);
    let coord = |p: Vec3| {
        let point = if plane { p.xy() } else { p.xz() };
        (point / cell).floor().as_ivec2()
    };
    let mut buckets: HashMap<_, Vec<usize>> = HashMap::new();
    for (i, a) in actors.iter().enumerate() {
        let bucket = buckets.entry(coord(a.pos)).or_default();
        if bucket.len() < BUCKET_LIMIT {
            bucket.push(i)
        }
    }
    actors
        .iter()
        .map(|a| {
            let desired = a.goal - a.pos;
            let mut push = Vec3::ZERO;
            let key = coord(a.pos);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    let Some(bucket) = buckets.get(&key.saturating_add(glam::IVec2::new(dx, dy)))
                    else {
                        continue;
                    };
                    for &idx in bucket {
                        let b = &actors[idx];
                        if a.id == b.id {
                            continue;
                        }
                        let away = a.pos - b.pos;
                        let margin = 1.5 * (a.radius + b.radius);
                        if away.length_squared() >= margin * margin {
                            continue;
                        }
                        let axis = if a.id < b.id { Vec3::X } else { Vec3::NEG_X };
                        let mut normal = away.normalize_or(axis);
                        if !plane {
                            normal.y = 0.
                        }
                        let mut bias = normal;
                        if normal.dot(desired) < 0. {
                            // Consistent passing side for head-on encounters.
                            let side = if plane {
                                Vec3::new(-normal.y, normal.x, 0.)
                            } else {
                                normal.cross(Vec3::Y)
                            };
                            bias += side * 0.6;
                        }
                        push += bias * (1. - away.length() / margin);
                    }
                }
            }
            let distance = desired.length();
            let direction = desired.normalize_or_zero();
            (direction + push.clamp_length_max(1.5)).clamp_length_max(1.) * a.step.min(distance)
        })
        .collect()
}

#[cfg(test)]
mod tests;
