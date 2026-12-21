"""Check the desktop and browser archives before publishing or after download."""

import argparse
import hashlib
from pathlib import Path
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
            data = package.read(name) if windows else package.extractfile(name).read()
            require(data, f"Empty {name}")
            return data

        read("README.md")
        read("LICENSE")
        if target == "wasm32":
            read("web/kardyn.js")
            wasm = read("web/kardyn_wasm.wasm")
            subprocess.run(["node", "-e", "new WebAssembly.Module(require('fs').readFileSync(0))"],
                           input=wasm, check=True)
        else:
            read("sdk/kardyn.d.ts")
            require(read("keys/kardyn-release.pub") == public_key, f"Wrong key in {archive.name}")
            binary = "kardyn.exe" if windows else "kardyn"
            digest = hashlib.sha256(read(binary)).hexdigest()
            sig = directory / (base + ".sig")
            if require_signed or sig.exists() or f"{base}/{binary}.sig" in names:
                require(read(binary + ".sig") == sig.read_bytes(), f"Signature mismatch for {target}")
                require(read(binary + ".pub") == public_key, f"Unexpected signer for {target}")
                with tempfile.TemporaryDirectory() as temp:
                    key = Path(temp) / "public.der"
                    # RFC 8410 SubjectPublicKeyInfo prefix for the pinned Ed25519 key.
                    key.write_bytes(bytes.fromhex("302a300506032b6570032100") + public_key)
                    message = Path(temp) / "digest"
                    message.write_text(digest)
                    subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                                    "-keyform", "DER", "-inkey", key, "-in", message,
                                    "-sigfile", sig], check=True)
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
