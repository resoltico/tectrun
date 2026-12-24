// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use serde::Deserialize;
use std::collections::BTreeMap;
use tectrun_core::language::{Language, Locale, resolve};

#[derive(Deserialize)]
struct Vectors {
    overrides: BTreeMap<String, String>,
    selection: Vec<Selection>,
}

#[derive(Deserialize)]
struct Selection {
    id: String,
    #[serde(default)]
    cli: Option<String>,
    #[serde(default)]
    environment: Option<String>,
    locale: Platform,
    allowed: Vec<String>,
    expected: String,
}

#[derive(Deserialize)]
#[serde(tag = "platform", rename_all = "lowercase")]
enum Platform {
    Linux {
        language: Option<String>,
        lc_all: Option<String>,
        lc_messages: Option<String>,
        lang: Option<String>,
    },
    Macos {
        lc_all: Option<String>,
        lc_messages: Option<String>,
        preferred: Vec<String>,
        lang: Option<String>,
    },
    Windows {
        preferred: Vec<String>,
    },
}

fn vectors() -> Result<Vectors, serde_json::Error> {
    serde_json::from_str(include_str!("../../../tests/language-vectors.json"))
}

#[test]
fn overrides_follow_the_locale_grammar() -> Result<(), serde_json::Error> {
    for (input, expected) in vectors()?.overrides {
        let actual = resolve(
            Some(&input),
            None,
            Locale::Windows { preferred: &[] },
            &Language::ALL,
        );
        assert_eq!(actual.tag(), expected, "override {input:?}");
    }
    Ok(())
}

#[test]
fn platform_preferences_respect_the_opt_in() -> Result<(), Box<dyn std::error::Error>> {
    for row in vectors()?.selection {
        let mut allowed = Vec::new();
        for tag in &row.allowed {
            allowed.push(Language::from_tag(tag).ok_or("Unknown language in the case table.")?);
        }
        let preferred;
        let locale = match &row.locale {
            Platform::Linux {
                language,
                lc_all,
                lc_messages,
                lang,
            } => Locale::Linux {
                language: language.as_deref(),
                lc_all: lc_all.as_deref(),
                lc_messages: lc_messages.as_deref(),
                lang: lang.as_deref(),
            },
            Platform::Macos {
                lc_all,
                lc_messages,
                preferred: values,
                lang,
            } => {
                preferred = values.iter().map(String::as_str).collect::<Vec<_>>();
                Locale::MacOs {
                    lc_all: lc_all.as_deref(),
                    lc_messages: lc_messages.as_deref(),
                    preferred: &preferred,
                    lang: lang.as_deref(),
                }
            }
            Platform::Windows { preferred: values } => {
                preferred = values.iter().map(String::as_str).collect::<Vec<_>>();
                Locale::Windows {
                    preferred: &preferred,
                }
            }
        };
        assert_eq!(
            resolve(
                row.cli.as_deref(),
                row.environment.as_deref(),
                locale,
                &allowed
            )
            .tag(),
            row.expected,
            "{}",
            row.id,
        );
    }
    Ok(())
}
