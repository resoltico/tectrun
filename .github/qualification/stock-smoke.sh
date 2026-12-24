#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
# Run in a pristine distribution image against pre-published local fixtures.

set -eu
[ "$#" -eq 2 ]
artifacts=$1
libc=$2
case "$libc" in
gnu) other=musl ;;
musl) other=gnu ;;
*) exit 2 ;;
esac
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir -- "$work/home" "$work/empty-path"
export HOME="$work/home" TECTRUN_LANG=en LC_ALL=C
export FIXTURE_GRID_DOWNLOAD_BASE="$artifacts/stock/$libc/mirror"
target=$work/bin
record=$target/.fixture-grid-install

/bin/sh "$FIXTURE_GRID_DOWNLOAD_BASE/install.sh" --install-dir "$target" --no-modify-path
[ "$("$target/fixture-grid" --version </dev/null)" = 'fixture-grid 1.2.3' ]
[ "$(cat "$record/legal/LICENSE")" = 'Synthetic fixture license 1.2.3.' ]
[ -x "$record/engine/tectrun-engine" ]
[ ! -e "$record/journal" ]

FIXTURE_GRID_DOWNLOAD_BASE=$work/absent PATH=$work/empty-path \
	"$record/engine/tectrun-engine" uninstall --install-dir "$target"
[ ! -e "$target/fixture-grid" ]
[ ! -e "$record" ]
[ -f "$target/.fixture-grid-install.lock" ]

if FIXTURE_GRID_DOWNLOAD_BASE=$work/absent \
	"$artifacts/tectrun-engine" --plan-file "$artifacts/stock/$other/release.plan" \
	--install-dir "$work/incompatible" --no-modify-path >"$work/out" 2>"$work/err"; then
	printf '%s\n' 'The installer accepted an archive for the wrong Linux libc.' >&2
	exit 1
fi
[ ! -s "$work/out" ]
[ ! -e "$work/incompatible" ]
case $(cat "$work/err") in
*"No release target for"*) ;;
*)
	cat "$work/err" >&2; exit 1
	;;
esac
