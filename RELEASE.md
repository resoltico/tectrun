# Product integration and release verification

This guide is for maintainers who publish a product with generated Tectrun installers. Build installers from a Git checkout of the reviewed Tectrun revision. To release the generator itself, follow the [Tectrun source release procedure](QUALIFICATION.md#qualify-and-publish-a-tectrun-source-tag).

1. Pin a reviewed Tectrun Git revision and use the CPython release in [.python-version](.python-version). Commit the [product profile](CONFIG.md) with the downstream product. Build from the Tectrun checkout with the product’s exact release tag and the full Git object ID used to build the archives. The publisher verifies that the profile and payload correspond to that revision.
2. Run `python -m tectrun verify` with the same profile, tag, revision and output directory. Keep the five-file bundle. Check architecture, archive members and legal files and [rehearse the packaged executable](#rehearse-the-packaged-executable). [Bundle build example](README.md#build-from-a-clean-checkout) · [Generator qualification](QUALIFICATION.md)
3. Stage the archives and release copies of the installer scripts in a separate directory and [generate the checksum manifests](#checksum-manifests). Preserve the exact script bytes, including the PowerShell byte-order mark. Exercise install, update and offline uninstall on the product’s supported systems. If offering Quick Install, [rehearse the exact paste block](#rehearse-quick-install) with these staged files.
4. Upload the applicable saved installer, product archives and manifests to the tagged GitHub release. Link the product’s operating instructions from that page. Retain the profile, verified bundle, and both source revisions. Distribute the [corresponding source and notices](PROJECT-NOTICE.md) required by the license.
5. Download the published assets by exact tag and compare them byte for byte with the reviewed files. If you publish the whole bundle, place just its five files in a directory and run `python -m tectrun verify` against that directory. Smoke-test the published install, update and offline uninstall on the supported systems. If offering Quick Install, check the live Latest selection and complete a fresh install with the published paste route before exposing the block.

## Product integration contract

Tectrun installs executables for the current user. Run the generated installer under its intended user's account. Link the product's actual setup, upgrade and removal instructions from each tagged release page. The installer shows that page and the installed executable's full path.

| Resource | Owner and behavior |
| --- | --- |
| Release executable and immutable defaults or templates embedded in it | The publisher supplies them. Tectrun installs or replaces the executable after verifying the payload and testing its version output. |
| Validated installation record, packaged legal files, staging and recovery artifacts, tracked PATH edits | Tectrun manages them under its ownership and transaction rules. |
| Operator overrides, app-generated settings, user files, databases, logs, caches and credentials | The application or operator owns them and defines their retention and deletion policies. |
| Service definitions and registration, startup triggers, identities and access, running processes, operator service overrides | Product deployment tooling, the native manager and the operator manage these. Distinguish the deployment's managed service baseline files from operator-owned overrides. |

Reserve the executable, installation record and all its subtrees, locks, staging, recovery and temporary retirement or removal locations for the installer. The [POSIX](posix/receipt.sh) and [Windows](powershell/activation.ps1) adapters own the exact paths, including the [Windows removal locations](powershell/receipt.ps1). An incidental unowned sibling in the installation directory is preserved and may also retain the directory's PATH entry. An unexpected member inside the installation record causes safe refusal.

### Application storage, reset and downgrade

Choose stable product-owned configuration, data, state and cache roots outside the executable directory and the installer namespace. Their locations are independent of the selected release, launch directory and install path. Distinguish per-user from system scope and shared data from per-instance data. Document any product-owned location override and its precedence. Follow platform conventions such as the [XDG base directories](https://specifications.freedesktop.org/basedir/latest/), [macOS Library directories](https://developer.apple.com/library/archive/documentation/FileManagement/Conceptual/FileSystemProgrammingGuide/MacOSXDirectories/MacOSXDirectories.html) and [Windows Known Folders](https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid). These examples guide publishers in choosing roots. The installer does not discover or clean them. Identify the expected deployment identity because a service's effective account and environment may differ from the installer session.

Prefer immutable defaults and create a writable override only when needed. Preserve existing settings and local edits. When the application writes settings, its storage layer owns permissions, atomic writes and serialization among concurrent writers. Preserve unreadable or unsupported data and refuse visibly before modifying it.

In a supported environment with a conforming product, Tectrun preserves application and administrator configuration and data during install, update, reinstall, binary downgrade and uninstall, including a refusal or recoverable installer failure. Running applications and supervisors can still change their own data. Tectrun's rollback attempts to restore installer-owned resources. Application operations and service readiness are outside that transaction.

If the product offers reset or purge, make it an explicit product operation. Document the effective account, scope, instance, categories affected, retained shared and user material, and any supported backup or export. Provide a supported route before removing the executable or via an independently usable tool afterward. Tectrun uninstalls offline without running product cleanup code.

An older release can replace the binary. Document which older versions can read existing settings and state, whether the operator needs an explicit recovery or restore, and when older code must refuse before touching newer state. A compatible installer record establishes installer ownership. Application storage compatibility is the product's responsibility.

### Executable version probe

The executable's `--version` must exit zero within 20 seconds and write exactly the ASCII bytes for `COMMAND X.Y.Z` plus a newline to stdout. Use the profile's `command` without `.exe` and the three-part version without the leading `v`. POSIX requires LF. Windows accepts LF or CRLF. The [protocol declarations](tectrun/protocol.py) and the [POSIX](posix/acquisition.sh) and [Windows](powershell/acquisition.ps1) validators own the runtime check.

Handle the version branch before loading configuration, credentials or plug-ins and before regular startup. The embedded version must be available with absent, unreadable, malformed or unsupported settings. The probe must work with closed input and independently of the working directory, installed filename, running service instance and network access. It must perform no writes, initialization, migrations or child launches. It must make no network calls and take no service actions. Tectrun's extraction, staging and installation writes are separate from writes by the executable.

The installer runs the probe as the invoking account and verifies executable identity within the [trusted publisher model](#trust-and-recovery). It drains both streams, retains bounded prefixes and compares the exact stdout bytes. It displays diagnostic samples as UTF-8 with replacement for malformed bytes and omits a partial character at a truncated boundary. Windows labels stdout and stderr separately, escapes control characters, and marks clipped samples with an ellipsis. On timeout or interruption the POSIX adapter stops the probe's process group. On Windows, timeout stops the direct probe. A helper outside those bounds can survive. Publishers establish side-effect conformance in their [release rehearsal](#rehearse-the-packaged-executable).

### Native service deployment

Use product procedures and native tooling for supervised deployment. A machine service uses a native, package-controlled executable and the declared service identity. Never point a privileged service at a per-user Tectrun-managed, user-writable path. A same-user supervisor can use the installed binary when the publisher supports and has tested that procedure. State the actual user, scope, instance, executable path and configuration.

Name the maintenance owner and how maintenance is serialized. Record prior running and enabled settings. Pause every applicable activation source, including timers, sockets, watchers and recovery restarts. Confirm stop and drain before swapping the binary. After an update restore the intended activation settings and restart only as appropriate for prior state. Preserve stopped and disabled instances. If the service should run afterward, verify readiness and the version of the process actually serving.

For removal, confirm stop, unregister completion and the absence of remaining activation triggers before deleting the executable. On Windows, a service marked for deletion can persist until the service stops and all handles close. Check definitive removal. Preserve operator overrides and application state according to ownership. Define what the operator can retry or restore after stop, swap, migration or restart fails and when manual recovery is needed. Qualify these procedures with the real supervisor and effective identity for each supported deployment. [Windows service deletion](https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-deleteservice)

### Rehearse the packaged executable

Use the [flat Unix example](examples/minimal-unix.toml) as a profile for a synthetic `test-tile` release. In a disposable account, put `settings.toml` in a separate product root such as `$XDG_CONFIG_HOME/test-tile`, with a local edit such as `theme = "night"`. Seed synthetic data under a separate product data root. Keep the product launch directory unrelated to both roots and the install destination. Run separately against each supported target for a real release.

1. Extract the exact final executable from the verified release archive. Test the form the installer runs, including its candidate name, in a disposable profile and temp directory. Invoke only `--version` with closed stdin, from the unrelated directory, with a 20-second deadline. Check raw stdout bytes and exit status with absent, locally edited, read-only or access-denied, malformed and future settings. Where applicable repeat with an instance running. Use native permissions or standard-user ACLs for access denial cases. A read-only file in a writable parent can still be replaced, so record the permissions of both.
2. Independently observe the declared product roots, any other applicable app roots and the working directory. Compare bytes, types, permissions and existence without following links. Use synthetic data and isolated credentials. Observe file activity separately from snapshots when checking for transient writes. Observe child launches, network activity and service changes separately from byte and filesystem checks. Run a synthetic control that emits the correct version bytes and writes a sentinel. The byte check must accept it and the preservation observer must fail it. Record the paths, activity, permissions and environment observed.
3. Separately install with the final installer. Seed equivalent data or run the product's normal initialization, then check that the local edit survives update, a refused update, binary downgrade, offline uninstall and reinstall. Check file types and permissions as well as bytes. After refusal or recoverable failure, independently check the expected prior executable, installation record and PATH. After successful changes check binary identity and ownership again. Exercise reset and any data recovery only through the product's documented procedures.

For a supervised product also rehearse failed stop, activation, start and data handling. Verify trigger suppression, effective identity, stopped and disabled states, readiness of the exact serving build after update and completed unregister before removal. A Tectrun fixture cannot establish conformance for a downstream deployment.

## Checksum manifests

Use the filenames set in the [product profile](CONFIG.md). Write archive entries to `checksum_manifest` and installer entries to `installer_manifest`. If both names are the same, write both sets of entries to that file. Include each matching basename once. A manifest entry contains a filename only, so run the checksum tool from the directory containing the final files.

The [flat Unix example](examples/minimal-unix.toml) uses one manifest for its ARM64 archive and `install.sh`. Run this from the release staging directory after placing both files there.

~~~sh
sha256sum test-tile-linux-aarch64.tar.gz install.sh > checksums.txt
~~~

On a system with `shasum`, use `shasum -a 256` in place of `sha256sum`.

The [rooted Windows example](examples/versioned-rooted.toml) uses separate manifests. In PowerShell, run these commands from the staging directory containing both archives and `install.ps1`.

~~~powershell
$archives = @('fixture-grid-1.2.3-windows-x86_64.zip', 'fixture-grid-1.2.3-windows-aarch64.zip')
$archives | ForEach-Object {
    $digest = (Get-FileHash -LiteralPath $_ -Algorithm SHA256 -ErrorAction Stop).Hash
    "$digest  $_"
} | Set-Content -LiteralPath SHA256SUMS -Encoding Ascii
$digest = (Get-FileHash -LiteralPath install.ps1 -Algorithm SHA256 -ErrorAction Stop).Hash
"$digest  install.ps1" | Set-Content -LiteralPath installers.sha256 -Encoding Ascii
~~~

See the [profile reference](CONFIG.md) for the exact archive member paths and checksum format.

## POSIX runtime requirements

- Run the installer with a POSIX `sh`. It uses text and file utilities including `cmp` for exact byte comparisons, `mktemp` for private staging, `stat` for file identity, and `sha256sum` or `shasum` for digests. The [installer's command checks](posix/download.sh) list the commands by operation. The tools must support the options used by the installer. On Linux, that includes `stat -L -c` for device and inode information.
- Install, update and uninstall need a `mkdir` whose non-recursive invocation fails if another caller created the same directory first. The installer refuses affected uutils versions that can report success for both callers. If refused, put a conforming `mkdir` on PATH, such as GNU mkdir or uutils 0.11.0 or later. A distribution backport that reports an affected upstream version is also refused. [uutils defect](https://github.com/uutils/coreutils/issues/13970) · [Upstream fix](https://github.com/uutils/coreutils/releases/tag/0.11.0)
- Install and update need `tar` that can unpack gzip archives and stream a selected member to standard output. If `tar` invokes an external `gzip`, keep that command on PATH. HTTPS downloads and Quick Install need `curl` with HTTPS support and a usable certificate trust store. Local archive installs and offline uninstall do not need `curl`. Offline uninstall needs the saved installer and its installation record.
- Choose an absolute installation path writable by the user. Install and update execute the verified candidate from `${TMPDIR:-/tmp}` before activation, so the temporary filesystem must permit execution and support named pipes. The POSIX installer uses `mkfifo` for bounded version-probe output, `od` for UTF-8 diagnostic rendering and `sleep` for the 20-second deadline and needs `setsid` on Linux or the system `/bin/bash` on macOS to isolate the probe’s process group. On timeout or interruption it stops the probe and helpers in that group before changing the installation. See the [executable version probe](#executable-version-probe) for helpers that can survive. PATH updates use supported shell startup files. Use `--no-modify-path` if those files are externally managed, then put the chosen installation directory on PATH through your usual configuration.

On affected Ubuntu systems with GNU mkdir installed as `/usr/bin/gnumkdir`, run these commands from the directory containing the verified saved installer. Record the absolute tool directory printed during setup and keep it available for updates and removal.

~~~sh
mkdir_tools=$(mktemp -d "$HOME/tectrun-tools.XXXXXX") &&
    ln -s /usr/bin/gnumkdir "$mkdir_tools/mkdir" &&
    printf 'Keep this tool directory: %s\n' "$mkdir_tools" &&
    PATH="$mkdir_tools:$PATH" sh ./install.sh
~~~

For offline removal, open the directory containing the saved installer for the exact installed release. Set `mkdir_tools` to the absolute path you recorded, even in a fresh terminal.

~~~sh
mkdir_tools='/absolute/path/printed/during/setup'
PATH="$mkdir_tools:$PATH" sh ./install.sh --uninstall
~~~

For a custom installation directory, use the printed uninstall command with the same PATH prefix. If the tool directory is gone, repeat the `mktemp` and `ln` setup before running the saved uninstall command.

## Linux compatibility

The POSIX installer selects one archive per operating system and CPU architecture pair. A profile that covers several distributions on one architecture selects the same archive on each of them. The installer can run on Linux x86-64 and ARM64 where the host provides the required shell, tools, and filesystem behavior. See the [qualification matrix](QUALIFICATION.md#linux-distribution-coverage) for the distributions and scenarios exercised by Tectrun.

Qualify the downstream executable and its installer together.

1. List the architectures and Linux environments the product supports. For dynamically linked executables, state the libc and minimum supported userspace or the exact distribution releases that you qualify. Test the exact final executable on the oldest userspace in that range and on each architecture you publish. A shell fixture tests installer behavior without exercising the executable's loader or library dependencies. Alpine uses musl. Generic dynamically linked binaries can require a different loader arrangement on NixOS. [Linux binary compatibility guidance](https://docs.appimage.org/reference/best-practices.html) · [Alpine](https://www.alpinelinux.org/about/) · [NixOS loader documentation](https://wiki.nixos.org/wiki/Nix-ld)
2. Exercise installation, an update, and offline removal with the final scripts and archive. Check the installed executable with a representative product command as well as `--version`. Keep the tested environment and release identity with the result.
3. Give users a per-architecture download path. Name the exact release tag, installer and archive, link the checksum manifest, list any prerequisites, and include both the Quick Install and saved-installer instructions where applicable. When a command is missing, tell users which prerequisite to supply for their distribution.

## Quick Install and manual review

Quick Install resolves GitHub’s designated Latest release once. It validates the repository and stable tag, then verifies and runs the installer for that exact tag. Quick Install refuses an ambient download mirror and `*_UNINSTALL=1`. Use the saved installer with an explicit switch for removal.

Windows launches the installer in the same PowerShell edition, gives it the selected language, and requires both zero exit status and the child’s completion acknowledgement. POSIX uses the child’s exit status. A pasted POSIX block handles terminal Ctrl+C. A saved POSIX launcher forwards trapped interruption and termination signals and waits for the child. Use SIGTERM for a launcher started in the background because a noninteractive shell can set it to ignore SIGINT.

The verified script is retained when completion is unconfirmed. A signal received after activation can leave the installation in place. A forced kill or power loss can prevent the retry command from being printed. If temporary files cannot be removed, the script reports their location. [User retry and offline removal instructions](README.md#quick-install)

### Rehearse Quick Install

For a candidate such as `v1.2.3`, rehearse in a disposable account using the candidate bundle’s complete `quick-install.sh` or `quick-install.ps1`. Serve the exact saved installer and both checksum entry sets from the candidate through a controlled release transport. Verify that Latest selects the intended repository and tag and that the downloaded saved script matches the reviewed bytes. Exercise the saved script with `--public --version v1.2.3` or `-Public -Version v1.2.3`, then paste the complete block as users will, into `/bin/sh` or PowerShell. Use fresh destinations for both runs.

Force a failure after the child’s checksum verifies. Check that the retained script matches the reviewed file and that the printed retry preserves the tag, public mode, destination and PATH opt-out. When the installer refuses an unmanaged executable, check that its separate replacement command requires an explicit choice. Clear the controlled failure and run the printed retry. Use the exact saved installer to rehearse offline removal.

After publishing the tagged release and selecting it as Latest, run the positive paste check against the live release before exposing the instructions. Use the same reviewed block and a fresh destination. [Controlled release transport cases](QUALIFICATION.md#acceptance-evidence)

### Verify a saved installer

For manual review, choose an exact tag on the product’s release page and save `install.sh` or `install.ps1` from that release. Open a shell in the folder containing the saved script and compute its SHA-256.

**macOS or Linux**

~~~sh
sha256sum install.sh
~~~

If your system provides `shasum`, use `shasum -a 256 install.sh` instead.

**Windows**

~~~powershell
(Get-FileHash -LiteralPath .\install.ps1 -Algorithm SHA256).Hash
~~~

Compare the result with the entry for the exact script filename in the publisher’s installer checksum manifest for the selected release. Hexadecimal letter case does not change the checksum. Follow the publisher’s verification instructions. Use `--public --version vX.Y.Z` or `-Public -Version vX.Y.Z` to require the tagged public source for an install. Pass the matching release version explicitly and unset the product’s `*_DOWNLOAD_BASE` setting. The installer fetches the payload and its manifest from that release.

For offline removal, recommend saving the exact installed release’s verified installer under its original filename and keeping the printed uninstall command with the original install directory. Test that explicit command with release downloads unavailable. A compatible installation record, matching product and command, verified install location and resolved recovery govern admission. A product version difference alone does not prevent removal.

### Windows uninstall stage recovery

Use this procedure after a saved installer expressly reports that uninstall removed the installation and provides a recovery record for a private stage. Clear the actual deletion obstruction, such as a denied ACL or an open handle. Close other installer or recovery sessions for this destination. Preserve the stage and pending receipt if the committed outcome or the record is uncertain.

Copy the separate line beginning with `{"Stage":` into `uninstall-recovery.json` and save it as UTF-8. A directly launched installer writes the record to redirected standard error as UTF-8. An installer invoked with `& .\install.ps1` writes it as a separate host line after the diagnostic. [PowerShell character encoding](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_character_encoding)

Save the following PowerShell block as `move-uninstall-stage.ps1`. Keep both files together outside the installation directory. It checks the hashes and moves the whole verified stage to a new sibling of the install directory by default. If that parent is unwritable, pass `-PreservationDirectory` with an existing writable ordinary directory on the same local drive and outside the installation tree. The move preserves the stage contents. Keep the preserved copy until the same offline uninstall command finishes processing the pending receipt.

~~~powershell
param(
    [Parameter(Mandatory)][string]$RecordFile,
    [string]$PreservationDirectory
)
$ErrorActionPreference = 'Stop'
$record = Get-Content -LiteralPath $RecordFile -Raw -Encoding UTF8 | ConvertFrom-Json
foreach ($path in @($record.Stage, $record.Pending)) {
    if ($path -isnot [string] -or $path -notmatch '\A[A-Za-z]:[\\/]') {
        throw 'The recovery record must name absolute local-drive paths.'
    }
}
$stage = Get-Item -LiteralPath $record.Stage -Force
$pending = Get-Item -LiteralPath $record.Pending -Force
if ($pending.Name -cnotmatch '\A\.([A-Za-z][A-Za-z0-9_-]{0,47})-install-removing(?:-created)?\z') {
    throw 'The pending receipt name does not match an uninstall record.'
}
$command = $Matches[1]
$stagePrefix = '.' + $command + '-stage-'
$directory = $stage.Parent
if (-not $directory -or -not $directory.Parent -or
    $pending.Parent.FullName -ine $directory.FullName -or
    $stage.Name -cnotmatch ('\A' + [regex]::Escape($stagePrefix) + '[0-9a-f]{32}\z')) {
    throw 'The stage and pending receipt do not match one installation directory.'
}
$storage = $directory.Parent
if ($PSBoundParameters.ContainsKey('PreservationDirectory')) {
    if ($PreservationDirectory -notmatch '\A[A-Za-z]:[\\/]') {
        throw 'The preservation directory must be an absolute local-drive path.'
    }
    $storage = Get-Item -LiteralPath $PreservationDirectory -Force
}
function Assert-OrdinaryRecoveryDirectory($Item) {
    if ($Item -isnot [IO.DirectoryInfo] -or ($Item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Recovery path is not an ordinary directory: $($Item.FullName)"
    }
}
foreach ($item in @($stage, $pending)) {
    while ($item) {
        Assert-OrdinaryRecoveryDirectory $item
        $item = $item.Parent
    }
}
Assert-OrdinaryRecoveryDirectory $storage
if ($storage.Root.FullName -ine $directory.Root.FullName) {
    throw 'The preservation directory must be on the installation drive.'
}
for ($item = $storage; $item; $item = $item.Parent) {
    Assert-OrdinaryRecoveryDirectory $item
    # The verified stage name also identifies its parent through a short-name alias.
    if (Test-Path -LiteralPath (Join-Path $item.FullName $stage.Name)) {
        throw 'The preservation directory must be outside the installation tree.'
    }
}
foreach ($name in @("$command.exe", ".$command-install", ".$command-install.lock")) {
    if (Test-Path -LiteralPath (Join-Path $directory.FullName $name)) {
        throw 'An active installation or installer lock exists.'
    }
}
foreach ($filter in @("$stagePrefix*", ".$command-install-removing*")) {
    if (@(Get-ChildItem -LiteralPath $directory.FullName -Force -Filter $filter).Count -ne 1) {
        throw 'More than one stage or pending receipt may exist.'
    }
}
function Assert-RecoveryFile($File, [string]$Hash) {
    if ($File -isnot [IO.FileInfo] -or ($File.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $Hash -cnotmatch '\A[0-9a-f]{64}\z' -or
        (Get-FileHash -LiteralPath $File.FullName -Algorithm SHA256).Hash -ine $Hash) {
        throw "Recovery file could not be verified: $($File.FullName)"
    }
}
Assert-RecoveryFile (Get-Item -LiteralPath (Join-Path $pending.FullName 'receipt.json') -Force) $record.ReceiptHash
$expected = @{ 'previous.exe' = $record.BinaryHash; 'recovery.txt' = $record.JournalHash }
$names = @(Get-ChildItem -LiteralPath $stage.FullName -Force | ForEach-Object {
    if ($_.Name -cnotin @('previous.exe', 'recovery.txt')) {
        throw "Unexpected stage entry: $($_.FullName)"
    }
    Assert-RecoveryFile $_ $expected[$_.Name]
    $_.Name
})
if ('previous.exe' -in $names -and 'recovery.txt' -notin $names) {
    throw 'The prior executable has no recovery journal.'
}
$preserved = Join-Path $storage.FullName ('.tectrun-review-' + [guid]::NewGuid().ToString('N'))
[IO.Directory]::Move($stage.FullName, $preserved)
$preserved
~~~

From the folder where you saved both files, run the helper.

~~~powershell
& .\move-uninstall-stage.ps1 -RecordFile .\uninstall-recovery.json
~~~

If you cannot write to the parent of the install directory, replace the example path with an eligible directory you can write to.

~~~powershell
& .\move-uninstall-stage.ps1 -RecordFile .\uninstall-recovery.json -PreservationDirectory 'C:\Users\you\Documents'
~~~

If any check fails, leave the stage and its contents in place for inspection. A stage may legitimately contain both `previous.exe` and `recovery.txt`, only `recovery.txt`, or neither. Retry with the [original offline uninstall command](README.md#uninstall) only after the stage has moved successfully.

## Trust and recovery

The product publisher controls the executable, archive, installer and checksums. Public downloads use HTTPS and exact release asset names. The installer verifies the archive digest and tests the executable identity before activation. A digest distributed alongside its asset provides integrity checking within the release. Comparing published files with an independently reviewed build ties those bytes to the build. The caller's shell, environment, tool search path and user account are trusted. Deliberate local fixture or HTTPS mirror use is available through the product's `_DOWNLOAD_BASE` outside public mode.

The per-command lock and shared PATH lock coordinate Tectrun operations. Installation records track local ownership and detect accidental changes to managed files. A hostile process with the same user privileges can manipulate those files, the environment or the locks. A failed restoration reports a retained private stage and refuses to proceed through unresolved state. Preserve the stage and previous executable, restore only verified files, and retry after the reported state is resolved. Hard process termination, storage loss and power loss can require manual recovery.

Windows activation writes explanatory prose and JSON transaction facts to a private `recovery.txt`. A restoration failure may append additional guidance. Windows uninstall writes a JSON cleanup record at the same filename in its own stage. Use these records with the matching installer and preserve referenced backups. The selected display language changes the explanatory prose.

## PowerShell output and encoding

In a top-level saved ConsoleHost invocation with `powershell.exe -File` or `pwsh -File`, Tectrun writes its own messages and retry commands as UTF-8 without a BOM to redirected OS stdout and stderr. Tectrun warnings appear as text on stdout. The Windows uninstall stage recovery record appears as a separate line on stderr. PowerShell argument errors and native subprocess diagnostics use their host’s output behavior.

A saved script invoked by another PowerShell command and a pasted Quick Install block use the caller’s streams. In-process status and the Windows uninstall stage recovery record use stream 6. Warnings use stream 3. Saved scripts write errors to stream 2 and return status 1. Failures from pasted blocks are terminating PowerShell errors.

Interactive rendering uses the host console. Windows Console Host can visibly render the directional isolates in Arabic prose. Copyable commands are printed on separate lines. Use a UTF-8 host to capture translated native child diagnostics because PowerShell decodes captured native output using its configured encoding. Latest selection and the completion acknowledgement use separate ASCII protocols. See [Windows qualification](QUALIFICATION.md#windows) for console and pipe checks. [Console output encoding](https://learn.microsoft.com/en-us/dotnet/api/system.console.outputencoding)
