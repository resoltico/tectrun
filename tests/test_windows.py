# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Windows qualification against manifest-bound scripts, real files and processes."""

import argparse
import base64
import ctypes
import json
import os
import queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import warnings
import zipfile
from contextlib import ExitStack, suppress
from ctypes import wintypes
from hashlib import sha256
from pathlib import Path

from tectrun.publish import publish
from tectrun.render import bundle, verify
from tests.installer_contract import ADMISSION_CASES, OPERATION_OUTCOMES, manifest_cases, version_cases
from tests.product_observation import ProductSnapshot, observe_product_paths, seed_product_roots
from tests.test_localization import VECTORS, format_fixture, reordered_help_bundle

if sys.platform == "win32":
    import winreg

VERSIONS = ("1.2.3", "1.2.4", "1.2.5")
STANDARD_USER_CASES = (
    "test_install_directory_acl_denial_is_retryable",
    "test_overlong_component_is_refused_before_mutation",
    "test_aggregate_long_path_follows_native_host_capability",
    "test_uninstall_receipt_move_denial_restores_active_image",
    "test_saved_uninstall_stage_denial_has_a_guarded_manual_recovery",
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
        if (args.Length == 1 && args[0] == "--version") {
            string probeWrite = Environment.GetEnvironmentVariable("TECTRUN_TEST_PROBE_WRITE");
            if (probeWrite != null) System.IO.File.WriteAllText(probeWrite, "");
            string bytesFile = Environment.GetEnvironmentVariable("TECTRUN_TEST_VERSION_FILE");
            if (bytesFile == null) { Console.WriteLine("sample @VERSION@"); return 0; }
            int firstByte = Console.OpenStandardInput().ReadByte();
            if (firstByte != -1) {
                Console.Error.WriteLine("Version probe received stdin byte 0x{0:X2}.", firstByte);
                return 94;
            }
            string pidFile = Environment.GetEnvironmentVariable("TECTRUN_TEST_VERSION_WAIT_PID");
            if (pidFile != null) {
                int pid = System.Diagnostics.Process.GetCurrentProcess().Id;
                System.IO.File.WriteAllText(pidFile, pid.ToString());
                System.Threading.Thread.Sleep(120000);
                return 95;
            }
            if (Environment.GetEnvironmentVariable("TECTRUN_TEST_VERSION_NOISE") == "1") {
                var noise = new byte[8192];
                var error = Console.OpenStandardError();
                for (int i = 0; i < 128; i++) error.Write(noise, 0, noise.Length);
            }
            string errorFile = Environment.GetEnvironmentVariable("TECTRUN_TEST_VERSION_ERROR_FILE");
            if (errorFile != null) {
                byte[] error = System.IO.File.ReadAllBytes(errorFile);
                Console.OpenStandardError().Write(error, 0, error.Length);
            }
            byte[] data = System.IO.File.ReadAllBytes(bytesFile);
            Console.OpenStandardOutput().Write(data, 0, data.Length);
            return 0;
        }
        if (args.Length == 1 && args[0] == "--hold") {
            Console.WriteLine("ready");
            return Console.ReadLine() == "release" ? 0 : 3;
        }
        string invocation = Environment.GetEnvironmentVariable("TECTRUN_TEST_OTHER_INVOCATION");
        if (invocation != null) System.IO.File.WriteAllText(invocation, "");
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
                for (int i = 0; i < 400 && !File.Exists(Path.Combine(args[2], "deny-release")); i++)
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
            if (mode == "selector-exit") return 22;
            string flag = Path.Combine(root, "resolved");
            string version = File.Exists(flag) ? "1.2.4" : "1.2.3";
            File.WriteAllText(flag, "");
            string endpoint = repository + "tag/v" + version;
            if (mode == "selector") endpoint += "\nextra";
            if (mode == "selector-oversize") endpoint += new String('x', 5000);
            if (mode != "selector-no-sentinel") endpoint += "#TECTRUN-END";
            byte[] bytes = System.Text.Encoding.ASCII.GetBytes(endpoint);
            if (mode == "selector-binary") bytes[0] = 255;
            Console.OpenStandardOutput().Write(bytes, 0, bytes.Length);
            return 0;
        }
        if (!url.StartsWith(repository + "download/v1.2.3/", StringComparison.Ordinal)) return 91;
        string asset = url.Substring(url.LastIndexOf('/') + 1);
        string dest = args[Array.IndexOf(args, "--output") + 1];
        if (mode == "download-exit") return 22;
        if (mode == "hold-quick" && asset == "install.ps1") {
            File.WriteAllText(Path.Combine(root, "hold-ready"), dest);
            for (int i = 0; i < 1500 && !File.Exists(Path.Combine(root, "hold-release")); i++)
                Thread.Sleep(100);
            if (!File.Exists(Path.Combine(root, "hold-release"))) return 92;
        }
        if (mode == "cancel" && asset.StartsWith("cli-", StringComparison.Ordinal)) {
            File.WriteAllText(Path.Combine(root, "child-ready"), "");
            Thread.Sleep(20000);
            return 92;
        }
        File.Copy(Path.Combine(root, "1.2.3", asset), dest);
        if (((mode == "deny-cleanup" || mode == "deny-quick-after-commit") && asset == "install.ps1") ||
            (mode == "deny-saved-cleanup" && asset == "sha256sums")) {
            string cmd = "--deny-delete \"" + dest + "\" \"" + root + "\"";
            var start = new System.Diagnostics.ProcessStartInfo(
                System.Diagnostics.Process.GetCurrentProcess().MainModule.FileName, cmd);
            start.UseShellExecute = false;
            start.CreateNoWindow = true;
            using (System.Diagnostics.Process.Start(start)) {
                for (int i = 0; i < 50 && !File.Exists(Path.Combine(root, "deny-ready")); i++)
                    Thread.Sleep(100);
            }
            if (mode == "deny-cleanup") return 18;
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


def native_windows_target() -> str:
    """Return the fixture target for the native operating system."""
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.GetCurrentProcess.restype = wintypes.HANDLE
    kernel.IsWow64Process2.argtypes = (
        wintypes.HANDLE,
        ctypes.POINTER(wintypes.WORD),
        ctypes.POINTER(wintypes.WORD),
    )
    kernel.IsWow64Process2.restype = wintypes.BOOL
    process, native = wintypes.WORD(), wintypes.WORD()
    if not kernel.IsWow64Process2(kernel.GetCurrentProcess(), ctypes.byref(process), ctypes.byref(native)):
        raise ctypes.WinError(ctypes.get_last_error())
    return {0xAA64: "aarch64", 0x8664: "x86_64"}[native.value]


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
        identity = subprocess.check_output(
            [SHELL, "-NoProfile", "-Command", "[Security.Principal.WindowsIdentity]::GetCurrent().IsSystem"],
            timeout=30,
        )
        cls.is_system = identity.strip() == b"True"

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
            "TECTRUN_TEST_VERSION_FILE",
            "TECTRUN_TEST_VERSION_ERROR_FILE",
            "TECTRUN_TEST_VERSION_NOISE",
            "TECTRUN_TEST_VERSION_WAIT_PID",
            "TECTRUN_TEST_PROBE_WRITE",
            "TECTRUN_TEST_OTHER_INVOCATION",
        ):
            self.env.pop(key, None)
        self.env.update(
            PATH=str(self.tools) + ";" + self.env["PATH"],
            TEMP=str(self.home),
            TMP=str(self.home),
            TECTRUN_HTTP=str(self.home),
            TECTRUN_LANG="en",
            SAMPLE_INSTALL_DIR=str(self.dest),
            SAMPLE_NO_MODIFY_PATH="1",
        )
        self.quick_root = self.private_temp(self.home / "temp", self.env)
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

    def private_temp(self, path: Path, env: dict[str, str]) -> Path:
        path.mkdir()
        env.update(TEMP=str(path), TMP=str(path))
        if self.is_system:
            # GetTempPath2 honors SystemTemp for SYSTEM. Restrict its private root
            # before using this process-scoped override.
            icacls = Path(os.environ["SYSTEMROOT"]) / "System32/icacls.exe"
            subprocess.run(
                [
                    icacls,
                    path,
                    "/inheritance:r",
                    "/grant:r",
                    "*S-1-5-18:(OI)(CI)F",
                    "*S-1-5-32-544:(OI)(CI)F",
                ],
                capture_output=True,
                check=True,
                timeout=30,
            )
            env["SystemTemp"] = str(path)
        actual = subprocess.check_output(
            [
                SHELL,
                "-NoProfile",
                "-Command",
                "[Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes([IO.Path]::GetTempPath()))",
            ],
            env=env,
            timeout=30,
        ).strip()
        self.assertEqual(
            Path(base64.b64decode(actual).decode("utf-16-le")),
            path,
            "The selected host must use the private fixture temp root",
        )
        return path

    def quick_dirs(self) -> set[Path]:
        return set(self.quick_root.glob("tectrun-quick-*"))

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

    def test_localized_record_refusals_leave_installation_intact(self) -> None:
        self.install()
        original = self.program.read_bytes()
        self.program.write_bytes(b"locally modified executable")
        modified = self.snapshot()
        for locale, headline, remedy in (
            ("es", "ejecutable gestionado por el instalador ha cambiado", "Conserva e inspecciona"),
            ("de", "verwaltete ausführbare Datei wurde verändert", "Bewahren und prüfen Sie"),
            ("ja", "管理対象の実行ファイルが変更されています", "保持し、確認してください"),
        ):
            with self.subTest(locale=locale, refusal="modified"):
                result = self.install(VERSIONS[1], "-ReplaceUnmanaged", success=False, TECTRUN_LANG=locale)
                self.assertIn(headline, result)
                self.assertIn(remedy, result)
                self.assertEqual(self.snapshot(), modified)
        self.program.write_bytes(original)

        previous = self.dest
        self.dest = self.home / "relocated tools"
        previous.rename(self.dest)
        self.program = self.dest / self.program.name
        self.receipt = self.dest / self.receipt.name
        relocated = self.snapshot()
        uninstall = ("-Uninstall", "-InstallDir", str(self.dest))
        offline = str(self.home / "offline")
        quoted = str(previous).replace("'", "''")
        recovery_option = f"-InstallDir '{quoted}'"
        for locale, remedy, safeguard in (
            ("es", "Usa la opción de abajo", "puntos de reanálisis"),
            ("de", "unten angegebene Option", "Aliasse über Analysepunkte"),
            ("ja", "下のオプションを使ってください", "再解析ポイント経由の別名"),
        ):
            with self.subTest(locale=locale, refusal="moved"):
                result = self.install(
                    VERSIONS[0],
                    *uninstall,
                    success=False,
                    TECTRUN_LANG=locale,
                    SAMPLE_DOWNLOAD_BASE=offline,
                )
                self.assertIn(remedy, result)
                self.assertIn(safeguard, result)
                self.assertIn(recovery_option, result)
                self.assertEqual(self.snapshot(), relocated)
                self.assertFalse(previous.exists())

        receipt_path, seal_path = self.receipt / "receipt.json", self.receipt / "receipt.sha256"
        record = json.loads(receipt_path.read_bytes())
        record["PathEntry"] = str(previous)
        for owner in (record["Owner"], "other-sample"):
            with self.subTest(owner=owner):
                record["Owner"] = owner
                receipt_path.write_text(json.dumps(record), encoding="utf-8")
                seal_path.write_text(digest(receipt_path) + "\n", encoding="ascii")
                sealed = self.snapshot()
                result = self.install(VERSIONS[0], *uninstall, success=False, SAMPLE_DOWNLOAD_BASE=offline)
                if owner == "other-sample":
                    self.assertIn("The installation record has an invalid identity or flags.", result)
                    self.assertNotIn("-InstallDir", result)
                else:
                    self.assertIn(recovery_option, result)
                self.assertEqual(self.snapshot(), sealed)

    def test_receipt_inventory_refuses_unexpected_members_and_unsupported_schema(self) -> None:
        self.install()
        original = self.snapshot()
        target = self.home / "outside-receipt"
        target.mkdir()
        (target / "unrelated").write_bytes(b"untouched target")
        legal = self.receipt / "legal"
        for kind, name, category in (
            ("directory", "empty", "a directory the installer does not manage"),
            ("junction", "junction", "a reparse point"),
            ("file", "literal '$name.txt", "a file the installer does not manage"),
            ("file", "東京", "a file the installer does not manage"),
            ("file", "direction\u202e", "a file the installer does not manage"),
        ):
            with self.subTest(kind=kind, name=name):
                path = legal / name
                if kind == "junction":
                    subprocess.run(
                        [
                            SHELL,
                            "-NoProfile",
                            "-Command",
                            (
                                "New-Item -ItemType Junction -Path $env:FIXTURE_JUNCTION "
                                "-Target $env:FIXTURE_TARGET | Out-Null"
                            ),
                        ],
                        env=self.env | {"FIXTURE_JUNCTION": str(path), "FIXTURE_TARGET": str(target)},
                        check=True,
                        capture_output=True,
                        timeout=30,
                    )
                elif kind == "directory":
                    path.mkdir()
                else:
                    path.write_bytes(b"undisclosed contents")
                mode = path.lstat().st_file_attributes
                for version, args in ((VERSIONS[1], ()), (VERSIONS[0], ("-Uninstall",))):
                    result = self.install(version, *args, success=False)
                    self.assertIn(category, result)
                    self.assertIn(str(self.receipt), result)
                    if "\u202e" not in name:
                        self.assertIn(
                            "Unexpected installation record entry: " + str(Path("legal", name)), result
                        )
                    else:
                        self.assertNotIn("Unexpected installation record entry", result)
                    self.assertNotIn("undisclosed contents", result)
                    self.assertEqual(path.lstat().st_file_attributes, mode)
                    self.assertEqual((target / "unrelated").read_bytes(), b"untouched target")
                    self.assertEqual({name: digest(Path(name)) for name in original}, original)
                    if kind == "file":
                        self.assertEqual(path.read_bytes(), b"undisclosed contents")
                if kind == "file":
                    path.unlink()
                else:
                    path.rmdir()

        missing = legal / "NOTICE"
        legal_bytes = missing.read_bytes()
        missing.unlink()
        result = self.install(VERSIONS[0], "-Uninstall", success=False)
        self.assertIn("Required managed file is missing", result)
        self.assertIn(str(missing), result)
        self.assertNotIn("Unexpected installation record entry", result)
        missing.write_bytes(legal_bytes)

        receipt_path, seal_path = self.receipt / "receipt.json", self.receipt / "receipt.sha256"
        receipt = json.loads(receipt_path.read_bytes())
        receipt["Schema"] = "tectrun-windows-999"
        receipt_path.write_text(json.dumps(receipt), encoding="utf-8")
        seal_path.write_text(digest(receipt_path) + "\n", encoding="ascii")
        sealed = self.snapshot()
        result = self.install(VERSIONS[0], "-Uninstall", success=False)
        self.assertIn("The installation record has an invalid identity or flags.", result)
        self.assertEqual(self.snapshot(), sealed)

    def test_packaged_version_probe_preservation_observer(self) -> None:
        release = self.home / VERSIONS[0]
        arch = native_windows_target()
        asset = release / f"cli-{VERSIONS[0]}-{arch}.zip"
        candidate = self.home / "candidate.exe"
        with zipfile.ZipFile(asset) as archive:
            candidate.write_bytes(archive.read("publish-1.2.3/packed.exe"))
        app, data = seed_product_roots(self.home)
        working = self.home / "unrelated-working-directory"
        working.mkdir()
        settings = app / "settings.toml"

        def probe(**env: str) -> None:
            result = subprocess.run(
                [candidate, "--version"],
                env=self.env | env,
                cwd=working,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=20,
                check=True,
            )
            self.assertEqual(result.stdout, b"sample 1.2.3\r\n")
            self.assertEqual(result.stderr, b"")

        def assert_preserved(before: ProductSnapshot) -> None:
            self.assertEqual(observe_product_paths(app, data, working), before, "Probe changed fixture state")

        for contents in (None, b'theme = "night"', b"[] nonsense", b"schema = 90210"):
            with self.subTest(contents=contents):
                if contents is not None:
                    settings.write_bytes(contents)
                if contents == b'theme = "night"':
                    # The setting is read-only. The parent stays writable for the separate control.
                    settings.chmod(0o400)
                before = observe_product_paths(app, data, working)
                try:
                    probe()
                    assert_preserved(before)
                finally:
                    if contents == b'theme = "night"':
                        with suppress(FileNotFoundError):
                            settings.chmod(0o600)

        probe_write = app / "probe-wrote"
        before = observe_product_paths(app, data, working)
        probe(TECTRUN_TEST_PROBE_WRITE=str(probe_write))
        with self.assertRaisesRegex(AssertionError, "Probe changed fixture state"):
            assert_preserved(before)
        self.assertEqual(probe_write.read_bytes(), b"")

    def test_native_live_image_update_and_offline_cleanup(self) -> None:
        self.install(TECTRUN_LANG="de")
        original = self.program.read_bytes()
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.3\r\n")
        child = subprocess.Popen([self.program, "--hold"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        try:
            ready = queue.Queue()
            threading.Thread(target=lambda: ready.put(child.stdout.readline()), daemon=True).start()
            self.assertEqual(ready.get(timeout=10), b"ready\r\n")
            self.assertIsNone(child.poll())
            success, state = OPERATION_OUTCOMES["install cleanup failed"]
            self.install(
                VERSIONS[1], "-InstallDir", str(self.dest).upper(), TECTRUN_LANG="ja", success=success
            )
            self.assertEqual(state, "active")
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
        self.install(
            VERSIONS[0], "-Uninstall", SAMPLE_DOWNLOAD_BASE=str(self.home / "offline"), TECTRUN_LANG="zh-Hant"
        )
        self.assertFalse(self.program.exists())
        self.assertFalse(self.receipt.exists())
        self.assertFalse(retired.exists())
        self.assertFalse((self.home / "requests").exists())

    def test_archive_and_ownership_refusals(self) -> None:
        ancestor = self.home / "ordinary file"
        ancestor.write_bytes(b"untouched")
        blocked = ancestor / "tools"
        result = self.install(success=False, SAMPLE_INSTALL_DIR=str(blocked), TECTRUN_LANG="ar")
        self.assertIn("أحد الأدلة", result)
        self.assertIn("ليس دليلًا عاديًا", result)
        self.assertIn(str(ancestor), result)
        self.assertEqual(ancestor.read_bytes(), b"untouched")
        self.assertFalse((self.home / "requests").exists())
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
                    output = self.install(**env)
                    self.assertEqual("Open a new terminal" in output, kind == winreg.REG_SZ)
                    expected = alias if kind == winreg.REG_EXPAND_SZ else str(self.dest) + ";" + alias
                    self.assertEqual(self._raw_path(key), (expected, kind))
                    self.install(VERSIONS[0], "-Uninstall", **env)
                    self.assertEqual(self._raw_path(key), (alias, kind))
            finally:
                self._set_path(key, initial)

    def assert_version_change(self, previous: str, version: str, env: dict[str, str]) -> None:
        result = self.install(version, **env)
        self.assertIn(f"changed from {previous} to {version} at {self.program}.", result)
        self.assertNotIn("Open a new terminal", result)

    def test_lifecycle_preserves_product_state_and_retains_user_path(self) -> None:
        app, data = seed_product_roots(self.home)
        settings = app / "settings.toml"
        settings.write_bytes(b'theme = "night"\n')
        settings.chmod(0o400)
        self.addCleanup(settings.chmod, 0o600)
        sibling = self.dest / "operator notes"
        invocation = self.home / "unexpected-product-launch"
        env = {"SAMPLE_NO_MODIFY_PATH": "0", "TECTRUN_TEST_OTHER_INVOCATION": str(invocation)}
        original = observe_product_paths(app, data)

        def assert_product_state() -> None:
            self.assertEqual(observe_product_paths(app, data, sibling), original)
            self.assertFalse(invocation.exists())

        with winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, "Environment", access=winreg.KEY_ALL_ACCESS) as key:
            initial = self._raw_path(key)
            raw = r"%TECTRUN_SYNTHETIC_ROOT%\bin"
            recorded = (str(self.dest) + ";" + raw, winreg.REG_EXPAND_SZ)

            def assert_installed(version: str) -> None:
                self.assertEqual(self.program.read_bytes(), self.fixture[version].read_bytes())
                self.assertEqual(json.loads((self.receipt / "receipt.json").read_bytes())["Version"], version)
                self.assertEqual(self._raw_path(key), recorded)
                assert_product_state()

            try:
                self._set_path(key, (raw, winreg.REG_EXPAND_SZ))
                self.install(**env)
                self.assertEqual(
                    observe_product_paths(app, data), original, "Fresh install changed seeded product state"
                )
                sibling.write_bytes(b"keep beside the program")
                original |= observe_product_paths(sibling)
                assert_installed(VERSIONS[0])
                before = self.snapshot()
                self.archive(VERSIONS[1], identity=VERSIONS[0])
                self.install(VERSIONS[1], success=False, **env)
                self.assertEqual(self.snapshot(), before)
                self.assertEqual(self._raw_path(key), recorded)
                assert_product_state()
                self.archive(VERSIONS[1])
                for previous, version in ((VERSIONS[0], VERSIONS[1]), (VERSIONS[1], VERSIONS[0])):
                    self.assert_version_change(previous, version, env)
                    assert_installed(version)

                offline = env | {"SAMPLE_DOWNLOAD_BASE": str(self.home / "offline")}
                result = self.install(VERSIONS[0], "-Uninstall", **offline)
                self.assertIn("record listed this user PATH entry: " + str(self.dest), result)
                self.assertFalse(self.program.exists() or self.receipt.exists())
                self.assertFalse((self.home / "requests").exists())
                assert_product_state()
                self.install(VERSIONS[0], "-Uninstall", **offline)
                self.assertEqual(self._raw_path(key), recorded)
                self.install(**env)
                assert_installed(VERSIONS[0])
            finally:
                self._set_path(key, initial)

    def test_retained_user_path_distinguishes_opt_out_and_past_record(self) -> None:
        key = winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, "Environment", access=winreg.KEY_ALL_ACCESS)
        env = {"SAMPLE_NO_MODIFY_PATH": "0", "SAMPLE_DOWNLOAD_BASE": str(self.home / VERSIONS[0])}
        with key:
            initial = self._raw_path(key)
            raw = (r"C:\unrelated", winreg.REG_SZ)
            try:
                self._set_path(key, raw)
                self.install(**env)
                self._set_path(key, raw)
                result = self.install(VERSIONS[0], "-Uninstall", "-NoModifyPath", **env)
                self.assertIn("User PATH was left unchanged by request (-NoModifyPath", result)
                self.assertIn("record listed this user PATH entry: " + str(self.dest), result)
                self.assertIn("Check the current user PATH", result)
                self.assertIn("Uninstall discarded the installation record", result)
                self.assertNotIn("other files share this directory", result)
                self.assertEqual(self._raw_path(key), raw)

                preexisting = (str(self.dest) + ";" + raw[0], raw[1])
                self._set_path(key, preexisting)
                self.install(**env)
                sibling = self.dest / "keep"
                sibling.touch()
                result = self.install(VERSIONS[0], "-Uninstall", **env)
                self.assertIn("other files share this directory", result)
                self.assertIn("listed no PATH edit", result)
                self.assertNotIn("listed this user PATH entry", result)
                self.assertEqual(self._raw_path(key), preexisting)
                self.assertTrue(sibling.exists())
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
                result = self.install(VERSIONS[0], "-Uninstall", SAMPLE_NO_MODIFY_PATH="0")
                self.assertIn("Duplicate user PATH entries were left unchanged", result)
                self.assertNotIn("Remove the owned user PATH entry", result)
                self.assertEqual(self._raw_path(key), duplicate)
                for directory in ("with;delimiter", "with%expansion%"):
                    path = self.home / directory
                    self.install(SAMPLE_NO_MODIFY_PATH="0", SAMPLE_INSTALL_DIR=str(path))
                    self.assertEqual(self._raw_path(key), duplicate)
                    result = self.install(
                        VERSIONS[0], "-Uninstall", SAMPLE_NO_MODIFY_PATH="0", SAMPLE_INSTALL_DIR=str(path)
                    )
                    self.assertNotIn("User PATH was left unchanged by request (-NoModifyPath", result)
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

    def test_saved_uninstall_cleanup_denial_can_be_retried(self) -> None:
        self.install()
        pending = self.dest / ".sample-install-removing-created"
        command, env, marker = self._fault_command("cleanup")
        child = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            until = time.monotonic() + 15
            while not marker.exists() and child.poll() is None and time.monotonic() < until:
                time.sleep(0.1)
            self.assertTrue(marker.exists())
            notice = pending / "legal/NOTICE"
            original = notice.read_bytes()
            # A native Python file handle permits reads but denies deletion.
            with notice.open("rb"):
                marker.with_suffix(".release").touch()
                stdout, stderr = child.communicate(timeout=30)
                expected = OPERATION_OUTCOMES["uninstall cleanup failed"]
                state = "removed" if not self.program.exists() and not self.receipt.exists() else "active"
                self.assertEqual((child.returncode == 0, state), expected, stdout + stderr)
                self.assertIn(b"was removed. Cleanup is incomplete.", stderr)
                self.assertIn(str(pending).encode(), stderr)
                self.assertNotIn(b"has been uninstalled.", stdout)
                self.assertEqual(notice.read_bytes(), original)
        finally:
            marker.with_suffix(".release").touch()
            if child.poll() is None:
                child.communicate(timeout=30)
        result = self.install(VERSIONS[0], "-Uninstall")
        self.assertIn("Finished uninstall cleanup", result)
        self.assertFalse(pending.exists())
        self.assertFalse(self.dest.exists())

    def _uninstall_for_capture(
        self, checkpoint: str, *, native_cli: bool
    ) -> tuple[list[str | Path], dict[str, str], Path]:
        command, env, marker = self._fault_command(checkpoint)
        if not native_cli:
            return [*command, "-RawOutput"], env, marker
        installer = self.home / VERSIONS[0] / "install.ps1"
        instrumented = self.home / "paused-install.ps1"
        body = installer.read_bytes()
        boundary = b"            Remove-Item -LiteralPath $previous -Force"
        self.assertEqual(body.count(boundary), 1)
        pause = b"""
            $boundary = $env:TECTRUN_TEST_BOUNDARY
            [IO.File]::WriteAllText($boundary, 'paused before deleting the prior executable')
            for ($i = 0; $i -lt 200 -and -not [IO.File]::Exists("$boundary.release"); $i++) {
                Start-Sleep -Milliseconds 100
            }
"""
        instrumented.write_bytes(body.replace(boundary, pause + boundary))
        return (
            self.command(instrumented, "-Uninstall", "-InstallDir", str(self.dest), "-NoModifyPath"),
            env,
            marker,
        )

    def _deny_committed_uninstall_cleanup(self, checkpoint: str, member: str | None) -> Path:
        native_cli = checkpoint == "previous-cleanup"
        command, env, marker = self._uninstall_for_capture(checkpoint, native_cli=native_cli)
        marker.unlink(missing_ok=True)
        release = marker.with_suffix(".release")
        release.unlink(missing_ok=True)
        child = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            until = time.monotonic() + 60
            while not marker.exists() and child.poll() is None and time.monotonic() < until:
                time.sleep(0.1)
            if not marker.exists():
                if child.poll() is not None:
                    stdout, stderr = child.communicate()
                    self.fail(f"Installer exited before reaching {checkpoint}: {stdout + stderr!r}")
                self.fail(f"Installer did not reach {checkpoint} within 60 seconds")
            (stage,) = self.dest.glob(".sample-stage-*")
            with ExitStack() as obstruction:
                if member:
                    obstruction.enter_context((stage / member).open("rb"))
                else:
                    self._change_acl(self.dest, "(DC)")
                    obstruction.callback(self._change_acl, self.dest, None)
                    self._change_acl(stage, "(DE)")
                    obstruction.callback(self._change_acl, stage, None)
                release.touch()
                stdout, stderr = child.communicate(timeout=30)
        finally:
            release.touch()
            if child.poll() is None:
                child.communicate(timeout=30)

        state = "removed" if not self.program.exists() and not self.receipt.exists() else "active"
        self.assertEqual((child.returncode == 0, state), OPERATION_OUTCOMES["uninstall cleanup failed"])
        self.assertEqual(child.returncode, 1)
        plain = re.sub(rb"\x1b\[[0-9;]*m", b"", stderr)
        prose = b" ".join(b" ".join(line.rsplit(b" | ", 1)[-1] for line in plain.splitlines()).split())
        self.assertIn(b"Cleanup is incomplete", prose)
        self.assertNotIn(b"has been uninstalled.", stdout)
        self.assertEqual((stdout + stderr).count(b'{"Stage":'), 1)
        captured = stderr if native_cli else stdout
        (evidence,) = [line for line in captured.splitlines() if line.startswith(b'{"Stage":')]
        self.assertIn("資料".encode(), evidence)
        decoded = json.loads(evidence.decode("utf-8"))
        self.assertEqual(Path(decoded["Stage"]), stage)
        record = self.home / "uninstall-recovery.json"
        record.write_bytes(evidence)
        return record

    def _run_stage_recovery(
        self, record: Path, storage: Path | None = None
    ) -> subprocess.CompletedProcess[bytes]:
        arguments = ("-PreservationDirectory", str(storage)) if storage is not None else ()
        return subprocess.run(
            self.command(self.home / "move-uninstall-stage.ps1", "-RecordFile", str(record), *arguments),
            env=self.env,
            capture_output=True,
            timeout=60,
            check=False,
        )

    def _create_recovery_junction(self, junction: Path, target: Path) -> None:
        subprocess.run(
            [
                SHELL,
                "-NoProfile",
                "-Command",
                (
                    "New-Item -ItemType Junction -Path $env:FIXTURE_JUNCTION "
                    "-Target $env:FIXTURE_TARGET | Out-Null"
                ),
            ],
            env=self.env | {"FIXTURE_JUNCTION": str(junction), "FIXTURE_TARGET": str(target)},
            capture_output=True,
            timeout=30,
            check=True,
        )

    def _check_stage_recovery_refusals(self, stage: Path, record: Path, original: dict[str, bytes]) -> None:
        unexpected = stage / "unexpected.txt"
        unexpected.write_bytes(b"preserve")
        result = self._run_stage_recovery(record)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"Unexpected stage entry", result.stderr)
        self.assertEqual(unexpected.read_bytes(), b"preserve")
        unexpected.unlink()

        # A junction to the genuine stage must still be refused at the reported pathname.
        actual = stage.with_name("uninstall-stage-control")
        stage.rename(actual)
        self._create_recovery_junction(stage, actual)
        try:
            result = self._run_stage_recovery(record)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b"not an ordinary directory", result.stderr)
            self.assertEqual({item.name: item.read_bytes() for item in actual.iterdir()}, original)
        finally:
            stage.rmdir()
            actual.rename(stage)

        changed = json.loads(record.read_bytes())
        changed["ReceiptHash"] = "0" * 64
        bad_record = self.home / "unverified-recovery.json"
        bad_record.write_text(json.dumps(changed), encoding="utf-8")
        result = self._run_stage_recovery(bad_record)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"Recovery file could not be verified", result.stderr)
        self.assertEqual({item.name: item.read_bytes() for item in stage.iterdir()}, original)

    def _move_verified_stage(self, record: Path, storage: Path | None) -> Path:
        parent = storage or self.home
        initial = set(parent.glob(".tectrun-review-*"))
        result = self._run_stage_recovery(record, storage)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        (preserved,) = set(parent.glob(".tectrun-review-*")) - initial
        return preserved

    def _check_preservation_targets(self, stage: Path, record: Path, original: dict[str, bytes]) -> None:
        junction = self.home / "preservation-junction"
        self._create_recovery_junction(junction, self.home / "preserved 資料")
        try:
            for target, diagnostic in (
                (self.dest, b"must be outside the installation tree"),
                (junction, b"not an ordinary directory"),
            ):
                result = self._run_stage_recovery(record, target)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(diagnostic, result.stderr)
                self.assertEqual({item.name: item.read_bytes() for item in stage.iterdir()}, original)
        finally:
            junction.rmdir()

    def test_saved_uninstall_stage_denial_has_a_guarded_manual_recovery(self) -> None:
        release_guide = Path(__file__).parents[1] / "RELEASE.md"
        section = release_guide.read_text(encoding="utf-8").split("### Windows uninstall stage recovery", 1)[
            1
        ]
        procedure = section.split("~~~powershell\n", 1)[1].split("~~~", 1)[0]
        (self.home / "move-uninstall-stage.ps1").write_text(procedure, encoding="utf-8-sig")
        (self.home / "preserved 資料").mkdir()
        checkpoints = (
            ("previous-cleanup", "previous.exe", {"previous.exe", "recovery.txt"}),
            ("journal-cleanup", "recovery.txt", {"recovery.txt"}),
            ("stage-cleanup", None, set()),
        )
        for index, (checkpoint, member, names) in enumerate(checkpoints):
            with self.subTest(checkpoint=checkpoint):
                self.dest = self.home / f"資料 — e\u0301 {index}"
                self.program = self.dest / "sample.exe"
                self.receipt = self.dest / ".sample-install"
                self.env["SAMPLE_INSTALL_DIR"] = str(self.dest)
                pending = self.dest / ".sample-install-removing-created"
                self.install()
                receipt = (self.receipt / "receipt.json").read_bytes()
                record = self._deny_committed_uninstall_cleanup(checkpoint, member)
                evidence = json.loads(record.read_bytes())
                stage = Path(evidence["Stage"])
                self.assertEqual(Path(evidence["Pending"]), pending)
                original = {item.name: item.read_bytes() for item in stage.iterdir()}
                self.assertEqual(set(original), names)
                output = self.install(VERSIONS[0], "-Uninstall", success=False)
                self.assertIn(str(stage), output)
                self.assertEqual((pending / "receipt.json").read_bytes(), receipt)

                if member == "previous.exe":
                    self._check_stage_recovery_refusals(stage, record, original)
                    self._check_preservation_targets(stage, record, original)
                with ExitStack() as restrictions:
                    storage = None
                    if member == "recovery.txt":
                        storage = self.home / "preserved 資料"
                        self._change_acl(self.home, "(AD)")
                        restrictions.callback(self._change_acl, self.home, None)
                        with self.assertRaises(PermissionError):
                            (self.home / "denied-sibling").mkdir()
                        result = self._run_stage_recovery(record)
                        self.assertNotEqual(result.returncode, 0)
                        self.assertEqual({item.name: item.read_bytes() for item in stage.iterdir()}, original)
                    preserved = self._move_verified_stage(record, storage)
                    self.assertFalse(stage.exists())
                    self.assertEqual({item.name: item.read_bytes() for item in preserved.iterdir()}, original)
                    output = self.install(VERSIONS[0], "-Uninstall")
                    self.assertIn("Finished uninstall cleanup", output)
                    self.assertFalse(pending.exists())
                    self.assertEqual(
                        (True, "active" if self.dest.exists() else "removed"),
                        OPERATION_OUTCOMES["completed uninstall"],
                    )

    def test_saved_install_cleanup_denial_reports_active_receipt(self) -> None:
        script = self.home / VERSIONS[0] / "install.ps1"
        command = self.command(script, "-Public", "-Version", VERSIONS[0], "-NoModifyPath")
        try:
            result = subprocess.run(
                command,
                env=self.env | {"TECTRUN_HTTP_MODE": "deny-saved-cleanup"},
                capture_output=True,
                timeout=60,
                check=False,
            )
            state = "active" if self.program.exists() and self.receipt.exists() else "removed"
            expected = OPERATION_OUTCOMES["install cleanup failed"]
            self.assertEqual((result.returncode == 0, state), expected, result.stdout + result.stderr)
            self.assertIn(b"Cleanup is incomplete.", result.stderr)
            self.assertNotIn(b" is installed at ", result.stdout)
            (retained,) = self.quick_root.glob("tectrun-*")
            self.assertIn(str(retained).encode(), result.stderr)
            self.assertEqual(self.program.read_bytes(), self.fixture[VERSIONS[0]].read_bytes())
            self.assertEqual(
                json.loads((self.receipt / "receipt.json").read_bytes())["BinaryHash"], digest(self.program)
            )
        finally:
            (self.home / "deny-release").touch()
        self.install()
        self.install(VERSIONS[0], "-Uninstall")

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
                self.assertIn("Could not stage the installation record for uninstall", output)
                state = "previous" if self.snapshot() == before else "changed"
                self.assertEqual((False, state), OPERATION_OUTCOMES["refused or restored"])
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
        self.assertIn(b"Could not stage the installation record for uninstall", result.stdout)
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

    def test_localized_help_and_diagnostics_use_independent_native_streams(self) -> None:
        installer = self.home / VERSIONS[0] / "install.ps1"
        for override, tag in VECTORS["overrides"].items():
            with self.subTest(override=override):
                env = self.env | {"TECTRUN_LANG": override}
                result = subprocess.run(
                    self.command(installer, "-Help"),
                    env=env,
                    encoding="utf-8",
                    capture_output=True,
                    timeout=30,
                    check=False,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stderr, "")
                self.assertIn(VECTORS["anchors"][tag][0], result.stdout)
                self.assertIn("Grid’s Fixture ' $ " + chr(96) + " Ω", result.stdout)

        for tag, (_, _, diagnostic) in VECTORS["anchors"].items():
            with self.subTest(tag=tag):
                result = subprocess.run(
                    self.command(installer, "-Version", "1.0.0"),
                    env=self.env | {"TECTRUN_LANG": tag},
                    encoding="utf-8",
                    capture_output=True,
                    timeout=30,
                    check=False,
                )
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertEqual(result.stdout, "")
                self.assertIn(diagnostic, result.stderr)
                self.assertFalse(self.dest.exists())

    def test_localized_path_wording_and_printed_offline_uninstall(self) -> None:
        release = self.home / VERSIONS[0]
        destination = self.home / "العربية O'Brien e\u0301 東京"
        result = self.install(SAMPLE_INSTALL_DIR=str(destination), TECTRUN_LANG="ar")
        self.assertIn("لم يتغير متغير PATH الخاص بالمستخدم.", result)
        self.assertIn(f"\u2068{destination / 'sample.exe'}\u2069", result)
        self.assertEqual(result.count("https://github.com/example/sample/releases/tag/v1.2.3"), 1)
        self.assertNotIn(" --help", result)
        quoted = str(destination).replace("'", "''")
        lines = result.splitlines()
        uninstall = next(line for line in lines if line.startswith("& .\\install.ps1 -Uninstall"))
        self.assertEqual(uninstall, f"& .\\install.ps1 -Uninstall -InstallDir '{quoted}'")
        subprocess.run(
            [SHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", uninstall],
            cwd=release,
            env=self.env | {"SAMPLE_DOWNLOAD_BASE": "Z:\\offline", "TECTRUN_LANG": "es"},
            capture_output=True,
            timeout=30,
            check=True,
        )
        self.assertFalse(destination.exists())
        error = self.install(VERSIONS[0], "-InstallDir", "relative", success=False, TECTRUN_LANG="es")
        self.assertIn("Se requiere una ruta absoluta en una unidad local.", error)
        self.assertFalse(self.dest.exists())

    def test_top_level_saved_scripts_own_utf8_pipes(self) -> None:
        release = self.home / VERSIONS[0]
        quick_refusal = "公開リリース" if os.name == "nt" else "Windows が必要です"
        encodings = ("ASCII",) if os.name == "nt" else ("ASCII", "Unicode")
        for encoding in encodings:
            for script, arguments, status, expected in (
                ("install.ps1", ("-Help",), 0, VECTORS["anchors"]["ja"][0]),
                ("install.ps1", ("-Version", "1.0.0"), 1, VECTORS["anchors"]["ja"][2]),
                ("quick-install.ps1", (), 1, quick_refusal),
            ):
                with self.subTest(script=script, arguments=arguments, encoding=encoding):
                    # Set the genuine console encoding before the entrypoint runs, without adding
                    # a PowerShell caller frame or changing the qualification runner's console.
                    original = (release / script).read_text(encoding="utf-8-sig")
                    marker = "function Test-InstallerCliOutput("
                    self.assertEqual(original.count(marker), 1)
                    fixture = self.home / script
                    fixture.write_text(
                        original.replace(
                            marker, f"[Console]::OutputEncoding = [Text.Encoding]::{encoding}\n{marker}"
                        ),
                        encoding="utf-8-sig",
                    )
                    result = subprocess.run(
                        self.command(fixture, *arguments),
                        env=self.env | {"TECTRUN_LANG": "ja", "SAMPLE_DOWNLOAD_BASE": "ambient"},
                        creationflags=subprocess.CREATE_NEW_CONSOLE if os.name == "nt" else 0,
                        encoding="utf-8",
                        capture_output=True,
                        timeout=30,
                        check=False,
                    )
                    self.assertEqual(result.returncode, status, result.stdout + result.stderr)
                    output, empty = (
                        (result.stdout, result.stderr) if status == 0 else (result.stderr, result.stdout)
                    )
                    self.assertEqual(empty, "")
                    self.assertIn(expected, output)
                    self.assertNotIn("???", output)
                    self.assertNotIn("\x00", output)
                    self.assertNotIn("\ufeff", output)

    def test_in_process_scripts_use_caller_owned_console_writers(self) -> None:
        release = self.home / VERSIONS[0]
        quick_refusal = "DOWNLOAD_BASE" if os.name == "nt" else "Windows"
        command = """
            [Console]::OutputEncoding = [Text.Encoding]::ASCII
            $osOut = [Console]::Out
            $osError = [Console]::Error
            $outBytes = [IO.MemoryStream]::new()
            $errorBytes = [IO.MemoryStream]::new()
            $encoding = if ($env:TECTRUN_TEST_WRITER -eq 'same') {
                [Console]::OutputEncoding
            } else { [Text.UTF8Encoding]::new($false) }
            $output = [IO.StreamWriter]::new($outBytes, $encoding)
            $failure = [IO.StreamWriter]::new($errorBytes, $encoding)
            $output.AutoFlush = $true
            $failure.AutoFlush = $true
            [Console]::SetOut($output)
            [Console]::SetError($failure)
            $expectedOut = [Console]::Out
            $expectedError = [Console]::Error
            try {
                & $env:TECTRUN_TEST_INSTALLER -Help
                & $env:TECTRUN_TEST_INSTALLER -Version 1.0.0
                if ($LASTEXITCODE -ne 1) { exit 91 }
                & $env:TECTRUN_TEST_QUICK
                if ($LASTEXITCODE -ne 1) { exit 92 }
                $installerError = @(& $env:TECTRUN_TEST_INSTALLER -Version 1.0.0 2>&1)
                $quickError = @(& $env:TECTRUN_TEST_QUICK 2>&1)
                if ($installerError.Count -ne 1 -or $quickError.Count -ne 1 -or
                    $installerError[0] -isnot [Management.Automation.ErrorRecord] -or
                    $quickError[0] -isnot [Management.Automation.ErrorRecord]) { exit 93 }
                if ($LASTEXITCODE -ne 1 -or [Console]::OutputEncoding.CodePage -ne 20127 -or
                    -not [object]::ReferenceEquals($expectedOut,[Console]::Out) -or
                    -not [object]::ReferenceEquals($expectedError,[Console]::Error)) { exit 92 }
            } finally {
                [Console]::SetOut($osOut)
                [Console]::SetError($osError)
            }
            foreach ($stream in @($outBytes, $errorBytes)) {
                $osOut.WriteLine([Convert]::ToBase64String($stream.ToArray()))
            }
            exit 0
        """
        for writer in ("same", "utf8"):
            with self.subTest(writer=writer):
                result = subprocess.run(
                    [SHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", command],
                    env=self.env
                    | {
                        "TECTRUN_TEST_INSTALLER": str(release / "install.ps1"),
                        "TECTRUN_TEST_QUICK": str(release / "quick-install.ps1"),
                        "TECTRUN_TEST_WRITER": writer,
                        "TECTRUN_LANG": "ja",
                        "SAMPLE_DOWNLOAD_BASE": "ambient",
                    },
                    creationflags=subprocess.CREATE_NEW_CONSOLE if os.name == "nt" else 0,
                    encoding="utf-8",
                    capture_output=True,
                    timeout=30,
                    check=False,
                )
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(result.stderr, "")
                self.assertEqual(len(result.stdout.splitlines()), 2, result.stdout)
                help_text, diagnostics = (
                    base64.b64decode(line, validate=True).decode("utf-8")
                    for line in result.stdout.splitlines()
                )
                self.assertIn("-Version X.Y.Z", help_text)
                self.assertIn("v1.2.3", diagnostics)
                self.assertIn(quick_refusal, diagnostics)
                if writer == "utf8":
                    self.assertIn(VECTORS["anchors"]["ja"][0], help_text)
                    self.assertIn(VECTORS["anchors"]["ja"][2], diagnostics)
                else:
                    self.assertTrue(help_text.isascii())
                    self.assertTrue(diagnostics.isascii())

    def test_quick_install_classifies_native_exits_under_both_preferences(self) -> None:
        release = self.home / VERSIONS[0]
        installed = release / "install.ps1"
        installed.write_bytes((self.home / VERSIONS[1] / "install.ps1").read_bytes())
        (release / "installer-sha256sums").write_text(f"{digest(installed)}  install.ps1\n", encoding="ascii")
        command = """
            $expected = $env:TECTRUN_TEST_NATIVE_ERRORS -eq '1'
            $PSNativeCommandUseErrorActionPreference = $expected
            try {
                & ([scriptblock]::Create([IO.File]::ReadAllText($env:TECTRUN_QUICK_FIXTURE)))
                exit 92
            } catch {
                if ($PSNativeCommandUseErrorActionPreference -ne $expected) { exit 93 }
                $bytes = [Text.Encoding]::UTF8.GetBytes($_.Exception.Message)
                [Console]::Error.WriteLine([Convert]::ToBase64String($bytes))
                exit 1
            }
        """
        for enabled in ("0", "1"):
            for mode, diagnostic in (
                ("selector-exit", "最新の安定したリリースを選択"),
                ("download-exit", "をダウンロードできません"),
                ("", "インストールの完了を確認できませんでした"),
            ):
                with self.subTest(enabled=enabled, mode=mode):
                    (self.home / "resolved").unlink(missing_ok=True)
                    result = subprocess.run(
                        [SHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", command],
                        env=self.env
                        | {
                            "TECTRUN_LANG": "ja",
                            "TECTRUN_TEST_NATIVE_ERRORS": enabled,
                            "TECTRUN_QUICK_FIXTURE": str(release / "quick-install.ps1"),
                            "TECTRUN_HTTP_MODE": mode,
                        },
                        encoding="utf-8",
                        capture_output=True,
                        timeout=60,
                        check=False,
                    )
                    self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                    caught = base64.b64decode(result.stderr.splitlines()[-1]).decode("utf-8")
                    self.assertIn(diagnostic, caught)
                    self.assertNotIn("NativeCommandExitException", caught)
                    self.assertFalse(self.program.exists())
                    if mode:
                        self.assertEqual(self.quick_dirs(), set())
                    else:
                        (saved,) = self.quick_dirs()
                        self.assertEqual((saved / "install.ps1").read_bytes(), installed.read_bytes())
                        self.assertIn("-Public -Version v1.2.3", result.stdout)
                        shutil.rmtree(saved)

    def test_latest_selector_byte_contract(self) -> None:
        release = self.home / VERSIONS[0]
        encodings = ("ASCII", "UTF8") if os.name == "nt" else ("ASCII", "UTF8", "Unicode")
        command = """
            $encoding = switch ($env:TECTRUN_TEST_ENCODING) {
                'ASCII' { [Text.Encoding]::ASCII }
                'Unicode' { [Text.Encoding]::Unicode }
                default { [Text.Encoding]::UTF8 }
            }
            [Console]::OutputEncoding = $encoding
            try {
                & ([scriptblock]::Create([IO.File]::ReadAllText($env:TECTRUN_QUICK_FIXTURE)))
                exit 92
            } catch {
                if ([Console]::OutputEncoding.CodePage -ne $encoding.CodePage) { exit 93 }
                $payload = [Text.Encoding]::UTF8.GetBytes($_.Exception.Message)
                $bytes = [Text.Encoding]::ASCII.GetBytes([Convert]::ToBase64String($payload))
                [Console]::OpenStandardError().Write($bytes, 0, $bytes.Length)
                exit 1
            }
        """
        for encoding in encodings:
            for fixture_mode in (
                "download-exit",
                "selector-exit",
                "selector",
                "selector-binary",
                "selector-no-sentinel",
                "selector-oversize",
            ):
                with self.subTest(encoding=encoding, mode=fixture_mode):
                    (self.home / "resolved").unlink(missing_ok=True)
                    (self.home / "requests").unlink(missing_ok=True)
                    result = subprocess.run(
                        [SHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", command],
                        env=self.env
                        | {
                            "TECTRUN_TEST_ENCODING": encoding,
                            "TECTRUN_QUICK_FIXTURE": str(release / "quick-install.ps1"),
                            "TECTRUN_HTTP_MODE": fixture_mode,
                        },
                        creationflags=subprocess.CREATE_NEW_CONSOLE if os.name == "nt" else 0,
                        capture_output=True,
                        timeout=30,
                        check=False,
                    )
                    self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                    decoded = base64.b64decode(result.stderr, validate=True).decode("utf-8")
                    root = "https://github.com/example/sample/releases/"
                    expected = [root + "latest"]
                    if fixture_mode == "download-exit":
                        expected.append(root + "download/v1.2.3/install.ps1")
                        self.assertIn("Could not download", decoded)
                    else:
                        self.assertIn("Could not select the latest stable release", decoded)
                    self.assertEqual((self.home / "requests").read_text().splitlines(), expected)
                    self.assertEqual(self.quick_dirs(), set())

    def test_manifest_and_version_byte_contracts(self) -> None:
        release = self.home / VERSIONS[0]
        manifest = release / "sha256sums"
        original = manifest.read_bytes()
        with winreg.OpenKey(
            winreg.HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"
        ) as key:
            native, _ = winreg.QueryValueEx(key, "PROCESSOR_ARCHITECTURE")
        suffix = {"arm64": "aarch64", "amd64": "x86_64"}[native.lower()]
        name = f"cli-{VERSIONS[0]}-{suffix}.zip"
        entries = {
            line.split()[1].decode("ascii"): line.split()[0].decode("ascii") for line in original.splitlines()
        }
        other = b"".join(line + b"\n" for line in original.splitlines() if name.encode() not in line)
        for label, data, accepted in manifest_cases(name, entries[name]):
            with self.subTest(manifest=label):
                manifest.write_bytes(
                    other + data if label in ("no terminator", "lone final CR") else data + other
                )
                self.install(success=accepted)
                if accepted:
                    self.install(VERSIONS[0], "-Uninstall")
                self.assertFalse(self.dest.exists())
        manifest.write_bytes(original)

        payload = self.home / "probe-version.bin"
        for label, data, _, accepted in version_cases(VERSIONS[0]):
            with self.subTest(version=label):
                payload.write_bytes(data)
                result = subprocess.run(
                    self.command(release / "install.ps1"),
                    input=b"the probe must not read this\n",
                    env=self.env
                    | {
                        "SAMPLE_DOWNLOAD_BASE": str(release),
                        "TECTRUN_TEST_VERSION_FILE": str(payload),
                        "TECTRUN_TEST_VERSION_NOISE": "1",
                    },
                    capture_output=True,
                    timeout=60,
                    check=False,
                )
                self.assertEqual(result.returncode == 0, accepted, result.stdout + result.stderr)
                if accepted:
                    self.install(VERSIONS[0], "-Uninstall")
                self.assertFalse(self.dest.exists())

    def test_version_refusal_displays_bounded_inert_stdout_and_stderr(self) -> None:
        release = self.home / VERSIONS[0]
        stdout = self.home / "probe-version.bin"
        stderr = self.home / "probe-error.bin"
        env = self.env | {
            "SAMPLE_DOWNLOAD_BASE": str(release),
            "TECTRUN_TEST_VERSION_FILE": str(stdout),
            "TECTRUN_TEST_VERSION_ERROR_FILE": str(stderr),
        }
        cases = (
            (
                b"Verbose fixture\r\nsample 1.2.3\n",
                b"",
                'stdout: "Verbose fixture\\u000D\\u000Asample 1.2.3\\u000A"; stderr: ""',
            ),
            (b"", b"error: \xff\x1b[31m\xe7", 'stdout: ""; stderr: "error: �\\u001B[31m�"'),
            (
                b"x" * 4095 + "猫".encode() + b"dropped" * 65536,
                b"other\x00\xe2\x80\xae",
                'stdout: "' + "x" * 4095 + '"…; stderr: "other\\u0000\\u202E"',
            ),
        )
        for out, err, expected in cases:
            with self.subTest(sample=expected[:40]):
                stdout.write_bytes(out)
                stderr.write_bytes(err)
                result = subprocess.run(
                    self.command(release / "install.ps1"),
                    env=env,
                    encoding="utf-8",
                    capture_output=True,
                    timeout=30,
                    check=False,
                )
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn("(exit 0). " + expected, result.stderr)
                self.assertNotIn("stdout:", result.stdout)
                self.assertNotIn("\x1b", result.stderr)
                self.assertFalse(self.dest.exists())

    def _probe_with_bom_bearing_caller_input(self, **extra: str) -> subprocess.CompletedProcess[bytes]:
        release = self.home / VERSIONS[1]
        expected = self.home / "expected-version"
        expected.write_bytes(b"sample 1.2.4\r\n")
        command = """
            $originalEncoding = [Console]::InputEncoding
            $originalReader = [Console]::In
            try {
                [Console]::InputEncoding = [Text.UTF8Encoding]::new($true)
                $encoding = [Console]::InputEncoding
                if ([Convert]::ToBase64String($encoding.GetPreamble()) -cne '77u/') {
                    throw 'The fixture could not set a BOM-bearing console input encoding.'
                }
                [Console]::SetIn([IO.StringReader]::new('caller managed reader'))
                $reader = [Console]::In
                & $env:TECTRUN_TEST_INSTALLER
                $status = $LASTEXITCODE
                $after = [Console]::InputEncoding
                if (-not [object]::ReferenceEquals($reader,[Console]::In) -or
                    [Console]::In.ReadToEnd() -cne 'caller managed reader' -or
                    $after.CodePage -ne $encoding.CodePage -or
                    [Convert]::ToBase64String($after.GetPreamble()) -cne '77u/') {
                    throw 'The installer changed the caller console input reader or encoding.'
                }
                exit $status
            } finally {
                [Console]::InputEncoding = $originalEncoding
                [Console]::SetIn($originalReader)
            }
        """
        return subprocess.run(
            [SHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", command],
            env=self.env
            | {
                "SAMPLE_DOWNLOAD_BASE": str(release),
                "TECTRUN_TEST_INSTALLER": str(release / "install.ps1"),
                "TECTRUN_TEST_VERSION_FILE": str(expected),
                **extra,
            },
            input=b"nonempty native caller stdin\n",
            creationflags=subprocess.CREATE_NEW_CONSOLE,
            capture_output=True,
            timeout=60,
            check=False,
        )

    def test_probe_receives_first_byte_eof_with_bom_bearing_caller_encoding(self) -> None:
        self.install()
        before = self.snapshot()
        result = self._probe_with_bom_bearing_caller_input()
        if b"Version probe received stdin byte" in b" ".join(result.stderr.split()):
            self.assertEqual(self.snapshot(), before)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.program.read_bytes(), self.fixture[VERSIONS[1]].read_bytes())
        self.install(VERSIONS[1], "-Uninstall", SAMPLE_DOWNLOAD_BASE=str(self.home / "offline"))

    def test_probe_timeout_preserves_caller_input_and_reaps_the_child(self) -> None:
        self.install()
        before = self.snapshot()
        pid_file = self.home / "version-probe.pid"
        result = self._probe_with_bom_bearing_caller_input(TECTRUN_TEST_VERSION_WAIT_PID=str(pid_file))
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(b"Timed out checking the downloaded program version", result.stderr)
        self.assertEqual(self.snapshot(), before)
        pid = int(pid_file.read_text(encoding="ascii"))
        probe_command = f"if (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {{ 'running' }} "
        probe_state = subprocess.check_output(
            [SHELL, "-NoProfile", "-Command", probe_command + "else { 'reaped' }"], timeout=10
        )
        self.assertEqual(probe_state.strip(), b"reaped")
        self.install(VERSIONS[0], "-Uninstall", SAMPLE_DOWNLOAD_BASE=str(self.home / "offline"))

    def test_admission_matrix(self) -> None:
        release = self.home / VERSIONS[0]
        switches = {
            "public": ["-Public"],
            "uninstall": ["-Uninstall"],
            "replace": ["-ReplaceUnmanaged"],
            "version": ["-Version", VERSIONS[0]],
        }
        for label, flags, settings, accepted in ADMISSION_CASES:
            with self.subTest(case=label):
                (self.home / "requests").unlink(missing_ok=True)
                env = {"SAMPLE_DOWNLOAD_BASE": ""}
                env.update(
                    {
                        f"SAMPLE_{key}": str(release) if value == "local" else value
                        for key, value in settings.items()
                    }
                )
                result = self.install(
                    VERSIONS[0], *(arg for flag in flags for arg in switches[flag]), success=accepted, **env
                )
                if "UNINSTALL" in settings:
                    self.assertIn("Remove SAMPLE_UNINSTALL=1", result)
                if accepted and "uninstall" not in flags:
                    self.assertTrue(self.program.exists())
                    self.install(VERSIONS[0], "-Uninstall", SAMPLE_DOWNLOAD_BASE=str(self.home / "offline"))
                else:
                    self.assertFalse(self.dest.exists())
                    self.assertFalse((self.home / "requests").exists())

    def test_uninstall_binding_refuses_missing_version_and_accepts_false_switches(self) -> None:
        self.install()
        before = self.snapshot()
        result = subprocess.run(
            self.command(self.home / VERSIONS[0] / "install.ps1", "-Uninstall", "-Version", "-NoModifyPath"),
            env=self.env,
            capture_output=True,
            timeout=30,
            check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertRegex(result.stderr, rb"MissingArgument|Missing an argument")
        self.assertEqual(result.stdout, b"")
        self.assertEqual(self.snapshot(), before)
        script = str(self.home / VERSIONS[0] / "install.ps1").replace("'", "''")
        result = subprocess.run(
            [
                SHELL,
                "-NoLogo",
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                f"& '{script}' -Uninstall -Public:$false -ReplaceUnmanaged:$false -NoModifyPath",
            ],
            env=self.env | {"SAMPLE_VERSION": "0.0.1"},
            capture_output=True,
            timeout=30,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(self.program.exists())
        self.assertFalse(self.receipt.exists())
        self.assertFalse((self.home / "requests").exists())

    def test_windows_reserved_destinations_fail_before_acquisition(self) -> None:
        for directory in ("aUx.txt", "safe/COM¹.log/child", "LPT²", "NuL.tar.gz"):
            for action in ((), ("-Uninstall",)):
                with self.subTest(directory=directory, action=action):
                    result = self.install(
                        VERSIONS[0],
                        "-InstallDir",
                        str(self.home) + "/" + directory,
                        *action,
                        SAMPLE_DOWNLOAD_BASE=str(self.home / "offline"),
                        success=False,
                    )
                    self.assertIn("Windows reserves this path component", result)
                    self.assertNotIn("checksum", result.lower())
                    self.assertFalse((self.home / "safe").exists())
                    self.assertFalse((self.home / "requests").exists())
        near_match = self.home / "AUXiliary;é%"
        self.install(VERSIONS[0], "-InstallDir", str(near_match))
        self.assertEqual((near_match / "sample.exe").read_bytes(), self.fixture[VERSIONS[0]].read_bytes())
        self.install(VERSIONS[0], "-InstallDir", str(near_match), "-Uninstall")
        self.assertFalse(near_match.exists())

    def test_windows_reserved_components_in_mirror_receipt_and_machine_path(self) -> None:
        reserved = str(self.home) + r"\Aux.txt\mirror"
        output = self.install(SAMPLE_DOWNLOAD_BASE=reserved, success=False)
        self.assertIn("Windows reserves this path component", output)
        self.assertFalse(self.dest.exists())
        self.install()
        record_path = self.receipt / "receipt.json"
        seal_path = self.receipt / "receipt.sha256"
        receipt, seal = record_path.read_bytes(), seal_path.read_bytes()
        record = json.loads(receipt)
        record["Directory"] = reserved
        record_path.write_text(json.dumps(record), encoding="utf-8")
        seal_path.write_text(digest(record_path) + "\n", encoding="ascii")
        before = self.snapshot()
        output = self.install(VERSIONS[0], "-Uninstall", success=False)
        self.assertIn("Windows reserves this path component", output)
        self.assertNotIn("-InstallDir", output)
        self.assertEqual(self.snapshot(), before)
        record_path.write_bytes(receipt)
        seal_path.write_bytes(seal)

        other = self.home / "machine"
        other.mkdir()
        (other / self.program.name).write_bytes(self.program.read_bytes())
        installer = (self.home / VERSIONS[0] / "install.ps1").read_text(encoding="utf-8-sig")
        functions, _ = installer.split("$cliOutput = Test-InstallerCliOutput $MyInvocation", 1)
        probe = self.home / "machine-path.ps1"
        probe.write_text(
            functions + "Find-MachinePathConflict $env:FIXTURE_MACHINE_PATH $env:FIXTURE_PROGRAM\n",
            encoding="utf-8-sig",
        )
        result = subprocess.run(
            self.command(probe),
            env=self.env
            | {"FIXTURE_MACHINE_PATH": reserved + ";" + str(other), "FIXTURE_PROGRAM": str(self.program)},
            capture_output=True,
            timeout=30,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stdout.strip(), str(other / self.program.name).encode())
        self.assertEqual(result.stderr, b"")
        self.install(VERSIONS[0], "-Uninstall")

    def test_normalized_windows_folder_is_usable_as_default(self) -> None:
        profile = self.home / "tectrun.toml"
        canonical = "é" + "x" * 119
        original = profile.read_text(encoding="utf-8")
        profile.write_text(original.replace("Sample Tools", "e\u0301" + "x" * 119), encoding="utf-8")
        installer = self.home / "default-folder.ps1"
        installer.write_bytes(bundle(profile, "v" + VERSIONS[-1], "a" * 40, SOURCE)["install.ps1"])
        env = self.env | {
            "SAMPLE_INSTALL_DIR": "",
            "LOCALAPPDATA": str(self.home),
            "SAMPLE_DOWNLOAD_BASE": str(self.home / VERSIONS[-1]),
        }
        result = subprocess.run(
            self.command(installer), env=env, capture_output=True, timeout=60, check=False
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        dest = self.home / "Programs" / canonical
        self.assertEqual((dest / "sample.exe").read_bytes(), self.fixture[VERSIONS[-1]].read_bytes())
        result = subprocess.run(
            self.command(installer, "-Uninstall"),
            env=env,
            capture_output=True,
            timeout=60,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(dest.exists())

    def test_help_prose_reordering_preserves_declared_argument_roles(self) -> None:
        installer = self.home / "reordered.ps1"
        installer.write_bytes(reordered_help_bundle(self.home / "tectrun.toml")["install.ps1"])
        for locale, environment in (("de", "Umgebungsvariablen"), ("ja", "環境変数")):
            with self.subTest(locale=locale):
                text = subprocess.check_output(
                    self.command(installer, "-Help"),
                    env=self.env | {"TECTRUN_LANG": locale},
                    encoding="utf-8",
                    timeout=30,
                )
                product, variables = (
                    text.splitlines()[0],
                    next(line for line in text.splitlines() if environment in line),
                )
                self.assertIn("Grid’s Fixture", product)
                self.assertNotIn("SAMPLE_VERSION", product)
                self.assertIn("SAMPLE_VERSION", variables)
                self.assertIn("SAMPLE_INSTALL_DIR", variables)
                self.assertNotIn("Grid’s Fixture", variables)

    def test_literal_rendering_in_the_generated_powershell_slice(self) -> None:
        script, expected = format_fixture(windows=True)
        path = self.home / "format.ps1"
        path.write_text(script, encoding="utf-8-sig")
        result = subprocess.run(
            self.command(path),
            env=self.env | {"TECTRUN_LANG": "zh-Hant"},
            encoding="utf-8",
            capture_output=True,
            check=True,
            timeout=30,
        )
        self.assertEqual(result.stdout, expected)
        self.assertEqual(result.stderr, "")

    def test_invalid_generated_message_call_fails_visibly(self) -> None:
        script, _ = format_fixture(windows=True)
        adapter = script.rsplit("\n", 2)[0]
        path = self.home / "invalid-format.ps1"
        for call in (
            "Invoke-LiteralProbe missing-message one two",
            "Invoke-LiteralProbe quick-ready tag",
            "Invoke-LiteralProbe literal-probe one",
            "Invoke-LiteralProbe literal-probe one two three",
        ):
            with self.subTest(call=call):
                path.write_text(
                    adapter + "\n" + call + "\nAssert-InstallerPresentation\n",
                    encoding="utf-8-sig",
                )
                result = subprocess.run(
                    self.command(path),
                    env=self.env,
                    encoding="utf-8",
                    capture_output=True,
                    timeout=30,
                    check=False,
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("Tectrun: invalid message call", result.stdout + result.stderr)

    def test_pasted_quick_install_and_saved_child_share_language(self) -> None:
        release = self.home / VERSIONS[0]
        self.archive(VERSIONS[0], missing_legal=True)
        env = self.env.copy()
        del env["TECTRUN_LANG"]
        env["TECTRUN_QUICK_FIXTURE"] = str(release / "quick-install.ps1")
        # Choose a language different from the one a fresh installer process selects.
        default_help = subprocess.check_output(
            self.command(release / "install.ps1", "-Help"),
            env=env,
            encoding="utf-8",
            timeout=30,
        )
        tag = "ja" if VECTORS["anchors"]["ar"][0] in default_help else "ar"
        culture = {"ar": "ar-SA", "ja": "ja-JP"}[tag]
        # Desktop can retain English host UI culture after the user's display language changes.
        # Core uses the session UI culture even if the Windows display setting differs.
        command = f"""
            $desktop = $PSVersionTable.PSEdition -eq 'Desktop'
            $hostCulture = if ($desktop) {{ 'en-US' }} else {{ '{culture}' }}
            $windowsDisplay = if ($desktop) {{ '{culture}' }} else {{ 'en-US' }}
            function Get-UICulture {{ [Globalization.CultureInfo]::GetCultureInfo($hostCulture) }}
            function Get-WinUILanguageOverride {{
                [Globalization.CultureInfo]::GetCultureInfo($windowsDisplay)
            }}
            [Console]::OutputEncoding = [Text.Encoding]::UTF8
            $before = [Console]::Out
            try {{
                & ([scriptblock]::Create([IO.File]::ReadAllText($env:TECTRUN_QUICK_FIXTURE)))
                exit 93
            }} catch {{
                if ($null -ne $env:TECTRUN_LANG -or (Get-UICulture).Name -cne $hostCulture -or
                    -not [object]::ReferenceEquals($before,[Console]::Out) -or
                    [Console]::OutputEncoding.CodePage -ne 65001) {{ exit 94 }}
                exit 1
            }}
        """
        result = subprocess.run(
            [SHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", command],
            env=env,
            creationflags=subprocess.CREATE_NEW_CONSOLE,
            encoding="utf-8",
            capture_output=True,
            timeout=60,
            check=False,
        )
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        wrapper, verified, child = {
            "ar": ("حُفظ المثبّت", "المجاميع الاختبارية للإصدار", "تعذّرت عملية المثبّت"),
            "ja": ("検証済み", "リリースのチェックサム", "インストーラーの処理に失敗しました"),
        }[tag]
        tag_label = {"ar": "وسم الإصدار", "ja": "リリースタグ"}[tag]
        # ConsoleHost can wrap localized prose at spaces. Keep command checks on the raw lines below.
        stdout_prose = " ".join(result.stdout.split())
        stderr_prose = " ".join(result.stderr.split())
        self.assertIn(wrapper, stdout_prose)
        self.assertIn(tag_label, stdout_prose)
        self.assertIn(verified, stdout_prose)
        self.assertIn(child, stderr_prose)
        self.assertFalse(self.program.exists())
        (saved_directory,) = self.quick_dirs()
        saved = saved_directory / "install.ps1"
        self.assertEqual(saved.read_bytes(), (release / "install.ps1").read_bytes())
        retry = next(line for line in result.stdout.splitlines() if line.startswith("& "))
        self.assertFalse(any(char in retry for char in "\u200f\u2066\u2067\u2068\u2069"))
        self.assertIn("-Public -Version v1.2.3", retry)
        self.assertIn("-NoModifyPath", retry)
        self.archive(VERSIONS[0])
        replay = subprocess.run(
            [SHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", retry],
            env=self.env | {"SAMPLE_INSTALL_DIR": str(self.home / "other"), "SAMPLE_NO_MODIFY_PATH": "0"},
            encoding="utf-8",
            capture_output=True,
            timeout=60,
            check=False,
        )
        self.assertEqual(replay.returncode, 0, replay.stdout + replay.stderr)
        self.assertTrue(self.program.exists())
        self.install(VERSIONS[0], "-Uninstall", SAMPLE_DOWNLOAD_BASE=str(self.home / "offline"))

    def test_quick_install_refuses_multiline_retry_destination_before_download(self) -> None:
        for separator in ("\r", "\n"):
            with self.subTest(separator=separator):
                result = self.quick(SAMPLE_INSTALL_DIR=f"{self.dest}{separator}extra")
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertIn(b"Paths containing newline or carriage return", result.stdout)
                self.assertNotIn(b"-InstallDir", result.stdout)
                self.assertFalse((self.home / "requests").exists())
                self.assertFalse(self.dest.exists())
                self.assertEqual(self.quick_dirs(), set())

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
        target = native_windows_target()
        result = self.quick()
        self.assertEqual(result.returncode, 0, result.stdout)
        requests = (self.home / "requests").read_text().splitlines()
        releases = "https://github.com/example/sample/releases/"
        self.assertEqual(
            requests,
            [releases + "latest"]
            + [
                releases + "download/v1.2.3/" + name
                for name in (
                    "install.ps1",
                    "installer-sha256sums",
                    "sha256sums",
                    f"cli-1.2.3-{target}.zip",
                )
            ],
        )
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
        (retained,) = directories
        saved = retained / "install.ps1"
        observed = "active" if list(retained.glob("complete-*")) else "unknown"
        self.assertEqual((failed.returncode == 0, observed), OPERATION_OUTCOMES["activation unconfirmed"])
        self.assertEqual(failed.stdout.count(b"Installation was not confirmed"), 1)
        self.assertNotIn(b"Quick Install could not confirm installation.", failed.stdout)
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

    def test_quick_cleanup_failure_after_commit_isolated_from_another_fixture(self) -> None:
        other = self.home / "other"
        other.mkdir()
        shutil.copytree(self.home / VERSIONS[0], other / VERSIONS[0])
        env = self.env | {
            "TECTRUN_HTTP": str(other),
            "TECTRUN_HTTP_MODE": "hold-quick",
            "SAMPLE_INSTALL_DIR": str(other / "bin"),
        }
        temp = self.private_temp(other / "temp", env)
        log = other / "quick.log"
        with (
            log.open("wb") as stream,
            subprocess.Popen(
                self.command(other / VERSIONS[0] / "quick-install.ps1"),
                env=env,
                stdout=stream,
                stderr=subprocess.STDOUT,
            ) as child,
        ):
            try:
                ready = other / "hold-ready"
                deadline = time.monotonic() + 30
                while not ready.exists() and child.poll() is None and time.monotonic() < deadline:
                    time.sleep(0.1)
                self.assertTrue(ready.exists(), log.read_bytes())
                (running,) = temp.glob("tectrun-quick-*")
                self.assertIsNone(child.poll())
                normal = self.quick()
                state = "active" if self.program.exists() and self.receipt.exists() else "removed"
                self.assertEqual(
                    (normal.returncode == 0, state), OPERATION_OUTCOMES["completed install"], normal.stdout
                )
                self.assertEqual(self.quick_dirs(), set())
                self.assertTrue(running.is_dir())
                self.assertIsNone(child.poll())
                self.install(VERSIONS[0], "-Uninstall")
                (self.home / "requests").unlink()
                result = self.quick("deny-quick-after-commit")
                state = "active" if self.program.exists() and self.receipt.exists() else "removed"
                self.assertEqual(
                    (result.returncode == 0, state),
                    OPERATION_OUTCOMES["install cleanup failed"],
                    result.stdout,
                )
                self.assertIn(b"The installation is active.", result.stdout)
                self.assertIn(b"Could not clean Quick Install files in", result.stdout)
                (retained,) = self.quick_dirs()
                self.assertIn(str(retained).encode(), result.stdout)
                self.assertEqual(self.program.read_bytes(), self.fixture[VERSIONS[0]].read_bytes())
                receipt = json.loads((self.receipt / "receipt.json").read_bytes())
                self.assertEqual(receipt["BinaryHash"], digest(self.program))
                self.assertEqual(
                    (retained / "install.ps1").read_bytes(),
                    (self.home / VERSIONS[0] / "install.ps1").read_bytes(),
                )
                self.assertTrue(running.is_dir())
                self.assertIsNone(child.poll())
            finally:
                (other / "hold-release").touch()
                (self.home / "deny-release").touch()
                child.wait(timeout=45)
                self.clear_denied_quick_files()
        self.assertEqual(child.returncode, 0, log.read_bytes())
        self.assertNotIn(b"Could not clean Quick Install files", log.read_bytes())
        self.assertEqual((other / "bin/sample.exe").read_bytes(), self.fixture[VERSIONS[0]].read_bytes())
        self.assertFalse(list(temp.glob("tectrun-quick-*")))
        self.assertEqual((other / "requests").read_bytes(), (self.home / "requests").read_bytes())
        self.install(VERSIONS[0], "-Uninstall")

    def clear_denied_quick_files(self) -> None:
        deadline = time.monotonic() + 10
        while self.quick_dirs() and time.monotonic() < deadline:
            for path in self.quick_dirs():
                with suppress(PermissionError):
                    shutil.rmtree(path)
            time.sleep(0.1)
        self.assertEqual(self.quick_dirs(), set())

    def test_quick_preserves_presentation_failure_when_active_cleanup_fails(self) -> None:
        launcher = self.home / VERSIONS[0] / "quick-install.ps1"
        body = launcher.read_bytes()
        checkpoint = b"$completed = $true\n        Assert-InstallerPresentation"
        self.assertEqual(body.count(checkpoint), 1)
        launcher.write_bytes(
            body.replace(checkpoint, b"$completed = $true\n        throw 'Fixture presentation failure'")
        )
        try:
            result = self.quick("deny-quick-after-commit")
            state = "active" if self.program.exists() and self.receipt.exists() else "removed"
            self.assertEqual(
                (result.returncode == 0, state), OPERATION_OUTCOMES["install cleanup failed"], result.stdout
            )
            self.assertIn(b"Fixture presentation failure", result.stdout)
            self.assertIn(b"The installation is active.", result.stdout)
            (retained,) = self.quick_dirs()
            self.assertIn(str(retained).encode(), result.stdout)
            self.assertEqual(self.program.read_bytes(), self.fixture[VERSIONS[0]].read_bytes())
        finally:
            (self.home / "deny-release").touch()
            self.clear_denied_quick_files()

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
            self.clear_denied_quick_files()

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
