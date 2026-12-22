# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Exercise the Windows qualification tool layout without network dependencies."""

import json
import tempfile
import unittest
from io import BytesIO
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

from tests import tools

_PINS = json.loads(Path(__file__).with_name("toolchains.json").read_text(encoding="utf-8"))


class ToolSetupTests(unittest.TestCase):
    def test_digest_refusal_preserves_the_previously_verified_tool(self) -> None:
        class Reply(BytesIO):
            url = "https://example.test/tool"

        with tempfile.TemporaryDirectory() as directory:
            tool = Path(directory) / "shfmt"
            tool.write_bytes(b"previous")
            with (
                patch.object(tools, "urlopen", return_value=Reply(b"changed")),
                self.assertRaisesRegex(ValueError, "tool checksum mismatch"),
            ):
                tools.fetch_verified_tool(Reply.url, "a" * 64, tool)
            self.assertEqual(tool.read_bytes(), b"previous")
            self.assertEqual(list(Path(directory).iterdir()), [tool])

    def test_refuses_unencrypted_initial_or_redirected_tool_urls(self) -> None:
        class Reply(BytesIO):
            url = "http://example.test/tool"

        with tempfile.TemporaryDirectory() as directory:
            tool = Path(directory) / "shfmt"
            with (
                patch.object(tools, "urlopen") as download,
                self.assertRaisesRegex(ValueError, "non-HTTPS"),
            ):
                tools.fetch_verified_tool(Reply.url, "a" * 64, tool)
            download.assert_not_called()
            with (
                patch.object(tools, "urlopen", return_value=Reply(b"untrusted")),
                self.assertRaisesRegex(ValueError, "non-HTTPS"),
            ):
                tools.fetch_verified_tool("https://example.test/tool", "a" * 64, tool)
            self.assertFalse(tool.exists())

    def test_both_windows_architectures_have_distinct_verified_engine_destinations(self) -> None:
        cases = (
            ("ARM64", "aarch64", "arm64", None),
            ("AMD64", "x86_64", "x64", None),
            ("ARM64", "x86_64", "x64", "x86_64"),
        )
        for machine, architecture, upstream, override in cases:
            with self.subTest(machine=machine, override=override), tempfile.TemporaryDirectory() as directory:
                self._verify_windows_setup(Path(directory), machine, architecture, upstream, override)

    def test_desktop_setup_installs_the_analyzer_without_a_core_engine(self) -> None:
        with (
            tempfile.TemporaryDirectory() as directory,
            patch.object(tools.platform, "system", return_value="Windows"),
            patch.object(tools.platform, "machine", return_value="AMD64"),
            patch.object(tools, "fetch_verified_tool", side_effect=self._fixture_zip) as download,
        ):
            output = Path(directory)
            tools.install(output, engine="desktop")
            pin = _PINS["PSScriptAnalyzer"]
            version = pin["version"]
            url = f"https://cdn.powershellgallery.com/packages/psscriptanalyzer.{version}.nupkg"
            download.assert_called_once()
            self.assertEqual(download.call_args.args[:2], (url, pin["sha256"]))
            installed = output / "modules" / "PSScriptAnalyzer" / version / "PSScriptAnalyzer.psd1"
            self.assertEqual(installed.read_text(encoding="utf-8"), url)
            self.assertFalse((output / "powershell").exists())

    def _verify_windows_setup(
        self, output: Path, machine: str, architecture: str, upstream: str, override: str | None
    ) -> None:
        with (
            patch.object(tools.platform, "system", return_value="Windows"),
            patch.object(tools.platform, "machine", return_value=machine),
            patch.object(tools, "fetch_verified_tool", side_effect=self._fixture_zip) as download,
        ):
            tools.install(output, windows_arch=override)
            fetched = {call.args[:2] for call in download.call_args_list}
        self.assertEqual(download.call_count, 3)
        for pin in _PINS["powershell"].values():
            version = pin["version"]
            file = f"PowerShell-{version}-win-{upstream}.zip"
            url = f"https://github.com/PowerShell/PowerShell/releases/download/v{version}/{file}"
            self.assertIn((url, pin["checksums"][architecture]), fetched)
            self.assertEqual((output / "powershell" / version / "pwsh.exe").read_text(encoding="utf-8"), url)

    @staticmethod
    def _fixture_zip(url: str, _digest: str, archive: Path) -> None:
        with ZipFile(archive, "w") as fixture:
            name = "PSScriptAnalyzer.psd1" if url.endswith(".nupkg") else "pwsh.exe"
            fixture.writestr(name, url)
