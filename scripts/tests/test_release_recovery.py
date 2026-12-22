"""Policy and publication tests. No network, runner, real key, or release writes."""

import copy
import base64
from datetime import datetime, timezone
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = Path(__file__).with_name("fixtures")
spec = importlib.util.spec_from_file_location("recovery", ROOT / "scripts/release-recovery.py")
r = importlib.util.module_from_spec(spec)
spec.loader.exec_module(r)
NOW = datetime(2026, 12, 22, tzinfo=timezone.utc)
CURRENT = 60000000000


def load(name):
    return json.loads((FIXTURES / f"release-v0.13.0-{name}.json").read_text())


def public_release(tag, release_id=1):
    return {"id": release_id, "tag_name": tag, "draft": False, "prerelease": False,
            "published_at": "2026-12-21T19:26:44Z", "author": {"login": "github-actions[bot]"},
            "assets": [{"name": name, "state": "uploaded", "size": 10}
                       for name in sorted(r.all_filenames(tag))]}


class FakeApi:
    def __init__(self):
        self.run = load("run")
        self.jobs = load("jobs")["jobs"]
        self.artifacts = load("artifacts")["artifacts"]
        self.runs = [self.run]
        self.releases = {"v0.12.0": public_release("v0.12.0")}
        self.tags = {"v0.12.0": r.PRIOR_SHA, "v0.13.0": r.BASE_SHA}
        self.history = []
        self.reservations = {}
        self.history_jobs = {}
        self.main = r.BASE_SHA
        self.comparison_status = "ahead"
        self.version = "0.13.0"
        self.key = (ROOT / "keys/kardyn-release.pub").read_bytes()
        self.calls = []

    def get(self, path, optional=False):
        self.calls.append(path)
        if path.startswith("git/ref/tags/"):
            tag = path.removeprefix("git/ref/tags/")
            if tag not in self.tags:
                assert optional
                return None
            return {"ref": "refs/tags/" + tag, "object": {"sha": self.tags[tag], "type": "commit"}}
        if path == "git/ref/heads/main":
            return {"object": {"sha": self.main, "type": "commit"}}
        if path.startswith("releases?per_page=100&page="):
            page = int(path.rsplit("=", 1)[1])
            return copy.deepcopy(list(self.releases.values())[(page - 1) * 100:page * 100])
        if path.startswith("releases/tags/"):
            tag = path.removeprefix("releases/tags/")
            release = self.releases.get(tag)
            if release is None or release["draft"]:
                assert optional, "Drafts are unavailable from the published tag endpoint"
                return None
            return copy.deepcopy(release)
        if path.startswith("releases/"):
            release_id = int(path.removeprefix("releases/"))
            return copy.deepcopy(next(r for r in self.releases.values() if r["id"] == release_id))
        if path.startswith("compare/"):
            older, newer = path.removeprefix("compare/").split("...")
            return {"status": "identical" if older == newer else self.comparison_status,
                    "merge_base_commit": {"sha": older}}
        if path == f"actions/runs/{self.run['id']}":
            return self.run
        raise AssertionError("Unexpected request: " + path)

    def blob(self, path, sha):
        if path == "Cargo.toml":
            return f'[workspace.package]\nversion = "{self.version}"\n'.encode()
        if path == "keys/kardyn-release.pub":
            return self.key
        raise AssertionError(path)

    def items(self, path, key):
        self.calls.append(path)
        if path.startswith(f"actions/workflows/{r.WORKFLOW_ID}/runs?"):
            return self.runs
        if path.startswith(f"actions/workflows/{r.RECOVERY_ID}/runs?"):
            return self.history
        if path == f"actions/runs/{self.run['id']}/jobs?filter=all":
            return self.jobs
        if path == f"actions/runs/{self.run['id']}/artifacts":
            return self.artifacts
        for run_id, artifacts in self.reservations.items():
            if path == f"actions/runs/{run_id}/artifacts":
                return artifacts
        for run_id, jobs in self.history_jobs.items():
            if path == f"actions/runs/{run_id}/jobs?filter=all":
                return jobs
        raise AssertionError("Unexpected collection: " + path)

    def reserve(self, run_id, *, artifact=True, job=False):
        run = copy.deepcopy(self.run)
        run.update(id=run_id, workflow_id=r.RECOVERY_ID, path=r.RECOVERY,
                   name="Release recovery", event="schedule", head_branch="main")
        self.history.append(run)
        name = f"recovery-source-{self.run['id']}"
        self.reservations[run_id] = [{"name": name, "expired": False}] if artifact else []
        self.history_jobs[run_id] = [{"name": name, "steps": [], "runner_id": 0,
                                      "conclusion": "cancelled"}] if job else []


class RecoveryPolicyTests(unittest.TestCase):
    def setUp(self):
        self.api = FakeApi()

    def select(self):
        return r.select(self.api, CURRENT, now=NOW)

    def test_historical_failure_selects_only_apple_silicon_and_exact_retained_ids(self):
        plan = self.select()
        self.assertEqual(plan["sha"], r.BASE_SHA)
        self.assertEqual(plan["tag"], "v0.13.0")
        self.assertEqual(plan["source_run"], 50882065295)
        self.assertEqual(plan["missing"], ["aarch64-apple-darwin"])
        self.assertEqual({a["target"]: a["id"] for a in plan["artifacts"]}, r.HISTORICAL_ARTIFACTS)
        self.assertEqual(plan["attempt"], 1)

    def test_published_releases_are_skipped_in_order_without_history_scan(self):
        self.api.releases["v0.13.0"] = public_release("v0.13.0", 2)
        self.assertIsNone(self.select())
        self.assertFalse(any("actions/" in path for path in self.api.calls))

    def test_absent_tag_does_not_skip_to_later_tag(self):
        del self.api.tags["v0.13.0"]
        self.api.tags["v0.14.0"] = "a" * 40
        self.assertIsNone(self.select())
        self.assertFalse(any("v0.14.0" in path for path in self.api.calls))

    def test_future_consolidated_job_recovers_both_mac_targets(self):
        self.api.releases["v0.13.0"] = public_release("v0.13.0", 2)
        self.api.tags["v0.14.0"] = "a" * 40
        self.api.main = "b" * 40
        self.api.version = "0.14.0"
        self.api.run.update(id=700, head_branch="v0.14.0", head_sha="a" * 40)
        self.api.jobs = [j for j in self.api.jobs if "x86_64-apple-darwin" not in j["name"]]
        for job in self.api.jobs:
            job.update(run_id=700, head_sha="a" * 40)
            if "aarch64-apple-darwin" in job["name"]:
                job["name"] = "Build macOS packages"
        self.api.artifacts = [a for a in self.api.artifacts if "apple" not in a["name"]]
        for a in self.api.artifacts:
            a["workflow_run"].update(id=700, head_branch="v0.14.0", head_sha="a" * 40)
        plan = self.select()
        self.assertEqual(plan["tag"], "v0.14.0")
        self.assertEqual(plan["prior_sha"], r.BASE_SHA)
        self.assertEqual(plan["missing"], list(r.MACS))
        self.assertEqual(len(plan["artifacts"]), 3)

    def test_untrusted_source_runs_are_noops_and_corrupt_metadata_is_refused(self):
        noops = [lambda a: a.run.update(event="workflow_dispatch"),
                 lambda a: a.run.update(head_sha="a" * 40),
                 lambda a: a.run.update(path=".github/workflows/other.yml"),
                 lambda a: a.run.update(run_attempt=2),
                 lambda a: a.run.update(workflow_id=1),
                 lambda a: a.run["actor"].update(login="intruder"),
                 lambda a: a.run["triggering_actor"].update(login="intruder"),
                 lambda a: a.run["head_repository"].update(id=1),
                 lambda a: a.run["repository"].update(full_name="other/repo")]
        errors = [lambda a: a.runs.append(copy.deepcopy(a.run)),
                  lambda a: a.tags.update({"v0.13.0": "a" * 40}),
                  lambda a: a.tags.update({"v0.12.0": "a" * 40}),
                  lambda a: setattr(a, "version", "0.99.0"),
                  lambda a: setattr(a, "key", b"wrong"),
                  lambda a: setattr(a, "comparison_status", "diverged")]
        for mutate in noops:
            with self.subTest(mutation=mutate):
                self.api = FakeApi()
                mutate(self.api)
                self.assertIsNone(self.select())
        for mutate in errors:
            with self.subTest(mutation=mutate):
                self.api = FakeApi()
                mutate(self.api)
                with self.assertRaises(RuntimeError):
                    self.select()

    def test_only_an_unassigned_cancellation_is_eligible(self):
        for changes in ({"conclusion": "failure"}, {"runner_id": 7}, {"runner_name": "assigned"},
                        {"steps": [{"name": "Set up job"}]}, {"labels": ["self-hosted"]},
                        {"run_attempt": 2}, {"status": "queued"}):
            with self.subTest(changes=changes):
                self.api = FakeApi()
                next(j for j in self.api.jobs if j["name"] == "Build aarch64-apple-darwin").update(changes)
                with self.assertRaises(RuntimeError):
                    self.select()

    def test_other_failed_or_started_jobs_are_refused(self):
        for name in ("Build wasm32 bundle", "Build x86_64-pc-windows-msvc",
                     "Build x86_64-unknown-linux-gnu", "Publish release assets"):
            with self.subTest(name=name):
                self.api = FakeApi()
                next(j for j in self.api.jobs if j["name"] == name)["conclusion"] = "failure"
                with self.assertRaises(RuntimeError):
                    self.select()
        self.api = FakeApi()
        self.api.jobs.append(copy.deepcopy(self.api.jobs[0]))
        with self.assertRaisesRegex(RuntimeError, "Duplicate"):
            self.select()

    def test_missing_expired_foreign_duplicate_or_replaced_artifacts_are_refused(self):
        mutations = [lambda a: a.artifacts.pop(),
                     lambda a: a.artifacts.append(copy.deepcopy(a.artifacts[0])),
                     lambda a: a.artifacts[0].update(expired=True),
                     lambda a: a.artifacts[0].update(expires_at="2020-01-01T00:00:00Z"),
                     lambda a: a.artifacts[0].update(id=99),
                     lambda a: a.artifacts[0].update(digest=""),
                     lambda a: a.artifacts[0]["workflow_run"].update(id=99),
                     lambda a: a.artifacts[0]["workflow_run"].update(head_sha="a" * 40),
                     lambda a: a.artifacts[0]["workflow_run"].update(repository_id=1)]
        for mutate in mutations:
            with self.subTest(mutation=mutate):
                self.api = FakeApi()
                mutate(self.api)
                with self.assertRaises(RuntimeError):
                    self.select()

    def test_a_draft_or_incomplete_prior_release_blocks_recovery(self):
        for tag in ("v0.12.0", "v0.13.0"):
            self.api = FakeApi()
            self.api.releases[tag] = public_release(tag, 2)
            self.api.releases[tag]["draft"] = True
            with self.assertRaises(RuntimeError):
                self.select()
        self.api = FakeApi()
        self.api.releases["v0.12.0"]["assets"].pop()
        with self.assertRaisesRegex(RuntimeError, "incomplete"):
            self.select()

    def test_two_attempt_bound_includes_mac_canceled_before_runner_assignment(self):
        self.api.reserve(101, job=True)
        self.assertEqual(self.select()["attempt"], 2)
        self.api.reserve(102, job=True)
        with self.assertRaisesRegex(RuntimeError, "attempt limit"):
            self.select()

    def test_release_enumeration_is_paginated_and_bounded(self):
        api = r.Api()
        first = [{"id": i, "tag_name": f"old-{i}"} for i in range(100)]
        last = [{"id": 101, "tag_name": "v0.13.0", "draft": True}]
        with patch.object(api, "get", side_effect=[first, last]) as get:
            self.assertEqual(r.matching_release(r.release_list(api), "v0.13.0"), last[0])
            self.assertEqual(get.call_args.args[0], "releases?per_page=100&page=2")
        with patch.object(api, "get", return_value=first):
            with self.assertRaisesRegex(RuntimeError, "audit bound"):
                r.release_list(api)
        with patch.object(api, "get", return_value=[last[0], last[0]]):
            with self.assertRaisesRegex(RuntimeError, "Duplicate"):
                r.release_list(api)
        with self.assertRaisesRegex(RuntimeError, "Multiple"):
            r.matching_release(last + [{"id": 102, "tag_name": "v0.13.0"}], "v0.13.0")

    def test_started_prior_publication_requires_manual_reconciliation(self):
        self.api.reserve(101)
        self.api.history_jobs[101] = [{"name": "publish", "steps": [{"name": "checkout"}],
                                       "conclusion": "failure"}]
        with self.assertRaisesRegex(RuntimeError, "publication started"):
            self.select()

    def test_recheck_refuses_numeric_draft_with_changed_identity(self):
        plan = self.select()
        self.api.reserve(CURRENT)
        for changes in ({"id": 45}, {"tag_name": "v0.14.0"}, {"prerelease": True},
                        {"target_commitish": "a" * 40}, {"author": {"login": "intruder"}}):
            with self.subTest(changes=changes):
                draft = public_release(plan["tag"], 44)
                draft.update(draft=True, published_at=None, target_commitish=plan["sha"])
                self.api.releases[plan["tag"]] = draft
                original_get = self.api.get
                def get(path, optional=False):
                    value = original_get(path, optional)
                    if path == "releases/44":
                        value.update(changes)
                    return value
                with patch.object(self.api, "get", side_effect=get):
                    with self.assertRaisesRegex(RuntimeError, "identity changed"):
                        r.recheck(self.api, plan, CURRENT, draft_id=44)

    def test_reservation_alone_and_job_name_alone_each_count_once(self):
        for artifact, job in ((True, False), (False, True), (True, True)):
            with self.subTest(artifact=artifact, job=job):
                self.api = FakeApi()
                self.api.reserve(101, artifact=artifact, job=job)
                self.assertEqual(self.select()["attempt"], 2)

    def test_current_reservation_does_not_count_twice_and_is_required_for_recheck(self):
        plan = self.select()
        self.api.reserve(CURRENT)
        with patch.object(r, "datetime") as clock:
            clock.now.return_value = NOW
            clock.fromisoformat.side_effect = datetime.fromisoformat
            r.recheck(self.api, plan, CURRENT)
            self.api.reservations[CURRENT] = []
            with self.assertRaisesRegex(RuntimeError, "reservation"):
                r.recheck(self.api, plan, CURRENT)

    def test_eligibility_changes_between_plan_and_build_are_refused(self):
        plan = self.select()
        self.api.reserve(CURRENT)
        self.api.tags["v0.13.0"] = "a" * 40
        with self.assertRaises(RuntimeError):
            r.recheck(self.api, plan, CURRENT)

    def test_completed_approved_releases_do_no_runner_or_artifact_work(self):
        for index, tag in enumerate(r.TAGS):
            self.api.releases[tag] = public_release(tag, index + 2)
            self.api.tags[tag] = r.BASE_SHA if index == 0 else str(index) * 40
        self.assertIsNone(self.select())
        self.assertFalse(any("actions/" in path for path in self.api.calls))

    def test_dispatch_push_rerun_and_fork_contexts_cannot_enter_cli(self):
        env = {"GITHUB_REPOSITORY": r.REPO, "GITHUB_EVENT_NAME": "schedule", "GITHUB_RUN_ATTEMPT": "1",
               "GITHUB_REF": "refs/heads/main", "GITHUB_RUN_ID": str(CURRENT)}
        for changes in ({"GITHUB_EVENT_NAME": "workflow_dispatch"}, {"GITHUB_EVENT_NAME": "push"},
                        {"GITHUB_RUN_ATTEMPT": "2"}, {"GITHUB_REPOSITORY": "other/repo"},
                        {"GITHUB_REF": "refs/heads/topic"}):
            with self.subTest(changes=changes), tempfile.TemporaryDirectory() as temp:
                with patch.dict(os.environ, env | changes, clear=True), patch("sys.argv", [
                        "release-recovery.py", "plan", "--plan", temp + "/plan.json"]):
                    with self.assertRaisesRegex(RuntimeError, "scheduled run"):
                        r.main()


class CompletionTests(unittest.TestCase):
    def setUp(self):
        self.api = FakeApi()
        self.current = copy.deepcopy(self.api.run)
        self.current.update(id=CURRENT, workflow_id=r.RECOVERY_ID, path=r.RECOVERY,
                            name="Release recovery", event="workflow_run", head_branch="main")
        self.upstream = copy.deepcopy(self.api.run)
        self.upstream.update(id=900, workflow_id=r.CI_ID, path=r.CI, name="CI",
                             head_branch="main", conclusion="success", pull_requests=[])
        self.payload = {"action": "completed", "repository": {
            "id": r.REPO_ID, "full_name": r.REPO, "default_branch": "main"},
            "sender": {"login": "youhanasheriff"}, "workflow_run": self.upstream}
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.event_file = Path(self.temp.name) / "event.json"
        self.env = {"GITHUB_REPOSITORY": r.REPO, "GITHUB_EVENT_NAME": "workflow_run",
                    "GITHUB_RUN_ATTEMPT": "1", "GITHUB_RUN_ID": str(CURRENT),
                    "GITHUB_REF": "refs/heads/main", "GITHUB_SHA": r.BASE_SHA,
                    "GITHUB_WORKFLOW_REF": f"{r.REPO}/{r.RECOVERY}@refs/heads/main",
                    "GITHUB_EVENT_PATH": str(self.event_file)}

    def context(self, live=None):
        self.event_file.write_text(json.dumps(self.payload))
        original_get = self.api.get
        def get(path, optional=False):
            if path == f"actions/runs/{CURRENT}":
                return self.current
            if path == f"actions/runs/{self.upstream['id']}":
                return self.upstream if live is None else live
            return original_get(path, optional)
        with patch.dict(os.environ, self.env, clear=True), patch.object(self.api, "get", side_effect=get):
            return r.context(self.api)

    def test_successful_main_push_ci_is_eligible_without_upstream_artifacts(self):
        trigger = self.context()
        self.assertEqual(r.select(self.api, CURRENT, NOW, trigger=trigger)["attempt"], 1)
        self.assertFalse(any("900/artifacts" in c or "900/jobs" in c for c in self.api.calls))

    def test_original_release_completion_binds_exact_selected_source(self):
        self.upstream.clear()
        self.upstream.update(copy.deepcopy(self.api.run))
        trigger = self.context()
        self.assertEqual(r.select(self.api, CURRENT, NOW, trigger=trigger)["source_run"], r.HISTORICAL_RUN)
        trigger = copy.deepcopy(trigger)
        trigger["id"] += 1
        with self.assertRaisesRegex(RuntimeError, "Selected source differs"):
            r.select(self.api, CURRENT, NOW, trigger=trigger)
        trigger["head_branch"] = "v0.14.0"
        self.assertIsNone(r.select(self.api, CURRENT, NOW, trigger=trigger))

    def test_future_approved_release_completions_recover_consolidated_mac_job(self):
        for index, tag in enumerate(r.TAGS[1:], 1):
            with self.subTest(tag=tag):
                self.api = FakeApi()
                for prior_index, prior in enumerate(r.TAGS[:index]):
                    self.api.releases[prior] = public_release(prior, prior_index + 2)
                    self.api.tags[prior] = r.BASE_SHA if prior_index == 0 else "a" * 40
                sha = "a" * 40 if index == 1 else "b" * 40
                self.api.tags[tag] = sha
                self.api.version = tag[1:]
                self.api.main = self.current["head_sha"] = self.env["GITHUB_SHA"] = sha
                self.api.run.update(id=700 + index, head_branch=tag, head_sha=sha)
                self.api.jobs = [j for j in self.api.jobs if "x86_64-apple-darwin" not in j["name"]]
                for job in self.api.jobs:
                    job.update(run_id=self.api.run["id"], head_sha=sha)
                    if "aarch64-apple-darwin" in job["name"]:
                        job["name"] = "Build macOS packages"
                self.api.artifacts = [a for a in self.api.artifacts if "apple" not in a["name"]]
                for artifact in self.api.artifacts:
                    artifact["workflow_run"].update(id=self.api.run["id"], head_branch=tag, head_sha=sha)
                self.upstream.clear()
                self.upstream.update(copy.deepcopy(self.api.run))
                trigger = self.context()
                plan = r.select(self.api, CURRENT, NOW, trigger=trigger)
                self.assertEqual(plan["tag"], tag)
                self.assertEqual(plan["missing"], list(r.MACS))
                self.api.reserve(CURRENT)
                with patch.object(r, "datetime") as clock:
                    clock.now.return_value = NOW
                    clock.fromisoformat.side_effect = datetime.fromisoformat
                    r.recheck(self.api, plan, CURRENT, trigger=trigger)
                    trigger = copy.deepcopy(trigger)
                    trigger["id"] += 1
                    with self.assertRaisesRegex(RuntimeError, "Selected source differs"):
                        r.recheck(self.api, plan, CURRENT, trigger=trigger)

    def test_untrusted_upstream_variants_are_rejected(self):
        mutations = [lambda u: u.update(event="pull_request"),
                     lambda u: u.update(event="workflow_dispatch"),
                     lambda u: u.update(head_branch="topic"),
                     lambda u: u.update(workflow_id=r.WORKFLOW_ID),
                     lambda u: u.update(path=r.WORKFLOW),
                     lambda u: u.update(name="Release"),
                     lambda u: u.update(status="in_progress"),
                     lambda u: u.update(conclusion="failure"),
                     lambda u: u.update(run_attempt=2),
                     lambda u: u.update(head_sha="invalid"),
                     lambda u: u.update(pull_requests=[{"number": 1}]),
                     lambda u: u["actor"].update(login="intruder"),
                     lambda u: u["triggering_actor"].update(login="intruder"),
                     lambda u: u["repository"].update(id=1),
                     lambda u: u["head_repository"].update(full_name="fork/repo")]
        original = copy.deepcopy(self.upstream)
        for mutate in mutations:
            with self.subTest(mutate=mutate):
                self.upstream.clear()
                self.upstream.update(copy.deepcopy(original))
                mutate(self.upstream)
                with self.assertRaises(RuntimeError):
                    self.context()

    def test_current_invocation_and_payload_must_be_trusted(self):
        for key, value in (("event", "pull_request"), ("run_attempt", 2),
                           ("head_sha", "a" * 40), ("path", r.CI),
                           ("head_branch", "topic"), ("workflow_id", r.CI_ID)):
            with self.subTest(key=key):
                original = self.current[key]
                self.current[key] = value
                with self.assertRaises(RuntimeError):
                    self.context()
                self.current[key] = original
        for field, key, value in (("repository", "default_branch", "other"),
                                  ("repository", "id", 1), ("sender", "login", "intruder")):
            original = self.payload[field][key]
            self.payload[field][key] = value
            with self.assertRaises(RuntimeError):
                self.context()
            self.payload[field][key] = original
        live = copy.deepcopy(self.upstream)
        live["head_sha"] = "a" * 40
        with self.assertRaisesRegex(RuntimeError, "differs"):
            self.context(live)
        live = copy.deepcopy(self.upstream)
        live["run_attempt"] = 2
        with self.assertRaises(RuntimeError):
            self.context(live)
        self.api.comparison_status = "diverged"
        self.upstream["head_sha"] = "a" * 40
        with self.assertRaises(RuntimeError):
            self.context()

    def test_release_success_rerun_unapproved_tag_and_moved_tag_are_rejected(self):
        original = copy.deepcopy(self.api.run)
        for changes in ({"conclusion": "success"}, {"run_attempt": 2},
                        {"head_branch": "v0.16.0"}, {"head_sha": "a" * 40}):
            with self.subTest(changes=changes):
                self.upstream.clear()
                self.upstream.update(copy.deepcopy(original) | changes)
                with self.assertRaises(RuntimeError):
                    self.context()

    def test_schedule_remains_supported_and_environment_guards_apply(self):
        self.env["GITHUB_EVENT_NAME"] = self.current["event"] = "schedule"
        self.assertIsNone(self.context())
        for key, value in (("GITHUB_EVENT_NAME", "pull_request"), ("GITHUB_RUN_ATTEMPT", "2"),
                           ("GITHUB_REF", "refs/tags/v0.13.0"),
                           ("GITHUB_WORKFLOW_REF", f"{r.REPO}/{r.RECOVERY}@refs/heads/topic")):
            original = self.env[key]
            self.env[key] = value
            with self.assertRaises(RuntimeError):
                self.context()
            self.env[key] = original

    def test_pending_successful_absent_and_unrelated_originals_are_noops(self):
        for changes in ({"status": "queued"}, {"status": "in_progress"},
                        {"conclusion": "success"}, {"event": "pull_request"},
                        {"head_branch": "other"}, {"run_attempt": 2}):
            api = FakeApi()
            api.run.update(changes)
            self.assertIsNone(r.select(api, CURRENT, NOW))
            self.assertFalse(any("/jobs" in c or "/artifacts" in c for c in api.calls))
        self.api.runs = []
        self.assertIsNone(r.select(self.api, CURRENT, NOW))

    def test_attempt_limit_is_shared_by_events_and_retains_rerun_receipts(self):
        for events in (("schedule", "workflow_run"), ("workflow_run", "schedule"),
                       ("workflow_run", "workflow_run")):
            api = FakeApi()
            api.reserve(101, artifact=False, job=True)
            api.history[-1].update(event=events[0], run_attempt=2,
                                  triggering_actor={"login": "intruder"})
            self.assertEqual(r.select(api, CURRENT, NOW)["attempt"], 2)
            api.reserve(102)
            api.history[-1]["event"] = events[1]
            with self.assertRaisesRegex(RuntimeError, "attempt limit"):
                r.select(api, CURRENT, NOW)
            self.assertFalse(any("event=schedule" in c for c in api.calls))

    def test_ignored_and_noop_runs_do_not_consume_attempts(self):
        self.api.reserve(101, artifact=False, job=False)
        self.api.history[-1].update(event="workflow_run", actor={"login": "intruder"})
        self.api.reserve(102, artifact=False, job=False)
        self.api.history[-1]["event"] = "pull_request"
        self.api.reserve(103)
        self.api.history[-1]["workflow_id"] = 1
        self.api.reserve(104, artifact=False, job=False)
        self.api.reservations[104] = [{"name": "recovery-source-999", "expired": False}]
        self.assertEqual(r.select(self.api, CURRENT, NOW)["attempt"], 1)


class HistoricalReleaseTests(unittest.TestCase):
    def setUp(self):
        self.release = public_release("v0.13.0", 424242)
        self.release.update(author={"login": "youhanasheriff", "id": 75086598},
                            target_commitish=r.BASE_SHA)
        for index, asset in enumerate(self.release["assets"], 1):
            asset.update(id=1000 + index, digest="sha256:" + f"{index:064x}")
        rows = sorted([a[k] for k in ("id", "name", "size", "state", "digest")]
                      for a in self.release["assets"])
        self.digest = hashlib.sha256(json.dumps(rows, separators=(",", ":")).encode("ascii")).hexdigest()
        # Fixture identities must never depend on real release IDs or digests.
        for name, value in (("RECONCILED_V013_RELEASE_ID", 424242),
                            ("RECONCILED_V013_MANIFEST_SHA256", self.digest)):
            replacement = patch.object(r, name, value)
            replacement.start()
            self.addCleanup(replacement.stop)

    def test_exact_historical_public_release_and_asset_order(self):
        r.published(self.release, "v0.13.0")
        self.release["assets"].reverse()
        r.published(self.release, "v0.13.0")
        self.assertEqual(r.historical_manifest_sha256(self.release["assets"]), self.digest)

    def test_every_identity_mismatch_is_refused(self):
        mutations = [lambda d: d.update(id=424243), lambda d: d.update(id="424242"),
                     lambda d: d.update(tag_name="v0.14.0"),
                     lambda d: d.update(target_commitish="main"),
                     lambda d: d.update(target_commitish="a" * 40),
                     lambda d: d.pop("target_commitish"), lambda d: d.update(draft=True),
                     lambda d: d.update(prerelease=True), lambda d: d.update(published_at=None),
                     lambda d: d["author"].update(login="intruder"),
                     lambda d: d["author"].update(login="github-actions[bot]"),
                     lambda d: d["author"].update(id=75086599),
                     lambda d: d["author"].update(id="75086598"),
                     lambda d: d["author"].pop("id")]
        for index, mutate in enumerate(mutations):
            with self.subTest(mutation=index):
                release = copy.deepcopy(self.release)
                mutate(release)
                with self.assertRaises(RuntimeError):
                    r.published(release, "v0.13.0")
        with self.assertRaises(RuntimeError):
            r.published(self.release, "v0.14.0")

    def test_every_manifest_field_and_asset_set_is_pinned(self):
        mutations = [lambda a: a[0].update(id=999), lambda a: a[0].update(id=True),
                     lambda a: a[0].update(name="unexpected"), lambda a: a[0].update(size=11),
                     lambda a: a[0].update(size=True), lambda a: a[0].update(size=10.0),
                     lambda a: a[0].update(state="new"),
                     lambda a: a[0].update(digest="sha256:" + "0" * 64),
                     lambda a: a[0].update(digest="SHA256:" + "0" * 64),
                     lambda a: a[0].pop("digest"), lambda a: a.pop(),
                     lambda a: a.append(copy.deepcopy(a[0])),
                     lambda a: a[0].update(id=a[1]["id"]),
                     lambda a: a[0].update(name=a[1]["name"])]
        for index, mutate in enumerate(mutations):
            with self.subTest(mutation=index):
                release = copy.deepcopy(self.release)
                mutate(release["assets"])
                with self.assertRaises(RuntimeError):
                    r.published(release, "v0.13.0")
        with patch.object(r, "RECONCILED_V013_MANIFEST_SHA256", "0" * 64):
            with self.assertRaisesRegex(RuntimeError, "manifest changed"):
                r.published(self.release, "v0.13.0")

    def test_personal_author_is_never_a_generic_fallback(self):
        for tag in ("v0.12.0", "v0.13.0", "v0.14.0", "v0.15.0"):
            for release_id in (424242, 424243):
                with self.subTest(tag=tag, release_id=release_id):
                    release = public_release(tag, release_id)
                    release.update(author=copy.deepcopy(self.release["author"]),
                                   target_commitish=r.BASE_SHA)
                    # Same tag and author alone cannot bypass the pinned asset manifest.
                    with self.assertRaises(RuntimeError):
                        r.published(release, tag)

    def test_other_bot_releases_keep_existing_policy(self):
        for tag in ("v0.12.0", "v0.13.0", "v0.14.0", "v0.15.0"):
            with self.subTest(tag=tag):
                r.published(public_release(tag, 90), tag)
                release = public_release(tag, 90)
                release["assets"].pop()
                with self.assertRaisesRegex(RuntimeError, "incomplete"):
                    r.published(release, tag)

    def test_personal_draft_is_never_accepted_for_uploads(self):
        draft = copy.deepcopy(self.release)
        draft.update(draft=True, published_at=None)
        with self.assertRaisesRegex(RuntimeError, "identity changed"):
            r.draft_identity(draft, "v0.13.0", r.BASE_SHA, 424242)
        draft["author"]["login"] = "github-actions[bot]"
        r.draft_identity(draft, "v0.13.0", r.BASE_SHA, 424242)

    def future_api(self, tag):
        api = FakeApi()
        api.releases["v0.13.0"] = copy.deepcopy(self.release)
        if tag == "v0.15.0":
            api.releases["v0.14.0"] = public_release("v0.14.0", 90)
            api.tags["v0.14.0"] = "c" * 40
        api.tags[tag] = "a" * 40
        api.main = "b" * 40
        api.version = tag[1:]
        api.run.update(id=700, head_branch=tag, head_sha="a" * 40)
        api.jobs = [j for j in api.jobs if "x86_64-apple-darwin" not in j["name"]]
        for job in api.jobs:
            job.update(run_id=700, head_sha="a" * 40)
            if "aarch64-apple-darwin" in job["name"]:
                job["name"] = "Build macOS packages"
        api.artifacts = [a for a in api.artifacts if "apple" not in a["name"]]
        for artifact in api.artifacts:
            artifact["workflow_run"].update(id=700, head_branch=tag, head_sha="a" * 40)
        return api

    def test_reconciled_release_allows_later_plans_and_rechecks(self):
        for tag in ("v0.14.0", "v0.15.0"):
            with self.subTest(tag=tag):
                api = self.future_api(tag)
                plan = r.select(api, CURRENT, NOW)
                self.assertEqual(plan["tag"], tag)
                self.assertEqual(plan["prior_sha"], r.BASE_SHA if tag == "v0.14.0" else "c" * 40)
                api.reserve(CURRENT)
                with patch.object(r, "datetime") as clock:
                    clock.now.return_value = NOW
                    clock.fromisoformat.side_effect = datetime.fromisoformat
                    r.recheck(api, plan, CURRENT)
                api.releases["v0.13.0"]["assets"][0]["size"] += 1
                with self.assertRaisesRegex(RuntimeError, "manifest changed"):
                    r.select(api, CURRENT, NOW)

    def test_historical_tag_and_duplicate_release_checks_remain_active(self):
        api = self.future_api("v0.14.0")
        api.tags["v0.13.0"] = "d" * 40
        with self.assertRaisesRegex(RuntimeError, "Historical release tag moved"):
            r.select(api, CURRENT, NOW)
        api = self.future_api("v0.14.0")
        duplicate = copy.deepcopy(self.release)
        duplicate["id"] += 1
        api.releases["duplicate"] = duplicate
        with self.assertRaisesRegex(RuntimeError, "Multiple releases"):
            r.select(api, CURRENT, NOW)
        api.releases["duplicate"] = copy.deepcopy(self.release)
        with self.assertRaisesRegex(RuntimeError, "Duplicate release IDs"):
            r.select(api, CURRENT, NOW)


class ArtifactTests(unittest.TestCase):
    def test_binary_source_uses_exact_git_blob_bytes(self):
        api = r.Api()
        key = b"\xff\x00\xfe" * 10
        with patch.object(api, "get", side_effect=[
                {"type": "file", "sha": "a" * 40, "content": "altered contents"},
                {"sha": "a" * 40, "encoding": "base64", "size": len(key),
                 "content": base64.b64encode(key).decode()}]) as get:
            self.assertEqual(api.blob("keys/kardyn-release.pub", r.BASE_SHA), key)
            self.assertEqual(get.call_args.args[0], "git/blobs/" + "a" * 40)

    def test_exact_artifact_contents_and_digest_are_enforced(self):
        for names, good_digest, accepted in ((["archive"], True, True), (["../escape"], True, False),
                                             (["archive", "extra"], True, False),
                                             (["archive"], False, False)):
            with self.subTest(names=names, digest=good_digest), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                archive = root / "artifact.zip"
                with zipfile.ZipFile(archive, "w") as package:
                    for name in names:
                        package.writestr(name, b"content")
                digest = "sha256:" + hashlib.sha256(archive.read_bytes()).hexdigest() if good_digest else "wrong"
                output = root / "out"
                output.mkdir()
                if accepted:
                    r.extract_artifact(archive, output, {"archive"}, digest)
                    self.assertEqual((output / "archive").read_bytes(), b"content")
                else:
                    with self.assertRaises(RuntimeError):
                        r.extract_artifact(archive, output, {"archive"}, digest)

    def test_existing_destination_is_not_overwritten(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "keep").write_bytes(b"keep")
            with self.assertRaisesRegex(RuntimeError, "empty"):
                r.download(FakeApi(), {}, root)


class PublicationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.assets = Path(self.temp.name)
        self.plan = r.select(FakeApi(), CURRENT, now=NOW)
        for name in r.all_filenames(self.plan["tag"]):
            (self.assets / name).write_bytes(b"asset")
        self.api = FakeApi()
        self.draft = public_release(self.plan["tag"], 44)
        self.draft.update(draft=True, published_at=None, target_commitish=r.BASE_SHA)
        for index, asset in enumerate(self.draft["assets"], 1):
            asset.update(id=index, size=5, digest="sha256:" + hashlib.sha256(b"asset").hexdigest())
        self.remote_assets = copy.deepcopy(self.draft["assets"])
        self.draft["assets"] = []
        self.api.reserve(CURRENT)
        self.commands = []

    def execute(self, command, **kwargs):
        self.commands.append(command)
        if command[:4] == ["gh", "api", "--method", "POST"]:
            if command[4] == f"repos/{r.REPO}/releases":
                self.api.releases[self.plan["tag"]] = self.draft
                return subprocess.CompletedProcess(command, 0, stdout=json.dumps(self.draft))
            name = command[4].split("?name=")[1]
            asset = next((a for a in self.remote_assets if a["name"] == name), None)
            if asset is not None:
                self.draft["assets"].append(copy.deepcopy(asset))
        elif "stdout" in kwargs:
            kwargs["stdout"].write(b"asset")
        elif "PATCH" in command:
            self.draft.update(draft=False, published_at="2026-12-22T00:00:00Z")

    def publish(self):
        r.publish(self.api, self.plan, ROOT, self.assets, CURRENT)

    def test_signed_verification_and_rechecks_gate_draft_then_finalization(self):
        with patch.object(r, "verify_assets") as verify, patch.object(r, "recheck") as recheck, \
                patch.object(r.subprocess, "run", side_effect=self.execute):
            self.publish()
        self.assertEqual(verify.call_count, 2)  # Local packages and bytes downloaded from draft.
        self.assertEqual(recheck.call_count, 2)
        self.assertEqual(recheck.call_args.kwargs, {"draft_id": 44, "trigger": None})
        create = self.commands[0]
        self.assertEqual(create[:5], ["gh", "api", "--method", "POST", f"repos/{r.REPO}/releases"])
        self.assertIn("draft=true", create)
        self.assertIn("generate_release_notes=true", create)
        notes, = [arg for arg in create if arg.startswith("body=")]
        self.assertIn("v0.12.0", notes)
        self.assertIn("schema version 1", notes)
        self.assertIn("`onInit`", notes)
        self.assertIn("first fixed update", notes)
        self.assertTrue(all("/releases/44/assets?name=" in c[4]
                            for c in self.commands if "--input" in c))
        self.assertNotIn("--clobber", " ".join(" ".join(c) for c in self.commands))
        self.assertIn("PATCH", self.commands[-1])
        self.assertIn("repos/" + r.REPO + "/releases/44", self.commands[-1])

    def test_verification_or_identity_failure_prevents_any_publication(self):
        with patch.object(r, "verify_assets", side_effect=RuntimeError("bad signature")), \
                patch.object(r.subprocess, "run") as execute:
            with self.assertRaisesRegex(RuntimeError, "bad signature"):
                self.publish()
            execute.assert_not_called()
        with patch.object(r, "verify_assets"), patch.object(r, "recheck", side_effect=RuntimeError("tag moved")), \
                patch.object(r.subprocess, "run") as execute:
            with self.assertRaisesRegex(RuntimeError, "tag moved"):
                self.publish()
            execute.assert_not_called()

    def test_partial_draft_or_failed_remote_verification_is_never_public(self):
        for partial in (True, False):
            with self.subTest(partial=partial):
                self.setUp()
                if partial:
                    self.remote_assets.pop()
                with patch.object(r, "verify_assets", side_effect=[None, RuntimeError("remote mismatch")]), \
                        patch.object(r, "recheck"), patch.object(r.subprocess, "run", side_effect=self.execute):
                    with self.assertRaises(RuntimeError):
                        self.publish()
                self.assertTrue(self.draft["draft"])
                self.assertFalse(any("PATCH" in c for c in self.commands))

    def test_real_recheck_accepts_numeric_draft_when_tag_endpoint_cannot_return_it(self):
        with patch.object(r, "verify_assets"), patch.object(r.subprocess, "run", side_effect=self.execute):
            self.publish()
        self.assertFalse(self.draft["draft"])
        self.assertIn("releases/44", self.api.calls)
        self.assertNotIn("releases/tags/" + self.plan["tag"], self.api.calls)

    def test_existing_draft_or_public_release_is_never_overwritten(self):
        for draft in (True, False):
            with self.subTest(draft=draft):
                self.api.releases[self.plan["tag"]] = copy.deepcopy(self.draft)
                self.api.releases[self.plan["tag"]]["draft"] = draft
                with patch.object(r, "verify_assets"), patch.object(r, "recheck"), \
                        patch.object(r.subprocess, "run") as execute:
                    with self.assertRaisesRegex(RuntimeError, "already exists"):
                        self.publish()
                    execute.assert_not_called()

    def test_final_draft_identity_and_asset_mutations_prevent_patch(self):
        mutations = [lambda d: d.update(id=45), lambda d: d.update(tag_name="v0.14.0"),
                     lambda d: d.update(target_commitish="a" * 40),
                     lambda d: d.update(prerelease=True), lambda d: d.update(draft=False),
                     lambda d: d.update(published_at="2026-12-22T00:00:00Z"),
                     lambda d: d["author"].update(login="intruder"),
                     lambda d: d["assets"].pop(),
                     lambda d: d["assets"][0].update(id=900),
                     lambda d: d["assets"][0].update(name="unexpected"),
                     lambda d: d["assets"][0].update(size=6),
                     lambda d: d["assets"][0].update(state="new"),
                     lambda d: d["assets"][0].update(digest="sha256:" + "0" * 64)]
        for mutate in mutations:
            with self.subTest(mutation=mutate):
                self.setUp()
                def recheck(api, plan, current, draft_id=None, trigger=None):
                    if draft_id is not None:
                        mutate(self.draft)
                with patch.object(r, "verify_assets"), patch.object(r, "recheck", side_effect=recheck), \
                        patch.object(r.subprocess, "run", side_effect=self.execute):
                    with self.assertRaises((RuntimeError, StopIteration)):
                        self.publish()
                self.assertFalse(any("PATCH" in c for c in self.commands))

    def test_wrong_create_identity_is_never_uploaded_or_published(self):
        for changes in ({"id": 0}, {"id": "44"}, {"tag_name": "v0.14.0"},
                        {"target_commitish": "a" * 40}, {"prerelease": True},
                        {"author": {"login": "intruder"}}):
            with self.subTest(changes=changes):
                self.setUp()
                self.draft.update(changes)
                with patch.object(r, "verify_assets"), patch.object(r, "recheck"), \
                        patch.object(r.subprocess, "run", side_effect=self.execute):
                    with self.assertRaises(RuntimeError):
                        self.publish()
                self.assertEqual(len(self.commands), 1)

    def test_create_or_upload_failure_stops_without_retry_or_patch(self):
        for upload in (False, True):
            with self.subTest(upload=upload):
                self.setUp()
                failed = []
                def execute(command, **kwargs):
                    if ("--input" in command) == upload:
                        self.commands.append(command)
                        failed.append(command)
                        raise subprocess.CalledProcessError(1, command)
                    return self.execute(command, **kwargs)
                with patch.object(r, "verify_assets"), patch.object(r, "recheck"), \
                        patch.object(r.subprocess, "run", side_effect=execute):
                    with self.assertRaises(subprocess.CalledProcessError):
                        self.publish()
                self.assertEqual(len(failed), 1)
                self.assertEqual(len(self.commands), 2 if upload else 1)
                self.assertFalse(any("PATCH" in c for c in self.commands))

    def test_remote_bytes_must_match_local_bytes_even_with_mocked_verifier(self):
        def execute(command, **kwargs):
            if "stdout" in kwargs:
                self.commands.append(command)
                kwargs["stdout"].write(b"other")
                return
            return self.execute(command, **kwargs)
        with patch.object(r, "verify_assets"), patch.object(r, "recheck"), \
                patch.object(r.subprocess, "run", side_effect=execute):
            with self.assertRaisesRegex(RuntimeError, "bytes changed"):
                self.publish()
        self.assertFalse(any("PATCH" in c for c in self.commands))

    def test_tagged_verifier_is_called_with_all_signatures_required_and_arch_checked(self):
        for target, cpu in zip(r.MACS, (0x0100000C, 0x01000007)):
            base = f"kardyn-{self.plan['tag']}-{target}"
            with tarfile.open(self.assets / (base + ".tar.gz"), "w:gz") as package:
                info = tarfile.TarInfo(base + "/kardyn")
                data = struct.pack("<II", 0xFEEDFACF, cpu)
                info.size = len(data)
                package.addfile(info, io.BytesIO(data))
        with patch.object(r, "validate_source"), patch.object(r.subprocess, "run") as execute:
            r.verify_assets(self.plan, ROOT, self.assets)
            self.assertEqual(execute.call_args.args[0][-1], "--require-signed")
            self.assertEqual(execute.call_args.args[0][1], str(ROOT / "scripts/verify-release.py"))
            target = r.MACS[0]
            base = f"kardyn-{self.plan['tag']}-{target}"
            with tarfile.open(self.assets / (base + ".tar.gz"), "w:gz") as package:
                info = tarfile.TarInfo(base + "/kardyn")
                info.size = 8
                package.addfile(info, io.BytesIO(struct.pack("<II", 0xFEEDFACF, 0x01000007)))
            with self.assertRaisesRegex(RuntimeError, "architecture"):
                r.verify_assets(self.plan, ROOT, self.assets)


class SignedPackageIntegrationTests(unittest.TestCase):
    def test_real_tagged_verifier_checks_five_archives_and_rejects_a_bad_signature(self):
        # A disposable test key exercises the established signer and verifier.
        # The distributor key and network are never accessed.
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / "source"
            assets = root / "assets"
            assets.mkdir()
            (source / "scripts").mkdir(parents=True)
            (source / "keys").mkdir()
            shutil.copy(ROOT / "scripts/verify-release.py", source / "scripts")
            private = root / "test.key"
            subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", str(private)], check=True,
                           stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
            der = subprocess.check_output(["openssl", "pkey", "-in", str(private), "-pubout", "-outform", "DER"])
            public = der[-32:]
            (source / "keys/kardyn-release.pub").write_bytes(public)
            (assets / "kardyn-release.pub").write_bytes(public)
            plan = {"tag": "v0.13.0"}
            for index, target in enumerate(r.TARGETS):
                base = f"kardyn-{plan['tag']}-{target}"
                files = {"README.md": b"# Kardyn v0.13.0\n", "LICENSE": b"test"}
                for doc in ("inventory", "abilities", "animation", "combat", "architecture", "game-systems",
                            "frame-timing", "fingerprints-and-telemetry", "components", "entity-pools",
                            "scene-transitions", "project-validation"):
                    files[f"docs/{doc}.md"] = b"test"
                if target == "wasm32":
                    files.update({"web/kardyn.js": b"test", "web/kardyn_wasm.wasm": b"\0asm\x01\0\0\0"})
                else:
                    binary = "kardyn.exe" if "windows" in target else "kardyn"
                    cpu = 0x0100000C if target == r.MACS[0] else 0x01000007
                    data = struct.pack("<II", 0xFEEDFACF, cpu) + bytes([index])
                    executable = root / binary
                    executable.write_bytes(data)
                    subprocess.run(["bash", str(ROOT / "scripts/sign-engine.sh"), str(executable), str(private)],
                                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
                    files[binary] = data
                    files[binary + ".sig"] = executable.with_name(binary + ".sig").read_bytes()
                    files[binary + ".pub"] = public
                    files["keys/kardyn-release.pub"] = public
                    files["sdk/kardyn.d.ts"] = b"test"
                    (assets / (base + ".sig")).write_bytes(files[binary + ".sig"])
                    for name in ("README.md", "scene.toml", "duel.toml", "script.ts", "equipment.ts", "abilities.ts",
                                 "replay.json", "combat.json", "equipment.json", "abilities.json", "ability-drill.json",
                                 "duel.json"):
                        files["examples/third-person-3d/" + name] = b"test"
                    for name in ("scene.toml", "script.ts", "level2.toml", "level2.ts"):
                        files["examples/citadel-3d/" + name] = b"test"
                archive = assets / (base + (".zip" if "windows" in target else ".tar.gz"))
                if "windows" in target:
                    with zipfile.ZipFile(archive, "w") as package:
                        for name, content in files.items():
                            package.writestr(base + "/" + name, content)
                else:
                    with tarfile.open(archive, "w:gz") as package:
                        for name, content in files.items():
                            info = tarfile.TarInfo(base + "/" + name)
                            info.size = len(content)
                            package.addfile(info, io.BytesIO(content))
                checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
                archive.with_name(archive.name + ".sha256").write_text(f"{checksum}  {archive.name}\n")
            with patch.object(r, "validate_source"), patch("sys.stdout", new_callable=io.StringIO):
                r.verify_assets(plan, source, assets)
                (assets / f"kardyn-{plan['tag']}-{r.MACS[0]}.sig").write_bytes(b"invalid")
                with self.assertRaises(subprocess.CalledProcessError):
                    r.verify_assets(plan, source, assets)


if __name__ == "__main__":
    unittest.main()
