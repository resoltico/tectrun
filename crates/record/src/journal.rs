// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Canonical JSON Lines transaction journal. The caller holds the product
//! lock and owns durable append, truncation, recovery effects and cleanup.

use serde::{Deserialize, Serialize};
use tectrun_core::lifecycle::{JournalProgress, Plan, Recovery};

use crate::record::digest;

const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

// A canonical line consists of three 64-byte digests, six fixed field names,
// an entry kind, two integers (at most 20 digits each) and delimiters.
const MAX_FRAME_BYTES: usize = 320;

/// Binds the journal to the exact durable staging manifest. The manifest
/// includes a per-operation nonce to distinguish otherwise identical operations.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperationId(String);

impl OperationId {
    #[must_use]
    pub fn from_manifest(bytes: &[u8]) -> Self {
        Self(digest(bytes))
    }
}

/// The durable states of a transaction step.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Intent,
    Done,
    Commit,
}

/// A journal refusal before the engine applies any recovery effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JournalError {
    Syntax,
    Noncanonical,
    Checksum,
    PreviousChecksum,
    OperationId,
    Sequence,
    Transition,
}

// Field order is the canonical lexicographic key order. All values are fixed
// grammars or small unsigned integers, so serialization is locale-invariant.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Frame<'a> {
    kind: EntryKind,
    op_id: &'a str,
    prev_sha256: &'a str,
    seq: usize,
    sha256: &'a str,
    step: usize,
}

#[derive(Serialize)]
struct Payload<'a> {
    kind: EntryKind,
    op_id: &'a str,
    prev_sha256: &'a str,
    seq: usize,
    step: usize,
}

impl Frame<'_> {
    fn checksum(&self) -> Result<String, JournalError> {
        let payload = Payload {
            kind: self.kind,
            op_id: self.op_id,
            prev_sha256: self.prev_sha256,
            seq: self.seq,
            step: self.step,
        };
        let bytes = serde_json::to_vec(&payload).map_err(|_| JournalError::Syntax)?;
        Ok(digest(&bytes))
    }

    fn encoded_line(&self) -> Result<String, JournalError> {
        let mut line = serde_json::to_string(self).map_err(|_| JournalError::Syntax)?;
        line.push('\n');
        Ok(line)
    }
}

/// A validated journal prefix and the finite plan it belongs to.
#[derive(Debug)]
pub struct Journal<'plan> {
    plan: &'plan Plan,
    operation_id: OperationId,
    previous_checksum: String,
    progress: JournalProgress,
    valid_bytes: usize,
}

impl<'plan> Journal<'plan> {
    /// Starts a transaction with an empty journal.
    #[must_use]
    pub fn new(plan: &'plan Plan, operation_id: OperationId) -> Self {
        Self {
            plan,
            operation_id,
            previous_checksum: GENESIS.into(),
            progress: JournalProgress {
                completed: 0,
                pending: false,
                committed: false,
            },
            valid_bytes: 0,
        }
    }

    /// Bounds the bytes a file reader needs for a complete journal and a
    /// possible partial trailing frame. No valid writer emits a longer file.
    #[must_use]
    pub fn maximum_file_bytes(plan: &Plan) -> usize {
        (2 * plan.steps().len() + 2) * MAX_FRAME_BYTES
    }

    /// Reads the complete LF-terminated frames. A final unterminated byte
    /// sequence cannot be a committed frame and is ignored.
    ///
    /// # Errors
    /// Refuses any complete frame that is noncanonical, has damaged checksums,
    /// or does not describe the next legal transition of this operation.
    pub fn decode(
        plan: &'plan Plan,
        operation_id: OperationId,
        bytes: &[u8],
    ) -> Result<Self, JournalError> {
        let mut journal = Self::new(plan, operation_id);
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            if !line.ends_with(b"\n") {
                break;
            }
            if line.len() > MAX_FRAME_BYTES {
                return Err(JournalError::Noncanonical);
            }
            let frame: Frame<'_> =
                serde_json::from_slice(line).map_err(|_| JournalError::Syntax)?;
            if frame.encoded_line()?.as_bytes() != line {
                return Err(JournalError::Noncanonical);
            }
            if frame.checksum()? != frame.sha256 {
                return Err(JournalError::Checksum);
            }
            if frame.prev_sha256 != journal.previous_checksum {
                return Err(JournalError::PreviousChecksum);
            }
            if frame.op_id != journal.operation_id.0 {
                return Err(JournalError::OperationId);
            }
            if frame.seq != journal.next_sequence() {
                return Err(JournalError::Sequence);
            }
            if frame.step != journal.progress.completed {
                return Err(JournalError::Transition);
            }
            journal.advance(frame.kind, line)?;
        }
        Ok(journal)
    }

    /// Generates the next frame and advances this in-memory writer.
    ///
    /// The caller truncates any torn tail before appending, syncs the complete
    /// frame before proceeding, and discards this writer on an I/O failure.
    ///
    /// # Errors
    /// Refuses a transition that the current prefix and plan cannot make.
    pub fn encode_next(&mut self, kind: EntryKind) -> Result<String, JournalError> {
        let mut frame = Frame {
            kind,
            op_id: &self.operation_id.0,
            prev_sha256: &self.previous_checksum,
            seq: self.next_sequence(),
            sha256: "",
            step: self.progress.completed,
        };
        let checksum = frame.checksum()?;
        frame.sha256 = &checksum;
        let line = frame.encoded_line()?;
        self.advance(kind, line.as_bytes())?;
        Ok(line)
    }

    fn advance(&mut self, kind: EntryKind, line: &[u8]) -> Result<(), JournalError> {
        if self.progress.committed {
            return Err(JournalError::Transition);
        }
        let has_next = self.progress.completed < self.plan.steps().len();
        match (kind, self.progress.pending, has_next) {
            (EntryKind::Intent, false, true) => self.progress.pending = true,
            (EntryKind::Done, true, true) => {
                self.progress.pending = false;
                self.progress.completed += 1;
            }
            (EntryKind::Commit, false, false) => self.progress.committed = true,
            (EntryKind::Intent | EntryKind::Done | EntryKind::Commit, _, _) => {
                return Err(JournalError::Transition);
            }
        }
        self.previous_checksum = digest(line);
        self.valid_bytes += line.len();
        Ok(())
    }

    /// Number of bytes through the last complete frame, including its LF.
    #[must_use]
    pub const fn valid_bytes(&self) -> usize {
        self.valid_bytes
    }

    #[must_use]
    pub const fn progress(&self) -> JournalProgress {
        self.progress
    }

    /// The first frame has sequence 1. Each step uses one intent and one done.
    #[must_use]
    pub fn next_sequence(&self) -> usize {
        self.progress.completed * 2
            + usize::from(self.progress.pending)
            + usize::from(self.progress.committed)
            + 1
    }

    /// Returns core's recovery decision for this validated prefix.
    ///
    /// # Errors
    /// Fails if the prefix cannot belong to this lifecycle plan.
    pub fn recovery(&self) -> Result<Recovery, JournalError> {
        self.plan
            .recovery(self.progress)
            .ok_or(JournalError::Transition)
    }
}
