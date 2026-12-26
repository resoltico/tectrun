// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use proptest::prelude::*;
use serde::Deserialize;
use std::collections::BTreeMap;
use tectrun_core::grammar::{
    GrammarError, MAX_PROFILE_BYTES, ProbeOutput, Revision, Sha256, Version, classify_probe_output,
    is_windows_reserved, normalize_display, normalize_windows_folder, validate_basename,
    validate_command, validate_environment_prefix, validate_product_id,
};

#[derive(Deserialize)]
struct Cases {
    probe: Vec<ProbeCase>,
    #[serde(flatten)]
    grammar: BTreeMap<String, GrammarCase>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrammarCase {
    accept: Vec<String>,
    reject: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProbeCase {
    windows: bool,
    reply: String,
    valid: bool,
}

fn cases() -> Result<Cases, toml::de::Error> {
    toml::from_str(include_str!("../../../tests/cases/grammar.toml"))
}

#[test]
fn grammar_cases() -> Result<(), toml::de::Error> {
    type Rule = (&'static str, fn(&str) -> bool);
    let cases = cases()?.grammar;
    let accepts: [Rule; 8] = [
        ("product_id", |s| validate_product_id(s).is_ok()),
        ("command", |s| validate_command(s).is_ok()),
        ("environment_prefix", |s| {
            validate_environment_prefix(s).is_ok()
        }),
        ("basename", |s| validate_basename(s).is_ok()),
        ("windows_reserved", is_windows_reserved),
        ("version", |s| s.parse::<Version>().is_ok()),
        ("revision", |s| s.parse::<Revision>().is_ok()),
        ("display", |s| normalize_display(s).is_ok()),
    ];
    assert_eq!(cases.len(), accepts.len());
    for (rule, validate) in accepts {
        let row = &cases[rule];
        assert!(!row.accept.is_empty() && !row.reject.is_empty(), "{rule}");
        for (values, expected) in [(&row.accept, true), (&row.reject, false)] {
            for value in values {
                assert_eq!(validate(value), expected, "{rule} {value:?}");
            }
        }
    }
    Ok(())
}

#[test]
fn version_tag_basename_and_display_boundaries() {
    assert_eq!(
        Version::parse_tag("v3.0.4").map(|v| v.to_string()),
        Ok("3.0.4".into())
    );
    assert!(Version::parse_tag("3.0.4").is_err());
    assert!(validate_basename(&"a".repeat(120)).is_ok());
    assert!(validate_basename(&"a".repeat(121)).is_err());
    assert!(normalize_display(&"é".repeat(120)).is_ok());
    assert!(normalize_display(&"é".repeat(121)).is_err());
    assert_eq!(normalize_display("cafe\u{301}"), Ok("café".into()));
}

#[test]
fn profile_document_limit_is_64_kib() {
    assert_eq!(MAX_PROFILE_BYTES, 65_536);
}

#[test]
fn revision_and_digest_preserve_the_validated_text() {
    let revision = "0123456789abcdef0123456789abcdef01234567";
    let Ok(value) = revision.parse::<Revision>() else {
        panic!("valid revision fixture");
    };
    assert_eq!(value.as_str(), revision);
    let digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let Ok(value) = digest.parse::<Sha256>() else {
        panic!("valid digest fixture");
    };
    assert_eq!(value.as_str(), digest);
    assert_eq!(
        "a".repeat(63).parse::<Sha256>(),
        Err(GrammarError::InvalidDigest)
    );
    assert_eq!(
        "A".repeat(64).parse::<Sha256>(),
        Err(GrammarError::InvalidDigest)
    );
}

#[test]
fn windows_folder_normalizes_display_and_refuses_path_metacharacters() {
    assert_eq!(
        normalize_windows_folder("Cafe\u{301} Tool"),
        Ok("Café Tool".into())
    );
    for folder in [".", "..", "Path;Tool", "Tool%"] {
        assert_eq!(
            normalize_windows_folder(folder),
            Err(GrammarError::InvalidToken)
        );
    }
}

proptest! {
    #[test]
    fn version_round_trips(major in 0..1_000_000_000_u32, minor in 0..1_000_000_000_u32, patch in 0..1_000_000_000_u32) {
        let wire = format!("{major}.{minor}.{patch}");
        prop_assert_eq!(wire.parse::<Version>().map(|v| v.to_string()), Ok(wire));
        let padded = format!("{major}.0{minor}.{patch}");
        prop_assert!(padded.parse::<Version>().is_err());
    }
}

#[test]
fn probe_output_cases() -> Result<(), toml::de::Error> {
    let Ok(version) = "1.2.3".parse() else {
        panic!("valid probe fixture version")
    };
    let rows = cases()?.probe;
    assert!(!rows.is_empty());
    for ProbeCase {
        windows,
        reply,
        valid,
    } in rows
    {
        let expected = if valid {
            ProbeOutput::Expected
        } else {
            ProbeOutput::Unexpected
        };
        assert_eq!(
            classify_probe_output("tectrun", version, reply.as_bytes(), windows),
            expected,
            "{reply:?} with Windows setting {windows}"
        );
    }
    Ok(())
}
