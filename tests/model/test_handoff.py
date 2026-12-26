# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""POSIX installed-engine update handoff with an independent HTTPS response fixture."""

import os
import subprocess
import sys
import textwrap
import unittest
from pathlib import Path

from tests.model.driver import environment, releases, rules, step
from tests.model.observation import Observation
from tests.model.reference import NEWER, OLDER, Operation, State, transition
from tests.tectrun_fixture import require, run_argv, workspace


class HandoffTests(unittest.TestCase):
    """The Windows lane exercises update activation with a plan supplied directly."""

    def test_outer_timeout_stops_the_handoff_descendant(self) -> None:
        fixture = textwrap.dedent("""
            import os
            import signal
            import sys
            from pathlib import Path

            signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGTERM})
            child = os.fork()
            if child:
                os.waitpid(child, 0)
            else:
                signal.alarm(15)
                print("descendant ready", flush=True)
                signal.sigwait({signal.SIGTERM})
                Path(sys.argv[1]).write_text("stopped", encoding="ascii")
            """)
        with workspace() as root:
            marker = root / "descendant-stopped"
            with self.assertRaises(subprocess.TimeoutExpired) as trapped:
                run_argv([sys.executable, "-c", fixture, marker], seconds=2)
            self.assertEqual(trapped.exception.stdout, b"descendant ready\n")
            self.assertEqual(marker.read_text(encoding="ascii"), "stopped")

    def test_installed_latest_and_explicit_version(self) -> None:
        if sys.platform == "win32":
            msg = "The POSIX transport test uses PATH; Windows deliberately uses System32 curl.exe."
            raise RuntimeError(msg)
        model_rules = rules()
        fixture = Path(__file__).resolve().parents[1] / "cases" / "model-curl.sh"
        with workspace() as root:
            images = releases(root)
            world = Observation(root / "update", images, model_rules)
            state = step(world, State(), Operation("install", OLDER))
            tools = root / "transport"
            tools.mkdir()
            curl = tools / "curl"
            curl.write_bytes(fixture.read_bytes())
            curl.chmod(0o755)
            search = str(tools) + os.pathsep + os.environ.get("PATH", os.defpath)
            for version, args in ((NEWER, ()), (OLDER, ("--version", f"v{OLDER}"))):
                release = images[version]
                env = environment(
                    world,
                    release,
                    PATH=search,
                    TECTRUN_MODEL_OLDER_BUNDLE=str(images[OLDER].bundle),
                    TECTRUN_MODEL_NEWER_BUNDLE=str(images[NEWER].bundle),
                )
                require(release.run(world.install, world.home, "update", *args, installed=True, env=env))
                state = transition(state, Operation("update", version), model_rules).state
                world.assert_matches(state)
