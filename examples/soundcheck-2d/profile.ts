import type { MenuWidget, WorldApi } from "../../sdk/kardyn";

const catalogs = {
  en: {
    title: "Listener profile", hint: "Tab to move   /   Apply to preview",
    yes: "Yes", no: "No", name: "Name", language: "Language", contrast: "High contrast",
    motion: "Reduce motion", captions: "Sound captions", large: "Large HUD text",
    save: "Apply", cancel: "Cancel", failure: "Save failed. Retry or cancel.",
    guest: "Guest", hello: "Hello, {name}", caption: "[Chime]", reopen: "P   /   Edit profile",
  },
  es: {
    title: "Perfil de oyente", hint: "Tab para navegar   /   Aplicar",
    yes: "Sí", no: "No", name: "Nombre", language: "Idioma", contrast: "Alto contraste",
    motion: "Menos animación", captions: "Subtítulos", large: "Texto grande",
    save: "Aplicar", cancel: "Cancelar", failure: "Error al guardar. Intenta de nuevo.",
    guest: "Invitado", hello: "Hola, {name}", caption: "[Campanilla]", reopen: "P   /   Editar perfil",
  },
};

const options = ["contrast", "motion", "captions", "large"] as const;
type Profile = Record<typeof options[number], boolean> & { name: string; language: "en" | "es" };
const initial: Profile = {
  name: "", language: "en", contrast: false, motion: false, captions: true, large: false,
};
const key = "soundcheck.listener.v1";
let saved: Profile;
let draft: Profile;
let captionUntil = 0;

function readProfile(w: WorldApi): Profile {
  const raw = w.settings.get(key);
  if (raw) {
    try {
      const item = JSON.parse(raw);
      if (item && typeof item.name === "string" && Array.from(item.name).length <= 10 &&
          !/[\x00-\x1f\x7f-\x9f\ud800-\udfff]/u.test(item.name) &&
          (item.language === "en" || item.language === "es") &&
          options.every(id => typeof item[id] === "boolean")) {
        return { name: item.name, language: item.language, contrast: item.contrast,
          motion: item.motion, captions: item.captions, large: item.large };
      }
    } catch {
      // Leave invalid preferences untouched until the player explicitly saves.
    }
  }
  return { ...initial };
}

function open(w: WorldApi, profile: Profile, hint = "hint") {
  draft = { ...profile };
  const t = (id: string) => w.i18n.t(id);
  const fields: MenuWidget[] = [
    { kind: "input", id: "name", text: t("name"), value: draft.name, maxLength: 10 },
    { kind: "choice", id: "language", text: t("language"), value: draft.language,
      options: [{ value: "en", text: "English" }, { value: "es", text: "Español" }] },
  ];
  for (const id of options) fields.push({
    kind: "toggle", id, text: t(id), value: draft[id], onText: t("yes"), offText: t("no"),
  });
  w.assert(w.ui.setMenu({
    width: 440, height: 420, pause: true,
    root: { kind: "panel", theme: saved.contrast ? "contrast" : "dark", child: {
      kind: "flex", gap: 10, weights: [4, 2, 23, 5], children: [
        { kind: "label", text: t("title"), size: 28 },
        { kind: "label", text: t(hint), size: 14 },
        { kind: "scroll", height: 352, child: { kind: "flex", gap: 8, children: fields } },
        { kind: "grid", columns: 2, gap: 8, children: [
          { kind: "button", id: "apply", text: t("save") },
          { kind: "button", id: "cancel", text: t("cancel") },
        ] },
      ],
    } },
  }), "open listener profile");
}

export function onInit(w: WorldApi) {
  saved = readProfile(w);
  w.assert(w.i18n.configure({ fallback: "en", locale: saved.language, catalogs }), "load labels");
  w.input.bindAction("profile", ["KeyP", "GamepadStart"]);
  open(w, saved);
}

export function onFixedUpdate(w: WorldApi) {
  const action = w.ui.menuAction();
  if (!w.isPaused()) {
    if (w.input.wasActionPressed("profile")) open(w, saved);
  } else if (action?.kind === "edit" || action?.kind === "submit") {
    draft.name = action.value;
  } else if (action?.kind === "select") {
    draft.language = action.value === "es" ? "es" : "en";
  } else if (action?.kind === "toggle") {
    const id = options.find(id => id === action.id);
    if (id) draft[id] = action.value;
  } else if (action?.id === "cancel") {
    w.ui.setMenu(null);
  } else if (action?.id === "apply") {
    draft.name = draft.name.trim();
    if (w.settings.set(key, JSON.stringify(draft))) {
      saved = { ...draft };
      w.i18n.setLocale(saved.language);
      w.ui.setMenu(null);
      w.playSound("ready", 1, 1, "ui");
      captionUntil = w.tick + 75;
    } else {
      open(w, draft, "failure");
    }
  }
  if (w.isPaused()) return;

  const accent: [number, number, number, number] = saved.contrast ? [1, 1, 0, 1] : [0.27, 0.97, 0.81, 1];
  const scale = saved.large ? 1.25 : 1;
  const greeting = w.i18n.t("hello", { name: saved.name || w.i18n.t("guest") });
  w.ui.text(0.5, 0.2, greeting, 1.35 * scale, [1, 1, 1, 1], "center");
  // Keep the level display still if the player opts out of animation.
  for (let i = 0; i < 17; i++) {
    const phase = i * 0.83 + (saved.motion ? 0 : w.tick * 0.09);
    const height = 0.04 + Math.sin(phase) ** 2 * 0.16;
    w.ui.rect(0.255 + i * 0.029, 0.465 - height / 2, 0.023, height, accent);
  }
  if (saved.captions && w.tick < captionUntil) {
    w.ui.text(0.5, 0.62, w.i18n.t("caption"), scale, [1, 1, 1, 1], "center");
  }
  w.ui.text(0.5, 0.82, w.i18n.t("reopen"), scale, accent, "center");
}
