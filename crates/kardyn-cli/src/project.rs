//! Dependency traversal shared by packaging, native exports and headless validation.

pub(crate) mod doctor;
mod target;

use crate::fingerprint;
use anyhow::{Context, Result, ensure};
use kardyn_core::{ColliderShape, Scene};
use kardyn_render::{assets, font::FontAtlas};
use kardyn_runtime::Simulation;
use kardyn_script::ScriptSnapshot;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
pub use target::Target;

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
    /// Check scene, asset, and script compatibility for a target runtime (desktop or web).
    #[arg(long, value_enum)]
    target: Option<Target>,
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

pub(crate) fn entry_path(source: &Path) -> Result<PathBuf> {
    let path = if source.is_dir() {
        source.join("scene.toml")
    } else {
        source.to_owned()
    };
    path.canonicalize()
        .with_context(|| format!("scene file not found: {}", path.display()))
}

/// Canonical paths are the identities used by the scene loader and module resolver.
pub(crate) struct Graph<'a> {
    root: &'a Path,
    nodes: BTreeMap<PathBuf, Node>,
    pub(crate) scenes: BTreeMap<PathBuf, (Scene, ScriptSnapshot)>,
    output: Option<PathBuf>,
    strict: bool,
}

impl<'a> Graph<'a> {
    pub(crate) fn discover(entry: &'a Path, output: Option<&Path>, strict: bool) -> Result<Self> {
        let mut graph = Graph {
            root: entry.parent().context("scene has no parent")?,
            nodes: BTreeMap::new(),
            scenes: BTreeMap::new(),
            output: output
                .filter(|path| path.exists())
                .map(Path::canonicalize)
                .transpose()?,
            strict,
        };
        graph
            .nodes
            .entry(entry.to_owned())
            .or_default()
            .kinds
            .insert(Kind::Scene);
        let mut pending = vec![entry.to_owned()];
        while let Some(path) = pending.pop() {
            // A level can transition back to its parent. Keep the edge, visit each scene once.
            if graph.scenes.contains_key(&path) {
                continue;
            }
            let resolved = graph
                .visit(&path, &mut pending)
                .with_context(|| format!("checking dependencies of {}", path.display()))?;
            graph.scenes.insert(path, resolved);
        }
        let mut portable_paths = BTreeMap::new();
        for path in graph.nodes.keys() {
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
        if let Some(out) = &self.output {
            ensure!(
                !target.starts_with(out),
                "output contains a source asset '{}'",
                target.display()
            );
        }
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
        let node = self.nodes.entry(target.clone()).or_default();
        if node.kinds.insert(kind) {
            self.check_asset(&target, kind)
                .with_context(|| format!("invalid asset '{}'", target.display()))?;
        }
        Ok(target)
    }

    fn check_asset(&mut self, path: &Path, kind: Kind) -> Result<()> {
        match kind {
            Kind::Texture => {
                assets::decode_png_file(path)?;
            }
            Kind::Mesh | Kind::Collider => {
                let doc = gltf::Gltf::open(path)?;
                let base = path.parent().context("missing mesh directory")?;
                for buffer in doc.buffers() {
                    if let gltf::buffer::Source::Uri(uri) = buffer.source()
                        && !uri.starts_with("data:")
                    {
                        let file = self.mesh_resource(path, base, uri)?;
                        ensure!(
                            file.metadata()?.len() >= buffer.length() as u64,
                            "truncated glTF buffer '{}' (expected {} bytes)",
                            file.display(),
                            buffer.length()
                        );
                    }
                }
                for image in doc.images() {
                    if let gltf::image::Source::Uri { uri, .. } = image.source()
                        && !uri.starts_with("data:")
                    {
                        let file = self.mesh_resource(path, base, uri)?;
                        gltf::image::Data::from_source(image.source(), Some(base), &[])
                            .with_context(|| format!("invalid glTF image '{}'", file.display()))?;
                    }
                }
                if kind == Kind::Mesh {
                    assets::decode_gltf_file(path).with_context(|| {
                        let resources = self.nodes[path]
                            .dependencies
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>();
                        if resources.is_empty() {
                            "decoding glTF".to_owned()
                        } else {
                            format!(
                                "decoding glTF with external resources {}",
                                resources.join(", ")
                            )
                        }
                    })?;
                }
            }
            Kind::Font => {
                FontAtlas::from_ttf_bytes(&std::fs::read(path)?).map_err(anyhow::Error::msg)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn mesh_resource(&mut self, mesh: &Path, base: &Path, uri: &str) -> Result<PathBuf> {
        let decoded =
            urlencoding::decode(uri).with_context(|| format!("invalid glTF URI '{uri}'"))?;
        ensure!(
            !self.strict || !Path::new(decoded.as_ref()).is_absolute(),
            "use a relative glTF URI for '{uri}'"
        );
        self.link(mesh, &base.join(decoded.as_ref()), Kind::MeshResource)
    }

    fn visit(
        &mut self,
        owner: &Path,
        pending: &mut Vec<PathBuf>,
    ) -> Result<(Scene, ScriptSnapshot)> {
        let base = owner.parent().context("scene has no parent")?;
        let mut overrides = BTreeMap::new();
        let scene = Scene::from_file_observing_prefabs(owner, |index, raw| {
            overrides.insert(index, raw.clone());
        })?;
        let mut add = |name: &str, kind| {
            ensure!(
                !self.strict || !Path::new(name).is_absolute(),
                "use a scene-relative path for '{name}'"
            );
            self.link(owner, &base.join(name), kind)
        };
        for name in &scene.scene.scenes {
            pending.push(add(name, Kind::Scene).context("scene.scenes")?);
        }
        if let Some(font) = &scene.scene.font {
            add(font, Kind::Font).context("scene.font")?;
        }
        for script in &scene.scripts {
            add(&script.path, Kind::Script)
                .with_context(|| format!("[[scripts]] path '{}'", script.path))?;
        }
        for map in &scene.tilemaps {
            if let Some(texture) = &map.texture {
                add(texture, Kind::Texture)
                    .with_context(|| format!("tilemap '{}' texture", map.name))?;
            }
        }
        if let Some(skybox) = scene
            .lighting
            .as_ref()
            .and_then(|light| light.skybox.as_ref())
        {
            add(skybox, Kind::Texture).context("lighting.skybox")?;
        }
        let mut prefab_edges = Vec::new();
        for (index, entity) in scene.entities.iter().enumerate() {
            let prefab = entity
                .prefab
                .as_deref()
                .map(|name| {
                    add(name, Kind::Prefab)
                        .with_context(|| format!("entity '{}' prefab '{name}'", entity.name))
                })
                .transpose()?;
            let mut field = |section: &str, key: &str, name: &str, kind| -> Result<()> {
                let inherited = prefab.as_ref().filter(|_| {
                    overrides
                        .get(&index)
                        .and_then(|raw| raw[section].get(key))
                        .is_none()
                });
                let file = add(name, kind).with_context(|| {
                    let origin = inherited
                        .map(|path| format!(" inherited from prefab '{}'", path.display()))
                        .unwrap_or_default();
                    format!("entity '{}' {section}.{key}{origin}", entity.name)
                })?;
                if let Some(path) = inherited {
                    prefab_edges.push((path.clone(), file));
                }
                Ok(())
            };
            if let Some(collider) = &entity.collider
                && let ColliderShape::ConvexHull { mesh } | ColliderShape::TriMesh { mesh } =
                    &collider.shape
            {
                field("collider", "mesh", mesh, Kind::Collider)?;
            }
            if let Some(render) = &entity.render {
                if let Some(mesh) = &render.mesh {
                    field("render", "mesh", mesh, Kind::Mesh)?;
                }
                for (key, texture) in [
                    ("texture", &render.texture),
                    ("normal_texture", &render.normal_texture),
                    (
                        "metallic_roughness_texture",
                        &render.metallic_roughness_texture,
                    ),
                ] {
                    if let Some(texture) = texture {
                        field("render", key, texture, Kind::Texture)?;
                    }
                }
            }
        }
        for (prefab, file) in prefab_edges {
            self.nodes
                .entry(prefab)
                .or_default()
                .dependencies
                .insert(file);
        }
        for clip in &scene.audio {
            if let Some(path) = &clip.path {
                self.audio(owner, path, clip.stream)
                    .with_context(|| format!("audio '{}' path '{path}'", clip.name))?;
            }
        }

        // Check files before runtime construction, which also loads collider meshes and audio.
        let scripts = Simulation::inspect_scripts_for_packaging(&scene, base)?;
        self.imports(&scripts)?;
        Ok((scene, scripts))
    }

    fn audio(&mut self, owner: &Path, path: &str, stream: bool) -> Result<()> {
        ensure!(
            !self.strict || !Path::new(path).is_absolute(),
            "use a scene-relative path for '{path}'"
        );
        let file = self.link(
            owner,
            &owner
                .parent()
                .context("missing scene directory")?
                .join(path),
            Kind::Audio,
        )?;
        let node = self.nodes.get_mut(&file).context("missing audio node")?;
        if stream && !node.streamed_audio {
            kardyn_core::audio::inspect_wav_header(&file)
                .with_context(|| format!("invalid streamed audio '{path}'"))?;
            node.streamed_audio = true;
        } else if !stream && !node.eager_audio {
            kardyn_core::decode_audio_file(&file)?;
            node.eager_audio = true;
        }
        Ok(())
    }

    fn imports(&mut self, scripts: &ScriptSnapshot) -> Result<()> {
        // Record the resolver's actual module relationships, including extensionless
        // imports and cycles. Type-only imports are absent after transpilation.
        for path in scripts.sources.keys() {
            self.nodes
                .entry(path.clone())
                .or_default()
                .kinds
                .insert(Kind::Script);
        }
        for ((from, specifier), to) in &scripts.resolved_imports {
            if self.strict {
                ensure!(
                    specifier.starts_with("./") || specifier.starts_with("../"),
                    "use a relative import for '{specifier}' in {from}"
                );
                let dir = Path::new(from)
                    .parent()
                    .context("missing script directory")?;
                let requested = normalized(&dir.join(specifier));
                ensure!(
                    requested.starts_with(self.root) && to.starts_with(self.root),
                    "import '{specifier}' in {from} escapes scene project root '{}'",
                    self.root.display()
                );
                // The module resolver can infer an extension or a directory index.
                // A local symlink to a differently named source disappears on export.
                ensure!(
                    kardyn_script::resolve_ts_or_js_path(&requested).as_ref() == Some(to),
                    "import '{specifier}' in {from} uses an alias for '{}'",
                    to.display()
                );
            }
            self.link(Path::new(from), to, Kind::Script)
                .with_context(|| format!("import '{specifier}' in {from}"))?;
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
                // A shared prefab may be overridden in other scenes. Effective asset
                // edges already point to exactly the scenes that inherited this field.
                if path != changed && self.nodes[path].kinds.contains(&Kind::Prefab) {
                    continue;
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
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<Target>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_validation: Option<target::TargetReport>,
}

pub fn validate(opts: Options) -> Result<()> {
    let entry = entry_path(&opts.scene)?;
    let graph = Graph::discover(&entry, None, true)?;
    let target_validation = opts
        .target
        .map(|t| target::validate_target(&graph, t))
        .transpose()?;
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
        target: opts.target,
        target_validation,
    };
    for (path, node) in &graph.nodes {
        let name = graph.relative(path)?;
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
    }
    if let Some(ref tr) = report.target_validation
        && !tr.compatible
    {
        anyhow::bail!("{}", target::format_failure(&report.entry_scene, tr));
    }
    if !opts.json {
        if let Some(target) = report.target {
            println!(
                "PASS {} ({} files, {} bytes, target={target})",
                report.entry_scene,
                report.files.len(),
                report.total_bytes
            );
        } else {
            println!(
                "PASS {} ({} files, {} bytes)",
                report.entry_scene,
                report.files.len(),
                report.total_bytes
            );
        }
        if let Some(affected) = report.affected {
            for path in affected {
                println!("  {path}");
            }
        }
    }
    Ok(())
}
