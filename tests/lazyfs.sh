#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

set -eu
test_name=transaction::lazyfs_tests::lazyfs_drops_unsynced_journal_data_and_preserves_a_durable_frame
if [ "$1" != --matrix ]; then
	test_listing=$("$1" --list --exact "$test_name")
	case "$test_listing" in
	"$test_name: test"*) ;;
	*)
		printf '%s\n' 'The supplied executable is missing the LazyFS qualification test.' >&2
		exit 1
		;;
	esac
fi

work=$(mktemp -d)
mount="$work/mount"
backing="$work/backing"
process=
clean_mount() {
	if mountpoint -q "$mount"; then
		fusermount3 -u "$mount" || return
	fi
	if [ -n "$process" ]; then
		kill "$process" 2>/dev/null || :
		wait "$process" 2>/dev/null || :
	fi
	find "$work" -depth -delete
}
trap clean_mount EXIT
mkdir -- "$mount" "$backing"
cat >"$work/config.toml" <<EOF
[faults]
fifo_path="$work/faults"
fifo_path_completed="$work/completed"
[cache]
apply_eviction=false
[cache.simple]
custom_size="0.05gb"
blocks_per_page=1
[filesystem]
log_all_operations=false
logfile=""
EOF

/opt/lazyfs/lazyfs/build/lazyfs "$mount" --config-path "$work/config.toml" \
	-o modules=subdir -o "subdir=$backing" -f >"$work/log" 2>&1 &
process=$!
if ! timeout 15 sh -c '
    while kill -0 "$1" 2>/dev/null; do
        if [ -p "$2/faults" ] && [ -p "$2/completed" ] && mountpoint -q "$3"; then
            exit 0
        fi
        sleep .05
    done
    exit 1
' sh "$process" "$work" "$mount"; then
	cat "$work/log" >&2
	exit 1
fi

export TECTRUN_LAZYFS_MOUNT="$mount" TECTRUN_LAZYFS_BACKING="$backing"
export TECTRUN_LAZYFS_FAULTS="$work/faults" TECTRUN_LAZYFS_COMPLETED="$work/completed"
if [ "$1" = --matrix ]; then
	python -m tests.model.lazyfs
else
	"$1" --exact "$test_name" --nocapture
fi
