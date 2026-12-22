#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
destination=$1
mode=${2-}
build_dir=${CARGO_TARGET_DIR:-target}
if [ -n "${CARGO_BUILD_TARGET:-}" ]; then
    build_dir=$build_dir/$CARGO_BUILD_TARGET
fi
mkdir -p "$destination"

case "${TECTRUN_TEST_BUILD_PROFILE:-debug}" in
debug)
	profile=debug
	set --
	;;
release)
	profile=release
	set -- --release
	;;
*)
	printf '%s\n' 'The test build profile must be debug or release.' >&2; exit 2
	;;
esac

cargo build --locked "$@" --bin tectrun --bin tectrun-engine
cp "$build_dir/$profile/tectrun" "$destination/tectrun"
cp "$build_dir/$profile/tectrun-engine" "$destination/tectrun-engine"
cargo build --locked "$@" --bin tectrun-engine --features fault-injection
cp "$build_dir/$profile/tectrun-engine" "$destination/tectrun-engine-fault"

if [ "$mode" = mutation ]; then
	cargo build --locked "$@" --bin tectrun-engine --features fault-injection,mutant-skip-path-rollback
	cp "$build_dir/$profile/tectrun-engine" "$destination/tectrun-engine-mutant"
fi
