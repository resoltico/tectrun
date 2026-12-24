#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
# Run the stock smoke test with the shell's loader outside the FHS paths.

set -eu
[ "$#" -eq 1 ]
artifacts=$1
root=/isolated-root
test ! -e "$root/lib"
test ! -e "$root/lib64"
case "$(patchelf --print-interpreter "$root/bin/sh")" in
/nix/store/*/lib/ld-linux*) ;;
*) exit 1 ;;
esac

mknod -m 666 "$root/dev/null" c 1 3
mount -t proc -o nosuid,nodev,noexec proc "$root/proc"
trap 'umount "$root/proc"' EXIT

mkdir "$root/artifacts"
cp -R "$artifacts/stock" "$artifacts/tectrun-engine" "$root/artifacts/"
cp /qualification/stock-smoke.sh "$root/"
PATH=/bin /usr/sbin/chroot "$root" /bin/sh /stock-smoke.sh /artifacts gnu
