// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Language selection from explicit user and platform preferences.

use alloc::{format, vec::Vec};

pub use crate::messages::Language;

const MAX_LOCALE_BYTES: usize = 96;
const MAX_LANGUAGE_LIST_BYTES: usize = 4096;
const MAX_PREFERENCES: usize = 32;

/// Locale inputs, in forms supplied by the operating system adapters.
#[derive(Clone, Copy, Debug)]
pub enum Locale<'a> {
    Linux {
        language: Option<&'a str>,
        lc_all: Option<&'a str>,
        lc_messages: Option<&'a str>,
        lang: Option<&'a str>,
    },
    MacOs {
        lc_all: Option<&'a str>,
        lc_messages: Option<&'a str>,
        preferred: &'a [&'a str],
        lang: Option<&'a str>,
    },
    Windows {
        preferred: &'a [&'a str],
    },
}

/// Explicit options take priority. An unsupported explicit override selects English.
/// System preferences are tried in order, skipping languages outside the product's opt-in.
#[must_use]
pub fn resolve(
    cli: Option<&str>,
    environment: Option<&str>,
    locale: Locale<'_>,
    allowed: &[Language],
) -> Language {
    let enabled = |input| {
        candidate(input).filter(|language| *language == Language::En || allowed.contains(language))
    };
    if let Some(input) = cli.or(nonempty(environment)) {
        return enabled(input).unwrap_or(Language::En);
    }

    match locale {
        Locale::Linux {
            language,
            lc_all,
            lc_messages,
            lang,
        } => {
            let category = nonempty(lc_all)
                .or(nonempty(lc_messages))
                .or(nonempty(lang));
            if category.and_then(locale_base).is_some_and(is_c_locale) {
                return Language::En;
            }
            language
                .filter(|value| value.len() <= MAX_LANGUAGE_LIST_BYTES)
                .and_then(|list| list.split(':').take(MAX_PREFERENCES).find_map(enabled))
                .or_else(|| category.and_then(enabled))
        }
        Locale::MacOs {
            lc_all,
            lc_messages,
            preferred,
            lang,
        } => nonempty(lc_all)
            .or(nonempty(lc_messages))
            .and_then(enabled)
            .or_else(|| {
                preferred
                    .iter()
                    .copied()
                    .take(MAX_PREFERENCES)
                    .find_map(enabled)
            })
            .or_else(|| lang.and_then(enabled)),
        Locale::Windows { preferred } => preferred
            .iter()
            .copied()
            .take(MAX_PREFERENCES)
            .find_map(enabled),
    }
    .unwrap_or(Language::En)
}

fn nonempty(input: Option<&str>) -> Option<&str> {
    input.filter(|value| !value.is_empty())
}

fn is_c_locale(base: &str) -> bool {
    base.eq_ignore_ascii_case("c") || base.eq_ignore_ascii_case("posix")
}

fn locale_base(input: &str) -> Option<&str> {
    if input.is_empty() || input.len() > MAX_LOCALE_BYTES {
        return None;
    }
    let suffix_valid = |suffix: &str| {
        !suffix.is_empty()
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    };
    let (base, modifier) = input
        .split_once('@')
        .map_or((input, None), |(base, suffix)| (base, Some(suffix)));
    let (base, encoding) = base
        .split_once('.')
        .map_or((base, None), |(base, suffix)| (base, Some(suffix)));
    if modifier.is_some_and(|suffix| !suffix_valid(suffix))
        || encoding.is_some_and(|suffix| !suffix_valid(suffix))
    {
        return None;
    }
    Some(base)
}

fn candidate(input: &str) -> Option<Language> {
    let base = locale_base(input)?;
    if is_c_locale(base) {
        return Language::from_alias(base);
    }

    let parts: Vec<_> = base.split(['-', '_']).collect();
    if parts.iter().any(|part| {
        part.is_empty() || part.len() > 8 || !part.bytes().all(|byte| byte.is_ascii_alphanumeric())
    }) {
        return None;
    }
    let (primary, mut rest) = parts.split_first()?;
    if primary.len() < 2 || !alphabetic(primary) {
        return None;
    }
    if primary.len() <= 3 {
        for _ in 0..3 {
            if let Some((_, tail)) = take_subtag(rest, |tag| tag.len() == 3 && alphabetic(tag)) {
                rest = tail;
            } else {
                break;
            }
        }
    }
    let script = take_subtag(rest, |tag| tag.len() == 4 && alphabetic(tag)).map(|(tag, tail)| {
        rest = tail;
        tag
    });
    let region = take_subtag(rest, |tag| {
        (tag.len() == 2 && alphabetic(tag))
            || (tag.len() == 3 && tag.bytes().all(|byte| byte.is_ascii_digit()))
    })
    .map(|(tag, tail)| {
        rest = tail;
        tag
    });
    let variants = rest.iter().take_while(|tag| variant(tag)).count();
    let (variants, extensions) = rest.split_at(variants);
    if variants.iter().enumerate().any(|(index, tag)| {
        variants[..index]
            .iter()
            .any(|seen| seen.eq_ignore_ascii_case(tag))
    }) || !valid_extensions(extensions)
    {
        return None;
    }

    if primary.eq_ignore_ascii_case("zh") {
        if let Some(script) = script {
            let tag = format!("zh-{script}");
            return catalog_tag(&tag);
        }
        if let Some(region) = region {
            let alias = format!("zh-{region}");
            if let Some(language) = Language::from_alias(&alias) {
                return Some(language);
            }
        }
    }
    catalog_tag(primary).or_else(|| Language::from_alias(primary))
}

fn catalog_tag(tag: &str) -> Option<Language> {
    Language::ALL
        .iter()
        .copied()
        .find(|language| language.tag().eq_ignore_ascii_case(tag))
}

fn take_subtag<'a, 'b>(
    rest: &'a [&'b str],
    predicate: impl FnOnce(&str) -> bool,
) -> Option<(&'b str, &'a [&'b str])> {
    let (&tag, tail) = rest.split_first()?;
    predicate(tag).then_some((tag, tail))
}

fn alphabetic(value: &str) -> bool {
    value.bytes().all(|byte| byte.is_ascii_alphabetic())
}

fn variant(tag: &str) -> bool {
    tag.len() >= 5 || (tag.len() == 4 && tag.as_bytes()[0].is_ascii_digit())
}

fn valid_extensions(mut parts: &[&str]) -> bool {
    let mut seen = 0u64;
    while let Some((&singleton, rest)) = parts.split_first() {
        if singleton.len() != 1 || rest.is_empty() {
            return false;
        }
        let token = singleton.as_bytes()[0].to_ascii_lowercase();
        if token == b'x' {
            return true;
        }
        // The caller has already checked that every token is ASCII alphanumeric.
        let index = if token.is_ascii_digit() {
            token - b'0'
        } else {
            token - b'a' + 10
        };
        let flag = 1u64 << index;
        let values = rest.iter().take_while(|tag| tag.len() > 1).count();
        if seen & flag != 0 || values == 0 {
            return false;
        }
        seen |= flag;
        parts = &rest[values..];
    }
    true
}
