"""Golden cases of the preset catalog of the heat pump.

``rust/crates/eos-heatpump`` replays ``list_heat_pump_presets`` and ``get_heat_pump_preset``
of ``akkudoktoreos.devices.heatpump`` with the catalog files of the package, and
``_read_catalog`` with catalog files of the case: missing files, text that is not JSON or
not UTF-8, JSON of other shapes, duplicate identifiers and invalid profiles.

For the files of a case the module's ``files`` is patched to return the relative folder
``hp-catalog`` and the call runs with a temporary working folder that holds it, so that
the path in the message of a missing file does not depend on the temporary folder. The
Rust replay reads the same files from an absolute folder and puts ``hp-catalog`` in place
of it in the messages.
"""

import os
import tempfile
from pathlib import Path
from typing import Any
from unittest import mock

from akkudoktoreos.devices import heatpump as hp
from parity.case import Case
from parity.pydanticcodec import encode

FOLDER = "hp-catalog"
NAMES = (
    "heatpumppresets.json",
    "heatpumpmanufacturerpresets.json",
    "heatpumpmeasuredpresets.json",
)
EMPTY = '{"profiles": {}}'


def list_heat_pump_presets() -> Any:
    """Return the sorted identifiers of the package catalog."""
    return list(hp.list_heat_pump_presets())


def get_heat_pump_preset(preset_id: str) -> Any:
    """Return the encoded profile of a preset of the package catalog."""
    return encode(hp.get_heat_pump_preset(preset_id))


def read_catalog(contents: list[Any], call: str, preset_id: str) -> Any:
    """Run ``call`` (``list``, ``get`` or ``read``) on catalog files of these contents.

    ``contents`` holds one entry per catalog file: ``None`` for a missing file, a str for
    UTF-8 text, bytes for raw bytes.
    """
    previous = os.getcwd()
    with tempfile.TemporaryDirectory() as folder:
        catalog = Path(folder) / FOLDER
        catalog.mkdir()
        for name, content in zip(NAMES, contents, strict=True):
            if isinstance(content, str):
                (catalog / name).write_bytes(content.encode("utf-8"))
            elif isinstance(content, bytes):
                (catalog / name).write_bytes(content)
        os.chdir(folder)
        try:
            with mock.patch.object(hp, "files", lambda _package: Path(FOLDER)):
                if call == "list":
                    return list(hp.list_heat_pump_presets())
                if call == "get":
                    return encode(hp.get_heat_pump_preset(preset_id))
                return [[key, encode(value)] for key, value in hp._read_catalog().items()]
        finally:
            os.chdir(previous)


PROFILE = (
    '{"profile_id": "%s", "heat_pump_type": "air_to_water", '
    '"cop_points": [{"outdoor_temperature_c": 2, "delivery_temperature_c": 35, "cop": 3.5}], '
    '"thermal_max_points": [{"outdoor_temperature_c": 2, "delivery_temperature_c": 35, '
    '"thermal_power_w": 5000}], "provenance": {"source": "test", "quality": "measured"}}'
)


def _catalog(*ids: str) -> str:
    """Return a catalog text of valid profiles with these identifiers."""
    return '{"profiles": {%s}}' % ", ".join(f'"{key}": {PROFILE % key}' for key in ids)


def _three(contents: list[Any]) -> list[Any]:
    """Return the contents of all catalog files: those not named hold no profile."""
    return [*contents, *[EMPTY] * (len(NAMES) - len(contents))]


def _real_cases() -> list[Case]:
    """Return the cases of the package catalog."""
    listing = Case(
        "heatpump/catalog/list_heat_pump_presets",
        list_heat_pump_presets,
        "The sorted identifiers of the catalog files of the package.",
    )
    listing.call("package catalog")
    presets = Case(
        "heatpump/catalog/get_heat_pump_preset",
        get_heat_pump_preset,
        "Every preset of the catalog files of the package, and unknown identifiers (a "
        "ValueError raised from the KeyError).",
        causes=True,
    )
    for preset_id in [*hp.list_heat_pump_presets(), "unknown", "", "Aira_12", "aira_12 "]:
        presets.call(preset_id or "empty", preset_id)
    return [listing, presets]


def _files_case() -> Case:
    """Return the cases of catalog files of the case."""
    case = Case(
        "heatpump/catalog/read_catalog",
        read_catalog,
        "_read_catalog, list_heat_pump_presets and get_heat_pump_preset on catalog files of "
        "the case: missing, not JSON, not UTF-8, other JSON shapes, duplicates, invalid "
        "profiles, and the ValueError of a KeyError of 'profiles' in get_heat_pump_preset.",
        causes=True,
    )
    empty = '{"profiles": {}}'
    contents: list[tuple[str, list[Any]]] = [
        ("valid", [_catalog("b", "a"), _catalog("c")]),
        ("empty catalogs", [empty, empty]),
        ("first missing", [None, empty]),
        ("second missing", [_catalog("a"), None]),
        ("both missing", [None, None]),
        ("not json", ["{", empty]),
        ("empty file", ["", empty]),
        ("second not json", [empty, "[1, 2"]),
        ("bom", ["﻿" + empty, empty]),
        ("not utf-8", [b"\xff\xfe{}", empty]),
        ("truncated utf-8", [b'{"profiles": {"\xc3', empty]),
        ("crlf", ['{\r\n"profiles":\r\n{}\r\n}', empty]),
        ("no profiles", ["{}", empty]),
        ("no profiles in the second", [_catalog("a"), '{"Profiles": {}}']),
        ("list", ["[]", empty]),
        ("string", ['"profiles"', empty]),
        ("int", ["5", empty]),
        ("float", ["1.5", empty]),
        ("true", ["true", empty]),
        ("null", ["null", empty]),
        ("profiles list", ['{"profiles": []}', empty]),
        ("profiles string", ['{"profiles": "x"}', empty]),
        ("profiles null", ['{"profiles": null}', empty]),
        ("profiles int", ['{"profiles": 7}', empty]),
        ("profiles true", ['{"profiles": true}', empty]),
        ("duplicate across files", [_catalog("a", "b"), _catalog("b")]),
        ("duplicate key in a file", ['{"profiles": {"a": %s, "a": %s}}' % (PROFILE % "x", PROFILE % "y"), empty]),
        ("duplicate profiles key", ['{"profiles": {"a": 1}, "profiles": %s}' % ("{" + f'"z": {PROFILE % "z"}' + "}"), empty]),
        ("invalid profile", ['{"profiles": {"a": {}}}', empty]),
        ("profile not a dict", ['{"profiles": {"a": [1]}}', empty]),
        ("profile with an extra key", ['{"profiles": {"a": ' + (PROFILE % "a")[:-1] + ', "extra": 1}}}', empty]),
        ("invalid after valid", [_catalog("a"), '{"profiles": {"b": {"profile_id": " "}}}']),
        ("deep nesting", ["[" * 30000, empty]),
        ("deep profiles", ['{"profiles": ' + "[" * 30000 + "]" * 30000 + "}", empty]),
        ("deep profile", ['{"profiles": {"a": ' + "[" * 400 + "]" * 400 + "}}", empty]),
        ("ids beyond ascii", [_catalog("z", "é", "Z", "ä1"), _catalog("€")]),
        ("third missing", [_catalog("a"), empty, None]),
        ("third with profiles", [_catalog("b"), empty, _catalog("a")]),
        ("duplicate in the third", [_catalog("a"), _catalog("b"), _catalog("a")]),
    ]  # fmt: skip
    for label, files in contents:
        for call, preset_id in [("list", ""), ("get", "a"), ("get", "missing"), ("read", "")]:
            case.call(f"{label}: {call} {preset_id}".rstrip(), _three(files), call, preset_id)
    return case


def _limits_case() -> Case:
    """Return the catalog files at the limits of the JSON decoder of ``eos-coremodel``."""
    case = Case(
        "heatpump/catalog/read_catalog_limits",
        read_catalog,
        "Catalog files at the limits of json.loads that eos-coremodel's pyjson does not reach "
        "yet: arrays nested 498 to 1501 deep in an unused key beside empty profiles, and lone "
        "surrogate escapes in an unused key, as the whole file and as a profile_id.",
        causes=True,
    )
    empty = '{"profiles": {}}'
    contents: list[tuple[str, list[Any]]] = [
        *[
            (f"meta nested {depth}", ['{"profiles": {}, "meta": ' + "[" * depth + "]" * depth + "}", empty])
            for depth in (498, 499, 500, 501, 1000, 1501)
        ],
        ("meta lone surrogate", ['{"profiles": {}, "meta": "\\udc00"}', _catalog("a")]),
        ("file lone surrogate", ['"\\ud800"', empty]),
        ("profile_id lone surrogate", [empty, '{"profiles": {"a": %s}}' % (PROFILE % "\\ud800")]),
    ]  # fmt: skip
    for label, files in contents:
        for call, preset_id in [("list", ""), ("get", "a"), ("read", "")]:
            case.call(f"{label}: {call} {preset_id}".rstrip(), _three(files), call, preset_id)
    return case


def record() -> list[Case]:
    """Record the cases of the catalog."""
    return [*_real_cases(), _files_case(), _limits_case()]
