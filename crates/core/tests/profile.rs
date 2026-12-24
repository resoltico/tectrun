// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use serde::Deserialize;
use tectrun_core::grammar::{GrammarError, Revision, Sha256, Version};
use tectrun_core::language::Language;
use tectrun_core::profile::{
    Arch, EngineAsset, Field, Libc, Os, Plan, PlanTarget, Platform, Product, ProfileDraft,
    ProfileError, TargetDraft, select_target,
};

const LIBC: &str = include_str!("../../../tests/cases/profiles/valid/libc.toml");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    schema_version: i64,
    product: ProductFixture,
    release: RepositoryFixture,
    languages: LanguageFixture,
    targets: Vec<TargetFixture>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProductFixture {
    id: String,
    name: String,
    command: String,
    environment_prefix: String,
    windows_folder: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RepositoryFixture {
    repository: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LanguageFixture {
    enabled: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetFixture {
    os: String,
    arch: String,
    libc: Option<String>,
    asset: String,
    archive_root: Option<String>,
    executable: String,
    #[serde(default)]
    legal_files: Vec<String>,
}

fn draft(source: &str) -> Result<ProfileDraft, toml::de::Error> {
    let Fixture {
        schema_version,
        product,
        release,
        languages,
        targets,
    } = toml::from_str(source)?;
    Ok(ProfileDraft {
        schema_version,
        product: Product {
            id: product.id,
            name: product.name,
            command: product.command,
            environment_prefix: product.environment_prefix,
            windows_folder: product.windows_folder,
        },
        repository: release.repository,
        enabled_languages: languages.enabled,
        targets: targets
            .into_iter()
            .map(|target| TargetDraft {
                os: target.os,
                arch: target.arch,
                libc: target.libc,
                asset: target.asset,
                archive_root: target.archive_root,
                executable: target.executable,
                legal_files: target.legal_files,
            })
            .collect(),
    })
}

fn version() -> Version {
    let Ok(version) = "1.2.3".parse() else {
        panic!("valid fixture version")
    };
    version
}

#[test]
fn profile_contract() -> Result<(), toml::de::Error> {
    let result = draft(LIBC)?.validate(version());
    let Ok(profile) = result else {
        panic!("valid libc profile: {result:?}")
    };
    assert_eq!(profile.repository.owner, "Owner");
    assert_eq!(profile.repository.name, ".github");
    assert_eq!(
        profile.languages,
        [Language::En, Language::Lv, Language::Ja]
    );
    assert_eq!(profile.targets[0].asset, "gnu-1.2.3.tar.gz");
    assert_eq!(
        profile.targets[0].archive_root.as_deref(),
        Some("product-1.2.3")
    );
    let linux = Platform {
        os: Os::Linux,
        arch: Arch::X86_64,
    };
    for (libc, expected) in [
        (Some(Libc::Gnu), "gnu-1.2.3.tar.gz"),
        (Some(Libc::Musl), "static.tar.gz"),
        (None, "static.tar.gz"),
    ] {
        assert_eq!(
            select_target(&profile.targets, linux, libc).map(|target| target.asset.as_str()),
            Ok(expected)
        );
    }
    let mut reversed = profile.targets.clone();
    reversed.reverse();
    assert_eq!(
        select_target(&reversed, linux, Some(Libc::Gnu)).map(|target| target.asset.as_str()),
        Ok("gnu-1.2.3.tar.gz")
    );
    let windows = Platform {
        os: Os::Windows,
        arch: Arch::Aarch64,
    };
    assert_eq!(
        select_target(&profile.targets, windows, None).map(|target| target.asset.as_str()),
        Ok("win.zip")
    );
    assert!(matches!(
        select_target(&profile.targets[..1], linux, Some(Libc::Musl)),
        Err(ProfileError::NoCompatibleTarget)
    ));
    Ok(())
}

#[test]
fn invalid_profile_cases() -> Result<(), toml::de::Error> {
    use ProfileError as E;
    let rows = [
        (
            include_str!("../../../tests/cases/profiles/invalid/schema-1.toml"),
            E::UnsupportedSchema,
        ),
        (
            include_str!("../../../tests/cases/profiles/invalid/duplicate-target.toml"),
            E::DuplicateTarget,
        ),
        (
            include_str!("../../../tests/cases/profiles/invalid/missing-libc.toml"),
            E::MissingLibc,
        ),
        (
            include_str!("../../../tests/cases/profiles/invalid/non-linux-libc.toml"),
            E::UnexpectedLibc,
        ),
        (
            include_str!("../../../tests/cases/profiles/invalid/unknown-libc.toml"),
            E::UnknownLibc,
        ),
        (
            include_str!("../../../tests/cases/profiles/invalid/unknown-language.toml"),
            E::UnknownLanguage,
        ),
        (
            include_str!("../../../tests/cases/profiles/invalid/asset-collision.toml"),
            E::DuplicateAsset,
        ),
        (
            include_str!("../../../tests/cases/profiles/invalid/reserved-name.toml"),
            E::Invalid {
                field: Field::LegalFile,
                reason: GrammarError::ReservedWindowsName,
            },
        ),
        (
            include_str!("../../../tests/cases/profiles/invalid/reserved-engine-prefix.toml"),
            E::ReservedAsset,
        ),
    ];
    for (raw, expected) in rows {
        assert_eq!(draft(raw)?.validate(version()), Err(expected));
    }
    Ok(())
}

#[test]
fn language_opt_in_requires_canonical_unique_tags() -> Result<(), toml::de::Error> {
    let version = version();
    let mut profile = draft(LIBC)?;
    profile.enabled_languages = vec!["en".into()];
    assert_eq!(
        profile
            .clone()
            .validate(version)
            .map(|profile| profile.languages),
        Ok(vec![Language::En])
    );
    profile.enabled_languages.push("en".into());
    assert_eq!(
        profile.clone().validate(version),
        Err(ProfileError::DuplicateLanguage)
    );
    profile.enabled_languages = vec!["LV".into()];
    assert_eq!(
        profile.validate(version),
        Err(ProfileError::UnknownLanguage)
    );
    Ok(())
}

#[test]
fn release_plan_checks_validated_profile_and_engine_coverage() -> Result<(), toml::de::Error> {
    let version = version();
    let result = draft(LIBC)?.validate(version);
    let Ok(source) = result else {
        panic!("valid release profile: {result:?}")
    };
    let Ok(sha256) =
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".parse::<Sha256>()
    else {
        panic!("valid fixture SHA-256")
    };
    let Ok(revision) = "0123456789abcdef0123456789abcdef01234567".parse::<Revision>() else {
        panic!("valid fixture revision")
    };
    let mut plan = Plan {
        product: source.product,
        repository: source.repository,
        targets: source
            .targets
            .into_iter()
            .map(|target| PlanTarget {
                target,
                archive_sha256: sha256.clone(),
            })
            .collect(),
        engines: Platform::ALL
            .into_iter()
            .map(|platform| EngineAsset {
                platform,
                sha256: sha256.clone(),
            })
            .collect(),
        languages: source.languages,
        tectrun_version: version,
        tectrun_revision: revision.clone(),
        product_version: version,
        product_revision: revision,
    };
    assert_eq!(plan.validate(), Ok(()));
    let windows = Platform {
        os: Os::Windows,
        arch: Arch::Aarch64,
    };
    assert_eq!(
        windows.engine_asset(version),
        "tectrun-engine-1.2.3-windows-aarch64.exe"
    );
    let linux = Platform {
        os: Os::Linux,
        arch: Arch::X86_64,
    };
    assert_eq!(
        linux.engine_asset(version),
        "tectrun-engine-1.2.3-linux-x86_64"
    );

    let Some(last) = plan.engines.pop() else {
        panic!("engine coverage fixture")
    };
    assert_eq!(plan.validate(), Err(ProfileError::MissingEngine));
    plan.engines.push(plan.engines[0].clone());
    assert_eq!(plan.validate(), Err(ProfileError::DuplicateEngine));
    plan.engines.pop();
    plan.engines.push(last);
    plan.languages.retain(|language| *language != Language::En);
    assert_eq!(plan.validate(), Err(ProfileError::MissingEnglish));
    plan.languages.push(Language::En);
    plan.product.name = "cafe\u{301}".into();
    assert_eq!(
        plan.validate(),
        Err(ProfileError::Invalid {
            field: Field::ProductName,
            reason: GrammarError::InvalidDisplay,
        })
    );
    Ok(())
}
