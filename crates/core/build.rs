// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

mod catalog_compiler;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = std::path::Path::new("../../catalogs");
    let output = std::env::var_os("OUT_DIR").ok_or("Cargo did not provide OUT_DIR")?;
    println!("cargo::rerun-if-changed={}", source.display());
    let program = catalog_compiler::compile(source)?;
    std::fs::write(std::path::Path::new(&output).join("messages.rs"), program)?;
    Ok(())
}
