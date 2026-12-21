//! Native contact and health bindings.
use super::*;
use kardyn_core::combat::MeleeHit;

pub struct Status {
    pub health: Option<u32>,
    pub phase: &'static str,
    pub hits: Vec<MeleeHit>,
}

fn points(value: Value<'_>) -> Option<u32> {
    let n = value.as_number()?;
    ((0.0..=u32::MAX as f64).contains(&n) && n.fract() == 0.).then_some(n as u32)
}

pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    bridge: &Object<'js>,
    host: Rc<RefCell<dyn ScriptHost>>,
) -> rquickjs::Result<()> {
    let h = host.clone();
    bridge.set(
        "_interactionTarget",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String, json: String| -> rquickjs::Result<Value<'js>> {
                match serde_json::from_str(&json)
                    .ok()
                    .and_then(|arc| h.borrow().interaction_target(&name, arc))
                {
                    Some(target) => Ok(rquickjs::String::from_str(ctx, &target)?.into_value()),
                    None => Ok(Value::new_null(ctx)),
                }
            },
        )?,
    )?;
    let h = host.clone();
    bridge.set(
        "_startMelee",
        Function::new(ctx.clone(), move |name: String, json: String| {
            serde_json::from_str(&json).is_ok_and(|spec| h.borrow_mut().start_melee(&name, spec))
        })?,
    )?;
    let h = host.clone();
    bridge.set(
        "setHealth",
        Function::new(ctx.clone(), move |name: String, v: Value<'js>| {
            points(v).is_some_and(|hp| h.borrow_mut().set_health(&name, hp))
        })?,
    )?;
    let h = host.clone();
    bridge.set(
        "damage",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String, v: Value<'js>| match points(v)
                .and_then(|n| h.borrow_mut().damage(&name, n))
            {
                Some(amount) => Value::new_float(ctx, amount as f64),
                None => Value::new_null(ctx),
            },
        )?,
    )?;
    bridge.set(
        "combatState",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Value<'js>> {
                let Some(state) = host.borrow().combat_state(&name) else {
                    return Ok(Value::new_null(ctx));
                };
                let obj = Object::new(ctx.clone())?;
                obj.set(
                    "health",
                    state.health.map_or_else(
                        || Value::new_null(ctx.clone()),
                        |n| Value::new_float(ctx.clone(), n as f64),
                    ),
                )?;
                obj.set("phase", state.phase)?;
                let hits = rquickjs::Array::new(ctx.clone())?;
                for (i, hit) in state.hits.into_iter().enumerate() {
                    let result = Object::new(ctx.clone())?;
                    result.set("target", hit.target)?;
                    result.set("damage", hit.damage)?;
                    result.set("remaining", hit.remaining)?;
                    hits.set(i, result)?;
                }
                obj.set("hits", hits)?;
                Ok(obj.into_value())
            },
        )?,
    )?;
    Ok(())
}
