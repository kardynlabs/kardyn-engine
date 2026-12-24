# Localization

Run `kardyn run examples/soundcheck-2d/profile.toml --window` in the desktop archive to change languages and save a display name.

`world.i18n` uses Rust catalogs in the native scripting runtime. The [browser player](browser.md) exposes the same catalog API. Catalogs contain plain Unicode strings and do not depend on scene schema, filesystem access, or external packages.

```ts
import type { WorldApi } from "./sdk/kardyn";

export function onInit(world: WorldApi) {
  world.assert(world.i18n.configure({
    fallback: "en",
    locale: "es-MX",
    catalogs: {
      en: { greeting: "Hi {name}", play: "Play" },
      es: { greeting: "Hola {name}", play: "Jugar" },
      "es-MX": { greeting: "¡Qué tal, {name}!" },
    },
  }), "Valid catalogs");
  world.ui.setMenu({
    width: 320, height: 120,
    root: { kind: "button", id: "play", text: world.i18n.t("play") },
  });
}

export function onFixedUpdate(world: WorldApi) {
  world.ui.text(0.05, 0.05, world.i18n.t("greeting", { name: "Renée" }));
}
```

`configure(config): boolean` replaces the complete configuration atomically. Missing fields, unknown fields, wrong types, invalid tags, or exceeded limits return `false` and preserve all previous catalogs and the current locale. `setLocale(locale): boolean` changes only the active locale. A locale without a catalog is valid. `locale(): string` returns the normalized lowercase tag, initially `en`.

Locale tags contain a 2 to 8 letter ASCII language followed by optional hyphen-separated ASCII alphanumeric subtags of 1 to 8 characters. Tags have at most 63 bytes. Underscores, spaces and empty subtags are invalid. Tags are case insensitive and stored lowercase. Two catalog names that normalize to the same tag are rejected. This validates a bounded tag syntax without a registry of language names.

`t(key, params?): string` checks the exact active locale, its primary language, and the exact configured fallback, in that order. For `zh-Hant-TW`, lookup checks `zh-hant-tw`, then `zh`, then the fallback. It does not infer intermediate tags or the fallback's language. An existing empty translation is valid. If no entry exists, the literal key is returned.

Placeholders use `{name}` and exact, case-sensitive parameter keys. Supplied values are inserted once without interpreting braces inside those values. Missing parameters remain visible as `{name}`. There are no plural rules, date formatting, escaping directives, recursive expansion, or automatic language detection. Non-string parameter values, null, arrays, or exceeded parameter/output limits return the literal key. An invalid non-string key supplied from untyped JavaScript returns an empty string.

Limits are measured in UTF-8 bytes:

| Item | Limit |
| --- | --- |
| Serialized configuration | 1 MiB |
| Catalogs | 32 |
| Entries across catalogs | 4,096 |
| Translation key or parameter name | 256 bytes, nonempty, no control characters |
| Individual translation or parameter value | 8,192 bytes |
| Total catalog key and value bytes | 512 KiB |
| Parameter count | 64 |
| Serialized parameters and total parameter name/value bytes | 64 KiB each |
| Interpolated result | 64 KiB |

Catalogs and locale survive scene transitions. Save slots do not overwrite them. Replays start with fresh catalogs and execute the same script configuration and locale changes, independent of machine preferences. A fresh simulation starts with locale/fallback `en` and empty catalogs.

Applications choose whether to persist a locale using existing settings APIs:

```ts
const stored = world.settings.get("locale");
if (!world.hasReplay && !world.isTest && stored !== null) world.i18n.setLocale(stored);
// On a user preference change:
if (world.i18n.setLocale("es-MX")) world.settings.set("locale", world.i18n.locale());
```

Configure catalogs first, then apply a stored preference. For replayable language selection, make changes from script-observed menu/input actions so the same replay selects the same language. Retained menus contain the strings supplied when built: rebuild a menu after changing locale. Immediate HUD text can call `t` each tick. Unicode catalog storage and interpolation preserve text, while visible glyph coverage and text layout depend on the renderer's font support.

Rust users can reuse `kardyn_core::localization::{Localization, LocalizationConfig}` directly. `configure`, `configure_json`, `set_locale`, `locale`, `t`, and `t_json` follow the same validation and lookup rules. Native `t` accepts a `BTreeMap<String, String>` of parameters.
