// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

#[path = "../catalog_compiler.rs"]
mod catalog_compiler;

use std::path::Path;

#[test]
fn catalog_compiler_refuses_stale_fingerprints_and_bidi_controls() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/gates/catalogs");
    let rejecting_cases = [
        (
            "stale-source",
            "ar/greeting: stale or invalid source record.",
        ),
        (
            "bad-bidi",
            "ar/greeting: Template is empty or contains an undeclared control character.",
        ),
    ];
    for (fixture, reason) in rejecting_cases {
        let result = catalog_compiler::compile(&root.join(fixture));
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err(reason.to_owned()),
            "{fixture}"
        );
    }
}
