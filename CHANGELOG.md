# Changelog

## [Unreleased]

### Action required

- Use a fixed `mkdir` on PATH for POSIX install, update and uninstall if the installer refuses your uutils version. [POSIX requirements](RELEASE.md#posix-runtime-requirements)

- Remove `*_UNINSTALL=1` from the environment and use `-Uninstall` on Windows or `--uninstall` on POSIX. Installers now refuse the ambient request before downloading or changing an installation.

- Provide `mkfifo` and `od` on minimal POSIX systems before installing or updating. They support bounded version-probe output and UTF-8 diagnostics.

- Keep checksum manifests in ASCII with LF or CRLF and no BOM. The installers now reject non-ASCII bytes and lone carriage returns.

### Changes

- Install, update, uninstall and Quick Install select among nine embedded languages. Set `TECTRUN_LANG` to override the display language. See [Installer language](README.md#installer-language).

### Fixed

- Concurrent POSIX first installs can complete when the product lock winner did not create the destination. Uninstall preserves directories whose creation the installer could not prove.
- POSIX installers prompt users to open a new terminal only after committing a startup-file PATH entry.
- POSIX installers refuse newline and carriage-return paths resolved through aliases before changing the destination.
- Recovery instructions fit on one line. The POSIX installer asks for a saved copy when its script path spans lines, and Windows Quick Install refuses multiline destinations.
- POSIX recovery commands preserve literal backslashes in sh and Fish. A moved receipt must pass integrity checks before the installer prints its recorded directory.
- POSIX installers release their locks when the output pipe closes, including under the Bash 3.2 shell supplied with macOS.
- Windows version mismatch errors show bounded samples of stdout and stderr.
- Windows installer messages clarify Arabic user PATH outcomes and the Spanish local-drive path requirement.
- Windows and WSL Git agree on renderer input line endings.
- On Linux, a rejected atomic publication names the operation and preserves the native error.
- POSIX installer help works when external commands are unavailable.
- POSIX Quick Install retains the verified script after an unsuccessful child run and prints a retry command that preserves the release tag and public install options.

## [0.1.0] - 2026-12-20

- Public release.
