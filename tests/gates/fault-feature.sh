#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu

if [ "$#" -ne 2 ] || [ ! -s "$1" ] || [ ! -s "$2" ]; then
    printf '%s\n' 'Provide a release engine and a feature-enabled control engine.' >&2
    exit 2
fi

for marker in TECTRUN_FAULT TECTRUN_TEST_CURL; do
    result=0
    LC_ALL=C grep -aFq "$marker" "$1" || result=$?
    if [ "$result" -ne 1 ]; then
        printf '%s\n' "The release engine failed the $marker scan." >&2
        exit 1
    fi
    if ! LC_ALL=C grep -aFq "$marker" "$2"; then
        printf '%s\n' "The fault scan did not reject the $marker control." >&2
        exit 1
    fi
done
