// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

#[path = "src/release_metadata.rs"]
mod release_metadata;

use std::{
    env, fs,
    io::{self, Read},
    path::PathBuf,
};

const MANIFEST: &str = "TECTRUN_BUILDER_RELEASE_JSON";

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-env-changed={MANIFEST}");
    let bytes = match env::var_os(MANIFEST) {
        Some(value) => {
            let path = PathBuf::from(value);
            let name = path
                .to_str()
                .filter(|name| !name.contains(['\n', '\r']))
                .filter(|_| path.is_absolute())
                .ok_or_else(|| {
                    io::Error::other(
                        "TECTRUN_BUILDER_RELEASE_JSON must name an absolute UTF-8 path.",
                    )
                })?;
            println!("cargo::rerun-if-changed={name}");
            let mut reader = fs::File::open(&path)?.take(release_metadata::MAX_BYTES as u64 + 1);
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            release_metadata::parse(&bytes).map_err(|error| {
                io::Error::other(format!("Invalid publisher release metadata: {error:?}"))
            })?;
            bytes
        }
        None => Vec::new(),
    };
    let directory =
        env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("Cargo did not supply OUT_DIR."))?;
    fs::write(PathBuf::from(directory).join("release.json"), bytes)
}
