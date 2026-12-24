# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Compare independent builds and bind the chosen release assets to their engine manifest."""

import argparse
import hashlib
import json
import os
import re
import shutil
import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import Literal, TypedDict

from tests.release_qualification import stable_version

_FORMAT = "tectrun-engine-digests-1"
_FAULT_MARKER = b"TECTRUN_FAULT"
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


def _canonical(value: object) -> bytes:
    return (json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")) + "\n").encode(
        "utf-8"
    )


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


def _reject_fault_support(path: Path) -> None:
    # The binary is already bounded by the compiler's artefact output; scanning
    # in blocks avoids retaining it. Retain the overlap for split marker bytes.
    tail = b""
    with path.open("rb") as file:
        while block := file.read(65536):
            window = tail + block
            if _FAULT_MARKER in window:
                msg = f"Release binary contains fault-injection support: {path.name}."
                raise ValueError(msg)
            tail = window[-(len(_FAULT_MARKER) - 1) :]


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


def compare(kind: Kind, version: str, attempt: int, downloaded: Path, assets: Path) -> dict[str, str]:
    """Select bytes only after every independently built copy matches.

    Copies may come from different run attempts after re-running failed
    jobs; every candidate for a target must be byte-identical, so mixing
    attempts cannot silently supersede a divergent build.
    """
    grouped = _candidates(kind, attempt, downloaded)
    hashes = {}
    for target in TARGETS:
        name = asset_name(kind, version, target)
        leaves = grouped[(target["triple"], 1)] + grouped[(target["triple"], 2)]
        paths = None
        digest = None
        for leaf in leaves:
            _inventory(leaf, {name, "build-paths.txt"})
            leaf_paths = (leaf / "build-paths.txt").read_bytes()
            if len(leaf_paths.splitlines()) != _BUILD_PATH_COUNT:
                msg = f"Independent build paths differ or are invalid for {name}."
                raise ValueError(msg)
            if paths is None:
                paths = leaf_paths
            elif leaf_paths != paths:
                msg = f"Independent build paths differ or are invalid for {name}."
                raise ValueError(msg)
            leaf_digest = _file_hash(leaf / name)
            if digest is None:
                digest = leaf_digest
            elif leaf_digest != digest:
                msg = f"Independent builds differ for {name}."
                raise ValueError(msg)
        if digest is None:
            msg = f"No independent builds found for {name}."
            raise ValueError(msg)
        staged = grouped[(target["triple"], 1)][-1]
        _reject_fault_support(staged / name)
        shutil.copyfile(staged / name, assets / name)
        if digest != _file_hash(assets / name):
            msg = f"Compared artifact changed during staging: {name}."
            raise ValueError(msg)
        hashes[name] = digest
    return hashes


def _engine_manifest(version: str, revision: str, hashes: dict[str, str]) -> bytes:
    return _canonical(
        {
            "engines": hashes,
            "format": _FORMAT,
            "revision": _revision(revision),
            "version": stable_version(version),
        }
    )


def engine_stage(version: str, revision: str, attempt: int, downloaded: Path, output: Path) -> None:
    """Stage the six engines and the exact compile-time JSON for the publisher jobs."""
    assets = output / "assets"
    assets.mkdir(parents=True)
    hashes = compare("engine", stable_version(version), attempt, downloaded, assets)
    (output / "engines.json").write_bytes(_engine_manifest(version, revision, hashes))


def _hash_kind(assets: Path, kind: Kind, version: str) -> dict[str, str]:
    names = {asset_name(kind, version, target) for target in TARGETS}
    return {name: _file_hash(assets / name) for name in names}


def _require_manifest(path: Path, expected: bytes) -> None:
    if path.is_symlink() or not path.is_file() or path.read_bytes() != expected:
        msg = f"Release metadata does not match the candidate assets: {path.name}."
        raise ValueError(msg)


def release_stage(
    identity: ReleaseIdentity, attempt: int, downloaded: Path, engine_stage: Path, output: Path
) -> None:
    """Combine the checked engine stage with independently reproduced publishers."""
    version, revision = stable_version(identity.version), identity.revision
    _inventory(engine_stage, {"engines.json"}, directories=frozenset({"assets"}))
    engine_assets = engine_stage / "assets"
    engines = _hash_kind(engine_assets, "engine", version)
    _inventory(engine_assets, set(engines))
    manifest = _engine_manifest(version, revision, engines)
    _require_manifest(engine_stage / "engines.json", manifest)
    assets = output / "assets"
    assets.mkdir(parents=True)
    for name in engines:
        shutil.copyfile(engine_assets / name, assets / name)
    builders = compare("builder", version, attempt, downloaded, assets)
    (output / "engines.json").write_bytes(manifest)
    (output / "hashes.json").write_bytes(_canonical(engines | builders))
    verify_stage(output, version, revision)


def verify_stage(directory: Path, version: str, revision: str) -> None:
    """Refuse any missing, extra or changed candidate before consuming it."""
    names = {
        asset_name(kind, stable_version(version), target)
        for kind in ("engine", "builder")
        for target in TARGETS
    }
    _inventory(directory, {"engines.json", "hashes.json"}, directories=frozenset({"assets"}))
    assets = directory / "assets"
    _inventory(assets, names)
    engines = _hash_kind(assets, "engine", version)
    _require_manifest(directory / "engines.json", _engine_manifest(version, revision, engines))
    _require_manifest(directory / "hashes.json", _canonical(engines | _hash_kind(assets, "builder", version)))


def _version_from_source() -> str:
    builder = Path("crates/builder-cli/src/builder.rs").read_text(encoding="utf-8")
    declarations = re.findall(r'^const DEV_VERSION: &str = "([^"\r\n]+)";$', builder, flags=re.MULTILINE)
    if len(declarations) != 1:
        msg = "Expected one declared publisher DEV_VERSION when qualifying an untagged commit."
        raise ValueError(msg)
    return stable_version(declarations[0])


def configuration(version: str) -> None:
    """Emit one release version and the explicit independent native build matrix."""
    selected = stable_version(version) if version else _version_from_source()
    rust = tomllib.loads(Path("rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]["channel"]
    channel = stable_version(rust)
    targets = {"include": [{**target, "replica": replica} for target in TARGETS for replica in (1, 2)]}
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8", newline="\n") as output:
        output.write(f"version={selected}\n")
        output.write(f"rust_channel={channel}\n")
        output.write(f"targets={json.dumps(targets, separators=(',', ':'))}\n")


def main() -> None:
    """Run one release build boundary check."""
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="check", required=True)
    sub.add_parser("configuration").add_argument("version")
    engines = sub.add_parser("engines")
    bundle = sub.add_parser("bundle")
    verification = sub.add_parser("verify")
    for command in (engines, bundle, verification):
        command.add_argument("version")
        command.add_argument("revision")
    for command in (engines, bundle):
        command.add_argument("attempt", type=int)
        command.add_argument("downloaded", type=Path)
    engines.add_argument("output", type=Path)
    bundle.add_argument("engines", type=Path)
    bundle.add_argument("output", type=Path)
    verification.add_argument("directory", type=Path)
    args = parser.parse_args()
    match args.check:
        case "configuration":
            configuration(args.version)
        case "engines":
            engine_stage(args.version, args.revision, args.attempt, args.downloaded, args.output)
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
        case _:
            parser.error("Unknown release build check.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from error
