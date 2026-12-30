# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

FROM rust:1.100.1-alpine@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32 AS rust
FROM debian:13-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS debian
FROM alpine:3.25.1@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e AS alpine
FROM ghcr.io/void-linux/void-musl:20261201r1@sha256:2d5597a19461c59b9ae40e1d76c3ffaefa71248ab33c8bfba17a0d9b69e680e2 AS void-musl
FROM fedora:45@sha256:a7d72ba2745b100a3351087472e5ee7b2450af7cf331e7673007e3817612839c AS fedora
FROM ubuntu:26.04@sha256:a8417def3fc37c2d8cf513fe69ef871d415a45a27847779fae461c5047710edd AS ubuntu
FROM amazonlinux:2023@sha256:420626b3a88df1e5f87b9edb925aabe5ba35d1637b7ada340221f84895b61586 AS amazon
FROM python:3.15.3-alpine@sha256:13776e2caf0d34b5e76aedb7cec8682d4912b694e2cfda15ec7391124c1d211b AS python
FROM python:3.15.3-slim-trixie@sha256:0f67aa500f18586fe4e9bb124c4431661e28e5254fddab76027fc8b8fc751b8a AS python-debian

FROM python AS python-shells
RUN apk add --no-cache curl=8.24.0-r0 mksh=59c-r4

FROM alpine AS alpine-gcompat
RUN apk add --no-cache gcompat=1.1.0-r5 \
    && test -e "/lib/ld-musl-$(uname -m).so.1" \
    && case "$(apk --print-arch)" in \
        aarch64) test -e /lib/ld-linux-aarch64.so.1 ;; \
        x86_64) test -e /lib64/ld-linux-x86-64.so.2 ;; \
        *) exit 1 ;; \
    esac

FROM debian AS nix-like
RUN apt-get update \
    && apt-get install -y --no-install-recommends busybox-static=1:1.37.0-6+b9 patchelf=0.18.0-1.4 \
    && apt-get clean
RUN set -eu; \
    root=/isolated-root; \
    library=/nix/store/qualification-glibc/lib; \
    loader="$(patchelf --print-interpreter /bin/sh)"; \
    libc="$(ldd /bin/sh | awk '$1 == "libc.so.6" { print $3 }')"; \
    mkdir -p "$root/bin" "$root/tmp" "$root/dev" "$root/proc" "$root$library"; \
    cp -L "$loader" "$libc" "$root$library/"; \
    cp -L /bin/sh "$root/bin/sh"; \
    patchelf --set-interpreter "$library/${loader##*/}" --set-rpath "$library" "$root/bin/sh"; \
    cp /bin/busybox "$root/bin/"; \
    for applet in uname mktemp mkdir rm rmdir cat cp chmod head wc sha256sum; do \
        ln -s busybox "$root/bin/$applet"; \
    done

FROM debian AS lazyfs
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates cmake fuse3 g++ git libfuse3-dev make pkg-config \
    && apt-get clean
WORKDIR /opt/lazyfs
RUN git init \
    && git fetch --depth 1 https://github.com/dsrhaslab/lazyfs.git 3edad01aa936b81fed9bd64e47e725fc5ef6c977 \
    && git checkout --detach FETCH_HEAD
RUN git init /opt/toml11 \
    && git -C /opt/toml11 fetch --depth 1 https://github.com/ToruNiina/toml11.git dcfe39a783a94e8d52c885e5883a6fbb21529019 \
    && git -C /opt/toml11 checkout --detach FETCH_HEAD \
    && git init libs/libpcache/build/_deps/spdlog-src \
    && git -C libs/libpcache/build/_deps/spdlog-src fetch --depth 1 https://github.com/gabime/spdlog.git 76fb40d95455f249bd70824ecfcae7a8f0930fa3 \
    && git -C libs/libpcache/build/_deps/spdlog-src checkout --detach FETCH_HEAD
RUN cmake -S libs/libpcache -B libs/libpcache/build \
        -DCMAKE_BUILD_TYPE=Release -DFETCHCONTENT_SOURCE_DIR_TOML=/opt/toml11 \
        -DFETCHCONTENT_SOURCE_DIR_SPDLOG=/opt/lazyfs/libs/libpcache/build/_deps/spdlog-src \
    && cmake --build libs/libpcache/build --parallel 2 \
    && cmake -S lazyfs -B lazyfs/build -DCMAKE_BUILD_TYPE=Release -DLAZYFS_BUILD_TESTS=OFF \
    && cmake --build lazyfs/build --parallel 2
ENV LD_LIBRARY_PATH=/opt/lazyfs/libs/libpcache/build

FROM lazyfs AS lazyfs-matrix
COPY --from=python-debian /usr/local/ /usr/local/
# Directory sync: https://github.com/dsrhaslab/lazyfs/pull/23
# No-replace flag rejection: https://github.com/dsrhaslab/lazyfs/blob/3edad01aa936b81fed9bd64e47e725fc5ef6c977/lazyfs/src/lazyfs.cpp#L1680
# When updating the pin, run the full LazyFS matrix without this patch. Remove
# it once the no-replace and sync controls and all journal cuts pass.
COPY .github/qualification/lazyfs-qualification.patch /tmp/lazyfs-qualification.patch
RUN git apply --check /tmp/lazyfs-qualification.patch \
    && git apply /tmp/lazyfs-qualification.patch \
    && cmake --build lazyfs/build --parallel 2
