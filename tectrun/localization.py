# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Validate installer catalogs and compile them to native message templates."""

import hashlib
import json
import re
from string import Formatter
from typing import NamedTuple
lazy from pathlib import Path

SOURCE_AND_TRANSLATION = 2
INVOCATION_SWITCHES = re.compile(
    r"(?<![A-Za-z0-9_/-])(?:--[a-z][a-z0-9_-]*|-[A-Z][A-Za-z0-9_-]*)(?![A-Za-z0-9_-])"
)
INVOCATION_LITERALS = re.compile(
    r"(?<![\w/])(?:DOWNLOAD_BASE|sha256sum|shasum|"
    r"recovery\.txt|previous-state|previous-binary|rewrite\.\*/file|preimage|postimage|restore-image)"
    r"(?![a-zA-Z])"
)


def literal(value: str) -> str:
    """Quote UTF-8 text directly for a POSIX shell."""
    return "'" + value.replace("'", "'\"'\"'") + "'"


def read_json(path: Path) -> dict:
    """Reject duplicate keys at every level before interpreting JSON."""

    def unique(pairs: list) -> dict:
        result = {}
        for key, value in pairs:
            if key in result:
                msg = f"{path.stem}/{key}: duplicate key"
                raise ValueError(msg)
            result[key] = value
        return result

    record = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)
    match record:
        case dict():
            return record
        case _:
            msg = f"{path.stem}: expected a JSON object"
            raise ValueError(msg)


def template(text: str, context: str) -> tuple[tuple[str, str | None], ...]:
    """Accept literal text, escaped braces and plain named parameters."""
    if isinstance(text, str) and text and "\r" not in text and "\0" not in text:
        rest = re.sub(r"\{\{|\}\}|\{[a-z][a-z0-9_]*\}", "", text)
        if "{" not in rest and "}" not in rest:
            return tuple((part, name) for part, name, _, _ in Formatter().parse(text))
    msg = f"{context}: malformed message template"
    raise ValueError(msg)


def fingerprint(text: str) -> str:
    """Identify the exact English text reviewed by a translator."""
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def parameter_names(parts: tuple[tuple[str, str | None], ...]) -> set[str]:
    """Return each placeholder name used by a template."""
    return {name for _, name in parts if name is not None}


class SourceMessage(NamedTuple):
    """The English template and its independently declared call signature."""

    text: str
    arguments: tuple[str, ...]
    parts: tuple[tuple[str, str | None], ...]


def source_message(entry: object, context: str) -> SourceMessage:
    """Validate an English declaration without deriving its argument order."""
    if not isinstance(entry, dict) or entry.keys() != {"arguments", "text"}:
        msg = f"{context}: expected a source message with arguments and text"
        raise ValueError(msg)
    names = entry["arguments"]
    parts = template(entry["text"], context)
    if (
        not isinstance(names, list)
        or any(not isinstance(name, str) for name in names)
        or len(names) != len(set(names))
        or set(names) != parameter_names(parts)
    ):
        msg = f"{context}: template parameters must match the declared argument signature"
        raise ValueError(msg)
    return SourceMessage(entry["text"], tuple(names), parts)


def _source_groups(path: Path) -> dict[str, dict[str, SourceMessage]]:
    groups = {}
    seen = set()
    for group, entries in read_json(path).items():
        if not re.fullmatch(r"[a-z][a-z0-9-]+", group) or not isinstance(entries, dict) or not entries:
            msg = f"en/{group}: invalid or empty message group"
            raise ValueError(msg)
        messages = {}
        for key, entry in entries.items():
            context = f"en/{group}/{key}"
            if not re.fullmatch(r"[a-z][a-z0-9-]+", key) or key in seen:
                msg = f"{context}: invalid or duplicate message ID"
                raise ValueError(msg)
            seen.add(key)
            messages[key] = source_message(entry, context)
        groups[group] = messages
    return groups


class Catalogs:
    """The source vocabulary and all complete translations shipped with it."""

    def __init__(self, path: Path) -> None:
        """Load the catalog inputs from the generator source tree."""
        policy = read_json(path / "languages.json")
        if (
            policy.keys() != {"languages", "aliases", "right_to_left"}
            or not isinstance(policy["languages"], dict)
            or not isinstance(policy["aliases"], dict)
            or not isinstance(policy["right_to_left"], list)
            or any(not isinstance(tag, str) for tag in policy["right_to_left"])
        ):
            msg = "languages: invalid language declarations"
            raise ValueError(msg)
        self.languages = policy["languages"]
        self.aliases = policy["aliases"]
        self.rtl = policy["right_to_left"]
        if (
            "en" not in self.languages
            or any(not re.fullmatch(r"[a-z]{2,3}(?:-[A-Z][a-z]{3})?", tag) for tag in self.languages)
            or any(not isinstance(name, str) or not name for name in self.languages.values())
            or any(
                not re.fullmatch(r"[a-z]{1,8}(?:-[A-Z]{2})?", alias)
                or not isinstance(target, str)
                or target not in self.languages
                for alias, target in self.aliases.items()
            )
            or {tag.lower() for tag in self.languages}.intersection(self.aliases)
            or not set(self.rtl) <= self.languages.keys()
        ):
            msg = "languages: invalid language declaration or alias"
            raise ValueError(msg)
        self.groups = _source_groups(path / "en.json")
        self.source = {key: message for group in self.groups.values() for key, message in group.items()}
        self.messages = {"en": {key: message.parts for key, message in self.source.items()}}
        for tag in self.languages.keys() - {"en"}:
            self.messages[tag] = self._translation(path, tag)

    def _translation(self, path: Path, tag: str) -> dict:
        record = read_json(path / f"{tag}.json")
        if record.keys() != {"assistance", "review", "messages"} or record["assistance"] not in (
            "machine",
            "human",
        ):
            msg = f"{tag}: invalid translation metadata"
            raise ValueError(msg)
        if not isinstance(record["review"], str) or not record["review"].strip():
            msg = f"{tag}: fluent review status must be recorded"
            raise ValueError(msg)
        messages = record["messages"]
        match messages:
            case dict():
                pass
            case _:
                msg = f"{tag}: expected an object of translated messages"
                raise ValueError(msg)
        for key in sorted(self.source.keys() ^ messages.keys()):
            problem = "missing" if key in self.source else "unknown"
            msg = f"{tag}/{key}: {problem} message"
            raise ValueError(msg)
        result = {}
        for key, entry in messages.items():
            context = f"{tag}/{key}"
            if (
                not isinstance(entry, list)
                or len(entry) != SOURCE_AND_TRANSLATION
                or entry[0] != fingerprint(self.source[key].text)
            ):
                msg = f"{context}: stale or invalid source record"
                raise ValueError(msg)
            parts = template(entry[1], context)
            source = self.source[key]
            if parameter_names(parts) != set(source.arguments):
                msg = f"{context}: parameters differ from the declared argument signature"
                raise ValueError(msg)
            missing_switches = set(INVOCATION_SWITCHES.findall(source.text)) - set(
                INVOCATION_SWITCHES.findall(entry[1])
            )
            missing_literals = sorted(
                missing_switches
                | {word for word in INVOCATION_LITERALS.findall(source.text) if word not in entry[1]}
            )
            if missing_literals:
                msg = f"{context}: missing invariant literal {missing_literals[0]}"
                raise ValueError(msg)
            result[key] = parts
        return result

    def render(self, groups: tuple[str, ...], *, windows: bool, pasteable: bool = False) -> str:
        """Compile the English source groups selected by the artifact composition."""
        for group in groups:
            if group not in self.groups:
                msg = f"en/{group}: unknown artifact message group"
                raise ValueError(msg)
        keys = sorted({key for group in groups for key in self.groups[group]})
        entries = [
            (tag, key, self._compiled(tag, key, windows=windows, pasteable=pasteable))
            for tag in self.languages
            for key in keys
        ]
        lookup = {**{tag: tag for tag in self.languages}, **self.aliases}
        if windows:
            cases = "\n".join(
                f"        '{tag.lower()}' {{ return '{target}' }}" for tag, target in lookup.items()
            )
            rows = "\n".join(f"    '{tag}/{key}' = {body}" for tag, key, body in entries)
            arities = "\n".join(f"    '{key}' = {len(self.source[key].arguments)}" for key in keys)
            return (
                "function Find-LanguageTag([string]$Candidate) {\n"
                f"    switch -CaseSensitive ($Candidate) {{\n{cases}\n    }}\n}}\n"
                f"$InstallerMessageArity = @{{\n{arities}\n}}\n"
                f"$InstallerMessages = @{{\n{rows}\n}}"
            )
        cases = "\n".join(
            f"        {_case_pattern(tag)}) printf '%s' {literal(target)} ;;"
            for tag, target in lookup.items()
        )
        rows = "\n".join(f"        {tag}/{key}) {body} ;;" for tag, key, body in entries)
        arities = "\n".join(f"        {key}/{len(self.source[key].arguments) + 1}) : ;;" for key in keys)
        return (
            f'find_language_tag() {{\n    case "$1" in\n{cases}\n        *) return 1 ;;\n    esac\n}}\n'
            "message() {\n"
            '    case "${1-}/$#" in\n'
            f"{arities}\n"
            '        *) invalid_message_call "$@"; return 1 ;;\n'
            "    esac\n"
            f'    case "{dollar_brace("installer_language")}/$1" in\n'
            f"{rows}\n"
            '        *) invalid_message_call "$@"; return 1 ;;\n'
            "    esac\n}"
        )

    def _compiled(self, tag: str, key: str, *, windows: bool, pasteable: bool) -> str:
        names = self.source[key].arguments
        parts = self.messages[tag][key]
        isolate = tag in self.rtl
        fmt = []
        args = []
        for text, param in parts:
            if windows:
                fmt.append(text.replace("{", "{{").replace("}", "}}"))
            else:
                fmt.append(text.replace("\\", "\\\\").replace("%", "%%"))
            if param is not None:
                marker = "{" + str(names.index(param)) + "}" if windows else "%s"
                # A nested diagnostic can contain several lines or a copyable command.
                inline = isolate and param not in {"detail", "details", "failure", "restorefailure"}
                fmt.append(f"\u2068{marker}\u2069" if inline else marker)
                args.append(f'"{dollar_brace(str(names.index(param) + 2))}"')
        if isolate:
            fmt = ["\u200f" + "".join(fmt).replace("\n", "\n\u200f")]
        if windows:
            return powershell_literal("".join(fmt))
        shell_format = "".join(fmt)
        if shell_format.startswith("-"):
            shell_format = r"\055" + shell_format[1:]
        if pasteable:
            # Interactive sh can interpret high bytes as editing keys in a non-UTF-8 locale.
            octets = "".join(
                chr(byte) if chr(byte).isascii() and byte != ord("$") else f"\\{byte:03o}"
                for byte in shell_format.encode("utf-8")
            )
            quoted = literal(octets)
        else:
            quoted = '"' + re.sub(r"([\\\"$`])", r"\\\1", shell_format) + '"'
        return " ".join(["printf", quoted, *args])


def dollar_brace(name: str) -> str:
    """Emit a braced shell parameter reference."""
    return "${" + name + "}"


def _case_pattern(tag: str) -> str:
    return "".join(f"[{ch.lower()}{ch.upper()}]" if ch.isalpha() else ch for ch in tag)


def powershell_literal(value: str) -> str:
    """Quote text without treating typographic apostrophes as delimiters."""
    parts = re.split("([‘’‚‛])", value)
    if len(parts) == 1:
        return "'" + value.replace("'", "''") + "'"
    return (
        "("
        + " + ".join(
            f"[string][char]0x{ord(part):04x}" if index % 2 else "'" + part.replace("'", "''") + "'"
            for index, part in enumerate(parts)
        )
        + ")"
    )
