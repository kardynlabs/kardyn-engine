"""Exercise the preview publication gate without contacting GitHub."""

import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("preview", Path(__file__).with_name("verify-preview.py"))
preview = importlib.util.module_from_spec(spec)
spec.loader.exec_module(preview)


class PreviewTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.commit = "a" * 40

    def fixture(self, tag):
        directory = self.root / tag
        directory.mkdir()
        self.args = (tag, self.commit, directory, self.root / (tag + ".json"))
        self.assets = []
        for name in preview.expected_assets(tag):
            data = name.encode()
            (directory / name).write_bytes(data)
            self.assets.append(dict(name=name, size=len(data), state="uploaded",
                                    digest="sha256:" + hashlib.sha256(data).hexdigest(),
                                    browser_download_url=f"{preview.REPO}/releases/download/{tag}/{name}"))

        def release(version, prerelease):
            return dict(tag_name=version, draft=False, prerelease=prerelease,
                        html_url=f"{preview.REPO}/releases/tag/{version}",
                        published_at="2025-01-01T00:00:00Z", target_commitish="main")

        self.ref = dict(ref=f"refs/tags/{tag}", object=dict(type="commit", sha=self.commit))
        self.latest = release(preview.STABLE, False)
        self.release = dict(release(tag, True), assets=self.assets)
        responses = {f"git/ref/tags/{tag}": self.ref, f"releases/tags/{tag}": self.release,
                     "releases/latest": self.latest}
        self.enterContext(patch.object(preview, "fetch", side_effect=responses.__getitem__))

    def test_signed_preview_and_exclusive_output(self):
        for tag in ("v1.0.0-beta", "v1.0.0-rc", "v1.0.0-rc.2"):
            self.fixture(tag)
            with patch.object(preview.subprocess, "run") as verify:
                preview.verify(*self.args)
                verify.assert_called_once_with([preview.sys.executable, str(preview.VERIFIER),
                                                str(self.args[2]), tag, "--require-signed"], check=True)
                output = self.args[-1]
                record = json.loads(output.read_bytes())
                self.assertEqual((tag, self.commit, preview.STABLE, 15),
                                 (record["tag"], record["commit"], record["stable"], len(record["sha256"])))
                with self.assertRaises(FileExistsError):
                    preview.verify(*self.args)

    def test_metadata_and_download_failures_leave_no_record(self):
        self.fixture("v1.0.0-beta")
        with patch.object(preview.subprocess, "run"):
            for target, changes in [
                (self.ref["object"], dict(sha="b" * 40)),
                (self.release, dict(draft=True)), (self.release, dict(prerelease=False)),
                (self.release, dict(published_at="2999-01-01T00:00:00Z")),
                (self.latest, dict(tag_name="v1.0.0-rc.2")),
                (self.assets[0], dict(browser_download_url="https://example.org/file")),
                (self.assets[0], dict(name="../file")), (self.assets[0], dict(state="new")),
                (self.assets[0], dict(size=0)), (self.assets[0], dict(digest="sha256:bad")),
                (self.release, dict(assets=self.assets[:-1])),
                (self.release, dict(assets=self.assets + self.assets[:1])),
            ]:
                with self.subTest(fields=list(changes)), patch.dict(target, changes):
                    with self.assertRaises(ValueError):
                        preview.verify(*self.args)
                    self.assertFalse(self.args[-1].exists())

    def test_invalid_archive_does_not_produce_a_record(self):
        self.fixture("v1.0.0-rc")
        with self.assertRaises(subprocess.CalledProcessError):
            preview.verify(*self.args)
        self.assertFalse(self.args[-1].exists())


if __name__ == "__main__":
    unittest.main()
