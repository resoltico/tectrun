#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
cd "$(dirname "$0")/../.."

cargo deny --locked check

if diagnostic=$(cargo deny --color never --locked \
    --manifest-path tests/gates/denied-crate/Cargo.toml --config deny.toml check bans 2>&1); then
    printf '%s\n' 'The dependency policy accepted the banned OpenSSL fixture.' >&2
    exit 1
fi

case "$diagnostic" in
    *"error[banned]: crate 'openssl-sys = "*" is explicitly banned"*) ;;
    *)
        printf '%s\n' "$diagnostic" >&2
        exit 1
        ;;
esac
