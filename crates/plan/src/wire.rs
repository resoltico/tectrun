// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use serde::{Deserialize, Serialize};
use tectrun_core::{
    grammar::Version,
    language::Language,
    profile::{
        EngineAsset, Plan, PlanTarget, Platform, Product, ProfileError, Repository, Target,
        TargetKey,
    },
};

use crate::{Error, FORMAT};

#[derive(Deserialize)]
pub(crate) struct Format {
    pub format: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Document {
    engines: Vec<Engine>,
    format: String,
    languages: Vec<String>,
    product: ProductFields,
    product_revision: String,
    product_tag: String,
    repository: RepositoryFields,
    targets: Vec<TargetFields>,
    tectrun_revision: String,
    tectrun_version: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProductFields {
    command: String,
    environment_prefix: String,
    id: String,
    name: String,
    windows_folder: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RepositoryFields {
    name: String,
    owner: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TargetFields {
    arch: String,
    archive_root: Option<String>,
    archive_sha256: String,
    archive_size: u64,
    asset: String,
    executable: String,
    legal_files: Vec<String>,
    libc: Option<String>,
    os: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Engine {
    arch: String,
    os: String,
    sha256: String,
    size: u64,
}

impl From<&Plan> for Document {
    fn from(plan: &Plan) -> Self {
        Self {
            engines: plan.engines.iter().map(Engine::from).collect(),
            format: FORMAT.into(),
            languages: plan
                .languages
                .iter()
                .map(|language| language.tag().into())
                .collect(),
            product: ProductFields::from(&plan.product),
            product_revision: plan.product_revision.as_str().into(),
            product_tag: format!("v{}", plan.product_version),
            repository: RepositoryFields {
                name: plan.repository.name.clone(),
                owner: plan.repository.owner.clone(),
            },
            targets: plan.targets.iter().map(TargetFields::from).collect(),
            tectrun_revision: plan.tectrun_revision.as_str().into(),
            tectrun_version: plan.tectrun_version.to_string(),
        }
    }
}

impl TryFrom<Document> for Plan {
    type Error = Error;

    fn try_from(document: Document) -> Result<Self, Self::Error> {
        if document.format != FORMAT {
            return Err(Error::UnsupportedFormat);
        }
        Ok(Self {
            engines: document
                .engines
                .into_iter()
                .map(EngineAsset::try_from)
                .collect::<Result<_, _>>()?,
            languages: document
                .languages
                .iter()
                .map(|tag| {
                    Language::from_tag(tag).ok_or(Error::InvalidPlan(ProfileError::UnknownLanguage))
                })
                .collect::<Result<_, _>>()?,
            product: document.product.into(),
            product_revision: document
                .product_revision
                .parse()
                .map_err(Error::InvalidMachineValue)?,
            product_version: Version::parse_tag(&document.product_tag)
                .map_err(Error::InvalidMachineValue)?,
            repository: Repository {
                owner: document.repository.owner,
                name: document.repository.name,
            },
            targets: document
                .targets
                .into_iter()
                .map(PlanTarget::try_from)
                .collect::<Result<_, _>>()?,
            tectrun_revision: document
                .tectrun_revision
                .parse()
                .map_err(Error::InvalidMachineValue)?,
            tectrun_version: document
                .tectrun_version
                .parse()
                .map_err(Error::InvalidMachineValue)?,
        })
    }
}

impl From<&Product> for ProductFields {
    fn from(value: &Product) -> Self {
        Self {
            command: value.command.clone(),
            environment_prefix: value.environment_prefix.clone(),
            id: value.id.clone(),
            name: value.name.clone(),
            windows_folder: value.windows_folder.clone(),
        }
    }
}

impl From<ProductFields> for Product {
    fn from(fields: ProductFields) -> Self {
        Self {
            command: fields.command,
            environment_prefix: fields.environment_prefix,
            id: fields.id,
            name: fields.name,
            windows_folder: fields.windows_folder,
        }
    }
}

impl From<&PlanTarget> for TargetFields {
    fn from(row: &PlanTarget) -> Self {
        let target = &row.target;
        let platform = target.key.platform;
        Self {
            arch: platform.arch.name().into(),
            archive_root: target.archive_root.clone(),
            archive_sha256: row.archive_sha256.as_str().into(),
            archive_size: row.archive_size,
            asset: target.asset.clone(),
            executable: target.executable.clone(),
            legal_files: target.legal_files.clone(),
            libc: target.key.libc.map(|libc| libc.name().into()),
            os: platform.os.name().into(),
        }
    }
}

impl TryFrom<TargetFields> for PlanTarget {
    type Error = Error;

    fn try_from(fields: TargetFields) -> Result<Self, Self::Error> {
        Ok(Self {
            archive_sha256: fields
                .archive_sha256
                .parse()
                .map_err(Error::InvalidMachineValue)?,
            archive_size: fields.archive_size,
            target: Target {
                key: TargetKey {
                    platform: parse_platform(&fields.os, &fields.arch)?,
                    libc: fields
                        .libc
                        .as_deref()
                        .map(str::parse)
                        .transpose()
                        .map_err(Error::InvalidPlan)?,
                },
                archive_root: fields.archive_root,
                asset: fields.asset,
                executable: fields.executable,
                legal_files: fields.legal_files,
            },
        })
    }
}

impl From<&EngineAsset> for Engine {
    fn from(value: &EngineAsset) -> Self {
        Self {
            arch: value.platform.arch.name().into(),
            os: value.platform.os.name().into(),
            sha256: value.sha256.as_str().into(),
            size: value.size,
        }
    }
}

impl TryFrom<Engine> for EngineAsset {
    type Error = Error;

    fn try_from(fields: Engine) -> Result<Self, Self::Error> {
        Ok(Self {
            platform: parse_platform(&fields.os, &fields.arch)?,
            sha256: fields.sha256.parse().map_err(Error::InvalidMachineValue)?,
            size: fields.size,
        })
    }
}

fn parse_platform(os: &str, arch: &str) -> Result<Platform, Error> {
    Ok(Platform {
        os: os.parse().map_err(Error::InvalidPlan)?,
        arch: arch.parse().map_err(Error::InvalidPlan)?,
    })
}
