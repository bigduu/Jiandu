#!/usr/bin/env python3
"""Build and exercise the ad-hoc signed macOS desktop app from the same CLI as the release."""
import argparse
import os
import plistlib
import shutil
import subprocess
import tempfile
from pathlib import Path

from package_plugin import ROOT, desktop_names, sha256, workspace_version
from smoke_plugin import smoke


def run(*args, timeout=180):
    subprocess.run(args, check=True, timeout=timeout)


def build_cli():
    targets = ["aarch64-apple-darwin", "x86_64-apple-darwin"]
    os.environ["MACOSX_DEPLOYMENT_TARGET"] = "11.0"
    directory = ROOT / "target"
    cli = directory / "universal/jiandu"
    cli.parent.mkdir(parents=True, exist_ok=True)
    run("cargo", "build", "--manifest-path", ROOT / "Cargo.toml", "--locked", "--release",
        "--target-dir", directory, "-p", "jiandu-mcp", "--bin", "jiandu", "--features", "local-semantic",
        "--target", targets[0], "--target", targets[1], timeout=1200)
    run("lipo", "-create", *(directory / target / "release/jiandu" for target in targets), "-output", cli)
    run("codesign", "--force", "--sign", "-", cli)
    return cli


def create_icon(tmp, output):
    iconset = tmp / "Jiandu.iconset"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale, suffix in [(1, ""), (2, "@2x")]:
            run("sips", "-Z", str(size * scale), ROOT / "assets/jiandu-icon.png", "--out",
                iconset / f"icon_{size}x{size}{suffix}.png")
    run("iconutil", "-c", "icns", iconset, "-o", output)


def build(tmp, cli, version):
    app = tmp / "stage/Jiandu.app"
    contents = app / "Contents"
    for directory in ["MacOS", "Helpers", "Resources"]:
        (contents / directory).mkdir(parents=True)
    info = dict(CFBundleName="Jiandu", CFBundleDisplayName="Jiandu", CFBundlePackageType="APPL",
                CFBundleIdentifier="io.github.bigduu.Jiandu", CFBundleExecutable="Jiandu",
                CFBundleIconFile="Jiandu.icns", CFBundleShortVersionString=version, CFBundleVersion=version,
                LSMinimumSystemVersion="11.0", NSHighResolutionCapable=True,
                NSAppTransportSecurity={"NSAllowsLocalNetworking": True})
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    create_icon(tmp, contents / "Resources/Jiandu.icns")
    shutil.copyfile(ROOT / "LICENSE", contents / "Resources/LICENSE")
    helper = contents / "Helpers/jiandu"
    shutil.copyfile(cli, helper)
    helper.chmod(0o755)
    for arch in ["arm64", "x86_64"]:
        run("lipo", helper, "-verify_arch", arch)
    run("codesign", "--verify", "--strict", helper)
    executable = contents / "MacOS/Jiandu"
    for arch in ["arm64", "x86_64"]:
        run("swiftc", "-parse-as-library", "-swift-version", "5", "-O", "-target", arch + "-apple-macosx11.0",
            ROOT / "packaging/macos/main.swift", "-o", tmp / arch)
    run("lipo", "-create", tmp / "arm64", tmp / "x86_64", "-output", executable)
    run("codesign", "--force", "--sign", "-", app)
    return app


def verify(app, tmp, version):
    run("codesign", "--verify", "--deep", "--strict", app)
    for arch in ["arm64", "x86_64"]:
        run("lipo", app / "Contents/MacOS/Jiandu", "-verify_arch", arch)
    smoke(app / "Contents/Helpers/jiandu", version)
    empty = tmp / "empty memory"
    result = subprocess.run([app / "Contents/MacOS/Jiandu", "--smoke-test", empty],
                            check=True, timeout=40, stdout=subprocess.PIPE, text=True)
    if "Jiandu.app loaded the selected empty store in WebKit" not in result.stdout or empty.exists():
        raise ValueError("desktop console readiness or read-only check failed")


def package(cli, output):
    version = workspace_version()
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="jiandu-desktop-") as directory:
        tmp = Path(directory).resolve()
        app = build(tmp, cli, version)
        archive, image = (tmp / name for name in desktop_names(version))
        run("ditto", "-c", "-k", "--norsrc", "--keepParent", app, archive)
        run("ditto", "-x", "-k", archive, tmp / "unpacked")
        verify(tmp / "unpacked/Jiandu.app", tmp, version)
        (app.parent / "Applications").symlink_to("/Applications")
        run("hdiutil", "create", "-volname", "Jiandu", "-fs", "HFS+", "-format", "UDZO",
            "-srcfolder", app.parent, image)
        run("hdiutil", "verify", image)
        for file in [archive, image]:
            shutil.copyfile(file, output / file.name)
            digest = sha256(file.read_bytes())
            (output / (file.name + ".sha256")).write_text(f"{digest}  {file.name}\n", encoding="ascii")
            print(file.name, digest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    package(build_cli(), args.output.resolve())
