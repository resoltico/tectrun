# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Rehearse a published neutral fixture's Windows HTTPS update and offline removal."""

import argparse
import hashlib
import json
import os
import platform
import re
import sys
from datetime import UTC, datetime
from pathlib import Path
from typing import TypedDict

from tests.release_qualification import stable_version
from tests.tectrun_fixture import host_platform, require, run_argv

_COMMAND = "fixture-grid"
_DATA = b"Synthetic application data.\n"
_PLAN = "release-plan.json"
_LAUNCHER = "install.ps1"


class Engine(TypedDict, closed=True):
    """Selected engine integrity fields from the authenticated release plan."""

    arch: str
    os: str
    sha256: str
    size: int


def _plan(repository: str, tag: str, directory: Path, arch: str, *, saved: bool) -> Engine:
    directory.mkdir()
    require(run_argv(["gh", "release", "verify", tag, "--repo", repository]))
    names = (_PLAN, _LAUNCHER) if saved else (_PLAN,)
    patterns = [value for name in names for value in ("--pattern", name)]
    require(run_argv(["gh", "release", "download", tag, "--repo", repository, "--dir", directory, *patterns]))
    for name in names:
        require(run_argv(["gh", "release", "verify-asset", tag, directory / name, "--repo", repository]))
    plan = json.loads((directory / _PLAN).read_bytes())
    owner = plan["repository"]["owner"]
    name = plan["repository"]["name"]
    native = [row for row in plan["targets"] if row["os"] == "windows" and row["arch"] == arch]
    engines = [row for row in plan["engines"] if row["os"] == "windows" and row["arch"] == arch]
    if (
        f"{owner}/{name}".casefold() != repository.casefold()
        or plan["product_tag"] != tag
        or plan["product"]["id"] != _COMMAND
        or plan["product"]["command"] != _COMMAND
        or plan["product"]["environment_prefix"] != "FIXTURE_GRID"
        or len(native) != 1
        or native[0]["executable"] != f"{_COMMAND}.exe"
        or len(engines) != 1
    ):
        msg = f"{repository} {tag} is missing the neutral Windows {arch} fixture."
        raise ValueError(msg)
    engine = engines[0]
    digest, size = engine["sha256"], engine["size"]
    if (
        not isinstance(digest, str)
        or not re.fullmatch(r"[a-f0-9]{64}", digest)
        or type(size) is not int
        or size < 1
    ):
        msg = f"{repository} {tag} has invalid integrity metadata for the native engine."
        raise ValueError(msg)
    return Engine(os="windows", arch=arch, sha256=digest, size=size)


def _environment(workspace: Path) -> dict[str, str]:
    user = workspace / "user"
    user.mkdir(exist_ok=True)
    env = {
        key: value for key, value in os.environ.items() if not key.startswith(("TECTRUN_", "FIXTURE_GRID_"))
    }
    return env | {
        "HOME": str(user),
        "USERPROFILE": str(user),
        "LOCALAPPDATA": str(user / "AppData" / "Local"),
        "TECTRUN_LANG": "en",
    }


def _installed(workspace: Path) -> tuple[Path, Path, Path]:
    root = workspace / "installed"
    return root, root / f"{_COMMAND}.exe", root / f".{_COMMAND}-install" / "engine" / "tectrun-engine.exe"


def _measure(workspace: Path, tag: str, expected: Engine) -> None:
    _, product, engine = _installed(workspace)
    with engine.open("rb") as file:
        observed = hashlib.file_digest(file, "sha256").hexdigest()
    if observed != expected["sha256"] or engine.stat().st_size != expected["size"]:
        msg = f"The installed engine bytes differ from the authenticated plan for {tag}."
        raise ValueError(msg)
    probe = run_argv([product, "--version"], env=_environment(workspace), input_bytes=b"")
    require(probe)
    if probe.stdout.strip() != f"{_COMMAND} {tag[1:]}".encode("ascii"):
        msg = f"The fixture executable reported {probe.stdout!r} after installing {tag}."
        raise ValueError(msg)


def online(repository: str, prior: str, target: str, workspace: Path, arch: str) -> None:
    """Verify immutable tags, install the first saved launcher and update through its engine."""
    if not re.fullmatch(r"[A-Za-z0-9-]+/[A-Za-z0-9_.-]+", repository):
        msg = "Supply the authorized neutral GitHub repository as OWNER/REPOSITORY."
        raise ValueError(msg)
    for tag in (prior, target):
        if tag != f"v{stable_version(tag.removeprefix('v'))}":
            msg = f"Expected an exact stable v-tag, got {tag}."
            raise ValueError(msg)
    if tuple(map(int, prior[1:].split("."))) >= tuple(map(int, target[1:].split("."))):
        msg = "The target fixture release must have a newer product version."
        raise ValueError(msg)
    workspace.mkdir()
    prior_plan = _plan(repository, prior, workspace / "prior", arch, saved=True)
    target_plan = _plan(repository, target, workspace / "target", arch, saved=False)
    env = _environment(workspace)
    install_dir, _, installed_engine = _installed(workspace)
    powershell = Path(os.environ["SYSTEMROOT"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    shell = [powershell, "-NoProfile", "-NonInteractive"]
    edition = run_argv([*shell, "-Command", "$PSVersionTable.PSVersion.ToString()"], env=env)
    require(edition)
    common = ["--install-dir", install_dir, "--no-modify-path"]
    require(run_argv([*shell, "-File", workspace / "prior" / _LAUNCHER, *common], env=env))
    _measure(workspace, prior, prior_plan)
    (workspace / "user" / "application data.txt").write_bytes(_DATA)
    require(run_argv([installed_engine, "update", "--version", target, *common], env=env))
    _measure(workspace, target, target_plan)
    receipt = {
        "repository": repository,
        "prior": prior,
        "target": target,
        "operating_system": platform.platform(),
        "edition": platform.win32_edition(),
        "native_arch": arch,
        "windows_powershell": edition.stdout.decode("ascii").strip(),
        "online_observed_at": datetime.now(UTC).isoformat(),
        "prior_engine": prior_plan,
        "updated_engine": target_plan,
        "saved_install_and_installed_https_update": "passed",
    }
    text = json.dumps(receipt, indent=2) + "\n"
    (workspace / "result.json").write_text(text, encoding="utf-8")
    sys.stdout.write(text)


def offline(workspace: Path) -> None:
    """Use the verified installed engine after disconnecting the disposable VM."""
    receipt = json.loads((workspace / "result.json").read_bytes())
    _measure(workspace, receipt["target"], receipt["updated_engine"])
    directory, product, engine = _installed(workspace)
    require(
        run_argv(
            [engine, "--uninstall", "--install-dir", directory, "--no-modify-path"],
            env=_environment(workspace),
        )
    )
    if product.exists() or (workspace / "user" / "application data.txt").read_bytes() != _DATA:
        msg = "Removal did not remove the fixture executable and preserve its application data."
        raise ValueError(msg)
    receipt["removal_and_data_preservation"] = "passed"
    receipt["removal_observed_at"] = datetime.now(UTC).isoformat()
    text = json.dumps(receipt, indent=2) + "\n"
    (workspace / "result.json").write_text(text, encoding="utf-8")
    sys.stdout.write(text)


def main() -> None:
    """Run the online and disconnected portions separately on native Windows."""
    parser = argparse.ArgumentParser(description=__doc__)
    steps = parser.add_subparsers(dest="step", required=True)
    install = steps.add_parser("online")
    install.add_argument("repository")
    install.add_argument("prior")
    install.add_argument("target")
    install.add_argument("workspace", type=Path)
    steps.add_parser("offline").add_argument("workspace", type=Path)
    choice = parser.parse_args()
    system, arch = host_platform()
    if system != "windows":
        parser.error("Use a disposable native Windows VM.")
    if choice.step == "online":
        online(choice.repository, choice.prior, choice.target, choice.workspace.resolve(), arch)
    else:
        offline(choice.workspace.resolve(strict=True))


if __name__ == "__main__":
    main()
