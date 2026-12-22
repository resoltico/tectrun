#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu

if [ "$#" -ne 2 ] || [ ! -s "$1" ] || [ ! -s "$2" ]; then
    printf '%s\n' 'Provide a release engine and a feature-enabled control engine.' >&2
    exit 2
fi

check_release() {
    result=0
    rg --text --fixed-strings --quiet TECTRUN_FAULT "$1" || result=$?
    case "$result" in
        0) return 1 ;;
        1) return 0 ;;
        *) return 2 ;;
    esac
}

if ! check_release "$1"; then
    printf '%s\n' 'The release engine failed the fault-injection scan.' >&2
    exit 1
fi
result=0
check_release "$2" || result=$?
if [ "$result" -ne 1 ]; then
    printf '%s\n' 'The fault scan did not reject the feature-enabled control.' >&2
    exit 1
fi
