#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
bundle=$1
shellcheck=$2
shfmt=$3
fixtures=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

for script in install.sh quick-install.sh; do
    "$shellcheck" --shell=sh "$bundle/$script"
    "$shfmt" -ln posix -i 4 -ci -d "$bundle/$script"
done

if diagnostic=$("$shellcheck" --shell=sh "$fixtures/bootstrap-broken.sh" 2>&1); then
    printf '%s\n' 'ShellCheck accepted the unquoted argv control.' >&2
    exit 1
fi
case "$diagnostic" in
    *SC2048*) ;;
    *)
        printf '%s\n' "$diagnostic" >&2; exit 1
        ;;
esac

if difference=$("$shfmt" -ln posix -i 4 -ci -d "$fixtures/bootstrap-unformatted.sh" 2>&1); then
    printf '%s\n' 'shfmt accepted the unformatted launcher control.' >&2
    exit 1
fi
case "$difference" in
    'diff '*) ;;
    *)
        printf '%s\n' "$difference" >&2; exit 1
        ;;
esac
