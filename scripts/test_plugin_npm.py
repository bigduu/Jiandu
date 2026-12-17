"""Exercise release selection and npm transitions without network or credentials."""

import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import plugin_npm as npm


def producer():
    return {
        "path": ".github/workflows/plugin-release.yml", "event": "workflow_dispatch",
        "head_repository": {"full_name": npm.REPO}, "head_branch": "main",
        "conclusion": "success", "id": 123, "run_attempt": 2, "head_sha": "b" * 40,
    }


class PluginNpmTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.archive = Path(temp.name) / "plugin.tgz"
        self.data = b"test fixture"
        self.archive.write_bytes(self.data)
        self.digest = npm.integrity(self.data)

    @patch("plugin_npm.source_version", return_value="0.9.0")
    @patch("plugin_npm.github")
    def test_only_successful_release_job_from_main_is_selected(self, github, source_version):
        event = {"workflow_run": producer()}
        job = {"name": "publish", "conclusion": "skipped"}
        github.return_value = {"jobs": [job]}
        self.assertIsNone(npm.select_release(event))
        github.assert_called_once_with("actions/runs/123/attempts/2/jobs?per_page=100")
        job["conclusion"] = "success"
        self.assertEqual(npm.select_release(event), ("0.9.0", "publish"))
        source_version.assert_called_once_with("b" * 40)
        for key, value in [("head_branch", "dev"), ("event", "push"), ("path", "other.yml"),
                           ("conclusion", "failure"), ("head_repository", {"full_name": "fork/Jiandu"})]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                npm.select_release({"workflow_run": {**producer(), key: value}})

    @patch("plugin_npm.source_version", return_value="0.9.0")
    @patch("plugin_npm.github")
    @patch("plugin_npm.command")
    def test_tag_attempt_publication_and_digests_must_match(self, command, github, source_version):
        run = producer()
        source = run["head_sha"]
        message = f"Jiandu v0.9.0; source {source}; run 123 attempt 2"
        ref = {"object": {"type": "tag", "sha": "tag-hash"}}
        release = {"tag_name": "v0.9.0", "draft": False, "prerelease": False,
                   "published_at": "time", "assets": [{"name": "plugin.tgz", "digest": "wrong"}]}
        for annotation, metadata, reason in [
                (message + "0", release, "producer run"),
                (message, dict(release, draft=True), "published stable"),
                (message, dict(release, prerelease=True), "published stable"),
                (message, release, "digests")]:
            github.side_effect = [ref, metadata]
            command.side_effect = [source, "tag-hash", annotation, ""]
            with self.assertRaisesRegex(ValueError, reason):
                npm.download_release(self.archive.parent, "0.9.0", run)

    @patch("plugin_npm.download_release")
    @patch("plugin_npm.package", return_value=b"prepared")
    @patch("plugin_npm.already_published", return_value=False)
    def test_new_stable_upload_requires_signed_metadata(self, existing, package, download):
        with self.assertRaisesRegex(ValueError, "signed release metadata"):
            npm.prepare({"inputs": {"version": "3.14.15", "operation": "publish"}}, self.archive)
        self.assertEqual(self.archive.read_bytes(), self.data)

    def test_activate_is_manual_and_pinned(self):
        for version in ["0.8.1", "latest", "v0.8.0", "0.8.0-oidc.0", "0.8.0\nx=1"]:
            with self.assertRaises(ValueError):
                npm.select_release({"inputs": {"version": version, "operation": "activate"}})
        inputs = {"version": "0.8.0", "operation": "activate"}
        self.assertEqual(npm.select_release({"inputs": inputs}), ("0.8.0", "activate"))

    @patch("plugin_npm.download_release")
    @patch("plugin_npm.package", return_value=b"prepared")
    @patch("plugin_npm.already_published", return_value=False)
    def test_verify_never_stages_an_upload(self, existing, package, download):
        npm.prepare({"inputs": {"version": "0.9.0", "operation": "verify"}}, self.archive)
        self.assertEqual(self.archive.read_bytes(), self.data)
        existing.assert_called_once_with("0.9.0", b"prepared")

    @patch("plugin_npm.urllib.request.urlopen")
    @patch("plugin_npm.registry")
    def test_registry_digest_and_immutable_archive(self, registry, urlopen):
        url = f"{npm.REGISTRY}/{npm.PACKAGE}/-/jiandu-plugin-0.9.0.tgz"
        registry.return_value = {"dist": {"tarball": url, "integrity": self.digest}}
        urlopen.side_effect = [io.BytesIO(self.data), io.BytesIO(self.data), io.BytesIO(b"bad")]
        self.assertTrue(npm.already_published("0.9.0", self.data))
        with self.assertRaisesRegex(ValueError, "immutable"):
            npm.already_published("0.9.0", b"mismatch")
        with self.assertRaisesRegex(ValueError, "integrity"):
            npm.already_published("0.9.0", self.data)

    @patch("plugin_npm.subprocess.run")
    @patch("plugin_npm.registry", return_value={"version": "0.9.0"})
    @patch("plugin_npm.already_published", return_value=False)
    def test_prevent_overwrite_downgrade_and_changed_upload(self, existing, registry, run):
        for version in ("0.8.1", "0.9.0"):
            with self.assertRaisesRegex(ValueError, "newer"):
                npm.publish(self.archive, version, self.digest)
        with self.assertRaisesRegex(ValueError, "changed"):
            npm.publish(self.archive, "0.9.1", "wrong")
        existing.return_value = True
        npm.publish(self.archive, "0.9.0", self.digest)
        run.assert_not_called()

    @patch("plugin_npm.published_tags")
    @patch("plugin_npm.subprocess.run")
    @patch("plugin_npm.registry", return_value={"version": "0.8.0"})
    @patch("plugin_npm.already_published")
    def test_provenance_tag_and_post_publish_checks(self, existing, registry, run, tags):
        for version, tag in [("0.9.0", "latest"), (npm.ACTIVATION, "oidc-check")]:
            existing.side_effect = [False, True]
            tags.return_value = {"latest": "0.8.0", tag: version}
            npm.publish(self.archive, version, self.digest)
            args = run.call_args.args[0]
            self.assertEqual(args[:2], ["npm", "publish"])
            self.assertEqual(args[args.index("--tag") + 1], tag)
            self.assertIn("--provenance", args)
            self.assertIn("--ignore-scripts", args)
            self.assertIn("--fetch-retries=0", args)
            existing.assert_called_with(version, self.data)
        existing.side_effect = [False]
        tags.return_value = {"latest": npm.ACTIVATION, "oidc-check": npm.ACTIVATION}
        with self.assertRaisesRegex(ValueError, "latest changed"):
            npm.publish(self.archive, npm.ACTIVATION, self.digest)

    @patch("plugin_npm.time.sleep")
    @patch("plugin_npm.published_tags")
    @patch("plugin_npm.subprocess.run")
    @patch("plugin_npm.registry", return_value={"version": "0.8.0"})
    @patch("plugin_npm.already_published")
    def test_delayed_tag_version_and_tarball_only_upload_once(self, existing, registry, run, tags, sleep):
        missing = npm.urllib.error.HTTPError("test", 404, "Not Found", {}, None)
        unavailable = npm.urllib.error.HTTPError("test", 503, "Unavailable", {}, None)
        pending = {"latest": "0.8.0"}
        ready = {**pending, "oidc-check": npm.ACTIVATION}
        tags.side_effect = [pending, unavailable, pending, ready, ready, ready]
        existing.side_effect = [False, False, missing, True]
        npm.publish(self.archive, npm.ACTIVATION, self.digest)
        run.assert_called_once()
        self.assertEqual(sleep.call_count, 5)
        self.assertEqual(existing.call_count, 4)

    @patch("plugin_npm.time.sleep")
    @patch("plugin_npm.published_tags", return_value={"latest": "0.8.0"})
    @patch("plugin_npm.time.monotonic", side_effect=[0, 1, 539, 540])
    def test_stale_stable_tag_hits_bounded_deadline(self, monotonic, tags, sleep):
        with self.assertRaisesRegex(TimeoutError, "still unavailable"):
            npm.wait_for_publication("0.9.0", self.data, "latest", "0.8.0")
        sleep.assert_called_once_with(1)

    @patch("plugin_npm.time.sleep")
    @patch("plugin_npm.published_tags", return_value={"latest": "0.9.0"})
    @patch("plugin_npm.already_published")
    def test_permanent_registry_or_digest_errors_fail_immediately(self, existing, tags, sleep):
        existing.side_effect = [npm.urllib.error.HTTPError("test", 403, "Forbidden", {}, None),
                                ValueError("npm integrity mismatch")]
        for error in (npm.urllib.error.HTTPError, ValueError):
            with self.assertRaises(error):
                npm.wait_for_publication("0.9.0", self.data, "latest", "0.8.0")
        sleep.assert_not_called()
