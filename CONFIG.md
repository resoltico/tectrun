# Product profile

Copy the [flat Unix example](examples/minimal-unix.toml) or [rooted Windows example](examples/versioned-rooted.toml) to `tectrun.toml` in your product repository and replace the synthetic values with your own. To cover both platforms, use one product and release declaration, include `windows_folder`, and add a target table for each supported system and architecture. Choose shared or separate manifests for the whole release. The builder reads `tectrun.toml` in its working directory by default. Use `--profile PATH` to select the product's file from the Tectrun checkout. Pass the release tag and full product Git object ID separately. [Build and verify a bundle](README.md#build-from-a-clean-checkout) · [Prepare release assets](RELEASE.md#checksum-manifests)

The file is UTF-8 TOML 1.1, limited to 64 KiB. TOML defines the syntax. `schema_version` identifies Tectrun's product profile contract and appears as `profile_schema_version` in `bundle.json`. This builder supports integer schema version `1` and refuses missing or unsupported values. Unknown fields are errors. Strings are literal data except for the allowed name substitution below.

| Location | Field | Contract |
|---|---|---|
| Root | `schema_version` | Exact integer `1`. |
| `[product]` | `id` | Stable lowercase ASCII identity for installer ownership, beginning with a letter, up to 48 characters including digits and hyphens. |
| | `name` | Display name of up to 120 characters, without control characters or leading/trailing whitespace. Unicode is supported. |
| | `command` | Installed command basename and first word of version output. Begins with an ASCII letter, uses letters, digits, underscores and hyphens, and is up to 48 characters. Windows appends `.exe`. |
| | `environment_prefix` | Prefix for product-specific installer options. Uppercase ASCII letter followed by up to 39 uppercase letters, digits or underscores. |
| | `windows_folder` | One Windows directory name for the default location, up to 120 characters. Required for Windows targets and forbidden for Unix-only products. The validator rejects reserved Windows device names, trailing dots or spaces, Windows filename separators and other invalid filename characters, and `%` and `;` in this field. |
| `[release]` | `repository` | Public GitHub `owner/repository`; used to derive HTTPS release URLs. |
| | `checksum_manifest` | Basename of the archive SHA-256 manifest. |
| | `installer_manifest` | Basename of the installer SHA-256 manifest. Defaults to `checksum_manifest`. |
| `[[targets]]` | `os`, `arch` | Unique pair from `macos`, `linux`, `windows` and `x86_64`, `aarch64`. Supply at least one pair. |
| | `asset` | Unique release asset basename. Use `.tar.gz` for macOS or Linux and `.zip` for Windows. |
| | `archive_root` | Optional enclosing directory basename. Omit for a flat archive. |
| | `executable` | Required regular member basename. On Windows it ends in `.exe`. The archive and installed names may differ. |
| | `legal_files` | Optional array of up to 16 distinct regular member basenames. Defaults to an empty array. |

Basenames use up to 120 ASCII letters, digits, underscores, dots or hyphens, beginning with a letter, digit or underscore. Windows device names and trailing dots are refused. Asset and root templates are limited to 160 characters before expansion. `{version}` expands to the product tag without its leading `v`. The exact stable tag format is `vX.Y.Z`. Each decimal component has up to nine digits and uses no leading zero except for zero itself.

Asset names are unique without regard to case. An asset name must differ from both manifest names, ignoring case. Assets and manifests cannot use a bundle filename. The two manifest names must either match exactly and share one file or differ without regard to case. A target's executable and legal-file names must be distinct without regard to case.

Executable and legal members must be nonempty regular files and appear exactly once at their configured paths. In a flat archive, use the basename exactly, such as `test-tile`. In a rooted archive, use `archive_root/basename`. Use `/` as the separator and omit a leading `./`.

Write checksum manifests as ASCII text with LF or CRLF line endings and no byte-order mark. The final line may omit its line ending. Each downloaded archive or installer needs one entry with its exact basename. Use 64 hexadecimal digits, then two spaces or a space and `*`, then the basename.

The executable’s `--version` must write the ASCII bytes for `COMMAND X.Y.Z` followed by a newline to standard output. It must exit zero within 20 seconds. Use the profile’s `command` without `.exe` and the three-part version without the leading `v`. POSIX requires LF. Windows accepts LF or CRLF. The installer checks this output before activation. Both installers close the version probe’s input, drain both output streams, and retain only bounded prefixes. Version-probe diagnostics are displayed as UTF-8. Malformed bytes are shown with the Unicode replacement character, and a partial character at the end of a truncated sample is omitted. Version validation compares the exact output bytes. Version reporting must finish without input and should finish any helper processes it starts. When the POSIX probe times out or is interrupted, the installer stops the probe and helpers in its process group. A helper that leaves the group can survive. On Windows, timeout stops the direct probe, and helpers can survive. The [POSIX](posix/acquisition.sh) and [PowerShell](powershell/acquisition.ps1) acquisition adapters enforce the runtime contract.

Windows version mismatches label stdout and stderr separately, escape control characters, and mark clipped samples with an ellipsis.
