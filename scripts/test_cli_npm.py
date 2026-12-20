"""Offline CLI release, archive and Trusted Publishing checks."""

import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import cli_npm as cli
from package_plugin import tar_bytes

ROOT = Path(__file__).resolve().parents[1]


class CliTests(unittest.TestCase):
    def setUp(self):
        self.files = {name: (ROOT / "npm" / name).read_bytes() for name in cli.FILES}
        self.version = json.loads(self.files["package.json"])["version"]
        self.source = "e" * 40
        self.event = {"inputs": {"version": self.version, "operation": "verify"}}

    def test_only_tagged_files_with_expected_metadata(self):
        def read(cmd, timeout):
            self.assertEqual(cmd[:2], ["git", "show"])
            self.assertTrue(cmd[2].startswith(self.source + ":npm/"))
            return self.files[cmd[2].split(":npm/")[1]]

        with patch("cli_npm.subprocess.check_output", side_effect=read):
            files = cli.contents(cli.launcher(self.source, self.version))
            self.assertEqual(set(files), {"package/" + name for name in self.files})
            self.assertEqual(files["package/bin/jiandu.js"], (0o755, self.files["bin/jiandu.js"]))
            for key, wrong in (("name", "@bigduu/jiandu-plugin"), ("version", "3.2.1"),
                               ("bin", {}), ("publishConfig", {"access": "restricted"})):
                original = self.files["package.json"]
                self.files["package.json"] = json.dumps({**json.loads(original), key: wrong}).encode()
                with self.assertRaisesRegex(ValueError, "identity"):
                    cli.launcher(self.source, self.version)
                self.files["package.json"] = original

    def test_candidate_and_plugin_activation_never_publish(self):
        with patch("cli_npm.select_release", side_effect=[None, ("0.8.0", "activate")]), \
                patch("cli_npm.download_release") as download:
            cli.prepare({}, None)
            with self.assertRaisesRegex(ValueError, "operation"):
                cli.prepare({}, None)
            download.assert_not_called()

    @patch("cli_npm.download_release", return_value="e" * 40)
    @patch("cli_npm.verify_signed")
    @patch("cli_npm.launcher", return_value=b"launcher")
    @patch("cli_npm.registry", return_value=None)
    def test_verify_checks_signatures_before_packing_and_publish_requires_bootstrap(
            self, registry, launcher, verify, download):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {}, clear=True):
            path = Path(tmp) / "cli.tgz"
            verify.side_effect = ValueError("bad signature")
            with self.assertRaisesRegex(ValueError, "bad signature"):
                cli.prepare(self.event, path)
            launcher.assert_not_called()
            verify.side_effect = None
            cli.prepare(self.event, path)
            self.assertEqual(path.read_bytes(), b"launcher")
            launcher.assert_called_once_with(self.source, self.version)
            self.event["inputs"]["operation"] = "publish"
            with self.assertRaisesRegex(ValueError, "trusted publisher"):
                cli.prepare(self.event, path)

    @patch("cli_npm.urllib.request.urlopen")
    def test_existing_package_integrity_and_stale_latest(self, read):
        data = tar_bytes([("package/package.json", b"{}", 0o644)])
        version = "0.10.1"
        dist = {"integrity": cli.integrity(data),
                "tarball": f"{cli.REGISTRY}/{cli.PACKAGE}/-/jiandu-{version}.tgz"}
        info = {"versions": {version: {"dist": dist}, "0.10.10": {}}, "dist-tags": {}}
        read.side_effect = lambda *args, **kwargs: io.BytesIO(data)
        self.assertTrue(cli.needs_upload(info, "0.11.0", data, "publish"))
        self.assertFalse(cli.needs_upload(info, version, data, "verify"))
        for latest in ("0.10.1", "0.10.10"):
            info["dist-tags"]["latest"] = latest
            self.assertFalse(cli.needs_upload(info, version, data, "publish"))
        info["dist-tags"]["latest"] = "0.9.9"
        with self.assertRaisesRegex(ValueError, "stale"):
            cli.needs_upload(info, version, data, "publish")
        with self.assertRaisesRegex(ValueError, "immutable"):
            cli.needs_upload(info, version, tar_bytes([]), "verify")
        dist["integrity"] = "wrong"
        with self.assertRaisesRegex(ValueError, "integrity"):
            cli.needs_upload(info, version, data, "verify")
        dist["tarball"] = "https://example.invalid"
        with self.assertRaisesRegex(ValueError, "URL"):
            cli.needs_upload(info, version, data, "verify")

    def test_workflow_keeps_oidc_in_publish_only(self):
        workflows = ROOT / ".github/workflows"
        self.assertFalse((workflows / "npm-publish.yml").exists())
        source = (workflows / "publish-cli-npm.yml").read_text(encoding="utf-8")
        verify, publish = source.split("\n  publish:\n")
        for token in ("NPM_TOKEN", "NODE_AUTH_TOKEN", "secrets."):
            self.assertNotIn(token, source)
        self.assertNotIn("id-token", verify)
        self.assertIn("workflows: [Jiandu optional plugin producer]", verify)
        for job in (verify, publish):
            self.assertIn("github.ref == 'refs/heads/main'", job)
        for expected in ("environment: npm-cli", "id-token: write", "inputs.operation == 'publish'",
                         "needs.verify.outputs.missing == 'true'", "--provenance", "--ignore-scripts",
                         "--fetch-retries=0", "package=@bigduu/jiandu\n"):
            self.assertIn(expected, publish)
        self.assertNotIn("checkout", publish)
        self.assertEqual(publish.count("npm publish "), 1)
