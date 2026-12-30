// Browser menu, input profiles and mixing of declared scene audio clips.
import { createStreamStats, startWavStreamVoice } from "./audio_stream.mjs";
const clamp = (v, lo = 0, hi = 1) => Math.max(lo, Math.min(hi, v));
const within = (v, lo, hi) => Number.isFinite(v) && v >= lo && v <= hi;
const bytes = (v) => new TextEncoder().encode(v).length;
const record = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const clone = (v) => JSON.parse(JSON.stringify(v));
const printable = (v) =>
  Array.from(v)
    .filter((c) => !/[\p{Cc}\p{Cs}]/u.test(c))
    .join("");
const nameValid = (v) =>
  typeof v === "string" && v.trim().length > 0 && bytes(v) <= 64 && !/\p{Cc}/u.test(v);
const mouseName = (v) =>
  ({ left: "MouseLeft", right: "MouseRight", middle: "MouseMiddle" })[v] ?? v;
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const PAD_BUTTONS = [
  "GamepadSouth",
  "GamepadEast",
  "GamepadWest",
  "GamepadNorth",
  "GamepadLeftShoulder",
  "GamepadRightShoulder",
  "GamepadLeftTrigger",
  "GamepadRightTrigger",
  "GamepadSelect",
  "GamepadStart",
  "GamepadLeftStick",
  "GamepadRightStick",
  "GamepadDPadUp",
  "GamepadDPadDown",
  "GamepadDPadLeft",
  "GamepadDPadRight",
  "GamepadHome",
];

// Copy physical buttons and editor captures, leaving profiles and edges scene-local.
function heldControls(previous) {
  return { pad: new Set(previous?.pad), captured: new Set(previous?.captured) };
}

/** Uses the player's down/previousDown sets. step() starts a simulation input tick. */
export function createInputSystem(player = {}, held = heldControls()) {
  player.down ??= new Set();
  player.previousDown ??= new Set();
  const { pad, captured } = held;
  let profiles = new Map([["default", Object.create(null)]]),
    active = "default";
  let suppressed = new Map(),
    oldPad = new Set(pad),
    pads = [],
    axes = {};
  let touch = (globalThis.navigator?.maxTouchPoints ?? 0) > 0;
  const validKeys = (keys) => Array.isArray(keys) && keys.length <= 16 && keys.every(nameValid);
  const validMap = (bindings) =>
    record(bindings) &&
    Object.keys(bindings).length <= 256 &&
    Object.entries(bindings).every(
      ([key, keys]) => nameValid(key) && validKeys(keys) && keys.length,
    );
  const bindings = () => profiles.get(active);
  // Menus see physical controls. Gameplay cannot inherit an editor press or its release.
  let gameplay = true, editing = false;
  const hidden = (key) => gameplay && (editing || captured.has(key));
  function visible(keys) {
    if (gameplay && editing) return new Set();
    if (gameplay) for (const key of captured) keys.delete(key);
    return keys;
  }
  const current = () => visible(new Set([...player.down, ...pad]));
  const previous = () => visible(new Set([...player.previousDown, ...oldPad]));
  const actionDown = (action, keys) =>
    Object.hasOwn(bindings(), action) && bindings()[action].some((key) => keys.has(key));
  const priorAction = (action) =>
    suppressed.has(action) ? suppressed.get(action) : actionDown(action, previous());
  function replace(next) {
    const old = bindings();
    for (const key of new Set([...Object.keys(old), ...Object.keys(next)])) {
      if (!same(old[key], next[key]))
        suppressed.set(key, next[key]?.some((k) => current().has(k)) ?? false);
    }
  }
  const api = {
    defineProfile(name, map) {
      if (!nameValid(name) || !validMap(map) || (!profiles.has(name) && profiles.size >= 16))
        return false;
      if (name === active) replace(map);
      profiles.set(name, clone(map));
      return true;
    },
    switchProfile(name) {
      if (!profiles.has(name)) return false;
      if (name !== active) {
        replace(profiles.get(name));
        active = name;
      }
      return true;
    },
    rebindProfile(profile, action, keys) {
      if (!profiles.has(profile) || !nameValid(action) || !validKeys(keys)) return false;
      const next = Object.assign(Object.create(null), profiles.get(profile));
      if (keys.length) next[action] = [...keys];
      else delete next[action];
      return api.defineProfile(profile, next);
    },
    bindAction: (action, keys) => api.rebindProfile(active, action, keys),
    activeProfile: () => active,
    profiles: () => [...profiles.keys()].sort(),
    exportProfiles() {
      const sorted = Object.fromEntries(
        api
          .profiles()
          .map((name) => [
            name,
            Object.fromEntries(
              Object.entries(profiles.get(name)).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)),
            ),
          ]),
      );
      return JSON.stringify({ version: 1, active, profiles: sorted });
    },
    importProfiles(json) {
      if (typeof json !== "string" || bytes(json) > 32 * 1024 * 1024) return false;
      try {
        const doc = JSON.parse(json);
        if (
          !record(doc) ||
          Object.keys(doc).sort().join(",") !== "active,profiles,version" ||
          doc.version !== 1 ||
          !record(doc.profiles) ||
          !Object.hasOwn(doc.profiles, doc.active)
        )
          return false;
        const entries = Object.entries(doc.profiles);
        if (
          !entries.length ||
          entries.length > 16 ||
          entries.some(([n, b]) => !nameValid(n) || !validMap(b))
        )
          return false;
        replace(doc.profiles[doc.active]);
        active = doc.active;
        profiles = new Map(entries.map(([n, b]) => [n, clone(b)]));
        return true;
      } catch {
        return false;
      }
    },
    isActionDown: (name) => actionDown(name, current()),
    wasActionPressed: (name) => actionDown(name, current()) && !priorAction(name),
    wasActionReleased: (name) => !actionDown(name, current()) && priorAction(name),
    isKeyDown: (key) => current().has(key),
    wasKeyPressed: (key) =>
      !hidden(key) && (player.pressed?.has(key) || (current().has(key) && !previous().has(key))),
    wasKeyReleased: (key) =>
      !hidden(key) && (player.released?.has(key) || (!current().has(key) && previous().has(key))),
    isMouseDown: (button) => api.isKeyDown(mouseName(button)),
    wasMousePressed: (button) => api.wasKeyPressed(mouseName(button)),
    wasMouseReleased: (button) => api.wasKeyReleased(mouseName(button)),
    mousePosition: () => ({ ...(player.mouse ?? { x: 0, y: 0 }) }),
    mouseDelta: () => ({ ...(player.delta ?? { x: 0, y: 0 }) }),
    scrollDelta: () => ({ ...(player.scroll ?? { x: 0, y: 0 }) }),
    axis(name) {
      if (name === "touchControls") return Number(touch);
      if (gameplay && editing) return 0;
      if (name === "lookX" || name === "lookY")
        return (player.look?.[name === "lookX" ? "x" : "y"] ?? 0) + (axes[name] ?? 0);
      const supplied = player.axes instanceof Map ? player.axes.get(name) : player.axes?.[name];
      if (Number.isFinite(supplied)) return clamp(supplied, -1, 1);
      const digital = (positive, negative) =>
        Number(positive.some(api.isKeyDown)) - Number(negative.some(api.isKeyDown));
      if (name === "horizontal")
        return clamp(
          digital(
            ["KeyD", "ArrowRight", "GamepadDPadRight"],
            ["KeyA", "ArrowLeft", "GamepadDPadLeft"],
          ) + (axes.horizontal ?? 0),
          -1,
          1,
        );
      if (name === "vertical")
        return clamp(
          digital(["KeyW", "ArrowUp", "GamepadDPadUp"], ["KeyS", "ArrowDown", "GamepadDPadDown"]) +
            (axes.vertical ?? 0),
          -1,
          1,
        );
      return axes[name] ?? 0;
    },
    pollGamepads(getGamepadsFn = () => globalThis.navigator?.getGamepads?.() ?? []) {
      let found;
      try {
        found = Array.from(getGamepadsFn() ?? []).filter((p) => p && p.connected !== false);
      } catch {
        found = [];
      }
      pads = found;
      pad.clear();
      axes = {};
      for (const controller of pads) {
        controller.buttons?.forEach((button, index) => {
          if (
            PAD_BUTTONS[index] &&
            (typeof button === "number" ? button > 0.5 : button.pressed || button.value > 0.5)
          )
            pad.add(PAD_BUTTONS[index]);
        });
        const a = (controller.axes ?? []).map((v) =>
          Number.isFinite(v) && Math.abs(v) > 0.15 ? clamp(v, -1, 1) : 0,
        );
        for (const [name, value] of Object.entries({
          horizontal: a[0] ?? 0,
          vertical: -(a[1] ?? 0),
          lookX: a[2] ?? 0,
          lookY: a[3] ?? 0,
          leftStickX: a[0] ?? 0,
          leftStickY: a[1] ?? 0,
          rightStickX: a[2] ?? 0,
          rightStickY: a[3] ?? 0,
        })) {
          if (Math.abs(value) > Math.abs(axes[name] ?? 0)) axes[name] = value;
        }
      }
      return pads.length;
    },
    rumble(strength, durationSeconds) {
      if (
        !Number.isFinite(strength) ||
        !Number.isFinite(durationSeconds) ||
        strength < 0 ||
        durationSeconds < 0
      )
        return;
      for (const controller of pads) {
        try {
          const effect = controller.vibrationActuator?.playEffect("dual-rumble", {
            startDelay: 0,
            duration: clamp(durationSeconds, 0, 5) * 1000,
            weakMagnitude: clamp(strength),
            strongMagnitude: clamp(strength),
          });
          effect?.catch?.(() => {});
        } catch {
          /* Vibration is optional. */
        }
      }
    },
    setTouch: (value) => {
      touch = Boolean(value);
    },
    prepareGameplay(isEditing) {
      editing = isEditing;
      if (editing) for (const key of current()) captured.add(key);
      gameplay = true;
    },
    step(getGamepadsFn) {
      gameplay = false;
      // Keep a released key hidden for the release tick, then allow a new press.
      for (const key of captured)
        if (!player.previousDown.has(key) && !pad.has(key)) captured.delete(key);
      suppressed.clear();
      oldPad = new Set(pad);
      api.pollGamepads(getGamepadsFn);
    },
  };
  return api;
}

const intersection = (a, b) => {
  const x = Math.max(a.x, b.x),
    y = Math.max(a.y, b.y);
  return {
    x,
    y,
    w: Math.max(0, Math.min(a.x + a.w, b.x + b.w) - x),
    h: Math.max(0, Math.min(a.y + a.h, b.y + b.h) - y),
  };
};
const inside = (r, x, y) =>
  r.w > 0 && r.h > 0 && x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h;
const inset = (r, n) => ({
  x: r.x + Math.min(n, r.w / 2),
  y: r.y + Math.min(n, r.h / 2),
  w: Math.max(0, r.w - 2 * n),
  h: Math.max(0, r.h - 2 * n),
});
const palettes = {
  dark: {
    panel: "#142231",
    control: "#22374a",
    text: "#f2f7ff",
    accent: "#50efd0",
    muted: "#98aabe",
  },
  light: {
    panel: "#edf2f8",
    control: "#d6e1ec",
    text: "#152333",
    accent: "#126e65",
    muted: "#536578",
  },
  contrast: {
    panel: "#000000",
    control: "#101010",
    text: "#ffffff",
    accent: "#ffff00",
    muted: "#ffffff",
  },
};
function validMenu(spec) {
  if (
    !record(spec) ||
    !Number.isInteger(spec.width) ||
    !within(spec.width, 1, 65535) ||
    !Number.isInteger(spec.height) ||
    !within(spec.height, 1, 65535) ||
    (spec.pause !== undefined && typeof spec.pause !== "boolean")
  )
    return false;
  let remaining = 1024;
  const ids = new Set();
  function visit(w, depth = 0) {
    if (!record(w) || depth > 12 || --remaining < 0) return false;
    if (w.kind === "panel")
      return (
        (w.theme === undefined || Object.hasOwn(palettes, w.theme)) &&
        (w.disabled === undefined || typeof w.disabled === "boolean") &&
        visit(w.child, depth + 1)
      );
    if (w.kind === "scroll")
      return Number.isInteger(w.height) && within(w.height, 1, 65535) && visit(w.child, depth + 1);
    if (w.kind === "flex" || w.kind === "grid") {
      if (
        !Array.isArray(w.children) ||
        !w.children.length ||
        (w.gap !== undefined && (!Number.isInteger(w.gap) || !within(w.gap, 0, 65535)))
      )
        return false;
      if (
        w.kind === "grid" &&
        (!Number.isInteger(w.columns) || !within(w.columns, 1, w.children.length))
      )
        return false;
      if (
        w.kind === "flex" &&
        ((w.row !== undefined && typeof w.row !== "boolean") ||
          (w.weights !== undefined &&
            (!Array.isArray(w.weights) ||
              (w.weights.length &&
                (w.weights.length !== w.children.length ||
                  w.weights.some((v) => !Number.isInteger(v) || !within(v, 1, 65535)))))))
      )
        return false;
      return w.children.every((c) => visit(c, depth + 1));
    }
    if (typeof w.text !== "string" || bytes(w.text) > 256) return false;
    if (w.kind === "label")
      return w.size === undefined || (Number.isInteger(w.size) && within(w.size, 8, 96));
    if (!nameValid(w.id) || ids.has(w.id)) return false;
    ids.add(w.id);
    if (w.kind === "button") return true;
    if (w.kind === "slider")
      return (
        Number.isInteger(w.value) &&
        within(w.value, 0, 100) &&
        (w.step === undefined || (Number.isInteger(w.step) && within(w.step, 1, 100)))
      );
    if (w.kind === "toggle")
      return (
        typeof w.value === "boolean" &&
        [w.onText, w.offText].every(
          (t) => t === undefined || (typeof t === "string" && bytes(t) <= 16 && printable(t) === t),
        )
      );
    if (w.kind === "input")
      return (
        typeof w.value === "string" &&
        printable(w.value) === w.value &&
        Number.isInteger(w.maxLength ?? 256) &&
        within(w.maxLength ?? 256, 1, 4096) &&
        Array.from(w.value).length <= (w.maxLength ?? 256)
      );
    if (w.kind === "choice")
      return (
        Array.isArray(w.options) &&
        within(w.options.length, 1, 256) &&
        w.options.every(
          (o) =>
            record(o) && nameValid(o.value) && typeof o.text === "string" && bytes(o.text) <= 256,
        ) &&
        new Set(w.options.map((o) => o.value)).size === w.options.length &&
        w.options.some((o) => o.value === w.value)
      );
    return false;
  }
  return visit(spec.root);
}

/** Bounds and pointer coordinates are canvas backing pixels. Insets are CSS pixels. */
export function createMenuSystem(player = {}) {
  let spec = null,
    action = null,
    focus = null,
    drag = null,
    textQueue = "";
  let offsets = new Map(),
    carets = new Map(),
    layout = { bounds: { x: 0, y: 0, w: 0, h: 0 }, items: [], panels: [], scrolls: [], scale: 1 };
  let viewport = { width: 800, height: 600, safeArea: {}, devicePixelRatio: 1 };
  const controls = () => layout.items.filter((i) => i.widget.id && !i.disabled);
  const emit = (kind, widget, value) => {
    action = value === undefined ? { kind, id: widget.id } : { kind, id: widget.id, value };
    return true;
  };
  const api = {
    setMenu(next) {
      if (next !== null && !validMenu(next)) return false;
      spec = next === null ? null : clone(next);
      action = focus = drag = null;
      textQueue = "";
      offsets = new Map();
      carets = new Map();
      api.layout(viewport.width, viewport.height, viewport.safeArea, viewport.devicePixelRatio);
      focus = controls()[0]?.widget.id ?? null;
      return true;
    },
    menuAction: () => (action ? { ...action } : null),
    isPaused: () => Boolean(spec?.pause),
    isOpen: () => spec !== null,
    isEditing: () => controls().some((i) => i.widget.id === focus && i.widget.kind === "input"),
    focusedId: () => focus,
    getSpec: () => (spec ? clone(spec) : null),
    layout(width, height, safeArea = {}, devicePixelRatio = globalThis.devicePixelRatio ?? 1) {
      const dpi = within(devicePixelRatio, 0.01, 100) ? clamp(devicePixelRatio, 0.5, 8) : 1;
      width = Number.isFinite(width) ? Math.max(0, width) : 0;
      height = Number.isFinite(height) ? Math.max(0, height) : 0;
      viewport = { width, height, safeArea, devicePixelRatio: dpi };
      layout = { bounds: { x: 0, y: 0, w: 0, h: 0 }, items: [], panels: [], scrolls: [], scale: 1 };
      if (!spec) return layout;
      const edge = (name) =>
        Number.isFinite(safeArea?.[name]) ? Math.max(0, safeArea[name]) * dpi : 0;
      const left = Math.min(width, edge("left")),
        top = Math.min(height, edge("top"));
      const aw = Math.max(0, width - left - edge("right")),
        ah = Math.max(0, height - top - edge("bottom"));
      const scale = Math.min(dpi, ah / (spec.height + 32), aw / 320);
      const w = Math.max(0, Math.min(spec.width * scale, aw - 32 * scale)),
        h = spec.height * scale;
      const bounds = { x: left + (aw - w) / 2, y: top + (ah - h) / 2, w, h };
      layout.bounds = bounds;
      layout.scale = scale;
      let scrollIndex = 0;
      function visit(widget, r, clip, theme, disabled, ancestors) {
        if (widget.kind === "panel") {
          layout.panels.push({ bounds: intersection(r, clip), theme: widget.theme ?? "dark" });
          return visit(
            widget.child,
            r,
            clip,
            widget.theme ?? "dark",
            disabled || widget.disabled,
            ancestors,
          );
        }
        if (widget.kind === "scroll") {
          const index = scrollIndex++,
            content = Math.max(r.h, widget.height * scale),
            max = content - r.h;
          const offset = clamp(offsets.get(index) ?? 0, 0, max);
          offsets.set(index, offset);
          const region = { index, bounds: r, clip: intersection(clip, r), max, offset, disabled };
          layout.scrolls.push(region);
          return visit(
            widget.child,
            { x: r.x, y: r.y - offset, w: Math.max(0, r.w - (max ? 8 * scale : 0)), h: content },
            region.clip,
            theme,
            disabled,
            [...ancestors, index],
          );
        }
        if (widget.kind === "flex" || widget.kind === "grid") {
          const children = widget.children,
            row = widget.kind === "flex" && widget.row;
          if (widget.kind === "grid") {
            const cols = widget.columns,
              rows = Math.ceil(children.length / cols);
            const gx = Math.min((widget.gap ?? 12) * scale, r.w / Math.max(1, cols - 1));
            const gy = Math.min((widget.gap ?? 12) * scale, r.h / Math.max(1, rows - 1));
            const cw = Math.max(0, (r.w - gx * (cols - 1)) / cols),
              ch = Math.max(0, (r.h - gy * (rows - 1)) / rows);
            children.forEach((c, i) =>
              visit(
                c,
                {
                  x: r.x + (i % cols) * (cw + gx),
                  y: r.y + Math.floor(i / cols) * (ch + gy),
                  w: cw,
                  h: ch,
                },
                clip,
                theme,
                disabled,
                ancestors,
              ),
            );
          } else {
            const extent = row ? r.w : r.h,
              gap = Math.min((widget.gap ?? 12) * scale, extent / Math.max(1, children.length - 1));
            const weights = widget.weights?.length ? widget.weights : children.map(() => 1),
              total = weights.reduce((a, b) => a + b, 0);
            const available = Math.max(0, extent - gap * (children.length - 1));
            let cursor = row ? r.x : r.y;
            children.forEach((c, i) => {
              const length = (available * weights[i]) / total;
              visit(
                c,
                row
                  ? { x: cursor, y: r.y, w: length, h: r.h }
                  : { x: r.x, y: cursor, w: r.w, h: length },
                clip,
                theme,
                disabled,
                ancestors,
              );
              cursor += length + gap;
            });
          }
          return;
        }
        layout.items.push({
          widget,
          bounds: r,
          clip: intersection(r, clip),
          theme,
          disabled: Boolean(disabled),
          ancestors,
        });
      }
      visit(spec.root, inset(bounds, 16 * scale), bounds, spec.root.theme ?? "dark", false, []);
      return layout;
    },
    hitTest(x, y) {
      return (
        [...layout.items]
          .reverse()
          .find((i) => i.widget.id && !i.disabled && inside(i.clip, x, y)) ?? null
      );
    },
    focus(id) {
      const item = controls().find((i) => i.widget.id === id);
      if (!item) return false;
      focus = id;
      for (const index of [...item.ancestors].reverse()) {
        const target = controls().find((i) => i.widget.id === id);
        const scroll = layout.scrolls.find((s) => s.index === index);
        const adjustment =
          target.bounds.y < scroll.bounds.y
            ? target.bounds.y - scroll.bounds.y
            : Math.max(0, target.bounds.y + target.bounds.h - scroll.bounds.y - scroll.bounds.h);
        offsets.set(index, clamp((offsets.get(index) ?? 0) + adjustment, 0, scroll.max));
        api.layout(viewport.width, viewport.height, viewport.safeArea, viewport.devicePixelRatio);
      }
      api.layout(viewport.width, viewport.height, viewport.safeArea, viewport.devicePixelRatio);
      return true;
    },
    handleKey(key, { shiftKey = false, text = undefined } = {}) {
      if (!spec) return false;
      if (text !== undefined) return api.editText(text);
      key =
        {
          GamepadDPadUp: "ArrowUp",
          GamepadDPadDown: "ArrowDown",
          GamepadDPadLeft: "ArrowLeft",
          GamepadDPadRight: "ArrowRight",
          GamepadSouth: "Enter",
          NumpadEnter: "Enter",
          " ": "Space",
        }[key] ?? key;
      const list = controls(),
        item = list.find((i) => i.widget.id === focus) ?? list[0];
      if (!item) return false;
      const widget = item.widget;
      const direction = key === "ArrowLeft" ? -1 : key === "ArrowRight" ? 1 : 0;
      if (
        key === "Tab" ||
        key === "ArrowUp" ||
        key === "ArrowDown" ||
        (direction && !["input", "slider", "toggle", "choice"].includes(widget.kind))
      ) {
        const step =
          key === "ArrowUp" || key === "ArrowLeft" || (key === "Tab" && shiftKey) ? -1 : 1;
        const index = list.indexOf(item);
        api.focus(list[(index + step + list.length) % list.length].widget.id);
        return true;
      }
      const activate = key === "Enter" || key === "Space";
      if (widget.kind === "input") {
        const chars = Array.from(widget.value),
          caret = carets.get(widget.id) ?? chars.length;
        if (key === "Enter") return emit("submit", widget, widget.value);
        if (direction || key === "Home" || key === "End") {
          carets.set(
            widget.id,
            key === "Home"
              ? 0
              : key === "End"
                ? chars.length
                : clamp(caret + direction, 0, chars.length),
          );
          return true;
        }
        if (key === "Backspace" || key === "Delete") {
          const at = key === "Backspace" ? caret - 1 : caret;
          if (at >= 0 && at < chars.length) {
            chars.splice(at, 1);
            widget.value = chars.join("");
            carets.set(widget.id, Math.max(0, at));
            return emit("edit", widget, widget.value);
          }
          return true;
        }
        return false;
      }
      if (widget.kind === "button" && activate) return emit("press", widget);
      if (widget.kind === "slider" && direction) {
        const value = clamp(widget.value + direction * (widget.step ?? 5), 0, 100);
        if (value !== widget.value) {
          widget.value = value;
          return emit("change", widget, value);
        }
        return true;
      }
      if (widget.kind === "toggle" && (activate || direction)) {
        const value = direction ? direction > 0 : !widget.value;
        if (value !== widget.value) {
          widget.value = value;
          return emit("toggle", widget, value);
        }
        return true;
      }
      if (widget.kind === "choice" && (activate || direction)) {
        const options = widget.options,
          at = options.findIndex((o) => o.value === widget.value);
        const value = options[(at + (direction || 1) + options.length) % options.length].value;
        if (value !== widget.value) {
          widget.value = value;
          return emit("select", widget, value);
        }
        return true;
      }
      return false;
    },
    editText(text) {
      const widget = controls().find((i) => i.widget.id === focus)?.widget;
      if (widget?.kind !== "input" || typeof text !== "string") return false;
      const chars = Array.from(widget.value),
        at = carets.get(widget.id) ?? chars.length;
      const insertion = Array.from(printable(text)).slice(
        0,
        (widget.maxLength ?? 256) - chars.length,
      );
      if (!insertion.length) return false;
      chars.splice(at, 0, ...insertion);
      widget.value = chars.join("");
      carets.set(widget.id, at + insertion.length);
      return emit("edit", widget, widget.value);
    },
    applyTextInput(text) {
      if (typeof text !== "string" || !api.isEditing()) return;
      let used = bytes(textQueue);
      for (const character of printable(text)) {
        const size = bytes(character);
        if (used + size > 4096) break;
        textQueue += character;
        used += size;
      }
    },
    handlePointer(type, x, y) {
      if (!spec) return false;
      if (type === "up" || type === "cancel" || type === "pointerup" || type === "pointercancel") {
        const held = drag !== null;
        drag = null;
        return held;
      }
      const move = type === "move" || type === "pointermove";
      const item = move ? controls().find((i) => i.widget.id === drag) : api.hitTest(x, y);
      if (!item) return false;
      const widget = item.widget;
      if (!move) {
        focus = widget.id;
        drag = widget.kind === "slider" ? widget.id : null;
      }
      if (widget.kind === "slider") {
        const track = inset(item.bounds, 16 * layout.scale);
        const value = Math.round(clamp((x - track.x) / Math.max(1, track.w)) * 100);
        if (value !== widget.value) {
          widget.value = value;
          emit("change", widget, value);
        }
      } else if (!move && widget.kind !== "input") api.handleKey("Enter");
      else if (!move) carets.set(widget.id, Array.from(widget.value).length);
      return true;
    },
    handleWheel(x, y, deltaY) {
      if (!Number.isFinite(deltaY)) return false;
      const region = [...layout.scrolls]
        .reverse()
        .find((s) => !s.disabled && inside(s.clip, x, y) && s.max > 0);
      if (!region) return false;
      offsets.set(region.index, clamp(region.offset + deltaY, 0, region.max));
      api.layout(viewport.width, viewport.height, viewport.safeArea, viewport.devicePixelRatio);
      return true;
    },
    /** Call after input.step(), before scripts. Mouse positions use the player's normalized coordinates. */
    step(
      input,
      {
        width = viewport.width,
        height = viewport.height,
        safeArea = viewport.safeArea,
        devicePixelRatio = viewport.devicePixelRatio,
      } = {},
    ) {
      action = null;
      api.layout(width, height, safeArea, devicePixelRatio);
      if (!spec) {
        textQueue = "";
        return;
      }
      if (textQueue) {
        const text = textQueue;
        textQueue = "";
        api.editText(text);
      }
      if (!input) return;
      const mouse = input.mousePosition();
      const x = mouse.x * width,
        y = mouse.y * height;
      const wheel = input.scrollDelta();
      if (wheel.y) api.handleWheel(x, y, wheel.y * viewport.devicePixelRatio);
      if (input.wasMousePressed("left")) api.handlePointer("down", x, y);
      else if (input.isMouseDown("left") && drag) api.handlePointer("move", x, y);
      else if (!input.isMouseDown("left")) drag = null;
      for (const key of [
        "Tab",
        "ArrowUp",
        "ArrowDown",
        "ArrowLeft",
        "ArrowRight",
        "Enter",
        "NumpadEnter",
        "Space",
        "Home",
        "End",
        "Backspace",
        "Delete",
        "GamepadDPadUp",
        "GamepadDPadDown",
        "GamepadDPadLeft",
        "GamepadDPadRight",
        "GamepadSouth",
      ]) {
        if (input.wasKeyPressed(key))
          api.handleKey(key, {
            shiftKey: input.isKeyDown("ShiftLeft") || input.isKeyDown("ShiftRight"),
          });
      }
    },
    renderMenu(
      ctx,
      width,
      height,
      safeArea = {},
      devicePixelRatio = globalThis.devicePixelRatio ?? 1,
    ) {
      api.layout(width, height, safeArea, devicePixelRatio);
      if (!spec || !layout.scale) return;
      const s = layout.scale,
        b = layout.bounds,
        palette = palettes[spec.root.theme ?? "dark"];
      ctx.save();
      ctx.fillStyle = "#00000088";
      ctx.fillRect(0, 0, width, height);
      ctx.fillStyle = palette.panel;
      ctx.fillRect(b.x, b.y, b.w, b.h);
      for (const panel of layout.panels) {
        ctx.fillStyle = palettes[panel.theme].panel;
        ctx.fillRect(panel.bounds.x, panel.bounds.y, panel.bounds.w, panel.bounds.h);
      }
      for (const item of layout.items) {
        const { widget: w, bounds: r, clip, disabled, theme } = item,
          p = palettes[theme];
        if (!clip.w || !clip.h) continue;
        ctx.save();
        ctx.beginPath();
        ctx.rect(clip.x, clip.y, clip.w, clip.h);
        ctx.clip();
        ctx.globalAlpha = disabled ? 0.45 : 1;
        if (w.kind !== "label") {
          ctx.fillStyle = p.control;
          ctx.fillRect(r.x, r.y, r.w, r.h);
          if (w.id === focus && !disabled) {
            ctx.strokeStyle = p.accent;
            ctx.lineWidth = Math.max(1, 2 * s);
            ctx.strokeRect(r.x + s, r.y + s, Math.max(0, r.w - 2 * s), Math.max(0, r.h - 2 * s));
          }
        }
        ctx.fillStyle = p.text;
        ctx.textBaseline = "middle";
        ctx.textAlign = "left";
        ctx.font = `${Math.max(1, Math.min((w.size ?? 18) * s, r.h * 0.7))}px system-ui, sans-serif`;
        let text = w.text;
        if (w.kind === "toggle") text += `: ${w.value ? (w.onText ?? "On") : (w.offText ?? "Off")}`;
        if (w.kind === "choice")
          text += `: ${w.options.find((o) => o.value === w.value)?.text ?? ""}`;
        if (w.kind === "input") text += `: ${w.value}${w.id === focus ? "|" : ""}`;
        if (w.kind === "slider") {
          text += `: ${w.value}`;
          const track = inset(r, 16 * s),
            ty = r.y + r.h * 0.78;
          ctx.fillStyle = p.muted;
          ctx.fillRect(track.x, ty, track.w, 3 * s);
          ctx.fillStyle = p.accent;
          ctx.fillRect(track.x, ty, (track.w * w.value) / 100, 3 * s);
          ctx.fillRect(track.x + (track.w * w.value) / 100 - 3 * s, ty - 3 * s, 6 * s, 9 * s);
          ctx.fillStyle = p.text;
        }
        ctx.fillText(
          text,
          r.x + 8 * s,
          r.y + r.h * (w.kind === "slider" ? 0.38 : 0.5),
          Math.max(0, r.w - 16 * s),
        );
        ctx.restore();
      }
      for (const scroll of layout.scrolls) {
        if (!scroll.max) continue;
        const r = scroll.clip,
          fraction = r.h / (r.h + scroll.max),
          thumb = Math.max(8 * s, r.h * fraction);
        ctx.fillStyle = palette.muted;
        ctx.fillRect(
          r.x + r.w - 4 * s,
          r.y + ((r.h - thumb) * scroll.offset) / scroll.max,
          3 * s,
          thumb,
        );
      }
      ctx.restore();
    },
  };
  return api;
}

const BUSES = ["master", "sfx", "music", "ambience", "voice", "ui"];
const fadeValid = (value) => within(value, 0, 60);
const allowed = (spec, keys) => Object.keys(spec).every((key) => keys.includes(key));
const powerFade = (from, to, t) =>
  to >= from
    ? from + (to - from) * Math.sin((t * Math.PI) / 2)
    : to + (from - to) * Math.cos((t * Math.PI) / 2);
function filterSpec(spec) {
  if (spec === null) spec = { mode: "off" };
  if (!record(spec) || !allowed(spec, ["mode", "cutoffHz", "q", "mix", "fadeSeconds"])) return null;
  const result = {
    mode: spec.mode,
    fadeSeconds: spec.fadeSeconds === undefined ? 0 : spec.fadeSeconds,
  };
  if (!fadeValid(result.fadeSeconds)) return null;
  if (result.mode === "off") return allowed(spec, ["mode", "fadeSeconds"]) ? result : null;
  if (!["lowPass", "highPass", "bandPass"].includes(result.mode)) return null;
  Object.assign(result, {
    cutoffHz: spec.cutoffHz,
    q: spec.q === undefined ? 0.7071 : spec.q,
    mix: spec.mix === undefined ? 1 : spec.mix,
  });
  return within(result.cutoffHz, 20, 20000) && within(result.q, 0.5, 10) && within(result.mix, 0, 1)
    ? result
    : null;
}
function auxSpec(spec) {
  if (spec === null) spec = { mode: "off" };
  if (!record(spec)) return null;
  const result = {
    mode: spec.mode,
    fadeSeconds: spec.fadeSeconds === undefined ? 0 : spec.fadeSeconds,
  };
  if (!fadeValid(result.fadeSeconds)) return null;
  if (result.mode === "off") return allowed(spec, ["mode", "fadeSeconds"]) ? result : null;
  if (!["delay", "room"].includes(result.mode)) return null;
  const defaults =
    result.mode === "delay"
      ? { delaySeconds: 0.25, feedback: 0.35, dampingHz: 6000, crossFeed: 0.25, returnGain: 1 }
      : { roomSize: 1, feedback: 0.55, dampingHz: 4500, returnGain: 1 };
  if (!allowed(spec, ["mode", "fadeSeconds", ...Object.keys(defaults)])) return null;
  for (const [key, value] of Object.entries(defaults))
    result[key] = spec[key] === undefined ? value : spec[key];
  if (
    !within(result.feedback, 0, 0.85) ||
    !within(result.dampingHz, 200, 20000) ||
    !within(result.returnGain, 0, 1)
  )
    return null;
  if (
    result.mode === "delay" &&
    (!within(result.delaySeconds, 0.01, 1) || !within(result.crossFeed, 0, 1))
  )
    return null;
  if (result.mode === "room" && !within(result.roomSize, 0.25, 2)) return null;
  return result;
}

/** Plays only existing player.clips entries. No oscillators or new audio material. */
export function createAudioMixer(player = {}, mixerOptions = {}) {
  player.buses ??= {};
  for (const bus of BUSES) player.buses[bus] ??= 1;
  player.busNodes ??= {};
  let filters = Object.fromEntries(BUSES.map((b) => [b, { mode: "off" }]));
  const sends = Object.fromEntries(BUSES.slice(1).map((b) => [b, 0]));
  let aux = { mode: "off" },
    graph = null,
    graphContext = null,
    generation = 0,
    current = null,
    pending = null;
  const voices = new Set(),
    ramps = new WeakMap(),
    streamStats = createStreamStats();
  let transition = null;
  function valueAt(param, time) {
    const r = ramps.get(param);
    if (!r) return Number.isFinite(param.value) ? param.value : 0;
    const t = clamp((time - r.start) / Math.max(1e-9, r.end - r.start));
    if (r.curve === "equalPower") return powerFade(r.from, r.to, t);
    return r.from + (r.to - r.from) * t;
  }
  function ramp(
    param,
    value,
    seconds = 0,
    start = player.audio?.currentTime ?? 0,
    curve = "linear",
    explicitFrom,
  ) {
    if (!param) return;
    const from = explicitFrom ?? valueAt(param, start);
    if (seconds > 0) {
      param.cancelScheduledValues?.(start);
      param.setValueAtTime?.(from, start);
      if (curve === "equalPower" && param.setValueCurveAtTime) {
        const values = Float32Array.from({ length: 65 }, (_, i) => powerFade(from, value, i / 64));
        param.setValueCurveAtTime(values, start, seconds);
      } else param.linearRampToValueAtTime?.(value, start + seconds);
    } else if (start > (player.audio?.currentTime ?? 0)) param.setValueAtTime?.(value, start);
    else {
      param.cancelScheduledValues?.(start);
      param.value = value;
    }
    ramps.set(param, { from, to: value, start, end: start + seconds, curve });
  }
  // Initial clip envelopes intentionally do not cancel an empty AudioParam timeline.
  function envelope(param, from, to, start, seconds, curve) {
    if (!seconds) {
      param.value = to;
      ramps.set(param, { from: to, to, start, end: start, curve });
      return;
    }
    param.setValueAtTime(from, start);
    if (curve === "equalPower" && param.setValueCurveAtTime) {
      param.setValueCurveAtTime(
        Float32Array.from({ length: 65 }, (_, i) => powerFade(from, to, i / 64)),
        start,
        seconds,
      );
    } else param.linearRampToValueAtTime(to, start + seconds);
    ramps.set(param, { from, to, start, end: start + seconds, curve });
  }
  function applyFilter(bus) {
    const nodes = graph?.buses[bus];
    if (!nodes) return;
    const spec = filters[bus],
      wet = spec.mode === "off" ? 0 : spec.mix;
    if (spec.mode !== "off") {
      nodes.filter.type = { lowPass: "lowpass", highPass: "highpass", bandPass: "bandpass" }[
        spec.mode
      ];
      ramp(nodes.filter.frequency, spec.cutoffHz, spec.fadeSeconds);
      ramp(nodes.filter.Q, spec.q, spec.fadeSeconds);
    }
    ramp(nodes.wet.gain, wet, spec.fadeSeconds);
    ramp(nodes.dry.gain, 1 - wet, spec.fadeSeconds);
  }
  function applyAux() {
    if (!graph) return;
    const { lanes, returns, input } = graph.aux;
    ramp(input.gain, aux.mode === "off" ? 0 : 1);
    ramp(returns.gain, aux.mode === "off" ? 0 : aux.returnGain, aux.fadeSeconds);
    if (aux.mode === "off") {
      for (const lane of lanes) {
        ramp(lane.feedback.gain, 0);
        ramp(lane.cross.gain, 0);
      }
      return;
    }
    lanes.forEach((lane, index) => {
      // Two decorrelated taps, with stereo cross-feedback and damped feedback.
      ramp(
        lane.delay.delayTime,
        aux.mode === "delay" ? aux.delaySeconds : (index ? 0.043 : 0.031) * aux.roomSize,
      );
      ramp(lane.damping.frequency, aux.dampingHz);
      const cross = aux.mode === "delay" ? aux.crossFeed : 0.35;
      ramp(lane.feedback.gain, aux.feedback * (1 - cross));
      ramp(lane.cross.gain, aux.feedback * cross);
    });
  }
  function ensureGraph() {
    const ctx = player.audio;
    if (!ctx) return null;
    if (graphContext === ctx) return graph;
    // Hosts with basic audio-only mocks can still exercise clip playback.
    if (!ctx.createBiquadFilter || !ctx.createDelay || !ctx.destination) return null;
    graphContext = ctx;
    const buses = {};
    for (const bus of BUSES) {
      const input = ctx.createGain(),
        dry = ctx.createGain(),
        wet = ctx.createGain(),
        filter = ctx.createBiquadFilter(),
        output = ctx.createGain();
      input.gain.value = player.buses[bus];
      input.connect(dry);
      input.connect(filter);
      filter.connect(wet);
      dry.connect(output);
      wet.connect(output);
      buses[bus] = { input, dry, wet, filter, output };
      player.busNodes[bus] = input;
    }
    buses.master.output.connect(ctx.destination);
    for (const bus of BUSES.slice(1)) buses[bus].output.connect(buses.master.input);
    const auxInput = ctx.createGain(),
      returns = ctx.createGain();
    returns.gain.value = 0;
    const lanes = [0, 1].map(() => ({
      delay: ctx.createDelay(2),
      damping: ctx.createBiquadFilter(),
      feedback: ctx.createGain(),
      cross: ctx.createGain(),
    }));
    const merger = ctx.createChannelMerger?.(2);
    const splitter = ctx.createChannelSplitter?.(2);
    if (splitter) auxInput.connect(splitter);
    lanes.forEach((lane, index) => {
      lane.damping.type = "lowpass";
      if (splitter) splitter.connect(lane.delay, index, 0);
      else auxInput.connect(lane.delay);
      lane.delay.connect(lane.damping);
      lane.damping.connect(lane.feedback);
      lane.feedback.connect(lane.delay);
      lane.damping.connect(lane.cross);
      lane.cross.connect(lanes[1 - index].delay);
      if (merger) lane.damping.connect(merger, 0, index);
      else lane.damping.connect(returns);
    });
    if (merger) merger.connect(returns);
    returns.connect(buses.master.input);
    const sendNodes = {};
    for (const bus of BUSES.slice(1)) {
      const send = ctx.createGain();
      send.gain.value = sends[bus];
      buses[bus].output.connect(send);
      send.connect(auxInput);
      sendNodes[bus] = send;
    }
    graph = { buses, sends: sendNodes, aux: { input: auxInput, returns, lanes, merger, splitter } };
    for (const bus of BUSES) applyFilter(bus);
    applyAux();
    return graph;
  }
  function stopVoice(voice, seconds = 0, start = player.audio?.currentTime ?? 0, curve = "linear") {
    if (!voice || voice.stopped) return;
    if (seconds > 0) {
      ramp(voice.gain.gain, 0, seconds, start, curve);
      if (voice.stream) voice.stream.stop(seconds, start, curve);
      else voice.source.stop(start + seconds);
    } else {
      voice.stopped = true;
      voices.delete(voice);
      if (voice.stream) voice.stream.stop(0, start, curve);
      else voice.source.stop();
    }
  }
  function spatialParams(position, maxDistance, fullVolumeRadius) {
    if (!position) return { attenuation: 1, panValue: 0 };
    const eye = player.camera?.position ?? [0, 0, 0],
      target = player.camera?.target ?? [0, 0, -1];
    const delta = position.map((v, i) => v - eye[i]),
      distance = Math.hypot(...delta);
    const range =
      Number.isFinite(maxDistance) && maxDistance > 0 ? Math.max(0.1, maxDistance) : 20;
    const near =
      within(fullVolumeRadius, 0, range) && fullVolumeRadius < range ? fullVolumeRadius : 0;
    const attenuation = (1 - clamp((distance - near) / (range - near))) ** 2;
    const f = target.map((v, i) => v - eye[i]),
      up = player.camera?.up ?? [0, 1, 0];
    const right = [
      f[1] * up[2] - f[2] * up[1],
      f[2] * up[0] - f[0] * up[2],
      f[0] * up[1] - f[1] * up[0],
    ];
    const panValue = clamp(
      delta.reduce((sum, v, i) => sum + v * right[i], 0) /
        (distance * Math.hypot(...right) || 1),
      -1,
      1,
    );
    return { attenuation, panValue };
  }
  async function startClip(
    name,
    {
      volume = 1,
      pitch = 1,
      bus = "sfx",
      position = null,
      maxDistance = 20,
      fullVolumeRadius = 0,
      music = false,
      looping = false,
      fadeSeconds = 0,
      curve = "linear",
      startDelay = 0,
      offset = 0,
      token = generation,
    } = {},
  ) {
    const ctx = player.audio;
    if (!ctx) return null;
    const clip = player.clips?.get?.(name);
    if (!clip) return null;
    try {
      if (clip.stream === true) {
        if (!clip.url || (music && generation !== token)) return null;
        ensureGraph();
        const gain = ctx.createGain();
        const { attenuation, panValue } = spatialParams(position, maxDistance, fullVolumeRadius);
        const targetGain = volume * (clip.gain ?? 1) * attenuation;
        gain.gain.value = targetGain;
        let pan = null;
        if (position && ctx.createStereoPanner) {
          pan = ctx.createStereoPanner();
          pan.pan.value = panValue;
          gain.connect(pan);
          pan.connect(player.busNodes[bus]);
        } else gain.connect(player.busNodes[bus]);
        const start = ctx.currentTime + startDelay;
        const streamCfg = { ...(player.streamOptions || {}), ...(mixerOptions.stream || {}) };
        const cachedHeader = clip._streamHeaderUrl === clip.url ? clip.header : null;
        const voice = {
          source: null,
          stream: null,
          gain,
          pan,
          start,
          offset,
          pitch,
          name,
          targetGain,
          music,
          stopped: false,
        };
        const streamHandle = startWavStreamVoice(ctx, clip.url, gain, {
          header: cachedHeader,
          pitch,
          looping,
          startTime: start,
          offsetSeconds: offset,
          chunkFrames: streamCfg.chunkFrames,
          lookaheadChunks: streamCfg.lookaheadChunks,
          probeBytes: streamCfg.probeBytes,
          fetchImpl: streamCfg.fetch ?? globalThis.fetch,
          stats: streamStats,
          onHeader(header) {
            clip.header = header;
            clip._streamHeaderUrl = clip.url;
            if (Number.isFinite(header.duration) && header.duration > 0) {
              voice.offset = looping
                ? offset % header.duration
                : Math.min(offset, Math.max(0, header.duration - 1e-6));
            } else {
              voice.offset = 0;
            }
          },
          onEnded() {
            voice.stopped = true;
            voices.delete(voice);
            gain.disconnect?.();
            pan?.disconnect?.();
            if (current === voice) {
              current = null;
              player.music = player.musicRamp = null;
            }
          },
          onError(error) {
            player.onAudioError?.(error, name);
          },
        });
        voice.source = streamHandle;
        voice.stream = streamHandle;
        voices.add(voice);
        if (music) {
          envelope(gain.gain, fadeSeconds ? 0 : targetGain, targetGain, start, fadeSeconds, curve);
          current = voice;
          player.music = streamHandle;
          player.musicRamp = {
            gain: gain.gain,
            start,
            end: start + fadeSeconds,
            from: fadeSeconds ? 0 : targetGain,
            to: targetGain,
          };
        }
        const ok = await streamHandle.ready;
        if (!ok) return null;
        return voice;
      }
      if (clip.bytes) clip.buffer ??= ctx.decodeAudioData(clip.bytes.slice(0));
      else if (!clip.buffer) {
        const { frequency_hz: frequency, duration_secs: seconds } = clip;
        if (!Number.isFinite(frequency) || frequency <= 0 || typeof ctx.createBuffer !== "function")
          return null;
        const rate = ctx.sampleRate || 44100,
          duration = Number.isFinite(seconds) && seconds > 0 ? clamp(seconds, 0.01, 10) : 0.2,
          frames = Math.max(1, Math.round(rate * duration)),
          tone = ctx.createBuffer(1, frames, rate),
          samples = tone.getChannelData(0),
          fadeIn = Math.min(rate * 0.005, frames * 0.1),
          fadeOut = Math.min(rate * 0.01, frames * 0.2),
          step = (2 * Math.PI * (frequency % rate)) / rate;
        for (let i = 0; i < frames; i++) {
          const envelope = Math.min(1, i / fadeIn, (frames - 1 - i) / fadeOut);
          samples[i] = Math.sin(step * i) * envelope;
        }
        clip.buffer = tone;
      }
      const buffer = await clip.buffer;
      if (music && generation !== token) return null;
      ensureGraph();
      const source = ctx.createBufferSource(),
        gain = ctx.createGain();
      source.buffer = buffer;
      source.playbackRate.value = pitch;
      source.loop = looping;
      const { attenuation, panValue } = spatialParams(position, maxDistance, fullVolumeRadius);
      const targetGain = volume * (clip.gain ?? 1) * attenuation;
      gain.gain.value = targetGain;
      source.connect(gain);
      if (position && ctx.createStereoPanner) {
        const pan = ctx.createStereoPanner();
        pan.pan.value = panValue;
        gain.connect(pan);
        pan.connect(player.busNodes[bus]);
      } else gain.connect(player.busNodes[bus]);
      const start = ctx.currentTime + startDelay;
      const duration = buffer.duration;
      offset =
        Number.isFinite(duration) && duration > 0
          ? looping
            ? offset % duration
            : Math.min(offset, Math.max(0, duration - 1e-6))
          : 0;
      const voice = { source, gain, start, offset, pitch, name, targetGain, music, stopped: false };
      voices.add(voice);
      source.onended = () => {
        voices.delete(voice);
        source.disconnect?.();
        gain.disconnect?.();
        if (current === voice) {
          current = null;
          player.music = player.musicRamp = null;
        }
      };
      if (music) {
        envelope(gain.gain, fadeSeconds ? 0 : targetGain, targetGain, start, fadeSeconds, curve);
        current = voice;
        player.music = source;
        player.musicRamp = {
          gain: gain.gain,
          start,
          end: start + fadeSeconds,
          from: fadeSeconds ? 0 : targetGain,
          to: targetGain,
        };
      }
      source.start(start, offset);
      return voice;
    } catch (error) {
      player.onAudioError?.(error, name);
      return null;
    }
  }
  const api = {
    setAudioBusVolume(bus, volume, fadeSeconds = 0) {
      if (!BUSES.includes(bus) || !Number.isFinite(volume) || !fadeValid(fadeSeconds)) return false;
      player.buses[bus] = clamp(volume, 0, 2);
      ensureGraph();
      ramp(player.busNodes[bus]?.gain, player.buses[bus], fadeSeconds);
      return true;
    },
    getAudioBusVolume: (bus) => (BUSES.includes(bus) ? player.buses[bus] : 1),
    setAudioBusFilter(bus, spec) {
      const next = filterSpec(spec);
      if (!BUSES.includes(bus) || !next) return false;
      filters[bus] = next;
      ensureGraph();
      applyFilter(bus);
      return true;
    },
    getAudioBusFilter: (bus) => clone(Object.hasOwn(filters, bus) ? filters[bus] : { mode: "off" }),
    setAudioAuxEffect(spec) {
      const next = auxSpec(spec);
      if (!next) return false;
      aux = next;
      ensureGraph();
      applyAux();
      return true;
    },
    getAudioAuxEffect: () => clone(aux),
    setAudioBusSend(bus, amount, fadeSeconds = 0) {
      if (!Object.hasOwn(sends, bus) || !within(amount, 0, 1) || !fadeValid(fadeSeconds))
        return false;
      sends[bus] = amount;
      ensureGraph();
      ramp(graph?.sends[bus]?.gain, amount, fadeSeconds);
      return true;
    },
    getAudioBusSend: (bus) => (Object.hasOwn(sends, bus) ? sends[bus] : 0),
    playSound(name, volume = 1, pitch = 1, bus = "sfx") {
      if (!BUSES.slice(1).includes(bus) || !Number.isFinite(volume) || !Number.isFinite(pitch))
        return;
      return startClip(name, { volume: clamp(volume, 0, 2), pitch: clamp(pitch, 0.125, 8), bus });
    },
    playSoundOnBus(name, bus, volume = 1, pitch = 1) {
      return api.playSound(name, volume, pitch, bus);
    },
    playSoundAt(
      name,
      position,
      volume = 1,
      pitch = 1,
      maxDistance = 20,
      fullVolumeRadius = 0,
      bus = "sfx",
    ) {
      if (
        !Array.isArray(position) ||
        position.length !== 3 ||
        !position.every(Number.isFinite) ||
        !BUSES.slice(1).includes(bus) ||
        !Number.isFinite(volume) ||
        !Number.isFinite(pitch)
      )
        return;
      return startClip(name, {
        volume: clamp(volume, 0, 2),
        pitch: clamp(pitch, 0.125, 8),
        position,
        maxDistance,
        fullVolumeRadius,
        bus,
      });
    },
    playMusic(name, volume = 1, looping = true, pitch = 1, fadeInSeconds = 0) {
      if (
        typeof name !== "string" ||
        !name.trim() ||
        !Number.isFinite(volume) ||
        !Number.isFinite(pitch)
      )
        return;
      api.stopMusic();
      const options = {
        volume: clamp(volume, 0, 2),
        pitch: clamp(pitch, 0.125, 8),
        looping,
        music: true,
        bus: "music",
        fadeSeconds: Number.isFinite(fadeInSeconds) && fadeInSeconds > 0 ? fadeInSeconds : 0,
        token: generation,
      };
      if (!player.audio) {
        pending = { name, options };
        return;
      }
      return startClip(name, options);
    },
    stopMusic(fadeOutSeconds = 0) {
      generation++;
      pending = null;
      transition = null;
      const seconds = Number.isFinite(fadeOutSeconds) && fadeOutSeconds > 0 ? fadeOutSeconds : 0;
      // Include outgoing crossfade voices so a second transition cannot leave a track playing.
      for (const voice of [...voices]) if (voice.music || voice === current) stopVoice(voice, seconds);
      if (current) {
        const r = ramps.get(current.gain.gain);
        if (seconds && r)
          player.musicRamp = {
            gain: current.gain.gain,
            start: r.start,
            end: r.end,
            from: r.from,
            to: 0,
          };
      }
      if (!seconds) {
        current = null;
        player.music = player.musicRamp = null;
      }
    },
    stopAllSounds(fadeOutSeconds = 0) {
      generation++;
      pending = null;
      transition = null;
      const seconds = Number.isFinite(fadeOutSeconds) && fadeOutSeconds > 0 ? fadeOutSeconds : 0;
      for (const voice of [...voices]) stopVoice(voice, seconds);
      if (!seconds) {
        current = null;
        player.music = player.musicRamp = null;
      }
    },
    transitionMusic(spec) {
      if (
        !record(spec) ||
        !allowed(spec, [
          "clip",
          "volume",
          "looping",
          "pitch",
          "fadeSeconds",
          "mode",
          "curve",
          "continuity",
        ])
      )
        return false;
      const next = {
        volume: 0.6,
        looping: true,
        pitch: 1,
        fadeSeconds: 0.5,
        mode: "crossfade",
        curve: "equalPower",
        continuity: "restart",
        ...spec,
      };
      if (
        typeof next.clip !== "string" ||
        !next.clip.trim() ||
        !within(next.volume, Number.MIN_VALUE, 2) ||
        !within(next.pitch, 0.125, 8) ||
        !fadeValid(next.fadeSeconds) ||
        typeof next.looping !== "boolean" ||
        !["crossfade", "fadeOutIn", "replace", "immediate"].includes(next.mode) ||
        !["linear", "equalPower"].includes(next.curve) ||
        !["restart", "syncTime"].includes(next.continuity)
      )
        return false;
      if (
        !player.clips?.has?.(next.clip) &&
        !player.scene?.audio?.some((clip) => clip.name === next.clip)
      )
        return false;
      const ctx = player.audio,
        now = ctx?.currentTime ?? 0,
        outgoing = current;
      const offset =
        next.continuity === "syncTime" && outgoing
          ? outgoing.offset + Math.max(0, now - outgoing.start) * outgoing.pitch
          : 0;
      generation++;
      pending = null;
      transition = { ...next };
      const duration = next.mode === "replace" || next.mode === "immediate" ? 0 : next.fadeSeconds;
      const outDuration = next.mode === "fadeOutIn" ? duration / 2 : duration;
      for (const voice of [...voices])
        if (voice.music || voice === outgoing) stopVoice(voice, outDuration, now, next.curve);
      const options = {
        volume: next.volume,
        looping: next.looping,
        pitch: next.pitch,
        bus: "music",
        music: true,
        fadeSeconds: next.mode === "fadeOutIn" ? duration / 2 : duration,
        curve: next.curve,
        startDelay: next.mode === "fadeOutIn" ? duration / 2 : 0,
        offset,
        token: generation,
      };
      if (!ctx) pending = { name: next.clip, options };
      else void startClip(next.clip, options);
      return true;
    },
    getMusicTransition: () => (transition ? { ...transition } : null),
    getStreamStats: () => ({ ...streamStats }),
    dispose() {
      api.stopAllSounds(0);
    },
    unlockAudio() {
      if (!player.audio) {
        const Constructor = globalThis.AudioContext ?? globalThis.webkitAudioContext;
        if (!Constructor) return false;
        player.audio = new Constructor();
      }
      ensureGraph();
      try {
        player.audio.resume?.()?.catch?.(() => {});
      } catch {
        /* The next gesture can retry resume. */
      }
      if (pending) {
        const request = pending;
        pending = null;
        void startClip(request.name, request.options);
      }
      return true;
    },
    getGraph: () => ensureGraph(),
  };
  return api;
}

/** No event listeners are installed. The host owns event lifecycle and canvas sizing. */
export function createUiAudioInput(player, previous) {
  const held = heldControls(previous?.held),
    input = createInputSystem(player, held),
    menu = createMenuSystem(player),
    audio = createAudioMixer(player);
  return {
    menu,
    audio,
    held,
    input,
    renderMenu: menu.renderMenu,
    step(viewport = {}) {
      input.step(viewport.getGamepads);
      const wasEditing = menu.isEditing();
      menu.step(input, viewport);
      return wasEditing || menu.isEditing();
    },
    applyTextInput: menu.applyTextInput,
  };
}
