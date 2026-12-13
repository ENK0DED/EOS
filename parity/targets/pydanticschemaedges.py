"""Golden cases of pydantic 2.14.4's JSON Schema at the edges the first review found.

``rust/crates/eos-pydantic-schema`` replays these as it replays
``parity/targets/pydanticschemafeatures.py``, whose ``outcome`` records each result:
a model whose field serializer returns the model itself (directly, in a list, in a union,
of a root model, of a computed field), wildcard field serializers, unions that ``typing``
normalizes (``Optional`` inside a union, repeated members, repeated literals), a
discriminator on a single model and invalid discriminators, set defaults of bytes and
tuples, an enum without members, a length beyond ``i64``, metadata of an excluded field,
bytes that are not UTF-8 in metadata, a warning before an error, ``use_enum_values``
under a plain validator, a plain serializer that changes a default, validators in the
metadata of a FastAPI field, the constraints of an assigned ``Field(...)`` before the
metadata of ``Annotated``, FastAPI's alias of a parameter, and ``ref_template``s that
``str.format`` refuses.

The second review added: ``Literal`` members of two enum classes with equal values, the
written metadata order of a type adapter, the title and ``$ref`` of an enum without
members under field metadata (also in FastAPI's mapping), NaN and infinities in
defaults, a warning before an error in grouped generation, an alias or a wrap validator
on a discriminator field, and the digit overflow of a ``ref_template``.
"""

import enum
from pathlib import Path
from typing import Annotated, Any, Callable, Literal, Optional, Union

from annotated_types import Ge, MaxLen
from pydantic import (
    AfterValidator,
    AliasChoices,
    BaseModel,
    BeforeValidator,
    ConfigDict,
    Field,
    PlainValidator,
    RootModel,
    TypeAdapter,
    WrapValidator,
    computed_field,
    create_model,
    field_serializer,
    field_validator,
)
from pydantic.fields import FieldInfo
from pydantic.json_schema import JsonSchemaMode
from pydantic.json_schema import models_json_schema as pydantic_models_json_schema
from pydantic_core import core_schema

from fastapi._compat.v2 import ModelField
from fastapi._compat.v2 import get_definitions as fastapi_get_definitions
from fastapi._compat.v2 import get_schema_from_model_field
from parity.case import Case
from parity.targets.pydanticschemafeatures import Cat, Color, Dog, Inner, outcome


def _same(value: Any) -> Any:
    """Return the value: the function of the validators."""
    return value


def _wrap(value: Any, handler: Callable[[Any], Any]) -> Any:
    """Validate the value with the inner schema: the function of the wrap validators."""
    return handler(value)


# --------------------------------------------------------------------------------------
# A field serializer that returns the model itself
# --------------------------------------------------------------------------------------
class Recursive(BaseModel):
    x: int

    @field_serializer("x")
    def _self(self, value: int) -> "Recursive":
        return self


class RecursiveList(BaseModel):
    x: int = 1

    @field_serializer("x")
    def _list(self, value: int) -> "Optional[list[RecursiveList]]":
        return None


class RecursiveRoot(RootModel[int]):
    @field_serializer("root")
    def _root(self, value: int) -> "RecursiveRoot":
        return self


class RecursiveComputed(BaseModel):
    @computed_field  # type: ignore[prop-decorator]
    @property
    def c(self) -> int:
        return 1

    @field_serializer("c")
    def _computed(self, value: int) -> "Union[RecursiveComputed, int]":
        return 1


for _model in (Recursive, RecursiveList, RecursiveRoot, RecursiveComputed):
    _model.model_rebuild()


# --------------------------------------------------------------------------------------
# Field serializers with a return type, also on '*'
# --------------------------------------------------------------------------------------
class Wildcard(BaseModel):
    x: int = 1
    y: float

    @computed_field  # type: ignore[prop-decorator]
    @property
    def c(self) -> int:
        return 1

    @field_serializer("*")
    def _all(self, value: Any) -> str:
        return str(value)


class Named(BaseModel):
    x: int
    y: int = 2

    @field_serializer("x")
    def _x(self, value: int) -> str:
        return str(value)


# --------------------------------------------------------------------------------------
# Unions and literals that typing normalizes
# --------------------------------------------------------------------------------------
class Normalized(BaseModel):
    optional_inside: Union[Optional[int], str]
    nested: Union[int, Union[str, int]]
    same_model: Union[Inner, Inner]  # noqa: PYI016 - typing merges the members
    same_enum: Union[Color, Color]  # noqa: PYI016 - typing merges the members
    repeated: Literal[1, 2, 1]  # noqa: PYI062 - typing merges the values
    typed: Literal[1, True, "1"]
    none_twice: Optional[Union[int, None]] = None
    same_validator: Union[
        Annotated[int, AfterValidator(_same)], Annotated[int, AfterValidator(_same)]
    ] = 0


# --------------------------------------------------------------------------------------
# Discriminators
# --------------------------------------------------------------------------------------
class SingleTagged(BaseModel):
    pet: Dog = Field(discriminator="pet_type")
    maybe: Optional[Cat] = Field(None, discriminator="pet_type")


class Kc(BaseModel):
    kind: Literal["c"]


class Km(BaseModel):
    kind: Literal["c"]


class Kn(BaseModel):
    kind: str


class Knone(BaseModel):
    name: int


class Kbefore(BaseModel):
    kind: Literal["t"]

    @field_validator("kind", mode="before")
    @classmethod
    def _kind(cls, value: Any) -> Any:
        return value


class Kafter(BaseModel):
    kind: Literal["a", "b"] = "a"

    @field_validator("kind", mode="after")
    @classmethod
    def _kind(cls, value: Any) -> Any:
        return value


class Kunion(BaseModel):
    kind: Union[Literal["u"], Literal["v"], None]


class Kchoices(BaseModel):
    kind: Literal["h"] = Field(validation_alias=AliasChoices("kind", "k"))


class Kwrap(BaseModel):
    kind: Annotated[Literal["w"], WrapValidator(_wrap)]


# --------------------------------------------------------------------------------------
# Defaults, enums, lengths and metadata
# --------------------------------------------------------------------------------------
class SetDefaults(BaseModel):
    blobs: set[bytes] = set([b"z", b"a", b"c"])
    pairs: set[tuple[int, str]] = set([(2, "b"), (1, "a"), (1, "B")])
    lengths: set[bytes] = set([b"ab", b"a", b"b"])


class Empty(enum.Enum):
    """No members."""


class TwinA(str, enum.Enum):
    """A string enum with the value of ``TwinB``."""

    X = "x"


class TwinB(str, enum.Enum):
    """A string enum with the value of ``TwinA``."""

    X = "x"


class PlainA(enum.Enum):
    """A plain enum with the value of ``PlainB``."""

    X = 1


class PlainB(enum.Enum):
    """A plain enum with the value of ``PlainA``."""

    X = 1


_NAN = float("nan")
_INF = float("inf")

# An annotation with a validator, under further metadata of a type adapter.
_Wrapped = Annotated[int, WrapValidator(_wrap)]


class WithEmpty(BaseModel):
    e: Empty
    maybe: Optional[Empty] = None


class Huge(BaseModel):
    s: str = Field(max_length=2**63)
    items: list[int] = Field(min_length=2**63)


class ExcludedBytes(BaseModel):
    x: int = Field(exclude=True, json_schema_extra={"x": b"ab\xe2\x82"})  # type: ignore[dict-item]
    y: int = 0


class WarningError(BaseModel):
    b: bytes = b"\xff"
    path: Annotated[Path, PlainValidator(_same)]


class EnumValues(BaseModel):
    model_config = ConfigDict(use_enum_values=True)

    plain: Annotated[Color, PlainValidator(_same)] = Color.RED
    color: Color = Color.GREEN


class Tens:
    """An int that serializes as ten times its value: a plain serializer without info."""

    @classmethod
    def __get_pydantic_core_schema__(cls, source: Any, handler: Any) -> core_schema.CoreSchema:
        """Return the core schema: an int with a plain serializer."""
        return core_schema.int_schema(
            serialization=core_schema.plain_serializer_function_ser_schema(_tenfold)
        )


def _tenfold(value: int) -> int:
    """Return ten times the value."""
    return value * 10


class Tenfold(BaseModel):
    t: Tens = 1  # type: ignore[assignment]
    u: Optional[Tens] = None


class Child(BaseModel):
    """A child."""

    kind: Literal["d"] = "d"


class Hidden(BaseModel):
    child: Child = Field(exclude=True)


class Ordered(BaseModel):
    assigned: Annotated[int, WrapValidator(_wrap)] = Field(ge=1)
    inside: Annotated[int, WrapValidator(_wrap), Ge(1)]
    nested: Optional[Annotated[int, WrapValidator(_wrap)]] = Field(None, le=3)


class QuotedRef(BaseModel):
    x: int = Field(0, json_schema_extra={"$ref": "a'b"})


class RefInt(BaseModel):
    x: int = Field(0, json_schema_extra={"$ref": 1})


class RefList(BaseModel):
    x: int = Field(0, json_schema_extra={"$ref": []})


class RefNone(BaseModel):
    x: int = Field(0, json_schema_extra={"$ref": None})


class DefsExtra(BaseModel):
    x: int = Field(0, json_schema_extra={"$defs": False})


class DescribedRoot(RootModel[int]):
    root: int = Field(json_schema_extra={"description": 1})


class DescribedBytes(RootModel[bytes]):
    root: bytes = Field(default=b"\xff", json_schema_extra={"description": 1})


MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in (
        Recursive,
        RecursiveList,
        RecursiveRoot,
        RecursiveComputed,
        Wildcard,
        Named,
        Normalized,
        SingleTagged,
        SetDefaults,
        WithEmpty,
        Huge,
        ExcludedBytes,
        WarningError,
        EnumValues,
        Tenfold,
        Hidden,
        Ordered,
        QuotedRef,
        DefsExtra,
        RefInt,
        RefList,
        RefNone,
    )
}


def _bad_example() -> type[BaseModel]:
    """A model with an example of bytes that are not UTF-8 (pydantic raises building it)."""
    return create_model("BadExample", x=(int, Field(examples=[b"\xff"])))


# Models whose class creation raises; the call creates them.
LAZY_MODELS: dict[str, Callable[[], type[BaseModel]]] = {"BadExample": _bad_example}

# Type adapters as FastAPI builds them: the annotation, the metadata of the field, then a
# `Field(...)` of its attributes; and discriminated unions.
ADAPTERS: dict[str, Any] = {
    "plain_meta": Annotated[int, PlainValidator(_same), Field()],
    "before_meta": Annotated[int, BeforeValidator(_same), Field(description="Before.")],
    "wrap_meta": Annotated[int, WrapValidator(_wrap), Field(ge=1)],
    "after_model": Annotated[Inner, AfterValidator(_same), Field()],
    "plain_enum": Annotated[Color, PlainValidator(_same), Field()],
    "after_enum_default": Annotated[Color, AfterValidator(_same), Field(default=Color.RED)],
    "tag_duplicate": Annotated[Union[Kc, Km], Field(discriminator="kind")],
    "tag_not_literal": Annotated[Union[Kc, Kn], Field(discriminator="kind")],
    "tag_missing": Annotated[Union[Kc, Knone], Field(discriminator="kind")],
    "tag_before": Annotated[Union[Kc, Kbefore], Field(discriminator="kind")],
    "tag_int": Annotated[Union[Kc, int], Field(discriminator="kind")],
    "tag_after_union": Annotated[Union[Kafter, Kunion, Kc], Field(discriminator="kind")],
    "tag_single": Annotated[Kafter, Field(discriminator="kind")],
    "tag_alias_choices": Annotated[Union[Kc, Kchoices], Field(discriminator="kind")],
    "tag_wrap": Annotated[Union[Kc, Kwrap], Field(discriminator="kind")],
    "after_huge": Annotated[str, AfterValidator(_same), MaxLen(2**63), Field()],
    "ref_none": Annotated[int, Field(json_schema_extra={"$ref": None})],
    "ref_dict": Annotated[int, Field(json_schema_extra={"$ref": {}})],
    "literal_twins": Literal[TwinA.X, TwinB.X],
    "literal_twins_same": Literal[TwinA.X, TwinA.X],  # noqa: PYI062 - typing merges them
    "literal_twins_union": Union[Literal[TwinA.X], Literal[TwinB.X]],
    "literal_plain_twins": Literal[PlainA.X, PlainB.X],
    "written_order": Annotated[_Wrapped, Ge(1), Field()],
    "empty_title": Annotated[Empty, Field(title="hello")],
    "empty_description": Annotated[Empty, Field(description="d")],
    "empty_extra_title": Annotated[Empty, Field(json_schema_extra={"title": "t2"})],
    "empty_ref_none": Annotated[Empty, Field(json_schema_extra={"$ref": None})],
    "empty_ref_int": Annotated[Empty, Field(json_schema_extra={"$ref": 0})],
    "empty_ref_list": Annotated[Empty, Field(json_schema_extra={"$ref": []})],
    "empty_ref_text": Annotated[Empty, Field(json_schema_extra={"$ref": "x"})],
    "empty_ref_http": Annotated[Empty, Field(json_schema_extra={"$ref": "http://x"})],
    "path_ref_http": Annotated[Path, Field(json_schema_extra={"$ref": "http://x"})],
    "default_nan": Annotated[Any, Field(default=_NAN)],
    "default_nan_list": Annotated[Any, Field(default=[_NAN, _INF, -_INF, 1.5])],
    "default_nan_tuple": Annotated[Any, Field(default=(_NAN, 1))],
    "default_nan_dict": Annotated[Any, Field(default={"a": _NAN})],
    "default_nan_set": Annotated[Any, Field(default={_NAN})],
    "default_nan_frozenset": Annotated[Any, Field(default=frozenset({_NAN}))],
    "default_nan_tuple_set": Annotated[Any, Field(default={(_NAN,)})],
    "default_inf_set": Annotated[Any, Field(default=set([_INF, 1.0]))],
}

# The fields of the FastAPI calls: name, annotation (with its metadata), `FieldInfo`
# arguments.
API_FIELDS: dict[str, tuple[str, Any, dict[str, Any]]] = {
    "plain": ("x", Annotated[int, PlainValidator(_same)], {}),
    "after_model": ("inner", Annotated[Inner, AfterValidator(_same)], {}),
    "wrap_bounded": ("w", Annotated[int, WrapValidator(_wrap)], {"ge": 1, "default": 2}),
    "choices": ("x_", int, {"alias": "q", "validation_alias": AliasChoices("one", "two")}),
    "valias": ("v", int, {"validation_alias": "v_in", "serialization_alias": "v_out"}),
    "hidden": ("hidden", Hidden, {}),
    "with_empty": ("with_empty", WithEmpty, {}),
    "empty_titled": ("e", Empty, {"title": "hello"}),
    "described": ("described", DescribedRoot, {}),
    "described_bytes": ("described_bytes", DescribedBytes, {}),
    "warning_error": ("warning_error", WarningError, {}),
    "bounds": ("bounds", float, {"gt": 0, "le": 5, "ge": 1, "multiple_of": 2}),
}


def model_json_schema(model: str, mode: str, ref_template: Optional[str]) -> dict[str, Any]:
    """``Model.model_json_schema(mode=mode)`` of a model of ``MODELS`` or ``LAZY_MODELS``."""
    kwargs: dict[str, Any] = {"mode": mode}
    if ref_template is not None:
        kwargs["ref_template"] = ref_template

    def produce() -> Any:
        cls = MODELS[model] if model in MODELS else LAZY_MODELS[model]()
        return cls.model_json_schema(**kwargs)

    return outcome(produce)


def type_adapter_json_schema(annotation: str, mode: JsonSchemaMode) -> dict[str, Any]:
    """``TypeAdapter(annotation).json_schema(mode=mode)`` of an annotation of ``ADAPTERS``."""
    return outcome(lambda: TypeAdapter(ADAPTERS[annotation]).json_schema(mode=mode))


def _model_fields(fields: list[list[str]]) -> list[ModelField]:
    """FastAPI's ``ModelField`` of each field of ``API_FIELDS`` (key, mode)."""
    model_fields = []
    for key, mode in fields:
        name, annotation, arguments = API_FIELDS[key]
        info = FieldInfo.from_annotated_attribute(annotation, Field(**arguments))
        model_fields.append(ModelField(field_info=info, name=name, mode=mode))  # type: ignore[arg-type]
    return model_fields


def models_json_schema(models: list[list[str]]) -> dict[str, Any]:
    """``models_json_schema`` of ``(model, mode)`` pairs of ``MODELS``."""
    pairs: list[Any] = [(MODELS[name], mode) for name, mode in models]

    def produce() -> Any:
        schemas, definitions = pydantic_models_json_schema(pairs)
        return {"schemas": [schemas[pair] for pair in pairs], "definitions": definitions}

    return outcome(produce)


def get_definitions_mapping(fields: list[list[str]]) -> dict[str, Any]:
    """FastAPI's ``get_definitions`` of fields of ``API_FIELDS`` (key, mode).

    The result holds the schema of each field as the returned mapping holds it, before
    ``get_schema_from_model_field`` sets a title, and the definitions.
    """

    def produce() -> Any:
        model_fields = _model_fields(fields)
        mapping, definitions = fastapi_get_definitions(
            fields=model_fields, model_name_map={}, separate_input_output_schemas=True
        )
        schemas = [mapping[(field, field.mode)] for field in model_fields]
        return {"fields": schemas, "definitions": definitions}

    return outcome(produce)


def get_definitions(fields: list[list[str]], field_aliases: list[Optional[str]]) -> dict[str, Any]:
    """FastAPI's ``get_definitions`` of fields of ``API_FIELDS`` (key, mode).

    The result holds ``get_schema_from_model_field`` of each field, with the
    ``field_alias`` given for it, and the definitions.
    """

    def produce() -> Any:
        model_fields = _model_fields(fields)
        mapping, definitions = fastapi_get_definitions(
            fields=model_fields, model_name_map={}, separate_input_output_schemas=True
        )
        schemas = [
            get_schema_from_model_field(
                field=field,
                model_name_map={},
                field_mapping=mapping,
                separate_input_output_schemas=True,
                field_alias=alias,
            )
            for field, alias in zip(model_fields, field_aliases, strict=True)
        ]
        return {"fields": schemas, "definitions": definitions}

    return outcome(produce)


def record() -> list[Case]:
    """Record the edge cases."""
    schemas = Case(
        "pydanticschema/edges/model_json_schema",
        model_json_schema,
        "model_json_schema of the edge models in both modes, and ref_templates that "
        "str.format refuses.",
    )
    for name in [*MODELS, *LAZY_MODELS]:
        for mode in ("validation", "serialization"):
            schemas.call(f"{name} {mode}", name, mode, None)
    for template in (
        "{other}",
        "bad{",
        "x}",
        "{{{model}}}",
        "#/fixed",
        "a}}b{model}",
        "{model",
        "{model[}",
        "{mo{del}}",
        "{model!}",
        "{model!",
        "{model!sx}",
        "{}",
        "{3}",
        "{it's}",
        "{é}",
        "{model]}",
        "{other.x}",
        "{x:{y}}",
        "{other}bad{",
        "{9223372036854775807}",
        "{9223372036854775808}",
        "{99999999999999999999999x}",
        "{922337203685477580x}",
        "{12x}",
    ):
        schemas.call(f"Hidden ref_template {template}", "Hidden", "validation", template)

    adapters = Case(
        "pydanticschema/edges/type_adapter_json_schema",
        type_adapter_json_schema,
        "TypeAdapter(...).json_schema of validators in the metadata before a Field(...), and "
        "of discriminated unions pydantic accepts or refuses.",
    )
    for name in ADAPTERS:
        for mode in ("validation", "serialization"):
            adapters.call(f"{name} {mode}", name, mode)

    definitions = Case(
        "pydanticschema/edges/get_definitions",
        get_definitions,
        "FastAPI's get_definitions of fields with validators in their metadata, a field alias "
        "given to get_schema_from_model_field, and bounds in pydantic's key order.",
    )
    keys = [
        key
        for key in API_FIELDS
        if key
        not in {
            "hidden",
            "with_empty",
            "empty_titled",
            "described",
            "described_bytes",
            "warning_error",
        }
    ]
    definitions.call(
        "every field, validation", [[key, "validation"] for key in keys], [None] * len(keys)
    )
    definitions.call(
        "every field, serialization",
        [[key, "serialization"] for key in keys],
        [None] * len(keys),
    )
    definitions.call(
        "alias of the parameter",
        [["choices", "validation"], ["bounds", "validation"]],
        ["one", "b_x"],
    )
    definitions.call("excluded child", [["hidden", "serialization"]], [None])
    definitions.call("enum without members", [["with_empty", "validation"]], [None])
    for mode in ("validation", "serialization"):
        definitions.call(
            f"enum without members with a title, {mode}", [["empty_titled", mode]], [None]
        )
    definitions.call("description that is not text", [["described", "validation"]], [None])
    definitions.call(
        "description that is not text after a warning",
        [["described_bytes", "validation"]],
        [None],
    )
    for mode in ("validation", "serialization"):
        definitions.call(
            f"a warning before an error, {mode}",
            [["hidden", mode], ["warning_error", mode]],
            [None, None],
        )
    mappings = Case(
        "pydanticschema/edges/get_definitions_mapping",
        get_definitions_mapping,
        "FastAPI's get_definitions with the schemas of the fields as its mapping holds them: "
        "the title of an enum without members over the title of the field.",
    )
    for mode in ("validation", "serialization"):
        mappings.call(f"enum without members with a title, {mode}", [["empty_titled", mode]])
    many = Case(
        "pydanticschema/edges/models_json_schema",
        models_json_schema,
        "models_json_schema of a model and one whose bytes default is left out with a warning "
        "before the error of a plain validator when serializing.",
    )
    for mode in ("validation", "serialization"):
        many.call(f"a warning before an error, {mode}", [["Hidden", mode], ["WarningError", mode]])
    return [schemas, adapters, definitions, mappings, many]
