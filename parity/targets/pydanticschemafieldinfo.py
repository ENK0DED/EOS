"""Golden cases of pydantic 2.14.4's JSON Schema of a ``Field(...)`` inside ``Annotated``.

``rust/crates/eos-pydantic-schema`` replays these as it replays
``parity/targets/pydanticschemafeatures.py``, whose ``outcome`` records each result, in
validation and serialization mode. A ``Field(...)`` with a default, an alias, a title, a
description, examples, ``deprecated`` and ``json_schema_extra`` next to constraints: in the
top-level ``Annotated`` of a model field, where its attributes merge into the field's
(``FieldInfo._construct``); below it (an item of a list, a value of a dict, a member of an
``Optional`` or of a union, around a model), where pydantic applies its metadata, its
discriminator, its JSON Schema updates and its default (``_annotated_schema``); and in a
type adapter. Then union members whose metadata is one ``FieldInfo`` object, two equal
ones, one beside a bare constraint, one validator function twice or two functions of one
name, and two equal ``Discriminator`` objects: ``typing`` merges members that compare
equal, and a ``FieldInfo`` compares by identity. Last, two settings the same round of
eos-pydantic changed: a computed field of a private name (``repr`` false by default, in the
schema all the same) and ``populate_by_name`` not given, given ``False`` and ``True``.
"""

import types
import warnings
from typing import Annotated, Any, Optional, Union

from annotated_types import Ge
from pydantic import (
    AfterValidator,
    BaseModel,
    ConfigDict,
    Discriminator,
    Field,
    TypeAdapter,
    computed_field,
)
from pydantic.json_schema import JsonSchemaMode
from pydantic.warnings import UnsupportedFieldAttributeWarning

from parity.case import Case
from parity.targets.pydanticschemafeatures import Cat, Dog, outcome


def _full() -> Any:
    """Return a new ``Field(...)`` that sets a constraint and every attribute the schema shows."""
    return Field(
        ge=1,
        default=3,
        alias="X",
        title="T",
        description="D",
        examples=[1],
        json_schema_extra={"k": 1},
    )


def _same(value: Any) -> Any:
    """Return the value: an after validator."""
    return value


# A second function object of the same name and code as `_same`.
_same_twin = types.FunctionType(_same.__code__, globals(), "_same")


class Inner(BaseModel):
    """An inner model."""

    v: int


# pydantic warns that the default, alias and deprecated of a `Field(...)` below the top level
# of a field have no effect (`UnsupportedFieldAttributeWarning`, not a JSON Schema warning),
# while its default and deprecated still show in the schema.
with warnings.catch_warnings():
    warnings.simplefilter("ignore", UnsupportedFieldAttributeWarning)

    class Top(BaseModel):
        a: Annotated[int, _full()]
        b: Annotated[int, Field(title="A", ge=1, json_schema_extra={"e": 1})] = Field(
            description="B", le=5, json_schema_extra={"f": 2}
        )
        c: Annotated[int, Field(title="C1", examples=[0]), Field(description="C2", ge=0)]
        dep: Annotated[int, Field(deprecated="old", le=9)] = 1
        m: Annotated[Inner, Field(description="nested")]

    class Below(BaseModel):
        xs: list[Annotated[int, _full()]]
        d: dict[str, Annotated[int, _full()]]
        o: Optional[Annotated[int, _full()]] = None
        u: Union[Annotated[int, Field(title="I")], Annotated[str, Field(title="S")]]
        ms: list[Annotated[Inner, Field(description="nested", title="N")]]
        dep: list[Annotated[int, Field(deprecated="old")]] = []
        two: list[Annotated[int, Field(ge=1, title="W"), Field(le=3, description="W2")]]
        defaults: list[Annotated[int, Field(default=1), Field(default=2)]] = []


class PrivateComputed(BaseModel):
    x: int = 1

    @computed_field  # type: ignore[prop-decorator]
    @property
    def _y(self) -> int:
        """Return 2."""
        return 2


class ByNameUnset(BaseModel):
    x: int = Field(1, alias="X")


class ByNameFalse(BaseModel):
    model_config = ConfigDict(populate_by_name=False)

    x: int = Field(1, alias="X")


class ByNameTrue(BaseModel):
    model_config = ConfigDict(populate_by_name=True)

    x: int = Field(1, alias="X")


MODELS: dict[str, type[BaseModel]] = {
    "Top": Top,
    "Below": Below,
    "PrivateComputed": PrivateComputed,
    "ByNameUnset": ByNameUnset,
    "ByNameFalse": ByNameFalse,
    "ByNameTrue": ByNameTrue,
}

# One `FieldInfo` object used twice.
_shared = Field(ge=1)

# Type adapters of a `Field(...)` inside `Annotated`, and unions of `Annotated` members.
ADAPTERS: dict[str, Any] = {
    "top": Annotated[int, _full()],
    "listed": list[Annotated[int, _full()]],
    "model": Annotated[Inner, Field(description="nested", title="N")],
    "two": Annotated[int, Field(ge=1, title="A"), Field(description="B")],
    "default": Annotated[int, Field(default=3, title="A")],
    # As the port's type adapter of an annotation and a field: the annotation's `Field(...)`
    # with its default, then one of the field's attributes.
    "default_then_field": Annotated[int, Field(default=3, title="A"), Field(description="B")],
    "after_and_field": Annotated[int, AfterValidator(_same), Field(ge=1, title="A")],
    "union_one_object": Union[Annotated[float, _shared], Annotated[float, _shared]],
    "union_two_objects": Union[Annotated[float, Field(ge=1)], Annotated[float, Field(ge=1)]],
    "union_field_then_ge": Union[Annotated[float, Field(ge=1)], Annotated[float, Ge(1)]],
    "union_ge_then_field": Union[Annotated[float, Ge(1)], Annotated[float, Field(ge=1)]],
    "union_titled": Union[
        Annotated[float, Field(ge=1, title="a")], Annotated[float, Field(ge=1, title="b")]
    ],
    "union_one_object_titled": Union[
        Annotated[float, _shared],
        Annotated[float, _shared],
        Annotated[float, Field(ge=1, title="b")],
    ],
    "union_one_function": Union[
        Annotated[int, AfterValidator(_same)], Annotated[int, AfterValidator(_same)]
    ],
    "union_two_functions": Union[
        Annotated[int, AfterValidator(_same)], Annotated[int, AfterValidator(_same_twin)]
    ],
    "union_discriminators": Union[
        Annotated[Union[Cat, Dog], Discriminator("pet_type")],
        Annotated[Union[Cat, Dog], Discriminator("pet_type")],
    ],
}


def model_json_schema(model: str, mode: str) -> dict[str, Any]:
    """``Model.model_json_schema(mode=mode)`` of a model of ``MODELS``."""
    return outcome(lambda: MODELS[model].model_json_schema(mode=mode))  # type: ignore[arg-type]


def type_adapter_json_schema(annotation: str, mode: JsonSchemaMode) -> dict[str, Any]:
    """``TypeAdapter(annotation).json_schema(mode=mode)`` of an annotation of ``ADAPTERS``."""
    return outcome(lambda: TypeAdapter(ADAPTERS[annotation]).json_schema(mode=mode))


def union_members() -> dict[str, int]:
    """The number of members ``typing`` keeps of each union of ``ADAPTERS``."""
    return {
        name: len(annotation.__args__)
        for name, annotation in ADAPTERS.items()
        if name.startswith("union_")
    }


def record() -> list[Case]:
    """Record the cases of a ``Field(...)`` inside ``Annotated``."""
    schemas = Case(
        "pydanticschema/fieldinfo/model_json_schema",
        model_json_schema,
        "model_json_schema of each model in both modes.",
    )
    for name in MODELS:
        for mode in ("validation", "serialization"):
            schemas.call(f"{name} {mode}", name, mode)

    adapters = Case(
        "pydanticschema/fieldinfo/type_adapter_json_schema",
        type_adapter_json_schema,
        "TypeAdapter(...).json_schema of a Field(...) inside Annotated and of unions of "
        "Annotated members.",
    )
    for name in ADAPTERS:
        for mode in ("validation", "serialization"):
            adapters.call(f"{name} {mode}", name, mode)

    members = Case(
        "pydanticschema/fieldinfo/union_members",
        union_members,
        "The members typing keeps of each union of the type adapters.",
    )
    members.call("all")
    return [schemas, adapters, members]
