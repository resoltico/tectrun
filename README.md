# Tectrun

Tectrun generates standalone scripts that install, update and uninstall command-line tools for the current user. Product maintainers build the scripts from a TOML profile and publish them with the product's public GitHub release.

- **Installing a tool?** Start with that tool’s download page. Follow its package-manager instructions if you choose a Linux package, or see [how to run a Tectrun installer](#install-update-or-uninstall-a-product).
- **Publishing a tool?** See [when Tectrun fits](#when-tectrun-fits) and [how to build installers](#build-from-a-clean-checkout).

## When Tectrun fits

Tectrun fits a command-line tool that people install for their own accounts from the publisher’s GitHub Releases. Build and test one executable for each operating system and processor type you support. The installer checks the executable’s required `--version` output before installing it. Archive the executable with any required legal notices and publish it under a stable tag such as `v1.2.3`. Tectrun generates the scripts that select the download, check it, and track the installed files for updates and removal. [Product profile and executable requirements](CONFIG.md)

| Decision | Generated Tectrun installer | Native Linux package, such as a DEB or RPM |
|---|---|---|
| Where users get it | The publisher lists installer downloads for supported systems on its GitHub Releases page. | The publisher can offer a package file, or users can find the package through an enabled software source. |
| Who manages the installation | The script runs as the current user and installs in a supported directory that account can write. It records the files and any entries it manages in the shell’s command search path (`PATH`). | The package manager records installed files and can manage shared system directories and services. |
| What the tool needs | The publisher supplies an executable compatible with the user’s system and lists any required libraries and tools. | The package lists required software. A package manager such as APT or DNF can install dependencies available from enabled sources. |
| Updates and removal | Run a newer release’s installer with the same installation directory. For removal without internet access, keep a compatible installer and leave the local installation record in place. | Remove through the package manager. An enabled source can supply updates alongside other managed software. |
| How downloads are checked | The installer checks the archive against the publisher’s checksum. Compare the published files with an independently reviewed build to check that the bytes match. | Use software sources you or your administrator trust. The package manager applies its configured signing policy to repository metadata or packages. |

A native package is a good fit when administrators deploy the tool across many machines, when the tool uses libraries supplied by the distribution, or when users expect updates through the package manager. Teams can offer both routes. If you have two copies installed on Linux, run `command -v TOOL` with the tool's command name to see what your shell would run. Update or remove each copy using its original installation method. [Debian package management](https://www.debian.org/doc/manuals/debian-reference/ch02.en.html) · [DNF5 package installation](https://dnf5.readthedocs.io/en/latest/commands/install.8.html) · [Tectrun release trust](RELEASE.md#trust-and-recovery)

## Install, update or uninstall a product

- macOS and Linux on x86-64 or ARM64, with a POSIX `sh` and the [required host tools and filesystem capabilities](RELEASE.md#posix-runtime-requirements). The product publisher identifies which executables run on each supported system.
- Windows on x86-64 or ARM64, with .NET ZIP support and a local drive for installation. The qualification matrix covers Windows PowerShell 5.1 (`powershell.exe`), PowerShell 7.6 LTS, and PowerShell 7.7 STS (`pwsh.exe`). HTTPS acquisition needs `curl.exe`. Run under the account that will use the product. [Windows PowerShell availability](https://support.microsoft.com/help/5137172) · [Windows qualification](QUALIFICATION.md#windows)

### Quick Install

If the publisher offers Quick Install, start `/bin/sh` from your terminal on macOS or Linux and follow the publisher’s instructions there. On Windows, use PowerShell. Quick Install follows GitHub’s Latest release and requires a stable tag such as `v1.2.3`. The downloaded installer is temporary. For offline removal, find the release tag for the version the installer reports. For example, version `1.2.3` uses tag `v1.2.3`. Download and verify the installer from that release. To install a specific version, use its saved installer directly.

### Use a saved installer

On the product’s release page, save `install.sh` for macOS or Linux or `install.ps1` for Windows. Follow the publisher’s verification instructions before running it. See [how to check the saved installer’s checksum](RELEASE.md#quick-install-and-manual-review). Open a terminal in the folder containing the script and use PowerShell on Windows. The examples below use the installer’s default directory.

#### Install or update

The saved script installs the version of its release tag. Any explicit version you pass must match that tag. To update, run the newer release’s installer. If you used a custom directory or your default has changed, pass the original directory from the saved uninstall command with `--install-dir` on macOS or Linux or `-InstallDir` on Windows.

**macOS or Linux**

~~~sh
sh ./install.sh
~~~

**Windows**

~~~powershell
.\install.ps1
~~~

#### Uninstall

Keep the verified installer under its original name and save the uninstall command printed at the end of installation. Run the printed command from the folder containing the saved script. It includes the actual installation directory and still works if your defaults change. Use the commands below for an installation in the current default directory. Uninstall works without release downloads.

**macOS or Linux**

~~~sh
sh ./install.sh --uninstall
~~~

**Windows**

~~~powershell
.\install.ps1 -Uninstall
~~~

Run `sh ./install.sh --help` or `.\install.ps1 -Help` for all options and product-specific environment variables.

To choose a directory explicitly, use `--install-dir` on macOS or Linux or `-InstallDir` on Windows. Give an absolute path, on a local drive for Windows. The installer uses the command-line choice first, then the product’s `*_INSTALL_DIR` environment variable. Run the installer’s help command to see the exact variable name. The platform fallback is `$XDG_BIN_HOME` or `$HOME/.local/bin` on macOS and Linux, and `%LOCALAPPDATA%\Programs\<windows_folder>` on Windows. The publisher sets `windows_folder`. Use the original directory for updates and removal, even if an environment setting changes.

Use `--no-modify-path` or `-NoModifyPath` to leave persistent PATH configuration alone. If the command is missing from your current session after installation, open a new shell that reads the updated PATH or run the executable by its full path. Uninstall can leave a PATH entry when other files share the directory or when it can no longer identify the owned entry uniquely.

If PowerShell blocks a saved installer under its execution policy, inspect the effective settings with `Get-ExecutionPolicy -List` and follow your organization's policy for reviewed scripts. [PowerShell execution policies](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_execution_policies)

With Windows PowerShell 5.1, choose an install directory shorter than 248 characters and leave room for the files and staging directories created beneath it. PowerShell 7 can use longer directories when the host and filesystem support them. [Windows path length limits](https://learn.microsoft.com/en-us/windows/win32/fileio/maximum-file-path-limitation)

## Build from a clean checkout

Maintainers need Git and the exact CPython release in [.python-version](.python-version). Run the commands from a reviewed Tectrun checkout. Use `python3` in place of `python` if that is how you invoke the pinned interpreter. The build creates `dist` and requires that path to be absent beforehand. Use the same output path for verification.

This example builds and verifies a synthetic bundle whose profile declares Windows x86-64 and ARM64 targets. To build a bundle for a synthetic Linux ARM64 target, use `examples/minimal-unix.toml` in both commands.

~~~sh
python -m tectrun --version
python -m tectrun build --profile examples/versioned-rooted.toml --tag v1.2.3 --product-revision aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa --output dist
python -m tectrun verify --profile examples/versioned-rooted.toml --tag v1.2.3 --product-revision aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa --output dist
~~~

For a product release, adapt one of the [sample profiles](CONFIG.md), commit it as `tectrun.toml` in the product repository, and pass its path with `--profile`. Use the product's exact release tag and the full Git object ID used to build its archives. Choose a new output directory inside an existing parent on a local filesystem that supports atomic no-replace directory rename. The builder checks that its own source inputs are committed.

Each bundle contains `install.sh`, `install.ps1`, `quick-install.sh`, `quick-install.ps1` and `bundle.json`. The profile declares the supported OS and architecture pairs. Publish installation instructions for those targets. See the [product release checklist](RELEASE.md) for what to upload and verify.

## Component and version ownership

`tectrun/profile.py` owns the build schema and platform declarations. `tectrun/render.py` owns artifact composition, literal encoding and exact-byte verification. `tectrun/publish.py` owns atomic directory publication. The modules in `posix/` and `powershell/` own acquisition, platform integration, receipt storage, PATH and filesystem recovery. The entry fragments handle platform CLI conventions and diagnostics.

[`VERSION`](VERSION) is the source of truth for Tectrun's own public version. The CLI, generated headers and metadata derive it from that file. The product release tag and source revision describe the downstream product, the Tectrun commit identifies the generator sources, and the profile, bundle and receipt formats each have an independent compatibility identifier.

See [qualification](QUALIFICATION.md) for developer checks and [licensing](PROJECT-NOTICE.md) for source and contribution terms.
