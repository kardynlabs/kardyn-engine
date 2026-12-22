"""Temporary, fail-closed reconciliation for the three approved releases only."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import struct
import subprocess
import tarfile
import tempfile
import tomllib
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from datetime import datetime, timezone

REPO = "kardynlabs/kardyn-engine"
REPO_ID = 1499887805
WORKFLOW_ID = 458136500
WORKFLOW = ".github/workflows/release.yml"
RECOVERY = ".github/workflows/release-recovery.yml"
RECOVERY_ID = 463497807
CI_ID = 458136495
CI = ".github/workflows/ci.yml"
TAGS = ("v0.13.0", "v0.14.0", "v0.15.0")
BASE_SHA = "474db44e35bdb81352bed63a74330ccaeb6168d0"
PRIOR_SHA = "277379bdccfcbfcac0548a62c82783cb3451e7c7"
KEY_SHA256 = "e6c41b21256c2a482a98598f2bc5a029b003754b28ed61e6e72350e2249d2b21"
# Sole manually reconciled release after recovery job 51009485241.
RECONCILED_V013_RELEASE_ID = 492496621
RECONCILED_V013_MANIFEST_SHA256 = "61b4bcd869291736b64805e13ad9f74b78241b73c9cee633e3d9f3b69cdac792"
HISTORICAL_RUN = 50882065295
HISTORICAL_ARTIFACTS = {
    "x86_64-pc-windows-msvc": 17473932764,
    "x86_64-unknown-linux-gnu": 17473911030,
    "x86_64-apple-darwin": 17472547965,
    "wasm32": 17471983930,
}
MACS = ("aarch64-apple-darwin", "x86_64-apple-darwin")
TARGETS = ("x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc", *MACS, "wasm32")


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def date(value):
    return datetime.fromisoformat(value.replace("Z", "+00:00"))


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class Api:
    def get(self, path, optional=False):
        request = urllib.request.Request(
            "https://api.github.com/repos/" + REPO + "/" + path,
            headers={"Authorization": "Bearer " + os.environ["GH_TOKEN"],
                     "Accept": "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28"})
        try:
            with urllib.request.build_opener(NoRedirect).open(request, timeout=60) as response:
                return json.load(response)
        except urllib.error.HTTPError as error:
            if optional and error.code == 404:
                return None
            raise RuntimeError(f"GitHub API refused {path}: HTTP {error.code}") from None

    def items(self, path, key):
        result = []
        for page in range(1, 21):
            query = "&" if "?" in path else "?"
            data = self.get(f"{path}{query}per_page=100&page={page}")
            require(data["total_count"] <= 2000, "API history exceeds audit bound")
            result.extend(data[key])
            if len(result) >= data["total_count"]:
                return result
        raise RuntimeError("Incomplete API history")

    def blob(self, path, sha):
        import base64
        data = self.get(f"contents/{path}?ref={sha}")
        require(data["type"] == "file" and re.fullmatch(r"[0-9a-f]{40}", data["sha"]),
                "Unexpected source file")
        # Read the Git blob so binary public keys keep their exact original bytes.
        blob = self.get("git/blobs/" + data["sha"])
        require(blob["sha"] == data["sha"] and blob["encoding"] == "base64", "Unexpected Git blob")
        content = base64.b64decode(blob["content"], validate=False)
        require(len(content) == blob["size"], "Incomplete Git blob")
        return content


def release_list(api):
    # The tag endpoint only returns published releases. Authenticated enumeration
    # also exposes drafts when the caller has release write permission.
    releases = []
    for page in range(1, 21):
        batch = api.get(f"releases?per_page=100&page={page}")
        require(isinstance(batch, list), "Unexpected release listing")
        releases.extend(batch)
        if len(batch) < 100:
            require(len({r["id"] for r in releases}) == len(releases), "Duplicate release IDs")
            return releases
    raise RuntimeError("Release history exceeds audit bound")


def matching_release(releases, tag):
    matches = [r for r in releases if r["tag_name"] == tag]
    require(len(matches) <= 1, "Multiple releases match recovery tag")
    return matches[0] if matches else None


def draft_identity(release, tag, sha, draft_id):
    require(type(draft_id) is int and draft_id > 0 and release["id"] == draft_id
            and release["tag_name"] == tag and release["draft"] is True
            and release["prerelease"] is False and release["published_at"] is None
            and release["author"]["login"] == "github-actions[bot]"
            and release["target_commitish"] == sha, "Recovery draft identity changed")


def resolve_tag(api, tag):
    ref = api.get("git/ref/tags/" + tag, optional=True)
    if ref is None:
        return None
    require(ref["ref"] == "refs/tags/" + tag, "Wrong tag ref")
    obj = ref["object"]
    for _ in range(5):
        require(re.fullmatch(r"[0-9a-f]{40}", obj["sha"]), "Invalid object SHA")
        if obj["type"] == "commit":
            return obj["sha"]
        require(obj["type"] == "tag", "Tag does not resolve to a commit")
        obj = api.get("git/tags/" + obj["sha"])["object"]
    raise RuntimeError("Too many nested tags")


def filenames(tag, target):
    base = f"kardyn-{tag}-{target}"
    archive = base + (".zip" if "windows" in target else ".tar.gz")
    return {archive, archive + ".sha256"} | ({base + ".sig"} if target != "wasm32" else set())


def all_filenames(tag):
    return {"kardyn-release.pub"}.union(*(filenames(tag, target) for target in TARGETS))


def historical_manifest_sha256(assets):
    require(isinstance(assets, list) and len(assets) == 15
            and all(isinstance(a, dict)
                    and type(a.get("id")) is int and a["id"] > 0
                    and isinstance(a.get("name"), str)
                    and type(a.get("size")) is int and a["size"] > 0
                    and a.get("state") == "uploaded"
                    and isinstance(a.get("digest"), str)
                    and re.fullmatch(r"sha256:[0-9a-f]{64}", a["digest"])
                    for a in assets), "Invalid historical asset manifest")
    require(len({a["id"] for a in assets}) == 15
            and {a["name"] for a in assets} == all_filenames("v0.13.0"),
            "Duplicate or unexpected historical assets")
    manifest = sorted((a["id"], a["name"], a["size"], a["state"], a["digest"])
                      for a in assets)
    # Match checked-manifest.json: compact JSON of sorted five-field rows, no newline.
    encoded = json.dumps(manifest, ensure_ascii=True, separators=(",", ":")).encode("ascii")
    return hashlib.sha256(encoded).hexdigest()


def published(release, tag):
    require(release["tag_name"] == tag and not release["draft"] and not release["prerelease"]
            and release["published_at"], "Prior release is not a trusted public release")
    # The reconciled release is pinned even if its author login is later changed.
    if (release["author"]["login"] != "github-actions[bot]"
            or release["id"] == RECONCILED_V013_RELEASE_ID):
        require(type(RECONCILED_V013_RELEASE_ID) is int and RECONCILED_V013_RELEASE_ID > 0
                and type(release["id"]) is int and release["id"] == RECONCILED_V013_RELEASE_ID
                and tag == "v0.13.0" and release["tag_name"] == "v0.13.0"
                and release["author"]["login"] == "youhanasheriff"
                and type(release["author"].get("id")) is int
                and release["author"]["id"] == 75086598
                and release.get("target_commitish") == BASE_SHA
                and release["draft"] is False and release["prerelease"] is False,
                "Prior release is not the pinned historical release")
        require(historical_manifest_sha256(release["assets"]) == RECONCILED_V013_MANIFEST_SHA256,
                "Historical release asset manifest changed")
    assets = release["assets"]
    require(len(assets) == 15 and {a["name"] for a in assets} == all_filenames(tag)
            and all(a["state"] == "uploaded" and a["size"] > 0 for a in assets),
            "Prior release has incomplete assets")


def ancestor(api, older, newer):
    comparison = api.get(f"compare/{older}...{newer}")
    require(comparison["status"] in ("ahead", "identical")
            and comparison["merge_base_commit"]["sha"] == older, "Commit is outside trusted history")


def trusted_run(run, workflow_id, path, name, event, branch=None, sha=None):
    return (run.get("workflow_id") == workflow_id and run.get("path") == path
            and run.get("name") == name and run.get("event") == event
            and (branch is None or run.get("head_branch") == branch)
            and (sha is None or run.get("head_sha") == sha)
            and re.fullmatch(r"[0-9a-f]{40}", run.get("head_sha", "")) is not None
            and all(run.get(field, {}).get("id") == REPO_ID
                    and run.get(field, {}).get("full_name") == REPO
                    for field in ("repository", "head_repository"))
            and all(run.get(field, {}).get("login") == "youhanasheriff"
                    for field in ("actor", "triggering_actor"))
            and run.get("run_attempt") == 1 and not run.get("pull_requests"))


def context(api):
    require(os.environ.get("GITHUB_REPOSITORY") == REPO
            and os.environ.get("GITHUB_EVENT_NAME") in ("schedule", "workflow_run")
            and os.environ.get("GITHUB_RUN_ATTEMPT") == "1"
            and os.environ.get("GITHUB_REF") == "refs/heads/main"
            and os.environ.get("GITHUB_WORKFLOW_REF") == f"{REPO}/{RECOVERY}@refs/heads/main",
            "Only an original scheduled run or trusted workflow completion on main may recover")
    current = int(os.environ["GITHUB_RUN_ID"])
    event = os.environ["GITHUB_EVENT_NAME"]
    sha = os.environ.get("GITHUB_SHA")
    require(sha is not None and re.fullmatch(r"[0-9a-f]{40}", sha), "Invalid trusted checkout SHA")
    run = api.get(f"actions/runs/{current}")
    require(trusted_run(run, RECOVERY_ID, RECOVERY, "Release recovery", event, "main", sha),
            "Untrusted recovery invocation")
    # The payload is data only. Never download upstream artifacts or execute its source.
    if event == "schedule":
        return None
    payload = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
    require(payload.get("action") == "completed"
            and payload.get("repository", {}).get("id") == REPO_ID
            and payload.get("repository", {}).get("full_name") == REPO
            and payload.get("repository", {}).get("default_branch") == "main"
            and payload.get("sender", {}).get("login") == "youhanasheriff",
            "Untrusted completion event")
    upstream = payload["workflow_run"]
    require(type(upstream.get("id")) is int and upstream["id"] > 0, "Invalid upstream run ID")
    live = api.get(f"actions/runs/{upstream['id']}")
    fields = ("id", "workflow_id", "path", "name", "event", "head_branch", "head_sha",
              "run_attempt", "status", "conclusion", "repository", "head_repository",
              "actor", "triggering_actor", "pull_requests")
    # Compare identity fields within repository/actor objects, not mutable metadata.
    for field in fields:
        if field in ("repository", "head_repository"):
            keys = ("id", "full_name")
        elif field in ("actor", "triggering_actor"):
            keys = ("login",)
        else:
            require(upstream.get(field) == live.get(field), "Completion event differs from API run")
            continue
        require(all(upstream.get(field, {}).get(k) == live.get(field, {}).get(k) for k in keys),
                "Completion event differs from API identity")
    require(live.get("status") == "completed", "Upstream run has not completed")
    if live.get("workflow_id") == CI_ID:
        require(trusted_run(live, CI_ID, CI, "CI", "push", "main")
                and live.get("conclusion") == "success", "Untrusted CI completion")
        ancestor(api, live["head_sha"], sha)
    else:
        require(trusted_run(live, WORKFLOW_ID, WORKFLOW, "Release", "push")
                and live.get("head_branch") in TAGS
                and live.get("conclusion") in ("failure", "cancelled"), "Untrusted Release completion")
        require(resolve_tag(api, live["head_branch"]) == live["head_sha"], "Completion tag moved")
        ancestor(api, live["head_sha"], sha)
    return live


def source_run(api, tag, sha):
    runs = api.items(f"actions/workflows/{WORKFLOW_ID}/runs?event=push&branch={tag}", "workflow_runs")
    if not runs:
        return None
    require(len(runs) == 1, "Expected exactly one original tag push run")
    run = api.get(f"actions/runs/{runs[0]['id']}")
    if not trusted_run(run, WORKFLOW_ID, WORKFLOW, "Release", "push", tag, sha):
        return None
    if run.get("status") != "completed" or run.get("conclusion") not in ("failure", "cancelled"):
        return None
    if tag == TAGS[0]:
        require(run["id"] == HISTORICAL_RUN, "Unexpected historical source run")
    return run


def eligible_artifacts(api, run, now):
    jobs = api.items(f"actions/runs/{run['id']}/jobs?filter=all", "jobs")
    require(all(j["run_id"] == run["id"] and j["run_attempt"] == 1
                and j["head_sha"] == run["head_sha"] and j["status"] == "completed" for j in jobs),
            "Mixed or incomplete source jobs")
    by_name = {j["name"]: j for j in jobs}
    require(len(by_name) == len(jobs), "Duplicate source jobs")
    builds = {"Build " + t: [t] for t in TARGETS if t != "wasm32"}
    builds["Build wasm32 bundle"] = ["wasm32"]
    if "Build macOS packages" in by_name:
        for target in MACS:
            del builds["Build " + target]
        builds["Build macOS packages"] = list(MACS)
    require(set(by_name) == set(builds) | {"Publish release assets"}, "Unexpected source jobs")
    publish = by_name["Publish release assets"]
    require(publish["conclusion"] == "skipped" and not publish["steps"]
            and not publish["runner_id"], "Source publication has started")
    missing, successful = [], []
    for name, targets in builds.items():
        job = by_name[name]
        if job["conclusion"] == "success":
            require(job["runner_id"] and job["steps"]
                    and all(s["status"] == "completed" and s["conclusion"] in ("success", "skipped")
                            for s in job["steps"]), "Incomplete successful job")
            successful.extend(targets)
        else:
            require(all(t in MACS for t in targets) and job["conclusion"] == "cancelled"
                    and job["steps"] == [] and not job["runner_id"] and not job["runner_name"]
                    and job["labels"] == ["macos-latest"], "Failure is not an unassigned Mac runner")
            missing.extend(targets)
    require(missing, "No missing Mac packages")
    artifacts = api.items(f"actions/runs/{run['id']}/artifacts", "artifacts")
    require(len(artifacts) == len(successful)
            and {a["name"] for a in artifacts} == {"release-" + t for t in successful},
            "Incomplete or unexpected original artifacts")
    selected = []
    for artifact in artifacts:
        identity = artifact["workflow_run"]
        require(identity["id"] == run["id"] and identity["head_sha"] == run["head_sha"]
                and identity["head_branch"] == run["head_branch"]
                and identity["repository_id"] == REPO_ID and identity["head_repository_id"] == REPO_ID
                and artifact["expired"] is False and date(artifact["expires_at"]) > now
                and artifact["size_in_bytes"] > 0
                and re.fullmatch(r"sha256:[0-9a-f]{64}", artifact["digest"]), "Unusable original artifact")
        target = artifact["name"].removeprefix("release-")
        if run["id"] == HISTORICAL_RUN:
            require(HISTORICAL_ARTIFACTS.get(target) == artifact["id"], "Historical artifact ID changed")
        selected.append({"id": artifact["id"], "target": target, "digest": artifact["digest"]})
    return sorted(missing), sorted(selected, key=lambda a: a["id"])


def attempts(api, source, current):
    # Reservation artifacts are uploaded before the Mac job can enter its queue.
    # Job names also retain the bound if a reservation artifact is later removed.
    runs = api.items(f"actions/workflows/{RECOVERY_ID}/runs?created="
                     + urllib.parse.quote(">=" + source["created_at"], safe=""), "workflow_runs")
    seen = set()
    receipt = f"recovery-source-{source['id']}"
    for run in runs:
        # Reruns can change actor/attempt metadata on an old reservation. Count
        # receipts from either event even then; ignored invocations have none.
        if (run.get("workflow_id") != RECOVERY_ID or run.get("path") != RECOVERY
                or run.get("event") not in ("schedule", "workflow_run")
                or run.get("head_branch") != "main"
                or run.get("repository", {}).get("id") != REPO_ID
                or run.get("head_repository", {}).get("id") != REPO_ID):
            continue
        if run["id"] == current:
            continue
        artifacts = api.items(f"actions/runs/{run['id']}/artifacts", "artifacts")
        jobs = api.items(f"actions/runs/{run['id']}/jobs?filter=all", "jobs")
        if any(a["name"] == receipt for a in artifacts) or any(j["name"] == receipt for j in jobs):
            require(not any(j["name"] == "publish" and j.get("steps") for j in jobs),
                    "Prior recovery publication started; manual reconciliation required")
            seen.add(run["id"])
    require(len(seen) < 2, "Automatic attempt limit reached; refusing further work")
    return len(seen) + 1


def select(api, current, now=None, draft_id=None, trigger=None):
    now = now or datetime.now(timezone.utc)
    releases = release_list(api)
    own_draft = api.get(f"releases/{draft_id}") if draft_id is not None else None
    prior_tag = "v0.12.0"
    prior_sha = resolve_tag(api, prior_tag)
    require(prior_sha == PRIOR_SHA, "Prior trust anchor changed")
    for tag in TAGS:
        release = matching_release(releases, tag)
        if release is not None and release["id"] != draft_id:
            published(release, tag)
            prior_tag, prior_sha = tag, resolve_tag(api, tag)
            require(prior_sha is not None, "Published release tag missing")
            if tag == TAGS[0]:
                require(prior_sha == BASE_SHA, "Historical release tag moved")
            continue
        if draft_id is not None:
            require(release is not None and release["id"] == draft_id,
                    "Recovery draft identity changed")
        if trigger is not None and trigger["workflow_id"] == WORKFLOW_ID:
            if trigger["head_branch"] != tag:
                return None
        sha = resolve_tag(api, tag)
        if sha is None:
            return None  # Never skip ahead, or create a missing tag.
        if draft_id is not None:
            draft_identity(own_draft, tag, sha, draft_id)
            draft_identity(release, tag, sha, draft_id)
        previous = matching_release(releases, prior_tag)
        require(previous is not None, "Prior public release missing")
        published(previous, prior_tag)
        require(prior_sha is not None and sha != prior_sha, "Release is not newer than prior release")
        if tag == TAGS[0]:
            require(sha == BASE_SHA, "Historical release tag moved")
        ancestor(api, BASE_SHA, sha)
        ancestor(api, prior_sha, sha)
        main = api.get("git/ref/heads/main")["object"]
        require(main["type"] == "commit", "Unexpected main ref")
        ancestor(api, sha, main["sha"])
        require(tomllib.loads(api.blob("Cargo.toml", sha).decode())["workspace"]["package"]["version"]
                == tag[1:], "Tagged version differs from approved version")
        require(hashlib.sha256(api.blob("keys/kardyn-release.pub", sha)).hexdigest() == KEY_SHA256,
                "Tagged release public key changed")
        run = source_run(api, tag, sha)
        if run is None:
            return None
        if trigger is not None and trigger["workflow_id"] == WORKFLOW_ID:
            require(run["id"] == trigger["id"] and sha == trigger["head_sha"],
                    "Selected source differs from completion")
        missing, artifacts = eligible_artifacts(api, run, now)
        return {"tag": tag, "sha": sha, "prior_sha": prior_sha, "source_run": run["id"],
                "missing": missing, "artifacts": artifacts, "attempt": attempts(api, run, current)}
    return None


def recheck(api, plan, current, draft_id=None, trigger=None):
    require(select(api, current, draft_id=draft_id, trigger=trigger) == plan, "Recovery eligibility changed")
    receipts = api.items(f"actions/runs/{current}/artifacts", "artifacts")
    require(sum(a["name"] == f"recovery-source-{plan['source_run']}" and not a["expired"]
                for a in receipts) == 1, "Missing attempt reservation")


def validate_source(plan, source):
    actual = subprocess.check_output(["git", "-C", str(source), "rev-parse", "HEAD"], text=True).strip()
    require(actual == plan["sha"] and re.fullmatch(r"[0-9a-f]{40}", actual), "Source checkout changed")
    version = tomllib.loads((source / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    require(plan["tag"] in TAGS and version == plan["tag"][1:], "Source version changed")
    require(hashlib.sha256((source / "keys/kardyn-release.pub").read_bytes()).hexdigest() == KEY_SHA256,
            "Source public key changed")


def extract_artifact(archive, output, expected, digest):
    with archive.open("rb") as src:
        require("sha256:" + hashlib.file_digest(src, "sha256").hexdigest() == digest,
                "Artifact digest differs from original run")
    with zipfile.ZipFile(archive) as package:
        entries = package.infolist()
        require(len(entries) == len(expected) and {e.filename for e in entries} == expected
                and all(not stat.S_ISLNK(e.external_attr >> 16) and not e.is_dir() for e in entries),
                "Unexpected artifact contents")
        for entry in entries:
            with (output / entry.filename).open("xb") as dest, package.open(entry) as src:
                import shutil
                shutil.copyfileobj(src, dest)


def download(api, plan, output):
    output.mkdir(parents=True, exist_ok=True)
    require(not any(output.iterdir()), "Original artifact destination must be empty")
    with tempfile.TemporaryDirectory() as temp:
        for artifact in plan["artifacts"]:
            metadata = api.get(f"actions/artifacts/{artifact['id']}")
            require(metadata["digest"] == artifact["digest"] and not metadata["expired"]
                    and metadata["workflow_run"]["id"] == plan["source_run"], "Artifact identity changed")
            path = Path(temp) / "artifact.zip"
            with path.open("wb") as dest:
                subprocess.run(["gh", "api", f"repos/{REPO}/actions/artifacts/{artifact['id']}/zip"],
                               stdout=dest, check=True)
            extract_artifact(path, output, filenames(plan["tag"], artifact["target"]), artifact["digest"])


def verify_assets(plan, source, assets):
    validate_source(plan, source)
    require({p.name for p in assets.iterdir()} == all_filenames(plan["tag"])
            and all(p.is_file() and not p.is_symlink() for p in assets.iterdir()), "Unexpected release assets")
    subprocess.run(["python3", str(source / "scripts/verify-release.py"), str(assets), plan["tag"],
                    "--require-signed"], check=True)
    for target, cpu in zip(MACS, (0x0100000C, 0x01000007)):
        base = f"kardyn-{plan['tag']}-{target}"
        with tarfile.open(assets / (base + ".tar.gz"), "r:gz") as package:
            with package.extractfile(base + "/kardyn") as binary:
                require(struct.unpack("<II", binary.read(8)) == (0xFEEDFACF, cpu),
                        "Packaged Mach-O architecture differs from target")


def asset_manifest(release, plan, assets):
    remote = release["assets"]
    require(len(remote) == 15 and {a["name"] for a in remote} == all_filenames(plan["tag"])
            and all(type(a["id"]) is int and a["id"] > 0 for a in remote)
            and len({a["id"] for a in remote}) == len(remote), "Draft upload incomplete")
    manifest = []
    for asset in remote:
        path = assets / asset["name"]
        with path.open("rb") as content:
            digest = "sha256:" + hashlib.file_digest(content, "sha256").hexdigest()
        require(asset["state"] == "uploaded" and asset["size"] == path.stat().st_size
                and asset.get("digest") == digest, "Draft asset bytes changed")
        manifest.append((asset["id"], asset["name"], asset["size"], asset["state"], asset["digest"]))
    return sorted(manifest)


def publish(api, plan, source, assets, current, trigger=None):
    verify_assets(plan, source, assets)
    recheck(api, plan, current, trigger=trigger)
    require(matching_release(release_list(api), plan["tag"]) is None,
            "A release already exists for recovery tag")
    # Capture the create response: no later lookup by tag may select our draft.
    notes = []
    if plan["tag"] == "v0.13.0":
        notes = ["-f", (
            "body=## Native save compatibility\n\n"
            "Back up your save directory before upgrading. Reading a v0.12.0 slot leaves it "
            "unchanged. The next save writes schema version 1. Use a separate save directory "
            "if you return to v0.12.0, which can overwrite slots it cannot read.\n\n"
            "In v0.13.0, successful `saveSlot` and `settings.set` calls inside `onInit` "
            "persist even if scene initialization later fails. Defer these writes until "
            "the first fixed update after the scene starts successfully.\n\n"
        )]
    created = subprocess.run([
        "gh", "api", "--method", "POST", f"repos/{REPO}/releases",
        "-f", "tag_name=" + plan["tag"], "-f", "target_commitish=" + plan["sha"],
        "-f", "name=Kardyn " + plan["tag"], "-F", "draft=true",
        "-F", "prerelease=false", "-F", "generate_release_notes=true", *notes],
        check=True, capture_output=True, text=True)
    draft = json.loads(created.stdout)
    draft_id = draft["id"]
    draft_identity(draft, plan["tag"], plan["sha"], draft_id)
    draft = api.get(f"releases/{draft_id}")
    draft_identity(draft, plan["tag"], plan["sha"], draft_id)
    require(not draft["assets"], "New recovery draft already has assets")
    for path in sorted(assets.iterdir()):
        subprocess.run([
            "gh", "api", "--method", "POST",
            f"https://uploads.github.com/repos/{REPO}/releases/{draft_id}/assets?name="
            + urllib.parse.quote(path.name, safe=""),
            "-H", "Content-Type: application/octet-stream", "--input", str(path), "--silent"],
            check=True)
    draft = api.get(f"releases/{draft_id}")
    draft_identity(draft, plan["tag"], plan["sha"], draft_id)
    manifest = asset_manifest(draft, plan, assets)
    # Verify exact bytes served by GitHub before making anything public.
    with tempfile.TemporaryDirectory() as temp:
        downloaded = Path(temp)
        for asset_id, name, size, state, digest in manifest:
            path = downloaded / name
            with path.open("wb") as dest:
                subprocess.run(["gh", "api", "-H", "Accept: application/octet-stream",
                                f"repos/{REPO}/releases/assets/{asset_id}"], stdout=dest, check=True)
            with path.open("rb") as content:
                require(path.stat().st_size == size
                        and "sha256:" + hashlib.file_digest(content, "sha256").hexdigest() == digest,
                        "Downloaded draft asset bytes changed")
        verify_assets(plan, source, downloaded)
    recheck(api, plan, current, draft_id=draft_id, trigger=trigger)
    final = api.get(f"releases/{draft_id}")
    draft_identity(final, plan["tag"], plan["sha"], draft_id)
    require(asset_manifest(final, plan, assets) == manifest, "Verified draft assets changed")
    subprocess.run(["gh", "api", "--method", "PATCH", f"repos/{REPO}/releases/{draft_id}",
                    "-F", "draft=false", "-f", "make_latest=true", "--silent"], check=True)
    public = api.get(f"releases/{draft_id}")
    require(public["id"] == draft_id and public["target_commitish"] == plan["sha"],
            "Published release identity changed")
    published(public, plan["tag"])
    require(asset_manifest(public, plan, assets) == manifest, "Published release assets changed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("plan", "recheck", "download", "validate-source", "publish"))
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--source", type=Path)
    parser.add_argument("--assets", type=Path)
    args = parser.parse_args()
    api = Api()
    trigger = context(api)
    current = int(os.environ["GITHUB_RUN_ID"])
    if args.command == "plan":
        plan = select(api, current, trigger=trigger)
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            output.write("needed=" + ("true" if plan else "false") + "\n")
            if plan:
                args.plan.write_text(json.dumps(plan, sort_keys=True) + "\n")
                output.write(f"source_run={plan['source_run']}\nsha={plan['sha']}\n")
        print("Eligible release: " + plan["tag"] if plan else "No recovery needed")
        return
    plan = json.loads(args.plan.read_text())
    if args.command == "validate-source":
        validate_source(plan, args.source.resolve())
    elif args.command == "recheck":
        recheck(api, plan, current, trigger=trigger)
    elif args.command == "download":
        recheck(api, plan, current, trigger=trigger)
        download(api, plan, args.assets.resolve())
    else:
        publish(api, plan, args.source.resolve(), args.assets.resolve(), current, trigger=trigger)


if __name__ == "__main__":
    main()
