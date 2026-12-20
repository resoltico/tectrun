#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu

mode=${1:?pass prepare, smoke, or missing-cmp}
fixtures=${2:?pass an absolute fixture directory}

if [ "$mode" = prepare ]; then
    revision=${3:?pass the reviewed Tectrun Git revision}
    profile=examples/minimal-unix.toml
    payload=$(mktemp -d)
    trap 'rm -rf "$payload"' EXIT
    for version in 1.2.3 1.2.4; do
        bundle="$fixtures/$version"
        python -m tectrun build --profile "$profile" --tag "v$version" --product-revision "$revision" --output "$bundle"
        python -m tectrun verify --profile "$profile" --tag "v$version" --product-revision "$revision" --output "$bundle"
        printf '#!/bin/sh\nprintf "%%s\\n" "test-tile %s"\n' "$version" >"$payload/test-tile"
        asset=test-tile-linux-aarch64.tar.gz
        tar --format ustar -czf "$bundle/$asset" -C "$payload" test-tile
        (cd "$bundle" && sha256sum "$asset" >checksums.txt)
    done
    exit
fi

HOME=$(mktemp -d)
export HOME
trap 'rm -rf "$HOME"' EXIT
export SHELL=/bin/sh
export TMPDIR="$HOME"
export TEST_TILE_INSTALL_DIR="$HOME/bin"
printf '# Original profile without a final newline' >"$HOME/.profile"
original_profile_digest=$(sha256sum <"$HOME/.profile")

check_profile_bytes() {
    profile_digest=$(sha256sum <"$HOME/.profile")
    if [ "$profile_digest" != "$original_profile_digest" ]; then
        printf '%s\n' 'Startup file bytes changed.' >&2
        exit 1
    fi
}

if [ "$mode" = missing-cmp ]; then
    if command -v cmp >/dev/null 2>&1; then
        printf '%s\n' 'The stock-image control needs a host without cmp.' >&2
        exit 1
    fi
    if TEST_TILE_DOWNLOAD_BASE="$HOME/absent" sh "$fixtures/1.2.3/install.sh" >"$HOME/log" 2>&1; then
        printf '%s\n' 'Install unexpectedly succeeded without cmp.' >&2
        exit 1
    fi
    cat "$HOME/log"
    grep -Fq 'Required command is missing: cmp.' "$HOME/log"
    [ ! -e "$HOME/bin" ]
    check_profile_bytes
    printf '%s\n' 'Stock image refused missing cmp before acquisition.'
    printf 'Linux userland qualification complete (%s).\n' "$mode"
    exit
fi

[ "$mode" = smoke ]
for version in 1.2.3 1.2.4; do
    TEST_TILE_DOWNLOAD_BASE="$fixtures/$version" sh "$fixtures/$version/install.sh"
    if ! /bin/sh -c '. "$HOME/.profile" && [ "$(command -v test-tile)" = "$HOME/bin/test-tile" ]'; then
        printf 'Startup PATH did not select test-tile after %s.\n' "$version" >&2
        exit 1
    fi
    [ "$("$HOME/bin/test-tile" --version)" = "test-tile $version" ]
done
grep -Fq 'Tectrun:' "$HOME/.profile"
TEST_TILE_DOWNLOAD_BASE="$HOME/absent" sh "$fixtures/1.2.4/install.sh" --uninstall
[ ! -e "$HOME/bin/test-tile" ]
[ ! -e "$HOME/bin/.test-tile-install" ]
check_profile_bytes
printf '%s\n' 'Install, update, PATH restoration and offline uninstall passed.'
printf 'Linux userland qualification complete (%s).\n' "$mode"
