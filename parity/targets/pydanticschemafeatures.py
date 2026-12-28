"""Golden cases of pydantic 2.14.4's JSON Schema, one small model per feature.

``rust/crates/eos-pydantic-schema`` declares these models with ``eos-pydantic`` and
replays ``model_json_schema`` in both modes, ``TypeAdapter.json_schema``,
``models_json_schema`` and FastAPI 0.168.4's ``get_definitions``. Each result is the text
``json.dumps`` writes, with the texts of the ``PydanticJsonSchemaWarning`` the call
emitted; an exception is recorded with its class, its text and the warnings emitted
before it. The text keeps everything but the address of a function repr (``0x?``).

The features are the ones the inventory of EOS's models found (``PORTING.md``): titles and
docstrings, defaults, examples, ``deprecated``, ``json_schema_extra`` dicts, constraints,
optional values and unions, discriminated unions, literals and enums, containers, nested
models and their definitions, ``extra``, computed fields, ``RootModel``, aliases, name
clashes, ``Path`` and ``UUID``, validators and excluded fields.
"""

import enum
import json
import re
import uuid
import warnings
from pathlib import Path
from typing import Annotated, Any, Callable, Literal, Optional, Union

from annotated_types import Ge
from pydantic import (
    AfterValidator,
    AliasChoices,
    BaseModel,
    BeforeValidator,
    ConfigDict,
    Field,
    PlainValidator,
    RootModel,
    StringConstraints,
    TypeAdapter,
    WrapValidator,
    computed_field,
    field_validator,
    model_validator,
)
from pydantic.errors import PydanticInvalidForJsonSchema
from pydantic.fields import FieldInfo
from pydantic.json_schema import JsonSchemaMode, PydanticJsonSchemaWarning
from pydantic.json_schema import models_json_schema as pydantic_models_json_schema

from fastapi._compat.v2 import ModelField
from fastapi._compat.v2 import get_definitions as fastapi_get_definitions
from fastapi._compat.v2 import get_schema_from_model_field
from parity.case import Case


class Color(enum.StrEnum):
    """A colour.

    Its members are strings.
    """

    RED = "red"
    GREEN = "green"


class Mode(str, enum.Enum):
    """A mode, a ``str`` mixed into ``Enum``."""

    FAST = "fast"
    SLOW = "slow"


class Level(enum.Enum):
    LOW = 1
    HIGH = 2


class Size(enum.IntEnum):
    """A size."""

    S = 1
    L = 3


class Flag(enum.Enum):
    """An enumeration."""

    ON = "on"


class Mixed(enum.Enum):
    """Members of two types."""

    ONE = 1
    TWO = "two"


ENUMS: dict[str, type[enum.Enum]] = {
    cls.__name__: cls for cls in (Color, Mode, Level, Size, Flag, Mixed)
}


def _same(value: Any) -> Any:
    """Return the value: the function of the validators."""
    return value


def _wrap(value: Any, handler: Callable[[Any], Any]) -> Any:
    """Validate the value with the inner schema: the function of the wrap validators."""
    return handler(value)


# --------------------------------------------------------------------------------------
# Titles, docstrings and descriptions
# --------------------------------------------------------------------------------------
class Plain(BaseModel):
    x: int
    y: str = "a"


class Documented(BaseModel):
    """First line.

        An indented line.
    Last line.
    \f
    Hidden in FastAPI.
    """  # noqa: D301 - the form feed is part of the docstring

    my_field_2x: int = Field(title="Custom", description="The field.")
    aBC_def: float
    with_form_feed: str = Field(description="Shown.\fHidden in FastAPI.")
    trailing_: int = 0


# --------------------------------------------------------------------------------------
# Defaults
# --------------------------------------------------------------------------------------
class Inner(BaseModel):
    """An inner model."""

    a: int = Field(alias="A")


class Defaults(BaseModel):
    """Defaults of every kind."""

    none: Optional[int] = None
    i: int = 3
    f: float = 1.5
    inf: float = float("inf")
    neg_zero: float = -0.0
    big: float = 1e16
    b: bool = True
    s: str = "héllo ☃ \x01"
    t: tuple[int, ...] = (1, 2)
    lst: list[str] = ["a"]
    factory: list[int] = Field(default_factory=list)
    st: set[int] = set([3, 1, 2])
    names: set[str] = set(["b", "a", "c"])
    color: Color = Color.RED
    level: Level = Level.LOW
    size: Size = Size.L
    path: Path = Path("/var/x")
    ident: uuid.UUID = uuid.UUID("12345678-1234-5678-1234-567812345678")
    inner: Inner = Inner(A=1)
    raw: bytes = b"ab"
    broken: bytes = b"\xff"
    mapping: dict[str, int] = {"k": 1}
    int_keys: dict[int, str] = {1: "a"}
    any_value: Any = (1, "x", None)


class UseValues(BaseModel):
    """``use_enum_values``."""

    model_config = ConfigDict(use_enum_values=True)

    color: Color
    level: Level = Level.HIGH
    colors: list[Color] = [Color.GREEN]
    maybe: Optional[Mode] = None


# --------------------------------------------------------------------------------------
# examples, deprecated, json_schema_extra
# --------------------------------------------------------------------------------------
class Extras(BaseModel):
    a: int = Field(examples=[1, 2])
    b: str = Field("x", deprecated="old")
    c: int = Field(0, deprecated="")
    # A tuple in json_schema_extra: pydantic's annotation allows JSON values only, the
    # schema holds it as a list.
    d: int = Field(
        0,
        json_schema_extra={"x-scope": ["a"], "example": (1, 2), "title": "D!"},  # type: ignore[dict-item]
    )
    e: Optional[int] = Field(None, description="Maybe.", examples=[None, 3])
    f: Inner = Field(Inner(A=2), examples=[Inner(A=3)], description="An inner model.")
    g: Color = Field(Color.GREEN, description="A colour.\n\nIts members are strings.")


# --------------------------------------------------------------------------------------
# Constraints
# --------------------------------------------------------------------------------------
class Constraints(BaseModel):
    i: int = Field(ge=0, lt=10, multiple_of=2)
    f: float = Field(gt=0.5, le=float("inf"))
    fi: float = Field(ge=0)
    finite: float = Field(allow_inf_nan=False, ge=-1.5)
    s: str = Field(min_length=1, max_length=5, pattern="^a")
    stripped: Annotated[str, StringConstraints(strip_whitespace=True, max_length=3)]
    lst: list[int] = Field(min_length=1, max_length=3)
    tup: tuple[int, ...] = Field(max_length=2)
    st: set[str] = Field(min_length=1)
    d: dict[str, int] = Field(min_length=1, max_length=4)
    opt: Optional[int] = Field(None, ge=1)
    union: Union[int, float] = Field(gt=0)
    union_le: Union[int, str] = Field(le=9, lt=10)
    code: int = Field(pattern="^[0-9]+$")
    items: list[Annotated[float, Field(gt=0)]] = []
    nested: Optional[list[Annotated[str, Field(min_length=2)]]] = None


# --------------------------------------------------------------------------------------
# Optional values and unions
# --------------------------------------------------------------------------------------
class Unions(BaseModel):
    a: Optional[str]
    b: Union[int, str, None] = None
    c: Union[int, float]
    d: Optional[Union[int, str]] = None
    same: Union[str, Annotated[str, AfterValidator(_same)]]
    lit: Union[Literal["x"], str]
    paths: Optional[Union[Path, int]] = None
    # Equal in JSON, not in typing: the union keeps the place of the first, the value of
    # the last.
    bound: Union[Annotated[float, Ge(1)], Annotated[float, Ge(1.0), AfterValidator(_same)]] = 2.0


# --------------------------------------------------------------------------------------
# Discriminated unions
# --------------------------------------------------------------------------------------
class Cat(BaseModel):
    """A cat."""

    pet_type: Literal["cat"]
    meow: int


class Dog(BaseModel):
    pet_type: Literal["dog", "hound"]
    bark: str = "woof"


class Pets(BaseModel):
    pet: Union[Cat, Dog] = Field(discriminator="pet_type")
    maybe: Optional[Union[Cat, Dog]] = Field(None, discriminator="pet_type")


# --------------------------------------------------------------------------------------
# Literals and enums
# --------------------------------------------------------------------------------------
class Choices(BaseModel):
    lit: Literal["a"]
    lits: Literal["a", "b"]
    mixed: Literal[1, "a", True, None]
    ints: Literal[1, 2]
    floats: Literal[1.5]  # type: ignore[valid-type]  # pydantic takes a float literal
    nothing: Literal[None]
    color: Color
    mode: Mode
    level: Level
    levels: list[Level]
    size: Size
    mixed_enum: Mixed
    flag: Flag
    maybe_color: Optional[Color] = None


# --------------------------------------------------------------------------------------
# Containers
# --------------------------------------------------------------------------------------
class Containers(BaseModel):
    ints: list[int]
    pair: tuple[int, str]
    many: tuple[int, ...]
    empty: tuple[()]
    names: set[str]
    counts: dict[str, int]
    anything: dict[str, Any]
    patterned: dict[Annotated[str, Field(pattern="^x")], int]
    by_color: dict[Color, int]
    long_keys: dict[Annotated[str, Field(min_length=2)], float]
    grid: list[list[float]]
    inners: tuple[Inner, ...] = ()
    any_list: list[Any] = []


# --------------------------------------------------------------------------------------
# Nested models and their definitions
# --------------------------------------------------------------------------------------
class Outer(BaseModel):
    """An outer model."""

    inner: Inner = Field(description="An inner model.")
    inners: list[Inner]
    maybe: Optional[Inner] = None
    color: Color = Color.GREEN


class Once(BaseModel):
    inner: Inner


class Deep(BaseModel):
    outer: Outer
    inner: Inner
    once: Once
    colors: dict[str, Color] = {}


class Forbid(BaseModel):
    model_config = ConfigDict(extra="forbid")

    a: int


class Allow(BaseModel):
    model_config = ConfigDict(extra="allow")

    a: int


# --------------------------------------------------------------------------------------
# Computed fields and RootModel
# --------------------------------------------------------------------------------------
class Computed(BaseModel):
    a: float

    @computed_field  # type: ignore[prop-decorator]
    @property
    def double(self) -> float:
        """Not the description."""
        return self.a * 2

    @computed_field(description="A label.", json_schema_extra={"x-unit": "m"})  # type: ignore[prop-decorator]
    @property
    def label(self) -> str:
        return str(self.a)

    @computed_field  # type: ignore[prop-decorator]
    @property
    def inner(self) -> Inner:
        return Inner(A=1)

    @computed_field  # type: ignore[prop-decorator]
    @property
    def color(self) -> Color:
        return Color.RED

    @computed_field  # type: ignore[prop-decorator]
    @property
    def values(self) -> list[int]:
        return [1]


class Root(RootModel[list[int]]):
    pass


class DocRoot(RootModel[int]):
    """The root docstring."""

    root: int = Field(description="Replaced by the docstring.", json_schema_extra={"x": 1})


class PlainRoot(RootModel[int]):
    root: int = Field(3, description="Kept.", examples=[4])


class RootInner(RootModel[Inner]):
    """A root of a model."""


# --------------------------------------------------------------------------------------
# Name clashes and modes
# --------------------------------------------------------------------------------------
# Two classes named ``Item`` in two modules: the qualified name is set in the class body,
# before pydantic builds the core schema whose reference holds it; the name (the title)
# is read when the JSON Schema is generated.
class First(BaseModel):
    """An item of one module."""

    __module__ = "eos.first"
    __qualname__ = "Item"
    a: int


First.__name__ = "Item"


class Second(BaseModel):
    """An item of another module."""

    __module__ = "eos.second"
    __qualname__ = "Item"
    b: str


Second.__name__ = "Item"


class Holder(BaseModel):
    first: First
    second: Second
    computed: Computed


# --------------------------------------------------------------------------------------
# Aliases
# --------------------------------------------------------------------------------------
class Aliased(BaseModel):
    a: int = Field(alias="A")
    b: int = Field(validation_alias="b_in", serialization_alias="b_out")
    c: int = Field(validation_alias=AliasChoices("c_one", "c_two"))
    d_e: int = Field(0, serialization_alias="d")


# --------------------------------------------------------------------------------------
# Path, UUID, validators, excluded fields, bytes, invalid schemas
# --------------------------------------------------------------------------------------
class PathUuid(BaseModel):
    p: Path
    u: uuid.UUID
    maybe: Optional[Path] = None
    many: list[uuid.UUID] = []


class Validated(BaseModel):
    after: Annotated[int, AfterValidator(_same)]
    before: Annotated[str, BeforeValidator(_same)]
    plain: Annotated[int, PlainValidator(_same)]
    wrap: Annotated[float, WrapValidator(_wrap)]
    plain_color: Annotated[Color, PlainValidator(_same)] = Color.RED
    decorated: int = 0
    decorated_plain: Optional[str] = None

    @field_validator("decorated", mode="after")
    @classmethod
    def _decorated(cls, value: int) -> int:
        return value

    @field_validator("decorated_plain", mode="plain")
    @classmethod
    def _decorated_plain(cls, value: Any) -> Any:
        return value

    @model_validator(mode="before")
    @classmethod
    def _before(cls, data: Any) -> Any:
        return data

    @model_validator(mode="after")
    def _after(self) -> "Validated":
        return self


class Excluded(BaseModel):
    a: int
    b: int = Field(0, exclude=True)


class PlainOnPath(BaseModel):
    p: Annotated[Path, PlainValidator(_same)]


class SkippedChoice(BaseModel):
    value: Union[int, Annotated[Path, PlainValidator(_same)]]


class BytesModel(BaseModel):
    data: bytes
    maybe: Optional[bytes] = None


# The models by the name of their Python class (``First`` and ``Second`` are both named
# ``Item``).
MODELS: dict[str, type[BaseModel]] = {
    "Plain": Plain,
    "Documented": Documented,
    "Inner": Inner,
    "Defaults": Defaults,
    "UseValues": UseValues,
    "Extras": Extras,
    "Constraints": Constraints,
    "Unions": Unions,
    "Cat": Cat,
    "Dog": Dog,
    "Pets": Pets,
    "Choices": Choices,
    "Containers": Containers,
    "Outer": Outer,
    "Once": Once,
    "Deep": Deep,
    "Forbid": Forbid,
    "Allow": Allow,
    "Computed": Computed,
    "Root": Root,
    "DocRoot": DocRoot,
    "PlainRoot": PlainRoot,
    "RootInner": RootInner,
    "First": First,
    "Second": Second,
    "Holder": Holder,
    "Aliased": Aliased,
    "PathUuid": PathUuid,
    "Validated": Validated,
    "Excluded": Excluded,
    "PlainOnPath": PlainOnPath,
    "SkippedChoice": SkippedChoice,
    "BytesModel": BytesModel,
}

# The type adapters: the annotation, as FastAPI builds them with a `Field(...)` last.
ADAPTERS: dict[str, Any] = {
    "int": int,
    "optional_str": Optional[str],
    "inner": Inner,
    "list_inner": list[Inner],
    "color": Color,
    "dict_inner": dict[str, Inner],
    "field_optional": Annotated[Optional[int], Field(description="A limit.", examples=[3])],
    "field_model": Annotated[Inner, Field(title="T", description="An inner model.")],
    "field_model_other": Annotated[Inner, Field(description="Another text.")],
    "field_default": Annotated[int, Field(default=5, ge=1)],
    "field_list": Annotated[list[Color], Field(description="Colours.")],
    "field_extra": Annotated[str, Field(json_schema_extra={"x-a": 1}, deprecated="no")],
}

# The fields of the FastAPI calls: name, annotation, `FieldInfo` arguments.
API_FIELDS: dict[str, tuple[str, Any, dict[str, Any]]] = {
    "outer": ("Outer", Outer, {}),
    "computed": ("Computed", Computed, {}),
    "holder": ("Holder", Holder, {}),
    "documented": ("Documented", Documented, {}),
    "limit": ("limit", Optional[int], {"description": "A limit.", "default": None}),
    "page_size": ("page_size", int, {"default": 10, "ge": 1}),
    "aliased_q": ("q", str, {"alias": "query_text"}),
    "titled": ("titled", str, {"title": "Given"}),
    "trailing": ("page_", int, {"default": 1}),
    "body": ("body", list[Inner], {}),
    "pets": ("pets", Pets, {}),
    "data": ("data", bytes, {}),
    "computed_items": ("items", Optional[dict[str, tuple[Computed, int]]], {"default": None}),
}


def _warning_texts(caught: list[warnings.WarningMessage]) -> list[str]:
    """Return the texts of the JSON Schema warnings among the caught ones."""
    return [str(w.message) for w in caught if issubclass(w.category, PydanticJsonSchemaWarning)]


# The repr of a function in the text of `PydanticInvalidForJsonSchema`, with its address.
_FUNCTION_ADDRESS = re.compile(r"(<function [^ ]+) at 0x[0-9a-f]+>")


def error_text(error: BaseException) -> str:
    """``str(error)``, with the address of a function repr in the text of ``PydanticInvalidForJsonSchema`` replaced by ``0x?``.

    That text holds the repr of a validator's function (``<function _same at 0x7f...>``),
    whose address differs from one process to the next; every other text is kept whole.
    """
    text = str(error)
    if isinstance(error, PydanticInvalidForJsonSchema):
        return _FUNCTION_ADDRESS.sub(r"\1 at 0x?>", text)
    return text


def outcome(produce: Callable[[], Any]) -> dict[str, Any]:
    """Run ``produce`` and return ``json.dumps`` of its result with the warnings.

    An exception is recorded with its class, its text (``error_text``) and the warnings
    emitted before it.
    """
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        try:
            value = produce()
        except Exception as error:  # noqa: BLE001 - every exception of the reference is recorded
            return {
                "error": type(error).__name__,
                "message": error_text(error),
                "warnings": _warning_texts(caught),
            }
    return {"schema": json.dumps(value), "warnings": _warning_texts(caught)}


def model_json_schema(
    model: str, mode: str, by_alias: Optional[bool], ref_template: Optional[str]
) -> dict[str, Any]:
    """``Model.model_json_schema(...)`` of a model of ``MODELS``."""
    kwargs: dict[str, Any] = {"mode": mode, "by_alias": by_alias}
    if ref_template is not None:
        kwargs["ref_template"] = ref_template
    return outcome(lambda: MODELS[model].model_json_schema(**kwargs))


def type_adapter_json_schema(annotation: str, mode: JsonSchemaMode) -> dict[str, Any]:
    """``TypeAdapter(annotation).json_schema(mode=mode)`` of an annotation of ``ADAPTERS``."""
    return outcome(lambda: TypeAdapter(ADAPTERS[annotation]).json_schema(mode=mode))


def models_json_schema(
    models: list[list[str]], title: Optional[str], description: Optional[str]
) -> dict[str, Any]:
    """``models_json_schema`` of ``(model, mode)`` pairs of ``MODELS``."""
    pairs: list[Any] = [(MODELS[name], mode) for name, mode in models]

    def produce() -> Any:
        schemas, definitions = pydantic_models_json_schema(
            pairs, title=title, description=description
        )
        return {"schemas": [schemas[pair] for pair in pairs], "definitions": definitions}

    return outcome(produce)


def get_definitions(fields: list[list[str]], separate_input_output_schemas: bool) -> dict[str, Any]:
    """FastAPI's ``get_definitions`` of fields of ``API_FIELDS`` (key, mode).

    The result holds ``get_schema_from_model_field`` of each field and the definitions.
    """

    def produce() -> Any:
        model_fields = []
        for key, mode in fields:
            name, annotation, arguments = API_FIELDS[key]
            info = FieldInfo.from_annotated_attribute(annotation, Field(**arguments))
            model_fields.append(ModelField(field_info=info, name=name, mode=mode))  # type: ignore[arg-type]
        mapping, definitions = fastapi_get_definitions(
            fields=model_fields,
            model_name_map={},
            separate_input_output_schemas=separate_input_output_schemas,
        )
        schemas = [
            get_schema_from_model_field(
                field=field,
                model_name_map={},
                field_mapping=mapping,
                separate_input_output_schemas=separate_input_output_schemas,
            )
            for field in model_fields
        ]
        return {"fields": schemas, "definitions": definitions}

    return outcome(produce)


def describe_classes() -> dict[str, dict[str, Optional[str]]]:
    """``__module__``, ``__qualname__`` and ``__doc__`` of the models and enums."""
    classes: dict[str, Any] = {**MODELS, **ENUMS}
    return {
        key: {"module": cls.__module__, "qualname": cls.__qualname__, "doc": cls.__doc__}
        for key, cls in classes.items()
    }


def record() -> list[Case]:
    """Record the cases of the feature models."""
    schemas = Case(
        "pydanticschema/features/model_json_schema",
        model_json_schema,
        "model_json_schema of each feature model in both modes; the alias model with "
        "by_alias None, True and False; models with a ref_template of FastAPI.",
    )
    for name in MODELS:
        for mode in ("validation", "serialization"):
            schemas.call(f"{name} {mode}", name, mode, None, None)
    for by_alias in (True, False):
        for mode in ("validation", "serialization"):
            schemas.call(f"Aliased {mode} by_alias={by_alias}", "Aliased", mode, by_alias, None)
    for mode in ("validation", "serialization"):
        schemas.call(f"Defaults {mode} by_alias=False", "Defaults", mode, False, None)
    for name in ("Deep", "Holder", "Root", "Inner"):
        schemas.call(
            f"{name} ref_template", name, "validation", None, "#/components/schemas/{model}"
        )

    adapters = Case(
        "pydanticschema/features/type_adapter_json_schema",
        type_adapter_json_schema,
        "TypeAdapter(...).json_schema of plain types, models, enums and Annotated with a "
        "Field(...) last, as FastAPI builds them.",
    )
    for name in ADAPTERS:
        for mode in ("validation", "serialization"):
            adapters.call(f"{name} {mode}", name, mode)

    many = Case(
        "pydanticschema/features/models_json_schema",
        models_json_schema,
        "models_json_schema: models in both modes (Input and Output names where the modes "
        "differ), the clash of two classes named Item, a title and a description.",
    )
    many.call(
        "Holder and Outer, both modes",
        [
            ["Holder", "validation"],
            ["Holder", "serialization"],
            ["Outer", "validation"],
            ["Outer", "serialization"],
        ],
        "Many",
        "Several models.",
    )
    many.call(
        "Computed and Inner",
        [["Computed", "serialization"], ["Computed", "validation"], ["Inner", "validation"]],
        None,
        None,
    )
    many.call("one model", [["Plain", "validation"]], "", None)

    definitions = Case(
        "pydanticschema/features/get_definitions",
        get_definitions,
        "FastAPI's get_definitions with get_schema_from_model_field: models, parameters with "
        "descriptions, defaults, aliases and titles, bytes, the flat models of the fields.",
    )
    every = [[key, mode] for key in API_FIELDS for mode in ("validation", "serialization")]
    definitions.call("every field, both modes", every, True)
    definitions.call(
        "models, validation only",
        [["outer", "validation"], ["computed", "validation"], ["pets", "validation"]],
        True,
    )
    definitions.call(
        "without separate schemas",
        [["computed", "serialization"], ["outer", "serialization"], ["limit", "validation"]],
        False,
    )
    definitions.call(
        "a computed field within the annotation, without separate schemas",
        [["computed_items", "validation"], ["computed_items", "serialization"]],
        False,
    )

    facts = Case(
        "pydanticschema/features/describe_classes",
        describe_classes,
        "The module, qualified name and docstring of each model and enum: what the Rust "
        "registry states.",
    )
    facts.call("all classes")
    return [schemas, adapters, many, definitions, facts]
