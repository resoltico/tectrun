# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Read installation, PATH and lock state independently of engine output."""

import hashlib
import json
import os
import stat
import sys
from contextlib import contextmanager, suppress
from typing import TYPE_CHECKING, cast
lazy from pathlib import Path

from tests.model.reference import FOREIGN_BYTES, Rules, State, Version
from tests.product_observation import observe_product_paths, seed_product_roots

if TYPE_CHECKING:
    from collections.abc import Generator, Mapping

    from tests.tectrun_fixture import Release

lazy import fcntl
lazy import winreg

POSIX_BASE = b"# Existing user startup file\n"
POSIX_USER = b"# Later user startup edit\n"
REGISTRY_BASE = r"C:\TectrunModelForeign;%TECTRUN_MODEL_LITERAL%;"
REGISTRY_USER = r"C:\TectrunModelLater"
USER_FILE = b"foreign executable directory occupant\n"
TAMPERED_DIGEST = b"not an installation checksum\n"


def require_equal(label: str, observed: object, expected: object) -> None:
    """Report the first differing external fact in a reusable form."""
    if observed != expected:
        msg = f"{label}: expected {expected!r}; observed {observed!r}"
        raise AssertionError(msg)


def _get_registry_path() -> tuple[str, int] | None:
    if sys.platform != "win32":
        msg = "Registry observations require Windows."
        raise RuntimeError(msg)
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment") as key:
            value, kind = winreg.QueryValueEx(key, "Path")
    except FileNotFoundError:
        return None
    if not isinstance(value, str):
        msg = "The disposable user's Path must be missing or a registry string."
        raise TypeError(msg)
    return value, kind


def _set_registry_path(value: tuple[str, int] | None) -> None:
    if sys.platform != "win32":
        msg = "Registry edits require Windows."
        raise RuntimeError(msg)
    with winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, "Environment", access=winreg.KEY_SET_VALUE) as key:
        if value is not None:
            text, kind = value
            winreg.SetValueEx(key, "Path", 0, kind, text)
        else:
            with suppress(FileNotFoundError):
                winreg.DeleteValue(key, "Path")


def _expandable_registry_path(value: str) -> tuple[str, int]:
    if sys.platform != "win32":
        msg = "Registry value kinds require Windows."
        raise RuntimeError(msg)
    return value, winreg.REG_EXPAND_SZ


@contextmanager
def registry_for_disposable_user() -> Generator[None]:
    """Restore the original registry exactly even if a model comparison fails."""
    if sys.platform != "win32" or os.environ.get("TECTRUN_TEST_DISPOSABLE_REGISTRY") != "1":
        yield
    else:
        original = _get_registry_path()
        try:
            yield
        finally:
            _set_registry_path(original)


def fingerprint(path: Path) -> str:
    """Hash regular bytes outside the engine without retaining the file body."""
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def _lock_available(path: Path) -> bool:
    try:
        with path.open("rb") as file:
            if sys.platform != "win32":
                fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
                fcntl.flock(file, fcntl.LOCK_UN)
    except BlockingIOError, PermissionError:
        return False
    return True


def _document(path: Path) -> dict[str, object]:
    document: object = json.loads(path.read_bytes())
    if not isinstance(document, dict):
        msg = "The observed installation record must be a JSON object."
        raise TypeError(msg)
    return cast("dict[str, object]", document)


class Observation:
    """World paths and expected fixture bytes used by every comparison."""

    def __init__(self, base: Path, releases: Mapping[Version, Release], rules: Rules) -> None:
        """Set up known pre-existing user data and resolve each observed installation path."""
        self.base = base
        self.releases = releases
        self.rules = rules
        base.mkdir()
        self.home = base / "home"
        self.home.mkdir()
        self.install = base / "bin"
        example = next(iter(releases.values()))
        self.command = example.command
        self.record = example.record(self.install)
        self.program = self.install / example.exe
        self.saved_engine = example.installed_engine(self.install)
        self.lock = self.install / f".{self.command}-install.lock"
        self.shared_file = self.install / "user-file"
        self.profile = self.home / ".profile"
        if rules["registry"]:
            if rules["path_enabled"]:
                _set_registry_path(_expandable_registry_path(REGISTRY_BASE))
        else:
            self.profile.write_bytes(POSIX_BASE)
        self._app_roots = seed_product_roots(self.home)
        self._data = observe_product_paths(*self._app_roots)
        self._fixture_engines = {
            version: fingerprint(release.engine) for version, release in releases.items()
        }

    def startup_line(self) -> bytes:
        """Build the expected literal line for a /bin/sh login profile."""
        location = b"'" + os.fsencode(self.install.resolve()).replace(b"'", b"'\\''") + b"'"
        command = self.command.encode("ascii")
        return (
            b'case ":${PATH}:" in *:'
            + location
            + b":*) ;; *) export PATH="
            + location
            + b':"$PATH" ;; esac # Tectrun: '
            + command
            + b" ("
            + command
            + b")\n"
        )

    def path_fixture(self, state: State) -> tuple[str, int] | bytes:
        """Render the scenario's known byte strings and raw registry segments."""
        if not self.rules["registry"]:
            return POSIX_BASE + b"".join(
                self.startup_line() if entry == "owned" else POSIX_USER for entry in state.path_entries
            )
        owned = str(self.install.resolve())
        segments = [REGISTRY_BASE]
        if state.path_entries[:1] == ("owned",):
            segments.insert(0, owned)
            rest = state.path_entries[1:]
        else:
            rest = state.path_entries
        segments.extend(owned if entry == "owned" else REGISTRY_USER for entry in rest)
        return _expandable_registry_path(";".join(segments))

    def write_path_fixture(self, state: State) -> None:
        """Apply an explicit user edit while leaving the startup inode in place."""
        if not self.rules["path_enabled"]:
            msg = "This lane did not authorize PATH writes."
            raise AssertionError(msg)
        expected = self.path_fixture(state)
        if isinstance(expected, bytes):
            self.profile.write_bytes(expected)
        else:
            _set_registry_path(expected)

    def assert_matches(self, state: State) -> None:
        """Compare every tracked external fact with one model state."""
        require_equal("application data", observe_product_paths(*self._app_roots), self._data)
        require_equal("install directory present", self.install.is_dir(), state.directory)
        require_equal("product lock file present", self.lock.is_file(), state.product_lock)
        if state.product_lock:
            require_equal("kernel product lock available", _lock_available(self.lock), expected=True)
        self._assert_payload(state)
        self.assert_path(state)
        if state.record is not None:
            self._assert_record(state, state.record)

    def assert_path(self, state: State) -> None:
        """Check startup or registry bytes independently of active assets."""
        if not self.rules["registry"]:
            require_equal("user startup bytes", self.profile.read_bytes(), self.path_fixture(state))
        elif self.rules["path_enabled"]:
            require_equal("unexpanded user Path and kind", _get_registry_path(), self.path_fixture(state))

    def _assert_payload(self, state: State) -> None:
        if state.directory:
            expected = {self.lock.name} if state.product_lock else set()
            if state.program is not None:
                expected.add(self.program.name)
            if state.record is not None:
                expected.add(self.record.name)
            if state.shared:
                expected.add(self.shared_file.name)
            require_equal(
                "installation directory inventory", {entry.name for entry in self.install.iterdir()}, expected
            )
        if state.shared:
            require_equal("independent directory occupant", self.shared_file.read_bytes(), USER_FILE)
        if state.program is not None:
            expected_program = (
                FOREIGN_BYTES[state.program]
                if state.program in ("unmanaged", "changed")
                else self.releases[state.program].payload
            )
            require_equal("active executable bytes", self.program.read_bytes(), expected_program)
            require_equal("active executable type", stat.S_ISREG(self.program.lstat().st_mode), expected=True)
        retained = list(self.base.glob(f".{self.command}-unmanaged-*"))
        require_equal("number of retained originals", len(retained), state.backups)
        for backup in retained:
            require_equal("retained unmanaged bytes", backup.read_bytes(), FOREIGN_BYTES["unmanaged"])

    def _assert_record(self, state: State, version: Version) -> None:
        release = self.releases[version]
        record = self.record / "record.json"
        checksum = self.record / "record.sha256"
        legal = self.record / "legal" / "LICENSE"
        require_equal(
            "record directory inventory",
            {entry.name for entry in self.record.iterdir()},
            {"record.json", "record.sha256", "engine", "legal"},
        )
        require_equal(
            "installed legal directory inventory",
            {entry.name for entry in legal.parent.iterdir()},
            {legal.name},
        )
        require_equal(
            "installed engine directory inventory",
            {entry.name for entry in self.saved_engine.parent.iterdir()},
            {self.saved_engine.name},
        )
        require_equal("installed legal bytes", legal.read_bytes(), release.legal)
        expected_engine = (
            self._fixture_engines[version]
            if state.engine_intact
            else hashlib.sha256(FOREIGN_BYTES["changed"]).hexdigest()
        )
        require_equal("saved engine digest", fingerprint(self.saved_engine), expected_engine)
        expected_checksum = (
            (fingerprint(record) + "\n").encode("ascii") if state.receipt_intact else TAMPERED_DIGEST
        )
        require_equal("record checksum", checksum.read_bytes(), expected_checksum)
        info = _document(record)
        require_equal("record format", info.get("format"), "tectrun-record-1")
        require_equal("record active release", info.get("version"), f"v{version}")
        require_equal("record install directory ownership", info.get("created_dir"), state.created_directory)
        require_equal(
            "record plan digest", info.get("plan_sha256"), fingerprint(release.bundle / "release-plan.json")
        )
        contents: object = info.get("files")
        if not isinstance(contents, list):
            msg = "The observed record file manifest must be an array."
            raise TypeError(msg)
        files = cast("list[dict[str, str]]", contents)
        require_equal(
            "record file roles and digests",
            {(file["role"], file["relpath"], file["sha256"]) for file in files},
            {
                ("executable", self.program.name, hashlib.sha256(release.payload).hexdigest()),
                ("engine", f"engine/{self.saved_engine.name}", self._fixture_engines[version]),
                ("legal", f"legal/{legal.name}", hashlib.sha256(release.legal).hexdigest()),
            },
        )
        edits: object = info.get("path_edits")
        if not isinstance(edits, list):
            msg = "The observed record must contain a PATH ownership array."
            raise TypeError(msg)
        require_equal("number of owned PATH edits", len(edits), int(state.path_owned))
