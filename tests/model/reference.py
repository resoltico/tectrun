# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Expected settled lifecycle state from the release and ownership contracts."""

from dataclasses import dataclass, replace
from typing import Literal, TypedDict

type Version = Literal["1.2.3", "1.2.4"]
type Payload = Version | Literal["unmanaged", "changed"]
type Entry = Literal["owned", "user"]
type Action = Literal[
    "install",
    "update",
    "uninstall",
    "seed-unmanaged",
    "share-directory",
    "unshare-directory",
    "append-path",
    "remove-path",
    "duplicate-path",
    "damage-executable",
    "damage-digest",
    "damage-engine",
    "repair",
]

OLDER: Version = "1.2.3"
NEWER: Version = "1.2.4"
FOREIGN_BYTES = frozendict({"unmanaged": b"unmanaged executable\n", "changed": b"foreign changes\n"})


class Rules(TypedDict, closed=True):
    """Explicit platform facts affecting the lifecycle in this scenario."""

    registry: bool
    path_enabled: bool


@dataclass(frozen=True, slots=True)
class Operation:
    """A fixture request or an observable edit by a user."""

    action: Action
    release: Version = OLDER
    replace_unmanaged: bool = False
    modify_path: bool = True


@dataclass(frozen=True, slots=True)
class State:
    """Settled state, independent of the order or number of journal rows."""

    directory: bool = False
    product_lock: bool = False
    program: Payload | None = None
    record: Version | None = None
    created_directory: bool = False
    receipt_intact: bool = True
    engine_intact: bool = True
    backups: int = 0
    shared: bool = False
    path_entries: tuple[Entry, ...] = ()
    path_owned: bool = False


@dataclass(frozen=True, slots=True)
class Result:
    """One visible exit status and the successive settled state."""

    state: State
    status: Literal[0, 1] = 0


def _damaged(state: State) -> bool:
    return state.record is not None and (
        not state.receipt_intact or not state.engine_intact or state.program != state.record
    )


def _install(state: State, operation: Operation, rules: Rules) -> Result:
    if _damaged(state) or (operation.action == "update" and state.record is None):
        return Result(state, 1)
    unmanaged = state.program == "unmanaged"
    if unmanaged and not operation.replace_unmanaged:
        # A saved install can establish a lock before deciding whether it
        # can take ownership of an unmanaged executable.
        return Result(replace(state, product_lock=True), 1)
    owned = state.path_owned
    entries = state.path_entries
    if (
        state.record is None
        and operation.modify_path
        and rules["path_enabled"]
        and not state.shared
        and "owned" not in entries
    ):
        entries = ("owned", *entries) if rules["registry"] else (*entries, "owned")
        owned = True
    return Result(
        replace(
            state,
            directory=True,
            product_lock=True,
            program=operation.release,
            record=operation.release,
            created_directory=state.created_directory if state.record else not state.directory,
            backups=state.backups + int(unmanaged),
            path_owned=owned,
            path_entries=entries,
        )
    )


def _uninstall(state: State, operation: Operation, rules: Rules) -> Result:
    if state.record is None or _damaged(state):
        return Result(state, 1)
    entries = state.path_entries
    if (
        state.path_owned
        and rules["path_enabled"]
        and operation.modify_path
        and not state.shared
        and entries.count("owned") == 1
    ):
        entries = tuple(entry for entry in entries if entry != "owned")
    # The lockfile keeps the product directory present even after the last file
    # belonging to the installation has been removed.
    return Result(
        replace(
            state,
            program=None,
            record=None,
            created_directory=False,
            path_owned=False,
            path_entries=entries,
        )
    )


def _edit_files(state: State, action: Action) -> State:
    match action:
        case "seed-unmanaged":
            if state.program is not None:
                msg = "An unmanaged seed needs an empty executable slot."
                raise ValueError(msg)
            return replace(state, directory=True, program="unmanaged")
        case "share-directory" | "unshare-directory":
            sharing = action == "share-directory"
            return replace(state, directory=state.directory or sharing, shared=sharing)
        case "damage-executable":
            return replace(state, program="changed")
        case "damage-digest":
            return replace(state, receipt_intact=False)
        case "damage-engine":
            return replace(state, engine_intact=False)
        case "repair":
            return replace(state, program=state.record, receipt_intact=True, engine_intact=True)
        case "install" | "update" | "uninstall" | "append-path" | "remove-path" | "duplicate-path":
            msg = "The operation does not edit a fixture file."
            raise ValueError(msg)


def _edit_path(state: State, action: Action) -> State:
    match action:
        case "append-path":
            entries = (*state.path_entries, "user")
        case "remove-path":
            entries = tuple(entry for entry in state.path_entries if entry != "owned")
        case "duplicate-path":
            if "owned" not in state.path_entries:
                msg = "There is no installed PATH entry to duplicate."
                raise ValueError(msg)
            entries = (*state.path_entries, "owned")
        case (
            "install"
            | "update"
            | "uninstall"
            | "seed-unmanaged"
            | "share-directory"
            | "unshare-directory"
            | "damage-executable"
            | "damage-digest"
            | "damage-engine"
            | "repair"
        ):
            msg = "The operation does not edit the fixture PATH."
            raise ValueError(msg)
    return replace(state, path_entries=entries)


def transition(state: State, operation: Operation, rules: Rules) -> Result:
    """Settle a user action by its meaning, without predicting its implementation order."""
    match operation.action:
        case "install" | "update":
            return _install(state, operation, rules)
        case "uninstall":
            return _uninstall(state, operation, rules)
        case "append-path" | "remove-path" | "duplicate-path":
            return Result(_edit_path(state, operation.action))
        case (
            "seed-unmanaged"
            | "share-directory"
            | "unshare-directory"
            | "damage-executable"
            | "damage-digest"
            | "damage-engine"
            | "repair"
        ):
            return Result(_edit_files(state, operation.action))
