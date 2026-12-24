// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

pub fn direct_file_access() -> std::io::Result<std::fs::File> {
    std::fs::File::open("unowned")
}

pub fn direct_clock_access() -> std::time::SystemTime {
    std::time::SystemTime::now()
}
