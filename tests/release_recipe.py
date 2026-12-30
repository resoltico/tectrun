# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Run the same offline Cargo recipe for native replicas and detached rebuilds."""

import argparse
import hashlib
import json
import os
import shutil
import sys
import tarfile
import tempfile
import tomllib
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path, PurePath, PurePosixPath
from typing import TYPE_CHECKING

from tests.tectrun_fixture import require, run_argv

if TYPE_CHECKING:
    from collections.abc import Generator

SOURCE_ROOT = "tectrun"
INPUTS = "release-inputs"
_PUBLISHER_MANIFEST = "TECTRUN_BUILDER_RELEASE_JSON"


def digest(path: Path) -> str:
    """Identify exact release material bytes."""
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def recipe_digest(root: Path) -> str:
    """Identify the reviewed recipe present in the source materials."""
    return digest(root / "tests/release_recipe.py")


def _isolated_environment() -> dict[str, str]:
    internal = {"MACOSX_DEPLOYMENT_TARGET", "RUSTFLAGS", "RUSTC", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"}
    return {
        key: value
        for key, value in os.environ.items()
        if not key.startswith("CARGO_") and key not in internal and key != _PUBLISHER_MANIFEST
    }


@dataclass(frozen=True, slots=True)
class Build:
    """One native executable and its optional reviewed publisher input."""

    target: str
    executable: str
    manifest: Path | None = None

    def __post_init__(self) -> None:
        """Reject a publisher setup without its reviewed input."""
        if self.executable not in ("tectrun-engine", "tectrun") or (
            (self.executable == "tectrun") != (self.manifest is not None)
        ):
            msg = "Only the publisher requires an engine manifest."
            raise ValueError(msg)

    @property
    def filename(self) -> str:
        """Return the Cargo binary filename for the selected target."""
        return self.executable + (".exe" if self.target.endswith("-msvc") else "")


@dataclass(frozen=True, slots=True)
class Materials:
    """A fresh extraction of the exact reviewed source archive."""

    archive_sha256: str
    work: Path
    root: Path
    channel: str
    epoch: str

    @classmethod
    def unpack(
        cls, archive: Path, work: Path, target: str, *, expected_sha256: str | None = None
    ) -> Materials:
        """Extract the archive into a previously nonexistent build workspace."""
        checksum = digest(archive)
        if expected_sha256 is not None and checksum != expected_sha256:
            msg = "The source materials do not match the reviewed SHA-256."
            raise ValueError(msg)
        work.mkdir()
        work = work.resolve()
        with tarfile.open(archive, "r:gz") as source:
            source.extractall(work, filter="data")
        if digest(archive) != checksum:
            msg = "The source materials changed during extraction."
            raise ValueError(msg)
        root = work / SOURCE_ROOT
        pins = tomllib.loads((root / "rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]
        if target not in pins["targets"]:
            msg = f"The release materials do not support target {target}."
            raise ValueError(msg)
        epoch = (root / INPUTS / "source-date-epoch").read_text(encoding="utf-8").strip()
        if not epoch.isascii() or not epoch.isdigit():
            msg = "The archive does not contain a valid source epoch."
            raise ValueError(msg)
        return cls(checksum, work, root, pins["channel"], epoch)

    def verify_recipe(self) -> str:
        """Check that the code orchestrating Cargo is the reviewed archived recipe."""
        expected = recipe_digest(self.root)
        if expected != digest(Path(__file__)):
            msg = "The running build recipe differs from the archived recipe."
            raise ValueError(msg)
        return expected


@contextmanager
def build_workspace(
    archive: Path, target: str, *, expected_sha256: str | None = None
) -> Generator[Materials]:
    """Allocate and extract the same private path layout for both build entry points."""
    base = "/private/tmp" if target.endswith("-apple-darwin") else None
    with tempfile.TemporaryDirectory(prefix="tectrun-build-", dir=base) as directory:
        yield Materials.unpack(archive, Path(directory) / "work", target, expected_sha256=expected_sha256)


@dataclass(frozen=True, slots=True)
class Backend:
    """Translate paths and launch commands in the selected native environment."""

    work: Path
    image: str | None

    def path(self, path: Path) -> PurePath:
        """Use the mount-relative path for a native Linux container."""
        return PurePosixPath("/work", *path.relative_to(self.work).parts) if self.image is not None else path

    def prefix(self, root: Path, env: dict[str, str]) -> list[str]:
        """Run the same recipe inside a pinned Linux toolchain image when selected."""
        if self.image is None:
            return []
        if sys.platform == "win32":
            msg = "The native Linux build container requires a POSIX host."
            raise ValueError(msg)
        arguments = [
            "docker",
            "run",
            "--rm",
            "--network",
            "none",
            "--user",
            f"{os.getuid()}:{os.getgid()}",
            "--mount",
            f"type=bind,source={self.work},target=/work",
            "--workdir",
            str(self.path(root)),
        ]
        for key, value in env.items():
            arguments.extend(("--env", f"{key}={value}"))
        return [*arguments, self.image]


def _cargo_environment(
    materials: Materials, build: Build, backend: Backend, compile_dir: Path
) -> dict[str, str]:
    env = {
        "CARGO_TARGET_DIR": str(backend.path(compile_dir)),
        "CARGO_HOME": str(backend.path(materials.work / f"{build.executable}-cargo")),
        "CARGO_INCREMENTAL": "0",
        "RUSTUP_TOOLCHAIN": materials.channel,
        "SOURCE_DATE_EPOCH": materials.epoch,
    }
    scratch = materials.work / f"{build.executable}-tmp"
    scratch.mkdir()
    temp = str(backend.path(scratch))
    env.update(TMPDIR=temp, TEMP=temp, TMP=temp)
    if build.manifest is not None:
        staged = materials.work / "publisher-engines.json"
        shutil.copyfile(build.manifest, staged)
        env[_PUBLISHER_MANIFEST] = str(backend.path(staged))
    return env


def _cargo_command(build: Build, source: PurePath, output: PurePath) -> list[str]:
    flags = [f"--remap-path-prefix={source}=/tectrun", f"--remap-path-prefix={output}=/tectrun-target"]
    if build.target.endswith("-apple-darwin"):
        flags.extend(("-C", "link-arg=-Wl,-reproducible"))
    return [
        "cargo",
        "--config",
        ".cargo/vendor.toml",
        "--config",
        f"target.{build.target}.rustflags={json.dumps(flags)}",
        "build",
        "--frozen",
        "--release",
        "--no-default-features",
        "--target",
        build.target,
        "--package",
        build.executable,
        "--bin",
        build.executable,
        "--message-format",
        "json-render-diagnostics",
    ]


def compile_binary(
    materials: Materials,
    build: Build,
    directory: Path,
    *,
    filename: str | None = None,
    image: str | None = None,
) -> None:
    """Compile and record the selected binary, its exact inputs and Cargo observations."""
    recipe = materials.verify_recipe()
    compile_dir = materials.work / f"{build.executable}-target"
    compile_dir.mkdir()
    backend = Backend(materials.work, image)
    cargo_env = _cargo_environment(materials, build, backend, compile_dir)
    env = _isolated_environment()
    prefix = backend.prefix(materials.root, cargo_env)
    if image is None:
        env.update(cargo_env)

    def invoke(arguments: list[str], seconds: int) -> bytes:
        result = run_argv([*prefix, *arguments], cwd=materials.root, env=env, seconds=seconds)
        require(result)
        return result.stdout

    rust = invoke(["rustc", "-vV"], 30).decode()
    cargo = invoke(["cargo", "--version"], 30).decode()
    if (
        f"host: {build.target}" not in rust.splitlines()
        or f"release: {materials.channel}" not in rust.splitlines()
    ):
        msg = f"The native compiler does not match {build.target} Rust {materials.channel}."
        raise ValueError(msg)
    source, output = backend.path(materials.root), backend.path(compile_dir)
    result = invoke(_cargo_command(build, source, output), 900)
    directory.mkdir(exist_ok=True)
    (directory / "build-paths.txt").write_text(f"{source}\n{output}\n", encoding="utf-8")
    (directory / "cargo-build.jsonl").write_bytes(result)
    facts = [
        f"Source materials sha256: {materials.archive_sha256}",
        f"Build recipe sha256: {recipe}",
        f"Cargo.lock sha256: {digest(materials.root / 'Cargo.lock')}",
        f"Source epoch: {materials.epoch}",
        rust.strip(),
        cargo.strip(),
    ]
    if build.manifest is not None:
        facts.append(f"Engine manifest sha256: {digest(materials.work / 'publisher-engines.json')}")
    (directory / f"{build.executable}.inputs.txt").write_text("\n".join(facts) + "\n", encoding="utf-8")
    artifact = directory / (filename or build.filename)
    shutil.copyfile(compile_dir / build.target / "release" / build.filename, artifact)
    artifact.chmod(0o755)


def main() -> None:
    """Build one independent native replica from a verified archive."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("sha256")
    parser.add_argument("target")
    parser.add_argument("executable", choices=("tectrun-engine", "tectrun"))
    parser.add_argument("filename")
    parser.add_argument("output", type=Path)
    parser.add_argument("--engine-manifest", type=Path)
    parser.add_argument("--image")
    args = parser.parse_args()
    with build_workspace(args.archive, args.target, expected_sha256=args.sha256) as materials:
        build = Build(args.target, args.executable, args.engine_manifest)
        compile_binary(materials, build, args.output, filename=args.filename, image=args.image)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        sys.exit(str(error))
