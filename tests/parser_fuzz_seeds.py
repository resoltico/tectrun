# SPDX-License-Identifier: AGPL-3.0-only
# Copyright 2026 Ervins Strauhmanis
"""Prepare neutral valid corpus seeds for the parser fuzz target."""

import argparse
import gzip
import io
import tarfile
import zipfile
from pathlib import Path

_CASES = Path(__file__).resolve().parent / "cases"
_PRODUCT = b"example payload\n"
_NOTICE = b"example legal notice\n"


def main() -> None:
    """Create one independent corpus in an empty scratch directory."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("corpus", type=Path)
    corpus = parser.parse_args().corpus
    for kind, name in (
        (b"P", "plans/release.json"),
        (b"R", "records/unix.json"),
        (b"R", "records/windows.json"),
        (b"J", "journals/committed-install.jsonl"),
    ):
        source = _CASES / name
        (corpus / source.name).write_bytes(kind + source.read_bytes())

    encoded = io.BytesIO()
    with tarfile.open(fileobj=encoded, mode="w", format=tarfile.USTAR_FORMAT) as archive:
        for name, body in (("example", _PRODUCT), ("NOTICE", _NOTICE)):
            member = tarfile.TarInfo(name)
            member.size = len(body)
            archive.addfile(member, io.BytesIO(body))
    (corpus / "example.tar.gz").write_bytes(b"T" + gzip.compress(encoded.getvalue(), mtime=0))

    encoded = io.BytesIO()
    with zipfile.ZipFile(encoded, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        for name, body in (("example.exe", _PRODUCT), ("NOTICE", _NOTICE)):
            member_zip = zipfile.ZipInfo(name)
            archive.writestr(member_zip, body)
    (corpus / "example.zip").write_bytes(b"Z" + encoded.getvalue())


if __name__ == "__main__":
    main()
