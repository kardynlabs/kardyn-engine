#!/usr/bin/env python3
"""Package an existing Sparkshift executable and its runtime assets."""

import argparse
import hashlib
from pathlib import Path
import stat
import sys
import zipfile

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "crates/kardyn-runtime/examples/sparkshift/assets"
ASSET_NAMES = ("cell.png", "circuit.png", "crystal.png", "hunter.png", "ship.png")


def digest_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path, help="existing native Sparkshift executable")
    parser.add_argument("destination", type=Path, help="destination ZIP path")
    args = parser.parse_args()

    executable = args.executable.resolve()
    destination = args.destination.resolve()
    checksum = Path(str(destination) + ".sha256")
    executable_name = "sparkshift.exe" if executable.suffix.lower() == ".exe" else "sparkshift"
    files = {executable_name: executable}
    files.update({f"assets/{name}": ASSETS / name for name in ASSET_NAMES})
    files.update({name: ROOT / name for name in ("LICENSE", "THIRD-PARTY-LICENSES.md")})
    for path in files.values():
        if not path.is_file():
            parser.error(f"missing file: {path}")
        if path.resolve() in (destination, checksum):
            parser.error("output paths must not overwrite an input file")
    if destination == checksum:
        parser.error("ZIP and checksum paths must differ")

    command = ".\\sparkshift.exe" if executable_name.endswith(".exe") else "./sparkshift"
    readme = f"""Sparkshift
==========

Extract the entire archive, keeping the assets directory beside the executable.
Run these commands from the extracted directory:

  {command} host --bot
  {command} join HOST:PORT
  {command} server HOST:PORT
  {command} check

Host with --bot plays locally. To play over a LAN, start a host bound to its
LAN address with `{command} host HOST:PORT`, or start a dedicated server with
the server command. Join using that address and port. Replace HOST:PORT with
an IP address and port. The default address is 127.0.0.1:47717 (local only).

Use only on a trusted LAN. Networking has no authentication or encryption;
do not expose a host or server to the public internet.
""".encode("utf-8")
    destination.parent.mkdir(parents=True, exist_ok=True)
    expected = {name: digest_file(path) for name, path in files.items()}
    expected["README.txt"] = hashlib.sha256(readme).hexdigest()
    with zipfile.ZipFile(destination, "w", compression=zipfile.ZIP_DEFLATED, allowZip64=True) as archive:
        for name, path in files.items():
            info = zipfile.ZipInfo.from_file(path, arcname=name)
            info.compress_type = zipfile.ZIP_DEFLATED
            if name == executable_name:
                info.create_system = 3
                info.external_attr = (stat.S_IFREG | 0o755) << 16
            with path.open("rb") as source, archive.open(info, "w", force_zip64=True) as target:
                for chunk in iter(lambda: source.read(1024 * 1024), b""):
                    target.write(chunk)
        archive.writestr("README.txt", readme)

    with zipfile.ZipFile(destination) as archive:
        if len(archive.namelist()) != len(expected) or set(archive.namelist()) != set(expected):
            raise ValueError("archive contents do not match the expected files")
        for name, expected_hash in expected.items():
            digest = hashlib.sha256()
            with archive.open(name) as source:
                for chunk in iter(lambda: source.read(1024 * 1024), b""):
                    digest.update(chunk)
            if digest.hexdigest() != expected_hash:
                raise ValueError(f"archive verification failed: {name}")
        if not (archive.getinfo(executable_name).external_attr >> 16) & stat.S_IXUSR:
            raise ValueError("archive executable is not marked executable")

    checksum.write_text(f"{digest_file(destination)}  {destination.name}\n", encoding="utf-8")
    print(f"Verified archive: {destination}")
    print(f"SHA256: {checksum}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        print(f"Packaging failed: {error}", file=sys.stderr)
        sys.exit(1)
