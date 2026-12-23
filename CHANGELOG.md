# Changelog

## [Unreleased]

### Contributors

- Qualification now runs once per change: pull requests, merge groups, and pushes to `main` trigger it, while other branch pushes no longer duplicate the pull-request run. The macOS qualification legs assert the operating-system major version, native architecture, and stock shell versions, and record the measured environment.

## [0.3.0] - 2026-12-22

### Action required

- Publishers must test side-effect-free `--version` on each target and link product instructions from the release. [Publisher rehearsal](RELEASE.md#rehearse-the-packaged-executable)
- Remove explicit version and install-only switches from uninstall commands. Uninstall still ignores a version inherited from the environment.
- Choose ordinary Windows paths without reserved device components.
- Keep profile display text within 120 Unicode scalar values after NFC normalization.
- Handle nonzero saved and Quick Install results after commit. If required cleanup fails, the diagnostic identifies what completed and where files or locks remain.

### Changes

- Uninstall explains why PATH stayed unchanged and how to review a past entry after discarding the installation record. Manual cleanup requires a unique, attributable match.
- Install success shows the executable path and exact release link. A version change reports both previous and selected versions, including when selecting an earlier release.
- POSIX uninstall and rollback preserve installer-created startup files when exclusive deletion cannot be established, including empty Fish fragments.

### Fixed

- Build and verify handle otherwise valid boundary-length bundle names. Publication remains atomic and preserves existing output.
- POSIX uninstall preserves edited or ambiguous PATH entries and names the startup files that need manual review.
- Windows prompts for a new terminal only after changing persistent PATH.
- Windows uninstall supplies a recovery record when committed cleanup leaves a private stage. [Stage recovery](RELEASE.md#windows-uninstall-stage-recovery)
- Receipt inventory refusals identify an unexpected member when it can be displayed safely and direct users to preserve the record for inspection.
- Corrected startup PATH limit translations in German, Korean and Spanish, and the German message for unexpected files during Windows uninstall cleanup.

## [0.2.0] - 2026-12-21

### Action required

- Replace affected uutils `mkdir` builds with a conforming provider on PATH before POSIX install, update or uninstall. [POSIX requirements](RELEASE.md#posix-runtime-requirements)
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
- POSIX recovery commands preserve literal backslashes in sh and Fish.
- Installers verify moved receipts and their managed files before printing the recorded directory as recovery advice.
- POSIX installers release their locks when the output pipe closes, including under the Bash 3.2 shell supplied with macOS.
- Both installers retain bounded version-probe samples and render them as UTF-8. Windows version mismatches label stdout and stderr separately.
- Windows version probing preserves the calling PowerShell session’s console input and encoding.
- Quick Install retains the verified script on failure and prints a retry with the exact release and install options. Windows also checks a separate completion record.
- Windows and WSL Git agree on renderer input line endings.
- On Linux, a rejected atomic publication names the operation and preserves the native error.
- POSIX installer help works when external commands are unavailable.

### Contributors

- Qualification uses Pester 6.3.0, Fedora 45 fixtures, and v7 of the checkout and setup-python GitHub Actions.

## [0.1.0] - 2026-12-20

- Public release.
