# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Exercise native Windows permissions, long paths, and console interruption."""

import os
import shutil
import subprocess
import sys
import unittest
from contextlib import contextmanager
from pathlib import Path
from typing import override
lazy from collections.abc import Generator

from tests.tectrun_fixture import (
    prepare,
    require,
    run_argv,
    run_windows_image,
    timeout,
    workspace,
)

_COMPONENT_LIMIT = 255
_CLASSIC_PATH_LIMIT = 260
_CTRL_C_EXIT = 130
_CONSOLE_INTERRUPT_PROBE = """
import ctypes
import os
from pathlib import Path
import subprocess
import sys

from tests.tectrun_fixture import timeout, wait_marker

kernel = ctypes.WinDLL('kernel32', use_last_error=True)
# The Windows account supervisor may itself inherit a Ctrl+C ignore flag.
# Establish normal delivery before launching the engine in this private console.
if not kernel.SetConsoleCtrlHandler(None, False):
    raise ctypes.WinError(ctypes.get_last_error())
with subprocess.Popen(
    sys.argv[2:], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
) as child:
    try:
        wait_marker(Path(sys.argv[1]), child)
        processes = (ctypes.c_ulong * 8)()
        count = kernel.GetConsoleProcessList(processes, len(processes))
        if count != 2 or set(processes[:count]) != {os.getpid(), child.pid}:
            raise RuntimeError('The fixture console does not contain exactly the driver and engine.')
        # Ignore the broadcast only in the driver and only after the engine started.
        if not kernel.SetConsoleCtrlHandler(None, True) or not kernel.GenerateConsoleCtrlEvent(0, 0):
            raise ctypes.WinError(ctypes.get_last_error())
        stdout, stderr = child.communicate(timeout=timeout(15))
    finally:
        if child.poll() is None:
            child.kill()
            child.communicate(timeout=timeout(10))
sys.stdout.buffer.write(stdout)
sys.stderr.buffer.write(stderr)
raise SystemExit(child.returncode)
"""

_CODEPAGE_PROBE = """
import ctypes
from ctypes import wintypes
import msvcrt
import os
from pathlib import Path
import subprocess
import sys

kernel = ctypes.WinDLL('kernel32', use_last_error=True)
open_console = kernel.CreateFileW
open_console.argtypes = [
    wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p,
    wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE,
]
open_console.restype = wintypes.HANDLE
kernel.CloseHandle.argtypes = [wintypes.HANDLE]

class Coord(ctypes.Structure):
    _fields_ = [('X', ctypes.c_short), ('Y', ctypes.c_short)]

read_cells = kernel.ReadConsoleOutputCharacterW
read_cells.argtypes = [
    wintypes.HANDLE, wintypes.LPWSTR, wintypes.DWORD, Coord, ctypes.POINTER(wintypes.DWORD)
]
read_cells.restype = wintypes.BOOL

codepage = int(sys.argv[1])
if not kernel.SetConsoleCP(codepage) or not kernel.SetConsoleOutputCP(codepage):
    raise ctypes.WinError(ctypes.get_last_error())
argv = sys.argv[3:]
redirected = subprocess.run(argv, capture_output=True, timeout=30, check=False)
sys.stdout.buffer.write(redirected.stdout)
sys.stderr.buffer.write(redirected.stderr)
if redirected.returncode:
    raise SystemExit(redirected.returncode)
# CPython's console stream does not support a read/write CONOUT$ stream.
# Open the native screen buffer for writing by the engine and reading by the probe.
read_write = 0xC0000000
share_read_write = 3
open_existing = 3
handle = open_console('CONOUT$', read_write, share_read_write, None, open_existing, 0, None)
if handle == wintypes.HANDLE(-1).value:
    raise ctypes.WinError(ctypes.get_last_error())
try:
    descriptor = msvcrt.open_osfhandle(handle, os.O_RDWR | os.O_BINARY)
except OSError:
    kernel.CloseHandle(handle)
    raise
try:
    subprocess.run(argv, stdout=descriptor, stderr=descriptor, timeout=30, check=True)
    cells = ctypes.create_unicode_buffer(4096)
    count = wintypes.DWORD()
    if not read_cells(handle, cells, len(cells), Coord(0, 0), ctypes.byref(count)):
        raise ctypes.WinError(ctypes.get_last_error())
    Path(sys.argv[2]).write_text(cells[:count.value], encoding='utf-8')
finally:
    os.close(descriptor)
if (kernel.GetConsoleCP(), kernel.GetConsoleOutputCP()) != (codepage, codepage):
    raise RuntimeError(f'The engine changed the fixture console code pages from {codepage}.')
"""


def _private_console_flags() -> int:
    creation_flags = getattr(subprocess, "CREATE_NEW_CONSOLE", None)
    if not isinstance(creation_flags, int):
        message = "This Windows interpreter cannot launch a private fixture console."
        raise TypeError(message)
    return creation_flags


def _extended(path: Path) -> Path:
    return Path("\\\\?\\" + str(path))


@contextmanager
def _deny_write_data(path: Path, sid: str) -> Generator[None]:
    acl = Path(os.environ["SYSTEMROOT"]) / "System32/icacls.exe"
    require(run_argv([acl, path, "/deny", f"*{sid}:(WD)"]))
    try:
        yield
    finally:
        require(run_argv([acl, path, "/remove:d", f"*{sid}"]))


class StandardUserTests(unittest.TestCase):
    """Cases that run only in the verified disposable local account."""

    sid: str

    @classmethod
    @override
    def setUpClass(cls) -> None:
        """Require the disposable Windows worker to identify its verified SID."""
        super().setUpClass()
        if sys.platform != "win32" or "TECTRUN_TEST_STANDARD_USER_SID" not in os.environ:
            message = "These tests require the Windows disposable-user worker."
            raise RuntimeError(message)
        cls.sid = os.environ["TECTRUN_TEST_STANDARD_USER_SID"]

    def test_acl_denial_is_retryable(self) -> None:
        with workspace() as root:
            before = prepare(root / "previous", "1.2.3")
            after = prepare(root / "replacement", "1.2.4")
            home = root / "home"
            install = root / "bin"
            require(before.run(install, home, "--no-modify-path"))
            record = before.record(install)
            metadata = (record / "record.json").read_bytes()
            program = install / before.exe
            with _deny_write_data(record, self.sid):
                # Refusal comes from inability to create the journal before
                # the engine can retire any owned file.
                with self.assertRaises(PermissionError):
                    (record / "write-control").touch(exist_ok=False)
                result = after.run(install, home, "--no-modify-path")
                require(result, 1)
                self.assertIn(b"PermissionDenied", result.stderr)
                self.assertEqual(program.read_bytes(), before.payload)
                self.assertEqual((record / "record.json").read_bytes(), metadata)
                self.assertFalse((record / "journal").exists())
            require(after.run(install, home, "--no-modify-path"))
            self.assertEqual(program.read_bytes(), after.payload)
            require(after.run(install, home, "--uninstall", "--no-modify-path", installed=True))

    def test_long_path_installs_and_uninstalls(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            home = root / "home"
            base = root / "long parent"
            install = base.joinpath("a" * 100, "b" * 100, "c" * 100)
            self.assertGreater(len(str(install)), _CLASSIC_PATH_LIMIT)
            try:
                require(release.run(install, home, "--no-modify-path"))
                self.assertEqual((_extended(install) / release.exe).read_bytes(), release.payload)
                native = _extended(release.installed_engine(install))
                invocation = release.invocation(install, "--uninstall", "--no-modify-path", installed=True)
                # Supply lpApplicationName explicitly. Parsing a long argv[0]
                # is a separate constraint of the unqualified Windows launcher.
                require(run_windows_image(native, invocation[1:], env=release.environment(home)))
                self.assertFalse(_extended(release.record(install)).exists())
                self.assertFalse((_extended(install) / release.exe).exists())
            finally:
                if _extended(base).is_dir():
                    shutil.rmtree(_extended(base))

    def test_overlong_component_is_refused(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            home = root / "home"
            absent = root / "must remain absent"
            result = release.run(absent / ("x" * (_COMPONENT_LIMIT + 1)), home, "--no-modify-path")
            require(result, 1)
            self.assertIn(b"Could not resolve install directory", result.stderr)
            self.assertFalse(absent.exists())

    def test_console_interrupt_preserves_retry(self) -> None:
        with workspace() as root:
            blocked = prepare(root / "blocked", probe_mode="blocked")
            good = prepare(root / "good")
            install = root / "bin"
            home = root / "home"
            marker, gate = root / "probe-ready", root / "probe-release"
            environment = blocked.environment(
                home, TECTRUN_TEST_PROBE_MARKER=str(marker), TECTRUN_TEST_PROBE_RELEASE=str(gate)
            )
            environment["TECTRUN_TEST_TIME_SCALE"] = os.environ.get("TECTRUN_TEST_TIME_SCALE", "1")
            result = subprocess.run(
                [
                    sys.executable,
                    "-c",
                    _CONSOLE_INTERRUPT_PROBE,
                    str(marker),
                    *blocked.invocation(install, "--no-modify-path"),
                ],
                env=environment,
                capture_output=True,
                creationflags=_private_console_flags(),
                timeout=timeout(60),
                check=False,
            )
            require(result, _CTRL_C_EXIT)
            self.assertFalse(install.exists())
            require(good.run(install, home, "--no-modify-path"))
            self.assertEqual((install / good.exe).read_bytes(), good.payload)
            require(good.run(install, home, "--uninstall", "--no-modify-path", installed=True))

    def test_subst_destination_is_refused(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            physical = root / "physical"
            physical.mkdir()
            drive = next(
                f"{letter}:" for letter in "ZYXWVUTSRQPONMLKJIHGFED" if not Path(f"{letter}:\\").exists()
            )
            subst = Path(os.environ["SYSTEMROOT"]) / "System32/subst.exe"
            require(run_argv([subst, drive, physical]))
            try:
                install = Path(drive + "\\bin")
                result = release.run(install, root / "home", "--no-modify-path")
                require(result, 1)
                self.assertIn(b"local drive", result.stderr)
                self.assertEqual(list(physical.iterdir()), [])
            finally:
                require(run_argv([subst, drive, "/D"]))

    def test_console_codepages_preserve_unicode_and_redirected_streams(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            install, home = root / "bin", root / "home"
            launch = release.invocation(install, "--help", "--language", "ja")
            for page in (932, 936):
                with self.subTest(page=page):
                    screen = root / f"screen-{page}.txt"
                    result = subprocess.run(
                        [sys.executable, "-c", _CODEPAGE_PROBE, str(page), str(screen), *launch],
                        env=release.environment(home),
                        capture_output=True,
                        timeout=timeout(60),
                        creationflags=_private_console_flags(),
                        check=False,
                    )
                    require(result)
                    text = result.stdout.decode("utf-8")
                    self.assertIn("現在のユーザー用に", text)
                    self.assertNotIn("機械翻訳", text)
                    self.assertIn("機械翻訳", result.stderr.decode("utf-8"))
                    cells = screen.read_text(encoding="utf-8")
                    self.assertIn("現在のユーザー用に", cells)
                    self.assertIn("機械翻訳", cells)
                    self.assertFalse(install.exists())
