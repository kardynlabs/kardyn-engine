//! Read-only troubleshooting. Metadata and SDK checks can run even when a script is broken.
use super::{Graph, Target, entry_path, target};
use crate::fingerprint::{ID_FILE, ProjectMetadata};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{fs, io, path::PathBuf};

#[derive(clap::Args)]
pub struct Options {
    /// Game directory or path to an entry scene.
    #[arg(default_value = ".")]
    scene: PathBuf,
    #[arg(long, value_enum, default_value = "desktop")]
    target: Target,
    /// Print one JSON object even if a diagnostic blocks export.
    #[arg(long)]
    json: bool,
}

#[derive(Serialize)]
struct Finding {
    code: &'static str,
    severity: &'static str,
    message: String,
    help: &'static str,
}

#[derive(Serialize)]
struct Report {
    schema_version: u32,
    engine_version: &'static str,
    target: Target,
    project: Option<ProjectMetadata>,
    sdk: &'static str,
    files: Option<usize>,
    scenes: Option<usize>,
    findings: Vec<Finding>,
    target_validation: Option<target::TargetReport>,
    ok: bool,
}

impl Report {
    fn issue(
        &mut self,
        code: &'static str,
        severity: &'static str,
        message: impl Into<String>,
        help: &'static str,
    ) {
        self.findings.push(Finding {
            code,
            severity,
            message: message.into(),
            help,
        });
    }

    fn inspect(&mut self, opts: &Options) {
        let entry = match entry_path(&opts.scene) {
            Ok(path) => path,
            Err(e) => {
                self.issue(
                    "entry.unavailable",
                    "error",
                    format!("{e:#}"),
                    "Pass the game directory containing scene.toml or the entry scene file.",
                );
                return;
            }
        };
        let Some(dir) = entry.parent() else {
            self.issue(
                "entry.unavailable",
                "error",
                "Scene has no parent directory.",
                "Pass a scene file.",
            );
            return;
        };
        let metadata = || -> Result<Option<ProjectMetadata>> {
            let path = dir.join(ID_FILE);
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                other => ensure!(other?.is_file(), "expected a regular kardyn.project file"),
            }
            Ok(Some(ProjectMetadata::parse(&fs::read_to_string(path)?)?))
        };
        match metadata().context("checking kardyn.project") {
            Ok(Some(project)) => {
                if project.schema_version == 0 {
                    self.issue("project.legacy", "warning", "The project uses a bare UUID.", "Preview with kardyn upgrade before applying any migration.");
                }
                self.project = Some(project);
            }
            Ok(None) => self.issue("project.missing", "warning", "No kardyn.project found.", "Restore the original for an existing game. For a new game run kardyn project-id in the game directory."),
            Err(e) => self.issue("project.invalid", "error", format!("{e:#}"), "Check the schema and restore the original project ID to keep player saves accessible."),
        }
        let sdk = dir.join("sdk/kardyn.d.ts");
        let expected = crate::init::SDK_DTS;
        self.sdk = match fs::metadata(&sdk).and_then(|m| {
            if !m.is_file() {
                return Err(io::Error::other("expected a regular declaration file"));
            }
            fs::read_to_string(sdk)
        }) {
            Ok(source) if source.lines().eq(expected.lines()) => "current",
            Ok(_) => "different",
            Err(e) if e.kind() == io::ErrorKind::NotFound => "missing",
            Err(_) => "unreadable",
        };
        if self.sdk != "current" {
            self.issue("sdk.review", "warning", format!("Local sdk/kardyn.d.ts is {}.", self.sdk), "Run kardyn sdk > candidate.d.ts in a scratch directory. Compare before replacing custom declarations.");
        }
        match Graph::discover(&entry, None, true) {
            Ok(graph) => {
                self.files = Some(graph.nodes.len());
                self.scenes = Some(graph.scenes.len());
                match target::validate_target(&graph, opts.target) {
                    Ok(report) => self.target_validation = Some(report),
                    Err(e) => self.issue("target.analysis", "error", format!("{e:#}"), "Check the reported source and rerun validation for this target."),
                }
            }
            Err(e) => self.issue("graph.invalid", "error", format!("{e:#}"), "Check the reported path, file name case and imports. Run kardyn validate again after fixing the source."),
        }
    }
}

pub fn run(opts: Options) -> Result<()> {
    let mut report = Report {
        schema_version: 1,
        engine_version: env!("CARGO_PKG_VERSION"),
        target: opts.target,
        project: None,
        sdk: "unchecked",
        files: None,
        scenes: None,
        findings: Vec::new(),
        target_validation: None,
        ok: false,
    };
    report.inspect(&opts);
    report.ok = report.findings.iter().all(|d| d.severity != "error")
        && report
            .target_validation
            .as_ref()
            .is_some_and(|t| t.compatible);
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("Kardyn {} ({})", report.engine_version, report.target);
        if let (Some(scenes), Some(files)) = (report.scenes, report.files) {
            println!("{scenes} scenes, {files} files, SDK {}", report.sdk);
        }
        for d in &report.findings {
            println!("{} [{}] {}\n  {}", d.severity, d.code, d.message, d.help);
        }
        if let Some(t) = &report.target_validation
            && !t.compatible
        {
            println!(
                "{}",
                target::format_failure(&opts.scene.display().to_string(), t)
            );
        }
        if report.ok {
            println!("PASS");
        }
    }
    ensure!(report.ok, "project checks failed");
    Ok(())
}
