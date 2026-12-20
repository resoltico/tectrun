#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
set -euo pipefail

interpreter=${1:?pass the runtime shell to qualify}
python=${2:-python3}
report=$(mktemp)
trap 'rm -f "$report"' EXIT
"$python" -m tests.qualify --posix "$interpreter" | tee "$report"
grep -Eq '^POSIX qualification complete \([1-9][0-9]* cases\)$' "$report" ||
    {
        printf '%s\n' 'POSIX corpus did not report completion.' >&2; exit 1
    }
