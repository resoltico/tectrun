#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -euo pipefail
export LC_ALL=C
export GH_HOST=github.com

repository=resoltico/tectrun
if [[ "${1-}" != build || ! "${TECTRUN_TAG-}" =~ ^v(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$ ]]; then
	printf '%s\n' 'Provide a published Tectrun version tag.' >&2
	exit 2
fi
case "$RUNNER_OS" in
Linux) system=linux extension= ;;
macOS) system=macos extension= ;;
Windows) system=windows extension=.exe ;;
*)
	printf '%s\n' 'Tectrun does not support this runner operating system.' >&2
	exit 1
	;;
esac
case "$RUNNER_ARCH" in
X64) architecture=x86_64 ;;
ARM64) architecture=aarch64 ;;
*)
	printf '%s\n' 'Tectrun does not support this runner architecture.' >&2
	exit 1
	;;
esac
asset="tectrun-${TECTRUN_TAG#v}-$system-$architecture$extension"
scratch=$(mktemp -d)
builder="$scratch/$asset"
cleanup() {
	if [[ -e "$builder" ]]; then rm -- "$builder"; fi
	rmdir -- "$scratch"
}
trap cleanup EXIT

gh release verify "$TECTRUN_TAG" --repo "$repository"
size=$(gh release view "$TECTRUN_TAG" --repo "$repository" --json assets \
	--jq ".assets | map(select(.name == \"$asset\")) | if length == 1 then .[0].size else empty end")
if [[ ! "$size" =~ ^[1-9][0-9]{0,7}$ ]] || ((size > 16 * 1024 * 1024)); then
	printf '%s\n' 'The publisher has missing or oversized release metadata.' >&2
	exit 1
fi
# The pipe bounds staged output even if an older curl cannot enforce
# --max-filesize on a response with no declared length.
curl -q --globoff --proto '=https' --proto-redir '=https' --tlsv1.2 --fail --silent --show-error \
	--connect-timeout 20 --max-time 180 --location --max-redirs 5 --max-filesize "$size" \
	-- "https://github.com/$repository/releases/download/$TECTRUN_TAG/$asset" |
	head -c "$((size + 1))" >"$builder"
if [ "$(wc -c <"$builder")" -ne "$size" ]; then
	printf '%s\n' 'The publisher does not match the published byte count.' >&2
	exit 1
fi
gh release verify-asset "$TECTRUN_TAG" "$builder" --repo "$repository"
gh attestation verify "$builder" --repo "$repository" \
	--signer-workflow "$repository/.github/workflows/release-qualification.yml" \
	--source-ref "refs/tags/$TECTRUN_TAG" --deny-self-hosted-runners
chmod 0755 "$builder"

arguments=(--profile "$PRODUCT_PROFILE" --tag "$PRODUCT_TAG" --product-revision "$PRODUCT_REVISION"
	--archives "$PRODUCT_ARCHIVES" --output "$BUNDLE_OUTPUT")
"$builder" build "${arguments[@]}"
"$builder" verify "${arguments[@]}"
