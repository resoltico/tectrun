# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Exercise real candidate bytes against independent, stateful GitHub responses."""

import hashlib
import json
import subprocess
import tempfile
import unittest
from http import HTTPStatus
from pathlib import Path
from unittest.mock import patch
from urllib.parse import unquote

from tests.release_publish import Release, RemoteAsset, publish

_REPO = "example/disposable"
_RELEASES = f"repos/{_REPO}/releases"
_VERSION = "0.4.0"
_TAG = f"v{_VERSION}"
_REVISION = "a" * 40
_OLDER = "v0.3.0"
_NOTES = "Test release.\n"
_ASSETS = {"qualified": b"first", "another": b"second"}


def _release(tag: str, identifier: int, *, draft: bool = False) -> Release:
    return Release(
        id=identifier,
        tag_name=tag,
        draft=draft,
        immutable=not draft,
        prerelease=False,
        name=f"Tectrun {tag}",
        body=_NOTES,
    )


def _json_response(args: tuple[str, ...], value: object) -> subprocess.CompletedProcess[bytes]:
    return subprocess.CompletedProcess(args, 0, json.dumps(value).encode(), b"")


class GitHub:
    """Track draft, immutable assets, writes and the smoke's public observation."""

    def __init__(self) -> None:
        """Start with the immediately preceding immutable release as Latest."""
        self.prior: Release | None = _release(_OLDER, 41)
        self.release: Release | None = None
        self.latest: str | None = _OLDER
        self.revision = _REVISION
        self.assets: dict[str, RemoteAsset] = {}
        self.content: dict[int, bytes] = {}
        self.uploaded: list[str] = []
        self.writes: list[str] = []
        self.events: list[str] = []
        self.verified: set[str] = set()
        self.latest_failure = 0
        self.list_failure = False
        self.make_immutable = True
        self.smoke_failure = False
        self.latest_drift = False
        self.tag_drift = False
        self.upload_race = False

    def add_asset(self, name: str, content: bytes) -> None:
        identifier = len(self.assets) + 1
        self.assets[name] = RemoteAsset(
            id=identifier,
            name=name,
            state="uploaded",
            size=len(content),
            digest=f"sha256:{hashlib.sha256(content).hexdigest()}",
        )
        self.content[identifier] = content

    def _latest_response(self, args: tuple[str, ...]) -> subprocess.CompletedProcess[bytes]:
        status = self.latest_failure or (HTTPStatus.NOT_FOUND if self.latest is None else HTTPStatus.OK)
        body = json.dumps({"tag_name": self.latest}).encode()
        output = (
            f"HTTP/2.0 {status}\r\n\r\n".encode() + body if status != HTTPStatus.SERVICE_UNAVAILABLE else b""
        )
        return subprocess.CompletedProcess(args, int(status != HTTPStatus.OK), output, b"")

    def _read(self, args: tuple[str, ...]) -> subprocess.CompletedProcess[bytes] | None:
        match args:
            case ("api", "--include", path) if path == _RELEASES + "/latest":
                return self._latest_response(args)
            case ("api", "--paginate", "--slurp", path) if path == _RELEASES + "?per_page=100":
                if self.list_failure:
                    return subprocess.CompletedProcess(args, 1, b"", b"")
                data = [[release for release in (self.prior, self.release) if release is not None]]
            case ("api", "--paginate", "--slurp", path) if path == _RELEASES + "/42/assets?per_page=100":
                data = [list(self.assets.values())]
            case ("api", path, "--jq", ".sha") if path == f"repos/{_REPO}/commits/refs/tags/{_TAG}":
                return subprocess.CompletedProcess(args, 0, self.revision.encode(), b"")
            case ("api", path) if path == _RELEASES + "/42":
                data = self.release
            case ("api", "-H", "Accept: application/octet-stream", path):
                return subprocess.CompletedProcess(args, 0, self.content[int(path.rsplit("/", 1)[-1])], b"")
            case _:
                return None
        return _json_response(args, data)

    def _upload(self, args: tuple[str, ...]) -> RemoteAsset:
        name = unquote(args[1].split("=", 1)[1])
        if self.release is None or not self.release["draft"] or name in self.assets:
            raise AssertionError(args)
        self.writes.append("upload")
        self.uploaded.append(name)
        self.add_asset(name, Path(args[-1]).read_bytes())
        if self.upload_race:
            self.add_asset("foreign", b"unrelated")
        return self.assets[name]

    def _transition(self, args: tuple[str, ...]) -> Release:
        if self.release is None:
            raise AssertionError(args)
        if args[-1] == "make_latest=false" and self.release["draft"]:
            self.writes.append("publish")
            self.events.append("publish")
            self.release["draft"] = False
            self.release["immutable"] = self.make_immutable
        elif args[-1] == "make_latest=true" and self.release["immutable"]:
            self.writes.append("promote")
            self.events.append("promote")
            self.latest = _TAG
        else:
            raise AssertionError(args)
        return self.release

    def _verify(self, args: tuple[str, ...]) -> None:
        if self.release is None or not self.release["immutable"]:
            raise AssertionError(args)
        if args[1] == "verify-asset":
            path = Path(args[3])
            if (
                path.name not in self.assets
                or path.read_bytes() != self.content[self.assets[path.name]["id"]]
            ):
                raise AssertionError(args)
            self.verified.add(path.name)

    def run(self, *args: str) -> subprocess.CompletedProcess[bytes]:
        if response := self._read(args):
            return response
        if args[:4] == ("release", "create", _TAG, "--repo"):
            if self.release is not None or "--draft" not in args or "--latest=false" not in args:
                raise AssertionError(args)
            self.writes.append("draft")
            self.release = _release(_TAG, 42, draft=True)
            data = self.release
        elif args[0] == "api" and args[1].startswith(
            f"https://uploads.github.com/{_RELEASES}/42/assets?name="
        ):
            data = self._upload(args)
        elif args[:4] == ("api", _RELEASES + "/42", "--method", "PATCH"):
            data = self._transition(args)
        elif args[:3] in (("release", "verify", _TAG), ("release", "verify-asset", _TAG)):
            self._verify(args)
            data = {}
        else:
            raise AssertionError(args)
        return _json_response(args, data)

    def smoke(self, version: str, assets: Path) -> None:
        if version != _VERSION or set(self.verified) != set(_ASSETS) or not assets.is_dir():
            raise AssertionError(version)
        self.events.append("smoke")
        if self.latest_drift:
            self.prior = _release("v0.5.0", 43)
            self.latest = "v0.5.0"
        if self.tag_drift:
            self.revision = "b" * 40
        if self.smoke_failure:
            msg = "Live smoke failed."
            raise ValueError(msg)


class ReleasePublicationTests(unittest.TestCase):
    def _run(self, provider: GitHub) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "assets").mkdir()
            for name, contents in _ASSETS.items():
                (root / "assets" / name).write_bytes(contents)
            notes = root / "notes"
            notes.write_text(_NOTES, encoding="utf-8")
            with (
                patch("tests.release_publish._run", side_effect=provider.run),
                patch("tests.release_publish.verify_stage"),
                patch("tests.release_publish.smoke", side_effect=provider.smoke),
            ):
                publish(_REPO, _VERSION, _REVISION, root, notes)

    def test_publish_first_release_and_resume_partial_matching_draft(self) -> None:
        for first in (False, True):
            with self.subTest(first=first):
                provider = GitHub()
                if first:
                    provider.prior = provider.latest = None
                else:
                    provider.release = _release(_TAG, 42, draft=True)
                    provider.add_asset("qualified", _ASSETS["qualified"])
                self._run(provider)
                expected = sorted(_ASSETS) if first else ["another"]
                self.assertEqual(provider.uploaded, expected)
                self.assertEqual(provider.events, ["publish", "smoke", "promote"])
                self.assertEqual(provider.latest, _TAG)
                self.assertEqual("draft" in provider.writes, first)

    def test_refuses_unqualified_draft_without_a_write(self) -> None:
        for failure in ("extra", "metadata", "bytes", "state", "notes"):
            with self.subTest(failure=failure):
                provider = GitHub()
                draft = _release(_TAG, 42, draft=True)
                provider.release = draft
                provider.add_asset("qualified", _ASSETS["qualified"])
                if failure == "extra":
                    provider.add_asset("foreign", b"unrelated")
                elif failure == "metadata":
                    provider.assets["qualified"]["digest"] = "sha256:" + "0" * 64
                elif failure == "bytes":
                    provider.content[1] = b"wrong"
                elif failure == "state":
                    provider.assets["qualified"]["state"] = "starter"
                else:
                    draft["body"] = "Foreign notes."
                with self.assertRaisesRegex(ValueError, "inventory|metadata|bytes|qualified release"):
                    self._run(provider)
                self.assertEqual(provider.writes, [])

    def test_first_publication_distinguishes_absence_from_failures(self) -> None:
        for status, list_failure, prior in (
            (403, False, False),
            (503, False, False),
            (404, False, True),
            (404, True, False),
        ):
            with self.subTest(status=status, list_failure=list_failure, prior=prior):
                provider = GitHub()
                if not prior:
                    provider.prior = None
                provider.latest = None
                provider.latest_failure = status
                provider.list_failure = list_failure
                with self.assertRaises(subprocess.CalledProcessError):
                    self._run(provider)
                self.assertEqual(provider.writes, [])

    def test_refuses_asset_inventory_drift_before_finishing_draft(self) -> None:
        provider = GitHub()
        provider.release = _release(_TAG, 42, draft=True)
        provider.upload_race = True
        with self.assertRaisesRegex(ValueError, "inventory"):
            self._run(provider)
        self.assertEqual(provider.writes, ["upload"])

    def test_latest_promotion_requires_verified_publication_and_successful_smoke(self) -> None:
        for failure in ("mutable", "missing", "smoke", "Latest", "tag"):
            with self.subTest(failure=failure):
                provider = GitHub()
                if failure == "missing":
                    provider.release = _release(_TAG, 42)
                provider.make_immutable = failure != "mutable"
                provider.smoke_failure = failure == "smoke"
                provider.latest_drift = failure == "Latest"
                provider.tag_drift = failure == "tag"
                with self.assertRaisesRegex(ValueError, r"immutable|inventory|smoke|Expected Latest|Tag v"):
                    self._run(provider)
                self.assertNotIn("promote", provider.writes)
                if failure == "smoke":
                    provider.smoke_failure = False
                    before = provider.writes.copy()
                    self._run(provider)
                    self.assertEqual(provider.writes, [*before, "promote"])
                    self.assertEqual(provider.latest, _TAG)
