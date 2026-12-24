#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
cd "$(dirname "$0")/../.."

# This target provides core and alloc but has no standard library.
target=wasm32v1-none
cargo check --locked --target "$target" --package tectrun-core --lib
cargo clippy --locked --package tectrun-core --lib

if diagnostic=$(cargo check --locked --target "$target" \
    --manifest-path tests/gates/core-standard-library/Cargo.toml 2>&1); then
    printf '%s\n' 'The core boundary accepted a standard-library filesystem call.' >&2
    exit 1
fi
case "$diagnostic" in
    *'cannot find module or crate `std`'*) ;;
    *)
        printf '%s\n' "$diagnostic" >&2
        exit 1
        ;;
esac

if diagnostic=$(cargo clippy --locked --manifest-path tests/gates/core-wildcard/Cargo.toml \
    -- -D clippy::wildcard_enum_match_arm 2>&1); then
    printf '%s\n' 'Clippy accepted a wildcard match on a core outcome.' >&2
    exit 1
fi
case "$diagnostic" in
    *'wildcard match will also match any future added variants'*) ;;
    *)
        printf '%s\n' "$diagnostic" >&2
        exit 1
        ;;
esac
