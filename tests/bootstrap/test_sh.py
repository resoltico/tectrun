# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""The shared launcher cases for the sh lane."""

import os
import shutil
import signal
import socket
import subprocess
from pathlib import Path
from subprocess import CompletedProcess
from typing import override
lazy from collections.abc import Sequence

from tests import tectrun_fixture as fixture

from . import driver


def _root_mirror_fixture(script: Path, engine: Path, environment: dict[str, str]) -> None:
    # Observe the actual absolute source without populating the real root.
    head = shutil.which("head", path=environment.get("PATH"))
    if head is None:
        message = "Root mirror qualification needs head for the fixture engine."
        raise FileNotFoundError(message)
    # Check the regular-file precondition against the witness file, leaving the
    # actual root path computation observable by the bounded-copy fixture.
    source = script.read_text(encoding="ascii")
    observed = source.replace('[ -f "$source" ]', '[ -f "$TECTRUN_ROOT_MIRROR_ENGINE" ]', 1)
    if observed == source:
        message = "Could not set up root mirror fixture."
        raise AssertionError(message)
    script.write_text(observed, encoding="ascii")
    tools = script.parent / "root mirror tools"
    tools.mkdir()
    for name, body in (
        (
            "head",
            (
                '[ "$#" = 3 ] && [ "$1" = -c ] && [ "$3" = "$TECTRUN_ROOT_MIRROR_SOURCE" ] || exit 91\n'
                'exec "$TECTRUN_ROOT_MIRROR_HEAD" -c "$2" "$TECTRUN_ROOT_MIRROR_ENGINE"\n'
            ),
        ),
        ("curl", "printf '%s\\n' 'Root mirror reached curl.' >&2; exit 92\n"),
    ):
        tool = tools / name
        tool.write_text("#!/bin/sh\n" + body, encoding="ascii")
        tool.chmod(0o700)
    environment.update(
        PATH=str(tools) + os.pathsep + environment.get("PATH", os.defpath),
        TECTRUN_ROOT_MIRROR_HEAD=head,
        TECTRUN_ROOT_MIRROR_ENGINE=str(engine),
        TECTRUN_ROOT_MIRROR_SOURCE=f"/{engine.name}",
    )


def _cancel_sh_transfer(
    command: Sequence[str | Path], environment: dict[str, str], work: Path, *, foreign_entry: bool
) -> CompletedProcess[bytes]:
    environment = {
        key: value
        for key, value in environment.items()
        if key.casefold() not in {"http_proxy", "https_proxy", "all_proxy", "no_proxy"}
    }
    # Hosted runners can pause even on local I/O. Bound each observation while
    # leaving the launcher's transfer deadline and cancellation status intact.
    observation_timeout = fixture.timeout(45)
    with socket.socket() as proxy:
        proxy.bind(("127.0.0.1", 0))
        proxy.settimeout(observation_timeout)
        proxy.listen()
        environment["HTTPS_PROXY"] = f"http://127.0.0.1:{proxy.getsockname()[1]}"
        with subprocess.Popen(
            command,
            env=environment,
            cwd=work,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            start_new_session=True,
        ) as launcher:
            try:
                peer, _ = proxy.accept()
                with peer:
                    peer.settimeout(observation_timeout)
                    with peer.makefile("rb") as request:
                        if request.readline(4096).split()[:2] != [b"CONNECT", b"github.com:443"]:
                            message = "The launcher did not send the expected CONNECT request."
                            raise AssertionError(message)
                        for _ in range(16):
                            if request.readline(4096) == b"\r\n":
                                break
                        else:
                            message = "The launcher did not finish its CONNECT request."
                            raise AssertionError(message)
                        if foreign_entry:
                            (directory,) = Path(environment["TMPDIR"]).iterdir()
                            (directory / "foreign").write_bytes(b"belongs to someone else")
                        launcher.send_signal(signal.SIGTERM)
                        stdout, stderr = launcher.communicate(timeout=observation_timeout)
                        if request.read(1) != b"":
                            message = "The cancelled launcher's curl connection stayed open."
                            raise AssertionError(message)
            finally:
                if launcher.poll() is None:
                    os.killpg(launcher.pid, signal.SIGKILL)
                    launcher.communicate(timeout=observation_timeout)
        return CompletedProcess(command, launcher.returncode, stdout, stderr)


class BootstrapTests(driver.BootstrapTests):
    """Run only the sh entries in the case table."""

    lane: driver.Lane = "sh"

    @override
    def _invoke_sh(
        self,
        _case: driver.Case,
        script: Path,
        arguments: Sequence[str],
        environment: dict[str, str],
    ) -> CompletedProcess[bytes]:
        if _case["scenario"] == "root-mirror":
            environment[f"{self.release.prefix}_DOWNLOAD_BASE"] = "/"
            _root_mirror_fixture(script, self._engine("root-mirror"), environment)
        if _case["scenario"] not in {"transfer-cancelled", "transfer-foreign-entry"}:
            return super()._invoke_sh(_case, script, arguments, environment)

        work = script.parent
        del environment[f"{self.release.prefix}_DOWNLOAD_BASE"]
        destination = work / "not-installed"
        foreign_entry = _case["scenario"] == "transfer-foreign-entry"
        result = _cancel_sh_transfer(
            [*self.command, script, "--install-dir", destination],
            environment,
            work,
            foreign_entry=foreign_entry,
        )
        entries = list(Path(environment["TMPDIR"]).iterdir())
        if foreign_entry:
            (directory,) = entries
            (foreign,) = directory.iterdir()
            self.assertEqual(foreign.name, "foreign")
            self.assertEqual(foreign.read_bytes(), b"belongs to someone else")
        else:
            self.assertEqual(entries, [], result.stderr)
        self.assertFalse(destination.exists())
        return result


driver.register_cases(BootstrapTests)
