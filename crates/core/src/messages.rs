// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Catalogued vocabulary and localized rendering.

use alloc::{format, string::String};
use icu_decimal::{DecimalFormatter, input::Decimal, options::DecimalFormatterOptions};
use icu_locale_core::{Locale, locale};
use icu_plurals::{PluralCategory, PluralRules, PluralRulesOptions};

fn plural_category(locale: Locale, count: u64) -> PluralCategory {
    PluralRules::try_new(locale.into(), PluralRulesOptions::default())
        .map_or(PluralCategory::Other, |rules| rules.category_for(count))
}

fn localized_count(locale: Locale, count: u64) -> String {
    DecimalFormatter::try_new(locale.into(), DecimalFormatterOptions::default()).map_or_else(
        |_| format!("{count}"),
        |formatter| format!("{}", formatter.format(&Decimal::from(count))),
    )
}

include!(concat!(env!("OUT_DIR"), "/messages.rs"));
