# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Compare independent builds and bind the chosen release assets to their engine manifest."""

import argparse
import hashlib
import json
import os
import re
import shutil
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path, PurePosixPath, PureWindowsPath
from typing import Literal, TypedDict, cast

from tests import release_binary, release_sbom, release_source
from tests.release_qualification import stable_version
from tests.release_recipe import recipe_digest
from tests.release_sbom import Artifact, Executable, LockedBuild, canonical

_FORMAT = "tectrun-engine-digests-2"
_MATERIALS = "source.tar.gz"
_MANIFEST = "engines.json"
_TEST_MARKERS = (b"TECTRUN_FAULT", b"TECTRUN_TEST_CURL")
_BUILD_PATH_COUNT = 2  # Canonical checkout and compile paths.
_LEAF_PARTS = 3  # Prefix, replica and attempt in an artifact leaf name.


class Target(TypedDict, closed=True):
    """One native release build runner and Rust target."""

    runner: str
    triple: str
    system: str
    arch: str


TARGETS: tuple[Target, ...] = (
    {"runner": "macos-15", "triple": "aarch64-apple-darwin", "system": "macos", "arch": "aarch64"},
    {"runner": "macos-15-intel", "triple": "x86_64-apple-darwin", "system": "macos", "arch": "x86_64"},
    {
        "runner": "ubuntu-24.04-arm",
        "triple": "aarch64-unknown-linux-musl",
        "system": "linux",
        "arch": "aarch64",
    },
    {"runner": "ubuntu-24.04", "triple": "x86_64-unknown-linux-musl", "system": "linux", "arch": "x86_64"},
    {"runner": "windows-11-arm", "triple": "aarch64-pc-windows-msvc", "system": "windows", "arch": "aarch64"},
    {"runner": "windows-2025", "triple": "x86_64-pc-windows-msvc", "system": "windows", "arch": "x86_64"},
)

type Kind = Literal["engine", "builder"]


@dataclass(frozen=True, slots=True)
class ReleaseIdentity:
    """The version and reviewed source revision of a release candidate."""

    version: str
    revision: str


def executable_name(kind: Kind) -> str:
    """Select the Cargo binary common to all targets of this build phase."""
    return "tectrun-engine" if kind == "engine" else "tectrun"


def asset_name(kind: Kind, version: str, target: Target) -> str:
    """Use the publisher-facing release asset basename."""
    prefix = executable_name(kind)
    suffix = ".exe" if target["system"] == "windows" else ""
    return f"{prefix}-{version}-{target['system']}-{target['arch']}{suffix}"


def _revision(value: str) -> str:
    if not re.fullmatch(r"(?:[0-9a-f]{40}|[0-9a-f]{64})", value) or not value.strip("0"):
        msg = "The release candidate must identify a nonzero full commit SHA."
        raise ValueError(msg)
    return value


def _inventory(directory: Path, files: set[str], *, directories: frozenset[str] = frozenset()) -> None:
    if directory.is_symlink() or not directory.is_dir():
        msg = f"Not a regular artifact directory: {directory}"
        raise ValueError(msg)
    expected = files | directories
    observed = {item.name for item in directory.iterdir()}
    if observed != expected:
        msg = (
            f"Artifact inventory mismatch in {directory}. "
            f"Missing {sorted(expected - observed)}, extra {sorted(observed - expected)}."
        )
        raise ValueError(msg)
    for name in expected:
        path = directory / name
        has_type = path.is_dir() if name in directories else path.is_file()
        if path.is_symlink() or not has_type:
            msg = f"Unexpected artifact type: {path}"
            raise ValueError(msg)


def _file_hash(path: Path) -> str:
    if path.is_symlink() or not path.is_file() or path.stat().st_size == 0:
        msg = f"Expected a nonempty binary artifact at {path}."
        raise ValueError(msg)
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def _reject_test_support(path: Path) -> None:
    # The binary is already bounded by the compiler's artefact output; scanning
    # in blocks avoids retaining it. Retain the overlap for split marker bytes.
    overlap = max(map(len, _TEST_MARKERS)) - 1
    tail = b""
    with path.open("rb") as file:
        while block := file.read(65536):
            window = tail + block
            for marker in _TEST_MARKERS:
                if marker in window:
                    msg = f"Release binary contains test-only support {marker.decode('ascii')}: {path.name}."
                    raise ValueError(msg)
            tail = window[-overlap:]


def _leaf(kind: Kind, target: Target, replica: int, attempt: int) -> str:
    return f"repro-{kind}-{target['triple']}-{replica}-{attempt}"


def _candidates(kind: Kind, attempt: int, downloaded: Path) -> dict[tuple[str, int], list[Path]]:
    """Group downloaded leaves by slot, rejecting anything unparseable.

    Re-running failed jobs preserves artifacts from earlier attempts, so a
    slot may hold several attempts. The current attempt is an upper bound:
    a leaf from a later attempt cannot belong to this run's evidence.
    """
    if downloaded.is_symlink() or not downloaded.is_dir():
        msg = f"Not a regular artifact directory: {downloaded}"
        raise ValueError(msg)
    triples = {target["triple"] for target in TARGETS}
    grouped: dict[tuple[str, int], list[Path]] = {}
    for item in sorted(downloaded.iterdir()):
        parts = item.name.rsplit("-", 2)
        parsed = None
        if len(parts) == _LEAF_PARTS:
            prefix, replica, leaf_attempt = parts
            if (
                prefix.startswith(f"repro-{kind}-")
                and prefix.removeprefix(f"repro-{kind}-") in triples
                and replica in ("1", "2")
                and leaf_attempt.isdigit()
                and str(int(leaf_attempt)) == leaf_attempt
                and 1 <= int(leaf_attempt) <= attempt
            ):
                parsed = (prefix.removeprefix(f"repro-{kind}-"), int(replica))
        if parsed is None or item.is_symlink() or not item.is_dir():
            msg = f"Unexpected artifact directory: {item.name}"
            raise ValueError(msg)
        grouped.setdefault(parsed, []).append(item)
    expected = {(target["triple"], replica) for target in TARGETS for replica in (1, 2)}
    if set(grouped) != expected:
        msg = (
            "Artifact slots mismatch. "
            f"Missing {sorted(expected - set(grouped))}, extra {sorted(set(grouped) - expected)}."
        )
        raise ValueError(msg)
    return grouped


class BuildObservation(TypedDict, closed=True):
    """Retained facts from one contributing native artifact upload."""

    replica: str
    environment: str
    paths: list[str]
    sha256: str
    size: int
    cargo: list[Artifact]


def _observe_build(leaf: Path, name: str) -> BuildObservation:
    return BuildObservation(
        replica=leaf.name,
        environment=(leaf / "environment.txt").read_text(encoding="utf-8"),
        paths=(leaf / "build-paths.txt").read_text(encoding="utf-8").splitlines(),
        sha256=_file_hash(leaf / name),
        size=(leaf / name).stat().st_size,
        cargo=release_sbom.observe(leaf / "cargo-build.jsonl"),
    )


def _check_build(
    observation: BuildObservation, subject: Executable, locked: LockedBuild, selection: BuildSelection
) -> bytes:
    identity = observation["environment"].splitlines()
    if (
        f"release: {locked.cargo_version}" not in identity
        or f"host: {subject.triple}" not in identity
        or not any(line.startswith("image: ") for line in identity)
        or f"Cargo.lock sha256: {locked.lock_digest}" not in identity
    ):
        msg = (
            f"The build environment does not match the pinned toolchain and native target for {subject.name}."
        )
        raise ValueError(msg)
    if (observation["sha256"], observation["size"]) != (subject.sha256, subject.size):
        msg = f"Independent builds differ for {subject.name}."
        raise ValueError(msg)
    if (
        f"Source materials sha256: {selection.materials.archive}" not in identity
        or f"Build recipe sha256: {selection.materials.recipe}" not in identity
    ):
        msg = f"The replica did not use the reviewed source materials and common recipe for {subject.name}."
        raise ValueError(msg)
    if selection.manifest_digest is not None and (
        f"Engine manifest sha256: {selection.manifest_digest}" not in identity
    ):
        msg = f"The publisher build did not observe the staged engine manifest for {subject.name}."
        raise ValueError(msg)
    return release_sbom.generate(
        observation["cargo"], observation["paths"][1], selection.version, subject, locked
    )


def _observed_bom(
    observations: list[BuildObservation], selection: BuildSelection, subject: Executable, locked: LockedBuild
) -> bytes:
    if not observations:
        msg = f"Missing reproduction observations for {subject.name}."
        raise ValueError(msg)
    pattern = re.compile(rf"repro-{selection.kind}-{re.escape(subject.triple)}-([12])-[1-9][0-9]*")
    names = {copy["replica"] for copy in observations}
    matches = [pattern.fullmatch(name) for name in names]
    if (
        len(names) != len(observations)
        or any(row is None for row in matches)
        or {row[1] for row in matches if row is not None} != {"1", "2"}
    ):
        msg = f"Independent replica observations are missing or invalid for {subject.name}."
        raise ValueError(msg)
    path_type = PureWindowsPath if subject.triple.endswith("-msvc") else PurePosixPath
    path_shapes = set()
    for copy in observations:
        paths = copy["paths"]
        if len(paths) != _BUILD_PATH_COUNT:
            msg = f"The build paths are missing for {subject.name}."
            raise ValueError(msg)
        source, output = map(path_type, paths)
        if (
            not source.is_absolute()
            or source.name != "tectrun"
            or output != source.with_name(subject.package + "-target")
        ):
            msg = f"The build paths do not use the common recipe layout for {subject.name}."
            raise ValueError(msg)
        path_shapes.add((len(os.fsencode(str(source))), len(os.fsencode(str(output)))))
    if subject.triple.endswith("-apple-darwin") and len(path_shapes) != 1:
        msg = f"The native Mach-O build path lengths differ for {subject.name}."
        raise ValueError(msg)
    boms = [_check_build(copy, subject, locked, selection) for copy in observations]
    if any(bom != boms[0] for bom in boms[1:]):
        msg = f"Independent Cargo inputs differ for {subject.name}."
        raise ValueError(msg)
    return boms[0]


@dataclass(frozen=True, slots=True)
class BuildMaterials:
    """Trusted material and recipe digests selected before compiling."""

    archive: str
    recipe: str

    @classmethod
    def load(cls, archive: Path) -> BuildMaterials:
        """Bind the exact compile materials to the reviewed checkout's recipe."""
        return cls(_file_hash(archive), recipe_digest(Path.cwd()))


@dataclass(frozen=True, slots=True)
class BuildSelection:
    """The release phase and version compiled on the selected targets."""

    kind: Kind
    version: str
    materials: BuildMaterials
    manifest_digest: str | None

    @classmethod
    def from_inputs(
        cls, kind: Kind, version: str, materials: BuildMaterials, manifest: bytes | None = None
    ) -> BuildSelection:
        """Tie publisher observations to the verified compile-time manifest."""
        if (kind == "builder") != (manifest is not None):
            msg = "Only publisher builds require the staged engine manifest."
            raise ValueError(msg)
        checksum = hashlib.sha256(manifest).hexdigest() if manifest is not None else None
        return cls(kind, version, materials, checksum)


def _compare_target(
    leaves: list[Path], target: Target, selection: BuildSelection, assets: Path, locked: LockedBuild
) -> str:
    name = asset_name(selection.kind, selection.version, target)
    expected_files = {name, "build-paths.txt", "cargo-build.jsonl", "environment.txt"}
    for leaf in leaves:
        _inventory(leaf, expected_files)
    staged = leaves[0]
    digest = _file_hash(staged / name)
    _reject_test_support(staged / name)
    subject = Executable(
        name, executable_name(selection.kind), target["triple"], digest, (staged / name).stat().st_size
    )
    observations = [_observe_build(leaf, name) for leaf in leaves]
    bom = _observed_bom(observations, selection, subject, locked)
    release_binary.verify(staged / name, target["system"], target["arch"])
    shutil.copyfile(staged / name, assets / name)
    if digest != _file_hash(assets / name):
        msg = f"Compared artifact changed during staging: {name}."
        raise ValueError(msg)
    (assets / f"{name}.cdx.json").write_bytes(bom)
    (assets / f"{name}.builds.json").write_bytes(canonical(observations))
    return digest


def compare(selection: BuildSelection, attempt: int, downloaded: Path, assets: Path) -> dict[str, str]:
    """Select bytes only after both native builds and their Cargo inputs match."""
    grouped = _candidates(selection.kind, attempt, downloaded)
    locked = LockedBuild.load(Path.cwd())
    hashes = {}
    for target in TARGETS:
        leaves = grouped[(target["triple"], 1)] + grouped[(target["triple"], 2)]
        name = asset_name(selection.kind, selection.version, target)
        hashes[name] = _compare_target(leaves, target, selection, assets, locked)
    return hashes


def _engine_manifest(version: str, revision: str, assets: Path, hashes: dict[str, str]) -> bytes:
    return canonical(
        {
            "engines": {
                name: {"sha256": digest, "size": (assets / name).stat().st_size}
                for name, digest in hashes.items()
            },
            "format": _FORMAT,
            "revision": _revision(revision),
            "version": stable_version(version),
        }
    )


def engine_stage(
    identity: ReleaseIdentity, attempt: int, downloaded: Path, source: Path, output: Path
) -> None:
    """Stage engines, their exact shared materials and the derived publisher input."""
    release_source.verify(source, identity.revision)
    assets = output / "assets"
    assets.mkdir(parents=True)
    materials = BuildMaterials.load(source)
    selection = BuildSelection.from_inputs("engine", stable_version(identity.version), materials)
    hashes = compare(selection, attempt, downloaded, assets)
    (output / _MANIFEST).write_bytes(_engine_manifest(identity.version, identity.revision, assets, hashes))
    shutil.copyfile(source, output / _MATERIALS)
    if BuildMaterials.load(output / _MATERIALS) != materials:
        msg = "Reviewed source materials changed while staging."
        raise ValueError(msg)


def _hash_kind(assets: Path, kind: Kind, version: str) -> dict[str, str]:
    names = {asset_name(kind, version, target) for target in TARGETS}
    return {name: _file_hash(assets / name) for name in names}


def _asset_files(executables: set[str]) -> set[str]:
    return executables | {name + suffix for name in executables for suffix in (".cdx.json", ".builds.json")}


def source_name(version: str) -> str:
    """Name the source archive corresponding to the candidate executables."""
    return f"tectrun-{version}-source.tar.gz"


def _candidate_inventory(assets: Path, identity: ReleaseIdentity) -> bytes:
    files = {
        path.name: {"sha256": _file_hash(path), "size": path.stat().st_size}
        for path in assets.iterdir()
        if path.name != "candidate.json"
    }
    executables = {
        asset_name(kind, identity.version, target): {
            "target": target["triple"],
            "sbom": asset_name(kind, identity.version, target) + ".cdx.json",
            "builds": asset_name(kind, identity.version, target) + ".builds.json",
        }
        for kind in ("engine", "builder")
        for target in TARGETS
    }
    return canonical(
        {
            "format": "tectrun-candidate-1",
            "revision": identity.revision,
            "version": identity.version,
            "source": source_name(identity.version),
            "publisher_manifest": _MANIFEST,
            "build_recipe_sha256": recipe_digest(Path.cwd()),
            "executables": executables,
            "files": files,
        }
    )


def _require_manifest(path: Path, expected: bytes) -> None:
    if path.is_symlink() or not path.is_file() or path.read_bytes() != expected:
        msg = f"Release metadata does not match the candidate assets: {path.name}."
        raise ValueError(msg)


def release_stage(
    identity: ReleaseIdentity, attempt: int, downloaded: Path, engine_stage: Path, output: Path
) -> None:
    """Combine the checked engine stage with independently reproduced publishers."""
    version, revision = stable_version(identity.version), identity.revision
    _inventory(engine_stage, {_MANIFEST, _MATERIALS}, directories=frozenset({"assets"}))
    source = engine_stage / _MATERIALS
    materials = BuildMaterials.load(source)
    engine_assets = engine_stage / "assets"
    engines = _hash_kind(engine_assets, "engine", version)
    _inventory(engine_assets, _asset_files(set(engines)))
    manifest = _engine_manifest(version, revision, engine_assets, engines)
    _require_manifest(engine_stage / _MANIFEST, manifest)
    assets = output / "assets"
    assets.mkdir(parents=True)
    for name in _asset_files(set(engines)):
        shutil.copyfile(engine_assets / name, assets / name)
    compare(BuildSelection.from_inputs("builder", version, materials, manifest), attempt, downloaded, assets)
    (assets / _MANIFEST).write_bytes(manifest)
    shutil.copyfile(source, assets / source_name(version))
    (assets / "candidate.json").write_bytes(_candidate_inventory(assets, identity))
    verify_stage(output, version, revision)


def verify_stage(directory: Path, version: str, revision: str) -> None:
    """Refuse any missing, extra or changed candidate before consuming it."""
    names = {
        asset_name(kind, stable_version(version), target)
        for kind in ("engine", "builder")
        for target in TARGETS
    }
    _inventory(directory, set(), directories=frozenset({"assets"}))
    assets = directory / "assets"
    source = assets / source_name(version)
    _inventory(assets, _asset_files(names) | {"candidate.json", _MANIFEST, source.name})
    engines = _hash_kind(assets, "engine", version)
    manifest = _engine_manifest(version, revision, assets, engines)
    _require_manifest(assets / _MANIFEST, manifest)
    _require_manifest(
        assets / "candidate.json", _candidate_inventory(assets, ReleaseIdentity(version, revision))
    )
    release_source.verify(source, revision)
    materials = BuildMaterials.load(source)
    locked = LockedBuild.load(Path.cwd())
    for kind in ("engine", "builder"):
        selection = BuildSelection.from_inputs(
            kind, version, materials, manifest if kind == "builder" else None
        )
        for target in TARGETS:
            name = asset_name(kind, version, target)
            binary = assets / name
            release_binary.verify(binary, target["system"], target["arch"])
            subject = Executable(
                name, executable_name(kind), target["triple"], _file_hash(binary), binary.stat().st_size
            )
            evidence = assets / f"{name}.builds.json"
            observations = cast("list[BuildObservation]", json.loads(evidence.read_bytes()))
            _require_manifest(evidence, canonical(observations))
            expected = _observed_bom(observations, selection, subject, locked)
            sbom = assets / f"{name}.cdx.json"
            if sbom.read_bytes() != expected:
                msg = f"SBOM does not match the independent Cargo observations: {sbom.name}."
                raise ValueError(msg)


def rebuild_comparison(version: str, triple: str, candidates: Path, rebuilt: Path) -> tuple[bytes, bool]:
    """Compare the two detached outputs to the matching independent candidate assets."""
    target = next((target for target in TARGETS if target["triple"] == triple), None)
    if target is None:
        msg = f"No candidate target matches {triple}."
        raise ValueError(msg)
    comparisons = {}
    for kind in ("engine", "builder"):
        name = asset_name(kind, stable_version(version), target)
        candidate = candidates / name
        suffix = ".exe" if target["system"] == "windows" else ""
        replacement = rebuilt / (executable_name(kind) + suffix)
        release_binary.verify(candidate, target["system"], target["arch"])
        release_binary.verify(replacement, target["system"], target["arch"])
        candidate_bytes = {"size": candidate.stat().st_size, "sha256": _file_hash(candidate)}
        rebuilt_bytes = {"size": replacement.stat().st_size, "sha256": _file_hash(replacement)}
        comparisons[name] = {
            "candidate": candidate_bytes,
            "rebuilt": rebuilt_bytes,
            "byte_identical": rebuilt_bytes == candidate_bytes,
        }
    report = canonical({"target": triple, "binaries": comparisons})
    return report, all(result["byte_identical"] is True for result in comparisons.values())


def configuration(version: str) -> None:
    """Emit one release version and the explicit independent native build matrix."""
    selected = stable_version(Path("VERSION").read_text(encoding="utf-8").removesuffix("\n"))
    if version and stable_version(version) != selected:
        msg = "The tagged release version differs from VERSION."
        raise ValueError(msg)
    rust = tomllib.loads(Path("rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]["channel"]
    channel = stable_version(rust)
    targets = {"include": [{**target, "replica": replica} for target in TARGETS for replica in (1, 2)]}
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8", newline="\n") as output:
        output.write(f"version={selected}\n")
        output.write(f"rust_channel={channel}\n")
        output.write(f"targets={json.dumps(targets, separators=(',', ':'))}\n")
        current_macos = tuple(
            {**target, "runner": "macos-26-intel" if target["arch"] == "x86_64" else "macos-26"}
            for target in TARGETS
            if target["system"] == "macos"
        )
        smoke_targets = {"include": (*TARGETS, *current_macos)}
        output.write(f"smoke_targets={json.dumps(smoke_targets, separators=(',', ':'))}\n")


def main() -> None:
    """Run one release build boundary check."""
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="check", required=True)
    sub.add_parser("configuration").add_argument("version")
    engines = sub.add_parser("engines")
    bundle = sub.add_parser("bundle")
    verification = sub.add_parser("verify")
    rebuild = sub.add_parser("compare-rebuild")
    rebuild.add_argument("version")
    rebuild.add_argument("triple")
    rebuild.add_argument("candidates", type=Path)
    rebuild.add_argument("rebuilt", type=Path)
    for command in (engines, bundle, verification):
        command.add_argument("version")
        command.add_argument("revision")
    for command in (engines, bundle):
        command.add_argument("attempt", type=int)
        command.add_argument("downloaded", type=Path)
    engines.add_argument("source", type=Path)
    engines.add_argument("output", type=Path)
    bundle.add_argument("engines", type=Path)
    bundle.add_argument("output", type=Path)
    verification.add_argument("directory", type=Path)
    args = parser.parse_args()
    match args.check:
        case "configuration":
            configuration(args.version)
        case "engines":
            engine_stage(
                ReleaseIdentity(args.version, args.revision),
                args.attempt,
                args.downloaded,
                args.source,
                args.output,
            )
        case "bundle":
            release_stage(
                ReleaseIdentity(args.version, args.revision),
                args.attempt,
                args.downloaded,
                args.engines,
                args.output,
            )
        case "verify":
            verify_stage(args.directory, args.version, args.revision)
        case "compare-rebuild":
            report, matched = rebuild_comparison(args.version, args.triple, args.candidates, args.rebuilt)
            sys.stdout.buffer.write(report)
            if not matched:
                msg = f"A detached executable differs from its native candidate for {args.triple}."
                raise ValueError(msg)
        case _:
            parser.error("Unknown release build check.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from error
