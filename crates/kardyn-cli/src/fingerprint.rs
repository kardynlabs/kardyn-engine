use anyhow::{Context, Result, ensure};
use ring::{digest, signature};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub const SOURCE: &str = env!("KARDYN_SOURCE_HASH");
const ID_FILE: &str = "kardyn.project";

pub fn project(dir: &Path) -> Result<Option<Uuid>> {
    let path = dir.join(ID_FILE);
    if !path.try_exists()? {
        return Ok(None);
    }
    let value = fs::read_to_string(path)?;
    let id = Uuid::parse_str(value.trim()).context("invalid kardyn.project UUID")?;
    ensure!(!id.is_nil(), "invalid nil project UUID");
    Ok(Some(id))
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
    #[arg(long, requires = "public_key")]
    pub signature: Option<PathBuf>,
    /// Trusted raw 32-byte Ed25519 public key, obtained independently.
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
        let signed = if let (Some(key), Some(sig)) = (&self.public_key, &self.signature) {
            signature::UnparsedPublicKey::new(&signature::ED25519, fs::read(key)?)
                .verify(actual.as_bytes(), &fs::read(sig)?)
                .map_err(|_| anyhow::anyhow!("invalid engine signature"))?;
            true
        } else {
            false
        };
        let same = expected == actual;
        ensure!(
            self.engine.is_some() || !same || source == SOURCE,
            "manifest source hash conflicts with this packager"
        );
        println!(
            "{}",
            serde_json::json!({"content_matches":true,"source_matches_local_build":source==SOURCE,"packager_matches":same,
            "signature":if signed {"valid for supplied key"}else{"unchecked"}})
        );
        ensure!(
            same || (self.engine.is_none() && !signed),
            "packager hash mismatch"
        );
        Ok(())
    }
}
