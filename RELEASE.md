# Product integration and release verification

This guide is for maintainers who publish a product with generated Tectrun installers. Build installers from a Git checkout of the reviewed Tectrun revision. To release the generator itself, follow the [Tectrun source release procedure](QUALIFICATION.md#qualify-and-publish-a-tectrun-source-tag).

1. Pin a reviewed Tectrun Git revision and use the CPython release in [.python-version](.python-version). Commit the [product profile](CONFIG.md) with the downstream product. Build from the Tectrun checkout with the product’s exact release tag and the full Git object ID used to build the archives. The publisher verifies that the profile and payload correspond to that revision.
2. Run `python -m tectrun verify` with the same profile, tag, revision and output directory. Keep the five-file bundle. Check the downstream executable’s architecture, version output, archive members and legal files. [Bundle build example](README.md#build-from-a-clean-checkout) · [Generator qualification](QUALIFICATION.md)
3. Stage the archives and release copies of the installer scripts in a separate directory and [generate the checksum manifests](#checksum-manifests). Preserve the exact script bytes, including the PowerShell byte-order mark. Exercise install, update and offline uninstall on the product’s supported systems. If offering Quick Install, [rehearse the exact paste block](#rehearse-quick-install) with these staged files.
4. Upload the applicable saved installer, product archives and manifests to the tagged GitHub release. Retain the profile, verified bundle, and both source revisions. Distribute the [corresponding source and notices](PROJECT-NOTICE.md) required by the license.
5. Download the published assets by exact tag and compare them byte for byte with the reviewed files. If you publish the whole bundle, run `python -m tectrun verify` against its downloaded directory. Smoke-test the published install, update and offline uninstall on the supported systems. If offering Quick Install, check the live Latest selection and complete a fresh install with the published paste route before exposing the block.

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
- Install, update and uninstall need a `mkdir` whose non-recursive invocation fails if another caller created the same directory first. For example, Ubuntu 26.04’s `rust-coreutils 0.10.0-1ubuntu2~26.04.1` can report success for both callers. If refused, put a fixed `mkdir` on PATH, such as GNU mkdir or uutils 0.11.0 or later. A distro backport that reports the same affected upstream version is also refused. [uutils defect](https://github.com/uutils/coreutils/issues/13970) · [Upstream fix](https://github.com/uutils/coreutils/releases/tag/0.11.0)
- Install and update need `tar` that can unpack gzip archives and stream a selected member to standard output. If `tar` invokes an external `gzip`, keep that command on PATH. HTTPS downloads and Quick Install need `curl` with HTTPS support and a usable certificate trust store. Local archive installs and offline uninstall do not need `curl`. Offline uninstall needs the saved installer and its installation record.
- Choose an absolute installation path writable by the user. Install and update execute the verified candidate from `${TMPDIR:-/tmp}` before activation, so the temporary filesystem must permit execution and support named pipes. The POSIX installer uses `mkfifo` for bounded version-probe output, `od` for UTF-8 diagnostic rendering and `sleep` for the 20-second deadline and needs `setsid` on Linux or the system `/bin/bash` on macOS to isolate the probe’s process group. On timeout or interruption it stops the probe and helpers in that group before changing the installation. See the [product executable requirements](CONFIG.md) for helpers that can survive. PATH updates use supported shell startup files. Use `--no-modify-path` if those files are externally managed, then put the chosen installation directory on PATH through your usual configuration.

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

For offline removal, save the verified installer under its original filename and keep the uninstall command printed during installation. Run it from the folder containing the saved script. See the [uninstall instructions](README.md#uninstall).

## Trust and recovery

The product publisher controls the executable, archive, installer and checksums. Public downloads use HTTPS and exact release asset names. The installer verifies the archive digest and tests the executable identity before activation. A digest distributed alongside its asset provides integrity checking within the release. Comparing published files with an independently reviewed build ties those bytes to the build. The caller's shell, environment, tool search path and user account are trusted. Deliberate local fixture or HTTPS mirror use is available through the product's `_DOWNLOAD_BASE` outside public mode.

The per-command lock and shared PATH lock coordinate Tectrun operations. Installation records track local ownership and detect accidental changes to managed files. A hostile process with the same user privileges can manipulate those files, the environment or the locks. A failed restoration reports a retained private stage and refuses to proceed through unresolved state. Preserve the stage and previous executable, restore only verified files, and retry after the reported state is resolved. Hard process termination, storage loss and power loss can require manual recovery.

Windows activation writes explanatory prose and JSON transaction facts to a private `recovery.txt`. A restoration failure may append additional guidance. Windows uninstall writes a JSON cleanup record at the same filename in its own stage. Use these records with the matching installer and preserve referenced backups. The selected display language changes the explanatory prose.

## PowerShell output and encoding

In a top-level saved ConsoleHost invocation with `powershell.exe -File` or `pwsh -File`, Tectrun writes its own messages and retry commands as UTF-8 without a BOM to redirected OS stdout and stderr. Tectrun warnings appear as text on stdout. PowerShell argument errors and native subprocess diagnostics use their host’s output behavior.

A saved script invoked by another PowerShell command and a pasted Quick Install block use the caller’s streams. In-process status and warnings use streams 6 and 3. Saved scripts write errors to stream 2 and return status 1. Failures from pasted blocks are terminating PowerShell errors.

Interactive rendering uses the host console. Windows Console Host can visibly render the directional isolates in Arabic prose. Copyable commands are printed on separate lines. Use a UTF-8 host to capture translated native child diagnostics because PowerShell decodes captured native output using its configured encoding. Latest selection and the completion acknowledgement use separate ASCII protocols. See [Windows qualification](QUALIFICATION.md#windows) for console and pipe checks. [Console output encoding](https://learn.microsoft.com/en-us/dotnet/api/system.console.outputencoding)
