# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Exercise generated scripts with independently produced synthetic releases."""

import io
import os
import platform
import shutil
import signal
import subprocess
import tarfile
import tempfile
import time
import unittest
from contextlib import contextmanager, suppress
from hashlib import sha256
from pathlib import Path
lazy from collections.abc import Iterator

from tectrun.profile import load
from tectrun.publish import publish
from tectrun.render import bundle, script, verify

SHELL = Path("/bin/sh")


def load_tests(
    _loader: unittest.TestLoader, _tests: unittest.TestSuite, _pattern: str | None
) -> unittest.TestSuite:
    """Native tests run only through explicit qualification."""
    return unittest.TestSuite()


TAGS = ("1.2.3", "1.2.4")
HANGING_VERSION_PROBE = b"""#!/bin/sh
trap '' TERM
printf '%s\\n' "$$" > "$HOME/version-probe-pid"
exec /bin/sleep 120
"""
FOREGROUND_HELPER_PROBE = b"""#!/bin/sh
trap '' TERM
printf '%s\\n' "$$" > "$HOME/version-probe-pid"
/bin/sh -c 'trap "" TERM; printf "%s\\n" "$$" > "$HOME/version-helper-pid"; exec /bin/sleep 120'
printf 'sample 1.2.4\\n'
"""


def checksum(path: Path) -> str:
    """Format the fixture SHA-256 entry independently of Tectrun."""
    return f"{sha256(path.read_bytes()).hexdigest()}  {path.name}\n"


def version_program(output: str) -> bytes:
    """Create a fixture that reports the supplied bytes as its version."""
    return b"#!/bin/sh\nprintf '%b' '" + output.encode().replace(b"\n", b"\\n") + b"'\n"


class PosixTests(unittest.TestCase):
    def setUp(self) -> None:
        temp = tempfile.TemporaryDirectory(prefix="tectrun-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.home = self.root / "home"
        self.home.mkdir()
        self.tools = self.root / "tools"
        self.tools.mkdir()
        self.bin = self.root / "quoted ' $ dir"
        self.program = self.bin / "sample"
        self.receipt = self.bin / ".sample-install"
        self.startup = self.home / ".profile"
        self.original = b"# Original marker without final newline"
        self.startup.write_bytes(self.original)
        self.env = {
            "PATH": f"{self.tools}:/usr/bin:/bin",
            "HOME": str(self.home),
            "TMPDIR": str(self.root),
            "SHELL": "/bin/sh",
            "RELEASES": str(self.root),
            "SAMPLE_INSTALL_DIR": str(self.bin),
            "LC_ALL": "C",
        }
        kernel = {"Darwin": "macos", "Linux": "linux"}[platform.system()]
        arch = {"arm64": "aarch64", "aarch64": "aarch64", "x86_64": "x86_64"}[platform.machine()]
        self.profile = self.root / "tectrun.toml"
        self.profile.write_text(
            f"""schema_version = 1
[product]
id = "test-sample"
name = "Grid’s fixture – ' $"
command = "sample"
environment_prefix = "SAMPLE"
[release]
repository = "example/sample"
checksum_manifest = "sha256sums"
installer_manifest = "installer-sha256sums"
[[targets]]
os = "{kernel}"
arch = "{arch}"
asset = "cli-{{version}}.tar.gz"
executable = "packaged-sample"
archive_root = "publish-{{version}}"
legal_files = ["LICENSE"]
""",
            encoding="utf-8",
        )
        for version in TAGS:
            release = self.root / version
            source = os.environ.get("TECTRUN_TEST_REVISION", "b" * 40)
            files = bundle(self.profile, "v" + version, "a" * 40, source)
            publish(release, files)
            verify(release, files)
            (release / "installer-sha256sums").write_text(checksum(release / "install.sh"), encoding="ascii")
            self.archive(version)

    def archive(
        self,
        version: str,
        *,
        duplicate: bool = False,
        kind: bytes | None = None,
        legal: bool = True,
        program: bytes | None = None,
    ) -> None:
        release = self.root / version
        asset = release / f"cli-{version}.tar.gz"
        prefix = f"publish-{version}/"
        with tarfile.open(asset, "w:gz") as archive:

            def add(name: str, data: bytes, member_type: bytes = tarfile.REGTYPE) -> None:
                member = tarfile.TarInfo(name)
                member.type = member_type
                member.size = len(data)
                member.linkname = "unrelated" if member_type != tarfile.REGTYPE else ""
                archive.addfile(member, io.BytesIO(data))

            data = program
            if data is None:
                data = version_program(f"sample {version}\n")
            add(prefix + "packaged-sample", b"" if kind else data, kind or tarfile.REGTYPE)
            if duplicate:
                add(prefix + "packaged-sample", data)
            if legal:
                add(prefix + "LICENSE", b"Synthetic fixture")
        (release / "sha256sums").write_text(checksum(asset), encoding="ascii")
        (release / f"desktop-{version}.tar.gz").write_bytes(b"desktop smoke sentinel")

    def invoke(
        self, version: str = TAGS[0], *args: str, success: bool = True, **extra: str
    ) -> subprocess.CompletedProcess[str]:
        env = self.env | {"SAMPLE_DOWNLOAD_BASE": str(self.root / version)} | extra
        result = subprocess.run(
            [SHELL, self.root / version / "install.sh", *args],
            env=env,
            text=True,
            capture_output=True,
            timeout=30,
            check=False,
        )
        self.assertEqual(result.returncode == 0, success, result.stdout + result.stderr)
        return result

    def snapshot(self) -> dict[str, bytes]:
        found = [self.program, self.startup, *sorted(self.receipt.rglob("*"))]
        return {str(path): path.read_bytes() for path in found if path.is_file()}

    def fixture_tool(self, name: str, body: str) -> Path:
        path = self.tools / name
        path.write_text("#!/bin/sh\n" + body, encoding="utf-8")
        path.chmod(0o755)
        return path

    def minimal_tool_path(self) -> Path:
        """Create a host tool set with no network transfer program."""
        commands = """
            awk cat chmod cmp cp dd find grep gzip head mkdir mktemp mv rm
            rmdir sed setsid sleep sort stat tail tar tr uname wc
        """
        for name in (*commands.split(), "sha256sum", "shasum"):
            executable = shutil.which(name, path="/usr/bin:/bin")
            if executable:
                (self.tools / name).symlink_to(executable)
        return self.tools

    def test_missing_cmp_refuses_before_release_requests(self) -> None:
        tools = self.minimal_tool_path()
        (tools / "cmp").unlink()
        self.fixture_tool("curl", 'printf "%s\\n" transfer >>"$HOME/requests"; exit 1')
        help_result = self.invoke(TAGS[0], "--help", PATH=str(tools))
        self.assertIn("Usage:", help_result.stdout)
        result = self.invoke(success=False, PATH=str(tools), SAMPLE_DOWNLOAD_BASE="https://mirror.invalid")
        self.assertIn("Required command is missing: cmp.", result.stderr)
        quick = self.root / TAGS[0] / "quick-install.sh"
        result = subprocess.run(
            [SHELL, quick],
            env=self.env | {"PATH": str(tools)},
            text=True,
            capture_output=True,
            timeout=30,
            check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Required command is missing: cmp.", result.stderr)
        self.assertFalse((self.home / "requests").exists())
        self.assertFalse(self.bin.exists())
        self.assertEqual(self.startup.read_bytes(), self.original)

    def test_local_install_and_offline_uninstall_do_not_require_curl(self) -> None:
        tools = self.minimal_tool_path()
        result = self.invoke(success=False, PATH=str(tools), SAMPLE_DOWNLOAD_BASE="https://mirror.invalid")
        self.assertIn("Required command is missing: curl.", result.stderr)
        self.assertFalse(self.bin.exists())
        sleep_tool = tools / "sleep"
        sleep_target = sleep_tool.readlink()
        sleep_tool.unlink()
        result = self.invoke(success=False, PATH=str(tools))
        self.assertIn("Required command is missing: sleep.", result.stderr)
        self.assertFalse(self.bin.exists())
        sleep_tool.symlink_to(sleep_target)
        if platform.system() == "Linux":
            setsid_tool = tools / "setsid"
            setsid_target = setsid_tool.readlink()
            setsid_tool.unlink()
            result = self.invoke(success=False, PATH=str(tools))
            self.assertIn("Required command is missing: setsid.", result.stderr)
            self.assertFalse(self.bin.exists())
            setsid_tool.symlink_to(setsid_target)
        self.invoke(PATH=str(tools))
        (tools / "tar").unlink()
        (tools / "sleep").unlink()
        (tools / "setsid").unlink(missing_ok=True)
        self.invoke(TAGS[0], "--uninstall", PATH=str(tools), SAMPLE_DOWNLOAD_BASE=str(self.root / "absent"))
        self.assertFalse(self.program.exists())
        self.assertEqual(self.startup.read_bytes(), self.original)

    def test_cmp_failure_reports_comparison_failure(self) -> None:
        self.fixture_tool("cmp", "exit 2")
        result = self.invoke(success=False)
        self.assertIn("Could not compare the downloaded program version output", result.stderr)
        self.assertFalse(self.bin.exists())

    @contextmanager
    def _probe_process(self, version: str, *, group: int | None = None) -> Iterator[subprocess.Popen[str]]:
        env = self.env | {"SAMPLE_DOWNLOAD_BASE": str(self.root / version)}
        with subprocess.Popen(
            [SHELL, self.root / version / "install.sh"],
            env=env,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            start_new_session=group is None,
            process_group=-1 if group is None else group,
        ) as process:
            try:
                yield process
            except BaseException:
                # Bound fixture cleanup if a broken installer leaves detached jobs.
                for name in ("version-probe-pid", "version-helper-pid"):
                    # These markers are written only by our synthetic programs.
                    with suppress(FileNotFoundError, ProcessLookupError, ValueError):
                        child = int((self.home / name).read_text(encoding="ascii"))
                        if child > 1:
                            os.kill(child, signal.SIGKILL)
                raise
            finally:
                with suppress(ProcessLookupError):
                    os.killpg(process.pid if group is None else group, signal.SIGKILL)
                process.communicate(timeout=10)

    def _probe_timer(self, fixture_seconds: int) -> None:
        self.fixture_tool(
            "sleep",
            'test "$1" = 20 || exit 98\nprintf "%s\\n" "$$" > "$HOME/version-timer-pid"\n'
            f"exec /bin/sleep {fixture_seconds}\n",
        )

    def _assert_probe_jobs_reaped(self) -> None:
        for marker in ("version-probe-pid", "version-timer-pid"):
            child = int((self.home / marker).read_text(encoding="ascii"))
            self.assertGreater(child, 1)
            with self.subTest(marker=marker), self.assertRaises(ProcessLookupError):
                os.kill(child, 0)
        self.assertEqual(list(self.root.glob("sample-install.*")), [])

    def _wait_for_probe_markers(self, process: subprocess.Popen[str], *names: str) -> None:
        markers = [self.home / name for name in names]
        deadline = time.monotonic() + 10
        while not all(path.is_file() and path.stat().st_size for path in markers):
            if process.poll() is not None or time.monotonic() >= deadline:
                self.fail(f"The expected probe jobs did not start: {names}.")
            time.sleep(0.05)

    def _assert_helper_stopped(self) -> None:
        helper = int((self.home / "version-helper-pid").read_text(encoding="ascii"))
        self.assertGreater(helper, 1)
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            try:
                os.kill(helper, 0)
                if platform.system() == "Linux":
                    # The container's PID 1 may not immediately reap orphans.
                    state = Path(f"/proc/{helper}/stat").read_text().rsplit(") ", 1)[1][0]
                    if state == "Z":
                        return
            except ProcessLookupError, FileNotFoundError:
                return
            time.sleep(0.05)
        self.fail(f"The foreground helper is still running: {helper}.")

    def test_version_probe_timeout_restores_process_and_installation_state(self) -> None:
        self.invoke()
        before = self.snapshot()
        self.archive(TAGS[1], program=HANGING_VERSION_PROBE)
        self._probe_timer(1)
        with self._probe_process(TAGS[1]) as process:
            stdout, stderr = process.communicate(timeout=15)
            self.assertNotEqual(process.returncode, 0, stdout + stderr)
            self.assertIn("The version probe timed out after 20 seconds.", stderr)
            self._assert_probe_jobs_reaped()
            self.assertEqual(self.snapshot(), before)

    def test_version_probe_exit_status_is_preserved_and_watchdog_is_reaped(self) -> None:
        self.archive(
            TAGS[0],
            program=b"""#!/bin/sh
printf '%s\\n' "$$" > "$HOME/version-probe-pid"
attempt=0
while [ ! -s "$HOME/version-timer-pid" ]; do
    attempt=$((attempt + 1))
    [ "$attempt" -lt 100 ] || exit 98
    /bin/sleep 0.05
done
printf 'sample 1.2.3\\n'
exit 7
""",
        )
        self._probe_timer(120)
        with self._probe_process(TAGS[0]) as process:
            stdout, stderr = process.communicate(timeout=15)
            self.assertNotEqual(process.returncode, 0, stdout + stderr)
            self.assertIn("The verified program could not run (exit 7).", stderr)
            self._assert_probe_jobs_reaped()
            self.assertFalse(self.bin.exists())

    def test_interrupted_version_probe_reaps_both_children(self) -> None:
        self.archive(TAGS[0], program=HANGING_VERSION_PROBE)
        self._probe_timer(120)
        with self._probe_process(TAGS[0]) as process:
            self._wait_for_probe_markers(process, "version-probe-pid", "version-timer-pid")
            process.send_signal(signal.SIGTERM)
            stdout, stderr = process.communicate(timeout=15)
            self.assertEqual(process.returncode, 143, stdout + stderr)
            self._assert_probe_jobs_reaped()
            self.assertFalse(self.bin.exists())

    def test_version_probe_timeout_stops_foreground_helper_only_in_its_group(self) -> None:
        self.invoke()
        before = self.snapshot()
        self.archive(TAGS[1], program=FOREGROUND_HELPER_PROBE)
        self._probe_timer(1)
        with subprocess.Popen(["/bin/sleep", "120"], process_group=0) as unrelated:
            try:
                with self._probe_process(TAGS[1], group=unrelated.pid) as process:
                    stdout, stderr = process.communicate(timeout=15)
                    self.assertNotEqual(process.returncode, 0, stdout + stderr)
                    self.assertIn("The version probe timed out after 20 seconds.", stderr)
                    self._assert_probe_jobs_reaped()
                    self._assert_helper_stopped()
                    self.assertIsNone(unrelated.poll())
                    self.assertEqual(self.snapshot(), before)
            finally:
                unrelated.kill()
                unrelated.wait(timeout=10)

    def test_interrupted_version_probe_stops_foreground_helper(self) -> None:
        self.invoke()
        before = self.snapshot()
        self.archive(TAGS[1], program=FOREGROUND_HELPER_PROBE)
        self._probe_timer(120)
        with self._probe_process(TAGS[1]) as process:
            self._wait_for_probe_markers(
                process, "version-probe-pid", "version-timer-pid", "version-helper-pid"
            )
            process.send_signal(signal.SIGTERM)
            stdout, stderr = process.communicate(timeout=15)
            self.assertEqual(process.returncode, 143, stdout + stderr)
            self._assert_probe_jobs_reaped()
            self._assert_helper_stopped()
            self.assertEqual(self.snapshot(), before)

    def test_install_update_and_offline_uninstall(self) -> None:
        self.invoke()
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.3\n")
        self.invoke(TAGS[1])
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.4\n")
        self.assertEqual(self.startup.read_bytes().count(b"# Tectrun:"), 1)
        self.fixture_tool("curl", 'touch "$HOME/unexpected-download"; exit 91\n')
        self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/missing")
        self.assertFalse(self.program.exists())
        self.assertFalse(self.receipt.exists())
        self.assertFalse((self.home / "unexpected-download").exists())
        self.assertEqual(self.startup.read_bytes(), self.original)

    def test_adverse_payloads_preserve_install(self) -> None:
        self.invoke()
        installed = self.snapshot()
        for options in (
            {"program": version_program("sample 1.2.3\n")},
            {"program": version_program("sample 1.2.4\njunk\n")},
            {"duplicate": True},
            {"kind": tarfile.SYMTYPE},
            {"kind": tarfile.LNKTYPE},
            {"legal": False},
        ):
            with self.subTest(options=options):
                self.archive(TAGS[1], **options)
                self.invoke(TAGS[1], success=False)
                self.assertEqual(self.snapshot(), installed)
        self.archive(TAGS[1])
        manifest = self.root / TAGS[1] / "sha256sums"
        good = manifest.read_text()
        for bad in (good + good, "f" * 64 + good[64:], good.replace("  ", "   ")):
            manifest.write_text(bad)
            self.invoke(TAGS[1], success=False)
            self.assertEqual(self.snapshot(), installed)

    def test_ownership_refusals_and_backup(self) -> None:
        self.bin.mkdir()
        self.program.symlink_to(self.startup)
        self.invoke(TAGS[0], "--replace-unmanaged", success=False)
        self.program.unlink()
        self.program.write_bytes(b"#!/bin/sh\nexit 0\n")
        self.program.chmod(0o755)
        before = self.program.read_bytes()
        self.invoke(TAGS[0], success=False)
        self.invoke(TAGS[0], "--uninstall", success=False)
        self.invoke(TAGS[0], "--replace-unmanaged")
        [backup] = self.root.glob(".sample-recovery.*")
        self.assertEqual((backup / "sample").read_bytes(), before)
        snapshot = self.snapshot()
        self.program.write_bytes(b"changed")
        self.invoke(TAGS[1], "--replace-unmanaged", success=False)
        self.invoke(TAGS[0], "--uninstall", success=False)
        self.assertEqual(self.program.read_bytes(), b"changed")
        self.program.write_bytes(snapshot[str(self.program)])
        (self.receipt / "unrelated").write_bytes(b"keep")
        self.invoke(TAGS[0], "--uninstall", success=False)
        self.assertEqual((self.receipt / "unrelated").read_bytes(), b"keep")
        (self.receipt / "unrelated").unlink()
        moved = self.root / "moved"
        self.bin.rename(moved)
        self.invoke(TAGS[0], "--uninstall", SAMPLE_INSTALL_DIR=str(moved), success=False)
        moved.rename(self.bin)
        self.program.unlink()
        self.invoke(TAGS[0], "--uninstall")
        self.assertTrue(backup.exists())

    def test_path_aliases_and_duplicates(self) -> None:
        alias = self.home / ".bashrc"
        os.link(self.startup, alias)
        self.invoke(SHELL="/bin/bash")
        self.assertEqual(self.startup.read_bytes().count(b"# Tectrun:"), 1)
        self.assertTrue(self.startup.samefile(alias))
        self.invoke(TAGS[0], "--uninstall")
        self.assertEqual(self.startup.read_bytes(), self.original)
        alias.unlink()
        target = self.home / "actual"
        self.startup.rename(target)
        self.startup.symlink_to(target)
        self.invoke()
        self.assertTrue(self.startup.is_symlink())
        line = target.read_bytes().splitlines()[-1] + b"\n"
        with target.open("ab") as stream:
            stream.write(line)
        self.invoke(TAGS[0], "--uninstall")
        self.assertEqual(target.read_bytes().count(line), 2)
        alternate = self.root / "with:colon"
        self.invoke(SAMPLE_INSTALL_DIR=str(alternate))
        self.invoke(TAGS[0], "--uninstall", SAMPLE_INSTALL_DIR=str(alternate))
        self.assertEqual(target.read_bytes().count(line), 2)

    def test_locks_and_stale_preflight(self) -> None:
        self.invoke()
        for lock in (self.bin / ".sample-install.lock", self.home / ".cli-installer-path.lock"):
            lock.mkdir()
            self.invoke(TAGS[1], success=False)
            lock.rmdir()
        self.fixture_tool(
            "curl",
            r"""
            while [ "$1" != --output ]; do shift; done
            out=$2; name=${3##*/}
            /bin/cp "$RELEASES/1.2.4/$name" "$out" || exit
            case "$name" in *.tar.gz) printf 'external replacement' > "$SAMPLE_INSTALL_DIR/sample" ;; esac
        """,
        )
        result = self.invoke(TAGS[1], success=False, SAMPLE_DOWNLOAD_BASE="https://mirror.invalid")
        self.assertIn("modified", result.stderr)
        self.assertEqual(self.program.read_bytes(), b"external replacement")

    def test_move_failure_and_signal_restore(self) -> None:
        self.invoke()
        installed = self.snapshot()
        wrapper = self.fixture_tool(
            "mv",
            r"""
            for item do final=$item; done
            case "$MODE:$final" in
                install:*"/.sample-install") case "$*" in *new-state*) exit 92 ;; esac ;;
                rollback:*"/.sample-install") exit 93 ;;
                signal:*previous-state)
                    /bin/mv "$@" || exit
                    kill -TERM "$INSTALLER_PID"
                    exit 0 ;;
            esac
            /bin/mv "$@"
        """,
        )
        self.invoke(TAGS[1], success=False, MODE="install")
        self.assertEqual(self.snapshot(), installed)
        result = subprocess.run(
            [
                SHELL,
                "-c",
                'INSTALLER_PID=$$; export INSTALLER_PID; exec "$@"',
                "tectrun-test",
                SHELL,
                self.root / TAGS[0] / "install.sh",
                "--uninstall",
            ],
            env=self.env | {"MODE": "signal"},
            capture_output=True,
            timeout=30,
            check=False,
        )
        self.assertEqual(result.returncode, 143, result.stdout + result.stderr)
        self.assertEqual(self.snapshot(), installed)
        result = self.invoke(TAGS[1], success=False, MODE="rollback")
        self.assertIn("restoration was incomplete", result.stderr)
        [evidence] = self.bin.glob(".sample-stage.*")
        self.assertTrue((evidence / "previous-state").is_dir())
        wrapper.unlink()
        self.invoke(TAGS[1], success=False)

    def test_public_quick_install_checks_pinned_bytes(self) -> None:
        self.fixture_tool(
            "curl",
            r"""
            out=
            while [ "$#" -gt 1 ]; do
                case "$1" in --output) out=$2; shift ;; --write-out) shift ;; esac
                shift
            done
            printf '%s\n' "$1" >> "$HOME/requests"
            case "$1" in
                */latest)
                    if [ "${MODE-}" = selector ]; then printf '%s\n' 'https://github.com/example/sample/releases/tag/v1.2.3'
                    elif [ -f "$HOME/resolved" ]; then
                        printf '%s' 'https://github.com/example/sample/releases/tag/v1.2.4'
                    else
                        touch "$HOME/resolved"
                        printf '%s' 'https://github.com/example/sample/releases/tag/v1.2.3'
                    fi ;;
                */download/v1.2.3/*)
                    /bin/cp "$RELEASES/1.2.3/${1##*/}" "$out" || exit
                    if [ "${MODE-}:${1##*/}" = partial:install.sh ]; then exit 18; fi ;;
                *) exit 98 ;;
            esac
        """,
        )
        quick = self.root / TAGS[0] / "quick-install.sh"

        def run(**env: str) -> subprocess.CompletedProcess[str]:
            (self.home / "resolved").unlink(missing_ok=True)
            return subprocess.run(
                [SHELL, quick], env=self.env | env, text=True, capture_output=True, timeout=30, check=False
            )

        for option in ({"MODE": "partial"}, {"MODE": "selector"}, {"SAMPLE_DOWNLOAD_BASE": "/ambient"}):
            result = run(**option)
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertFalse(self.program.exists())
        manifest = self.root / TAGS[0] / "installer-sha256sums"
        original = manifest.read_text()
        for invalid in (original + original, "0" * 64 + original[64:]):
            manifest.write_text(invalid)
            self.assertNotEqual(run().returncode, 0)
            self.assertFalse(self.program.exists())
        manifest.write_text(original)
        (self.home / "requests").unlink()
        result = run()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.3\n")
        requests = (self.home / "requests").read_text().splitlines()
        self.assertEqual(len(requests), 5, requests)
        self.assertTrue(all("/download/v1.2.3/" in request for request in requests[1:]))
        self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/offline")

    def test_flat_second_product_in_shared_directory(self) -> None:
        self.invoke()
        original = self.program.read_bytes()
        profile = self.root / "other.toml"
        settings = (
            self.profile.read_text(encoding="utf-8")
            .replace("test-sample", "other-product")
            .replace('command = "sample"', 'command = "other"')
            .replace("cli-{version}", "other")
            .replace('archive_root = "publish-{version}"\n', "")
            .replace('legal_files = ["LICENSE"]\n', "")
        )
        profile.write_text(settings, encoding="utf-8")
        version = TAGS[0]
        release = self.root / version
        product, _ = load(profile, version)
        other = release / "other.sh"
        other.write_bytes(script("install.sh", product, version, "a" * 40, "b" * 40))
        asset = release / "other.tar.gz"
        with tarfile.open(asset, "w:gz") as archive:
            data = b"#!/bin/sh\nprintf 'other 1.2.3\\n'\n"
            member = tarfile.TarInfo("packaged-sample")
            member.size = len(data)
            archive.addfile(member, io.BytesIO(data))
        with (release / "sha256sums").open("a", encoding="ascii") as manifest:
            manifest.write(checksum(asset))
        env = self.env | {"SAMPLE_DOWNLOAD_BASE": str(release)}
        subprocess.run([SHELL, other, "--no-modify-path"], env=env, check=True, capture_output=True)
        self.assertEqual(self.program.read_bytes(), original)
        self.invoke(version, "--uninstall")
        self.assertEqual(subprocess.check_output([self.bin / "other", "--version"]), b"other 1.2.3\n")
        self.assertIn(b"# Tectrun: test-sample", self.startup.read_bytes())
        subprocess.run([SHELL, other, "--uninstall"], env=env, check=True, capture_output=True)

    def test_saved_installer_refuses_a_moved_alias(self) -> None:
        alias = self.root / "alias"
        self.bin.mkdir()
        alias.symlink_to(self.bin)
        self.invoke(SAMPLE_INSTALL_DIR=str(alias))
        moved = self.root / "new location"
        self.bin.rename(moved)
        alias.unlink()
        alias.symlink_to(moved)
        result = self.invoke(TAGS[0], "--uninstall", success=False, SAMPLE_INSTALL_DIR=str(alias))
        self.assertIn("physical directory", result.stderr)
        self.assertTrue((moved / "sample").is_file())

    def test_architecture_and_version_rejected_before_mutation(self) -> None:
        self.fixture_tool("uname", 'case "$1" in -s) printf "Linux\\n" ;; *) printf "other\\n" ;; esac\n')
        self.invoke(success=False)
        self.invoke(TAGS[0], "--version", "1.2.3\njunk", success=False)
        self.invoke(TAGS[0], "--version", "1.2.4", success=False)
        self.assertFalse(self.bin.exists())
