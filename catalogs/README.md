# Installer catalogs

`en.json` owns the English wording. Each message declares its named arguments as `inline` or `block`. The Rust compiler generates a typed variant with exactly those arguments. Use snake_case names, complete sentences or blocks, and `{argument}` placeholders. Use doubled braces for literal braces.

`languages.json` declares the shipped language tags, locale aliases and right-to-left languages. English is always available. Publishers opt into other languages in their release profile. The engine displays a translated notice when a selected catalog was machine-assisted and its review is `pending`.

Each translation records the English source template, its SHA-256 fingerprint and the translated template. Hash the exact UTF-8 bytes for a single template. For plural templates, hash a compact UTF-8 JSON object with sorted keys. A changed source, malformed placeholder, missing or extra message, or embedded bidi control fails the build. The compiler inserts direction marks and isolates inline arguments in right-to-left output. Block arguments can contain multiple lines or copyable output and are left intact.

Declare a numeric argument with `count` and provide an `other` form plus any additional forms needed by the language. The renderer selects CLDR cardinal categories and formats numbers with ICU4X. Messages marked `english_fallback` have no translations. This includes the bootstrap diagnostics and engine messages awaiting translation.

| Term | Translator context |
|---|---|
| Installation record | Local evidence of the files and PATH entries owned by an installation. |
| PATH | The command search path. Preserve the identifier. A PATH entry is one directory. |
| Release tag | A release identifier such as `v1.2.3`. Keep its exact spelling. |
| Managed executable | An executable owned by a verified installation record. |
| Unmanaged executable | An executable without verified installer ownership. Explicit replacement preserves the original outside the install directory. |
| Rollback | Reversing an interrupted operation automatically. |

Review translations for the same operation together on a disposable installation. Check terminology, meaning, and the action the reader should take. Mark a catalog `approved` after a fluent reviewer approves its wording.
