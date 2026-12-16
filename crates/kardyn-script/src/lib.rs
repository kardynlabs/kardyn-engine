//! Embedded QuickJS-ng (`rquickjs`) runtime and TypeScript gameplay host.

pub mod transpile;

use kardyn_core::{CollisionEvent, RaycastHit};
use rquickjs::{CatchResultExt, Context, Ctx, Function, Module, Object, Runtime, Value};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use thiserror::Error;

pub use transpile::transpile_typescript;

#[derive(Debug, Error)]
pub enum ScriptError {
    #[error("failed to read script {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("TypeScript transpile error: {0}")]
    Transpile(String),
    #[error("QuickJS runtime error: {0}")]
    Runtime(String),
    #[error("script assertion failed: {0}")]
    AssertionFailed(String),
}

/// Entity state exposed to scripts through the coarse `world` API.
#[derive(Debug, Clone)]
pub struct ScriptEntityView {
    pub name: String,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
}

/// Host interface implemented by the simulation runtime and called by JS scripts.
pub trait ScriptHost {
    fn tick(&self) -> u64;
    fn dt(&self) -> f32;
    fn elapsed_secs(&self) -> f64;
    fn get_entity(&self, name: &str) -> Option<ScriptEntityView>;
    fn list_entities(&self) -> Vec<ScriptEntityView>;
    fn set_position(&mut self, name: &str, pos: [f32; 3]);
    fn set_velocity(&mut self, name: &str, vel: [f32; 3]);
    fn apply_impulse(&mut self, name: &str, impulse: [f32; 3]);
    fn raycast(&self, origin: [f32; 3], dir: [f32; 3], max_distance: f32) -> Option<RaycastHit>;
    fn next_rand(&mut self) -> f32;
    fn log(&mut self, message: String);
    fn record_assertion_failure(&mut self, message: String);
    fn take_assertion_failure(&mut self) -> Option<String>;
}

/// Embedded QuickJS-ng host managing loaded TypeScript gameplay scripts.
pub struct ScriptRuntime {
    _runtime: Runtime,
    context: Context,
    host: Rc<RefCell<dyn ScriptHost>>,
    version: u64,
    script_count: usize,
}

impl ScriptRuntime {
    pub fn new(host: Rc<RefCell<dyn ScriptHost>>) -> Result<Self, ScriptError> {
        let runtime = Runtime::new().map_err(|e| ScriptError::Runtime(e.to_string()))?;
        let context = Context::full(&runtime).map_err(|e| ScriptError::Runtime(e.to_string()))?;

        let this = Self {
            _runtime: runtime,
            context,
            host,
            version: 0,
            script_count: 0,
        };
        this.install_bindings()?;
        Ok(this)
    }

    fn install_bindings(&self) -> Result<(), ScriptError> {
        let host = self.host.clone();
        self.context.with(|ctx| install_in_ctx(ctx, host))
    }

    /// Load a TypeScript or JavaScript file from disk and register its hooks.
    pub fn load_file(&mut self, path: impl AsRef<Path>) -> Result<(), ScriptError> {
        let path = path.as_ref();
        let src = std::fs::read_to_string(path).map_err(|source| ScriptError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let name = path.display().to_string();
        self.load_source(&name, &src)
    }

    /// Transpile (if TypeScript) and register a script module's hooks.
    pub fn load_source(&mut self, filename: &str, source: &str) -> Result<(), ScriptError> {
        let js_source = if filename.ends_with(".js") || filename.ends_with(".mjs") {
            source.to_string()
        } else {
            transpile_typescript(filename, source)?
        };
        self.version += 1;
        let mod_name = format!("kardyn_mod_{}_{}.mjs", self.version, self.script_count);
        self.script_count += 1;

        self.context.with(|ctx| -> Result<(), ScriptError> {
            let declared = Module::declare(ctx.clone(), mod_name, js_source)
                .catch(&ctx)
                .map_err(|e| ScriptError::Runtime(format_caught(e)))?;
            let (evaluated, promise) = declared
                .eval()
                .catch(&ctx)
                .map_err(|e| ScriptError::Runtime(format_caught(e)))?;
            promise
                .finish::<()>()
                .catch(&ctx)
                .map_err(|e| ScriptError::Runtime(format_caught(e)))?;

            let ns = evaluated
                .namespace()
                .catch(&ctx)
                .map_err(|e| ScriptError::Runtime(format_caught(e)))?;

            let entry = Object::new(ctx.clone()).map_err(js_err)?;
            let default_obj: Option<Object> = ns.get("default").ok();
            let globals = ctx.globals();

            for hook in ["onInit", "onFixedUpdate", "onCollision"] {
                let func: Option<Function> = ns
                    .get::<_, Function>(hook)
                    .ok()
                    .or_else(|| {
                        default_obj
                            .as_ref()
                            .and_then(|d| d.get::<_, Function>(hook).ok())
                    })
                    .or_else(|| globals.get::<_, Function>(hook).ok());
                if let Some(f) = func {
                    entry.set(hook, f).map_err(js_err)?;
                }
            }

            let scripts: rquickjs::Array = globals.get("__kardyn_scripts").map_err(js_err)?;
            let len = scripts.len();
            scripts.set(len, entry).map_err(js_err)?;
            Ok(())
        })
    }

    /// Clear loaded scripts and reload a single script source in place (fast hot reload).
    pub fn reload_source(&mut self, filename: &str, source: &str) -> Result<(), ScriptError> {
        self.context.with(|ctx| -> Result<(), ScriptError> {
            let globals = ctx.globals();
            let empty = rquickjs::Array::new(ctx.clone()).map_err(js_err)?;
            globals.set("__kardyn_scripts", empty).map_err(js_err)?;
            Ok(())
        })?;
        self.script_count = 0;
        self.load_source(filename, source)
    }

    pub fn call_init(&mut self) -> Result<(), ScriptError> {
        self.invoke_hook("onInit", None, None)
    }

    pub fn call_fixed_update(&mut self, dt: f32) -> Result<(), ScriptError> {
        self.invoke_hook("onFixedUpdate", Some(dt), None)
    }

    pub fn call_collision(&mut self, event: &CollisionEvent) -> Result<(), ScriptError> {
        self.invoke_hook("onCollision", None, Some(event))
    }

    fn invoke_hook(
        &mut self,
        hook_name: &str,
        dt: Option<f32>,
        collision: Option<&CollisionEvent>,
    ) -> Result<(), ScriptError> {
        self.context.with(|ctx| -> Result<(), ScriptError> {
            let globals = ctx.globals();
            let world: Value = globals.get("__kardyn_world").map_err(js_err)?;
            let scripts: rquickjs::Array = globals.get("__kardyn_scripts").map_err(js_err)?;

            for idx in 0..scripts.len() {
                let entry: Object = scripts.get(idx).map_err(js_err)?;
                let Ok(func) = entry.get::<_, Function>(hook_name) else {
                    continue;
                };
                if let Some(dt_val) = dt {
                    func.call::<_, ()>((world.clone(), dt_val as f64))
                        .catch(&ctx)
                        .map_err(|e| ScriptError::Runtime(format_caught(e)))?;
                } else if let Some(ev) = collision {
                    let js_ev = collision_to_js(&ctx, ev).map_err(js_err)?;
                    func.call::<_, ()>((world.clone(), js_ev))
                        .catch(&ctx)
                        .map_err(|e| ScriptError::Runtime(format_caught(e)))?;
                } else {
                    func.call::<_, ()>((world.clone(),))
                        .catch(&ctx)
                        .map_err(|e| ScriptError::Runtime(format_caught(e)))?;
                }
            }
            Ok(())
        })?;

        if let Some(msg) = self.host.borrow_mut().take_assertion_failure() {
            return Err(ScriptError::AssertionFailed(msg));
        }
        Ok(())
    }
}

fn install_in_ctx<'js>(ctx: Ctx<'js>, host: Rc<RefCell<dyn ScriptHost>>) -> Result<(), ScriptError> {
    let globals = ctx.globals();
    let bridge = Object::new(ctx.clone()).map_err(js_err)?;

    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || h.borrow().tick() as f64).map_err(js_err)?;
        bridge.set("_tick", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || h.borrow().dt() as f64).map_err(js_err)?;
        bridge.set("_dt", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f =
            Function::new(ctx.clone(), move || h.borrow().elapsed_secs()).map_err(js_err)?;
        bridge.set("_elapsedSecs", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Option<Object<'js>>> {
                let view = h.borrow().get_entity(&name);
                match view {
                    Some(v) => entity_to_js(&ctx, &v).map(Some),
                    None => Ok(None),
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("getEntity", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>| -> rquickjs::Result<rquickjs::Array<'js>> {
                let list = h.borrow().list_entities();
                let arr = rquickjs::Array::new(ctx.clone())?;
                for (i, item) in list.iter().enumerate() {
                    arr.set(i, entity_to_js(&ctx, item)?)?;
                }
                Ok(arr)
            },
        )
        .map_err(js_err)?;
        bridge.set("listEntities", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: String, x: f64, y: f64, z: rquickjs::function::Opt<f64>| {
                h.borrow_mut()
                    .set_position(&name, [x as f32, y as f32, z.0.unwrap_or(0.0) as f32]);
            },
        )
        .map_err(js_err)?;
        bridge.set("setPosition", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: String, x: f64, y: f64, z: rquickjs::function::Opt<f64>| {
                h.borrow_mut()
                    .set_velocity(&name, [x as f32, y as f32, z.0.unwrap_or(0.0) as f32]);
            },
        )
        .map_err(js_err)?;
        bridge.set("setVelocity", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |name: String, x: f64, y: f64, z: rquickjs::function::Opt<f64>| {
                h.borrow_mut().apply_impulse(
                    &name,
                    [x as f32, y as f32, z.0.unwrap_or(0.0) as f32],
                );
            },
        )
        .map_err(js_err)?;
        bridge.set("applyImpulse", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  args: rquickjs::function::Rest<f64>|
                  -> rquickjs::Result<Option<Object<'js>>> {
                if args.0.len() < 7 {
                    return Ok(None);
                }
                let a = &args.0;
                let hit = h.borrow().raycast(
                    [a[0] as f32, a[1] as f32, a[2] as f32],
                    [a[3] as f32, a[4] as f32, a[5] as f32],
                    a[6] as f32,
                );
                match hit {
                    Some(hit) => raycast_to_js(&ctx, &hit).map(Some),
                    None => Ok(None),
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("raycast", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move || h.borrow_mut().next_rand() as f64)
            .map_err(js_err)?;
        bridge.set("rand", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(ctx.clone(), move |msg: String| {
            h.borrow_mut().log(msg);
        })
        .map_err(js_err)?;
        bridge.set("log", f).map_err(js_err)?;
    }
    {
        let h = host.clone();
        let f = Function::new(
            ctx.clone(),
            move |cond: bool, msg: rquickjs::function::Opt<String>| {
                if !cond {
                    let text = msg.0.unwrap_or_else(|| "assertion failed".to_string());
                    h.borrow_mut().record_assertion_failure(text);
                }
            },
        )
        .map_err(js_err)?;
        bridge.set("assert", f).map_err(js_err)?;
    }

    globals.set("__kardyn_bridge", bridge).map_err(js_err)?;

    ctx.eval::<(), _>(
        r#"
        globalThis.__kardyn_world = Object.create(globalThis.__kardyn_bridge);
        Object.defineProperties(globalThis.__kardyn_world, {
            tick: { get() { return globalThis.__kardyn_bridge._tick(); } },
            dt: { get() { return globalThis.__kardyn_bridge._dt(); } },
            elapsedSecs: { get() { return globalThis.__kardyn_bridge._elapsedSecs(); } },
        });
        globalThis.__kardyn_scripts = [];
        globalThis.console = {
            log(...args) {
                globalThis.__kardyn_bridge.log(args.map(a => typeof a === 'string' ? a : JSON.stringify(a)).join(' '));
            },
        };
        "#,
    )
    .catch(&ctx)
    .map_err(|e| ScriptError::Runtime(format_caught(e)))?;

    Ok(())
}

fn entity_to_js<'js>(ctx: &Ctx<'js>, e: &ScriptEntityView) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("name", e.name.as_str())?;
    obj.set("position", vec3_to_js(ctx, e.position)?)?;
    obj.set("rotation", quat_to_js(ctx, e.rotation)?)?;
    obj.set("linearVelocity", vec3_to_js(ctx, e.linear_velocity)?)?;
    obj.set("angularVelocity", vec3_to_js(ctx, e.angular_velocity)?)?;
    Ok(obj)
}

fn vec3_to_js<'js>(ctx: &Ctx<'js>, v: [f32; 3]) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("x", v[0] as f64)?;
    obj.set("y", v[1] as f64)?;
    obj.set("z", v[2] as f64)?;
    Ok(obj)
}

fn quat_to_js<'js>(ctx: &Ctx<'js>, q: [f32; 4]) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("x", q[0] as f64)?;
    obj.set("y", q[1] as f64)?;
    obj.set("z", q[2] as f64)?;
    obj.set("w", q[3] as f64)?;
    Ok(obj)
}

fn collision_to_js<'js>(ctx: &Ctx<'js>, ev: &CollisionEvent) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("tick", ev.tick as f64)?;
    obj.set("entityA", ev.name_a.as_str())?;
    obj.set("entityB", ev.name_b.as_str())?;
    obj.set("point", vec3_to_js(ctx, ev.point)?)?;
    obj.set("normal", vec3_to_js(ctx, ev.normal)?)?;
    Ok(obj)
}

fn raycast_to_js<'js>(ctx: &Ctx<'js>, hit: &RaycastHit) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("entity", hit.name.as_str())?;
    obj.set("point", vec3_to_js(ctx, hit.point)?)?;
    obj.set("normal", vec3_to_js(ctx, hit.normal)?)?;
    obj.set("distance", hit.distance as f64)?;
    Ok(obj)
}

fn js_err(err: rquickjs::Error) -> ScriptError {
    ScriptError::Runtime(err.to_string())
}

fn format_caught(err: rquickjs::CaughtError<'_>) -> String {
    match err {
        rquickjs::CaughtError::Exception(ex) => {
            let msg = ex.message().unwrap_or_default();
            let stack = ex.stack().unwrap_or_default();
            if stack.is_empty() {
                msg
            } else {
                format!("{msg}\n{stack}")
            }
        }
        rquickjs::CaughtError::Value(v) => format!("JS threw value: {v:?}"),
        rquickjs::CaughtError::Error(e) => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kardyn_core::EntityId;

    #[derive(Default)]
    struct MockHost {
        tick: u64,
        dt: f32,
        impulses: Vec<(String, [f32; 3])>,
        logs: Vec<String>,
        assertion_failure: Option<String>,
    }

    impl ScriptHost for MockHost {
        fn tick(&self) -> u64 {
            self.tick
        }
        fn dt(&self) -> f32 {
            self.dt
        }
        fn elapsed_secs(&self) -> f64 {
            self.tick as f64 * self.dt as f64
        }
        fn get_entity(&self, name: &str) -> Option<ScriptEntityView> {
            (name == "ball").then(|| ScriptEntityView {
                name: "ball".into(),
                position: [0.0, 2.5, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                linear_velocity: [0.0, -1.0, 0.0],
                angular_velocity: [0.0; 3],
            })
        }
        fn list_entities(&self) -> Vec<ScriptEntityView> {
            self.get_entity("ball").into_iter().collect()
        }
        fn set_position(&mut self, _name: &str, _pos: [f32; 3]) {}
        fn set_velocity(&mut self, _name: &str, _vel: [f32; 3]) {}
        fn apply_impulse(&mut self, name: &str, impulse: [f32; 3]) {
            self.impulses.push((name.to_string(), impulse));
        }
        fn raycast(&self, _o: [f32; 3], _d: [f32; 3], _max: f32) -> Option<RaycastHit> {
            Some(RaycastHit {
                entity: EntityId::new(0, 1),
                name: "floor".into(),
                point: [0.0, 0.0, 0.0],
                normal: [0.0, 1.0, 0.0],
                distance: 2.5,
            })
        }
        fn next_rand(&mut self) -> f32 {
            0.25
        }
        fn log(&mut self, message: String) {
            self.logs.push(message);
        }
        fn record_assertion_failure(&mut self, message: String) {
            if self.assertion_failure.is_none() {
                self.assertion_failure = Some(message);
            }
        }
        fn take_assertion_failure(&mut self) -> Option<String> {
            self.assertion_failure.take()
        }
    }

    #[test]
    fn executes_typescript_hooks_and_hot_reloads_fast() {
        let host = Rc::new(RefCell::new(MockHost {
            tick: 1,
            dt: 1.0 / 60.0,
            ..Default::default()
        }));
        let mut rt = ScriptRuntime::new(host.clone()).unwrap();

        let ts_code = r#"
            import type { WorldApi, CollisionEvent } from "../../sdk/kardyn";

            let collisions: number = 0;

            export function onInit(world: WorldApi): void {
                const ball = world.getEntity("ball");
                world.assert(ball !== null && ball.position.y > 2.0, "ball must start above 2");
                world.log("init:" + world.rand().toFixed(2));
            }

            export function onFixedUpdate(world: WorldApi, dt: number): void {
                world.assert(dt > 0, "dt must be positive");
                const hit = world.raycast(0, 2.5, 0, 0, -1, 0, 10);
                world.assert(hit !== null && hit.entity === "floor", "raycast must hit floor");
                world.applyImpulse("ball", 0, 1.5, 0);
            }

            export function onCollision(world: WorldApi, ev: CollisionEvent): void {
                collisions += 1;
                world.log(`hit:${ev.entityA}:${ev.entityB}:${collisions}`);
            }
        "#;

        rt.load_source("test.ts", ts_code).unwrap();
        rt.call_init().unwrap();
        rt.call_fixed_update(1.0 / 60.0).unwrap();
        rt.call_collision(&CollisionEvent {
            tick: 1,
            entity_a: EntityId::new(0, 1),
            name_a: "ball".into(),
            entity_b: EntityId::new(1, 1),
            name_b: "floor".into(),
            point: [0.0, 0.0, 0.0],
            normal: [0.0, 1.0, 0.0],
        })
        .unwrap();

        assert_eq!(host.borrow().impulses.len(), 1);
        assert_eq!(host.borrow().logs, vec!["init:0.25", "hit:ball:floor:1"]);

        // Test fast reload and assertion failure reporting.
        let t0 = std::time::Instant::now();
        rt.reload_source(
            "reload.ts",
            r#"
            export function onInit(world: { assert(c: boolean, m: string): void }): void {
                world.assert(false, "intentional failure");
            }
            "#,
        )
        .unwrap();
        assert!(t0.elapsed().as_millis() < 250, "reload should be fast");
        let err = rt.call_init().unwrap_err();
        assert!(err.to_string().contains("intentional failure"));
    }
}
