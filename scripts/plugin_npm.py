"""Prepare Bamboo's npm transport from an existing signed Jiandu release."""

import base64
import hashlib
import http.client
import io
import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.error
import urllib.request
from pathlib import Path

from package_plugin import (TARGETS, artifact_name, bundle_name, json_bytes, sha256,
                            tar_bytes, validate_version, verify_artifact)
from sign_plugin import DEFAULT_PUBLIC_KEY_FILE, verify_signed

REPO = "bigduu/Jiandu"
PACKAGE = "@bigduu/jiandu-plugin"
REGISTRY = "https://registry.npmjs.org"
BOOTSTRAP = "0.8.0"
ACTIVATION = BOOTSTRAP + "-oidc.0"


def command(*args):
    return subprocess.check_output(args, text=True, timeout=90).strip()


def github(path):
    return json.loads(command("gh", "api", "repos/" + REPO + "/" + path))


def source_version(source):
    if not re.fullmatch("[0-9a-f]{40}", source):
        raise ValueError("expected full source SHA")
    subprocess.run(["git", "merge-base", "--is-ancestor", source, "HEAD"], check=True)
    manifest = tomllib.loads(command("git", "show", source + ":Cargo.toml"))
    version = manifest["workspace"]["package"]["version"]
    validate_version(version)
    return version


def select_release(event):
    run = event.get("workflow_run")
    if run is None:
        inputs = event["inputs"]
        version, operation = inputs["version"], inputs["operation"]
        validate_version(version)
        if operation not in ("verify", "publish") and not (operation == "activate" and version == BOOTSTRAP):
            raise ValueError("invalid operation or activation version")
        return version, operation

    if (run["path"] != ".github/workflows/plugin-release.yml" or run["event"] != "workflow_dispatch"
            or run["head_repository"]["full_name"] != REPO or run["head_branch"] != "main"
            or run["conclusion"] != "success"):
        raise ValueError("unexpected producer")
    jobs = github(f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100")
    publish, = [job for job in jobs["jobs"] if job["name"] == "publish"]
    if publish["conclusion"] == "skipped":
        return None
    if publish["conclusion"] != "success":
        raise ValueError("producer did not publish")
    return source_version(run["head_sha"]), "publish"


def download_release(directory, version, run):
    tag = "v" + version
    ref = "refs/tags/" + tag
    source = command("git", "rev-parse", ref + "^{commit}")
    remote = github("git/ref/tags/" + tag)["object"]
    if (remote["type"] != "tag" or remote["sha"] != command("git", "rev-parse", ref)
            or source_version(source) != version):
        raise ValueError("tag does not match the release source")
    if run:
        expected = f"Jiandu {tag}; source {source}; run {run['id']} attempt {run['run_attempt']}"
        if source != run["head_sha"] or command("git", "tag", "-l", tag, "--format=%(contents)") != expected:
            raise ValueError("tag does not match the completed producer run")

    release = github("releases/tags/" + tag)
    if release["tag_name"] != tag or release["draft"] or release["prerelease"] or not release["published_at"]:
        raise ValueError("expected a published stable release")
    command("gh", "release", "download", tag, "--repo", REPO, "--dir", str(directory))
    digests = {path.name: "sha256:" + sha256(path.read_bytes()) for path in directory.iterdir()}
    if digests != {asset["name"]: asset["digest"] for asset in release["assets"]}:
        raise ValueError("release assets differ from GitHub digests")
    return source


def package(directory, version, activate=False, public_key_file=DEFAULT_PUBLIC_KEY_FILE):
    if activate and version != BOOTSTRAP:
        raise ValueError("activation requires the bootstrap release")
    verify_signed(directory, version, public_key_file)
    metadata = {
        "name": PACKAGE, "version": ACTIVATION if activate else version, "license": "MIT",
        "description": "Jiandu plugin for Bamboo",
        "repository": {"type": "git", "url": f"git+https://github.com/{REPO}.git"},
        "homepage": "https://github.com/" + REPO,
    }
    if (directory / "bamboo-release.json").exists():
        metadata["bambooRelease"] = {
            "payload": (directory / "bamboo-release.json").read_bytes().decode(),
            "signature": (directory / "bamboo-release.json.sig").read_text().strip(),
        }
    bundle = directory / bundle_name(version)
    entries = [
        ("package/package.json", json_bytes(metadata), 0o644),
        ("package/bundle.tar.gz", bundle.read_bytes(), 0o644),
        ("package/bundle.tar.gz.sig", bundle.with_suffix(".gz.sig").read_bytes(), 0o644),
    ]
    with tarfile.open(bundle, "r:gz") as archive:
        for member in archive:
            entries.append(("package/" + member.name, archive.extractfile(member).read(), 0o644))
    manifest = json.loads((directory / "plugin.json").read_bytes())
    for platform, (_, _, filename) in TARGETS.items():
        binary = verify_artifact(directory / artifact_name(version, platform), platform,
                                 manifest["artifacts"][platform]["sha256"])
        entries.append((f"package/bin/{platform}/{filename}", binary, 0o755))
    return tar_bytes(entries)


def integrity(data):
    return "sha512-" + base64.b64encode(hashlib.sha512(data).digest()).decode("ascii")


def registry(version):
    url = REGISTRY + "/@bigduu%2fjiandu-plugin/" + version
    try:
        with urllib.request.urlopen(url, timeout=30) as response:
            record = json.load(response)
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return None
        raise
    if record["name"] != PACKAGE or (version != "latest" and record["version"] != version):
        raise ValueError("unexpected registry identity")
    return record


def contents(data):
    files = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for entry in archive:
            if entry.name in files or not entry.isfile():
                raise ValueError("invalid npm archive")
            files[entry.name] = (entry.mode, archive.extractfile(entry).read())
    return files


def already_published(version, data):
    record = registry(version)
    if record is None:
        return False
    dist = record["dist"]
    url = f"{REGISTRY}/{PACKAGE}/-/jiandu-plugin-{version}.tgz"
    if dist["tarball"] != url:
        raise ValueError("unexpected tarball URL")
    with urllib.request.urlopen(url, timeout=90) as response:
        actual = response.read()
    if dist["integrity"] != integrity(actual):
        raise ValueError("npm integrity mismatch")
    if actual != data:
        if version != BOOTSTRAP:
            raise ValueError("immutable npm version has different bytes")
        # Only the first release was packed in Bamboo with its repository metadata.
        expected = contents(data)
        name = "package/package.json"
        metadata = json.loads(expected[name][1])
        metadata["repository"]["url"] = "git+https://github.com/bigduu/Bamboo-agent.git"
        expected[name] = (0o644, json_bytes(metadata))
        if contents(actual) != expected:
            raise ValueError("bootstrap npm package differs from signed release")
    print(f"Verified {PACKAGE}@{version} {integrity(actual)}")
    return True


def prepare(event, path):
    selection = select_release(event)
    if selection is None:
        print("Candidate only, skipping npm.")
        return
    version, operation = selection
    with tempfile.TemporaryDirectory() as tmp:
        download_release(Path(tmp), version, event.get("workflow_run"))
        data = package(Path(tmp), version, activate=operation == "activate")
        signed_release = (Path(tmp) / "bamboo-release.json").is_file()
    if operation == "activate":
        version = ACTIVATION
    if already_published(version, data):
        return
    if operation == "publish" and not signed_release:
        raise ValueError("New stable packages require signed release metadata")
    print(f"Prepared {PACKAGE}@{version} {integrity(data)}")
    if operation != "verify":
        path.write_bytes(data)
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print(f"version={version}\nintegrity={integrity(data)}", file=output)


def published_tags():
    url = REGISTRY + "/@bigduu%2fjiandu-plugin"
    request = urllib.request.Request(url, headers={"Cache-Control": "no-cache"})
    with urllib.request.urlopen(request, timeout=30) as response:
        record = json.load(response)
    if record["name"] != PACKAGE:
        raise ValueError("unexpected registry identity")
    return record["dist-tags"]


def wait_for_publication(version, data, tag, latest):
    # npm can accept the upload several minutes before the public registry updates.
    # Only retry reads. An integrity failure or a changed activation baseline is final.
    deadline = time.monotonic() + 9 * 60
    while time.monotonic() < deadline:
        try:
            tags = published_tags()
            if tag != "latest" and tags.get("latest") != latest:
                raise ValueError("npm latest changed unexpectedly")
            if tags.get(tag) == version and already_published(version, data):
                return
            reason = "waiting for tag, version and archive"
        except urllib.error.HTTPError as error:
            if error.code not in (404, 429) and not 500 <= error.code < 600:
                raise
            reason = f"registry HTTP {error.code}"
        except (urllib.error.URLError, TimeoutError, ConnectionError, http.client.IncompleteRead) as error:
            reason = str(error)
        remaining = max(0, deadline - time.monotonic())
        print(f"{PACKAGE}@{version} accepted, {reason} ({remaining:.0f}s remaining)", flush=True)
        time.sleep(min(15, remaining))
    raise TimeoutError(f"npm accepted {PACKAGE}@{version} but {tag} or its archive is still unavailable")


def publish(path, version, expected):
    data = path.read_bytes()
    if version != ACTIVATION:
        validate_version(version)
    if integrity(data) != expected:
        raise ValueError("prepared package changed")
    if already_published(version, data):
        return
    latest = registry("latest")["version"]
    validate_version(latest)
    tag = "latest"
    if version == ACTIVATION:
        tag = "oidc-check"
    elif tuple(map(int, version.split("."))) <= tuple(map(int, latest.split("."))):
        raise ValueError("stable version must be newer than latest")
    subprocess.run(["npm", "publish", str(path.resolve()), "--access", "public", "--provenance",
                    "--ignore-scripts", "--fetch-retries=0", "--registry", REGISTRY, "--tag", tag],
                   check=True, timeout=180)
    wait_for_publication(version, data, tag, latest)


if __name__ == "__main__":
    if sys.argv[1:] == ["prepare"]:
        prepare(json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes()), Path("jiandu-plugin.tgz"))
    elif len(sys.argv) == 3 and sys.argv[1] == "publish":
        publish(Path(sys.argv[2]), os.environ["PLUGIN_VERSION"], os.environ["PLUGIN_INTEGRITY"])
    else:
        raise SystemExit("expected prepare or publish")
