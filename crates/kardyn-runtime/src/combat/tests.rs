use super::*;
use serde_json::json;

fn actor(name: &str, kind: &str, x: f32, y: f32, z: f32, layer: u32, sensor: bool) -> String {
    format!(
        r#"
[[entities]]
name="{name}"
tags=["unit"]
health=5
transform={{position=[{x},{y},{z}]}}
body={{body_type="{kind}"}}
collider={{shape="box",half_extents=[0.15,0.15,0.15],layer={layer},is_sensor={sensor}}}
"#
    )
}

fn scene(mode: &str, others: &str, script: &str) -> Simulation {
    let dir = tempfile::tempdir().unwrap();
    let scene = format!(
        r#"[scene]
name="combat"
mode="{mode}"
gravity=[0,0,0]
[[scripts]]
path="test.ts"
{}
{others}"#,
        actor("hero", "kinematic", 0., 0., 0., 1, false)
    );
    std::fs::write(dir.path().join("scene.toml"), scene).unwrap();
    std::fs::write(dir.path().join("test.ts"), script).unwrap();
    Simulation::from_scene_file_with_options(dir.path().join("scene.toml"), true, None).unwrap()
}

fn strike() -> MeleeSpec {
    serde_json::from_value(json!({"hitbox":{"range":2.0},"damage":2})).unwrap()
}

fn hp(sim: &Simulation, name: &str) -> u32 {
    sim.core
        .borrow()
        .combat_state(name)
        .unwrap()
        .health
        .unwrap()
}

fn pos(sim: &Simulation, name: &str) -> Vec3 {
    sim.core.borrow().get_entity(name).unwrap().position.into()
}

#[test]
fn interaction_and_melee_share_visibility_masks_and_stable_ties() {
    for mode in ["2d", "3d"] {
        let actors = [
            actor("beta", "static", 1., -1., 0., 2, false),
            actor("alpha", "static", 1., 1., 0., 2, false),
            actor("behind", "static", -1., 0., 0., 2, false),
            actor("blocked", "static", 1.9, 0., 0., 2, false),
            actor("wall", "static", 0.8, 0., 0., 4, false),
            actor("sensor", "static", 0.5, 0.5, 0., 8, true),
        ]
        .concat();
        let mut sim = scene(
            mode,
            &actors,
            r#"
export function onFixedUpdate(w) {
  const a={range:2,direction:[1,0,0],halfAngleDeg:45,layers:2,tag:"unit"};
  const find=extra=>w.interactionTarget("hero",{...a,...extra});
  w.assert(find({})==="alpha","equal distance sorts by name");
  w.assert(find({layers:8})==="sensor","sensors are usable");
  w.assert(find({tag:"missing"})===null,"tag");
  w.assert(find({range:1})===null,"range");
  w.assert(find({halfAngleDeg:20})===null,"wall blocks the center");
  w.assert(find({halfAngleDeg:20,occluders:2})==="blocked","ignore wall layer");
  w.assert(w.startMelee("hero",{hitbox:a,damage:2}),"strike");
}
"#,
        );
        sim.step_once().unwrap();
        let hits = sim.core.borrow().combat_state("hero").unwrap().hits;
        assert_eq!(
            hits.iter().map(|h| h.target.as_str()).collect::<Vec<_>>(),
            ["alpha", "beta"]
        );
        for name in ["blocked", "hero", "wall", "sensor", "behind"] {
            assert_eq!(hp(&sim, name), 5);
        }
    }
}

#[test]
fn active_ticks_recheck_range_but_never_damage_one_id_twice() {
    let mut sim = scene(
        "3d",
        &actor("target", "kinematic", 0., 0., -4., 1, false),
        r#"
export function onFixedUpdate(w){
  const spec={hitbox:{range:2},damage:3,windupTicks:2,activeTicks:3,recoveryTicks:2};
  const t=w.tick;
  const status=w.combatState("hero");
  w.assert(status.phase===["idle","windup","active","active","active","recovery","recovery","idle"][t-1],"phase");
  w.assert(w.startMelee("hero",spec)===(t===1||t===8),"recovery lock");
  if(t===4) w.setPosition("target",0,0,-1);
  w.assert(status.hits.length===(t===5?1:0),"one result on following tick");
  if(t===5) w.assert(status.hits[0].damage===3&&status.hits[0].remaining===2,"actual damage");
}
"#,
    );
    sim.step_ticks(8).unwrap();
    assert_eq!(hp(&sim, "target"), 2);
}

#[test]
fn invalid_commands_cannot_change_health_or_consume_a_swing() {
    let mut sim = scene(
        "2d",
        &actor("target", "static", 1., 0., 0., 1, false),
        r#"
export function onFixedUpdate(w) {
  const s={hitbox:{range:2},damage:100};
  w.assert(w.combatState("missing")===null && w.damage("missing",1)===null,"missing");
  for(const n of [-1, 1.5, Infinity, NaN, 4294967296, "2"]) {
    w.assert(!w.setHealth("target",n)&&w.damage("target",n)===null,"bad hp");
  }
  for(const bad of [{damage:0},{knockback:-1},{activeTicks:0},{windupTicks:65536},
    {hitbox:{range:-1}},{hitbox:{range:1,direction:[0,0,1]}},{hitbox:{range:2,halfAngleDeg:181}}]) {
    w.assert(!w.startMelee("hero",{...s,...bad}),"invalid attack");
  }
  w.assert(w.damage("target",2)===2,"direct damage");
  w.assert(w.startMelee("hero",s),"valid attack");
}
"#,
    );
    sim.step_once().unwrap();
    assert_eq!(hp(&sim, "target"), 0);
    let mut c = sim.core.borrow_mut();
    assert_eq!(c.combat_state("hero").unwrap().hits[0].damage, 3);
    assert_eq!(c.damage("target", 1), Some(0));
    assert!(!c.start_melee("target", strike()));
    assert!(c.set_health("target", 5));
    assert!(c.start_melee("target", strike()));
}

#[test]
fn same_tick_attacks_trade_and_defeat_cancels_remaining_ticks() {
    let mut sim = scene(
        "3d",
        &actor("enemy", "kinematic", 0., 0., -1., 1, false),
        "",
    );
    for (name, z) in [("hero", -1.), ("enemy", 1.)] {
        let mut s = strike();
        s.damage = 5;
        s.active_ticks = 3;
        s.hitbox.direction = Some([0., 0., z]);
        assert!(sim.core.borrow_mut().start_melee(name, s));
    }
    sim.step_once().unwrap();
    for name in ["hero", "enemy"] {
        let status = sim.core.borrow().combat_state(name).unwrap();
        assert_eq!(status.health, Some(0));
        assert_eq!(status.phase, "idle");
        assert_eq!(status.hits.len(), 1);
    }
}

#[test]
fn recoil_moves_dynamic_and_kinematic_bodies_but_respects_walls_and_teleports() {
    for mode in ["2d", "3d"] {
        for kind in ["dynamic", "kinematic", "static"] {
            let mut sim = scene(mode, &actor("target", kind, 1., 0., 0., 1, false), "");
            let mut s = strike();
            s.hitbox.direction = Some([1., 0., 0.]);
            s.knockback = 6.;
            sim.core.borrow_mut().start_melee("hero", s);
            sim.step_once().unwrap();
            assert_eq!(
                pos(&sim, "target").x > 1.01,
                kind != "static",
                "{mode} {kind}"
            );
            if kind == "kinematic" {
                sim.set_position("target", [2., 0., 0.]).unwrap();
                sim.step_ticks(4).unwrap();
                assert_eq!(pos(&sim, "target").x, 2.);
            }
        }
        let mut sim = scene(
            mode,
            &[
                actor("target", "kinematic", 1., 0., 0., 1, false),
                actor("wall", "static", 1.7, 0., 0., 2, false),
            ]
            .concat(),
            "",
        );
        let mut s = strike();
        s.hitbox.direction = Some([1., 0., 0.]);
        s.knockback = 150.;
        sim.core.borrow_mut().start_melee("hero", s);
        sim.step_ticks(10).unwrap();
        assert!((1.1..=1.41).contains(&pos(&sim, "target").x));
        assert_eq!(hp(&sim, "wall"), 5);
    }
}

#[test]
fn replacement_entity_can_be_hit_even_if_it_reuses_a_name_and_slot() {
    let mut sim = scene("3d", &actor("enemy", "static", 0., 0., -1., 1, false), "");
    let mut s = strike();
    s.active_ticks = 2;
    sim.core.borrow_mut().start_melee("hero", s);
    sim.step_once().unwrap();
    assert_eq!(hp(&sim, "enemy"), 3);
    assert!(sim.despawn_entity("enemy"));
    assert!(sim.spawn_entity(serde_json::from_value(json!({"name":"enemy","position":[0,0,-1],"bodyType":"static","shape":"sphere","radius":0.2})).unwrap()));
    assert_eq!(sim.core.borrow_mut().damage("enemy", 2), None);
    sim.core.borrow_mut().set_health("enemy", 8);
    sim.step_once().unwrap();
    assert_eq!(hp(&sim, "enemy"), 6);
}

#[test]
fn drill_replay_arms_drone_and_connects_three_animated_strikes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d");
    let replay = InputLog::from_file(dir.join("combat.json")).unwrap();
    let mut sim =
        Simulation::from_scene_file_with_options(dir.join("scene.toml"), true, Some(replay))
            .unwrap();
    let start = pos(&sim, "drone");
    let mut contacts = Vec::new();
    for tick in 1..=240 {
        sim.step_once().unwrap();
        if tick == 94 {
            assert_eq!(hp(&sim, "drone"), 0);
        }
        if tick == 95 {
            assert_eq!(hp(&sim, "drone"), 3);
        }
        let c = sim.core.borrow();
        for hit in c.combat_state("courier").unwrap().hits {
            assert_eq!(c.animation_state("courier").as_deref(), Some("strike"));
            assert_eq!(hit.target, "drone");
            assert_eq!(hit.damage, 1);
            contacts.push((tick, hit.remaining));
            let eye = Vec3::from(sim.camera().position);
            let look = (Vec3::from(sim.camera().target) - eye).normalize();
            let to_drone = (pos(&sim, "drone") - eye).normalize();
            assert!(look.cross(to_drone).length() > 0.12);
        }
    }
    assert_eq!(contacts, [(139, 2), (172, 1), (205, 0)]);
    assert!(pos(&sim, "drone").distance(start) > 0.6);
    assert_eq!(hp(&sim, "drone"), 0);
    assert_eq!(
        sim.core.borrow().combat_state("courier").unwrap().phase,
        "idle"
    );
}

#[test]
fn drill_can_be_rearmed_with_mouse_or_gamepad_bindings() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d");
    for (arm, strike) in [("KeyF", "MouseLeft"), ("GamepadNorth", "GamepadWest")] {
        let mut replay = InputLog::from_file(dir.join("combat.json")).unwrap();
        for frame in &mut replay.frames {
            for (old, new) in [("KeyF", arm), ("KeyJ", strike)] {
                if frame.keys_down.remove(old) {
                    frame.keys_down.insert(new.into());
                }
            }
        }
        replay.frames.push(
            serde_json::from_value(json!({
                "tick": 241, "keys_down": [arm]
            }))
            .unwrap(),
        );
        let mut sim =
            Simulation::from_scene_file_with_options(dir.join("scene.toml"), true, Some(replay))
                .unwrap();
        sim.step_ticks(95).unwrap();
        assert_eq!(hp(&sim, "drone"), 3);
        sim.step_ticks(145).unwrap();
        assert_eq!(hp(&sim, "drone"), 0);
        sim.step_once().unwrap();
        assert_eq!(hp(&sim, "drone"), 3);
    }
}

#[test]
fn pause_freezes_attack_and_does_not_repeat_hit_feedback() {
    let mut sim = scene(
        "3d",
        &actor("enemy", "kinematic", 0., 0., -1., 1, false),
        "",
    );
    let mut attack = strike();
    attack.recovery_ticks = 2;
    sim.core.borrow_mut().start_melee("hero", attack);
    sim.step_once().unwrap();
    assert_eq!(
        sim.core.borrow().combat_state("hero").unwrap().hits.len(),
        1
    );
    let desc = serde_json::from_value(json!({
        "pause": true, "width": 100, "height": 80,
        "root": {"kind": "button", "id": "resume", "text": "Resume"}
    }))
    .unwrap();
    let menu = kardyn_core::menu::Menu::new(desc).unwrap();
    sim.core.borrow_mut().set_menu(Some(menu));
    sim.step_ticks(5).unwrap();
    let state = sim.core.borrow().combat_state("hero").unwrap();
    assert!(state.hits.is_empty());
    assert_eq!(state.phase, "recovery");
    assert!(!sim.core.borrow_mut().start_melee("enemy", strike()));
    sim.core.borrow_mut().set_menu(None);
    sim.step_ticks(2).unwrap();
    assert_eq!(
        sim.core.borrow().combat_state("hero").unwrap().phase,
        "idle"
    );
    assert_eq!(hp(&sim, "enemy"), 3);
}
