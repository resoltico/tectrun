// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Status snapshots and optional online comparisons.

use std::{cmp::Ordering, path::PathBuf};

use tectrun_core::{
    grammar::Version,
    lifecycle::{Installation, Selection},
    outcome::Refusal,
    profile::Platform,
};
use tectrun_os::{
    cancellation::Cancellation, path_transaction::PathObservation, transaction::Location,
};
use tectrun_record::record::Record;

use crate::{
    Failure, Profile,
    release::{EligibleRelease, ReleaseIdentity, select_release},
    status::{self, Status},
};
pub use tectrun_os::transaction::PendingPaths;

pub struct OnlineRelease {
    pub product: Version,
    pub engine: Version,
    pub availability: ReleaseAvailability,
}

pub enum ReleaseAvailability {
    UpdateAvailable,
    UpToDate,
    Unavailable(Failure),
}

pub enum StatusView {
    Vacant {
        installation: Installation,
        locked: bool,
    },
    Installed {
        profile: Profile,
        version: String,
        engine: String,
        path: Vec<PathObservation>,
        latest: Option<Result<OnlineRelease, Failure>>,
    },
    PendingRecovery(PendingPaths),
    CommittedCleanupPending(PendingPaths),
}

pub struct StatusReport {
    pub directory: PathBuf,
    pub view: StatusView,
}

impl StatusReport {
    pub(crate) fn read(
        location: &Location,
        platform: Platform,
        online: bool,
    ) -> Result<Self, Failure> {
        let directory = location.install_dir().to_owned();
        let view = match status::status(location)? {
            Status::Vacant {
                installation,
                locked,
            } => StatusView::Vacant {
                installation,
                locked,
            },
            Status::Installed { record, path } => {
                let latest = online.then(|| compare_latest(location, &record, platform));
                StatusView::Installed {
                    profile: Profile::from_record(&record),
                    version: record.version,
                    engine: record.engine.version,
                    path,
                    latest,
                }
            }
            Status::Busy => return Err(Refusal::InstallationBusy.into()),
            Status::Unverified(kind) => {
                return Err(Failure::refusal(kind, directory.to_string_lossy()));
            }
            Status::PendingRecovery(paths) => StatusView::PendingRecovery(paths),
            Status::CommittedCleanupPending(paths) => StatusView::CommittedCleanupPending(paths),
        };
        Ok(Self { directory, view })
    }
}

fn compare_latest(
    location: &Location,
    record: &Record,
    platform: Platform,
) -> Result<OnlineRelease, Failure> {
    let repository = record
        .product
        .repository
        .parse()
        .map_err(Failure::unexpected)?;
    let source = ReleaseIdentity {
        repository: &repository,
        id: &record.product.id,
        command: &record.product.command,
        environment_prefix: &record.product.environment_prefix,
    };
    let cancellation = Cancellation::install_for_process()?;
    let plan = select_release(source, None, &cancellation)
        .map_err(|error| error.into_failure(source.id))?
        .plan;
    let availability = match EligibleRelease::for_platform(&plan, platform)
        .and_then(|eligible| eligible.compare_installation(Selection::Latest, location, record))
    {
        Ok(Ordering::Greater) => ReleaseAvailability::UpdateAvailable,
        Ok(Ordering::Equal) => ReleaseAvailability::UpToDate,
        Ok(Ordering::Less) => unreachable!("Latest refuses version decreases"),
        Err(error) => ReleaseAvailability::Unavailable(error),
    };
    Ok(OnlineRelease {
        product: plan.product_version,
        engine: plan.tectrun_version,
        availability,
    })
}
