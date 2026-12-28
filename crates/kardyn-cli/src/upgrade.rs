//! Explicit metadata upgrades. Scene and player files are never rewritten.
use crate::fingerprint::{ID_FILE, ProjectMetadata};
use crate::project;
use anyhow::{Context, Result, ensure};
use std::{fs, io::Write, path::PathBuf};

#[derive(clap::Args)]
pub struct Options {
    /// Project directory or path to its entry scene.
    #[arg(default_value = ".")]
    scene: PathBuf,
    /// Save the original to kardyn.project.bak and replace kardyn.project.
    #[arg(long)]
    apply: bool,
    /// Exit unsuccessfully if migration is needed. Leaves project files untouched.
    #[arg(long, conflicts_with = "apply")]
    check: bool,
    /// Emit a machine-readable migration report.
    #[arg(long)]
    json: bool,
}

pub fn run(options: Options) -> Result<()> {
    let entry = project::entry_path(&options.scene)?;
    let dir = entry.parent().context("scene has no parent")?;
    let path = dir.join(ID_FILE);
    let backup = dir.join("kardyn.project.bak");
    let metadata = fs::symlink_metadata(&path).context(
        "expected kardyn.project beside the entry scene. For a new game use kardyn project-id before the first export",
    )?;
    ensure!(
        metadata.is_file(),
        "expected a regular, non-symlink kardyn.project"
    );
    let original = fs::read_to_string(&path)?;
    let mut project = ProjectMetadata::parse(&original)?;
    // Resolve every dependency before staging any writes, even during a preview.
    project::Graph::discover(&entry, None, true)?;
    let previous = project.schema_version;
    let status = if previous == 1 {
        "current"
    } else if !options.apply {
        "preview"
    } else {
        project.schema_version = 1;
        let mut replacement = tempfile::NamedTempFile::new_in(dir)?;
        writeln!(replacement, "{}", serde_json::to_string_pretty(&project)?)?;
        replacement
            .as_file()
            .set_permissions(metadata.permissions())?;
        replacement.as_file().sync_all()?;

        let mut copy = tempfile::NamedTempFile::new_in(dir)?;
        copy.write_all(original.as_bytes())?;
        copy.as_file().sync_all()?;
        copy.persist_noclobber(&backup).context(
            "cannot create kardyn.project.bak. Preserve any existing backup before retrying",
        )?;
        #[cfg(unix)]
        fs::File::open(dir)?.sync_all()?;
        ensure!(
            fs::symlink_metadata(&path)?.is_file() && fs::read(&path)? == original.as_bytes(),
            "kardyn.project changed during upgrade. Original preserved in kardyn.project.bak"
        );
        replacement.persist(&path).context(
            "could not replace kardyn.project. Original preserved in kardyn.project.bak",
        )?;
        #[cfg(unix)]
        fs::File::open(dir)?.sync_all()?;
        "upgraded"
    };

    if options.json {
        println!(
            "{}",
            serde_json::json!({
                "schema_version": 1, "status": status, "project_id": project.project_id,
                "from_version": previous, "to_version": 1,
                "backup": (status == "upgraded").then_some("kardyn.project.bak")
            })
        );
    } else {
        println!("Project {} (schema {previous})", project.project_id);
        match status {
            "preview" => println!(
                "Would upgrade kardyn.project to schema 1, preserving its UUID. Use --apply to create kardyn.project.bak and replace the original. Older tools require the backup."
            ),
            "upgraded" => println!(
                "Upgraded kardyn.project to schema 1. Original saved as kardyn.project.bak."
            ),
            _ => println!("Already on schema 1. No changes."),
        }
    }
    ensure!(
        !options.check || previous == 1,
        "metadata upgrade required. Review the preview before running upgrade --apply"
    );
    Ok(())
}
