# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Scenario families A–N, exercised through the published engine and its installed copy."""

import csv
import errno
import hashlib
import io
import json
import os
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Literal
lazy import pty

from tests.model.faults import fault_engine
from tests.product_observation import observe_product_paths, seed_product_roots
from tests.tectrun_fixture import (
    prepare,
    require,
    run_argv,
    run_windows_image,
    timeout,
    wait_marker,
    workspace,
)
lazy from tests.tectrun_fixture import ArchiveMode, Release

_PS_HELP_WITH_FOREIGN_ENTRY = r"""function Start-Process {
    param($FilePath, $ArgumentList, [switch]$Wait, [switch]$PassThru, [switch]$NoNewWindow)
    $item = Join-Path (Split-Path -Parent $FilePath) 'unrelated'
    Set-Content -LiteralPath $item 'belongs to someone else' -Encoding Ascii -NoNewline
    Microsoft.PowerShell.Management\Start-Process @PSBoundParameters
}
& $env:TECTRUN_TEST_SAVED_LAUNCHER --help
exit $LASTEXITCODE
"""


class _Checks(unittest.TestCase):
    def active(self, release: Release, install: Path) -> None:
        record = release.record(install)
        self.assertEqual((install / release.exe).read_bytes(), release.payload)
        self.assertEqual((record / "legal" / "LICENSE").read_bytes(), release.legal)
        self.assertEqual(release.installed_engine(install).read_bytes(), release.engine.read_bytes())
        record_bytes = (record / "record.json").read_bytes()
        record_sha256 = hashlib.sha256(record_bytes).hexdigest().encode("ascii") + b"\n"
        self.assertEqual((record / "record.sha256").read_bytes(), record_sha256)
        fields = json.loads(record_bytes)
        self.assertEqual(fields["format"], "tectrun-record-1")
        self.assertEqual(fields["product"]["id"], release.command)
        self.assertEqual(fields["version"], f"v{release.version}")
        self.assertFalse((record / "journal").exists())

    def uninstalled(self, release: Release, install: Path) -> None:
        self.assertFalse((install / release.exe).exists())
        self.assertFalse(release.record(install).exists())
        self.assertFalse((install / f".{release.command}-transaction").exists())
        self.assertTrue((install / f".{release.command}-install.lock").is_file())

    def refusal(self, result: subprocess.CompletedProcess[bytes], text: bytes, code: int = 1) -> None:
        require(result, code)
        self.assertIn(text, result.stderr)
        self.assertEqual(result.stdout, b"")


class Portable(_Checks):
    def test_a_local_install_and_offline_uninstall(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            release = prepare(root / "release", rooted=False)
            env = release.environment(home, PATH=str(root / "empty-path"))
            (root / "empty-path").mkdir()
            require(release.run(install, home, "--no-modify-path", env=env))
            self.active(release, install)
            data_file = home / "application-data"
            data_file.write_bytes(b"fixture application state")
            release.archive.unlink()
            env.pop(f"{release.prefix}_DOWNLOAD_BASE")
            before = observe_product_paths(install, home)
            status = release.run(install, home, "status", installed=True, env=env)
            require(status)
            self.assertIn(b"v1.2.3", status.stdout)
            self.assertIn(b"is verified", status.stdout)
            self.assertIn(b"managed PATH edits", status.stdout)
            self.assertEqual(observe_product_paths(install, home), before)
            require(release.run(install, home, "uninstall", installed=True, env=env))
            self.uninstalled(release, install)
            self.assertEqual(data_file.read_bytes(), b"fixture application state")

    def test_a_saved_launcher_cleans_stages_after_terminal_failures(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            scratch = root / "temp"
            scratch.mkdir()
            env = release.environment(root / "home", TMPDIR=str(scratch))
            env[f"{release.prefix}_DOWNLOAD_BASE"] = str(release.bundle)
            launcher, staged = _saved_launcher(release, env)
            foreign_plan = root / "alternate plan"
            foreign_plan.write_bytes(release.plan_file.read_bytes())
            for args, code in (
                (["--unknown-option"], 2),
                (["--plan-file", str(foreign_plan)], 2),
                (["--install-dir", "relative", "--no-modify-path"], 1),
            ):
                with self.subTest(args=args):
                    result = run_argv([*launcher, *args], env=env)
                    require(result, code)
                    self.assertNotIn(b"--replace-unmanaged", result.stderr)
                    self.assertEqual(list(staged.iterdir()), [])
                    self.assertEqual(foreign_plan.read_bytes(), release.plan_file.read_bytes())

    def test_b_bad_probe_preserves_previous_release(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old")
            bad = prepare(root / "bad", "1.2.4", probe_mode="wrong")
            require(old.run(install, home, "--no-modify-path"))
            before = observe_product_paths(install)
            refused = bad.run(install, home, "--no-modify-path")
            self.refusal(refused, b"Expected the downloaded program to report")
            self.assertIn(b"fixture probe diagnostic", refused.stderr)
            self.assertIn(b"unexpected 1.2.4", refused.stderr)
            self.assertEqual(observe_product_paths(install), before)
            self.active(old, install)

    def test_c_install_reinstall_update_select_older_and_remove(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            home.mkdir()
            config, data = seed_product_roots(home)
            original = observe_product_paths(config, data)
            old = prepare(root / "old")
            new = prepare(root / "new", "1.2.4")
            for release, arguments in [
                (old, ("--no-modify-path",)),
                (old, ("--no-modify-path",)),
                (new, ("update", "--version", "v1.2.4", "--no-modify-path")),
                (old, ("update", "--version", "v1.2.3", "--no-modify-path")),
            ]:
                require(release.run(install, home, *arguments))
                self.active(release, install)
                self.assertEqual(observe_product_paths(config, data), original)
            require(old.run(install, home, "uninstall", installed=True))
            self.uninstalled(old, install)
            self.assertEqual(observe_product_paths(config, data), original)

    def test_c_two_distinct_products_share_one_directory(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            install.mkdir()
            user_file = install / "personal-file"
            user_file.write_bytes(b"untouched product data")
            first = prepare(root / "first")
            second = prepare(root / "second", command="other-grid", rooted=False)
            require(first.run(install, home, "--no-modify-path"))
            require(second.run(install, home, "--no-modify-path"))
            self.active(first, install)
            self.active(second, install)
            require(first.run(install, home, "uninstall", installed=True))
            self.uninstalled(first, install)
            self.active(second, install)
            self.assertEqual(user_file.read_bytes(), b"untouched product data")

    def test_e_uninstall_refuses_a_modified_executable(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            release = prepare(root / "release")
            require(release.run(install, home, "--no-modify-path"))
            (install / release.exe).write_bytes(b"independent user replacement")
            before = observe_product_paths(install)
            result = release.run(install, home, "uninstall", installed=True)
            self.refusal(result, b"Could not verify the installation record")
            self.assertEqual(observe_product_paths(install), before)

    def test_f_unverified_record_blocks_replacement_and_removal(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            home = root / "home"
            home.mkdir()
            rows = (
                ({"unknown.json": b"unrecognized data"}, b"Could not verify the installation record"),
                (
                    {"record.json": b'{"format":"tectrun-record-2"}\n', "record.sha256": b""},
                    b"Tectrun cannot read installation records",
                ),
            )
            for index, (files, message) in enumerate(rows):
                with self.subTest(files=files):
                    install = root / f"install-{index}"
                    record = release.record(install)
                    record.mkdir(parents=True)
                    executable = install / release.exe
                    executable.write_bytes(b"existing executable")
                    executable.chmod(0o755)
                    for name, contents in files.items():
                        (record / name).write_bytes(contents)
                    arguments = (("--no-modify-path", "--replace-unmanaged"), ("--uninstall",))
                    before = observe_product_paths(install, home)
                    for request in arguments:
                        self.refusal(
                            release.run(install, home, *request), b"The installation lock is missing"
                        )
                        self.assertEqual(observe_product_paths(install, home), before)
                    (install / f".{release.command}-install.lock").touch()
                    before = observe_product_paths(install, home)
                    for request in arguments:
                        self.refusal(release.run(install, home, *request), message)
                        self.assertEqual(observe_product_paths(install, home), before)

    def test_f_unowned_record_inventory_and_engine_tampering_are_refused(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            release = prepare(root / "release")
            require(release.run(install, home, "--no-modify-path"))
            extra = release.record(install) / "unexpected.json"
            extra.write_bytes(b"foreign record bytes")
            before = observe_product_paths(install)
            self.refusal(
                release.run(install, home, "--no-modify-path"), b"Could not verify the installation record"
            )
            self.assertEqual(observe_product_paths(install), before)
            extra.unlink()
            release.installed_engine(install).write_bytes(b"tampered engine")
            before = observe_product_paths(install)
            self.refusal(
                release.run(install, home, "--no-modify-path"), b"Could not verify the installation record"
            )
            self.assertEqual(observe_product_paths(install), before)

    def test_g_bad_digest_and_archive_members_leave_installed_bytes_intact(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old")
            require(old.run(install, home, "--no-modify-path"))
            before = observe_product_paths(install)

            tampered = prepare(root / "tampered", "1.2.4")
            archive = bytearray(tampered.archive.read_bytes())
            archive[0] ^= 1
            tampered.archive.write_bytes(archive)
            self.refusal(tampered.run(install, home, "--no-modify-path"), b"The SHA-256 digest differs")
            self.assertEqual(observe_product_paths(install), before)

            bad_members: tuple[tuple[ArchiveMode, bytes], ...] = (
                ("missing", b"MissingRequired"),
                ("empty", b"EmptyRequired"),
                ("link", b"UnsupportedKind"),
                ("traversal", b"UnsafePath"),
                ("duplicate", b"Duplicate"),
            )
            for mode, expected in bad_members:
                with self.subTest(mode=mode):
                    release = prepare(root / mode, "1.2.4", archive_mode=mode)
                    self.refusal(release.run(install, home, "--no-modify-path"), expected)
                    self.assertEqual(observe_product_paths(install), before)
            self.assertFalse((root / "escaped-fixture").exists())
            self.active(old, install)

    def test_h_unmanaged_refusal_and_opt_in_preserve_a_backup(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            release = prepare(root / "release")
            install.mkdir()
            executable = install / release.exe
            original = b"original executable supplied by the user"
            executable.write_bytes(original)
            executable.chmod(0o755)
            refusal = release.run(install, home, "--no-modify-path")
            self.refusal(refusal, b"Existing executable has no installation record")
            self.assertIn(b"--replace-unmanaged", refusal.stderr)
            self.assertEqual(executable.read_bytes(), original)
            require(release.run(install, home, "--no-modify-path", "--replace-unmanaged"))
            backups = list(root.glob(f".{release.command}-unmanaged-*"))
            self.assertEqual(len(backups), 1)
            self.assertEqual(backups[0].read_bytes(), original)
            self.active(release, install)
            require(release.run(install, home, "--uninstall", installed=True))
            self.uninstalled(release, install)
            self.assertEqual(backups[0].read_bytes(), original)

    def test_h_saved_launcher_replacement_command_uses_the_retained_stage(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            scratch, install = root / "temp", root / "bin ' with spaces"
            scratch.mkdir()
            install.mkdir()
            original = install / release.exe
            original.write_bytes(b"independent executable")
            original.chmod(0o755)
            env = release.environment(root / "home", TMPDIR=str(scratch))
            env[f"{release.prefix}_DOWNLOAD_BASE"] = str(release.bundle)
            (release.bundle / release.asset).write_bytes(release.archive.read_bytes())
            launcher, staged = _saved_launcher(release, env)
            refused = run_argv([*launcher, "--install-dir", str(install), "--no-modify-path"], env=env)
            self.refusal(refused, b"Existing executable has no installation record")
            self.assertEqual(original.read_bytes(), b"independent executable")
            directories = list(staged.iterdir())
            self.assertEqual(len(directories), 1)
            stage = directories[0]
            engine = stage / ("engine.exe" if sys.platform == "win32" else "engine")
            plan = stage / "plan"
            self.assertEqual(engine.read_bytes(), release.engine.read_bytes())
            self.assertEqual(plan.read_bytes(), release.plan_file.read_bytes())
            self.assertEqual({entry.name for entry in stage.iterdir()}, {engine.name, plan.name})
            commands = [
                line
                for line in refused.stderr.decode("utf-8").splitlines()
                if "--plan-file" in line and "--replace-unmanaged" in line
            ]
            self.assertEqual(len(commands), 1, refused.stderr)
            command = commands[0]
            if sys.platform == "win32":
                require(run_argv([*launcher[:4], "-Command", f"{command}; exit $LASTEXITCODE"], env=env))
                self.assertIn(str(stage).encode(), refused.stderr)
            else:
                self.assertEqual(shlex.split(command)[0], f"TECTRUN_BOOTSTRAP_DIR={stage}")
                require(run_argv(["/bin/sh", "-c", command], env=env))
                self.assertEqual(list(staged.iterdir()), [])
            self.active(release, install)
            backups = list(root.glob(f".{release.command}-unmanaged-*"))
            self.assertEqual([path.read_bytes() for path in backups], [b"independent executable"])

    def test_i_line_break_and_relative_destinations_are_refused(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            home = root / "home"
            for install in (root / "invalid\nname", Path(root.name) / "relative-fixture"):
                with self.subTest(directory=install):
                    result = release.run(install, home, "--no-modify-path")
                    self.refusal(result, b"Could not resolve install directory")
                    self.assertFalse(install.exists())

    def test_i_long_native_install_directory(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            home = root / "home"
            base = root / "long"
            install = base
            for index in range(4):
                install /= f"{index}-cafe\u0301-ي-🚀-{'a' * 68}"
            self.assertGreater(len(str(install)), 320)
            try:
                require(release.run(install, home, "--no-modify-path"))
                observed = Path("\\\\?\\" + str(install)) if sys.platform == "win32" else install
                self.active(release, observed)
                native = release.installed_engine(observed)
                arguments = ["uninstall", "--install-dir", install]
                environment = release.environment(home)
                if sys.platform == "win32":
                    require(run_windows_image(native, arguments, env=environment))
                else:
                    require(run_argv([native, *arguments], env=environment))
                self.uninstalled(release, observed)
            finally:
                if sys.platform == "win32":
                    extended_base = Path("\\\\?\\" + str(base))
                    if extended_base.exists():
                        shutil.rmtree(extended_base)

    def test_j_first_install_excludes_uninstall(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            install.mkdir()
            release = prepare(root / "release", probe_mode="blocked")
            marker, gate = root / "probe-ready", root / "probe-release"
            env = release.environment(
                home, TECTRUN_TEST_PROBE_MARKER=str(marker), TECTRUN_TEST_PROBE_RELEASE=str(gate)
            )
            with subprocess.Popen(
                release.invocation(install, "--no-modify-path"),
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as child:
                try:
                    wait_marker(marker, child)
                    # Only the held lock exists yet. Windows can prevent reading
                    # the lock itself while the installer holds it.
                    before = list(install.iterdir())
                    self.assertEqual(before, [install / f".{release.command}-install.lock"])
                    losing = release.run(install, home, "--uninstall", "--no-modify-path")
                    self.refusal(losing, b"holds the installation lock")
                    other_writer = release.run(install, home, "--no-modify-path")
                    self.refusal(other_writer, b"holds the installation lock")
                    self.assertEqual(list(install.iterdir()), before)
                finally:
                    gate.touch()
                    try:
                        stdout, stderr = child.communicate(timeout=timeout(25))
                    except subprocess.TimeoutExpired:
                        child.kill()
                        child.communicate(timeout=timeout(5))
                        raise
            require(subprocess.CompletedProcess(child.args, child.returncode, stdout, stderr))
            self.active(release, install)
            release.archive.unlink()
            require(release.run(install, home, "uninstall", installed=True))
            self.uninstalled(release, install)

    def test_j_update_and_uninstall_serialize_with_a_kernel_lock(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            installed = prepare(root / "installed")
            blocked = prepare(root / "blocked", "1.2.4", probe_mode="blocked")
            require(installed.run(install, home, "--no-modify-path"))
            start = root / "probe-ready"
            gate = root / "probe-release"
            env = blocked.environment(
                home, TECTRUN_TEST_PROBE_MARKER=str(start), TECTRUN_TEST_PROBE_RELEASE=str(gate)
            )
            with subprocess.Popen(
                blocked.invocation(install, "update", "--version", "v1.2.4", "--no-modify-path"),
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as child:
                try:
                    wait_marker(start, child)
                    losing = installed.run(install, home, "uninstall", installed=True)
                    self.refusal(losing, b"holds the installation lock")
                    for action in ((), ("update",)):
                        help_result = installed.run(install, home, *action, "--help", installed=True)
                        require(help_result)
                        self.assertIn(b"Tectrun", help_result.stdout)
                    self.refusal(
                        installed.run(install, home, "status", installed=True), b"holds the installation lock"
                    )
                    self.active(installed, install)
                    gate.touch()
                    # The probe has been released. Allow the Windows fixture
                    # time for file publication and antivirus activity.
                    completion = 90 if sys.platform == "win32" else 25
                    try:
                        output, error = child.communicate(timeout=timeout(completion))
                    except subprocess.TimeoutExpired as failure:
                        child.kill()
                        output, error = child.communicate(timeout=timeout(5))
                        failure.add_note(f"After releasing the probe: stdout={output!r}, stderr={error!r}")
                        raise
                    require(subprocess.CompletedProcess(child.args, child.returncode, output, error))
                finally:
                    if child.poll() is None:
                        child.kill()
                        child.communicate(timeout=timeout(5))
            self.active(blocked, install)
            require(blocked.run(install, home, "uninstall", installed=True))
            self.uninstalled(blocked, install)

    def test_j_saved_bootstrap_excludes_installed_update(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old")
            newer = prepare(root / "new", "1.2.4", probe_mode="blocked")
            require(old.run(install, home, "--no-modify-path"))
            marker, gate = root / "probe-ready", root / "probe-release"
            (newer.bundle / newer.asset).write_bytes(newer.archive.read_bytes())
            env = newer.environment(
                home,
                TECTRUN_TEST_PROBE_MARKER=str(marker),
                TECTRUN_TEST_PROBE_RELEASE=str(gate),
            )
            env[f"{newer.prefix}_DOWNLOAD_BASE"] = str(newer.bundle)
            if sys.platform == "win32":
                (Path(env["LOCALAPPDATA"]) / "Temp").mkdir(parents=True)
                powershell = Path(env["SYSTEMROOT"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
                launcher = [
                    str(powershell),
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                    str(newer.bundle / "install.ps1"),
                ]
            else:
                launcher = ["/bin/sh", str(newer.bundle / "install.sh")]
            with subprocess.Popen(
                [*launcher, "--install-dir", str(install), "--no-modify-path"],
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as child:
                try:
                    wait_marker(marker, child)
                    losing = old.run(install, home, "update", "--no-modify-path", installed=True)
                    self.refusal(losing, b"holds the installation lock")
                    self.active(old, install)
                finally:
                    gate.touch()
                    stdout, stderr = child.communicate(timeout=timeout(25))
            require(subprocess.CompletedProcess(child.args, child.returncode, stdout, stderr))
            self.active(newer, install)

    def test_m_japanese_help_and_machine_notice_use_distinct_streams(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            install = root / "bin"
            result = release.run(install, root / "home", "--help", "--language", "ja")
            require(result)
            rendered = result.stdout.decode("utf-8")
            self.assertIn("現在のユーザー用に", rendered)
            self.assertIn("保存したインストーラーの使い方", rendered)
            self.assertIn("インストール済みエンジンの使い方", rendered)
            self.assertIn("<saved-installer> [--install-dir DIR] [--version vX.Y.Z]", rendered)
            self.assertIn("<installed-engine> uninstall", rendered)
            self.assertIn("<installed-engine> update [--install-dir DIR] [--version vX.Y.Z]", rendered)
            self.assertIn("*_DOWNLOAD_BASE", rendered)
            self.assertIn("cleanup pending", rendered)
            self.assertIn("機械翻訳", result.stderr.decode("utf-8"))
            self.assertNotIn("機械翻訳", rendered)
            self.assertFalse(install.exists())

    def test_m_bare_installed_help_uses_recorded_product_and_languages(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            home, install = root / "home", root / "bin"
            help_args = ("--help", "--language", "ja")
            standalone = run_argv([release.engine, *help_args], env=release.environment(home))
            require(standalone)
            self.assertIn(b"Install, update or uninstall", standalone.stdout)
            self.assertIn(b"Tectrun", standalone.stdout)
            self.assertEqual(standalone.stderr, b"")
            self.assertFalse(install.exists())

            require(release.run(install, home, "--no-modify-path"))
            before = observe_product_paths(install)
            update = release.run(install, home, "update", *help_args, installed=True)
            bare = release.run(install, home, *help_args, installed=True)
            require(update)
            require(bare)
            self.assertIn(release.command.encode(), bare.stdout)
            self.assertIn("現在のユーザー用に", bare.stdout.decode("utf-8"))
            self.assertIn("機械翻訳", bare.stderr.decode("utf-8"))
            self.assertEqual((bare.stdout, bare.stderr), (update.stdout, update.stderr))
            self.assertEqual(observe_product_paths(install), before)

            # An interrupted preparation can leave an empty stage beside the
            # intact record. Status and help must leave it alone.
            stage = install / f".{release.command}-transaction"
            stage.mkdir()
            before = observe_product_paths(install)
            for action in ((), ("update",)):
                pending = release.run(install, home, *action, *help_args, installed=True)
                require(pending)
                self.assertIn(b"Tectrun", pending.stdout)
                self.assertEqual(observe_product_paths(install), before)
            pending = release.run(install, home, "status", installed=True)
            require(pending)
            self.assertIn(b"needs recovery", pending.stdout)
            self.assertEqual(observe_product_paths(install), before)
            stage.rmdir()

            (install / release.exe).write_bytes(b"modified installed executable")
            before = observe_product_paths(install)
            refused = release.run(install, home, *help_args, installed=True)
            require(refused)
            self.assertIn(b"Tectrun", refused.stdout)
            self.assertEqual(observe_product_paths(install), before)

            (install / f".{release.command}-install.lock").unlink()
            before = observe_product_paths(install)
            missing = release.run(install, home, *help_args, installed=True)
            require(missing)
            self.assertIn(b"Tectrun", missing.stdout)
            status = release.run(install, home, "status", installed=True)
            self.refusal(status, b"The installation lock is missing")
            self.assertEqual(observe_product_paths(install), before)

    def test_n_admission_refuses_without_mutating_the_active_release(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            home, install = root / "home", root / "bin"
            require(release.run(install, home, "--no-modify-path"))
            before = observe_product_paths(install)
            rows = (
                (("--version", "1.2.3"), {}, 2, b"is invalid"),
                (("--version", "v1.2.4"), {}, 1, b"This installer is for v"),
                (("--version",), {}, 2, b"requires a value"),
                (("--public",), {}, 2, b"Unknown option"),
                (("--uninstall", "--replace-unmanaged"), {}, 2, b"cannot be used with this action"),
                ((), {f"{release.prefix}_VERSION": "1.2.4"}, 1, b"This installer is for v"),
                (("--uninstall",), {f"{release.prefix}_UNINSTALL": "1"}, 1, b"from the environment"),
            )
            for flags, settings, code, expected in rows:
                with self.subTest(flags=flags, settings=settings):
                    self.refusal(
                        release.run(install, home, *flags, env=release.environment(home, **settings)),
                        expected,
                        code,
                    )
                    self.assertEqual(observe_product_paths(install), before)
            require(
                release.run(
                    install,
                    home,
                    "--version",
                    "v1.2.3",
                    "--no-modify-path",
                    env=release.environment(home, **{f"{release.prefix}_VERSION": "1.2.4"}),
                )
            )
            self.active(release, install)


def _saved_launcher(release: Release, env: dict[str, str]) -> tuple[list[str], Path]:
    if sys.platform != "win32":
        return ["/bin/sh", str(release.bundle / "install.sh")], Path(env["TMPDIR"])
    scratch = Path(env["LOCALAPPDATA"]) / "Temp"
    scratch.mkdir(parents=True, exist_ok=True)
    # A Python intermediary does not filter PowerShell 7 module paths for Desktop.
    for key in tuple(env):
        if key.casefold() == "psmodulepath":
            del env[key]
    powershell = Path(env["SYSTEMROOT"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    return [
        str(powershell),
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        str(release.bundle / "install.ps1"),
    ], scratch


def _transport(root: Path) -> Path:
    directory = root / "transport"
    directory.mkdir()
    curl = directory / "curl"
    curl.write_text(
        """#!/bin/sh
[ "$#" -gt 0 ] || exit 91
for url do :; done
printf '%s\\n' "$url" >> "$TECTRUN_TEST_REQUEST_LOG"
if [ "${url##*/}" = "${TECTRUN_TEST_STALLED_ASSET:-}" ]; then
    if [ "${TECTRUN_TEST_CLOSE_CURL_STDOUT:-}" = 1 ]; then
        exec 1>&-
    elif [ -z "${TECTRUN_TEST_RELEASE_TRANSFER:-}" ]; then
        printf 'partial'
    fi
    printf '%s\\n' "$$" > "$TECTRUN_TEST_TRANSFER_MARKER"
    if [ -n "${TECTRUN_TEST_RELEASE_TRANSFER:-}" ]; then
        while [ ! -f "$TECTRUN_TEST_RELEASE_TRANSFER" ]; do sleep 0.02; done
    else
        exec sleep 120
    fi
fi
base=https://github.com/example/$TECTRUN_TEST_PRODUCT/releases
case "$url" in
    "$base/latest")
        printf 'HTTP/2 302\\r\\nlocation: %s/tag/v%s\\r\\n\\r\\n' "$base" "$TECTRUN_TEST_RELEASE_VERSION"
        ;;
    "$base/download/v$TECTRUN_TEST_RELEASE_VERSION/"*)
        asset=${url##*/}
        case "$asset" in *[!A-Za-z0-9._-]* | '') exit 91 ;; esac
        cat -- "$TECTRUN_TEST_BUNDLE/$asset"
        ;;
    *) exit 22 ;;
esac
""",
        encoding="ascii",
    )
    curl.chmod(0o755)
    return directory


def _remote_environment(root: Path, release: Release, home: Path) -> dict[str, str]:
    transport = _transport(root)
    temporary = root / "temp"
    temporary.mkdir()
    system_path = os.defpath
    if sys.platform == "darwin":
        system_path += os.pathsep + "/usr/sbin"
    return release.environment(
        home,
        PATH=f"{transport}{os.pathsep}{system_path}",
        TECTRUN_TEST_CURL=str(transport / "curl"),
        TMPDIR=str(temporary),
        TECTRUN_TEST_PRODUCT=release.command,
        TECTRUN_TEST_BUNDLE=str(release.bundle),
        TECTRUN_TEST_RELEASE_VERSION=release.version,
        TECTRUN_TEST_REQUEST_LOG=str(root / "requests"),
    )


class Unix(_Checks):
    def test_a_emitted_installed_actions_run_from_a_custom_directory(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin with ' and $spaces"
            old = prepare(root / "old", fault_engine=fault_engine())
            latest = prepare(root / "latest", "1.2.4", fault_engine=fault_engine())
            installed = old.run(install, home, "--no-modify-path")
            require(installed)
            update, uninstall = [
                line for line in installed.stdout.decode().splitlines() if line.startswith("'")
            ]
            self.assertEqual(shlex.split(update), [str(old.installed_engine(install)), "update"])
            self.assertEqual(shlex.split(uninstall), [str(old.installed_engine(install)), "uninstall"])
            self.active(old, install)

            env = _remote_environment(root, latest, home)
            help_result = run_argv(["/bin/sh", "-c", update + " --help"], env=env)
            require(help_result)
            update_usage = next(
                line
                for line in help_result.stdout.splitlines()
                if line.startswith(b"<installed-engine> update ")
            )
            self.assertIn(b"--version", update_usage)
            self.assertNotIn(b"--replace-unmanaged", update_usage)
            saved_usage = next(
                line for line in help_result.stdout.splitlines() if line.startswith(b"<saved-installer> [")
            )
            self.assertIn(b"--replace-unmanaged", saved_usage)
            before = observe_product_paths(install)
            refused = run_argv(["/bin/sh", "-c", update + " --replace-unmanaged"], env=env)
            self.refusal(refused, b"--replace-unmanaged", 2)
            self.assertFalse((root / "requests").exists())
            self.assertEqual(observe_product_paths(install), before)

            require(run_argv(["/bin/sh", "-c", update], env=env))
            self.active(latest, install)
            trace = (root / "requests").read_bytes()
            require(run_argv(["/bin/sh", "-c", uninstall], env=env))
            self.uninstalled(latest, install)
            self.assertEqual((root / "requests").read_bytes(), trace)

    def test_a_unset_home_refuses_default_destination_and_allows_explicit_offline_use(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            home, install = root / "home", root / "bin"
            env = release.environment(home)
            del env["HOME"]
            original = observe_product_paths(home)
            missing = run_argv(
                [release.engine, "--plan-file", release.plan_file, "--no-modify-path"], env=env
            )
            self.refusal(missing, b"HOME")
            self.assertEqual(observe_product_paths(home), original)
            self.assertFalse(install.exists())
            require(release.run(install, home, "--no-modify-path", env=env))
            self.active(release, install)
            release.archive.unlink()
            require(release.run(install, home, "uninstall", installed=True, env=env))
            self.uninstalled(release, install)
            self.assertEqual(observe_product_paths(home), original)

    def test_d_status_observes_recorded_path_without_changes(self) -> None:
        with workspace() as root:
            home, install = root / "home with spaces", root / "bin"
            release = prepare(root / "release")
            env = release.environment(home)
            env["HTTPS_PROXY"] = "http://127.0.0.1:1"
            require(release.run(install, home, env=env))
            del env[f"{release.prefix}_DOWNLOAD_BASE"]
            release.archive.unlink()
            profile = home / ".profile"
            self.assertIn(b"# Tectrun:", profile.read_bytes())

            def check_state(expected: bytes) -> None:
                before = observe_product_paths(install, home)
                result = release.run(install, home, "status", installed=True, env=env)
                require(result)
                lines = [line for line in result.stdout.splitlines() if expected in line]
                self.assertEqual(len(lines), 1, result.stdout)
                self.assertIn(os.fsencode(profile), lines[0])
                self.assertEqual(observe_product_paths(install, home), before)

            check_state(b"Configured PATH entry is present in")
            profile.write_bytes(b"# manually edited startup file\n")
            check_state(b"Configured PATH entry was edited in")
            profile.unlink()
            check_state(b"Configured PATH entry is missing from")
            profile.mkdir()
            check_state(b"Could not verify the configured PATH entry in")

    def test_d_startup_edit_preserves_non_utf8_user_bytes_and_exact_line(self) -> None:
        with workspace() as root:
            home = root / "home"
            home.mkdir()
            install = root / "bin cafe\u0301 ي 🚀 ' dir"
            startup = home / ".profile"
            initial = b"# User data: \xe9\n"
            startup.write_bytes(initial)
            release = prepare(root / "release")
            require(release.run(install, home))
            physical = os.fsencode(install.resolve(strict=True))
            quoted = b"'" + physical.replace(b"'", b"'\\''") + b"'"
            expected = (
                initial
                + b'case ":${PATH}:" in *:'
                + quoted
                + b":*) ;; *) export PATH="
                + quoted
                + b':"$PATH" ;; esac # Tectrun: fixture-grid (fixture-grid)\n'
            )
            self.assertEqual(startup.read_bytes(), expected)
            with startup.open("ab") as stream:
                stream.write(b"# Added by the user after install: \xff\n")
            require(release.run(install, home, "uninstall", installed=True))
            self.uninstalled(release, install)
            self.assertEqual(startup.read_bytes(), initial + b"# Added by the user after install: \xff\n")

    def test_d_shared_destination_keeps_startup_file_byte_exact(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            home.mkdir()
            install.mkdir()
            startup = home / ".profile"
            startup.write_bytes(b"# Original startup bytes without trailing newline")
            user_file = install / "shared-file"
            user_file.write_bytes(b"shared")
            release = prepare(root / "release")
            original = observe_product_paths(startup, user_file)
            require(release.run(install, home))
            self.active(release, install)
            require(release.run(install, home, "uninstall", installed=True))
            self.assertEqual(observe_product_paths(startup, user_file), original)

    def test_i_symlinked_home_and_install_bind_to_physical_paths(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            physical_home, physical_install = root / "real-home", root / "real-bin"
            physical_home.mkdir()
            physical_install.mkdir()
            alias_home, alias_install = root / "home alias", root / "bin alias"
            alias_home.symlink_to(physical_home, target_is_directory=True)
            alias_install.symlink_to(physical_install, target_is_directory=True)
            require(release.run(alias_install, alias_home))
            self.active(release, physical_install)
            self.assertIn(os.fsencode(physical_install), (physical_home / ".profile").read_bytes())
            require(release.run(alias_install, alias_home, "uninstall", installed=True))
            self.uninstalled(release, physical_install)
            self.assertEqual(alias_install.readlink(), physical_install)
            loop = root / "symlink-loop"
            loop.symlink_to(loop)
            self.refusal(
                release.run(loop, physical_home, "--no-modify-path"),
                b"Could not resolve install directory",
            )
            self.assertEqual(loop.readlink(), loop)

    def test_k_sigterm_during_probe_preserves_previous_installation(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old")
            blocked = prepare(root / "blocked", "1.2.4", probe_mode="blocked")
            require(old.run(install, home, "--no-modify-path"))
            marker = root / "ready"
            env = blocked.environment(
                home, TECTRUN_TEST_PROBE_MARKER=str(marker), TECTRUN_TEST_PROBE_RELEASE=str(root / "gate")
            )
            with subprocess.Popen(
                blocked.invocation(install, "update", "--no-modify-path"),
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as child:
                try:
                    wait_marker(marker, child)
                    child.send_signal(signal.SIGTERM)
                    stdout, stderr = child.communicate(timeout=timeout(10))
                    self.assertEqual(child.returncode, 143, (stdout, stderr))
                finally:
                    if child.poll() is None:
                        child.kill()
                        child.communicate(timeout=timeout(5))
            self.active(old, install)
            # The next operation must acquire the kernel-released lock immediately.
            require(old.run(install, home, "uninstall", installed=True))
            self.uninstalled(old, install)

    def test_k_terminal_hangup_during_probe_preserves_previous_installation(self) -> None:
        # Give the engine a real controlling terminal. Closing the master then
        # delivers SIGHUP from the kernel while stdout and stderr stay usable.
        attach_terminal = (
            "import fcntl, os, sys, termios; "
            "os.setsid(); fcntl.ioctl(0, termios.TIOCSCTTY, 0); "
            "os.execv(sys.argv[1], sys.argv[1:])"
        )
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old")
            blocked = prepare(root / "blocked", "1.2.4", probe_mode="blocked")
            require(old.run(install, home, "--no-modify-path"))
            before = observe_product_paths(install)
            marker, gate = root / "ready", root / "gate"
            env = blocked.environment(
                home, TECTRUN_TEST_PROBE_MARKER=str(marker), TECTRUN_TEST_PROBE_RELEASE=str(gate)
            )
            master, slave = pty.openpty()
            with (
                io.FileIO(master, "rb") as terminal,
                io.FileIO(slave, "rb") as input_fd,
                subprocess.Popen(
                    [
                        sys.executable,
                        "-c",
                        attach_terminal,
                        *blocked.invocation(install, "update", "--no-modify-path"),
                    ],
                    env=env,
                    stdin=input_fd,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                ) as child,
            ):
                input_fd.close()
                try:
                    wait_marker(marker, child)
                    terminal.close()
                    stdout, stderr = child.communicate(timeout=timeout(10))
                    self.assertEqual(child.returncode, 143, (stdout, stderr))
                finally:
                    if child.poll() is None:
                        gate.touch()
                        child.kill()
                        child.communicate(timeout=timeout(5))
            self.assertEqual(observe_product_paths(install), before)
            require(old.run(install, home, "uninstall", installed=True))
            self.uninstalled(old, install)

    def test_k_prior_commit_cleanup_does_not_commit_the_current_request(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old", fault_engine=fault_engine())
            candidate = prepare(root / "candidate", "1.2.4")
            env = old.environment(home, TECTRUN_FAULT="11:after")
            stopped = old.run(install, home, "--no-modify-path", env=env)
            self.assertEqual(stopped.returncode, -signal.SIGABRT, stopped.stderr)
            stage = install / f".{old.command}-transaction"
            foreign = stage / "outside-cleanup-ownership"
            foreign.write_bytes(b"untouched")
            before = observe_product_paths(install, home)
            status = old.run(install, home, "status", installed=True)
            require(status)
            self.assertIn(b"needs recovery", status.stdout)
            self.assertEqual(observe_product_paths(install, home), before)

            candidate.archive.unlink()
            requested = candidate.run(install, home, "--no-modify-path")
            self.refusal(requested, b"Cleanup of an earlier committed operation failed")
            self.assertEqual((install / old.exe).read_bytes(), old.payload)
            self.assertEqual(foreign.read_bytes(), b"untouched")
            before = observe_product_paths(install, home)
            require(status := old.run(install, home, "status", installed=True))
            self.assertIn(b"Cleanup is pending", status.stdout)
            self.assertEqual(observe_product_paths(install, home), before)

    def test_k_closed_stdout_does_not_restore_the_previous_release(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old")
            blocked = prepare(root / "blocked", "1.2.4", probe_mode="blocked")
            require(old.run(install, home, "--no-modify-path"))
            marker = root / "ready"
            gate = root / "gate"
            env = blocked.environment(
                home, TECTRUN_TEST_PROBE_MARKER=str(marker), TECTRUN_TEST_PROBE_RELEASE=str(gate)
            )
            with subprocess.Popen(
                blocked.invocation(install, "update", "--no-modify-path"),
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as child:
                try:
                    wait_marker(marker, child)
                    if child.stdout is None:
                        self.fail("Engine stdout pipe was not created.")
                    child.stdout.close()
                    gate.touch()
                    _, stderr = child.communicate(timeout=timeout(25))
                    self.assertEqual(child.returncode, 0, stderr)
                    self.assertIn(b"Broken pipe", stderr)
                finally:
                    if child.poll() is None:
                        child.kill()
                        child.communicate(timeout=timeout(5))
            self.active(blocked, install)

    def test_k_closed_stdout_preserves_committed_bootstrap_cleanup_status(self) -> None:
        with workspace() as root:
            home, install, scratch = root / "home", root / "bin", root / "scratch"
            scratch.mkdir()
            release = prepare(root / "release", probe_mode="blocked")
            marker, gate = root / "ready", root / "gate"
            env = release.environment(
                home,
                TMPDIR=str(scratch),
                TECTRUN_TEST_PROBE_MARKER=str(marker),
                TECTRUN_TEST_PROBE_RELEASE=str(gate),
            )
            (release.bundle / release.asset).write_bytes(release.archive.read_bytes())
            env[f"{release.prefix}_DOWNLOAD_BASE"] = str(release.bundle)
            launcher, staged = _saved_launcher(release, env)
            with subprocess.Popen(
                [*launcher, "--install-dir", str(install), "--no-modify-path"],
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as child:
                try:
                    wait_marker(marker, child)
                    if child.stdout is None:
                        self.fail("Engine stdout pipe was not created.")
                    child.stdout.close()
                    (directory,) = staged.iterdir()
                    foreign = directory / "unrelated"
                    foreign.write_bytes(b"belongs to someone else")
                    gate.touch()
                    _, stderr = child.communicate(timeout=timeout(25))
                    self.assertEqual(child.returncode, 3, stderr)
                    self.assertIn(b"Broken pipe", stderr)
                    self.assertIn(b"unexpected entry", stderr)
                finally:
                    if child.poll() is None:
                        child.kill()
                        child.communicate(timeout=timeout(5))
            self.active(release, install)
            self.assertEqual(foreign.read_bytes(), b"belongs to someone else")
            self.assertEqual({entry.name for entry in directory.iterdir()}, {"engine", "plan", foreign.name})

    def test_l_latest_update_hands_off_to_verified_engine(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old", fault_engine=fault_engine())
            latest = prepare(root / "latest", "1.2.4", fault_engine=fault_engine())
            require(old.run(install, home, "--no-modify-path"))
            env = _remote_environment(root, latest, home)
            result = old.run(install, home, "update", "--no-modify-path", installed=True, env=env)
            require(result)
            self.active(latest, install)
            base = f"https://github.com/example/{latest.command}/releases"
            self.assertEqual(
                (root / "requests").read_text(encoding="ascii").splitlines(),
                [
                    f"{base}/latest",
                    f"{base}/download/v1.2.4/release-plan.json",
                    f"{base}/download/v1.2.4/{latest.engine.name}",
                ],
            )
            self.assertEqual(list((root / "temp").iterdir()), [])

    def test_l_missing_product_platform_stops_status_and_update_before_engine_acquisition(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old", fault_engine=fault_engine())
            latest = prepare(root / "latest", "1.2.4", fault_engine=fault_engine())
            require(old.run(install, home, "--no-modify-path"))
            editable = latest.bundle / "release-plan.json"
            plan = json.loads(editable.read_bytes())
            [target] = plan["targets"]
            # Keep the canonical plan valid while advertising the other architecture.
            target["arch"] = "aarch64" if target["arch"] == "x86_64" else "x86_64"
            editable.write_text(
                json.dumps(plan, sort_keys=True, separators=(",", ":")) + "\n", encoding="ascii"
            )
            env = _remote_environment(root, latest, home)
            before = observe_product_paths(install, home)
            base = f"https://github.com/example/{latest.command}/releases"
            expected = [f"{base}/latest", f"{base}/download/v1.2.4/release-plan.json"]
            requests = root / "requests"

            status = old.run(install, home, "status", "--online", installed=True, env=env)
            require(status, 1)
            self.assertIn(b"is verified", status.stdout)
            self.assertIn(b"GitHub Latest reported product", status.stdout)
            self.assertNotIn(b"eligible for the observed installation", status.stdout)
            self.assertIn(b"No release target for", status.stderr)
            self.assertEqual(requests.read_text(encoding="ascii").splitlines(), expected)
            self.assertEqual(observe_product_paths(install, home), before)

            requests.unlink()
            update = old.run(install, home, "update", "--no-modify-path", installed=True, env=env)
            self.refusal(update, b"No release target for")
            self.assertEqual(requests.read_text(encoding="ascii").splitlines(), expected)
            self.assertEqual(observe_product_paths(install, home), before)
            self.assertEqual(list((root / "temp").iterdir()), [])

            # The saved route still recovers existing work under the lock
            # before applying the candidate's compatibility rules.
            interrupted = latest.run(
                install, home, "--no-modify-path", env=latest.environment(home, TECTRUN_FAULT="2:before")
            )
            self.assertNotEqual(interrupted.returncode, 0)
            self.assertTrue((old.record(install) / "journal").is_file())
            self.assertFalse((install / old.exe).exists())
            saved = run_argv(
                [latest.engine, "--plan-file", editable, "--install-dir", install, "--no-modify-path"],
                env=latest.environment(home),
            )
            self.refusal(saved, b"No release target for")
            self.active(old, install)
            self.assertEqual(observe_product_paths(install, home), before)

    def test_l_latest_rechecks_the_current_record_after_handoff(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old", fault_engine=fault_engine())
            latest = prepare(root / "latest", "1.2.4", fault_engine=fault_engine())
            competing = prepare(root / "competing", "1.2.5")
            require(old.run(install, home, "--no-modify-path"))
            marker, gate = root / "plan-ready", root / "plan-release"
            remote = _remote_environment(root, latest, home)
            env = remote | {
                "TECTRUN_TEST_TRANSFER_MARKER": str(marker),
                "TECTRUN_TEST_STALLED_ASSET": "release-plan.json",
                "TECTRUN_TEST_RELEASE_TRANSFER": str(gate),
            }
            with subprocess.Popen(
                old.invocation(install, "update", "--no-modify-path", installed=True),
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as parent:
                try:
                    wait_marker(marker, parent)
                    require(competing.run(install, home, "--no-modify-path"))
                    before = observe_product_paths(install)
                    gate.touch()
                    stdout, stderr = parent.communicate(timeout=timeout(20))
                    self.refusal(
                        subprocess.CompletedProcess(parent.args, parent.returncode, stdout, stderr),
                        b"GitHub Latest would downgrade",
                    )
                finally:
                    gate.touch()
                    if parent.poll() is None:
                        parent.kill()
                        parent.communicate(timeout=timeout(5))
            self.assertNotIn(b"Inspect installation status", stderr)
            self.assertFalse(list(root.glob("tectrun-*")))
            self.active(competing, install)
            self.assertEqual(observe_product_paths(install), before)
            base = f"https://github.com/example/{latest.command}/releases"
            requests = root / "requests"
            comparison = [f"{base}/latest", f"{base}/download/v1.2.4/release-plan.json"]
            self.assertEqual(
                requests.read_text(encoding="ascii").splitlines(),
                [*comparison, f"{base}/download/v1.2.4/{latest.engine.name}"],
            )

            # The same release is refused before fetching an engine when
            # Quick Install can already observe the default destination.
            requests.unlink()
            result = run_argv(
                [latest.engine, "--plan-file", latest.plan_file, "--quick", "--no-modify-path"],
                env=remote | {"XDG_BIN_HOME": str(install)},
            )
            self.refusal(result, b"GitHub Latest would downgrade")
            self.assertEqual(requests.read_text(encoding="ascii").splitlines(), comparison)
            self.assertEqual(observe_product_paths(install), before)

    def test_l_definitive_child_failures_clean_the_handoff(self) -> None:
        for missing_archive in (False, True):
            with self.subTest(missing_archive=missing_archive), workspace() as root:
                home, install = root / "home", root / "bin"
                old = prepare(root / "old", fault_engine=fault_engine())
                candidate = prepare(
                    root / "candidate", "1.2.4", probe_mode="wrong", fault_engine=fault_engine()
                )
                require(old.run(install, home, "--no-modify-path"))
                before = observe_product_paths(install, home)
                env = _remote_environment(root, candidate, home)
                if missing_archive:
                    candidate.archive.unlink()
                result = old.run(install, home, "update", "--no-modify-path", installed=True, env=env)
                expected = b"NotFound" if missing_archive else b"Expected the downloaded program to report"
                self.refusal(result, expected)
                self.assertNotIn(b"Inspect installation status", result.stderr)
                self.assertEqual(observe_product_paths(install, home), before)
                self.assertFalse(list(root.glob("tectrun-*")))
                self.assertFalse(list((root / "temp").iterdir()))

    def test_l_child_process_loss_retains_evidence_without_a_retry(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old", fault_engine=fault_engine())
            candidate = prepare(root / "candidate", "1.2.4", fault_engine=fault_engine())
            require(old.run(install, home, "--no-modify-path"))
            env = _remote_environment(root, candidate, home)
            crash = old.run(
                install,
                home,
                "update",
                "--no-modify-path",
                installed=True,
                env=env | {"TECTRUN_FAULT": "2:before"},
            )
            self.refusal(crash, b"Inspect installation status")
            self.assertNotIn(b"--plan-file", crash.stderr)
            (handoff,) = root.glob("tectrun-*")
            self.assertEqual((handoff / candidate.engine.name).read_bytes(), candidate.engine.read_bytes())
            self.assertTrue((old.record(install) / "journal").is_file())
            require(candidate.run(install, home, "--no-modify-path"))
            self.active(candidate, install)

    def test_l_committed_child_keeps_success_after_closed_stdout(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old", fault_engine=fault_engine())
            candidate = prepare(
                root / "candidate", "1.2.4", probe_mode="blocked", fault_engine=fault_engine()
            )
            require(old.run(install, home, "--no-modify-path"))
            marker, gate = root / "probe-ready", root / "probe-release"
            env = _remote_environment(root, candidate, home) | {
                "TECTRUN_TEST_PROBE_MARKER": str(marker),
                "TECTRUN_TEST_PROBE_RELEASE": str(gate),
            }
            with subprocess.Popen(
                old.invocation(install, "update", "--no-modify-path", installed=True),
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as parent:
                try:
                    wait_marker(marker, parent)
                    if parent.stdout is None:
                        self.fail("Engine stdout pipe was not created.")
                    parent.stdout.close()
                    gate.touch()
                    _, stderr = parent.communicate(timeout=timeout(25))
                    self.assertEqual(parent.returncode, 0, stderr)
                    self.assertIn(b"Broken pipe", stderr)
                    self.assertNotIn(b"Inspect installation status", stderr)
                finally:
                    gate.touch()
                    if parent.poll() is None:
                        parent.kill()
                        parent.communicate(timeout=timeout(5))
            self.active(candidate, install)
            self.assertFalse(list(root.glob("tectrun-*")))

    def test_l_parent_sigterm_cancels_quick_install(self) -> None:
        self._assert_handoff_cancels(installed=False)

    def test_l_parent_sigterm_cancels_installed_update(self) -> None:
        self._assert_handoff_cancels(installed=True)

    def test_l_parent_sigterm_stops_latest_bootstrap_engine_and_archive_transfers(self) -> None:
        for transfer in ("latest", "release-plan.json", "engine", "archive", "after stdout closes"):
            with self.subTest(transfer=transfer), workspace() as root:
                home, install = root / "home", root / "bin"
                old = prepare(root / "old", fault_engine=fault_engine())
                newer = prepare(root / "new", "1.2.4", fault_engine=fault_engine())
                require(old.run(install, home, "--no-modify-path"))
                before = observe_product_paths(install)
                marker = root / "transfer-ready"
                env = _remote_environment(root, newer, home) | {
                    "TECTRUN_TEST_TRANSFER_MARKER": str(marker),
                    "TECTRUN_TEST_STALLED_ASSET": {
                        "engine": newer.engine.name,
                        "archive": newer.asset,
                        "after stdout closes": "latest",
                    }.get(transfer, transfer),
                }
                if transfer == "archive":
                    env.pop(f"{newer.prefix}_DOWNLOAD_BASE")
                    args = newer.invocation(install, "--no-modify-path")
                elif transfer == "release-plan.json":
                    args = newer.invocation(install, "--quick", "--no-modify-path")
                else:
                    args = old.invocation(install, "update", "--no-modify-path", installed=True)
                if transfer == "after stdout closes":
                    env["TECTRUN_TEST_CLOSE_CURL_STDOUT"] = "1"
                with subprocess.Popen(
                    args,
                    env=env,
                    stdin=subprocess.DEVNULL,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    start_new_session=True,
                ) as parent:
                    try:
                        wait_marker(marker, parent)
                        curl_pid = int(marker.read_text(encoding="ascii"))
                        parent.send_signal(signal.SIGTERM)
                        stdout, stderr = parent.communicate(timeout=timeout(5))
                        self.assertEqual(parent.returncode, 143, (stdout, stderr))
                    finally:
                        if parent.poll() is None:
                            os.killpg(parent.pid, signal.SIGKILL)
                            parent.communicate(timeout=timeout(5))
                with self.assertRaises(ProcessLookupError):
                    os.kill(curl_pid, 0)
                self.assertEqual(stdout, b"")
                self.assertNotIn(b"--plan-file", stderr)
                self.assertEqual(observe_product_paths(install), before)
                self.assertEqual(list(root.glob("tectrun-*")), [])
                self.assertEqual(list((root / "temp").iterdir()), [])

    def test_l_parent_sigterm_during_committed_update_with_full_stdout(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old", fault_engine=fault_engine())
            newer = prepare(root / "new", "1.2.4", probe_mode="blocked", fault_engine=fault_engine())
            require(old.run(install, home, "--no-modify-path"))
            marker, gate = root / "probe-ready", root / "probe-release"
            env = _remote_environment(root, newer, home) | {
                "TECTRUN_TEST_PROBE_MARKER": str(marker),
                "TECTRUN_TEST_PROBE_RELEASE": str(gate),
            }
            reader_fd, writer_fd = os.pipe()
            with io.FileIO(reader_fd, "rb") as reader, io.FileIO(writer_fd, "wb") as writer:
                os.set_blocking(writer.fileno(), False)
                # Fill down to the last byte so even a short result must wait.
                for block in (b"\x00" * 4096, b"\x00"):
                    with self.assertRaises(BlockingIOError):
                        while True:
                            os.write(writer.fileno(), block)
                os.set_blocking(writer.fileno(), True)
                with subprocess.Popen(
                    old.invocation(install, "update", "--no-modify-path", installed=True),
                    env=env,
                    stdin=subprocess.DEVNULL,
                    stdout=writer,
                    stderr=subprocess.PIPE,
                    start_new_session=True,
                ) as parent:
                    writer.close()
                    parent.stdout = reader
                    try:
                        wait_marker(marker, parent)
                        gate.touch()
                        stage = install / f".{newer.command}-transaction"
                        deadline = time.monotonic() + timeout(10)
                        while time.monotonic() < deadline:
                            if not stage.exists() and (install / newer.exe).read_bytes() == newer.payload:
                                break
                            time.sleep(0.02)
                        else:
                            self.fail("Update did not commit while stdout was full.")
                        self.assertIsNone(parent.poll())
                        require(newer.run(install, home, "status", installed=True))
                        parent.send_signal(signal.SIGTERM)
                        stdout, stderr = parent.communicate(timeout=timeout(10))
                    finally:
                        if parent.poll() is None:
                            os.killpg(parent.pid, signal.SIGTERM)
                            parent.communicate(timeout=timeout(10))
                result = stdout.lstrip(b"\x00")
                self.assertEqual(parent.returncode, 0, (result, stderr))
                self.assertIn(os.fsencode(install / newer.exe), result)
            self.active(newer, install)

    def _assert_handoff_cancels(self, *, installed: bool) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old", fault_engine=fault_engine())
            newer = prepare(root / "new", "1.2.4", probe_mode="blocked", fault_engine=fault_engine())
            require(old.run(install, home, "--no-modify-path"))
            before = observe_product_paths(install)
            marker, gate = root / "probe-ready", root / "probe-release"
            env = _remote_environment(root, newer, home)
            blocked_env = env | {
                "TECTRUN_TEST_PROBE_MARKER": str(marker),
                "TECTRUN_TEST_PROBE_RELEASE": str(gate),
            }
            if installed:
                args = old.invocation(install, "update", "--no-modify-path", installed=True)
            else:
                args = newer.invocation(install, "--quick", "--no-modify-path")
            with subprocess.Popen(
                args,
                env=blocked_env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                start_new_session=True,
            ) as parent:
                try:
                    wait_marker(marker, parent)
                    probe_pid = int(marker.read_text(encoding="ascii"))
                    parent.send_signal(signal.SIGTERM)
                    stdout, stderr = parent.communicate(timeout=timeout(5))
                    self.assertEqual(parent.returncode, 143, (stdout, stderr))
                    self.assertEqual(stdout, b"")
                finally:
                    if parent.poll() is None:
                        os.killpg(parent.pid, signal.SIGTERM)
                        parent.communicate(timeout=timeout(10))

            self.assertFalse(gate.exists())
            with self.assertRaises(ProcessLookupError):
                os.kill(probe_pid, 0)
            self.assertEqual(observe_product_paths(install), before)
            self.active(old, install)
            commands = [
                shlex.split(line)
                for line in stderr.decode("utf-8").splitlines()
                if line.startswith("'") and "--plan-file" in line
            ]
            self.assertEqual(len(commands), 1, stderr)
            retry = commands[0]
            engine, plan = Path(retry[0]), Path(retry[2])
            self.assertEqual(engine.name, newer.engine.name)
            self.assertEqual(engine.parent, plan.parent)
            self.assertEqual(engine.read_bytes(), newer.engine.read_bytes())
            self.assertEqual(plan.read_bytes(), (newer.bundle / "release-plan.json").read_bytes())
            self.assertEqual(
                retry[1:],
                [
                    "--plan-file",
                    str(plan),
                    "--version",
                    "v1.2.4",
                    "--handoff=2:latest",
                    *(["update"] if installed else []),
                    "--install-dir",
                    str(install),
                    "--no-modify-path",
                ],
            )
            # The cancelled probe can no longer activate this release, even if its gate opens.
            gate.touch()
            self.assertEqual(observe_product_paths(install), before)
            require(run_argv(retry, env=blocked_env))
            self.active(newer, install)

    def test_l_quick_install_offers_a_confirmed_replacement(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin ' space"
            release = prepare(root / "release", fault_engine=fault_engine())
            env = _remote_environment(root, release, home)
            (release.bundle / release.asset).write_bytes(release.archive.read_bytes())
            env[f"{release.prefix}_DOWNLOAD_BASE"] = str(release.bundle)
            install.mkdir()
            unmanaged = install / release.exe
            unmanaged.write_bytes(b"independent executable")
            unmanaged.chmod(0o755)
            failed = run_argv(
                [
                    "/bin/sh",
                    release.bundle / "quick-install.sh",
                    "--install-dir",
                    install,
                    "--no-modify-path",
                ],
                env=env,
            )
            self.refusal(failed, b"Existing executable has no installation record")
            self.assertEqual(unmanaged.read_bytes(), b"independent executable")
            stages = list((root / "temp").iterdir())
            self.assertEqual(len(stages), 1)
            retry_engine = stages[0] / release.engine.name
            retry_plan = stages[0] / "release.plan"
            self.assertEqual(retry_engine.read_bytes(), release.engine.read_bytes())
            self.assertEqual(retry_plan.read_bytes(), (release.bundle / "release-plan.json").read_bytes())
            lines = failed.stderr.decode("utf-8").splitlines()
            commands = [
                line
                for line in lines
                if line.startswith("'") and str(retry_engine) in line and "--plan-file" in line
            ]
            retry = [shlex.split(line) for line in commands if "--replace-unmanaged" not in line]
            self.assertEqual(retry, [])
            self.assertNotIn(b"Inspect installation status", failed.stderr)
            # The replacement command requires the user's explicit consent.
            (replacement,) = [shlex.split(line) for line in commands if "--replace-unmanaged" in line]
            self.assertIn("--handoff=2:latest", replacement)
            require(run_argv(replacement, env=env))
            self.active(release, install)


class Linux(_Checks):
    def _libc(self) -> tuple[Literal["gnu", "musl"], Literal["gnu", "musl"]]:
        if sys.platform != "linux":
            self.fail("Libc selection qualification requires a Linux host.")
        # The stock-userland lanes run CPython linked with their native libc.
        # Querying its C library provides an independent expectation for /bin/sh.
        try:
            glibc = os.confstr("CS_GNU_LIBC_VERSION")
        except OSError as error:
            if error.errno != errno.EINVAL:
                raise
            glibc = None
        return ("gnu", "musl") if glibc is not None else ("musl", "gnu")

    def test_g_libc_selection_precedes_archive_acquisition(self) -> None:
        expected, other = self._libc()
        with workspace() as root:
            home = root / "home"
            matching = prepare(root / "matching", libc=expected)
            require(matching.run(root / "bin", home, "--no-modify-path"))
            self.active(matching, root / "bin")
            refused = prepare(root / "unsupported", libc=other)
            refused.archive.unlink()
            self.refusal(
                refused.run(root / "unused", home, "--no-modify-path"),
                b"No release target for",
            )
            self.assertFalse((root / "unused").exists())

    def test_l_online_libc_admission_refuses_mismatch_and_accepts_static_fallback(self) -> None:
        expected, other = self._libc()
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old", libc=expected, fault_engine=fault_engine())
            mismatch = prepare(root / "mismatch", "1.2.4", libc=other, fault_engine=fault_engine())
            fallback = prepare(root / "fallback", "1.2.4", libc="static", fault_engine=fault_engine())
            require(old.run(install, home, "--no-modify-path"))
            before = observe_product_paths(install, home)
            env = _remote_environment(root, mismatch, home)
            base = f"https://github.com/example/{old.command}/releases"
            metadata = [f"{base}/latest", f"{base}/download/v1.2.4/release-plan.json"]
            requests = root / "requests"
            refused = old.run(install, home, "update", "--no-modify-path", installed=True, env=env)
            self.refusal(refused, b"No release target for")
            self.assertEqual(requests.read_text(encoding="ascii").splitlines(), metadata)
            self.assertEqual(observe_product_paths(install, home), before)

            # Advertise both an unavailable dynamic payload and the compatible
            # static package. Acquire the engine only once that fallback exists.
            fallback_plan = fallback.bundle / "release-plan.json"
            plan = json.loads(fallback_plan.read_bytes())
            [wrong] = json.loads((mismatch.bundle / "release-plan.json").read_bytes())["targets"]
            wrong["asset"] = "unused-incompatible-libc.tar.gz"
            plan["targets"].insert(0, wrong)
            fallback_plan.write_text(
                json.dumps(plan, sort_keys=True, separators=(",", ":")) + "\n", encoding="ascii"
            )
            env["TECTRUN_TEST_BUNDLE"] = str(fallback.bundle)
            env[f"{fallback.prefix}_DOWNLOAD_BASE"] = str(fallback.archives)
            requests.unlink()
            status = old.run(install, home, "status", "--online", installed=True, env=env)
            require(status)
            self.assertIn(b"GitHub Latest is eligible for the observed installation", status.stdout)
            self.assertEqual(requests.read_text(encoding="ascii").splitlines(), metadata)
            self.assertEqual(observe_product_paths(install, home), before)

            requests.unlink()
            require(old.run(install, home, "update", "--no-modify-path", installed=True, env=env))
            self.active(fallback, install)
            installed_record = json.loads((fallback.record(install) / "record.json").read_bytes())
            self.assertEqual(installed_record["target"]["libc"], "static")
            self.assertEqual(
                requests.read_text(encoding="ascii").splitlines(),
                [*metadata, f"{base}/download/v1.2.4/{fallback.engine.name}"],
            )

    def test_i_non_utf8_install_directory_stays_byte_exact(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            home = root / "home"
            install = root / os.fsdecode(b"bin-caf\xe9")
            require(release.run(install, home))
            self.active(release, install)
            self.assertIn(b"bin-caf\xe9", (home / ".profile").read_bytes())
            require(release.run(install, home, "uninstall", installed=True))
            self.uninstalled(release, install)


class Windows(_Checks):
    def test_a_saved_launcher_cleanup_failure_after_help_is_not_a_commit(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            env = release.environment(root / "home")
            env[f"{release.prefix}_DOWNLOAD_BASE"] = str(release.bundle)
            launcher, staged = _saved_launcher(release, env)
            env["TECTRUN_TEST_SAVED_LAUNCHER"] = launcher[-1]
            wrapper = root / "add-unrelated-file.ps1"
            wrapper.write_text(_PS_HELP_WITH_FOREIGN_ENTRY, encoding="ascii")
            result = run_argv([*launcher[:-1], wrapper], env=env)
            require(result, 1)
            self.assertIn(b"--install-dir", result.stdout)
            self.assertIn(b"Could not remove the private launcher directory.", result.stderr)
            (directory,) = staged.iterdir()
            foreign = directory / "unrelated"
            self.assertEqual(list(directory.iterdir()), [foreign])
            self.assertEqual(foreign.read_bytes(), b"belongs to someone else")
            self.assertFalse((staged.parent / "Programs").exists())

    def test_a_saved_launcher_reports_committed_incomplete_cleanup(self) -> None:
        with workspace() as root:
            release = prepare(root / "release", probe_mode="blocked")
            home, install = root / "home", root / "bin"
            marker, gate = root / "probe-ready", root / "probe-release"
            env = release.environment(
                home,
                TECTRUN_TEST_PROBE_MARKER=str(marker),
                TECTRUN_TEST_PROBE_RELEASE=str(gate),
            )
            (release.bundle / release.asset).write_bytes(release.archive.read_bytes())
            env[f"{release.prefix}_DOWNLOAD_BASE"] = str(release.bundle)
            launcher, staged = _saved_launcher(release, env)
            with subprocess.Popen(
                [*launcher, "--install-dir", str(install), "--no-modify-path"],
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as child:
                try:
                    # The outer wait includes PowerShell startup, engine verification
                    # and staging. The engine's probe deadline is separate.
                    wait_marker(marker, child, seconds=60)
                    (directory,) = staged.iterdir()
                    foreign = directory / "unrelated"
                    foreign.write_bytes(b"belongs to someone else")
                finally:
                    active_error = sys.exception()
                    gate.touch()
                    try:
                        stdout, stderr = child.communicate(timeout=timeout(25))
                    except subprocess.TimeoutExpired:
                        child.kill()
                        stdout, stderr = child.communicate(timeout=timeout(5))
                        if active_error is None:
                            raise
                    if isinstance(active_error, TimeoutError):
                        active_error.add_note(
                            f"After releasing the probe: exit={child.returncode}, "
                            f"stdout={stdout!r}, stderr={stderr!r}"
                        )
            require(subprocess.CompletedProcess(child.args, child.returncode, stdout, stderr), 3)
            self.assertIn(b"Could not remove the private launcher directory.", stderr)
            # Windows PowerShell wraps Write-Error output at the console width.
            self.assertIn(str(directory).encode(), b"".join(stderr.splitlines()))
            self.assertEqual(list(directory.iterdir()), [foreign])
            self.assertEqual(foreign.read_bytes(), b"belongs to someone else")
            self.active(release, install)

    def test_e_saved_engine_uninstalls_when_parent_forbids_sibling_creation(self) -> None:
        with workspace() as root:
            home, parent = root / "home", root / "restricted parent"
            install = parent / "bin"
            install.mkdir(parents=True)
            release = prepare(root / "release")
            system = Path(os.environ["SYSTEMROOT"]) / "System32"
            identity = run_argv([system / "whoami.exe", "/user", "/fo", "csv", "/nh"])
            require(identity)
            sid = next(csv.reader(identity.stdout.decode("ascii", errors="replace").splitlines()))[-1]
            self.assertRegex(sid, r"^S-1-[0-9-]+$")
            acl = system / "icacls.exe"
            require(run_argv([acl, parent, "/deny", f"*{sid}:(AD)"]))
            try:
                with self.assertRaises(PermissionError):
                    (parent / "negative-control").mkdir()
                require(release.run(install, home, "--no-modify-path"))
                release.archive.unlink()
                result = release.run(install, home, "uninstall", installed=True)
                require(result)
                self.uninstalled(release, install)
                self.assertEqual(list(parent.iterdir()), [install])
                retained = list(install.glob(f".{release.command}-retired-engine-*"))
                self.assertEqual(len(retained), 1, (retained, result.stderr))
                directory = retained[0]
                self.assertIn(b"The installer retained", result.stderr)
                self.assertIn(str(directory).encode("utf-8"), result.stderr)
                self.assertEqual(
                    {path.name for path in directory.iterdir()},
                    {"tectrun-engine.exe", "retired-image.json"},
                )
                self.assertEqual((directory / "tectrun-engine.exe").read_bytes(), release.engine.read_bytes())
            finally:
                require(run_argv([acl, parent, "/remove:d", f"*{sid}"]))

    def test_l_installed_update_preserves_release_when_system_curl_proxy_refuses(self) -> None:
        with workspace() as root, socket.socket() as proxy:
            home, install = root / "home", root / "bin"
            release = prepare(root / "release")
            require(release.run(install, home, "--no-modify-path"))
            before = observe_product_paths(install)
            proxy.bind(("127.0.0.1", 0))
            proxy.listen()
            proxy.settimeout(timeout(10))

            def refuse_connect() -> bytes:
                connection, _ = proxy.accept()
                with connection, connection.makefile("rb") as request:
                    connection.settimeout(timeout(5))
                    line = request.readline(4096)
                    for header in request:
                        if header == b"\r\n":
                            break
                    connection.sendall(
                        b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    return line

            env = release.environment(
                home,
                HTTPS_PROXY=f"http://127.0.0.1:{proxy.getsockname()[1]}",
                NO_PROXY="",
            )
            with ThreadPoolExecutor(max_workers=1) as replies:
                request = replies.submit(refuse_connect)
                result = run_argv(
                    release.invocation(install, "update", "--no-modify-path", installed=True),
                    env=env,
                    seconds=15,
                )
                self.assertEqual(request.result(), b"CONNECT github.com:443 HTTP/1.1\r\n")
            self.refusal(result, b"TransferFailed")
            self.assertEqual(observe_product_paths(install), before)

    def test_e_saved_engine_uninstall_completes_while_original_image_is_mapped(self) -> None:
        with workspace() as root:
            home, install, temporary = root / "home", root / "bin", root / "temporary"
            temporary.mkdir()
            release = prepare(root / "release")
            env = release.environment(home, TMP=str(temporary), TEMP=str(temporary))
            require(release.run(install, home, "--no-modify-path", env=env))
            release.archive.unlink()
            env.pop(f"{release.prefix}_DOWNLOAD_BASE")
            siblings = set(root.iterdir())
            result = release.run(install, home, "uninstall", installed=True, env=env)
            require(result)
            self.uninstalled(release, install)
            retained = set(root.iterdir()) - siblings
            self.assertEqual(len(retained), 1, (retained, result.stderr))
            directory = retained.pop()
            self.assertIn(str(directory).encode("utf-8"), result.stderr)
            images = list(directory.iterdir())
            self.assertEqual([path.name for path in images], ["tectrun-engine.exe"])
            self.assertEqual(images[0].read_bytes(), release.engine.read_bytes())
            images[0].unlink()
            directory.rmdir()

    def test_c_live_image_survives_installed_update(self) -> None:
        with workspace() as root:
            home, install = root / "home", root / "bin"
            old = prepare(root / "old")
            newer = prepare(root / "new", "1.2.4")
            require(old.run(install, home, "--no-modify-path"))
            marker = root / "live-image"
            with subprocess.Popen(
                [install / old.exe, "--hold"],
                env=old.environment(home, TECTRUN_TEST_LIVE_MARKER=str(marker)),
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as child:
                try:
                    wait_marker(marker, child)
                    require(newer.run(install, home, "update", "--version", "v1.2.4", "--no-modify-path"))
                    self.active(newer, install)
                    self.assertIsNone(child.poll())
                    stdout, stderr = child.communicate(input=b"release\n", timeout=timeout(10))
                    self.assertEqual(child.returncode, 0, (stdout, stderr))
                finally:
                    if child.poll() is None:
                        child.kill()
                        child.communicate(timeout=timeout(5))
            require(newer.run(install, home, "uninstall", installed=True))
            self.uninstalled(newer, install)

    def test_i_junction_destination_is_refused_before_mutation(self) -> None:
        with workspace() as root:
            release = prepare(root / "release")
            physical, alias = root / "physical", root / "junction"
            physical.mkdir()
            cmd = Path(os.environ["SYSTEMROOT"]) / "System32" / "cmd.exe"
            require(run_argv([cmd, "/d", "/c", "mklink", "/J", alias, physical]))
            try:
                result = release.run(alias, root / "home", "--no-modify-path")
                self.refusal(result, b"reparse point")
                self.assertEqual(list(physical.iterdir()), [])
            finally:
                alias.rmdir()
