# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Portable renderer and exact-bundle checks."""

import errno
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from hashlib import sha256
from pathlib import Path
from unittest.mock import patch

from tectrun import publish as publishing
from tectrun import render
from tectrun.profile import load, release_version
from tectrun.protocol import is_windows_device
from tests.quick_body import extract_body


class BuildTests(unittest.TestCase):
    def setUp(self) -> None:
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.profile = self.root / "tectrun.toml"
        example = render.ROOT / "examples/minimal-unix.toml"
        self.original = example.read_text(encoding="utf-8")
        self.profile.write_text(self.original, encoding="utf-8")
        self.args = (self.profile, "v1.2.3", "a" * 40, "b" * 40)

    def test_examples_render_and_bytes_verify(self) -> None:
        for profile in (self.profile, render.ROOT / "examples/versioned-rooted.toml"):
            with self.subTest(profile=profile.name):
                files = render.bundle(profile, *self.args[1:])
                self.assertEqual(files, render.bundle(profile, *self.args[1:]))
                self.assertTrue(files["quick-install.sh"].isascii())
                meta = json.loads(files["bundle.json"])
                self.assertEqual(meta["tectrun_version"], render.tectrun_version())
                self.assertEqual(meta["product_tag"], "v1.2.3")
                self.assertEqual(meta["product_source_revision"], "a" * 40)
                self.assertEqual(meta["tectrun_source_revision"], "b" * 40)
                self.assertEqual(meta["profile_sha256"], sha256(profile.read_bytes()).hexdigest())
                self.assertEqual(set(meta["artifacts"]), set(files) - {"bundle.json"})
                for name, digest in meta["artifacts"].items():
                    self.assertEqual(digest, sha256(files[name]).hexdigest())
                    self.assertEqual(files[name].count(b"# BEGIN GENERATED SETTINGS\n"), 1)
                    self.assertEqual(files[name].count(b"# END GENERATED SETTINGS\n"), 1)
                    self.assertNotIn(b"\r", files[name])
                    self.assertTrue(
                        files[name].startswith(b"#!/bin/sh\n" if name.endswith(".sh") else b"\xef\xbb\xbf")
                    )
                out = self.root / profile.stem
                publishing.publish(out, files)
                render.verify(out, files)
                (out / "install.sh").write_bytes(files["install.sh"] + b"\n")
                with self.assertRaisesRegex(ValueError, "differs"):
                    render.verify(out, files)
                with self.assertRaisesRegex(FileExistsError, "already exists"):
                    publishing.publish(out, files)

    def test_quick_shellcheck_requires_a_complete_body(self) -> None:
        artifact = render.bundle(*self.args)["quick-install.sh"]
        opening = b"fi <<'TECTRUN_QUICK_INSTALL'\n"
        closing = b"TECTRUN_QUICK_INSTALL\n"
        self.assertIn(b"public_download --output", extract_body(artifact))
        for bad in (
            artifact.replace(opening, b"fi\n"),
            artifact.removesuffix(closing),
            artifact + b"echo outside\n",
            artifact + closing,
            b"#!/bin/sh\n" + opening + b"  \n" + closing,
        ):
            with (
                self.subTest(script=bad[:100]),
                self.assertRaisesRegex(ValueError, "POSIX Quick Install body"),
            ):
                extract_body(bad)

    def test_artifact_catalog_is_independent_of_literal_call_spelling(self) -> None:
        original = Path.read_bytes

        def reformatted(path: Path) -> bytes:
            raw = original(path)
            if path.name == "options.sh":
                return (
                    raw.replace(b"say installer-help-posix", b"say  'installer-help-posix'")
                    + b"\n# say quick-ready\n"
                )
            if path.name == "entry.ps1":
                return (
                    raw.replace(
                        b"Show-Message installer-help-windows", b"Show-Message  'installer-help-windows'"
                    )
                    + b"\n# Show-Message quick-ready\n"
                )
            return raw

        with patch.object(Path, "read_bytes", reformatted):
            files = render.bundle(*self.args)
        self.assertIn(b"en/installer-help-posix)", files["install.sh"])
        self.assertIn(b"'en/installer-help-windows'", files["install.ps1"])
        self.assertNotIn(b"en/quick-ready", files["install.sh"])
        self.assertNotIn(b"en/quick-ready", files["install.ps1"])
        if os.name != "nt":
            installer = self.root / "install.sh"
            installer.write_bytes(files["install.sh"])
            result = subprocess.check_output(
                ["/bin/sh", installer, "--help"], env=os.environ | {"TECTRUN_LANG": "en"}, timeout=10
            )
            self.assertIn(b"Install, update or uninstall Test Tile", result)

    def test_invalid_profiles(self) -> None:
        replacements = (
            ("schema_version = 1", "schema_version = true"),
            ("schema_version = 1", "schema_version = 1\nschema_version = 1"),
            ("schema_version = 1", "schema_version = 1\ninclude = 'other.toml'"),
            ('name = "Test Tile"', "name = 2026-01-01"),
            ('name = "Test Tile"', 'name = "unsafe\\u000a#requires"'),
            ('name = "Test Tile"', ""),
            ('id = "test-tile"', 'id = "Test-Tile"'),
            ('command = "test-tile"', 'command = "-test"'),
            ('command = "test-tile"', 'command = "AUX"'),
            ('os = "linux"', 'os = "freebsd"'),
            ('arch = "aarch64"', 'arch = "amd64"'),
            ('asset = "test-tile-linux-aarch64.tar.gz"', 'asset = "{root}.tar.gz"'),
            ('executable = "test-tile"', 'executable = "../test-tile"'),
            ('executable = "test-tile"', 'executable = "test-tile"\nlegal_files = ["Test-Tile"]'),
            ('executable = "test-tile"', 'executable = "test-tile"\nlegal_files = [false]'),
            ('environment_prefix = "TEST_TILE"', 'environment_prefix = "bad-prefix"'),
            ('repository = "example/test-tile"', 'repository = "example/test-tile?x=y"'),
            ('checksum_manifest = "checksums.txt"', 'checksum_manifest = "install.ps1"'),
        )
        for before, after in replacements:
            with self.subTest(after=after):
                edited = self.original.replace(before, after)
                self.assertNotEqual(edited, self.original)
                self.profile.write_text(edited, encoding="utf-8")
                with self.assertRaises(ValueError):
                    render.bundle(*self.args)
        row = "[[targets]]" + self.original.split("[[targets]]")[1]
        for extra in (
            row,
            row.replace('os = "linux"', 'os = "macos"'),
            row.replace('os = "linux"', 'os = "windows"').replace(".tar.gz", ".zip"),
        ):
            self.profile.write_text(self.original + "\n" + extra)
            with self.assertRaises(ValueError):
                render.bundle(*self.args)
        self.profile.write_bytes(b"x" * 65537)
        with self.assertRaisesRegex(ValueError, "exceeds"):
            render.bundle(*self.args)
        self.profile.unlink()
        with self.assertRaises(FileNotFoundError):
            render.bundle(*self.args)

    def test_display_text_is_bounded_after_normalization(self) -> None:
        template = (render.ROOT / "examples/versioned-rooted.toml").read_text(encoding="utf-8")
        for field in ("name", "windows_folder"):
            for name, value, canonical in (
                ("120 ASCII scalars", "x" * 120, "x" * 120),
                ("121 ASCII scalars", "x" * 121, None),
                ("decomposed accent", "e\u0301" * 120, "é" * 120),
                ("non-BMP", "🐈" * 120, "🐈" * 120),
                ("canonical expansion at limit", "\U0001d160" * 40, "\U0001d158\U0001d165\U0001d16e" * 40),
                ("canonical expansion over limit", "\U0001d160" * 41, None),
                ("non-text", 120, None),
            ):
                with self.subTest(field=field, case=name):
                    self.profile.write_text(
                        "\n".join(
                            f"{field} = {json.dumps(value, ensure_ascii=False)}"
                            if line.startswith(f"{field} = ")
                            else line
                            for line in template.splitlines()
                        ),
                        encoding="utf-8",
                    )
                    if canonical is None:
                        output = self.root / "invalid"
                        with self.assertRaisesRegex(ValueError, rf"product\.{field}"):
                            publishing.publish(output, render.bundle(*self.args))
                        self.assertFalse(output.exists())
                    else:
                        profile, _ = load(self.profile, "1.2.3")
                        self.assertEqual(getattr(profile.product, field), canonical)
                        render.bundle(*self.args)

    def test_windows_device_component_rule(self) -> None:
        for component, reserved in (
            ("CON", True),
            ("pRn.txt", True),
            ("aux .tar.gz", True),
            ("NUL", True),
            ("COM1", True),
            ("com¹.log", True),
            ("LPT²", True),
            ("lpt³.bin", True),
            ("COM0", False),
            ("COM10", False),
            ("COM⁴", False),
            ("LPT0", False),
            ("AUXiliary.txt", False),
            (".nul", False),
            ("COM\uff11", False),
            ("", False),
        ):
            with self.subTest(component=component):
                self.assertEqual(is_windows_device(component), reserved)

    def test_release_identity_refusals(self) -> None:
        for tag in (
            "1.2.3",
            "v01.2.3",
            "v1.2.3\njunk",
            "v1.2.3\r",
            "v1.2.3-beta",
            "v1.2.3+build",
            "v1234567890.2.3",
        ):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                release_version(tag)
        with self.assertRaises(ValueError):
            render.bundle(self.profile, "v1.2.3", "unknown", "b" * 40)

    def test_failed_second_write_preserves_previous_bundle(self) -> None:
        files = render.bundle(*self.args)
        qualified = self.root / "qualified"
        publishing.publish(qualified, files)
        snapshot = set(self.root.iterdir())
        real_write = Path.write_bytes

        def interrupted(path: Path, content: bytes) -> int:
            if path.name == "quick-install.sh":
                msg = "second artifact denied"
                raise OSError(msg)
            return real_write(path, content)

        with (
            patch.object(Path, "write_bytes", interrupted),
            self.assertRaisesRegex(OSError, "second artifact"),
        ):
            publishing.publish(self.root / "new", files)
        self.assertEqual(set(self.root.iterdir()), snapshot)
        render.verify(qualified, files)

    def test_bad_fragment_inputs(self) -> None:
        order = render.ORDERS.copy()
        subsystem, fragments = order["install.sh"]
        for invalid in (
            (*fragments[1:], fragments[0]),
            tuple(part for part in fragments if part != "settings"),
            (*fragments, "settings"),
            (fragments[0], fragments[1], "missing.sh", *fragments[2:]),
        ):
            order["install.sh"] = subsystem, invalid
            with patch.object(render, "ORDERS", order), self.assertRaises((ValueError, FileNotFoundError)):
                render.bundle(*self.args)
        real_read = Path.read_bytes
        for invalid in (
            b"\xef\xbb\xbf#!/bin/sh\n",
            b"#!/bin/sh\r\n",
            b"#!/bin/sh\n# BEGIN GENERATED SETTINGS\n",
            b"#!/bin/sh\n#!/bin/false\n",
        ):

            def read(path: Path, invalid: bytes = invalid) -> bytes:
                return invalid if path.name == "prologue.sh" else real_read(path)

            with patch.object(Path, "read_bytes", read), self.assertRaises(ValueError):
                render.bundle(*self.args)

    def test_settings_literal_round_trip_posix(self) -> None:
        if os.name == "nt":
            self.assertTrue(render.sh_literal("a'b").startswith("'a'"))
            return
        value = "Grid’s fixture – ' $ " + chr(96)
        self.profile.write_text(self.original.replace("Test Tile", value), encoding="utf-8")
        files = render.bundle(*self.args)
        path = self.root / "install.sh"
        path.write_bytes(files["install.sh"])
        result = subprocess.check_output(
            ["/bin/sh", path, "--help"], env=os.environ | {"TECTRUN_LANG": "en"}
        ).decode("utf-8")
        self.assertIn(value, result)

    def test_toml_11_multiline_inline_table(self) -> None:
        self.profile.write_text(
            """schema_version = 1
product = {
    id = "test-tile",
    name = "Sample #! Widget",
    command = "test-tile",
    environment_prefix = "TEST_TILE",
}
[release]
repository = "example/test-tile"
checksum_manifest = "sha256sums"
[[targets]]
os = "linux"
arch = "aarch64"
asset = "cli.tar.gz"
executable = "test-tile"
""",
            encoding="utf-8",
        )
        files = render.bundle(*self.args)
        self.assertIn(b"Sample #! Widget", files["install.sh"])
        if os.name != "nt":
            path = self.root / "install.sh"
            path.write_bytes(files["install.sh"])
            result = subprocess.check_output(
                ["/bin/sh", path, "--help"], env=os.environ | {"TECTRUN_LANG": "en"}
            ).decode("utf-8")
            self.assertIn("Sample #! Widget", result)
            self.assertIn("--public requires an explicit --version", result)

    def test_publication_preserves_a_racing_directory(self) -> None:
        output = self.root / "new"
        real_rename = publishing.rename_exclusive
        created = []

        def collide(stage: Path, destination: Path) -> None:
            destination.mkdir()
            created.append(destination.stat())
            real_rename(stage, destination)

        with patch.object(publishing, "rename_exclusive", collide), self.assertRaises(FileExistsError):
            publishing.publish(output, {"first": b"one", "second": b"two"})
        self.assertTrue(os.path.samestat(output.stat(), created[0]))
        self.assertEqual(list(output.iterdir()), [])
        self.assertEqual(set(self.root.iterdir()), {output, self.profile})

    def test_publication_stage_cannot_use_the_requested_output_name(self) -> None:
        output = self.root / ".tectrun-review00"
        files = render.bundle(*self.args)
        with patch.object(tempfile, "_get_candidate_names", return_value=iter(["review00"])):
            publishing.publish(output, files)
        render.verify(output, files)
        self.assertEqual(set(self.root.iterdir()), {output, self.profile})

    def test_publication_accepts_a_native_boundary_basename(self) -> None:
        native_name_too_long = 206  # ERROR_FILENAME_EXCED_RANGE
        with tempfile.TemporaryDirectory(prefix="tr-") as directory:
            parent = Path(directory)
            # Probe the boundary that this host can create through the same
            # pathname API. Windows may impose an aggregate limit as well.
            for length in range(255, 0, -1):
                output = parent / ("x" * length)
                try:
                    output.mkdir()
                except OSError as error:
                    if (
                        error.errno in (errno.ENAMETOOLONG, errno.ENOENT)
                        or getattr(error, "winerror", None) == native_name_too_long
                    ):
                        continue
                    raise
                break
            else:
                self.fail("Could not establish a writable native basename boundary")
            output.rmdir()
            files = render.bundle(*self.args)
            publishing.publish(output, files)
            try:
                render.verify(output, files)
                with self.assertRaises(FileExistsError):
                    publishing.publish(output, {"conflict": b"other"})
                render.verify(output, files)
                self.assertEqual(set(parent.iterdir()), {output})
            finally:
                shutil.rmtree(render.bundle_directory_path(output))

    def test_linux_publication_reports_the_rejected_operation_and_preserves_errno(self) -> None:
        output = self.root / "new"
        for code, error_type, diagnosed in (
            (errno.EINVAL, OSError, True),
            (errno.EOPNOTSUPP, OSError, True),
            (errno.EACCES, PermissionError, False),
            (errno.EEXIST, FileExistsError, False),
        ):
            with (
                self.subTest(code=code),
                patch.object(publishing.sys, "platform", "linux"),
                patch.object(publishing.ctypes, "CDLL") as libc,
                patch.object(publishing.ctypes, "get_errno", return_value=code),
                patch.object(publishing, "os", wraps=os) as native_os,
                self.assertRaises(error_type) as failure,
            ):
                libc.return_value.renameat2.return_value = -1
                native_os.O_RDONLY = os.O_RDONLY
                native_os.O_DIRECTORY = 0
                native_os.open.return_value = 10
                native_os.close.return_value = None
                publishing.publish(output, {"first": b"one"})
            self.assertEqual(failure.exception.errno, code)
            self.assertEqual(failure.exception.filename, str(output))
            self.assertEqual("RENAME_NOREPLACE" in str(failure.exception), diagnosed)
            self.assertEqual(set(self.root.iterdir()), {self.profile})

    def test_exact_target_pairs_accept_sparse_profiles(self) -> None:
        for system in ("macos", "linux", "windows"):
            for arch in ("x86_64", "aarch64"):
                with self.subTest(system=system, arch=arch):
                    profile = self.original.replace('os = "linux"', f'os = "{system}"')
                    profile = profile.replace('arch = "aarch64"', f'arch = "{arch}"')
                    if system == "windows":
                        profile = (
                            profile.replace(
                                "[release]",
                                'windows_folder = "Sample Tools"\n\n[release]',
                            )
                            .replace(".tar.gz", ".zip")
                            .replace(
                                'executable = "test-tile"',
                                'executable = "test-tile.exe"',
                            )
                        )
                    self.profile.write_text(profile, encoding="utf-8")
                    files = render.bundle(*self.args)
                    metadata = json.loads(files["bundle.json"])
                    self.assertEqual(metadata["profile_schema_version"], 1)
                    if system == "windows":
                        self.assertIn(f"{arch} = @{{", files["install.ps1"].decode("utf-8-sig"))
                        self.assertNotIn(b"linux:", files["install.sh"])
                    else:
                        self.assertIn(f"{system}:{arch})".encode("ascii"), files["install.sh"])
                        self.assertNotIn(f"{arch} = @{{", files["install.ps1"].decode("utf-8-sig"))

    def test_target_pair_refuses_near_matches_and_wrong_types(self) -> None:
        for source, replacement in (
            ('os = "linux"', 'os = "Linux"'),
            ('arch = "aarch64"', 'arch = "aarch64 "'),
            ('arch = "aarch64"', 'arch = ["aarch64"]'),
            ('os = "linux"', "os = true"),
        ):
            with self.subTest(replacement=replacement):
                self.profile.write_text(self.original.replace(source, replacement), encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "unsupported target OS and architecture"):
                    render.bundle(*self.args)
