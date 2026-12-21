//! Resolve ability targets using the same visibility and ordering as melee.
use super::*;
use kardyn_core::abilities::{AbilityState, EffectSpec};
use kardyn_script::abilities::{Reply, Request};

impl SimCore {
    pub(super) fn ability_request(&mut self, actor: &str, request: Request) -> Reply {
        use Request::*;
        let Some(&i) = self.name_to_idx.get(actor) else {
            return Reply::Unavailable;
        };
        let record = &self.entities[i];
        let state = record.combat.as_deref().map(|c| &c.abilities);
        match request {
            Cooldown { id } => state
                .and_then(|s| s.cooldown(&id))
                .map(Reply::Ticks)
                .unwrap_or_default(),
            Status { id } => state
                .and_then(|s| s.status(&id))
                .cloned()
                .map(Reply::Status)
                .unwrap_or_default(),
            Modifier { key } => Reply::Modifier(state.map_or(0, |s| s.modifier(&key))),
            Define { id, spec } => {
                if spec
                    .target
                    .as_ref()
                    .is_some_and(|arc| self.arc_direction(record, arc).is_none())
                {
                    return Reply::Success(false);
                }
                Reply::Success(self.edit_abilities(i, |s| s.define(id, spec)))
            }
            _ if self.is_paused() => Reply::Unavailable,
            Remove { id } => Reply::Success(
                self.entities[i]
                    .combat
                    .as_mut()
                    .is_some_and(|c| c.abilities.remove(&id)),
            ),
            Apply { effect } => Reply::Success(self.apply_effect(i, effect)),
            Cast { id } => self.cast(i, &id).map(Reply::Target).unwrap_or_default(),
        }
    }

    // Failed requests on a previously inert entity must leave its snapshot untouched.
    fn edit_abilities(&mut self, i: usize, edit: impl FnOnce(&mut AbilityState) -> bool) -> bool {
        let slot = &mut self.entities[i].combat;
        if let Some(combat) = slot {
            return edit(&mut combat.abilities);
        }
        let mut combat = CombatState::default();
        if !edit(&mut combat.abilities) {
            return false;
        }
        *slot = Some(Box::new(combat));
        true
    }

    fn eligible(&self, i: usize, needs_health: bool) -> bool {
        match self.entities[i].combat.as_ref().and_then(|c| c.health) {
            Some(hp) => hp > 0,
            None => !needs_health,
        }
    }

    fn apply_effect(&mut self, i: usize, effect: EffectSpec) -> bool {
        self.eligible(i, effect.pulse.is_some()) && self.edit_abilities(i, |s| s.apply(effect))
    }

    fn cast(&mut self, caster: usize, id: &str) -> Option<String> {
        let actor = &self.entities[caster];
        let combat = actor.combat.as_deref()?;
        if combat.health == Some(0) {
            return None;
        }
        let spec = combat.abilities.ready(id)?;
        let needs_health =
            spec.damage > 0 || spec.effect.as_ref().is_some_and(|e| e.pulse.is_some());
        let target = if let Some(arc) = &spec.target {
            self.targets(actor, arc)
                .into_iter()
                .map(|name| self.name_to_idx[&name])
                .find(|&i| self.eligible(i, needs_health))?
        } else {
            if !self.eligible(caster, needs_health) {
                return None;
            }
            caster
        };
        let damage = spec.damage;
        if let Some(effect) = spec.effect.clone()
            && !self.apply_effect(target, effect)
        {
            return None;
        }
        // Nothing below this point can reject the cast.
        self.entities[caster]
            .combat
            .as_mut()?
            .abilities
            .start_cooldown(id);
        let name = self.entities[target].name.clone();
        if damage > 0 {
            self.damage(&name, damage);
        }
        Some(name)
    }

    pub(super) fn advance_abilities(&mut self) {
        for entity in &mut self.entities {
            let Some(state) = &mut entity.combat else {
                continue;
            };
            let damage = state.abilities.advance();
            if damage > 0 {
                state.damage(damage);
                if state.health == Some(0) {
                    self.navigation.defeat_npc(entity.id);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn course(replay: &str) -> Simulation {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d");
        let log = InputLog::from_file(dir.join(replay)).unwrap();
        Simulation::from_scene_file_with_options(dir.join("scene.toml"), true, Some(log)).unwrap()
    }

    fn state<'a>(core: &'a SimCore, name: &str) -> &'a CombatState {
        core.entities[core.name_to_idx[name]]
            .combat
            .as_deref()
            .unwrap()
    }

    #[test]
    fn drill_feedback_matches_damage_and_both_landings() {
        let mut sim = course("ability-drill.json");
        let rig = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/third-person-3d/assets/courier.glb");
        let (_, mesh) = AssetCache::new().load_gltf(&rig).unwrap();
        let mut previous_view = None;
        for tick in 1..=390 {
            sim.step_once().unwrap();
            let core = sim.core.borrow();
            let drone = state(&core, "drone");
            let hp = drone.health.unwrap();
            let shown = core.hud.iter().find_map(|item| match item {
                HudItem::Bar { x, value, .. } if *x < 0.5 => Some((value * 3.).round() as u32),
                _ => None,
            });
            assert_eq!(shown.unwrap_or(0), hp, "health bar on tick {tick}");
            let expected_hp = match tick {
                95..=128 | 178..=259 => 3,
                129..=138 | 260..=289 => 2,
                290..=319 => 1,
                _ => 0,
            };
            assert_eq!(hp, expected_hp, "damage on tick {tick}");
            let played = |name: &str| {
                core.audio_events
                    .iter()
                    .any(|ev| ev.tick == tick && ev.clip == name)
            };
            assert_eq!(played("strike"), tick == 139);
            assert_eq!(played("shutdown"), matches!(tick, 139 | 320));
            let position = |name: &str| Vec3::from(core.get_entity(name).unwrap().position);
            let center = position("drone");
            let flash = core.entities[core.name_to_idx["drone"]].emissive;
            assert_eq!(flash[2] > 1., (139..144).contains(&tick));
            if matches!(tick, 8..=15 | 82..=90 | 139) {
                let actor = &core.entities[core.name_to_idx["courier"]];
                let pose = mesh.evaluate(actor.animation.as_ref());
                let courier = core.get_entity("courier").unwrap();
                let rotation = Quat::from_array(courier.rotation);
                let vertices = pose
                    .iter()
                    .flat_map(|part| &part.vertices)
                    .map(|v| rotation * Vec3::from(v.position) + Vec3::from(courier.position));
                let hand = position("gauntlet");
                let lens = position("lens");
                let radii = Vec3::new(0.23, 0.23, 0.16);
                let delta = hand - lens;
                // Scale the lens to a unit sphere and find a separating plane
                // for the actual animated fingers, which extend beyond the glow.
                let normal = (delta / radii).normalize();
                for v in vertices {
                    assert!(v.y >= 0.008, "lane clipping on tick {tick}");
                    if tick == 139 {
                        assert!(((v - lens) / radii).dot(normal) > 1.);
                    }
                }
                if tick == 139 {
                    assert!(hand.distance(center) >= 0.4 + 0.104);
                    let radius = (delta.normalize() * radii).length();
                    assert!((0.0..0.015).contains(&(delta.length() - radius - 0.104)));
                }
            }
            if matches!(tick, 156..=177 | 337..=390) {
                assert!((center.y - 0.4275).abs() < 0.001);
            }
            if (194..=320).contains(&tick) {
                assert!((center.y - 1.17).abs() < 0.001);
            }
            let view =
                (Vec3::from(core.camera.target) - Vec3::from(core.camera.position)).normalize();
            if let Some(last) = previous_view {
                assert!(
                    view.dot(last) > 3_f32.to_radians().cos(),
                    "camera turn on tick {tick}"
                );
            }
            previous_view = Some(view);
        }
    }

    #[test]
    fn course_burn_and_boost_clear_the_drone_on_schedule() {
        let mut sim = course("abilities.json");
        for tick in 1..=242 {
            sim.step_once().unwrap();
            let core = sim.core.borrow();
            let actor = state(&core, "courier");
            let drone = state(&core, "drone");
            let hp = match tick {
                95..=128 => 3,
                129..=138 => 2,
                _ => 0,
            };
            assert_eq!(drone.health, Some(hp), "tick {tick}");
            assert_eq!(
                drone.abilities.status("burn").is_some(),
                (100..139).contains(&tick)
            );
            assert_eq!(
                actor.abilities.modifier("meleeDamage"),
                i32::from((122..181).contains(&tick))
            );
            if tick == 139 {
                assert_eq!(actor.hits[0].damage, 2);
            }
            if tick == 219 {
                assert_eq!(actor.abilities.cooldown("ignite"), Some(0));
                assert_eq!(actor.abilities.cooldown("overdrive"), Some(22));
            }
        }
    }

    #[test]
    fn controller_casts_combine_with_equipment_and_do_not_leak_into_new_scenes() {
        let mut sim = course("equipment.json");
        sim.step_ticks(145).unwrap();
        sim.step_once_with_input(
            BTreeSet::from(["GamepadL3".into(), "GamepadR3".into()]),
            BTreeMap::new(),
        )
        .unwrap();
        {
            let core = sim.core.borrow();
            assert!(state(&core, "drone").abilities.status("burn").is_some());
            assert_eq!(state(&core, "courier").abilities.modifier("meleeDamage"), 1);
            assert_eq!(core.inventories.modifier("courier", "damage"), 1);
        }
        sim.apply_scene_transition("scene.toml").unwrap();
        let core = sim.core.borrow();
        assert_eq!(
            state(&core, "courier").abilities.cooldown("overdrive"),
            Some(0)
        );
        assert_eq!(state(&core, "courier").abilities.modifier("meleeDamage"), 0);
        assert_eq!(core.inventories.modifier("courier", "damage"), 1);
    }

    fn pause(sim: &mut Simulation) {
        let menu = kardyn_core::menu::Menu::new(
            serde_json::from_value(json!({
                "pause":true,"width":100,"height":80,"root":{"kind":"button","id":"go","text":"Go"}
            }))
            .unwrap(),
        )
        .unwrap();
        sim.core.borrow_mut().set_menu(Some(menu));
    }

    #[test]
    fn cancellation_stops_stacked_pulses_but_keeps_damage_and_cooldown_in_both_modes() {
        for mode in ["2d", "3d"] {
            let dir = tempfile::tempdir().unwrap();
            let scene = dir.path().join("scene.toml");
            std::fs::write(
                &scene,
                format!(
                    r#"
[scene]
name="cancel"
mode="{mode}"
gravity=[0,0,0]
[[scripts]]
path="test.ts"
[[entities]]
name="caster"
[[entities]]
name="target"
health=10
transform={{position=[2,0,0]}}
body={{body_type="kinematic"}}
collider={{shape="box",half_extents=[0.1,0.1,0.1]}}
"#
                ),
            )
            .unwrap();
            std::fs::write(
                dir.path().join("test.ts"),
                r#"
const burn = {id:"burn",durationTicks:2,maxStacks:2,pulse:{intervalTicks:2,damage:2}};
export function onInit(w) {
  w.assert(w.abilities.define("caster","ignite",{
    cooldownTicks:2, damage:1, effect:burn, target:{range:3,direction:[1,0,0]}
  }), "define");
}
export function onFixedUpdate(w) {
  const a = w.abilities;
  if (w.isPaused()) {
    w.assert(!a.remove("target","burn") && !a.apply("target",burn), "paused mutation");
    w.assert(a.status("target","burn").nextPulseTicks === 1, "pulse changed");
    w.assert(a.cooldown("caster","ignite") === 1, "cooldown changed");
    return;
  }
  if (w.tick === 1 || w.tick === 5) {
    w.assert(a.cast("caster","ignite") === "target", "cast");
    w.assert(a.apply("target",burn) && a.status("target","burn").stacks === 2, "stack");
  }
  if (w.tick === 4) {
    w.assert(a.remove("target","burn") && !a.remove("target","burn"), "cancel all stacks");
    w.assert(a.cast("caster","ignite") === null, "cancellation refunded cooldown");
  }
}"#,
            )
            .unwrap();
            let mut sim = Simulation::from_scene_file_with_options(scene, true, None).unwrap();
            sim.step_once().unwrap();
            pause(&mut sim);
            sim.step_ticks(2).unwrap();
            sim.core.borrow_mut().set_menu(None);
            // Tick 4 cancels the pending pulse. Tick 5 starts a new burn, due on tick 6.
            for (tick, hp, stacks, cooldown) in
                [(4, 9, None, 0), (5, 8, Some(2), 1), (6, 4, None, 0)]
            {
                sim.step_once().unwrap();
                let core = sim.core.borrow();
                let target = state(&core, "target");
                assert_eq!(target.health, Some(hp), "{mode} tick {tick}");
                assert_eq!(target.abilities.status("burn").map(|s| s.stacks), stacks);
                assert_eq!(
                    state(&core, "caster").abilities.cooldown("ignite"),
                    Some(cooldown)
                );
            }
        }
    }

    #[test]
    fn pause_reload_and_defeat_respect_timer_lifetimes() {
        let mut sim = course("abilities.json");
        sim.step_ticks(105).unwrap();
        let before = sim.snapshot();
        pause(&mut sim);
        sim.step_ticks(3).unwrap();
        {
            let mut core = sim.core.borrow_mut();
            for id in ["drone", "courier"] {
                let previous = before
                    .entities
                    .iter()
                    .find(|e| e.name == id)
                    .unwrap()
                    .combat
                    .as_ref()
                    .unwrap();
                assert_eq!(state(&core, id).abilities, previous.abilities);
            }
            assert!(matches!(
                core.ability_request(
                    "courier",
                    Request::Cast {
                        id: "overdrive".into()
                    }
                ),
                Reply::Unavailable
            ));
            core.set_menu(None);
        }
        sim.reload_scripts().unwrap();
        let mut core = sim.core.borrow_mut();
        assert_eq!(
            state(&core, "courier").abilities.cooldown("ignite"),
            Some(114)
        );
        let caster = core.name_to_idx["courier"];
        assert!(core.cast(caster, "ignite").is_none());
        assert!(core.set_health("courier", 0));
        let i = core.name_to_idx["courier"];
        assert!(core.cast(i, "ignite").is_none());
        assert!(core.set_health("courier", 5));
        assert_eq!(
            state(&core, "courier").abilities.cooldown("ignite"),
            Some(0)
        );
        assert!(core.set_health("drone", 0));
        assert!(state(&core, "drone").abilities.status("burn").is_none());
    }

    #[test]
    fn burn_can_finish_the_drill_without_a_melee_hit() {
        let mut sim = course("abilities.json");
        sim.step_ticks(100).unwrap();
        for _ in 101..=190 {
            sim.step_once_with_input(Default::default(), Default::default())
                .unwrap();
        }
        let core = sim.core.borrow();
        assert_eq!(state(&core, "drone").health, Some(0));
        assert!(state(&core, "courier").hits.is_empty());
        assert!(
            core.hud
                .iter()
                .any(|h| matches!(h,HudItem::Text {text,..} if text.contains("DRILL CLEAR")))
        );
    }

    #[test]
    fn failed_cast_does_not_spend_cooldown_or_apply_partial_damage() {
        let mut sim = course("combat.json");
        let mut core = sim.core.borrow_mut();
        let i = core.name_to_idx["courier"];
        assert!(core.cast(i, "ignite").is_none());
        assert_eq!(
            state(&core, "courier").abilities.cooldown("ignite"),
            Some(0)
        );
        drop(core);
        sim.step_ticks(95).unwrap();
        let mut core = sim.core.borrow_mut();
        let attack = serde_json::from_value(json!({"op":"define","id":"flare","spec":{
            "damage":2,"cooldownTicks":9,"target":{"range":4,"tag":"training","halfAngleDeg":80},
            "effect":{"id":"burn","durationTicks":2}
        }}))
        .unwrap();
        assert!(matches!(
            core.ability_request("courier", attack),
            Reply::Success(true)
        ));
        assert!(core.cast(i, "ignite").is_some());
        assert!(core.cast(i, "flare").is_none());
        assert_eq!(state(&core, "drone").health, Some(3));
        assert_eq!(state(&core, "courier").abilities.cooldown("flare"), Some(0));
    }

    #[test]
    fn scripts_validate_inputs_and_use_native_2d_visibility_status_and_armor() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("scene.toml"),
            r#"
[scene]
name="casts"
mode="2d"
gravity=[0,0,0]
[[scripts]]
path="test.ts"
[[entities]]
name="hero"
body={body_type="kinematic"}
collider={shape="box",half_extents=[0.1,0.1,0.1]}
[[entities]]
name="wall"
transform={position=[1,0,0]}
body={body_type="kinematic"}
collider={shape="box",half_extents=[0.1,0.5,0.1]}
[[entities]]
name="foe"
health=8
tags=["foe"]
transform={position=[2,0,0]}
body={body_type="kinematic"}
collider={shape="box",half_extents=[0.1,0.1,0.1]}
"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("test.ts"),r#"
function check(value, message) { if (!value) throw Error(message); }
export function onInit(w) {
  const a=w.abilities;
  check(a.cooldown("hero","missing")===null && a.cast("missing","bolt")===null,"unknown");
  for (const spec of [{cooldownTicks:-1,damage:1},{cooldownTicks:0.5,damage:1},
      {cooldownTicks:0},{cooldownTicks:2,damage:1,target:{range:0}}])
    check(!a.define("hero","bad",spec),"invalid");
  check(a.define("hero","bolt",{cooldownTicks:2,damage:2,target:{range:3,tag:"foe"}}),"define");
  check(!a.apply("hero",{id:"dot",durationTicks:2,pulse:{intervalTicks:1,damage:1}}),"no health");
}
export function onFixedUpdate(w) {
  const a=w.abilities;
  if (w.tick===1) {
    check(a.cast("hero","bolt")===null && a.cooldown("hero","bolt")===0,"wall");
    w.setPosition("wall",1,2,0);
  }
  if (w.tick===2) {
    check(a.apply("hero",{id:"mute",durationTicks:2,silence:true}),"silence");
    check(a.cast("hero","bolt")===null && a.remove("hero","mute"),"cleanse");
    check(a.cast("hero","bolt")==="foe" && a.cast("hero","bolt")===null,"cast");
    check(a.apply("foe",{id:"guard",durationTicks:1,modifiers:{meleeArmor:2}}),"guard");
    check(a.status("foe","guard").remainingTicks===1 && a.modifier("foe","meleeArmor")===2,"status");
    check(w.startMelee("hero",{damage:3,hitbox:{range:3,tag:"foe"}}),"strike");
  }
  if (w.tick===3) check(a.status("foe","guard")===null && a.cooldown("hero","bolt")===1,"expiry");
  if (w.tick===4) check(a.cast("hero","bolt")==="foe","ready");
}"#).unwrap();
        let mut sim =
            Simulation::from_scene_file_with_options(dir.path().join("scene.toml"), true, None)
                .unwrap();
        sim.step_ticks(4).unwrap();
        assert_eq!(state(&sim.core.borrow(), "foe").health, Some(3));
    }
}
