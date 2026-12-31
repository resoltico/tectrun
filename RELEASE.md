# Product integration and release verification

Use this guide to publish a product with Tectrun. For the release of Tectrun itself, see [Tectrun source qualification](QUALIFICATION.md#qualify-and-publish-a-tectrun-source-tag).

## Publish a product release

1. Commit a [schema-2 profile](CONFIG.md) in the product repository. Build the final archives for every declared target from the same commit, record that full Git object ID, and choose a stable product tag such as `v1.2.3`. [Rehearse the packaged executable](#rehearse-the-packaged-executable) on each supported target.
2. Enable immutable releases in the product repository. Build installers from the final archive bytes and verify the resulting bundle. Keep the profile, exact archive and bundle bytes, and source revisions with the release evidence. [GitHub immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases)
3. Create a draft for the product tag, then attach the product archives and the verified bundle. Include the legal notices and corresponding source required by the license. Link the product's operating instructions from the release page. Verify the uploaded draft against the qualified bytes, then publish the exact tag without making it Latest. GitHub locks the assets and tag and creates a release attestation when immutability is enabled. [GitHub draft releases](https://docs.github.com/en/repositories/releasing-projects-on-github/managing-releases-in-a-repository) · [Project notices](PROJECT-NOTICE.md)
4. Verify the release is immutable and check its attestation and exact-tag assets. Smoke-test install, update and offline uninstall on the supported systems before promoting the release to Latest. Check Quick Install against Latest before sharing its paste block. [Verify a saved installer](#verify-a-saved-installer)

### Build with GitHub Actions

In the product workflow, check out the product commit and build the archives first. Pin the Action to a full reviewed Tectrun commit SHA in place of `REVIEWED_TECTRUN_COMMIT`. The build job needs Bash, curl, GitHub CLI with release and attestation verification, and `contents: read`. Pass the verified bundle to the job that uploads the release assets.

```yaml
- uses: resoltico/tectrun@REVIEWED_TECTRUN_COMMIT
  with:
    tectrun-tag: VERIFIED_TECTRUN_TAG
    profile: tectrun.toml
    tag: v1.2.3
    product-revision: ${{ github.sha }}
    archives: dist
    output: installer-bundle
```

Replace `VERIFIED_TECTRUN_TAG` with the exact stable Tectrun tag whose builder and engine set you qualified. The product’s release owner maintains both the reviewed Action SHA and the builder tag, and tests both pin updates together. `tag` selects the product release. `profile` defaults to `tectrun.toml` and `product-revision` defaults to the current workflow commit. Set `product-revision` explicitly when the archives came from a different commit. `output` must be a new directory with an existing parent. The Action verifies the Tectrun release and the publisher's build attestation, then runs `build` and `verify`. [Action inputs](action.yml)

Enable immutable releases once in the destination repository’s Settings. The Action builds and verifies the bundle using the workflow token. Verify actual immutability and the release attestation after publishing the exact tag. [GitHub immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases)

### Build with the CLI

Download the publisher for your operating system and architecture from [Tectrun releases](https://github.com/resoltico/tectrun/releases). Choose an asset named `tectrun-<version>-<os>-<arch>`, with `.exe` on Windows. The OS is `linux`, `macos` or `windows`, and the architecture is `x86_64` or `aarch64`. Keep the published basename while verifying the file.

Set `tectrun_tag` to an exact published Tectrun tag that supports the plan generation you are publishing. This example verifies the Linux x86-64 publisher from the product checkout. To rehearse the current plan generation before publication, use the [development build instructions](README.md#build-from-a-clean-checkout). [GitHub release verification](https://docs.github.com/en/code-security/how-tos/secure-your-supply-chain/secure-your-dependencies/verify-release-integrity) · [Build attestation verification](https://cli.github.com/manual/gh_attestation_verify)

```sh
: "${tectrun_tag:?Set the exact Tectrun publisher tag}"
publisher=tectrun-${tectrun_tag#v}-linux-x86_64
gh release verify "$tectrun_tag" --repo resoltico/tectrun &&
    gh release download "$tectrun_tag" --repo resoltico/tectrun --pattern "$publisher" &&
    gh release verify-asset "$tectrun_tag" "./$publisher" --repo resoltico/tectrun &&
    gh attestation verify "./$publisher" --repo resoltico/tectrun \
        --signer-workflow resoltico/tectrun/.github/workflows/release-qualification.yml \
        --source-ref "refs/tags/$tectrun_tag" --deny-self-hosted-runners &&
    chmod u+x "./$publisher"
```

After verification succeeds, use the same release identity and final archive directory for both commands. The example uses the current checkout’s revision. If another commit produced the archives, use that commit’s full Git object ID instead. The revision is the publisher’s assertion about the archives’ source.

```sh
product_revision=$(git rev-parse --verify HEAD)
"./$publisher" build --profile tectrun.toml --tag v1.2.3 \
    --product-revision "$product_revision" --archives dist --output installer-bundle &&
    "./$publisher" verify --profile tectrun.toml --tag v1.2.3 \
        --product-revision "$product_revision" --archives dist --output installer-bundle
```

A bundle contains the canonical `release-plan.json`, `install.sh`, `install.ps1`, both Quick Install launchers and the six engine binaries. The canonical plan binds the product identity, stable tag and target to the exact byte counts and SHA-256 digests of the product archives and engines. All four launchers embed the same plan bytes. The published builder checks the six engine files against the digests embedded in that builder. Use `--engines DIR` to supply all six exact files locally. A builder built for development requires this option and records an all-zero Tectrun revision. [Build and verify implementation](crates/publisher/src/builder.rs)

### Verify a saved installer

Use the repository and exact tag shown on the product release. Replace the example values below and run the commands from the directory containing the download. Verify each file you plan to run. Use the filename of the asset you downloaded, including for Quick Install. If verification fails, stop before running the file.

```sh
product_repo=my-org/my-tool
product_tag=v1.2.3
gh release verify "$product_tag" --repo "$product_repo" &&
    gh release verify-asset "$product_tag" ./install.sh --repo "$product_repo"
```

For Windows PowerShell 5.1 or PowerShell 7:

```powershell
$productRepo = 'my-org/my-tool'
$productTag = 'v1.2.3'
gh release verify $productTag --repo $productRepo
if ($LASTEXITCODE -ne 0) { throw 'Release verification failed.' }
gh release verify-asset $productTag .\install.ps1 --repo $productRepo
if ($LASTEXITCODE -ne 0) { throw 'Installer verification failed.' }
```

You can also compare the saved file's SHA-256 with the digest GitHub displays for that release asset. Use `shasum -a 256 ./install.sh` or `Get-FileHash -LiteralPath .\install.ps1 -Algorithm SHA256`. The launcher verifies the engine and the engine verifies the product archive. Review the saved launcher before executing it. [GitHub release verification](https://docs.github.com/en/code-security/how-tos/secure-your-supply-chain/secure-your-dependencies/verify-release-integrity)

For a saved-launcher rehearsal, choose an absolute disposable destination. On Unix run `sh ./install.sh --install-dir "$destination" --no-modify-path`. On Windows run `.\install.ps1 --install-dir $destination --no-modify-path` in PowerShell. Run `status`, then `uninstall` with the engine under `.<command>-install/engine/` for the offline removal check. Rehearse PATH changes separately in a disposable account. [End-user commands](README.md)

## Product integration contract

Tectrun installs executables for the current user. Run the launcher under the intended user's account. Publish the product's setup, upgrade and removal instructions and link them from the tagged release.

| Resource | Owner |
| --- | --- |
| Executable and embedded defaults | The publisher supplies these. Tectrun verifies the payload and probes its version before activation. |
| Installation record, legal files, saved engine, stage, locks and tracked PATH edits | Tectrun owns these as part of the installation. |
| Operator overrides, application settings, user files, databases, logs, caches and credentials | The application or operator owns these and defines retention and deletion. |
| Service registration, trigger configuration, identities, access, running processes and service overrides | Product deployment tooling, the native manager and the operator manage these. |

Reserve the executable and the installer’s record, lock, stage and temporary paths. Tectrun preserves unrelated siblings in the installation directory and leaves PATH alone when the directory is shared. An unexpected entry in the record directory causes refusal. [Record format and inventory](crates/record/src/record.rs)

### Application storage, reset and downgrade

Choose stable product-owned configuration, data, state and cache roots outside the executable directory and the installer namespace. Their locations are independent of the selected release, launch directory and install path. Distinguish per-user from system scope and shared data from per-instance data. Document any product-owned location override and its precedence. Follow platform conventions such as the [XDG base directories](https://specifications.freedesktop.org/basedir/latest/), [macOS Library directories](https://developer.apple.com/library/archive/documentation/FileManagement/Conceptual/FileSystemProgrammingGuide/MacOSXDirectories/MacOSXDirectories.html) and [Windows Known Folders](https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid). Document these roots in the product’s instructions. Identify the expected deployment identity because a service's effective account and environment may differ from the installer session.

Prefer immutable defaults and create a writable override only when needed. Preserve existing settings and local edits. When the application writes settings, its storage layer owns permissions, atomic writes and serialization among concurrent writers. Preserve unreadable or unsupported data and refuse visibly before modifying it.

Application and administrator configuration and data remain under their declared owners during install, update, reinstall, binary downgrade and uninstall. Tectrun recovers its own installation resources. Running applications and supervisors can change their own data and must be qualified separately.

If the product offers reset or purge, make it an explicit product operation. Document the effective account, scope, instance, categories affected, retained shared and user material, and any supported backup or export. Provide a supported route before removing the executable or via an independently usable tool afterward. Tectrun uninstalls offline without running product cleanup code.

An older release can replace the binary. Document which older versions can read existing settings and state, whether the operator needs an explicit recovery or restore, and when older code must refuse before touching newer state. A compatible installer record establishes installer ownership. Application storage compatibility is the product's responsibility.

### Executable version probe

For `--version`, the executable must exit zero within 20 seconds and write exactly the ASCII bytes for `COMMAND X.Y.Z` followed by LF to stdout. Use the profile command without `.exe` and the numeric version without the release tag's `v`. Windows also accepts CRLF. The driver drains both streams while retaining up to 4,096 bytes per stream. Diagnostic samples decode as UTF-8 with replacement characters. [Version probe contract](crates/core/src/grammar.rs)

Handle the version branch before loading configuration, credentials or plug-ins and before regular startup. Make it work with closed input and with absent, unreadable, malformed or unsupported settings. The result must be independent of the working directory, installed filename, running service instance and network availability. The version branch must perform zero writes, initialization, migrations, child launches, network calls and service actions. Rehearse the exact packaged executable on each operating system and architecture you support.

On Unix the engine gives the probe a separate process group and stops the group on exit, timeout or interruption. A descendant that starts a new session can escape that group. On Windows the engine starts the probe inside a Job Object and closes the job to stop associated processes. Treat both mechanisms as process cleanup under the trusted publisher model. [Probe adapters](crates/os/src/probe.rs) · [Windows creation-time job assignment](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute)

### Native service deployment

Use product procedures and native tooling for supervised deployment. A machine service uses a native, package-controlled executable and the declared service identity. Never point a privileged service at a per-user Tectrun-managed, user-writable path. A same-user supervisor can use the installed binary when the publisher supports and has tested that procedure. State the actual user, scope, instance, executable path and configuration.

Name the maintenance owner and how maintenance is serialized. Record prior running and enabled settings. Pause every applicable activation source, including timers, sockets, watchers and recovery restarts. Confirm stop and drain before swapping the binary. After an update restore the intended activation settings and restart only as appropriate for prior state. Preserve stopped and disabled instances. If the service should run afterward, verify readiness and the version of the process actually serving.

For removal, confirm stop, unregister completion and the absence of remaining activation triggers before deleting the executable. On Windows, a service marked for deletion can persist until the service stops and all handles close. Check definitive removal. Preserve operator overrides and application state according to ownership. Define what the operator can retry or restore after stop, swap, migration or restart fails and when manual recovery is needed. Qualify these procedures with the real supervisor and effective identity for each supported deployment. [Windows service deletion](https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-deleteservice)

### Rehearse the packaged executable

Use the [minimal profile](examples/minimal.toml) as a profile for a synthetic `test-tile` release. In a disposable account, put `settings.toml` in a separate product root such as `$XDG_CONFIG_HOME/test-tile`, with a local edit such as `theme = "night"`. Seed synthetic data under a separate product data root. Keep the product launch directory unrelated to both roots and the install destination. Run separately against each supported target for a real release.

1. Extract the exact final executable from the verified release archive. Test the form the installer runs, including its candidate name, in a disposable profile and temp directory. Invoke only `--version` with closed stdin, from the unrelated directory, with a 20-second deadline. Check raw stdout bytes and exit status with absent, locally edited, read-only or access-denied, malformed and future settings. Where applicable repeat with an instance running. Use native permissions or standard-user ACLs for access denial cases. A read-only file in a writable parent can still be replaced, so record the permissions of both.
2. Independently observe the declared product roots, any other applicable app roots and the working directory. Compare bytes, types, permissions and existence without following links. Use synthetic data and isolated credentials. Observe file activity separately from snapshots when checking for transient writes. Observe child launches, network activity and service changes separately from byte and filesystem checks. Run a synthetic control that emits the correct version bytes and writes a sentinel. The byte check must accept it and the preservation observer must fail it. Record the paths, activity, permissions and environment observed.
3. Separately install with the final installer. Seed equivalent data or run the product's normal initialization, then check that the local edit survives update, a refused update, binary downgrade, offline uninstall and reinstall. Check file types and permissions as well as bytes. After refusal or recoverable failure, independently check the expected prior executable, installation record and PATH. After successful changes check binary identity and ownership again. Exercise reset and any data recovery only through the product's documented procedures.

For a supervised product also rehearse failed stop, activation, start and data handling. Verify trigger suppression, effective identity, stopped and disabled states, readiness of the exact serving build after update and completed unregister before removal. Use the exact packaged executable and service configuration for this rehearsal.

## POSIX runtime requirements

Use POSIX `sh` on macOS 15 or later or a supported Linux target. The launcher needs `printf` as a shell builtin or an executable, `uname`, `mktemp`, `chmod`, `rm`, `rmdir`, `head`, `wc` and one of `sha256sum`, `shasum` or `openssl dgst`. HTTPS needs `curl` and uses the shell’s `ulimit -f` to bound the staged download. Local mirrors use a bounded copy through `head`. When macOS reports x86-64, the launcher uses `sysctl` to distinguish Intel hardware from an ARM64 Mac running under Rosetta. If `${TMPDIR:-/tmp}` cannot run the engine, it tries `$HOME/.cache/tectrun` and uses `mkdir` if that cache directory needs to be created. [Shell launcher](bootstrap/install.sh.in)

Choose a writable local filesystem with atomic no-replace renames and working kernel locks. Unix installation on NFS is unsupported. If WSL's drvfs refuses the guarded rename, choose a directory on the distribution's native filesystem, such as `~/.local/bin`. [Filesystem adapter](crates/os/src/fs.rs)

## Linux compatibility

Publish the product's glibc, musl or static target explicitly. The engine reads the interpreter of `/bin/sh` to detect the host libc. It selects a matching target first, then a `static` target, and otherwise refuses before downloading the archive. Tectrun’s own Linux engine is static musl. For dynamically linked products, exercise the oldest userspace and every architecture you support with the exact packaged executable and a representative product command. [Linux qualification](QUALIFICATION.md#linux-distribution-coverage)

## Update protocol compatibility

Online update requires a standalone release plan in a format the installed engine supports. If it refuses the selected release’s format, use a verified saved installer for that release and select the original installation directory. If that installer cannot verify the existing installation, use the original installed engine to remove it offline before reinstalling. The product owns its application data. Check the product’s data compatibility before selecting an older version.

Transport protects the connection, and the plan checks the exact acquired bytes. Immutable release verification authenticates the published release and asset membership. Build attestation separately binds a build subject to its source and workflow. Use all applicable verification when rehearsing an exact release. [Verify a saved installer](#verify-a-saved-installer)

## Quick Install and manual review

Quick Install resolves GitHub’s designated Latest release and checks that the redirect belongs to the expected repository and names a stable tag. It fetches the exact tag’s bounded standalone plan and binds it to the source repository and product before acquiring the candidate engine. A confirmed refusal or precommit failure keeps the child’s original diagnosis. An unconfirmed child disposition retains evidence and directs the user to inspect status. A refused unmanaged replacement can retain the verified command for explicit user consent. Review the exact published paste block and rehearse it under the intended shell or PowerShell edition before sharing it. Publish exact-tag saved-launcher instructions alongside Quick Install. [Update and Quick Install handoff](crates/lifecycle/src/handoff.rs) · [Launcher qualification](QUALIFICATION.md#qualification-targets-and-evidence)

On macOS and Linux, SIGTERM stops an in-progress acquisition and returns `143`. Quick Install and installed-engine `update` forward cancellation once the verified engine starts. If cancellation then stops the operation before commit, the parent retains the verified engine and plan for retry. After commit, the verified engine reports the outcome.

The saved launchers clean their verified stage after a confirmed refusal or invalid arguments when the engine offers no retry. If the engine offers a replacement command for an unmanaged executable, it keeps the verified engine and plan so that command can run. After running that command directly on Windows, remove the reported temporary directory once its engine exits.

On Windows the launcher supports Windows PowerShell 5.1 and PowerShell 7. It uses the native argument spelling and the Windows system `curl.exe` 8.4.0 or later for bootstrap HTTPS. When using a saved script, follow the account’s execution policy. Tectrun publishes Windows binaries without Authenticode signing. On macOS, browser-saved downloads can carry quarantine attributes. Test that saved route separately from a terminal download on each supported macOS version. [Windows curl](https://learn.microsoft.com/en-us/windows/curl/) · [PowerShell execution policies](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_execution_policies)

In ConstrainedLanguage, the launcher requires the inbox Utility module’s `Get-FileHash` to work under the active policy. A cold Windows PowerShell 5.1 session placed manually into ConstrainedLanguage can block that function’s hash implementation. In that case the launcher reports unavailable hashing and stops before running the engine. A digest mismatch is reported after the command supplies a valid SHA-256 value. The installer leaves language mode and application-control policy as configured. [PowerShell language modes](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_language_modes)

During the initial Windows launcher download, Ctrl+C stops the transfer and the launcher cleans up its scratch directory. Windows PowerShell 5.1 reports host exit status `0` when Ctrl+C interrupts `-File` and `1` when it interrupts `-Command`. After an interruption, check the installed command and its version before relying on the installation. [Windows PowerShell host exit behavior](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_powershell_exe?view=powershell-5.1)

## Mirrors and offline use

Set the product’s `*_DOWNLOAD_BASE` to an HTTPS base URL or an absolute local directory. Put the matching engine files and product archives under their original basenames at that location. A saved launcher can install from that local directory using its embedded plan. Quick Install and installed-engine `update` still use GitHub to obtain the selected release plan and new engine. The selected engine uses the mirror override for product archive acquisition. The installed engine copy can uninstall offline. [Profile settings](CONFIG.md) · [Download adapter](crates/os/src/download.rs)

## Trust and recovery

The product publisher controls the launcher, release plan, archived product and operating instructions. GitHub immutable releases bind the tag and release assets after publication. SHA-256 checks establish that downloaded bytes match the chosen plan. Start from a verified launcher and trust the publisher’s reviewed release. The product executable runs with the invoking account’s access. A process with that same access can modify the installation, product data or local tools. Keep those permissions within the intended account. [GitHub immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases)

HTTPS transfers use curl’s certificate validation and proxy environment, including `HTTPS_PROXY` and `NO_PROXY`. The launcher and engine restrict transfers and redirects to HTTPS with TLS 1.2 or newer. An approved mirror must still supply the digest-matching bytes. [curl TLS and proxy settings](https://curl.se/docs/manpage.html)

An interrupted install, update or uninstall recovers on the next operation under the product lock. The engine completes cleanup if the journal reached commit and restores the previous owned state if it did not. If the journal or ownership evidence is inconsistent, it refuses and preserves the evidence. A forced stop before the journal starts can leave a private acquisition directory outside the installation. A user edit, duplicate or changed identity can also leave a PATH entry for the user to review. [Transaction recovery](crates/os/src/transaction.rs)

Exit `3` means the operation committed and cleanup needs attention. This includes a saved launcher that cannot remove its own stage after a confirmed commit. Check what changed and resolve the reported filesystem or access failure. The next mutating operation recovers the earlier transaction before admitting new changes. Leave the record, journal and any retained stage in place while resolving it. [Engine exit status](crates/engine-cli/src/exit.rs)

On Linux ext4, transactions and startup PATH records can use the filesystem UUID and inode-generation handle when the kernel exposes them. Recovery then accepts the same filesystem reattached under a different device number. Device-and-inode records and filesystems without persistent identifiers require the original device number. A bit-for-bit disk image clone preserves the original identifiers.

<a id="windows-uninstall-stage-recovery"></a>

### Windows cleanup

On Windows, an executable that is still in use may be moved to a reported private directory after commit. The installer uses a sibling directory when the parent permits creating it, or a private directory inside the installation when the parent denies that permission. Remove the reported directory after the process using the retired image exits.
