# Product integration and release verification

This guide is for maintainers who publish a product with generated Tectrun installers. To qualify a tag of the Tectrun generator itself, use [Tectrun source-tag qualification](QUALIFICATION.md#qualify-a-tectrun-source-tag). Build installers from a Git checkout of the reviewed Tectrun revision.

1. Pin a reviewed Tectrun Git revision and use the CPython release in [.python-version](.python-version). Check in the [product profile](CONFIG.md) alongside the product. Run the builder from the Tectrun checkout and pass the path to the product profile with `--profile`. Use the product's exact release tag and the full Git object ID used to make the executable archives. The publisher verifies that the profile and payload correspond to that revision.
2. Run `python -m tectrun verify` with the same profile, tag, revision and output directory. The verifier expects exactly the five files in the [generated bundle](README.md#build-from-a-clean-checkout). Keep that verified directory. Independently check the executable version, target architecture, archive members and legal files. Exercise install, update and offline uninstall with the exact scripts on the product's supported systems. See [Tectrun qualification](QUALIFICATION.md) for generator checks.
3. Keep the verified bundle as it is. Stage the archives and release copies of the installer scripts in a separate directory and [generate the checksum manifests](#checksum-manifests) there. Preserve the installer bytes, including line endings and the PowerShell BOM.
4. Upload the product archives, the applicable `install.sh` or `install.ps1`, and the configured manifests to the tagged GitHub Release. Publish the contents of the applicable Quick Install snippet in product documentation. Retain the profile, the reviewed bundle including `bundle.json`, and the two Git revisions. Distribute the [corresponding source and notices](PROJECT-NOTICE.md) required by the license.
5. Download the published assets back by exact tag. Compare each published installer, archive and manifest byte-for-byte against its reviewed local copy. If you also publish the whole generated bundle, download its five files into a separate directory and run `python -m tectrun verify` there. Check the repository, tag and asset names, and smoke-test the published install, update and offline uninstall on the supported systems. Use immutable releases where available.

## Checksum manifests

Use the filenames set in the [product profile](CONFIG.md). Write archive entries to `checksum_manifest` and installer entries to `installer_manifest`. If both names are the same, write both sets of entries to that file. Include each matching basename once. A manifest entry contains a filename only, so run the checksum tool from the directory containing the final files.

For example, the Linux fixture profile uses one manifest for its ARM64 archive and `install.sh`. Run this from the release staging directory after placing both files there.

~~~sh
sha256sum test-tile-linux-aarch64.tar.gz install.sh > checksums.txt
~~~

On a system with `shasum`, use `shasum -a 256` in place of `sha256sum`.

The Windows fixture profile uses separate manifests. In PowerShell, run these commands from the staging directory containing both archives and `install.ps1`.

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
- Install and update need `tar` that can unpack gzip archives and stream a selected member to standard output. If `tar` invokes an external `gzip`, keep that command on PATH. HTTPS downloads and Quick Install need `curl` with HTTPS support and a usable certificate trust store. Local archive installs and offline uninstall do not need `curl`. Offline uninstall needs the saved installer and its local receipt.
- Choose an absolute installation path writable by the user. Install and update execute the verified candidate from `${TMPDIR:-/tmp}` before activation, so the temporary filesystem must permit execution. The POSIX installer uses `sleep` for the 20-second version probe deadline and needs `setsid` on Linux or the system `/bin/bash` on macOS to isolate the probe’s process group. On timeout or interruption it stops the probe and helpers in that group before changing the installation. See the [product executable requirements](CONFIG.md) for helpers that can survive. PATH updates use supported shell startup files. Use `--no-modify-path` if those files are externally managed, then put the chosen installation directory on PATH through your usual configuration.

## Linux compatibility

The POSIX installer selects one archive per operating system and CPU architecture pair. A profile that covers several distributions on one architecture selects the same archive on each of them. The installer can run on Linux x86-64 and ARM64 where the host provides the required shell, tools, and filesystem behavior. See the [qualification matrix](QUALIFICATION.md#linux-distribution-coverage) for the distributions and scenarios exercised by Tectrun.

For each Linux release, verify both layers:

1. List the architectures and Linux environments the product supports. For dynamically linked executables, state the libc and minimum supported userspace or the exact distribution releases that you qualify. Test the exact final executable on the oldest userspace in that range and on each architecture you publish. A shell fixture tests installer behavior without exercising the executable's loader or library dependencies. Alpine uses musl. Generic dynamically linked binaries can require a different loader arrangement on NixOS. [Linux binary compatibility guidance](https://docs.appimage.org/reference/best-practices.html) · [Alpine](https://www.alpinelinux.org/about/) · [NixOS loader documentation](https://wiki.nixos.org/wiki/Nix-ld)
2. Exercise installation, an update, and offline removal with the final scripts and archive. Check the installed executable with a representative product command as well as `--version`. Keep the tested environment and release identity with the result.
3. Give users a per-architecture download path. Name the exact release tag, installer and archive, link the checksum manifest, list any prerequisites, and include both the Quick Install and saved-installer instructions where applicable. When a command is missing, tell users which prerequisite to supply for their distribution.

## Quick Install and manual review

Paste the complete generated snippet into a compatible shell. It resolves `releases/latest` once, validates the selected repository and stable tag, and downloads the tagged installer and its manifest. It verifies the complete installer before running it with that same tag. Quick Install refuses an ambient download mirror. The Windows snippet also refuses ambient uninstall intent.

On Unix the snippet cleans up its temporary download and returns the installer status. On Windows it launches a child in the caller's PowerShell edition and respects the effective execution policy. The child must exit zero and acknowledge completion. If execution fails after verification, the snippet retains the verified script and prints an exact-tag retry command. If the script could not be verified, select and review the exact release manually before retrying.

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

Compare the result with the entry for that exact script filename in the publisher’s installer checksum manifest for the selected release. Uppercase and lowercase hexadecimal letters represent the same digest. Follow the publisher’s verification instructions and inspect the script before running it. Pass `--public --version vX.Y.Z` or `-Public -Version vX.Y.Z` to require public-source acquisition. The installer fetches the pinned payload and its manifest from the same release.

For offline removal, save the verified installer under its original filename and keep the uninstall command printed during installation. Run it from the folder containing the saved script. See the [uninstall instructions](README.md#uninstall).

## Trust and recovery

The product publisher controls the executable, archive, installer and checksums. Public downloads use HTTPS and exact release asset names. The installer verifies the archive digest and tests the executable identity before activation. A digest distributed alongside its asset provides integrity checking within the release. Comparing published files with an independently reviewed build ties those bytes to the build. The caller's shell, environment, tool search path and user account are trusted. Deliberate local fixture or HTTPS mirror use is available through the product's `_DOWNLOAD_BASE` outside public mode.

The per-command lock and shared PATH lock coordinate Tectrun operations. Receipts record local ownership and detect accidental changes to managed files. A hostile process with the same user privileges can manipulate those files, the environment or the locks. A failed restoration reports a retained private stage and refuses to proceed through unresolved state. Preserve the stage and previous executable, restore only verified files, and retry after the reported state is resolved. Hard process termination, storage loss and power loss can require manual recovery.
