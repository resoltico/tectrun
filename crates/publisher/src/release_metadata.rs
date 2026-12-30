// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Build-time manifest of the six engines belonging to one Tectrun release.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tectrun_core::{
    grammar::{Revision, Sha256, Version},
    profile::{MAX_ENGINE_BYTES, Platform},
};

const FORMAT: &str = "tectrun-engine-digests-2";
pub const MAX_BYTES: usize = 4096;

// Declared in sorted-key order; the BTreeMap sorts engine basenames.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub engines: BTreeMap<String, Engine>,
    format: String,
    pub revision: String,
    pub version: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    TooLarge,
    Malformed,
    Noncanonical,
    Unsupported,
    Version,
    Revision,
    Engines,
    Digest,
    Size,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Engine {
    pub sha256: String,
    pub size: u64,
}

pub fn parse(bytes: &[u8]) -> Result<Release, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    let release: Release = serde_json::from_slice(bytes).map_err(|_| Error::Malformed)?;
    if release.format != FORMAT {
        return Err(Error::Unsupported);
    }
    let version = release
        .version
        .parse::<Version>()
        .map_err(|_| Error::Version)?;
    release
        .revision
        .parse::<Revision>()
        .map_err(|_| Error::Revision)?;
    if release.revision.bytes().all(|byte| byte == b'0') {
        return Err(Error::Revision);
    }
    if release.engines.len() != Platform::ALL.len() {
        return Err(Error::Engines);
    }
    for platform in Platform::ALL {
        let name = platform.engine_asset(version);
        let engine = release.engines.get(&name).ok_or(Error::Engines)?;
        engine.sha256.parse::<Sha256>().map_err(|_| Error::Digest)?;
        if !(1..=MAX_ENGINE_BYTES).contains(&engine.size) {
            return Err(Error::Size);
        }
    }
    let mut canonical = serde_json::to_vec(&release).map_err(|_| Error::Malformed)?;
    canonical.push(b'\n');
    if canonical != bytes {
        return Err(Error::Noncanonical);
    }
    Ok(release)
}

#[cfg(test)]
mod tests {
    use super::{Error, parse};

    const RELEASE: &[u8] = include_bytes!("../../../tests/cases/publisher/engines.json");

    #[test]
    fn release_requires_all_six_canonical_names_and_a_real_revision() {
        let Ok(release) = parse(RELEASE) else {
            panic!("the release manifest is canonical")
        };
        assert_eq!(release.engines.len(), 6);
        assert_eq!(release.version, "0.4.0");
        let Ok(fixture) = std::str::from_utf8(RELEASE) else {
            panic!("fixture is UTF-8")
        };
        let incorrect = fixture.replacen(
            "tectrun-engine-0.4.0-linux-aarch64",
            "tectrun-engine-0.4.0-linux-i686",
            1,
        );
        assert!(matches!(parse(incorrect.as_bytes()), Err(Error::Engines)));
        let zero = fixture.replace(&release.revision, &"0".repeat(40));
        assert!(matches!(parse(zero.as_bytes()), Err(Error::Revision)));
        let reformatted = fixture.replacen('{', "{ ", 1);
        assert!(matches!(
            parse(reformatted.as_bytes()),
            Err(Error::Noncanonical)
        ));
    }
}
