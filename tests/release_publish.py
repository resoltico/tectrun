# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Publish verified release assets and gate Latest on the exact-tag smoke."""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import TypedDict, cast
from urllib.parse import quote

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
    name: str
    body: str


class RemoteAsset(TypedDict):
    """Byte identity of an uploaded GitHub asset."""

    id: int
    name: str
    state: str
    size: int
    digest: str


def _run(*arguments: str) -> subprocess.CompletedProcess[bytes]:
    gh = shutil.which("gh")
    if gh is None:
        msg = "GitHub CLI is required to publish a release."
        raise FileNotFoundError(msg)
    return run_argv([gh, *arguments], seconds=180)


def _checked(result: subprocess.CompletedProcess[bytes]) -> bytes:
    if result.returncode:
        sys.stderr.write(result.stderr.decode("utf-8", errors="replace"))
        result.check_returncode()
    return result.stdout


def _gh(*arguments: str) -> bytes:
    return _checked(_run(*arguments))


def _pages[T](path: str) -> list[T]:
    pages = cast("list[list[T]]", json.loads(_gh("api", "--paginate", "--slurp", path + "?per_page=100")))
    return [entry for page in pages for entry in page]


def _release(value: Release) -> Release:
    # Provider metadata such as download counts and the inline asset page
    # changes independently from the release identity and its notes.
    return Release(
        id=value["id"],
        tag_name=value["tag_name"],
        draft=value["draft"],
        immutable=value["immutable"],
        prerelease=value["prerelease"],
        name=value["name"],
        body=value["body"],
    )


def _by_tag(page: list[Release], tag: str) -> Release | None:
    matches = [release for release in page if release["tag_name"] == tag]
    if len(matches) > 1:
        msg = f"Found multiple releases for {tag}."
        raise ValueError(msg)
    return _release(matches[0]) if matches else None


def _latest(releases: str, candidate_tag: str, page: list[Release]) -> str | None:
    # First publication requires a successful authenticated listing. Only an
    # actual HTTP 404 is absence, including after publishing the sole stable
    # candidate with make_latest=false.
    result = _run("api", "--include", releases + "/latest")
    headers, _, content = result.stdout.replace(b"\r\n", b"\n").partition(b"\n\n")
    status = headers.split(b"\n", 1)[0].split()
    existing = {release["tag_name"] for release in page if not release["draft"] and not release["prerelease"]}
    if (
        result.returncode
        and status[:1]
        and status[0].startswith(b"HTTP/")
        and status[1:2] == [b"404"]
        and not existing - {candidate_tag}
    ):
        return None
    _checked(result)
    tag = cast("Release", json.loads(content))["tag_name"]
    if tag not in existing:
        msg = f"Latest {tag} differs from the authenticated release listing."
        raise ValueError(msg)
    return tag


@dataclass(frozen=True, slots=True)
class Publication:
    """Identity and Latest observation anchoring each release write."""

    repository: str
    tag: str
    revision: str
    previous: str | None

    @property
    def releases(self) -> str:
        """GitHub releases endpoint."""
        return f"repos/{self.repository}/releases"

    def confirm(self, release: Release | None) -> None:
        """Recheck the tag, release and Latest before taking action."""
        actual = _gh("api", f"repos/{self.repository}/commits/refs/tags/{self.tag}", "--jq", ".sha").strip()
        if actual != self.revision.encode("ascii"):
            msg = f"Tag {self.tag} no longer points at {self.revision}."
            raise ValueError(msg)
        page: list[Release] = _pages(self.releases)
        if _by_tag(page, self.tag) != release:
            msg = f"The release for {self.tag} changed during qualification."
            raise ValueError(msg)
        self.require_latest(page, self.previous)

    def require_latest(self, page: list[Release], expected: str | None) -> None:
        """Reject a changed promotion observation."""
        actual = _latest(self.releases, self.tag, page)
        if actual != expected:
            msg = f"Expected Latest {expected}, found {actual}."
            raise ValueError(msg)


def _local_assets(directory: Path) -> dict[str, tuple[Path, int, str]]:
    assets = {}
    for path in sorted(directory.iterdir()):
        with path.open("rb") as file:
            assets[path.name] = (
                path,
                path.stat().st_size,
                "sha256:" + hashlib.file_digest(file, "sha256").hexdigest(),
            )
    return assets


type CandidateAssets = dict[str, tuple[Path, int, str]]


def _remote_assets(endpoint: str, assets: CandidateAssets) -> dict[str, RemoteAsset]:
    rows: list[RemoteAsset] = _pages(endpoint + "/assets")
    remote = {
        row["name"]: RemoteAsset(
            id=row["id"], name=row["name"], state=row["state"], size=row["size"], digest=row.get("digest", "")
        )
        for row in rows
    }
    if len(rows) != len(remote) or remote.keys() - assets.keys():
        msg = f"Unexpected release asset inventory at {endpoint}."
        raise ValueError(msg)
    for name, metadata in remote.items():
        _, size, digest = assets[name]
        if metadata["state"] != "uploaded" or metadata["size"] != size or metadata.get("digest") != digest:
            msg = f"The remote asset metadata differs for {name}."
            raise ValueError(msg)
    return remote


def _verify_bytes(releases: str, remote: dict[str, RemoteAsset]) -> None:
    for name, metadata in remote.items():
        content = _gh("api", "-H", "Accept: application/octet-stream", f"{releases}/assets/{metadata['id']}")
        if (
            len(content) != metadata["size"]
            or f"sha256:{hashlib.sha256(content).hexdigest()}" != metadata["digest"]
        ):
            msg = f"The downloaded asset bytes differ for {name}."
            raise ValueError(msg)


def _read_release(endpoint: str, tag: str) -> Release:
    release = cast("Release", json.loads(_gh("api", endpoint)))
    if release["tag_name"] != tag or release["prerelease"]:
        msg = f"Expected a stable release for {tag}."
        raise ValueError(msg)
    return _release(release)


def _complete_draft(publication: Publication, release: Release, assets: CandidateAssets, notes: str) -> None:
    tag = publication.tag
    endpoint = f"{publication.releases}/{release['id']}"
    if release["name"] != f"Tectrun {tag}" or release["body"] != notes or release["immutable"]:
        msg = f"Draft {tag} differs from the qualified release."
        raise ValueError(msg)
    remote = _remote_assets(endpoint, assets)
    _verify_bytes(publication.releases, remote)
    for name in sorted(assets.keys() - remote.keys()):
        publication.confirm(release)
        if _remote_assets(endpoint, assets) != remote:
            msg = f"The draft asset inventory changed before uploading {name}."
            raise ValueError(msg)
        # Bind the upload to the observed release ID. POST cannot replace
        # an asset and fails if another writer has taken this name.
        upload = f"https://uploads.github.com/{endpoint}/assets?name={quote(name, safe='')}"
        path = assets[name][0]
        _gh(
            "api",
            upload,
            "--method",
            "POST",
            "-H",
            "Content-Type: application/octet-stream",
            "--input",
            str(path),
        )
        current = _remote_assets(endpoint, assets)
        if current.keys() - remote.keys() != {name} or any(
            current.get(key) != row for key, row in remote.items()
        ):
            msg = f"The draft asset inventory changed while uploading {name}."
            raise ValueError(msg)
        _verify_bytes(publication.releases, {name: current[name]})
        remote = current
    publication.confirm(release)
    if _remote_assets(endpoint, assets) != remote or remote.keys() != assets.keys():
        msg = f"The complete draft inventory changed before publishing {tag}."
        raise ValueError(msg)
    _gh("api", endpoint, "--method", "PATCH", "-F", "draft=false", "-f", "make_latest=false")


def _verify_public(publication: Publication, release: Release, assets: CandidateAssets) -> None:
    tag = publication.tag
    endpoint = f"{publication.releases}/{release['id']}"
    if release["draft"] or release.get("immutable") is not True:
        msg = f"Release {tag} is not public, stable, and immutable. Latest remains gated."
        raise ValueError(msg)
    publication.confirm(release)
    _gh("release", "verify", tag, "--repo", publication.repository)
    remote = _remote_assets(endpoint, assets)
    if remote.keys() != assets.keys():
        msg = f"The public inventory is incomplete for {tag}."
        raise ValueError(msg)
    _verify_bytes(publication.releases, remote)
    for asset, _, _ in assets.values():
        _gh("release", "verify-asset", tag, str(asset), "--repo", publication.repository)


def publish(repository: str, version: str, revision: str, candidate: Path, notes: Path) -> None:
    """Verify candidate and provider state before publication, smoke and promotion."""
    tag = f"v{stable_version(version)}"
    verify_stage(candidate, version, revision)
    releases = f"repos/{repository}/releases"
    page: list[Release] = _pages(releases)
    previous = _latest(releases, tag, page)
    if previous is not None and (
        not previous.startswith("v")
        or tuple(map(int, version.split("."))) < tuple(map(int, stable_version(previous[1:]).split(".")))
    ):
        msg = f"Refusing to publish {tag} while Latest is {previous}."
        raise ValueError(msg)
    publication = Publication(repository, tag, revision, previous)
    release = _by_tag(page, tag)
    publication.confirm(release)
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
        )
        page = _pages(releases)
        release = _by_tag(page, tag)
        if release is None or not release["draft"]:
            msg = f"Could not resolve the new draft for {tag}."
            raise ValueError(msg)
    endpoint = f"{releases}/{release['id']}"
    if _read_release(endpoint, tag) != release:
        msg = f"The release for {tag} changed while resolving its ID."
        raise ValueError(msg)
    assets = _local_assets(candidate / "assets")
    if release["draft"]:
        _complete_draft(publication, release, assets, notes.read_text(encoding="utf-8"))
        release = _read_release(endpoint, tag)
    _verify_public(publication, release, assets)
    smoke(version, candidate / "assets")
    publication.confirm(release)
    if tag != previous:
        _gh("api", endpoint, "--method", "PATCH", "-f", "make_latest=true")
    page = _pages(releases)
    publication.require_latest(page, tag)
    sys.stdout.write(f"Verified and smoke-tested {tag}. GitHub Latest reports {tag}.\n")
    if (summary := os.environ.get("GITHUB_STEP_SUMMARY")) is not None:
        run = os.environ["GITHUB_RUN_ID"]
        attempt = os.environ["GITHUB_RUN_ATTEMPT"]
        with Path(summary).open("a", encoding="utf-8") as file:
            file.write(
                f"Exact-tag Ubuntu smoke and GitHub Latest verified for `{tag}` at `{revision}`. "
                f"[Run attempt {attempt}](https://github.com/{repository}/actions/runs/{run}/attempts/{attempt}).\n"
            )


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
