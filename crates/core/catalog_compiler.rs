// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LanguagePolicy {
    languages: Map<String>,
    aliases: Map<String>,
    right_to_left: BTreeSet<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Inline,
    Block,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    arguments: Map<Kind>,
    count: Option<String>,
    #[serde(default)]
    english_fallback: bool,
    text: Templates,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Assistance {
    Human,
    Machine,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Review {
    Pending,
    Approved,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Translation {
    assistance: Assistance,
    review: Review,
    messages: Map<TranslatedMessage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TranslatedMessage {
    source: Templates,
    fingerprint: String,
    text: Templates,
}

#[derive(Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(untagged)]
enum Templates {
    Single(String),
    Plural(Map<String>),
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
struct Map<V>(BTreeMap<String, V>);

impl<'de, V: Deserialize<'de>> Deserialize<'de> for Map<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct UniqueKeys<V>(std::marker::PhantomData<V>);

        impl<'de, V: Deserialize<'de>> serde::de::Visitor<'de> for UniqueKeys<V> {
            type Value = Map<V>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an object with unique keys")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut entries: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut map = BTreeMap::new();
                while let Some((key, value)) = entries.next_entry::<String, V>()? {
                    match map.entry(key) {
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            entry.insert(value);
                        }
                        std::collections::btree_map::Entry::Occupied(entry) => {
                            return Err(serde::de::Error::custom(format_args!(
                                "duplicate key {:?}",
                                entry.key()
                            )));
                        }
                    }
                }
                Ok(Map(map))
            }
        }

        deserializer.deserialize_map(UniqueKeys(std::marker::PhantomData))
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&fs::read(path)?)
        .map_err(|error| format!("{}: {error}", path.display()).into())
}

fn pascal_case(value: &str) -> String {
    value
        .split('-')
        .map(|word| {
            let mut letters = word.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_ascii_uppercase().to_string() + letters.as_str()
            })
        })
        .collect()
}

fn is_identifier(value: &str, separator: u8) -> bool {
    let mut bytes = value.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == separator)
        && value
            .split(char::from(separator))
            .all(|part| !part.is_empty())
}

fn valid_tag(tag: &str) -> bool {
    let (language, script) = tag
        .split_once('-')
        .map_or((tag, None), |(lang, script)| (lang, Some(script)));
    matches!(language.len(), 2 | 3)
        && language.bytes().all(|byte| byte.is_ascii_lowercase())
        && script.is_none_or(|script| {
            let mut letters = script.bytes();
            script.len() == 4
                && letters.next().is_some_and(|byte| byte.is_ascii_uppercase())
                && letters.all(|byte| byte.is_ascii_lowercase())
        })
}

fn validate_languages(policy: &LanguagePolicy) -> Result<()> {
    if !policy.languages.0.contains_key("en") {
        return Err("The language catalog must include en.".into());
    }
    let mut casefolded = BTreeSet::new();
    let mut variants = BTreeSet::new();
    for (tag, name) in &policy.languages.0 {
        if !valid_tag(tag) || name.trim().is_empty() || !variants.insert(pascal_case(tag)) {
            return Err(format!("Invalid language declaration: {tag}.").into());
        }
        casefolded.insert(tag.to_ascii_lowercase());
    }
    for (alias, tag) in &policy.aliases.0 {
        if alias.is_empty()
            || !alias
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            || !casefolded.insert(alias.to_ascii_lowercase())
            || !policy.languages.0.contains_key(tag)
        {
            return Err(format!("Invalid language alias: {alias}.").into());
        }
    }
    for tag in &policy.right_to_left {
        if !policy.languages.0.contains_key(tag) {
            return Err(format!("Unknown right-to-left language: {tag}.").into());
        }
    }
    Ok(())
}

fn check_template(text: &str, message: &Declaration, rtl: bool) -> Result<String> {
    if text.is_empty() || text.chars().any(|c| {
        matches!(c, '\r' | '\0' | '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }) {
        return Err("Template is empty or contains an undeclared control character.".into());
    }
    let mut names = BTreeSet::new();
    let mut chars = text.chars().peekable();
    let mut rendered = String::new();
    if rtl {
        rendered.push('\u{200f}');
    }
    while let Some(character) = chars.next() {
        match character {
            '{' | '}' if chars.next_if_eq(&character).is_some() => {
                rendered.push(character);
                if !message.arguments.0.is_empty() {
                    rendered.push(character);
                }
            }
            '{' => {
                let mut name = String::new();
                while let Some(character) = chars.next_if(|character| *character != '}') {
                    name.push(character);
                }
                if chars.next() != Some('}')
                    || !is_identifier(&name, b'_')
                    || !message.arguments.0.contains_key(&name)
                {
                    return Err(format!("Unknown or malformed parameter {{{name}}}.").into());
                }
                let isolate = matches!(message.arguments.0[&name], Kind::Inline)
                    && (rtl || message.count.as_deref() != Some(&name));
                if isolate {
                    rendered.push('\u{2068}');
                }
                write!(rendered, "{{{name}}}")?;
                if isolate {
                    rendered.push('\u{2069}');
                }
                names.insert(name);
            }
            '}' => return Err("Unbalanced parameter brace in template.".into()),
            '\n' if rtl => rendered.push_str("\n\u{200f}"),
            _ => rendered.push(character),
        }
    }
    if names.iter().ne(message.arguments.0.keys()) {
        return Err("Template does not use all declared parameters.".into());
    }
    Ok(rendered)
}

fn plural_variant(category: &str) -> Result<&'static str> {
    match category {
        "zero" => Ok("Zero"),
        "one" => Ok("One"),
        "two" => Ok("Two"),
        "few" => Ok("Few"),
        "many" => Ok("Many"),
        "other" => Ok("Other"),
        _ => Err(format!("Unknown CLDR plural category: {category}.").into()),
    }
}

fn fingerprint(template: &Templates) -> Result<String> {
    let source = match template {
        Templates::Single(text) => text.clone(),
        Templates::Plural(_) => serde_json::to_string(template)?,
    };
    let mut hex = String::new();
    for byte in Sha256::digest(source.as_bytes()) {
        write!(hex, "{byte:02x}")?;
    }
    Ok(hex)
}

fn template_expression(text: &str, message: &Declaration, rtl: bool) -> Result<String> {
    let text = check_template(text, message, rtl)?;
    Ok(if message.arguments.0.is_empty() {
        format!("String::from({text:?})")
    } else {
        format!("format!({text:?})")
    })
}

fn render_expression(
    templates: &Templates,
    source: &Declaration,
    tag: &str,
    rtl: bool,
) -> Result<String> {
    match (templates, &source.count) {
        (Templates::Single(text), None) => template_expression(text, source, rtl),
        (Templates::Plural(forms), Some(count)) if source.arguments.0.contains_key(count) => {
            let other = forms
                .0
                .get("other")
                .ok_or("Plural template has no other form.")?;
            let mut branch = String::from("{\n");
            if forms.0.len() > 1 {
                writeln!(
                    branch,
                    "let category = plural_category(locale!(\"{tag}\"), *{count});"
                )?;
            }
            writeln!(
                branch,
                "let {count} = localized_count(locale!(\"{tag}\"), *{count});"
            )?;
            for (category, text) in &forms.0 {
                if category != "other" {
                    let category = plural_variant(category)?;
                    let expression = template_expression(text, source, rtl)?;
                    write!(
                        branch,
                        "if category == PluralCategory::{category} {{ {expression} }} else "
                    )?;
                }
            }
            let fallback = template_expression(other, source, rtl)?;
            if forms.0.len() > 1 {
                writeln!(branch, "{{ {fallback} }}\n}}")?;
            } else {
                writeln!(branch, "{fallback}\n}}")?;
            }
            Ok(branch)
        }
        (Templates::Single(_), Some(_)) | (Templates::Plural(_), _) => {
            Err("The template and count declaration disagree.".into())
        }
    }
}

fn write_language(
    program: &mut String,
    policy: &LanguagePolicy,
    translations: &BTreeMap<&str, Translation>,
) -> Result<()> {
    writeln!(
        program,
        "/// A language with a shipped message catalog.\n#[derive(Clone, Copy, Debug, Eq, PartialEq)]\npub enum Language {{"
    )?;
    for tag in policy.languages.0.keys() {
        writeln!(program, "{},", pascal_case(tag))?;
    }
    writeln!(
        program,
        "}}\nimpl Language {{\n/// All available catalog languages.\npub const ALL: [Self; {}] = [",
        policy.languages.0.len()
    )?;
    for tag in policy.languages.0.keys() {
        writeln!(program, "Self::{},", pascal_case(tag))?;
    }
    writeln!(
        program,
        "];\n/// Returns the canonical BCP 47 catalog tag.\n#[must_use]\npub const fn tag(self) -> &'static str {{ match self {{"
    )?;
    for tag in policy.languages.0.keys() {
        writeln!(program, "Self::{} => {tag:?},", pascal_case(tag))?;
    }
    writeln!(
        program,
        "}} }}\n/// Looks up a canonical tag using its exact spelling.\n#[must_use]\npub fn from_tag(tag: &str) -> Option<Self> {{ Self::ALL.into_iter().find(|language| language.tag() == tag) }}"
    )?;
    writeln!(
        program,
        "/// Looks up a legacy locale alias using ASCII case-insensitive comparison.\n#[must_use]\npub fn from_alias(tag: &str) -> Option<Self> {{"
    )?;
    for (alias, tag) in &policy.aliases.0 {
        writeln!(
            program,
            "if tag.eq_ignore_ascii_case({alias:?}) {{ return Some(Self::{}); }}",
            pascal_case(tag)
        )?;
    }
    writeln!(
        program,
        "None }}\n/// Indicates whether this catalog is written right to left.\n#[must_use]\npub const fn right_to_left(self) -> bool {{ match self {{"
    )?;
    for tag in policy.languages.0.keys() {
        writeln!(
            program,
            "Self::{} => {},",
            pascal_case(tag),
            policy.right_to_left.contains(tag)
        )?;
    }
    writeln!(
        program,
        "}} }}\n/// Returns the warning to emit once when this language is selected.\n#[must_use]\npub fn translation_notice(self) -> Option<String> {{ match self {{"
    )?;
    writeln!(program, "Self::En => None,")?;
    for (tag, catalog) in translations {
        let notice = match (&catalog.assistance, &catalog.review) {
            (Assistance::Machine, Review::Pending) => {
                "Some(Message::MachineTranslationNotice.render(self))"
            }
            (Assistance::Machine, Review::Approved) | (Assistance::Human, _) => "None",
        };
        writeln!(program, "Self::{} => {notice},", pascal_case(tag))?;
    }
    writeln!(program, "}} }}\n}}")?;
    Ok(())
}

fn write_messages(
    program: &mut String,
    source: &Map<Declaration>,
    policy: &LanguagePolicy,
    translations: &BTreeMap<&str, Translation>,
) -> Result<()> {
    writeln!(
        program,
        "/// A message and its named, typed arguments.\n#[derive(Clone, Copy, Debug, Eq, PartialEq)]\npub enum Message<'a> {{"
    )?;
    let mut variants = BTreeSet::new();
    for (key, message) in &source.0 {
        let variant = pascal_case(key);
        if !is_identifier(key, b'-') || !variants.insert(variant.clone()) {
            return Err(format!("Invalid or duplicate Rust message name: {key}.").into());
        }
        if message.arguments.0.is_empty() {
            writeln!(program, "{variant},")?;
        } else {
            write!(program, "{variant} {{")?;
            for name in message.arguments.0.keys() {
                if !is_identifier(name, b'_') {
                    return Err(format!("Invalid argument name {name} in message {key}.").into());
                }
                let kind = if message.count.as_ref() == Some(name) {
                    "u64"
                } else {
                    "&'a str"
                };
                write!(program, "{name}: {kind},")?;
            }
            writeln!(program, "}},")?;
        }
    }
    writeln!(
        program,
        "}}\nimpl Message<'_> {{\n/// Renders the message in the requested language with catalogued fallback.\n#[must_use]\npub fn render(&self, language: Language) -> String {{ match self {{"
    )?;
    for (key, message) in &source.0 {
        let variant = pascal_case(key);
        let fields = if message.arguments.0.is_empty() {
            String::new()
        } else {
            format!(
                " {{ {} }}",
                message
                    .arguments
                    .0
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let english = render_expression(&message.text, message, "en", false)
            .map_err(|error| format!("en/{key}: {error}"))?;
        write!(program, "Self::{variant}{fields} => ")?;
        if message.english_fallback {
            writeln!(program, "{english},")?;
            continue;
        }
        writeln!(program, "match language {{\nLanguage::En => {english},")?;
        for (tag, translation) in translations {
            let translated = translation
                .messages
                .0
                .get(key)
                .ok_or_else(|| format!("{tag}/{key}: missing translation"))?;
            if translated.source != message.text
                || translated.fingerprint != fingerprint(&message.text)?
            {
                return Err(format!("{tag}/{key}: stale or invalid source record.").into());
            }
            let expression = render_expression(
                &translated.text,
                message,
                tag,
                policy.right_to_left.contains(*tag),
            )
            .map_err(|error| format!("{tag}/{key}: {error}"))?;
            writeln!(program, "Language::{} => {expression},", pascal_case(tag))?;
        }
        writeln!(program, "}},")?;
    }
    writeln!(program, "}} }}\n}}")?;
    Ok(())
}

pub fn compile(directory: &Path) -> Result<String> {
    let policy: LanguagePolicy = read_json(&directory.join("languages.json"))?;
    validate_languages(&policy)?;
    let source: Map<Declaration> = read_json(&directory.join("en.json"))?;
    let mut translations = BTreeMap::new();
    for tag in policy.languages.0.keys().filter(|tag| *tag != "en") {
        let translation: Translation = read_json(&directory.join(format!("{tag}.json")))?;
        for key in translation.messages.0.keys() {
            if source
                .0
                .get(key)
                .is_none_or(|message| message.english_fallback)
            {
                return Err(format!("{tag}/{key}: undeclared translation.").into());
            }
        }
        translations.insert(tag.as_str(), translation);
    }
    let mut program = String::new();
    write_language(&mut program, &policy, &translations)?;
    write_messages(&mut program, &source, &policy, &translations)?;
    Ok(program)
}
