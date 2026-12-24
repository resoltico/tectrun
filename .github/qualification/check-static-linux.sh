#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
[ "$#" -gt 0 ] || exit 2
for executable; do
	headers=$(readelf --wide --program-headers "$executable") || exit 2
	case "$headers" in
	*INTERP*)
		printf 'Linux executable has a dynamic interpreter: %s\n' "$executable" >&2
		exit 1
		;;
	esac
done
