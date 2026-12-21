//! Direct QuickJS bindings for scene-local reusable entity pools (`world.pools`).

use super::*;
use kardyn_core::pool::{PoolAcquireSpec, PoolSpec, PoolStats};

/// Host operation dispatched by `world.pools`.
pub enum Op<'a> {
    Create {
        id: String,
        spec: Box<PoolSpec>,
    },
    Acquire {
        pool: &'a str,
        overrides: PoolAcquireSpec,
    },
    Release {
        entity: &'a str,
    },
    ReleaseAll {
        pool: &'a str,
    },
    Destroy {
        pool: &'a str,
    },
    IsActive {
        entity: &'a str,
    },
    PoolOf {
        entity: &'a str,
    },
    Stats {
        pool: &'a str,
    },
    List,
}

/// Host reply returned for a `world.pools` operation.
#[derive(Default)]
pub enum Reply {
    Success(bool),
    Entity(Option<String>),
    PoolName(Option<String>),
    Count(u32),
    Stats(Option<PoolStats>),
    Names(Vec<String>),
    #[default]
    Unavailable,
}

fn as_cstr<'js>(ctx: &Ctx<'js>, val: Value<'js>) -> Option<rquickjs::CString<'js>> {
    if !val.is_string() {
        return None;
    }
    rquickjs::FromJs::from_js(ctx, val).ok()
}

fn has_non_finite_or_deep(val: &Value<'_>, depth: u8) -> bool {
    if depth > 8 {
        return true;
    }
    if let Some(n) = val.as_number() {
        return !n.is_finite();
    }
    if let Some(arr) = val.as_array() {
        for i in 0..arr.len() {
            let Ok(item) = arr.get::<Value<'_>>(i) else {
                return true;
            };
            if has_non_finite_or_deep(&item, depth + 1) {
                return true;
            }
        }
        return false;
    }
    if val.is_object() && !val.is_null() && !val.is_function() {
        let Some(obj) = val.as_object() else {
            return true;
        };
        for prop in obj.props::<Value<'_>, Value<'_>>() {
            let Ok((_, v)) = prop else {
                return true;
            };
            if has_non_finite_or_deep(&v, depth + 1) {
                return true;
            }
        }
    }
    false
}

fn parse_u32_exact(val: &Value<'_>) -> Option<u32> {
    let n = val.as_number()?;
    (n.is_finite() && (0.0..=u32::MAX as f64).contains(&n) && n.fract() == 0.0).then_some(n as u32)
}

fn parse_acquire_overrides(val: Option<Value<'_>>) -> Option<PoolAcquireSpec> {
    let mut spec = PoolAcquireSpec::default();
    let Some(v) = val else {
        return Some(spec);
    };
    if v.is_undefined() || v.is_null() {
        return Some(spec);
    }
    if !v.is_object() || v.is_array() || v.is_function() {
        return None;
    }
    let obj = v.as_object()?;
    for entry in obj.props::<String, Value<'_>>() {
        let (key, val) = entry.ok()?;
        let key = key.as_str();
        if val.is_undefined() {
            continue;
        }
        match key {
            "position" => spec.position = Some(js_val_to_vec3(&val)?),
            "rotationDeg" => spec.rotation_deg = Some(js_val_to_vec3(&val)?),
            "scale" => spec.scale = Some(js_val_to_vec3(&val)?),
            "linearVelocity" => spec.linear_velocity = Some(js_val_to_vec3(&val)?),
            "angularVelocity" => spec.angular_velocity = Some(js_val_to_vec3(&val)?),
            "color" => spec.color = Some(js_val_to_vec4(&val)?),
            "emissive" => spec.emissive = Some(js_val_to_vec3(&val)?),
            "health" => {
                if val.is_null() {
                    spec.health = Some(None);
                } else {
                    spec.health = Some(Some(parse_u32_exact(&val)?));
                }
            }
            "parent" => {
                if val.is_null() {
                    spec.parent = Some(None);
                } else {
                    let s = val.as_string()?.to_string().ok()?;
                    spec.parent = Some(Some(s));
                }
            }
            "parentBone" => {
                if val.is_null() {
                    spec.parent_bone = Some(None);
                } else {
                    let s = val.as_string()?.to_string().ok()?;
                    spec.parent_bone = Some(Some(s));
                }
            }
            _ => return None,
        }
    }
    Some(spec)
}

pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    bridge: &Object<'js>,
    host: Rc<RefCell<dyn ScriptHost>>,
) -> rquickjs::Result<()> {
    let pools = Object::new(ctx.clone())?;

    {
        let h = host.clone();
        pools.set(
            "create",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, id_val: Value<'js>, spec_val: Value<'js>| -> bool {
                    let Some(id_cstr) = as_cstr(&ctx, id_val) else {
                        return false;
                    };
                    let Ok(id) = std::str::from_utf8(id_cstr.as_bytes()) else {
                        return false;
                    };
                    if !spec_val.is_object()
                        || spec_val.is_null()
                        || spec_val.is_array()
                        || spec_val.is_function()
                    {
                        return false;
                    }
                    if has_non_finite_or_deep(&spec_val, 0) {
                        return false;
                    }
                    let Ok(Some(json_js)) = ctx.json_stringify(spec_val) else {
                        return false;
                    };
                    let Ok(json) = json_js.to_string() else {
                        return false;
                    };
                    let Ok(spec) = serde_json::from_str::<PoolSpec>(&json) else {
                        return false;
                    };
                    matches!(
                        h.borrow_mut().pool(Op::Create {
                            id: id.to_owned(),
                            spec: Box::new(spec),
                        }),
                        Reply::Success(true)
                    )
                },
            )?,
        )?;
    }

    {
        let h = host.clone();
        pools.set(
            "acquire",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      pool_val: Value<'js>,
                      overrides_val: rquickjs::function::Opt<Value<'js>>|
                      -> rquickjs::Result<Value<'js>> {
                    let Some(pool_cstr) = as_cstr(&ctx, pool_val) else {
                        return Ok(Value::new_null(ctx));
                    };
                    let Ok(pool) = std::str::from_utf8(pool_cstr.as_bytes()) else {
                        return Ok(Value::new_null(ctx));
                    };
                    let Some(overrides) = parse_acquire_overrides(overrides_val.0) else {
                        return Ok(Value::new_null(ctx));
                    };
                    match h.borrow_mut().pool(Op::Acquire { pool, overrides }) {
                        Reply::Entity(Some(name)) => {
                            Ok(rquickjs::String::from_str(ctx, &name)?.into_value())
                        }
                        _ => Ok(Value::new_null(ctx)),
                    }
                },
            )?,
        )?;
    }

    {
        let h = host.clone();
        pools.set(
            "release",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, entity_val: Value<'js>| -> bool {
                    let Some(entity_cstr) = as_cstr(&ctx, entity_val) else {
                        return false;
                    };
                    let Ok(entity) = std::str::from_utf8(entity_cstr.as_bytes()) else {
                        return false;
                    };
                    matches!(
                        h.borrow_mut().pool(Op::Release { entity }),
                        Reply::Success(true)
                    )
                },
            )?,
        )?;
    }

    {
        let h = host.clone();
        pools.set(
            "releaseAll",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, pool_val: Value<'js>| -> u32 {
                    let Some(pool_cstr) = as_cstr(&ctx, pool_val) else {
                        return 0;
                    };
                    let Ok(pool) = std::str::from_utf8(pool_cstr.as_bytes()) else {
                        return 0;
                    };
                    match h.borrow_mut().pool(Op::ReleaseAll { pool }) {
                        Reply::Count(n) => n,
                        _ => 0,
                    }
                },
            )?,
        )?;
    }

    {
        let h = host.clone();
        pools.set(
            "destroy",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, pool_val: Value<'js>| -> bool {
                    let Some(pool_cstr) = as_cstr(&ctx, pool_val) else {
                        return false;
                    };
                    let Ok(pool) = std::str::from_utf8(pool_cstr.as_bytes()) else {
                        return false;
                    };
                    matches!(
                        h.borrow_mut().pool(Op::Destroy { pool }),
                        Reply::Success(true)
                    )
                },
            )?,
        )?;
    }

    {
        let h = host.clone();
        pools.set(
            "isActive",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, entity_val: Value<'js>| -> bool {
                    let Some(entity_cstr) = as_cstr(&ctx, entity_val) else {
                        return false;
                    };
                    let Ok(entity) = std::str::from_utf8(entity_cstr.as_bytes()) else {
                        return false;
                    };
                    matches!(
                        h.borrow_mut().pool(Op::IsActive { entity }),
                        Reply::Success(true)
                    )
                },
            )?,
        )?;
    }

    {
        let h = host.clone();
        pools.set(
            "poolOf",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, entity_val: Value<'js>| -> rquickjs::Result<Value<'js>> {
                    let Some(entity_cstr) = as_cstr(&ctx, entity_val) else {
                        return Ok(Value::new_null(ctx));
                    };
                    let Ok(entity) = std::str::from_utf8(entity_cstr.as_bytes()) else {
                        return Ok(Value::new_null(ctx));
                    };
                    match h.borrow_mut().pool(Op::PoolOf { entity }) {
                        Reply::PoolName(Some(pool)) => {
                            Ok(rquickjs::String::from_str(ctx, &pool)?.into_value())
                        }
                        _ => Ok(Value::new_null(ctx)),
                    }
                },
            )?,
        )?;
    }

    {
        let h = host.clone();
        pools.set(
            "stats",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, pool_val: Value<'js>| -> rquickjs::Result<Value<'js>> {
                    let Some(pool_cstr) = as_cstr(&ctx, pool_val) else {
                        return Ok(Value::new_null(ctx));
                    };
                    let Ok(pool) = std::str::from_utf8(pool_cstr.as_bytes()) else {
                        return Ok(Value::new_null(ctx));
                    };
                    let Reply::Stats(Some(stats)) = h.borrow_mut().pool(Op::Stats { pool }) else {
                        return Ok(Value::new_null(ctx));
                    };
                    let obj = Object::new(ctx.clone())?;
                    obj.set("capacity", stats.capacity)?;
                    obj.set("active", stats.active)?;
                    obj.set("available", stats.available)?;
                    obj.set("peakActive", stats.peak_active)?;
                    obj.set("acquires", stats.acquires as f64)?;
                    obj.set("releases", stats.releases as f64)?;
                    obj.set("reused", stats.reused as f64)?;
                    Ok(obj.into_value())
                },
            )?,
        )?;
    }

    {
        pools.set(
            "list",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>| -> rquickjs::Result<rquickjs::Array<'js>> {
                    let arr = rquickjs::Array::new(ctx.clone())?;
                    if let Reply::Names(names) = host.borrow_mut().pool(Op::List) {
                        for (i, name) in names.iter().enumerate() {
                            arr.set(i, name.as_str())?;
                        }
                    }
                    Ok(arr)
                },
            )?,
        )?;
    }

    bridge.set("pools", pools)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct PoolMockHost {
        created: Vec<(String, PoolSpec)>,
        last_overrides: Option<PoolAcquireSpec>,
        assertion_failure: Option<String>,
    }

    impl ScriptHost for PoolMockHost {
        fn tick(&self) -> u64 {
            1
        }
        fn dt(&self) -> f32 {
            1.0 / 60.0
        }
        fn elapsed_secs(&self) -> f64 {
            1.0 / 60.0
        }
        fn get_entity(&self, _: &str) -> Option<ScriptEntityView> {
            None
        }
        fn list_entities(&self) -> Vec<ScriptEntityView> {
            Vec::new()
        }
        fn set_position(&mut self, _: &str, _: [f32; 3]) -> bool {
            false
        }
        fn set_velocity(&mut self, _: &str, _: [f32; 3]) -> bool {
            false
        }
        fn apply_impulse(&mut self, _: &str, _: [f32; 3]) -> bool {
            false
        }
        fn raycast(&self, _: [f32; 3], _: [f32; 3], _: f32, _: Option<&str>) -> Option<RaycastHit> {
            None
        }
        fn next_rand(&mut self) -> f32 {
            0.5
        }
        fn log(&mut self, _: String) {}
        fn record_assertion_failure(&mut self, message: String) {
            if self.assertion_failure.is_none() {
                self.assertion_failure = Some(message);
            }
        }
        fn take_assertion_failure(&mut self) -> Option<String> {
            self.assertion_failure.take()
        }
        fn pool(&mut self, op: Op<'_>) -> Reply {
            match op {
                Op::Create { id, spec } => {
                    self.created.push((id, *spec));
                    Reply::Success(true)
                }
                Op::Acquire { pool, overrides } => {
                    self.last_overrides = Some(overrides);
                    Reply::Entity((pool == "shots").then(|| "shots#0v1".into()))
                }
                Op::Release { entity } => Reply::Success(entity == "shots#0v1"),
                Op::ReleaseAll { pool } => Reply::Count(u32::from(pool == "shots") * 2),
                Op::Destroy { pool } => Reply::Success(pool == "shots"),
                Op::IsActive { entity } => Reply::Success(entity == "shots#0v1"),
                Op::PoolOf { entity } => {
                    Reply::PoolName((entity == "shots#0v1").then(|| "shots".into()))
                }
                Op::Stats { pool } => Reply::Stats((pool == "shots").then_some(PoolStats {
                    capacity: 4,
                    active: 1,
                    available: 3,
                    peak_active: 2,
                    acquires: 5,
                    releases: 4,
                    reused: 1,
                })),
                Op::List => Reply::Names(vec!["shots".into()]),
            }
        }
    }

    #[test]
    fn pool_bridge_enforces_strict_types_nulls_and_override_parsing() {
        let host = Rc::new(RefCell::new(PoolMockHost::default()));
        let mut rt = ScriptRuntime::new(host.clone()).unwrap();
        rt.load_source(
            "pool_bridge.ts",
            r#"
            export function onInit(w: any): void {
                w.assert(w.pools.create("shots", { capacity: 4, template: { radius: 0.25 } }), "create");
                w.assert(!w.pools.create("bad", { capacity: 4, template: { radius: NaN } }), "reject NaN");
                w.assert(!w.pools.create("bad", { capacity: 4, template: { radius: Infinity } }), "reject Inf");
                w.assert(!w.pools.create(42, { capacity: 1 }), "reject non-string id");
                w.assert(w.pools.acquire("missing") === null, "strict null on miss");
                w.assert(w.pools.acquire("shots", { unknownField: 1 }) === null, "reject unknown override");
                w.assert(w.pools.acquire("shots", { health: 1.5 }) === null, "reject fractional health");
                w.assert(w.pools.acquire("shots", { position: [1, 2, 3], health: 7, parent: null }) === "shots#0v1", "acquire with overrides");
                w.assert(w.pools.isActive("shots#0v1") === true, "isActive");
                w.assert(w.pools.isActive(null) === false, "isActive null safe");
                w.assert(w.pools.poolOf("shots#0v1") === "shots", "poolOf");
                w.assert(w.pools.poolOf("other") === null, "poolOf miss null");
                const st = w.pools.stats("shots");
                w.assert(st !== null && st.capacity === 4 && st.peakActive === 2 && st.reused === 1, "stats shape");
                w.assert(w.pools.stats("missing") === null, "stats miss null");
                w.assert(w.pools.list().join(",") === "shots", "list");
                w.assert(w.pools.release("shots#0v1") === true, "release");
                w.assert(w.pools.release(undefined) === false, "release undefined safe");
                w.assert(w.pools.releaseAll("shots") === 2, "releaseAll");
                w.assert(w.pools.destroy("shots") === true, "destroy");
            }
            "#,
        )
        .unwrap();
        rt.call_init().unwrap();
        let h = host.borrow();
        assert_eq!(h.created.len(), 1);
        assert_eq!(h.created[0].0, "shots");
        let ov = h.last_overrides.as_ref().unwrap();
        assert_eq!(ov.position, Some([1.0, 2.0, 3.0]));
        assert_eq!(ov.health, Some(Some(7)));
        assert_eq!(ov.parent, Some(None));
    }
}
