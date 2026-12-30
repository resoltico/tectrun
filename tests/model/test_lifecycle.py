# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Differential and fault qualification of the native lifecycle."""

import os
import secrets
import signal
import subprocess
import sys
import tempfile
import unittest
from contextlib import suppress
from pathlib import Path
from unittest.mock import Mock

from tests.model.driver import engine_args, environment, releases, replay, rules, step
from tests.model.faults import (
    abort_at,
    assert_cut,
    cases,
    commit_row,
    crash_and_compare,
    fault_engine,
    sample,
)
from tests.model.observation import Observation, registry_for_disposable_user, require_equal
from tests.model.reference import NEWER, OLDER, Operation, State, transition
from tests.model.seeds import selected
from tests.tectrun_fixture import prepare, require, timeout, wait_marker, workspace


class LifecycleModelTests(unittest.TestCase):
    """Keep test IDs stable independently of sequence counts and phase cases."""

    def test_seeded_lifecycles(self) -> None:
        seeds = selected(os.environ, lambda: secrets.randbits(64))
        faulty = fault_engine() if "TECTRUN_TEST_FAULT_ENGINE" in os.environ else None
        sys.stdout.write(
            f"Model scenarios: {len(seeds)}; final replay seed: {seeds[-1]}; "
            f"interleaved faults: {faulty is not None}\n"
        )
        sys.stdout.flush()
        model_rules = rules()
        faults = 0
        with workspace() as root, registry_for_disposable_user():
            images = releases(root, faulty)
            for index, seed in enumerate(seeds):
                with tempfile.TemporaryDirectory(dir=root, prefix=f"scenario-{index}-") as scenario:
                    faults += replay(
                        seed, Path(scenario) / "state", images, model_rules, sample if faulty else None
                    )
        sys.stdout.write(f"Completed {faults} sampled crash-and-recovery operations.\n")

    def test_seeded_timeout_retains_replay_context(self) -> None:
        seed = 342
        deadline = subprocess.TimeoutExpired(["tectrun-engine"], 120)
        sampler = Mock(side_effect=(State(), deadline))
        with workspace() as root, registry_for_disposable_user():
            images = releases(root)
            with self.assertRaises(subprocess.TimeoutExpired) as trapped:
                replay(seed, root / "scenario", images, rules(), sampler)
        self.assertIs(trapped.exception, deadline)
        operations = [call.args[2] for call in sampler.call_args_list]
        self.assertEqual(len(operations), 2)
        self.assertEqual(
            getattr(deadline, "__notes__", []), [f"TECTRUN_MODEL_SEED={seed}; operations={operations!r}"]
        )

    def test_exhaustive_journal_faults(self) -> None:
        model_rules = rules()
        with workspace() as root, registry_for_disposable_user():
            images = releases(root, fault_engine())
            for case in cases():
                for row in range(1, commit_row(case, model_rules) + 1):
                    for phase in ("before", "after"):
                        with (
                            self.subTest(case=case["name"], row=row, phase=phase),
                            tempfile.TemporaryDirectory(dir=root, prefix="fault-") as scenario,
                        ):
                            world = Observation(Path(scenario) / "state", images, model_rules)
                            crash_and_compare(world, case, row, phase)

    def test_concurrent_update_and_uninstall(self) -> None:
        model_rules = rules()
        with workspace() as root, registry_for_disposable_user():
            older = prepare(root / "older", OLDER)
            blocked = prepare(root / "newer", NEWER, probe_mode="blocked")
            world = Observation(root / "competition", {OLDER: older, NEWER: blocked}, model_rules)
            state = step(world, State(), Operation("install", OLDER))
            marker, gate = root / "probe-ready", root / "release-probe"
            args = engine_args(Operation("update", NEWER), model_rules)
            with subprocess.Popen(
                blocked.invocation(world.install, *args),
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                env=environment(
                    world,
                    blocked,
                    TECTRUN_TEST_PROBE_MARKER=str(marker),
                    TECTRUN_TEST_PROBE_RELEASE=str(gate),
                ),
            ) as first:
                try:
                    wait_marker(marker, first)
                    candidate = older.run(
                        world.install,
                        world.home,
                        "--uninstall",
                        installed=True,
                        env=environment(world, older),
                    )
                    require(candidate, 1)
                    require_equal(
                        "competing uninstall left previous bytes active",
                        world.program.read_bytes(),
                        older.payload,
                    )
                finally:
                    gate.touch()
                output, error = first.communicate(timeout=timeout(30))
                require(subprocess.CompletedProcess(first.args, first.returncode, output, error))
            updated = transition(state, Operation("update", NEWER), model_rules).state
            world.assert_matches(updated)

    def test_fault_cut_rejects_the_wrong_side_of_a_durable_row(self) -> None:
        model_rules = rules()
        with workspace() as root, registry_for_disposable_user():
            images = releases(root, fault_engine())
            world = Observation(root / "intent-cut", images, model_rules)
            case = next(candidate for candidate in cases() if candidate["name"] == "install")
            abort_at(world, Operation("install", OLDER), 1, "after")
            with self.assertRaisesRegex(AssertionError, "journal prefix at cut"):
                assert_cut(world, case, State(), 1, "before")
            assert_cut(world, case, State(), 1, "after")

    def test_only_a_first_writer_establishes_ownership(self) -> None:
        model_rules = rules()
        with workspace() as root, registry_for_disposable_user():
            images = releases(root)
            world = Observation(root / "ownership", images, model_rules)
            absent = State()
            for action in ("update", "uninstall"):
                with self.subTest(initial="absent", action=action):
                    self.assertEqual(step(world, absent, Operation(action, OLDER)), absent)
                    self.assertFalse(world.install.exists())

            unmanaged = step(world, absent, Operation("seed-unmanaged"))
            for action in ("update", "uninstall"):
                with self.subTest(initial="unmanaged", action=action):
                    self.assertEqual(step(world, unmanaged, Operation(action, OLDER)), unmanaged)
                    self.assertFalse(world.lock.exists())

            refused = step(world, unmanaged, Operation("install", OLDER))
            self.assertTrue(world.lock.is_file())
            self.assertEqual(refused.program, "unmanaged")
            admitted = step(world, refused, Operation("install", OLDER, replace_unmanaged=True))
            self.assertEqual(admitted.program, OLDER)
            self.assertEqual(admitted.backups, 1)

    def test_forced_process_death_before_activation(self) -> None:
        model_rules = rules()
        with workspace() as root, registry_for_disposable_user():
            older = prepare(root / "older", OLDER)
            blocked = prepare(root / "blocked", NEWER, probe_mode="blocked")
            images = {OLDER: older, NEWER: blocked}
            for managed in (False, True):
                with self.subTest(managed=managed):
                    world = Observation(root / f"killed-{managed}", images, model_rules)
                    initial = step(world, State(), Operation("install", OLDER)) if managed else State()
                    requested = Operation("update" if managed else "install", NEWER)
                    _kill_before_activation(world, requested)
                    world.assert_matches(initial)


def _kill_before_activation(world: Observation, requested: Operation) -> None:
    release = world.releases[requested.release]
    marker, gate = world.base / "probe-ready", world.base / "release-probe"
    args = engine_args(requested, world.rules)
    with subprocess.Popen(
        release.invocation(world.install, *args),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=environment(
            world,
            release,
            TECTRUN_TEST_PROBE_MARKER=str(marker),
            TECTRUN_TEST_PROBE_RELEASE=str(gate),
        ),
    ) as process:
        try:
            wait_marker(marker, process)
            probe = int(marker.read_text(encoding="ascii"))
            process.kill()
            process.communicate(timeout=timeout(30))
            if sys.platform == "win32":
                if process.returncode in (0, None):
                    msg = "Terminating the fixture process must produce a failure status."
                    raise AssertionError(msg)
            else:
                require_equal("forced process termination", process.returncode, -signal.SIGKILL)
                # The engine was killed before it could reap its process group.
                with suppress(ProcessLookupError):
                    os.killpg(probe, signal.SIGKILL)
        finally:
            gate.touch()
