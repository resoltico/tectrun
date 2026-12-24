// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use proptest::prelude::*;
use tectrun_core::lifecycle::{Asset, Effect, JournalProgress, Operation, Plan, Recovery, Slot};
use tectrun_record::journal::{EntryKind, Journal, JournalError, OperationId};

const GOLDEN: &[u8] = include_bytes!("../../../tests/cases/journals/committed-install.jsonl");

fn install_plan() -> Plan {
    Plan::new(Operation::Install, 0).unwrap_or_else(|error| panic!("Install fixture: {error:?}"))
}

fn operation_id() -> OperationId {
    OperationId::from_manifest(b"independent manifest")
}

#[test]
fn an_independent_committed_log_round_trips_byte_for_byte() {
    let plan = install_plan();
    let mut writer = Journal::new(&plan, operation_id());
    let mut output = String::new();
    for _ in 0..5 {
        for entry in [EntryKind::Intent, EntryKind::Done] {
            output.push_str(
                &writer
                    .encode_next(entry)
                    .unwrap_or_else(|error| panic!("Encode {entry:?}: {error:?}")),
            );
        }
    }
    output.push_str(
        &writer
            .encode_next(EntryKind::Commit)
            .unwrap_or_else(|error| panic!("Commit: {error:?}")),
    );
    assert_eq!(output.as_bytes(), GOLDEN);
    assert!(output.len() <= Journal::maximum_file_bytes(&plan));
    assert_eq!(
        writer.encode_next(EntryKind::Intent),
        Err(JournalError::Transition)
    );
    let decoded = Journal::decode(&plan, operation_id(), GOLDEN)
        .unwrap_or_else(|error| panic!("Decode: {error:?}"));
    assert_eq!(decoded.recovery(), Ok(Recovery::RollForward));
    assert_eq!(
        decoded.progress(),
        JournalProgress {
            completed: 5,
            pending: false,
            committed: true
        }
    );
    assert_eq!(decoded.valid_bytes(), GOLDEN.len());
}

#[test]
fn pending_intent_requires_the_inverse_even_when_no_done_is_durable() {
    let plan = install_plan();
    let first = newline_offset(1);
    let decoded = Journal::decode(&plan, operation_id(), &GOLDEN[..first])
        .unwrap_or_else(|error| panic!("Decode: {error:?}"));
    assert_eq!(
        decoded.progress(),
        JournalProgress {
            completed: 0,
            pending: true,
            committed: false
        }
    );
    assert_eq!(
        decoded.recovery(),
        Ok(Recovery::RollBack(vec![Effect::Move {
            asset: Asset::Executable,
            from: Slot::Active,
            to: Slot::Candidate,
        }]))
    );
}

fn newline_offset(lines: usize) -> usize {
    if lines == 0 {
        return 0;
    }
    GOLDEN
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'\n')
        .nth(lines - 1)
        .map_or_else(
            || panic!("Fixture has fewer than {lines} complete frames"),
            |(index, _)| index + 1,
        )
}

#[test]
fn complete_middle_and_final_corruption_are_refused() {
    let plan = install_plan();
    for (line, kind) in [(3, "done"), (10, "commit")] {
        let mut corrupt = GOLDEN.to_vec();
        let start = newline_offset(line) + b"{\"kind\":\"".len();
        assert_eq!(&corrupt[start..start + kind.len()], kind.as_bytes());
        // Damage a valid field without making the line invalid JSON.
        corrupt.splice(start..start + kind.len(), *b"intent");
        assert_eq!(
            Journal::decode(&plan, operation_id(), &corrupt).err(),
            Some(JournalError::Checksum)
        );
    }
}

#[test]
fn torn_tail_ignores_every_byte_after_the_last_line_feed() {
    let plan = install_plan();
    let mut bytes = GOLDEN[..newline_offset(4)].to_vec();
    bytes.extend_from_slice(b"\xff invalid incomplete JSON");
    let mut log = Journal::decode(&plan, operation_id(), &bytes)
        .unwrap_or_else(|error| panic!("Decode: {error:?}"));
    assert_eq!(
        log.progress(),
        JournalProgress {
            completed: 2,
            pending: false,
            committed: false
        }
    );
    assert_eq!(log.valid_bytes(), newline_offset(4));
    assert_eq!(log.next_sequence(), 5);
    let next = log
        .encode_next(EntryKind::Intent)
        .unwrap_or_else(|error| panic!("Resume after torn tail: {error:?}"));
    assert_eq!(
        next.as_bytes(),
        &GOLDEN[newline_offset(4)..newline_offset(5)]
    );
}

#[test]
fn mismatched_identity_and_invalid_transitions_are_refused() {
    let plan = install_plan();
    assert_eq!(
        Journal::decode(
            &plan,
            OperationId::from_manifest(b"different manifest"),
            GOLDEN
        )
        .err(),
        Some(JournalError::OperationId)
    );
    let mut log = Journal::new(&plan, operation_id());
    assert_eq!(
        log.encode_next(EntryKind::Done),
        Err(JournalError::Transition)
    );
    assert_eq!(
        log.encode_next(EntryKind::Commit),
        Err(JournalError::Transition)
    );
    assert_eq!(log.next_sequence(), 1);
}

proptest! {
    #[test]
    fn any_byte_prefix_resolves_like_its_complete_lines(length in 0usize..=GOLDEN.len()) {
        let plan = install_plan();
        let input = &GOLDEN[..length];
        let lines = input.split(|byte| *byte == b'\n').count() - 1;
        let log = Journal::decode(&plan, operation_id(), input).unwrap_or_else(|error| panic!("Decode: {error:?}"));
        prop_assert_eq!(log.valid_bytes(), newline_offset(lines));
        prop_assert_eq!(log.progress(), JournalProgress {
            completed: lines / 2,
            pending: lines < 11 && lines % 2 == 1,
            committed: lines == 11,
        });
        match log.recovery() {
            Ok(Recovery::RollBack(steps)) => prop_assert_eq!(steps.len(), lines.div_ceil(2)),
            Ok(Recovery::RollForward) => prop_assert_eq!(lines, 11),
            Err(error) => prop_assert!(false, "Valid prefix did not recover: {:?}", error),
        }
    }
}

#[test]
fn a_valid_payload_checksum_does_not_override_structural_rules() {
    let plan = install_plan();
    let cases: [(&[u8], JournalError); 4] = [
        (
            include_bytes!("../../../tests/cases/journals/wrong-previous-checksum.jsonl"),
            JournalError::PreviousChecksum,
        ),
        (
            include_bytes!("../../../tests/cases/journals/wrong-sequence.jsonl"),
            JournalError::Sequence,
        ),
        (
            include_bytes!("../../../tests/cases/journals/done-without-intent.jsonl"),
            JournalError::Transition,
        ),
        (
            include_bytes!("../../../tests/cases/journals/wrong-step.jsonl"),
            JournalError::Transition,
        ),
    ];
    for (bytes, error) in cases {
        assert_eq!(
            Journal::decode(&plan, operation_id(), bytes).err(),
            Some(error)
        );
    }
}

#[test]
fn a_complete_line_must_match_the_canonical_encoding() {
    let plan = install_plan();
    let mut noncanonical = vec![b' '];
    noncanonical.extend_from_slice(&GOLDEN[..newline_offset(1)]);
    assert_eq!(
        Journal::decode(&plan, operation_id(), &noncanonical).err(),
        Some(JournalError::Noncanonical),
    );
    assert_eq!(
        Journal::decode(&plan, operation_id(), b"\xff invalid complete JSON\n").err(),
        Some(JournalError::Syntax),
    );
}
