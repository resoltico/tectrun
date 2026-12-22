// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Schema-2 TOML profile parsing at the publisher's input boundary.

use serde::Deserialize;
use tectrun_core::{
    grammar::{MAX_PROFILE_BYTES, Version},
    profile::{PROFILE_SCHEMA, Product, Profile, ProfileDraft, ProfileError, TargetDraft},
};

#[derive(Debug)]
pub(crate) enum Error {
    TooLarge,
    InvalidUtf8(std::str::Utf8Error),
    InvalidToml(toml::de::Error),
    SchemaVersionRequired,
    UnsupportedSchema(i64),
    Fields(toml::de::Error),
    InvalidProfile(ProfileError),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    schema_version: i64,
    product: ProductFields,
    release: ReleaseFields,
    languages: Option<Languages>,
    targets: Vec<TargetFields>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProductFields {
    id: String,
    name: String,
    command: String,
    environment_prefix: String,
    windows_folder: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseFields {
    repository: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Languages {
    enabled: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetFields {
    os: String,
    arch: String,
    libc: Option<String>,
    asset: String,
    archive_root: Option<String>,
    executable: String,
    #[serde(default)]
    legal_files: Vec<String>,
}

pub(crate) fn parse(bytes: &[u8], version: Version) -> Result<Profile, Error> {
    if bytes.len() > MAX_PROFILE_BYTES {
        return Err(Error::TooLarge);
    }
    let source = std::str::from_utf8(bytes).map_err(Error::InvalidUtf8)?;
    let table = toml::from_str::<toml::Table>(source).map_err(Error::InvalidToml)?;

    // Select the format before checking schema-specific fields, so a valid old
    // profile is refused explicitly even when it contains fields since removed.
    let schema = table
        .get("schema_version")
        .and_then(toml::Value::as_integer)
        .ok_or(Error::SchemaVersionRequired)?;
    if schema != PROFILE_SCHEMA {
        return Err(Error::UnsupportedSchema(schema));
    }

    let document: Document = table.try_into().map_err(Error::Fields)?;
    ProfileDraft::from(document)
        .validate(version)
        .map_err(Error::InvalidProfile)
}

impl From<Document> for ProfileDraft {
    fn from(document: Document) -> Self {
        Self {
            schema_version: document.schema_version,
            product: Product {
                id: document.product.id,
                name: document.product.name,
                command: document.product.command,
                environment_prefix: document.product.environment_prefix,
                windows_folder: document.product.windows_folder,
            },
            repository: document.release.repository,
            enabled_languages: document
                .languages
                .map_or_else(Vec::new, |languages| languages.enabled),
            targets: document
                .targets
                .into_iter()
                .map(TargetDraft::from)
                .collect(),
        }
    }
}

impl From<TargetFields> for TargetDraft {
    fn from(fields: TargetFields) -> Self {
        Self {
            os: fields.os,
            arch: fields.arch,
            libc: fields.libc,
            asset: fields.asset,
            archive_root: fields.archive_root,
            executable: fields.executable,
            legal_files: fields.legal_files,
        }
    }
}

#[cfg(test)]
mod tests {
    use tectrun_core::{
        language::Language,
        profile::{Arch, Libc, Os, Platform, select_target},
    };

    use super::*;

    const MINIMAL: &str = include_str!("../../../examples/minimal.toml");
    const ALL_TARGETS: &str = include_str!("../../../examples/all-targets.toml");
    const GNU_ONLY: &str = include_str!("../../../examples/gnu-only.toml");
    const LANGUAGES: &str = include_str!("../../../examples/languages.toml");
    const HOSTILE_TEXT: &str = include_str!("../../../examples/hostile-text.toml");

    fn version() -> Version {
        let Ok(value) = Version::parse_tag("v1.2.3") else {
            panic!("valid fixture tag")
        };
        value
    }

    #[test]
    fn examples_cover_flat_rooted_libc_and_language_profiles() -> Result<(), Error> {
        let version = version();
        let minimal = parse(MINIMAL.as_bytes(), version)?;
        assert_eq!(minimal.languages, [Language::En]);
        assert_eq!(minimal.targets.len(), 1);
        assert!(minimal.targets[0].archive_root.is_none());
        assert_eq!(minimal.targets[0].key.libc, Some(Libc::Musl));
        assert_eq!(minimal.targets[0].key.platform.arch, Arch::X86_64);

        let all = parse(ALL_TARGETS.as_bytes(), version)?;
        assert_eq!(all.repository.name, ".github");
        assert_eq!(all.targets.len(), 8);
        let win = Platform {
            os: Os::Windows,
            arch: Arch::Aarch64,
        };
        assert_eq!(
            select_target(&all.targets, win, None)
                .ok()
                .and_then(|target| target.archive_root.as_deref()),
            Some("fixture-grid-1.2.3-windows-aarch64")
        );

        let gnu = parse(GNU_ONLY.as_bytes(), version)?;
        let linux = Platform {
            os: Os::Linux,
            arch: Arch::Aarch64,
        };
        assert_eq!(
            select_target(&gnu.targets, linux, Some(Libc::Musl)),
            Err(ProfileError::NoCompatibleTarget)
        );
        assert_eq!(
            select_target(&gnu.targets, linux, Some(Libc::Gnu)).map(|target| target.asset.as_str()),
            Ok("test-gnu-linux-aarch64.tar.gz")
        );

        let languages = parse(LANGUAGES.as_bytes(), version)?;
        assert_eq!(
            languages.languages,
            [Language::En, Language::Lv, Language::Ja]
        );
        let text = parse(HOSTILE_TEXT.as_bytes(), version)?;
        assert_eq!(text.product.name, "Fixture’s ' $ ` Ω عربي café");
        Ok(())
    }

    #[test]
    fn parses_toml_1_1_multiline_inline_tables() -> Result<(), Error> {
        let source = MINIMAL
            .replace("[release]\nrepository = \"example/test-tile\"\n", "")
            .replace(
                "schema_version = 2",
                "schema_version = 2\nrelease = {\n  repository = \"example/test-tile\",\n}",
            );
        assert_eq!(
            parse(source.as_bytes(), version())?,
            parse(MINIMAL.as_bytes(), version())?
        );
        Ok(())
    }

    #[test]
    fn version_errors_precede_shape_validation() {
        let old = br#"
schema_version = 1
[release]
repository = "example/test-tile"
checksum_manifest = "we-used-this.txt"
installer_manifest = "and-this.txt"
"#;
        assert!(matches!(
            parse(old, version()),
            Err(Error::UnsupportedSchema(1))
        ));
        assert!(matches!(
            parse(b"schema_version = 3", version()),
            Err(Error::UnsupportedSchema(3))
        ));
        for invalid in [
            b"".as_slice(),
            b"schema_version = 2.0",
            b"schema_version = \"2\"",
        ] {
            assert!(matches!(
                parse(invalid, version()),
                Err(Error::SchemaVersionRequired)
            ));
        }
    }

    #[test]
    fn rejects_author_defined_digest_and_other_unknown_fields() {
        const DIGEST: &[u8] =
            include_bytes!("../../../tests/cases/profiles/invalid/authored-digest.toml");
        assert!(
            matches!(parse(DIGEST, version()), Err(Error::Fields(error)) if
            error.message().contains("unknown field") && error.message().contains("sha256"))
        );
        for source in [
            MINIMAL.replace("schema_version = 2", "schema_version = 2\nmade_up = true"),
            MINIMAL.replace("[product]", "[product]\nmade_up = true"),
            MINIMAL.replace("[release]", "[release]\nmade_up = true"),
            LANGUAGES.replace("[languages]", "[languages]\nmade_up = true"),
            MINIMAL.replace("[[targets]]", "[[targets]]\nmade_up = true"),
        ] {
            assert!(
                matches!(parse(source.as_bytes(), version()), Err(Error::Fields(error))
                if error.message().contains("unknown field") && error.message().contains("made_up")),
                "{source}"
            );
        }
    }

    #[test]
    fn duplicate_key_is_a_parse_error() {
        let repeated = MINIMAL.replace(
            "schema_version = 2",
            "schema_version = 2\nschema_version = 2",
        );
        assert!(matches!(
            parse(repeated.as_bytes(), version()),
            Err(Error::InvalidToml(error)) if error.message().contains("duplicate key")
        ));
        let nested = MINIMAL.replace("[product]", "[product]\nid = \"same-key\"");
        assert!(matches!(
            parse(nested.as_bytes(), version()),
            Err(Error::InvalidToml(error)) if error.message().contains("duplicate key")
        ));
    }

    #[test]
    fn enforces_the_byte_limit_before_parsing() -> Result<(), Error> {
        let mut bytes = MINIMAL.as_bytes().to_vec();
        bytes.push(b'#');
        bytes.resize(MAX_PROFILE_BYTES, b' ');
        parse(&bytes, version())?;
        bytes.push(b' ');
        assert!(matches!(parse(&bytes, version()), Err(Error::TooLarge)));
        assert!(
            matches!(parse(&[0xff], version()), Err(Error::InvalidUtf8(error))
             if error.valid_up_to() == 0)
        );
        Ok(())
    }

    #[test]
    fn rejects_unknown_opt_in_language() {
        let source = LANGUAGES.replace("\"lv\", \"ja\"", "\"lv\", \"unknown\"");
        assert!(matches!(
            parse(source.as_bytes(), version()),
            Err(Error::InvalidProfile(ProfileError::UnknownLanguage))
        ));
    }
}
