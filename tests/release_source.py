# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Package and rehearse the corresponding source of a native candidate."""

import argparse
import gzip
import hashlib
import io
import json
import os
import shutil
import sys
import tarfile
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

from tests.release_recipe import INPUTS, SOURCE_ROOT, Build, build_workspace, compile_binary, digest
from tests.release_sbom import LockedBuild
from tests.tectrun_fixture import require, run_argv

_VENDOR_CONFIG = """[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "release-inputs/vendor"
"""


def _entry(name: str, content: bytes, epoch: int) -> tuple[tarfile.TarInfo, io.BytesIO]:
    header = tarfile.TarInfo(name)
    header.size = len(content)
    header.mtime = epoch
    return header, io.BytesIO(content)


def _vendor_entry(header: tarfile.TarInfo, epoch: int) -> tarfile.TarInfo:
    return header.replace(uid=0, gid=0, uname="", gname="", mtime=epoch, deep=False)


def _source_epoch(revision: str) -> int:
    result = run_argv(["git", "show", "-s", "--format=%ct", revision])
    require(result)
    return int(result.stdout)


def _tracked_archive(revision: str) -> bytes:
    result = run_argv(
        [
            "git",
            "-c",
            "tar.umask=0002",
            "archive",
            "--format=tar",
            f"--prefix={SOURCE_ROOT}/",
            revision,
        ]
    )
    require(result)
    return result.stdout


def _generated_inputs(epoch: int) -> dict[str, bytes]:
    return {
        f"{SOURCE_ROOT}/.cargo/vendor.toml": _VENDOR_CONFIG.encode(),
        f"{SOURCE_ROOT}/{INPUTS}/source-date-epoch": f"{epoch}\n".encode(),
    }


def package(revision: str, output: Path) -> None:
    """Archive the exact tracked source and locked crate materials before building either binary."""
    epoch = _source_epoch(revision)
    with tempfile.TemporaryDirectory(prefix="tectrun-source-") as directory:
        root = Path(directory)
        git_archive = root / "git.tar"
        git_archive.write_bytes(_tracked_archive(revision))
        checkout = root / "checkout"
        with tarfile.open(git_archive) as archive:
            archive.extractall(checkout, filter="data")
        source = checkout / SOURCE_ROOT
        # The Cargo executable is selected by the archived rust-toolchain.toml.
        # Vendoring from this detached source also verifies the delivered lockfile.
        toolchain = LockedBuild.load(source).cargo_version
        require(
            run_argv(
                ["cargo", "vendor", "--locked", "--versioned-dirs", str(root / "vendor")],
                cwd=source,
                env=os.environ | {"RUSTUP_TOOLCHAIN": toolchain},
                seconds=600,
            )
        )
        with tarfile.open(git_archive, "a") as archive:
            for name, content in _generated_inputs(epoch).items():
                archive.addfile(*_entry(name, content, epoch))
            archive.add(
                root / "vendor",
                f"{SOURCE_ROOT}/{INPUTS}/vendor",
                filter=lambda header: _vendor_entry(header, epoch),
            )
        with (
            git_archive.open("rb") as source_file,
            output.open("xb") as file,
            gzip.GzipFile(filename="", fileobj=file, mode="wb", mtime=0) as compressed,
        ):
            while block := source_file.read(1024 * 1024):
                compressed.write(block)


def _describe(archive: tarfile.TarFile, member: tarfile.TarInfo) -> tuple[bytes, int, str]:
    if member.isfile():
        file = archive.extractfile(member)
        if file is None:
            msg = f"Missing source archive member contents: {member.name}."
            raise ValueError(msg)
        digest = hashlib.sha256()
        with file:
            while block := file.read(65536):
                digest.update(block)
        content = digest.hexdigest()
    else:
        content = member.linkname
    return member.type, member.mode & 0o777, content


@dataclass(slots=True)
class VendorObservation:
    """Compare Cargo's per-crate inventory with the source files in the archive."""

    locked: dict[str, str]
    declared: dict[str, dict[str, str]] = field(default_factory=dict)
    observed: dict[str, dict[str, str]] = field(default_factory=dict)

    def member(self, source: tarfile.TarFile, member: tarfile.TarInfo, relative: str) -> None:
        """Observe one vendored file or crate checksum manifest."""
        crate, _, path = relative.partition("/")
        if (
            crate not in self.locked
            or not (member.isdir() or member.isfile())
            or any(part in ("", ".", "..") for part in member.name.split("/"))
        ):
            msg = f"Invalid vendored source member: {member.name}."
            raise ValueError(msg)
        if member.isdir():
            return
        if path != ".cargo-checksum.json":
            self.observed.setdefault(crate, {})[path] = _describe(source, member)[2]
            return
        file = source.extractfile(member)
        if file is None:
            msg = f"Missing vendored crate checksum: {member.name}."
            raise ValueError(msg)
        with file:
            metadata = json.load(file)
        if metadata["package"] != self.locked[crate] or not metadata["files"]:
            msg = f"The vendored crate checksum differs from the locked input: {member.name}."
            raise ValueError(msg)
        self.declared[crate] = metadata["files"]

    def verify(self) -> None:
        """Require complete crate coverage and exact correspondence with the checksums."""
        if missing := self.locked.keys() - self.declared.keys():
            msg = f"The corresponding source archive is missing vendored crates {sorted(missing)}."
            raise ValueError(msg)
        for crate, expected in self.declared.items():
            if self.observed.get(crate) != expected:
                msg = f"Vendored files do not match the crate checksum for {crate}."
                raise ValueError(msg)


def verify(archive: Path, revision: str) -> None:
    """Bind the archive to the reviewed tracked tree, lockfile and source epoch."""
    epoch = _source_epoch(revision)
    with tarfile.open(fileobj=io.BytesIO(_tracked_archive(revision))) as tracked:
        expected = {member.name: _describe(tracked, member) for member in tracked}
    generated = _generated_inputs(epoch)
    if expected.keys() & generated.keys():
        msg = "Generated release inputs overlap the tracked source."
        raise ValueError(msg)
    expected.update(
        {
            name: (tarfile.REGTYPE, 0o644, hashlib.sha256(contents).hexdigest())
            for name, contents in generated.items()
        }
    )
    vendored = f"{SOURCE_ROOT}/{INPUTS}/vendor"
    vendor = VendorObservation(
        {
            f"{name}-{version}": checksum
            for (name, version, origin), checksum in LockedBuild.load(Path.cwd()).packages.items()
            if origin != "workspace"
        }
    )
    seen: set[str] = set()
    with tarfile.open(archive, "r|gz") as source:
        for member in source:
            name = member.name
            if name in seen:
                msg = f"Duplicate member in the corresponding source: {name}."
                raise ValueError(msg)
            seen.add(name)
            if name == vendored and member.isdir():
                continue
            if name.startswith(vendored + "/"):
                vendor.member(source, member, name.removeprefix(vendored + "/"))
                continue
            if _describe(source, member) != expected.pop(name, None):
                msg = f"Packaged source does not match the reviewed input: {name}."
                raise ValueError(msg)
    if expected or vendored not in seen:
        msg = f"The corresponding source archive is missing tracked or generated members {sorted(expected)}."
        raise ValueError(msg)
    vendor.verify()


def rebuild(
    archive: Path, engine_manifest: Path, target: str, output: Path, *, image: str | None = None
) -> None:
    """Build both binaries offline from the distributed inputs and common native recipe."""
    with build_workspace(archive, target) as materials:
        root = materials.work / "results"
        root.mkdir()
        for name in ("LICENSE", "PROJECT-NOTICE.md"):
            if not (materials.root / name).is_file():
                msg = f"The source package is missing {name}."
                raise ValueError(msg)
        builds = (Build(target, "tectrun-engine"), Build(target, "tectrun", engine_manifest))
        for build in builds:
            compile_binary(materials, build, root / build.executable, image=image)
        output.mkdir()
        for build in builds:
            shutil.copyfile(root / build.executable / build.filename, output / build.filename)
            (output / build.filename).chmod(0o755)


def main() -> None:
    """Prepare or rebuild release source materials."""
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    prepare = commands.add_parser("prepare")
    prepare.add_argument("revision")
    prepare.add_argument("archive", type=Path)
    rebuild_command = commands.add_parser("rebuild")
    rebuild_command.add_argument("archive", type=Path)
    rebuild_command.add_argument("engine_manifest", type=Path)
    rebuild_command.add_argument("target")
    rebuild_command.add_argument("output", type=Path)
    rebuild_command.add_argument("--image", help="Native Linux toolchain image ID from the build receipt.")
    args = parser.parse_args()
    if args.command == "prepare":
        package(args.revision, args.archive)
        sys.stdout.write(digest(args.archive) + "\n")
    else:
        rebuild(args.archive, args.engine_manifest, args.target, args.output, image=args.image)


if __name__ == "__main__":
    main()
