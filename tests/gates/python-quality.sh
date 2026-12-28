#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
cd "$(dirname "$0")/../.."

ruff=$1
ty=$2
set -- tests/engine_qualification.py tests/inventory.py tests/policy.py \
	tests/qualification_checks.py tests/test_inventory.py tests/test_qualification_checks.py \
	tests/tectrun_fixture.py tests/bootstrap tests/e2e tests/model tests/tools.py tests/test_tools.py \
	tests/stock_fixtures.py tests/release_build.py tests/release_publish.py tests/release_qualification.py tests/release_smoke.py \
	tests/test_release_build.py tests/test_release_qualification.py
"$ruff" check "$@"
"$ruff" format --check "$@"
"$ty" check --error all "$@"

if diagnostic=$(printf '%s\n' 'print(undefined_value)' |
	"$ruff" check --stdin-filename tests/test_inventory.py - 2>&1); then
	printf '%s\n' 'Ruff accepted the undefined name control.' >&2
	exit 1
fi
case "$diagnostic" in *F821*) ;; *)
	printf '%s\n' "$diagnostic" >&2; exit 1
	;;
esac

if printf '%s\n' 'values=[ 1,2]' |
	"$ruff" format --check --stdin-filename tests/test_inventory.py -; then
	printf '%s\n' 'Ruff accepted the unformatted control.' >&2
	exit 1
fi

temporary=$(mktemp -d)
trap 'rm -- "$temporary/broken.py"; rmdir -- "$temporary"' EXIT
cp tests/gates/type-broken.py.txt "$temporary/broken.py"
result=0
diagnostic=$("$ty" check --python-version 3.15 --error all "$temporary/broken.py" 2>&1) || result=$?
case "$result:$diagnostic" in
1:*'extra'*'Observation'* | 1:*'Observation'*'extra'*) ;;
*)
	printf '%s\n' "$diagnostic" >&2; exit 1
	;;
esac
