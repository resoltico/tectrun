# Tectrun

Tectrun generates standalone scripts that install, update and uninstall command-line tools for the current user. Publishers configure the scripts in a product profile and distribute them with the product’s GitHub releases.

- **Installing a tool?** Start on the tool’s download page, then follow the [installer instructions](#install-update-or-uninstall-a-product).
- **Publishing a tool?** Start with the [product profile](CONFIG.md), [build a bundle](#build-from-a-clean-checkout), and follow the [product release checklist](RELEASE.md).
- **Contributing to Tectrun?** See the [qualification guide](QUALIFICATION.md) and [contribution terms](PROJECT-NOTICE.md#contribution-terms).

## When Tectrun fits

Tectrun fits publishers who provide a command-line executable for each supported system and want users to install it for their own accounts. A native Linux package is useful when administrators manage installations across machines, dependencies come from the distribution, or users expect updates through their package manager.

| Decision | Generated Tectrun installer | Native Linux package, such as a DEB or RPM |
|---|---|---|
| Where to get it | Download the installer from the product’s GitHub release or use the publisher’s Quick Install block. | Get the package from an enabled software source or install a package file supplied by the publisher. |
| Who manages it | The script records the files and PATH entries it manages under your account. PATH is the list of folders your shell searches for commands. | The package manager records installed files and can manage shared system directories and services. |
| Dependencies | The publisher supplies the executable and tells you which libraries or tools it needs. The installer leaves dependency setup to the publisher’s instructions. | Packages declare dependencies. The package manager can install available dependencies from enabled sources. |
| Updates and removal | Run the installer for the desired version against the original installation directory. For offline removal, keep the installed version’s installer, printed uninstall command, and local installation record. | Use the package manager to update or remove the package. Repository updates depend on the versions available from enabled sources. |
| Verification | Quick Install checks the script against the release checksum. The saved script checks the archive against its release checksum and runs the executable’s version check before installation. | Follow the package manager’s repository authentication policy and the publisher’s verification instructions for directly downloaded packages. |

If both routes are available, use the method you chose to update or remove the installation. [Debian package management](https://www.debian.org/doc/manuals/debian-reference/ch02.en.html) · [DNF5 installation](https://dnf5.readthedocs.io/en/latest/commands/install.8.html) · [Tectrun release trust](RELEASE.md#trust-and-recovery)

## Install, update or uninstall a product

Use the installer for a system and architecture listed by the product publisher. Tectrun targets x86-64 and ARM64 on macOS, Linux and Windows. macOS and Linux use a POSIX shell and [native command-line tools](RELEASE.md#posix-runtime-requirements). Windows uses Windows PowerShell 5.1 or PowerShell 7, requires a local drive for installation, and uses `curl.exe` for HTTPS downloads. Run the installer under the account that will use the tool. [Qualification targets and evidence](QUALIFICATION.md#qualification-targets-and-evidence)

Installing, updating, reinstalling or selecting an older release manages the executable, its installation record, packaged legal files and tracked PATH edits. Uninstall removes those installer-owned resources where it can verify ownership. Application settings, user files and other app data remain. Follow the product’s release instructions for setup, data compatibility, reset and any supervised deployment. [Product integration contract](RELEASE.md#product-integration-contract)

### Use a saved installer

Save `install.sh` for macOS or Linux, or `install.ps1` for Windows, from the product’s release page. Follow the publisher’s verification instructions before running it. [Check a saved installer’s checksum](RELEASE.md#verify-a-saved-installer)

Open a terminal in the folder containing the verified script. On Windows, open Windows PowerShell or PowerShell 7 in that folder.

#### Install or update

**macOS or Linux**

~~~sh
sh ./install.sh
~~~

**Windows**

~~~powershell
.\install.ps1
~~~

The script installs the version of the release you downloaded. If you request a version explicitly or through the product’s `*_VERSION` variable, it must match that release. To update, run the target release’s installer against the same directory. To use a nondefault directory, pass its absolute path with `--install-dir` on macOS or Linux or `-InstallDir` on Windows.

The installer prefers the command-line directory, then the product’s `*_INSTALL_DIR` setting. The default is `$XDG_BIN_HOME` when set and nonempty, otherwise `$HOME/.local/bin`, on macOS and Linux. On Windows the default is `%LOCALAPPDATA%\Programs\<windows_folder>`, where the publisher chooses `windows_folder`.

Use `--no-modify-path` or `-NoModifyPath` to leave PATH settings alone. Open a new terminal if the installer says it changed PATH. You can also run the executable using the full path the installer prints.

#### Uninstall

Keep the verified script for the installed release under its original filename and save the uninstall command the installer prints. Run that command from the folder containing the script. It uses the original install directory even if your defaults changed. Leave the local installation record in place. Uninstall works offline and preserves application data. A saved script from another release can also remove the installation if it can verify that record and the installation location.

If the installation uses the current default directory, run the applicable command below.

**macOS or Linux**

~~~sh
sh ./install.sh --uninstall
~~~

**Windows**

~~~powershell
.\install.ps1 -Uninstall
~~~

For uninstall, you can pass the install directory and PATH opt-out. Leave out `--version`, `--replace-unmanaged` and `--public` on macOS and Linux, or `-Version`, `-ReplaceUnmanaged` and `-Public` on Windows. The installer ignores an inherited `*_VERSION` and refuses `*_UNINSTALL=1`. Clear that setting and use the explicit uninstall switch.

If the installer reports a retained PATH entry, check it before editing PATH yourself. A shared install directory, PATH opt-out or an entry the installer cannot verify can cause it to leave PATH alone. Successful uninstall discards the installation record, so repeating it cannot remove the entry. Confirm that no other command needs the directory. On POSIX, inspect the current startup file and remove a line only if it matches exactly once and you can attribute it to this installation using its Tectrun marker. On Windows, inspect the current account’s user PATH and verify the exact directory segment. Leave duplicate, edited or otherwise ambiguous entries in place. These steps apply only to the startup files or user PATH involved in the installation.

Run `sh ./install.sh --help` or `.\install.ps1 -Help` for options and the exact names of the product’s environment variables.

### Quick Install

If the publisher offers Quick Install, review and copy its complete block into `/bin/sh` on macOS or Linux or into PowerShell on Windows. Quick Install uses the release GitHub designates as Latest and requires a stable version tag. To choose a version yourself, use that release’s saved installer.

When Quick Install cannot confirm installation after verifying the script, it normally prints where it kept the verified file and a command to retry that same release. If an executable without an installation record can be replaced, the installer prints a separate command for that explicit choice. An explicit request to skip PATH edits is included in the retry command. You can also opt out of PATH edits in the retry shell by setting the product’s `*_NO_MODIFY_PATH=1`.

Quick Install normally removes its download after successful installation or failed verification. If Quick Install confirmed installation but could not remove its own temporary files, it reports the active installation and the temporary path and returns a nonzero status. If it could not confirm installation, check the installed command before retrying. If you need offline removal, download and verify the saved installer for the exact tag shown during installation and keep the printed uninstall command. [Quick Install checks and cancellation](RELEASE.md#quick-install-and-manual-review)

### Installer language

The saved installer and Quick Install have catalogs for English (`en`), Latvian (`lv`), Arabic (`ar`), Korean (`ko`), Japanese (`ja`), Simplified Chinese (`zh-Hans`), Traditional Chinese (`zh-Hant`), Spanish (`es`) and German (`de`). The eight translations are machine-assisted and pending fluent review. The language changes help and messages. The commands to run and the installation record work across language changes.

On macOS, the installer tries `LC_ALL` or `LC_MESSAGES` when set, then macOS Preferred Languages in order. It reads `LANG` when the preference is unavailable. On Linux, it reads `LC_ALL`, `LC_MESSAGES` or `LANG` in that order. Outside the C/POSIX locale family it tries the `LANGUAGE` list first, then the base locale. PowerShell reports command-line errors, such as a missing argument value, before Tectrun selects its language. PowerShell Core uses its session UI culture. Windows PowerShell 5.1 uses the account’s Windows display-language override when available and otherwise uses its session UI culture.

Set `TECTRUN_LANG` to request a language. For example, `es-MX` selects Spanish, and `zh-TW` selects Traditional Chinese. An explicit `Hans` or `Hant` script takes precedence over region. An unsupported or invalid override selects English. An empty override enables automatic selection.

These commands show help in the selected language without making installation changes. Run them with a verified saved installer.

**macOS or Linux**

~~~sh
TECTRUN_LANG=es-MX sh ./install.sh --help
~~~

**Windows**

~~~powershell
& {
    $previous = $env:TECTRUN_LANG
    try {
        $env:TECTRUN_LANG = 'zh-Hant'
        & .\install.ps1 -Help
    } finally { $env:TECTRUN_LANG = $previous }
}
~~~

### Windows troubleshooting

If PowerShell blocks the script, inspect the effective settings with `Get-ExecutionPolicy -List` and follow your organization’s policy for reviewed scripts. [PowerShell execution policies](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_execution_policies)

With Windows PowerShell 5.1, choose an install directory shorter than 248 characters with room for files and staging directories underneath it. PowerShell 7 can use longer directories where the host and filesystem support them. [Windows path length limits](https://learn.microsoft.com/en-us/windows/win32/fileio/maximum-file-path-limitation)

Use an ordinary absolute local-drive path, such as `C:\Users\you\Tools\my-tool`. Choose a directory whose ancestors contain no junctions or other reparse points. When allowing the installer to edit PATH, keep semicolons and percent signs out of the installation path.

If uninstall reports committed removal and a private staging cleanup failure, resolve what blocked cleanup, such as folder permissions or a program holding a file open. Use the guarded recovery procedure to preserve the stage before retrying. [Windows uninstall stage recovery](RELEASE.md#windows-uninstall-stage-recovery)

## Build from a clean checkout

Clone the repository with Git and use the CPython release in [`.python-version`](.python-version). The builder uses Git to record its source revision, so start from a checkout. GitHub’s source archives omit Git metadata. Use `python3` if that is the name of the pinned interpreter on your system. The output directory must be new, and its parent must support atomic directory rename without replacing an existing destination.

On WSL, choose a new directory on the Linux filesystem, for example `--output "$HOME/tectrun-dist"` on ext4. Some Windows-mounted locations reject the required atomic rename. When building on Windows with an active Sandbox, place the output outside any Sandbox-mapped directory if publication reports a sharing violation.

The [rooted Windows example](examples/versioned-rooted.toml) uses separate archive and installer manifests. To build the [flat Unix example](examples/minimal-unix.toml) with a shared manifest, substitute its profile path in both commands and choose a new output directory.

These commands render and verify a synthetic bundle using the example profile and checkout.

~~~sh
git clone https://github.com/resoltico/tectrun.git
cd tectrun
python -m tectrun --version
python -m tectrun build --profile examples/versioned-rooted.toml --tag v1.2.3 --product-revision aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa --output dist
python -m tectrun verify --profile examples/versioned-rooted.toml --tag v1.2.3 --product-revision aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa --output dist
~~~

For a product release, commit a [profile](CONFIG.md) in the product repository and pass its path with `--profile`. Use the product’s tag and the full Git object ID used to build its archives. Tectrun separately records the generator’s version and source revision and requires clean generator inputs.

A bundle contains `install.sh`, `install.ps1`, `quick-install.sh`, `quick-install.ps1` and `bundle.json`. The publisher prepares the executable archives, writes the release manifests, and rehearses the matching saved installer and Quick Install block before distributing instructions. For a bundle covering both Unix and Windows, combine the target tables and set the profile-wide manifest names once. [Profile reference](CONFIG.md) · [Product release checklist](RELEASE.md)

## Source map

[Profile validation](tectrun/profile.py) and [machine protocols](tectrun/protocol.py) own the shared build rules. The [renderer](tectrun/render.py) assembles the artifacts and verifies their bytes. The [publisher](tectrun/publish.py) writes the complete bundle atomically. [Installer catalogs](tectrun/catalogs/README.md) own vocabulary and message signatures, which the [catalog compiler](tectrun/localization.py) emits for the native scripts. The [POSIX](posix/) and [PowerShell](powershell/) fragments handle acquisition, storage, recovery, PATH and presentation for their platforms.

[`VERSION`](VERSION) owns the generator version. The product version, generator version, and profile, bundle and installation-record formats have separate identifiers. [Qualification](QUALIFICATION.md) · [Licensing](PROJECT-NOTICE.md)
