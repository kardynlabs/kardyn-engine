//! Direct bindings for the native controller and orbit camera.
use super::*;

#[derive(Clone, Copy, Debug)]
pub struct MotorInput {
    pub right: f32,
    pub forward: f32,
    pub yaw: Option<f32>,
    pub sprint: bool,
    pub jump: bool,
    pub dodge: bool,
    pub speed: f32,
    pub sprint_speed: f32,
    pub acceleration: f32,
    pub jump_speed: f32,
    pub gravity: Option<f32>,
    pub dodge_speed: f32,
    pub dodge_duration: f32,
    pub dodge_cooldown: f32,
    pub turn_speed: f32,
    pub lock_stop_distance: f32,
    pub step_height: f32,
    pub max_slope_deg: f32,
}

pub struct Motion {
    pub movement: ScriptCharacterMoveResult,
    pub velocity: [f32; 3],
    pub dodging: bool,
}

#[derive(Debug)]
pub struct OrbitInput {
    pub yaw: Option<f32>,
    pub pitch: Option<f32>,
    pub look_x: f32,
    pub look_y: f32,
    pub distance: f32,
    pub height: f32,
    pub radius: f32,
    pub response: f32,
    pub layers: u32,
    pub lock_yaw_offset: f32,
    pub lock_target: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct OrbitView {
    pub yaw: f32,
    pub pitch: f32,
    pub locked: bool,
    pub target_yaw: Option<f32>,
}

fn field<'js, T: rquickjs::FromJs<'js>>(
    opts: &Object<'js>,
    key: &str,
    default: T,
) -> rquickjs::Result<T> {
    Ok(opts.get::<_, Option<T>>(key)?.unwrap_or(default))
}

pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    bridge: &Object<'js>,
    host: Rc<RefCell<dyn ScriptHost>>,
) -> rquickjs::Result<()> {
    let h = host.clone();
    bridge.set(
        "moveThirdPerson",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  name: rquickjs::CString<'js>,
                  o: Object<'js>|
                  -> rquickjs::Result<Value<'js>> {
                let Ok(name_str) = std::str::from_utf8(name.as_bytes()) else {
                    return Ok(Value::new_null(ctx));
                };
                let input = MotorInput {
                    right: field(&o, "right", 0.)?,
                    forward: field(&o, "forward", 0.)?,
                    yaw: o.get("yaw")?,
                    sprint: field(&o, "sprint", false)?,
                    jump: field(&o, "jump", false)?,
                    dodge: field(&o, "dodge", false)?,
                    speed: field(&o, "speed", 4.)?,
                    sprint_speed: field(&o, "sprintSpeed", 7.)?,
                    acceleration: field(&o, "acceleration", 32.)?,
                    jump_speed: field(&o, "jumpSpeed", 6.)?,
                    gravity: o.get("gravity")?,
                    dodge_speed: field(&o, "dodgeSpeed", 10.)?,
                    dodge_duration: field(&o, "dodgeDuration", 0.18)?,
                    dodge_cooldown: field(&o, "dodgeCooldown", 0.6)?,
                    turn_speed: field(&o, "turnSpeed", 12.)?,
                    lock_stop_distance: field(&o, "lockStopDistance", 0.)?,
                    step_height: field(&o, "stepHeight", default_step_height())?,
                    max_slope_deg: field(&o, "maxSlopeDeg", default_max_slope_deg())?,
                };
                let Some(result) = h.borrow_mut().move_third_person(name_str, input) else {
                    return Ok(Value::new_null(ctx));
                };
                let obj = movement_object(&ctx, result.movement)?;
                obj.set("velocity", vec3_to_js(&ctx, result.velocity)?)?;
                obj.set("planarSpeed", result.velocity[0].hypot(result.velocity[2]))?;
                obj.set("dodging", result.dodging)?;
                Ok(obj.into_value())
            },
        )?,
    )?;
    bridge.set(
        "orbitCamera",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  name: rquickjs::CString<'js>,
                  o: Object<'js>|
                  -> rquickjs::Result<Value<'js>> {
                let Ok(name_str) = std::str::from_utf8(name.as_bytes()) else {
                    return Ok(Value::new_null(ctx));
                };
                let input = OrbitInput {
                    yaw: o.get("yaw")?,
                    pitch: o.get("pitch")?,
                    look_x: field(&o, "lookX", 0.)?,
                    look_y: field(&o, "lookY", 0.)?,
                    distance: field(&o, "distance", 4.5)?,
                    height: field(&o, "height", 0.55)?,
                    radius: field(&o, "radius", 0.22)?,
                    response: field(&o, "response", 14.)?,
                    layers: field(&o, "layers", u32::MAX)?,
                    lock_yaw_offset: field(&o, "lockYawOffset", 0.)?,
                    lock_target: o.get("lockTarget")?,
                };
                let Some(view) = host.borrow_mut().orbit_camera(name_str, input) else {
                    return Ok(Value::new_null(ctx));
                };
                let obj = Object::new(ctx)?;
                obj.set("yaw", view.yaw)?;
                obj.set("pitch", view.pitch)?;
                obj.set("locked", view.locked)?;
                if let Some(yaw) = view.target_yaw {
                    obj.set("targetYaw", yaw)?;
                }
                Ok(obj.into_value())
            },
        )?,
    )?;
    Ok(())
}

pub(super) fn movement_object<'js>(
    ctx: &Ctx<'js>,
    r: ScriptCharacterMoveResult,
) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("position", vec3_to_js(ctx, r.position)?)?;
    if let Some(height) = r.capsule_half_height {
        obj.set("capsuleHalfHeight", height as f64)?;
    }
    obj.set("grounded", r.grounded)?;
    obj.set("hitWall", r.hit_wall)?;
    obj.set("hitCeiling", r.hit_ceiling)?;
    obj.set("groundNormal", vec3_to_js(ctx, r.ground_normal)?)?;
    Ok(obj)
}
