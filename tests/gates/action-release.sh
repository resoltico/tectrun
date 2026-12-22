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
    'api repos/example/product/immutable-releases') printf '%s\n' "$IMMUTABLE" ;;
    'release verify') printf '%s\n' verify-release >>"$CALLS" ;;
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
while [ "$#" -gt 0 ]; do
    case "$1" in
        --output) cp -- "$PUBLISHER" "$2"; exit ;;
        *) shift ;;
    esac
done
exit 99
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

IMMUTABLE=true bash "$script" check-immutable
if IMMUTABLE=false bash "$script" check-immutable; then
	printf '%s\n' 'The immutable-release check accepted a mutable repository.' >&2
	exit 1
fi

if ATTESTATION=invalid bash "$script" build; then
	printf '%s\n' 'The action accepted an unverified publisher.' >&2
	exit 1
fi
[ "$(cat "$CALLS")" = "$(printf '%s\n' verify-release verify-provenance)" ]

: >"$CALLS"
ATTESTATION=valid bash "$script" build
[ "$(cat "$CALLS")" = "$(printf '%s\n' verify-release verify-provenance build verify)" ]
