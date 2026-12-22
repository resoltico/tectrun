// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

#![no_std]

pub fn filesystem_access() -> std::io::Result<()> {
    std::fs::create_dir("rejected")
}
