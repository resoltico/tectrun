# Changelog

## [Unreleased]

### Action required

- Remove `*_UNINSTALL=1` from the environment and use `-Uninstall` on Windows or `--uninstall` on POSIX. Installers now refuse the ambient request before downloading or changing an installation.

- Provide `mkfifo` and `od` on minimal POSIX systems before installing or updating. They support bounded version-probe output and UTF-8 diagnostics.

- Keep checksum manifests in ASCII with LF or CRLF and no BOM. The installers now reject non-ASCII bytes and lone carriage returns.

### Changes

- Install, update, uninstall and Quick Install select among nine embedded languages. Set `TECTRUN_LANG` to override the display language. See [Installer language](README.md#installer-language).

### Fixed

- POSIX installer help works when external commands are unavailable.
- POSIX Quick Install retains the verified script after an unsuccessful child run and prints a retry command that preserves the release tag and public install options.

## [0.1.0] - 2026-12-20

- Public release.
