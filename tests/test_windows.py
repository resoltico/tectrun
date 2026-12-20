# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Windows qualification against manifest-bound scripts, real files and processes."""

import argparse
import ctypes
import json
import os
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import warnings
import zipfile
from contextlib import suppress
from hashlib import sha256
from pathlib import Path

from tectrun.publish import publish
from tectrun.render import bundle, verify

if sys.platform == "win32":
    import winreg

VERSIONS = ("1.2.3", "1.2.4", "1.2.5")
STANDARD_USER_CASES = (
    "test_install_directory_acl_denial_is_retryable",
    "test_overlong_component_is_refused_before_mutation",
    "test_aggregate_long_path_follows_native_host_capability",
    "test_uninstall_receipt_move_denial_restores_active_image",
    "test_uninstall_interruption_retains_evidence_and_allows_verified_retry",
    "test_uninstall_failed_rollback_preserves_unrelated_file_and_backup",
)
_CONSOLE_PARTICIPANTS = 3
SHELL = Path()
TEMP: Path | None = None
SOURCE = ""
CLI = r"""
using System;
public static class Program {
    public static int Main(string[] args) {
        if (args.Length != 1) return 2;
        if (args[0] == "--version") { Console.WriteLine("sample @VERSION@"); return 0; }
        if (args[0] == "--hold") {
            Console.WriteLine("ready");
            return Console.ReadLine() == "release" ? 0 : 3;
        }
        return 2;
    }
}
"""
CURL = r"""
using System;
using System.IO;
using System.Threading;
public static class FixtureTransport {
    public static int Main(string[] args) {
        if (args.Length == 3 && args[0] == "--deny-delete") {
            using (var stream = new FileStream(args[1], FileMode.Open, FileAccess.Read, FileShare.Read)) {
                File.WriteAllText(Path.Combine(args[2], "deny-ready"), "");
                for (int i = 0; i < 80 && !File.Exists(Path.Combine(args[2], "deny-release")); i++)
                    Thread.Sleep(100);
            }
            return 0;
        }
        string url = args[args.Length - 1];
        string root = Environment.GetEnvironmentVariable("TECTRUN_HTTP");
        string mode = Environment.GetEnvironmentVariable("TECTRUN_HTTP_MODE");
        if (root == null) return 90;
        File.AppendAllText(Path.Combine(root, "requests"), url + "\n");
        string repository = "https://github.com/example/sample/releases/";
        if (url == repository + "latest") {
            string flag = Path.Combine(root, "resolved");
            string version = File.Exists(flag) ? "1.2.4" : "1.2.3";
            File.WriteAllText(flag, "");
            string endpoint = repository + "tag/v" + version;
            if (mode == "selector") endpoint += "\nextra";
            Console.Write(endpoint + "#TECTRUN-END");
            return 0;
        }
        if (!url.StartsWith(repository + "download/v1.2.3/", StringComparison.Ordinal)) return 91;
        string asset = url.Substring(url.LastIndexOf('/') + 1);
        string dest = args[Array.IndexOf(args, "--output") + 1];
        if (mode == "cancel" && asset.StartsWith("cli-", StringComparison.Ordinal)) {
            File.WriteAllText(Path.Combine(root, "child-ready"), "");
            Thread.Sleep(20000);
            return 92;
        }
        File.Copy(Path.Combine(root, "1.2.3", asset), dest);
        if (mode == "deny-cleanup" && asset == "install.ps1") {
            string cmd = "--deny-delete \"" + dest + "\" \"" + root + "\"";
            var start = new System.Diagnostics.ProcessStartInfo(
                System.Diagnostics.Process.GetCurrentProcess().MainModule.FileName, cmd);
            start.UseShellExecute = false;
            start.CreateNoWindow = true;
            using (System.Diagnostics.Process.Start(start)) {
                for (int i = 0; i < 50 && !File.Exists(Path.Combine(root, "deny-ready")); i++)
                    Thread.Sleep(100);
            }
            return 18;
        }
        return (mode == "partial" && asset == "install.ps1") ? 18 : 0;
    }
}
"""


def digest(path: Path) -> str:
    """Return the digest observed by the qualification harness."""
    return sha256(path.read_bytes()).hexdigest()


def compile_fixture(directory: Path, name: str, text: str) -> Path:
    """Build a native executable from synthetic C# source."""
    source = directory / (name + ".cs")
    source.write_text(text, encoding="utf-8")
    output = directory / (name + ".exe")
    framework = Path(os.environ["SYSTEMROOT"]) / "Microsoft.NET"
    compiler = framework / "Framework64/v4.0.30319/csc.exe"
    if not compiler.is_file():
        compiler = framework / "Framework/v4.0.30319/csc.exe"
    result = subprocess.run(
        [compiler, "/nologo", "/target:exe", "/out:" + str(output), source],
        capture_output=True,
        timeout=30,
        check=False,
    )
    if result.returncode or not output.is_file():
        raise AssertionError(result.stdout + result.stderr)
    return output


def console_interrupt(pid: int) -> None:
    """Send Ctrl+C to the console shared by the wrapper and its child."""
    console = ctypes.WinDLL("kernel32", use_last_error=True)
    console.FreeConsole()
    if not console.AttachConsole(pid) or not console.SetConsoleCtrlHandler(None, 1):
        raise ctypes.WinError(ctypes.get_last_error())
    pids = (ctypes.c_ulong * 32)()
    if console.GetConsoleProcessList(pids, len(pids)) < _CONSOLE_PARTICIPANTS:
        msg = "expected bootstrap, child and interrupt helper in the console"
        raise RuntimeError(msg)
    if not console.GenerateConsoleCtrlEvent(0, 0):
        raise ctypes.WinError(ctypes.get_last_error())
    time.sleep(0.5)
    console.FreeConsole()


def require_standard_user(shell: Path) -> None:
    """Reject privileged and administrator-group tokens for the ACL lane."""
    command = (
        "$identity = [Security.Principal.WindowsIdentity]::GetCurrent(); "
        "$identity.IsSystem -or ($identity.Groups.Value -contains 'S-1-5-32-544')"
    )
    result = subprocess.check_output([shell, "-NoProfile", "-Command", command], timeout=30)
    if result.strip() != b"False":
        msg = "The ACL qualification requires a non-administrator Windows account."
        raise ValueError(msg)


class WindowsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        temp = tempfile.TemporaryDirectory(prefix="tq-", dir=TEMP)
        cls.addClassCleanup(temp.cleanup)
        cls.root = Path(temp.name)
        cls.fixture = {
            version: compile_fixture(cls.root, "fixture-" + version, CLI.replace("@VERSION@", version))
            for version in VERSIONS
        }
        cls.transport = compile_fixture(cls.root, "curl", CURL)
        # Windows can use SystemTemp for a service identity even with TEMP set.
        marker = (
            subprocess.check_output(
                [
                    SHELL,
                    "-NoProfile",
                    "-Command",
                    (
                        "if ([Security.Principal.WindowsIdentity]::GetCurrent().IsSystem) "
                        "{ [IO.Path]::GetTempPath() }"
                    ),
                ],
                timeout=30,
            )
            .decode()
            .strip()
        )
        cls.system_temp = Path(marker) if marker else None

    def setUp(self) -> None:
        temp = tempfile.TemporaryDirectory(prefix="c-", dir=self.root)
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.dest = self.home / "sample's $ tools"
        self.program = self.dest / "sample.exe"
        self.receipt = self.dest / ".sample-install"
        self.tools = self.home / "tools"
        self.tools.mkdir()
        shutil.copyfile(self.transport, self.tools / "curl.exe")
        self.env = os.environ.copy()
        # A Python parent can carry the other PowerShell edition's module path.
        # Each native host must start with its own system modules.
        for key in (
            "PSMODULEPATH",
            "SAMPLE_DOWNLOAD_BASE",
            "SAMPLE_UNINSTALL",
            "SAMPLE_VERSION",
            "TECTRUN_HTTP_MODE",
        ):
            self.env.pop(key, None)
        self.env.update(
            PATH=str(self.tools) + ";" + self.env["PATH"],
            TEMP=str(self.home),
            TMP=str(self.home),
            TECTRUN_HTTP=str(self.home),
            SAMPLE_INSTALL_DIR=str(self.dest),
            SAMPLE_NO_MODIFY_PATH="1",
        )
        self.quick_root = self.system_temp or self.home
        initial_quick = set(self.quick_root.glob("tectrun-quick-*"))
        self.quick_dirs = lambda: set(self.quick_root.glob("tectrun-quick-*")) - initial_quick

        def cleanup_retry_files() -> None:
            for retained in self.quick_dirs():
                shutil.rmtree(retained)

        self.addCleanup(cleanup_retry_files)
        for version in VERSIONS:
            release = self.home / version
            profile = self.home / "tectrun.toml"
            text = (
                'schema_version = 1\n[product]\nid = "native-sample"\nname = "Grid’s Fixture \' $ '
                + chr(96)
                + ' Ω"\ncommand = "sample"\nenvironment_prefix = "SAMPLE"\nwindows_folder = "Sample Tools"\n'
                '[release]\nrepository = "example/sample"\nchecksum_manifest = "sha256sums"\n'
                'installer_manifest = "installer-sha256sums"\n'
            )
            for arch in ("x86_64", "aarch64"):
                text += (
                    f'[[targets]]\nos = "windows"\narch = "{arch}"\n'
                    f'asset = "cli-{{version}}-{arch}.zip"\nexecutable = "packed.exe"\n'
                )
                if version == VERSIONS[0]:
                    text += 'archive_root = "publish-{version}"\nlegal_files = ["LICENSE", "NOTICE"]\n'
            profile.write_text(text, encoding="utf-8")
            files = bundle(profile, "v" + version, "a" * 40, SOURCE)
            publish(release, files)
            verify(release, files)
            self.archive(version)
            (release / "installer-sha256sums").write_text(
                f"{digest(release / 'install.ps1')}  install.ps1\n",
                encoding="ascii",
            )

    def archive(
        self,
        version: str,
        *,
        identity: str | None = None,
        duplicate: bool = False,
        irregular: bool = False,
        missing_legal: bool = False,
    ) -> None:
        release = self.home / version
        folder = f"publish-{version}/" if version == VERSIONS[0] else ""
        checksums = []
        for arch in ("aarch64", "x86_64"):
            asset = release / f"cli-{version}-{arch}.zip"
            with zipfile.ZipFile(asset, "w") as archive:
                if irregular:
                    info = zipfile.ZipInfo(folder + "packed.exe")
                    info.create_system = 3
                    info.external_attr = 0xA1FF << 16
                    archive.writestr(info, "nonregular")
                else:
                    archive.write(self.fixture[identity or version], folder + "packed.exe")
                if duplicate:
                    with warnings.catch_warnings():
                        warnings.simplefilter("ignore", UserWarning)
                        archive.write(self.fixture[version], folder + "packed.exe")
                if folder and not missing_legal:
                    archive.writestr(folder + "LICENSE", "synthetic license")
                    archive.writestr(folder + "NOTICE", "synthetic notice")
            checksums.append(f"{digest(asset)}  {asset.name}")
        (release / "sha256sums").write_text("\n".join(checksums) + "\n", encoding="ascii")
        (release / f"desktop-{version}.zip").write_bytes(b"sentinel for independent asset selection")

    def command(self, script: Path, *args: str) -> list[str | Path]:
        return [SHELL, "-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script, *args]

    def install(self, version: str = VERSIONS[0], *args: str, success: bool = True, **extra: str) -> str:
        env = self.env | {"SAMPLE_DOWNLOAD_BASE": str(self.home / version)} | extra
        result = subprocess.run(
            self.command(self.home / version / "install.ps1", *args),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            timeout=60,
            check=False,
        )
        output = result.stdout.decode("utf-8", errors="replace")
        self.assertEqual(result.returncode == 0, success, output)
        return output

    def snapshot(self) -> dict[str, str]:
        return {
            str(path).lower(): digest(path)
            for path in (self.program, *self.receipt.rglob("*"))
            if path.is_file()
        }

    def test_native_live_image_update_and_offline_cleanup(self) -> None:
        self.install()
        original = self.program.read_bytes()
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.3\r\n")
        child = subprocess.Popen([self.program, "--hold"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        try:
            ready = queue.Queue()
            threading.Thread(target=lambda: ready.put(child.stdout.readline()), daemon=True).start()
            self.assertEqual(ready.get(timeout=10), b"ready\r\n")
            self.assertIsNone(child.poll())
            self.install(VERSIONS[1], "-InstallDir", str(self.dest).upper())
            [retired] = list(self.dest.glob(".sample-retired-*.exe"))
            self.assertIsNone(child.poll())
            self.assertEqual(retired.read_bytes(), original)
            self.assertEqual(self.program.read_bytes(), self.fixture[VERSIONS[1]].read_bytes())
            before = self.snapshot()
            self.install(VERSIONS[2], success=False)
            self.install(VERSIONS[1], "-Uninstall", success=False)
            self.assertEqual(self.snapshot(), before)
            self.assertEqual(retired.read_bytes(), original)
            self.assertIsNone(child.poll())
            child.communicate(b"release\r\n", timeout=10)
            self.assertEqual(child.returncode, 0)
        finally:
            if child.poll() is None:
                child.kill()
                child.communicate(timeout=10)
        self.install(VERSIONS[0], "-Uninstall", SAMPLE_DOWNLOAD_BASE=str(self.home / "offline"))
        self.assertFalse(self.program.exists())
        self.assertFalse(self.receipt.exists())
        self.assertFalse(retired.exists())
        self.assertFalse((self.home / "requests").exists())

    def test_archive_and_ownership_refusals(self) -> None:
        self.archive(VERSIONS[0], missing_legal=True)
        self.install(success=False)
        self.assertFalse(self.dest.exists())
        self.archive(VERSIONS[0])
        self.install()
        before = self.snapshot()
        for options in ({"identity": VERSIONS[0]}, {"duplicate": True}, {"irregular": True}):
            self.archive(VERSIONS[1], **options)
            self.install(VERSIONS[1], success=False)
            self.assertEqual(self.snapshot(), before)
        self.archive(VERSIONS[1])
        manifest = self.home / VERSIONS[1] / "sha256sums"
        original = manifest.read_text()
        manifest.write_text(original + original)
        self.install(VERSIONS[1], success=False)
        self.assertEqual(self.snapshot(), before)
        self.program.write_bytes(b"externally changed")
        self.install(VERSIONS[0], "-Uninstall", success=False)
        self.install(VERSIONS[0], "-ReplaceUnmanaged", success=False)
        self.assertEqual(self.program.read_bytes(), b"externally changed")
        shutil.copyfile(self.fixture[VERSIONS[0]], self.program)
        (self.receipt / "unrelated").write_bytes(b"preserve")
        self.install(VERSIONS[0], "-Uninstall", success=False)
        self.assertEqual((self.receipt / "unrelated").read_bytes(), b"preserve")

    def test_unmanaged_backup_and_path_lock(self) -> None:
        self.dest.mkdir()
        shutil.copyfile(self.fixture[VERSIONS[1]], self.program)
        original = self.program.read_bytes()
        lock = self.dest / ".sample-install.lock"
        lock.write_bytes(b"other installer")
        self.install(VERSIONS[0], "-ReplaceUnmanaged", success=False)
        self.assertEqual(lock.read_bytes(), b"other installer")
        lock.unlink()
        self.install(success=False)
        self.install(VERSIONS[0], "-Uninstall", success=False)
        self.assertEqual(self.program.read_bytes(), original)
        self.install(VERSIONS[0], "-ReplaceUnmanaged")
        [backup] = self.home.glob(".sample-unmanaged-*.exe")
        self.assertEqual(backup.read_bytes(), original)
        self.install(VERSIONS[0], "-Uninstall")
        self.assertEqual(backup.read_bytes(), original)

    def _raw_path(self, key: winreg.HKEYType) -> tuple[str, int] | None:
        try:
            return winreg.QueryValueEx(key, "Path")
        except FileNotFoundError:
            return None

    def _set_path(self, key: winreg.HKEYType, record: tuple[str, int] | None) -> None:
        if record is None:
            with suppress(FileNotFoundError):
                winreg.DeleteValue(key, "Path")
        else:
            value, kind = record
            winreg.SetValueEx(key, "Path", 0, kind, value)

    def test_registry_preserves_raw_kind_and_unrelated_entries(self) -> None:
        key = winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, "Environment", access=winreg.KEY_ALL_ACCESS)
        with key:
            initial = self._raw_path(key)
            raw = r"%TECTRUN_SYNTHETIC_ROOT%\bin"
            try:
                self._set_path(key, (raw, winreg.REG_EXPAND_SZ))
                self.install(SAMPLE_NO_MODIFY_PATH="0")
                self.assertEqual(self._raw_path(key), (str(self.dest) + ";" + raw, winreg.REG_EXPAND_SZ))
                edited = raw + r";C:\unrelated"
                self._set_path(key, (str(self.dest) + ";" + edited, winreg.REG_EXPAND_SZ))
                self.install(VERSIONS[0], "-Uninstall", SAMPLE_NO_MODIFY_PATH="0")
                self.assertEqual(self._raw_path(key), (edited, winreg.REG_EXPAND_SZ))

                self._set_path(key, None)
                self.install(SAMPLE_NO_MODIFY_PATH="0")
                self.assertEqual(self._raw_path(key), (str(self.dest), winreg.REG_EXPAND_SZ))
                self.install(VERSIONS[0], "-Uninstall", SAMPLE_NO_MODIFY_PATH="0")
                self.assertIsNone(self._raw_path(key))

                alias = "%TECTRUN_REGISTRY_TEST_ALIAS%"
                env = {"SAMPLE_NO_MODIFY_PATH": "0", "TECTRUN_REGISTRY_TEST_ALIAS": str(self.dest)}
                for kind in (winreg.REG_SZ, winreg.REG_EXPAND_SZ):
                    self._set_path(key, (alias, kind))
                    self.install(**env)
                    expected = alias if kind == winreg.REG_EXPAND_SZ else str(self.dest) + ";" + alias
                    self.assertEqual(self._raw_path(key), (expected, kind))
                    self.install(VERSIONS[0], "-Uninstall", **env)
                    self.assertEqual(self._raw_path(key), (alias, kind))
            finally:
                self._set_path(key, initial)

    def test_registry_keeps_duplicates_and_unrepresentable_paths(self) -> None:
        key = winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, "Environment", access=winreg.KEY_ALL_ACCESS)
        with key:
            initial = self._raw_path(key)
            raw = r"%TECTRUN_SYNTHETIC_ROOT%\bin"
            try:
                self._set_path(key, (raw, winreg.REG_SZ))
                self.install(SAMPLE_NO_MODIFY_PATH="0")
                duplicate = (str(self.dest) + ";" + raw + ";" + str(self.dest), winreg.REG_SZ)
                self._set_path(key, duplicate)
                self.install(VERSIONS[0], "-Uninstall", SAMPLE_NO_MODIFY_PATH="0")
                self.assertEqual(self._raw_path(key), duplicate)
                for directory in ("with;delimiter", "with%expansion%"):
                    path = self.home / directory
                    self.install(SAMPLE_NO_MODIFY_PATH="0", SAMPLE_INSTALL_DIR=str(path))
                    self.assertEqual(self._raw_path(key), duplicate)
                    self.install(
                        VERSIONS[0], "-Uninstall", SAMPLE_NO_MODIFY_PATH="0", SAMPLE_INSTALL_DIR=str(path)
                    )
                    self.assertEqual(self._raw_path(key), duplicate)
            finally:
                self._set_path(key, initial)

    def test_install_directory_acl_denial_is_retryable(self) -> None:
        self.install()
        before = self.snapshot()
        self._change_acl(self.dest, "(WD)")
        try:
            output = self.install(VERSIONS[1], success=False)
            self.assertIn("lock", output.lower())
            self.assertEqual(self.snapshot(), before)
            self.assertEqual(list(self.dest.glob(".sample-stage-*")), [])
        finally:
            self._change_acl(self.dest, None)
        self.install(VERSIONS[1])
        self.assertEqual(self.program.read_bytes(), self.fixture[VERSIONS[1]].read_bytes())

    def test_overlong_component_is_refused_before_mutation(self) -> None:
        self.install()
        before = self.snapshot()
        missing_parent = self.home / "uncreated"
        destination = missing_parent / ("x" * 256)
        output = self.install(VERSIONS[1], "-InstallDir", str(destination), success=False)
        self.assertIn("255 characters", output)
        self.assertFalse(missing_parent.exists())
        self.assertEqual(self.snapshot(), before)
        self.install(VERSIONS[1])
        self.install(VERSIONS[1], "-Uninstall")
        self.assertFalse(self.program.exists())

    def test_aggregate_long_path_follows_native_host_capability(self) -> None:
        self.install()
        before = self.snapshot()
        parts = ("a" * 100, "b" * 100, "c" * 80)
        probe_dir = self.home.joinpath("probe", *parts)
        destination = self.home.joinpath("other", *parts)
        # The shell can be long-path-aware even if this Python process is not.
        # Observe and clean the fixture via Win32's extended-length namespace.
        observed_destination = Path("\\\\?\\" + str(destination))
        for root in ("probe", "other"):
            self.addCleanup(self._remove_long_tree, self.home / root)
        classic_path_limit = 260
        self.assertGreater(len(str(destination)), classic_path_limit)
        # A legacy filesystem API can report an existing long path as missing.
        # Create the control through the native namespace before probing the shell.
        observed_probe = Path("\\\\?\\" + str(probe_dir))
        observed_probe.mkdir(parents=True)
        (observed_probe / "control.txt").write_text("long path control", encoding="ascii")
        probe = (
            "$ErrorActionPreference='Stop'; "
            "if ($PSVersionTable.PSEdition -eq 'Desktop') { 'limited'; return }; try { "
            "$content = [IO.File]::ReadAllText($env:TECTRUN_TEST_PROBE); "
            "if ($content -cne 'long path control') { throw 'Unexpected probe content' }; 'supported' "
            "} catch { $cause = $_.Exception.GetBaseException(); "
            "if ($cause -is [IO.PathTooLongException] -or $cause -is [IO.DirectoryNotFoundException] "
            "-or $cause -is [IO.FileNotFoundException]) "
            "{ 'limited' } else { throw } }"
        )
        capability = subprocess.check_output(
            [SHELL, "-NoProfile", "-Command", probe],
            env=self.env | {"TECTRUN_TEST_PROBE": str(probe_dir / "control.txt")},
            timeout=30,
        ).strip()
        self.assertIn(capability, {b"supported", b"limited"})
        if capability == b"limited":
            result = self.install(VERSIONS[1], "-InstallDir", str(destination), success=False)
            self.assertIn("host path limit", result)
            self.assertFalse((self.home / "other").exists())
            self.assertEqual(self.snapshot(), before)
            self.install(VERSIONS[1])
            self.assertEqual(self.program.read_bytes(), self.fixture[VERSIONS[1]].read_bytes())
        else:
            self.install(VERSIONS[1], "-InstallDir", str(destination))
            executable = observed_destination / "sample.exe"
            self.assertEqual(executable.read_bytes(), self.fixture[VERSIONS[1]].read_bytes())
            self.install(
                VERSIONS[1],
                "-Uninstall",
                "-InstallDir",
                str(destination),
                SAMPLE_DOWNLOAD_BASE="/offline",
            )
            self.assertFalse(executable.exists())
            self.assertEqual(self.snapshot(), before)

    @staticmethod
    def _remove_long_tree(root: Path) -> None:
        extended = Path("\\\\?\\" + str(root))
        if extended.is_dir():
            shutil.rmtree(extended)

    def test_uninstall_receipt_move_denial_restores_active_image(self) -> None:
        self.install()
        before = self.snapshot()
        # A rename may use DELETE on the object or DELETE_CHILD on its parent.
        # Deny both for the receipt while the executable retains its own DELETE.
        self._change_acl(self.dest, "(DC)")
        try:
            self._change_acl(self.receipt, "(DE)")
            try:
                output = self.install(VERSIONS[0], "-Uninstall", success=False)
                self.assertIn("Could not stage the installer receipt for uninstall", output)
                self.assertEqual(self.snapshot(), before)
                self.assertEqual(list(self.dest.glob(".sample-stage-*")), [])
            finally:
                self._change_acl(self.receipt, None)
        finally:
            self._change_acl(self.dest, None)
        self.install(VERSIONS[0], "-Uninstall", SAMPLE_DOWNLOAD_BASE=str(self.home / "offline"))
        self.assertFalse(self.program.exists())

    def _fault_command(self, scenario: str) -> tuple[list[str | Path], dict[str, str], Path]:
        marker = self.home / "boundary"
        fixture = Path(__file__).with_name("windows-uninstall-fault.ps1")
        command = self.command(
            fixture,
            "-Installer",
            str(self.home / VERSIONS[0] / "install.ps1"),
            "-InstallDir",
            str(self.dest),
            "-Scenario",
            scenario,
        )
        env = self.env | {
            "TECTRUN_TEST_BOUNDARY": str(marker),
            "TECTRUN_TEST_FOREIGN_BINARY": str(self.program),
        }
        return command, env, marker

    def _staged_uninstall(self, before: dict[str, str]) -> tuple[Path, Path]:
        [stage] = sorted(self.dest.glob(".sample-stage-*"))
        previous = stage / "previous.exe"
        journal = json.loads((stage / "recovery.txt").read_text(encoding="utf-8"))
        self.assertEqual(Path(journal["Executable"]), self.program)
        self.assertEqual(Path(journal["Previous"]), previous)
        self.assertEqual(Path(journal["State"]), self.receipt)
        self.assertEqual(journal["BinaryHash"], before[str(self.program).lower()])
        self.assertEqual(digest(previous), journal["BinaryHash"])
        self.assertEqual(journal["ReceiptHash"], before[str(self.receipt / "receipt.json").lower()])
        return stage, previous

    def _restore_and_retry(self, stage: Path, previous: Path, before: dict[str, str]) -> None:
        previous.rename(self.program)
        self.assertEqual(self.snapshot(), before)
        (stage / "recovery.txt").unlink()
        stage.rmdir()
        self.install(VERSIONS[0], "-Uninstall", SAMPLE_DOWNLOAD_BASE=str(self.home / "offline"))
        self.assertFalse(self.program.exists())
        self.assertFalse(self.receipt.exists())

    def test_uninstall_interruption_retains_evidence_and_allows_verified_retry(self) -> None:
        self.install()
        before = self.snapshot()
        command, env, marker = self._fault_command("interrupt")
        log = self.home / "uninstall-interrupt.log"
        with log.open("wb") as stream:
            child = subprocess.Popen(command, env=env, stdout=stream, stderr=subprocess.STDOUT)
            try:
                deadline = time.monotonic() + 20
                while not marker.exists() and child.poll() is None and time.monotonic() < deadline:
                    time.sleep(0.1)
                self.assertTrue(marker.exists(), log.read_bytes())
                self.assertIsNone(child.poll(), log.read_bytes())
                self.assertFalse(self.program.exists())
                self.assertFalse(self.receipt.exists())
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=10)
        self.assertNotEqual(child.returncode, 0)
        self.assertNotIn(b"has been uninstalled", log.read_bytes())
        lock = self.dest / ".sample-install.lock"
        pending = self.dest / ".sample-install-removing-created"
        stage, previous = self._staged_uninstall(before)
        self.assertEqual(digest(pending / "receipt.json"), before[str(self.receipt / "receipt.json").lower()])
        self.assertIn("lock", self.install(VERSIONS[0], "-Uninstall", success=False).lower())
        self.assertTrue(lock.is_file())
        lock.unlink()
        self.assertIn(
            "Incomplete earlier transaction", self.install(VERSIONS[0], "-Uninstall", success=False)
        )
        self.assertTrue(previous.is_file())
        pending.rename(self.receipt)
        self._restore_and_retry(stage, previous, before)

    def test_uninstall_failed_rollback_preserves_unrelated_file_and_backup(self) -> None:
        self.install()
        before = self.snapshot()
        command, env, marker = self._fault_command("rollback")
        self._change_acl(self.dest, "(DC)")
        try:
            self._change_acl(self.receipt, "(DE)")
            try:
                result = subprocess.run(
                    command,
                    env=env,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.STDOUT,
                    timeout=60,
                    check=False,
                )
            finally:
                self._change_acl(self.receipt, None)
        finally:
            self._change_acl(self.dest, None)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertTrue(marker.exists(), result.stdout)
        self.assertIn(b"Could not stage the installer receipt for uninstall", result.stdout)
        self.assertIn(b"Rollback incomplete", result.stdout)
        stage, previous = self._staged_uninstall(before)
        self.assertEqual(self.program.read_bytes(), b"unrelated executable arrived")
        self.assertIn(
            "Incomplete earlier transaction", self.install(VERSIONS[0], "-Uninstall", success=False)
        )
        self.assertEqual(self.program.read_bytes(), b"unrelated executable arrived")
        self.program.unlink()
        self._restore_and_retry(stage, previous, before)

    def _change_acl(self, path: Path, deny: str | None) -> None:
        identity = "[Security.Principal.WindowsIdentity]::GetCurrent().User.Value"
        sid = (
            subprocess.check_output([SHELL, "-NoProfile", "-Command", identity], timeout=30).decode().strip()
        )
        icacls = Path(os.environ["SYSTEMROOT"]) / "System32/icacls.exe"
        args = ["/remove:d", f"*{sid}"] if deny is None else ["/deny", f"*{sid}:{deny}"]
        subprocess.run([icacls, path, *args], capture_output=True, check=True, timeout=30)

    def quick(self, mode: str = "", **extra: str) -> subprocess.CompletedProcess[bytes]:
        (self.home / "resolved").unlink(missing_ok=True)
        command = self.command(self.home / VERSIONS[0] / "quick-install.ps1")
        env = self.env | {"TECTRUN_HTTP_MODE": mode} | extra
        return subprocess.run(
            command, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=60, check=False
        )

    def test_pinned_public_quick_install_and_false_success(self) -> None:
        release = self.home / VERSIONS[0]
        manifest = release / "installer-sha256sums"
        original_hash = manifest.read_text()
        for mode, extra in (
            ("partial", {}),
            ("selector", {}),
            ("", {"SAMPLE_UNINSTALL": "1"}),
            ("", {"SAMPLE_DOWNLOAD_BASE": str(release)}),
        ):
            result = self.quick(mode, **extra)
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertFalse(self.dest.exists())
            self.assertEqual(sorted(self.quick_dirs()), [])
        (self.home / "requests").unlink(missing_ok=True)
        result = self.quick()
        self.assertEqual(result.returncode, 0, result.stdout)
        requests = (self.home / "requests").read_text().splitlines()
        self.assertEqual(len(requests), 5, requests)
        self.assertTrue(all("/download/v1.2.3/" in request for request in requests[1:]), requests)
        self.assertEqual(self.program.read_bytes(), self.fixture[VERSIONS[0]].read_bytes())
        self.assertEqual(sorted(self.quick_dirs()), [])
        self.install(VERSIONS[0], "-Uninstall")
        for bad in (original_hash + original_hash, "0" * 64 + original_hash[64:]):
            manifest.write_text(bad)
            self.assertNotEqual(self.quick().returncode, 0)
        installer = release / "install.ps1"
        installer.write_text("param()\nexit 0\n", encoding="utf-8")
        manifest.write_text(f"{digest(installer)}  install.ps1\n", encoding="ascii")
        failed = self.quick()
        self.assertNotEqual(failed.returncode, 0, failed.stdout)
        directories = self.quick_dirs()
        self.assertEqual(len(directories), 1, directories)
        saved = next(iter(directories)) / "install.ps1"
        self.assertEqual(digest(saved), digest(installer))
        self.assertIn(b"-Public -Version v1.2.3", failed.stdout)
        self.assertIn(b"sample''s $ tools", failed.stdout)
        shutil.rmtree(saved.parent)
        installer.write_text("param([string] $)\n", encoding="utf-8")
        manifest.write_text(f"{digest(installer)}  install.ps1\n", encoding="ascii")
        failed = self.quick()
        self.assertNotEqual(failed.returncode, 0, failed.stdout)
        self.assertEqual(len(self.quick_dirs()), 1)
        self.assertIn(b"Installation was not confirmed", failed.stdout)

    def test_cleanup_denial_keeps_primary_download_error(self) -> None:
        try:
            result = self.quick("deny-cleanup")
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertTrue((self.home / "deny-ready").is_file(), result.stdout)
            self.assertIn(b"Could not clean Quick Install files", result.stdout)
            self.assertIn(
                b"Could not download https://github.com/example/sample/releases/download/v1.2.3/install.ps1",
                result.stdout,
            )
            self.assertFalse(self.program.exists())
        finally:
            (self.home / "deny-release").touch()
            deadline = time.monotonic() + 10
            while self.quick_dirs() and time.monotonic() < deadline:
                for path in self.quick_dirs():
                    with suppress(PermissionError):
                        shutil.rmtree(path)
                time.sleep(0.1)

    def test_real_console_cancellation_preserves_retry(self) -> None:
        script = self.home / VERSIONS[0] / "quick-install.ps1"
        command = self.command(script)
        log = self.home / "cancel.log"
        with log.open("wb") as stream:
            child = subprocess.Popen(
                command,
                env=self.env | {"TECTRUN_HTTP_MODE": "cancel"},
                stdout=stream,
                stderr=subprocess.STDOUT,
                creationflags=subprocess.CREATE_NEW_CONSOLE,
            )
            try:
                ready = self.home / "child-ready"
                deadline = time.monotonic() + 20
                while not ready.exists() and child.poll() is None and time.monotonic() < deadline:
                    time.sleep(0.1)
                self.assertTrue(ready.exists(), log.read_bytes())
                subprocess.run(
                    [sys.executable, "-m", "tests.test_windows", "--interrupt", str(child.pid)],
                    check=True,
                    timeout=10,
                )
                child.wait(timeout=12)
            finally:
                if child.poll() is None:
                    subprocess.run(
                        [
                            Path(os.environ["SYSTEMROOT"]) / "System32/taskkill.exe",
                            "/T",
                            "/F",
                            "/PID",
                            str(child.pid),
                        ],
                        capture_output=True,
                        timeout=10,
                        check=True,
                    )
        directories = self.quick_dirs()
        self.assertEqual(len(directories), 1, directories)
        saved = next(iter(directories)) / "install.ps1"
        self.assertEqual(saved.read_bytes(), (self.home / VERSIONS[0] / "install.ps1").read_bytes())
        self.assertEqual(list(saved.parent.glob("complete-*")), [])
        self.assertFalse(self.program.exists())
        self.assertIn(b"-Public -Version v1.2.3", log.read_bytes())
        sys.stdout.write(f"Native Ctrl+C Quick Install exit: {child.returncode}\n")


def load_tests(
    _loader: unittest.TestLoader, _tests: unittest.TestSuite, _pattern: str | None
) -> unittest.TestSuite:
    """Native tests run only through explicit qualification."""
    return unittest.TestSuite()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--interrupt", type=int, required=True)
    console_interrupt(parser.parse_args().interrupt)
