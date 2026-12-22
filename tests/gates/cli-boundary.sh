#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
cd "$(dirname "$0")/../.."

CLIPPY_CONF_DIR="$(pwd)/tests/gates/cli-io"
TECTRUN_CLIPPY_DRIVER=$(rustup which clippy-driver)
RUSTC_WORKSPACE_WRAPPER="$CLIPPY_CONF_DIR/check.sh"
export CLIPPY_CONF_DIR TECTRUN_CLIPPY_DRIVER RUSTC_WORKSPACE_WRAPPER
# The wrapper applies the lint to runtime binaries. Cargo build scripts
# compile separately and must read build-time sources and metadata.
cargo check --locked --package tectrun --package tectrun-engine --bins

if diagnostic=$(cargo check --locked --manifest-path tests/gates/cli-io/Cargo.toml 2>&1); then
    printf '%s\n' 'The interface boundary accepted direct filesystem and clock access.' >&2
    exit 1
fi
case "$diagnostic" in
    *'disallowed type'*'std::fs::File'*) ;;
    *)
        printf '%s\n' "$diagnostic" >&2
        exit 1
        ;;
esac
case "$diagnostic" in
    *'disallowed method'*'std::time::SystemTime::now'*) ;;
    *)
        printf '%s\n' "$diagnostic" >&2
        exit 1
        ;;
esac
