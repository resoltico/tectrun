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
    wait_marker,
    workspace,
)

_COMPONENT_LIMIT = 255
_CLASSIC_PATH_LIMIT = 260
_CTRL_C_EXIT = 130
_SEND_CTRL_C = """
import ctypes
import sys
kernel = ctypes.WinDLL('kernel32', use_last_error=True)
pid = int(sys.argv[1])
if not kernel.FreeConsole() or not kernel.AttachConsole(pid):
    raise ctypes.WinError(ctypes.get_last_error())
if not kernel.SetConsoleCtrlHandler(None, True):
    raise ctypes.WinError(ctypes.get_last_error())
try:
    processes = (ctypes.c_ulong * 32)()
    count = kernel.GetConsoleProcessList(processes, len(processes))
    if not count or count > len(processes) or pid not in processes[:count]:
        raise RuntimeError('The fixture did not join the expected console.')
    if not kernel.GenerateConsoleCtrlEvent(0, 0):
        raise ctypes.WinError(ctypes.get_last_error())
finally:
    if not kernel.FreeConsole():
        raise ctypes.WinError(ctypes.get_last_error())
"""

_CODEPAGE_PROBE = """
import ctypes
from ctypes import wintypes
import msvcrt
from pathlib import Path
import subprocess
import sys

kernel = ctypes.WinDLL('kernel32', use_last_error=True)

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
with open('CONOUT$', 'r+b', buffering=0) as screen:
    subprocess.run(argv, stdout=screen, stderr=screen, timeout=30, check=True)
    cells = ctypes.create_unicode_buffer(4096)
    count = wintypes.DWORD()
    handle = msvcrt.get_osfhandle(screen.fileno())
    if not read_cells(handle, cells, len(cells), Coord(0, 0), ctypes.byref(count)):
        raise ctypes.WinError(ctypes.get_last_error())
    Path(sys.argv[2]).write_text(cells[:count.value], encoding='utf-8')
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
            with subprocess.Popen(
                blocked.invocation(install, "--no-modify-path"),
                env=environment,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                creationflags=_private_console_flags(),
            ) as child:
                try:
                    wait_marker(marker, child)
                    require(run_argv([sys.executable, "-c", _SEND_CTRL_C, str(child.pid)], seconds=10))
                    stdout, stderr = child.communicate(timeout=timeout(15))
                    self.assertEqual(child.returncode, _CTRL_C_EXIT, (stdout, stderr))
                finally:
                    if child.poll() is None:
                        child.kill()
                        child.communicate(timeout=timeout(10))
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
