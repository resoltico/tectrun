// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use serde::Deserialize;
use tectrun_core::archive::{ArchiveError, ArchiveMembers, MemberKind, Names};

#[derive(Deserialize)]
struct Cases {
    #[serde(rename = "case")]
    rows: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    id: String,
    required: Vec<String>,
    members: Vec<Member>,
    #[serde(default)]
    windows: bool,
    #[serde(default)]
    case_insensitive: bool,
    finish: Option<String>,
}

#[derive(Deserialize)]
struct Member {
    path: String,
    kind: Option<String>,
    #[serde(default)]
    bytes: u64,
    selected: Option<usize>,
    error: Option<String>,
}

fn error(name: &str) -> ArchiveError {
    match name {
        "unsafe-path" => ArchiveError::UnsafePath,
        "unsupported-kind" => ArchiveError::UnsupportedKind,
        "empty-required" => ArchiveError::EmptyRequired,
        "duplicate" => ArchiveError::Duplicate,
        "missing-required" => ArchiveError::MissingRequired,
        unexpected => panic!("Unknown archive fixture error {unexpected:?}."),
    }
}

#[test]
fn observes_only_the_exact_required_files() -> Result<(), toml::de::Error> {
    let cases: Cases = toml::from_str(include_str!("../../../tests/cases/archive.toml"))?;
    for row in cases.rows {
        let names = match (row.windows, row.case_insensitive) {
            (true, _) => Names::Windows,
            (false, true) => Names::InsensitiveUnix,
            (false, false) => Names::SensitiveUnix,
        };
        let mut archive = ArchiveMembers::new(row.required.iter().map(String::as_bytes), names);
        let mut rejected = false;
        for member in row.members {
            let kind = match member.kind.as_deref() {
                None => MemberKind::File,
                Some("directory") => MemberKind::Directory,
                Some("link") => MemberKind::Other,
                Some(other) => panic!("Unknown archive fixture member kind {other:?}."),
            };
            let expected = member
                .error
                .as_deref()
                .map_or_else(|| Ok(member.selected), |name| Err(error(name)));
            assert_eq!(
                archive.observe(member.path.as_bytes(), kind, member.bytes),
                expected,
                "{}: {}",
                row.id,
                member.path
            );
            rejected |= expected.is_err();
        }
        if !rejected {
            assert_eq!(
                archive.finish(),
                row.finish
                    .as_deref()
                    .map_or(Ok(()), |name| Err(error(name))),
                "{}",
                row.id
            );
        }
    }
    Ok(())
}
