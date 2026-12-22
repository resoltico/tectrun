#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
# Run in the pinned native musl Rust image, with an internal Cargo target directory.

set -eu
[ "$#" -eq 2 ]
destination=$1
durability=$2
compiler=$(rustc --version --verbose)
target=$(printf '%s\n' "$compiler" | sed -n 's/^host: //p')
case "$target" in
aarch64-unknown-linux-musl | x86_64-unknown-linux-musl) ;;
*)
	printf 'Expected a native Linux musl compiler, received: %s\n' "$target" >&2
	exit 1
	;;
esac
export CARGO_TARGET_DIR=/tmp/tectrun-cargo
export CARGO_BUILD_TARGET="$target"
export TECTRUN_TEST_BUILD_PROFILE=release
export RUSTFLAGS='-C target-feature=+crt-static'
sh .github/qualification/build-test-engines.sh "$destination"
rustc --edition=2024 --target "$target" -C opt-level=s -C target-feature=+crt-static tests/bootstrap/argv_spy.rs -o "$destination/argv-spy"

if [ "$durability" = true ]; then
	cargo test --locked --release -p tectrun-os --lib --features lazyfs-qualification --no-run
	find "$CARGO_TARGET_DIR/$target/release" -type f -name 'tectrun_os-*' -perm -111 -print >/tmp/tectrun-test-paths
	[ "$(wc -l </tmp/tectrun-test-paths)" -eq 1 ]
	IFS= read -r executable </tmp/tectrun-test-paths
	cp -- "$executable" "$destination/tectrun-lazyfs-test"
fi
