//! Native executable bundles and standalone startup.

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

const MAGIC: &[u8; 16] = b"KARDYN_BUNDLE_V1";
const HEADER: &[u8; 16] = b"KARDYN_PAYLOADV1";
const FOOTER_LEN: u64 = 56;

#[derive(Args)]
pub(crate) struct ExportOptions {
    #[command(flatten)]
    pub(crate) target: ExportTarget,
    /// Entry scene (.toml or .json) or directory containing scene.toml.
    pub(crate) scene: PathBuf,
    /// Replace the existing executable or non-empty export directory after a successful build.
    #[arg(long)]
    pub(crate) force: bool,
    #[arg(long)]
    pub(crate) out: PathBuf,
    #[arg(long, default_value = "game")]
    name: String,
    #[arg(long)]
    pub(crate) title: Option<String>,
    #[arg(long, default_value_t = 1024)]
    width: u32,
    #[arg(long, default_value_t = 768)]
    height: u32,
}

#[derive(Args)]
#[group(id = "export_target", required = true, multiple = false)]
pub(crate) struct ExportTarget {
    /// Export a native executable for the current platform.
    #[arg(long)]
    pub(crate) native: bool,
    /// Export a playable, self-contained browser game.
    #[arg(long)]
    pub(crate) web: bool,
    /// Export an ARM64 Android Gradle project.
    #[arg(long)]
    pub(crate) android: bool,
    /// Export a Swift host with a device and simulator XCFramework build.
    #[arg(long)]
    pub(crate) ios: bool,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct BundleFile {
    path: String,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Metadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_id: Option<uuid::Uuid>,
    entry_scene: String,
    window_title: String,
    width: u32,
    height: u32,
    bundle_sha256: String,
    files: Vec<BundleFile>,
}

struct Bundle {
    metadata: Metadata,
    data: Vec<u8>,
}

fn digest(data: &[u8]) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, data)
        .as_ref()
        .try_into()
        .expect("SHA-256 has 32 bytes")
}

fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':', '\0'])
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

impl Bundle {
    fn encode(&self) -> Result<Vec<u8>> {
        let json = serde_json::to_vec(&self.metadata)?;
        let mut bytes = HEADER.to_vec();
        bytes.extend_from_slice(&(json.len() as u64).to_le_bytes());
        bytes.extend(json);
        bytes.extend(&self.data);
        Ok(bytes)
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.get(..16) == Some(HEADER), "invalid bundle header");
        let len = u64::from_le_bytes(
            bytes
                .get(16..24)
                .context("truncated bundle header")?
                .try_into()?,
        );
        let end = 24usize
            .checked_add(usize::try_from(len)?)
            .context("metadata length overflow")?;
        let metadata: Metadata =
            serde_json::from_slice(bytes.get(24..end).context("truncated metadata")?)?;
        let data = bytes.get(end..).context("truncated bundle")?.to_vec();
        ensure!(
            metadata.width > 0 && metadata.height > 0,
            "invalid window size"
        );
        ensure!(
            hex::encode(digest(&data)) == metadata.bundle_sha256,
            "bundle content digest mismatch"
        );
        let bundle = Self { metadata, data };
        let mut paths = BTreeSet::new();
        bundle.for_each_file(|file, _| {
            ensure!(
                safe_path(&file.path) && paths.insert(file.path.clone()),
                "invalid or duplicate bundle path"
            );
            Ok(())
        })?;
        ensure!(
            paths.contains(&bundle.metadata.entry_scene),
            "missing entry scene"
        );
        Ok(bundle)
    }

    fn for_each_file(&self, mut f: impl FnMut(&BundleFile, &[u8]) -> Result<()>) -> Result<()> {
        let mut offset = 0usize;
        for file in &self.metadata.files {
            let end = offset
                .checked_add(usize::try_from(file.bytes)?)
                .context("file size overflow")?;
            let data = self
                .data
                .get(offset..end)
                .context("truncated bundle file")?;
            ensure!(
                hex::encode(digest(data)) == file.sha256,
                "bundle file digest mismatch: {}",
                file.path
            );
            f(file, data)?;
            offset = end;
        }
        ensure!(
            offset == self.data.len(),
            "unexpected trailing bundle bytes"
        );
        Ok(())
    }
}

fn append_payload(writer: &mut impl Write, payload: &[u8]) -> Result<()> {
    writer.write_all(payload)?;
    writer.write_all(&(payload.len() as u64).to_le_bytes())?;
    writer.write_all(&digest(payload))?;
    writer.write_all(MAGIC)?;
    Ok(())
}

fn has_footer(file: &mut (impl Read + Seek)) -> Result<bool> {
    if file.seek(SeekFrom::End(0))? < MAGIC.len() as u64 {
        return Ok(false);
    }
    file.seek(SeekFrom::End(-16))?;
    let mut magic = [0; 16];
    file.read_exact(&mut magic)?;
    Ok(&magic == MAGIC)
}

fn read_payload(file: &mut (impl Read + Seek)) -> Result<Option<Vec<u8>>> {
    if !has_footer(file)? {
        return Ok(None);
    }
    let file_len = file.seek(SeekFrom::End(0))?;
    ensure!(file_len >= FOOTER_LEN, "truncated bundle footer");
    file.seek(SeekFrom::End(-(FOOTER_LEN as i64)))?;
    let mut len = [0; 8];
    file.read_exact(&mut len)?;
    let len = u64::from_le_bytes(len);
    ensure!(
        len <= file_len - FOOTER_LEN,
        "invalid bundle payload length"
    );
    let mut expected = [0; 32];
    file.read_exact(&mut expected)?;
    file.seek(SeekFrom::Start(file_len - FOOTER_LEN - len))?;
    let mut payload = vec![0; usize::try_from(len)?];
    file.read_exact(&mut payload)?;
    ensure!(
        digest(&payload) == expected,
        "embedded payload SHA-256 mismatch: executable is corrupted or tampered"
    );
    Ok(Some(payload))
}

pub(crate) fn export(opts: ExportOptions) -> Result<()> {
    let mut executable = File::open(std::env::current_exe()?)?;
    ensure!(
        !has_footer(&mut executable)?,
        "cannot export from an already bundled executable"
    );
    ensure!(
        safe_path(&opts.name) && !opts.name.contains('/'),
        "binary name must be a single file name"
    );
    ensure!(
        opts.width > 0 && opts.height > 0,
        "window dimensions must be positive"
    );
    let scene = crate::project::entry_path(&opts.scene)?;
    let name = if cfg!(windows) && !opts.name.ends_with(".exe") {
        format!("{}.exe", opts.name)
    } else {
        opts.name
    };
    let destination = opts.out.join(name);
    crate::publication::check_directory(&opts.out)?;
    ensure!(
        !destination.is_symlink(),
        "output executable must not be a symlink"
    );
    if destination.try_exists()? {
        ensure!(
            opts.force,
            "executable '{}' already exists (pass --force to overwrite)",
            destination.display()
        );
        ensure!(destination.is_file(), "expected a regular executable file");
    }
    let (sources, loaded) = crate::package::collect_dependencies(&scene, None, None)?;
    if destination.try_exists()? {
        let target = destination.canonicalize()?;
        ensure!(
            !sources.values().any(|file| *file == target)
                && target != scene.with_file_name("kardyn.project")
                && target != scene.with_file_name("kardyn.project.bak")
                && target != std::env::current_exe()?.canonicalize()?,
            "output executable would overwrite a project file or the running CLI"
        );
    }
    let mut data = Vec::new();
    let mut files = Vec::new();
    for (path, source) in sources {
        let bytes = fs::read(source)?;
        files.push(BundleFile {
            path: path
                .to_str()
                .context("non-UTF-8 asset path")?
                .replace('\\', "/"),
            bytes: bytes.len() as u64,
            sha256: hex::encode(digest(&bytes)),
        });
        data.extend(bytes);
    }
    let bundle = Bundle {
        metadata: Metadata {
            project_id: crate::fingerprint::project(
                scene.parent().context("missing project root")?,
            )?,
            entry_scene: scene
                .file_name()
                .context("missing scene file name")?
                .to_str()
                .context("non-UTF-8 scene name")?
                .into(),
            window_title: opts.title.unwrap_or(loaded.scene.name),
            width: opts.width,
            height: opts.height,
            bundle_sha256: hex::encode(digest(&data)),
            files,
        },
        data,
    };
    let payload = bundle.encode()?;
    Bundle::decode(&payload)?;
    fs::create_dir_all(&opts.out)?;
    let mut output = tempfile::NamedTempFile::new_in(&opts.out)?;
    executable.rewind()?;
    std::io::copy(&mut executable, &mut output)?;
    append_payload(&mut output, &payload)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        output
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    output.as_file().sync_all()?;
    if opts.force {
        output
            .persist(&destination)
            .context("cannot replace exported executable")?;
    } else {
        output
            .persist_noclobber(&destination)
            .context("cannot write exported executable (destination must not exist)")?;
    }
    println!("Exported native game to {}", destination.display());
    Ok(())
}

fn verify_cache(bundle: &Bundle, dir: &Path) -> Result<()> {
    ensure!(dir.symlink_metadata()?.is_dir(), "invalid cache directory");
    let mut count = 0;
    for entry in walkdir::WalkDir::new(dir).follow_root_links(false) {
        let entry = entry?;
        ensure!(!entry.file_type().is_symlink(), "symlink in bundle cache");
        if entry.file_type().is_dir() {
            continue;
        }
        ensure!(entry.file_type().is_file(), "special file in bundle cache");
        count += 1;
    }
    ensure!(
        count == bundle.metadata.files.len(),
        "unexpected cache files"
    );
    bundle.for_each_file(|file, data| {
        ensure!(
            fs::read(dir.join(&file.path))? == data,
            "cached file mismatch"
        );
        Ok(())
    })
}

fn extract(bundle: &Bundle, hash: &str) -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("kardyn-app-{}", &hash[..16]));
    if verify_cache(bundle, &dir).is_ok() {
        return Ok(dir);
    }
    if let Ok(metadata) = dir.symlink_metadata() {
        if metadata.is_dir() {
            fs::remove_dir_all(&dir)?;
        } else {
            fs::remove_file(&dir)?;
        }
    }
    let staging = tempfile::tempdir_in(std::env::temp_dir())?;
    bundle.for_each_file(|file, data| {
        let path = staging.path().join(&file.path);
        fs::create_dir_all(path.parent().context("missing asset parent")?)?;
        fs::write(path, data)?;
        Ok(())
    })?;
    if let Err(error) = fs::rename(staging.path(), &dir) {
        verify_cache(bundle, &dir)
            .with_context(|| format!("cannot publish extracted bundle: {error}"))?;
    }
    verify_cache(bundle, &dir)?;
    Ok(dir)
}

#[derive(Parser)]
#[command(name = "game", about = "Standalone Kardyn game")]
struct GameOptions {
    #[arg(long)]
    headless: bool,
    #[arg(long, requires = "headless")]
    ticks: Option<u64>,
    #[arg(long)]
    replay: Option<PathBuf>,
    #[arg(long)]
    mute: bool,
}

pub(crate) fn try_run_embedded() -> Result<bool> {
    let Some(payload) = read_payload(&mut File::open(std::env::current_exe()?)?)? else {
        return Ok(false);
    };
    // Standalone startup bypasses development telemetry, including its environment settings.
    let bundle = Bundle::decode(&payload)?;
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "export")
    {
        bail!("cannot export from an already bundled executable");
    }
    let opts = GameOptions::parse();
    // The verified extraction cache is disposable. Keep progress outside it.
    let id = bundle
        .metadata
        .project_id
        .map(|v| v.to_string())
        .unwrap_or_else(|| bundle.metadata.bundle_sha256.clone());
    let data_home = match std::env::var_os("KARDYN_GAME_DATA_HOME") {
        Some(value) => {
            let path = PathBuf::from(value);
            ensure!(path.is_absolute(), "KARDYN_GAME_DATA_HOME must be absolute");
            path
        }
        None => dirs::data_local_dir().context("local game data directory unavailable")?,
    };
    let saves = data_home
        .join("kardyn")
        .join("games")
        .join(id)
        .join("saves");
    let dir = extract(&bundle, &hex::encode(digest(&payload)))?;
    crate::execute(crate::Command::Run {
        scene: dir.join(&bundle.metadata.entry_scene),
        ticks: opts.ticks,
        window: !opts.headless,
        editor: false,
        save_dir: Some(saves),
        window_title: Some(bundle.metadata.window_title),
        replay: opts.replay,
        record: None,
        audio_out: None,
        mute: opts.mute && !opts.headless,
        width: bundle.metadata.width,
        height: bundle.metadata.height,
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sample() -> Bundle {
        let data = b"scene data".to_vec();
        Bundle {
            metadata: Metadata {
                project_id: None,
                entry_scene: "scene.toml".into(),
                window_title: "Game".into(),
                width: 800,
                height: 600,
                bundle_sha256: hex::encode(digest(&data)),
                files: vec![BundleFile {
                    path: "scene.toml".into(),
                    bytes: data.len() as u64,
                    sha256: hex::encode(digest(&data)),
                }],
            },
            data,
        }
    }

    #[test]
    fn serialization_is_deterministic_and_round_trips() {
        let bundle = sample();
        let bytes = bundle.encode().unwrap();
        let decoded = Bundle::decode(&bytes).unwrap();
        assert_eq!(bundle.metadata, decoded.metadata);
        assert_eq!(bundle.data, decoded.data);
        assert_eq!(bytes, decoded.encode().unwrap());
    }

    #[test]
    fn footer_verification_and_tamper_detection() {
        let payload = sample().encode().unwrap();
        let mut executable = b"executable prefix".to_vec();
        append_payload(&mut executable, &payload).unwrap();
        assert_eq!(
            read_payload(&mut Cursor::new(&executable)).unwrap(),
            Some(payload)
        );
        executable[20] ^= 1;
        assert!(read_payload(&mut Cursor::new(&executable)).is_err());
        let len = executable.len();
        executable[len - 56..len - 48].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(read_payload(&mut Cursor::new(&executable)).is_err());
        assert!(
            read_payload(&mut Cursor::new(b"plain executable"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rejects_bad_contents_paths_and_lengths() {
        let mut bundle = sample();
        bundle.data[0] ^= 1;
        assert!(Bundle::decode(&bundle.encode().unwrap()).is_err());
        let mut bundle = sample();
        bundle.metadata.files[0].path = "../scene.toml".into();
        assert!(Bundle::decode(&bundle.encode().unwrap()).is_err());
        let mut bundle = sample();
        bundle.metadata.files[0].bytes = u64::MAX;
        assert!(Bundle::decode(&bundle.encode().unwrap()).is_err());
    }

    #[test]
    fn cache_is_verified_and_repaired() {
        let bundle = sample();
        let hash = hex::encode(digest(&bundle.encode().unwrap()));
        let dir = extract(&bundle, &hash).unwrap();
        fs::write(dir.join("scene.toml"), "corrupt").unwrap();
        assert!(verify_cache(&bundle, &dir).is_err());
        assert_eq!(extract(&bundle, &hash).unwrap(), dir);
        verify_cache(&bundle, &dir).unwrap();
    }
}
