use super::*;

#[test]
fn localization_script_menu_hud_validation_and_replay() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scene.toml");
    std::fs::write(&path, "[scene]\nname = \"localization\"\nmode = \"2d\"\nseed = 41\n[[scripts]]\npath = \"game.ts\"\n").unwrap();
    std::fs::write(dir.path().join("game.ts"), r#"
import type { WorldApi, LocalizationConfig } from "kardyn";
export function onInit(w: WorldApi) {
  const config: LocalizationConfig = { locale: "es-MX", fallback: "en", catalogs: {
    en: { title: "Welcome {name}", onlyEnglish: "Fallback", nested: "{a}" },
    es: { title: "¡Hola {name}!", nested: "{a}" },
    "es-MX": { region: "México 🦊" }
  }};
  w.assert(w.i18n.locale() === "en", "default locale");
  w.assert(w.i18n.configure(config), "configure typed catalogs");
  w.assert(w.i18n.locale() === "es-mx", "normalized locale");
  w.assert(w.i18n.t("region") === "México 🦊", "regional catalog");
  w.assert(w.i18n.t("onlyEnglish") === "Fallback", "fallback catalog");
  w.assert(w.i18n.t("unknown {a}", {a:"x"}) === "unknown {a}", "literal key");
  w.assert(w.i18n.t("nested", {a:"{b}", b:"x"}) === "{b}", "single pass");
  for (const bad of [null, [], {}, { ...config, catalogs:{en:{title:undefined}} },
    {...config, catalogs:{en:{title:3}}}, {...config, locale:"en_US"},
    {...config, catalogs:{en:{title:"x".repeat(8193)}}}]) {
    w.assert(!w.i18n.configure(bad as any), "invalid config");
    w.assert(w.i18n.locale() === "es-mx" && w.i18n.t("region") === "México 🦊", "atomic config");
  }
  const cyclic: any = {}; cyclic.self = cyclic;
  w.assert(!w.i18n.configure(cyclic), "cyclic rejection");
  w.assert(!w.i18n.setLocale(3 as any) && !w.i18n.setLocale(""), "invalid locale");
  w.assert(w.i18n.t("title", {name:3} as any) === "title", "invalid params");
  w.assert(w.i18n.t("title", null as any) === "title", "null params");
  w.assert(w.i18n.t("title", {name:undefined} as any) === "title", "no lossy params");
  w.assert(w.ui.setMenu({width:320, height:100, root:{kind:"label", text:w.i18n.t("title", {name:"علي"})}}), "translated menu");
}
export function onFixedUpdate(w: WorldApi) {
  if (w.tick === 2) w.assert(w.i18n.setLocale("en"), "switch locale");
  if (w.tick === 3) {
    w.assert(w.saveSlot("locale"), "save slot");
    w.assert(w.i18n.setLocale("es-MX"), "switch back");
    w.assert(w.loadSlot("locale") && w.i18n.locale() === "es-mx", "locale independent of save slot");
  }
  w.ui.text(10, 10, w.i18n.t("title", {name:"世界"}));
}
"#).unwrap();
    let mut sim = Simulation::from_scene_file(&path).unwrap();
    assert!(sim.has_menu());
    let menu = serde_json::to_value(&sim.core.borrow().menu).unwrap();
    assert!(menu.to_string().contains("¡Hola علي!"));
    sim.enable_recording();
    for expected in ["¡Hola 世界!", "Welcome 世界", "¡Hola 世界!"] {
        sim.step_once_with_input(BTreeSet::new(), BTreeMap::new())
            .unwrap();
        assert!(
            sim.core
                .borrow()
                .hud
                .iter()
                .any(|item| matches!(item, HudItem::Text { text, .. } if text == expected))
        );
    }
    let replay = sim.take_recorded_log().unwrap();
    let mut played = Simulation::from_scene_file_with_options(&path, true, Some(replay)).unwrap();
    played.step_ticks(3).unwrap();
    assert_eq!(played.core.borrow().localization.locale(), "es-mx");
    assert_eq!(played.core.borrow().hud, sim.core.borrow().hud);
}

#[test]
fn localization_survives_scene_transition_before_destination_init() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("start.toml");
    for (file, script) in [("start.toml", "start.ts"), ("next.toml", "next.ts")] {
        std::fs::write(dir.path().join(file), format!("[scene]\nname = \"locale transition\"\nmode = \"2d\"\n[[scripts]]\npath = \"{script}\"\n")).unwrap();
    }
    std::fs::write(dir.path().join("start.ts"), r#"
export function onInit(w) {
  w.assert(w.i18n.configure({locale:"ja-JP", fallback:"en", catalogs:{ja:{title:"次の場面"}}}), "setup");
}
export function onFixedUpdate(w) { w.assert(w.loadScene("next.toml"), "transition"); }
"#).unwrap();
    std::fs::write(
        dir.path().join("next.ts"),
        r#"
export function onInit(w) {
  w.assert(w.i18n.locale() === "ja-jp", "carried locale");
  w.assert(w.i18n.t("title") === "次の場面", "carried catalog before init");
}
export function onFixedUpdate(w) { w.ui.text(0.1, 0.1, w.i18n.t("title")); }
"#,
    )
    .unwrap();
    let mut sim = Simulation::from_scene_file(&path).unwrap();
    sim.step_ticks(2).unwrap();
    assert_eq!(
        sim.core.borrow().localization.t_json("title", "{}"),
        "次の場面"
    );
}
