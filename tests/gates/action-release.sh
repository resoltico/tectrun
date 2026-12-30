#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
cd "$(dirname "$0")/../.."

work=$(mktemp -d)
trap 'rm -f -- "$work/gh" "$work/curl" "$work/publisher" "$work/calls"; rmdir -- "$work"' EXIT

cat >"$work/gh" <<'SH'
#!/bin/sh
case "$1 $2" in
    'release verify') printf '%s\n' verify-release >>"$CALLS" ;;
    'release view')
        [ "$3" = v0.4.0 ] || exit 98
        printf '%s\n' measure-release >>"$CALLS"
        printf '%s\n' "$SIZE"
        ;;
    'release verify-asset')
        [ "$3" = v0.4.0 ] && [ -f "$4" ] && cmp -s "$PUBLISHER" "$4" || exit 98
        printf '%s\n' verify-asset >>"$CALLS"
        [ "$ASSET_ATTESTATION" = valid ]
        ;;
    'attestation verify')
        printf '%s\n' verify-provenance >>"$CALLS"
        [ "$ATTESTATION" = valid ]
        ;;
    *) exit 98 ;;
esac
SH

cat >"$work/curl" <<'SH'
#!/bin/sh
set -eu
cap= duration=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --max-filesize) cap=$2; shift ;;
        --max-time) duration=$2; shift ;;
        --output) exit 99 ;;
        *) ;;
    esac
    shift
done
[ "$cap" = "$SIZE" ] && [ "$duration" = 180 ]
printf '%s\n' download >>"$CALLS"
cat -- "$PUBLISHER"
if [ "${EXTRA:-0}" = 1 ]; then printf '!'; fi
SH

cat >"$work/publisher" <<'SH'
#!/bin/sh
[ "$#" -eq 11 ] && [ "$3" = 'profile with spaces.toml' ] || exit 97
printf '%s\n' "$1" >>"$CALLS"
SH
chmod 0755 "$work/gh" "$work/curl"

export PATH="$work:$PATH" CALLS="$work/calls" PUBLISHER="$work/publisher"
export GITHUB_REPOSITORY=example/product TECTRUN_TAG=v0.4.0
export RUNNER_OS=Linux RUNNER_ARCH=ARM64 PRODUCT_PROFILE='profile with spaces.toml'
export PRODUCT_TAG=v1.2.3 PRODUCT_REVISION=0123456789012345678901234567890123456789
export PRODUCT_ARCHIVES=archives BUNDLE_OUTPUT='bundle output'
script=.github/actions/build-release.sh
export SIZE
SIZE=$(wc -c <"$PUBLISHER" | tr -d '[:space:]')
export ASSET_ATTESTATION=valid

if ATTESTATION=invalid bash "$script" build; then
	printf '%s\n' 'The action accepted an unverified publisher.' >&2
	exit 1
fi
[ "$(cat "$CALLS")" = "$(printf '%s\n' verify-release measure-release download verify-asset verify-provenance)" ]

: >"$CALLS"
ATTESTATION=valid bash "$script" build
[ "$(cat "$CALLS")" = "$(printf '%s\n' verify-release measure-release download verify-asset verify-provenance build verify)" ]

: >"$CALLS"
if ATTESTATION=valid ASSET_ATTESTATION=invalid bash "$script" build; then
    printf '%s\n' 'The action accepted a publisher without exact release attestation.' >&2
    exit 1
fi
[ "$(cat "$CALLS")" = "$(printf '%s\n' verify-release measure-release download verify-asset)" ]

: >"$CALLS"
if ATTESTATION=valid EXTRA=1 bash "$script" build; then
    printf '%s\n' 'The action accepted a response longer than its declared size.' >&2
    exit 1
fi
[ "$(cat "$CALLS")" = "$(printf '%s\n' verify-release measure-release download)" ]
