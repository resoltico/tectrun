# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Inventory a release executable from the Cargo invocation that produced it."""

import hashlib
import json
import re
import tomllib
from dataclasses import dataclass
from pathlib import Path, PurePosixPath, PureWindowsPath
from typing import TypedDict

_REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
_PACKAGE = re.compile(r"(?P<origin>[^#]+)#(?P<name>[A-Za-z0-9_-]+)@(?P<version>[^#@]+)")


class Component(TypedDict, closed=True):
    """One Cargo package compiled with one feature set and artifact role."""

    name: str
    version: str
    source: str
    checksum: str
    role: str
    features: tuple[str, ...]


class Artifact(TypedDict, closed=True):
    """Fields from the pinned Cargo compiler-artifact message."""

    package_id: str
    target: dict[str, list[str]]
    filenames: list[str]
    executable: str | None
    features: list[str]


def canonical(value: object) -> bytes:
    """Encode the release evidence in the shared canonical JSON form."""
    return (json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")) + "\n").encode(
        "utf-8"
    )


@dataclass(frozen=True, slots=True)
class LockedBuild:
    """Source resolution and producer pinned by the checkout."""

    packages: dict[tuple[str, str, str], str]
    lock_digest: str
    cargo_version: str

    @classmethod
    def load(cls, root: Path) -> LockedBuild:
        """Read the exact lockfile and Cargo version used at build time."""
        lock = (root / "Cargo.lock").read_bytes()
        packages = {
            (row["name"], row["version"], row.get("source", "workspace")): row.get("checksum", "")
            for row in tomllib.loads(lock.decode("utf-8"))["package"]
        }
        cargo_version = tomllib.loads((root / "rust-toolchain.toml").read_text(encoding="utf-8"))[
            "toolchain"
        ]["channel"]
        return cls(packages, hashlib.sha256(lock).hexdigest(), cargo_version)

    def component(self, artifact: Artifact, role: str) -> Component:
        """Resolve an observed compiler artifact against the locked source."""
        package = _PACKAGE.fullmatch(artifact["package_id"])
        if package is None:
            msg = f"Unsupported Cargo package ID: {artifact['package_id']}"
            raise ValueError(msg)
        origin, name, version = package.group("origin", "name", "version")
        source = "workspace" if origin.startswith("path+file:") else origin
        entry = name, version, source
        if entry not in self.packages or source not in ("workspace", _REGISTRY):
            msg = f"The Cargo invocation used a package outside the release lockfile: {entry}."
            raise ValueError(msg)
        return Component(
            name=name,
            version=version,
            source=source,
            checksum=self.packages[entry],
            role=role,
            features=tuple(sorted(artifact["features"])),
        )


@dataclass(frozen=True, slots=True)
class Executable:
    """Artifact subject shared by the build and verification boundaries."""

    name: str
    package: str
    triple: str
    sha256: str
    size: int

    def properties(self, locked: LockedBuild) -> list[dict[str, str]]:
        """Bind package selection, target and producer to the final executable."""
        return [
            {"name": "tectrun:cargo-package", "value": self.package},
            {"name": "tectrun:cargo-target", "value": self.triple},
            {"name": "tectrun:cargo-lock-sha256", "value": locked.lock_digest},
            {"name": "tectrun:executable-size", "value": str(self.size)},
        ]

    def component(self, version: str) -> dict[str, object]:
        """Identify the exact executable as the BOM's subject."""
        return {
            "type": "application",
            "name": self.name,
            "version": version,
            "hashes": [{"alg": "SHA-256", "content": self.sha256}],
        }


def observe(log: Path) -> list[Artifact]:
    """Retain the Cargo fields that establish packages, features and artifact roles."""
    artifacts = []
    finished = False
    with log.open(encoding="utf-8") as file:
        for line in file:
            item = json.loads(line)
            if finished:
                msg = "Cargo reported data after the build finished."
                raise ValueError(msg)
            match item["reason"]:
                case "build-finished":
                    finished = item["success"] is True
                case "compiler-artifact":
                    artifacts.append(
                        Artifact(
                            package_id=item["package_id"],
                            target={"kind": item["target"]["kind"]},
                            filenames=item["filenames"],
                            executable=item["executable"],
                            features=item["features"],
                        )
                    )
                case _:
                    continue
    if not finished:
        msg = "The Cargo transcript did not report a successful build."
        raise ValueError(msg)
    return artifacts


def _components(
    artifacts: list[Artifact], compile_dir: str, subject: Executable, locked: LockedBuild
) -> list[Component]:
    path = PureWindowsPath if subject.triple.endswith("-msvc") else PurePosixPath
    target = path(compile_dir) / subject.triple / "release"
    expected = target / (subject.package + (".exe" if subject.triple.endswith("-msvc") else ""))
    components: dict[bytes, Component] = {}
    executable = None
    for artifact in artifacts:
        kind = artifact["target"]["kind"]
        if kind == ["bin"]:
            actual = path(artifact["executable"] or "")
            if actual != expected or executable is not None:
                msg = f"The Cargo build produced an unexpected executable: {actual}."
                raise ValueError(msg)
            executable = locked.component(artifact, "subject")
            if executable["name"] != subject.package or executable["features"]:
                msg = f"The Cargo executable has the wrong package or features: {executable}."
                raise ValueError(msg)
            continue
        if not artifact["filenames"]:
            msg = f"The Cargo artifact has no file observations: {artifact['package_id']}."
            raise ValueError(msg)
        target_library = kind not in (["custom-build"], ["proc-macro"]) and all(
            path(filename).is_relative_to(target) for filename in artifact["filenames"]
        )
        component = locked.component(artifact, "target-library" if target_library else "build-input")
        components[canonical(component)] = component
    if executable is None or not any(row["role"] == "target-library" for row in components.values()):
        msg = f"The Cargo transcript is incomplete for {subject.name}."
        raise ValueError(msg)
    return [components[key] for key in sorted(components)]


def _bom_component(row: Component) -> dict[str, object]:
    result: dict[str, object] = {
        "type": "library",
        "name": row["name"],
        "version": row["version"],
        "properties": [
            {"name": "tectrun:cargo-role", "value": row["role"]},
            {"name": "tectrun:cargo-features", "value": ",".join(row["features"])},
            {"name": "tectrun:cargo-source", "value": row["source"]},
        ],
    }
    if row["source"] == _REGISTRY:
        result["purl"] = f"pkg:cargo/{row['name']}@{row['version']}"
        result["hashes"] = [{"alg": "SHA-256", "content": row["checksum"]}]
    return result


def generate(
    artifacts: list[Artifact], compile_dir: str, version: str, subject: Executable, locked: LockedBuild
) -> bytes:
    """Create the per-executable CycloneDX SBOM from the exact Cargo artifact stream."""
    return canonical(
        {
            "bomFormat": "CycloneDX",
            "specVersion": "1.6",
            "version": 1,
            "metadata": {
                "tools": {
                    "components": [{"type": "application", "name": "Cargo", "version": locked.cargo_version}]
                },
                "component": subject.component(version),
                "properties": subject.properties(locked),
            },
            "components": [
                _bom_component(row) for row in _components(artifacts, compile_dir, subject, locked)
            ],
        }
    )
