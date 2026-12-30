// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

#[path = "../publisher/src/release_metadata.rs"]
mod release_metadata;

use std::{
    env, fs,
    io::{self, Read},
    path::PathBuf,
};

const MANIFEST: &str = "TECTRUN_BUILDER_RELEASE_JSON";

fn main() -> io::Result<()> {
    const VERSION_FILE: &str = "../../VERSION";
    println!("cargo::rerun-if-changed={VERSION_FILE}");
    let version = fs::read_to_string(VERSION_FILE)?;
    let version = version.strip_suffix('\n').unwrap_or(&version);
    version
        .parse::<tectrun_core::grammar::Version>()
        .map_err(|error| io::Error::other(format!("Invalid VERSION: {error:?}")))?;
    println!("cargo::rustc-env=TECTRUN_VERSION={version}");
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
            let release = release_metadata::parse(&bytes).map_err(|error| {
                io::Error::other(format!("Invalid publisher release metadata: {error:?}"))
            })?;
            if release.version != version {
                return Err(io::Error::other(
                    "Publisher release metadata differs from VERSION.",
                ));
            }
            bytes
        }
        None => Vec::new(),
    };
    let directory =
        env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("Cargo did not supply OUT_DIR."))?;
    fs::write(PathBuf::from(directory).join("release.json"), bytes)
}
