// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Canonical release plans and their literal representation in bootstraps.

mod wire;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use tectrun_core::{
    grammar::GrammarError,
    profile::{Plan, ProfileError},
};

const FORMAT: &str = "tectrun-plan-1";
const ENVELOPE_PREFIX: &str = "TECTRUN_PLAN ";
pub const MAX_PLAN_JSON_BYTES: usize = 32 * 1024;
pub const MAX_PLAN_ENVELOPE_BYTES: usize =
    ENVELOPE_PREFIX.len() + MAX_PLAN_JSON_BYTES.div_ceil(3) * 4 + 1;
pub const MAX_BOOTSTRAP_BODY_BYTES: usize = 8 * 1024;
pub const MAX_BOOTSTRAP_BYTES: usize = MAX_BOOTSTRAP_BODY_BYTES
    + MAX_PLAN_ENVELOPE_BYTES
    + BootstrapKind::PowerShell.assignment().len()
    + 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootstrapKind {
    Sh,
    PowerShell,
}

impl BootstrapKind {
    const fn assignment(self) -> &'static str {
        match self {
            Self::Sh => "tectrun_plan='",
            Self::PowerShell => "$tectrunPlan = '",
        }
    }
}

#[derive(Debug)]
pub enum Error {
    TooLarge,
    Json(serde_json::Error),
    UnsupportedFormat,
    NonCanonicalJson,
    InvalidMachineValue(GrammarError),
    InvalidPlan(ProfileError),
    InvalidEnvelope,
    InvalidBase64(base64::DecodeError),
    InvalidBootstrap,
    MissingPlanLine,
    DuplicatePlanLine,
}

/// Writes compact UTF-8 JSON with sorted object keys and one final LF.
///
/// # Errors
/// Returns an error if the domain plan is invalid, cannot be serialized, or exceeds the size limit.
pub fn encode_json(plan: &Plan) -> Result<Vec<u8>, Error> {
    plan.validate().map_err(Error::InvalidPlan)?;
    let mut value = serde_json::to_value(wire::Document::from(plan)).map_err(Error::Json)?;
    value.sort_all_objects();
    let mut bytes = serde_json::to_vec(&value).map_err(Error::Json)?;
    if bytes.len() >= MAX_PLAN_JSON_BYTES {
        return Err(Error::TooLarge);
    }
    bytes.push(b'\n');
    Ok(bytes)
}

/// Reads a canonical release-plan document and validates its domain values.
///
/// # Errors
/// Returns an error for unsupported formats or malformed, noncanonical, or invalid plans.
pub fn decode_json(bytes: &[u8]) -> Result<Plan, Error> {
    if bytes.len() > MAX_PLAN_JSON_BYTES {
        return Err(Error::TooLarge);
    }
    let version: wire::Format = serde_json::from_slice(bytes).map_err(Error::Json)?;
    if version.format != FORMAT {
        return Err(Error::UnsupportedFormat);
    }
    let document: wire::Document = serde_json::from_slice(bytes).map_err(Error::Json)?;
    let plan = Plan::try_from(document)?;
    if encode_json(&plan)? != bytes {
        return Err(Error::NonCanonicalJson);
    }
    Ok(plan)
}

/// Writes the canonical plan envelope consumed by `--plan-file`, including LF.
///
/// # Errors
/// Returns the same errors as [`encode_json`].
pub fn encode_envelope(plan: &Plan) -> Result<String, Error> {
    Ok(format!(
        "{ENVELOPE_PREFIX}{}\n",
        STANDARD.encode(encode_json(plan)?)
    ))
}

/// Reads one padded standard-base64 plan envelope with a final LF.
///
/// # Errors
/// Returns an error for oversized inputs, invalid framing or base64, or an invalid plan.
pub fn decode_envelope(bytes: &[u8]) -> Result<Plan, Error> {
    if bytes.len() > MAX_PLAN_ENVELOPE_BYTES {
        return Err(Error::TooLarge);
    }
    let payload = bytes
        .strip_prefix(ENVELOPE_PREFIX.as_bytes())
        .and_then(|line| line.strip_suffix(b"\n"))
        .filter(|payload| !payload.is_empty())
        .ok_or(Error::InvalidEnvelope)?;
    let decoded = STANDARD.decode(payload).map_err(Error::InvalidBase64)?;
    decode_json(&decoded)
}

/// Writes the shell-specific literal assignment line, including LF.
///
/// # Errors
/// Returns the same errors as [`encode_json`].
pub fn embedding_line(plan: &Plan, kind: BootstrapKind) -> Result<String, Error> {
    let mut line = encode_envelope(plan)?;
    line.pop();
    Ok(format!("{}{line}'\n", kind.assignment()))
}

/// Extracts and checks the plan from a downloaded bootstrap without evaluating it.
/// Returns the validated plan alongside the exact envelope bytes for the next engine.
///
/// # Errors
/// Returns an error for oversized or malformed scripts, absent or multiple assignments, or an invalid plan.
pub fn extract_bootstrap_plan(
    script: &[u8],
    kind: BootstrapKind,
) -> Result<(Plan, Vec<u8>), Error> {
    if script.len() > MAX_BOOTSTRAP_BYTES {
        return Err(Error::TooLarge);
    }
    if script.starts_with(b"\xef\xbb\xbf") || script.contains(&b'\r') || !script.ends_with(b"\n") {
        return Err(Error::InvalidBootstrap);
    }
    let prefix = kind
        .assignment()
        .strip_suffix('\'')
        .ok_or(Error::InvalidBootstrap)?;
    let mut plan_line = None;
    for line in script.split_inclusive(|byte| *byte == b'\n') {
        if line.starts_with(prefix.as_bytes()) && plan_line.replace(line).is_some() {
            return Err(Error::DuplicatePlanLine);
        }
    }
    let line = plan_line.ok_or(Error::MissingPlanLine)?;
    if script.len() - line.len() > MAX_BOOTSTRAP_BODY_BYTES {
        return Err(Error::TooLarge);
    }
    let value = line
        .strip_prefix(kind.assignment().as_bytes())
        .and_then(|line| line.strip_suffix(b"'\n"))
        .ok_or(Error::InvalidBootstrap)?;
    let mut envelope = value.to_vec();
    envelope.push(b'\n');
    let plan = decode_envelope(&envelope)?;
    Ok((plan, envelope))
}
