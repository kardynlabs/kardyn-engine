"""Create a site record from a published 1.0 preview and its downloaded assets."""

import argparse
import hashlib
import json
from datetime import datetime, timezone
from pathlib import Path
import re
import runpy
import subprocess
import sys
from urllib.request import urlopen

VERIFIER = Path(__file__).with_name("verify-release.py")
TARGETS = runpy.run_path(str(VERIFIER))["TARGETS"]
REPO = "https://github.com/kardynlabs/kardyn-engine"
API = "https://api.github.com/repos/kardynlabs/kardyn-engine"
STABLE = "v0.29.0"
PREVIEWS = ("v1.0.0-beta", "v1.0.0-rc", "v1.0.0-rc.2")


def fetch(path):
    with urlopen(f"{API}/{path}", timeout=30) as response:
        return json.load(response)


def publication(tag, preview):
    data = fetch(f"releases/tags/{tag}" if preview else "releases/latest")
    if not (data["tag_name"] == tag and data["prerelease"] is preview
            and data["draft"] is False and isinstance(data["published_at"], str)
            and data["published_at"].endswith("Z")
            and datetime.fromisoformat(data["published_at"]) <= datetime.now(timezone.utc)
            and data["html_url"] == f"{REPO}/releases/tag/{tag}"):
        raise ValueError(f"Unexpected publication status for {tag}")
    return data


def expected_assets(tag):
    yield "kardyn-release.pub"
    for target in TARGETS:
        base = f"kardyn-{tag}-{target}"
        archive = base + (".zip" if "windows" in target else ".tar.gz")
        yield archive
        yield archive + ".sha256"
        if target != "wasm32":
            yield base + ".sig"


def verify(tag, commit, directory, output):
    if tag not in PREVIEWS or not re.fullmatch("[a-f0-9]{40}", commit):
        raise ValueError("Expected a preview tag and full commit SHA")
    # GitHub can report 'main' as target_commitish for an existing tag.
    ref = fetch(f"git/ref/tags/{tag}")
    if not (ref["ref"] == f"refs/tags/{tag}" and ref["object"]["type"] == "commit"
            and ref["object"]["sha"] == commit):
        raise ValueError("Preview tag does not point to the verified commit")
    release = publication(tag, True)
    assets = release["assets"]
    if sorted(a["name"] for a in assets) != sorted(expected_assets(tag)):
        raise ValueError("Incomplete or unexpected preview assets")
    digests = {}
    for asset in assets:
        name = asset["name"]
        path = directory / name
        if not (asset["state"] == "uploaded" and not path.is_symlink() and path.is_file()
                and path.stat().st_size == asset["size"] > 0
                and asset["browser_download_url"] == f"{REPO}/releases/download/{tag}/{name}"):
            raise ValueError(f"Invalid asset {name}")
        with path.open("rb") as stream:
            digests[name] = hashlib.file_digest(stream, "sha256").hexdigest()
        if asset["digest"] != "sha256:" + digests[name]:
            raise ValueError(f"Digest mismatch for {name}")
    subprocess.run([sys.executable, str(VERIFIER), str(directory), tag, "--require-signed"],
                   check=True)
    publication(STABLE, False)
    record = {"stable": STABLE, "tag": tag, "commit": commit,
              "published": release["published_at"], "sha256": digests}
    with output.open("x", encoding="utf-8") as stream:
        print(json.dumps(record, indent=2, sort_keys=True), file=stream)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", choices=PREVIEWS)
    parser.add_argument("commit")
    parser.add_argument("directory", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    verify(args.tag, args.commit, args.directory, args.output)
