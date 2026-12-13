"""Golden cases of pydantic 2.14.4's JSON Schema of the declarations of eos-pydantic part 2.

``rust/crates/eos-pydantic-schema`` replays these as it replays
``parity/targets/pydanticschemafeatures.py``, whose ``outcome`` records each result, in
validation and serialization mode: generic models and their parametrized names
(``Base[Rec]`` in the keys of ``$defs`` and in titles), ``RootModel``, type variables
(unbound, bound, constrained), containers without parameters against their ``[Any]``
forms, ``frozenset``, ``AliasChoices`` and ``AliasPath`` with ``validate_by_alias``,
``validate_by_name`` and ``by_alias``, the return types of field serializers and computed
fields, the alias, title, examples and deprecated of a computed field, the
``__get_pydantic_json_schema__`` of a type of another package, ``IntEnum``, declarations
pydantic-core refuses to build, and a discriminator under another alias (pydantic's
discriminator ``[[name], [alias]]``). Constraints that eos-pydantic once refused in a
model (``max_length`` on bytes, lengths and ``multiple_of`` on a union, ``max_length`` on
an int) and ``Field(...)`` and ``StringConstraints`` inside ``Annotated`` complete it.
"""

import enum
from typing import Annotated, Any, Generic, Literal, Optional, TypeVar, Union

from annotated_types import Ge
from pydantic import (
    AliasChoices,
    AliasPath,
    BaseModel,
    ConfigDict,
    Field,
    GetJsonSchemaHandler,
    RootModel,
    StringConstraints,
    TypeAdapter,
    computed_field,
    field_serializer,
)
from pydantic.json_schema import JsonSchemaMode, JsonSchemaValue
from pydantic_core import core_schema

from parity.case import Case
from parity.targets.pydanticschemafeatures import Cat, Dog, outcome

T = TypeVar("T")
Bounded = TypeVar("Bounded", bound=int)
Constrained = TypeVar("Constrained", int, str)


class Rec(BaseModel):
    """A record."""

    a: int = 1


RecBound = TypeVar("RecBound", bound=Rec)


# --------------------------------------------------------------------------------------
# Generic models
# --------------------------------------------------------------------------------------
class Base(BaseModel, Generic[T]):
    """A generic base."""

    item: T
    items: list[T] = []


BaseRec = Base[Rec]
BaseInt = Base[int]


class WithBound(BaseModel, Generic[Bounded]):
    b: Bounded


class WithConstraints(BaseModel, Generic[Constrained]):
    c: Constrained
    maybe: Optional[Constrained] = None


class WithModelBound(BaseModel, Generic[RecBound]):
    m: RecBound


class GenericHolder(BaseModel):
    p: Base[Rec]
    q: Base[int]
    r: Optional[Base[Rec]] = None


# --------------------------------------------------------------------------------------
# Root models, frozensets and containers without parameters
# --------------------------------------------------------------------------------------
class IntList(RootModel[list[int]]):
    """A list of ints."""


class FrozenRoot(RootModel[frozenset[int]]):
    root: frozenset[int] = Field(min_length=1)


class Frozen(BaseModel):
    # A frozenset built from a list at run time: the order of its items is not that of a
    # constant folded by the compiler.
    numbers: frozenset[int] = frozenset([5, 1, 100, 36])
    names: frozenset[str] = Field(frozenset(["b", "a"]), max_length=3)
    records: frozenset[int] = Field(default_factory=frozenset)


class Bare(BaseModel):
    bare_list: list  # type: ignore[type-arg]
    any_list: list[Any]
    bare_dict: dict  # type: ignore[type-arg]
    any_dict: dict[Any, Any]
    bare_set: set  # type: ignore[type-arg]
    any_set: set[Any]
    bare_frozenset: frozenset  # type: ignore[type-arg]
    any_frozenset: frozenset[Any]
    bare_tuple: tuple  # type: ignore[type-arg]
    any_tuple: tuple[Any, ...]


# --------------------------------------------------------------------------------------
# Aliases
# --------------------------------------------------------------------------------------
class Paths(BaseModel):
    path: int = Field(validation_alias=AliasPath("a", 0))
    one_key_path: int = Field(validation_alias=AliasPath("one"))
    path_then_name: int = Field(validation_alias=AliasChoices(AliasPath("b", 0), "c"))
    one_key_choice: int = Field(validation_alias=AliasChoices(AliasPath("d")))
    name: int = Field(validation_alias="n", serialization_alias="s")
    alias: int = Field(alias="al")
    choices: int = Field(validation_alias=AliasChoices("first", "second"))


class PathsByName(Paths):
    model_config = ConfigDict(validate_by_alias=False, validate_by_name=True)


class PathsByBoth(Paths):
    model_config = ConfigDict(validate_by_name=True)


# --------------------------------------------------------------------------------------
# Return types of field serializers and computed fields
# --------------------------------------------------------------------------------------
class Returns(BaseModel):
    x: int = 1
    y: float = 2.0
    z: int = 3

    @computed_field  # type: ignore[prop-decorator]
    @property
    def total(self) -> float:
        return self.x + self.y

    @field_serializer("x")
    def _x(self, value: int) -> str:
        return str(value)

    @field_serializer("y")
    def _y(self, value: float) -> Optional[Rec]:
        return None

    @field_serializer("total")
    def _total(self, value: float) -> list[int]:
        return [int(value)]


class ComputedFacts(BaseModel):
    x: int = 1

    @computed_field(  # type: ignore[prop-decorator]
        alias="doubled_alias",
        title="Doubled title",
        description="Twice x.",
        examples=[2, 4],
        deprecated=True,
    )
    @property
    def doubled(self) -> int:
        return 2 * self.x

    @computed_field(deprecated="Use x.")  # type: ignore[prop-decorator]
    @property
    def same(self) -> int:
        return self.x


# --------------------------------------------------------------------------------------
# A type of another package with a JSON Schema of its own
# --------------------------------------------------------------------------------------
class Celsius:
    """A temperature: a plain validator and serializer, and a JSON Schema per mode."""

    @classmethod
    def __get_pydantic_core_schema__(cls, source: Any, handler: Any) -> core_schema.CoreSchema:
        """Return the core schema: a plain validator with a plain serializer."""
        return core_schema.no_info_plain_validator_function(
            _validate,
            serialization=core_schema.plain_serializer_function_ser_schema(
                _serialize, info_arg=True
            ),
        )

    @classmethod
    def __get_pydantic_json_schema__(
        cls, schema: core_schema.CoreSchema, handler: GetJsonSchemaHandler
    ) -> JsonSchemaValue:
        """Return the JSON Schema of the mode, without calling the handler."""
        if handler.mode == "validation":
            return {"type": "number", "examples": [21.5]}
        return {"type": "string", "pattern": "^-?[0-9.]+ °C$"}


def _validate(value: Any) -> Any:
    """Return the value: the validator of ``Celsius``."""
    return value


def _serialize(value: Any, info: Any) -> Any:
    """Return the value: the serializer of ``Celsius``."""
    return value


class Thermo(BaseModel):
    t: Celsius
    maybe: Optional[Celsius] = None
    temps: list[Celsius] = []


# --------------------------------------------------------------------------------------
# IntEnum
# --------------------------------------------------------------------------------------
class Level(enum.IntEnum):
    """A level."""

    LOW = 1
    HIGH = 2


class Leveled(BaseModel):
    level: Level = Level.LOW
    levels: list[Level] = [Level.HIGH]


class LeveledValues(BaseModel):
    model_config = ConfigDict(use_enum_values=True)

    level: Level = Level.HIGH


# --------------------------------------------------------------------------------------
# A discriminator under another alias
# --------------------------------------------------------------------------------------
class TagA(BaseModel):
    kind: Literal["a"] = Field(validation_alias="k")
    x: int = 0


class TagB(BaseModel):
    kind: Literal["b"] = Field(validation_alias="k")
    y: int = 0


class Tagged(BaseModel):
    item: Union[TagA, TagB] = Field(discriminator="kind")


class TagC(BaseModel):
    kind: Literal["c"] = Field(alias="k")


class TagD(BaseModel):
    kind: Literal["d"] = Field(alias="k")


class TaggedAlias(BaseModel):
    item: Union[TagC, TagD] = Field(discriminator="kind")


# --------------------------------------------------------------------------------------
# Constraints that eos-pydantic once refused in a model
# --------------------------------------------------------------------------------------
class Lengths(BaseModel):
    blob: bytes = Field(b"ab", max_length=4)
    either: Union[str, list[int]] = Field("x", min_length=1)
    multiple: Union[int, float] = Field(4, multiple_of=2)
    counted: int = Field(3, max_length=2)


# --------------------------------------------------------------------------------------
# A Field(...) inside the Annotated of a field: merged into the field
# --------------------------------------------------------------------------------------
class AnnotatedField(BaseModel):
    pets: Annotated[Union[Cat, Dog], Field(discriminator="pet_type")]
    bounded: Annotated[int, Field(ge=1)] = Field(3, le=5)
    listed: list[Annotated[int, Field(ge=1)]] = []


MODELS: dict[str, type[BaseModel]] = {
    "Rec": Rec,
    "Base": Base,
    "Base[Rec]": BaseRec,
    "Base[int]": BaseInt,
    "WithBound": WithBound,
    "WithConstraints": WithConstraints,
    "WithModelBound": WithModelBound,
    "GenericHolder": GenericHolder,
    "IntList": IntList,
    "FrozenRoot": FrozenRoot,
    "Frozen": Frozen,
    "Bare": Bare,
    "Paths": Paths,
    "PathsByName": PathsByName,
    "PathsByBoth": PathsByBoth,
    "Returns": Returns,
    "ComputedFacts": ComputedFacts,
    "Thermo": Thermo,
    "Leveled": Leveled,
    "LeveledValues": LeveledValues,
    "TagA": TagA,
    "TagB": TagB,
    "Tagged": Tagged,
    "TagC": TagC,
    "TagD": TagD,
    "TaggedAlias": TaggedAlias,
    "Lengths": Lengths,
    "AnnotatedField": AnnotatedField,
}

ENUMS: dict[str, type[enum.Enum]] = {"Level": Level}

# Type adapters of the new declarations.
ADAPTERS: dict[str, Any] = {
    "typevar": T,
    "typevar_bound": Bounded,
    "typevar_constrained": Constrained,
    "typevar_model_bound": RecBound,
    "frozenset": frozenset[int],
    "frozenset_bounded": Annotated[frozenset[str], Field(min_length=1, max_length=2)],
    "bare_list": list,
    "bare_tuple": tuple,
    "int_enum": Level,
    "celsius": Celsius,
    "celsius_titled": Annotated[Celsius, Field(title="T")],
    "merged_bounds": Union[Annotated[float, Ge(1)], Annotated[float, Ge(1.0)]],
    "field_in_list": list[Annotated[int, Field(ge=1)]],
    "string_constraints": Annotated[str, StringConstraints(min_length=1, pattern="^a")],
    "discriminator_in_list": list[Annotated[Union[Cat, Dog], Field(discriminator="pet_type")]],
    "tagged_alias_union": Annotated[Union[TagA, TagB], Field(discriminator="kind")],
    "discriminator_frozenset": Annotated[Union[TagA, frozenset[int]], Field(discriminator="kind")],
    "refused_bound": list[Annotated[int, Field(gt=1.5)]],
    "refused_pattern": dict[str, Annotated[str, Field(pattern="(")]],
    "refused_inf_nan": Annotated[int, Field(allow_inf_nan=True)],
    "refused_pattern_field": Annotated[str, Field(pattern="(")],
}


def model_json_schema(model: str, mode: str, by_alias: Optional[bool]) -> dict[str, Any]:
    """``Model.model_json_schema(mode=mode, by_alias=by_alias)`` of a model of ``MODELS``."""
    return outcome(lambda: MODELS[model].model_json_schema(mode=mode, by_alias=by_alias))  # type: ignore[arg-type]


def type_adapter_json_schema(annotation: str, mode: JsonSchemaMode) -> dict[str, Any]:
    """``TypeAdapter(annotation).json_schema(mode=mode)`` of an annotation of ``ADAPTERS``."""
    return outcome(lambda: TypeAdapter(ADAPTERS[annotation]).json_schema(mode=mode))


def describe_classes() -> dict[str, dict[str, Optional[str]]]:
    """``__module__``, ``__qualname__`` and ``__doc__`` of the models and enums."""
    classes: dict[str, Any] = {**MODELS, **ENUMS}
    return {
        key: {"module": cls.__module__, "qualname": cls.__qualname__, "doc": cls.__doc__}
        for key, cls in classes.items()
    }


def record() -> list[Case]:
    """Record the cases of the declarations."""
    schemas = Case(
        "pydanticschema/declarations/model_json_schema",
        model_json_schema,
        "model_json_schema of each model in both modes; the alias models and the tagged "
        "unions also with by_alias True and False.",
    )
    for name in MODELS:
        for mode in ("validation", "serialization"):
            schemas.call(f"{name} {mode}", name, mode, None)
    for name in ("Paths", "PathsByName", "PathsByBoth", "ComputedFacts", "Tagged", "TaggedAlias"):
        for by_alias in (True, False):
            for mode in ("validation", "serialization"):
                schemas.call(f"{name} {mode} by_alias={by_alias}", name, mode, by_alias)

    adapters = Case(
        "pydanticschema/declarations/type_adapter_json_schema",
        type_adapter_json_schema,
        "TypeAdapter(...).json_schema of type variables, frozensets, bare containers, an "
        "IntEnum, a type with its own JSON Schema, metadata inside Annotated, a discriminator "
        "under another alias and declarations pydantic-core refuses.",
    )
    for name in ADAPTERS:
        for mode in ("validation", "serialization"):
            adapters.call(f"{name} {mode}", name, mode)

    described = Case(
        "pydanticschema/declarations/describe_classes",
        describe_classes,
        "__module__, __qualname__ and __doc__ of each class of the target.",
    )
    described.call("all")
    return [schemas, adapters, described]
