# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Run each shared launcher case against an actual publisher bundle."""

from __future__ import annotations

import base64
import hashlib
import os
import shutil
import tempfile
import tomllib
import unittest
from pathlib import Path
from typing import Literal, NotRequired, TypedDict, cast, override
lazy from collections.abc import Callable, Sequence
lazy from subprocess import CompletedProcess

from tests import tectrun_fixture as fixture

Lane = Literal["sh", "powershell", "sh-noexec"]
Scenario = Literal[
    "exact",
    "root-mirror",
    "corrupt",
    "truncated",
    "oversized",
    "html",
    "missing",
    "http",
    "unsupported",
    "retain",
    "broken",
    "rosetta",
    "rosetta-missing-utility",
    "intel",
    "missing-utility",
    "constrained",
    "cold-constrained-saved",
    "cold-constrained-evaluated",
    "hash-unavailable",
    "allsigned",
    "fallback",
    "fallback-existing",
    "fallback-refused",
    "relative-temp",
    "newline-temp",
    "native-bytes",
    "transfer-cancelled",
    "transfer-foreign-entry",
]
ROOT = Path(__file__).resolve().parents[2]
CASE_TABLE = ROOT / "tests/cases/bootstrap.toml"
ARGUMENT_WIDTH_BYTES = 4
SCRATCH_NAME = "temp with spaces"
LATIN1_SCRATCH = b"latin1-\xff"
COLD_POWER_SHELL = {"cold-constrained-saved", "cold-constrained-evaluated"}
POWERSHELL_UTILITY_IMPORT = (
    "Import-Module (Join-Path $PSHOME "
    "'Modules/Microsoft.PowerShell.Utility/Microsoft.PowerShell.Utility.psd1')"
)
HASH_UNAVAILABLE = "Could not compute the Tectrun engine SHA-256 digest."
PLATFORMS = (
    ("macos", "x86_64"),
    ("macos", "aarch64"),
    ("linux", "x86_64"),
    ("linux", "aarch64"),
    ("windows", "x86_64"),
    ("windows", "aarch64"),
)


class Case(TypedDict, closed=True):
    """One independent bootstrap expectation shared by the applicable lanes."""

    id: str
    lanes: list[Lane]
    scenario: Scenario
    exit: int
    quick: NotRequired[bool]
    diagnostic: NotRequired[str]
    arguments: NotRequired[list[str]]
    utilities: NotRequired[list[str]]
    expect_engine: NotRequired[bool]


class Table(TypedDict, closed=True):
    """The version-controlled argv vector and BOOT cases."""

    arguments: list[str]
    cases: list[Case]


def _restrict_utilities(
    work: Path, environment: dict[str, str], utilities: Sequence[str], shell: Sequence[str]
) -> None:
    path = work / "restricted tools"
    path.mkdir()
    needs_sysctl = False
    if "sysctl-if-needed" in utilities:
        probe = fixture.run_argv([*shell, "-c", "uname -s && uname -m"], env=environment)
        fixture.require(probe)
        needs_sysctl = probe.stdout.splitlines() == [b"Darwin", b"x86_64"]
    for utility in utilities:
        if utility == "sysctl-if-needed" and not needs_sysctl:
            continue
        name = "sysctl" if utility == "sysctl-if-needed" else utility
        candidates = ("sha256sum", "shasum", "openssl") if name == "sha256" else (name,)
        for candidate in candidates:
            if (tool := shutil.which(candidate, path=environment.get("PATH"))) is not None:
                (path / candidate).symlink_to(Path(tool).resolve())
                break
        else:
            message = f"No available fixture utility for {utility}."
            raise AssertionError(message)
    environment["PATH"] = str(path)


def load_table() -> Table:
    """Load the checked-in table used by all launcher tests."""
    with CASE_TABLE.open("rb") as source:
        return cast("Table", tomllib.load(source))


def _executable(command: str) -> str:
    located = shutil.which(command)
    if located is None:
        message = f"Bootstrap lane needs {command!r}."
        raise FileNotFoundError(message)
    return located


def _shell_command() -> tuple[str, ...]:
    selected = os.environ.get("TECTRUN_TEST_BOOT_SH", "sh")
    match selected:
        case "sh" | "dash" | "mksh":
            flags: tuple[str, ...] = ()
        case "busybox":
            flags = ("ash",)
        case "bash":
            flags = ("--posix",)
        case _:
            message = f"Unknown POSIX shell lane {selected!r}."
            raise ValueError(message)
    path = os.environ.get("TECTRUN_TEST_BOOT_SHELL", selected if selected != "sh" else "/bin/sh")
    return (_executable(path), *flags)


def _powershell_command() -> tuple[str, ...]:
    path = os.environ.get("TECTRUN_TEST_BOOT_PS", "pwsh")
    return (_executable(path), "-NoProfile", "-NonInteractive", "-NoLogo")


def _decode_arguments(path: Path) -> list[str]:
    arguments = []
    with path.open("rb") as stream:
        while width := stream.read(ARGUMENT_WIDTH_BYTES):
            if len(width) != ARGUMENT_WIDTH_BYTES:
                message = "The argv fixture wrote an incomplete length."
                raise ValueError(message)
            length = int.from_bytes(width, byteorder="little")
            data = stream.read(length)
            if len(data) != length:
                message = "The argv fixture wrote an incomplete argument."
                raise ValueError(message)
            decoded = (
                data.decode("utf-16-le", errors="surrogatepass") if os.name == "nt" else os.fsdecode(data)
            )
            arguments.append(decoded)
    return arguments


def _literal_arguments(arguments: Sequence[str]) -> str:
    """Encode fixture arguments without applying PowerShell native splatting in the harness."""
    return ", ".join(
        f"[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{base64.b64encode(value.encode()).decode()}'))"
        for value in arguments
    )


def _invoke_powershell(
    command: Sequence[str],
    script: Path,
    arguments: Sequence[str],
    environment: dict[str, str],
    scenario: Scenario,
) -> CompletedProcess[bytes]:
    if scenario == "allsigned":
        return fixture.run_argv([*command, "-ExecutionPolicy", "AllSigned", "-File", script], env=environment)
    wrapper = script.with_name("run-fixture.ps1")
    invoke = "& $env:TECTRUN_BOOT_SCRIPT @values"
    cold = scenario in COLD_POWER_SHELL
    evaluated = scenario in {"constrained", "cold-constrained-evaluated"}
    constrained = cold or evaluated or os.environ.get("TECTRUN_TEST_BOOT_PS_MODE") == "constrained"
    if evaluated:
        invoke = """
& {
    $text = Get-Content -LiteralPath $env:TECTRUN_BOOT_SCRIPT -Raw
    $callerEncoding = [Console]::OutputEncoding
    Invoke-Expression $text
    $savedStatus = $LASTEXITCODE
    if ([Console]::OutputEncoding -cne $callerEncoding) {
        throw 'The evaluated launcher changed the caller console encoding.'
    }
    Set-Content -LiteralPath $env:TECTRUN_BOOT_HOST_MARKER -Value host-survived -Encoding Ascii
    $global:LASTEXITCODE = $savedStatus
}
"""
    if constrained:
        # A non-UTF-8 caller makes an unintended switch to UTF-8 observable.
        caller_encoding = "[Console]::OutputEncoding = [Text.Encoding]::ASCII\n" if evaluated else ""
        # Model a policy that trusts the inbox module, independently of whether
        # a manually constrained runspace can cold-load its script commands.
        prepare_host = ""
        if not cold:
            prepare_host = (
                f"if ($PSVersionTable.PSEdition -eq 'Desktop') {{\n    {POWERSHELL_UTILITY_IMPORT}\n}}\n"
            )
        invoke = (
            caller_encoding
            + prepare_host
            + "$ExecutionContext.SessionState.LanguageMode = 'ConstrainedLanguage'\n"
            + "if ($ExecutionContext.SessionState.LanguageMode -ne 'ConstrainedLanguage') { exit 91 }\n"
            + invoke
        )
    wrapper.write_text(
        f"$values = @({_literal_arguments(arguments)})\n{invoke}\nexit $LASTEXITCODE\n", encoding="ascii"
    )
    environment["TECTRUN_BOOT_SCRIPT"] = str(script)
    environment["TECTRUN_BOOT_HOST_MARKER"] = str(script.with_name("host-survived"))
    return fixture.run_argv([*command, "-ExecutionPolicy", "Bypass", "-File", wrapper], env=environment)


def _cold_can_hash(command: Sequence[str], environment: dict[str, str], engine: Path) -> bool:
    """Probe the inbox command in a separate process, leaving the launcher cold."""
    script = (
        "$ErrorActionPreference = 'Stop'\n"
        "$ExecutionContext.SessionState.LanguageMode = 'ConstrainedLanguage'\n"
        "try {\n"
        f"    {POWERSHELL_UTILITY_IMPORT}\n"
        r"    (Microsoft.PowerShell.Utility\Get-FileHash "
        "-LiteralPath $env:TECTRUN_BOOT_HASH_PROBE -Algorithm SHA256).Hash"
        "\n} catch {\n"
        "    if ($_.FullyQualifiedErrorId -eq 'CannotCreateTypeConstrainedLanguage,Get-FileHash') {\n"
        "        Write-Output 'Cold inbox hash provider is constrained.'\n"
        "        exit 1\n"
        "    }\n"
        "    throw\n"
        "}"
    )
    result = fixture.run_argv(
        [*command, "-Command", script], env=environment | {"TECTRUN_BOOT_HASH_PROBE": str(engine)}
    )
    output = result.stdout.strip()
    if result.returncode == 1 and output == b"Cold inbox hash provider is constrained.":
        return False
    fixture.require(result)
    if output.lower() != hashlib.sha256(engine.read_bytes()).hexdigest().encode():
        message = f"Inbox SHA-256 control produced {output!r}."
        raise AssertionError(message)
    return True


def _sh_platform_fixture(work: Path, environment: dict[str, str], scenario: Scenario) -> None:
    if scenario not in {"unsupported", "rosetta", "rosetta-missing-utility", "intel"}:
        return
    tools = work / "platform tools"
    tools.mkdir()
    uname = tools / "uname"
    os_value = "TectrunUnknown" if scenario == "unsupported" else "Darwin"
    uname.write_text(
        f"#!/bin/sh\ncase $1 in -s) echo {os_value} ;; -m) echo x86_64 ;; esac\n", encoding="ascii"
    )
    uname.chmod(0o700)
    sysctl = tools / "sysctl"
    sysctl.write_text(
        "#!/bin/sh\nexit 1\n" if scenario == "intel" else "#!/bin/sh\nprintf '%s\\n' 1\n", encoding="ascii"
    )
    sysctl.chmod(0o700)
    environment["PATH"] = str(tools) + os.pathsep + environment.get("PATH", os.defpath)


class BootstrapTests(unittest.TestCase):
    """Base qualification shared by separately selected native lanes."""

    lane: Lane
    release: fixture.Release
    command: tuple[str, ...]

    @classmethod
    @override
    def setUpClass(cls) -> None:
        """Compile an observing engine stand-in and build all launchers once."""
        super().setUpClass()
        cls.command = _powershell_command() if cls.lane == "powershell" else _shell_command()
        root = cls.enterClassContext(fixture.workspace())
        prebuilt = os.environ.get("TECTRUN_TEST_BOOT_SPY")
        if prebuilt is not None:
            spy = Path(prebuilt).resolve(strict=True)
            if not spy.is_file():
                message = f"Bootstrap spy must be a regular executable file: {spy}"
                raise FileNotFoundError(message)
        else:
            compiler = _executable(os.environ.get("RUSTC", "rustc"))
            spy = root / ("argv-spy.exe" if os.name == "nt" else "argv-spy")
            target = ["--target", f"{fixture.host_platform()[1]}-pc-windows-msvc"] if os.name == "nt" else []
            result = fixture.run_argv(
                [compiler, "--edition=2024", *target, Path(__file__).with_name("argv_spy.rs"), "-o", spy]
            )
            fixture.require(result)
        cls.release = fixture.prepare(root, standins=dict.fromkeys(PLATFORMS, spy))

    def _engine(self, scenario: Scenario) -> Path:
        match scenario:
            case "rosetta":
                os_key, arch = "macos", "aarch64"
            case "intel":
                os_key, arch = "macos", "x86_64"
            case _:
                os_key, arch = fixture.host_platform()
        suffix = ".exe" if os_key == "windows" else ""
        candidates = sorted(self.release.bundle.glob(f"tectrun-engine-*-{os_key}-{arch}{suffix}"))
        self.assertEqual(len(candidates), 1, f"Expected one release engine for {os_key}/{arch}")
        return candidates[0]

    def _populate_mirror(self, mirror: Path, scenario: Scenario) -> None:
        candidate = self._engine(scenario)
        if scenario != "missing":
            target = mirror / candidate.name
            data = candidate.read_bytes()
            match scenario:
                case "corrupt":
                    data = bytes([data[0] ^ 1]) + data[1:]
                case "truncated":
                    data = data[: len(data) // 2]
                case "oversized":
                    data += b"!"
                case "html":
                    data = b"<html><title>Proxy placeholder</title></html>\n"
                case _:
                    pass
            target.write_bytes(data)

    def _script(self, case: Case, work: Path) -> Path:
        extension = "ps1" if self.lane == "powershell" else "sh"
        source = (
            self.release.bundle / f"{'quick-install' if case.get('quick', False) else 'install'}.{extension}"
        )
        script = work / source.name
        if case["scenario"] == "hash-unavailable":
            text = source.read_text(encoding="ascii")
            broken = text.replace(
                r"Microsoft.PowerShell.Utility\Get-FileHash", "Invoke-TectrunUnavailableHashFixture", 1
            )
            self.assertNotEqual(broken, text)
            script.write_text(broken, encoding="ascii")
        elif case["scenario"] != "broken":
            shutil.copyfile(source, script)
        elif self.lane == "powershell":
            text = source.read_text(encoding="ascii")
            broken = text.replace("$forward += $args", "$forward += ($args -join ' ')", 1)
            self.assertNotEqual(broken, text)
            script.write_text(broken, encoding="ascii")
        else:
            text = source.read_text(encoding="ascii")
            faulty = (ROOT / "tests/gates/bootstrap-broken.sh").read_text(encoding="ascii").splitlines()[-1]
            broken = text.replace('exec "$engine" --plan-file "$plan_file" "$@"', faulty, 1)
            self.assertNotEqual(broken, text)
            script.write_text(broken, encoding="ascii")
        return script

    def check_case(self, case: Case, arguments: Sequence[str]) -> None:
        """Run the selected case, then check observed native argv and retained files."""
        with fixture.workspace() as work:
            self._check(case, arguments, work)

    def _temporary_paths(self, work: Path, scenario: Scenario) -> tuple[Path, Path]:
        home = work / "home Ω"
        scratch = work / SCRATCH_NAME
        for path in (home, scratch, home / "Temp"):
            path.mkdir()
        if scenario == "native-bytes":
            scratch = work / os.fsdecode(LATIN1_SCRATCH)
            scratch.mkdir()
        elif self.lane == "sh-noexec":
            base = Path(os.environ["TECTRUN_TEST_BOOT_NOEXEC_DIR"])
            noexec = self.enterContext(tempfile.TemporaryDirectory(dir=base))
            scratch = Path(noexec)
            if scenario == "fallback-refused":
                home = scratch
            elif scenario == "fallback-existing":
                (home / ".cache/tectrun").mkdir(parents=True)
        elif scenario == "relative-temp":
            scratch = Path(SCRATCH_NAME)
        elif scenario == "newline-temp":
            scratch = work / "temp\nfilename"
        return home, scratch

    def _check(self, case: Case, arguments: Sequence[str], work: Path) -> None:
        scenario = case["scenario"]
        home, scratch = self._temporary_paths(work, scenario)
        mirror = work / "mirror with spaces"
        mirror.mkdir()
        observed = work / "observed-arguments"
        plan = work / "observed-plan"
        environment = self.release.environment(
            home,
            TMPDIR=str(scratch),
            LOCALAPPDATA=str(home),
            TECTRUN_BOOT_WITNESS=str(observed),
            TECTRUN_BOOT_WITNESS_PLAN=str(plan),
            TECTRUN_BOOT_WITNESS_EXIT="7" if scenario == "retain" else "0",
        )
        if scenario == "native-bytes":
            environment["LC_ALL"] = "C.UTF-8"
        mirror_env = f"{self.release.prefix}_DOWNLOAD_BASE"
        environment[mirror_env] = "http://127.0.0.1/" if scenario == "http" else str(mirror)
        self._populate_mirror(mirror, scenario)
        script = self._script(case, work)
        if self.lane == "powershell":
            result, case = self._check_powershell(case, script, arguments, environment, mirror)
        else:
            _sh_platform_fixture(work, environment, scenario)
            if (utilities := case.get("utilities")) is not None:
                _restrict_utilities(work, environment, utilities, self.command)
            result = self._invoke_sh(case, script, arguments, environment)
        self.assertEqual(result.returncode, case["exit"], (result.stdout, result.stderr))
        if (diagnostic := case.get("diagnostic")) is not None:
            self.assertIn(diagnostic.encode(), result.stderr)
        if scenario in {"missing-utility", "rosetta-missing-utility"}:
            self.assertEqual(list(scratch.iterdir()), [], result.stderr)
        invoked = scenario in {
            "exact",
            "root-mirror",
            "retain",
            "broken",
            "rosetta",
            "intel",
            "constrained",
            "fallback",
            "fallback-existing",
            "relative-temp",
            "newline-temp",
            "native-bytes",
        }
        self.assertEqual(
            observed.is_file(), case.get("expect_engine", invoked), (result.stdout, result.stderr)
        )
        if observed.is_file():
            self._check_spy(case, arguments, observed, plan, home)
        if scenario in {"constrained", "cold-constrained-evaluated"}:
            self.assertTrue(script.with_name("host-survived").is_file())

    def _check_powershell(
        self, case: Case, script: Path, arguments: Sequence[str], environment: dict[str, str], mirror: Path
    ) -> tuple[CompletedProcess[bytes], Case]:
        scenario = case["scenario"]
        if scenario == "unsupported":
            environment["OS"] = "TectrunUnknown"
        if scenario in COLD_POWER_SHELL:
            available = _cold_can_hash(self.command, environment, mirror / self._engine(scenario).name)
            case = case.copy()
            case["expect_engine"] = available
            if not available:
                case["exit"] = 1
                case["diagnostic"] = HASH_UNAVAILABLE
        result = _invoke_powershell(self.command, script, arguments, environment, scenario)
        if scenario in COLD_POWER_SHELL or scenario == "hash-unavailable":
            self.assertEqual(list((Path(environment["LOCALAPPDATA"]) / "Temp").iterdir()), [])
        return result, case

    def _invoke_sh(
        self,
        _case: Case,
        script: Path,
        arguments: Sequence[str],
        environment: dict[str, str],
    ) -> CompletedProcess[bytes]:
        return fixture.run_argv([*self.command, script, *arguments], env=environment, cwd=script.parent)

    def _check_spy(
        self, case: Case, arguments: Sequence[str], observed: Path, plan: Path, home: Path
    ) -> None:
        flag, location, *argv = _decode_arguments(observed)
        self.assertEqual(flag, "--plan-file")
        expected = ["--quick", *arguments] if case.get("quick", False) else list(arguments)
        if case["scenario"] == "broken":
            self.assertNotEqual(argv, expected)
        else:
            self.assertEqual(argv, expected)
        self.assertEqual(plan.read_bytes(), self.release.plan_file.read_bytes())
        location_path = Path(location)
        if case["scenario"] == "retain":
            self.assertTrue(location_path.is_file())
            self.assertTrue(
                location_path.with_name("engine.exe" if self.lane == "powershell" else "engine").is_file()
            )
        if case["scenario"] in {"fallback", "fallback-existing", "newline-temp"}:
            self.assertEqual(location_path.parent.parent, home / ".cache/tectrun")
        if case["scenario"] == "relative-temp":
            self.assertEqual(location_path.parent.parent, home.parent / SCRATCH_NAME)
        if case["scenario"] == "native-bytes":
            self.assertEqual(os.fsencode(location_path.parent.parent.name), LATIN1_SCRATCH)


def register_cases(tests: type[BootstrapTests]) -> None:
    """Expose one discoverable unittest ID per case applicable to this lane."""
    table = load_table()

    def bind(row: Case) -> Callable[[BootstrapTests], None]:
        def execute(test: BootstrapTests) -> None:
            test.check_case(row, row.get("arguments", table["arguments"]))

        return execute

    for case in table["cases"]:
        if tests.lane in case["lanes"]:
            setattr(tests, f"test_{case['id']}", bind(case))
