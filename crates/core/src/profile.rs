// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

//! Product, release, and platform rules shared by profile authors and installers.

use alloc::{
    collections::BTreeSet,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::str::FromStr;

use crate::{
    grammar::{
        GrammarError, MAX_LEGAL_FILES, MAX_TEMPLATE_LENGTH, Revision, Sha256, Version,
        normalize_display, normalize_windows_folder, validate_basename, validate_command,
        validate_environment_prefix, validate_product_id,
    },
    language::Language,
};

pub const PROFILE_SCHEMA: i64 = 2;
const MAX_TARGETS: usize = Platform::ALL.len() + 4;
pub const ENGINE_ASSET_PREFIX: &str = "tectrun-engine-";
pub const MAX_ENGINE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
pub const RELEASE_PLAN: &str = "release-plan.json";
pub const INSTALL_SH: &str = "install.sh";
pub const INSTALL_PS1: &str = "install.ps1";
pub const QUICK_INSTALL_SH: &str = "quick-install.sh";
pub const QUICK_INSTALL_PS1: &str = "quick-install.ps1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    ProductId,
    ProductName,
    Command,
    EnvironmentPrefix,
    WindowsFolder,
    Asset,
    ArchiveRoot,
    Executable,
    LegalFile,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileError {
    UnsupportedSchema,
    Invalid { field: Field, reason: GrammarError },
    InvalidRepository,
    UnknownOs,
    UnknownArch,
    UnknownLibc,
    MissingLibc,
    UnexpectedLibc,
    MissingWindowsFolder,
    UnexpectedWindowsFolder,
    InvalidAssetExtension,
    InvalidExecutableExtension,
    EmptyTargets,
    TooManyTargets,
    TooManyLegalFiles,
    DuplicateMember,
    DuplicateTarget,
    DuplicateAsset,
    ReservedAsset,
    UnknownLanguage,
    DuplicateLanguage,
    MissingEnglish,
    DuplicateEngine,
    MissingEngine,
    NoCompatibleTarget,
    InvalidArchiveSize,
    InvalidEngineSize,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Os {
    Macos,
    Linux,
    Windows,
}

impl Os {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Linux => "linux",
            Self::Windows => "windows",
        }
    }

    #[must_use]
    pub const fn executable_extension(self) -> &'static str {
        match self {
            Self::Macos | Self::Linux => "",
            Self::Windows => ".exe",
        }
    }

    #[must_use]
    pub const fn archive_extension(self) -> &'static str {
        match self {
            Self::Macos | Self::Linux => ".tar.gz",
            Self::Windows => ".zip",
        }
    }
}

impl FromStr for Os {
    type Err = ProfileError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        [Self::Macos, Self::Linux, Self::Windows]
            .into_iter()
            .find(|os| os.name() == value)
            .ok_or(ProfileError::UnknownOs)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl Arch {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }
}

impl FromStr for Arch {
    type Err = ProfileError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        [Self::X86_64, Self::Aarch64]
            .into_iter()
            .find(|arch| arch.name() == value)
            .ok_or(ProfileError::UnknownArch)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Libc {
    Gnu,
    Musl,
    Static,
}

impl Libc {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Gnu => "gnu",
            Self::Musl => "musl",
            Self::Static => "static",
        }
    }
}

impl FromStr for Libc {
    type Err = ProfileError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        [Self::Gnu, Self::Musl, Self::Static]
            .into_iter()
            .find(|libc| libc.name() == value)
            .ok_or(ProfileError::UnknownLibc)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Platform {
    pub os: Os,
    pub arch: Arch,
}

impl Platform {
    pub const ALL: [Self; 6] = [
        Self {
            os: Os::Macos,
            arch: Arch::X86_64,
        },
        Self {
            os: Os::Macos,
            arch: Arch::Aarch64,
        },
        Self {
            os: Os::Linux,
            arch: Arch::X86_64,
        },
        Self {
            os: Os::Linux,
            arch: Arch::Aarch64,
        },
        Self {
            os: Os::Windows,
            arch: Arch::X86_64,
        },
        Self {
            os: Os::Windows,
            arch: Arch::Aarch64,
        },
    ];

    #[must_use]
    pub fn engine_asset(self, version: Version) -> String {
        format!(
            "{ENGINE_ASSET_PREFIX}{version}-{}-{}{}",
            self.os.name(),
            self.arch.name(),
            self.os.executable_extension()
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TargetKey {
    pub platform: Platform,
    pub libc: Option<Libc>,
}

impl TargetKey {
    /// # Errors
    /// Returns an error when libc is supplied for a non-Linux target or omitted for Linux.
    pub fn validate(self) -> Result<(), ProfileError> {
        match (self.platform.os, self.libc) {
            (Os::Linux, Some(_)) | (Os::Macos | Os::Windows, None) => Ok(()),
            (Os::Linux, None) => Err(ProfileError::MissingLibc),
            (Os::Macos | Os::Windows, Some(_)) => Err(ProfileError::UnexpectedLibc),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Product {
    pub id: String,
    pub name: String,
    pub command: String,
    pub environment_prefix: String,
    pub windows_folder: Option<String>,
}

impl Product {
    fn normalize(&mut self, windows: bool) -> Result<(), ProfileError> {
        validate_product_id(&self.id).map_err(|reason| invalid(Field::ProductId, reason))?;
        self.name =
            normalize_display(&self.name).map_err(|reason| invalid(Field::ProductName, reason))?;
        validate_command(&self.command).map_err(|reason| invalid(Field::Command, reason))?;
        validate_environment_prefix(&self.environment_prefix)
            .map_err(|reason| invalid(Field::EnvironmentPrefix, reason))?;
        match (windows, &mut self.windows_folder) {
            (true, Some(folder)) => {
                *folder = normalize_windows_folder(folder)
                    .map_err(|reason| invalid(Field::WindowsFolder, reason))?;
                Ok(())
            }
            (false, None) => Ok(()),
            (true, None) => Err(ProfileError::MissingWindowsFolder),
            (false, Some(_)) => Err(ProfileError::UnexpectedWindowsFolder),
        }
    }

    #[must_use]
    pub fn executable_name(&self, os: Os) -> String {
        format!("{}{}", self.command, os.executable_extension())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Repository {
    pub owner: String,
    pub name: String,
}

impl Repository {
    /// GitHub routes repository owners and names without regard to ASCII case.
    #[must_use]
    pub fn same_origin(&self, other: &Self) -> bool {
        self.owner.eq_ignore_ascii_case(&other.owner) && self.name.eq_ignore_ascii_case(&other.name)
    }

    /// # Errors
    /// Returns an error for an invalid GitHub owner or repository component.
    pub fn validate(&self) -> Result<(), ProfileError> {
        let owner = self.owner.as_bytes();
        let name = &self.name;
        if owner.len() > 39
            || !owner.first().is_some_and(u8::is_ascii_alphanumeric)
            || !owner.last().is_some_and(u8::is_ascii_alphanumeric)
            || self.owner.contains("--")
            || !owner
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
            || name.is_empty()
            || name.len() > 100
            || name.ends_with('.')
            || name
                .get(name.len().saturating_sub(4)..)
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".git"))
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err(ProfileError::InvalidRepository);
        }
        Ok(())
    }
}

impl FromStr for Repository {
    type Err = ProfileError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (owner, name) = value
            .split_once('/')
            .ok_or(ProfileError::InvalidRepository)?;
        let repository = Self {
            owner: owner.into(),
            name: name.into(),
        };
        repository.validate()?;
        Ok(repository)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Target {
    pub key: TargetKey,
    pub asset: String,
    pub archive_root: Option<String>,
    pub executable: String,
    pub legal_files: Vec<String>,
}

impl Target {
    fn validate(&self) -> Result<(), ProfileError> {
        self.key.validate()?;
        let os = self.key.platform.os;
        let asset = self.asset.to_ascii_lowercase();
        if asset.starts_with(ENGINE_ASSET_PREFIX)
            || [
                RELEASE_PLAN,
                INSTALL_SH,
                INSTALL_PS1,
                QUICK_INSTALL_SH,
                QUICK_INSTALL_PS1,
            ]
            .contains(&asset.as_str())
        {
            return Err(ProfileError::ReservedAsset);
        }
        validate_basename(&self.asset).map_err(|reason| invalid(Field::Asset, reason))?;
        if !self.asset.ends_with(os.archive_extension()) {
            return Err(ProfileError::InvalidAssetExtension);
        }
        if let Some(root) = &self.archive_root {
            validate_basename(root).map_err(|reason| invalid(Field::ArchiveRoot, reason))?;
        }
        validate_basename(&self.executable).map_err(|reason| invalid(Field::Executable, reason))?;
        if os == Os::Windows
            && !self
                .executable
                .to_ascii_lowercase()
                .ends_with(os.executable_extension())
        {
            return Err(ProfileError::InvalidExecutableExtension);
        }
        if self.legal_files.len() > MAX_LEGAL_FILES {
            return Err(ProfileError::TooManyLegalFiles);
        }
        let mut members = BTreeSet::from([self.executable.to_ascii_lowercase()]);
        for legal in &self.legal_files {
            validate_basename(legal).map_err(|reason| invalid(Field::LegalFile, reason))?;
            if !members.insert(legal.to_ascii_lowercase()) {
                return Err(ProfileError::DuplicateMember);
            }
        }
        Ok(())
    }
}

impl AsRef<Target> for Target {
    fn as_ref(&self) -> &Target {
        self
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TargetDraft {
    pub os: String,
    pub arch: String,
    pub libc: Option<String>,
    pub asset: String,
    pub archive_root: Option<String>,
    pub executable: String,
    pub legal_files: Vec<String>,
}

impl TargetDraft {
    fn resolve(self, version: &str) -> Result<Target, ProfileError> {
        let expand = |pattern: &str, field| {
            if pattern.len() > MAX_TEMPLATE_LENGTH {
                return Err(invalid(field, GrammarError::InvalidToken));
            }
            Ok(pattern.replace("{version}", version))
        };
        Ok(Target {
            key: TargetKey {
                platform: Platform {
                    os: self.os.parse()?,
                    arch: self.arch.parse()?,
                },
                libc: self.libc.as_deref().map(str::parse).transpose()?,
            },
            asset: expand(&self.asset, Field::Asset)?,
            archive_root: self
                .archive_root
                .as_deref()
                .map(|root| expand(root, Field::ArchiveRoot))
                .transpose()?,
            executable: self.executable,
            legal_files: self.legal_files,
        })
    }
}

/// Parsed schema fields. The TOML adapter owns document syntax and unknown-key rejection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileDraft {
    pub schema_version: i64,
    pub product: Product,
    pub repository: String,
    pub enabled_languages: Vec<String>,
    pub targets: Vec<TargetDraft>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profile {
    pub product: Product,
    pub repository: Repository,
    pub targets: Vec<Target>,
    pub languages: Vec<Language>,
}

impl ProfileDraft {
    /// Expands archive templates and normalizes product display text.
    ///
    /// # Errors
    /// Returns an error if the profile violates the schema or a domain rule.
    pub fn validate(self, version: Version) -> Result<Profile, ProfileError> {
        if self.schema_version != PROFILE_SCHEMA {
            return Err(ProfileError::UnsupportedSchema);
        }
        validate_target_count(self.targets.len())?;
        let repository = self.repository.parse()?;
        let version = version.to_string();
        let targets = self
            .targets
            .into_iter()
            .map(|target| target.resolve(&version))
            .collect::<Result<Vec<_>, _>>()?;
        let windows = validate_targets(&targets)?;
        let mut product = self.product;
        product.normalize(windows)?;
        let mut languages = alloc::vec![Language::En];
        let mut english_explicit = false;
        for tag in self.enabled_languages {
            let language = Language::from_tag(&tag).ok_or(ProfileError::UnknownLanguage)?;
            if language == Language::En && !english_explicit {
                english_explicit = true;
            } else if languages.contains(&language) {
                return Err(ProfileError::DuplicateLanguage);
            } else {
                languages.push(language);
            }
        }
        Ok(Profile {
            product,
            repository,
            targets,
            languages,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanTarget {
    pub target: Target,
    pub archive_sha256: Sha256,
    pub archive_size: u64,
}

impl AsRef<Target> for PlanTarget {
    fn as_ref(&self) -> &Target {
        &self.target
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EngineAsset {
    pub platform: Platform,
    pub sha256: Sha256,
    pub size: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    pub product: Product,
    pub repository: Repository,
    pub targets: Vec<PlanTarget>,
    pub engines: Vec<EngineAsset>,
    pub languages: Vec<Language>,
    pub tectrun_version: Version,
    pub tectrun_revision: Revision,
    pub product_version: Version,
    pub product_revision: Revision,
}

impl Plan {
    /// Rechecks the domain rules for a release plan decoded at a trust boundary.
    ///
    /// # Errors
    /// Returns an error if any plan fields violate their product or release contract.
    pub fn validate(&self) -> Result<(), ProfileError> {
        self.repository.validate()?;
        let windows = validate_targets(&self.targets)?;
        let mut canonical_product = self.product.clone();
        canonical_product.normalize(windows)?;
        if canonical_product.name != self.product.name {
            return Err(invalid(Field::ProductName, GrammarError::InvalidDisplay));
        }
        if canonical_product.windows_folder != self.product.windows_folder {
            return Err(invalid(Field::WindowsFolder, GrammarError::InvalidDisplay));
        }
        if !self.languages.contains(&Language::En) {
            return Err(ProfileError::MissingEnglish);
        }
        for (index, language) in self.languages.iter().enumerate() {
            if self.languages[..index].contains(language) {
                return Err(ProfileError::DuplicateLanguage);
            }
        }
        if self
            .targets
            .iter()
            .any(|entry| !(1..=MAX_ARCHIVE_BYTES).contains(&entry.archive_size))
        {
            return Err(ProfileError::InvalidArchiveSize);
        }
        let mut platforms = BTreeSet::new();
        for engine in &self.engines {
            if !(1..=MAX_ENGINE_BYTES).contains(&engine.size) {
                return Err(ProfileError::InvalidEngineSize);
            }
            if !platforms.insert(engine.platform) {
                return Err(ProfileError::DuplicateEngine);
            }
        }
        if platforms.len() != Platform::ALL.len() {
            return Err(ProfileError::MissingEngine);
        }
        Ok(())
    }
}

fn invalid(field: Field, reason: GrammarError) -> ProfileError {
    ProfileError::Invalid { field, reason }
}

fn validate_target_count(count: usize) -> Result<(), ProfileError> {
    match count {
        0 => Err(ProfileError::EmptyTargets),
        1..=MAX_TARGETS => Ok(()),
        _ => Err(ProfileError::TooManyTargets),
    }
}

fn validate_targets<T: AsRef<Target>>(targets: &[T]) -> Result<bool, ProfileError> {
    validate_target_count(targets.len())?;
    let mut keys = BTreeSet::new();
    let mut assets = BTreeSet::new();
    let mut windows = false;
    for target in targets {
        let target = target.as_ref();
        target.validate()?;
        if !keys.insert(target.key) {
            return Err(ProfileError::DuplicateTarget);
        }
        if !assets.insert(target.asset.to_ascii_lowercase()) {
            return Err(ProfileError::DuplicateAsset);
        }
        windows |= target.key.platform.os == Os::Windows;
    }
    Ok(windows)
}

/// Selects an exact libc match ahead of a static Linux target.
/// An unknown libc may select only a static Linux target.
///
/// # Errors
/// Returns an error if the release has no compatible target.
pub fn select_target<T: AsRef<Target>>(
    targets: &[T],
    platform: Platform,
    host_libc: Option<Libc>,
) -> Result<&T, ProfileError> {
    let mut fallback = None;
    for target in targets {
        let key = target.as_ref().key;
        if key.platform != platform {
            continue;
        }
        if platform.os != Os::Linux || (host_libc.is_some() && key.libc == host_libc) {
            return Ok(target);
        }
        if key.libc == Some(Libc::Static) {
            fallback = Some(target);
        }
    }
    fallback.ok_or(ProfileError::NoCompatibleTarget)
}
