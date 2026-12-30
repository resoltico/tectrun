#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
url=''
for argument do url=$argument; done
base='https://github.com/example/fixture-grid/releases'
case "$url" in
    "$base/latest")
        printf 'HTTP/1.1 302 Found\r\nLocation: %s/tag/v1.2.4\r\n\r\n' "$base"
        exit 0
        ;;
    "$base/download/v1.2.3/"*) bundle=$TECTRUN_MODEL_OLDER_BUNDLE ;;
    "$base/download/v1.2.4/"*) bundle=$TECTRUN_MODEL_NEWER_BUNDLE ;;
    *) exit 22 ;;
esac
asset=${url##*/}
case "$asset" in
    release-plan.json | tectrun-engine-*) exec cat "$bundle/$asset" ;;
    *) exit 22 ;;
esac
