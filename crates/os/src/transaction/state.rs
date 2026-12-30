// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{io, path::Path};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tectrun_core::lifecycle::{Asset, Operation};

use crate::{fs, path_transaction::PathWork};

use super::Error;

pub(super) const PREPARATION_BYTES: usize = 4096;
pub(super) const MANIFEST_BYTES: usize = 16 * 1024 * 1024;

pub(super) use tectrun_record::record::FileIdentity as Identity;

pub(super) fn transaction_nonce() -> io::Result<[u8; 16]> {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(nonce)
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Preparation {
    pub nonce: [u8; 16],
    pub stage: Identity,
    pub install: Identity,
    pub prior_record: Option<Identity>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum StoredOperation {
    Install,
    Update,
    Reinstall,
    SelectOlder,
    ReplaceUnmanaged,
    Uninstall,
}

impl From<Operation> for StoredOperation {
    fn from(value: Operation) -> Self {
        match value {
            Operation::Install => Self::Install,
            Operation::Update => Self::Update,
            Operation::Reinstall => Self::Reinstall,
            Operation::SelectOlder => Self::SelectOlder,
            Operation::ReplaceUnmanaged => Self::ReplaceUnmanaged,
            Operation::Uninstall => Self::Uninstall,
        }
    }
}

impl From<StoredOperation> for Operation {
    fn from(value: StoredOperation) -> Self {
        match value {
            StoredOperation::Install => Self::Install,
            StoredOperation::Update => Self::Update,
            StoredOperation::Reinstall => Self::Reinstall,
            StoredOperation::SelectOlder => Self::SelectOlder,
            StoredOperation::ReplaceUnmanaged => Self::ReplaceUnmanaged,
            StoredOperation::Uninstall => Self::Uninstall,
        }
    }
}

pub(super) const ASSETS: [Asset; 5] = [
    Asset::Executable,
    Asset::LegalFiles,
    Asset::Engine,
    Asset::Record,
    Asset::RecordDigest,
];

pub(super) fn index(asset: Asset) -> usize {
    match asset {
        Asset::Executable => 0,
        Asset::LegalFiles => 1,
        Asset::Engine => 2,
        Asset::Record => 3,
        Asset::RecordDigest => 4,
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub operation: StoredOperation,
    pub preparation: Preparation,
    pub workspace: Identity,
    pub record: Identity,
    pub active: [Option<Identity>; ASSETS.len()],
    pub candidate: [Option<Identity>; ASSETS.len()],
    pub path: Vec<PathWork>,
}

pub(super) fn canonical_json(value: &impl Serialize, limit: usize) -> Result<Vec<u8>, Error> {
    let mut value = serde_json::to_value(value).map_err(|_| Error::InvalidDescriptor)?;
    value.sort_all_objects();
    let mut bytes = serde_json::to_vec(&value).map_err(|_| Error::InvalidDescriptor)?;
    bytes.push(b'\n');
    if bytes.len() > limit {
        return Err(Error::InvalidDescriptor);
    }
    Ok(bytes)
}

pub(super) fn read<T: Serialize + DeserializeOwned>(
    path: &Path,
    limit: usize,
) -> Result<Option<(T, Vec<u8>)>, Error> {
    let bytes = match fs::read_regular(path, limit) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let value = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidDescriptor)?;
    if canonical_json(&value, limit)? != bytes {
        return Err(Error::InvalidDescriptor);
    }
    Ok(Some((value, bytes)))
}

pub(super) fn exists(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn identity(path: &Path, directory: bool) -> Result<Option<Identity>, Error> {
    identity_for(path, directory, None)
}

pub(super) fn identity_for(
    path: &Path,
    directory: bool,
    expected: Option<Identity>,
) -> Result<Option<Identity>, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if !fs::is_alias(&metadata)
                && ((directory && metadata.is_dir()) || (!directory && metadata.is_file())) =>
        {
            Ok(Some(fs::durable_identity(path, expected)?))
        }
        Ok(_) => Err(Error::Changed(path.to_path_buf())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn require(
    path: &Path,
    expected: Option<Identity>,
    directory: bool,
) -> Result<(), Error> {
    if identity_for(path, directory, expected)? != expected {
        return Err(Error::Changed(path.to_path_buf()));
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn recovery_never_treats_a_local_observation_as_a_persistent_identity() -> Result<(), Error> {
        let directory = Path::new("/proc/sys");
        let local = Identity::from(fs::identity(directory)?);
        assert_eq!(identity(directory, true)?, Some(local));
        require(directory, Some(local), true)?;
        let ext4 = Identity::LinuxExt4 {
            filesystem_uuid: [1; 16],
            inode_generation_handle: [1; 8],
        };
        assert!(matches!(
            require(directory, Some(ext4), true),
            Err(Error::Changed(path)) if path == directory
        ));
        Ok(())
    }

    #[test]
    fn identity_formats_remain_distinct_and_legacy_serialization_is_unchanged() -> io::Result<()> {
        let legacy = Identity::Local {
            device: 42,
            inode: 24,
        };
        assert_eq!(
            serde_json::to_string(&legacy).map_err(io::Error::other)?,
            r#"{"device":42,"inode":24}"#
        );
        let durable = Identity::LinuxExt4 {
            filesystem_uuid: [1; 16],
            inode_generation_handle: [2; 8],
        };
        let mut encoded = serde_json::to_value(durable).map_err(io::Error::other)?;
        assert_eq!(
            serde_json::from_value::<Identity>(encoded.clone()).map_err(io::Error::other)?,
            durable
        );
        encoded["device"] = 42.into();
        encoded["inode"] = 24.into();
        assert!(serde_json::from_value::<Identity>(encoded).is_err());
        Ok(())
    }
}
