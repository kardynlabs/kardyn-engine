"""Register the two ARM64 iOS targets on a private copy of the pinned Jolt build."""
from pathlib import Path
import json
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
registry = dest / "build" / "targets.rs"
text = (source / "build" / "targets.rs").read_text()
key = '"aarch64-apple-darwin",'
if text.count(key) != 1:
    raise RuntimeError("Unrecognized Jolt target table")
registry.chmod(0o644)
registry.write_text(text.replace(key, key + '\n            "aarch64-apple-ios",\n            "aarch64-apple-ios-sim",'))
# Work with a separate workspace lock so repeated builds retain the original
# registry checksums. Bindgen regenerates the target ABI for both slices.
workspace = dest.parent / "runtime"
shutil.copytree(engine, workspace, dirs_exist_ok=True, ignore=shutil.ignore_patterns("target"))
with (workspace / "Cargo.toml").open("a") as manifest:
    manifest.write('\n[patch.crates-io]\noxijolt-sys = { path = "../oxijolt-sys" }\n')
# Resolve the path override without upgrading bindgen's locked syn dependency.
subprocess.run([*query, "--offline"], cwd=workspace, stdout=subprocess.DEVNULL, check=True)
