# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Run the pinned lint, portable and explicitly selected native qualification lanes."""

import argparse
import re
import shutil
import subprocess
import sys
import tokenize
import tomllib
import unittest
from pathlib import Path

from tectrun.profile import revision
from tests import test_posix, test_windows

ROOT = Path(__file__).resolve().parents[1]
_PYTHON_SUFFIXES = frozenset({".py", ".pyi", ".pyw"})
_BYPASS = re.compile(r"(?:\bnoqa\b|(?:\bruff|\bfmt|\bisort)\s*:|\bnosec\b)", re.IGNORECASE)
_SHELLCHECK_BYPASS = re.compile(r"^\s*#\s*shellcheck\b.*\bdisable\s*=", re.IGNORECASE | re.MULTILINE)
_ANALYZER_BYPASS = re.compile(r"\[\s*(?:System\.)?Diagnostics\.CodeAnalysis\.SuppressMessage", re.IGNORECASE)


def is_python_source(path: Path) -> bool:
    """Apply the first-party Python file scope consistently to every lint check."""
    return path.suffix.casefold() in _PYTHON_SUFFIXES


def check_policy(paths: list[Path], root: Path) -> None:
    """Reject alternate Ruff settings and inline rules or formatter bypasses."""
    for path in paths:
        if path.name in {"ruff.toml", ".ruff.toml"} or (
            path.name == "pyproject.toml" and path.parent != root
        ):
            message = f"Ruff policy must stay in the root pyproject.toml: {path}"
            raise ValueError(message)
        directive = {".sh": _SHELLCHECK_BYPASS, ".ps1": _ANALYZER_BYPASS}.get(path.suffix)
        if directive and directive.search(path.read_text(encoding="utf-8-sig")):
            message = f"Configure lint exceptions in the central analyzer settings: {path}"
            raise ValueError(message)
        if not is_python_source(path):
            continue
        with path.open("rb") as stream:
            for token in tokenize.tokenize(stream.readline):
                if token.type == tokenize.COMMENT and _BYPASS.search(token.string):
                    message = f"{path}:{token.start[0]}: configure lint exceptions in the root pyproject.toml"
                    raise ValueError(message)


def verify_result(result: unittest.TestResult, expected: int) -> bool:
    """Require the planned tests to run and pass without skip or unexpected result."""
    return (
        expected > 0
        and result.wasSuccessful()
        and result.testsRun == expected
        and not result.skipped
        and not result.expectedFailures
    )


def run_suite(suite: unittest.TestSuite, label: str) -> int:
    """Run a suite with an independent nonempty completion check."""
    expected = suite.countTestCases()
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    if not verify_result(result, expected):
        return 1
    print(f"{label} qualification complete ({result.testsRun} cases)")
    return 0


def _lint() -> None:
    git = shutil.which("git")
    if git is None:
        message = "Qualification requires Git on PATH to identify first-party files."
        raise FileNotFoundError(message)
    ruff = shutil.which("ruff")
    if ruff is None:
        message = "Ruff is missing from PATH. Install it with python -m tests.qualify --install-ruff."
        raise FileNotFoundError(message)
    entries = (
        subprocess.check_output(
            [git, "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
            cwd=ROOT,
        )
        .decode("utf-8")
        .split("\0")
    )
    paths = [ROOT / name for name in sorted(set(entries) - {""}) if (ROOT / name).is_file()]
    # An ignored nested settings file cannot influence the explicit root config.
    check_policy(paths, ROOT)
    sources = [str(path) for path in paths if is_python_source(path)]
    if not sources:
        message = "No first-party Python files found for lint."
        raise ValueError(message)
    config = ["--no-cache", "--config", str(ROOT / "pyproject.toml")]
    _check_ruff_controls(ruff, config)
    subprocess.run([ruff, "check", "--ignore-noqa", *config, *sources], cwd=ROOT, check=True)
    subprocess.run([ruff, "format", "--check", *config, *sources], cwd=ROOT, check=True)


def _check_ruff_controls(ruff: str, config: list[str]) -> None:
    check = subprocess.run(
        [
            ruff,
            "check",
            "--ignore-noqa",
            "--output-format",
            "concise",
            *config,
            "--stdin-filename",
            "control.pyw",
            "-",
        ],
        input="print(undefined_control)  # noqa: F821\n",
        capture_output=True,
        text=True,
        check=False,
    )
    if check.returncode != 1 or "F821" not in check.stdout:
        message = "Ruff must reject an undefined name, even with an inline suppression."
        raise ValueError(message)
    formatting = subprocess.run(
        [ruff, "format", "--check", *config, "--stdin-filename", "control.pyw", "-"],
        input="values=[ 1,2]\n",
        capture_output=True,
        text=True,
        check=False,
    )
    if formatting.returncode != 1:
        message = "Ruff must reject the unformatted control."
        raise ValueError(message)


def _install_ruff() -> None:
    config = tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))
    requirement = "ruff" + config["tool"]["ruff"]["required-version"]
    subprocess.run(
        [sys.executable, "-m", "pip", "install", "--only-binary=:all:", requirement],
        check=True,
    )


def parse_options(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse and reject incompatible options before any lane can run."""
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--install-ruff", action="store_true")
    modes.add_argument("--posix", type=Path, metavar="SHELL")
    modes.add_argument("--windows", type=Path, metavar="POWERSHELL")
    parser.add_argument("--temp", type=Path)
    parser.add_argument("--source", type=revision)
    parser.add_argument("--disposable-registry", action="store_true")
    parser.add_argument("--standard-user", action="store_true", help="run Windows ACL and long-path cases")
    args = parser.parse_args(argv)
    if not args.windows:
        for flag, value in (
            ("--standard-user", args.standard_user),
            ("--disposable-registry", args.disposable_registry),
            ("--temp", args.temp),
            ("--source", args.source),
        ):
            if value:
                parser.error(f"{flag} requires --windows")
    elif not args.disposable_registry:
        parser.error("--windows requires --disposable-registry and a disposable Windows account or VM")
    if args.posix and sys.platform not in {"darwin", "linux"}:
        parser.error("the POSIX lane requires macOS or Linux")
    if args.windows and sys.platform != "win32":
        parser.error("the Windows lane requires Windows")
    return args


def main() -> int:
    """Dispatch the portable lane, an explicitly isolated native suite, or setup."""
    args = parse_options()
    if args.install_ruff:
        _install_ruff()
        return 0
    if args.posix:
        test_posix.SHELL = args.posix
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(test_posix.PosixTests)
        return run_suite(suite, "POSIX")
    if args.windows:
        test_windows.SHELL = args.windows
        test_windows.TEMP = args.temp
        test_windows.SOURCE = args.source or "b" * 40
        if args.standard_user:
            test_windows.require_standard_user(args.windows)
            suite = unittest.TestSuite(
                test_windows.WindowsTests(name) for name in test_windows.STANDARD_USER_CASES
            )
        else:
            suite = unittest.defaultTestLoader.loadTestsFromTestCase(test_windows.WindowsTests)
        return run_suite(suite, "Windows")

    _lint()
    suite = unittest.defaultTestLoader.discover(str(ROOT / "tests"), top_level_dir=str(ROOT))
    return run_suite(suite, "Portable")


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"qualification: {error}", file=sys.stderr)
        sys.exit(1)
