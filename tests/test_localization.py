# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Portable catalog validation and independent locale expectations."""

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tectrun import render
from tectrun.localization import (
    Catalogs,
    fingerprint,
    literal,
    parameter_names,
    powershell_literal,
    read_json,
    source_message,
    template,
)
from tectrun.render import ROOT

VECTORS = read_json(ROOT / "tests" / "language-vectors.json")


class CatalogTests(unittest.TestCase):
    def test_inventory_and_template_syntax(self) -> None:
        catalogs = Catalogs(ROOT / "tectrun" / "catalogs")
        self.assertEqual(set(catalogs.languages), set(VECTORS["anchors"]))
        self.assertEqual(set(catalogs.languages), set(VECTORS["overrides"].values()))
        prose = "{second} {{braces}} 100% ' ’ $ " + chr(96) + "\n{first} {second}"
        self.assertEqual(parameter_names(template(prose, "test/prose")), {"second", "first"})
        for invalid in ("{", "{one!r}", "{one:}", "{0}", "{one[0]}", "{one.word}", "{two-words}"):
            with self.subTest(template=invalid), self.assertRaisesRegex(ValueError, "test/prose.*malformed"):
                template(invalid, "test/prose")
        help_text = (ROOT / "README.md").read_text(encoding="utf-8")
        for tag, name in catalogs.languages.items():
            self.assertIn(f"{name} (`{tag}`)", help_text)

    def test_literal_rendering_in_the_generated_posix_slice(self) -> None:
        if os.name == "nt":
            return
        script, expected = format_fixture(windows=False)
        result = subprocess.run(
            ["/bin/sh", "-s"],
            input=script,
            env={"TECTRUN_LANG": "zh-Hant", "PATH": "/nonexistent"},
            encoding="utf-8",
            capture_output=True,
            check=True,
            timeout=10,
        )
        self.assertEqual(result.stdout, expected)
        self.assertEqual(result.stderr, "")

    def test_posix_rendering_diagnoses_absent_ids_and_argument_counts(self) -> None:
        if os.name == "nt":
            return
        script, _ = format_fixture(windows=False)
        adapter = script.rsplit("\n", 2)[0] + "\n"
        for call in (
            "forward 'unknown-message' one two",
            "forward 'quick-ready' tag",
            "forward literal-probe one",
            "forward literal-probe one two three",
        ):
            with self.subTest(call=call):
                result = subprocess.run(
                    ["/bin/sh", "-s"],
                    input=adapter + call + '\nexit "$installer_message_failed"\n',
                    env={"TECTRUN_LANG": "zh-Hant", "PATH": "/nonexistent"},
                    encoding="utf-8",
                    capture_output=True,
                    check=False,
                    timeout=10,
                )
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, "")
                self.assertIn("Tectrun: invalid message call", result.stderr)

    def test_source_signature_rejects_repeated_missing_and_unknown_names(self) -> None:
        for arguments in (["first", "first", "second"], ["first"], ["first", "third"]):
            with (
                self.subTest(arguments=arguments),
                self.assertRaisesRegex(ValueError, "declared argument signature"),
            ):
                source_message({"text": "{first} {second}", "arguments": arguments}, "en/message")

    def test_translated_switch_prefix_is_not_an_exact_token(self) -> None:
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work) / "catalogs"
            shutil.copytree(ROOT / "tectrun" / "catalogs", folder)
            translation = folder / "de.json"
            original = translation.read_text(encoding="utf-8")
            modified = json.loads(original)
            entry = modified["messages"]["run-with-help-for-options"]
            entry[1] = entry[1].replace("--help", "--help-now")
            translation.write_text(json.dumps(modified), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "de/run-with-help-for-options.*invariant literal --help"):
                Catalogs(folder)
            entry[1] = "Für Optionen [--help] ausführen."
            translation.write_text(json.dumps(modified), encoding="utf-8")
            Catalogs(folder)
            entry[1] = "Für Optionen „--help“ ausführen."
            translation.write_text(json.dumps(modified), encoding="utf-8")
            Catalogs(folder)

    def test_catalog_negative_controls(self) -> None:
        key = "unknown-option"
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work) / "catalogs"
            shutil.copytree(ROOT / "tectrun" / "catalogs", folder)
            translation = folder / "lv.json"
            original = translation.read_text(encoding="utf-8")
            for problem in ("missing", "unknown", "stale", "parameters", "malformed"):
                with self.subTest(problem=problem):
                    modified = json.loads(original)
                    entries = modified["messages"]
                    match problem:
                        case "missing":
                            del entries[key]
                        case "unknown":
                            entries["unknown-key"] = entries[key]
                        case "stale":
                            entries[key][0] = "0" * 64
                        case "parameters":
                            entries[key][1] = "Nezināma opcija: {other}."
                        case "malformed":
                            entries[key][1] = "Nezināma opcija: {item:}."
                    translation.write_text(json.dumps(modified), encoding="utf-8")
                    with self.assertRaisesRegex(ValueError, r"lv/unknown-(option|key).*" + problem):
                        Catalogs(folder)
            duplicate = original.replace('"messages": {', '"messages": { "unknown-option": null,')
            translation.write_text(duplicate, encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "lv/unknown-option.*duplicate"):
                Catalogs(folder)
            translation.write_text(original, encoding="utf-8")
            policy = folder / "languages.json"
            missing_switch = json.loads(original)
            saved_help = missing_switch["messages"]["installer-help-posix"]
            saved_help[1] = saved_help[1].replace("--replace-unmanaged", "")
            translation.write_text(json.dumps(missing_switch), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "lv/installer-help-posix.*invariant literal"):
                Catalogs(folder)
            translation.write_text(original, encoding="utf-8")
            modified = read_json(policy)
            modified["aliases"]["zz"] = "missing"
            policy.write_text(json.dumps(modified), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "languages.*invalid"):
                Catalogs(folder)


def format_fixture(*, windows: bool) -> tuple[str, str]:
    """Build a throwaway native slice with reordered and repeated parameters."""
    catalogs = Catalogs(ROOT / "tectrun" / "catalogs")
    declaration = source_message(
        {"arguments": ["first", "second"], "text": "{second} after {first}"}, "en/literal-probe"
    )
    catalogs.source["literal-probe"] = declaration
    catalogs.messages["en"]["literal-probe"] = declaration.parts
    tag = "zh-Hant"
    formatted = "{second} {{括號}} 100% ' ’ $ " + chr(96) + "\n{first} / {second}"
    catalogs.messages[tag]["literal-probe"] = template(formatted, f"{tag}/literal-probe")
    for language in catalogs.languages.keys() - {tag, "en"}:
        catalogs.messages[language]["literal-probe"] = catalogs.messages["en"]["literal-probe"]
    first = "e\N{COMBINING ACUTE ACCENT} '"
    second = "複合 $ " + chr(96)
    if windows:
        adapter = ROOT / "powershell" / "language.ps1"
        forward = "function Invoke-LiteralProbe([string]$Id) { Show-Message $Id @args }"
        call = (
            f"Invoke-LiteralProbe  'literal-probe' {powershell_literal(first)} {powershell_literal(second)}"
        )
    else:
        adapter = ROOT / "posix" / "language.sh"
        forward = 'forward() { say "$@"; }'
        call = f"forward  'literal-probe' {literal(first)} {literal(second)}"
    catalogs.groups["fixture"] = {"literal-probe": catalogs.source["literal-probe"]}
    output = ""
    if windows:
        output = (ROOT / "powershell/output.ps1").read_text(encoding="utf-8") + "\n$cliOutput = $true\n"
    script = (
        catalogs.render(("fixture",), windows=windows) + "\n" + output + adapter.read_text(encoding="utf-8")
    )
    script += "\n" + forward + "\n" + call
    expected = second + " {括號} 100% ' ’ $ " + chr(96) + "\n" + first + " / " + second + "\n"
    return script + "\n", expected


def reordered_help_bundle(profile: Path) -> dict[str, bytes]:
    """Compile both real help entrypoints after reordering their English prose."""
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work) / "catalogs"
        shutil.copytree(ROOT / "tectrun" / "catalogs", folder)
        source = read_json(folder / "en.json")
        fingerprints = {}
        for group, key in (
            ("posix-install", "installer-help-posix"),
            ("powershell-install", "installer-help-windows"),
        ):
            entry = source[group][key]
            before, after = entry["text"].split("\nEnvironment: ", 1)
            entry["text"] = "Environment: " + after + "\n" + before
            fingerprints[key] = fingerprint(entry["text"])
        (folder / "en.json").write_text(json.dumps(source), encoding="utf-8")
        for path in folder.glob("*.json"):
            if path.stem in {"en", "languages"}:
                continue
            translation = read_json(path)
            for key, matched in fingerprints.items():
                translation["messages"][key][0] = matched
            path.write_text(json.dumps(translation), encoding="utf-8")
        with patch.object(render, "Catalogs", return_value=Catalogs(folder)):
            return render.bundle(profile, "v1.2.3", "a" * 40, "b" * 40)
