use anyhow::{Context, Result, ensure};
use ring::{digest, signature};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub const SOURCE: &str = env!("KARDYN_SOURCE_HASH");
pub const OFFICIAL_RELEASE_PUBLIC_KEY: &[u8; 32] =
    include_bytes!("../../../keys/kardyn-release.pub");
pub(crate) const ID_FILE: &str = "kardyn.project";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectMetadata {
    pub schema_version: u32,
    pub project_id: Uuid,
}

impl ProjectMetadata {
    pub fn parse(value: &str) -> Result<Self> {
        let metadata = if value.trim_start().starts_with('{') {
            let parsed: Self =
                serde_json::from_str(value).context("invalid kardyn.project JSON")?;
            ensure!(
                parsed.schema_version == 1,
                "unsupported kardyn.project schema_version {} (expected 1)",
                parsed.schema_version
            );
            parsed
        } else {
            Self {
                schema_version: 0,
                project_id: Uuid::parse_str(value.trim()).context("invalid kardyn.project UUID")?,
            }
        };
        ensure!(!metadata.project_id.is_nil(), "invalid nil project UUID");
        Ok(metadata)
    }
}

pub fn check_entry(scene: &Path) -> Result<()> {
    let entry = crate::project::entry_path(scene)?;
    project(entry.parent().context("scene has no parent")?)?;
    Ok(())
}

pub fn project(dir: &Path) -> Result<Option<Uuid>> {
    let path = dir.join(ID_FILE);
    if !path.try_exists()? {
        return Ok(None);
    }
    let value = fs::read_to_string(path)?;
    Ok(Some(ProjectMetadata::parse(&value)?.project_id))
}

pub fn initialize(dir: &Path) -> Result<Uuid> {
    if let Some(id) = project(dir)? {
        return Ok(id);
    }
    let id = Uuid::new_v4();
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    fs::write(tmp.path(), format!("{id}\n"))?;
    tmp.persist_noclobber(dir.join(ID_FILE))?;
    Ok(id)
}

pub fn hash_file(path: &Path) -> Result<String> {
    let mut input = fs::File::open(path)?;
    let mut ctx = digest::Context::new(&digest::SHA256);
    let mut buf = [0; 65536];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    Ok(hex::encode(ctx.finish()))
}

#[derive(clap::Args)]
pub struct Verify {
    /// Packaged directory containing kardyn-bundle.json.
    pub bundle: PathBuf,
    /// Packaging CLI binary to compare (default: this executable).
    #[arg(long)]
    pub engine: Option<PathBuf>,
    /// Detached Ed25519 signature over the lowercase binary SHA-256 hex.
    #[arg(long)]
    pub signature: Option<PathBuf>,
    /// Optional raw 32-byte Ed25519 public key override (defaults to official Kardyn release key).
    #[arg(long, requires = "signature")]
    pub public_key: Option<PathBuf>,
}

impl Verify {
    pub fn check(&self) -> Result<()> {
        let (expected, source) = crate::package::verify_content(&self.bundle)?;
        let path = match &self.engine {
            Some(p) => p.clone(),
            None => std::env::current_exe()?,
        };
        let actual = hash_file(&path)?;
        let (signed, sig_label) = if let Some(sig) = &self.signature {
            let (key_bytes, label) = if let Some(key) = &self.public_key {
                (fs::read(key)?, "valid for supplied key")
            } else {
                (
                    OFFICIAL_RELEASE_PUBLIC_KEY.to_vec(),
                    "valid for official release key",
                )
            };
            signature::UnparsedPublicKey::new(&signature::ED25519, key_bytes)
                .verify(actual.as_bytes(), &fs::read(sig)?)
                .map_err(|_| anyhow::anyhow!("invalid engine signature"))?;
            (true, label)
        } else {
            (false, "unchecked")
        };
        let same = expected == actual;
        ensure!(
            self.engine.is_some() || !same || source == SOURCE,
            "manifest source hash conflicts with this packager"
        );
        println!(
            "{}",
            serde_json::json!({"content_matches":true,"source_matches_local_build":source==SOURCE,"packager_matches":same,"signature":sig_label})
        );
        ensure!(
            same || (self.engine.is_none() && !signed),
            "packager hash mismatch"
        );
        Ok(())
    }
}
