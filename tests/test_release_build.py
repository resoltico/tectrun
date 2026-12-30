# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Exercise fail-closed reproduction comparison and tagged release source."""

import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
from contextlib import contextmanager
from pathlib import Path
from typing import TYPE_CHECKING
from unittest.mock import patch

from tests.release_build import (
    BuildMaterials,
    BuildSelection,
    ReleaseIdentity,
    compare,
    engine_stage,
    rebuild_comparison,
    release_stage,
    verify_stage,
)
from tests.release_recipe import Build, Materials, compile_binary
from tests.tectrun_fixture import run_argv

if TYPE_CHECKING:
    from collections.abc import Generator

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
_RECIPE = hashlib.sha256(Path("tests/release_recipe.py").read_bytes()).hexdigest()
_MATERIALS = BuildMaterials("a" * 64, _RECIPE)
_ENGINE = BuildSelection.from_inputs("engine", _VERSION, _MATERIALS)


def _image(suffix: str, payload: bytes) -> bytes:
    if suffix.startswith("macos"):
        return (
            b"\xcf\xfa\xed\xfe\x0c\0\0\x01" if "aarch64" in suffix else b"\xcf\xfa\xed\xfe\x07\0\0\x01"
        ) + payload
    if suffix.startswith("linux"):
        return b"\x7fELF\x02\x01" + bytes(12) + (b"\xb7\0" if "aarch64" in suffix else b"\x3e\0") + payload
    machine = b"\x64\xaa" if "aarch64" in suffix else b"\x64\x86"
    return b"MZ" + bytes(58) + b"\x40\0\0\0PE\0\0" + machine + payload


def _transcript(triple: str, package: str, checkout: str, output: str) -> str:
    executable = f"{output}/{triple}/release/{package}" + (".exe" if triple.endswith("-msvc") else "")
    target_lib = {
        "reason": "compiler-artifact",
        "package_id": f"path+file://{checkout}/crates/core#tectrun-core@0.0.0",
        "target": {"kind": ["lib"]},
        "filenames": [f"{output}/{triple}/release/core.rlib"],
        "features": [],
        "executable": None,
    }
    product = target_lib | {
        "package_id": f"path+file://{checkout}/crates/{package}#{package}@0.0.0",
        "target": {"kind": ["bin"]},
        "filenames": [executable],
        "executable": executable,
    }
    host_lib = target_lib | {
        "package_id": f"path+file://{checkout}/crates/record#tectrun-record@0.0.0",
        "target": {"kind": ["custom-build"]},
        "filenames": [f"{output}/release/build/record/build-script"],
        "features": ["host-feature"],
    }
    return "\n".join(
        map(json.dumps, (target_lib, host_lib, product, {"reason": "build-finished", "success": True}))
    )


def _builds(
    raw: Path,
    phase: str,
    prefix: str,
    manifest: bytes | None = None,
    *,
    materials: BuildMaterials = _MATERIALS,
) -> None:
    cargo_version = tomllib.loads(Path("rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"][
        "channel"
    ]
    lock_digest = hashlib.sha256(Path("Cargo.lock").read_bytes()).hexdigest()
    manifest_line = (
        f"Engine manifest sha256: {hashlib.sha256(manifest).hexdigest()}\n" if manifest is not None else ""
    )
    for triple, suffix in _TARGETS:
        name = f"{prefix}-0.4.0-{suffix}"
        for replica in (1, 2):
            directory = raw / f"repro-{phase}-{triple}-{replica}-1"
            directory.mkdir(parents=True)
            (directory / name).write_bytes(_image(suffix, name.encode("ascii")))
            work = f"C:/repro{replica}" if triple.endswith("-msvc") else f"/repro{replica}"
            checkout, output = f"{work}/tectrun", f"{work}/{prefix}-target"
            (directory / "build-paths.txt").write_text(f"{checkout}\n{output}\n", encoding="utf-8")
            (directory / "cargo-build.jsonl").write_text(
                _transcript(triple, prefix, checkout, output), encoding="utf-8"
            )
            (directory / "environment.txt").write_text(
                f"image: synthetic\nhost: {triple}\nrelease: {cargo_version}\n"
                f"Cargo.lock sha256: {lock_digest}\n"
                f"Source materials sha256: {materials.archive}\n"
                f"Build recipe sha256: {materials.recipe}\n{manifest_line}",
                encoding="utf-8",
            )


_TRACKED = {
    "tectrun/LICENSE": b"Fixture license.\n",
    "tectrun/PROJECT-NOTICE.md": b"Fixture notice.\n",
    "tectrun/VERSION": b"0.4.0\n",
}
_VENDOR_CONFIG = (
    b'[source.crates-io]\nreplace-with = "vendored-sources"\n\n'
    b'[source.vendored-sources]\ndirectory = "release-inputs/vendor"\n'
)


def _tar_files(archive: tarfile.TarFile, contents: dict[str, bytes]) -> None:
    for name, value in contents.items():
        member = tarfile.TarInfo(name)
        member.size = len(value)
        archive.addfile(member, io.BytesIO(value))


def _source_fixture(path: Path, substitutions: dict[str, bytes] | None = None) -> None:
    contents = _TRACKED | {
        "tectrun/release-inputs/source-date-epoch": b"42\n",
        "tectrun/.cargo/vendor.toml": _VENDOR_CONFIG,
    }
    vendor = "tectrun/release-inputs/vendor"
    resolution = tomllib.loads(Path("Cargo.lock").read_text(encoding="utf-8"))["package"]
    for entry in resolution:
        if "checksum" not in entry:
            continue
        crate = f"{entry['name']}-{entry['version']}"
        data = b"[package]\n"
        contents[f"{vendor}/{crate}/Cargo.toml"] = data
        contents[f"{vendor}/{crate}/.cargo-checksum.json"] = json.dumps(
            {"package": entry["checksum"], "files": {"Cargo.toml": hashlib.sha256(data).hexdigest()}}
        ).encode()
    folder = tarfile.TarInfo(vendor)
    folder.type = tarfile.DIRTYPE
    with tarfile.open(path, "w:gz") as archive:
        _tar_files(archive, contents | (substitutions or {}))
        archive.addfile(folder)


@contextmanager
def _candidate() -> Generator[Path]:
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        engines, builders, checked, candidate = (
            root / part for part in ("raw-engines", "raw-builders", "checked", "candidate")
        )
        source = root / "source.tar.gz"
        _source_fixture(source)
        materials = BuildMaterials(hashlib.sha256(source.read_bytes()).hexdigest(), _RECIPE)
        _builds(engines, "engine", "tectrun-engine", materials=materials)
        tracked = io.BytesIO()
        with tarfile.open(fileobj=tracked, mode="w") as archive:
            _tar_files(archive, _TRACKED)
        with (
            patch("tests.release_source._source_epoch", return_value=42),
            patch("tests.release_source._tracked_archive", return_value=tracked.getvalue()),
        ):
            identity = ReleaseIdentity(_VERSION, _REVISION)
            engine_stage(identity, 1, engines, source, checked)
            _builds(
                builders, "builder", "tectrun", (checked / "engines.json").read_bytes(), materials=materials
            )
            release_stage(identity, 1, builders, checked, candidate)
            yield candidate


def _write_json(path: Path, value: object) -> None:
    path.write_text(json.dumps(value, sort_keys=True, separators=(",", ":")) + "\n", encoding="utf-8")


def _rehash(path: Path) -> None:
    # Mimic a self-consistent substitution without calling the inventory producer.
    index = path.parent / "candidate.json"
    catalogue = json.loads(index.read_bytes())
    contents = path.read_bytes()
    catalogue["files"][path.name] = {"size": len(contents), "sha256": hashlib.sha256(contents).hexdigest()}
    _write_json(index, catalogue)


class ReleaseBuildTests(unittest.TestCase):
    def test_release_binds_exactly_six_engines_and_six_builders(self) -> None:
        with _candidate() as candidate:
            verify_stage(candidate, _VERSION, _REVISION)
            assets = candidate / "assets"
            inventory = json.loads((assets / "candidate.json").read_bytes())
            self.assertEqual(len(inventory["executables"]), 12)
            self.assertEqual(
                set(inventory["files"]), {path.name for path in assets.iterdir()} - {"candidate.json"}
            )
            self.assertIn("tectrun-0.4.0-source.tar.gz", inventory["files"])
            subject = inventory["executables"]["tectrun-0.4.0-linux-aarch64"]
            bom = json.loads((assets / subject["sbom"]).read_bytes())
            roles = {row["name"]: row["properties"][0]["value"] for row in bom["components"]}
            self.assertEqual(roles, {"tectrun-core": "target-library", "tectrun-record": "build-input"})
            self.assertEqual(bom["metadata"]["component"]["name"], "tectrun-0.4.0-linux-aarch64")
            manifest = json.loads((assets / "engines.json").read_bytes())
            self.assertEqual(manifest["revision"], _REVISION)
            self.assertEqual(manifest["format"], "tectrun-engine-digests-2")
            self.assertEqual(len(manifest["engines"]), 6)
            name = "tectrun-engine-0.4.0-linux-aarch64"
            self.assertEqual(
                manifest["engines"][name]["size"], len(_image("linux-aarch64", name.encode("ascii")))
            )
            (assets / "tectrun-0.4.0-linux-aarch64").write_bytes(b"changed after comparison")
            with self.assertRaisesRegex(ValueError, "candidate.json"):
                verify_stage(candidate, _VERSION, _REVISION)

    def test_rehashed_sbom_requires_exact_observed_components(self) -> None:
        for failure in ("omitted", "source", "role", "features"):
            with self.subTest(failure=failure), _candidate() as candidate:
                path = candidate / "assets" / "tectrun-0.4.0-linux-aarch64.cdx.json"
                bom = json.loads(path.read_bytes())
                if failure == "omitted":
                    bom["components"].pop(0)
                    self.assertTrue(bom["components"])
                else:
                    for prop in bom["components"][0]["properties"]:
                        if prop["name"] == f"tectrun:cargo-{failure}":
                            prop["value"] = "substituted"
                _write_json(path, bom)
                _rehash(path)
                with self.assertRaisesRegex(
                    ValueError, "SBOM does not match the independent Cargo observations"
                ):
                    verify_stage(candidate, _VERSION, _REVISION)

    def test_rehashed_receipt_requires_both_replicas(self) -> None:
        with _candidate() as candidate:
            path = candidate / "assets" / "tectrun-0.4.0-linux-aarch64.builds.json"
            observations = json.loads(path.read_bytes())
            self.assertEqual(len(observations), 2)
            self.assertTrue(all(copy["cargo"] for copy in observations))
            _write_json(path, observations[:1])
            _rehash(path)
            with self.assertRaisesRegex(ValueError, "replica observations are missing"):
                verify_stage(candidate, _VERSION, _REVISION)

    def test_rehashed_source_and_manifest_require_reviewed_bytes(self) -> None:
        with _candidate() as candidate:
            assets = candidate / "assets"
            source = assets / "tectrun-0.4.0-source.tar.gz"
            _source_fixture(source, {"tectrun/LICENSE": b"different terms"})
            _rehash(source)
            with self.assertRaisesRegex(ValueError, "Packaged source does not match.*tectrun/LICENSE"):
                verify_stage(candidate, _VERSION, _REVISION)
        with _candidate() as candidate:
            manifest = candidate / "assets" / "engines.json"
            contents = json.loads(manifest.read_bytes())
            contents["engines"]["tectrun-engine-0.4.0-macos-aarch64"]["size"] += 1
            _write_json(manifest, contents)
            _rehash(manifest)
            with self.assertRaisesRegex(ValueError, "Release metadata does not match.*engines.json"):
                verify_stage(candidate, _VERSION, _REVISION)

    def test_rehashed_source_refuses_changed_vendor_files(self) -> None:
        with _candidate() as candidate:
            path = candidate / "assets" / "tectrun-0.4.0-source.tar.gz"
            resolution = tomllib.loads(Path("Cargo.lock").read_text(encoding="utf-8"))["package"]
            entry = next(package for package in resolution if "checksum" in package)
            crate = f"{entry['name']}-{entry['version']}"
            name = f"tectrun/release-inputs/vendor/{crate}/Cargo.toml"
            _source_fixture(path, {name: b"self-consistent substitute"})
            _rehash(path)
            with self.assertRaisesRegex(ValueError, "Vendored files do not match the crate checksum"):
                verify_stage(candidate, _VERSION, _REVISION)

    def test_rehashed_publisher_observation_must_bind_the_engine_manifest(self) -> None:
        with _candidate() as candidate:
            path = candidate / "assets" / "tectrun-0.4.0-linux-aarch64.builds.json"
            observations = json.loads(path.read_bytes())
            observations[0]["environment"] = observations[0]["environment"].replace(
                "Engine manifest sha256:", "A different manifest:"
            )
            _write_json(path, observations)
            _rehash(path)
            with self.assertRaisesRegex(
                ValueError, "publisher build did not observe the staged engine manifest"
            ):
                verify_stage(candidate, _VERSION, _REVISION)

    def test_rebuild_comparison_reports_matches_and_mismatches_separately(self) -> None:
        with _candidate() as candidate:
            assets = candidate / "assets"
            rebuilt = candidate / "rebuilt"
            rebuilt.mkdir()
            shutil.copyfile(assets / "tectrun-0.4.0-macos-aarch64", rebuilt / "tectrun")
            (rebuilt / "tectrun-engine").write_bytes(_image("macos-aarch64", b"different rebuild"))
            data, matched = rebuild_comparison(_VERSION, "aarch64-apple-darwin", assets, rebuilt)
            report = json.loads(data)
            self.assertFalse(matched)
            self.assertTrue(report["binaries"]["tectrun-0.4.0-macos-aarch64"]["byte_identical"])
            engine = report["binaries"]["tectrun-engine-0.4.0-macos-aarch64"]
            self.assertFalse(engine["byte_identical"])
            self.assertNotEqual(engine["candidate"]["sha256"], engine["rebuilt"]["sha256"])
            command = [
                sys.executable,
                "-m",
                "tests.release_build",
                "compare-rebuild",
                _VERSION,
                "aarch64-apple-darwin",
                assets,
                rebuilt,
            ]
            refused = run_argv(command)
            self.assertEqual(refused.returncode, 1)
            self.assertIn(b"differs from its native candidate", refused.stderr)
            shutil.copyfile(assets / "tectrun-engine-0.4.0-macos-aarch64", rebuilt / "tectrun-engine")
            accepted = run_argv(command)
            self.assertEqual(accepted.returncode, 0, accepted.stderr)

    def test_rehashed_replica_receipt_requires_materials_and_recipe(self) -> None:
        for fact in ("Source materials", "Build recipe"):
            with self.subTest(fact=fact), _candidate() as candidate:
                path = candidate / "assets" / "tectrun-engine-0.4.0-macos-aarch64.builds.json"
                observations = json.loads(path.read_bytes())
                observations[1]["environment"] = observations[1]["environment"].replace(
                    f"{fact} sha256:", f"Unrelated {fact} sha256:"
                )
                _write_json(path, observations)
                _rehash(path)
                with self.assertRaisesRegex(
                    ValueError, "did not use the reviewed source materials and common recipe"
                ):
                    verify_stage(candidate, _VERSION, _REVISION)

    def test_different_packaged_recipe_refuses_before_cargo(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            root = work / "tectrun"
            recipe = root / "tests/release_recipe.py"
            recipe.parent.mkdir(parents=True)
            recipe.write_bytes(b"Unreviewed recipe")
            materials = Materials("0" * 64, work, root, "0.0.0", "42")
            with (
                patch("tests.release_recipe.run_argv") as cargo,
                self.assertRaisesRegex(ValueError, "running build recipe differs"),
            ):
                compile_binary(materials, Build("aarch64-apple-darwin", "tectrun-engine"), work / "output")
            cargo.assert_not_called()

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
                compare(_ENGINE, 1, raw, output)
            for marker in (b"TECTRUN_FAULT", b"TECTRUN_TEST_CURL"):
                with self.subTest(marker=marker):
                    bad = b"x" * (65536 - 3) + marker
                    for path in (first, second):
                        path.write_bytes(bad)
                    with self.assertRaisesRegex(
                        ValueError, f"test-only support {marker.decode()}.*macos-aarch64"
                    ):
                        compare(_ENGINE, 1, raw, output)

    def test_rejects_wrong_binary_machine_and_cargo_inputs(self) -> None:
        triple = "aarch64-apple-darwin"
        for failure, diagnostic in (
            ("machine", "wrong machine"),
            ("target", "unexpected executable"),
            ("features", "wrong package or features"),
            ("resolution", "outside the release lockfile"),
            ("lock", "build environment does not match"),
            ("different graph", "Cargo inputs differ"),
        ):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                raw = root / "raw"
                output = root / "output"
                output.mkdir()
                _builds(raw, "engine", "tectrun-engine")
                for replica in (1, 2):
                    leaf = raw / f"repro-engine-{triple}-{replica}-1"
                    transcript = leaf / "cargo-build.jsonl"
                    text = transcript.read_text(encoding="utf-8")
                    if failure == "machine":
                        (leaf / "tectrun-engine-0.4.0-macos-aarch64").write_bytes(
                            _image("macos-x86_64", b"fixture")
                        )
                    elif failure == "lock":
                        environment = leaf / "environment.txt"
                        identity = environment.read_text(encoding="utf-8")
                        environment.write_text(
                            identity.replace("Cargo.lock sha256:", "Changed lock:"), encoding="utf-8"
                        )
                    elif failure == "target":
                        transcript.write_text(text.replace(triple, "x86_64-apple-darwin"), encoding="utf-8")
                    elif failure == "features":
                        transcript.write_text(
                            text.replace('"features": []', '"features": ["fault-injection"]'),
                            encoding="utf-8",
                        )
                    elif failure == "resolution":
                        transcript.write_text(
                            text.replace("tectrun-core@0.0.0", "tectrun-core@1.2.3"), encoding="utf-8"
                        )
                    elif replica != 1:
                        transcript.write_text(
                            text.replace('"features": []', '"features": ["fixture"]', 1), encoding="utf-8"
                        )
                with self.assertRaisesRegex(ValueError, diagnostic):
                    compare(_ENGINE, 1, raw, output)

    def test_refuses_missing_replica_before_comparing(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            raw = root / "raw"
            output = root / "output"
            output.mkdir()
            _builds(raw, "engine", "tectrun-engine")
            shutil.rmtree(raw / "repro-engine-aarch64-apple-darwin-2-1")
            with self.assertRaisesRegex(ValueError, r"Missing \[\(\'aarch64-apple-darwin\', 2\)\]"):
                compare(_ENGINE, 1, raw, output)

    def test_refuses_different_logical_native_build_paths(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            raw = root / "raw"
            output = root / "output"
            output.mkdir()
            _builds(raw, "engine", "tectrun-engine")
            (raw / "repro-engine-aarch64-apple-darwin-2-1" / "build-paths.txt").write_bytes(
                b"/another-repro/tectrun\n/another-repro/tectrun-engine-target\n"
            )
            with self.assertRaisesRegex(ValueError, "build path lengths differ.*macos-aarch64"):
                compare(_ENGINE, 1, raw, output)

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
            hashes = compare(_ENGINE, 3, raw, output)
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
                compare(_ENGINE, 3, raw, output)
            (duplicate / name).write_bytes(_image("macos-aarch64", name.encode("ascii")))
            (duplicate / "build-paths.txt").write_bytes(
                b"/elsewhere/tectrun\n/elsewhere/tectrun-engine-target\n"
            )
            with self.assertRaisesRegex(ValueError, "build path lengths differ"):
                compare(_ENGINE, 3, raw, output)
            shutil.rmtree(duplicate)
            future = raw / "repro-engine-aarch64-apple-darwin-1-4"
            shutil.copytree(raw / "repro-engine-aarch64-apple-darwin-1-1", future)
            with self.assertRaisesRegex(ValueError, "Unexpected artifact directory"):
                compare(_ENGINE, 3, raw, output)
            shutil.rmtree(future)
            (raw / "repro-engine-assets-3").mkdir()
            with self.assertRaisesRegex(ValueError, "Unexpected artifact directory"):
                compare(_ENGINE, 3, raw, output)
