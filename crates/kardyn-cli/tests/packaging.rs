//! Exercise the actual CLI on desktop CI. Local runs can opt in with
//! KARDYN_CHECK_DESKTOP=1 or run scripts/check-desktop.py on a release package.
use std::{path::Path, process::Command};

#[test]
fn relocated_games_run_without_sources_and_web_manifest_matches() {
    if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
        && std::env::var("KARDYN_CHECK_DESKTOP").as_deref() != Ok("1")
    {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let python = if cfg!(windows) { "python" } else { "python3" };
    let status = Command::new(python)
        .arg(root.join("scripts/check-desktop.py"))
        .args(["--cli", env!("CARGO_BIN_EXE_kardyn")])
        .args(["--version", env!("CARGO_PKG_VERSION")])
        .status()
        .expect("run desktop packaging checks");
    assert!(status.success(), "desktop packaging failed: {status}");
}
