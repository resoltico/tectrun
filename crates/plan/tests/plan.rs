// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use proptest::prelude::*;
use tectrun_core::{
    language::Language,
    profile::{
        Arch, EngineAsset, Libc, Os, Plan, PlanTarget, Platform, Product, ProfileError, Repository,
        Target, TargetKey,
    },
};
use tectrun_plan::{
    BootstrapKind, Error, MAX_BOOTSTRAP_BYTES, MAX_PLAN_ENVELOPE_BYTES, MAX_PLAN_JSON_BYTES,
    decode_envelope, decode_json, embedding_line, encode_envelope, encode_json,
    extract_bootstrap_plan,
};

const GOLDEN: &str = include_str!("../../../tests/cases/plans/release.json");

fn parse<T: std::str::FromStr>(text: &str) -> T
where
    T::Err: std::fmt::Debug,
{
    let result = text.parse();
    let Ok(value) = result else {
        panic!("invalid fixture value {text:?}")
    };
    value
}

fn fixture() -> Plan {
    use Arch::{Aarch64, X86_64};
    use Os::{Linux, Macos, Windows};

    Plan {
        engines: [
            (Macos, X86_64),
            (Macos, Aarch64),
            (Linux, X86_64),
            (Linux, Aarch64),
            (Windows, X86_64),
            (Windows, Aarch64),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (os, arch))| EngineAsset {
            platform: Platform { os, arch },
            sha256: parse(&format!("{:064x}", index + 1)),
        })
        .collect(),
        languages: vec![Language::En, Language::Lv, Language::Ja],
        product: Product {
            command: "fixture".into(),
            environment_prefix: "FIXTURE".into(),
            id: "fixture".into(),
            name: "Mašīna '$ ` Ω عربي".into(),
            windows_folder: None,
        },
        product_revision: parse("0123456789abcdef0123456789abcdef01234567"),
        product_version: parse("1.2.3"),
        repository: Repository {
            name: ".github".into(),
            owner: "Fixture".into(),
        },
        targets: vec![PlanTarget {
            archive_sha256: parse(
                "abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234",
            ),
            target: Target {
                key: TargetKey {
                    platform: Platform {
                        os: Linux,
                        arch: X86_64,
                    },
                    libc: Some(Libc::Musl),
                },
                archive_root: Some("fixture-1.2.3".into()),
                asset: "fixture-1.2.3-linux.tar.gz".into(),
                executable: "fixture".into(),
                legal_files: vec!["NOTICE".into(), "LICENSE".into()],
            },
        }],
        tectrun_revision: parse("abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789"),
        tectrun_version: parse("0.4.0"),
    }
}

#[test]
fn golden_document_is_the_exact_canonical_encoding() -> Result<(), Error> {
    let plan = fixture();
    assert_eq!(encode_json(&plan)?, GOLDEN.as_bytes());
    assert_eq!(decode_json(GOLDEN.as_bytes())?, plan);
    Ok(())
}

#[test]
fn rejects_unsupported_format_and_invalid_machine_values() {
    assert!(matches!(
        decode_json(b"{\"format\":\"tectrun-plan-2\"}\n"),
        Err(Error::UnsupportedFormat)
    ));
    let changed = GOLDEN.replace("\"product_tag\":\"v1.2.3\"", "\"product_tag\":\"1.2.3\"");
    assert!(matches!(
        decode_json(changed.as_bytes()),
        Err(Error::InvalidMachineValue(_))
    ));
    let changed = GOLDEN.replace("\"libc\":\"musl\"", "\"libc\":null");
    assert!(matches!(
        decode_json(changed.as_bytes()),
        Err(Error::InvalidPlan(ProfileError::MissingLibc))
    ));
    let changed = GOLDEN.replace(
        "\"languages\":[\"en\",\"lv\",\"ja\"]",
        "\"languages\":[\"lv\",\"ja\"]",
    );
    assert!(matches!(
        decode_json(changed.as_bytes()),
        Err(Error::InvalidPlan(ProfileError::MissingEnglish))
    ));
}

#[test]
fn rejects_duplicate_unknown_and_wrong_types() {
    for changed in [
        GOLDEN.replace(
            "\"id\":\"fixture\"",
            "\"id\":\"fixture\",\"id\":\"fixture\"",
        ),
        GOLDEN.replace(
            "\"id\":\"fixture\"",
            "\"id\":\"fixture\",\"extra\":\"fixture\"",
        ),
        GOLDEN.replace("\"id\":\"fixture\"", "\"id\":0.4"),
        GOLDEN.replace("\"legal_files\":", "\"legal_files\":[],\"legal_files\":"),
        GOLDEN.replace("\"format\":", "\"format\":\"tectrun-plan-1\",\"format\":"),
        GOLDEN.replace("\"format\":", "\"extra\":null,\"format\":"),
    ] {
        assert!(
            matches!(decode_json(changed.as_bytes()), Err(Error::Json(_))),
            "{changed}"
        );
    }
}

#[test]
fn rejects_noncanonical_documents() {
    let swapped = GOLDEN.replace(
        r#""name":".github","owner":"Fixture""#,
        r#""owner":"Fixture","name":".github""#,
    );
    for changed in [
        GOLDEN.trim_end().to_owned(),
        format!("{GOLDEN}\n"),
        GOLDEN.replace('\n', "\r\n"),
        GOLDEN.replace("Ω", "\\u03a9"),
        GOLDEN.replace(",\"windows_folder\":null", ""),
        swapped,
    ] {
        assert!(
            matches!(
                decode_json(changed.as_bytes()),
                Err(Error::NonCanonicalJson)
            ),
            "{changed:?}"
        );
    }
}

#[test]
fn extracts_only_a_single_literal_assignment() -> Result<(), Error> {
    let expected = fixture();
    let envelope = encode_envelope(&expected)?;
    assert_eq!(decode_envelope(envelope.as_bytes())?, expected);
    for (kind, prefix) in [
        (BootstrapKind::Sh, "tectrun_plan='"),
        (BootstrapKind::PowerShell, "$tectrunPlan = '"),
    ] {
        let line = embedding_line(&expected, kind)?;
        assert_eq!(
            line,
            format!("{prefix}{}'\n", envelope.trim_end_matches('\n'))
        );
        assert!(line.is_ascii());
        let script = format!("# {line}# hostile text nearby: $(...)\n{line}# trailing line\n");
        assert_eq!(
            extract_bootstrap_plan(script.as_bytes(), kind)?,
            (expected.clone(), envelope.clone().into_bytes())
        );
        let duplicate = format!("{line}{line}");
        assert!(matches!(
            extract_bootstrap_plan(duplicate.as_bytes(), kind),
            Err(Error::DuplicatePlanLine)
        ));
        let crlf = line.replace('\n', "\r\n");
        assert!(matches!(
            extract_bootstrap_plan(crlf.as_bytes(), kind),
            Err(Error::InvalidBootstrap)
        ));
        let bom = format!("\u{feff}{line}");
        assert!(matches!(
            extract_bootstrap_plan(bom.as_bytes(), kind),
            Err(Error::InvalidBootstrap)
        ));
        let missing = format!("# {line}");
        assert!(matches!(
            extract_bootstrap_plan(missing.as_bytes(), kind),
            Err(Error::MissingPlanLine)
        ));
        let injected = format!("{}' + evil() + '\n", line.trim_end_matches("'\n"));
        assert!(matches!(
            extract_bootstrap_plan(injected.as_bytes(), kind),
            Err(Error::InvalidBase64(_))
        ));
        let evaluated = format!("{}`cmd`\n", prefix.trim_end_matches('\''));
        assert!(matches!(
            extract_bootstrap_plan(evaluated.as_bytes(), kind),
            Err(Error::InvalidBootstrap)
        ));
        let oversized_body = format!("{line}{}\n", "#".repeat(8192));
        assert!(matches!(
            extract_bootstrap_plan(oversized_body.as_bytes(), kind),
            Err(Error::TooLarge)
        ));
    }
    Ok(())
}

#[test]
fn rejects_noncanonical_base64_and_excess_bytes() {
    for invalid in [
        b"TECTRUN_PLAN Zg\n".as_slice(),
        b"TECTRUN_PLAN Zh==\n",
        b"TECTRUN_PLAN Zg_+\n",
        b"TECTRUN_PLAN Zg==\r\n",
    ] {
        assert!(matches!(
            decode_envelope(invalid),
            Err(Error::InvalidBase64(_))
        ));
    }
    assert!(matches!(
        decode_envelope(b"TECTRUN_PLAN Zg=="),
        Err(Error::InvalidEnvelope)
    ));
    assert!(matches!(
        decode_json(&vec![b'x'; MAX_PLAN_JSON_BYTES + 1]),
        Err(Error::TooLarge)
    ));
    assert!(matches!(
        decode_envelope(&vec![b'x'; MAX_PLAN_ENVELOPE_BYTES + 1]),
        Err(Error::TooLarge)
    ));
    assert!(matches!(
        extract_bootstrap_plan(&vec![b'x'; MAX_BOOTSTRAP_BYTES + 1], BootstrapKind::Sh),
        Err(Error::TooLarge)
    ));
}

proptest! {
    #[test]
    fn model_and_envelope_round_trip(major in 0..1_000_000_000_u32, suffix in "[a-z0-9]{1,48}") {
        let mut plan = fixture();
        plan.product.name = format!("Mašīna Ω {suffix} '$ `");
        plan.product_version = parse(&format!("{major}.2.3"));
        let encoded = encode_envelope(&plan).map_err(|error| TestCaseError::fail(format!("{error:?}")))?;
        let decoded = decode_envelope(encoded.as_bytes()).map_err(|error| TestCaseError::fail(format!("{error:?}")))?;
        prop_assert_eq!(decoded, plan);
    }
}
