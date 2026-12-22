#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -euo pipefail
export LC_ALL=C
export GH_HOST=github.com

repository=resoltico/tectrun
if [[ "${1-}" == check-immutable ]]; then
	if ! enabled=$(gh api "repos/${GITHUB_REPOSITORY}/immutable-releases" --jq .enabled) ||
		[[ "$enabled" != true ]]; then
		printf '%s\n' "Could not confirm immutable releases for ${GITHUB_REPOSITORY}." >&2
		exit 1
	fi
	exit 0
fi

if [[ "${1-}" != build || "${TECTRUN_TAG-}" != v[0-9]* || "${TECTRUN_TAG#v}" == *[!0-9.]* ]]; then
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
curl -q --proto '=https' --proto-redir '=https' --tlsv1.2 --fail --silent --show-error \
	--location --max-redirs 5 --output "$builder" \
	"https://github.com/$repository/releases/download/$TECTRUN_TAG/$asset"
gh attestation verify "$builder" --repo "$repository" \
	--signer-workflow "$repository/.github/workflows/release-qualification.yml" \
	--source-ref "refs/tags/$TECTRUN_TAG" --deny-self-hosted-runners
chmod 0755 "$builder"

arguments=(--profile "$PRODUCT_PROFILE" --tag "$PRODUCT_TAG" --product-revision "$PRODUCT_REVISION"
	--archives "$PRODUCT_ARCHIVES" --output "$BUNDLE_OUTPUT")
"$builder" build "${arguments[@]}"
"$builder" verify "${arguments[@]}"
