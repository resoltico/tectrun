# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Publish verified release assets and gate Latest on the exact-tag smoke."""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import TypedDict, cast

from tests.release_build import verify_stage
from tests.release_qualification import stable_version
from tests.release_smoke import smoke
from tests.tectrun_fixture import run_argv


class Release(TypedDict):
    """Fields required from GitHub release metadata."""

    id: int
    tag_name: str
    draft: bool
    immutable: bool
    prerelease: bool


def _gh(*arguments: str) -> str:
    gh = shutil.which("gh")
    if gh is None:
        msg = "GitHub CLI is required to publish a release."
        raise FileNotFoundError(msg)
    result = run_argv([gh, *arguments], seconds=180)
    if result.returncode:
        sys.stderr.write(result.stderr.decode("utf-8", errors="replace"))
        result.check_returncode()
    return result.stdout.decode("utf-8")


def _api(path: str) -> Release:
    return cast("Release", json.loads(_gh("api", path)))


def _by_tag(releases: str, tag: str) -> Release | None:
    # An authenticated list includes drafts. A failed request must not be
    # interpreted as permission to create a new draft.
    pages = cast(
        "list[list[Release]]", json.loads(_gh("api", "--paginate", "--slurp", releases + "?per_page=100"))
    )
    matches = [release for page in pages for release in page if release["tag_name"] == tag]
    if len(matches) > 1:
        msg = f"Found multiple releases for {tag}."
        raise ValueError(msg)
    return matches[0] if matches else None


def _check_tag(repository: str, tag: str, revision: str) -> None:
    actual = _gh("api", f"repos/{repository}/commits/refs/tags/{tag}", "--jq", ".sha").strip()
    if actual != revision:
        msg = f"Tag {tag} no longer points at {revision}."
        raise ValueError(msg)


def _require_latest(releases: str, expected: str) -> None:
    actual = _api(releases + "/latest")["tag_name"]
    if actual != expected:
        msg = f"Expected Latest {expected}, found {actual}."
        raise ValueError(msg)


def _verify_assets(repository: str, tag: str, version: str, revision: str, candidate: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="tectrun-release-") as directory:
        staged = Path(directory)
        for name in ("engines.json", "hashes.json"):
            shutil.copyfile(candidate / name, staged / name)
        _gh(
            "release",
            "download",
            tag,
            "--repo",
            repository,
            "--pattern",
            "*",
            "--dir",
            str(staged / "assets"),
        )
        verify_stage(staged, version, revision)


def _require_inventory(endpoint: str, tag: str, assets: list[Path]) -> None:
    uploaded = cast(
        "list[list[dict[str, str]]]",
        json.loads(_gh("api", "--paginate", "--slurp", endpoint + "/assets?per_page=100")),
    )
    remote = [asset for page in uploaded for asset in page]
    if any(asset["state"] != "uploaded" for asset in remote) or sorted(asset["name"] for asset in remote) != [
        asset.name for asset in assets
    ]:
        msg = f"The release asset inventory differs for {tag}."
        raise ValueError(msg)


def _require_immutable(endpoint: str, tag: str) -> None:
    published = _api(endpoint)
    if (
        published["tag_name"] != tag
        or published["draft"]
        or published["prerelease"]
        or published.get("immutable") is not True
    ):
        msg = f"Release {tag} is not public, stable, and immutable. Latest remains gated."
        raise ValueError(msg)


def publish(repository: str, version: str, revision: str, candidate: Path, notes: Path) -> None:
    """Resume a matching tag, verify its published bytes, then smoke-test and promote."""
    tag = f"v{stable_version(version)}"
    verify_stage(candidate, version, revision)
    releases = f"repos/{repository}/releases"
    previous = _api(releases + "/latest")["tag_name"]
    if not previous.startswith("v"):
        msg = f"Latest is not a version tag: {previous}."
        raise ValueError(msg)
    if tuple(map(int, version.split("."))) < tuple(map(int, stable_version(previous[1:]).split("."))):
        msg = f"Refusing to publish older {tag} while Latest is {previous}."
        raise ValueError(msg)
    _check_tag(repository, tag, revision)
    assets = sorted((candidate / "assets").iterdir())
    release = _by_tag(releases, tag)
    if release is None:
        _gh(
            "release",
            "create",
            tag,
            "--repo",
            repository,
            "--verify-tag",
            "--draft",
            "--latest=false",
            "--title",
            f"Tectrun {tag}",
            "--notes-file",
            str(notes),
            *(str(asset) for asset in assets),
        )
        release = _by_tag(releases, tag)
        if release is None or not release["draft"]:
            msg = f"Could not resolve the draft for {tag} after upload."
            raise ValueError(msg)
    if release["prerelease"]:
        msg = f"Expected a stable release for {tag}."
        raise ValueError(msg)
    endpoint = f"{releases}/{release['id']}"
    if release["draft"]:
        _require_inventory(endpoint, tag, assets)
        _verify_assets(repository, tag, version, revision, candidate)
        _check_tag(repository, tag, revision)
        _require_latest(releases, previous)
        _gh("api", endpoint, "--method", "PATCH", "-F", "draft=false", "-f", "make_latest=false")
    _require_latest(releases, previous)
    _require_immutable(endpoint, tag)
    _check_tag(repository, tag, revision)
    _gh("release", "verify", tag, "--repo", repository)
    _require_inventory(endpoint, tag, assets)
    _verify_assets(repository, tag, version, revision, candidate)
    for asset in assets:
        _gh("release", "verify-asset", tag, str(asset), "--repo", repository)
    smoke(version, candidate / "assets")
    _check_tag(repository, tag, revision)
    _require_latest(releases, previous)
    if tag != previous:
        _gh("api", endpoint, "--method", "PATCH", "-f", "make_latest=true")
    _require_latest(releases, tag)
    sys.stdout.write(f"Verified and smoke-tested {tag}. GitHub Latest reports {tag}.\n")


def main() -> None:
    """Run publication with the token scoped to the release job."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("candidate", type=Path)
    parser.add_argument("notes", type=Path)
    args = parser.parse_args()
    publish(
        os.environ["GITHUB_REPOSITORY"], args.version, os.environ["GITHUB_SHA"], args.candidate, args.notes
    )


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from error
