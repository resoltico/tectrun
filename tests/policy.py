# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Check centralized lint policy for first-party source."""

import re
import tokenize
from pathlib import Path

_PYTHON_SUFFIXES = frozenset({".py", ".pyi", ".pyw"})
_BYPASS = re.compile(r"(?:\bnoqa\b|(?:\bruff|\bfmt|\bisort)\s*:|\bnosec\b)", re.IGNORECASE)
_SHELLCHECK = re.compile(r"^\s*#\s*shellcheck\b.*\bdisable\s*=", re.IGNORECASE | re.MULTILINE)
_PSSCRIPTANALYZER = re.compile(r"\[\s*(?:System\.)?Diagnostics\.CodeAnalysis\.SuppressMessage", re.IGNORECASE)
_RUST = re.compile(r"#\s*!?\s*\[\s*(?:allow|expect|cfg_attr\s*\([^\]]*,\s*(?:allow|expect))\s*\(")


def is_python_source(path: Path) -> bool:
    """Apply the same Python source scope to every check."""
    return path.suffix.casefold() in _PYTHON_SUFFIXES


def check_policy(paths: list[Path], root: Path) -> None:
    """Reject alternate Ruff settings and inline analyzer or formatter bypasses."""
    for path in paths:
        if path.name in {"ruff.toml", ".ruff.toml"} or (
            path.name == "pyproject.toml" and path.parent != root
        ):
            message = f"Ruff policy must stay in the root pyproject.toml: {path}"
            raise ValueError(message)
        name = path.name.removesuffix(".in")
        directive = {".sh": _SHELLCHECK, ".ps1": _PSSCRIPTANALYZER, ".rs": _RUST}.get(Path(name).suffix)
        if directive and directive.search(path.read_text(encoding="utf-8-sig")):
            message = f"Configure lint exceptions in the central analyzer settings: {path}"
            raise ValueError(message)
        if is_python_source(path):
            _python_policy(path)


def _python_policy(path: Path) -> None:
    with path.open("rb") as stream:
        for token in tokenize.tokenize(stream.readline):
            if token.type == tokenize.COMMENT and _BYPASS.search(token.string):
                message = f"{path}:{token.start[0]}: configure lint exceptions in the root pyproject.toml"
                raise ValueError(message)
