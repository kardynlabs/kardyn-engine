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
- If present, `kardyn.project` must contain a nonzero UUID. It is project metadata and is excluded from the dependency files. A packaged directory can be validated by passing its entry scene. Its manifest and any bundled replay are outside the scene graph.

Only declared links and modules resolved at load time can be discovered. Use `kardyn test --headless` to exercise gameplay and `kardyn package --verify` to check determinism when building a bundle. Use `kardyn verify` on the completed bundle to check the manifest.
