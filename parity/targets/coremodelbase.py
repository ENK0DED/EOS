"""Golden cases of the merge helpers, ``PydanticBaseModel`` and the private attributes.

``rust/crates/eos-coremodel`` reproduces ``deep_merge``, ``merge_models``, the hash, the
overridden dumps, ``reset_to_defaults``, the conversions to and from dicts and JSON, the
field metadata helpers and ``set_private_attr`` / ``get_private_attr`` /
``del_private_attr`` of ``akkudoktoreos/core/pydantic.py`` on the models of
``parity/coremodelmodels.py``.

``_uuid`` is a random ``uuid4`` string: a case that depends on it sets it first
(``model_hash``) or records only its shape (``uuid_factory_shape``). Values are in the
tagged form of ``parity/pydanticcodec.py``; ``PydanticUndefined`` is ``["undefined"]``.
"""

import re
from typing import Any

from pydantic import ValidationError

from akkudoktoreos.core import pydantic as core
from akkudoktoreos.core.pydantic import PydanticBaseModel
from parity.case import Case
from parity.coremodelmodels import ENUMS, MODELS, build, encode, exception
from parity.pydanticcodec import decode, error_outcome
from parity.targets.coremodelnested import FORECAST, FRBC, SETTINGS, TERMINAL, TIBBER

# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------


def _decode(value: Any) -> Any:
    return decode(value, ENUMS, MODELS)


def deep_merge(source_data: Any, update_data: Any) -> Any:
    """Return ``deep_merge`` of the decoded values, encoded.

    The result of the reference shares objects with its inputs (a dict of the update is
    the same object in the result); the encoding writes values, not identity.
    """
    return encode(core.deep_merge(_decode(source_data), _decode(update_data)))


def merge_models(model: str, data: Any, update_dict: Any) -> Any:
    """Return ``merge_models(instance, update_dict)``, encoded."""
    return encode(core.merge_models(build(model, data), _decode(update_dict)))


def model_hash(model: str, data: Any, uuid: Any) -> int:
    """Set ``_uuid`` (unless ``uuid`` is ``["keep"]``) and return ``hash(instance)``."""
    instance = build(model, data)
    if uuid != ["keep"]:
        instance._uuid = _decode(uuid)
    return hash(instance)


def reset_to_defaults(model: str, data: Any) -> dict[str, Any]:
    """Call ``instance.reset_to_defaults()``; return the instance afterwards and the error.

    The instance is recorded also when the call raises: the fields before the failing one
    keep their defaults. ``reset_to_defaults`` returns the instance itself; the Rust port
    changes the instance in place and returns nothing, so the result is not recorded.
    """
    instance = build(model, data)
    error = None
    try:
        instance.reset_to_defaults()
    except Exception as raised:
        error = exception(raised)
    return {"model": encode(instance), "error": error}


def _keywords(kwargs: dict[str, Any]) -> dict[str, Any]:
    return {key: _decode(value) for key, value in kwargs.items()}


def model_dump(model: str, data: Any, kwargs: dict[str, Any]) -> Any:
    """Return ``instance.model_dump(**kwargs)``, encoded."""
    return encode(build(model, data).model_dump(**_keywords(kwargs)))


def model_dump_json(model: str, data: Any, kwargs: dict[str, Any]) -> str:
    """Return ``instance.model_dump_json(**kwargs)``."""
    result: str = build(model, data).model_dump_json(**_keywords(kwargs))
    return result


def to_dict(model: str, data: Any) -> Any:
    """Return ``instance.to_dict()``, encoded."""
    return encode(build(model, data).to_dict())


def to_json(model: str, data: Any) -> str:
    """Return ``instance.to_json()``."""
    result: str = build(model, data).to_json()
    return result


def from_dict(model: str, data: Any) -> dict[str, Any]:
    """Return ``Model.from_dict(data)`` as ``{"ok": instance}`` or ``{"error": ...}``."""
    try:
        instance = MODELS[model].from_dict(_decode(data))  # type: ignore[attr-defined]
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": encode(instance)}


def from_json(model: str, json_str: str) -> dict[str, Any]:
    """Return ``Model.from_json(json_str)`` as ``{"ok": instance}`` or ``{"error": ...}``."""
    try:
        instance = MODELS[model].from_json(json_str)  # type: ignore[attr-defined]
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": encode(instance)}


def _info(model: str, name: str) -> Any:
    cls = MODELS[model]
    return cls.model_fields.get(name) or cls.model_computed_fields.get(name)


def field_extra_dict(model: str, name: str) -> Any:
    """Return ``Model._field_extra_dict`` of the field or computed field ``name`` (or None)."""
    return encode(MODELS[model]._field_extra_dict(_info(model, name)))  # type: ignore[attr-defined]


def field_description(model: str, field_name: str) -> Any:
    """Return ``Model.field_description(field_name)``."""
    return encode(MODELS[model].field_description(field_name))  # type: ignore[attr-defined]


def field_deprecated(model: str, field_name: str) -> Any:
    """Return ``Model.field_deprecated(field_name)``."""
    return encode(MODELS[model].field_deprecated(field_name))  # type: ignore[attr-defined]


def field_examples(model: str, field_name: str) -> Any:
    """Return ``Model.field_examples(field_name)``, encoded."""
    return encode(MODELS[model].field_examples(field_name))  # type: ignore[attr-defined]


def private_attr_steps(model: str, steps: list[list[Any]]) -> list[Any]:
    """Run ``set_private_attr``, ``get_private_attr`` and ``del_private_attr`` steps.

    Two instances of ``model`` (``first`` and ``second``, both from ``{}``) take the steps
    ``[op, instance, key, value]``: ``set`` with a value, ``get`` with a default (or none),
    ``del``; and ``[copy, instance]`` (the instance becomes ``first.model_copy()``, with the
    ``_uuid`` of ``first``), ``[assign, instance, field, value]`` (``setattr``, with
    validation) and ``[uuid, instance, value]`` (``instance._uuid = value``). The result is
    the value of each step (``None`` for the others).
    """
    instances = {"first": build(model, {}), "second": build(model, {})}
    results: list[Any] = []
    for step in steps:
        if step[0] == "copy":
            instances[step[1]] = instances["first"].model_copy()
            results.append(None)
            continue
        op, which, key = step[:3]
        instance = instances[which]
        if op == "uuid":
            instance._uuid = key
            results.append(None)
        elif op == "assign":
            setattr(instance, key, _decode(step[3]))
            results.append(None)
        elif op == "set":
            core.set_private_attr(instance, key, _decode(step[3]))
            results.append(None)
        elif op == "get":
            if len(step) > 3:
                results.append(encode(core.get_private_attr(instance, key, _decode(step[3]))))
            else:
                results.append(encode(core.get_private_attr(instance, key)))
        else:
            core.del_private_attr(instance, key)
            results.append(None)
    return results


_UUID4 = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}")


def uuid_factory_shape(model: str, count: int) -> dict[str, Any]:
    """Return the shape of ``_uuid`` of ``count`` new instances (the values are random)."""
    uuids = [build(model, {})._uuid for _ in range(count)]
    return {
        "type": sorted({type(uuid).__name__ for uuid in uuids}),
        "uuid4": all(_UUID4.fullmatch(uuid) for uuid in uuids),
        "distinct": len(set(uuids)) == count,
    }


def base_config() -> dict[str, Any]:
    """Return ``PydanticBaseModel.model_config`` and its private attributes."""
    return {
        "config": encode(dict(PydanticBaseModel.model_config)),
        "private": sorted(PydanticBaseModel.__private_attributes__),
    }


# --------------------------------------------------------------------------------------
# The cases
# --------------------------------------------------------------------------------------


def _merge_cases() -> list[Case]:
    merge = Case(
        "coremodel/base/deep_merge",
        deep_merge,
        "deep_merge: dicts merged by key (the order of the source, new keys last), lists "
        "and other values replaced, None overriding, nested dicts, a dict over a scalar "
        "and a scalar over a dict, keys of other types than str.",
    )
    calls: list[tuple[str, Any, Any]] = [
        ("scalars", 1, 2),
        ("none overrides", {"a": 1}, None),
        ("none source", None, {"a": 1}),
        ("flat", {"a": 1, "b": 2}, {"b": 3, "c": 4}),
        ("order", {"z": 1, "a": 2}, {"m": 0, "z": 9}),
        ("nested", {"a": {"x": 1, "y": {"p": 1}}}, {"a": {"y": {"q": 2}, "z": 3}}),
        ("none inside", {"a": {"x": 1}}, {"a": {"x": None}}),
        ("lists replaced", {"a": ["list", 1, 2]}, {"a": ["list", 3]}),
        ("list over dict", {"a": {"x": 1}}, {"a": ["list", 1]}),
        ("dict over list", {"a": ["list", 1]}, {"a": {"x": 1}}),
        ("dict over scalar", {"a": 1}, {"a": {"x": 1}}),
        ("empty update", {"a": 1}, {}),
        ("empty source", {}, {"a": ["list", {"b": 1}]}),
        ("tuple not list", {"a": ["tuple", 1]}, {"a": ["tuple", 2, 3]}),
        ("int keys", ["dict", [1, "a"], [2, "b"]], ["dict", [2, "c"], [True, "d"]]),
        ("float and int key", ["dict", [1.0, "a"]], ["dict", [1, "b"]]),
        ("deep", {"a": {"b": {"c": {"d": 1}}}}, {"a": {"b": {"c": {"e": 2}}}}),
    ]
    for label, source, update in calls:
        merge.call(label, source, update)

    models = Case(
        "coremodel/base/merge_models",
        merge_models,
        "merge_models: the source dumped with exclude_unset and without computed fields, "
        "then deep_merge with a copy of the update; nested models of the source as dicts.",
    )
    model_calls: list[tuple[str, str, Any, Any]] = [
        ("only set", "Settings", {"name": "n"}, {"count": 2}),
        ("nested", "Settings", SETTINGS, {"address": {"zip_code": "1"}, "items": ["list"]}),
        ("none", "Settings", SETTINGS, {"address": None}),
        ("new keys", "Settings", {"name": "n", "mapping": {"a": 1}}, {"mapping": {"b": 2}, "x": 1}),
        ("tibber", "TibberGraphQLResponse", TIBBER, {"data": {"viewer": {"homes": ["list"]}}}),
        ("frbc", "FRBCOperationMode", FRBC, {"diagnostic_label": "d"}),
        ("terminal", "TerminalValueReport", TERMINAL, {"curve": {"window_slots": 8}}),
        ("dumped", "Dumped", {"tags": ["set", 3, 1]}, {"pair": ["list", 2, "b"]}),
    ]
    for label, model, data, update in model_calls:
        models.call(label, model, data, update)
    return [merge, models]


def _hash_case() -> Case:
    case = Case(
        "coremodel/base/model_hash",
        model_hash,
        "hash(instance) is hash(instance._uuid): str hashes (SipHash-1-3 with the key of "
        "PYTHONHASHSEED=0) of ASCII, Latin-1, BMP and astral texts, the empty text, non-str "
        "values; a frozen subclass keeps the hash; a plain model with the mixin has none.",
    )
    calls = [
        ("uuid", "Settings", {"name": "n"}, "0b7e5c2a-3f1d-4c8e-9a6b-1d2e3f405162"),
        ("other uuid", "Item", {}, "ffffffff-ffff-4fff-bfff-ffffffffffff"),
        ("empty", "Item", {}, ""),
        ("one char", "Item", {}, "a"),
        ("seven", "Item", {}, "abcdefg"),
        ("eight", "Item", {}, "abcdefgh"),
        ("nine", "Item", {}, "abcdefghi"),
        ("latin-1", "Item", {}, "café"),
        ("bmp", "Item", {}, "€ uro"),
        ("astral", "Item", {}, "smile \U0001f600"),
        ("long", "Item", {}, "x" * 1000),
        ("int", "Item", {}, 12345),
        ("negative int", "Item", {}, -1),
        ("float", "Item", {}, 1.5),
        ("none", "Item", {}, None),
        ("tuple", "Item", {}, ["tuple", 1, 2]),
        ("tuple of str", "Item", {}, ["tuple", "a"]),
        (
            "tuple mixed",
            "Item",
            {},
            ["tuple", "a", 1, ["tuple", 2.5, None]],
        ),
        ("empty tuple", "Item", {}, ["tuple"]),
        ("frozen", "Frozen", {}, "0b7e5c2a-3f1d-4c8e-9a6b-1d2e3f405162"),
        ("real", "TerminalValueReport", TERMINAL, "123e4567-e89b-42d3-a456-426614174000"),
        ("plain mixin", "PlainMixin", {}, ["keep"]),
    ]
    for label, model, data, uuid in calls:
        case.call(label, model, data, uuid)
    return case


def _reset_case() -> Case:
    case = Case(
        "coremodel/base/reset_to_defaults",
        reset_to_defaults,
        "reset_to_defaults: defaults and factories assigned with validation, required "
        "fields (PydanticUndefined refused, except by Any), an invalid default, a frozen "
        "field and a frozen model skipped, a TypeError of a validator swallowed, a KeyError "
        "passed on, the model returned.",
    )
    calls = [
        (
            "defaults",
            "Defaults",
            {
                "required": 1,
                "required_any": 2,
                "with_default": 7,
                "with_factory": ["list", 9],
                "invalid_default": 4,
                "nested": {"city": "Rome"},
                "validated": "yes",
            },
        ),
        ("settings", "Settings", SETTINGS),
        ("frozen model", "FrozenDefaults", {"a": 5, "b": ["list", 1]}),
        ("type error", "TypeErrorDefaults", {"a": 5, "b": 6}),
        ("key error", "KeyErrorDefaults", {"a": 5}),
        ("lookup error", "Blocked", ["model", "Blocked", {"x": 2}, ["x"], None]),
        ("tibber", "TibberGraphQLResponse", TIBBER),
        ("terminal", "TerminalValueReport", TERMINAL),
        ("forecast", "AkkudoktorForecast", FORECAST),
        ("dash", "EOSdashPlanSettings", {"visible": {"x": False}, "energy_kwh": False}),
    ]
    for label, model, data in calls:
        case.call(label, model, data)
    return case


DUMPED: dict[str, Any] = {
    "number": 2,
    "ratio": 0.1,
    "tags": ["set", 5, 3, 9],
    "pair": ["list", 3, "c"],
    "blob": b"\x00\xffq",
    "keyed": ["dict", ["1", "one"], ["22", "two"]],
    "float_keyed": ["dict", [0.5, 1], ["inf", 2], [-0.0, 3]],
    "anything": {"n": float("nan"), "i": float("-inf"), "s": 'é€\U0001f600\x7f\n"\\'},
    "address": {"city": "Berlin"},
}


def _dump_cases() -> list[Case]:
    dump = Case(
        "coremodel/base/model_dump",
        model_dump,
        "The overridden model_dump: computed fields by default, include_computed_fields "
        "and exclude_computed_fields (which wins), with the other keywords of pydantic.",
    )
    dump_calls = [
        ("default", "Settings", SETTINGS, {}),
        ("without computed", "Settings", SETTINGS, {"include_computed_fields": False}),
        ("exclude computed", "Settings", SETTINGS, {"exclude_computed_fields": True}),
        (
            "both",
            "Settings",
            SETTINGS,
            {"include_computed_fields": False, "exclude_computed_fields": False},
        ),
        ("mode json", "Settings", SETTINGS, {"mode": "json"}),
        (
            "exclude unset",
            "Settings",
            {"name": "n", "address": {"city": "c"}},
            {"exclude_unset": True},
        ),
        (
            "exclude none",
            "Settings",
            SETTINGS,
            {"exclude_none": True, "include_computed_fields": False},
        ),
        ("exclude defaults", "Settings", SETTINGS, {"exclude_defaults": True}),
        ("include", "Settings", SETTINGS, {"include": ["set", "name", "total"]}),
        ("exclude", "Settings", SETTINGS, {"exclude": {"items": True, "total": True}}),
        ("dumped", "Dumped", DUMPED, {}),
        ("dumped json", "Dumped", DUMPED, {"mode": "json"}),
        ("tibber", "TibberGraphQLResponse", TIBBER, {}),
        ("frbc", "FRBCOperationMode", FRBC, {"mode": "json"}),
        ("forecast", "AkkudoktorForecast", FORECAST, {}),
        ("terminal", "TerminalValueReport", TERMINAL, {"exclude_unset": True}),
        ("by alias", "Aliased", {"longName": 3}, {"by_alias": True}),
        ("not by alias", "Aliased", {"longName": 3}, {"by_alias": False}),
        (
            "exclude computed false wins",
            "Dumped",
            DUMPED,
            {"include_computed_fields": False, "exclude_computed_fields": False},
        ),
    ]
    for label, model, data, kwargs in dump_calls:
        dump.call(label, model, data, kwargs)

    dump_json = Case(
        "coremodel/base/model_dump_json",
        model_dump_json,
        "The overridden model_dump_json: json.dumps of model_dump with default=str: sets, "
        "bytes and other objects as their str, NaN and Infinity, ASCII escapes, keys of "
        "int, float and bool written as text, tuple keys refused, indent.",
    )
    json_calls = [
        ("default", "Settings", SETTINGS, {}),
        ("indent 2", "Settings", {"name": "n", "items": ["list", {}]}, {"indent": 2}),
        ("indent 0", "Item", {"tags": ["list", "a"]}, {"indent": 0}),
        ("indent negative", "Item", {"tags": ["list", "a"]}, {"indent": -1}),
        ("indent empty containers", "Settings", {"name": "n"}, {"indent": 3}),
        ("mode json", "Dumped", DUMPED, {"mode": "json"}),
        ("python mode values", "Dumped", DUMPED, {}),
        ("tuple keys", "Dumped", {"tuple_keyed": ["dict", [["tuple", 1, 2], 3]]}, {}),
        (
            "bool and none keys",
            "Settings",
            {"name": "n", "bare_dict": ["dict", [True, 1], [None, 2], [False, 3]]},
            {},
        ),
        ("enums", "Settings", SETTINGS, {"include": ["set", "color", "level"]}),
        ("without computed", "Dumped", DUMPED, {"include_computed_fields": False, "indent": 1}),
        ("big int", "Settings", {"name": "n", "anything": ["int", "1" + "0" * 40]}, {}),
        ("tibber", "TibberGraphQLResponse", TIBBER, {}),
        ("forecast", "AkkudoktorForecast", FORECAST, {"indent": 1}),
        ("dash", "EOSdashPlanSettings", {"alias": {"ä": "ß"}}, {}),
        ("by alias", "Aliased", {"longName": 3}, {"by_alias": True}),
        ("indent text", "Item", {"tags": ["list", "a"]}, {"indent": "\t"}),
        ("indent empty text", "Item", {"tags": ["list", "a"]}, {"indent": ""}),
    ]
    for label, model, data, kwargs in json_calls:
        dump_json.call(label, model, data, kwargs)

    to_dict_case = Case(
        "coremodel/base/to_dict",
        to_dict,
        "to_dict is model_dump(): the computed fields included.",
    )
    to_json_case = Case(
        "coremodel/base/to_json",
        to_json,
        "to_json is model_dump_json(): json.dumps with default=str.",
    )
    for label, model, data in (
        ("settings", "Settings", SETTINGS),
        ("dumped", "Dumped", DUMPED),
        ("frbc", "FRBCOperationMode", FRBC),
        ("terminal", "TerminalValueReport", TERMINAL),
    ):
        to_dict_case.call(label, model, data)
        to_json_case.call(label, model, data)
    return [dump, dump_json, to_dict_case, to_json_case]


def _from_cases() -> list[Case]:
    dict_case = Case(
        "coremodel/base/from_dict",
        from_dict,
        "from_dict is model_validate: accepted and refused inputs.",
    )
    for label, model, data in (
        ("settings", "Settings", SETTINGS),
        ("invalid", "Settings", {"name": "", "count": -1}),
        ("missing", "Address", {}),
        ("tibber", "TibberGraphQLResponse", TIBBER),
        ("forecast", "AkkudoktorForecast", FORECAST),
    ):
        dict_case.call(label, model, data)

    json_case = Case(
        "coremodel/base/from_json",
        from_json,
        "from_json is json.loads, then model_validate: Python's JSON reader (its errors, "
        "NaN and Infinity, duplicate keys, big ints) and pydantic's validation of the "
        "Python values (not of JSON).",
    )
    texts = [
        ("settings", "Settings", '{"name": "x", "count": 2, "address": {"city": "c"}}'),
        ("python validation", "Settings", '{"name": "x", "ratio": "1.5", "tup": [1, 2]}'),
        ("invalid", "Settings", '{"name": "x", "count": -1}'),
        ("duplicate keys", "Settings", '{"name": "a", "count": 1, "name": "b"}'),
        ("nan", "Settings", '{"name": "x", "ratio": NaN}'),
        ("infinity", "Settings", '{"name": "x", "ratio": -Infinity}'),
        ("big int", "Settings", '{"name": "x", "count": 123456789012345678901234567890}'),
        ("not an object", "Settings", "[1, 2]"),
        ("empty", "Settings", ""),
        ("white space", "Settings", "  \n "),
        ("trailing comma", "Settings", '{"name": "x",}'),
        ("extra data", "Settings", '{"name": "x"} x'),
        ("unterminated", "Settings", '{"name": "x'),
        ("bad escape", "Settings", '{"name": "\\q"}'),
        ("control char", "Settings", '{"name": "a\nb"}'),
        ("bom", "Settings", '﻿{"name": "x"}'),
        ("tibber", "TibberGraphQLResponse", '{"data": {"viewer": {"homes": [{"id": "h"}]}}}'),
        (
            "frbc",
            "FRBCOperationMode",
            '{"id": "m", "elements": [], "abnormal_condition_only": true}',
        ),
    ]
    for label, model, text in texts:
        json_case.call(label, model, text)
    return [dict_case, json_case]


def _field_cases() -> list[Case]:
    fields: list[tuple[str, str]] = []
    for model in ("Settings", "Defaults", "Dumped"):
        cls = MODELS[model]
        fields.extend((model, name) for name in cls.model_fields)
        fields.extend((model, name) for name in cls.model_computed_fields)
        fields.append((model, "nothing"))
    for model in ("FRBCOperationMode", "PowerRange", "TerminalValueReport", "EOSdashPlanSettings"):
        fields.extend((model, name) for name in MODELS[model].model_fields)
    fields.append(("Settings", "_uuid"))
    cases = [
        Case(
            "coremodel/base/field_extra_dict",
            field_extra_dict,
            "_field_extra_dict of fields, computed fields and None (an unknown name).",
        ),
        Case(
            "coremodel/base/field_description",
            field_description,
            "field_description: json_schema_extra first, then the description; computed "
            "fields by description, docstring, json_schema_extra and '-'; None otherwise.",
        ),
        Case(
            "coremodel/base/field_deprecated",
            field_deprecated,
            "field_deprecated: the str of json_schema_extra['deprecated'] or None.",
        ),
        Case(
            "coremodel/base/field_examples",
            field_examples,
            "field_examples: json_schema_extra['examples'] or None.",
        ),
    ]
    for case in cases:
        for model, name in fields:
            case.call(f"{model}.{name}", model, name)
    return cases


def _private_case() -> Case:
    case = Case(
        "coremodel/base/private_attr_steps",
        private_attr_steps,
        "set_private_attr, get_private_attr and del_private_attr on two instances: values "
        "kept per instance, defaults, overwriting, deleting a key that exists and one that "
        "does not, an instance without an entry; copies that share the _uuid, whose state "
        "is the original's only while they compare equal to it; and the hash of a plain "
        "model with the mixin (none).",
    )
    case.call(
        "two instances",
        "Item",
        [
            ["get", "first", "k"],
            ["get", "first", "k", 5],
            ["set", "first", "k", 1],
            ["get", "first", "k"],
            ["get", "second", "k", "d"],
            ["set", "second", "k", ["list", 2]],
            ["set", "first", "k", 3],
            ["get", "first", "k"],
            ["get", "second", "k"],
            ["del", "first", "k"],
            ["get", "first", "k", "gone"],
            ["del", "first", "k"],
            ["del", "second", "other"],
            ["get", "second", "k"],
            ["set", "first", "nested_value_callbacks", {}],
            ["get", "first", "nested_value_callbacks"],
        ],
    )
    case.call("no entry delete", "Item", [["del", "first", "k"], ["get", "first", "k"]])
    case.call(
        "copy",
        "Item",
        [
            ["set", "first", "a", "original"],
            ["copy", "second"],
            ["get", "second", "a"],
            ["assign", "second", "value", 8],
            ["get", "second", "a"],
            ["get", "first", "a"],
            ["set", "second", "b", "copy"],
            ["get", "second", "b"],
            ["assign", "second", "value", 0],
            ["get", "second", "a"],
            ["get", "second", "b"],
            ["get", "first", "b"],
        ],
    )
    case.call(
        "owner changed",
        "Item",
        [
            ["set", "first", "a", 1],
            ["assign", "first", "value", 5],
            ["get", "first", "a"],
            ["set", "first", "a", 2],
            ["get", "first", "a"],
            ["del", "first", "a"],
            ["get", "first", "a", "gone"],
        ],
    )
    case.call(
        "empty uuid",
        "Item",
        [
            ["uuid", "first", ""],
            ["get", "first", "k", "none"],
            ["set", "first", "k", 1],
            ["get", "first", "k"],
            ["get", "second", "k", "other uuid"],
            ["uuid", "second", ""],
            ["get", "second", "k", "none"],
            ["assign", "second", "value", 3],
            ["get", "second", "k", "unequal"],
        ],
    )
    case.call("plain mixin", "PlainMixin", [["set", "first", "k", 1]])
    case.call("plain mixin get", "PlainMixin", [["get", "first", "k"]])
    case.call("plain mixin del", "PlainMixin", [["del", "first", "k"]])
    return case


def _shape_cases() -> list[Case]:
    shape = Case(
        "coremodel/base/uuid_factory_shape",
        uuid_factory_shape,
        "The default factory of _uuid: a str uuid4 in lower case, distinct per instance.",
    )
    shape.call("items", "Item", 50)
    shape.call("terminal", "TerminalValueReport", 0)
    config = Case(
        "coremodel/base/base_config",
        base_config,
        "PydanticBaseModel.model_config and its private attributes.",
    )
    config.call("config")
    return [shape, config]


def record() -> list[Case]:
    """Record the cases of the merge helpers, the base model and the private attributes."""
    return [
        *_merge_cases(),
        _hash_case(),
        _reset_case(),
        *_dump_cases(),
        *_from_cases(),
        *_field_cases(),
        _private_case(),
        *_shape_cases(),
    ]
