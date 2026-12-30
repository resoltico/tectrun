// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Lifecycle admission and the ordered, reversible effects of an operation.

use alloc::vec::Vec;
use core::cmp::Ordering;

use crate::grammar::{MAX_PATH_EDITS, Version};

/// Observed ownership under the product lock, after recovering any prior operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Installation {
    Absent,
    Unmanaged,
    Managed,
    Tampered,
    NonRegularTarget,
    UnreadableExecutable,
}

/// Capabilities shared by saved launchers and the installed engine.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Capability {
    #[default]
    Install,
    Update,
    Uninstall,
    Status,
}

impl Capability {
    pub const ALL: [Self; 4] = [Self::Install, Self::Update, Self::Uninstall, Self::Status];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Update => "update",
            Self::Uninstall => "uninstall",
            Self::Status => "status",
        }
    }

    #[must_use]
    pub const fn selects_release(self) -> bool {
        matches!(self, Self::Install | Self::Update)
    }

    #[must_use]
    pub const fn changes_installation(self) -> bool {
        !matches!(self, Self::Status)
    }
}

/// The origin of the selection controls whether it can replace a newer install.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Selection {
    Latest,
    Exact,
    Saved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Versions {
    pub product: Version,
    pub engine: Version,
}

impl Selection {
    /// Compare both versions against an authoritative installation.
    ///
    /// # Errors
    /// An implicit selection cannot decrease either installed version.
    pub fn compare(self, candidate: Versions, installed: Versions) -> Result<Ordering, Refusal> {
        let product = candidate.product.cmp(&installed.product);
        let engine = candidate.engine.cmp(&installed.engine);
        if product == Ordering::Less || engine == Ordering::Less {
            if self == Self::Latest {
                return Err(Refusal::ImplicitDowngrade);
            }
            return Ok(Ordering::Less);
        }
        Ok(product.then(engine))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Install {
        /// The requested version compared with the installed version, if any.
        version: Ordering,
        replace_unmanaged: bool,
    },
    Uninstall,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Install,
    Update,
    Reinstall,
    SelectOlder,
    ReplaceUnmanaged,
    Uninstall,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    NotInstalled,
    UnmanagedExecutable,
    OwnershipChanged,
    NonRegularTarget,
    UnreadableExecutable,
    TooManyPathEdits,
    ImplicitDowngrade,
}

/// Choose an operation from already validated ownership and version facts.
///
/// # Errors
/// Refuses a changed installation, an unmanaged executable without permission
/// to replace it, or an uninstall without an owned installation.
pub fn classify(installation: Installation, request: Request) -> Result<Operation, Refusal> {
    match installation {
        Installation::Absent => match request {
            Request::Install { .. } => Ok(Operation::Install),
            Request::Uninstall => Err(Refusal::NotInstalled),
        },
        Installation::Unmanaged => match request {
            Request::Install {
                replace_unmanaged: true,
                ..
            } => Ok(Operation::ReplaceUnmanaged),
            Request::Install {
                replace_unmanaged: false,
                ..
            }
            | Request::Uninstall => Err(Refusal::UnmanagedExecutable),
        },
        Installation::Managed => match request {
            Request::Install { version, .. } => Ok(match version {
                Ordering::Less => Operation::SelectOlder,
                Ordering::Equal => Operation::Reinstall,
                Ordering::Greater => Operation::Update,
            }),
            Request::Uninstall => Ok(Operation::Uninstall),
        },
        Installation::Tampered => Err(Refusal::OwnershipChanged),
        Installation::NonRegularTarget => Err(Refusal::NonRegularTarget),
        Installation::UnreadableExecutable => Err(Refusal::UnreadableExecutable),
    }
}

/// Independently movable parts of an installation. The journal and lock stay in place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Asset {
    Executable,
    LegalFiles,
    Engine,
    Record,
    RecordDigest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Slot {
    Active,
    Candidate,
    Retired,
    /// A sibling of the install directory which survives a committed replacement.
    UnmanagedBackup,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    Move {
        asset: Asset,
        from: Slot,
        to: Slot,
    },
    /// Write the planned postimage for this PATH edit.
    ApplyPath(usize),
    /// Undo this PATH edit from a durable preimage, preserving unrelated changes.
    RestorePath(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Step {
    pub apply: Effect,
    pub undo: Effect,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Plan {
    operation: Operation,
    steps: Vec<Step>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JournalProgress {
    /// The length of the contiguous prefix with durable done records.
    pub completed: usize,
    /// The next step has an intent but no done record.
    pub pending: bool,
    pub committed: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Recovery {
    RollBack(Vec<Effect>),
    /// The effects are durable. Discard transaction staging and, for an
    /// uninstall, the empty record directory. The product lock persists.
    RollForward,
}

impl Plan {
    /// Build the effects to apply before committing. The adapter stages the
    /// candidates, PATH preimages and expected identities durably before the
    /// first intent. The legal-files slot represents a directory even when empty.
    ///
    /// # Errors
    /// Refuses a PATH edit count above the record limit.
    pub fn new(operation: Operation, path_edits: usize) -> Result<Self, Refusal> {
        const ASSETS: [Asset; 5] = [
            Asset::Executable,
            Asset::LegalFiles,
            Asset::Engine,
            Asset::Record,
            Asset::RecordDigest,
        ];
        if path_edits > MAX_PATH_EDITS {
            return Err(Refusal::TooManyPathEdits);
        }
        let mut plan = Self {
            operation,
            steps: Vec::new(),
        };
        match operation {
            Operation::Install => {}
            Operation::ReplaceUnmanaged => {
                plan.move_asset(Asset::Executable, Slot::Active, Slot::UnmanagedBackup);
            }
            Operation::Update
            | Operation::Reinstall
            | Operation::SelectOlder
            | Operation::Uninstall => {
                for asset in ASSETS {
                    plan.move_asset(asset, Slot::Active, Slot::Retired);
                }
            }
        }
        if operation != Operation::Uninstall {
            for asset in ASSETS {
                plan.move_asset(asset, Slot::Candidate, Slot::Active);
            }
        }
        let path_steps = (0..path_edits).map(|index| Step {
            apply: Effect::ApplyPath(index),
            undo: Effect::RestorePath(index),
        });
        if operation == Operation::Uninstall {
            plan.steps.splice(..0, path_steps);
        } else {
            plan.steps.extend(path_steps);
        }
        Ok(plan)
    }

    fn move_asset(&mut self, asset: Asset, from: Slot, to: Slot) {
        self.steps.push(Step {
            apply: Effect::Move { asset, from, to },
            undo: Effect::Move {
                asset,
                from: to,
                to: from,
            },
        });
    }

    #[must_use]
    pub const fn operation(&self) -> Operation {
        self.operation
    }

    #[must_use]
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// Resolve a structurally validated journal. A pending intent can mean
    /// either the effect completed before the crash or it never ran. Each undo
    /// must therefore also accept its already-restored state, checking both
    /// slots against the staged identities before moving or deleting anything.
    /// Returns `None` if the journal does not describe a prefix of this plan.
    #[must_use]
    pub fn recovery(&self, progress: JournalProgress) -> Option<Recovery> {
        let attempted = progress
            .completed
            .checked_add(usize::from(progress.pending))?;
        let prefix = self.steps.get(..attempted)?;
        if progress.committed {
            return (!progress.pending && attempted == self.steps.len())
                .then_some(Recovery::RollForward);
        }
        Some(Recovery::RollBack(
            prefix.iter().rev().map(|step| step.undo).collect(),
        ))
    }
}
