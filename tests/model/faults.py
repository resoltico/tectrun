# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Exhaustive crash points and independent rollback and commit expectations."""

import os
import signal
import sys
import tomllib
from dataclasses import replace
from functools import cache
from pathlib import Path
from typing import TYPE_CHECKING, Literal, NotRequired, TypedDict, cast

from tests.model.driver import engine_args, environment, step
from tests.model.reference import Operation, Rules, State, Version, transition
from tests.tectrun_fixture import binary, require
lazy from tests.model.observation import Observation

if TYPE_CHECKING:
    from random import Random
    from subprocess import CompletedProcess


class Case(TypedDict, closed=True):
    """Independent scenario data. Moves describe files or directories, not rows."""

    name: str
    initial: Literal["absent", "unmanaged", "1.2.3", "1.2.4"]
    action: Literal["install", "update", "uninstall"]
    requested: Version
    moves: int
    path_edit: bool
    replace_unmanaged: NotRequired[bool]


@cache
def cases() -> tuple[Case, ...]:
    """Read the fixed operation and row-count expectations."""
    path = Path(__file__).resolve().parents[1] / "cases" / "model-transactions.toml"
    return tuple(cast("list[Case]", tomllib.loads(path.read_text(encoding="utf-8"))["cases"]))


def fault_engine() -> Path:
    """Locate the explicitly compiled, fault-injection-only engine."""
    value = os.environ.get("TECTRUN_TEST_FAULT_ENGINE")
    return binary("tectrun-engine-fault") if value is None else Path(value).resolve(strict=True)


def operation(case: Case) -> Operation:
    """Translate the scenario into the matching model request."""
    return Operation(
        case["action"], case["requested"], replace_unmanaged=case.get("replace_unmanaged", False)
    )


def initial_state(world: Observation, case: Case) -> State:
    """Prepare the scenario through the public operation or explicit foreign edit."""
    match case["initial"]:
        case "absent":
            return State()
        case "unmanaged":
            return step(world, State(), Operation("seed-unmanaged"))
        case "1.2.3" | "1.2.4" as release:
            return step(world, State(), Operation("install", release))


def commit_row(case: Case, model_rules: Rules) -> int:
    """Derive the commit row exclusively from the independent fixture effects."""
    effects = case["moves"] + int(case["path_edit"] and model_rules["path_enabled"])
    return 2 * effects + 1


def _require_abort(result: CompletedProcess[bytes]) -> None:
    expected = {-signal.SIGABRT}
    if sys.platform == "win32":
        expected = {0xC0000409, 0x40000015, -1073740791}
    if result.returncode not in expected:
        msg = (
            f"The feature engine must abort at the requested row. Exit {result.returncode}: {result.stderr!r}"
        )
        raise AssertionError(msg)


def abort_at(world: Observation, requested: Operation, row: int, phase: str) -> None:
    """Stop the real engine at a deliberate, externally selected journal row."""
    release = world.releases[requested.release]
    result = release.run(
        world.install,
        world.home,
        *engine_args(requested, world.rules),
        env=environment(world, release, TECTRUN_FAULT=f"{row}:{phase}"),
    )
    _require_abort(result)


def recover_without_activation(world: Observation, case: Case) -> None:
    """Start normal recovery, holding subsequent acquisition at a missing archive."""
    release = world.releases[case["requested"]]
    private_mirror = world.base / "empty"
    private_mirror.mkdir(exist_ok=True)
    result = release.run(
        world.install,
        world.home,
        "--replace-unmanaged",
        "--no-modify-path",
        env=environment(world, release, **{f"{release.prefix}_DOWNLOAD_BASE": str(private_mirror)}),
    )
    require(result, 1)


def crash_and_compare(world: Observation, case: Case, row: int, phase: str) -> None:
    """Compare recovered external state with the independently selected outcome."""
    initial = initial_state(world, case)
    requested = operation(case)
    abort_at(world, requested, row, phase)
    recover_and_compare(world, case, initial, requested, (row, phase))


def recover_and_compare(
    world: Observation,
    case: Case,
    initial: State,
    requested: Operation,
    point: tuple[int, str],
) -> State:
    """Check the independent model after reopening through the public engine."""
    row, phase = point
    if row == commit_row(case, world.rules) and phase == "after":
        expected = transition(initial, requested, world.rules).state
    else:
        # Every journal row happens after acquiring the persistent product lock.
        expected = replace(initial, directory=True, product_lock=True)
    recover_without_activation(world, case)
    try:
        world.assert_matches(expected)
    except AssertionError as error:
        error.add_note(f"fault case={case['name']}, TECTRUN_FAULT={row}:{phase}")
        raise
    return expected


def sample(world: Observation, initial: State, requested: Operation, generator: Random) -> State | None:
    """Occasionally interrupt a non-refused operation, recover, and continue the sequence."""
    if requested.action not in ("install", "update", "uninstall") or generator.randrange(5):
        return None
    outcome = transition(initial, requested, world.rules)
    if outcome.status:
        return None
    if requested.action == "uninstall":
        name = "uninstall"
    elif initial.record is not None:
        name = "update"
    else:
        name = "replace-unmanaged" if initial.program == "unmanaged" else "install"
    prototype = next(case for case in cases() if case["name"] == name)
    case: Case = {
        **prototype,
        "action": requested.action,
        "requested": requested.release,
        "path_edit": initial.path_entries != outcome.state.path_entries,
    }
    row = generator.randint(1, commit_row(case, world.rules))
    phase = generator.choice(("before", "after"))
    abort_at(world, requested, row, phase)
    return recover_and_compare(world, case, initial, requested, (row, phase))
