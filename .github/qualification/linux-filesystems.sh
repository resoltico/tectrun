#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
work=$(mktemp -d)
full=$work/full
readonly=$work/readonly
noexec=$work/noexec

privileged() {
	if [ "$(id -u)" -eq 0 ]; then
		"$@"
	else
		sudo "$@"
	fi
}

cleanup() {
	result=$?
	trap - EXIT
	for directory in "$noexec" "$readonly" "$full"; do
		if mountpoint -q "$directory"; then
			if ! privileged umount -- "$directory"; then
				printf 'Could not unmount qualification filesystem: %s\n' "$directory" >&2
				exit 1
			fi
		fi
	done
	rmdir -- "$full" "$work/backing" "$readonly" "$noexec" "$work" || exit 1
	exit "$result"
}
trap cleanup EXIT

mkdir -- "$full" "$work/backing" "$readonly" "$noexec"
privileged mount -t tmpfs -o size=64m,mode=1777,nodev,nosuid tmpfs "$full"
privileged mount --bind "$work/backing" "$readonly"
privileged mount -o remount,bind,ro "$readonly"
privileged mount -t tmpfs -o size=32m,mode=1777,nodev,nosuid,noexec tmpfs "$noexec"

TECTRUN_TEST_FULL_FS_ROOT=$full TECTRUN_TEST_READONLY_FS_ROOT=$readonly \
	python -m tests.engine_qualification --lane model-filesystems
TECTRUN_TEST_BOOT_NOEXEC_DIR=$noexec TECTRUN_TEST_BOOT_SH=dash \
	python -m tests.engine_qualification --lane boot-sh-noexec
