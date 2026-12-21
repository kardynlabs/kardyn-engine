//! Use incoming velocities before the contact solver applies its response.
use super::*;
use kardyn_core::impacts::{Impact, ImpactSpec, ImpactWatch};

impl SimCore {
    pub(super) fn watch_impacts(&mut self, name: &str, spec: ImpactSpec) -> bool {
        let Some(&idx) = self.name_to_idx.get(name) else {
            return false;
        };
        let actor = &self.entities[idx];
        if !spec.min_speed.is_finite()
            || spec.min_speed <= 0.
            || spec.recovery_ticks == 0
            || actor.collider.as_ref().is_none_or(|c| c.is_sensor)
            || actor.body_type.is_none()
            || spec.parameter.as_ref().is_some_and(|key| {
                !matches!(
                    actor
                        .animation
                        .as_ref()
                        .and_then(|a| a.machine.as_ref())
                        .and_then(|m| m.parameters.get(key)),
                    Some(Parameter::Flag(_))
                )
            })
        {
            return false;
        }
        self.stop_impacts(name);
        if let Some(key) = spec.parameter.as_ref() {
            self.set_animation_parameter(name, key, Parameter::Flag(false));
        }
        self.impacts.insert(
            name.into(),
            ImpactWatch {
                spec,
                current: None,
            },
        );
        true
    }

    pub(super) fn stop_impacts(&mut self, name: &str) -> bool {
        let Some(watch) = self.impacts.remove(name) else {
            return false;
        };
        if let Some(key) = &watch.spec.parameter {
            self.set_animation_parameter(name, key, Parameter::Flag(false));
        }
        true
    }

    pub(super) fn capture_impact_velocities(&mut self) {
        self.incoming.clear();
        if self.impacts.is_empty() {
            return;
        }
        for actor in &self.entities {
            if matches!(
                actor.body_type,
                Some(BodyType::Dynamic | BodyType::Kinematic)
            ) && let Some(body) = self.physics.body_state(actor.id)
            {
                self.incoming.insert(actor.id, body.linear_velocity);
            }
        }
    }

    pub(super) fn react_to_impacts(&mut self, contacts: &[CollisionEvent]) {
        if self.impacts.is_empty() {
            return;
        }
        for watch in self.impacts.values_mut() {
            if let Some(hit) = &mut watch.current {
                hit.remaining_ticks -= 1;
                if hit.remaining_ticks == 0 {
                    watch.current = None;
                }
            }
        }
        let velocity = |id: &EntityId| self.incoming.get(id).copied().unwrap_or_default();
        for event in contacts.iter().filter(|e| !e.is_sensor) {
            let Some(normal) = Vec3::from(event.normal).try_normalize() else {
                continue;
            };
            let speed = (velocity(&event.entity_a) - velocity(&event.entity_b)).dot(normal);
            if !speed.is_finite() || !event.point.iter().all(|v| v.is_finite()) {
                continue;
            }
            for (actor, other, direction) in [
                (&event.name_a, &event.name_b, -normal),
                (&event.name_b, &event.name_a, normal),
            ] {
                let Some(watch) = self.impacts.get_mut(actor) else {
                    continue;
                };
                if speed < watch.spec.min_speed {
                    continue;
                }
                if let Some(hit) = &watch.current
                    && hit.tick == event.tick
                    && (hit.speed > speed || (hit.speed == speed && hit.other <= *other))
                {
                    continue;
                }
                watch.current = Some(Impact {
                    tick: event.tick,
                    other: other.clone(),
                    speed,
                    normal: direction.to_array(),
                    point: event.point,
                    remaining_ticks: watch.spec.recovery_ticks,
                });
            }
        }
        for (name, watch) in &self.impacts {
            if let Some(key) = &watch.spec.parameter
                && let Some(&idx) = self.name_to_idx.get(name)
                && let Some(machine) = self.entities[idx]
                    .animation
                    .as_mut()
                    .and_then(|a| a.machine.as_mut())
            {
                machine.set(key, Parameter::Flag(watch.current.is_some()));
            }
        }
    }
}

impl Simulation {
    pub fn watch_impacts(&mut self, name: &str, spec: ImpactSpec) -> bool {
        self.core.borrow_mut().watch_impacts(name, spec)
    }
    pub fn stop_impacts(&mut self, name: &str) -> bool {
        self.core.borrow_mut().stop_impacts(name)
    }
    pub fn impact(&self, name: &str) -> Option<Impact> {
        self.core.borrow().impacts.get(name)?.current.clone()
    }
}
