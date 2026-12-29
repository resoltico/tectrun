# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Exercise the native CLI and compare settled results with the independent model."""

import hashlib
import os
import random
import subprocess
import sys
from typing import TYPE_CHECKING
lazy from pathlib import Path

from tests.model.observation import TAMPERED_DIGEST, USER_FILE, Observation
from tests.model.reference import FOREIGN_BYTES, NEWER, OLDER, Operation, Rules, State, Version, transition
from tests.tectrun_fixture import Release, prepare, require

if TYPE_CHECKING:
    from collections.abc import Callable, Mapping


def rules() -> Rules:
    """Use registry state only when the lane authorizes a disposable Windows user."""
    registry = sys.platform == "win32"
    return {
        "registry": registry,
        "path_enabled": not registry or os.environ.get("TECTRUN_TEST_DISPOSABLE_REGISTRY") == "1",
    }


def releases(root: Path, fault_engine: Path | None = None) -> dict[Version, Release]:
    """Build both fixture versions once, using independent archive bytes."""
    return {
        OLDER: prepare(root / "older", OLDER, fault_engine=fault_engine),
        NEWER: prepare(root / "newer", NEWER, fault_engine=fault_engine),
    }


def engine_args(operation: Operation, model_rules: Rules) -> tuple[str, ...]:
    """Translate an operation to the supported user CLI."""
    args = []
    if operation.action == "update":
        args.extend(("update", "--version", f"v{operation.release}"))
    elif operation.action == "uninstall":
        args.append("--uninstall")
    if operation.replace_unmanaged:
        args.append("--replace-unmanaged")
    if not operation.modify_path or not model_rules["path_enabled"]:
        args.append("--no-modify-path")
    return tuple(args)


def environment(world: Observation, release: Release, **overrides: str) -> dict[str, str]:
    """Use an isolated home, PATH lock and local release assets on every call."""
    values = release.environment(world.home, **overrides)
    if world.rules["registry"] and world.rules["path_enabled"]:
        values.pop(f"{release.prefix}_NO_MODIFY_PATH", None)
    return values


def step(world: Observation, state: State, operation: Operation) -> State:
    """Perform one requested action and check both its status and all external facts."""
    predicted = transition(state, operation, world.rules)
    match operation.action:
        case "install" | "update" | "uninstall":
            _native_action(world, state, operation, predicted.status)
        case "seed-unmanaged":
            world.install.mkdir(exist_ok=True)
            world.program.write_bytes(FOREIGN_BYTES["unmanaged"])
            world.program.chmod(0o755)
        case "share-directory":
            world.install.mkdir(exist_ok=True)
            world.shared_file.write_bytes(USER_FILE)
        case "unshare-directory":
            world.shared_file.unlink()
        case "append-path" | "remove-path" | "duplicate-path":
            world.write_path_fixture(predicted.state)
        case "damage-executable":
            world.program.write_bytes(FOREIGN_BYTES["changed"])
        case "damage-digest":
            (world.record / "record.sha256").write_bytes(TAMPERED_DIGEST)
        case "damage-engine":
            world.saved_engine.write_bytes(FOREIGN_BYTES["changed"])
        case "repair":
            _repair(world, state)
    world.assert_matches(predicted.state)
    return predicted.state


def _repair(world: Observation, state: State) -> None:
    if state.record is None:
        msg = "Repair expects a managed fixture."
        raise ValueError(msg)
    release = world.releases[state.record]
    world.program.write_bytes(release.payload)
    if not state.engine_intact:
        world.saved_engine.write_bytes(release.engine.read_bytes())
    if not state.receipt_intact:
        digest = hashlib.sha256((world.record / "record.json").read_bytes()).hexdigest()
        (world.record / "record.sha256").write_text(digest + "\n", encoding="ascii", newline="\n")


def _native_action(world: Observation, state: State, operation: Operation, expected_exit: int) -> None:
    release = world.releases[operation.release]
    installed = operation.action == "uninstall" and state.record is not None and state.engine_intact
    args = engine_args(operation, world.rules)
    result = release.run(
        world.install, world.home, *args, installed=installed, env=environment(world, release)
    )
    require(result, expected_exit)


def _options(state: State, model_rules: Rules) -> list[Operation]:
    choices = [
        Operation("install", OLDER),
        Operation("install", NEWER),
        Operation("update", OLDER),
        Operation("update", NEWER),
        Operation("uninstall"),
        Operation("uninstall", modify_path=False),
    ]
    if state.program is None:
        choices.append(Operation("seed-unmanaged"))
    if state.program == "unmanaged":
        choices.append(Operation("install", OLDER, replace_unmanaged=True))
    choices.append(Operation("unshare-directory" if state.shared else "share-directory"))
    if model_rules["path_enabled"]:
        choices.append(Operation("append-path"))
        if "owned" in state.path_entries:
            choices.extend((Operation("remove-path"), Operation("duplicate-path")))
    if state.record:
        choices.extend(
            (
                Operation("damage-executable"),
                Operation("damage-digest"),
                Operation("damage-engine"),
                Operation("repair"),
            )
        )
    return choices


type FaultSampler = Callable[[Observation, State, Operation, random.Random], State | None]


def replay(
    seed: int,
    location: Path,
    inputs: Mapping[Version, Release],
    model_rules: Rules,
    fault_sampler: FaultSampler | None = None,
) -> int:
    """Replay a fixed random sequence and retain the operation prefix on failure."""
    generator = random.Random(seed)
    world = Observation(location, inputs, model_rules)
    state = State()
    steps = []
    faulted = 0
    for _ in range(8):
        operation = generator.choice(_options(state, model_rules))
        steps.append(operation)
        try:
            sampled = None if fault_sampler is None else fault_sampler(world, state, operation, generator)
            if sampled is None:
                state = step(world, state, operation)
            else:
                faulted += 1
                state = sampled
        except (AssertionError, subprocess.TimeoutExpired) as error:
            error.add_note(f"TECTRUN_MODEL_SEED={seed}; operations={steps!r}")
            raise
    return faulted
