# Tectrun

Tectrun installs command-line tools for the current user. A short sh or PowerShell bootstrap verifies and launches the Rust engine from the product’s GitHub release. The engine installs, updates and removes the tool.

- [Install, update or uninstall a product](#install-update-or-uninstall-a-product)
- [Configure and publish a product](RELEASE.md#publish-a-product-release)
- [Build from a clean checkout](#build-from-a-clean-checkout)

## When Tectrun fits

Tectrun fits publishers who provide an executable for each supported system. A native Linux package is useful when administrators manage shared installations, dependencies come from the distribution, or users expect updates through their package manager.

| Decision | Tectrun | Native Linux package, such as a DEB or RPM |
|---|---|---|
| Distribution | Download the bootstrap from the product’s GitHub release or use the publisher’s Quick Install block. | Get the package from an enabled software source or install a file supplied by the publisher. |
| Ownership | The engine tracks its executable, legal files and PATH edits for the current user. | The package manager tracks installed files and can manage shared system directories and services. |
| Dependencies | The publisher supplies the executable and documents its dependencies. | The package manager can install declared dependencies from enabled sources. |
| Updates and removal | Run the engine stored with the installation to update or uninstall. Uninstall works offline. | Use the package manager to update or remove the package. |
| Verification | The immutable release carries a GitHub attestation. The bootstrap checks the engine against an embedded SHA-256 digest. The engine verifies the archive and probes the executable before activation. | Follow the package manager’s repository authentication policy and the publisher’s instructions for directly downloaded packages. |

[Verify a Tectrun release and asset](RELEASE.md#verify-a-saved-installer)

## Install, update or uninstall a product

Use the release for an operating system and architecture supported by the publisher. Tectrun targets x86-64 and ARM64 on macOS, Linux and Windows. The macOS minimum is 15. Use POSIX sh on macOS or Linux and Windows PowerShell 5.1 or PowerShell 7 on Windows. Online installation uses `curl` or the system `curl.exe`. The sh bootstrap uses `sha256sum`, `shasum` or `openssl` to verify its engine download.

Windows runtime and macOS 15 qualification are pending for this redesign. [Qualification targets and evidence](QUALIFICATION.md#qualification-targets-and-evidence)

### Use a saved installer

Save `install.sh` or `install.ps1` from the product release. Verify the release with `gh release verify` and the downloaded file with `gh release verify-asset`. Run the saved bootstrap under the account that will use the tool. [Release verification instructions](RELEASE.md#verify-a-saved-installer)

**macOS or Linux**

```sh
sh ./install.sh --install-dir "$HOME/.local/bin" --no-modify-path
```

**Windows**

```powershell
.\install.ps1 --install-dir "$env:LOCALAPPDATA\Programs\my-tool" --no-modify-path
```

These commands choose an explicit location and leave PATH alone. Omit the options for the default installation. Both bootstraps accept the same GNU-style options. Add `--help` for the installer’s options.

The saved installer uses its own release. An explicit `--version vX.Y.Z` or the product’s `*_VERSION` must match that release. A command-line version takes priority over the environment. If the destination already contains an unmanaged executable, the installer refuses by default. It prints a separate command for explicit `--replace-unmanaged`, which preserves the original outside the install directory.

Use `--install-dir` to override the product’s `*_INSTALL_DIR`. With neither set, macOS and Linux use `$XDG_BIN_HOME` when nonempty and otherwise `$HOME/.local/bin`. Windows uses `%LOCALAPPDATA%\Programs\<windows_folder>`, where the publisher supplies the folder name. Use an absolute path below the root of a local filesystem. Directory names cannot contain line breaks. Windows also requires an ordinary drive path with no junction or other reparse-point ancestor.

Set `--no-modify-path` or `*_NO_MODIFY_PATH=1` to leave PATH alone. The engine also leaves PATH alone when other files share the directory. Automatic PATH editing requires directories without colons on Unix and without percent signs or semicolons on Windows. Open a new terminal after a PATH change or run the tool by its printed path.

### Update

The record includes an engine at `.<command>-install/engine/tectrun-engine` inside the installation directory. The Windows filename ends in `.exe`. Run that engine with `update` to select the product release designated Latest on GitHub. Include `--version vX.Y.Z` to select a specific tagged release, including an older one. Check the product’s data compatibility before selecting an older version.

These commands show the engine location for a tool named `my-tool` installed in the explicit directories above.

**macOS or Linux**

```sh
engine="$HOME/.local/bin/.my-tool-install/engine/tectrun-engine"
"$engine" update
```

**Windows**

```powershell
$engine = "$env:LOCALAPPDATA\Programs\my-tool\.my-tool-install\engine\tectrun-engine.exe"
& $engine update
```

An installed engine needs HTTPS access for the update handoff. A verified saved installer for the desired release can also reinstall or select that release against the original directory.

For a specific release, use `update --version v1.2.3` in place of `update`.

### Uninstall

Use the engine path from [Update](#update). The installed copy can uninstall offline.

```sh
"$engine" uninstall
```

```powershell
& $engine uninstall
```

The engine removes the files and PATH edits it can verify as its own. Application data stays in place. The installation directory keeps its persistent product lock. Windows prints the location of a temporary engine copy that can be removed after uninstall exits. If Windows is still using a retired executable, the engine moves it to a reported private directory. Remove that directory after the process using the executable exits.

An explicit `--uninstall` is also accepted. Uninstall ignores an inherited `*_VERSION`. Clear `*_UNINSTALL=1` before running the explicit command. Omit `--version` and `--replace-unmanaged`.

Interrupted operations recover on the next run when the engine can verify the journal and affected files. To remove an installation made by Tectrun 0.3.0 or earlier, use its original installer before installing with the new engine. [Trust and recovery](RELEASE.md#trust-and-recovery)

### Quick Install

Verify the Quick Install file as a release asset. Review its complete contents before pasting the block into sh or PowerShell, or run the verified saved file.

```sh
sh ./quick-install.sh
```

```powershell
.\quick-install.ps1
```

Quick Install selects GitHub’s Latest stable release by default. Use `--version vX.Y.Z` to select a tag explicitly. When a verified handoff cannot confirm completion, the engine prints a retry command that uses the retained verified engine and plan. Check the installed command before retrying. Exit status `3` reports a committed operation with cleanup incomplete. [Quick Install review and rehearsal](RELEASE.md#quick-install-and-manual-review)

### Installer language

English is always available. Publishers can opt into Latvian (`lv`), Arabic (`ar`), Korean (`ko`), Japanese (`ja`), Simplified Chinese (`zh-Hans`), Traditional Chinese (`zh-Hant`), Spanish (`es`) and German (`de`). The engine displays a notice in an enabled language when the translation is machine-assisted and pending review. Bootstrap diagnostics before the engine runs are in English.

Use `--language TAG` to override `TECTRUN_LANG` and the system language preferences. An unsupported or unenabled override selects English. Empty `TECTRUN_LANG` uses automatic selection.

The installed engine uses the product name and enabled languages from its verified record for `--help`. Installed help checks the record without running recovery. If another operation holds the installation lock, wait for it to finish. If recovery is pending or the lock is missing, run an installation operation before requesting installed help.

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

Use the Rust publisher `tectrun` or the [GitHub Action](action.yml). Build your target archives and pass their directory, the [profile](CONFIG.md), the release tag and the full Git object ID used to build the archives. The publisher leaves the original archives in place.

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

A development publisher needs `--engines DIR` to build or verify a bundle. Supply all six target engines in that directory. Asset names follow `tectrun-engine-<tectrun_version>-<os>-<arch>` with `.exe` on Windows. Get the development publisher version with `tectrun --version`. [Contributor qualification](QUALIFICATION.md)

## Source map

| Component | Responsibility |
|---|---|
| [Core](crates/core/) | Product rules, lifecycle decisions, PATH planning and [message catalogs](catalogs/README.md) |
| [Plan](crates/plan/) and [record](crates/record/) | Release-plan and installation-record formats, including the recovery journal |
| [OS adapters](crates/os/) | Downloads, archives, filesystem operations, process control and PATH access |
| [Engine CLI](crates/engine-cli/) and [publisher CLI](crates/builder-cli/) | Installer and publisher commands |
| [Bootstraps](bootstrap/) | sh and PowerShell launchers emitted by the publisher |
| [Tests](tests/) | Qualification suites and an independent Python lifecycle model |

[Licensing and contribution terms](PROJECT-NOTICE.md)
