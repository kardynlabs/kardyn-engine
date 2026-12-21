use super::*;

fn simulation(mode: &str, extra: &str, script: &str) -> Simulation {
    let dir = tempfile::tempdir().unwrap();
    let scene = format!(
        r#"
[scene]
name="npc"
mode="{mode}"
gravity=[0,0,0]
[[scripts]]
path="test.ts"
[[entities]]
name="guard"
health=5
transform={{position=[0,0,0]}}
body={{body_type="kinematic"}}
collider={{shape="sphere",radius=0.2}}
[[entities]]
name="hero"
tags=["red"]
health=5
transform={{position=[3,0,0]}}
body={{body_type="kinematic"}}
collider={{shape="sphere",radius=0.2}}
{extra}"#
    );
    let scene = if mode == "2d" {
        scene.replace("sphere", "circle")
    } else {
        scene
    };
    let surface = if mode == "2d" {
        r#"{kind:"grid",origin:[-6.5,-6.5],size:[13,13],cellSize:1}"#
    } else {
        r#"{kind:"mesh",vertices:[[-6,0,-6],[-6,0,6],[6,0,6],[6,0,-6]],triangles:[[0,1,2],[0,2,3]]}"#
    };
    let js = format!(
        r#"
const movement={{speed:6,radius:0.2}};
const guard={{...movement, sight:{{range:5,halfAngleDeg:180,tag:"red"}}, memoryTicks:4,
  attack:{{hitbox:{{range:1.1}},damage:1,windupTicks:2,activeTicks:2,recoveryTicks:3}},
  cooldownTicks:5}};
export function onInit(w) {{
  w.assert(w.configureNavigation({surface}),"surface");
}}
{script}"#
    );
    std::fs::write(dir.path().join("scene.toml"), scene).unwrap();
    std::fs::write(dir.path().join("test.ts"), js).unwrap();
    Simulation::from_scene_file_with_options(dir.path().join("scene.toml"), true, None).unwrap()
}

fn status(sim: &Simulation) -> NpcState {
    let c = sim.core.borrow();
    c.navigation
        .npc_state(c.entities[c.name_to_idx["guard"]].id)
        .unwrap()
        .clone()
}
fn x(sim: &Simulation) -> f32 {
    sim.core.borrow().get_entity("guard").unwrap().position[0]
}

#[test]
fn chases_faces_and_hits_only_hostiles_with_exact_cooldown() {
    for mode in ["2d", "3d"] {
        let mut sim = simulation(
            mode,
            r#"
[[entities]]
name="ally"
health=5
transform={position=[2.7,0,0]}
body={body_type="static"}
collider={shape="sphere",radius=0.1,is_sensor=true}
"#,
            r#"
export function onFixedUpdate(w) {
  if(w.tick===1) w.assert(w.configureNpc("guard",guard),"configured");
  if(w.tick===2) w.assert(w.npcState("guard").target==="hero","hostile selected");
  w.assert(w.combatState("ally").health===5,"friendly fire");
}"#,
        );
        let mut hits = Vec::new();
        for tick in 1..=54 {
            sim.step_once().unwrap();
            if tick == 1 {
                assert_eq!(status(&sim).mode, Mode::Chase);
            }
            if !sim
                .core
                .borrow()
                .combat_state("guard")
                .unwrap()
                .hits
                .is_empty()
            {
                hits.push(tick);
            }
        }
        assert!(x(&sim) > 1.8);
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[1] - hits[0], 12);
        assert_eq!(hits[2] - hits[1], 12);
    }
}

#[test]
fn search_remembers_last_position_without_tracking_through_walls() {
    for mode in ["2d", "3d"] {
        let mut sim = simulation(
            mode,
            r#"
[[entities]]
name="wall"
transform={position=[2,0,0]}
body={body_type="static"}
collider={shape="box",half_extents=[0.15,1,1]}
"#,
            r#"
export function onFixedUpdate(w){
  if(w.tick===1) w.configureNpc("guard",guard);
  if(w.tick===2) w.setPosition("hero",1.6,0,0);
  if(w.tick===3) w.setPosition("hero",4,0,0);
}"#,
        );
        sim.step_once().unwrap();
        assert_eq!(status(&sim).mode, Mode::Idle);
        sim.step_once().unwrap();
        assert_eq!(status(&sim).mode, Mode::Chase);
        for _ in 0..4 {
            sim.step_once().unwrap();
            assert_eq!(status(&sim).mode, Mode::Search);
            assert_eq!(status(&sim).last_seen, Some([1.6, 0., 0.]));
        }
        sim.step_once().unwrap();
        assert_eq!(status(&sim).mode, Mode::Return);
        assert_eq!(status(&sim).target, None);
        sim.step_ticks(10).unwrap();
        assert_eq!(status(&sim).mode, Mode::Idle);
    }
}

#[test]
fn dodge_behind_during_windup_misses_and_stop_cancels_a_strike() {
    for mode in ["2d", "3d"] {
        let mut sim = simulation(
            mode,
            "",
            r#"
export function onFixedUpdate(w){
  if(w.tick===1) {
    w.setPosition("hero",1,0,0);
    w.configureNpc("guard",guard);
  }
  if(w.tick===2) w.setPosition("hero",-1,0,0);
  if(w.tick===14) {
    w.assert(w.combatState("guard").phase==="windup","second strike");
    w.assert(w.stopNpc("guard") && w.npcState("guard")===null,"stop");
  }
  w.assert(w.combatState("hero").health===5,"dodged");
}"#,
        );
        sim.step_ticks(18).unwrap();
        assert!(sim.core.borrow().navigation.npcs.is_empty());
    }
}

#[test]
fn patrol_follow_retreat_defeat_and_revive() {
    let mut sim = simulation(
        "2d",
        "",
        r#"
export function onFixedUpdate(w){
  if(w.tick===1) w.configureNpc("guard",{...movement,patrol:[[1,0,0],[-1,0,0]]});
  if(w.tick===22) w.configureNpc("guard",{...movement,follow:"hero",followDistance:1,retreatHealth:2});
  if(w.tick===47) w.damage("guard",3);
  if(w.tick===75) w.damage("guard",2);
  if(w.tick===78) w.setHealth("guard",5);
}"#,
    );
    sim.step_ticks(12).unwrap();
    assert_eq!(status(&sim).waypoint, 1);
    sim.step_ticks(9).unwrap();
    let home = x(&sim);
    sim.step_ticks(25).unwrap();
    assert_eq!(status(&sim).mode, Mode::Follow);
    assert!((1.95..2.11).contains(&x(&sim)));
    sim.step_ticks(28).unwrap();
    assert_eq!(status(&sim).mode, Mode::Retreat);
    assert!((x(&sim) - home).abs() < 0.1);
    sim.step_ticks(3).unwrap();
    assert_eq!(status(&sim).mode, Mode::Defeated);
    sim.step_once().unwrap();
    assert_eq!(status(&sim).mode, Mode::Follow);
}

#[test]
fn invalid_config_preserves_behavior_and_despawn_clears_control() {
    let mut sim = simulation(
        "3d",
        "",
        r#"
export function onFixedUpdate(w){
  w.assert(w.configureNpc("guard",guard),"valid");
  for(const bad of [{speed:0},{radius:-1},{follow:"guard"},{sight:{range:1}},
      {sight:null},{cooldownTicks:-1},{patrol:[[0,NaN,0]]},
      {attack:{hitbox:{tag:"ally",range:1},damage:1}}]) {
    w.assert(!w.configureNpc("guard",{...guard,...bad}),"invalid");
  }
  w.assert(!w.setDestination("guard",[4,0,0],movement),"one owner");
  w.assert(!w.configureNpc("missing",guard),"unknown");
}"#,
    );
    sim.step_once().unwrap();
    assert_eq!(status(&sim).target.as_deref(), Some("hero"));
    assert!(sim.despawn_entity("guard"));
    let c = sim.core.borrow();
    assert!(c.navigation.npcs.is_empty() && c.navigation.movers.is_empty());
}

#[test]
fn duel_replay_covers_a_miss_two_clean_hits_and_the_final_knockdown() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/third-person-3d");
    let input = InputLog::from_file(path.join("duel.json")).unwrap();
    let mut sim =
        Simulation::from_scene_file_with_options(path.join("duel.toml"), true, Some(input))
            .unwrap();
    let mut hits = Vec::new();
    let mut modes = Vec::new();
    for tick in 1..=300 {
        sim.step_once().unwrap();
        let core = sim.core.borrow();
        let id = core.entities[core.name_to_idx["sentry"]].id;
        let mode = core.navigation.npc_state(id).unwrap().mode;
        if modes.last() != Some(&mode) {
            modes.push(mode);
        }
        for name in ["pilot", "sentry"] {
            for hit in core.combat_state(name).unwrap().hits {
                hits.push((name, hit.remaining));
                assert_eq!(core.animation_state(name).as_deref(), Some("strike"));
                if hit.remaining == 0 {
                    assert_eq!(mode, Mode::Defeated);
                    assert!(!core.navigation.movers.contains_key(&id));
                }
            }
        }
        if tick == 154 {
            assert_eq!(core.animation_state("pilot").as_deref(), Some("roll"));
            assert_eq!(mode, Mode::Attack);
            assert_eq!(core.combat_state("pilot").unwrap().health, Some(2));
        }
        if tick == 300 {
            assert_eq!(core.animation_state("sentry").as_deref(), Some("down"));
        }
    }
    assert_eq!(
        hits,
        [
            ("sentry", 2),
            ("pilot", 2),
            ("pilot", 1),
            ("sentry", 1),
            ("pilot", 0)
        ]
    );
    assert!(modes.starts_with(&[Mode::Patrol, Mode::Chase, Mode::Attack]));
    assert_eq!(modes.last(), Some(&Mode::Defeated));
}

#[test]
fn unreachable_routes_stop_and_surface_replacement_allows_retry() {
    let mut sim = simulation(
        "2d",
        "",
        r#"
export function onFixedUpdate(w){
  const floor={kind:"grid",origin:[-0.5,-0.5],size:[4,1],cellSize:1};
  if(w.tick===1) {
    w.configureNavigation({...floor,blocked:[[1,0]]});
    w.configureNpc("guard",guard);
  }
  if(w.tick===4) {
    w.assert(w.navigationStatus("guard")==="unreachable","no route");
    w.configureNavigation(floor);
  }
}"#,
    );
    sim.step_ticks(3).unwrap();
    assert_eq!(x(&sim), 0.);
    sim.step_once().unwrap();
    assert!(x(&sim) > 0.);
}

#[test]
fn narrow_sight_excludes_targets_behind_and_pause_freezes_windup() {
    let mut sim = simulation(
        "2d",
        "",
        r#"
export function onFixedUpdate(w) {
  if (w.tick === 1) {
    w.setPosition("hero",-1,0,0);
    w.configureNpc("guard",{...guard,sight:{...guard.sight,halfAngleDeg:45}});
  }
  if (w.tick === 2) w.setPosition("hero",1,0,0);
}"#,
    );
    sim.step_once().unwrap();
    assert_eq!(status(&sim).mode, Mode::Idle);
    sim.step_once().unwrap();
    let before = status(&sim);
    assert_eq!(before.mode, Mode::Attack);
    let desc = serde_json::from_value(serde_json::json!({
        "pause":true,"width":100,"height":80,
        "root":{"kind":"button","id":"resume","text":"Resume"}
    }))
    .unwrap();
    sim.core
        .borrow_mut()
        .set_menu(Some(kardyn_core::menu::Menu::new(desc).unwrap()));
    sim.step_ticks(10).unwrap();
    assert_eq!(before, status(&sim));
    sim.core.borrow_mut().set_menu(None);
    sim.step_once().unwrap();
    assert_eq!(
        sim.core.borrow().combat_state("hero").unwrap().health,
        Some(5)
    );
    sim.step_once().unwrap();
    assert_eq!(
        sim.core.borrow().combat_state("hero").unwrap().health,
        Some(4)
    );
}
