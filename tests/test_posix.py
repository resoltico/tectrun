# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Exercise generated scripts with independently produced synthetic releases."""

import io
import os
import platform
import shlex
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

from tectrun.publish import publish
from tectrun.render import bundle, verify
from tests.installer_contract import ADMISSION_CASES, OPERATION_OUTCOMES, manifest_cases, version_cases
from tests.product_observation import ProductSnapshot, observe_product_paths, seed_product_roots
from tests.test_localization import VECTORS, reordered_help_bundle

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
WAIT_MARKER = r"""
wait_marker() {
    ticks=0
    while [ ! -f "$HOME/$1" ]; do
        ticks=$((ticks + 1))
        [ "$ticks" -lt 100 ] || exit 98
        sleep .05
    done
}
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
            "TECTRUN_LANG": "en",
        }
        provider = os.environ.get("TECTRUN_TEST_MKDIR") or shutil.which("mkdir", path="/usr/bin:/bin")
        self.assertIsNotNone(provider)
        self.env["FIXTURE_MKDIR"] = str(provider)
        if "TECTRUN_TEST_MKDIR" in os.environ:
            (self.tools / "mkdir").symlink_to(str(provider))
        kernel = {"Darwin": "macos", "Linux": "linux"}[platform.system()]
        machine = platform.machine()
        if kernel == "macos" and machine == "x86_64":
            # A translated Python reports x86_64 on an ARM64 Mac.
            arm_hardware = subprocess.check_output(
                ["/usr/sbin/sysctl", "-in", "hw.optional.arm64"], timeout=10
            ).strip()
            if arm_hardware == b"1":
                machine = "arm64"
        arch = {"arm64": "aarch64", "aarch64": "aarch64", "x86_64": "x86_64"}[machine]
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
        path.unlink(missing_ok=True)
        path.write_text("#!/bin/sh\n" + body, encoding="utf-8")
        path.chmod(0o755)
        return path

    def minimal_tool_path(self) -> Path:
        """Create a host tool set with no network transfer program."""
        commands = """
            awk cat chmod cmp cp dd find grep gzip head mkdir mkfifo mktemp mv od rm
            rmdir sed setsid sleep sort stat tail tar tr uname wc
        """
        for name in (*commands.split(), "sha256sum", "shasum"):
            executable = shutil.which(name, path="/usr/bin:/bin")
            if executable and not (self.tools / name).exists():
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
        self.invoke(TECTRUN_LANG="de")
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.3\n")
        before = self.snapshot()
        self.invoke(TECTRUN_LANG="ko")
        self.assertEqual(self.snapshot(), before)
        self.invoke(TAGS[1], TECTRUN_LANG="ja")
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.4\n")
        self.assertEqual(self.startup.read_bytes().count(b"# Tectrun:"), 1)
        self.fixture_tool("curl", 'touch "$HOME/unexpected-download"; exit 91\n')
        self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/missing", TECTRUN_LANG="lv")
        self.assertFalse(self.program.exists())
        self.assertFalse(self.receipt.exists())
        self.assertFalse((self.home / "unexpected-download").exists())
        self.assertEqual(self.startup.read_bytes(), self.original)

    def assert_version_change(self, previous: str, version: str) -> None:
        result = self.invoke(version)
        self.assertIn(f"changed from {previous} to {version} at {self.program}.", result.stdout)
        self.assertEqual(result.stderr, "")

    def test_lifecycle_preserves_product_state_and_retains_shared_path(self) -> None:
        app, data = seed_product_roots(self.home)
        settings = app / "settings.toml"
        settings.write_bytes(b'theme = "night"\n')
        settings.chmod(0o400)
        for version in TAGS:
            self.archive(
                version,
                program=(
                    b'#!/bin/sh\nif [ "$#" = 1 ] && [ "$1" = --version ]; then\n'
                    + f"    printf 'sample {version}\\n'\n".encode()
                    + b'    exit 0\nfi\ntouch "$HOME/unexpected-product-launch"\nexit 2\n'
                ),
            )

        link = app / "settings-link"
        link.symlink_to(settings.name)
        original = observe_product_paths(app, data)
        self.invoke()
        self.assertEqual(
            observe_product_paths(app, data), original, "Fresh install changed seeded product state"
        )
        sibling = self.bin / "operator notes"
        sibling.write_bytes(b"keep beside the program")
        original |= observe_product_paths(sibling)

        def assert_product_state() -> None:
            self.assertEqual(observe_product_paths(app, data, sibling), original)
            self.assertFalse((self.home / "unexpected-product-launch").exists())

        before = self.snapshot()
        release = self.root / TAGS[1]
        asset, manifest = release / f"cli-{TAGS[1]}.tar.gz", release / "sha256sums"
        payload, digest_list = asset.read_bytes(), manifest.read_bytes()
        self.archive(TAGS[1], program=version_program("sample 1.2.3\n"))
        result = self.invoke(TAGS[1], success=False)
        self.assertIn("sample 1.2.3", result.stderr)
        asset.write_bytes(payload)
        manifest.write_bytes(digest_list)
        self.assertEqual(self.snapshot(), before)
        assert_product_state()
        for previous, version in ((TAGS[0], TAGS[1]), (TAGS[1], TAGS[0])):
            self.assert_version_change(previous, version)
            self.assertEqual(
                subprocess.check_output([self.program, "--version"]), f"sample {version}\n".encode()
            )
            self.assertEqual((self.receipt / "version").read_text(), version + "\n")
            assert_product_state()

        profile = self.startup.read_bytes()
        self.fixture_tool("curl", 'touch "$HOME/unexpected-download"; exit 91\n')
        result = self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/offline")
        self.assertIn("other files share this directory", result.stdout)
        self.assertIn(str(self.startup), result.stdout)
        self.assertIn("# Tectrun: test-sample (sample)", result.stdout)
        self.assertIn("Uninstall discarded the installation record", result.stdout)
        self.assertFalse(self.program.exists())
        self.assertFalse(self.receipt.exists())
        self.assertFalse((self.home / "unexpected-download").exists())
        assert_product_state()

        retry = self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/offline")
        self.assertNotIn("discarded the installation record", retry.stdout)
        self.assertEqual(self.startup.read_bytes(), profile)
        self.invoke()
        assert_product_state()
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.3\n")
        self.assertEqual((self.receipt / "version").read_text(), "1.2.3\n")
        self.assertEqual(self.startup.read_bytes(), profile)

    def test_packaged_version_probe_preservation_observer(self) -> None:
        version = TAGS[0]
        app, data = seed_product_roots(self.home)
        settings = app / "settings.toml"
        (data / "dangling").symlink_to("missing-target")
        probe_write = app / "probe-wrote"
        candidate = self.root / "extract" / "packaged-sample"
        candidate.parent.mkdir()
        working = self.root / "unrelated-working-directory"
        working.mkdir()
        output = b"sample 1.2.3\n"

        def probe() -> None:
            with tarfile.open(self.root / version / f"cli-{version}.tar.gz") as archive:
                payload = archive.extractfile(f"publish-{version}/packaged-sample")
                self.assertIsNotNone(payload)
                with payload:
                    candidate.write_bytes(payload.read())
            candidate.chmod(0o700)
            result = subprocess.run(
                [candidate, "--version"],
                env=self.env,
                cwd=working,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=20,
                check=True,
            )
            self.assertEqual(result.stdout, output)
            self.assertEqual(result.stderr, b"")

        def assert_preserved(before: ProductSnapshot) -> None:
            self.assertEqual(observe_product_paths(app, data, working), before, "Probe changed fixture state")

        for contents, mode in (
            (None, 0),
            (b'theme = "night"', 0o400),
            (b"[] nonsense", 0o600),
            (b"schema = 90210", 0o600),
        ):
            with self.subTest(contents=contents):
                if contents is not None:
                    settings.unlink(missing_ok=True)
                    settings.write_bytes(contents)
                    settings.chmod(mode)
                before = observe_product_paths(app, data, working)
                probe()
                assert_preserved(before)

        self.archive(
            version,
            program=b'#!/bin/sh\ntouch "$HOME/sample-config/probe-wrote"\n'
            + version_program(output.decode()).split(b"\n", 1)[1],
        )
        before = observe_product_paths(app, data, working)
        probe()
        with self.assertRaisesRegex(AssertionError, "Probe changed fixture state"):
            assert_preserved(before)
        self.assertEqual(probe_write.read_bytes(), b"")

    def test_retained_startup_path_distinguishes_opt_out_and_past_record(self) -> None:
        self.invoke()
        installed = self.startup.read_bytes()
        self.startup.write_bytes(self.original)
        result = self.invoke(TAGS[0], "--uninstall", "--no-modify-path")
        self.assertIn("PATH was left unchanged by request (--no-modify-path", result.stdout)
        self.assertIn("installation record listed a PATH edit", result.stdout)
        self.assertIn("Check the current file", result.stdout)
        self.assertNotIn("other files share", result.stdout)
        self.assertEqual(self.startup.read_bytes(), self.original)

        self.startup.write_bytes(installed)
        self.invoke()
        sibling = self.bin / "keep"
        sibling.touch()
        result = self.invoke(TAGS[0], "--uninstall")
        self.assertIn("other files share this directory", result.stdout)
        self.assertIn("listed no PATH edit", result.stdout)
        self.assertNotIn("listed a PATH edit", result.stdout)
        self.assertEqual(self.startup.read_bytes(), installed)
        self.assertTrue(sibling.exists())

    def test_retained_startup_guidance_leaves_identical_lines_in_place(self) -> None:
        for opt_out in (False, True):
            with self.subTest(opt_out=opt_out):
                self.startup.write_bytes(self.original)
                self.invoke()
                recorded_line = (self.receipt / "paths" / "0.line").read_bytes()
                duplicate = self.startup.read_bytes() + recorded_line
                self.startup.write_bytes(duplicate)
                sibling = self.bin / "unrelated"
                if not opt_out:
                    sibling.write_bytes(b"unowned sibling")

                options = ("--no-modify-path",) if opt_out else ()
                result = self.invoke(TAGS[0], "--uninstall", *options)
                reason = (
                    "PATH was left unchanged by request" if opt_out else "other files share this directory"
                )
                self.assertIn(reason, result.stdout)
                self.assertIn("an exact, unique match you can attribute to this installation", result.stdout)
                self.assertIn("Leave duplicate, edited or ambiguous entries in place.", result.stdout)
                self.assertEqual(self.startup.read_bytes(), duplicate)
                self.assertFalse(self.receipt.exists())
                if not opt_out:
                    self.assertEqual(sibling.read_bytes(), b"unowned sibling")
                    sibling.unlink()

    def test_retained_startup_notice_distinguishes_edited_and_absent_files(self) -> None:
        self.invoke()
        inode = self.startup.stat().st_ino
        changed = self.startup.read_bytes().replace(b"# Tectrun:", b"# retained by user:")
        self.startup.write_bytes(changed)
        self.assertEqual(self.startup.stat().st_ino, inode)
        found = subprocess.check_output(
            [SHELL, "-c", '. "$HOME/.profile"; command -v sample'],
            env=self.env,
            text=True,
            timeout=10,
        )
        self.assertEqual(found.strip(), str(self.program))
        result = self.invoke(TAGS[0], "--uninstall")
        self.assertIn("recorded PATH line could not be matched uniquely", result.stdout)
        self.assertIn(str(self.bin), result.stdout)
        self.assertIn("discarded the installation record", result.stdout)
        self.assertEqual(self.startup.read_bytes(), changed)
        self.assertFalse(self.receipt.exists())
        self.startup.write_bytes(self.original)
        self.invoke()
        self.startup.unlink()
        result = self.invoke(TAGS[0], "--uninstall")
        self.assertNotIn("Review the file", result.stdout)
        self.assertNotIn("discarded the installation record", result.stdout)
        self.assertFalse(self.startup.exists())
        self.assertFalse(self.receipt.exists())

    def test_preserves_installer_created_and_preexisting_empty_startup_files(self) -> None:
        fish = self.home / ".config/fish/conf.d/sample.fish"
        for startup, shell in ((self.startup, "/bin/sh"), (fish, "/usr/local/bin/fish")):
            for initially_present in (True, False):
                with self.subTest(startup=startup, initially_present=initially_present):
                    startup.unlink(missing_ok=True)
                    if initially_present:
                        startup.parent.mkdir(parents=True, exist_ok=True)
                        startup.touch()
                    self.invoke(SHELL=shell)
                    self.assertIn(b"# Tectrun:", startup.read_bytes())
                    result = self.invoke(TAGS[0], "--uninstall", SHELL=shell)
                    self.assertEqual(startup.read_bytes(), b"")
                    self.assertEqual(
                        "Kept installer-created startup file" in result.stdout, not initially_present
                    )

    def test_uninstall_preserves_user_bytes_added_after_startup_rewrite(self) -> None:
        self.startup.unlink()
        self.invoke()
        self.fixture_tool(
            "mv",
            """
            /bin/mv "$@" || exit
            for item do last=$item; done
            case "$last" in */previous-state) printf '# user edit\n' >>"$HOME/.profile" ;; esac
            """,
        )
        result = self.invoke(TAGS[0], "--uninstall")
        self.assertIn("Kept installer-created startup file", result.stdout)
        self.assertEqual(self.startup.read_bytes(), b"# user edit\n")
        self.assertFalse(self.receipt.exists())

    def test_retained_startup_notice_waits_for_receipt_cleanup(self) -> None:
        self.invoke()
        profile = self.startup.read_bytes()
        self.fixture_tool(
            "rm",
            """
            for item do last=$item; done
            case "$last" in */.sample-stage.*) exit 91 ;; esac
            exec /bin/rm "$@"
            """,
        )
        success, _ = OPERATION_OUTCOMES["uninstall cleanup failed"]
        result = self.invoke(TAGS[0], "--uninstall", "--no-modify-path", success=success)
        state = "removed" if not self.program.exists() and not self.receipt.exists() else "present"
        self.assertEqual((result.returncode == 0, state), OPERATION_OUTCOMES["uninstall cleanup failed"])
        self.assertIn("was removed. Cleanup is incomplete.", result.stderr)
        self.assertIn("Could not remove transaction cleanup files", result.stderr)
        self.assertNotIn("discarded the installation record", result.stdout)
        self.assertNotIn("has been uninstalled", result.stdout)
        [stage] = self.bin.glob(".sample-stage.*")
        self.assertTrue((stage / "previous-state" / "state.sha256").is_file())
        self.assertEqual(self.startup.read_bytes(), profile)

    def test_uninstall_reports_denial_removing_owned_empty_destination(self) -> None:
        modes = ("injected", "0755", "0111") if os.geteuid() != 0 else ("injected",)
        for mode in modes:
            with self.subTest(mode=mode):
                self.invoke()
                marker = self.home / "rmdir-status"
                marker.unlink(missing_ok=True)
                self.fixture_tool(
                    "rmdir",
                    """
                    if [ "$1" != "$SAMPLE_INSTALL_DIR" ]; then exec /bin/rmdir "$@"; fi
                    if [ "$FIXTURE_MODE" = injected ]; then exit 91; fi
                    /bin/chmod "$FIXTURE_MODE" "$SAMPLE_INSTALL_DIR"
                    /bin/chmod u-w "$FIXTURE_PARENT"
                    /bin/rmdir "$@"
                    status=$?
                    printf '%s\n' "$status" >"$FIXTURE_MARKER"
                    exit "$status"
                    """,
                )
                try:
                    result = self.invoke(
                        TAGS[0],
                        "--uninstall",
                        success=False,
                        FIXTURE_MODE=mode,
                        FIXTURE_PARENT=str(self.root),
                        FIXTURE_MARKER=str(marker),
                    )
                    if mode != "injected":
                        self.assertNotEqual(int(marker.read_text()), 0)
                finally:
                    self.root.chmod(0o700)
                    if self.bin.exists():
                        self.bin.chmod(0o755)
                self.assertEqual(list(self.bin.iterdir()), [])
                self.assertIn(
                    f"Could not verify removal of the installation directory: {self.bin}", result.stderr
                )
                self.assertIn("was removed. Cleanup is incomplete.", result.stderr)
                self.assertNotIn("has been uninstalled", result.stdout)
                self.assertEqual(self.startup.read_bytes(), self.original)
                self.assertFalse((self.home / ".cli-installer-path.lock").exists())
                self.bin.rmdir()

    def test_uninstall_preserves_observed_replacement_and_nonempty_destination(self) -> None:
        self.fixture_tool(
            "rmdir",
            """
            if [ "$1" != "$SAMPLE_INSTALL_DIR" ]; then exec /bin/rmdir "$@"; fi
            case "$FIXTURE_CHANGE" in
                populated) printf '%s' unrelated >"$1/foreign" ;;
                gone) /bin/rmdir "$1" ;;
                replaced) /bin/rmdir "$1" && /bin/mv "$FIXTURE_REPLACEMENT" "$1" ;;
            esac
            exit 91
            """,
        )
        replacement = self.root / "replacement"
        for change in ("populated", "gone", "replaced"):
            with self.subTest(change=change):
                self.invoke()
                if change == "replaced":
                    replacement.mkdir()
                    (replacement / "foreign").write_bytes(b"unrelated")
                result = self.invoke(
                    TAGS[0],
                    "--uninstall",
                    FIXTURE_CHANGE=change,
                    FIXTURE_REPLACEMENT=str(replacement),
                )
                self.assertEqual(result.stderr, "")
                self.assertEqual(self.startup.read_bytes(), self.original)
                if change == "gone":
                    self.assertFalse(self.bin.exists())
                else:
                    self.assertEqual((self.bin / "foreign").read_bytes(), b"unrelated")
                    (self.bin / "foreign").unlink()
                    self.bin.rmdir()

    def test_term_after_uninstall_commit_preserves_status_and_finishes_cleanup(self) -> None:
        scratch = self.root / "uninstall-scratch"
        scratch.mkdir()
        pid_file = self.root / "installer-pid"
        for preexisting in (False, True):
            with self.subTest(preexisting=preexisting):
                if preexisting:
                    self.bin.mkdir()
                self.invoke()
                if not (self.tools / "cat").exists():
                    self.fixture_tool(
                        "cat",
                        """
                        case "$1" in
                            */previous-state/paths/0.file)
                                kill -TERM "$(/bin/cat "$FIXTURE_INSTALLER_PID")" ;;
                        esac
                        exec /bin/cat "$@"
                        """,
                    )
                env = self.env | {"FIXTURE_INSTALLER_PID": str(pid_file), "TMPDIR": str(scratch)}
                script = self.root / TAGS[0] / "install.sh"
                with subprocess.Popen(
                    [SHELL, script, "--uninstall"],
                    env=env,
                    text=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                ) as child:
                    pid_file.write_text(str(child.pid), encoding="ascii")
                    stdout, stderr = child.communicate(timeout=30)
                self.assertEqual(child.returncode, 143, stdout + stderr)
                self.assertNotIn("Cleanup is incomplete", stderr)
                self.assertEqual(self.bin.exists(), preexisting)
                if preexisting:
                    self.assertEqual(list(self.bin.iterdir()), [])
                self.assertFalse(self.program.exists())
                self.assertFalse(self.receipt.exists())
                self.assertEqual(self.startup.read_bytes(), self.original)
                self.assertFalse((self.home / ".cli-installer-path.lock").exists())
                self.assertEqual(list(scratch.iterdir()), [])

    def test_receipt_inventory_refuses_unexpected_members_and_unsupported_schema(self) -> None:
        self.invoke()
        original = self.snapshot()
        for kind, name in (
            ("file", "literal ' $(extra)"),
            ("directory", "empty"),
            ("link", "dangling"),
            ("file", "split\nentry"),
            ("file", "terminal\x1b[31m"),
        ):
            with self.subTest(kind=kind, name=name):
                extra = self.receipt / "legal" / name
                if kind == "directory":
                    extra.mkdir()
                elif kind == "link":
                    extra.symlink_to("missing-target")
                else:
                    extra.write_bytes(b"undisclosed contents")
                mode = extra.lstat().st_mode
                for version, args in ((TAGS[1], ()), (TAGS[0], ("--uninstall",))):
                    result = self.invoke(version, *args, success=False)
                    self.assertIn("Cannot verify installation record", result.stderr)
                    if name.isprintable():
                        self.assertIn(f"Unexpected installation record entry: legal/{name}", result.stderr)
                    else:
                        self.assertNotIn("Unexpected installation record entry", result.stderr)
                        self.assertNotIn(name, result.stderr)
                    self.assertNotIn("undisclosed contents", result.stderr)
                    self.assertNotIn("Use the matching installer", result.stderr)
                    self.assertEqual(extra.lstat().st_mode, mode)
                    if kind == "file":
                        self.assertEqual(extra.read_bytes(), b"undisclosed contents")
                    if kind == "link":
                        self.assertEqual(extra.readlink(), Path("missing-target"))
                if kind == "directory":
                    extra.rmdir()
                else:
                    extra.unlink()
                self.assertEqual(self.snapshot(), original)

        format_file = self.receipt / "format"
        seal = self.receipt / "state.sha256"
        seal_text = seal.read_bytes()
        format_bytes = format_file.read_bytes()
        unsupported = b"tectrun-posix-999\n"
        format_file.write_bytes(unsupported)
        old_digest = sha256(format_bytes).hexdigest().encode()
        self.assertIn(old_digest + b"  format\n", seal_text)
        seal.write_bytes(seal_text.replace(old_digest, sha256(unsupported).hexdigest().encode()))
        sealed = self.snapshot()
        result = self.invoke(TAGS[0], "--uninstall", success=False)
        self.assertIn("Cannot verify installation record", result.stderr)
        self.assertNotIn("Unexpected installation record entry", result.stderr)
        self.assertEqual(self.snapshot(), sealed)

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
        legal_file = self.receipt / "legal" / "LICENSE"
        legal_bytes = legal_file.read_bytes()
        legal_file.unlink()
        result = self.invoke(TAGS[0], "--uninstall", success=False)
        self.assertIn(str(self.receipt), result.stderr)
        self.assertNotIn("Unexpected installation record entry", result.stderr)
        self.assertEqual(
            self.snapshot(), {name: data for name, data in snapshot.items() if name != str(legal_file)}
        )
        legal_file.write_bytes(legal_bytes)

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
        original = self.program.read_bytes()
        self.program.write_bytes(b"locally modified executable")
        modified = self.snapshot()
        for locale, headline, remedy in (
            (
                "es",
                "Se modificó el archivo ejecutable gestionado",
                "Conserva tus cambios o elige otro directorio",
            ),
            ("de", "Die verwaltete ausführbare Datei wurde verändert", "wählen Sie ein anderes Verzeichnis"),
            (
                "ja",
                "管理対象の実行ファイルが変更されています",
                "変更内容を保持するか、別のディレクトリを選んでください",
            ),
        ):
            with self.subTest(locale=locale):
                refused = self.invoke(TAGS[1], "--replace-unmanaged", success=False, TECTRUN_LANG=locale)
                self.assertIn(headline, refused.stderr)
                self.assertIn(remedy, refused.stderr)
                self.assertIn(str(self.receipt), refused.stderr)
                self.assertEqual(self.snapshot(), modified)
        self.program.write_bytes(original)
        installed = self.snapshot()
        for lock, locale, explanation in (
            (self.bin / ".sample-install.lock", "es", "qué proceso posee el bloqueo"),
            (self.home / ".cli-installer-path.lock", "de", "Prozess, der die Sperre hält"),
        ):
            lock.mkdir()
            result = self.invoke(TAGS[1], success=False, TECTRUN_LANG=locale)
            self.assertIn(str(lock), result.stderr)
            self.assertIn(explanation, result.stderr)
            self.assertTrue(lock.is_dir())
            self.assertEqual(self.snapshot(), installed)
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

        self.receipt.rename(self.root / "previous-receipt")
        self.program.write_bytes(b"original unmanaged program")
        result = self.invoke(
            TAGS[1],
            "--replace-unmanaged",
            success=False,
            TECTRUN_LANG="es",
            SAMPLE_DOWNLOAD_BASE="https://mirror.invalid",
        )
        self.assertIn("La instalación cambió desde la comprobación inicial", result.stderr)
        self.assertIn("Revisa el archivo de destino actual y vuelve a intentarlo", result.stderr)
        self.assertEqual(self.program.read_bytes(), b"external replacement")
        self.assertFalse(self.receipt.exists())
        self.assertFalse(list(self.root.glob(".sample-recovery.*")))

    def test_refuses_known_bad_mkdir_before_mutation(self) -> None:
        tool = self.fixture_tool(
            "mkdir",
            """
            if [ "$1" = --version ]; then printf '%s\\n' 'mkdir (uutils coreutils) 0.10.0'; exit; fi
            : > "$HOME/bad-mkdir-used"
            exec "$FIXTURE_MKDIR" "$@"
            """,
        )
        self.assertIn("Usage:", self.invoke(TAGS[0], "--help").stdout)
        result = self.invoke(success=False)
        self.assertIn("Cannot lock safely", result.stderr)
        self.assertFalse(self.bin.exists())
        self.assertEqual(self.startup.read_bytes(), self.original)
        self.assertFalse((self.home / "bad-mkdir-used").exists())
        real = self.env["FIXTURE_MKDIR"]
        tool.unlink()
        tool.symlink_to(real)
        self.invoke()
        before = self.snapshot()
        self.fixture_tool("mkdir", "printf '%s\\n' 'mkdir (uutils coreutils) 0.10.0'\n")
        self.assertIn("Cannot lock safely", self.invoke(TAGS[0], "--uninstall", success=False).stderr)
        self.assertEqual(self.snapshot(), before)
        tool.unlink()
        tool.symlink_to(real)
        self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/offline")
        self.assertFalse(self.bin.exists())
        self.assertEqual(self.startup.read_bytes(), self.original)

    def test_first_install_winner_does_not_claim_the_losers_leaf(self) -> None:
        self.archive(
            TAGS[0],
            program=(
                "#!/bin/sh\n"
                + WAIT_MARKER
                + ': > "$HOME/ready-$RACER"\n'
                + 'if [ "$RACER" = A ]; then wait_marker ready-B; else wait_marker leaf; fi\n'
                + "printf 'sample 1.2.3\\n'\n"
            ).encode(),
        )
        self.fixture_tool(
            "mkdir",
            WAIT_MARKER
            + """
            case "$RACER:$*" in
                "A:$SAMPLE_INSTALL_DIR" | "A:-p $SAMPLE_INSTALL_DIR")
                    "$FIXTURE_MKDIR" "$@" || exit
                    : > "$HOME/leaf"
                    wait_marker winner-holds
                    ;;
                "A:$SAMPLE_INSTALL_DIR/.sample-install.lock")
                    "$FIXTURE_MKDIR" "$@" && exit 97
                    : > "$HOME/loser-refused"
                    exit 1
                    ;;
                "B:$SAMPLE_INSTALL_DIR/.sample-install.lock")
                    "$FIXTURE_MKDIR" "$@" || exit
                    : > "$HOME/winner-holds"
                    wait_marker loser-refused
                    ;;
                *) exec "$FIXTURE_MKDIR" "$@" ;;
            esac
            """,
        )
        release = self.root / TAGS[0]
        command = [SHELL, release / "install.sh", "--no-modify-path"]
        env = self.env | {"SAMPLE_DOWNLOAD_BASE": str(release)}
        with subprocess.Popen(
            command, env=env | {"RACER": "A"}, stdout=subprocess.PIPE, stderr=subprocess.PIPE
        ) as loser:
            winner = subprocess.run(
                command, env=env | {"RACER": "B"}, capture_output=True, timeout=25, check=False
            )
            lost_out, lost_err = loser.communicate(timeout=25)
        self.assertEqual(winner.returncode, 0, winner.stdout + winner.stderr)
        self.assertEqual(loser.returncode, 1, lost_out + lost_err)
        self.assertIn(b"already locked", lost_err)
        self.assertEqual(set(self.bin.iterdir()), {self.program, self.receipt})
        self.assertIn(b"sample 1.2.3", winner.stdout)
        self.assertEqual((self.receipt / "created-dir").read_bytes(), b"0\n")
        self.invoke(
            TAGS[0], "--uninstall", "--no-modify-path", RACER="offline", SAMPLE_DOWNLOAD_BASE="/offline"
        )
        self.assertEqual(list(self.bin.iterdir()), [])

    def test_late_destination_changes_are_preserved(self) -> None:
        for scenario in ("identity", "anchor", "redirect", "binary", "receipt", "stage"):
            with self.subTest(scenario=scenario):
                parent = self.root / scenario
                parent.mkdir()
                target = parent / "bin"
                if scenario == "identity":
                    target.mkdir()
                self.archive(
                    TAGS[0],
                    program=b"""#!/bin/sh
                    set -e
                    case "$SCENARIO" in
                        identity)
                            mv "$SAMPLE_INSTALL_DIR" "$SAMPLE_INSTALL_DIR.old"
                            mkdir "$SAMPLE_INSTALL_DIR"
                            ;;
                        anchor) mv "$PARENT" "$PARENT.old"; mkdir "$PARENT" ;;
                        redirect) mkdir "$PARENT/other"; ln -s "$PARENT/other" "$SAMPLE_INSTALL_DIR" ;;
                        *) mkdir "$SAMPLE_INSTALL_DIR" ;;
                    esac
                    if [ "$SCENARIO" != anchor ]; then touch "$SAMPLE_INSTALL_DIR/neighbor"; fi
                    case "$SCENARIO" in
                        binary)
                            printf 'external executable' > "$SAMPLE_INSTALL_DIR/sample"
                            chmod +x "$SAMPLE_INSTALL_DIR/sample"
                            ;;
                        receipt) printf 'external' > "$SAMPLE_INSTALL_DIR/.sample-install" ;;
                        stage)
                            mkdir "$SAMPLE_INSTALL_DIR/.sample-stage.external"
                            printf 'external evidence' > "$SAMPLE_INSTALL_DIR/.sample-stage.external/evidence"
                            ;;
                    esac
                    printf 'sample 1.2.3\\n'
                    """,
                )
                result = self.invoke(
                    TAGS[0],
                    "--replace-unmanaged",
                    success=False,
                    SAMPLE_INSTALL_DIR=str(target),
                    SCENARIO=scenario,
                    PARENT=str(parent),
                )
                self.assertNotIn("version probe", result.stderr)
                self.assertFalse((target / ".sample-install.lock").exists())
                self.assertEqual(self.startup.read_bytes(), self.original)
                if scenario == "anchor":
                    self.assertFalse(target.exists())
                else:
                    self.assertTrue((target / "neighbor").is_file())
                    self.assertEqual((target / "sample").exists(), scenario == "binary")
                    if scenario == "binary":
                        self.assertEqual((target / "sample").read_bytes(), b"external executable")
                    if scenario == "receipt":
                        self.assertEqual((target / ".sample-install").read_bytes(), b"external")
                    if scenario == "stage":
                        evidence = target / ".sample-stage.external/evidence"
                        self.assertEqual(evidence.read_bytes(), b"external evidence")

    def test_install_leaf_ownership_through_parent_and_alias(self) -> None:
        parent = self.root / "no-parent-write"
        parent.mkdir()
        destination = parent / "existing"
        destination.mkdir()
        alias = self.root / "alias"
        alias.symlink_to(destination)
        parent.chmod(0o500)
        try:
            normal = self.env | {"SAMPLE_INSTALL_DIR": str(alias)}
            self.invoke(**normal)
            self.assertEqual((destination / ".sample-install/created-dir").read_bytes(), b"0\n")
            self.invoke(TAGS[0], "--uninstall", **normal)
            self.assertEqual(list(destination.iterdir()), [])
        finally:
            parent.chmod(0o700)
        nested = destination / "missing" / "leaf"
        target = {"SAMPLE_INSTALL_DIR": f"{alias}/missing/./leaf"}
        self.invoke(**target)
        self.invoke(TAGS[1], **target)
        self.assertEqual((nested / ".sample-install/created-dir").read_bytes(), b"1\n")
        self.invoke(TAGS[1], "--uninstall", **target)
        self.assertFalse(nested.exists())
        self.assertTrue(nested.parent.is_dir())

    def test_alias_with_trailing_line_break_never_mutates_sibling(self) -> None:
        sibling = self.root / "destination"
        sibling.mkdir()
        neighbor = sibling / "unrelated.txt"
        neighbor.write_bytes(b"untouched")
        destination = self.root / "destination\n"
        destination.mkdir()
        alias = self.root / "alias"
        alias.symlink_to(destination)
        target = destination / "bin"
        for present in (False, True):
            with self.subTest(present=present):
                if present:
                    target.mkdir()
                error = self.invoke(TAGS[0], success=False, SAMPLE_INSTALL_DIR=str(alias / "bin")).stderr
                self.assertIn("Paths containing newline or carriage return", error)
                self.assertEqual(list(sibling.iterdir()), [neighbor])
                self.assertEqual(neighbor.read_bytes(), b"untouched")
                self.assertEqual(list(destination.iterdir()), [target] if present else [])
                if present:
                    self.assertEqual(list(target.iterdir()), [])
                self.assertEqual(self.startup.read_bytes(), self.original)

    def test_existing_alias_after_missing_parent_traversal(self) -> None:
        destination = self.root / "destination"
        destination.mkdir()
        alias = self.root / "alias"
        alias.symlink_to(destination)
        skipped = self.root / "fresh"
        path = f"{skipped}/../alias/bin"
        self.invoke(TAGS[0], "--no-modify-path", SAMPLE_INSTALL_DIR=path)
        leaf = destination / "bin"
        program = leaf / "sample"
        result = subprocess.check_output([program, "--version"], timeout=10)
        self.assertEqual(result, b"sample 1.2.3\n")
        self.assertEqual((leaf / ".sample-install/created-dir").read_bytes(), b"1\n")
        self.invoke(
            TAGS[0],
            "--uninstall",
            "--no-modify-path",
            SAMPLE_INSTALL_DIR=path,
            SAMPLE_DOWNLOAD_BASE="/offline",
        )
        self.assertFalse(leaf.exists())
        self.assertTrue(alias.is_symlink())
        self.assertEqual(list(skipped.iterdir()), [])
        self.assertEqual(self.startup.read_bytes(), self.original)

    def test_late_alias_refuses_before_creating_missing_parent(self) -> None:
        destination = self.root / "destination"
        destination.mkdir()
        neighbor = destination / "neighbor"
        neighbor.write_bytes(b"untouched")
        self.archive(
            TAGS[0],
            program=b"""#!/bin/sh
            set -e
            ln -s "$RELEASES/destination" "$RELEASES/alias"
            printf 'sample 1.2.3\\n'
            """,
        )
        skipped = self.root / "fresh"
        result = self.invoke(TAGS[0], success=False, SAMPLE_INSTALL_DIR=f"{skipped}/../alias/bin")
        self.assertIn("Installation changed since preflight", result.stderr)
        self.assertFalse(skipped.exists())
        self.assertEqual(list(destination.iterdir()), [neighbor])
        self.assertEqual(neighbor.read_bytes(), b"untouched")
        self.assertEqual(self.startup.read_bytes(), self.original)

    def test_spanish_uninstall_refusal_preserves_the_shared_directory(self) -> None:
        self.invoke()
        neighbor = self.bin / "unrelated"
        neighbor.write_bytes(b"unrelated file")
        format_file = self.receipt / "format"
        format_file.unlink()
        before = self.snapshot()
        result = self.invoke(
            TAGS[0],
            "--uninstall",
            success=False,
            TECTRUN_LANG="es",
            SAMPLE_DOWNLOAD_BASE="/offline",
        )
        self.assertIn(str(format_file), result.stderr)
        self.assertIn("No borres el directorio compartido.", result.stderr)
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(neighbor.read_bytes(), b"unrelated file")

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

    def fixture_public_transport(self) -> None:
        self.fixture_tool(
            "curl",
            r"""
            out=
            format=
            while [ "$#" -gt 1 ]; do
                case "$1" in --output) out=$2; shift ;; --write-out) format=$2; shift ;; esac
                shift
            done
            printf '%s\n' "$1" >> "$HOME/requests"
            case "$1" in
                */latest)
                    if [ -f "$HOME/resolved" ]; then tag=v1.2.4
                    else touch "$HOME/resolved"; tag=v1.2.3; fi
                    endpoint=https://github.com/example/sample/releases/tag/$tag
                    case "${MODE-}" in
                        selector) printf '%s\n' "$endpoint";;
                        selector-missing-sentinel) printf '%s' "$endpoint";;
                        selector-nul) printf '%s\000%s' "$endpoint" '#TECTRUN-END';;
                        *) printf '%s%s' "$endpoint" "${format#'%{url_effective}'}";;
                    esac ;;
                */download/v1.2.3/*)
                    /bin/cp "$RELEASES/1.2.3/${1##*/}" "$out" || exit
                    case "${MODE-}:${1##*/}" in
                        partial:install.sh) exit 18 ;;
                        payload-fail:cli-*.tar.gz) exit 22 ;;
                    esac ;;
                *) exit 98 ;;
            esac
        """,
        )

    def test_public_quick_install_checks_pinned_bytes(self) -> None:
        self.fixture_public_transport()
        quick = self.root / TAGS[0] / "quick-install.sh"

        def run(**env: str) -> subprocess.CompletedProcess[str]:
            (self.home / "resolved").unlink(missing_ok=True)
            return subprocess.run(
                [SHELL, quick], env=self.env | env, text=True, capture_output=True, timeout=30, check=False
            )

        for option in (
            {"MODE": "partial"},
            {"MODE": "selector"},
            {"MODE": "selector-missing-sentinel"},
            {"MODE": "selector-nul"},
            {"SAMPLE_DOWNLOAD_BASE": "/ambient"},
            {"SAMPLE_UNINSTALL": "1"},
        ):
            result = run(**option)
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertFalse(self.program.exists())
            self.assertFalse(list(self.root.glob("tectrun-quick.*")))
        manifest = self.root / TAGS[0] / "installer-sha256sums"
        original = manifest.read_text()
        for invalid in (original + original, "0" * 64 + original[64:]):
            manifest.write_text(invalid)
            self.assertNotEqual(run().returncode, 0)
            self.assertFalse(self.program.exists())
        manifest.write_text(original)
        failed = run(MODE="payload-fail", SAMPLE_NO_MODIFY_PATH="0")
        self.assertEqual(failed.returncode, 1, failed.stdout + failed.stderr)
        self.assertIn("Could not download cli-1.2.3.tar.gz.", failed.stderr)
        (retained,) = self.root.glob("tectrun-quick.*")
        self.assertEqual((retained / "install.sh").read_bytes(), (quick.parent / "install.sh").read_bytes())
        retry = next(line for line in failed.stderr.splitlines() if line.startswith("sh "))
        retry_args = shlex.split(retry)
        self.assertEqual(Path(retry_args[1]), retained / "install.sh")
        self.assertIn("--public", retry_args)
        self.assertEqual(retry_args[retry_args.index("--version") + 1], "v" + TAGS[0])
        self.assertNotIn("--no-modify-path", retry_args)
        replay = subprocess.run(
            [SHELL, "-c", retry],
            env=self.env | {"SAMPLE_NO_MODIFY_PATH": "1"},
            encoding="utf-8",
            capture_output=True,
            timeout=30,
            check=False,
        )
        self.assertEqual(replay.returncode, 0, replay.stdout + replay.stderr)
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.3\n")
        self.assertEqual(self.startup.read_bytes(), self.original)
        self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/offline")
        shutil.rmtree(retained)
        (self.home / "requests").unlink()
        result = run()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.3\n")
        requests = (self.home / "requests").read_text().splitlines()
        self.assertEqual(len(requests), 5, requests)
        self.assertTrue(all("/download/v1.2.3/" in request for request in requests[1:]))
        self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/offline")

    def test_localized_help_and_missing_prerequisite_without_tools(self) -> None:
        empty_path = str(self.root / "no-tools")
        anchors = VECTORS["anchors"]
        for override, tag in VECTORS["overrides"].items():
            with self.subTest(override=override):
                help_result = self.invoke(TAGS[0], "--help", PATH=empty_path, TECTRUN_LANG=override)
                self.assertIn(anchors[tag][0], help_result.stdout)
                self.assertIn("Grid’s fixture – ' $", help_result.stdout)
                self.assertEqual(help_result.stderr, "")
                if tag == "ar":
                    for token in (
                        b"SAMPLE_VERSION",
                        b"SAMPLE_INSTALL_DIR",
                        b"SAMPLE_NO_MODIFY_PATH=1",
                        b"SAMPLE_DOWNLOAD_BASE",
                        b"--replace-unmanaged",
                        b"--no-modify-path",
                        b"--version",
                    ):
                        self.assertIn(token, help_result.stdout.encode("utf-8"))
        for tag, (_, diagnostic, _) in anchors.items():
            with self.subTest(tag=tag):
                result = self.invoke(success=False, PATH=empty_path, TECTRUN_LANG=tag)
                self.assertIn(diagnostic, result.stderr)
                self.assertIn("awk", result.stderr)
                self.assertEqual(result.stdout, "")
                self.assertFalse(self.bin.exists())

    def test_automatic_language_selection_from_session(self) -> None:
        if platform.system() == "Linux":
            vectors = (
                ("", "", "ja_JP.UTF-8", "fr:es_MX:ar", "es"),
                ("fr_FR", "ar_SA", "ja_JP", "nope:lv-LV", "lv"),
                ("C.UTF-8", "", "ja_JP", "ar", "en"),
                ("", "de_CH", "ja_JP", "bad!:zh-Latn-TW", "de"),
                ("", "invalid!", "ja_JP", "ko", "ko"),
                ("", "", "fr_FR", "unknown", "en"),
                ("", "", "invalid!", "", "en"),
            )
        else:
            vectors = (
                ("ar_SA.UTF-8", "ja_JP", "zh_TW", "lv", "ar"),
                ("", "de_CH.UTF-8", "zh_TW", "lv", "de"),
                ("C.UTF-8", "lv", "ar_SA", "ja", "en"),
            )
        for all_locale, messages, default, choices, expected in vectors:
            result = self.invoke(
                TAGS[0],
                "--help",
                TECTRUN_LANG="",
                LC_ALL=all_locale,
                LC_MESSAGES=messages,
                LANG=default,
                LANGUAGE=choices,
            )
            self.assertIn(VECTORS["anchors"][expected][0], result.stdout)

        if platform.system() == "Darwin":
            # Vary only the preferences returned by defaults. The emitted
            # installer still runs its stock plutil adapter and fallback paths.
            generated = (self.root / TAGS[0] / "install.sh").read_text(encoding="utf-8")
            native_read = "/usr/bin/defaults read -g AppleLanguages"
            self.assertEqual(generated.count(native_read), 1)
            script = self.root / "preferences-install.sh"
            script.write_text(
                generated.replace(native_read, 'printf "%s" "$MOCK_APPLE_LANGUAGES"'),
                encoding="utf-8",
            )
            for preferences, expected in (
                ('("fr-FR", <abcd>, "bad!", "ja-JP")', "ja"),
                ('("fr-FR")', "en"),
                ("()", "en"),
                ('{"0"="ja-JP";}', "de"),
                ("unparseable preference)", "de"),
            ):
                with self.subTest(preferences=preferences):
                    output = subprocess.check_output(
                        [SHELL, script, "--help"],
                        env=self.env
                        | {
                            "TECTRUN_LANG": "",
                            "LC_ALL": "",
                            "LC_MESSAGES": "",
                            "LANG": "de_CH.UTF-8",
                            "MOCK_APPLE_LANGUAGES": preferences,
                        },
                        encoding="utf-8",
                        timeout=15,
                    )
                    self.assertIn(VECTORS["anchors"][expected][0], output)

    def test_localized_refusal_explains_the_nonexecutable_unmanaged_target(self) -> None:
        self.bin.mkdir()
        original = b"existing file"
        self.program.write_bytes(original)
        self.program.chmod(0o644)
        for tag, record, executable in (
            ("de", "keinen Installationsnachweis", "keine lesbare ausführbare Datei"),
            ("ja", "インストール記録がなく", "読み取り可能な実行ファイルでもありません"),
        ):
            with self.subTest(tag=tag):
                result = self.invoke(TAGS[0], "--replace-unmanaged", success=False, TECTRUN_LANG=tag)
                self.assertIn(record, result.stderr)
                self.assertIn(executable, result.stderr)
                self.assertIn(str(self.program), result.stderr)
                self.assertEqual(self.program.read_bytes(), original)
                self.assertFalse(self.receipt.exists())
                self.assertEqual(self.startup.read_bytes(), self.original)

    def test_saved_replacement_retry_preserves_script_path_and_options(self) -> None:
        self.fixture_public_transport()
        reviewed = self.root / TAGS[0] / "install.sh"
        original = b"#!/bin/sh\nexit 0\n"
        for index, (cwd_suffix, script_name, absolute, fallback) in enumerate(
            (
                (r" ' review\\directory", "install.sh", False, False),
                ("\n", "install.sh", False, True),
                ("", "install\r.sh", False, True),
                ("\n", "install.sh", True, True),
                ("", "install\n.sh", True, True),
            )
        ):
            with self.subTest(cwd_suffix=cwd_suffix, script_name=script_name, absolute=absolute):
                cwd = self.root / f"review-{index}{cwd_suffix}"
                cwd.mkdir()
                saved = cwd / script_name
                shutil.copyfile(reviewed, saved)
                target = self.root / rf"target-{index}\\bin"
                target.mkdir()
                program = target / "sample"
                program.write_bytes(original)
                program.chmod(0o755)
                invoked = str(saved) if absolute else f"./{script_name}"
                intent = ["--install-dir", str(target), "--version", TAGS[0], "--no-modify-path", "--public"]
                result = subprocess.run(
                    [SHELL, invoked, *intent],
                    cwd=cwd,
                    env=self.env,
                    encoding="utf-8",
                    capture_output=True,
                    timeout=30,
                    check=False,
                )
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertEqual(program.read_bytes(), original)
                self.assertEqual("Save the installer as" in result.stderr, fallback)
                [command] = [line for line in result.stderr.splitlines() if line.startswith("sh ")]
                args = shlex.split(command)
                self.assertEqual(args[2:], [*intent, "--replace-unmanaged"])
                if fallback:
                    self.assertEqual(args[1], "./install-sample.sh")
                    shutil.copyfile(reviewed, cwd / args[1])
                else:
                    self.assertEqual(Path(args[1]), saved)
                subprocess.run(
                    [SHELL, "-c", command],
                    cwd=cwd,
                    env=self.env,
                    capture_output=True,
                    timeout=30,
                    check=True,
                )
                self.assertEqual(
                    subprocess.check_output([program, "--version"], timeout=10), b"sample 1.2.3\n"
                )
                self.assertEqual(self.startup.read_bytes(), self.original)

    def test_quick_retry_preserves_verified_bytes_and_intent(self) -> None:
        self.fixture_public_transport()
        self.bin = self.root / r"dir ' 日本語\\bin"
        self.program = self.bin / "sample"
        self.bin.mkdir()
        original = b"#!/bin/sh\nexit 0\n"
        self.program.write_bytes(original)
        self.program.chmod(0o755)
        quick = self.root / TAGS[0] / "quick-install.sh"
        temporary = self.root / r"tmp ' 暫存\\work"
        temporary.mkdir()
        env = self.env | {
            "TMPDIR": temporary.name,
            "SAMPLE_INSTALL_DIR": str(self.bin),
            "SAMPLE_NO_MODIFY_PATH": "1",
            "TECTRUN_LANG": "ar",
        }
        result = subprocess.run(
            [SHELL, "-s"],
            input=quick.read_text(encoding="utf-8"),
            cwd=self.root,
            env=env,
            encoding="utf-8",
            capture_output=True,
            timeout=30,
            check=False,
        )
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("لا يوجد سجل تثبيت", result.stderr)
        self.assertIn("حُفظ المثبّت", result.stderr)
        (work,) = temporary.glob("tectrun-quick.*")
        self.assertEqual(
            (work / "install.sh").read_bytes(), (self.root / TAGS[0] / "install.sh").read_bytes()
        )
        commands = [line for line in result.stderr.splitlines() if line.startswith("sh ")]
        self.assertEqual(len(commands), 2, result.stderr)
        for command in commands:
            self.assertFalse(any(char in command for char in "\u200f\u2066\u2067\u2068\u2069"))
            args = shlex.split(command)
            self.assertEqual(Path(args[1]), work / "install.sh")
            self.assertIn("--public", args)
            self.assertIn("--no-modify-path", args)
            self.assertEqual(args[args.index("--install-dir") + 1], str(self.bin))
            self.assertEqual(args[args.index("--version") + 1].removeprefix("v"), TAGS[0])
        replace, retry = commands
        self.assertNotIn("--replace-unmanaged", shlex.split(retry))
        self.assertIn("--replace-unmanaged", shlex.split(replace))
        retry_env = env | {
            "TMPDIR": str(temporary),
            "SAMPLE_INSTALL_DIR": str(self.root / "wrong"),
            "SAMPLE_NO_MODIFY_PATH": "0",
        }
        for command, expected in ((retry, 1), (replace, 0)):
            replay = subprocess.run(
                [SHELL, "-c", command],
                env=retry_env,
                encoding="utf-8",
                capture_output=True,
                timeout=30,
                check=False,
            )
            self.assertEqual(replay.returncode, expected, replay.stdout + replay.stderr)
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.3\n")
        (backup,) = self.root.glob(".sample-recovery.*/sample")
        self.assertEqual(backup.read_bytes(), original)
        self.assertEqual(self.startup.read_bytes(), self.original)
        result = self.invoke(
            TAGS[0],
            "--uninstall",
            "--install-dir",
            str(self.bin),
            SAMPLE_DOWNLOAD_BASE="/offline",
            TECTRUN_LANG="zh-Hant",
        )
        self.assertIn("已解除安裝", result.stdout)
        self.assertFalse(self.program.exists())
        self.assertEqual(backup.read_bytes(), original)

    def test_saved_quick_install_cancels_child_on_direct_term(self) -> None:
        self.fixture_public_transport()
        quick = self.root / TAGS[0] / "quick-install.sh"
        self.archive(
            TAGS[0],
            program=b"""#!/bin/sh
printf '%s\n' "$$" > "$HOME/version-probe-pid"
while [ ! -f "$HOME/release-version-probe" ]; do /bin/sleep 0.02; done
printf 'sample 1.2.3\n'
""",
        )
        with subprocess.Popen(
            [SHELL, quick],
            env=self.env,
            start_new_session=True,
            encoding="utf-8",
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as child:
            try:
                self._wait_for_probe_markers(child, "version-probe-pid")
                probe = int((self.home / "version-probe-pid").read_text())
                child.send_signal(signal.SIGTERM)
                child.wait(timeout=10)
                (self.home / "release-version-probe").touch()
                stdout, stderr = child.communicate(timeout=10)
                self.assertEqual(child.returncode, 143, stdout + stderr)
                self.assertIn("Verified installer retained", stderr)
                with self.assertRaises(ProcessLookupError):
                    os.kill(probe, 0)
                self.assertFalse(self.program.exists())
                (saved,) = self.root.glob("tectrun-quick.*/install.sh")
                self.assertEqual(saved.read_bytes(), (quick.parent / "install.sh").read_bytes())
            finally:
                (self.home / "release-version-probe").touch()
                if child.poll() is None:
                    os.killpg(child.pid, signal.SIGKILL)

    def test_quick_retains_verified_child_on_interrupt_and_reports_cleanup_failure(self) -> None:
        self.fixture_public_transport()
        quick = self.root / TAGS[0] / "quick-install.sh"
        self.archive(TAGS[0], program=HANGING_VERSION_PROBE)
        for sig, pasted in ((signal.SIGINT, False), (signal.SIGTERM, False), (signal.SIGINT, True)):
            (self.home / "resolved").unlink(missing_ok=True)
            (self.home / "version-probe-pid").unlink(missing_ok=True)
            with (
                self.subTest(signal=sig, pasted=pasted),
                quick.open("rb") as block,
                subprocess.Popen(
                    [SHELL, "-s"] if pasted else [SHELL, quick],
                    stdin=block if pasted else None,
                    env=self.env,
                    start_new_session=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                ) as child,
            ):
                try:
                    self._wait_for_probe_markers(child, "version-probe-pid")
                    os.killpg(child.pid, sig)
                    stdout, stderr = child.communicate(timeout=10)
                finally:
                    if child.poll() is None:
                        os.killpg(child.pid, signal.SIGTERM)
                        child.kill()
                self.assertIn(child.returncode, {-sig, 128 + sig}, stdout + stderr)
                self.assertIn("Verified installer retained", stderr)
                (work,) = self.root.glob("tectrun-quick.*")
                self.assertEqual(
                    (work / "install.sh").read_bytes(), (self.root / TAGS[0] / "install.sh").read_bytes()
                )
                shutil.rmtree(work)
                self.assertFalse(self.program.exists())

        self.archive(TAGS[0])
        (self.home / "resolved").unlink()
        self.fixture_tool(
            "rm",
            'case "$*" in *tectrun-quick.*) exit 1 ;; esac\nexec /bin/rm "$@"\n',
        )
        result = subprocess.run(
            [SHELL, quick],
            env=self.env,
            encoding="utf-8",
            capture_output=True,
            timeout=30,
            check=False,
        )
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("Could not clean Quick Install files", result.stderr)
        self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.3\n")
        self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/offline")

    def test_closed_output_after_activation_does_not_restore_the_previous_version(self) -> None:
        self.invoke()
        self.fixture_tool(
            "mv",
            r"""
            /bin/mv "$@" || exit
            case "$1" in
                */new-state)
                    printf moved > "$HOME/activation-moved"
                    while [ ! -f "$HOME/close-output" ]; do /bin/sleep 0.02; done ;;
            esac
            """,
        )
        command = [SHELL, self.root / TAGS[1] / "install.sh"]
        env = self.env | {"SAMPLE_DOWNLOAD_BASE": str(self.root / TAGS[1]), "TECTRUN_LANG": "ar"}
        with subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            try:
                self._wait_for_probe_markers(child, "activation-moved")
                child.stdout.close()
                (self.home / "close-output").touch()
                child.wait(timeout=10)
                diagnostic = child.stderr.read().decode(errors="replace")
                self.assertNotEqual(child.returncode, 0, diagnostic)
                self.assertEqual(subprocess.check_output([self.program, "--version"]), b"sample 1.2.4\n")
                self.assertEqual((self.receipt / "version").read_bytes(), b"1.2.4\n")
                self.assertFalse((self.bin / ".sample-install.lock").exists(), diagnostic)
                self.assertFalse((self.home / ".cli-installer-path.lock").exists(), diagnostic)
                self.assertFalse(list(self.bin.glob(".sample-stage.*")), diagnostic)
                self.assertFalse(list(self.root.glob("sample-install.*")), diagnostic)
            finally:
                if child.poll() is None:
                    (self.home / "close-output").touch()
                    child.kill()
        self.invoke(TAGS[1], "--uninstall", SAMPLE_DOWNLOAD_BASE="/offline")

    def _second_product(self, program: bytes = b"#!/bin/sh\nprintf 'other 1.2.3\\n'\n") -> Path:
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
        other = release / "other.sh"
        other.write_bytes(bundle(profile, "v" + version, "a" * 40, "b" * 40)["install.sh"])
        asset = release / "other.tar.gz"
        with tarfile.open(asset, "w:gz") as archive:
            member = tarfile.TarInfo("packaged-sample")
            member.size = len(program)
            archive.addfile(member, io.BytesIO(program))
        with (release / "sha256sums").open("a", encoding="ascii") as manifest:
            manifest.write(checksum(asset))
        return other

    def test_flat_second_product_in_shared_directory(self) -> None:
        self.invoke()
        original = self.program.read_bytes()
        version = TAGS[0]
        release = self.root / version
        other = self._second_product()
        env = self.env | {"SAMPLE_DOWNLOAD_BASE": str(release)}
        subprocess.run([SHELL, other, "--no-modify-path"], env=env, check=True, capture_output=True)
        self.assertEqual(self.program.read_bytes(), original)
        self.invoke(version, "--uninstall")
        self.assertEqual(subprocess.check_output([self.bin / "other", "--version"]), b"other 1.2.3\n")
        self.assertIn(b"# Tectrun: test-sample", self.startup.read_bytes())
        subprocess.run([SHELL, other, "--uninstall"], env=env, check=True, capture_output=True)

    def test_shared_path_lock_serializes_different_products(self) -> None:
        self.archive(
            TAGS[0],
            program=(
                "#!/bin/sh\n" + WAIT_MARKER + "wait_marker ready-other\nprintf 'sample 1.2.3\\n'\n"
            ).encode(),
        )
        other = self._second_product(
            (
                "#!/bin/sh\n"
                + WAIT_MARKER
                + 'if [ "${RACER:-}" = other ]; then : > "$HOME/ready-other"; wait_marker path-held; fi\n'
                + "printf 'other 1.2.3\\n'\n"
            ).encode()
        )
        self.fixture_tool(
            "mkdir",
            WAIT_MARKER
            + """
            case "${RACER:-}:$*" in
                "sample:$HOME/.cli-installer-path.lock")
                    "$FIXTURE_MKDIR" "$@" || exit
                    : > "$HOME/path-held"
                    wait_marker path-refused
                    ;;
                "other:$HOME/.cli-installer-path.lock")
                    [ -d "$SAMPLE_INSTALL_DIR/.other-install.lock" ] || exit 99
                    "$FIXTURE_MKDIR" "$@" && exit 97
                    : > "$HOME/path-refused"
                    exit 1
                    ;;
                *) exec "$FIXTURE_MKDIR" "$@" ;;
            esac
            """,
        )
        release = self.root / TAGS[0]
        second_dir = self.root / "other bin"
        env = self.env | {"SAMPLE_DOWNLOAD_BASE": str(release)}
        other_env = env | {"SAMPLE_INSTALL_DIR": str(second_dir)}
        with subprocess.Popen(
            [SHELL, other], env=other_env | {"RACER": "other"}, stdout=subprocess.PIPE, stderr=subprocess.PIPE
        ) as contender:
            self.invoke(RACER="sample")
            output, error = contender.communicate(timeout=25)
        self.assertEqual(contender.returncode, 1, output + error)
        self.assertIn(b"Another installer is editing PATH", error)
        self.assertFalse(second_dir.exists())
        self.assertFalse((self.home / ".cli-installer-path.lock").exists())
        self.assertEqual(self.startup.read_bytes().count(b"# Tectrun:"), 1)
        subprocess.run([SHELL, other], env=other_env, timeout=30, check=True, capture_output=True)
        self.assertEqual(self.startup.read_bytes().count(b"# Tectrun:"), 2)
        subprocess.run(
            [SHELL, other, "--uninstall"], env=other_env, timeout=30, check=True, capture_output=True
        )
        self.invoke(TAGS[0], "--uninstall")
        self.assertEqual(self.startup.read_bytes(), self.original)

    def test_saved_installer_refuses_a_moved_alias(self) -> None:
        alias = self.root / "alias"
        self.bin = self.root / r"recorded ' directory\\bin"
        self.bin.mkdir()
        alias.symlink_to(self.bin)
        self.invoke(SAMPLE_INSTALL_DIR=str(alias))
        moved = self.root / "new location"
        self.bin.rename(moved)
        alias.unlink()
        alias.symlink_to(moved)
        watched = [self.startup, *(path for path in moved.rglob("*") if path.is_file())]
        before = {path: path.read_bytes() for path in watched}
        for locale, headline, remedy in (
            ("en", "physical directory", "Run the installer with the option below"),
            ("es", "registro de instalación difiere", "con la opción que se muestra abajo"),
            ("de", "Installationsnachweis vermerkte Verzeichnis", "unten angegebenen Option"),
            ("ja", "インストール記録のディレクトリ", "下のオプションでインストーラーを実行してください"),
        ):
            with self.subTest(locale=locale):
                result = self.invoke(
                    TAGS[0], "--uninstall", success=False, SAMPLE_INSTALL_DIR=str(alias), TECTRUN_LANG=locale
                )
                self.assertIn(headline, result.stderr)
                self.assertIn(remedy, result.stderr)
                option = next(line for line in result.stderr.splitlines() if line.startswith("--install-dir"))
                self.assertEqual(shlex.split(option), ["--install-dir", str(self.bin)])
                self.assertEqual({path: path.read_bytes() for path in watched}, before)

        location = moved / ".sample-install/location"
        seal = location.with_name("state.sha256")
        original_location = before[location]
        original_digest = sha256(original_location).hexdigest().encode("ascii")
        self.assertIn(original_digest + b"  location\n", before[seal])
        unrelated = self.root / "unrelated"
        unrelated.mkdir()
        marker = unrelated / "sample"
        marker.write_bytes(b"untouched")
        for label, recorded, reseal in (
            ("unverified location", os.fsencode(unrelated) + b"\n", False),
            ("extra line", original_location + b"\n", True),
            ("missing terminator", original_location.rstrip(b"\n"), True),
            ("carriage return", original_location[:-1] + b"\r\n", True),
            ("embedded NUL", b"/\0" + original_location[1:], True),
        ):
            with self.subTest(case=label):
                damaged_seal = before[seal]
                if reseal:
                    digest = sha256(recorded).hexdigest().encode("ascii")
                    damaged_seal = damaged_seal.replace(original_digest, digest)
                location.write_bytes(recorded)
                seal.write_bytes(damaged_seal)
                result = self.invoke(TAGS[0], "--uninstall", success=False, SAMPLE_INSTALL_DIR=str(alias))
                self.assertIn("Cannot verify installation record", result.stderr)
                self.assertNotIn("\n--install-dir", result.stderr)
                self.assertEqual(
                    {path: path.read_bytes() for path in watched},
                    before | {location: recorded, seal: damaged_seal},
                )
                self.assertEqual(marker.read_bytes(), b"untouched")

    def test_invalid_forwarded_message_keeps_rollback_and_failure_status(self) -> None:
        self.invoke()
        before = self.snapshot()
        installer = self.root / TAGS[1] / "install.sh"
        original = installer.read_bytes()
        call = b"activation_move binary could-not-activate-the-program "
        self.assertIn(call, original)
        installer.write_bytes(original.replace(call, b"activation_move binary missing-activation-message "))
        self.fixture_tool(
            "mv",
            'case "$*" in *new-binary*) exit 92 ;; esac\nexec /bin/mv "$@"\n',
        )
        result = self.invoke(TAGS[1], success=False)
        self.assertIn("invalid message call 'missing-activation-message'", result.stderr)
        self.assertEqual(self.snapshot(), before)
        self.assertFalse(list(self.bin.glob(".sample-stage.*")))
        self.assertFalse((self.bin / ".sample-install.lock").exists())

    def test_admission_matrix(self) -> None:
        self.fixture_public_transport()
        switches = {
            "public": ["--public"],
            "uninstall": ["--uninstall"],
            "replace": ["--replace-unmanaged"],
            "version": ["--version", TAGS[0]],
        }
        asset_root = self.root / TAGS[0]
        for label, flags, settings, accepted in ADMISSION_CASES:
            with self.subTest(case=label):
                (self.home / "requests").unlink(missing_ok=True)
                env = {"SAMPLE_DOWNLOAD_BASE": ""}
                env.update(
                    {
                        f"SAMPLE_{key}": str(asset_root) if value == "local" else value
                        for key, value in settings.items()
                    }
                )
                result = self.invoke(
                    TAGS[0], *(arg for flag in flags for arg in switches[flag]), success=accepted, **env
                )
                if "UNINSTALL" in settings:
                    self.assertIn("Remove SAMPLE_UNINSTALL=1", result.stderr)
                if accepted and "uninstall" not in flags:
                    self.assertTrue(self.program.exists())
                    self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/offline")
                else:
                    self.assertFalse(self.bin.exists())
                    self.assertFalse((self.home / "requests").exists())
                self.assertEqual(self.startup.read_bytes(), self.original)

    def test_missing_installer_operands_preserve_the_installed_fixture(self) -> None:
        self.invoke()
        before = self.snapshot()
        for args, diagnostic in (
            (("--version", "--no-modify-path"), "--version needs a nonempty value"),
            (("--version=", "--version", TAGS[0]), "--version needs a nonempty value"),
            (("--version", "--version", TAGS[0]), "--version needs a nonempty value"),
            (("--version", ""), "--version needs a nonempty value"),
            (
                ("--install-dir", "--install-dir", str(self.bin)),
                "--install-dir needs a nonempty directory",
            ),
            (
                ("--install-dir=", "--install-dir", str(self.bin)),
                "--install-dir needs a nonempty directory",
            ),
            (("--install-dir", ""), "--install-dir needs a nonempty directory"),
        ):
            with self.subTest(args=args):
                result = self.invoke(TAGS[0], "--uninstall", *args, success=False)
                self.assertIn(diagnostic, result.stderr)
                self.assertEqual(self.snapshot(), before)
        sibling = self.bin / "unowned"
        sibling.write_bytes(b"keep")
        self.invoke(TAGS[0], "--uninstall", "--no-modify-path")
        self.assertEqual(before[str(self.startup)], self.startup.read_bytes())
        self.assertEqual(set(self.bin.iterdir()), {sibling})
        self.assertEqual(sibling.read_bytes(), b"keep")

    def test_manifest_and_version_byte_contracts(self) -> None:
        release = self.root / TAGS[0]
        asset = release / "cli-1.2.3.tar.gz"
        manifest = release / "sha256sums"
        for label, data, accepted in manifest_cases(asset.name, sha256(asset.read_bytes()).hexdigest()):
            with self.subTest(manifest=label):
                manifest.write_bytes(data)
                self.invoke(success=accepted)
                if accepted:
                    self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/offline")
                self.assertFalse(self.bin.exists())
                self.assertEqual(self.startup.read_bytes(), self.original)
        for label, data, accepted, _ in version_cases(TAGS[0]):
            with self.subTest(version=label):
                escaped = "".join(f"\\{byte:03o}" for byte in data)
                self.archive(TAGS[0], program=b"#!/bin/sh\nprintf '" + escaped.encode("ascii") + b"'\n")
                result = subprocess.run(
                    [SHELL, release / "install.sh"],
                    env=self.env | {"SAMPLE_DOWNLOAD_BASE": str(release)},
                    capture_output=True,
                    timeout=30,
                    check=False,
                )
                self.assertEqual(result.returncode == 0, accepted, result.stdout + result.stderr)
                if not accepted:
                    self.assertIn(b"Expected the downloaded program to report", result.stderr)
                if accepted:
                    self.invoke(TAGS[0], "--uninstall", SAMPLE_DOWNLOAD_BASE="/offline")
                self.assertFalse(self.bin.exists())
                self.assertEqual(self.startup.read_bytes(), self.original)

        self.archive(
            TAGS[0],
            program=b"""#!/bin/sh
if IFS= read -r line; then exit 91; fi
dd if=/dev/zero bs=1024 count=512 >&2 2>/dev/null
printf 'sample 1.2.3\n'
""",
        )
        result = subprocess.run(
            [SHELL, release / "install.sh"],
            input=b"the probe must not read this\n",
            env=self.env | {"SAMPLE_DOWNLOAD_BASE": str(release)},
            capture_output=True,
            timeout=30,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(self.program.exists())

    def test_native_probe_diagnostics_remain_decodable_at_the_byte_limit(self) -> None:
        self.invoke()
        before = self.snapshot()
        release = self.root / TAGS[1]
        left, right = "\N{FULLWIDTH LEFT PARENTHESIS}", "\N{FULLWIDTH RIGHT PARENTHESIS}"
        for native, expected in (
            (("abc" + "猫" * 1500).encode("utf-8"), "abc" + "猫" * 1364),
            (b"caf\xe9\ninvalid \xed\xa0\x80 tail \xe7", "caf�\ninvalid ��� tail �"),
        ):
            with self.subTest(sample=expected[:12]):
                # The long sample puts the leading byte of a three-byte character at byte 4096.
                encoded = "".join(f"\\{byte:03o}" for byte in native).encode("ascii")
                self.archive(
                    TAGS[1],
                    program=b"#!/bin/sh\nprintf 'fixture banner'\nprintf '" + encoded + b"' >&2\nexit 7\n",
                )
                result = subprocess.run(
                    [SHELL, release / "install.sh"],
                    env=self.env | {"SAMPLE_DOWNLOAD_BASE": str(release), "TECTRUN_LANG": "ja"},
                    capture_output=True,
                    timeout=30,
                    check=False,
                )
                diagnostic = result.stderr.decode("utf-8")
                self.assertEqual(result.returncode, 1, diagnostic)
                self.assertIn(
                    f"候補プログラムの out{left}最初の 4096 バイト{right}:\nfixture banner\n", diagnostic
                )
                self.assertIn(
                    f"候補プログラムの err{left}最初の 4096 バイト{right}:\n" + expected + "\n",
                    diagnostic,
                )
                self.assertIn(
                    f"検証済みのプログラムを実行できませんでした{left}終了コード 7{right}。",
                    diagnostic,
                )
                self.assertEqual(self.snapshot(), before)
                self.assertFalse((self.bin / ".sample-install.lock").exists())
                self.assertFalse(list(self.bin.glob(".sample-stage.*")))
                self.assertFalse(list(self.root.glob("sample-install.*")))

    def test_help_prose_reordering_preserves_declared_argument_roles(self) -> None:
        installer = self.root / "reordered.sh"
        installer.write_bytes(reordered_help_bundle(self.profile)["install.sh"])
        for locale, environment in (("de", "Umgebungsvariablen"), ("ja", "環境変数")):
            with self.subTest(locale=locale):
                text = subprocess.check_output(
                    [SHELL, installer, "--help"],
                    env=self.env | {"TECTRUN_LANG": locale},
                    encoding="utf-8",
                    timeout=10,
                )
                product, variables = (
                    text.splitlines()[0],
                    next(line for line in text.splitlines() if environment in line),
                )
                self.assertIn("Grid’s fixture – ' $", product)
                self.assertNotIn("SAMPLE_VERSION", product)
                self.assertIn("SAMPLE_VERSION", variables)
                self.assertIn("SAMPLE_INSTALL_DIR", variables)
                self.assertNotIn("Grid’s fixture", variables)

    def test_startup_recheck_refusal_explains_the_cancelled_path_edit(self) -> None:
        self.fixture_tool(
            "grep",
            r"""
            for last do :; done
            if [ "$1" = -Fxq ] && [ "$last" = "$HOME/.profile" ]; then
                if [ -f "$HOME/recheck-planned" ]; then exit 2; fi
                : > "$HOME/recheck-planned"
            fi
            if [ -x /usr/bin/grep ]; then exec /usr/bin/grep "$@"; fi
            exec /bin/grep "$@"
            """,
        )
        for locale, recheck, cancelled, terminal_cue in (
            (
                "de",
                "nicht erneut geprüft werden",
                "Aktivierung der Installation wurde abgebrochen",
                "Öffnen Sie ein neues Terminal",
            ),
            (
                "es",
                "volver a comprobar el archivo de inicio",
                "Se canceló la activación de la instalación",
                "Abre una terminal nueva",
            ),
        ):
            with self.subTest(locale=locale):
                (self.home / "recheck-planned").unlink(missing_ok=True)
                result = self.invoke(success=False, TECTRUN_LANG=locale)
                self.assertIn(recheck, result.stderr)
                self.assertIn(cancelled, result.stderr)
                self.assertIn(str(self.startup), result.stderr)
                self.assertFalse(self.program.exists())
                self.assertFalse(self.receipt.exists())
                self.assertFalse(self.bin.exists())
                self.assertNotIn(terminal_cue, result.stdout)
                self.assertNotIn(" --help\n", result.stdout)
                self.assertEqual(self.startup.read_bytes(), self.original)

    def test_terminal_cue_and_printed_offline_uninstall(self) -> None:
        for path_state in ("opt-out", "existing-path", "append", "already-persisted"):
            with self.subTest(path_state=path_state):
                args = ["--no-modify-path"] if path_state == "opt-out" else []
                env = {"PATH": f"{self.bin}:{self.env['PATH']}"} if path_state == "existing-path" else {}
                result = self.invoke(TAGS[0], *args, **env)
                self.assertEqual("Open a new terminal" in result.stdout, path_state == "append")
                self.assertIn(str(self.program), result.stdout)
                self.assertIn("See product instructions in release v1.2.3", result.stdout)
                self.assertEqual(
                    result.stdout.count("https://github.com/example/sample/releases/tag/v1.2.3"), 1
                )
                self.assertNotIn(" --help", result.stdout)
                if path_state == "append":
                    continue
                uninstall = next(
                    line for line in result.stdout.splitlines() if line.startswith("sh install.sh")
                )
                subprocess.run(
                    [SHELL, "-c", uninstall],
                    cwd=self.root / TAGS[0],
                    env=self.env | {"SAMPLE_DOWNLOAD_BASE": "/offline"},
                    timeout=30,
                    check=True,
                    capture_output=True,
                )
                self.assertEqual(self.startup.read_bytes(), self.original)
                self.assertFalse(self.bin.exists())

    def test_architecture_and_version_rejected_before_mutation(self) -> None:
        self.fixture_tool("uname", 'case "$1" in -s) printf "Linux\\n" ;; *) printf "other\\n" ;; esac\n')
        self.invoke(success=False)
        self.invoke(TAGS[0], "--version", "1.2.3\njunk", success=False)
        self.invoke(TAGS[0], "--version", "1.2.4", success=False)
        self.assertFalse(self.bin.exists())
