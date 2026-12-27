//! NPCs choose intent before the shared steering and melee passes.
use super::*;
use kardyn_core::npc::{Mode, NpcState};
use kardyn_script::navigation::NpcSpec;

pub(super) struct Npc {
    spec: NpcSpec,
    state: NpcState,
    home: Vec3,
    tracked: Option<EntityId>,
    destination: Option<Vec3>,
    retry: u8,
}

impl Navigation {
    pub(crate) fn has_npcs(&self) -> bool {
        !self.npcs.is_empty()
    }

    pub(crate) fn npc_state(&self, id: EntityId) -> Option<&NpcState> {
        self.npcs.get(&id).map(|npc| &npc.state)
    }

    pub(crate) fn defeat_npc(&mut self, id: EntityId) {
        if let Some(npc) = self.npcs.get_mut(&id) {
            npc.defeat();
            self.movers.remove(&id);
        }
    }

    pub(crate) fn forget_npc(&mut self, id: EntityId) {
        self.npcs.remove(&id);
    }
}

impl SimCore {
    pub(super) fn configure_npc(&mut self, name: &str, mut spec: NpcSpec) -> bool {
        let Some(&index) = self.name_to_idx.get(name) else {
            return false;
        };
        let actor = &self.entities[index];
        let Some(body) = self.physics.body_state(actor.id) else {
            return false;
        };
        if actor.body_type != Some(BodyType::Kinematic)
            || actor.parent.is_some()
            || actor.collider.as_ref().is_none_or(|c| c.is_sensor)
            || self.navigation.surface.is_none()
            || [spec.speed, spec.radius, spec.follow_distance]
                .iter()
                .any(|&v| !(v > 0. && v <= 10000.))
            || spec
                .follow
                .as_ref()
                .is_some_and(|f| f.trim().is_empty() || f == name)
            || spec.patrol.len() > 1024
            || spec.patrol.iter().flatten().any(|v| !v.is_finite())
            || spec
                .sight
                .as_ref()
                .is_some_and(|s| s.tag.is_none() || self.arc_direction(actor, s).is_none())
        {
            return false;
        }
        if let Some(attack) = &mut spec.attack {
            let Some(sight) = &spec.sight else {
                return false;
            };
            if attack.hitbox.direction.is_some()
                || (attack.hitbox.tag.is_some() && attack.hitbox.tag != sight.tag)
                || !self.valid_attack(actor, attack)
            {
                return false;
            }
            attack.hitbox.tag.clone_from(&sight.tag);
            attack.hitbox.layers &= sight.layers;
        }
        let id = actor.id;
        self.stop_npc(name);
        self.controls.reset_motor(id);
        self.navigation.movers.remove(&id);
        let mut state = NpcState::default();
        if self.entities[index].combat.as_ref().and_then(|c| c.health) == Some(0) {
            state.mode = Mode::Defeated;
        }
        self.navigation.npcs.insert(
            id,
            Npc {
                spec,
                home: body.position,
                state,
                tracked: None,
                destination: None,
                retry: 0,
            },
        );
        true
    }

    pub(super) fn stop_npc(&mut self, name: &str) -> bool {
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        let actor = &mut self.entities[idx];
        if self.navigation.npcs.remove(&actor.id).is_none() {
            return false;
        }
        self.navigation.movers.remove(&actor.id);
        if let Some(c) = &mut actor.combat {
            c.swing = None;
        }
        true
    }

    pub(crate) fn step_npcs(&mut self) {
        if self.navigation.npcs.is_empty() {
            return;
        }
        let mut npcs = std::mem::take(&mut self.navigation.npcs);
        for (&id, npc) in &mut npcs {
            let Some(&idx) = self.id_to_idx.get(&id) else {
                continue;
            };
            let Some(body) = self.physics.body_state(id) else {
                continue;
            };
            let previous = npc.state.mode;
            let goal = npc.decide(self, idx, body.position);
            if let Some(goal) = goal {
                npc.route(&mut self.navigation, id, body.position, goal, previous);
            } else {
                self.navigation.movers.remove(&id);
                npc.destination = None;
            }
        }
        self.navigation.npcs = npcs;
    }

    pub(super) fn face_npc(&mut self, name: &str, delta: Vec3) {
        let rotation = if self.physics.mode() == PhysicsMode::Mode2D {
            if delta.xy().length_squared() < 1e-10 {
                return;
            }
            [0., 0., delta.y.atan2(delta.x).to_degrees()]
        } else {
            if delta.xz().length_squared() < 1e-10 {
                return;
            }
            [0., (-delta.x).atan2(-delta.z).to_degrees(), 0.]
        };
        self.set_rotation_deg(name, rotation);
    }
}

impl Npc {
    fn defeat(&mut self) {
        self.forget_target();
        self.state.mode = Mode::Defeated;
        self.state.cooldown_ticks = 0;
        self.destination = None;
    }

    fn forget_target(&mut self) {
        self.tracked = None;
        self.state.memory_ticks = 0;
        self.state.last_seen = None;
        self.state.target = None;
    }

    fn decide(&mut self, core: &mut SimCore, idx: usize, pos: Vec3) -> Option<Vec3> {
        let actor = &core.entities[idx];
        let combat = actor.combat.as_deref();
        let hp = combat.and_then(|c| c.health);
        if hp == Some(0) {
            self.defeat();
            return None;
        }
        // Commit to the swing direction through windup, contact and recovery.
        if combat.is_some_and(|c| c.swing.is_some()) {
            self.state.mode = Mode::Attack;
            return None;
        }
        let ready = self.state.cooldown_ticks == 0;
        self.state.cooldown_ticks = self.state.cooldown_ticks.saturating_sub(1);
        let distance = |point: Vec3| {
            if core.physics.mode() == PhysicsMode::Mode2D {
                pos.xy().distance(point.xy())
            } else {
                pos.xz().distance(point.xz())
            }
        };
        if hp.is_some_and(|h| h <= self.spec.retreat_health) {
            self.forget_target();
            self.state.mode = Mode::Retreat;
            return (distance(self.home) > 0.08).then_some(self.home);
        }
        let visible = self.spec.sight.as_ref().and_then(|arc| {
            core.targets(actor, arc).into_iter().find_map(|name| {
                let other = &core.entities[core.name_to_idx[&name]];
                let health = other.combat.as_ref()?.health?;
                if health == 0 {
                    return None;
                }
                Some((name, other.id, core.physics.body_state(other.id)?.position))
            })
        });
        if let Some((target, id, point)) = visible {
            self.state.target = Some(target.clone());
            self.tracked = Some(id);
            self.state.last_seen = Some(point.to_array());
            self.state.memory_ticks = self.spec.memory_ticks;
            let reach = self
                .spec
                .attack
                .as_ref()
                .map_or(self.spec.follow_distance, |a| a.hitbox.range);
            if pos.distance(point) > reach {
                self.state.mode = Mode::Chase;
                return Some(point);
            }
            let name = actor.name.clone();
            core.face_npc(&name, point - pos);
            self.state.mode = Mode::Guard;
            if ready
                && let Some(attack) = &self.spec.attack
                && core
                    .targets(&core.entities[idx], &attack.hitbox)
                    .contains(&target)
                && core.begin_swing(&name, attack.clone())
            {
                self.state.mode = Mode::Attack;
                self.state.cooldown_ticks = self.spec.cooldown_ticks;
            }
            return None;
        }
        // Never read a hidden target's new position. A recycled slot is a new actor.
        if self.state.memory_ticks > 0
            && let Some(point) = self.state.last_seen.map(Vec3::from_array)
            && let Some(i) = self.tracked.and_then(|id| core.id_to_idx.get(&id))
            && core.entities[*i]
                .combat
                .as_ref()
                .and_then(|c| c.health)
                .is_some_and(|h| h > 0)
        {
            self.state.memory_ticks -= 1;
            self.state.mode = Mode::Search;
            return (distance(point) > 0.08).then_some(point);
        }
        self.forget_target();
        if let Some(leader) = &self.spec.follow
            && let Some(&i) = core.name_to_idx.get(leader)
            && let Some(body) = core.physics.body_state(core.entities[i].id)
        {
            self.state.mode = Mode::Follow;
            return (distance(body.position) > self.spec.follow_distance).then_some(body.position);
        }
        if !self.spec.patrol.is_empty() {
            self.state.mode = Mode::Patrol;
            let points = &self.spec.patrol;
            if distance(points[self.state.waypoint].into()) <= 0.08 {
                self.state.waypoint = (self.state.waypoint + 1) % points.len();
            }
            let next = points[self.state.waypoint].into();
            return (distance(next) > 0.08).then_some(next);
        }
        if distance(self.home) > 0.08 {
            self.state.mode = Mode::Return;
            Some(self.home)
        } else {
            self.state.mode = Mode::Idle;
            None
        }
    }

    fn route(
        &mut self,
        navigation: &mut Navigation,
        id: EntityId,
        pos: Vec3,
        goal: Vec3,
        previous: Mode,
    ) {
        // Keep following the cached path between moving-target updates. Retry
        // blocked or unreachable routes periodically, even for stationary goals.
        self.retry = self.retry.saturating_sub(1);
        if previous == self.state.mode
            && let Some(mover) = navigation.movers.get(&id)
        {
            let changed = self
                .destination
                .is_none_or(|p| p.distance_squared(goal) > 0.0025);
            if self.retry > 0 || (!changed && mover.status == "moving") {
                return;
            }
        }
        navigation.route(id, pos, goal, self.spec.speed, self.spec.radius);
        self.destination = Some(goal);
        self.retry = 6;
    }
}

#[cfg(test)]
mod tests;
