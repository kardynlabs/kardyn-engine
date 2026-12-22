//! Dependency traversal shared by packaging, native exports and headless validation.

use crate::fingerprint;
use anyhow::{Context, Result, ensure};
use kardyn_core::{ColliderShape, Scene};
use kardyn_render::{assets, font::FontAtlas};
use kardyn_runtime::Simulation;
use kardyn_script::ScriptSnapshot;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub struct Options {
    /// Entry scene (.toml or .json) or directory containing scene.toml.
    scene: PathBuf,
    /// Print a versioned graph with project-relative paths and file hashes.
    #[arg(long)]
    json: bool,
    /// List all files that depend on this project-relative file, including indirectly.
    #[arg(long, value_name = "PATH")]
    affected_by: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Audio,
    Collider,
    Font,
    Mesh,
    MeshResource,
    Prefab,
    Scene,
    Script,
    Texture,
}

#[derive(Default)]
struct Node {
    kinds: BTreeSet<Kind>,
    dependencies: BTreeSet<PathBuf>,
    eager_audio: bool,
    streamed_audio: bool,
}

/// Compare declared paths with the canonical files a standalone bundle can carry.
fn normalized(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for part in path.components() {
        if part == std::path::Component::ParentDir {
            result.pop();
        } else {
            result.push(part);
        }
    }
    result
}

/// Canonical paths are the identities used by the scene loader and module resolver.
pub(crate) struct Graph<'a> {
    root: &'a Path,
    nodes: BTreeMap<PathBuf, Node>,
    strict: bool,
}

impl<'a> Graph<'a> {
    pub(crate) fn discover(
        entry: &'a Path,
        scene: &Scene,
        scripts: &ScriptSnapshot,
        strict: bool,
    ) -> Result<Self> {
        let mut graph = Graph {
            root: entry.parent().context("scene has no parent")?,
            nodes: BTreeMap::new(),
            strict,
        };
        graph
            .nodes
            .entry(entry.to_owned())
            .or_default()
            .kinds
            .insert(Kind::Scene);
        let mut pending = vec![entry.to_owned()];
        let mut visited = BTreeSet::new();
        while let Some(path) = pending.pop() {
            // A level can transition back to its parent. Keep the edge, visit each scene once.
            if !visited.insert(path.clone()) {
                continue;
            }
            let linked;
            let (current, snapshot) = if path == entry {
                (scene, scripts)
            } else {
                linked = Simulation::inspect_scene_for_packaging(&path)?;
                (&linked.0, &linked.1)
            };
            graph
                .visit(&path, current, snapshot, &mut pending)
                .with_context(|| format!("checking dependencies of {}", path.display()))?;
        }
        Ok(graph)
    }

    fn link(&mut self, owner: &Path, raw: &Path, kind: Kind) -> Result<PathBuf> {
        let target = raw.canonicalize().with_context(|| {
            format!(
                "missing referenced asset '{}' ({kind:?}), used by {}",
                raw.display(),
                owner.display()
            )
        })?;
        ensure!(
            target.is_file(),
            "expected a regular asset file: {}",
            raw.display()
        );
        ensure!(
            target.starts_with(self.root),
            "referenced asset '{}' escapes scene project root '{}'",
            target.display(),
            self.root.display()
        );
        if self.strict {
            // A bundle contains only canonical files, not local symlink aliases.
            ensure!(
                normalized(raw) == target,
                "use the real project path for '{}' instead of an alias to '{}'",
                raw.display(),
                target.display()
            );
        }
        self.nodes
            .get_mut(owner)
            .context("unknown dependency owner")?
            .dependencies
            .insert(target.clone());
        let first_mesh = self
            .nodes
            .entry(target.clone())
            .or_default()
            .kinds
            .insert(kind)
            && matches!(kind, Kind::Mesh | Kind::Collider);
        if first_mesh {
            for resource in assets::gltf_external_dependencies(raw)? {
                self.link(&target, &resource, Kind::MeshResource)?;
            }
        }
        Ok(target)
    }

    fn visit(
        &mut self,
        owner: &Path,
        scene: &Scene,
        scripts: &ScriptSnapshot,
        pending: &mut Vec<PathBuf>,
    ) -> Result<()> {
        let base = owner.parent().context("scene has no parent")?;
        let mut add = |name: &str, kind| {
            ensure!(
                !self.strict || !Path::new(name).is_absolute(),
                "use a scene-relative path for '{name}'"
            );
            self.link(owner, &base.join(name), kind)
        };
        for name in &scene.scene.scenes {
            pending.push(add(name, Kind::Scene)?);
        }
        if let Some(font) = &scene.scene.font {
            add(font, Kind::Font)?;
        }
        for script in &scene.scripts {
            add(&script.path, Kind::Script)?;
        }
        for entity in &scene.entities {
            if let Some(prefab) = &entity.prefab {
                add(prefab, Kind::Prefab)?;
            }
            if let Some(collider) = &entity.collider
                && let ColliderShape::ConvexHull { mesh } | ColliderShape::TriMesh { mesh } =
                    &collider.shape
            {
                add(mesh, Kind::Collider)?;
            }
            if let Some(render) = &entity.render {
                if let Some(mesh) = &render.mesh {
                    add(mesh, Kind::Mesh)?;
                }
                for texture in [
                    &render.texture,
                    &render.normal_texture,
                    &render.metallic_roughness_texture,
                ]
                .into_iter()
                .flatten()
                {
                    add(texture, Kind::Texture)?;
                }
            }
        }
        for map in &scene.tilemaps {
            if let Some(texture) = &map.texture {
                add(texture, Kind::Texture)?;
            }
        }
        if let Some(skybox) = scene
            .lighting
            .as_ref()
            .and_then(|light| light.skybox.as_ref())
        {
            add(skybox, Kind::Texture)?;
        }
        drop(add);
        for clip in &scene.audio {
            if let Some(path) = &clip.path {
                ensure!(
                    !self.strict || !Path::new(path).is_absolute(),
                    "use a scene-relative path for '{path}'"
                );
                let file = self.link(owner, &base.join(path), Kind::Audio)?;
                if clip.stream {
                    // Generic audio decoding also accepts Vorbis under a WAV filename.
                    // Check the same container and sample formats as the live worker.
                    let already_checked = self
                        .nodes
                        .get(&file)
                        .is_some_and(|node| node.streamed_audio);
                    if !already_checked {
                        kardyn_core::audio::inspect_wav_header(&file)
                            .with_context(|| format!("invalid streamed audio '{path}'"))?;
                    }
                    if let Some(node) = self.nodes.get_mut(&file) {
                        node.streamed_audio = true;
                    }
                } else if let Some(node) = self.nodes.get_mut(&file) {
                    node.eager_audio = true;
                }
            }
        }

        // Record the resolver's actual module relationships, including extensionless
        // imports and cycles. Type-only imports are absent after transpilation.
        for path in scripts.sources.keys() {
            ensure!(
                path.starts_with(self.root),
                "script '{}' escapes scene project root '{}'",
                path.display(),
                self.root.display()
            );
            self.nodes
                .entry(path.clone())
                .or_default()
                .kinds
                .insert(Kind::Script);
        }
        for ((from, specifier), to) in &scripts.resolved_imports {
            if self.strict {
                ensure!(
                    specifier.starts_with('.'),
                    "use a relative import for '{specifier}' in {from}"
                );
                let dir = Path::new(from)
                    .parent()
                    .context("missing script directory")?;
                let requested = normalized(&dir.join(specifier));
                // The module resolver can infer an extension or a directory index.
                // A local symlink to a differently named source disappears on export.
                ensure!(
                    requested == *to
                        || ["ts", "js", "mjs"].iter().any(|ext| {
                            requested.with_extension(ext) == *to
                                || requested.join("index").with_extension(ext) == *to
                        }),
                    "import '{specifier}' in {from} uses an alias for '{}'",
                    to.display()
                );
            }
            self.link(Path::new(from), to, Kind::Script)?;
        }
        Ok(())
    }

    pub(crate) fn into_sources(self) -> BTreeMap<PathBuf, PathBuf> {
        self.nodes
            .into_keys()
            .map(|src| (src.strip_prefix(self.root).unwrap().to_owned(), src))
            .collect()
    }

    fn relative(&self, path: &Path) -> Result<String> {
        Ok(path
            .strip_prefix(self.root)?
            .to_str()
            .context("expected a UTF-8 project path")?
            .replace(std::path::MAIN_SEPARATOR, "/"))
    }

    fn affected(&self, file: &Path) -> Result<Vec<String>> {
        ensure!(
            file.is_relative(),
            "--affected-by expects a project-relative path"
        );
        let changed =
            self.root.join(file).canonicalize().with_context(|| {
                format!("cannot resolve changed project file {}", file.display())
            })?;
        ensure!(
            self.nodes.contains_key(&changed),
            "'{}' is not a dependency of this project",
            file.display()
        );
        let mut consumers = BTreeMap::<&Path, Vec<&Path>>::new();
        for (path, node) in &self.nodes {
            for dep in &node.dependencies {
                consumers.entry(dep).or_default().push(path);
            }
        }
        let mut pending = vec![changed.as_path()];
        let mut visited = BTreeSet::new();
        let mut result = Vec::new();
        while let Some(path) = pending.pop() {
            if visited.insert(path) {
                if path != changed {
                    result.push(self.relative(path)?);
                }
                if let Some(users) = consumers.get(path) {
                    pending.extend(users);
                }
            }
        }
        result.sort();
        Ok(result)
    }
}

#[derive(Serialize)]
struct File {
    kinds: BTreeSet<Kind>,
    bytes: u64,
    sha256: String,
    dependencies: BTreeSet<String>,
}

#[derive(Serialize)]
struct Report {
    schema_version: u32,
    entry_scene: String,
    project_id: Option<uuid::Uuid>,
    total_bytes: u64,
    files: BTreeMap<String, File>,
    #[serde(skip_serializing_if = "Option::is_none")]
    affected: Option<Vec<String>>,
}

fn check_asset(path: &Path, node: &Node) -> Result<()> {
    if node.kinds.contains(&Kind::Texture) {
        assets::decode_png_file(path)?;
    }
    if node.kinds.contains(&Kind::Mesh) {
        assets::decode_gltf_file(path)?;
    }
    if node.kinds.contains(&Kind::Audio) && (node.eager_audio || !node.streamed_audio) {
        kardyn_core::decode_audio_file(path)?;
    }
    if node.kinds.contains(&Kind::Font) {
        FontAtlas::from_ttf_bytes(&std::fs::read(path)?).map_err(anyhow::Error::msg)?;
    }
    Ok(())
}

pub fn validate(opts: Options) -> Result<()> {
    let path = if opts.scene.is_dir() {
        opts.scene.join("scene.toml")
    } else {
        opts.scene
    };
    let entry = path
        .canonicalize()
        .with_context(|| format!("scene file not found: {}", path.display()))?;
    let (scene, scripts) = Simulation::inspect_scene_for_packaging(&entry)?;
    let graph = Graph::discover(&entry, &scene, &scripts, true)?;
    let mut report = Report {
        schema_version: 1,
        entry_scene: graph.relative(&entry)?,
        project_id: fingerprint::project(graph.root).context("checking kardyn.project")?,
        total_bytes: 0,
        files: BTreeMap::new(),
        affected: opts
            .affected_by
            .as_deref()
            .map(|p| graph.affected(p))
            .transpose()?,
    };
    let mut portable_paths = BTreeMap::new();
    for (path, node) in &graph.nodes {
        let name = graph.relative(path)?;
        ensure!(
            !name.eq_ignore_ascii_case("kardyn-bundle.json"),
            "project file '{name}' conflicts with the package manifest"
        );
        if let Some(previous) = portable_paths.insert(name.to_ascii_lowercase(), path) {
            anyhow::bail!(
                "'{name}' and '{}' collide on case-insensitive filesystems",
                graph.relative(previous)?
            );
        }
        check_asset(path, node).with_context(|| format!("invalid asset '{name}'"))?;
        let bytes = path.metadata()?.len();
        report.total_bytes += bytes;
        report.files.insert(
            name,
            File {
                kinds: node.kinds.clone(),
                bytes,
                sha256: fingerprint::hash_file(path)?,
                dependencies: node
                    .dependencies
                    .iter()
                    .map(|p| graph.relative(p))
                    .collect::<Result<_>>()?,
            },
        );
    }
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "PASS {} ({} files, {} bytes)",
            report.entry_scene,
            report.files.len(),
            report.total_bytes
        );
        if let Some(affected) = report.affected {
            for path in affected {
                println!("  {path}");
            }
        }
    }
    Ok(())
}
