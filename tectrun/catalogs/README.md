# Installer catalogs

[`en.json`](en.json) owns the source wording. Catalog IDs describe outcomes, guidance and state transitions. Each translated entry records the SHA-256 fingerprint of the exact English UTF-8 string and the translated template. The catalog’s assistance and review fields apply to every entry. All eight localized catalogs are machine-assisted and pending fluent review.

Declare the positional argument names in the order used by the native callers. Use complete sentences or blocks, with those named parameters in braces. English and translated sentences can reorder or repeat placeholders without changing the call signature. Double braces for literal braces. Keep filenames, switches, environment variables, tags and native process details as data or exact literals. Copyable commands are assembled by the POSIX and PowerShell adapters and printed on their own lines.

| Term | Translator context |
|---|---|
| Installation record | Local record used to establish which files and PATH entries the installer owns. It is unrelated to a purchase. |
| PATH | The command search path. Preserve the identifier. A PATH entry is one directory. |
| Exact release tag | A release identifier such as `v1.2.3`. Keep its spelling and leading `v` when shown. |
| Managed executable | An executable owned by a verified installation record. |
| Unmanaged executable | An existing executable without verified installer ownership. Explicit replacement preserves the original outside the install directory. |
| Recovery | Inspection of preserved files and, when needed, manual restoration after a failure or explicit replacement. |
| Rollback | The installer’s own attempt to undo a partially applied transaction. |
| Retained files | Files deliberately left in place for possible retry, inspection, or restoration. Preserve all exact names that identify recovery files. |

English declarations are grouped by their artifact surfaces. The renderer selects shared and artifact-specific groups. Group membership comes from the catalog, using the declarations in the source catalog. Each message ID is declared once. Generated renderers check that the selected artifact includes the ID and that callers supply exactly the declared arguments. Rendering errors use an invariant diagnostic and fail the operation’s status while allowing required cleanup and rollback to finish.

PowerShell binder diagnostics and external commands supply their own wording.

## Review translations

Review all messages for the same operation together on a disposable installation. Check what changed, what stayed in place, and the action the user should take. Pay particular attention to modified programs, moved installation records, PATH edits, retained backups and incomplete rollback. The build checks keys, source fingerprints, argument names and invariant literals. Fluent reviewers check terminology and meaning before marking entries reviewed. [Localization qualification](../../QUALIFICATION.md#installer-localization)
