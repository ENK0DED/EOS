"""The models of ``akkudoktoreos/core/emplan.py`` and the functions their golden cases call.

The targets ``parity/targets/emplan*.py`` record what pydantic and the code of the module do
with the models of the energy management plan; ``rust/crates/eos-emplan`` replays them. Every
call runs in a modelled process (``parity/targets/datetimeutil.py``: the frozen clock
2024-06-15 10:20:30.123456 UTC, the zone data of the ``tzdata`` package and the local zone of
``ctx``). Values cross in the form of ``parity/pydantictimecodec.py``.

The random source of the module, ``uuid.uuid4()`` in ``BaseInstruction.accept_resource_id``,
is an input: while a target records, ``emplan.uuid`` is a stand-in whose ``uuid4()`` returns
the UUIDs ``00000000-0000-4000-8000-000000000001``, ``...002`` and so on, counted from 1 again
for each call (``counted_uuids``). The Rust replay hands the port the same sequence. The private
``_uuid`` of ``PydanticBaseModel`` keeps the real ``uuid.uuid4()``: no outcome holds it.
"""

import contextlib
import copy
import datetime
import enum
import inspect
import json
import math
import types
import typing
from collections.abc import Iterator
from typing import Any, Optional

import pendulum
from pydantic import BaseModel, ValidationError
from pydantic.fields import FieldInfo
from pydantic_extra_types import pendulum_dt

from akkudoktoreos.core import emplan
from akkudoktoreos.core.pydantic import PydanticBaseModel
from parity.case import Case
from parity.pydantictimecodec import decode, encode, error_outcome, instance_outcome
from parity.targets.datetimeutil import _context
from parity.targets.pydanticmodels import CONFIG_DEFAULTS, _computed_description, _field_description
from parity.targets.pydantictime import BERLIN_CTX, UTC_CTX

ENUMS: dict[str, type[enum.Enum]] = {
    cls.__name__: cls
    for cls in (
        emplan.RoleType,
        emplan.Commodity,
        emplan.CommodityQuantity,
        emplan.Currency,
        emplan.InstructionStatus,
        emplan.ControlType,
        emplan.PEBCPowerEnvelopeLimitType,
        emplan.PEBCPowerEnvelopeConsequenceType,
        emplan.ReceptionStatusValues,
        emplan.PPBCPowerSequenceStatus,
    )
}

MODELS: dict[str, type[BaseModel]] = {
    name: cls
    for name, cls in vars(emplan).items()
    if inspect.isclass(cls)
    and issubclass(cls, PydanticBaseModel)
    and cls.__module__ == emplan.__name__
}

# ---------------------------------------------------------------- the random source


class _CountedUuids:
    """``uuid.uuid4`` as the recorder drives it: a counter, from 1 for each call."""

    def __init__(self) -> None:
        self.count = 0

    def uuid4(self) -> Any:
        import uuid

        self.count += 1
        return uuid.UUID(f"00000000-0000-4000-8000-{self.count:012x}")


_UUIDS = _CountedUuids()


@contextlib.contextmanager
def counted_uuids() -> Iterator[None]:
    """Replace the ``uuid`` module of ``emplan`` by the counter while recording."""
    saved = emplan.uuid
    emplan.uuid = types.SimpleNamespace(uuid4=_UUIDS.uuid4)  # type: ignore[assignment]
    try:
        yield
    finally:
        emplan.uuid = saved


@contextlib.contextmanager
def _call(ctx: dict[str, Any]) -> Iterator[None]:
    """The process of one call: its context, the UUID counter from 1."""
    _UUIDS.count = 0
    with _context(ctx):
        yield


# ---------------------------------------------------------------- outcomes


def outcome(instance: BaseModel) -> dict[str, Any]:
    """The outcome of a validated instance.

    ``instance_outcome`` and the JSON text of ``PydanticBaseModel.model_dump_json()``
    (``json.dumps(model_dump(), default=str)``).
    """
    out = instance_outcome(instance)
    out["eos_dump_json"] = PydanticBaseModel.model_dump_json(instance)  # type: ignore[arg-type]
    return out


def _decode(data: Any) -> Any:
    return decode(data, MODELS, ENUMS)


def construct(cls: type[BaseModel], **values: Any) -> Any:
    """``cls.model_construct(**values)``: values the types of the fields do not allow."""
    return cls.model_construct(**values)


def validate(ctx: dict[str, Any], model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model`` in the process of ``ctx``.

    ``kind`` is ``python`` (``model_validate``), ``strict`` (``model_validate(strict=True)``),
    ``json`` (``model_validate_json`` of the text ``data``), ``json_strict``, ``init`` (the
    class called with the items of ``data`` as keywords) or ``construct`` (``model_construct``
    with them). An exception other than ``ValidationError`` is raised (a validator's
    ``TypeError``, the ``TypeError`` of the abstract ``BaseInstruction``).
    """
    cls = MODELS[model]
    with _call(ctx):
        try:
            if kind == "python":
                instance = cls.model_validate(_decode(data))
            elif kind == "strict":
                instance = cls.model_validate(_decode(data), strict=True)
            elif kind == "json":
                instance = cls.model_validate_json(data)
            elif kind == "json_strict":
                instance = cls.model_validate_json(data, strict=True)
            elif kind == "construct":
                instance = cls.model_construct(**_decode(data))
            else:
                instance = cls(**_decode(data))
        except ValidationError as error:
            return {"error": error_outcome(error)}
        return {"ok": outcome(instance)}


def validate_input_after(ctx: dict[str, Any], model: str, data: Any) -> dict[str, Any]:
    """``model_validate`` of the decoded ``data`` and the decoded input after the call.

    ``accept_resource_id`` pops ``resource_id`` from the caller's dict and writes ``id`` into
    it; ``input_after`` shows the dict (and the dicts nested in it) after the validation.
    """
    cls = MODELS[model]
    value = _decode(data)
    with _call(ctx):
        try:
            result: dict[str, Any] = {"ok": outcome(cls.model_validate(value))}
        except ValidationError as error:
            result = {"error": error_outcome(error)}
    result["input_after"] = encode(value)
    return result


# Keywords of ``model_dump`` / ``model_dump_json`` a dump case passes.
DUMP_KEYWORDS = (
    "by_alias",
    "exclude_unset",
    "exclude_defaults",
    "exclude_none",
    "exclude_computed_fields",
    "round_trip",
    "include",
    "exclude",
)


def dump(ctx: dict[str, Any], model: str, data: Any, options: dict[str, Any]) -> dict[str, Any]:
    """Validate ``data``, then dump it with the keywords ``options``.

    ``python`` and ``python_json`` are pydantic's ``model_dump`` in mode python and json,
    ``json`` its ``model_dump_json``; ``eos_python`` and ``eos_json`` are the overrides of
    ``PydanticBaseModel`` (``include_computed_fields`` is theirs only).
    """
    cls = MODELS[model]
    keywords = {key: _decode(value) for key, value in options.items()}
    base = {key: value for key, value in keywords.items() if key != "include_computed_fields"}
    with _call(ctx):
        instance = cls.model_validate(_decode(data))
        return {
            "python": encode(BaseModel.model_dump(instance, **base)),
            "python_json": encode(BaseModel.model_dump(instance, mode="json", **base)),
            "json": BaseModel.model_dump_json(instance, **base),
            "eos_python": encode(PydanticBaseModel.model_dump(instance, **keywords)),  # type: ignore[arg-type]
            "eos_json": PydanticBaseModel.model_dump_json(instance, **keywords),  # type: ignore[arg-type]
        }


def describe(model: str) -> dict[str, Any]:
    """The class as pydantic sees it.

    Every field (default, factory, aliases, metadata, ``json_schema_extra``, the ``repr``
    of its annotation and of its constraints, the discriminator), every computed field
    with the ``repr`` of its return type, the configuration that differs from pydantic's
    defaults, and the names of the validators.
    """
    cls = MODELS[model]
    model_config: dict[str, Any] = dict(cls.model_config)
    decorators = cls.__pydantic_decorators__
    return {
        "fields": [
            {
                **_field_description(name, info),
                "annotation": repr(info.annotation),
                "metadata": [repr(meta) for meta in info.metadata],
                "discriminator": info.discriminator,
            }
            for name, info in cls.model_fields.items()
        ],
        "computed": [
            {**_computed_description(name, info), "return_type": repr(info.return_type)}
            for name, info in cls.model_computed_fields.items()
        ],
        "config": {
            key: encode(model_config[key])
            for key, default in CONFIG_DEFAULTS.items()
            if model_config.get(key, default) != default
        },
        "field_validators": [
            [name, list(dec.info.fields), dec.info.mode]
            for name, dec in decorators.field_validators.items()
        ],
        "model_validators": [
            [name, dec.info.mode] for name, dec in decorators.model_validators.items()
        ],
        "abstract": sorted(getattr(cls, "__abstractmethods__", ())),
    }


def enum_members(name: str) -> list[list[str]]:
    """The members of the enum class ``name`` as ``[name, value]`` in definition order."""
    return [[member.name, member.value] for member in ENUMS[name]]


# ---------------------------------------------------------------- inputs

BERLIN = pendulum.timezone("Europe/Berlin")

# The date-time and duration inputs of every field of the type: text in its forms, numbers,
# objects of each class, the change of the clock in Berlin.
DATETIME_INPUTS: list[tuple[str, Any]] = [
    ("Z text", "2024-01-01T00:00:00Z"),
    ("naive text", "2024-03-31T02:30:00"),
    ("offset text in the fold", "2024-10-27T02:30:00+01:00"),
    ("micro", "2024-06-15T12:00:00.123456+05:45"),
    ("timestamp", 1704067200),
    ("float timestamp", 1704067200.5),
    ("pendulum text", "2024-01-01 12:00"),
    ("bad text", "soon"),
    ("date text", "2024-01-01"),
    ("Berlin object fold 1", pendulum.DateTime(2024, 10, 27, 2, 30, tzinfo=BERLIN, fold=1)),
    ("naive object", datetime.datetime(2024, 1, 1, 12, 0)),
    ("stdlib UTC object", datetime.datetime(2024, 1, 1, 12, 0, tzinfo=datetime.timezone.utc)),
    ("int list", [2024]),
]

DURATION_INPUTS: list[tuple[str, Any]] = [
    ("iso", "PT1H30M"),
    ("months", "P1M"),
    ("negative", "-PT15M"),
    ("zero", "PT0S"),
    ("int", 3600),
    ("float", 0.5),
    ("bad text", "an hour"),
    ("timedelta", datetime.timedelta(minutes=5, microseconds=3)),
    ("pendulum", pendulum.duration(days=1, hours=-2)),
]

FLOAT_INPUTS: list[tuple[str, Any]] = [
    ("int", 3),
    ("negative zero", -0.0),
    ("nan", math.nan),
    ("inf", math.inf),
    ("-inf", -math.inf),
    ("str number", "2.5"),
    ("str inf", "-Infinity"),
    ("bool", True),
    ("int beyond 64 bits", 2**70),
    ("full mantissa", 1234.5678901234567),
    ("str", "x"),
]

STR_INPUTS: list[tuple[str, Any]] = [
    ("empty", ""),
    ("int", 5),
    ("float", 1.5),
    ("bytes", b"ab"),
    ("bool", True),
    ("list", ["a"]),
    ("unicode", "Wärme@€"),
]

BOOL_INPUTS: list[tuple[str, Any]] = [
    ("int 1", 1),
    ("int 2", 2),
    ("str yes", "yes"),
    ("str off", "off"),
    ("float 0.0", 0.0),
    ("str x", "x"),
]

MISSING = object()


def _base_and_optional(annotation: Any) -> tuple[Any, bool]:
    if typing.get_origin(annotation) is typing.Union:
        args = [arg for arg in typing.get_args(annotation) if arg is not type(None)]
        if len(args) == 1:
            return args[0], True
    return annotation, False


def _list_item(annotation: Any) -> Any:
    item = typing.get_args(annotation)[0]
    if typing.get_origin(item) is typing.Annotated:
        return typing.get_args(item)[0]
    return item


def field_inputs(info: FieldInfo, valid: Any) -> list[tuple[str, Any]]:
    """Inputs of one field: valid, invalid and at the bounds of its type.

    ``MISSING`` leaves the field out. ``valid`` is the value of the full input.
    """
    base, _ = _base_and_optional(info.annotation)
    values: list[tuple[str, Any]] = [("missing", MISSING), ("None", None)]
    if base is float:
        values += FLOAT_INPUTS
    elif base is str:
        values += STR_INPUTS
    elif base is bool:
        values += BOOL_INPUTS
    elif base is pendulum_dt.DateTime:
        values += DATETIME_INPUTS
    elif base is pendulum_dt.Duration:
        values += DURATION_INPUTS
    elif inspect.isclass(base) and issubclass(base, enum.Enum):
        member = list(base)[-1]
        values += [
            ("member", member),
            ("value", member.value),
            ("lower", member.value.lower()),
            ("bad", "BAD"),
            ("int", 1),
        ]
    elif typing.get_origin(base) is typing.Literal:
        values += [("own tag", typing.get_args(base)[0]), ("other tag", "Other"), ("int", 1)]
    elif typing.get_origin(base) is list:
        item = _list_item(base)
        values += [("empty", []), ("not a list", "x"), ("bad item", [5])]
        if isinstance(valid, list) and valid:
            values += [("tuple", tuple(valid)), ("twice", [valid[0], valid[0]])]
            if inspect.isclass(item) and issubclass(item, BaseModel):
                values += [("item instance", [_instance(item, valid[0])])]
    elif inspect.isclass(base) and issubclass(base, BaseModel):
        values += [("empty dict", {}), ("not a dict", "x")]
        if isinstance(valid, dict):
            values += [("instance", _instance(base, valid))]
    return values


def _instance(cls: type[BaseModel], data: Any) -> Any:
    """The instance of ``cls`` validated from a copy of ``data`` (with the counted UUIDs).

    ``accept_resource_id`` pops ``resource_id`` from the dict it validates: the copy keeps
    the shared inputs of the targets as they are written.
    """
    with counted_uuids():
        _UUIDS.count = 0
        return cls.model_validate(copy.deepcopy(data))


def json_text(data: Any) -> Optional[str]:
    """The JSON text of ``data``, ``None`` if it holds a value JSON cannot write."""
    try:
        return json.dumps(data)
    except (TypeError, ValueError):
        return None


def _holds_model(annotation: Any) -> bool:
    """Whether a model class is in ``annotation`` (also inside ``list``, ``Union``, ...)."""
    if isinstance(annotation, type) and issubclass(annotation, BaseModel):
        return True
    return any(_holds_model(arg) for arg in typing.get_args(annotation))


def _is_container(cls: type[BaseModel]) -> bool:
    """Whether a field of ``cls`` holds another model."""
    return any(_holds_model(info.annotation) for info in cls.model_fields.values())


def _declaration(cls: type[BaseModel], name: str) -> tuple[Any, ...]:
    """What decides the validation of the field ``name`` of ``cls`` on its own.

    Its annotation, metadata and discriminator, the field validators that apply to it, the
    model validators and the config of the class (without ``json_schema_extra``).
    """
    info = cls.model_fields[name]
    decorators = cls.__pydantic_decorators__
    field_validators = sorted(
        f"{decorator.info.mode}:{decorator.cls_var_name}"
        for decorator in decorators.field_validators.values()
        if name in decorator.info.fields or "*" in decorator.info.fields
    )
    model_validators = sorted(
        f"{decorator.info.mode}:{decorator.cls_var_name}"
        for decorator in decorators.model_validators.values()
    )
    config = sorted(
        (key, repr(value)) for key, value in cls.model_config.items() if key != "json_schema_extra"
    )
    return (
        repr(info.annotation),
        repr(info.metadata),
        repr(info.discriminator),
        tuple(field_validators),
        tuple(model_validators),
        repr(config),
    )


def proven_declarations(models: list[str]) -> frozenset[tuple[Any, ...]]:
    """The field declarations of the models among ``models`` that hold no other model.

    ``validate_case`` records every field of such a model in every kind, so a model that
    holds others can leave out its strict and JSON calls of a field declared the same way.
    """
    return frozenset(
        _declaration(MODELS[model], name)
        for model in models
        if not _is_container(MODELS[model])
        for name in MODELS[model].model_fields
    )


def validate_case(
    folder: str,
    model: str,
    minimal: dict[str, Any],
    full: dict[str, Any],
    extra_inputs: list[tuple[str, Any]],
    proven: frozenset[tuple[Any, ...]] = frozenset(),
) -> Case:
    """The ``validate`` case of one model.

    ``minimal`` holds the required fields, ``full`` every field. Both are validated in every
    kind and in both processes; each field of ``full`` is replaced by the inputs of
    ``field_inputs`` (lax, in UTC; date fields in Berlin too); ``extra_inputs`` are more
    labelled inputs (lax, in UTC).

    Some inputs of a field are validated also in strict mode and from JSON (``strict``,
    ``json``, ``json_strict``). A model that holds other models (whose inputs are large)
    leaves these out for a field whose declaration is in ``proven``: the calls of another
    model prove it (``proven_declarations``). The minimal and full inputs keep every kind.
    """
    cls = MODELS[model]
    case = Case(
        f"{folder}/{snake(model)}/validate",
        validate,
        f"{model} of core/emplan.py: the minimal and the full input in every kind and both "
        "processes, then each field replaced by valid and invalid values of its type, an extra "
        "key, inputs that are no dict, and inputs of the model's own.",
    )

    def call(label: str, ctx: dict[str, Any], data: Any, kind: str) -> None:
        if kind.startswith("json"):
            text = json_text(data)
            if text is None:
                return
            case.call(label, ctx, model, text, kind)
        else:
            case.call(label, ctx, model, encode(data), kind)

    for name, data in (("minimal", minimal), ("full", full)):
        for ctx, zone in ((UTC_CTX, "UTC"), (BERLIN_CTX, "Berlin")):
            for kind in ("python", "strict", "json", "json_strict", "init"):
                call(f"{name} {zone} {kind}", ctx, data, kind)
    container = _is_container(cls)
    for field, info in cls.model_fields.items():
        base, _ = _base_and_optional(info.annotation)
        dated = base in (pendulum_dt.DateTime, pendulum_dt.Duration)
        other_kinds = not (container and _declaration(cls, field) in proven)
        for label, value in field_inputs(info, full.get(field)):
            data = {k: v for k, v in full.items() if k != field}
            if value is not MISSING:
                data[field] = value
            call(f"{field} {label} UTC python", UTC_CTX, data, "python")
            if dated:
                call(f"{field} {label} Berlin python", BERLIN_CTX, data, "python")
            if other_kinds and label in ("None", "str number", "int", "bool", "timestamp", "value"):
                call(f"{field} {label} UTC strict", UTC_CTX, data, "strict")
                call(f"{field} {label} UTC json", UTC_CTX, data, "json")
                call(f"{field} {label} UTC json_strict", UTC_CTX, data, "json_strict")
    call("extra key UTC python", UTC_CTX, {**full, "unknown": 1}, "python")
    call("extra key UTC json", UTC_CTX, {**full, "unknown": 1}, "json")
    call("empty dict UTC python", UTC_CTX, {}, "python")
    call("all None UTC python", UTC_CTX, dict.fromkeys(full), "python")
    for label, value in (("list", [1]), ("str", "x"), ("None", None), ("int", 5)):
        case.call(f"not a dict {label} UTC python", UTC_CTX, model, encode(value), "python")
        case.call(f"not a dict {label} UTC json", UTC_CTX, model, json.dumps(value), "json")
    case.call("instance UTC python", UTC_CTX, model, encode(_instance(cls, full)), "python")
    case.call("instance UTC strict", UTC_CTX, model, encode(_instance(cls, full)), "strict")
    for label, data in extra_inputs:
        call(f"input {label} UTC python", UTC_CTX, data, "python")
        call(f"input {label} UTC json", UTC_CTX, data, "json")
    return case


def dump_options() -> list[tuple[str, dict[str, Any]]]:
    """The keywords of the dump cases."""
    return [
        ("defaults", {}),
        ("by_alias", {"by_alias": True}),
        ("exclude_none", {"exclude_none": True}),
        ("exclude_unset", {"exclude_unset": True}),
        ("exclude_defaults", {"exclude_defaults": True}),
        ("exclude_computed_fields", {"exclude_computed_fields": True}),
        ("include_computed_fields False", {"include_computed_fields": False}),
        (
            "include_computed_fields False exclude_computed_fields False",
            {"include_computed_fields": False, "exclude_computed_fields": False},
        ),
        ("round_trip", {"round_trip": True}),
        ("by_alias exclude_none round_trip", {"by_alias": True, "exclude_none": True,
                                              "round_trip": True}),
    ]  # fmt: skip


def dump_case(folder: str, inputs: list[tuple[str, str, dict[str, Any]]]) -> Case:
    """The ``dump`` case of the models of ``inputs`` (label, model, data)."""
    case = Case(
        f"{folder}/dump",
        dump,
        "model_dump in both modes and model_dump_json of pydantic and of PydanticBaseModel, "
        "with each option alone and in combination, for the minimal and the full input of "
        "every model, in both processes.",
    )
    for label, model, data in inputs:
        for name, options in dump_options():
            ctxs = (
                ((UTC_CTX, "UTC"), (BERLIN_CTX, "Berlin"))
                if name == "defaults"
                else ((UTC_CTX, "UTC"),)
            )
            for ctx, zone in ctxs:
                case.call(
                    f"{model} {label} {zone} {name}",
                    ctx,
                    model,
                    encode(data),
                    {key: encode(value) for key, value in options.items()},
                )
    return case


def describe_case(folder: str, models: list[str], enums: list[str]) -> list[Case]:
    """The ``describe`` case of ``models`` and the ``enum_members`` case of ``enums``."""
    case = Case(
        f"{folder}/describe",
        describe,
        "model_fields, model_computed_fields, the configuration, the validators and the "
        "abstract methods of each model, as pydantic holds them.",
    )
    for model in models:
        case.call(model, model)
    cases = [case]
    if enums:
        members = Case(
            f"{folder}/enum_members",
            enum_members,
            "The members of each StrEnum of core/emplan.py, in definition order.",
        )
        for name in enums:
            members.call(name, name)
        cases.append(members)
    return cases


def snake(name: str) -> str:
    """``PowerForecastValue`` as ``power_forecast_value``.

    Capitals in a row stay one word (``PEBCInstruction`` is ``pebc_instruction``).
    """
    out: list[str] = []
    for index, char in enumerate(name):
        if char.isupper() and index > 0:
            prev = name[index - 1]
            nxt = name[index + 1] if index + 1 < len(name) else ""
            if prev.islower() or prev.isdigit() or (prev.isupper() and nxt.islower()):
                out.append("_")
        out.append(char.lower())
    return "".join(out)
