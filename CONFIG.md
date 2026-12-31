# Product profile

Copy an example to `tectrun.toml` in your product repository and replace the fixture values. Pass the file to `tectrun build --profile` or use the GitHub Action, which defaults to `tectrun.toml`. Pass the tag and product revision separately. [Build a product release](README.md#publish-a-product) · [Release checklist](RELEASE.md#publish-a-product-release)

The profile is UTF-8 TOML 1.1 and may be up to 64 KiB. Set the integer `schema_version = 2` at the top level. The publisher rejects duplicate keys, unknown fields and unsupported schema versions. It records the archive and engine byte counts and SHA-256 digests and writes them into the release plan. Leave digest fields out of the profile. [TOML parser](crates/publisher/src/profile.rs) · [Profile rules](crates/core/src/profile.rs) · [Release-plan format](crates/plan/src/lib.rs)

## Product and release

| Table | Field | Contract |
|---|---|---|
| `[product]` | `id` | Stable product identity for ownership checks. Start with a lowercase ASCII letter and use up to 48 characters including lowercase letters, digits and hyphens. |
| | `name` | Display name of 1–120 Unicode scalar values after NFC normalization. Avoid leading or trailing whitespace and controls, formatting characters and line separators. |
| | `command` | Installed executable basename and first word of the version probe’s output. Start with an ASCII letter and use up to 48 characters including letters, digits, underscores and hyphens. Windows appends `.exe`. |
| | `environment_prefix` | Prefix for product-specific variables such as `MY_TOOL_INSTALL_DIR`. Start with an uppercase ASCII letter and use up to 40 uppercase letters, digits and underscores. |
| | `windows_folder` | One directory component below `%LOCALAPPDATA%\Programs`. Follow the display text and Windows name rules. Percent signs and semicolons are refused. Required when a Windows target exists. Omit for Unix-only products. |
| `[release]` | `repository` | Public GitHub repository in `owner/repository` form. |

The owner is 1–39 ASCII letters, digits and hyphens. It starts and ends with a letter or digit and contains no consecutive hyphens. The repository name is 1–100 ASCII letters, digits, underscores, dots or hyphens. It cannot end in a dot or `.git`. This keeps the release URL’s repository component distinct from dot paths and Git remote suffixes. Names beginning with a dot are allowed, including `.github`.

The product tag is `vX.Y.Z`. Use three decimal components of at most nine digits each and omit leading zeros except for zero itself. The product revision is a full lowercase hexadecimal Git object ID of 40 or 64 characters. Use the revision that produced the archives. [Machine grammars](crates/core/src/grammar.rs)

## Targets and archives

Provide one or more `[[targets]]` tables, up to ten in a profile. Declare each OS and architecture pair once on macOS and Windows. On Linux, declare a separate target for each libc you support on that architecture.

| Field | Contract |
|---|---|
| `os` | `macos`, `linux` or `windows` |
| `arch` | `x86_64` or `aarch64` |
| `libc` | Required on Linux. Use `gnu`, `musl` or `static`. Omit on macOS and Windows. |
| `asset` | Basename of the archive in the publisher’s `--archives` directory. Use `.tar.gz` for macOS or Linux and `.zip` for Windows. Archive asset names are unique without regard to ASCII case. |
| `archive_root` | Optional enclosing directory basename. Omit for a flat archive. |
| `executable` | Required executable member basename, with `.exe` on Windows. The member name can differ from the installed command. |
| `legal_files` | Optional list of up to 16 legal file basenames. Defaults to an empty list. These names and the executable name must be distinct without regard to ASCII case. |

The engine prefers the Linux archive matching the libc detected from `/bin/sh`. If no match exists, it uses an explicit `static` archive when present. Without a compatible target it refuses before downloading. [Target selection](crates/core/src/profile.rs) · [Host libc detection](crates/os/src/libc_detection.rs)

Use 1–120 ASCII letters, digits, underscores, dots or hyphens for basenames. Begin with a letter, digit or underscore. Asset and root templates can contain `{version}`, which expands to the product tag without its leading `v`. The unexpanded template may be up to 160 bytes and the expanded basename must obey the same name rules.

Reserve `release-plan.json`, `install.sh`, `install.ps1`, `quick-install.sh`, `quick-install.ps1` and the asset prefix `tectrun-engine-` for the publisher. These reservations are case-insensitive.

Windows name rules apply to configured components on every OS. They refuse device names such as `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM1`–`COM9` and `LPT1`–`LPT9`, including the superscript forms for 1, 2 and 3. Device stems stay reserved with an extension. Trailing dots and spaces are refused. [Component validation](crates/core/src/grammar.rs)

Each configured executable and legal file must occur exactly once as a nonempty regular file. In a flat archive use its basename, such as `test-tile`. In a rooted archive use `archive_root/basename`. Use `/` as a separator and omit a leading `./`. The installer rejects absolute paths, parent traversal, links, special files, duplicate names and portable case and Unicode normalization collisions. Windows ZIP files use stored or deflate compression. [Member rules](crates/core/src/archive.rs) · [Archive reader](crates/os/src/archive.rs) · [Version probe and publisher rehearsal](RELEASE.md#product-integration-contract)

The publisher validates the same archive structure as the installer before writing a bundle. Use standard short TAR headers inside a single gzip member, or ordinary single-disk ZIP32 with stored or deflate compression. The reader limits an archive to 4,096 entries, a TAR stream to 512 MiB decoded, and selected members to 128 MiB total. ZIP central-directory metadata is capped at 2 MiB. Release plans cap an archive at 256 MiB compressed and an engine at 16 MiB. [Archive reader](crates/os/src/archive.rs) · [Plan limits](crates/core/src/profile.rs)

## Languages

English is always enabled. To make other languages available, list their exact tags in `[languages].enabled`. The supported opt-ins are `lv`, `ar`, `ko`, `ja`, `zh-Hans`, `zh-Hant`, `es` and `de`. The publisher refuses duplicate or unknown tags. Omit the table for English alone. Pending machine-assisted translations carry an on-screen notice when selected. The brief bootstrap diagnostics use English. [Installer language selection](README.md#installer-language) · [Catalog definitions](catalogs/README.md)

```toml
[languages]
enabled = ["lv", "ja"]
```

## Examples

- [Minimal](examples/minimal.toml) uses a flat Linux x86-64 musl archive.
- [All targets](examples/all-targets.toml) uses rooted archives, legal files and both Linux libc families.
- [GNU only](examples/gnu-only.toml) requires glibc.
- [Languages](examples/languages.toml) opts into Latvian and Japanese.
- [Display text](examples/hostile-text.toml) exercises shell punctuation, right-to-left text and a decomposed accent.
