# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Rehearse both local paths across the release-plan 1 to 2 cutover."""

import argparse
import hashlib
import os
import platform
import shutil
import sys
from pathlib import Path

from tests import tectrun_fixture as fixture

REPOSITORY = "resoltico/tectrun"
OLD_VERSION = "0.4.1"
OLD_TAG = f"v{OLD_VERSION}"


def _published(directory: Path) -> tuple[Path, dict[fixture.Platform, Path]]:
    """Authenticate the original publisher and its exact six engine counterparts."""
    system, architecture = fixture.host_platform()
    suffix = ".exe" if system == "windows" else ""
    publisher = directory / f"tectrun-{OLD_VERSION}-{system}-{architecture}{suffix}"
    engines = {
        (os_key, arch): directory
        / f"tectrun-engine-{OLD_VERSION}-{os_key}-{arch}{'.exe' if os_key == 'windows' else ''}"
        for os_key in ("linux", "macos", "windows")
        for arch in ("aarch64", "x86_64")
    }
    fixture.require(fixture.run_argv(["gh", "release", "verify", OLD_TAG, "--repo", REPOSITORY]))
    for asset in (publisher, *engines.values()):
        fixture.require(
            fixture.run_argv(["gh", "release", "verify-asset", OLD_TAG, asset, "--repo", REPOSITORY])
        )
        with asset.open("rb") as source:
            digest = hashlib.file_digest(source, "sha256").hexdigest()
        sys.stdout.write(f"{OLD_TAG} {asset.name} {asset.stat().st_size} {digest}\n")
    return publisher, engines


def _environment(release: fixture.Release, home: Path) -> dict[str, str]:
    """Use a local mirror and deny off-host HTTP transfers for local rehearsals."""
    env = release.environment(home)
    blocked = {"http_proxy", "https_proxy", "all_proxy", "no_proxy"}
    env = {key: value for key, value in env.items() if key.lower() not in blocked}
    env.update(HTTPS_PROXY="http://127.0.0.1:1", ALL_PROXY="http://127.0.0.1:1")
    return env


def _saved(release: fixture.Release, home: Path, destination: Path) -> None:
    env = _environment(release, home)
    mirror = release.archives.parent / "saved-mirror"
    mirror.mkdir(exist_ok=True)
    shutil.copyfile(release.archive, mirror / release.asset)
    shutil.copyfile(release.engine, mirror / release.engine.name)
    env[f"{release.prefix}_DOWNLOAD_BASE"] = str(mirror)
    if sys.platform == "win32":
        (Path(env["LOCALAPPDATA"]) / "Temp").mkdir(parents=True, exist_ok=True)
        command = ["powershell.exe", "-NoProfile", "-File", str(release.bundle / "install.ps1")]
    else:
        command = ["/bin/sh", str(release.bundle / "install.sh")]
    fixture.require(fixture.run_argv([*command, "--install-dir", destination, "--no-modify-path"], env=env))
    if (destination / release.exe).read_bytes() != release.payload:
        message = f"The saved launcher did not install product {release.version}."
        raise AssertionError(message)


def _offline_remove(release: fixture.Release, home: Path, destination: Path) -> None:
    env = _environment(release, home)
    del env[f"{release.prefix}_DOWNLOAD_BASE"]
    fixture.require(release.run(destination, home, "uninstall", installed=True, env=env))
    if (destination / release.exe).exists():
        message = "Offline removal did not remove the executable."
        raise AssertionError(message)


def _refuse_plan(source: fixture.Release, incompatible: fixture.Release, root: Path) -> None:
    destination = root / "forbidden"
    env = _environment(source, root / "home")
    result = fixture.run_argv(
        [
            source.engine,
            "--plan-file",
            incompatible.plan_file,
            "--install-dir",
            destination,
            "--no-modify-path",
        ],
        env=env,
    )
    if result.returncode != 1 or b"UnsupportedFormat" not in result.stderr or destination.exists():
        message = f"An incompatible plan did not fail before admission: {result!r}."
        raise AssertionError(message)


def _refuse_online(
    source: fixture.Release, incompatible: fixture.Release, root: Path, plan_asset: str
) -> None:
    home = root / "home"
    target = home / "bin"
    _saved(source, home, target)
    tools = root / "tools"
    tools.mkdir()
    curl = tools / "curl"
    curl.write_text(
        """#!/bin/sh
set -eu
url=''
for arg do url=$arg; done
printf '%s\\n' "$url" >>"$TECTRUN_CUTOVER_REQUEST_LOG"
[ "$url" = "$TECTRUN_CUTOVER_URL" ] || exit 22
exec /bin/cat -- "$TECTRUN_CUTOVER_ASSET"
""",
        encoding="ascii",
    )
    curl.chmod(0o700)
    env = _environment(source, home)
    url = (
        f"https://github.com/example/{source.command}/releases/download/v{incompatible.version}/{plan_asset}"
    )
    log = root / "requests"
    env.update(
        PATH=str(tools) + os.pathsep + os.defpath,
        TECTRUN_TEST_CURL=str(curl),
        TECTRUN_CUTOVER_REQUEST_LOG=str(log),
        TECTRUN_CUTOVER_URL=url,
        TECTRUN_CUTOVER_ASSET=str(incompatible.bundle / plan_asset),
    )
    result = source.run(
        target, home, "update", "--version", f"v{incompatible.version}", installed=True, env=env
    )
    if result.returncode != 1 or b"UnsupportedFormat" not in result.stderr:
        message = f"The installed engine did not refuse the incompatible plan: {result!r}."
        raise AssertionError(message)
    if (
        log.read_text(encoding="ascii").splitlines() != [url]
        or (target / source.exe).read_bytes() != source.payload
    ):
        message = "Online plan refusal did not stop at the metadata transfer."
        raise AssertionError(message)
    _offline_remove(source, home, target)
    sys.stdout.write(f"Controlled installed update refused {plan_asset} before acquiring an engine.\n")


def main() -> None:
    """Check original install, saved cutover, both wire refusals and offline removal."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old_assets", type=Path, help=f"Directory holding the published {OLD_TAG} assets")
    options = parser.parse_args()
    publisher, engines = _published(options.old_assets.resolve(strict=True))
    sys.stdout.write(f"{platform.platform()} {platform.machine()} {sys.version.split()[0]}\n")
    with fixture.workspace() as root:
        old = fixture.prepare(root / "original", "1.2.3", publisher=publisher, standins=engines)
        new = fixture.prepare(root / "candidate", "1.2.4")
        for label, release in (("original", old), ("candidate", new)):
            plan = release.bundle / "release-plan.json"
            with plan.open("rb") as source:
                digest = hashlib.file_digest(source, "sha256").hexdigest()
            sys.stdout.write(f"{label} v{release.version} {plan.stat().st_size} {digest}\n")
        _refuse_plan(old, new, root / "old-refuses-new")
        _refuse_plan(new, old, root / "new-refuses-old")
        if sys.platform != "win32":
            controlled = fixture.prepare(
                root / "candidate-transport", "1.2.4", fault_engine=fixture.binary("tectrun-engine-fault")
            )
            _refuse_online(old, new, root / "old-online", "install.sh")
            _refuse_online(controlled, old, root / "new-online", "release-plan.json")
        for fallback in (False, True):
            mode = "offline removal before reinstall" if fallback else "verified saved installer"
            home = root / ("fallback-home" if fallback else "saved-home")
            home.mkdir()
            data = home / "application-data"
            data.write_bytes(b"publisher-owned fixture data\n")
            target = home / "bin"
            _saved(old, home, target)
            if fallback:
                _offline_remove(old, home, target)
            _saved(new, home, target)
            _offline_remove(new, home, target)
            if data.read_bytes() != b"publisher-owned fixture data\n":
                message = f"The {mode} path changed application data."
                raise AssertionError(message)
            sys.stdout.write(f"Passed {mode} cutover and candidate offline removal.\n")
        sys.stdout.write("Both versions refused the other plan generation before creating the destination.\n")


if __name__ == "__main__":
    main()
