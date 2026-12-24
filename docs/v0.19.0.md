# Upgrade to Kardyn v0.19.0

Kardyn v0.19.0 focuses on the project workflow from clean checkout to verified desktop and browser builds. Validation traces broken assets and imports back to their owning scene, entity, prefab or script, and forced re-exports preserve the last working build on failure.

## Verify Relay Garden end to end

Extract the v0.19.0 desktop archive and run from a clean working directory. On Windows, use `.\kardyn.exe`, `.\dist\native\relay-garden.exe` and `py` for Python if needed.

```sh
KARDYN=/absolute/path/to/kardyn
"$KARDYN" init relay-garden --template top-down-2d
"$KARDYN" validate relay-garden
"$KARDYN" validate relay-garden --json
cd relay-garden
"$KARDYN" test --headless scene.toml --replay replay.json
"$KARDYN" inspect scene.toml --ticks 120 --replay replay.json
"$KARDYN" package scene.toml --out ../dist/bundle --replay replay.json --verify
"$KARDYN" verify ../dist/bundle
"$KARDYN" export --native scene.toml --out ../dist/native --name relay-garden
../dist/native/relay-garden --headless --ticks 120 --replay replay.json
"$KARDYN" export --web scene.toml --out ../dist/web
python3 -m http.server 8080 --bind 127.0.0.1 --directory ../dist/web
```

The [top-down starter](top-down-2d.md) now creates `replay.json` named for the project. It holds `KeyD` for 30 ticks, switches to `ArrowUp` for 30 ticks and releases both at tick 61. Confirm `deterministic=true` and a HUD entry reading `Score: 2` at tick 120.

Open [Relay Garden locally](http://127.0.0.1:8080/) and move right, then up to collect two sparks. The web export includes `index.html`, `scene.json`, `assets/script.js` and a `manifest.json` with byte counts and SHA-256 hashes.

## Dependency diagnostics and safe re-exports

- Validation keeps `schema_version` at `1` while adding richer error provenance. Direct and inherited asset errors identify the scene, entity, field and prefab; external glTF errors name the referencing mesh; broken imports name the importing script and specifier. See [project validation](project-validation.md).
- `validate`, `package` and `export` all accept a project directory containing `scene.toml` as well as an explicit TOML or JSON scene path.
- `kardyn export` now supports `--force` across `--web`, `--native`, `--android` and `--ios`, matching `kardyn package --force`. Every forced rebuild validates and stages into a temporary directory before replacing the destination, leaving the previous working build intact if anything fails.
- Browser exports now stage declared fonts into `assets/`, support JSON entry scenes, embed an inline SVG favicon to avoid `/favicon.ico` 404 console noise, and accept `NumpadEnter` alongside `Enter` in browser menus and Sparkshift.

```sh
"$KARDYN" export --web . --out ../dist/web --force
"$KARDYN" export --native . --out ../dist/native --name relay-garden --force
```

Stop any local HTTP server before replacing a web export directory. A forced directory export replaces the entire destination tree, so keep hand edits outside `--out`.
