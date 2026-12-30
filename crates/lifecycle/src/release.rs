// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Resolve the canonical plan from the product's exact tagged release.

use std::cmp::Ordering;

use tectrun_core::{
    grammar::Version,
    lifecycle::{Selection, Versions},
    outcome::Refusal,
    profile::{EngineAsset, Libc, Plan, PlanTarget, Platform, Repository, select_target},
};
use tectrun_os::{
    cancellation::Cancellation,
    download::{DownloadError, latest_version, read_https},
    libc_detection,
    transaction::Location,
};
use tectrun_plan::{MAX_PLAN_JSON_BYTES, RELEASE_PLAN, decode_json};
use tectrun_record::record::Record;

use crate::{Failure, ownership::check_owner};

#[derive(Clone, Copy)]
pub struct ReleaseIdentity<'a> {
    pub repository: &'a Repository,
    pub id: &'a str,
    pub command: &'a str,
    pub environment_prefix: &'a str,
}

#[derive(Debug)]
pub enum ReleaseError {
    Download(DownloadError),
    Plan(tectrun_plan::Error),
    IdentityMismatch,
    VersionMismatch,
}

impl ReleaseError {
    pub(crate) fn into_failure(self, product_id: &str) -> crate::Failure {
        match self {
            Self::Download(error) => Failure::download(error),
            Self::Plan(error) => {
                Failure::refusal(Refusal::ReleasePlanIntegrity, format!("{error:?}"))
            }
            Self::IdentityMismatch => {
                Failure::refusal(Refusal::SourceRepositoryMismatch, product_id)
            }
            Self::VersionMismatch => Refusal::ReleaseTagMismatch.into(),
        }
    }
}

impl From<DownloadError> for ReleaseError {
    fn from(error: DownloadError) -> Self {
        Self::Download(error)
    }
}

impl From<tectrun_plan::Error> for ReleaseError {
    fn from(error: tectrun_plan::Error) -> Self {
        Self::Plan(error)
    }
}

pub struct SelectedRelease {
    pub plan: Plan,
    pub bytes: Vec<u8>,
}

/// Fetch and bind the canonical plan without acquiring the release engine.
///
/// # Errors
/// Refuses invalid identity, tags and transfer responses.
pub fn select_release(
    source: ReleaseIdentity<'_>,
    version: Option<Version>,
    cancellation: &Cancellation,
) -> Result<SelectedRelease, ReleaseError> {
    let repository = source.repository;
    repository
        .validate()
        .map_err(|_| ReleaseError::IdentityMismatch)?;
    let version = match version {
        Some(version) => version,
        None => latest_version(repository, Some(cancellation))?,
    };
    let url = format!(
        "https://github.com/{}/{}/releases/download/v{version}/{RELEASE_PLAN}",
        repository.owner, repository.name,
    );
    let bytes = read_https(&url, MAX_PLAN_JSON_BYTES, Some(cancellation))?;
    let plan = decode_json(&bytes)?;
    bind_release(&plan, source, version)?;
    Ok(SelectedRelease { plan, bytes })
}

fn bind_release(
    plan: &Plan,
    identity: ReleaseIdentity<'_>,
    version: Version,
) -> Result<(), ReleaseError> {
    if !plan.repository.same_origin(identity.repository)
        || plan.product.id != identity.id
        || plan.product.command != identity.command
        || plan.product.environment_prefix != identity.environment_prefix
    {
        return Err(ReleaseError::IdentityMismatch);
    }
    if plan.product_version != version {
        return Err(ReleaseError::VersionMismatch);
    }
    Ok(())
}

/// The descriptors that can run together on a given host. Build this before
/// acquiring either asset, and independently in a child before it applies work.
pub(crate) struct EligibleRelease<'a> {
    plan: &'a Plan,
    pub(crate) engine: &'a EngineAsset,
    pub(crate) target: &'a PlanTarget,
}

impl<'a> EligibleRelease<'a> {
    pub(crate) fn for_platform(plan: &'a Plan, platform: Platform) -> Result<Self, Failure> {
        Self::for_host(plan, platform, libc_detection::host_libc()?)
    }

    fn for_host(plan: &'a Plan, platform: Platform, libc: Option<Libc>) -> Result<Self, Failure> {
        let system = || format!("{} {}", platform.os.name(), platform.arch.name());
        let target = select_target(&plan.targets, platform, libc)
            .map_err(|_| Failure::refusal(Refusal::UnsupportedTarget, system()))?;
        let engine = plan
            .engines
            .iter()
            .find(|engine| engine.platform == platform)
            .ok_or_else(|| Failure::refusal(Refusal::UnsupportedPlatform, system()))?;
        Ok(Self {
            plan,
            engine,
            target,
        })
    }

    pub(crate) fn compare_installation(
        &self,
        selection: Selection,
        location: &Location,
        record: &Record,
    ) -> Result<Ordering, Failure> {
        check_owner(location, record, Some(self.plan))?;
        let installed = Versions {
            product: Version::parse_tag(&record.version).map_err(Failure::unexpected)?,
            engine: record.engine.version.parse().map_err(Failure::unexpected)?,
        };
        let candidate = Versions {
            product: self.plan.product_version,
            engine: self.plan.tectrun_version,
        };
        selection
            .compare(candidate, installed)
            .map_err(|error| Failure::from(Refusal::Installation(error)))
    }
}

#[cfg(test)]
mod tests {
    use tectrun_core::profile::{Arch, Os};

    use super::*;

    const PLATFORM: Platform = Platform {
        os: Os::Linux,
        arch: Arch::X86_64,
    };
    const PLAN: &[u8] = include_bytes!("../../../tests/cases/plans/release.json");

    fn source(repository: &Repository) -> ReleaseIdentity<'_> {
        ReleaseIdentity {
            repository,
            id: "fixture",
            command: "fixture",
            environment_prefix: "FIXTURE",
        }
    }
    #[test]
    fn binds_only_matching_release_identity_and_tag() -> Result<(), ReleaseError> {
        let plan = decode_json(PLAN)?;
        let repository = Repository {
            owner: "fixture".into(),
            name: ".GitHub".into(),
        };
        let identity = source(&repository);
        let tag = Version::parse_tag("v1.2.3").unwrap_or_else(|_| panic!("valid fixture tag"));
        bind_release(&plan, identity, tag)?;

        let different_repo = Repository {
            owner: "other".into(),
            name: ".GitHub".into(),
        };
        for wrong in [
            source(&different_repo),
            ReleaseIdentity {
                id: "other",
                ..identity
            },
            ReleaseIdentity {
                command: "different",
                ..identity
            },
            ReleaseIdentity {
                environment_prefix: "OTHER",
                ..identity
            },
        ] {
            assert!(matches!(
                bind_release(&plan, wrong, tag),
                Err(ReleaseError::IdentityMismatch)
            ));
        }
        let Ok(wrong_tag) = Version::parse_tag("v1.2.4") else {
            panic!("valid mismatched tag")
        };
        assert!(matches!(
            bind_release(&plan, identity, wrong_tag),
            Err(ReleaseError::VersionMismatch)
        ));
        Ok(())
    }

    #[test]
    fn host_eligibility_requires_the_product_target_and_prefers_exact_linux_libc()
    -> Result<(), ReleaseError> {
        let mut plan = decode_json(PLAN)?;
        let eligible = EligibleRelease::for_host(&plan, PLATFORM, Some(Libc::Musl))
            .unwrap_or_else(|error| panic!("the exact musl target is compatible: {error:?}"));
        assert_eq!(eligible.target.target.key.libc, Some(Libc::Musl));
        assert_eq!(
            eligible.engine.sha256.as_str(),
            "0000000000000000000000000000000000000000000000000000000000000003"
        );
        let macos = Platform {
            os: Os::Macos,
            ..PLATFORM
        };
        for (platform, libc) in [(macos, None), (PLATFORM, None), (PLATFORM, Some(Libc::Gnu))] {
            assert!(matches!(
                EligibleRelease::for_host(&plan, platform, libc),
                Err(Failure::Refusal(Refusal::UnsupportedTarget, _))
            ));
        }

        let mut static_target = plan.targets[0].clone();
        static_target.target.key.libc = Some(Libc::Static);
        static_target.target.asset = "fixture-static.tar.gz".into();
        plan.targets.insert(0, static_target);
        for (libc, expected) in [
            (None, Libc::Static),
            (Some(Libc::Gnu), Libc::Static),
            (Some(Libc::Musl), Libc::Musl),
        ] {
            let eligible = EligibleRelease::for_host(&plan, PLATFORM, libc)
                .unwrap_or_else(|error| panic!("a compatible libc was declared: {error:?}"));
            assert_eq!(eligible.target.target.key.libc, Some(expected));
        }
        Ok(())
    }
}
