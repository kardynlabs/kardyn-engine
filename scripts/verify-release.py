"""Check the desktop and browser archives before publishing or after download."""

import argparse
import hashlib
import re
from pathlib import Path
import posixpath
import subprocess
import tarfile
import tempfile
import zipfile

TARGETS = (
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "wasm32",
)


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def verify_archive(directory, tag, target, public_key, require_signed):
    match = re.fullmatch(r"v([0-9]+)\.([0-9]+)\.([0-9]+)(?:[-+][0-9A-Za-z.+-]+)?", tag)
    require(match, "Expected a version tag such as v0.12.0")
    version = tuple(map(int, match.groups()))
    base = f"kardyn-{tag}-{target}"
    windows = "windows" in target
    archive = directory / (base + (".zip" if windows else ".tar.gz"))
    checksum = (directory / (archive.name + ".sha256")).read_text().split()
    with archive.open("rb") as src:
        digest = hashlib.file_digest(src, "sha256").hexdigest()
    require(checksum in ([digest, archive.name], [digest, "*" + archive.name]),
            f"Incorrect checksum or filename for {archive.name}")

    with (zipfile.ZipFile(archive) if windows else tarfile.open(archive, "r:gz")) as package:
        names = package.namelist() if windows else package.getnames()
        require(len(set(names)) == len(names), f"Duplicate path in {archive.name}")
        require(all(n.rstrip("/") == base or n.startswith(base + "/") for n in names)
                and all(not {"..", ".kardyn-saves"}.intersection(n.split("/")) for n in names),
                f"Unexpected path in {archive.name}")

        def read(path):
            name = base + "/" + path
            require(name in names, f"Missing {name}")
            data = package.read(name) if windows else package.extractfile(name).read()
            require(data, f"Empty {name}")
            return data

        guide = read("README.md")
        read("LICENSE")
        if version >= (0, 12, 0):
            require(guide.splitlines()[0] == f"# Kardyn {tag}".encode(), f"Wrong guide in {archive.name}")
            for doc in ("inventory", "abilities", "animation", "combat", "architecture",
                        "game-systems", "frame-timing", "fingerprints-and-telemetry"):
                read(f"docs/{doc}.md")
            if target != "wasm32":
                for file in ("README.md", "scene.toml", "duel.toml", "script.ts", "equipment.ts",
                             "abilities.ts", "replay.json", "combat.json", "equipment.json",
                             "abilities.json", "ability-drill.json", "duel.json"):
                    read(f"examples/third-person-3d/{file}")
        if version >= (0, 13, 0):
            for doc in ("components", "entity-pools", "scene-transitions", "project-validation"):
                read(f"docs/{doc}.md")
            if target != "wasm32":
                for file in ("scene.toml", "script.ts", "level2.toml", "level2.ts"):
                    read(f"examples/citadel-3d/{file}")
        if version >= (0, 14, 0):
            for doc in ("animation-mixing", "animation-motion", "ik", "impacts"):
                read(f"docs/{doc}.md")
            if target != "wasm32":
                for file in ("impact.toml", "impact.ts", "assets/courier.glb"):
                    read(f"examples/third-person-3d/{file}")
        if version >= (0, 15, 0):
            for doc in ("environment", "terrain", "particles", "profiling", "streaming",
                        "shader-cache", "quality", "benchmarks/stress-scenes"):
                read(f"docs/{doc}.md")
            if target != "wasm32":
                read("scripts/stress-scenes.py")
                for file in ("CALDERA.md", "caldera.toml", "caldera.ts", "assets/twilight_skybox.png"):
                    read(f"examples/sanctuary-3d/{file}")
        if version >= (0, 16, 0):
            # Check relative links in the staged guides, including nested benchmark docs.
            members = {name.rstrip("/") for name in names}
            for name in names:
                if not (name.startswith(base + "/docs/") and name.endswith(".md")):
                    continue
                markdown = read(name[len(base) + 1:]).decode()
                for link in re.findall(r"\]\(([^)\s]+)\)", markdown):
                    path = link.partition("#")[0]
                    if path and not re.match(r"[a-zA-Z][\w+.-]*:", path):
                        dest = posixpath.normpath(posixpath.join(posixpath.dirname(name), path))
                        require(dest in members, f"Broken link in {name}: {link}")
            for doc in ("v0.16.0", "menu-controls", "input-profiles", "top-down-2d", "audio-mixing",
                        "audio-streaming", "text-input", "localization"):
                read(f"docs/{doc}.md")
            if target != "wasm32":
                for file in ("README.md", "scene.toml", "script.ts", "replay.json",
                             "profile.toml", "profile.ts", "profile.json"):
                    read(f"examples/soundcheck-2d/{file}")
        if version >= (0, 17, 0):
            for doc in ("v0.17.0", "multiplayer", "network-scripting"):
                read(f"docs/{doc}.md")
            if target != "wasm32":
                for sprite in ("cell", "circuit", "crystal", "hunter", "ship"):
                    read(f"examples/sparkshift/assets/{sprite}.png")
                require(b"readonly network: NetworkApi" in read("sdk/kardyn.d.ts"),
                        f"Missing network declarations for {target}")
        if version >= (0, 18, 0):
            read("docs/v0.18.0.md")
            read("docs/browser.md")
            if target == "wasm32":
                for module in ("animation", "gameplay", "physics", "ui_audio_input",
                               "webgpu", "net", "sparkshift"):
                    read(f"web/{module}.mjs")
                read("web/sparkshift.html")
        if version >= (0, 19, 0):
            read("docs/v0.19.0.md")
        if version >= (0, 20, 0):
            read("docs/v0.20.0.md")
            read("docs/signal-drift.md")
            if target != "wasm32":
                for file in ("README.md", "scene.toml", "arena.toml", "summary.toml",
                             "title.ts", "arena.ts", "summary.ts", "shared.ts", "replay.json"):
                    read(f"examples/signal-drift/{file}")
        if version >= (0, 21, 0):
            read("docs/v0.21.0.md")
            read("docs/relay-arena.md")
            if target == "wasm32":
                read("web/audio_stream.mjs")
            else:
                for file in ("README.md", "scene.toml", "script.ts", "replay.json"):
                    read(f"examples/relay-arena/{file}")
        if version >= (0, 22, 0):
            read("docs/v0.22.0.md")
        if version >= (0, 23, 0):
            read("docs/v0.23.0.md")
        if version >= (0, 24, 0):
            read("docs/v0.24.0.md")
            read("docs/target-validation.md")
            read("docs/upgrade-checks.md")
        if version >= (0, 29, 0):
            read("docs/v0.29.0.md")
        if version >= (0, 28, 0):
            read("docs/v0.28.0.md")
        if version >= (0, 27, 0):
            read("docs/v0.27.0.md")
        if version >= (0, 26, 0):
            read("docs/v0.26.0.md")
        if version >= (0, 25, 0):
            read("docs/v0.25.0.md")
            read("docs/perf-gate.md")
        if target == "wasm32":
            read("web/kardyn.js")
            wasm = read("web/kardyn_wasm.wasm")
            subprocess.run(["node", "-e", "new WebAssembly.Module(require('fs').readFileSync(0))"],
                           input=wasm, check=True)
        else:
            read("sdk/kardyn.d.ts")
            require(read("keys/kardyn-release.pub") == public_key, f"Wrong key in {archive.name}")
            binary = "kardyn.exe" if windows else "kardyn"
            executables = [binary]
            if version >= (0, 17, 0):
                executables.append("examples/sparkshift/sparkshift" + (".exe" if windows else ""))
            sig = directory / (base + ".sig")
            signed = require_signed or sig.exists() or any(
                f"{base}/{exe}.sig" in names for exe in executables)
            for exe in executables:
                digest = hashlib.sha256(read(exe)).hexdigest()
                if not windows:
                    require(package.getmember(f"{base}/{exe}").mode & 0o111,
                            f"Missing execute permission for {exe} on {target}")
                if not signed:
                    continue
                signature = read(exe + ".sig")
                if exe == binary:
                    require(signature == sig.read_bytes(), f"Signature mismatch for {target}")
                require(read(exe + ".pub") == public_key, f"Unexpected signer for {exe} on {target}")
                with tempfile.TemporaryDirectory() as temp:
                    key = Path(temp) / "public.der"
                    # RFC 8410 SubjectPublicKeyInfo prefix for the pinned Ed25519 key.
                    key.write_bytes(bytes.fromhex("302a300506032b6570032100") + public_key)
                    message = Path(temp) / "digest"
                    message.write_text(digest)
                    sigfile = Path(temp) / "signature"
                    sigfile.write_bytes(signature)
                    subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                                    "-keyform", "DER", "-inkey", key, "-in", message,
                                    "-sigfile", sigfile], check=True)
    print("Verified", archive.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("tag")
    parser.add_argument("--require-signed", action="store_true")
    args = parser.parse_args()
    trusted = (Path(__file__).resolve().parents[1] / "keys/kardyn-release.pub").read_bytes()
    require(len(trusted) == 32 and trusted == (args.directory / "kardyn-release.pub").read_bytes(),
            "The published key differs from the local trust anchor")
    for target in TARGETS:
        verify_archive(args.directory, args.tag, target, trusted, args.require_signed)
