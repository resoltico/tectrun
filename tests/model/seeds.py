# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

"""Deterministically partition the model's fixed replay seeds across CI jobs."""

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Callable, Mapping

_REPLAY = "TECTRUN_MODEL_SEED"
_COUNT = "TECTRUN_MODEL_SEQUENCES"
_NIGHTLY = "TECTRUN_MODEL_NIGHTLY"
_SHARDS = "TECTRUN_MODEL_SHARDS"
_SHARD = "TECTRUN_MODEL_SHARD"
_MAX_FIXED_SEEDS = 20_000


def selected(settings: Mapping[str, str], fresh: Callable[[], int]) -> tuple[int, ...]:
    """Use one replay seed, one PR shard, or one shard of the 20,000 nightly seeds."""
    replay = settings.get(_REPLAY)
    if replay is not None:
        return (int(replay),)
    nightly = settings.get(_NIGHTLY) == "1"
    count = int(settings.get(_COUNT, _MAX_FIXED_SEEDS if nightly else 500))
    shards = int(settings.get(_SHARDS, "1"))
    shard = int(settings.get(_SHARD, "0"))
    if not 0 <= shard < shards <= count <= _MAX_FIXED_SEEDS:
        msg = (
            "Model seeds require 0 <= TECTRUN_MODEL_SHARD < TECTRUN_MODEL_SHARDS "
            "<= TECTRUN_MODEL_SEQUENCES <= 20000."
        )
        raise ValueError(msg)
    fixed = range(shard, count, shards)
    # The PR plan adds one unpredictable seed total; other shards only replay
    # their assigned fixed seeds. Nightly runs the specified 20,000 replays.
    return (*fixed, fresh()) if shard == 0 and not nightly else tuple(fixed)
