# Installer catalogs

English is always available. To offer other shipped languages, set `enabled` in the release profile’s `[languages]` table. The engine considers only the enabled catalogs when resolving native locale preferences or an explicit language selection. An unavailable explicit selection falls back to English. The bootstrap uses English diagnostics before it starts the engine. [Profile language settings](../CONFIG.md)

`en.json` owns the wording. Declare each message as a complete sentence or block and give each named argument a snake_case name. Use `{argument}` placeholders and double braces for literal braces. The Rust compiler generates a typed variant with exactly the declared arguments. [English catalog](en.json)

- Use `inline` for short values such as names and paths. The renderer isolates inline text in both left-to-right and right-to-left messages. It also adds right-to-left direction marks where the catalog requires them.
- Use `block` for multiline diagnostics or copyable commands. The renderer leaves block arguments intact.
- Declare a numeric argument with `count`. Supply an `other` form and any additional forms the language needs. ICU4X selects the CLDR cardinal form and formats the number. Right-to-left rendering also isolates the formatted number.

Each translation records the exact English source template, its SHA-256 fingerprint, and the translated template. Hash the UTF-8 bytes for a single template. For plurals, hash the compact UTF-8 JSON object with sorted keys. A stale fingerprint, malformed or missing argument, unexpected message, or embedded bidirectional control fails compilation. Keep flags, paths used as data, and release tags intact when translating their surrounding text.

Some engine refusals and publisher messages still have English wording. An `english_fallback` declaration intentionally uses English for that message in every language. To retire a fallback, remove the declaration and supply the message in all eight translated catalogs. The compiler rejects missing translations for messages outside the explicit fallback list. [English catalog](en.json)

The language manifest defines the available tags, locale aliases, and right-to-left catalogs. Each translated catalog declares `assistance` as `machine` or `human` and `review` as `pending` or `approved`. All eight translations are currently machine-assisted and pending fluent review. The engine displays a notice when it selects a pending machine-assisted catalog. [Language manifest](languages.json)

| Term | Translator context |
|---|---|
| Installation record | Local evidence of the files and PATH entries owned by an installation. |
| PATH | The command search path. Preserve the identifier. A PATH entry is one directory. |
| Release tag | A release identifier such as `v1.2.3`. Keep its exact spelling. |
| Managed executable | An executable owned by a verified installation record. |
| Unmanaged executable | An existing executable without verified installer ownership. Explicit replacement preserves the original outside the install directory. |
| Rollback | Reversing an interrupted operation automatically. |

Review translations for the same operation together on a disposable installation. Check terminology, meaning, and the action the reader should take. Mark a catalog `approved` after a fluent reviewer approves its wording. [Qualification](../QUALIFICATION.md)
