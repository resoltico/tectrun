# Changelog

## [Unreleased]

### Action required

- Install into a separate directory when keeping an installation managed by another installer. Tectrun no longer recognizes standalone receipts and can create its own lock before refusing.

### Contributors

- Release metadata pushes that change only `VERSION` or `CHANGELOG.md` skip the duplicate main qualification. PR and tagged release qualification still run. [Qualification](QUALIFICATION.md)
- Model timeout errors show the replay seed and operation prefix for reproducing the scenario.

## [0.4.1] - 2026-12-28

### Action required

- Remove `immutable-releases-token` from calls to the GitHub Action. Enable immutability in the release repository’s Settings and verify the published release. [Release guide](RELEASE.md)

### Fixed

- Refuse installations managed by older shell and PowerShell installers without leaving a lock that prevents their original installers from removing them.

### Contributors

- Publish releases with the built-in Actions token. Successful exact-tag verification and smoke are required before promotion to Latest.

## [0.4.0] - 2026-12-26

### Action required

- Build release bundles with the Rust `tectrun` publisher or GitHub Action. The published builder needs neither Python nor a source checkout.
- Use `schema_version = 2`, remove both manifest fields, declare `libc` for Linux targets, and opt into other `[languages]` as needed. [Profile guide](CONFIG.md)
- Enable immutable releases on product repositories and upload the bundle and archives to a draft before publishing. [Release guide](RELEASE.md)
- Remove older product installations with their original installers before reinstalling. The engine refuses installation records from 0.3.0 and earlier.
- Use GNU-style installer options on Windows. The PowerShell-style parameters and `--public` have been removed.
- Use macOS 15 or later for installation.
- Rename Windows-reserved components in Windows archives and profiles, including `CONIN$`, `CONOUT$`, and names ending in a dot or space.

### Changes

- Installers for macOS, Linux, and Windows use one Rust engine. Short sh and PowerShell launchers verify the engine before passing on arguments.
- The stored engine supports `update` and offline `uninstall`. Uninstall keeps the installation directory and its persistent product lock.
- On Windows, an update or uninstall can retain an in-use executable in a reported private directory. Remove the directory after the process using the executable exits.
- Interrupted installation changes recover on the next run when the journal and affected files can be verified.
- On ext4 with persistent file identity support, recovery can resume a new transaction after the same filesystem is reattached under a different Linux device number.
- The release plan embeds the archive and engine SHA-256 digests. Existing checksum manifests and `bundle.json` are no longer used.
- Linux selects an archive matching the detected libc, with an explicit static fallback.
- Publishers opt into additional languages. Pending machine translations carry a visible notice.
- Commands send results to stdout and diagnostics to stderr. Exit status 3 identifies an operation that committed with cleanup still incomplete.

### Fixed

- The Windows version probe contains helper processes from creation through exit or timeout.
- Published bundle files have explicit permissions and are synced before the directory is published atomically.

### Contributors

- Build the Rust workspace with the pinned toolchain. Python 3.15 runs the qualification harness and independent reference model.
- Dispatch release qualification once on the release tag with `publish=true` to qualify, attest and publish the same candidate.
- Qualification verifies native runner identity and compares independent builds. Failed jobs can be retried using verified replicas from earlier attempts.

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
