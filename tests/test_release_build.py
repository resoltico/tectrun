# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Exercise fail-closed reproduction comparison and tagged release source."""

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import call, patch

from tests.release_build import ReleaseIdentity, compare, engine_stage, release_stage, verify_stage
from tests.release_publish import Release, publish

_TARGETS = (
    ("aarch64-apple-darwin", "macos-aarch64"),
    ("x86_64-apple-darwin", "macos-x86_64"),
    ("aarch64-unknown-linux-musl", "linux-aarch64"),
    ("x86_64-unknown-linux-musl", "linux-x86_64"),
    ("aarch64-pc-windows-msvc", "windows-aarch64.exe"),
    ("x86_64-pc-windows-msvc", "windows-x86_64.exe"),
)
_VERSION = "0.4.0"
_REVISION = "a" * 40


def _builds(raw: Path, phase: str, prefix: str) -> None:
    for triple, suffix in _TARGETS:
        name = f"{prefix}-0.4.0-{suffix}"
        for replica in (1, 2):
            directory = raw / f"repro-{phase}-{triple}-{replica}-1"
            directory.mkdir(parents=True)
            (directory / name).write_bytes(name.encode("ascii"))
            (directory / "build-paths.txt").write_bytes(b"/checkout\n/compile\n")


class ReleaseBuildTests(unittest.TestCase):
    def test_incomplete_or_extra_draft_assets_block_publication(self) -> None:
        repo = "example/disposable"
        releases = f"repos/{repo}/releases"
        tag = "v0.4.0"
        draft = Release(id=42, tag_name=tag, draft=True, immutable=False, prerelease=False)
        asset = {"name": "qualified", "state": "uploaded"}
        extra = {"name": "unexpected", "state": "uploaded"}
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "assets").mkdir()
            (root / "assets" / asset["name"]).write_bytes(b"fixture")
            for assets in ([], [asset, extra]):
                gh_calls = [
                    ("api", releases + "/latest"),
                    ("api", f"repos/{repo}/commits/refs/tags/{tag}", "--jq", ".sha"),
                    ("api", "--paginate", "--slurp", releases + "?per_page=100"),
                    ("api", "--paginate", "--slurp", f"{releases}/42/assets?per_page=100"),
                ]
                responses = [
                    json.dumps({"tag_name": "v0.3.0"}),
                    _REVISION,
                    json.dumps([[draft]]),
                    json.dumps([assets]),
                ]
                with (
                    self.subTest(assets=assets),
                    patch("tests.release_publish._gh", side_effect=responses) as gh,
                    patch("tests.release_publish.verify_stage"),
                    self.assertRaisesRegex(ValueError, "inventory"),
                ):
                    publish(repo, _VERSION, _REVISION, root, root / "notes")
                self.assertEqual(gh.call_args_list, [call(*args) for args in gh_calls])

    def test_latest_promotion_requires_verified_publication_and_successful_smoke(self) -> None:
        repo = "example/disposable"
        releases = f"repos/{repo}/releases"
        tag = "v0.4.0"
        endpoint = f"{releases}/42"
        draft = Release(id=42, tag_name=tag, draft=True, immutable=False, prerelease=False)
        prior = json.dumps({"tag_name": "v0.3.0"})
        latest = (("api", releases + "/latest"), prior)
        verify_tag = (("api", f"repos/{repo}/commits/refs/tags/{tag}", "--jq", ".sha"), _REVISION)
        inventory = ("api", "--paginate", "--slurp", endpoint + "/assets?per_page=100")
        for retry, failure in (
            (False, "mutable"),
            (False, "inventory"),
            (False, "smoke"),
            (False, ""),
            (True, "Latest drift"),
            (True, ""),
        ):
            with self.subTest(retry=retry, failure=failure), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                asset = root / "assets" / "qualified"
                asset.parent.mkdir()
                asset.write_bytes(b"fixture")
                uploaded = {"name": asset.name, "state": "uploaded"}
                extra = {"name": "unexpected", "state": "uploaded"}
                stage = [
                    latest,
                    verify_tag,
                    (
                        ("api", "--paginate", "--slurp", releases + "?per_page=100"),
                        json.dumps([[dict(draft, draft=not retry, immutable=retry)]]),
                    ),
                ]
                if not retry:
                    publish_draft = ("api", endpoint, "--method", "PATCH", "-F", "draft=false")
                    stage.extend(
                        (
                            (inventory, json.dumps([[uploaded]])),
                            verify_tag,
                            latest,
                            ((*publish_draft, "-f", "make_latest=false"), ""),
                        )
                    )
                stage.append(latest)
                published = (
                    ("api", endpoint),
                    json.dumps(dict(draft, draft=False, immutable=failure != "mutable")),
                )
                remote_inventory = json.dumps([[extra if failure == "inventory" else uploaded]])
                public_checks = [
                    verify_tag,
                    (("release", "verify", tag, "--repo", repo), ""),
                    (inventory, remote_inventory),
                    (("release", "verify-asset", tag, str(asset), "--repo", repo), ""),
                ]
                promotion = [
                    verify_tag,
                    latest,
                    (("api", endpoint, "--method", "PATCH", "-f", "make_latest=true"), ""),
                    (("api", releases + "/latest"), json.dumps({"tag_name": tag})),
                ]
                expected = [*stage, published]
                if failure != "mutable":
                    expected.extend(public_checks[:3] if failure == "inventory" else public_checks)
                if failure == "Latest drift":
                    expected.extend((verify_tag, (latest[0], json.dumps({"tag_name": "v0.5.0"}))))
                elif not failure:
                    expected.extend(promotion)
                smoke_status = ValueError("Live smoke failed.") if failure == "smoke" else None
                with (
                    patch("tests.release_publish._gh", side_effect=[item[1] for item in expected]) as gh,
                    patch("tests.release_publish.verify_stage"),
                    patch("tests.release_publish._verify_assets"),
                    patch("tests.release_publish.smoke", side_effect=smoke_status) as smoke,
                ):
                    if failure:
                        with self.assertRaisesRegex(ValueError, "immutable|inventory|smoke|Expected Latest"):
                            publish(repo, _VERSION, _REVISION, root, root / "notes")
                    else:
                        before_promotion = len(stage) + 5
                        smoke.side_effect = lambda *_args, count=before_promotion: self.assertEqual(
                            gh.call_count, count
                        )
                        publish(repo, _VERSION, _REVISION, root, root / "notes")
                    self.assertEqual(gh.call_args_list, [call(*item[0]) for item in expected])
                    self.assertEqual(smoke.call_count, int(failure in ("smoke", "Latest drift", "")))

    def test_release_binds_exactly_six_engines_and_six_builders(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            engines = root / "raw-engines"
            builders = root / "raw-builders"
            checked = root / "checked"
            candidate = root / "candidate"
            _builds(engines, "engine", "tectrun-engine")
            _builds(builders, "builder", "tectrun")
            engine_stage(_VERSION, _REVISION, 1, engines, checked)
            release_stage(ReleaseIdentity(_VERSION, _REVISION), 1, builders, checked, candidate)
            verify_stage(candidate, _VERSION, _REVISION)
            assets = candidate / "assets"
            self.assertEqual(len(list(assets.iterdir())), 12)
            manifest = json.loads((candidate / "engines.json").read_bytes())
            self.assertEqual(manifest["revision"], _REVISION)
            self.assertEqual(manifest["format"], "tectrun-engine-digests-1")
            self.assertEqual(len(manifest["engines"]), 6)
            (assets / "tectrun-0.4.0-linux-aarch64").write_bytes(b"changed after comparison")
            with self.assertRaisesRegex(ValueError, "hashes.json"):
                verify_stage(candidate, _VERSION, _REVISION)

    def test_rejects_replicas_that_differ_or_contain_fault_code(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            raw = root / "raw"
            output = root / "output"
            output.mkdir()
            _builds(raw, "engine", "tectrun-engine")
            name = "tectrun-engine-0.4.0-macos-aarch64"
            first = raw / "repro-engine-aarch64-apple-darwin-1-1" / name
            second = raw / "repro-engine-aarch64-apple-darwin-2-1" / name
            second.write_bytes(b"different binary")
            with self.assertRaisesRegex(ValueError, "Independent builds differ.*macos-aarch64"):
                compare("engine", _VERSION, 1, raw, output)
            bad = b"x" * (65536 - 3) + b"TECTRUN_FAULT"
            for path in (first, second):
                path.write_bytes(bad)
            with self.assertRaisesRegex(ValueError, "fault-injection support.*macos-aarch64"):
                compare("engine", _VERSION, 1, raw, output)

    def test_refuses_missing_replica_before_comparing(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            raw = root / "raw"
            output = root / "output"
            output.mkdir()
            _builds(raw, "engine", "tectrun-engine")
            shutil.rmtree(raw / "repro-engine-aarch64-apple-darwin-2-1")
            with self.assertRaisesRegex(ValueError, r"Missing \[\(\'aarch64-apple-darwin\', 2\)\]"):
                compare("engine", _VERSION, 1, raw, output)

    def test_refuses_different_logical_native_build_paths(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            raw = root / "raw"
            output = root / "output"
            output.mkdir()
            _builds(raw, "engine", "tectrun-engine")
            (raw / "repro-engine-aarch64-apple-darwin-2-1" / "build-paths.txt").write_bytes(
                b"/another-checkout\n/compile\n"
            )
            with self.assertRaisesRegex(ValueError, "Independent build paths differ.*macos-aarch64"):
                compare("engine", _VERSION, 1, raw, output)

    def test_tag_commit_and_default_branch_binding_fail_closed(self) -> None:
        script = Path(__file__).resolve().parents[1] / ".github/qualification/check-release-source.sh"
        bash = shutil.which("bash")
        if bash is None:
            msg = "Bash is required for the release source gate test."
            raise FileNotFoundError(msg)
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            git = directory / "git"
            git.write_text(
                '#!/bin/sh\ncase "$*" in\n'
                "'rev-parse --verify HEAD') printf '%s\\n' \"$MOCK_HEAD\" ;;\n"
                "'rev-parse --verify refs/tags/v0.4.0^{commit}') printf '%s\\n' \"$MOCK_TAG\" ;;\n"
                "'merge-base --is-ancestor abc refs/remotes/origin/main') exit \"$MOCK_ANCESTRY\" ;;\n"
                "*) exit 99 ;;\nesac\n",
                encoding="utf-8",
                newline="\n",
            )
            git.chmod(0o755)
            env = os.environ | {
                "PATH": str(directory) + os.pathsep + os.environ.get("PATH", os.defpath),
                "GITHUB_REF": "refs/tags/v0.4.0",
                "GITHUB_REF_NAME": "v0.4.0",
                "GITHUB_SHA": "abc",
                "GITHUB_WORKFLOW_SHA": "abc",
                "DEFAULT_BRANCH": "main",
                "MOCK_HEAD": "abc",
                "MOCK_TAG": "abc",
                "MOCK_ANCESTRY": "0",
            }
            for overrides, code, diagnostic in (
                ({}, 0, ""),
                ({"GITHUB_REF": "refs/heads/main"}, 1, "existing version tag"),
                ({"GITHUB_WORKFLOW_SHA": "def"}, 1, "must identify the same commit"),
                ({"MOCK_TAG": "def"}, 1, "must identify the same commit"),
                ({"MOCK_ANCESTRY": "1"}, 1, "history of the default branch"),
            ):
                with self.subTest(overrides=overrides):
                    result = subprocess.run(
                        [bash, script], env=env | overrides, capture_output=True, check=False
                    )
                    self.assertEqual(result.returncode, code, result.stderr)
                    self.assertIn(diagnostic.encode(), result.stderr)

    def test_mixed_attempts_after_rerunning_failed_jobs(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            raw = root / "raw"
            output = root / "output"
            output.mkdir()
            _builds(raw, "engine", "tectrun-engine")
            # One slot only succeeded on a later attempt; another was rebuilt.
            late = raw / "repro-engine-aarch64-apple-darwin-2-1"
            late.rename(raw / "repro-engine-aarch64-apple-darwin-2-3")
            duplicate = raw / "repro-engine-x86_64-apple-darwin-1-3"
            shutil.copytree(raw / "repro-engine-x86_64-apple-darwin-1-1", duplicate)
            hashes = compare("engine", _VERSION, 3, raw, output)
            self.assertEqual(len(hashes), 6)

    def test_rejects_divergent_or_foreign_attempt_artifacts(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            raw = root / "raw"
            output = root / "output"
            output.mkdir()
            _builds(raw, "engine", "tectrun-engine")
            name = "tectrun-engine-0.4.0-macos-aarch64"
            duplicate = raw / "repro-engine-aarch64-apple-darwin-1-3"
            shutil.copytree(raw / "repro-engine-aarch64-apple-darwin-1-1", duplicate)
            (duplicate / name).write_bytes(b"rebuilt differently")
            with self.assertRaisesRegex(ValueError, "Independent builds differ"):
                compare("engine", _VERSION, 3, raw, output)
            (duplicate / name).write_bytes(name.encode("ascii"))
            (duplicate / "build-paths.txt").write_bytes(b"/elsewhere\n/compile\n")
            with self.assertRaisesRegex(ValueError, "build paths differ"):
                compare("engine", _VERSION, 3, raw, output)
            shutil.rmtree(duplicate)
            future = raw / "repro-engine-aarch64-apple-darwin-1-4"
            shutil.copytree(raw / "repro-engine-aarch64-apple-darwin-1-1", future)
            with self.assertRaisesRegex(ValueError, "Unexpected artifact directory"):
                compare("engine", _VERSION, 3, raw, output)
            shutil.rmtree(future)
            (raw / "repro-engine-assets-3").mkdir()
            with self.assertRaisesRegex(ValueError, "Unexpected artifact directory"):
                compare("engine", _VERSION, 3, raw, output)
