#!/usr/bin/env python3
"""Build deterministic Jiandu archives and Bamboo's checksum-pinned plugin bundle.

Python standard library only. Packaging never runs Jiandu or accesses its store.
"""

import argparse
import gzip
import hashlib
import io
import json
import plistlib
import re
import tarfile
import zipfile
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent
TARGETS = {
    "macos": ("universal-apple-darwin", "tar.gz", "jiandu"),
    "windows": ("x86_64-pc-windows-msvc", "zip", "jiandu.exe"),
    "linux": ("x86_64-unknown-linux-gnu", "tar.gz", "jiandu"),
}
RELEASE_BASE = "https://github.com/bigduu/Jiandu/releases/download"
DESKTOP_RECEIPT = "bamboo-desktop.json"


def workspace_version():
    source = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    section = source.split("[workspace.package]\n", 1)[1].split("\n[", 1)[0]
    return re.search(r'^version = "([^"]+)"$', section, re.MULTILINE).group(1)


def validate_version(version):
    if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", version):
        raise ValueError("version must be stable X.Y.Z, without prerelease or build suffixes")


def artifact_name(version, platform):
    validate_version(version)
    target, extension, _ = TARGETS[platform]
    return "jiandu-v{}-{}.{}".format(version, target, extension)


def bundle_name(version):
    validate_version(version)
    return "jiandu-plugin-v{}.tar.gz".format(version)


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def tar_bytes(entries):
    """Entries are (relative name, bytes, mode); no timestamps/owners leak in."""
    output = io.BytesIO()
    with gzip.GzipFile(fileobj=output, mode="wb", filename="", mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w", format=tarfile.USTAR_FORMAT) as archive:
            for name, data, mode in entries:
                info = tarfile.TarInfo(name)
                info.size = len(data)
                info.mode = mode
                archive.addfile(info, io.BytesIO(data))
    return output.getvalue()


def pack_artifact(binary, platform, version, output):
    if binary.is_symlink() or not binary.is_file():
        raise ValueError("binary must be a non-empty regular file, not a symlink")
    data = binary.read_bytes()
    if not data:
        raise ValueError("binary must be a non-empty regular file, not a symlink")
    _, extension, filename = TARGETS[platform]
    if extension == "zip":
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, mode="w", compression=zipfile.ZIP_DEFLATED) as archive:
            info = zipfile.ZipInfo(filename, date_time=(1980, 1, 1, 0, 0, 0))
            info.create_system = 3
            info.external_attr = 0o100755 << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(info, data)
        packed = buffer.getvalue()
    else:
        packed = tar_bytes([(filename, data, 0o755)])
    output.mkdir(parents=True, exist_ok=True)
    path = output / artifact_name(version, platform)
    path.write_bytes(packed)
    return path


def verify_artifact(path, platform, expected_sha256):
    data = path.read_bytes()
    if not re.fullmatch(r"[0-9a-f]{64}", expected_sha256) or sha256(data) != expected_sha256:
        raise ValueError("artifact sha256 mismatch: {}".format(path.name))
    _, extension, filename = TARGETS[platform]
    if extension == "zip":
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            entries = archive.infolist()
            if len(entries) != 1 or entries[0].filename != filename:
                raise ValueError("archive must contain only the root executable " + filename)
            entry = entries[0]
            binary = archive.read(entry)
            if (entry.external_attr >> 16) & 0o170000 != 0o100000 or not binary:
                raise ValueError("archive executable must be a non-empty regular file")
    else:
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
            entries = archive.getmembers()
            if len(entries) != 1 or entries[0].name != filename:
                raise ValueError("archive must contain only the root executable " + filename)
            entry = entries[0]
            if not entry.isfile() or not entry.mode & 0o111 or entry.size == 0:
                raise ValueError("archive executable must be a non-empty executable regular file")
            binary = archive.extractfile(entry).read()
            if len(binary) != entry.size:
                raise ValueError("archive executable is truncated")
    return binary


def json_bytes(value):
    return (json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode("utf-8")


def desktop_names(version):
    validate_version(version)
    base = f"jiandu-v{version}-universal-apple-darwin-development-app"
    return [base + ".zip", base + ".dmg"]


def desktop_assets(version):
    return [file for name in desktop_names(version) for file in (name, name + ".sha256")]


def verify_desktop(directory, version, binary):
    for name in desktop_names(version):
        digest = sha256((directory / name).read_bytes())
        if (directory / (name + ".sha256")).read_bytes() != f"{digest}  {name}\n".encode():
            raise ValueError("desktop checksum mismatch: " + name)
    with zipfile.ZipFile(directory / desktop_names(version)[0]) as archive:
        base = "Jiandu.app/Contents/"
        metadata = plistlib.loads(archive.read(base + "Info.plist"))
        if (metadata.get("CFBundleShortVersionString") != version
                or metadata.get("CFBundleIdentifier") != "io.github.bigduu.Jiandu"
                or metadata.get("CFBundleExecutable") != "Jiandu"
                or not archive.getinfo(base + "MacOS/Jiandu").file_size
                or archive.read(base + "Helpers/jiandu") != binary):
            raise ValueError("desktop identity differs from macOS release")


def assemble(artifacts, output, version, desktop=False):
    validate_version(version)
    base = RELEASE_BASE + "/v" + version + "/"
    manifest = {
        "id": "jiandu",
        "name": "Jiandu shared memory connector",
        "version": version,
        "description": "Jiandu memory plugin for trusted hosts and stdio MCP clients.",
        "platforms": list(TARGETS),
        "provides": {},
        "artifacts": {},
    }
    for platform in TARGETS:
        path = artifacts / artifact_name(version, platform)
        digest = sha256(path.read_bytes())
        verify_artifact(path, platform, digest)
        manifest["artifacts"][platform] = {"url": base + path.name, "sha256": digest}
    output.mkdir(parents=True, exist_ok=True)
    for platform in TARGETS:
        path = artifacts / artifact_name(version, platform)
        destination = output / path.name
        if path.resolve() != destination.resolve():
            destination.write_bytes(path.read_bytes())
    manifest_data = json_bytes(manifest)
    (output / "plugin.json").write_bytes(manifest_data)
    bundle = output / bundle_name(version)
    guide = (ROOT / "docs/optional-plugin.md").read_text(encoding="utf-8").replace(
        "](../crates/jiandu-mcp/src/context.rs)",
        "](https://github.com/bigduu/Jiandu/blob/v{}/crates/jiandu-mcp/src/context.rs)".format(version),
    ).replace(
        "](../skills/jiandu-memory/SKILL.md)",
        "](https://github.com/bigduu/Jiandu/blob/v{}/skills/jiandu-memory/SKILL.md)".format(version),
    ).replace(
        "](../plugin/signing-key.pub)",
        "](https://github.com/bigduu/Jiandu/blob/v{}/plugin/signing-key.pub)".format(version),
    ).encode("utf-8")
    bundle.write_bytes(tar_bytes([
        ("plugin.json", manifest_data, 0o644),
        ("README.md", guide, 0o644),
        ("LICENSE", (ROOT / "LICENSE").read_bytes(), 0o644),
    ]))
    (output / "catalog-entry.json").write_bytes(json_bytes({
        "id": "jiandu", "version": version,
        "url": base + bundle.name, "sha256": sha256(bundle.read_bytes()),
    }))
    names = [artifact_name(version, platform) for platform in TARGETS]
    names += ["plugin.json", bundle.name, "catalog-entry.json"]
    if desktop:
        for name in desktop_assets(version):
            path = artifacts / name
            if path.is_symlink() or not path.is_file():
                raise ValueError("missing desktop release asset: " + name)
            (output / name).write_bytes(path.read_bytes())
            names.append(name)
    write_checksums(output, names)
    return manifest


def write_checksums(directory, names):
    sums = "".join("{}  {}\n".format(sha256((directory / name).read_bytes()), name) for name in sorted(names))
    (directory / "SHA256SUMS").write_text(sums, encoding="utf-8")


def verify_release(directory, version, desktop=False):
    """Verify the inventory and return the exact desktop payload, if applicable."""
    validate_version(version)
    required = {artifact_name(version, platform) for platform in TARGETS}
    required.update(["plugin.json", bundle_name(version), "catalog-entry.json"])
    # Published CLI-only releases remain valid. Current release jobs require both formats.
    desktop = desktop or any((directory / name).exists() for name in desktop_assets(version))
    if desktop:
        required.update(desktop_assets(version))
    signed_names = {"plugin.json.sig", bundle_name(version) + ".sig", "publisher-key.json"}
    if (directory / DESKTOP_RECEIPT).exists():
        if not desktop:
            raise ValueError("desktop receipt requires the desktop archives")
        signed_names.update({DESKTOP_RECEIPT, "bamboo-release.json", "bamboo-release.json.sig"})
    if (directory / "bamboo-release.json").exists() or (directory / "bamboo-release.json.sig").exists():
        signed_names.update({"bamboo-release.json", "bamboo-release.json.sig"})
    if any((directory / name).exists() for name in signed_names):
        if not all((directory / name).is_file() for name in signed_names):
            raise ValueError("signed release requires both sidecars and publisher key")
        required.update(signed_names)
    if {path.name for path in directory.iterdir()} != required | {"SHA256SUMS"}:
        raise ValueError("release directory must contain only the verified asset inventory")
    checksums = {}
    for line in (directory / "SHA256SUMS").read_text(encoding="utf-8").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9._-]+)", line)
        if not match or match[2] in checksums:
            raise ValueError("invalid or duplicate checksum entry")
        checksums[match[2]] = match[1]
    if set(checksums) != required:
        raise ValueError("checksum inventory must match this exact release")
    for name, digest in checksums.items():
        path = directory / name
        if path.is_symlink() or sha256(path.read_bytes()) != digest:
            raise ValueError("release sha256 mismatch: " + name)
    manifest = json.loads((directory / "plugin.json").read_text(encoding="utf-8"))
    if manifest["id"] != "jiandu" or manifest["version"] != version or manifest["provides"] != {}:
        raise ValueError("Jiandu must not auto-register tools, services or Skills")
    if manifest["platforms"] != list(TARGETS) or set(manifest["artifacts"]) != set(TARGETS):
        raise ValueError("platform inventory differs from the producer contract")
    base = RELEASE_BASE + "/v" + version + "/"
    for platform in TARGETS:
        path = directory / artifact_name(version, platform)
        artifact = manifest["artifacts"][platform]
        if artifact != {"url": base + path.name, "sha256": checksums[path.name]}:
            raise ValueError("artifact identity differs from checksums: " + platform)
        binary = verify_artifact(path, platform, artifact["sha256"])
        if desktop and platform == "macos":
            verify_desktop(directory, version, binary)
    bundle = directory / bundle_name(version)
    with tarfile.open(bundle, "r:gz") as archive:
        entries = archive.getmembers()
        if [entry.name for entry in entries] != ["plugin.json", "README.md", "LICENSE"] or not all(entry.isfile() for entry in entries):
            raise ValueError("invalid plugin bundle layout")
        if archive.extractfile(entries[0]).read() != (directory / "plugin.json").read_bytes():
            raise ValueError("plugin bundle manifest differs from release manifest")
    catalog = json.loads((directory / "catalog-entry.json").read_text(encoding="utf-8"))
    if catalog != {"id": "jiandu", "version": version, "url": base + bundle.name, "sha256": checksums[bundle.name]}:
        raise ValueError("catalog bundle identity differs from checksums")
    if desktop:
        return json_bytes({
            "schema": "bamboo-desktop-release/v1", "id": "jiandu", "version": version,
            "app_sha256": checksums[desktop_names(version)[0]],
        })


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", default=workspace_version())
    commands = parser.add_subparsers(dest="command", required=True)
    pack = commands.add_parser("pack")
    pack.add_argument("--binary", type=Path, required=True)
    pack.add_argument("--platform", choices=TARGETS, required=True)
    pack.add_argument("--output", type=Path, required=True)
    combine = commands.add_parser("assemble")
    combine.add_argument("--artifacts", type=Path, required=True)
    combine.add_argument("--output", type=Path, required=True)
    verify = commands.add_parser("verify")
    verify.add_argument("--directory", type=Path, required=True)
    combine.add_argument("--desktop", action="store_true")
    verify.add_argument("--desktop", action="store_true")
    args = parser.parse_args()
    validate_version(args.version)
    if args.command == "pack":
        print(pack_artifact(args.binary, args.platform, args.version, args.output))
    elif args.command == "assemble":
        assemble(args.artifacts, args.output, args.version, args.desktop)
        verify_release(args.output, args.version, args.desktop)
        print(args.output / "catalog-entry.json")
    else:
        verify_release(args.directory, args.version, args.desktop)
        print("verified Jiandu v" + args.version)


if __name__ == "__main__":
    main()
