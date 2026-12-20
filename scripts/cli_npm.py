"""Build the standalone npm launcher only from a verified Jiandu release."""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import urllib.error
import urllib.request

from package_plugin import sha256, tar_bytes, validate_version
from plugin_npm import (REGISTRY, REPO, contents, download_release, integrity,
                        select_release)
from sign_plugin import verify_signed

PACKAGE = "@bigduu/jiandu"
FILES = ("package.json", "README.md", "LICENSE", "bin/jiandu.js", "install.js")


def launcher(source, version):
    entries = []
    for name in FILES:
        data = subprocess.check_output(["git", "show", f"{source}:npm/{name}"], timeout=30)
        if name == "package.json":
            meta = json.loads(data)
            if (meta["name"] != PACKAGE or meta["version"] != version
                    or meta["repository"]["url"] != f"git+https://github.com/{REPO}.git"
                    or meta["bin"] != {"jiandu": "bin/jiandu.js"}
                    or meta["scripts"].get("postinstall") != "node install.js"
                    or meta["publishConfig"] != {"access": "public"}):
                raise ValueError("unexpected CLI identity or installation contract")
        entries.append(("package/" + name, data, 0o755 if name == "bin/jiandu.js" else 0o644))
    return tar_bytes(entries)


def registry():
    try:
        with urllib.request.urlopen(REGISTRY + "/" + PACKAGE, timeout=30) as response:
            info = json.load(response)
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return None
        raise
    if info["name"] != PACKAGE:
        raise ValueError("unexpected npm package")
    return info


def needs_upload(info, version, data, operation):
    if info is None:
        if operation == "publish":
            raise ValueError("create @bigduu/jiandu and register its trusted publisher first")
        return True
    if version not in info["versions"]:
        return True
    dist = info["versions"][version]["dist"]
    url = f"{REGISTRY}/{PACKAGE}/-/jiandu-{version}.tgz"
    if dist["tarball"] != url:
        raise ValueError("unexpected CLI tarball URL")
    with urllib.request.urlopen(url, timeout=60) as response:
        actual = response.read(1024 * 1024)
    if integrity(actual) != dist["integrity"]:
        raise ValueError("CLI registry integrity mismatch")
    # gzip implementations can produce different bytes for the same files.
    if contents(data) != contents(actual):
        raise ValueError("immutable CLI version differs from the release")
    if operation == "publish":
        latest = info["dist-tags"].get("latest", "")
        validate_version(latest)
        if (latest not in info["versions"]
                or tuple(map(int, latest.split("."))) < tuple(map(int, version.split(".")))):
            raise ValueError("CLI already exists but latest is stale")
    return False


def prepare(event, archive):
    selection = select_release(event)
    if selection is None:
        print("Candidate only, skipping CLI publication.")
        return
    version, operation = selection
    if operation not in ("verify", "publish"):
        raise ValueError("unsupported CLI operation")
    with tempfile.TemporaryDirectory() as tmp:
        source = download_release(Path(tmp), version, event.get("workflow_run"))
        verify_signed(Path(tmp), version)
    data = launcher(source, version)
    missing = needs_upload(registry(), version, data, operation)
    digest = sha256(data)
    print(f"{PACKAGE}@{version} from {source}, SHA-256 {digest}, missing={missing}")
    archive.write_bytes(data)
    if "GITHUB_OUTPUT" in os.environ:
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print(f"version={version}\nsha256={digest}\nmissing={str(missing).lower()}", file=output)


if __name__ == "__main__":
    prepare(json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes()), Path("cli.tgz"))
