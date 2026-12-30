# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Publish disposable product releases and invoke the installed CLI."""

import base64
import gzip
import hashlib
import io
import json
import math
import os
import platform
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import time
import zipfile
from contextlib import contextmanager, suppress
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Literal, TypedDict, Unpack
lazy import ctypes
lazy from collections.abc import Generator, Mapping, Sequence
lazy from ctypes import wintypes

_PROJECT = Path(__file__).resolve().parents[1]
_REVISION = "ab" * 20
_ARCHITECTURES = ("aarch64", "x86_64")
_SYSTEMS = ("linux", "macos", "windows")

type ProbeMode = Literal["ok", "wrong", "blocked"]
type ArchiveMode = Literal["ok", "link", "duplicate", "traversal", "missing", "empty"]
type Platform = tuple[str, str]

_CSHARP = r"""
using System;
using System.IO;
using System.Threading;
public static class Fixture {
    public static int Main(string[] args) {
        if (args.Length == 1 && args[0] == "--hold") {
            string started = Environment.GetEnvironmentVariable("TECTRUN_TEST_LIVE_MARKER");
            if (started == null) return 95;
            File.WriteAllText(started, "ready");
            return Console.ReadLine() == "release" ? 0 : 3;
        }
        if (args.Length != 1 || args[0] != "--version") return 2;
        if (Console.OpenStandardInput().ReadByte() != -1) return 94;
        string marker = Environment.GetEnvironmentVariable("TECTRUN_TEST_PROBE_MARKER");
        if (marker != null) File.WriteAllText(
            marker, System.Diagnostics.Process.GetCurrentProcess().Id.ToString());
        string gate = Environment.GetEnvironmentVariable("TECTRUN_TEST_PROBE_RELEASE");
        if ("@MODE@" == "blocked") {
            if (gate == null) return 95;
            while (!File.Exists(gate)) Thread.Sleep(20);
        }
        if ("@MODE@" == "wrong") {
            Console.Error.WriteLine("fixture probe diagnostic");
            Console.WriteLine("unexpected @VERSION@");
        } else {
            Console.WriteLine("@COMMAND@ @VERSION@");
        }
        return 0;
    }
}
"""

_UNIX_PAYLOAD = """#!/bin/sh
[ "$#" -eq 1 ] && [ "$1" = --version ] || exit 2
if IFS= read -r probe_input; then exit 94; fi
if [ -n "${TECTRUN_TEST_PROBE_MARKER:-}" ]; then
    printf '%s\\n' "$$" > "$TECTRUN_TEST_PROBE_MARKER"
fi
case '@MODE@' in
    blocked)
        [ -n "${TECTRUN_TEST_PROBE_RELEASE:-}" ] || exit 95
        while [ ! -f "$TECTRUN_TEST_PROBE_RELEASE" ]; do sleep 0.02; done
        ;;
    wrong)
        printf '%s\\n' 'fixture probe diagnostic' >&2
        printf '%s\\n' 'unexpected @VERSION@'
        exit 0
        ;;
esac
printf '%s\\n' '@COMMAND@ @VERSION@'
"""


def timeout(seconds: float) -> float:
    """Scale a named test deadline for a slower runner."""
    factor = float(os.environ.get("TECTRUN_TEST_TIME_SCALE", "1"))
    if not math.isfinite(factor) or factor <= 0:
        msg = "TECTRUN_TEST_TIME_SCALE must be a positive finite number."
        raise ValueError(msg)
    return seconds * factor


def run_argv(
    argv: Sequence[str | Path],
    *,
    env: Mapping[str, str] | None = None,
    seconds: float = 120,
    cwd: Path | None = None,
    input_bytes: bytes | None = None,
) -> subprocess.CompletedProcess[bytes]:
    """Run a trusted program with an argument vector and capture independent streams."""
    limit = timeout(seconds)
    if sys.platform == "win32":
        return subprocess.run(
            argv,
            env=env,
            cwd=cwd,
            input=input_bytes,
            capture_output=True,
            timeout=limit,
            check=False,
        )
    with subprocess.Popen(
        argv,
        env=env,
        cwd=cwd,
        stdin=subprocess.PIPE if input_bytes is not None else None,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=True,
    ) as child:
        try:
            output, error = child.communicate(input_bytes, timeout=limit)
        except subprocess.TimeoutExpired, KeyboardInterrupt:
            # A handed-off engine can still own the transaction after its
            # launcher stops. Give it a chance to cancel before removing the
            # workspace. Preserve the command's original timeout or interrupt.
            with suppress(ProcessLookupError):
                os.killpg(child.pid, signal.SIGTERM)
            try:
                child.communicate(timeout=timeout(5))
            except subprocess.TimeoutExpired:
                with suppress(ProcessLookupError):
                    os.killpg(child.pid, signal.SIGKILL)
                with suppress(subprocess.TimeoutExpired):
                    child.communicate(timeout=timeout(2))
            raise
        return subprocess.CompletedProcess(child.args, child.returncode, output, error)


def run_windows_image(
    executable: Path, arguments: Sequence[str | Path], *, env: Mapping[str, str], seconds: float = 60
) -> subprocess.CompletedProcess[bytes]:
    """Use explicit lpApplicationName for an executable beyond MAX_PATH."""
    if sys.platform != "win32":
        msg = "Explicit Windows image invocation requires Windows."
        raise RuntimeError(msg)
    return subprocess.run(
        [executable, *arguments],
        executable=executable,
        env=env,
        capture_output=True,
        timeout=timeout(seconds),
        check=False,
    )


def require(result: subprocess.CompletedProcess[bytes], code: int = 0) -> None:
    """Anchor a fixture command to its expected exit status and preserve failure evidence."""
    if result.returncode != code:
        msg = (
            f"{result.args!r} returned {result.returncode} (expected {code}).\n"
            f"stdout: {result.stdout!r}\nstderr: {result.stderr!r}"
        )
        raise AssertionError(msg)


@contextmanager
def workspace() -> Generator[Path]:
    """Create an isolated workspace on the requested filesystem."""
    parent = os.environ.get("TECTRUN_TEST_FS_ROOT")
    with tempfile.TemporaryDirectory(prefix="tectrun-e2e-", dir=parent) as directory:
        yield Path(directory).resolve(strict=True)


def binary(name: str) -> Path:
    """Resolve a host qualification binary from the chosen Cargo output directory."""
    root = Path(os.environ.get("TECTRUN_TEST_BIN_DIR", _PROJECT / "target/debug"))
    path = root / (f"{name}.exe" if sys.platform == "win32" else name)
    if not path.is_file():
        msg = f"Build the workspace and point TECTRUN_TEST_BIN_DIR at the binaries. Missing {path}."
        raise FileNotFoundError(msg)
    return path.resolve(strict=True)


def _windows_native_machine() -> str:
    if sys.platform != "win32":
        msg = "The native Windows machine query is only available on Windows."
        raise RuntimeError(msg)
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    get_current_process = kernel.GetCurrentProcess
    get_current_process.restype = wintypes.HANDLE
    is_wow64_process = kernel.IsWow64Process2
    is_wow64_process.argtypes = [
        wintypes.HANDLE,
        ctypes.POINTER(wintypes.WORD),
        ctypes.POINTER(wintypes.WORD),
    ]
    is_wow64_process.restype = wintypes.BOOL
    process, native = wintypes.WORD(), wintypes.WORD()
    if not is_wow64_process(get_current_process(), ctypes.byref(process), ctypes.byref(native)):
        raise ctypes.WinError(ctypes.get_last_error())
    return {0xAA64: "aarch64", 0x8664: "x86_64"}[native.value]


def host_platform() -> Platform:
    """Identify the native host even under Windows or macOS emulation."""
    if sys.platform == "win32":
        return "windows", _windows_native_machine()
    machine = platform.machine().lower()
    arch = {"arm64": "aarch64", "aarch64": "aarch64", "amd64": "x86_64", "x86_64": "x86_64"}[machine]
    if sys.platform == "darwin":
        arm = run_argv(["/usr/sbin/sysctl", "-n", "hw.optional.arm64"], seconds=10)
        return "macos", "aarch64" if arm.stdout.strip() == b"1" else arch
    if sys.platform == "linux":
        return "linux", arch
    msg = f"Unsupported test platform {sys.platform}."
    raise RuntimeError(msg)


def compile_csharp(directory: Path, name: str, source_text: str) -> Path:
    """Compile a synthetic fixture with the in-box .NET Framework compiler."""
    directory.mkdir(parents=True, exist_ok=True)
    source = directory / f"{name}.cs"
    source.write_text(source_text, encoding="utf-8")
    output = directory / f"{name}.exe"
    framework = Path(os.environ["SYSTEMROOT"]) / "Microsoft.NET"
    compiler = framework / "Framework64/v4.0.30319/csc.exe"
    if not compiler.is_file():
        compiler = framework / "Framework/v4.0.30319/csc.exe"
    require(run_argv([compiler, "/nologo", "/target:exe", f"/out:{output}", source]))
    return output


def native_payload(directory: Path, version: str, command: str, probe_mode: ProbeMode = "ok") -> bytes:
    """Make deterministic Unix payload bytes or compile a Windows probe fixture."""
    if re.fullmatch(r"[a-z][a-z0-9-]{0,47}", command) is None:
        msg = f"Unsafe synthetic command {command!r}."
        raise ValueError(msg)
    if re.fullmatch(r"(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){2}", version) is None:
        msg = f"Invalid synthetic version {version!r}."
        raise ValueError(msg)
    source = _CSHARP if sys.platform == "win32" else _UNIX_PAYLOAD
    source = source.replace("@VERSION@", version).replace("@COMMAND@", command).replace("@MODE@", probe_mode)
    if sys.platform == "win32":
        return compile_csharp(directory, command, source).read_bytes()
    return source.encode("ascii")


def _archive_entries(
    executable: str,
    payload: bytes,
    legal: bytes,
    root_name: str,
    mode: ArchiveMode,
) -> tuple[list[tuple[str, bytes]], tuple[str, str] | None]:
    prefix = f"{root_name}/" if root_name else ""
    files = [(f"{prefix}{executable}", payload if mode != "empty" else b""), (f"{prefix}LICENSE", legal)]
    if mode == "missing":
        files.pop()
    elif mode == "duplicate":
        duplicate = "license" if sys.platform == "win32" else "LICENSE"
        files.append((f"{prefix}{duplicate}", b"conflicting member"))
    elif mode == "traversal":
        files.append(("../escaped-fixture", b"must stay inside the staging area"))
    link = (f"{prefix}link", executable) if mode == "link" else None
    return files, link


def _archive(path: Path, files: list[tuple[str, bytes]], link: tuple[str, str] | None) -> None:
    if sys.platform == "win32":
        with zipfile.ZipFile(path, "w") as archive:
            for name, contents in files:
                archive.writestr(name, contents)
            if link is not None:
                entry = zipfile.ZipInfo(link[0])
                entry.create_system = 3
                entry.external_attr = 0o120777 << 16
                archive.writestr(entry, link[1])
        return
    with (
        path.open("wb") as target,
        gzip.GzipFile(fileobj=target, mode="wb", mtime=0) as compressed,
        tarfile.open(fileobj=compressed, mode="w") as archive,
    ):
        for index, (name, contents) in enumerate(files):
            entry = tarfile.TarInfo(name)
            entry.size = len(contents)
            entry.mode = 0o755 if index == 0 else 0o644
            archive.addfile(entry, io.BytesIO(contents))
        if link is not None:
            entry = tarfile.TarInfo(link[0])
            entry.type = tarfile.SYMTYPE
            entry.linkname = link[1]
            archive.addfile(entry)


def _engine_asset(tectrun_version: str, system: str, arch: str) -> str:
    extension = ".exe" if system == "windows" else ""
    return f"tectrun-engine-{tectrun_version}-{system}-{arch}{extension}"


@dataclass(frozen=True)
class Release:
    """An actual publisher bundle and its independent expected product bytes."""

    version: str
    bundle: Path
    archives: Path
    plan_file: Path
    engine: Path
    command: str
    prefix: str
    asset: str
    payload: bytes
    legal: bytes

    @property
    def exe(self) -> str:
        """Return the product executable's installed basename."""
        return self.command + (".exe" if sys.platform == "win32" else "")

    @property
    def archive(self) -> Path:
        """Return the published product archive for the native target."""
        return self.archives / self.asset

    def record(self, install_dir: Path) -> Path:
        """Locate the stable installation record."""
        return install_dir / f".{self.command}-install"

    def installed_engine(self, install_dir: Path) -> Path:
        """Locate the copy used for offline uninstall and update."""
        extension = ".exe" if sys.platform == "win32" else ""
        return self.record(install_dir) / "engine" / f"tectrun-engine{extension}"

    def invocation(self, install_dir: Path, *args: str, installed: bool = False) -> list[str]:
        """Build native engine argv without passing through a shell."""
        prefix = (
            [str(self.installed_engine(install_dir))]
            if installed
            else [str(self.engine), "--plan-file", str(self.plan_file)]
        )
        return [*prefix, "--install-dir", str(install_dir), *args]

    def environment(self, home: Path, **overrides: str) -> dict[str, str]:
        """Supply the local archive mirror and an isolated user environment."""
        home.mkdir(parents=True, exist_ok=True)
        env = {
            key: value
            for key, value in os.environ.items()
            if not key.startswith((f"{self.prefix}_", "TECTRUN_", "XDG_"))
        }
        env.update(
            {
                "HOME": str(home),
                "USERPROFILE": str(home),
                "LOCALAPPDATA": str(home / "AppData" / "Local"),
                "SHELL": "/bin/sh",
                "LC_ALL": "C",
                "LANG": "C",
                "TECTRUN_LANG": "en",
                f"{self.prefix}_DOWNLOAD_BASE": str(self.archives),
                "XDG_STATE_HOME": str(home / "state"),
            }
        )
        env.pop("ZDOTDIR", None)
        if sys.platform == "win32":
            env[f"{self.prefix}_NO_MODIFY_PATH"] = "1"
        env.update(overrides)
        return env

    def run(
        self,
        install_dir: Path,
        home: Path,
        *args: str,
        installed: bool = False,
        env: Mapping[str, str] | None = None,
    ) -> subprocess.CompletedProcess[bytes]:
        """Run the release engine or installed copy with a named test deadline."""
        return run_argv(
            self.invocation(install_dir, *args, installed=installed),
            env=self.environment(home) if env is None else env,
        )


class FixtureOptions(TypedDict, total=False, closed=True):
    """Options for constructing different synthetic product releases."""

    command: str
    probe_mode: ProbeMode
    archive_mode: ArchiveMode
    fault_engine: Path | None
    publisher: Path
    standins: Mapping[Platform, Path] | None
    rooted: bool
    libc: Literal["gnu", "musl", "static"]


def prepare(root: Path, version: str = "1.2.3", **options: Unpack[FixtureOptions]) -> Release:
    """Build a release with the real publisher and a local engine mirror."""
    command = options.get("command", "fixture-grid")
    probe_mode = options.get("probe_mode", "ok")
    archive_mode = options.get("archive_mode", "ok")
    fault_engine = options.get("fault_engine")
    standins = options.get("standins")
    rooted = options.get("rooted", True)
    libc = options.get("libc", "static")
    root.mkdir(parents=True, exist_ok=True)
    root = root.resolve(strict=True)
    archives, engines, bundle = (root / part for part in ("archives", "engines", "bundle"))
    archives.mkdir()
    engines.mkdir()
    system, arch = host_platform()
    prefix = command.upper().replace("-", "_")
    executable = command + (".exe" if system == "windows" else "")
    asset = f"{command}-{system}-{arch}." + ("zip" if system == "windows" else "tar.gz")
    root_name = f"{command}-{version}" if rooted else ""
    payload = native_payload(root, version, command, probe_mode)
    legal = f"Synthetic fixture license {version}.\n".encode("ascii")
    entries, link = _archive_entries(executable, payload, legal, root_name, "ok")
    _archive(archives / asset, entries, link)
    publisher = options.get("publisher") or binary("tectrun")
    version_result = run_argv([publisher, "--version"])
    require(version_result)
    publisher_version = version_result.stdout.decode("ascii").strip().removeprefix("tectrun ")

    actual_engine = fault_engine if fault_engine is not None else binary("tectrun-engine")
    replacements = standins if standins is not None else {}
    for asset_os in _SYSTEMS:
        for asset_arch in _ARCHITECTURES:
            platform_key = (asset_os, asset_arch)
            source = replacements.get(platform_key, actual_engine if platform_key == (system, arch) else None)
            target = engines / _engine_asset(publisher_version, asset_os, asset_arch)
            if source is None:
                target.write_bytes(f"unused fixture engine {asset_os}/{asset_arch}\n".encode("ascii"))
            else:
                shutil.copyfile(source, target)

    profile = root / "tectrun.toml"
    profile.write_text(
        f"""schema_version = 2
[product]
id = "{command}"
name = "{command}"
command = "{command}"
environment_prefix = "{prefix}"
"""
        + (f'windows_folder = "{command}"\n' if system == "windows" else "")
        + f"""[release]
repository = "example/{command}"
[languages]
enabled = ["lv", "ja"]
[[targets]]
os = "{system}"
arch = "{arch}"
asset = "{asset}"
executable = "{executable}"
legal_files = ["LICENSE"]
"""
        + (f'libc = "{libc}"\n' if system == "linux" else "")
        + (f'archive_root = "{root_name}"\n' if root_name else ""),
        encoding="utf-8",
    )

    require(_publish_fixture(publisher, root, version, bundle))
    published_json = (bundle / "release-plan.json").read_bytes()
    # Read the released JSON as an independent consumer and provide the documented envelope to the engine.
    published = json.loads(published_json)
    if published["product_tag"] != f"v{version}":
        msg = f"Publisher emitted an unexpected release tag: {published['product_tag']!r}."
        raise AssertionError(msg)
    if archive_mode != "ok":
        entries, link = _archive_entries(executable, payload, legal, root_name, archive_mode)
        _archive(archives / asset, entries, link)
        published_json = _invalid_fixture_plan(publisher, root, version, archives / asset, published)
    plan_file = root / "release.plan"
    plan_file.write_bytes(b"TECTRUN_PLAN " + base64.b64encode(published_json) + b"\n")
    engine = bundle / _engine_asset(publisher_version, system, arch)
    return Release(version, bundle, archives, plan_file, engine, command, prefix, asset, payload, legal)


def _publish_fixture(
    publisher: Path, root: Path, version: str, output: Path
) -> subprocess.CompletedProcess[bytes]:
    return run_argv(
        [
            publisher,
            "build",
            "--profile",
            root / "tectrun.toml",
            "--tag",
            f"v{version}",
            "--product-revision",
            _REVISION,
            "--archives",
            root / "archives",
            "--output",
            output,
            "--engines",
            root / "engines",
        ]
    )


def _invalid_fixture_plan(
    publisher: Path, root: Path, version: str, archive: Path, plan: dict[str, Any]
) -> bytes:
    """Prove publisher refusal, then author an independent controlled runtime fixture."""
    bad_output = root / "invalid-bundle"
    rejected = _publish_fixture(publisher, root, version, bad_output)
    if rejected.returncode != 1 or bad_output.exists() or archive.name.encode("ascii") not in rejected.stderr:
        msg = f"Publisher accepted an invalid archive: {rejected!r}."
        raise AssertionError(msg)
    invalid = archive.read_bytes()
    [target] = plan["targets"]
    target["archive_size"] = len(invalid)
    target["archive_sha256"] = hashlib.sha256(invalid).hexdigest()
    document = json.dumps(plan, sort_keys=True, ensure_ascii=False, separators=(",", ":"))
    return (document + "\n").encode()


def wait_marker(path: Path, child: subprocess.Popen[bytes], *, seconds: float = 15) -> None:
    """Wait for a filesystem handshake or fail with the subprocess's outcome."""
    deadline = time.monotonic() + timeout(seconds)
    while time.monotonic() < deadline:
        if path.is_file() and path.stat().st_size:
            return
        if child.poll() is not None:
            output, error = child.communicate()
            msg = f"Process exited {child.returncode} before writing {path}: {output!r} {error!r}"
            raise AssertionError(msg)
        time.sleep(0.02)
    msg = f"Process did not write the readiness marker {path} within {seconds:g} seconds."
    raise TimeoutError(msg)
