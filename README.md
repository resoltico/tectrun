# Tectrun

Tectrun installs command-line tools for the current user. To install a tool, download its installer from the tool’s own GitHub release. The installer selects and verifies the engine for your machine. Publishers use the separate `tectrun` command or GitHub Action to build those installers.

- [Install, update or uninstall a product](#install-update-or-uninstall-a-product)
- [Configure and publish a product](RELEASE.md#publish-a-product-release)
- [Build from a clean checkout](#build-from-a-clean-checkout)

## When Tectrun fits

Tectrun fits publishers who provide an executable for each supported system. A native Linux package is useful when administrators manage shared installations, dependencies come from the distribution, or users expect updates through their package manager.

| Decision | Tectrun | Native Linux package, such as a DEB or RPM |
|---|---|---|
| Distribution | Download the bootstrap from the product’s GitHub release or use the publisher’s Quick Install block. | Get the package from an enabled software source or install a file supplied by the publisher. |
| Installation scope | The engine tracks the executable, legal files and command search settings for the current user. | The system package manager tracks installed files and can manage shared system directories and services. |
| Dependencies | The publisher supplies the executable and documents its dependencies. | The package manager can install declared dependencies from enabled sources. |
| Updates and removal | Run the engine stored with the installation to update or uninstall. Uninstall works offline. | Use the package manager to update or remove the package. |
| Verification | Publish through an immutable GitHub release to get a release attestation. The installer checks the engine and product archive against the release plan’s byte counts and SHA-256 digests, then checks the executable’s reported version before installing it. | Follow the package manager’s repository authentication policy and the publisher’s instructions for directly downloaded packages. |

[Verify a Tectrun release and asset](RELEASE.md#verify-a-saved-installer)

## Install, update or uninstall a product

Check which systems the product supports. Tectrun can serve x86-64 and ARM64 on Linux, macOS 15 or later, and Windows with Windows PowerShell 5.1 or PowerShell 7. The launcher selects your processor type. Online installation uses system curl on macOS and Windows and curl on PATH on Linux. The Windows bootstrap needs system curl 8.4.0 or later for HTTPS. The sh launcher also uses `sha256sum`, `shasum` or `openssl` to verify the engine download.

### Use a saved installer

Save `install.sh` for macOS or Linux, or `install.ps1` for Windows, from the product release. Verify the release and the saved file with GitHub CLI. Open a terminal in the folder containing the download and run the command for your system under the account that will use the tool. [Release verification instructions](RELEASE.md#verify-a-saved-installer)

**macOS or Linux**

```sh
sh ./install.sh
```

**Windows**

```powershell
.\install.ps1
```

The installer prints the installed executable’s path and the update and uninstall commands for that location. Add `--help` to see the available options. Both launchers use the same option spelling.

The saved installer uses its own release. An explicit `--version vX.Y.Z` or the product’s `*_VERSION` must match that release. A command-line version takes priority over the environment. If the destination already contains an unmanaged executable, the installer refuses by default. It prints a separate command for explicit `--replace-unmanaged`, which preserves the original outside the install directory.

Tectrun refuses unverified installation state. If reserved installation files exist without the established product lock, use a separate directory or remove the existing installation with its original installer before reusing its directory.

Use `--install-dir` to override the product’s `*_INSTALL_DIR`. With neither set, macOS and Linux use `$XDG_BIN_HOME` when nonempty and otherwise `$HOME/.local/bin`. Windows uses `%LOCALAPPDATA%\Programs\<windows_folder>`. The publisher’s folder name can differ from the installed command. Use an absolute path below the root of a local filesystem. Directory names cannot contain line breaks. Windows also requires an ordinary drive path with no junction or other reparse-point ancestor.

PATH is the list of folders your terminal searches for commands. Set `--no-modify-path` or `*_NO_MODIFY_PATH=1` to leave it alone. The engine also leaves it alone when other files share the directory. Automatic edits require directories without colons on Unix and without percent signs or semicolons on Windows. If the command is unavailable, open a new terminal after a PATH change or use the full path the installer printed after `Installed at`.

### Update

The record includes an engine at `.<command>-install/engine/tectrun-engine` inside the installation directory. The Windows filename ends in `.exe`. Run that engine with `update` to select the product release designated Latest on GitHub. An implicit Latest selection refuses to decrease either the installed product version or the installed Tectrun engine version. Include `--version vX.Y.Z` to select a specific tagged release, including an older one. Check the product’s data compatibility before selecting an older version.

These commands assume the command is `my-tool` and the Windows publisher folder is also `my-tool`. Replace the installation directory if you chose a custom destination.

**macOS or Linux**

```sh
engine="${XDG_BIN_HOME:-$HOME/.local/bin}/.my-tool-install/engine/tectrun-engine"
"$engine" update
```

**Windows**

```powershell
$engine = "$env:LOCALAPPDATA\Programs\my-tool\.my-tool-install\engine\tectrun-engine.exe"
& $engine update
```

An installed engine needs HTTPS access for the update handoff. A verified saved installer for the desired release can also reinstall or select that release against the original directory.

For a specific release, use `update --version v1.2.3` in place of `update`. To replace an unmanaged executable, use a verified installer or Quick Install with `--replace-unmanaged`.

### Inspect installation status

Run the installed engine from the update examples with `status`. It reports verified versions, the installation directory, and whether each recorded PATH edit is present, missing, edited, or unverifiable in the current configuration. This checks startup files or Windows user PATH configuration, independently of the current shell’s PATH. It also reports a busy lock, unverified ownership, or pending recovery when it cannot verify an active installation. Verified transaction staging and journal locations appear when available. The local observation does not modify files, run the product, or contact GitHub. Add `--online` to check GitHub Latest against that snapshot, including the native target and applicable version floors. An update checks eligibility again under the product lock.

A saved installer also accepts `status`. Its bootstrap must acquire and verify the engine first. Set the product’s `*_DOWNLOAD_BASE` to a local mirror containing the exact engine asset for offline use.

### Uninstall

The installed engine can uninstall offline. Replace the example command and destination with the values for your installation.

**macOS or Linux**

```sh
"${XDG_BIN_HOME:-$HOME/.local/bin}/.my-tool-install/engine/tectrun-engine" uninstall
```

**Windows**

```powershell
& "$env:LOCALAPPDATA\Programs\my-tool\.my-tool-install\engine\tectrun-engine.exe" uninstall
```

The engine removes the files and PATH edits it can verify as its own. Application data stays in place. The installation directory keeps its persistent product lock. Windows runs removal from a verified temporary engine copy. If any private files remain, the engine reports their location. If Windows is still using a retired executable, the engine moves it to a reported private directory. Remove that directory after the process using the executable exits.

An explicit `--uninstall` is also accepted. Uninstall ignores an inherited `*_VERSION`. Clear `*_UNINSTALL=1` before running the explicit command. Omit `--version` and `--replace-unmanaged`.

Interrupted operations recover on the next run when the engine can verify the journal and affected files. The engine requires an installation record it recognizes before removing managed files. [Trust and recovery](RELEASE.md#trust-and-recovery)

### Quick Install

Download the Quick Install file for your system from the product’s release page and verify it as a release asset. Run the verified file from its folder. If the publisher provides a block to paste, review it in full before running it.

```sh
sh ./quick-install.sh
```

```powershell
.\quick-install.ps1
```

Quick Install selects GitHub’s Latest stable release by default. To choose another tag, add `--version v1.2.3` when running the saved file, using the tag you want. If the child operation cannot be confirmed, inspect installation status before deciding whether to run it again. When a retry command is offered, it preserves the original Latest or exact-tag selection intent. Exit status `3` means the operation completed and some cleanup remains. [Quick Install review and rehearsal](RELEASE.md#quick-install-and-manual-review)

### Installer language

English is always available. Publishers can opt into Latvian (`lv`), Arabic (`ar`), Korean (`ko`), Japanese (`ja`), Simplified Chinese (`zh-Hans`), Traditional Chinese (`zh-Hant`), Spanish (`es`) and German (`de`). The engine displays a notice in an enabled language when the translation is machine-assisted and pending review. Bootstrap diagnostics before the engine runs are in English.

Use `--language TAG` to override `TECTRUN_LANG` and the system language preferences. An unsupported or unenabled override selects English. Empty `TECTRUN_LANG` uses automatic selection.

The installed engine uses the product name and enabled languages from its verified record for `--help`. General Tectrun help is available when the record is missing, unverified, or busy.

```sh
sh ./install.sh --help --language ja
```

```powershell
.\install.ps1 --help --language ja
```

[Publisher language settings](CONFIG.md#languages)

### Mirrors and troubleshooting

Set the product’s `*_DOWNLOAD_BASE` to an HTTPS directory or an absolute local directory. For an offline saved install, put the release engine assets and product archives together in the mirror and run the verified saved bootstrap. The embedded digests still apply. [Release trust and mirrors](RELEASE.md#trust-and-recovery)

- If a Unix `TMPDIR` cannot run executables, the sh bootstrap tries `$HOME/.cache/tectrun`. Use a temporary location that permits execution if both fail.
- Browser-saved macOS files can carry quarantine metadata and be subject to Gatekeeper. Follow your organization’s policy for verified downloads. [Apple platform security](https://support.apple.com/guide/security/gatekeeper-and-runtime-protection-sec5599b66df/web)
- The Windows bootstrap stages its engine under `%LOCALAPPDATA%\Temp`. If PowerShell blocks a saved script, inspect `Get-ExecutionPolicy -List` and follow your organization’s policy for reviewed scripts. [PowerShell execution policies](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_execution_policies)
- If WSL refuses an atomic move on a Windows-mounted filesystem, choose a directory on the Linux filesystem. Product locking requires a local filesystem.

## Publish a product

Set up the [verified `tectrun` publisher](RELEASE.md#build-with-the-cli) or use the [GitHub Action](action.yml). Build your target archives and pass their directory, the [profile](CONFIG.md), the release tag and the full Git object ID used to build the archives. The publisher leaves the original archives in place. These commands assume the verified publisher is on PATH.

```sh
tectrun build --profile tectrun.toml --tag v1.2.3 \
    --product-revision aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \
    --archives archives --output dist
tectrun verify --profile tectrun.toml --tag v1.2.3 \
    --product-revision aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \
    --archives archives --output dist
```

The output contains the saved and Quick Install bootstraps for sh and PowerShell, six engine assets and `release-plan.json`. Upload the output and product archives to a draft on a repository with immutable releases enabled. [Product release checklist](RELEASE.md#publish-a-product-release)

## Build from a clean checkout

Build the workspace with the pinned Rust toolchain. Python 3.15 is used by the qualification harness and reference model.

```sh
git clone https://github.com/resoltico/tectrun.git
cd tectrun
cargo build --locked --workspace
```

A development publisher needs `--engines DIR` to build or verify a bundle. Supply all six target engines in that directory. Asset names follow `tectrun-engine-<tectrun_version>-<os>-<arch>` with `.exe` on Windows. Get the development publisher version with `target/debug/tectrun --version` or `.\target\debug\tectrun.exe --version` in PowerShell. [Contributor qualification](QUALIFICATION.md)

## Source map

| Component | Responsibility |
|---|---|
| [Core](crates/core/) | Product rules, lifecycle decisions, PATH planning and [message catalogs](catalogs/README.md) |
| [Plan](crates/plan/) and [record](crates/record/) | Release-plan and installation-record formats, including the recovery journal |
| [Lifecycle](crates/lifecycle/) and [publisher](crates/publisher/) | Installation and bundle orchestration |
| [OS adapters](crates/os/) | Downloads, archives, filesystem operations, process control and PATH access |
| [Engine CLI](crates/engine-cli/) and [publisher CLI](crates/builder-cli/) | Installer and publisher commands |
| [Bootstraps](bootstrap/) | sh and PowerShell launchers emitted by the publisher |
| [Tests](tests/) | Qualification suites and an independent Python lifecycle model |

[Licensing and contribution terms](PROJECT-NOTICE.md)
