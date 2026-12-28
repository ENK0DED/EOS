"""The file format of the REST golden cases, ``eos-rest/1``.

A case is one JSON file below ``parity/rest/golden``: the set-up of a fresh server and the
HTTP exchanges with it, in order. ``parity/README.md`` ("REST cases") describes every key.
Bodies and files are bytes; they are written as text where they are UTF-8 and short, else
compressed. The folder of the server (the *root*) differs between runs, so every
occurrence of its path in a body or a file is written as ``ROOT_TOKEN``, and a reader puts
its own root back (``decode_bytes``).
"""

from __future__ import annotations

import base64
import hashlib
import json
import re
import zlib
from pathlib import Path
from typing import Any, Optional

FORMAT = "eos-rest/1"
GOLDEN = Path(__file__).resolve().parent / "golden"
ROOT_TOKEN = "@EOS_PARITY_ROOT@"  # noqa: S105 - a path placeholder
# Stands for the folder of the installed ``akkudoktoreos`` package (its bundled data). It is
# never replaced back: a case whose answer names that folder excludes it.
PACKAGE_TOKEN = "@EOS_PARITY_PACKAGE@"  # noqa: S105 - a path placeholder

# Stands for an entity tag of a configuration value, numbered in the order in which the
# server first sent them. Its key is random, so the tag itself differs in every process.
ETAG_TOKEN = "@EOS_PARITY_ETAG_{}@"  # noqa: S105 - a placeholder

# Bytes up to this length that are UTF-8 are written as text.
TEXT_LIMIT = 64 * 1024

# Response headers that the HTTP server adds or that belong to one connection; they are
# not recorded and not compared.
TRANSPORT_HEADERS = frozenset({"date", "server", "connection", "keep-alive", "transfer-encoding"})

# The groups of cases (the first part of a case name), in the order of the brief.
GROUPS = {
    "a": "every operation once with a valid request, the documentation, unknown paths",
    "b": "requests that fail validation",
    "c": "the configuration life cycle and its file on disk",
    "d": "measurements and data endpoints",
    "e": "an optimization run end to end",
    "f": "the legacy endpoints",
}

_ETAG = re.compile(r'(?<=")[0-9a-f]{64}(?=")')
_ETAG_TOKEN = re.compile(ETAG_TOKEN.format(r"(\d+)"))
_CASE_NAME = re.compile(r"^[a-f]/[a-z0-9_]+$")


class FormatError(ValueError):
    """A file is not a REST case as the recorder writes it."""


class EntityTags:
    """The entity tags one server sent in a case, for ``ETAG_TOKEN``.

    Equal numbers mean equal tags: a case shows which change gives a value a new tag.
    """

    def __init__(self) -> None:
        self._sent: list[str] = []

    def shown(self, name: str, value: str) -> str:
        """The value of a response header, a tag in it as its placeholder."""
        if name.lower() != "etag":
            return value

        def number(found: re.Match[str]) -> str:
            if found.group() not in self._sent:
                self._sent.append(found.group())
            return ETAG_TOKEN.format(self._sent.index(found.group()) + 1)

        return _ETAG.sub(number, value)

    def expanded(self, name: str, value: str) -> str:
        """The value of a request header, the placeholders as the tags the server sent."""
        if name.lower() != "if-match":
            return value

        def tag(found: re.Match[str]) -> str:
            number = int(found.group(1))
            # An unknown one stays: the replay reports the missing tag at its own answer.
            return self._sent[number - 1] if number <= len(self._sent) else found.group()

        return _ETAG_TOKEN.sub(tag, value)


def spellings(folder: str) -> list[str]:
    """The spellings of a folder that a server sends, longest first.

    As is, and escaped as in a JSON string with and without escapes of non-ASCII
    characters: a folder with a double quote, a backslash, a control character or a
    non-ASCII character appears escaped in JSON bodies and JSON files. A placeholder
    stands for every spelling.
    """
    forms = {folder, json.dumps(folder)[1:-1], json.dumps(folder, ensure_ascii=False)[1:-1]}
    return sorted(forms, key=lambda form: (-len(form), form))


def placeholders(data: bytes, root: str, package: str = "") -> bytes:
    """``data`` with every spelling of the package folder and of the root as placeholder."""
    for folder, token in ((package, PACKAGE_TOKEN), (root, ROOT_TOKEN)):
        if folder:
            for form in spellings(folder):
                data = data.replace(form.encode("utf-8"), token.encode("ascii"))
    return data


def encode_bytes(data: bytes, root: str, package: str = "") -> dict[str, Any]:
    """Write bytes: as text if UTF-8 and short, else compressed.

    Every spelling of the root becomes ``ROOT_TOKEN`` and of the package folder, if
    given, ``PACKAGE_TOKEN`` (``placeholders``).
    """
    data = placeholders(data, root, package)
    if len(data) <= TEXT_LIMIT:
        try:
            return {"text": data.decode("utf-8")}
        except UnicodeDecodeError:
            pass
    return {
        "zlib": base64.b64encode(zlib.compress(data, 9)).decode("ascii"),
        "size": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def shown_text(text: str, root: str, package: str = "") -> str:
    """A text (a header value) with the root and the package folder as placeholders."""
    return placeholders(text.encode("utf-8"), root, package).decode("utf-8")


def decode_bytes(stored: dict[str, Any], root: str) -> bytes:
    """Read bytes written by ``encode_bytes``, with ``root`` for ``ROOT_TOKEN``.

    The root is put in as it is spelled (no JSON escaping): for the files of a set-up,
    none of which holds the placeholder. Answers are compared with placeholders instead
    (``placeholders``).
    """
    if set(stored) == {"text"}:
        data = stored["text"].encode("utf-8")
    elif set(stored) == {"zlib", "size", "sha256"}:
        data = zlib.decompress(base64.b64decode(stored["zlib"]))
        if len(data) != stored["size"] or hashlib.sha256(data).hexdigest() != stored["sha256"]:
            raise FormatError("compressed bytes do not match their size and digest")
    else:
        raise FormatError(f"bytes with the keys {sorted(stored)}")
    return data.replace(ROOT_TOKEN.encode("ascii"), root.encode("utf-8"))


def apply_exclusions(text: str, exclusions: list[dict[str, str]]) -> str:
    """Replace the excluded parts of a body (``exclude`` of an exchange)."""
    for rule in exclusions:
        text = re.sub(rule["pattern"], rule["replace"], text)
    return text


def _dump(value: Any, depth: int) -> str:
    if isinstance(value, dict) and value:
        inner = " " * (depth + 1)
        entries = [
            f"{inner}{json.dumps(key)}: {_dump(item, depth + 1)}" for key, item in value.items()
        ]
        return "{\n" + ",\n".join(entries) + "\n" + " " * depth + "}"
    if isinstance(value, list) and any(isinstance(item, (dict, list)) for item in value):
        inner = " " * (depth + 1)
        items = [f"{inner}{_dump(item, depth + 1)}" for item in value]
        return "[\n" + ",\n".join(items) + "\n" + " " * depth + "]"
    return json.dumps(value, ensure_ascii=True, allow_nan=False)


def dumps(document: dict[str, Any]) -> str:
    """The text of a case document.

    ASCII, one space of indentation, a list of plain values on one line, a newline at
    the end.
    """
    return _dump(document, 0) + "\n"


def _no_repeated_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    keys = [key for key, _ in pairs]
    repeated = sorted({key for key in keys if keys.count(key) > 1})
    if repeated:
        raise FormatError(f"repeated keys {repeated}")
    return dict(pairs)


def loads(text: str, name: Optional[str] = None) -> dict[str, Any]:
    """Read a case and check its form (not its content: ``record --check`` proves that).

    Args:
        text: The text of the file.
        name: The name of the case the file must hold (its path below the golden folder).

    Raises:
        FormatError: If the file is not a case as the recorder writes it.
    """
    document = json.loads(text, object_pairs_hook=_no_repeated_keys)
    keys = [
        "format",
        "case",
        "description",
        "reference",
        "pinned",
        "setup",
        "startup",
        "exchanges",
        "shutdown",
    ]
    if list(document) != keys:
        raise FormatError(f"a case has the keys {keys}, this one {list(document)}")
    if document["format"] != FORMAT:
        raise FormatError(f"format {document['format']!r}, expected {FORMAT!r}")
    if not _CASE_NAME.match(document["case"]):
        raise FormatError(f"case name {document['case']!r}")
    if name is not None and document["case"] != name:
        raise FormatError(f"the file of case {name} holds case {document['case']}")
    for index, exchange in enumerate(document["exchanges"]):
        expected = ["label", "request", "response", "files", "outgoing", "exclude", "ends_server"]
        if list(exchange) != expected:
            raise FormatError(f"exchange {index} has the keys {list(exchange)}")
        for part in ("request", "response"):
            decode_bytes(exchange[part]["body"], "")
    if not document["exchanges"]:
        raise FormatError("a case without exchanges")
    return document


def case_path(name: str, folder: Path = GOLDEN) -> Path:
    """The file of a case."""
    return folder / f"{name}.json"


def load(name: str, folder: Path = GOLDEN) -> dict[str, Any]:
    """Load a case by name."""
    return loads(case_path(name, folder).read_text(encoding="ascii"), name)


def case_names(folder: Path = GOLDEN) -> list[str]:
    """Names of the case files in a folder, sorted."""
    return sorted(
        path.relative_to(folder).with_suffix("").as_posix() for path in folder.rglob("*.json")
    )
