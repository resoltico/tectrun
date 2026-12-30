#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
[ "$#" -eq 1 ]
mkdir -p "$1"
work=$(cd "$1" && pwd -P)
cd "$(dirname "$0")/../.."
mkdir "$work/corpus" "$work/artifacts"
python3 -m tests.parser_fuzz_seeds "$work/corpus"
nightly=$(python3 -c 'import tomllib; print(tomllib.load(open("tests/fuzz/rust-toolchain.toml", "rb"))["toolchain"]["channel"])')
version=$(python3 -c 'import json; print(json.load(open("tests/toolchains.json"))["rust_tools"]["cargo-fuzz"])')
if [ "$(cargo "+$nightly" fuzz --version)" != "cargo-fuzz $version" ]; then
    printf 'Install cargo-fuzz %s before running parser fuzzing.\n' "$version" >&2
    exit 1
fi
cargo "+$nightly" fetch --locked --manifest-path tests/fuzz/Cargo.toml
export CARGO_NET_OFFLINE=true
export TMPDIR="$work"
cargo "+$nightly" fuzz run --fuzz-dir tests/fuzz --target-dir "$PWD/target/parser-fuzz" \
    parsers "$work/corpus" -- -seed=1413825364 -runs=100000 -max_total_time=30 \
    -max_len=32768 -timeout=5 -rss_limit_mb=1024 "-artifact_prefix=$work/artifacts/"
