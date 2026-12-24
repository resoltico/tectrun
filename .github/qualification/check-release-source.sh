#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -euo pipefail

if [[ "$GITHUB_REF" != "refs/tags/$GITHUB_REF_NAME" ]]; then
	printf '%s\n' 'Run release qualification on an existing version tag.' >&2
	exit 1
fi
tagged_sha=$(git rev-parse --verify "$GITHUB_REF^{commit}")
checkout_sha=$(git rev-parse --verify HEAD)
if [[ "$tagged_sha" != "$GITHUB_SHA" || "$GITHUB_WORKFLOW_SHA" != "$GITHUB_SHA" ||
	"$checkout_sha" != "$GITHUB_SHA" ]]; then
	printf '%s\n' 'The tag, checkout, and workflow must identify the same commit.' >&2
	exit 1
fi
if ! git merge-base --is-ancestor "$tagged_sha" "refs/remotes/origin/$DEFAULT_BRANCH"; then
	printf '%s\n' 'The tag commit must be in the history of the default branch.' >&2
	exit 1
fi
