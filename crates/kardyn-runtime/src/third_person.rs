//! Fixed-tick movement and a separate Y-up camera rig. Neither owns input bindings.
use super::*;
use kardyn_script::third_person::{Motion, MotorInput, OrbitInput, OrbitView};

#[derive(Default)]
pub(super) struct Controls {
    motors: BTreeMap<EntityId, Motor>,
    orbit: Option<Orbit>,
}

#[derive(Default, Clone, Copy)]
struct Motor {
    tick: u64,
    horizontal: Vec3,
    vertical: f32,
    jump_held: bool,
    dodge_held: bool,
    dash: Vec3,
    remaining: f32,
    cooldown: f32,
}

struct Orbit {
    tick: u64,
    subject: EntityId,
    view: OrbitView,
    goal_yaw: f32,
    target_distance: Option<f32>,
    goal_pitch: f32,
    arm: f32,
    input: OrbitInput,
}

impl Controls {
    pub fn forget(&mut self, id: EntityId) {
        self.motors.remove(&id);
        if self.orbit.as_ref().is_some_and(|rig| rig.subject == id) {
            self.orbit = None;
        }
    }

    pub fn reset_motor(&mut self, id: EntityId) {
        if let Some(motor) = self.motors.get_mut(&id) {
            // Teleports cancel motion but preserve input edges and the per-tick guard.
            *motor = Motor {
                tick: motor.tick,
                jump_held: motor.jump_held,
                dodge_held: motor.dodge_held,
                ..Default::default()
            };
        }
    }

    pub fn reset_camera(&mut self) {
        self.orbit = None;
    }
}

fn wrap(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    if angle.abs() <= PI {
        angle
    } else {
        (angle + PI).rem_euclid(TAU) - PI
    }
}

fn heading(v: Vec3) -> f32 {
    v.x.atan2(-v.z)
}

fn forward(yaw: f32) -> Vec3 {
    Vec3::new(yaw.sin(), 0., -yaw.cos())
}

fn response(rate: f32, dt: f32) -> f32 {
    if rate == 0. {
        1.
    } else {
        1. - (-rate * dt).exp()
    }
}

impl SimCore {
    fn subject_position(&self, id: EntityId) -> Option<Vec3> {
        let rec = &self.entities[*self.id_to_idx.get(&id)?];
        Some(
            self.physics
                .body_state(id)
                .map_or(rec.static_pos, |s| s.position),
        )
    }

    pub(super) fn aim_orbit(&mut self, name: &str, input: OrbitInput) -> Option<OrbitView> {
        if self.physics.mode() != PhysicsMode::Mode3D
            || !(0.05..=10000.).contains(&input.distance)
            || !(0.001..=100.).contains(&input.radius)
            || !(0.0..=1000.).contains(&input.response)
            || input.height.abs() > 10000.
            || ![
                input.look_x,
                input.look_y,
                input.lock_yaw_offset,
                input.height,
                input.yaw.unwrap_or_default(),
                input.pitch.unwrap_or_default(),
            ]
            .iter()
            .all(|v| v.is_finite())
        {
            return None;
        }
        let id = self.entities[*self.name_to_idx.get(name)?].id;
        let pivot = self.subject_position(id)? + Vec3::Y * input.height;
        let tick = self.clock.tick();
        let previous = self.controls.orbit.as_ref().filter(|r| r.subject == id);
        let target = input
            .lock_target
            .as_ref()
            .and_then(|n| self.name_to_idx.get(n))
            .map(|&idx| self.entities[idx].id)
            .filter(|&other| other != id)
            .and_then(|other| self.subject_position(other))
            .map(|pos| pos - pivot)
            .filter(|v| v.x * v.x + v.z * v.z > 1e-6);
        let (yaw, pitch) = if let Some(delta) = target {
            (
                heading(delta) + wrap(input.lock_yaw_offset),
                (-delta.y).atan2(delta.x.hypot(delta.z)),
            )
        } else {
            let yaw = input
                .yaw
                .unwrap_or_else(|| previous.map_or(0., |r| r.goal_yaw));
            let pitch = input
                .pitch
                .unwrap_or_else(|| previous.map_or(0.25, |r| r.goal_pitch));
            (wrap(yaw) + wrap(input.look_x), pitch + input.look_y)
        };
        let goal_yaw = wrap(yaw);
        let goal_pitch = pitch.clamp(-1.45, 1.45);
        let mut view = OrbitView {
            yaw: goal_yaw,
            pitch: goal_pitch,
            locked: target.is_some(),
            target_yaw: target.map(heading),
        };
        let mut arm = input.distance;
        if let Some(old) = previous {
            let t = response(input.response, self.clock.fixed_dt());
            view.yaw = wrap(old.view.yaw + wrap(goal_yaw - old.view.yaw) * t);
            view.pitch = old.view.pitch + (goal_pitch - old.view.pitch) * t;
            arm = old.arm + (input.distance - old.arm) * t;
        }
        self.controls.orbit = Some(Orbit {
            tick,
            subject: id,
            view,
            goal_yaw,
            target_distance: target.map(|v| v.x.hypot(v.z)),
            goal_pitch,
            arm,
            input,
        });
        Some(view)
    }

    // Resolve once after physics so motion this tick never leaves the camera one step behind.
    pub(super) fn place_orbit(&mut self) -> bool {
        let Some(rig) = self
            .controls
            .orbit
            .as_ref()
            .filter(|r| r.tick == self.clock.tick())
        else {
            return false;
        };
        let Some(pos) = self.subject_position(rig.subject) else {
            return false;
        };
        let pivot = pos + Vec3::Y * rig.input.height;
        let toward = forward(rig.view.yaw) * rig.view.pitch.cos() - Vec3::Y * rig.view.pitch.sin();
        let fraction = self
            .physics
            .sweep_sphere(
                pivot,
                -toward * rig.arm,
                rig.input.radius,
                Some(rig.subject),
                rig.input.layers,
            )
            .unwrap_or(0.);
        // Retract immediately. The next tick eases back out from this actual length.
        let arm = if fraction < 1. {
            (rig.arm * fraction - 0.01).max(0.)
        } else {
            rig.arm
        };
        let eye = pivot - toward * arm;
        self.camera.position = eye.to_array();
        self.camera.target = if arm < 0.01 {
            (eye + toward).to_array()
        } else {
            pivot.to_array()
        };
        self.camera.up = Vec3::Y.to_array();
        if let Some(rig) = &mut self.controls.orbit {
            rig.arm = arm;
        }
        true
    }

    pub(super) fn drive(&mut self, name: &str, input: MotorInput) -> Option<Motion> {
        let rec = &self.entities[*self.name_to_idx.get(name)?];
        let gravity = input
            .gravity
            .unwrap_or_else(|| (-self.scene.scene.gravity[1]).max(0.));
        if self.physics.mode() != PhysicsMode::Mode3D
            || self.navigation.npc_state(rec.id).is_some()
            || rec.body_type != Some(BodyType::Kinematic)
            || rec.parent.is_some()
            || rec.collider.as_ref().is_none_or(|c| c.is_sensor)
            || !input.forward.is_finite()
            || !input.right.is_finite()
            || input.yaw.is_some_and(|a| !a.is_finite())
            || ![
                input.speed,
                input.sprint_speed,
                input.acceleration,
                input.jump_speed,
                gravity,
                input.turn_speed,
                input.lock_stop_distance,
                input.dodge_speed,
                input.dodge_duration,
                input.dodge_cooldown,
                input.step_height,
            ]
            .iter()
            .all(|v| (0.0..=10000.).contains(v))
            || !(0.0..=89.).contains(&input.max_slope_deg)
        {
            return None;
        }
        let id = rec.id;
        let body = self.physics.body_state(id)?;
        let dt = self.clock.fixed_dt();
        let tick = self.clock.tick();
        let mut motor = self.controls.motors.get(&id).copied().unwrap_or_default();
        if tick == 0 || motor.tick == tick || self.is_paused() {
            return None;
        }
        let rig = self.controls.orbit.as_ref().filter(|rig| rig.tick == tick);
        let yaw = input.yaw.unwrap_or_else(|| {
            rig.map_or_else(
                || {
                    let dir = Vec3::from(self.camera.target) - Vec3::from(self.camera.position);
                    if dir.x == 0. && dir.z == 0. {
                        0.
                    } else {
                        heading(dir)
                    }
                },
                |rig| rig.view.yaw,
            )
        });
        let subject_rig = rig.filter(|r| r.subject == id);
        let lock_distance = subject_rig.and_then(|r| r.target_distance);
        let lock_facing = subject_rig.and_then(|r| r.view.target_yaw).map(forward);
        let front = forward(yaw);
        let wish = (front * input.forward.clamp(-1., 1.)
            + front.cross(Vec3::Y) * input.right.clamp(-1., 1.))
        .clamp_length_max(1.);
        let opts = CharacterMoveOptionsSpec {
            step_height: input.step_height,
            max_slope_deg: input.max_slope_deg,
            ..Default::default()
        };
        let jump = input.jump && !motor.jump_held && input.jump_speed > 0.;
        let dodge = input.dodge
            && !motor.dodge_held
            && motor.cooldown <= 0.
            && input.dodge_duration > 0.
            && input.dodge_speed > 0.;
        motor.jump_held = input.jump;
        motor.dodge_held = input.dodge;
        motor.tick = tick;
        if (jump || dodge)
            && motor.remaining <= 0.
            && motor.vertical <= 0.
            && self.move_character(name, [0.; 3], opts)?.grounded
        {
            if jump {
                motor.vertical = input.jump_speed;
            } else {
                motor.dash = wish.normalize_or(front) * input.dodge_speed;
                motor.remaining = input.dodge_duration;
                motor.cooldown = input.dodge_cooldown;
            }
        }
        let dodging = motor.remaining > 0.;
        let goal = wish
            * if input.sprint {
                input.sprint_speed
            } else {
                input.speed
            };
        let mut planar = if dodging {
            motor.horizontal = Vec3::ZERO;
            motor.dash * motor.remaining.min(dt)
        } else {
            motor.horizontal += (goal - motor.horizontal).clamp_length_max(input.acceleration * dt);
            motor.horizontal * dt
        };
        // Limit only inward travel. The character can still circle or back away
        // without hitting an artificial wall or storing up forward velocity.
        if input.lock_stop_distance > 0.
            && let (Some(toward), Some(distance)) = (lock_facing, lock_distance)
        {
            let available = (distance - input.lock_stop_distance).max(0.);
            let excess = planar.dot(toward) - available;
            if excess > 0. {
                planar -= toward * excess;
                motor.horizontal -= toward * motor.horizontal.dot(toward).max(0.);
            }
        }
        motor.remaining = (motor.remaining - dt).max(0.);
        motor.cooldown = (motor.cooldown - dt).max(0.);
        motor.vertical = (motor.vertical - gravity * dt).max(-10000.);
        let delta = planar + Vec3::Y * motor.vertical * dt;
        let movement = self.move_character(name, delta.to_array(), opts)?;
        let velocity = (Vec3::from(movement.position) - body.position) / dt;
        if (movement.grounded && motor.vertical < 0.)
            || (movement.hit_ceiling && motor.vertical > 0.)
        {
            motor.vertical = 0.;
        }
        if movement.hit_wall {
            motor.remaining = 0.;
            motor.horizontal =
                Vec3::new(velocity.x, 0., velocity.z).clamp_length_max(motor.horizontal.length());
        }
        let facing = lock_facing.unwrap_or(planar);
        if input.turn_speed > 0. && facing.length_squared() > 1e-10 {
            let current = heading(body.rotation * Vec3::NEG_Z);
            let limit = input.turn_speed * dt;
            let next = current + wrap(heading(facing) - current).clamp(-limit, limit);
            self.set_rotation_deg(name, [0., -next.to_degrees(), 0.]);
        }
        self.controls.motors.insert(id, motor);
        Some(Motion {
            movement,
            velocity: velocity.to_array(),
            dodging,
        })
    }
}

#[cfg(test)]
mod tests;
