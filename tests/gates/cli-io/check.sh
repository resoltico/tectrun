#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
compiler=$1
shift
expect_name=false
for option do
    if "$expect_name"; then
        case "$option" in
            tectrun | tectrun_engine | interface_io_control)
                exec "$TECTRUN_CLIPPY_DRIVER" "$compiler" "$@" -D clippy::disallowed_methods -D clippy::disallowed_types
                ;;
            *) break ;;
        esac
    fi
    if [ "$option" = --crate-name ]; then expect_name=true; fi
done
exec "$compiler" "$@"
