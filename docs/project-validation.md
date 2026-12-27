# Validate a project before packaging

Run `kardyn validate` from a terminal or CI job to check the project without opening a window, requesting a GPU or advancing the simulation.

```sh
kardyn validate examples/animated-3d
kardyn validate examples/animated-3d/scene.toml --json
kardyn validate examples/animated-3d --affected-by assets/robot_arm.bin
```

Pass a directory containing `scene.toml`, or name a TOML or JSON entry scene directly. Its parent folder is the project root. A successful check prints the number of distinct files and their combined size in bytes. Failures return a nonzero exit code and diagnostics on standard error. Validation leaves the project, project ID and player saves untouched.

## Find the impact of an asset change

The last command above lists `assets/robot_arm.gltf` and `scene.toml`. Changing the binary buffer affects the mesh that reads it and the scene that uses the mesh. Supply the changed file relative to the project root. The file must exist in the graph. The report lists direct and indirect consumers once each and omits the changed file itself, even if a level links back to it.

Use `--json` for a stable report. Version 1 has these fields.

| Field | Meaning |
| --- | --- |
| `schema_version` | Report format version |
| `entry_scene` | Project-relative entry path |
| `project_id` | UUID in `kardyn.project`, or `null` when absent |
| `total_bytes` | Total size of unique dependency files including the entry |
| `files` | Map from relative paths to `kinds`, `bytes`, `sha256` and direct `dependencies` |
| `affected` | Sorted consumer paths, present when `--affected-by` is supplied |

The file keys and dependency lists are sorted, use forward slashes and exclude timestamps and absolute paths. Compare `sha256` per file between builds. A file can serve several roles, such as a texture referenced by a material and embedded by reference in a glTF model.

## What validation checks

- Kardyn parses every reachable scene, merges its prefabs and checks scene fields, entity references, physics setup and animation bindings. Include transition targets in the scene's `[scene]` table with `scenes = ["level2.toml"]`. Cyclic scene links are supported. Assets inherited from prefabs are recorded on the scene that uses them after overrides.
- Script modules load through the native resolver. It evaluates top-level module code, resolves transitive imports and skips gameplay hooks including `onInit`. Run validation on trusted projects. Type-only imports disappear during transpilation. This command does not perform TypeScript type checking.
- The shared packaging traversal follows declared fonts, audio, tilemaps, skyboxes, textures, meshes, mesh colliders and external glTF buffers and images. Validation also decodes visual meshes, PNGs, audio and fonts. Keep paths relative, preserve filename case and use files inside the project root. A link to a differently named local file can break after relocation, so use the real path.
- If present, `kardyn.project` must contain a nonzero UUID in the original text format or [schema 1 JSON](v0.24.0.md). It is project metadata and is excluded from the dependency files. A packaged directory can be validated by passing its entry scene. Its manifest and any bundled replay are outside the scene graph.

Only declared links and modules resolved at load time can be discovered. Use `kardyn test --headless` to exercise gameplay and `kardyn package --verify` to check determinism when building a bundle. Use `kardyn verify` on the completed bundle to check the manifest.

## Trace a broken dependency (v0.19.0 in development)

Use the CLI built from this checkout for these checks. A failed `validate --json` leaves standard output empty. Read standard error from the scene down to the file that failed. For example, a missing texture inherited by a crate produces a chain like this on Linux.

```text
Error: checking dependencies of /game/scene.toml

Caused by:
    0: entity 'crate' render.texture inherited from prefab '/game/prefabs/box.toml'
    1: missing referenced asset '/game/box.png' (Texture), used by /game/scene.toml
    2: No such file or directory (os error 2)
```

- For a missing or malformed prefab, check the named instance and its `prefab` path. Inherited asset paths resolve from the scene directory. An explicit override replaces just that field. For example, changing the crate's color still inherits the texture.
- For a corrupt asset, look for `invalid asset` and the decoder error. Mesh diagnostics include the referring `render.mesh` or `collider.mesh`, the glTF file and the missing resource, truncated buffer or unreadable external image. Other locations include `scene.font`, `lighting.skybox`, named tilemaps and audio clips.
- A missing entry module identifies its `[[scripts]]` path. For a broken import, open the importing module and check the quoted specifier. Use `./` or `../`, stay inside the project and reference the real file. Extensionless paths and directory indexes work.

The report still uses schema version 1. For the example above, after fixing the texture, `kardyn validate . --affected-by box.png` lists both `prefabs/box.toml` and `scene.toml`. A scene that overrides the texture can still depend on the prefab without consuming that texture.

## Rebuild safely (v0.19.0 in development)

`package` and `export` accept the same project directory or exact entry file as `validate`. They run the shared dependency checks before publishing. Use a dedicated directory for each bundle, web site, Android project or iOS project. A non-empty output requires `--force`. A successful replacement removes old files, including unrelated files in that output. Keep the project, source assets and replay outside the destination. Symlink destinations are rejected.

Native export checks the named executable and leaves other files in its directory alone. With `--force`, it finishes and syncs a temporary executable before replacing the previous one. Directory builds stage the complete replacement on the destination filesystem. A validation, verification or staging failure leaves the previous build intact.

Follow the [Relay Garden walkthrough](v0.19.0.md#verify-relay-garden) to validate, replay, package, verify and run both exports.
