"""Register the two ARM64 iOS targets on a private copy of the pinned Jolt build."""
from pathlib import Path
import json
import os
import shutil
import subprocess

engine = Path(__file__).resolve().parent / "engine"
query = ["cargo", "metadata", "--filter-platform", "aarch64-apple-ios", "--format-version", "1"]
metadata = json.loads(subprocess.check_output([*query, "--locked"], cwd=engine))
package = next(p for p in metadata["packages"] if p["name"] == "oxijolt-sys")
if package["version"] != "2.0.1+jolt-5.7.0":
    raise RuntimeError("Review the iOS target registry for this Jolt version")
dest = engine.parent / "build" / "oxijolt-sys"
source = Path(package["manifest_path"]).parent
if not dest.exists():
    shutil.copytree(source, dest)
source_registry = source / "build" / "targets.rs"
registry = dest / "build" / "targets.rs"
text = source_registry.read_text()
key = '"aarch64-apple-darwin",'
if text.count(key) != 1:
    raise RuntimeError("Unrecognized Jolt target table")
patched = text.replace(key, key + '\n            "aarch64-apple-ios",\n            "aarch64-apple-ios-sim",')
if not registry.exists() or registry.read_text() != patched:
    registry.chmod(0o644)
    registry.write_text(patched)
# Keep the registry timestamps so Cargo reuses cached oxijolt-sys artifacts
# across fresh exports sharing CARGO_TARGET_DIR.
source_stat = source_registry.stat()
os.utime(registry, ns=(source_stat.st_atime_ns, source_stat.st_mtime_ns))
build_stat = (source / "build").stat()
os.utime(dest / "build", ns=(build_stat.st_atime_ns, build_stat.st_mtime_ns))
# Work with a separate workspace lock so repeated builds retain the original
# registry checksums. Bindgen regenerates the target ABI for both slices.
workspace = dest.parent / "runtime"
shutil.copytree(engine, workspace, dirs_exist_ok=True, ignore=shutil.ignore_patterns("target"))
manifest = (engine / "Cargo.toml").read_text() + '\n[patch.crates-io]\noxijolt-sys = { path = "../oxijolt-sys" }\n'
(workspace / "Cargo.toml").write_text(manifest)
# Resolve the path override without upgrading bindgen's locked syn dependency.
subprocess.run([*query, "--offline"], cwd=workspace, stdout=subprocess.DEVNULL, check=True)
