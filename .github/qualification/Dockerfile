# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis

FROM rust:1.100.1-alpine@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32 AS rust
FROM debian:13-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS debian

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
