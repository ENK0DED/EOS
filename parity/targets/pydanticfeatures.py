"""Golden cases of pydantic 2.14.4 / pydantic-core 2.50.5, one small model per feature.

``rust/crates/eos-pydantic`` reproduces what EOS sees of its pydantic models: which inputs
are accepted and what they become, the errors of a refused input, and the dumps. Each model
below has one feature (a type, a constraint, a config key, a validator mode); the Rust test
declares the same models and replays every call.

Values are passed and returned in the tagged form of ``parity/pydanticcodec.py``. Every call
returns an outcome: for an accepted input the ``repr``, the sorted ``model_fields_set``, the
instance itself, ``model_dump()`` and ``model_dump_json()``; for a refused one the title, the
count, ``errors()``, ``str()`` and ``json()`` of the ``ValidationError``. Other exceptions are
recorded as raised.
"""

import datetime
import enum
import json
import math
import operator
import subprocess
import sys
import typing
from collections.abc import Callable
from pathlib import Path, PurePosixPath
from typing import Annotated, Any, ClassVar, Generic, Literal, Optional, TypeVar, Union

import annotated_types
from uuid import UUID

from pydantic import (
    AfterValidator,
    AwareDatetime,
    FutureDate,
    FutureDatetime,
    GetPydanticSchema,
    NaiveDatetime,
    PastDate,
    PastDatetime,
    BeforeValidator,
    AliasChoices,
    AliasPath,
    BaseModel,
    ConfigDict,
    Field,
    PlainValidator,
    PrivateAttr,
    PydanticUserError,
    RootModel,
    Strict,
    StrictBool,
    StringConstraints,
    TypeAdapter,
    ValidationError,
    ValidationInfo,
    ValidatorFunctionWrapHandler,
    WrapValidator,
    computed_field,
    create_model,
    field_serializer,
    field_validator,
    model_validator,
)

from pydantic_core import PydanticKnownError, core_schema, to_jsonable_python

from parity.case import Case
from parity.targets.pydanticmodels import _type_text, describe_class
from parity.pydanticcodec import (
    attempt,
    decode,
    encode,
    error_outcome,
    instance_outcome,
    register_ext,
)


# --------------------------------------------------------------------------------------
# Enums
# --------------------------------------------------------------------------------------
class Color(enum.StrEnum):
    """A ``StrEnum`` as most enums of EOS are."""

    RED = "red"
    GREEN = "green"


class Mode(str, enum.Enum):
    """A ``str, Enum`` as ``CurveInterpolation`` is."""

    AUTO = "auto"
    OFF = "off"


class Level(enum.Enum):
    """An enum without a mixed-in type."""

    LOW = 1
    HIGH = 2


class Priority(enum.IntEnum):
    """An ``IntEnum``."""

    LOW = 1
    HIGH = 2


class Rank(int, enum.Enum):
    """An ``int, Enum``."""

    LOW = 1
    HIGH = 2


class Extreme(enum.Enum):
    """An enum without a mixed-in type whose values are floats that are not finite."""

    INF = math.inf
    NAN = math.nan


ENUMS: dict[str, type[enum.Enum]] = {
    "Color": Color, "Mode": Mode, "Level": Level, "Priority": Priority, "Extreme": Extreme,
    "Rank": Rank,
}  # fmt: skip
# An enum of the functional API, without a docstring.
Bare = enum.Enum("Bare", {"A": 1})


# --------------------------------------------------------------------------------------
# Scalars, lax and strict
# --------------------------------------------------------------------------------------
class IntField(BaseModel):
    """``int``."""

    x: int


class IntStrict(BaseModel):
    """``int`` with ``Field(strict=True)``."""

    x: int = Field(strict=True)


class FloatField(BaseModel):
    """``float``."""

    x: float


class FloatStrict(BaseModel):
    """``float`` with ``Field(strict=True)``."""

    x: float = Field(strict=True)


class FloatFinite(BaseModel):
    """``float`` with ``Field(allow_inf_nan=False)``."""

    x: float = Field(allow_inf_nan=False)


class BoolField(BaseModel):
    """``bool``."""

    x: bool


class BoolStrict(BaseModel):
    """``StrictBool``."""

    x: StrictBool


class StrField(BaseModel):
    """``str``."""

    x: str


class StrStrict(BaseModel):
    """``str`` with ``Field(strict=True)``."""

    x: str = Field(strict=True)


class BytesField(BaseModel):
    """``bytes``."""

    x: bytes


class NoneField(BaseModel):
    """``None``."""

    x: None


class AnyField(BaseModel):
    """``Any``."""

    x: Any


class OptionalInt(BaseModel):
    """``Optional[int]``."""

    x: Optional[int]


class UuidField(BaseModel):
    """``UUID``."""

    x: UUID


class PathField(BaseModel):
    """``pathlib.Path``."""

    x: Path


# --------------------------------------------------------------------------------------
# Constraints
# --------------------------------------------------------------------------------------
class IntBounds(BaseModel):
    """``int`` with every bound and ``multiple_of``."""

    ge: int = Field(default=0, ge=0)
    gt: int = Field(default=1, gt=0)
    le: int = Field(default=0, le=10)
    lt: int = Field(default=0, lt=10)
    multiple: int = Field(default=0, multiple_of=900)
    float_bound: int = Field(default=0, ge=0.0, le=1e3)


class FloatBounds(BaseModel):
    """``float`` with every bound, int and float bounds, ``multiple_of``."""

    ge: float = Field(default=0.0, ge=0)
    gt: float = Field(default=1.0, gt=0.0)
    le: float = Field(default=0.0, le=100.0)
    lt: float = Field(default=0.0, lt=1)
    multiple: float = Field(default=0.0, multiple_of=0.5)
    finite_ge: float = Field(default=0.0, ge=-1.5, allow_inf_nan=False, strict=True)


class StrConstraints(BaseModel):
    """``str`` with lengths, a pattern and ``StringConstraints``."""

    short: str = Field(default="a", min_length=1, max_length=3)
    hexcolor: Annotated[str, StringConstraints(pattern=r"^#[0-9A-Fa-f]{6}$")] = "#000000"
    sha: Optional[str] = Field(default=None, pattern=r"^[a-f0-9]{4}$")
    stripped: Annotated[
        str, StringConstraints(strip_whitespace=True, min_length=1, max_length=5)
    ] = "x"
    ident: Annotated[str, StringConstraints(strict=True, min_length=1)] = "id"


class ListBounds(BaseModel):
    """``list`` with ``min_length`` and ``max_length``."""

    items: list[int] = Field(default_factory=lambda: [1], min_length=1, max_length=3)


class SetDictBounds(BaseModel):
    """``set`` and ``dict`` with ``min_length`` and ``max_length``: counted after deduplication."""

    numbers: set[int] = Field(default_factory=lambda: {1}, min_length=1, max_length=2)
    mapping: dict[str, int] = Field(default_factory=dict, max_length=2)


# --------------------------------------------------------------------------------------
# Literal and Enum
# --------------------------------------------------------------------------------------
class LiteralStr(BaseModel):
    """``Literal`` of strings."""

    x: Literal["a", "b"]


class LiteralMixed(BaseModel):
    """``Literal`` of an int, a bool and a string."""

    x: Literal[1, True, "1"]


class LiteralInt(BaseModel):
    """``Literal`` of ints, as ``HouseholdInput.polarity``."""

    x: Literal[-1, 1] = 1


class EnumFields(BaseModel):
    """A ``StrEnum``, a ``str, Enum`` and a plain enum."""

    color: Color = Color.RED
    mode: Mode = Mode.AUTO
    level: Level = Level.LOW


class EnumValues(BaseModel):
    """The same fields with ``use_enum_values=True`` (the config of ``PydanticBaseModel``)."""

    model_config = ConfigDict(use_enum_values=True)

    color: Color = Color.RED
    mode: Mode = Mode.AUTO
    level: Level = Level.LOW


# --------------------------------------------------------------------------------------
# Unions
# --------------------------------------------------------------------------------------
class Cat(BaseModel):
    """A member of the unions below."""

    kind: Literal["cat"] = "cat"
    lives: int = 9


class Dog(BaseModel):
    """A member of the unions below."""

    kind: Literal["dog"] = "dog"
    name: str = "rex"


class UnionScalars(BaseModel):
    """Smart unions of scalars in both orders."""

    int_str: Union[int, str] = 0
    str_int: Union[str, int] = 0
    float_int: Union[float, int] = 0.0
    int_float: Union[int, float] = 0
    bool_int: Union[bool, int] = False
    none_mixed: Union[int, str, None] = None


class UnionModels(BaseModel):
    """A smart union of models and one of containers."""

    pet: Union[Cat, Dog] = Field(default_factory=Cat)
    shape: Union[list[int], dict[str, int]] = Field(default_factory=list)


Pet = Annotated[Union[Cat, Dog], Field(discriminator="kind")]


class TaggedItems(BaseModel):
    """A discriminator on the items of a list, the values of a dict and inside ``Optional``."""

    items: list[Pet] = Field(default_factory=list)
    by_key: dict[str, Pet] = Field(default_factory=dict)
    maybe: Optional[Pet] = None


class ScoreA(BaseModel):
    """A member of the nested unions of :class:`ScoredUnions`."""

    kind: Literal["a"] = "a"
    n: int


class ScoreB(BaseModel):
    """The other member: a float and a flag."""

    kind: Literal["b"] = "b"
    n: float
    flag: bool = False


class ScoreFirst(BaseModel):
    """A model whose second field is itself a union."""

    a: ScoreA
    b: Union[ScoreA, ScoreB]


class ScoreOther(BaseModel):
    """A model that takes the same input with ``Any`` and one field more."""

    a: ScoreA
    b: Any
    c: int = 0


class ScoredUnions(BaseModel):
    """Unions whose members hold unions: the scores of the members pass outwards."""

    pair: Union[ScoreFirst, ScoreOther, None] = None
    lists: Union[list[Union[int, str]], list[float], None] = None
    path_or_str: Union[Path, str, None] = None


class Tagged(BaseModel):
    """A union with a ``discriminator``, as ``EnergyManagementPlan.instructions``."""

    pet: Annotated[Union[Cat, Dog], Field(discriminator="kind")]


# --------------------------------------------------------------------------------------
# Containers, nested models, RootModel
# --------------------------------------------------------------------------------------
class Containers(BaseModel):
    """``list``, ``tuple`` both ways, ``set`` and ``dict``."""

    items: list[int] = Field(default_factory=list)
    variadic: tuple[float, ...] = ()
    pair: tuple[int, str] = (0, "")
    numbers: set[int] = Field(default_factory=set)
    mapping: dict[str, int] = Field(default_factory=dict)
    by_int: dict[int, float] = Field(default_factory=dict)


class AnyContainers(BaseModel):
    """``set``, ``list`` and ``tuple`` of ``Any``."""

    anyset: set[Any] = Field(default_factory=set)
    anylist: list[Any] = Field(default_factory=list)
    anytuple: tuple[Any, ...] = ()


class BareContainers(BaseModel):
    """``frozenset[int]``, a bounded frozenset, and containers without parameters."""

    frozen: frozenset[int] = frozenset()
    bounded: frozenset[int] = Field(frozenset({1}), min_length=1, max_length=2)
    floats: frozenset[float] = frozenset()
    bare_frozenset: frozenset = frozenset()
    bare_set: set = Field(default_factory=set)
    bare_list: list = Field(default_factory=list)
    bare_dict: dict = Field(default_factory=dict)
    bare_tuple: tuple = ()
    maybe: Optional[frozenset[int]] = None


def _passed(value: Any) -> Any:
    """Return ``value``: a before validator that hands the input on as a Python object."""
    return value


class EnumKinds(BaseModel):
    """An enum of each kind, and one behind a before validator."""

    plain: Optional[Level] = None
    str_mixin: Optional[Mode] = None
    str_enum: Optional[Color] = None
    int_enum: Optional[Priority] = None
    passed: Annotated[Optional[Color], BeforeValidator(_passed)] = None
    passed_path: Annotated[Optional[Path], BeforeValidator(_passed)] = None
    passed_uuid: Annotated[Optional[UUID], BeforeValidator(_passed)] = None


class BeforeModelEnum(BaseModel):
    """A plain enum below a before model validator that hands on a new dict."""

    level: Level

    @model_validator(mode="before")
    @classmethod
    def copy_input(cls, data: Any) -> Any:
        """Return a copy of a dict input."""
        return dict(data) if isinstance(data, dict) else data


class Inner(BaseModel):
    """A nested model."""

    a: int
    b: str = "b"


class Outer(BaseModel):
    """A model with nested models, also in a list and optional."""

    inner: Inner
    many: list[Inner] = Field(default_factory=list)
    maybe: Optional[Inner] = None


class Numbers(RootModel[list[int]]):
    """A ``RootModel``."""


class Series(RootModel[dict[str, Union[str, list[Union[float, int, str, None]]]]]):
    """A dict ``RootModel`` with a root validator: ``PydanticDateTimeData``."""

    @field_validator("root", mode="after")
    @classmethod
    def same_lengths(cls, value: dict[str, Any]) -> dict[str, Any]:
        """Refuse lists of different lengths."""
        lengths = {len(item) for item in value.values() if isinstance(item, list)}
        if len(lengths) > 1:
            raise ValueError("All lists in the dictionary must have the same length.")
        return value


class HasRoot(BaseModel):
    """A field holding a ``RootModel``."""

    numbers: Numbers = Field(default_factory=lambda: Numbers([1]))


# --------------------------------------------------------------------------------------
# Fields: defaults, aliases, exclude, frozen
# --------------------------------------------------------------------------------------
class Defaults(BaseModel):
    """Required fields, defaults, factories and a validated default."""

    required: int
    plain: int = 5
    none: Optional[str] = None
    factory: list[int] = Field(default_factory=lambda: [1, 2])
    checked: int = Field(default="7", validate_default=True)


class Aliases(BaseModel):
    """``alias``, ``validation_alias``, ``AliasChoices`` and ``serialization_alias``."""

    from_: int = Field(default=0, alias="from")
    target: int = Field(default=0, validation_alias="to", serialization_alias="destination")
    choice: float = Field(default=0.0, validation_alias=AliasChoices("pv_wh", "pv_forecast_wh"))


class AliasesByName(BaseModel):
    """The same fields with ``populate_by_name=True``."""

    model_config = ConfigDict(populate_by_name=True)

    from_: int = Field(default=0, alias="from")
    target: int = Field(default=0, validation_alias="to", serialization_alias="destination")
    choice: float = Field(default=0.0, validation_alias=AliasChoices("pv_wh", "pv_forecast_wh"))


class AliasesForbid(BaseModel):
    """The same fields with ``extra="forbid"``: a key that loses to a better alias is extra."""

    model_config = ConfigDict(extra="forbid")

    from_: int = Field(default=0, alias="from")
    target: int = Field(default=0, validation_alias="to", serialization_alias="destination")
    choice: float = Field(default=0.0, validation_alias=AliasChoices("pv_wh", "pv_forecast_wh"))


class AliasesAllow(BaseModel):
    """The same fields with ``extra="allow"`` and ``populate_by_name=True``."""

    model_config = ConfigDict(extra="allow", populate_by_name=True)

    from_: int = Field(default=0, alias="from")
    target: int = Field(default=0, validation_alias="to", serialization_alias="destination")
    choice: float = Field(default=0.0, validation_alias=AliasChoices("pv_wh", "pv_forecast_wh"))


class AliasForms(BaseModel):
    """Each form of ``validation_alias``: a str, ``AliasChoices`` of one name, ``AliasPath``.

    Also choices of names and paths; ``extra="forbid"`` shows which keys the fields used.
    """

    model_config = ConfigDict(extra="forbid")

    plain: int = Field(0, alias="p")
    named: int = Field(0, validation_alias="n")
    one: int = Field(0, validation_alias=AliasChoices("o"))
    path: int = Field(0, validation_alias=AliasPath("a", 1))
    mixed: int = Field(
        0, validation_alias=AliasChoices(AliasPath("b", "c"), "m", AliasPath("d", -1, "e"))
    )
    required: int = Field(validation_alias=AliasPath("r", 0))


class DeepAlias(BaseModel):
    """An ``AliasPath`` of 1,000 items, the longest the port declares.

    At 10,000 items CPython overflows its stack (exit 139) while the class is defined.
    """

    v: int = Field(validation_alias=AliasPath("x", *([0] * 999)))


class AliasFormsAllow(AliasForms):
    """``AliasForms`` with ``extra="allow"``."""

    model_config = ConfigDict(extra="allow")


class AliasFormsByName(AliasForms):
    """``AliasForms`` with ``populate_by_name=True``."""

    model_config = ConfigDict(populate_by_name=True)


class ValidateByName(BaseModel):
    """``validate_by_name=True`` and ``validate_by_alias=False``: names only."""

    model_config = ConfigDict(validate_by_name=True, validate_by_alias=False)

    x: int = Field(alias="xa")
    y: int = Field(0, validation_alias=AliasChoices("y1", AliasPath("yp", 0)))


class ValidateByBoth(BaseModel):
    """``validate_by_name=True``: aliases, then names."""

    model_config = ConfigDict(validate_by_name=True)

    x: int = Field(alias="xa")
    y: int = Field(0, validation_alias=AliasChoices("y1", AliasPath("yp", 0)))


class ValidateAliasOff(BaseModel):
    """``validate_by_alias=False`` alone, which turns validation by name on."""

    model_config = ConfigDict(validate_by_alias=False)

    x: int = Field(alias="xa")
    y: int = Field(0, validation_alias=AliasChoices("y1", AliasPath("yp", 0)))


class PopulateAliasOff(BaseModel):
    """``populate_by_name=True`` with ``validate_by_alias=False``, which it overrides."""

    model_config = ConfigDict(populate_by_name=True, validate_by_alias=False)

    x: int = Field(alias="xa")
    y: int = Field(0, validation_alias=AliasChoices("y1", AliasPath("yp", 0)))


class ByNameHolder(BaseModel):
    """A model field: the keywords ``by_alias`` and ``by_name`` of a call reach it."""

    inner: Optional[ValidateByBoth] = None


class Excluded(BaseModel):
    """A field with ``exclude=True`` and a frozen field."""

    model_config = ConfigDict(validate_assignment=True)

    shown: int = 1
    hidden: bool = Field(default=False, exclude=True)
    fixed: str = Field(default="f", frozen=True)


# --------------------------------------------------------------------------------------
# Model config
# --------------------------------------------------------------------------------------
class ExtraForbid(BaseModel):
    """``extra="forbid"``."""

    model_config = ConfigDict(extra="forbid")

    a: int = 0
    b: str = ""


class ExtraIgnore(BaseModel):
    """``extra="ignore"`` (the default, set explicitly)."""

    model_config = ConfigDict(extra="ignore")

    a: int = 0
    b: str = ""


class ExtraAllow(BaseModel):
    """``extra="allow"``."""

    model_config = ConfigDict(extra="allow")

    a: int = 0
    b: str = ""


class Frozen(BaseModel):
    """``frozen=True``."""

    model_config = ConfigDict(frozen=True)

    a: int = 0


class PrivateComputed(BaseModel):
    """A computed property with a private name: no repr, and no setter for ``setattr``."""

    n: int = 1

    @computed_field  # type: ignore[prop-decorator]
    @property
    def _y(self) -> int:
        """Return 1."""
        return 1


class ClassVars(BaseModel):
    """Class variables: assignment on an instance raises ``AttributeError`` before the rest."""

    model_config = ConfigDict(validate_assignment=True)

    config: ClassVar[str] = "settings"
    _hidden: ClassVar[int] = 1
    n: int = 0


class ClassVarsFrozen(BaseModel):
    """A class variable of a frozen model: its ``AttributeError`` comes before the frozen error."""

    model_config = ConfigDict(frozen=True)

    config: ClassVar[str] = "settings"
    n: int = 0


class ClassVarsChild(ClassVars):
    """A subclass: the class variables of the base are its own."""

    m: int = 0


class AssignComputed(BaseModel):
    """A read-only computed property, ``validate_assignment`` and a before model validator."""

    model_config = ConfigDict(validate_assignment=True)

    n: int = 1

    @model_validator(mode="before")
    @classmethod
    def refuse_strings(cls, data: Any) -> Any:
        """Refuse a str (assignment hands the model's dict with the new value)."""
        if isinstance(data, dict) and any(isinstance(value, str) for value in data.values()):
            raise ValueError("no strings")
        return data

    @computed_field  # type: ignore[prop-decorator]
    @property
    def doubled(self) -> int:
        """Twice ``n``."""
        return self.n * 2


class FrozenComputed(BaseModel):
    """A read-only computed property of a frozen model."""

    model_config = ConfigDict(frozen=True)

    n: int = 1

    @computed_field  # type: ignore[prop-decorator]
    @property
    def doubled(self) -> int:
        """Twice ``n``."""
        return self.n * 2


class ExtraNested(BaseModel):
    """``extra="forbid"`` around a nested model that forbids as well."""

    model_config = ConfigDict(extra="forbid")

    inner: ExtraForbid = Field(default_factory=ExtraForbid)


def _not_any(value: Any) -> bool:
    """Return ``not value``."""
    return not value


class ExcludedIf(BaseModel):
    """``exclude_if`` as EOS declares it, and a predicate that raises for 0."""

    threshold: Annotated[Optional[float], Field(ge=0, exclude_if=lambda value: value is None)] = (
        None
    )
    missing: dict[str, list[int]] = Field(default_factory=dict, exclude_if=_not_any)
    ratio: int = Field(default=1, exclude_if=lambda value: 1 / value > 1)
    raw: bytes = b""

    @computed_field  # type: ignore[prop-decorator]
    @property
    def count(self) -> int:
        """The number of missing keys."""
        return len(self.missing)


class ExcludedIfLate(BaseModel):
    """A predicate that raises after a field whose JSON dump fails."""

    raw: bytes = b""
    ratio: int = Field(default=1, exclude_if=lambda value: 1 / value > 1)


class Raising(BaseModel):
    """A computed field and a field serializer that raise."""

    n: int = 1
    tag: str = ""

    @computed_field  # type: ignore[prop-decorator]
    @property
    def inverse(self) -> float:
        """``1 / n``."""
        return 1 / self.n

    @field_serializer("tag")
    def check_tag(self, tag: str) -> str:
        """Refuse the tag ``bad``."""
        if tag == "bad":
            raise TypeError("bad tag")
        return tag


class ReprOrder(BaseModel):
    """A computed field that raises for a value of ``x``: ``repr`` fetches it first."""

    x: Any = None

    @computed_field  # type: ignore[prop-decorator]
    @property
    def boom(self) -> int:
        """Raise ``ValueError("outer")`` unless ``x`` is ``None``."""
        if self.x is not None:
            raise ValueError("outer")
        return 0


class NeedsField(BaseModel):
    """A computed field that reads a required field."""

    required: int

    @computed_field  # type: ignore[prop-decorator]
    @property
    def doubled(self) -> int:
        """Twice ``required``."""
        return self.required * 2


class TupleSet(BaseModel):
    """A typed set of tuples: the set passes ``include`` and ``exclude`` on to its items."""

    x: set[tuple[int, int]] = Field(default_factory=set)


class Assigned(BaseModel):
    """``validate_assignment=True`` with a model validator that runs again."""

    model_config = ConfigDict(validate_assignment=True, extra="forbid")

    low: int = 0
    high: int = 10

    @model_validator(mode="after")
    def ordered(self) -> "Assigned":
        """Refuse ``low > high``."""
        if self.low > self.high:
            raise ValueError(f"low {self.low} above high {self.high}")
        return self


class GrowAfter(BaseModel):
    """A model validator after that changes ``self``: on assignment the change stays."""

    model_config = ConfigDict(validate_assignment=True)

    xs: list[int] = Field(default_factory=list)

    @model_validator(mode="after")
    def grow(self) -> "GrowAfter":
        """Append 2 to one item; append 8 to a leading 7, then refuse it."""
        if len(self.xs) == 1:
            self.xs.append(2)
        if self.xs and self.xs[0] == 7:
            self.xs.append(8)
            raise ValueError("seven")
        return self


class SelfAfterNan(BaseModel):
    """An after validator that returns ``self``, inside one that counts in ``z`` in place.

    Assigning a NaN keeps ``self`` the target: the count reaches the target.
    """

    model_config = ConfigDict(validate_assignment=True)

    n: float = 0.0
    z: int = 0

    @model_validator(mode="after")
    def keep(self) -> "SelfAfterNan":
        """Return ``self``."""
        return self

    @model_validator(mode="after")
    def count(self) -> "SelfAfterNan":
        """Add 1 to ``z`` in ``__dict__`` and return ``self``."""
        self.__dict__["z"] = self.z + 1
        return self


class ReturnsOther(BaseModel):
    """A model validator after that returns another instance: assignment discards it."""

    model_config = ConfigDict(validate_assignment=True)

    n: int = 0

    @model_validator(mode="after")
    def other(self) -> "ReturnsOther":
        """Return a copy with ``n=99`` for ``n=5``."""
        return self.model_copy(update={"n": 99}) if self.n == 5 else self


class Chained(BaseModel):
    """Two model validators after: the second sees what the first returned, also on assignment."""

    model_config = ConfigDict(validate_assignment=True)

    n: int = 0

    @model_validator(mode="after")
    def other(self) -> "Chained":
        """Return a copy with ``n=99`` for ``n=5``."""
        return self.model_copy(update={"n": 99}) if self.n == 5 else self

    @model_validator(mode="after")
    def refuse(self) -> "Chained":
        """Refuse ``n=99``."""
        if self.n == 99:
            raise ValueError("ninety nine")
        return self


class OtherThenMark(BaseModel):
    """An after validator that returns a copy, then one that changes what it gets.

    Without ``validate_assignment``: the core entry validates the assignment, and the second
    validator's ``self.m += 1`` is a plain ``setattr``.
    """

    n: int = 0
    m: int = 0

    @model_validator(mode="after")
    def other(self) -> "OtherThenMark":
        """Return a copy with ``n=98`` for ``n=4`` and ``n=99`` for ``n=5``."""
        if self.n in (4, 5):
            return self.model_copy(update={"n": self.n + 94})
        return self

    @model_validator(mode="after")
    def mark(self) -> "OtherThenMark":
        """Add 1 to ``m``; refuse ``n=99`` afterwards."""
        self.m += 1
        if self.n == 99:
            raise ValueError("marked")
        return self


class WrapCopy(BaseModel):
    """A model validator wrap whose handler gets a copy on assignment: the original stays."""

    model_config = ConfigDict(validate_assignment=True)

    n: int = 0

    @model_validator(mode="wrap")
    @classmethod
    def around(cls, data: Any, handler: Any) -> Any:
        """Hand a copy of an instance (assignment) to the handler, a dict as it is."""
        return handler(data.model_copy() if isinstance(data, cls) else data)


class FailWrap(BaseModel):
    """A model validator wrap that raises after its handler changed the instance."""

    model_config = ConfigDict(validate_assignment=True)

    n: int = 0

    @model_validator(mode="wrap")
    @classmethod
    def around(cls, data: Any, handler: Any) -> Any:
        """Call the handler; on assignment raise ``ValueError("after")`` then."""
        result = handler(data)
        if isinstance(data, cls):
            raise ValueError("after")
        return result


class WrapAssign(BaseModel):
    """A model validator wrap: on assignment the handler's change stays, the result is discarded."""

    model_config = ConfigDict(validate_assignment=True)

    n: int = 0

    @model_validator(mode="wrap")
    @classmethod
    def around(cls, data: Any, handler: Any) -> Any:
        """Validate a dict; for an instance (assignment) call the handler and return None."""
        if isinstance(data, cls):
            handler(data)
            return None
        return handler(data)


class ValidatedUnion(BaseModel):
    """A union of models with model validators: they are part of the location of an error."""

    member: Union[OtherThenMark, WrapAssign, AssignComputed]


class Privates(BaseModel):
    """A declared private attribute; assignment with validation and extra allowed."""

    model_config = ConfigDict(validate_assignment=True, extra="allow")

    x: int = 1
    _cache: int = PrivateAttr(default=0)


def _no_random_source() -> int:
    """Raise the ``OSError`` of ``os.urandom`` without a random source."""
    raise OSError("no random source")


class FactoryRaises(BaseModel):
    """A default factory that raises: on validation, construction and ``exclude_defaults``."""

    x: int = Field(default_factory=_no_random_source)


class SerializedDefaults(BaseModel):
    """Field serializers on fields with defaults, as EOS's ``TimeWindow.duration``.

    pydantic sets a field serializer as the ``serialization`` of the ``with_default`` schema,
    so the field's serializer is the function serializer, whose ``get_default`` is ``None``:
    ``exclude_defaults`` keeps the field and does not call its factory. ``plain`` has no
    serializer and is left out.
    """

    start: str = "08:00"
    duration: int = 0
    late: int = Field(default_factory=_no_random_source)
    plain: int = 0
    nothing: Optional[int] = Field(default=None, alias="Nothing")

    @field_serializer("duration")
    def duration_text(self, value: int) -> str:
        """Dump the seconds as an ISO duration."""
        return f"PT{value}S"

    @field_serializer("late")
    def late_text(self, value: int) -> str:
        """Dump the value as a string."""
        return str(value)

    @field_serializer("nothing")
    def keep_nothing(self, value: Optional[int]) -> Optional[int]:
        """Return the value."""
        return value


class PrivateRaises(BaseModel):
    """A private attribute whose factory raises (``init_private_attributes``)."""

    n: int = 0
    _token: int = PrivateAttr(default_factory=_no_random_source)


class PrivatesFrozen(BaseModel):
    """The same, frozen and with extra forbidden: underscore names pass both checks."""

    model_config = ConfigDict(validate_assignment=True, extra="forbid", frozen=True)

    x: int = 1
    _cache: int = PrivateAttr(default=0)


def _five() -> int:
    """Return 5: a private attribute's factory."""
    return 5


def _two() -> int:
    """Return 2: a private attribute's factory."""
    return 2


def _private_value_error() -> int:
    """Raise ``ValueError``: a private attribute's factory."""
    raise ValueError("private")


def _private_assertion_error() -> int:
    """Raise ``AssertionError``: a private attribute's factory."""
    raise AssertionError("private")


class RootBefore(RootModel[int]):
    """A ``RootModel`` with a before model validator."""

    @model_validator(mode="before")
    @classmethod
    def nine(cls, data: Any) -> Any:
        """Turn 1 into 9."""
        return 9 if data == 1 else data


class RootRepr(RootModel[int]):
    """A ``RootModel`` whose root has ``repr=False`` and a computed field."""

    root: int = Field(repr=False)

    @computed_field  # type: ignore[prop-decorator]
    @property
    def extra(self) -> int:
        """Return 5."""
        return 5


class RootPrivate(RootModel[int]):
    """A ``RootModel`` with a private attribute's factory."""

    _x: int = PrivateAttr(default_factory=_five)


class RootPrivateRaises(RootModel[int]):
    """A ``RootModel`` whose private attribute's factory raises ``ValueError``."""

    _x: int = PrivateAttr(default_factory=_private_value_error)


class PrivateValueError(BaseModel):
    """A private attribute's factory that raises ``ValueError``."""

    n: int = 0
    _token: int = PrivateAttr(default_factory=_private_value_error)


class PrivateAssertionError(BaseModel):
    """A private attribute's factory that raises ``AssertionError``."""

    n: int = 0
    _token: int = PrivateAttr(default_factory=_private_assertion_error)


class PrivateOverride(BaseModel):
    """A private attribute with a factory, extra allowed: ``model_construct`` may name it."""

    model_config = ConfigDict(extra="allow")

    x: int = 1
    _id: int = PrivateAttr(default_factory=_two)


class ConfigDefaults(BaseModel):
    """``validate_default=True``, ``allow_inf_nan=False`` and ``arbitrary_types_allowed``."""

    model_config = ConfigDict(
        validate_default=True, allow_inf_nan=False, arbitrary_types_allowed=True
    )

    a: int = "3"  # type: ignore[assignment]
    b: float = 1.0


# --------------------------------------------------------------------------------------
# Validators
# --------------------------------------------------------------------------------------
def _not_blank(value: str) -> str:
    """``AfterValidator`` of ``thermalmodels.py:_require_nonblank``."""
    if not value.strip():
        raise ValueError("must not be blank")
    return value


class FieldValidators(BaseModel):
    """``@field_validator`` in the modes before, after, wrap and plain, and ``AfterValidator``."""

    before: int = 0
    after: int = 0
    wrap: int = 0
    plain: int = 0
    pair_a: str = "a"
    pair_b: str = "b"
    annotated: Annotated[
        str, StringConstraints(strict=True, min_length=1), AfterValidator(_not_blank)
    ] = "x"

    @field_validator("before", mode="before")
    @classmethod
    def strip_text(cls, value: Any) -> Any:
        """Strip a string and map ``"none"`` to ``0``."""
        if isinstance(value, str):
            value = value.strip()
            if value == "none":
                return 0
        return value

    @field_validator("after")
    @classmethod
    def positive(cls, value: int) -> int:
        """Refuse negatives (``ValueError``), 13 (``AssertionError``), and double the rest."""
        if value < 0:
            raise ValueError("must not be negative")
        if value == 13:
            raise AssertionError("13 is unlucky")
        return value * 2

    @field_validator("after")
    @classmethod
    def below_limit(cls, value: int) -> int:
        """Runs after ``positive``: refuse more than 100."""
        if value > 100:
            raise ValueError(f"{value} is above 100")
        return value

    @field_validator("wrap", mode="wrap")
    @classmethod
    def fallback(cls, value: Any, handler: ValidatorFunctionWrapHandler) -> int:
        """Return -1 where the inner validation fails on a string, re-raise otherwise."""
        try:
            return handler(value)
        except ValidationError:
            if isinstance(value, str):
                return -1
            raise

    @field_validator("plain", mode="plain")
    @classmethod
    def length(cls, value: Any) -> int:
        """Return the length of a string, the value itself for an int, refuse the rest."""
        if isinstance(value, str):
            return len(value)
        if type(value) is int:
            return value
        raise ValueError("expected a string or an int")

    @field_validator("pair_a", "pair_b")
    @classmethod
    def not_empty(cls, value: str, info: ValidationInfo) -> str:
        """Refuse an empty string, naming the field."""
        if value == "":
            raise ValueError(f"{info.field_name} must not be empty")
        return value


class StarValidator(BaseModel):
    """``@field_validator("*")`` as ``ThermalDistributionMeasurementBindings``."""

    a: str = "a"
    b: str = "b"

    @field_validator("*")
    @classmethod
    def nonblank(cls, value: str) -> str:
        """Refuse blank strings."""
        if not value.strip():
            raise ValueError("blank")
        return value


class ModelValidators(BaseModel):
    """``@model_validator`` before, after and wrap, two of each kind of order."""

    a: int = 0
    b: int = 0

    @model_validator(mode="before")
    @classmethod
    def from_list(cls, data: Any) -> Any:
        """Accept ``[a, b]``."""
        if isinstance(data, list) and len(data) == 2:
            return {"a": data[0], "b": data[1]}
        return data

    @model_validator(mode="before")
    @classmethod
    def from_text(cls, data: Any) -> Any:
        """Accept ``"a,b"``; runs before ``from_list``."""
        if isinstance(data, str):
            return data.split(",")
        return data

    @model_validator(mode="after")
    def sum_small(self) -> "ModelValidators":
        """Refuse ``a + b > 10``."""
        if self.a + self.b > 10:
            raise ValueError("sum above 10")
        return self

    @model_validator(mode="wrap")
    @classmethod
    def catch(cls, data: Any, handler: Any) -> "ModelValidators":
        """Turn the input ``"zero"`` into a model of zeros."""
        if data == "zero":
            return handler({"a": 0, "b": 0})
        return handler(data)

    @model_validator(mode="after")
    def b_not_negative(self) -> "ModelValidators":
        """Runs after ``sum_small`` and ``catch``."""
        if self.b < 0:
            raise AssertionError("b is negative")
        return self


# --------------------------------------------------------------------------------------
# Serialization
# --------------------------------------------------------------------------------------
class Computed(BaseModel):
    """``@computed_field`` and ``@field_serializer``."""

    width: float = 2.0
    height: float = 3.0
    tags: list[str] = Field(default_factory=list)

    @computed_field  # type: ignore[prop-decorator]
    @property
    def area(self) -> float:
        """Width times height."""
        return self.width * self.height

    @computed_field(description="The number of tags.")  # type: ignore[prop-decorator]
    @property
    def tag_count(self) -> int:
        """The number of tags."""
        return len(self.tags)

    @field_serializer("tags")
    def join_tags(self, tags: list[str]) -> str:
        """Dump the tags as one string."""
        return ",".join(tags)


class ComputedInfo(BaseModel):
    """Computed fields with an alias, a title, examples, a deprecation and ``repr=False``."""

    x: int = 2

    @computed_field(  # type: ignore[prop-decorator]
        alias="Doubled",
        title="Twice",
        description="Two times x.",
        examples=[4],
        deprecated="use x",
        json_schema_extra={"unit": "x"},
        repr=False,
    )
    @property
    def doubled(self) -> int:
        """Two times ``x``, under an alias."""
        return 2 * self.x

    @computed_field(deprecated=True)  # type: ignore[prop-decorator]
    @property
    def tripled(self) -> int:
        """Three times ``x``."""
        return 3 * self.x


class SerializerReturns(BaseModel):
    """Field serializers that return their value, with different return annotations.

    The annotation decides the serializer of the returned value: ``float`` keeps NaN and
    infinity in ``model_dump(mode="json")``, none and ``Any`` infer the type and write
    ``None``; a type the value does not match falls back to inference.
    """

    typed: float = 1.0
    untyped: float = 1.0
    any_typed: float = 1.0
    as_str: float = 1.0
    as_int: float = 1.0
    listed: float = 1.0
    optional: Optional[float] = None

    @field_serializer("typed")
    def keep_typed(self, value: float) -> float:
        """Return the value."""
        return value

    @field_serializer("untyped")
    def keep_untyped(self, value):  # noqa: ANN001, ANN202
        """Return the value, without a return annotation."""
        return value

    @field_serializer("any_typed")
    def keep_any(self, value: float) -> Any:
        """Return the value as ``Any``."""
        return value

    @field_serializer("as_str")
    def keep_as_str(self, value: float) -> str:
        """Return the value under a ``str`` annotation."""
        return value  # type: ignore[return-value]

    @field_serializer("as_int")
    def keep_as_int(self, value: float) -> int:
        """Return the value under an ``int`` annotation."""
        return value  # type: ignore[return-value]

    @field_serializer("listed")
    def keep_listed(self, value: float) -> list[float]:
        """Return the value in a list."""
        return [value]

    @field_serializer("optional")
    def keep_optional(self, value: Optional[float]) -> Optional[float]:
        """Return the value."""
        return value


class SerializerReturnsConstants(SerializerReturns):
    """``SerializerReturns`` with ``ser_json_inf_nan="constants"``."""

    model_config = ConfigDict(ser_json_inf_nan="constants")


class Dumped(BaseModel):
    """Values whose dumps differ between the modes: floats, bytes, enums, tuples, sets, paths."""

    model_config = ConfigDict(populate_by_name=True)

    number: float = 0.5
    count: Optional[int] = None
    text: str = Field(default="t", serialization_alias="Text")
    raw: bytes = b"\x00ab"
    color: Color = Color.GREEN
    pair: tuple[int, ...] = (1, 2)
    numbers: set[int] = Field(default_factory=lambda: set([3, 1, 2]))
    path: Path = Path("/var/x")
    inner: Optional[Inner] = None
    mapping: dict[str, Any] = Field(default_factory=dict)


class FloatDefaults(BaseModel):
    """Unvalidated int defaults where the type says float: the float serializer's int case."""

    plain: float = 18
    maybe: Optional[float] = 2
    floats: list[float] = Field(default_factory=lambda: [1, 2.5, True])
    by_key: dict[str, float] = Field(default_factory=lambda: dict[str, float](a=1))
    pair: tuple[float, ...] = (1, 2)
    flag: float = True
    huge: float = 10**400
    either: Union[list[float], float] = 3
    with_model: Union[Inner, float] = 4

    @computed_field  # type: ignore[prop-decorator]
    @property
    def doubled(self) -> float:
        """An int where the return type says float."""
        return 3


class DateTypes(BaseModel):
    """pydantic's own date and time types, for their error templates."""

    dt: Optional[datetime.datetime] = None
    d: Optional[datetime.date] = None
    t: Optional[datetime.time] = None
    td: Optional[datetime.timedelta] = None
    aware: Optional[AwareDatetime] = None
    naive: Optional[NaiveDatetime] = None
    past_d: Optional[PastDate] = None
    future_d: Optional[FutureDate] = None
    past_dt: Optional[PastDatetime] = None
    future_dt: Optional[FutureDatetime] = None
    utc: Optional[
        Annotated[
            datetime.datetime,
            GetPydanticSchema(lambda _src, _handler: core_schema.datetime_schema(tz_constraint=0)),
        ]
    ] = None


class Parent(BaseModel):
    """A model with a subclass."""

    a: int = 0


class Child(Parent):
    """A subclass of ``Parent`` with one more field."""

    b: str = "s"


class ParentAlways(BaseModel):
    """``revalidate_instances='always'``."""

    model_config = ConfigDict(revalidate_instances="always")

    a: int = 0


class ChildAlways(ParentAlways):
    """A subclass of ``ParentAlways``."""

    b: str = "s"


class ParentSubclass(BaseModel):
    """``revalidate_instances='subclass-instances'``."""

    model_config = ConfigDict(revalidate_instances="subclass-instances")

    a: int = 0


class ChildSubclass(ParentSubclass):
    """A subclass of ``ParentSubclass``."""

    b: str = "s"


class ParentFields(BaseModel):
    """Fields that take a ``Parent``: alone, in a union and in a list."""

    x: Parent = Parent()
    u: Union[Parent, int] = 0
    items: list[Parent] = []
    always: Optional[ParentAlways] = None


class DepthInner(BaseModel):
    """A value by inference and an int by its own serializer."""

    a: Any = None
    n: int = 0


class DepthLeaf(BaseModel):
    """Only typed fields: nothing below the model is guarded."""

    n: int = 0


class DepthOnce(BaseModel):
    """A model referenced once: the schema inlines it, unguarded."""

    i: DepthInner = Field(default_factory=DepthInner)


class DepthTwice(BaseModel):
    """A model referenced twice: the schema keeps it as a definition, guarded."""

    i: DepthInner = Field(default_factory=DepthInner)
    j: Optional[DepthInner] = None


class DepthTop(BaseModel):
    """Values by inference, directly and as items of a typed list."""

    a: Any = None
    l: list[Any] = Field(default_factory=list)


class InfNanLeafConstants(BaseModel):
    """A nested model with ``ser_json_inf_nan="constants"``."""

    model_config = ConfigDict(ser_json_inf_nan="constants")

    f: float = 0.0
    a: Any = None


class InfNanLeafStrings(BaseModel):
    """A nested model with ``ser_json_inf_nan="strings"``."""

    model_config = ConfigDict(ser_json_inf_nan="strings")

    f: float = 0.0
    a: Any = None


class InfNanNull(BaseModel):
    """Typed and inferred floats that are not finite, ``ser_json_inf_nan`` "null"."""

    f: float = 0.0
    o: Optional[float] = None
    l: list[float] = Field(default_factory=list)
    d: dict[str, float] = Field(default_factory=dict)
    a: Any = None
    al: list[Any] = Field(default_factory=list)
    constants_leaf: Optional[InfNanLeafConstants] = None
    strings_leaf: Optional[InfNanLeafStrings] = None
    any_leaf: Any = None


class InfNanConstants(InfNanNull):
    """``InfNanNull`` with ``ser_json_inf_nan="constants"``."""

    model_config = ConfigDict(ser_json_inf_nan="constants")


class InfNanStrings(InfNanNull):
    """``InfNanNull`` with ``ser_json_inf_nan="strings"``."""

    model_config = ConfigDict(ser_json_inf_nan="strings")


class KeysNull(BaseModel):
    """Dict keys that are floats, not finite: typed, in tuples, in enums and inferred."""

    x: Any = None
    t: dict[float, int] = Field(default_factory=dict)
    o: dict[Optional[float], int] = Field(default_factory=dict)
    tup: dict[tuple[float, int], int] = Field(default_factory=dict)
    ta: dict[tuple[Any, ...], int] = Field(default_factory=dict)
    a: dict[Any, int] = Field(default_factory=dict)
    e: dict[Extreme, int] = Field(default_factory=dict)


class KeysConstants(KeysNull):
    """``KeysNull`` with ``ser_json_inf_nan="constants"``."""

    model_config = ConfigDict(ser_json_inf_nan="constants")


class KeysStrings(KeysNull):
    """``KeysNull`` with ``ser_json_inf_nan="strings"``."""

    model_config = ConfigDict(ser_json_inf_nan="strings")


class MetadataOrder(BaseModel):
    """Constraints of ``Field(...)`` and of the outer ``Annotated`` that both fail.

    pydantic applies the ``Field(...)`` constraints first; where a constraint becomes an
    after validator (on a union, on ``Optional``), the first one applied fails first.
    """

    union: Annotated[Union[str, list[int]], annotated_types.MaxLen(2)] = Field("", min_length=5)
    nullable: Annotated[Optional[int], annotated_types.Ge(10)] = Field(None, le=3)
    nested: Annotated[Annotated[Optional[int], annotated_types.Ge(10)], annotated_types.Le(3)] = (
        Field(None, multiple_of=7)
    )


class AnnotatedReprs(BaseModel):
    """``Annotated`` below the top level, holding a ``FieldInfo`` or metadata objects."""

    field_bounds: Optional[Annotated[int, Field(ge=1, le=5)]] = None
    bare_bounds: Optional[Annotated[int, annotated_types.Ge(1), annotated_types.Le(5)]] = None
    field_text: Optional[Annotated[str, Field(min_length=1, pattern="x")]] = None
    field_finite: Optional[Annotated[float, Field(strict=True, allow_inf_nan=False)]] = None
    strict: Optional[Annotated[int, Strict()]] = None
    field_strict: Optional[Annotated[int, Field(strict=True)]] = None
    field_numbers: Optional[Annotated[int, Field(gt=0, lt=9, multiple_of=2)]] = None
    field_length: Optional[Annotated[list[int], Field(max_length=3)]] = None
    bare_length: Optional[Annotated[str, annotated_types.MinLen(1)]] = None
    mixed: Optional[Annotated[int, Field(ge=1), annotated_types.Le(5)]] = None
    grouped: Optional[
        Annotated[str, StringConstraints(strict=True, min_length=1, strip_whitespace=False)]
    ] = None
    grouped_pattern: Optional[
        Annotated[str, StringConstraints(strip_whitespace=True, max_length=4, pattern="^a")]
    ] = None
    tagged: Optional[Annotated[Union[Cat, Dog], Field(discriminator="kind")]] = None
    field_lengths: Optional[Annotated[str, Field(max_length=5, min_length=1)]] = None
    field_keywords: Optional[Annotated[float, Field(gt=0, strict=True, allow_inf_nan=False)]] = None
    field_general: Optional[Annotated[str, Field(pattern="x", allow_inf_nan=False)]] = None
    field_bounds_reversed: Optional[Annotated[int, Field(le=9, ge=1, multiple_of=3, lt=8)]] = None
    field_attributes: Optional[
        Annotated[int, Field(default=3, alias="X", description="flag", ge=5)]
    ] = None
    field_more: Optional[
        Annotated[
            int,
            Field(
                validation_alias="v", serialization_alias="s", title="t", examples=[1],
                exclude=True, frozen=True, repr=False, validate_default=True,
                json_schema_extra={"a": 1}, deprecated="old",
            ),
        ]
    ] = None  # fmt: skip
    field_factory: Optional[Annotated[list[int], Field(default_factory=list)]] = None


def _same_text(value: str) -> str:
    """Return ``value``: an after validator that changes nothing."""
    return value


class GroupedAfterValidator(BaseModel):
    """``StringConstraints`` after a validator.

    Each general constraint is a chain step, in the order of ``_PydanticGeneralMetadata``
    (``strip_whitespace`` before ``pattern``).
    """

    x: Annotated[
        str, AfterValidator(_same_text), StringConstraints(strip_whitespace=True, pattern="^a")
    ] = ""
    y: Annotated[
        str,
        AfterValidator(_same_text),
        StringConstraints(strip_whitespace=True, pattern="^a", min_length=3, max_length=4),
    ] = ""


def _same_pet(value: Any) -> Any:
    """Return ``value``: an after validator that changes nothing."""
    return value


# `None` as the default of a field whose annotation does not admit it (not validated).
_NO_PET: Any = None


def _cat_from_c(value: Any) -> Any:
    """Turn ``"c"`` into a cat's data: a before validator."""
    return {"kind": "cat"} if value == "c" else value


class TaggedAfterMetadata(BaseModel):
    """A discriminator with other metadata in the same top-level ``Annotated``.

    pydantic applies the discriminator to the union first (``transform_inner_schema``),
    then the metadata around it.
    """

    after_assigned: Annotated[Union[Cat, Dog], AfterValidator(_same_pet)] = Field(
        _NO_PET, discriminator="kind"
    )
    after_inner: Annotated[
        Union[Cat, Dog], AfterValidator(_same_pet), Field(None, discriminator="kind")
    ]
    max_len: Annotated[Union[Cat, Dog], annotated_types.MaxLen(1)] = Field(
        _NO_PET, discriminator="kind"
    )
    optional_after: Annotated[Optional[Union[Cat, Dog]], AfterValidator(_same_pet)] = Field(
        None, discriminator="kind"
    )
    before: Annotated[Union[Cat, Dog], BeforeValidator(_cat_from_c)] = Field(
        _NO_PET, discriminator="kind"
    )


class EnumBounds(BaseModel):
    """Members of int enums as bounds of floats, converted through their int."""

    gt_int_enum: float = Field(5.0, gt=Priority.LOW)
    gt_int_mixin: float = Field(5.0, gt=Rank.LOW)
    multiple_int_enum: float = Field(4.0, multiple_of=Priority.HIGH)
    multiple_int_mixin: float = Field(4.0, multiple_of=Rank.HIGH)
    le_int_enum: Optional[float] = Field(None, le=Priority.HIGH)


class IntTagOne(BaseModel):
    """A choice with the integer tag 1."""

    kind: Literal[1]
    v: int


class IntTagTwo(BaseModel):
    """A choice with the integer tag 2."""

    kind: Literal[2]
    v: int


class IntTags(BaseModel):
    """Integer tags of a discriminated union, and int enums given an int beyond ``i64``.

    The location of an error in a choice is the tag of the input, a tag that the lookup
    cannot convert is ``union_tag_invalid``, and an overflowing string is shown as the
    int it was converted to.
    """

    x: Annotated[Union[IntTagOne, IntTagTwo], Field(None, discriminator="kind")]
    level: Optional[Priority] = None
    rank: Optional[Rank] = None


class AnnotatedFieldInfo(BaseModel):
    """``Field(...)`` in the top-level ``Annotated`` of a field.

    Its attributes merge with those of the assigned ``Field`` (or default), the later one
    winning per attribute.
    """

    x: Annotated[int, Field(default=3, alias="X", description="flag", ge=5)]
    y: Annotated[int, Field(default=3)] = Field(alias="Y")
    z: Annotated[int, Field(alias="a"), Field(alias="b", default=0)]
    w: Annotated[int, Field(validation_alias="v")] = Field(1, alias="wa")
    d: Annotated[int, Field(description="d", alias="da", ge=1)] = Field(2, le=9, title="t")
    f: Annotated[bool, Field(repr=False, exclude=True, frozen=True)] = False
    e: Annotated[int, Field(json_schema_extra={"a": 1}, examples=[1])] = Field(
        0, json_schema_extra={"b": 2}
    )
    s: Annotated[int, Field(serialization_alias="ss")] = Field(4, alias="sa")
    t: Annotated[int, Field(alias="ta")] = Field(5, validation_alias="tv")
    n: Annotated[Optional[int], Field(None, ge=1), Field(title="n")] = 7
    pet: Annotated[Union[Cat, Dog], Field(discriminator="kind", default=None)]


MODELS: dict[str, type[BaseModel]] = {
    model.__name__: model
    for model in (
        IntField, IntStrict, FloatField, FloatStrict, FloatFinite, BoolField, BoolStrict,
        StrField, StrStrict, BytesField, NoneField, AnyField, OptionalInt, UuidField,
        PathField, IntBounds, FloatBounds, StrConstraints, ListBounds, SetDictBounds, LiteralStr,
        LiteralMixed, LiteralInt, EnumFields, EnumValues, Cat, Dog, UnionScalars,
        UnionModels, TaggedItems, ScoreA, ScoreB, ScoreFirst, ScoreOther, ScoredUnions, Tagged, Containers, AnyContainers, EnumKinds, Inner, Outer, Numbers, HasRoot, Defaults, Aliases,
        BeforeModelEnum, Series, FactoryRaises, SerializedDefaults, ClassVars, ClassVarsFrozen, ClassVarsChild, PrivateRaises, AssignComputed, FrozenComputed, AliasesByName, AliasesForbid, AliasesAllow, Excluded, ExtraForbid, ExtraIgnore, ExtraAllow, ExtraNested, ExcludedIf, ExcludedIfLate, Raising, NeedsField, TupleSet, Frozen, Assigned, GrowAfter, ReprOrder, ReturnsOther, Chained, OtherThenMark, WrapCopy, FailWrap, WrapAssign, ValidatedUnion, Privates, PrivatesFrozen,
        ConfigDefaults, FieldValidators, StarValidator, ModelValidators, Computed, Dumped,
        SerializerReturns, SerializerReturnsConstants, ComputedInfo, BareContainers,
        AliasForms, AliasFormsAllow, AliasFormsByName, DeepAlias, ValidateByName, ValidateByBoth,
        ValidateAliasOff, PopulateAliasOff, ByNameHolder,
        FloatDefaults, DateTypes, Parent, Child, ParentAlways, ChildAlways, ParentSubclass,
        ChildSubclass, ParentFields, DepthInner, DepthLeaf, DepthOnce, DepthTwice, DepthTop,
        InfNanLeafConstants, InfNanLeafStrings, InfNanNull, InfNanConstants, InfNanStrings,
        MetadataOrder, AnnotatedReprs, AnnotatedFieldInfo, GroupedAfterValidator,
        TaggedAfterMetadata, EnumBounds, IntTagOne, IntTagTwo, IntTags, RootBefore, RootRepr, RootPrivate, RootPrivateRaises, PrivateValueError,
        PrivateAssertionError, PrivateOverride,
    )
}  # fmt: skip


# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------
def validate(model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model`` and return the outcome.

    ``kind`` is ``python`` (``model_validate``), ``strict`` (``model_validate(strict=True)``),
    ``json`` (``model_validate_json`` of the text ``data``) or ``json_strict``, each followed
    by keywords of the call separated by spaces (`` extra=forbid``, `` by_alias=False``;
    ``True`` and ``False`` are bools).
    """
    cls = MODELS[model]
    kind, *words = kind.split(" ")
    keywords: dict[str, Any] = {}
    for word in words:
        key, _, text = word.partition("=")
        keywords[key] = {"True": True, "False": False}.get(text, text)
    try:
        if kind == "python":
            instance = cls.model_validate(decode(data, ENUMS, MODELS), **keywords)
        elif kind == "strict":
            instance = cls.model_validate(decode(data, ENUMS, MODELS), strict=True, **keywords)
        elif kind == "json":
            instance = cls.model_validate_json(data, **keywords)
        else:
            instance = cls.model_validate_json(data, strict=True, **keywords)
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": instance_outcome(instance)}


def assign(model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate ``data``, then assign ``value`` to the attribute ``field``."""
    instance = MODELS[model].model_validate(decode(data, ENUMS, MODELS))
    outcome: dict[str, Any] = {"ok": True}
    try:
        setattr(instance, field, decode(value, ENUMS, MODELS))
    except ValidationError as error:
        outcome = {"error": error_outcome(error)}
    # The state after the assignment, also after a failed one.
    outcome["state"] = instance_outcome(instance)
    return outcome


class Celsius:
    """A type of another package: a plain validator and a serializer that sees the mode."""

    def __init__(self, degrees: float) -> None:
        """Hold ``degrees``."""
        self.degrees = degrees

    def __repr__(self) -> str:
        """Return ``Celsius(<degrees>)``."""
        return f"Celsius({self.degrees!r})"

    def __hash__(self) -> int:
        """Return the hash of the degrees."""
        return hash(self.degrees)

    def __eq__(self, other: object) -> bool:
        """Compare the degrees; NaN degrees raise."""
        if not isinstance(other, Celsius):
            return NotImplemented
        if math.isnan(self.degrees) or math.isnan(other.degrees):
            raise ValueError("NaN degrees")
        return self.degrees == other.degrees

    @classmethod
    def _validate(cls, value: Any) -> "Celsius":
        """Take a ``Celsius``, a number or a text ``"<degrees> °C"``."""
        if isinstance(value, Celsius):
            return value
        if isinstance(value, (int, float)) and not isinstance(value, bool):
            return Celsius(float(value))
        if isinstance(value, str) and value.endswith(" °C"):
            return Celsius(float(value[:-3]))
        raise ValueError("not a temperature")

    @staticmethod
    def _serialize(value: Any, info: Any) -> Any:
        """Dump the degrees in mode python and ``"<degrees> °C"`` in JSON; above 1000 raise.

        A value of another type is written ``"raw <repr>"``.
        """
        if not isinstance(value, Celsius):
            return f"raw {value!r}"
        if value.degrees > 1000:
            raise ValueError("too hot")
        return f"{value.degrees} °C" if info.mode == "json" else value.degrees

    @classmethod
    def __get_pydantic_core_schema__(cls, source: Any, handler: Any) -> Any:
        """Return the plain validator with the plain serializer."""
        return core_schema.no_info_plain_validator_function(
            cls._validate,
            serialization=core_schema.plain_serializer_function_ser_schema(
                cls._serialize, info_arg=True
            ),
        )

    @classmethod
    def __get_pydantic_json_schema__(cls, schema: Any, handler: Any) -> dict[str, Any]:
        """Return a string schema with the pattern of the JSON form."""
        return {"type": "string", "pattern": "^-?[0-9.]+ °C$"}


register_ext(Celsius, "celsius", lambda value: [value.degrees], Celsius)


class BadZone(datetime.tzinfo):
    """A zone whose ``utcoffset`` raises."""

    def utcoffset(self, dt: Optional[datetime.datetime]) -> datetime.timedelta:
        """Raise ``ValueError``."""
        raise ValueError("no offset")

    def dst(self, dt: Optional[datetime.datetime]) -> None:
        """Return ``None``."""
        return None

    def tzname(self, dt: Optional[datetime.datetime]) -> str:
        """Return ``BadZone``."""
        return "BadZone"


class Stamp(datetime.datetime):
    """A date-time in ``BadZone``: inference and ``==`` call ``utcoffset`` and raise.

    Its hash is 0, so that it can be a dict key (the hash of a ``datetime`` calls ``utcoffset``).
    """

    def __repr__(self) -> str:
        """Return ``Stamp()``."""
        return "Stamp()"

    def __hash__(self) -> int:
        """Return 0."""
        return 0


def _stamp() -> Stamp:
    return Stamp(2020, 1, 1, tzinfo=BadZone())


register_ext(Stamp, "stamp", lambda value: [], _stamp)


class Left:
    """An object without an order: its comparisons return ``NotImplemented``."""

    def __repr__(self) -> str:
        """Return ``Left()``."""
        return "Left()"


class Right:
    """An object greater than every ``Left``: Python takes its answer as the reflected one."""

    def __repr__(self) -> str:
        """Return ``Right()``."""
        return "Right()"

    def __lt__(self, other: Any) -> Any:
        """Return ``False`` for a ``Left``, else ``NotImplemented``."""
        return False if isinstance(other, Left) else NotImplemented

    def __le__(self, other: Any) -> Any:
        """Return ``False`` for a ``Left``, else ``NotImplemented``."""
        return False if isinstance(other, Left) else NotImplemented

    def __gt__(self, other: Any) -> Any:
        """Return ``True`` for a ``Left``, else ``NotImplemented``."""
        return True if isinstance(other, Left) else NotImplemented

    def __ge__(self, other: Any) -> Any:
        """Return ``True`` for a ``Left``, else ``NotImplemented``."""
        return True if isinstance(other, Left) else NotImplemented


class Partial:
    """An object of which all four order comparisons with another ``Partial`` are false."""

    def __repr__(self) -> str:
        """Return ``Partial()``."""
        return "Partial()"

    def __lt__(self, other: Any) -> Any:
        """Return ``False`` for a ``Partial``, else ``NotImplemented``."""
        return False if isinstance(other, Partial) else NotImplemented

    def __le__(self, other: Any) -> Any:
        """Return ``False`` for a ``Partial``, else ``NotImplemented``."""
        return False if isinstance(other, Partial) else NotImplemented

    def __gt__(self, other: Any) -> Any:
        """Return ``False`` for a ``Partial``, else ``NotImplemented``."""
        return False if isinstance(other, Partial) else NotImplemented

    def __ge__(self, other: Any) -> Any:
        """Return ``False`` for a ``Partial``, else ``NotImplemented``."""
        return False if isinstance(other, Partial) else NotImplemented


register_ext(Left, "left", lambda value: [], Left)
register_ext(Right, "right", lambda value: [], Right)
register_ext(Partial, "partial", lambda value: [], Partial)


def raising_eq(op: str) -> dict[str, Any]:
    """Return the outcome of ``op`` on two new ``Stamp`` objects, whose ``==`` raises.

    Both hash to 0, so a dict or set compares them: ``dict ==`` and ``tuple ==`` raise,
    ``list ==`` compares the lengths first, ``set`` builds ``{first, second}``, ``insert``
    sets ``second`` in ``{first: 1}`` and ``insert list`` sets ``[]`` in ``{}``; ``validate
    set`` validates ``[first, second]`` as a ``set[Any]``.
    """
    first, second = _stamp(), _stamp()
    empty: dict[Any, int] = {}
    actions: dict[str, Callable[[], Any]] = {
        "dict ==": lambda: {first: 1} == {second: 1},
        "tuple ==": lambda: (first,) == (second, 1),
        "list ==": lambda: [first] == [second, 1],
        "set": lambda: len({first, second}),
        "insert": lambda: {first: 1}.__setitem__(second, 2),
        "insert list": lambda: empty.__setitem__([], 1),
        "validate set": lambda: len(TypeAdapter(set[Any]).validate_python([first, second])),
        "validate set list": lambda: len(TypeAdapter(set[Any]).validate_python([[1]])),
    }
    return attempt(actions[op])


class Samples:
    """An iterable with a length that pydantic-core knows as no sequence (as a numpy array)."""

    def __init__(self, *items: Any) -> None:
        """Hold ``items``."""
        self.items = list(items)

    def __iter__(self) -> Any:
        """Iterate the items."""
        return iter(self.items)

    def __len__(self) -> int:
        """Return the number of items."""
        return len(self.items)

    def __repr__(self) -> str:
        """Return ``Samples(<items>)``."""
        return f"Samples({self.items!r})"


register_ext(Samples, "samples", lambda value: list(value.items), Samples)


class Shelf:
    """Holds the nested class ``Rows``, whose ``__qualname__`` is ``Shelf.Rows``."""

    class Rows(Samples):
        """A ``Samples`` of a nested class: ``input_type`` shows its qualified name."""

        def __repr__(self) -> str:
            """Return ``Rows(<items>)``."""
            return f"Rows({self.items!r})"


register_ext(Shelf.Rows, "rows", lambda value: list(value.items), Shelf.Rows)


class SampledRates(BaseModel):
    """Containers given a ``Samples``: lax validation iterates it, strict refuses it.

    ``marked`` turns its input into a ``Samples`` before validation, as the validator of
    ``charge_rates`` turns it into a numpy array, also from JSON.
    """

    rates: list[float] = []
    pair: tuple[float, ...] = ()
    unique: set[float] = set()
    short: Annotated[list[float], Field(max_length=1)] = []
    marked: list[float] = []

    @field_validator("marked", mode="before")
    @classmethod
    def as_samples(cls, value: Any) -> Samples:
        """Return the items of a list as ``Samples``, else ``Samples(0.0, 0.5)``."""
        if isinstance(value, list):
            return Samples(*value)
        return Samples(0.0, 0.5)


class Temperatures(BaseModel):
    """A ``Celsius`` in every slot a serializer reaches."""

    x: Celsius
    o: Optional[Celsius] = None
    items: list[Celsius] = []
    keys: dict[Celsius, int] = {}
    pair: tuple[Celsius, int] = (Celsius(0.0), 0)
    tags: set[Celsius] = set()
    u: Union[Celsius, int] = 0
    inner: Optional["TemperatureInner"] = None


class KeySlots(BaseModel):
    """Dict keys under the serializer of their declared type, filled by ``model_construct``.

    A typed float key is its ``str``, an ``Optional`` or ``str`` slot infers a float
    (``None`` for a non-finite one), the serializer function of ``Celsius`` writes its key
    also inside ``Optional``, ``Annotated``, a union and a tuple, a frozenset is no key in
    JSON, and a frozen model dumps in mode python to an unhashable dict key.
    """

    opt_celsius: dict[Optional[Celsius], int] = {}
    ann_celsius: dict[Annotated[Celsius, "c"], int] = {}
    union_celsius: dict[Union[Celsius, int], int] = {}
    int_celsius: dict[Union[int, Celsius], int] = {}
    tuple_celsius: dict[tuple[Celsius, int], int] = {}
    opt_any: dict[Optional[Any], int] = {}
    str_key: dict[str, int] = {}
    opt_tuple_float: dict[Optional[tuple[float]], int] = {}
    float_key: dict[float, int] = {}
    int_key: dict[int, int] = {}
    frozen_set: dict[frozenset[int], int] = {}
    frozen_model: dict[Frozen, int] = {}


class TemperatureInner(BaseModel):
    """A nested model with a ``Celsius``."""

    c: Celsius = Celsius(1.0)


Temperatures.model_rebuild()


class Untyped(BaseModel):
    """A ``Celsius`` where inference dumps it: ``Any`` and an extra."""

    model_config = ConfigDict(extra="allow")

    a: Any = None


MODELS.update({cls.__name__: cls for cls in (Temperatures, TemperatureInner, Untyped, KeySlots)})
MODELS.update({cls.__name__: cls for cls in (KeysNull, KeysConstants, KeysStrings)})


class OrderedBounds(BaseModel):
    """Bounds that only ``_validators.py`` checks, by Python's ``<``, ``<=``, ``>``, ``>=``."""

    pair: Optional[Annotated[tuple[int, ...], Field(gt=(1, 2))]] = None
    data: Optional[Annotated[bytes, Field(ge=b"b")]] = None
    items: Optional[Annotated[list[Any], Field(lt=[1, "a"])]] = None
    tags: Optional[Annotated[frozenset[int], Field(le=frozenset({1, 2}))]] = None


MODELS["OrderedBounds"] = OrderedBounds
MODELS["SelfAfterNan"] = SelfAfterNan
MODELS["PrivateComputed"] = PrivateComputed

# The three states of each of the config keys populate_by_name, validate_by_alias and
# validate_by_name: not given (N), True (T) and False (F).
_GIVEN_STATES: dict[str, Optional[bool]] = {"N": None, "T": True, "F": False}


def _alias_config(states: str) -> ConfigDict:
    """Return the config of the letters ``states`` (populate, by alias, by name)."""
    keys = ("populate_by_name", "validate_by_alias", "validate_by_name")
    given = {key: _GIVEN_STATES[state] for key, state in zip(keys, states, strict=True)}
    return ConfigDict(**{key: value for key, value in given.items() if value is not None})  # type: ignore[typeddict-item]


def alias_config_class(states: str) -> str:
    """Create the class ``AliasConfig<states>`` with ``x: int = Field(alias="a")``.

    Returns its name, or raises what pydantic raises at class creation.
    """
    created = create_model(
        f"AliasConfig{states}", __config__=_alias_config(states), x=(int, Field(alias="a"))
    )
    return created.__name__


ALIAS_CONFIG_STATES = [p + a + n for p in "NTF" for a in "NTF" for n in "NTF"]
for _states in ALIAS_CONFIG_STATES:
    try:
        MODELS[f"AliasConfig{_states}"] = create_model(
            f"AliasConfig{_states}", __config__=_alias_config(_states), x=(int, Field(alias="a"))
        )
    except PydanticUserError:
        pass
MODELS["SampledRates"] = SampledRates


class TransitionShaped(BaseModel):
    """A field aliased ``from`` with optional fields, as ``Transition`` of the plan models."""

    from_: str = Field(..., alias="from")
    transition_costs: Optional[float] = None
    transition_duration: Optional[int] = None


class AliasedComputed(BaseModel):
    """A field aliased ``X`` and a computed field aliased ``Y``."""

    x: int = Field(1, alias="X")

    @computed_field(alias="Y")  # type: ignore[prop-decorator]
    @property
    def y(self) -> int:
        """Return 2."""
        return 2


MODELS.update({cls.__name__: cls for cls in (TransitionShaped, AliasedComputed)})

# The keywords `to_jsonable_python` takes of the dump options.
_JSONABLE_KEYWORDS = ("include", "exclude", "by_alias", "exclude_none", "round_trip")


def aliased_dumps(model: str, data: Any, options: dict[str, Any]) -> dict[str, Any]:
    """Return ``to_jsonable_python`` and the adapter dumps of the model validated from ``data``.

    ``to_jsonable_python`` gets the options it takes, also nested in a dict; the adapter
    dumps get them all.
    """
    cls = MODELS[model]
    instance = cls.model_validate(decode(data, ENUMS, MODELS))
    keywords = {key: decode(value, ENUMS, MODELS) for key, value in options.items()}
    jsonable_keywords = {key: v for key, v in keywords.items() if key in _JSONABLE_KEYWORDS}
    adapter: Any = TypeAdapter(cls)
    return {
        "jsonable": attempt(lambda: encode(to_jsonable_python(instance, **jsonable_keywords))),
        "jsonable_nested": attempt(
            lambda: encode(to_jsonable_python({"k": [instance]}, **jsonable_keywords))
        ),
        "python": attempt(lambda: encode(adapter.dump_python(instance, **keywords))),
        "json_mode": attempt(
            lambda: encode(adapter.dump_python(instance, mode="json", **keywords))
        ),
        "json": attempt(lambda: adapter.dump_json(instance, **keywords).decode()),
    }


def _known(type_name: str, key: str, bound: Any) -> Any:
    """Return the message of ``PydanticKnownError(type_name, {key: bound})``."""
    known_error: Any = PydanticKnownError
    return known_error(type_name, {key: bound}).message()


def _adapter_python(model: str, data: Any, **options: Any) -> Any:
    """Return ``TypeAdapter(model).validate_python(data, **options)``, encoded."""
    return encode(
        TypeAdapter(MODELS[model] if model in MODELS else int).validate_python(data, **options)
    )


def _adapter_json(model: str, text: str, **options: Any) -> Any:
    """Return ``TypeAdapter(model).validate_json(text, **options)``, encoded."""
    return encode(
        TypeAdapter(MODELS[model] if model in MODELS else int).validate_json(text, **options)
    )


def _field_info_identity(shared: bool) -> Any:
    """Return ``is`` and ``==`` of the ``FieldInfo`` of two ``Annotated[int, Field(ge=1)]``.

    ``shared`` reuses one ``Field(ge=1)``; else each annotation calls ``Field(ge=1)``.
    """
    first_field = Field(ge=1)
    second_field = first_field if shared else Field(ge=1)
    first: Any = Annotated[int, first_field]
    second: Any = Annotated[int, second_field]
    one, other = first.__metadata__[0], second.__metadata__[0]
    return {"is": one is other, "eq": one == other, "repr": repr(other)}


# Calls of the direct API of the port, by name: each returns its encoded result or
# raises; ``direct`` records which.
DIRECT: dict[str, Callable[[], Any]] = {
    "known greater_than 10**400": lambda: _known("greater_than", "gt", 10**400),
    "known greater_than None": lambda: _known("greater_than", "gt", None),
    "known greater_than_equal list": lambda: _known("greater_than_equal", "ge", [1]),
    "known less_than 10**400": lambda: _known("less_than", "lt", 10**400),
    "known less_than_equal None": lambda: _known("less_than_equal", "le", None),
    "known multiple_of 10**400": lambda: _known("multiple_of", "multiple_of", 10**400),
    "known greater_than 5": lambda: _known("greater_than", "gt", 5),
    "adapter int python by_alias False": lambda: _adapter_python("int", 1, by_alias=False),
    "adapter int python by_alias False by_name False": lambda: _adapter_python(
        "int", 1, by_alias=False, by_name=False
    ),
    "adapter int python by_alias False by_name True": lambda: _adapter_python(
        "int", 1, by_alias=False, by_name=True
    ),
    "adapter int json invalid by_alias False": lambda: _adapter_json("int", "!", by_alias=False),
    "adapter int json by_alias False by_name True": lambda: _adapter_json(
        "int", "1", by_alias=False, by_name=True
    ),
    "adapter aliased python by name only": lambda: _adapter_python(
        "TransitionShaped", {"from_": "a"}, by_alias=False, by_name=True
    ),
    "adapter aliased python alias by name only": lambda: _adapter_python(
        "TransitionShaped", {"from": "a"}, by_alias=False, by_name=True
    ),
    "adapter aliased json by name only": lambda: _adapter_json(
        "TransitionShaped", '{"from_": "a"}', by_alias=False, by_name=True
    ),
    "adapter aliased json alias by name only": lambda: _adapter_json(
        "TransitionShaped", '{"from": "a"}', by_alias=False, by_name=True
    ),
    "adapter aliased python by alias": lambda: _adapter_python("TransitionShaped", {"from": "a"}),
    "RootModel[int](1) == RootModel[float](1)": lambda: RootModel[int](1) == RootModel[float](1),
    "RootModel(1) == RootModel[int](1)": lambda: RootModel(1) == RootModel[int](1),
    "RootModel[int](1) == RootModel[int](1)": lambda: RootModel[int](1) == RootModel[int](1),
    "RootModel[int](1) == RootModel[Optional[int]](1)": lambda: (
        RootModel[int](1) == RootModel[Optional[int]](1)
    ),
    "RootPrivate(1) == RootModel[int](1)": lambda: RootPrivate(1) == RootModel[int](1),
    "FieldInfo reused in two annotations": lambda: _field_info_identity(shared=True),
    "FieldInfo of two equal Field calls": lambda: _field_info_identity(shared=False),
}


def direct(name: str) -> dict[str, Any]:
    """Run the call ``name`` of ``DIRECT`` and return its result or what it raises."""
    return attempt(DIRECT[name])


class Holder:
    """A plain class holding a model, for ``__qualname__``."""

    class Nested(BaseModel):
        """A model nested in a class.

        Its docstring has two paragraphs.
        """

        x: int


UNDOCUMENTED = create_model("Undocumented", x=(int, ...))
CLASSES: dict[str, type[BaseModel]] = {
    "IntField": IntField, "Nested": Holder.Nested, "Undocumented": UNDOCUMENTED,
}  # fmt: skip
MODELS["Nested"] = Holder.Nested


class Window(BaseModel):
    """A record of a generic sequence: ``TimeWindow`` of ``config/configabc.py``."""

    start: int = 0


class ValueWindow(Window):
    """A subclass of ``Window`` with a value: ``ValueTimeWindow``."""

    value: Optional[float] = None


WindowT = TypeVar("WindowT", bound=Window)
AnyT = TypeVar("AnyT")
NumT = TypeVar("NumT", int, str)
RecordT = TypeVar("RecordT", Window, str)
MixedT = TypeVar("MixedT", Window, float)


class Windows(BaseModel, Generic[WindowT]):
    """A sequence by a bound type variable: ``TimeWindowSequence``."""

    windows: list[WindowT] = Field(default_factory=list)


class ValueWindows(Windows[ValueWindow]):
    """A subclass that fixes the variable: ``ValueTimeWindowSequence``."""


class Pair(BaseModel, Generic[AnyT, NumT]):
    """An unbound and a constrained type variable."""

    item: AnyT = None  # type: ignore[assignment]
    num: Optional[NumT] = None


class Constrained(BaseModel, Generic[RecordT, MixedT]):
    """A constrained type variable with a model: validated and dumped as ``Union[Window, str]``.

    The union serializer dumps a ``ValueWindow`` with the fields of ``Window``, and the
    unvalidated defaults ``1`` as the float of the choice ``float`` in its lax pass.
    """

    x: Optional[RecordT] = None
    items: list[RecordT] = []
    mixed: MixedT = 1  # type: ignore[assignment]
    nested: Union[RecordT, float] = 1


class GenericFields(BaseModel):
    """Fields of the generic classes: the origin, the alias and the subclass."""

    plain: Optional[Windows] = None
    alias: Optional[Windows[ValueWindow]] = None
    sub: Optional[ValueWindows] = None


GENERIC_CLASSES: dict[str, type[BaseModel]] = {
    "Windows": Windows, "Windows[ValueWindow]": Windows[ValueWindow], "ValueWindows": ValueWindows,
    "Pair": Pair, "Pair[int, str]": Pair[int, str], "Window": Window, "ValueWindow": ValueWindow,
    "GenericFields": GenericFields, "Constrained": Constrained,
}  # fmt: skip
MODELS.update(GENERIC_CLASSES)


def generic_class(model: str) -> dict[str, Any]:
    """Return ``__name__``, ``__qualname__`` and the annotation of each field of ``model``."""
    cls = GENERIC_CLASSES[model]
    return {
        "name": cls.__name__,
        "qualname": cls.__qualname__,
        "fields": {name: _type_text(info.annotation) for name, info in cls.model_fields.items()},
    }


def equal_across(first: str, first_data: Any, second: str, second_data: Any) -> dict[str, Any]:
    """Validate ``first_data`` as ``first`` and ``second_data`` as ``second``.

    Returns ``==`` of the two and ``isinstance`` of each in the other's class.
    """
    one = MODELS[first].model_validate(decode(first_data, ENUMS, MODELS))
    other = MODELS[second].model_validate(decode(second_data, ENUMS, MODELS))
    return {
        "equal": one == other,
        "first_is_second": isinstance(one, MODELS[second]),
        "second_is_first": isinstance(other, MODELS[first]),
    }


def ext_equal(model: str, left: Any, right: Any) -> dict[str, Any]:
    """Validate two inputs and return ``left == right`` or what it raises."""
    cls = MODELS[model]
    first = cls.model_validate(decode(left, ENUMS, MODELS))
    second = cls.model_validate(decode(right, ENUMS, MODELS))
    return {"equal": attempt(lambda: first == second)}


class CelsiusDefault(BaseModel):
    """A ``Celsius`` default: ``exclude_defaults`` compares the value with it."""

    c: Celsius = Celsius(1.0)


def exclude_defaults_dump(degrees: float) -> dict[str, Any]:
    """Return each dump of ``CelsiusDefault(c=Celsius(degrees))`` with ``exclude_defaults``.

    A NaN compared with the default raises ``ValueError("NaN degrees")``.
    """
    instance = CelsiusDefault(c=Celsius(degrees))
    return {
        "python": attempt(lambda: encode(instance.model_dump(exclude_defaults=True))),
        "json_mode": attempt(
            lambda: encode(instance.model_dump(mode="json", exclude_defaults=True))
        ),
        "json": attempt(lambda: instance.model_dump_json(exclude_defaults=True)),
    }


EARLY_CALLS: list[str] = []


class Early(BaseModel):
    """A ``Celsius`` field before a computed property that logs each call."""

    x: Celsius

    @computed_field  # type: ignore[prop-decorator]
    @property
    def y(self) -> int:
        """Log the call and return 3."""
        EARLY_CALLS.append("y")
        return 3


def early_dump(degrees: float) -> dict[str, Any]:
    """Return each dump of ``Early(x=Celsius(degrees))`` and the calls of ``y`` it made."""
    instance = Early(x=Celsius(degrees))
    dumps: dict[str, Callable[[], Any]] = {
        "python": lambda: encode(instance.model_dump()),
        "json_mode": lambda: encode(instance.model_dump(mode="json")),
        "json": lambda: instance.model_dump_json(),
    }
    outcome: dict[str, Any] = {}
    for name, dump in dumps.items():
        EARLY_CALLS.clear()
        outcome[name] = {"result": attempt(dump), "calls": len(EARLY_CALLS)}
    return outcome


ADAPTED: dict[str, Any] = {
    "Celsius": Celsius, "list[Celsius]": list[Celsius], "dict[Celsius, int]": dict[Celsius, int],
    "Optional[Celsius]": Optional[Celsius], "Union[Celsius, int]": Union[Celsius, int],
    "Union[int, Celsius]": Union[int, Celsius], "Union[list[Celsius], int]": Union[list[Celsius], int],
}  # fmt: skip


UNION_DUMPED: dict[str, Any] = {
    "Union[int, str]": Union[int, str], "Union[float, str]": Union[float, str],
    "Union[tuple[int, ...], float]": Union[tuple[int, ...], float],
    "Union[list[int], float]": Union[list[int], float], "Union[list[str], float]": Union[list[str], float],
    "Union[Optional[int], str]": Union[Optional[int], str], "Union[Priority, float]": Union[Priority, float],
    "Union[dict[str, int], float]": Union[dict[str, int], float],
    "Union[set[int], float]": Union[set[int], float], "Union[int, bool]": Union[int, bool],
    "list[Union[int, str]]": list[Union[int, str]], "dict[str, Union[int, str]]": dict[str, Union[int, str]],
    "dict[Union[Literal[1], Celsius], int]": dict[Union[Literal[1], Celsius], int],
    "Union[Literal[1], Celsius]": Union[Literal[1], Celsius],
    "Union[Literal[True], Celsius]": Union[Literal[True], Celsius],
    "Union[Literal['a'], Celsius]": Union[Literal["a"], Celsius],
    "Union[list[int], list[float]]": Union[list[int], list[float]], "list[float]": list[float],
    "Union[list[Celsius], int]": Union[list[Celsius], int],
}  # fmt: skip


def _short_repr(value: Any) -> str:
    """Return ``repr(value)``, with ``10**400`` as itself."""
    if value == [10**400]:
        return "[10**400]"
    return repr(value)


def union_dump(annotation: str, value: Any, options: dict[str, Any]) -> dict[str, Any]:
    """Return the dumps of ``TypeAdapter(annotation)`` for ``value`` with ``options``.

    ``options`` holds ``include`` and ``exclude``, encoded.
    """
    adapter: Any = TypeAdapter(UNION_DUMPED[annotation])
    data = decode(value, ENUMS, MODELS)
    keywords = {key: decode(rule, ENUMS, MODELS) for key, rule in options.items()}
    return {
        "python": attempt(lambda: encode(adapter.dump_python(data, **keywords))),
        "json_mode": attempt(lambda: encode(adapter.dump_python(data, mode="json", **keywords))),
        "json": attempt(lambda: adapter.dump_json(data, **keywords).decode()),
    }


def ext_adapter(annotation: str, value: Any) -> dict[str, Any]:
    """Return the dumps of ``TypeAdapter(annotation)`` for ``value``, and the JSON Schemas of ``Celsius``."""
    adapter: Any = TypeAdapter(ADAPTED[annotation])
    data = decode(value, ENUMS, MODELS)
    outcome = {
        "python": attempt(lambda: encode(adapter.dump_python(data))),
        "json_mode": attempt(lambda: encode(adapter.dump_python(data, mode="json"))),
        "json": attempt(lambda: adapter.dump_json(data).decode()),
        "jsonable": attempt(lambda: encode(to_jsonable_python(data))),
    }
    if annotation == "Celsius":
        # The schema of the type alone: what its hook gives (containers are the schema crate's).
        outcome["schema_validation"] = adapter.json_schema()
        outcome["schema_serialization"] = adapter.json_schema(mode="serialization")
    return outcome


def ext_core_schema() -> dict[str, Any]:
    """Return the core schema of ``Celsius`` with each function as its ``__name__``."""

    def plain(node: Any) -> Any:
        if isinstance(node, dict):
            return {key: plain(item) for key, item in node.items()}
        if callable(node):
            return node.__name__
        return node

    return plain(Celsius.__get_pydantic_core_schema__(Celsius, None))


_GT_FLOAT = Annotated[int, Field(gt=1.5)]
_BAD_PATTERN = Annotated[str, Field(pattern="(")]
_HUGE = 10**4300


def _same(value: Any) -> Any:
    """Return ``value``."""
    return value


def _same_wrapped(value: Any, handler: ValidatorFunctionWrapHandler) -> Any:
    """Return what the handler returns for ``value``."""
    return handler(value)


def _model_default() -> object:
    class Declared(BaseModel):
        x: _GT_FLOAT = 5

    return Declared


def _model_factory() -> object:
    class Declared(BaseModel):
        x: _GT_FLOAT = Field(default_factory=lambda: 5)

    return Declared


def _model_field_validator() -> object:
    class Declared(BaseModel):
        x: _GT_FLOAT = 5

        @field_validator("x")
        @classmethod
        def check(cls, value: int) -> int:
            return value

    return Declared


def _model_validators() -> object:
    class Declared(BaseModel):
        x: _GT_FLOAT

        @model_validator(mode="after")
        def after(self) -> "Declared":
            return self

        @model_validator(mode="before")
        @classmethod
        def before(cls, data: Any) -> Any:
            return data

        @model_validator(mode="wrap")
        @classmethod
        def wrap(cls, data: Any, handler: Callable[[Any], Any]) -> Any:
            return handler(data)

        @model_validator(mode="before")
        @classmethod
        def before_too(cls, data: Any) -> Any:
            return data

    return Declared


def _model_second_field() -> object:
    class Declared(BaseModel):
        x: int
        y: _GT_FLOAT

    return Declared


def _model_runtime_error_later() -> object:
    class Declared(BaseModel):
        x: _GT_FLOAT
        y: Annotated[int, Field(allow_inf_nan=True)]

    return Declared


def _model_huge_multiple_of() -> object:
    class Declared(BaseModel):
        x: Annotated[Any, Field(multiple_of=_HUGE)]

    return Declared


def _model_huge_multiple_of_then_min_length() -> object:
    class Declared(BaseModel):
        x: Annotated[Any, Field(multiple_of=_HUGE), Field(min_length=1)]

    return Declared


def _model_huge_multiple_of_then_strict() -> object:
    class Declared(BaseModel):
        x: Annotated[Any, Field(multiple_of=_HUGE), Field(strict=True)]

    return Declared


def _annotated_factory_then_default() -> object:
    class Declared(BaseModel):
        x: Annotated[int, Field(default_factory=lambda: 1)] = 4

    return Declared


def _annotated_default_then_factory() -> object:
    class Declared(BaseModel):
        x: Annotated[int, Field(default=2)] = Field(default_factory=lambda: 1)

    return Declared


def _annotated_default_and_factory() -> object:
    class Declared(BaseModel):
        x: Annotated[int, Field(default=2), Field(default_factory=lambda: 1)]

    return Declared


# Members as bounds that the stubs of `Field` refuse.
_PLAIN_LOW: Any = Level.LOW
_MODE_AUTO: Any = Mode.AUTO


def _float_gt_str_enum() -> object:
    class Declared(BaseModel):
        x: float = Field(gt=Color.RED)

    return Declared


def _float_gt_plain_enum() -> object:
    class Declared(BaseModel):
        x: float = Field(gt=_PLAIN_LOW)

    return Declared


def _float_multiple_of_str_mixin() -> object:
    class Declared(BaseModel):
        x: float = Field(multiple_of=_MODE_AUTO)

    return Declared


def _tagged_strict() -> object:
    class Declared(BaseModel):
        pet: Annotated[Union[Cat, Dog], Strict()] = Field(_NO_PET, discriminator="kind")

    return Declared


def _tagged_strict_inner() -> object:
    class Declared(BaseModel):
        pet: Annotated[Union[Cat, Dog], Strict(), Field(None, discriminator="kind")]

    return Declared


def _root_model_extra() -> object:
    class Declared(RootModel[int]):
        model_config = ConfigDict(extra="forbid")

    return Declared


def _root_model() -> object:
    class Declared(RootModel[_GT_FLOAT]):
        root: _GT_FLOAT = 5

    return Declared


def _model_no_lookup() -> object:
    class Declared(BaseModel):
        model_config = ConfigDict(validate_by_alias=False, validate_by_name=False)

        x: int = 0

    return Declared


def _tagged_alias(alias: Any) -> object:
    class TagA(BaseModel):
        kind: Literal["a"] = Field(validation_alias=alias)

    class TagB(BaseModel):
        kind: Literal["b"] = Field(validation_alias=alias)

    class Declared(BaseModel):
        item: Union[TagA, TagB] = Field(discriminator="kind")

    return Declared


DECLARED: dict[str, Callable[[], object]] = {
    "list": lambda: TypeAdapter(list[_GT_FLOAT]),
    "set": lambda: TypeAdapter(set[_GT_FLOAT]),
    "tuple": lambda: TypeAdapter(tuple[int, _GT_FLOAT]),
    "tuple variadic": lambda: TypeAdapter(tuple[_GT_FLOAT, ...]),
    "dict key and value": lambda: TypeAdapter(dict[_GT_FLOAT, _BAD_PATTERN]),
    "dict value": lambda: TypeAdapter(dict[str, _BAD_PATTERN]),
    "Optional list": lambda: TypeAdapter(Optional[list[_GT_FLOAT]]),
    "Union": lambda: TypeAdapter(Union[str, _GT_FLOAT]),
    "Union with None": lambda: TypeAdapter(Union[str, _GT_FLOAT, None]),
    "list list": lambda: TypeAdapter(list[list[_GT_FLOAT]]),
    "after": lambda: TypeAdapter(Annotated[_GT_FLOAT, AfterValidator(_same)]),
    "before": lambda: TypeAdapter(Annotated[_GT_FLOAT, BeforeValidator(_same)]),
    "wrap": lambda: TypeAdapter(Annotated[_GT_FLOAT, WrapValidator(_same_wrapped)]),
    "plain": lambda: TypeAdapter(Annotated[_GT_FLOAT, PlainValidator(_same)]),
    "gt then lt": lambda: TypeAdapter(Annotated[int, Field(gt=1.5), Field(lt=2.5)]),
    "lt then gt": lambda: TypeAdapter(Annotated[int, Field(lt=2.5), Field(gt=1.5)]),
    "le then ge": lambda: TypeAdapter(Annotated[int, Field(le=2.5), Field(ge=1.5)]),
    "lt then le": lambda: TypeAdapter(Annotated[int, Field(lt=2.5), Field(le=2.5)]),
    "gt then ge": lambda: TypeAdapter(Annotated[int, Field(gt=1.5), Field(ge=1.5)]),
    "gt then a valid gt": lambda: TypeAdapter(Annotated[int, Field(gt=1.5), Field(gt=2)]),
    "gt then multiple_of=0": lambda: TypeAdapter(
        Annotated[int, Field(gt=1.5), Field(multiple_of=0)]
    ),
    "gt then min_length": lambda: TypeAdapter(Annotated[int, Field(gt=1.5), Field(min_length=2)]),
    "gt then strict": lambda: TypeAdapter(Annotated[int, Field(gt=1.5), Field(strict=True)]),
    "float gt 10**400 then multiple_of=0": lambda: TypeAdapter(
        Annotated[float, Field(gt=10**400), Field(multiple_of=0)]
    ),
    "float gt huge then multiple_of=0": lambda: TypeAdapter(
        Annotated[float, Field(gt=_HUGE), Field(multiple_of=0)]
    ),
    "Any multiple_of huge": lambda: TypeAdapter(Annotated[Any, Field(multiple_of=_HUGE)]),
    "list of Any multiple_of huge": lambda: TypeAdapter(
        list[Annotated[Any, Field(multiple_of=_HUGE)]]
    ),
    "gt then after then min_length": lambda: TypeAdapter(
        Annotated[Annotated[int, Field(gt=1.5)], AfterValidator(_same), Field(min_length=1)]
    ),
    "model default": _model_default,
    "model default_factory": _model_factory,
    "model field validator": _model_field_validator,
    "model validators": _model_validators,
    "model second field": _model_second_field,
    "model RuntimeError after a SchemaError": _model_runtime_error_later,
    "model Any multiple_of huge": _model_huge_multiple_of,
    "model Any multiple_of huge then min_length": _model_huge_multiple_of_then_min_length,
    "model Any multiple_of huge then strict": _model_huge_multiple_of_then_strict,
    "root model": _root_model,
    "root model with extra forbid": _root_model_extra,
    "float gt a member of a str enum": _float_gt_str_enum,
    "float gt a member of a plain enum": _float_gt_plain_enum,
    "float multiple_of a member of a str, Enum": _float_multiple_of_str_mixin,
    "discriminator with Strict in the Annotated": _tagged_strict,
    "Field(discriminator) with Strict in the same Annotated": _tagged_strict_inner,
    "Annotated default_factory, assigned default": _annotated_factory_then_default,
    "Annotated default, assigned default_factory": _annotated_default_then_factory,
    "Annotated default and default_factory": _annotated_default_and_factory,
    "validate_by_alias and validate_by_name False": _model_no_lookup,
    "tagged by a str validation_alias": lambda: _tagged_alias("k"),
    "tagged by AliasChoices of one name": lambda: _tagged_alias(AliasChoices("k")),
    "tagged by AliasChoices of two names": lambda: _tagged_alias(AliasChoices("k", "t")),
    "tagged by an AliasPath": lambda: _tagged_alias(AliasPath("k", 0)),
    "tagged by AliasChoices with an AliasPath": lambda: _tagged_alias(
        AliasChoices("k", AliasPath("t", 1))
    ),
}


def declared(name: str) -> dict[str, Any]:
    """Run the declaration ``name`` of ``DECLARED`` and return what it raises."""
    try:
        DECLARED[name]()
    except Exception as error:  # noqa: BLE001 - the exception of the declaration is the result
        return {"raised": [type(error).__name__, str(error)]}
    return {"ok": True}


def describe(model: str) -> dict[str, Any]:
    """Return the field descriptions of the model named ``model`` (``describe_class``)."""
    return describe_class(MODELS[model])


def repr_str(model: str, data: Any) -> dict[str, Any]:
    """Validate ``data`` (values as they are) and return ``repr`` and ``str`` or what they raise."""
    instance = MODELS[model].model_validate(decode(data, ENUMS, MODELS))
    return {"repr": attempt(lambda: repr(instance)), "str": attempt(lambda: str(instance))}


def class_attributes(model: str) -> dict[str, Any]:
    """Return ``__module__``, ``__qualname__``, ``__doc__`` and ``repr`` of the class ``model``."""
    cls = CLASSES[model]
    return {
        "module": cls.__module__,
        "qualname": cls.__qualname__,
        "doc": cls.__doc__,
        "repr": repr(cls),
    }


def enum_attributes(name: str) -> dict[str, Any]:
    """Return ``__module__``, ``__qualname__``, ``__doc__`` and ``repr`` of an enum class.

    Also ``repr`` of ``Optional[cls]`` and ``list[cls]``, which name the class with its
    module.
    """
    classes: dict[str, type[enum.Enum]] = {**ENUMS, "Bare": Bare}
    cls = classes[name]
    return {
        "module": cls.__module__,
        "qualname": cls.__qualname__,
        "doc": cls.__doc__,
        "repr": repr(cls),
        "optional": repr(Optional[cls]),
        "list": repr(list[cls]),  # type: ignore[valid-type]
    }


# The annotations of another package whose class ``class_repr`` writes.
_EXT_CLASSES: dict[str, type] = {"UUID": UUID, "Path": Path}


def _exception_classes() -> dict[str, type]:
    """Return the exception classes pydantic and pydantic-core define, by name, and two builtins.

    The modules searched are those that export them: ``pydantic``, ``pydantic.errors``,
    ``pydantic.warnings``, ``pydantic.json_schema`` and ``pydantic_core``.
    """
    import pydantic.errors
    import pydantic.json_schema
    import pydantic.warnings
    import pydantic_core

    found: dict[str, type] = {"ValueError": ValueError, "RecursionError": RecursionError}
    for module in (
        pydantic,
        pydantic.errors,
        pydantic.warnings,
        pydantic.json_schema,
        pydantic_core,
    ):
        for name in dir(module):
            candidate = getattr(module, name)
            if (
                isinstance(candidate, type)
                and issubclass(candidate, BaseException)
                and candidate.__module__.startswith("pydantic")
            ):
                found[candidate.__name__] = candidate
    return dict(sorted(found.items()))


# The classes of exceptions whose ``repr`` ``class_repr`` writes, by class name.
_EXCEPTION_CLASSES: dict[str, type] = _exception_classes()


_ORDER_OPS: dict[str, Callable[[Any, Any], Any]] = {
    "<": operator.lt,
    "<=": operator.le,
    ">": operator.gt,
    ">=": operator.ge,
}


def order(a: Any, b: Any, op: str) -> dict[str, Any]:
    """Return ``{"ok": a <op> b}`` of the decoded values, or what the comparison raises."""
    left, right = decode(a, ENUMS, MODELS), decode(b, ENUMS, MODELS)
    return attempt(lambda: _ORDER_OPS[op](left, right))


def class_repr(value: Any, annotation: Optional[str]) -> str:
    """Return ``repr(type(value))``, or ``repr`` of the class ``annotation`` where it is given.

    ``annotation`` names a class of another package or an exception class.
    """
    if annotation is not None:
        return repr({**_EXT_CLASSES, **_EXCEPTION_CLASSES}[annotation])
    return repr(type(decode(value, ENUMS, MODELS)))


def validate_assignment(model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate ``data``, then ``__pydantic_validator__.validate_assignment`` of ``field``.

    Returns what the core entry returns (the instance, or what a model validator returned
    instead) and the state of the instance afterwards.
    """
    instance = MODELS[model].model_validate(decode(data, ENUMS, MODELS))
    outcome: dict[str, Any]
    try:
        returned = MODELS[model].__pydantic_validator__.validate_assignment(
            instance, field, decode(value, ENUMS, MODELS)
        )
        outcome = {"ok": True, "returned": encode(returned)}
    except ValidationError as error:
        outcome = {"error": error_outcome(error)}
    outcome["state"] = instance_outcome(instance)
    return outcome


def dump(model: str, data: Any, options: dict[str, Any]) -> dict[str, Any]:
    """Validate ``data``, then return ``model_dump`` and ``model_dump_json`` with ``options``.

    ``options`` holds the keywords of both (``include`` and ``exclude`` encoded), with
    ``mode`` only for ``model_dump`` and ``indent`` only for ``model_dump_json``.
    """
    instance = MODELS[model].model_validate(decode(data, ENUMS, MODELS))
    keywords = {key: decode(value, ENUMS, MODELS) for key, value in options.items()}
    indent = keywords.pop("indent", None)
    python = attempt(lambda: encode(instance.model_dump(**keywords)))
    keywords.pop("mode", None)
    return {
        "python": python,
        "json": attempt(lambda: instance.model_dump_json(indent=indent, **keywords)),
    }


def error_entries(model: str, data: Any, options: dict[str, bool]) -> dict[str, Any]:
    """Validate ``data`` and return ``errors(**options)`` of its ``ValidationError``."""
    try:
        MODELS[model].model_validate(decode(data, ENUMS, MODELS))
    except ValidationError as error:
        return {"errors": encode(error.errors(**options))}
    return {"ok": True}


ADAPTERS: dict[str, TypeAdapter[Any]] = {
    "algorithm": TypeAdapter(Literal["GENETIC", "GENETIC0", "OHMRAKEL42"]),
    "count": TypeAdapter(Optional[Annotated[int, Field(ge=0)]]),
    "workers": TypeAdapter(Optional[Annotated[int, Field(ge=1)]]),
    "flag": TypeAdapter(bool),
    "ratio": TypeAdapter(Annotated[float, Field(ge=0, le=1)]),
    "ints": TypeAdapter(list[int]),
    "inner": TypeAdapter(Inner),
}


def adapt(annotation: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with ``TypeAdapter`` of the annotation named ``annotation``.

    ``kind`` is ``python`` (``validate_python``), ``strict`` or ``json`` (``validate_json``).
    """
    adapter = ADAPTERS[annotation]
    try:
        if kind == "json":
            value = adapter.validate_json(data)
        else:
            value = adapter.validate_python(
                decode(data, ENUMS, MODELS), strict=kind == "strict" or None
            )
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": encode(value)}


def jsonable(model: Optional[str], data: Any) -> dict[str, Any]:
    """Return ``to_jsonable_python`` of ``data``, or of the model ``model`` validated from it."""
    value = decode(data, ENUMS, MODELS)
    if model is not None:
        value = MODELS[model].model_validate(value)
    return attempt(lambda: encode(to_jsonable_python(value)))


def _unchanged(value: Any) -> Any:
    """Return ``value`` (the function of ``AfterValidator`` and ``PlainValidator`` below)."""
    return value


CONSTRAINED_TYPES: dict[str, Any] = {
    "Any": Any, "None": None, "bool": bool, "int": int, "float": float, "str": str,
    "bytes": bytes, "Literal['ab', 1]": Literal["ab", 1], "Level": Level,
    "Optional[int]": Optional[int], "Union[int, str]": Union[int, str], "list[int]": list[int],
    "tuple[int, ...]": tuple[int, ...], "set[int]": set[int], "dict[str, int]": dict[str, int],
    "Inner": Inner, "UUID": UUID, "Path": Path,
    "Annotated[int, AfterValidator]": Annotated[int, AfterValidator(_unchanged)],
    "Annotated[int, PlainValidator]": Annotated[int, PlainValidator(_unchanged)],
    "Color": Color, "Mode": Mode, "Priority": Priority,
}  # fmt: skip


def constrained(annotation: str, constraint: str, bound: Any, inputs: Any) -> dict[str, Any]:
    """Define a model ``x: Annotated[annotation, constraint]`` and validate each input.

    ``constraint`` is a keyword of ``Field`` (``strip_whitespace`` of ``StringConstraints``).
    Returns the exception of the class definition, or per input the validated ``x``, the
    ``ValidationError`` or the exception that validation raises.
    """
    metadata = (
        StringConstraints(strip_whitespace=bound)
        if constraint == "strip_whitespace"
        else Field(**{constraint: decode(bound, ENUMS, MODELS)})
    )
    try:
        annotated: Any = Annotated[CONSTRAINED_TYPES[annotation], metadata]
        model: Any = create_model("Constrained", x=(annotated, ...))
    except Exception as error:  # noqa: BLE001 - the exception of the definition is the result
        return {"declaration": [type(error).__name__, str(error)]}
    results: list[Any] = []
    for data in decode(inputs, ENUMS, MODELS):
        try:
            results.append({"ok": encode(vars(model(x=data))["x"])})
        except ValidationError as error:
            results.append({"error": error_outcome(error)})
        except Exception as error:  # noqa: BLE001 - every exception is an observation
            results.append({"raised": [type(error).__name__, str(error)]})
    return {"results": results}


class DiscA(BaseModel):
    """A choice of the discriminated unions below with the tag ``a``."""

    kind: Literal["a"]
    n: int = 0


class DiscA2(BaseModel):
    """Another choice with the tag ``a``."""

    kind: Literal["a"]
    m: int = 0


class DiscC(BaseModel):
    """A choice with two tags."""

    kind: Literal["c", "cc"]
    n: int = 0


class DiscD(BaseModel):
    """A choice whose tag field has the alias ``tag``."""

    kind: Literal["d"] = Field(alias="tag")


class DiscE(BaseModel):
    """Another choice whose tag field has the alias ``tag``."""

    kind: Literal["e"] = Field(alias="tag")


class DiscF(BaseModel):
    """A choice whose tag field has no alias."""

    kind: Literal["f"]


class DiscStr(BaseModel):
    """A choice whose tag field is no ``Literal``."""

    kind: str


class DiscNoKind(BaseModel):
    """A choice without the tag field."""

    n: int = 0


class DiscUnionLiteral(BaseModel):
    """A choice whose tag field is a union of literals."""

    kind: Union[Literal["u"], Literal["v"]]


class DiscBefore(BaseModel):
    """A choice whose tag field has a before validator."""

    kind: Annotated[Literal["b"], BeforeValidator(_unchanged)]


class DiscAfter(BaseModel):
    """A choice whose tag field has an after validator, which keeps its tags."""

    kind: Annotated[Literal["t"], AfterValidator(_unchanged)]


def _tagged(annotation: Any) -> Any:
    return Annotated[annotation, Field(discriminator="kind")]


def _validator_named_f(keep: bool) -> Callable[[Any], Any]:
    """Return a function named ``f`` that returns its input, or ``None`` where not ``keep``."""

    def f(value: Any) -> Any:
        return value if keep else None

    return f


_F_KEEP = _validator_named_f(True)
_F_DROP = _validator_named_f(False)


DISCRIMINATED: dict[str, Any] = {
    "DiscA | DiscA2": lambda: _tagged(Union[DiscA, DiscA2]),
    "DiscA": lambda: _tagged(DiscA),
    "DiscA | DiscC": lambda: _tagged(Union[DiscA, DiscC]),
    "DiscD | DiscE": lambda: _tagged(Union[DiscD, DiscE]),
    "DiscD | DiscF": lambda: _tagged(Union[DiscD, DiscF]),
    "list[DiscA | DiscC]": lambda: _tagged(list[Union[DiscA, DiscC]]),
    "DiscA | int": lambda: _tagged(Union[DiscA, int]),
    "DiscA | DiscC | None": lambda: _tagged(Union[DiscA, DiscC, None]),
    "DiscA | DiscStr": lambda: _tagged(Union[DiscA, DiscStr]),
    "DiscA | DiscNoKind": lambda: _tagged(Union[DiscA, DiscNoKind]),
    "DiscA | DiscUnionLiteral": lambda: _tagged(Union[DiscA, DiscUnionLiteral]),
    "DiscA | DiscBefore": lambda: _tagged(Union[DiscA, DiscBefore]),
    "DiscA | DiscAfter": lambda: _tagged(Union[DiscA, DiscAfter]),
    "DiscA f | DiscA other f": lambda: _tagged(
        Union[Annotated[DiscA, AfterValidator(_F_KEEP)], Annotated[DiscA, AfterValidator(_F_DROP)]]
    ),
    "DiscA f | DiscA f": lambda: _tagged(
        Union[Annotated[DiscA, AfterValidator(_F_KEEP)], Annotated[DiscA, AfterValidator(_F_KEEP)]]
    ),
    "DiscA f | DiscA f f": lambda: _tagged(
        Union[
            Annotated[DiscA, AfterValidator(_F_KEEP)],
            Annotated[DiscA, AfterValidator(_F_KEEP), AfterValidator(_F_KEEP)],
        ]
    ),
    "DiscA | DiscA f": lambda: _tagged(Union[DiscA, Annotated[DiscA, AfterValidator(_F_KEEP)]]),
}


def discriminated(declaration: str, inputs: Any, texts: list[str]) -> dict[str, Any]:
    """Define a model ``x: Annotated[<declaration>, Field(discriminator="kind")]``.

    Returns the exception of the class definition, or per input the validated ``x`` of
    ``model_validate({"x": input})`` and of ``model_validate_json`` of the matching text
    (``{"x": input}`` as JSON), or the error.
    """
    try:
        model: Any = create_model("Tagged", x=(DISCRIMINATED[declaration](), ...))
    except Exception as error:  # noqa: BLE001 - the exception of the definition is the result
        return {"declaration": [type(error).__name__, str(error)]}

    def outcome(validated: Callable[[], Any]) -> Any:
        try:
            return {"ok": encode(validated().x)}
        except ValidationError as error:
            return {"error": error_outcome(error)}

    return {
        "results": [
            {
                "python": outcome(lambda: model.model_validate({"x": data})),
                "json": outcome(lambda: model.model_validate_json(text)),
            }
            for data, text in zip(decode(inputs, ENUMS, MODELS), texts, strict=True)
        ]
    }


def _nest(levels: int, leaf: Any, container: str) -> Any:
    """Return ``leaf`` inside ``levels`` lists (``container`` ``list``) or dicts ``{"k": ...}``."""
    value = leaf
    for _ in range(levels):
        value = [value] if container == "list" else {"k": value}
    return value


def _shape(value: Any) -> str:
    """Return the nesting of a dump as tokens, runs of more than three as ``token*count``.

    A list of one item is ``[``, a model ``<Class>`` (then its fields), a dict ``{key`` and
    its other entries ``,name=repr`` (``key`` holds the first list, dict or model), the
    innermost value its ``repr``.
    """
    tokens: list[str] = []
    while True:
        if isinstance(value, list) and len(value) == 1:
            tokens.append("[")
            value = value[0]
        elif isinstance(value, BaseModel):
            tokens.append(f"<{type(value).__name__}>")
            value = dict(value.__dict__)
        elif isinstance(value, dict):
            keys = [k for k, v in value.items() if isinstance(v, (list, dict, BaseModel))]
            key = keys[0] if keys else ""
            rest = "".join(f",{k}={v!r}" for k, v in value.items() if k != key)
            tokens.append(f"{{{key}{rest}")
            if not key:
                break
            value = value[key]
        else:
            tokens.append(repr(value))
            break
    return _runs(tokens)


def _runs(tokens: list[str]) -> str:
    """Join ``tokens`` with spaces, a run of more than three equal ones as ``token*count``."""
    out: list[str] = []
    index = 0
    while index < len(tokens):
        end = index
        while end < len(tokens) and tokens[end] == tokens[index]:
            end += 1
        count = end - index
        out.append(f"{tokens[index]}*{count}" if count > 3 else " ".join(tokens[index:end]))
        index = end
    return " ".join(out)


def _squeeze(text: str) -> str:
    """Return ``text`` with every run of more than three of one character as ``char*count``."""
    out: list[str] = []
    index = 0
    while index < len(text):
        end = index
        while end < len(text) and text[end] == text[index]:
            end += 1
        count = end - index
        out.append(f"{text[index]}*{count}" if count > 3 else text[index:end])
        index = end
    return "".join(out)


def nested_dump(model: str, field: str, levels: int, leaf: Any, container: str, mode: str) -> str:
    """Dump a model with ``leaf`` nested ``levels`` deep in ``field`` (``a``, ``l`` or ``i.a``).

    ``mode`` is ``python`` or ``json`` (``model_dump``, as :func:`_shape`) or ``serde``
    (``model_dump_json``, as :func:`_squeeze`).
    """
    value = _nest(levels, decode(leaf, ENUMS, MODELS), container)
    data = {"i": {"a": value}} if field == "i.a" else {field: value}
    instance = MODELS[model].model_validate(data)
    if mode == "serde":
        return _squeeze(instance.model_dump_json())
    return _shape(instance.model_dump(mode=mode))


def deep_key(op: str, levels: int) -> Any:
    """Return a result of the tuple ``257`` nested ``levels`` deep in one-item tuples.

    ``op`` ``jsonable`` returns ``to_jsonable_python({value: 1})``, ``hash`` the hash of the
    value and the outcome of looking up a second, equal tuple in ``{value: 1}`` (the
    comparison of the two counts against the recursion limit).
    """

    def nested() -> Any:
        value: Any = 257
        for _ in range(levels):
            value = (value,)
        return value

    value = nested()
    if op == "jsonable":
        return to_jsonable_python({value: 1})
    other = nested()
    return {"hash": hash(value), "found": attempt(lambda: {value: 1}[other])}


def deep_error(levels: int) -> dict[str, str]:
    """Return ``json()`` and ``str()`` of the error of ``IntField(x=...)`` nested ``levels`` deep."""
    try:
        MODELS["IntField"].model_validate({"x": _nest(levels, 0, "list")})
    except ValidationError as error:
        return {"json": _squeeze(error.json()), "str": _squeeze(str(error))}
    raise AssertionError("IntField took a list")


# The script of ``deep_value``: CPython counts the depth of ``repr`` and ``==`` from the
# frame that calls them, so they run at the top of a script of their own.
_DEEP_VALUE_SCRIPT = """
import json, sys
op, levels, kind, leaf, other = json.loads(sys.argv[1])
def nest(levels, leaf, kind):
    value = leaf
    for level in range(levels):
        each = ("list", "tuple", "dict")[level % 3] if kind == "mix" else kind
        if each == "list":
            value = [value]
        elif each == "tuple":
            value = (value,)
        elif each == "dict":
            value = {"k": value}
        else:
            value = frozenset([value])
    return value
def leaf_of(encoded):
    # ["exception", class, message]: an instance of a builtin exception class; ["list",
    # *items]: a list of the items.
    value = json.loads(json.dumps(encoded))
    if isinstance(value, list) and value[0] == "exception":
        return getattr(__builtins__, value[1])(value[2])
    if isinstance(value, list) and value[0] == "list":
        return value[1:]
    return value
first = nest(levels, leaf_of(leaf), kind)
second = nest(levels, leaf_of(other), kind)
try:
    if op == "repr":
        text = repr(first)
    elif op == "str":
        text = str(first)
    elif op == "<":
        result = first < second
    else:
        result = first == second
except RecursionError as error:
    print(json.dumps({"raises": str(error)}))
    sys.exit()
if op in ("repr", "str"):
    result = {"length": len(text), "head": text[:30], "tail": text[-30:]}
print(json.dumps({"result": result}))
"""


def deep_value(op: str, levels: int, kind: str, leaf: Any, other: Any) -> Any:
    """Return ``repr``, ``str``, ``==`` or ``<`` of values nested ``levels`` deep, from a script.

    ``kind`` is ``list``, ``tuple``, ``dict`` (``{"k": ...}``), ``frozenset`` or ``mix`` (a
    list, a tuple and a dict in turn, from the inside); the leaves ``leaf`` and ``other``
    (of the second value of ``==``) are new objects made by ``json.loads``, shared only
    where Python shares them (small ints, one-character strings); ``["exception", class,
    message]`` is a new instance of a builtin exception class and ``["list", *items]`` a
    new list of the items. ``repr`` and ``str``
    return the length and the first and last 30 characters. The operation runs at the top
    of a new interpreter (``python -I -c``), where CPython 3.13 allows the most nesting.
    """
    arguments = json.dumps([op, levels, kind, leaf, other])
    # The interpreter of the recorder runs a fixed script on JSON arguments of the target.
    completed = subprocess.run(  # noqa: S603 - a fixed script and the recorder's interpreter
        [sys.executable, "-I", "-c", _DEEP_VALUE_SCRIPT, arguments],
        capture_output=True,
        text=True,
        check=True,
    )
    outcome = json.loads(completed.stdout)
    if "raises" in outcome:
        raise RecursionError(outcome["raises"])
    return outcome["result"]


def annotated_reprs(model: str, field: str) -> list[str]:
    """Return ``repr`` of each metadata item of the ``Annotated`` inside the field's ``Optional``."""
    annotation = MODELS[model].model_fields[field].annotation
    inner = next(arg for arg in typing.get_args(annotation) if arg is not type(None))
    return [repr(item) for item in inner.__metadata__]


def construct(model: str, values: dict[str, Any]) -> dict[str, Any]:
    """Return the outcome of ``model_construct(**values)``."""
    return instance_outcome(MODELS[model].model_construct(**decode(values, ENUMS, MODELS)))


def construct_fields_set(model: str, values: dict[str, Any], fields_set: list[str]) -> Any:
    """Return the outcome of ``model_construct(_fields_set=set(fields_set), **values)``.

    The outcome adds ``model_dump(exclude_unset=True)``.
    """
    instance = MODELS[model].model_construct(
        _fields_set=set(fields_set), **decode(values, ENUMS, MODELS)
    )
    return {
        **instance_outcome(instance),
        "dump_unset": attempt(lambda: encode(instance.model_dump(exclude_unset=True))),
    }


def copy(model: str, data: Any, update: Optional[dict[str, Any]], deep: bool) -> dict[str, Any]:
    """Validate ``data``, then return the outcome of ``model_copy(update=..., deep=...)``."""
    instance = MODELS[model].model_validate(decode(data, ENUMS, MODELS))
    copied = instance.model_copy(update=decode(update, ENUMS, MODELS), deep=deep)
    return {"repr": repr(copied), "value": encode(copied), "equal": copied == instance}


def equal(model: str, first: Any, second: Any) -> bool:
    """Return whether the models validated from ``first`` and ``second`` are equal."""
    cls = MODELS[model]
    return cls.model_validate(decode(first, ENUMS, MODELS)) == cls.model_validate(
        decode(second, ENUMS, MODELS)
    )


def equal_self(model: str, data: Any, other: str) -> bool:
    """Return ``n == n``, ``n == n.model_copy()``, ``n == n.model_copy(deep=True)`` or ``n.x == n.x``.

    ``n`` is the model validated from ``data``; ``other`` names the right operand.
    """
    instance: Any = MODELS[model].model_validate(decode(data, ENUMS, MODELS))
    if other == "field itself":
        return bool(instance.x == instance.x)
    right = {
        "itself": instance,
        "copy": instance.model_copy(),
        "deep copy": instance.model_copy(deep=True),
    }[other]
    return instance == right


def hash_value(value: Any) -> int:
    """Return ``hash`` of the decoded value."""
    return hash(decode(value, ENUMS, MODELS))


def dict_ops(steps: Any) -> dict[str, Any]:
    """Apply ``steps`` to an empty dict and return its items and what each lookup returned.

    A step is ``["set", key, value]`` (``d[key] = value``), ``["pop", key]``
    (``d.pop(key, "missing")``), ``["get", key]`` (``d.get(key, "missing")``) or ``["swap",
    key, value]``: the value of a key that is there, which ``d[key] = value`` then replaces,
    and ``"missing"`` without a change for a key that is not.
    """
    items: dict[Any, Any] = {}
    found: list[Any] = []
    for step in decode(steps, ENUMS, MODELS):
        if step[0] == "set":
            items[step[1]] = step[2]
        elif step[0] == "swap":
            found.append(items.get(step[1], "missing"))
            if step[1] in items:
                items[step[1]] = step[2]
        elif step[0] == "pop":
            found.append(items.pop(step[1], "missing"))
        else:
            found.append(items.get(step[1], "missing"))
    return {"items": encode(items), "found": encode(found)}


def _dict_steps() -> list[tuple[str, list[Any]]]:
    """Return the labelled step lists of the ``dict_ops`` case."""
    many: list[Any] = [["set", f"k{i}", i] for i in range(40)]
    many += [["pop", f"k{i}"] for i in range(0, 40, 3)]
    many += [["get", f"k{i}"] for i in range(40)]
    many += [["set", f"k{i}", -i] for i in range(0, 40, 6)]
    numbers: list[Any] = [["set", 1, "int"], ["set", 1.0, "float"], ["set", True, "bool"],
                          ["get", 1.0], ["set", 0, "zero"], ["get", False], ["get", -0.0],
                          ["set", 2**70, "big"], ["get", float(2**70)], ["set", 0.5, "half"],
                          ["pop", 1], ["get", True], ["set", 1.0, "again"]]  # fmt: skip
    nans: list[Any] = [["set", float("nan"), "x"], ["set", float("nan"), "y"],
                       ["get", float("nan")], ["pop", float("nan")], ["set", 1, "one"]]  # fmt: skip
    kinds: list[Any] = [["set", "a", 1], ["set", b"a", 2], ["set", None, 3], ["set", (1, "t"), 4],
                        ["get", (1.0, "t")], ["set", (True, "t"), 5], ["set", Color.RED, 6],
                        ["get", "red"], ["set", "red", 7], ["set", Mode.AUTO, 8], ["get", "auto"],
                        ["set", Level.LOW, 9], ["get", 1], ["set", Priority.LOW, 10],
                        ["get", Level.LOW], ["pop", "a"], ["get", b"a"]]  # fmt: skip
    order: list[Any] = [["set", "a", 1], ["set", "b", 2], ["set", "a", 3], ["pop", "a"],
                        ["set", "a", 4], ["pop", "c"], ["get", "a"], ["get", "b"]]  # fmt: skip
    swaps: list[Any] = [["set", "a", 1], ["swap", "a", 2], ["swap", "b", 3], ["get", "a"],
                        ["set", 1, "int"], ["swap", True, "bool"], ["swap", 1.0, None],
                        ["swap", None, 4], ["get", 1], ["swap", "a", [5]], ["get", "a"]]  # fmt: skip
    return [("order", order), ("numbers", numbers), ("nan", nans), ("kinds", kinds), ("many", many),
            ("swap", swaps)]  # fmt: skip


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------
_LONG_DIGITS = "1" * 4300
_TOO_LONG_DIGITS = "1" * 4301

# Every kind of Python value the value type can express.
SCALARS: list[Any] = [
    None, True, False, 0, 1, -1, 2, 7, 2**53 + 1, 2**63 - 1, 2**63, -(2**63), -(2**63) - 1,
    10**30, -(10**400), 0.0, -0.0, 1.0, -1.0, 1.5, 2.5, 0.1, 1e20, 2.0**63, -(2.0**63),
    9007199254740993.0, 1e308, 5e-324, math.nan, math.inf, -math.inf,
    "", " ", "0", "1", "-1", " 1 ", "+1", "+-1", "1_000", "_1", "1__0", "1.0", "1.00", "1.5",
    "1e3", "0x10", "00012", "-0", "0.0", "-00.000", "1.", ".5", "nan", "NaN", "inf",
    "-Infinity", "infinity", " 2.5 ", "1_0.5", "yes", "No", "off", "ON", "t", "f", "y", "n",
    "true", "FALSE", "abc", "a" * 60, "€uro", "quote ' and \" both", "line\nbreak",
    b"", b"1", b"yes", b"1.5", b"\xff", b"abc",
]  # fmt: skip

CONTAINERS: list[Any] = [
    [], [1], [1, "2", 3.0], (1, 2), (1, "x"), {1, 2}, frozenset({3}), {}, {"a": 1},
    {1: "one", "b": None}, [[1], {"k": (1,)}],
]  # fmt: skip

OTHERS: list[Any] = [
    Color.RED, Mode.OFF, Level.HIGH, Path("/srv/x"), PurePosixPath("rel/y"),
    UUID("12345678-1234-5678-1234-567812345678"),
]  # fmt: skip

JSON_SCALARS: list[str] = [
    "null", "true", "false", "0", "1", "-1", "-0", "1.0", "-0.0", "1.5", "1e3", "1E-2",
    "2.5e-324", "1e400", "-1e400", "9007199254740993", "9223372036854775807",
    "9223372036854775808", "-9223372036854775809", "123456789012345678901234567890", "NaN", "Infinity", "-Infinity", '""', '"1"', '" 1 "', '"1.5"', '"yes"',
    '"abc"', '"\\u20acuro"', '"\\ud83d\\ude00"', "[]", "[1]", "[1, 2]", '{"a": 1}', "{}",
]  # fmt: skip

BROKEN_JSON: list[str] = [
    "", " ", "{", '{"x"', '{"x":', '{"x": 1', '{"x": 1,', '{"x": 1,}', '{"x" 1}', "{x: 1}",
    '{"x": 01}', '{"x": 1.}', '{"x": .5}', '{"x": -}', '{"x": 1e}', '{"x": tru}',
    '{"x": nul}', '{"x": "a', '{"x": "\\q"}', '{"x": "\\u12"}', '{"x": "\\ud800"}',
    '{"x": "\\udc00"}', '{"x": "a\x01b"}', '{"x": [1, 2}', '{"x": [1,]}', "[1, 2",
    '{"x": 1} 2', '{"x": 1}\n\n  x', '\n{"x":\n nan}', '{"x": Infinityy}', '{"x": -Inf}',
    '{"x": 1, "x": "two"}', '{"x": "two", "x": 1}', "[" * 300 + "]" * 300,
]  # fmt: skip


def _json_object(field: str, text: str) -> str:
    """Return the JSON text of an object holding ``text`` as ``field``."""
    return f'{{"{field}": {text}}}'


# Strings of many digits, for the numbers only (they make the files large).
LONG_SCALARS: list[Any] = [
    _LONG_DIGITS,
    _TOO_LONG_DIGITS,
    "-" + _LONG_DIGITS,
    "0" * 5000,
    "0." + "0" * 5000,
]
LONG_JSON: list[str] = [_LONG_DIGITS, _TOO_LONG_DIGITS, "0." + "0" * 5000 + "1"]


def _scalar_case(name: str, models: list[str], description: str, numbers: bool = False) -> Case:
    """Return a case of ``validate`` with every scalar input for each of ``models``.

    ``numbers`` adds the strings and JSON numbers of thousands of digits.
    """
    case = Case(f"pydantic/features/{name}/validate", validate, description)
    for model in models:
        if numbers:
            for index, value in enumerate(LONG_SCALARS):
                case.call(f"{model} python long #{index}", model, {"x": value}, "python")
            for index, text in enumerate(LONG_JSON):
                case.call(f"{model} json long #{index}", model, _json_object("x", text), "json")
        for index, value in enumerate(SCALARS + CONTAINERS + OTHERS):
            case.call(
                f"{model} python #{index} {value!r:.60}", model, {"x": encode(value)}, "python"
            )
        for index, value in enumerate(SCALARS):
            case.call(
                f"{model} strict #{index} {value!r:.60}", model, {"x": encode(value)}, "strict"
            )
        for index, text in enumerate(JSON_SCALARS):
            data = _json_object("x", text)
            case.call(f"{model} json #{index} {text:.60}", model, data, "json")
            case.call(f"{model} json strict #{index} {text:.60}", model, data, "json_strict")
        case.call(f"{model} python missing", model, {}, "python")
        case.call(f"{model} python not a dict", model, encode([1]), "python")
        case.call(f"{model} json not an object", model, "[1]", "json")
    return case


# Texts for the UUID parser of the uuid crate 1.23.4: each form, and each of its errors.
UUID_TEXTS: list[str] = [
    "12345678123456781234567812345678", "12345678-1234-5678-1234-567812345678",
    "{12345678-1234-5678-1234-567812345678}", "urn:uuid:12345678-1234-5678-1234-567812345678",
    "ABCDEF00-1234-5678-9ABC-DEF012345678", "", "1", "g2345678123456781234567812345678",
    "1234567812345678123456781234567", "123456781234567812345678123456789",
    "12345678-1234-5678-1234-56781234567", "12345678-1234-5678-1234-5678123456789",
    "1234567-12345-5678-1234-567812345678", "12345678-123-45678-1234-567812345678",
    "12345678-1234-567-81234-567812345678", "12345678-1234-5678-123-4567812345678",
    "12345678-1234-5678-1234", "1-2-3-4-5-6", "12345678-1234-5678-1234-5678-12345678",
    "{12345678-1234-5678-1234-56781234567x}", "{12345678123456781234567812345678}",
    "urn:uuid:12345678-1234-5678-1234-56781234567", "urn:uuid:123", "{}", "{",
    "12345678-1234-5678-1234-56781234567\u0161", "\u0161" * 16, "12345678-1234-5678-1234-5678123456\u00e9",
    "x" * 46, " 12345678-1234-5678-1234-567812345678",
]  # fmt: skip
UUID_BYTES: list[bytes] = [
    b"0123456789abcdef", b"0123456789abcde", b"12345678-1234-5678-1234-567812345678",
    b"\xff" * 16, b"\xff" * 17, b"",
]  # fmt: skip


def _json_str(text: str) -> str:
    """Return ``text`` as a JSON string literal."""
    return json.dumps(text)


def _calls(
    case: Case, model: str, inputs: list[tuple[str, Any]], kinds: tuple[str, ...] = ("python",)
) -> None:
    """Record ``validate`` of ``model`` for each labelled input, Python values encoded."""
    for label, value in inputs:
        for kind in kinds:
            data = value if kind.startswith("json") else encode(value)
            case.call(f"{model} {kind} {label}", model, data, kind)


def _names(*names: str) -> list[str]:
    """Return the encoded set of ``names`` in the given order.

    A set literal of strings compiles to a ``frozenset`` constant whose order follows the
    hash seed of the process that wrote the bytecode, not the pinned one.
    """
    return ["set", *names]


def record() -> list[Case]:
    """Record the cases of the feature models."""
    cases = [
        _scalar_case(
            "int", ["IntField", "IntStrict"], "int, lax and strict: every kind of value.", True
        ),
        _scalar_case(
            "float",
            ["FloatField", "FloatStrict", "FloatFinite"],
            "float, lax, strict and without inf and nan: every kind of value.",
            True,
        ),
        _scalar_case(
            "bool", ["BoolField", "BoolStrict"], "bool and StrictBool: every kind of value.", True
        ),
        _scalar_case("str", ["StrField", "StrStrict"], "str, lax and strict: every kind of value."),
        _scalar_case("bytes", ["BytesField"], "bytes: every kind of value."),
        _scalar_case(
            "none_any_optional",
            ["NoneField", "AnyField", "OptionalInt"],
            "None, Any and Optional[int]: every kind of value.",
        ),
        _scalar_case("uuid_path", ["UuidField", "PathField"], "UUID and pathlib.Path."),
        _scalar_case(
            "literal_enum",
            ["LiteralStr", "LiteralMixed", "LiteralInt"],
            "Literal of strings, of mixed types and of ints: every kind of value.",
        ),
    ]

    uuid_case = next(case for case in cases if case.name == "pydantic/features/uuid_path/validate")
    _calls(
        uuid_case,
        "UuidField",
        [(f"text {t!r}", {"x": t}) for t in UUID_TEXTS]
        + [(f"bytes {b!r}", {"x": b}) for b in UUID_BYTES],
        ("python", "strict"),
    )
    _calls(
        uuid_case,
        "UuidField",
        [(f"text {t!r}", _json_object("x", _json_str(t))) for t in UUID_TEXTS],
        ("json",),
    )

    json_errors = Case(
        "pydantic/features/json/validate",
        validate,
        "model_validate_json of broken JSON texts: the message and position of each error of "
        "pydantic's JSON reader, duplicate keys, nesting.",
    )
    _calls(
        json_errors,
        "IntField",
        [(f"#{i} {t!r:.60}", t) for i, t in enumerate(BROKEN_JSON)],
        ("json",),
    )
    _calls(
        json_errors,
        "AnyField",
        [(f"value #{i} {t!r:.60}", _json_object("x", t)) for i, t in enumerate(JSON_SCALARS)],
        ("json",),
    )
    _calls(
        json_errors,
        "AnyField",
        [(f"#{i} {t!r:.60}", t) for i, t in enumerate(BROKEN_JSON)],
        ("json",),
    )
    nines = "9" * 4300
    limit_json = [f'{{"x":{nines}}}', f'{{"x":{nines}9}}', f'{{"x":{nines}9.0}}', f'{{"x":{nines}99}}',
                  f'{{"x":-{nines}9}}', f'{{"x":{nines}.5}}', f'{{"x":{nines}9e5}}', f'{{"x":[{nines}99, 1]}}',
                  '{"x":"\\ud800\\n"}', '{"x":"\\ud800\\"}', '{"x":"\\ud800\\u0041"}',
                  '{"x":"\\ud800ab"}', '{"x":"\\ud800a"}', '{"x":"\\udc00\\n"}']  # fmt: skip
    _calls(
        json_errors,
        "AnyField",
        [(f"limit #{i} {len(t)} {t[:8]!r}..{t[-12:]!r}", t) for i, t in enumerate(limit_json)],
        ("json",),
    )
    cases.append(json_errors)

    constraints = Case(
        "pydantic/features/constraints/validate",
        validate,
        "ge, gt, le, lt and multiple_of of ints and floats, string lengths, patterns and "
        "StringConstraints, list lengths: values at, inside and outside each bound.",
    )
    numbers = [-1, 0, 1, 5, 9, 10, 11, 900, 1800, 901, 1000, 1001, 10**20, -0.0, 0.5, 1.0,
               0.75, 99.5, 100.0, 100.5, -1.5, -1.6, math.nan, math.inf, -math.inf, "2", "1e2", True]  # fmt: skip
    for field in ("ge", "gt", "le", "lt", "multiple", "float_bound"):
        _calls(
            constraints,
            "IntBounds",
            [(f"{field}={v!r}", {field: v}) for v in numbers],
            ("python", "strict"),
        )
    for field in ("ge", "gt", "le", "lt", "multiple", "finite_ge"):
        _calls(
            constraints,
            "FloatBounds",
            [(f"{field}={v!r}", {field: v}) for v in numbers],
            ("python", "strict"),
        )
    texts = ["", "a", "abc", "abcd", "  ", " x ", "#00ff00", "#00FF0", "#00ff00 ", "ABCD",
             "€€€", "€€€€", "ab\n", 5, b"ab", Color.RED]  # fmt: skip
    for field in ("short", "hexcolor", "sha", "stripped", "ident"):
        _calls(
            constraints,
            "StrConstraints",
            [(f"{field}={v!r}", {field: v}) for v in texts],
            ("python", "strict"),
        )
    _calls(constraints, "StrConstraints", [("sha=None", {"sha": None})])
    lists = [[], [1], [1, 2, 3], [1, 2, 3, 4], ["x", 2, "y", 4], (1, 2), {1}, "abc"]
    _calls(
        constraints,
        "ListBounds",
        [(f"items={v!r}", {"items": v}) for v in lists],
        ("python", "strict"),
    )
    _calls(constraints, "ListBounds", [("items json", '{"items": [1, "x", 2, 3]}')], ("json",))
    bounded: list[tuple[str, Any]] = [
        ("numbers=[]", {"numbers": []}),
        ("numbers=[1, 1, 2]", {"numbers": [1, 1, 2]}),
        ("numbers=[1, 2, 3]", {"numbers": [1, 2, 3]}),
        ("numbers=[1, 'x', 2, 3]", {"numbers": [1, "x", 2, 3]}),
        ("numbers=[1, 2, 'x', 3]", {"numbers": [1, 2, "x", 3]}),
        ("mapping 2", {"mapping": {"a": 1, "b": 2}}),
        ("mapping 3", {"mapping": {"a": 1, "b": 2, "c": 3}}),
        ("mapping 3 bad", {"mapping": {"a": "x", "b": 2, "c": 3}}),
    ]
    _calls(constraints, "SetDictBounds", bounded, ("python", "strict"))
    _calls(
        constraints,
        "SetDictBounds",
        [
            ("mapping json duplicate", '{"mapping": {"a": 1, "a": 2, "b": 3}}'),
            ("mapping json 3", '{"mapping": {"a": 1, "b": 2, "c": 3}}'),
            ("numbers json duplicate", '{"numbers": [1, 1, 2]}'),
        ],
        ("json",),
    )
    cases.append(constraints)

    enums = Case(
        "pydantic/features/enum/validate",
        validate,
        "StrEnum, str-Enum and plain enum fields, with and without use_enum_values: members, "
        "values, wrong values, other enums' members.",
    )
    enum_inputs = [Color.RED, Color.GREEN, Mode.AUTO, Mode.OFF, Level.LOW, Level.HIGH, "red", "auto",
                   "off", "RED", 1, 2, 1.0, "1", 3, None, True]  # fmt: skip
    for model in ("EnumFields", "EnumValues"):
        for field in ("color", "mode", "level"):
            _calls(
                enums,
                model,
                [(f"{field}={v!r}", {field: v}) for v in enum_inputs],
                ("python", "strict"),
            )
        for text in ('{"color": "green"}', '{"mode": "off"}', '{"level": 2}', '{"level": "2"}',
                     '{"color": "blue"}', '{"level": 2.0}', "{}"):  # fmt: skip
            _calls(enums, model, [(text, text)], ("json", "json_strict"))
    for passed_field, passed_value in (("passed_path", "/srv/x"), ("passed_path", 1),
                                       ("passed_uuid", str(UUID(int=1))), ("passed_uuid", "x")):  # fmt: skip
        passed_text = json.dumps({passed_field: passed_value})
        _calls(enums, "EnumKinds", [(passed_text, passed_text)], ("json", "json_strict"))
    for kind_field in ("plain", "str_mixin", "str_enum", "int_enum", "passed"):
        for kind_value in ("red", "auto", "RED", "z", 1, 2, 2.0, 1.5, True, None, "1", 10**400):
            kind_text = json.dumps({kind_field: kind_value})
            _calls(enums, "EnumKinds", [(kind_text, kind_text)], ("json", "json_strict"))
            _calls(
                enums,
                "EnumKinds",
                [(f"{kind_field}={kind_value!r}", {kind_field: kind_value})],
                ("python", "strict"),
            )
    for text in ('{"level": 1}', '{"level": 3}', '{"level": "1"}'):
        _calls(enums, "BeforeModelEnum", [(text, text)], ("json", "json_strict"))
    cases.append(enums)

    unions = Case(
        "pydantic/features/union/validate",
        validate,
        "Smart unions of scalars in both orders, of models and of containers, and a union with a "
        "discriminator: which member wins, and the errors of every member.",
    )
    union_inputs = [0, 1, 1.0, 1.5, "1", "1.5", "x", True, None, b"1", [1], 10**30, math.nan]
    for field in ("int_str", "str_int", "float_int", "int_float", "bool_int", "none_mixed"):
        _calls(
            unions,
            "UnionScalars",
            [(f"{field}={v!r}", {field: v}) for v in union_inputs],
            ("python", "strict"),
        )
        for text in ("1", "1.0", '"1"', "true", "null", "[1]"):
            _calls(
                unions,
                "UnionScalars",
                [(f"{field}={text}", _json_object(field, text))],
                ("json", "json_strict"),
            )
    pets = [{}, {"kind": "cat"}, {"kind": "dog"}, {"name": "max"}, {"lives": 3}, {"kind": "cow"},
            {"kind": "dog", "lives": 1}, {"lives": "x"}, {"kind": 1}, Cat(), Dog(name="d"), "cat", None]  # fmt: skip
    _calls(unions, "UnionModels", [(f"pet={v!r}", {"pet": v}) for v in pets], ("python", "strict"))
    _calls(unions, "Tagged", [(f"pet={v!r}", {"pet": v}) for v in pets], ("python", "strict"))
    for text in (
        '{"kind": "dog", "name": 5}',
        '{"kind": "cat"}',
        '{"name": "x"}',
        '{"kind": "cow"}',
        "[]",
    ):
        _calls(unions, "UnionModels", [(f"pet json {text}", _json_object("pet", text))], ("json",))
        _calls(unions, "Tagged", [(f"pet json {text}", _json_object("pet", text))], ("json",))
    scored: list[tuple[str, Any]] = [
        ("pair a b c", {"pair": {"a": {"n": 2}, "b": {"n": 1}, "c": 3}}),
        ("pair a b", {"pair": {"a": {"n": 2}, "b": {"n": 1}}}),
        ("pair b float", {"pair": {"a": {"n": 2}, "b": {"n": 1.5}}}),
        ("pair b flag", {"pair": {"a": {"n": 2}, "b": {"n": 1, "flag": True}, "c": 3}}),
        ("lists 1.0 2", {"lists": [1.0, 2]}),
        ("lists 1 2", {"lists": [1, 2]}),
        ("lists 1 x", {"lists": [1, "x"]}),
        ("lists 1.5", {"lists": [1.5, "2"]}),
        ("path_or_str empty", {"path_or_str": ""}),
        ("path_or_str a", {"path_or_str": "a/b"}),
        ("path_or_str path", {"path_or_str": Path("/srv/x")}),
    ]
    _calls(unions, "ScoredUnions", scored, ("python", "strict"))
    for text in (
        '{"lists": [1.0, 2]}',
        '{"path_or_str": ""}',
        '{"pair": {"a": {"n": 2}, "b": {"n": 1}, "c": 3}}',
    ):
        _calls(unions, "ScoredUnions", [(f"json {text}", text)], ("json",))
    sources: list[Any] = [(1, 2), (Cat(), {"kind": "dog"}), (Cat(), {}), (Dog(), {"name": "x"}),
                          ({"kind": "cat"}, {}), (Cat(), {"kind": "dog"}, 1)]  # fmt: skip
    _calls(unions, "Tagged", [(f"pet={v!r}", {"pet": v}) for v in sources], ("python",))
    items: list[tuple[str, Any]] = [
        ("items ok", {"items": [{"kind": "cat"}, {"kind": "dog", "name": "d"}]}),
        ("items no tag", {"items": [{"n": 1}]}),
        ("items bad tag", {"items": [{"kind": "cow"}, {"kind": "cat"}]}),
        ("items not a dict", {"items": [1, None]}),
        ("by_key", {"by_key": {"a": {"kind": "dog"}, "b": {"lives": 2}}}),
        ("maybe none", {"maybe": None}),
        ("maybe cat", {"maybe": {"kind": "cat", "lives": "x"}}),
        ("maybe no tag", {"maybe": {}}),
    ]
    _calls(unions, "TaggedItems", items, ("python", "strict"))
    for text in (
        '{"items": [{"n": 1}]}',
        '{"items": [{"kind": "dog"}, 3]}',
        '{"maybe": {"kind": "x"}}',
    ):
        _calls(unions, "TaggedItems", [(f"json {text}", text)], ("json",))
    members = [{"n": "x"}, 5, {"n": 1}, None]
    _calls(
        unions, "ValidatedUnion", [(f"member={v!r}", {"member": v}) for v in members], ("python",)
    )
    _calls(unions, "ValidatedUnion", [("json member", '{"member": {"n": "x"}}')], ("json",))
    shapes = [[1, 2], {"a": 1}, (1,), {"a": "x"}, ["x"], "ab", 5]
    _calls(unions, "UnionModels", [(f"shape={v!r}", {"shape": v}) for v in shapes], ("python",))
    cases.append(unions)

    containers = Case(
        "pydantic/features/containers/validate",
        validate,
        "list, tuple (variadic and of two positions), set, dict with str and int keys: every "
        "kind of container, item errors with their locations, lax item conversions.",
    )
    sequences = [[], [1, 2], (1, 2), {1, 2}, frozenset({2}), [1, "x", 3.5, None], "ab", {"a": 1}, 5, None,
                 [1, 1, 2], [True, 1.0, "3"]]  # fmt: skip
    iterated: list[Any] = [Inner(a=1), ExtraAllow(a=1, q=2), Frozen(), Numbers([3])]
    for field in ("items", "variadic", "pair", "numbers"):
        _calls(
            containers,
            "Containers",
            [(f"{field}={v!r}", {field: v}) for v in iterated],
            ("python", "strict"),
        )
    _calls(containers, "ListBounds", [("items=Containers()", {"items": Containers()})], ("python",))
    unhashable: list[Any] = [
        [[1], {"n": "2"}],
        [(1, [2])],
        [(1, 2), "x"],
        [Inner(a=1)],
        [Frozen()],
        *iterated,
    ]
    for field in ("anyset", "anylist", "anytuple"):
        _calls(
            containers,
            "AnyContainers",
            [(f"{field}={v!r}", {field: v}) for v in unhashable],
            ("python", "strict"),
        )
    for field in ("items", "variadic", "pair", "numbers"):
        _calls(
            containers,
            "Containers",
            [(f"{field}={v!r}", {field: v}) for v in sequences],
            ("python", "strict"),
        )
    _calls(
        containers,
        "Containers",
        [("pair=(1, 2, 3)", {"pair": (1, 2, 3)}), ("pair=[5]", {"pair": [5]})],
    )
    # The order of a set follows ``hash``: of a str and of bytes under PYTHONHASHSEED=0
    # (one, two and four bytes a character, past one SipHash block, the empty string),
    # of a plain enum member its name, of a str or int enum member its value, of a
    # frozenset its items (``frozenset_hash``).
    hashed: list[Any] = [
        ["b", "a", "c", "x", "é", "ж", "😀", ""], ["a" * 9, "a" * 16, "a" * 300, "ab", "ba"],
        ["é", "ü", "ß", "àb", "ÿ", "café", "naïve", "é" * 9, "\x80", "ñ"],
        ["ж", "€", "日本", "ж" * 5, "😀", "a😀", "\U0010ffff", "Ω"],
        [b"x", b"", b"\xff", "x", b"a" * 20], [*Level, *Color, *Priority, *Mode, "a", "b", 1, 2],
        [(1, "a"), ("a", 1), "zz", 3.5, None, True],
        [frozenset(), frozenset({1}), frozenset({"a", "b"}), frozenset({frozenset({2}), 3}),
         (frozenset({1}),), "q", 7, frozenset([-1, 2.5, None])],
    ]  # fmt: skip
    _calls(
        containers,
        "AnyContainers",
        [(f"anyset={v!r}", {"anyset": v}) for v in hashed],
        ("python",),
    )
    _calls(
        containers,
        "BareContainers",
        [(f"bare_frozenset={v!r}", {"bare_frozenset": v}) for v in hashed],
        ("python",),
    )
    for field in (
        "frozen",
        "bounded",
        "bare_frozenset",
        "bare_set",
        "bare_list",
        "bare_tuple",
        "maybe",
    ):
        _calls(
            containers,
            "BareContainers",
            [(f"{field}={v!r}", {field: v}) for v in [*sequences, [[1]], [1, 2, 3]]],
            ("python", "strict"),
        )
    for field in ("bare_dict",):
        _calls(
            containers,
            "BareContainers",
            [(f"{field}={v!r}", {field: v}) for v in [{}, {1: [2]}, {"a": None}, [("a", 1)], "ab"]],
            ("python", "strict"),
        )
    _calls(
        containers,
        "BareContainers",
        # One NaN only: CPython hashes a NaN by its address, so the order of a set that holds
        # a NaN and another item changes from object to object.
        [
            ("floats=[nan]", {"floats": [math.nan]}),
            ("floats=[2.5, 1]", {"floats": [2.5, 1]}),
            ("floats=[inf]", {"floats": [math.inf]}),
        ],
    )
    for text in ('{"frozen": [1, 2, 2]}', '{"frozen": [1, "2"]}', '{"bounded": []}', '{"bounded": [1, 2, 3]}',
                 '{"bare_frozenset": [1, [2]]}', '{"bare_tuple": [1, "x"]}', '{"bare_dict": {"a": [1]}}',
                 '{"frozen": {"a": 1}}', '{"maybe": [3]}', '{"floats": [1, 2.5]}'):  # fmt: skip
        _calls(containers, "BareContainers", [(f"json {text}", text)], ("json", "json_strict"))
    mappings = [{}, {"a": 1}, {"a": "1", "b": "x"}, {1: 2}, {"1": 2.5, 1: 3}, {(1,): 1}, [("a", 1)], None,
                {"a": True}, {"x": 1.0}, {"x": 1.5}]  # fmt: skip
    for field in ("mapping", "by_int"):
        _calls(
            containers,
            "Containers",
            [(f"{field}={v!r}", {field: v}) for v in mappings],
            ("python", "strict"),
        )
    for text in ('{"items": [1, "2", 3.0]}', '{"variadic": [1, 2.5, "3"]}', '{"pair": [1, 2]}',
                 '{"numbers": [3, 1, 3]}', '{"mapping": {"a": 1, "a": 2}}', '{"by_int": {"1": 1, "x": 2}}',
                 '{"by_int": {"01": 1, "1": 2}}', '{"items": {"a": 1}}'):  # fmt: skip
        _calls(containers, "Containers", [(text, text)], ("json", "json_strict"))
    nested = [{"inner": {"a": 1}}, {"inner": {"a": "x"}, "many": [{"a": 1}, {"b": 2}, 3]},
              {"inner": Inner(a=2)}, {"inner": {"a": 1}, "maybe": None}, {"inner": {"a": 1}, "maybe": {"a": "1"}},
              {"inner": [("a", 1)]}, {}, {"inner": None}]  # fmt: skip
    _calls(containers, "Outer", [(repr(v), v) for v in nested], ("python", "strict"))
    _calls(
        containers,
        "Outer",
        [("json nested", '{"inner": {"a": 1, "b": 2}, "many": [{"a": "1"}]}')],
        ("json",),
    )
    roots = [[1, 2], [], ["1"], "x", None, (1,), Numbers([4])]
    _calls(containers, "Numbers", [(repr(v), v) for v in roots], ("python", "strict"))
    _calls(containers, "Numbers", [("json", "[1, 2]"), ("json object", '{"root": [1]}')], ("json",))
    _calls(
        containers, "HasRoot", [(repr(v), {"numbers": v}) for v in ([1], ["x"], Numbers([2]), None)]
    )
    cases.append(containers)

    fields = Case(
        "pydantic/features/fields/validate",
        validate,
        "Required fields, defaults, default factories, validate_default, aliases with and "
        "without populate_by_name, extra forbid, ignore and allow, exclude and frozen fields.",
    )
    extra_kinds = (
        "python extra=ignore",
        "python extra=allow",
        "python extra=forbid",
        "json extra=ignore",
        "json extra=allow",
    )
    for extra_model, extra_input in (
        ("ExtraForbid", {"a": 1, "q": 2}),
        ("ExtraAllow", {"a": 1, "q": 2}),
        ("ExtraIgnore", {"q": 2}),
        ("ExtraNested", {"inner": {"a": 1, "q": 2}, "z": 3}),
    ):
        _calls(
            fields, extra_model, [(repr(extra_input), extra_input)], ("python", *extra_kinds[:3])
        )
        _calls(
            fields,
            extra_model,
            [(repr(extra_input), json.dumps(extra_input))],
            ("json", *extra_kinds[3:]),
        )
    _calls(fields, "Defaults", [(repr(v), v) for v in ({}, {"required": 1}, {"required": "2", "plain": None},
                                                       {"required": 1, "checked": "x"}, {"required": 1, "factory": [3]})])  # fmt: skip
    alias_inputs = [{}, {"from": 1}, {"from_": 1}, {"from": 1, "from_": 2}, {"to": 2}, {"target": 2},
                    {"pv_wh": 1.5}, {"pv_forecast_wh": 2.5}, {"choice": 3.5}, {"pv_wh": "x", "pv_forecast_wh": 1}]  # fmt: skip
    for model in ("Aliases", "AliasesByName"):
        _calls(fields, model, [(repr(v), v) for v in alias_inputs])
        _calls(
            fields, model, [("json from", '{"from": 3, "to": 4, "pv_forecast_wh": 5}')], ("json",)
        )
    conflicts = [
        ("both orders 1", '{"pv_wh": 1, "pv_forecast_wh": 2}'),
        ("both orders 2", '{"pv_forecast_wh": 2, "pv_wh": 1}'),
        ("losing invalid", '{"pv_wh": 1, "pv_forecast_wh": "x"}'),
        ("winning invalid", '{"pv_forecast_wh": 2, "pv_wh": "x"}'),
        ("name and alias", '{"choice": 3, "pv_forecast_wh": 2}'),
        ("alias and name", '{"pv_wh": 1, "choice": 3}'),
        ("name only", '{"choice": 3}'),
        ("from twice", '{"from": 1, "from_": 2, "from": 3}'),
        ("repeated alias", '{"pv_forecast_wh": 2, "pv_wh": 1, "pv_forecast_wh": 4}'),
        ("with an error", '{"to": "x", "pv_forecast_wh": 2, "pv_wh": 1, "zz": 0}'),
    ]
    for model in ("Aliases", "AliasesByName", "AliasesForbid", "AliasesAllow"):
        _calls(fields, model, conflicts, ("json",))
    _calls(fields, "AliasesForbid", [(repr(v), v) for v in alias_inputs])
    _calls(fields, "AliasesAllow", [(repr(v), v) for v in alias_inputs])
    extra_inputs = [{"a": 1}, {"a": 1, "c": 2}, {"c": 3, "a": "x", "d": [1]}, {1: 2}, {"b": None}]
    for model in ("ExtraForbid", "ExtraIgnore", "ExtraAllow"):
        _calls(fields, model, [(repr(v), v) for v in extra_inputs])
        _calls(fields, model, [("json extra", '{"z": 1, "a": 2, "y": [1.5]}')], ("json",))
    _calls(fields, "Excluded", [(repr(v), v) for v in ({}, {"hidden": True, "fixed": "g"})])
    _calls(fields, "ConfigDefaults", [(repr(v), v) for v in ({}, {"b": math.inf}, {"b": "nan"})])
    cases.append(fields)

    aliases = Case(
        "pydantic/features/aliases/validate",
        validate,
        "AliasPath and AliasChoices of names and paths in Python and JSON input (repeated "
        "keys, the extra a path leaves, errors at the path), validate_by_alias, "
        "validate_by_name, populate_by_name and the keywords by_alias and by_name.",
    )
    form_inputs: list[dict[str, Any]] = [
        {"p": 1, "n": 2, "o": 3, "a": [0, 4], "b": {"c": 5}, "r": [6]},
        {"plain": 1, "named": 2, "one": 3, "path": 4, "mixed": 5, "required": 6},
        {"a": [0], "r": [6]}, {"a": "56", "r": "x"}, {"r": ["x"]}, {"b": {"c": 1}, "m": 2, "r": [1]},
        {"m": 2, "d": [{"e": 9}, {"e": 7}], "r": [1]}, {"d": [{"e": 9}], "r": [1]}, {"d": [], "r": [1]},
        {"d": [{"e": "x"}], "r": [1]}, {"r": (1, 2)}, {"r": {0: 5}}, {"r": b"\x05"},
        {"r": [1], "a": {1: 8}}, {"r": [1], "a": (7, -1)}, {}, {"r": None}, {"r": [1], "b": {"c": "q"}},
        {"r": [1], "a": [1, 2, 3], "d": ({"e": 4},)}, {"r": [1], "b": [{"c": 1}]},
    ]  # fmt: skip
    form_texts = [
        '{"p": 1, "n": 2, "o": 3, "a": [0, 4], "b": {"c": 5}, "r": [6]}', '{"r": [1], "r": [2]}',
        '{"b": {"c": 1}, "b": 2, "r": [1]}', '{"b": {"c": 1, "c": 2}, "r": [0]}',
        '{"b": {"c": 1}, "m": 2, "r": [1]}', '{"r": {"0": 5}}', '{"a": [0, "x"], "r": [1]}',
        '{"d": [{"e": 9}, {"e": 7}], "r": [1]}', '{"m": 3, "d": [{"e": 9}], "m": 4, "r": [1]}',
        '{"r": [1], "a": [1, 2], "b": {"c": 3}, "a": [5]}', "{}", '{"plain": 1, "r": [1]}',
        '{"r": [1], "a": [1, 2], "a": [3, 4]}', '{"r": [1], "b": {"c": 1}, "b": {"x": 2}}',
        '{"r": [1], "required": 2, "path": 3}', '{"d": [{"e": 1}, {"e": 2}], "d": [{"x": 0}], "r": [1]}',
    ]  # fmt: skip
    deep_alias_inputs: list[tuple[str, Any]] = [
        ("{}", {}), ("x=1", {"x": 1}), ("x=[1]", {"x": [1]}), ("x=[[1]]", {"x": [[1]]}),
    ]  # fmt: skip
    _calls(aliases, "DeepAlias", deep_alias_inputs, ("python",))
    _calls(
        aliases, "DeepAlias", [(label, json.dumps(v)) for label, v in deep_alias_inputs], ("json",)
    )
    for model in ("AliasForms", "AliasFormsAllow", "AliasFormsByName"):
        _calls(aliases, model, [(repr(v), v) for v in form_inputs])
        _calls(aliases, model, [(f"json {t}", t) for t in form_texts], ("json",))
    by_inputs: list[dict[str, Any]] = [
        {"xa": 1}, {"x": 1}, {"xa": 1, "x": 2}, {"x": 1, "y1": 2}, {"x": 1, "yp": [3]}, {"x": 1, "y": 4},
        {"xa": 5, "y1": 6, "yp": [7], "y": 8}, {},
    ]  # fmt: skip
    keywords = ["", " by_alias=False by_name=True", " by_name=False", " by_name=True",
                " by_alias=True by_name=False", " by_alias=False", " by_alias=True"]  # fmt: skip
    for model in ("ValidateByName", "ValidateByBoth", "ValidateAliasOff", "PopulateAliasOff"):
        for keyword in keywords:
            _calls(aliases, model, [(repr(v), v) for v in by_inputs], (f"python{keyword}",))
            _calls(aliases, model, [(json.dumps(v), json.dumps(v)) for v in by_inputs[:4]],
                   (f"json{keyword}",))  # fmt: skip
    for keyword in keywords[1:]:
        _calls(
            aliases, "AliasForms", [(repr(v), v) for v in form_inputs[:2]], (f"python{keyword}",)
        )
        _calls(
            aliases, "AliasForms", [(f"json {t}", t) for t in form_texts[:2]], (f"json{keyword}",)
        )
    for keyword in keywords:
        _calls(
            aliases,
            "AliasesByName",
            [("from and from_", {"from": 1, "from_": 2, "to": 3, "pv_wh": 4.0})],
            (f"python{keyword}",),
        )
        _calls(aliases, "ByNameHolder", [("inner x", {"inner": {"x": 1}}), ("inner xa", {"inner": {"xa": 2}})],
               (f"python{keyword}",))  # fmt: skip
    cases.append(aliases)

    validators = Case(
        "pydantic/features/validators/validate",
        validate,
        "field validators before, after, wrap and plain, two after validators in order, "
        "AfterValidator, a validator of several fields and of '*', model validators before, "
        "after and wrap in order; ValueError and AssertionError in each.",
    )
    field_inputs = [{"before": " 5 "}, {"before": "none"}, {"before": "x"}, {"after": -1}, {"after": 13},
                    {"after": 20}, {"after": 60}, {"after": "4"}, {"wrap": "x"}, {"wrap": 3.5}, {"wrap": "7"},
                    {"plain": "abc"}, {"plain": 5}, {"plain": 5.0}, {"plain": None}, {"pair_a": ""},
                    {"pair_a": "", "pair_b": ""}, {"annotated": "  "}, {"annotated": ""}, {"annotated": 5},
                    {"after": -1, "wrap": None, "plain": [], "pair_b": ""}]  # fmt: skip
    _calls(
        validators, "FieldValidators", [(repr(v), v) for v in field_inputs], ("python", "strict")
    )
    _calls(
        validators,
        "FieldValidators",
        [("json", '{"after": "3", "plain": "abcd", "wrap": "q"}')],
        ("json",),
    )
    _calls(
        validators,
        "StarValidator",
        [(repr(v), v) for v in ({}, {"a": " "}, {"a": " ", "b": ""}, {"b": 1})],
    )
    model_inputs = [{}, {"a": 1, "b": 2}, [3, 4], "5,6", "zero", {"a": 6, "b": 6}, {"a": 1, "b": -1},
                    [1], "x", None, {"a": "x"}]  # fmt: skip
    _calls(validators, "ModelValidators", [(repr(v), v) for v in model_inputs])
    _calls(
        validators, "ModelValidators", [("json list", "[2, 3]"), ("json text", '"7,8"')], ("json",)
    )
    _calls(
        validators,
        "GrowAfter",
        [(repr(v), v) for v in ({"xs": [1]}, {"xs": [7]}, {"xs": [1, 2, 3]})],
    )
    _calls(validators, "ReturnsOther", [(repr(v), v) for v in ({"n": 5}, {"n": 1})])
    cases.append(validators)

    serialization = Case(
        "pydantic/features/serialization/validate",
        validate,
        "computed fields and a field serializer, and the dumps of floats, bytes, enums, "
        "tuples, sets, paths and nested values in both modes.",
    )
    _calls(
        serialization,
        "Computed",
        [(repr(v), v) for v in ({}, {"width": 0.1, "height": 0.2, "tags": ["a", "b"]})],
    )
    dumped_inputs = [{}, {"number": math.nan}, {"number": math.inf, "count": 10**30}, {"number": 1e16},
                     {"number": 1e-7, "raw": b"a\"\\\n\x7f"}, {"text": "é \x00\"\\/"},
                     {"numbers": set([-1, 7, 3, 100, 0])}, {"numbers": [5, 2**40, -(2**40)]},
                     {"mapping": {"f": 0.1, "t": (1, "x"), "s": {"a"}, "n": None, "b": b"x", "e": Color.RED}},
                     {"inner": {"a": 1}, "path": "rel/p"}, {"number": 123456789.0, "count": -5}, {"raw": b"\xff"}]  # fmt: skip
    _calls(serialization, "Dumped", [(repr(v), v) for v in dumped_inputs])
    special = [math.nan, math.inf, -math.inf, 1.5, 2.0]
    for model in ("SerializerReturns", "SerializerReturnsConstants"):
        returns = [{key: value for key in SerializerReturns.model_fields} for value in special]
        _calls(serialization, model, [(f"all={v['typed']!r}", v) for v in returns])
    _calls(serialization, "ComputedInfo", [("{}", {}), ("x=5", {"x": 5})])
    raising_inputs = [{}, {"n": 0}, {"tag": "bad"}, {"n": 0, "tag": "bad"}]
    _calls(serialization, "Raising", [(repr(v), v) for v in raising_inputs])
    unprintable = {"x": NeedsField.model_construct()}  # type: ignore[call-arg]
    _calls(serialization, "IntField", [("x=NeedsField.model_construct()", unprintable)])
    # ``1 / n`` rounded once: past 2**53, in the subnormals and down to zero (half of the
    # smallest subnormal rounds to even). ``2**1074 * 20 // 51`` gives 2.55 smallest
    # subnormals: 3 rounded once, 2 rounded first to quarters and then to even.
    quotients = [2, 3, -7, 2**53 + 1, 3**640, 3**660, 2**1074, 2**1075, -(2**1080)]
    quotients.append(2**1074 * 20 // 51)
    _calls(serialization, "Raising", [(f"n={n}", {"n": n}) for n in quotients])
    cases.append(serialization)
    descriptions = Case(
        "pydantic/features/describe",
        describe,
        "model_fields, model_computed_fields and the decorators of the feature models, as "
        "the Rust declarations state them.",
    )
    for model in ("Computed", "SerializerReturns", "SerializerReturnsConstants", "ComputedInfo",
                  "BareContainers", "AliasForms", "AliasFormsByName", "ValidateByName",
                  "ValidateAliasOff", "PopulateAliasOff", "Aliases",
                  "AnnotatedFieldInfo"):  # fmt: skip
        descriptions.call(model, model)
    cases.append(descriptions)
    reprs = Case(
        "pydantic/features/repr_str",
        repr_str,
        "repr and str: the computed fields are fetched before the fields are written.",
    )
    for repr_model, repr_input, repr_label in (
        ("ReprOrder", unprintable, "x=NeedsField.model_construct()"), ("ReprOrder", {"x": 1}, "x=1"),
        ("ReprOrder", {}, "{}"), ("Raising", {"n": 0}, "n=0"), ("Computed", {"tags": ["a"]}, "tags"),
        ("AnyField", {"x": 10**4300}, "x=10**4300"), ("AnyField", {"x": -(10**4300) + 1}, "x=-10**4300+1"),
        ("AnyField", {"x": [{"k": 10**4300}]}, "x=[{'k': 10**4300}]"),
    ):  # fmt: skip
        reprs.call(f"{repr_model} {repr_label}", repr_model, encode(repr_input))
    cases.append(reprs)
    root_case = Case(
        "pydantic/features/root/validate",
        validate,
        "RootModel: the root validated, dumped as the dumps of the root, errors located "
        "without 'root', a root validator, a root model as a field.",
    )
    for root_model, root_data in (
        ("Numbers", [1, "2"]), ("Numbers", [1, "x"]), ("Numbers", "x"), ("Numbers", Numbers([3])),
        ("Numbers", {"root": [1]}), ("Series", {"a": [1, None], "b": "x"}), ("Series", {"a": [1], "b": [1, 2]}),
        ("Series", {"a": [None, "s", 2.5]}), ("Series", {"a": 1}), ("Series", []),
        ("HasRoot", {}), ("HasRoot", {"numbers": [4, "5"]}), ("HasRoot", {"numbers": Numbers([6])}),
        ("HasRoot", {"numbers": ["x"]}), ("HasRoot", {"numbers": {"root": [1]}}),
    ):  # fmt: skip
        _calls(root_case, root_model, [(repr(root_data), root_data)], ("python", "strict"))
    for root_model, root_text in (("Numbers", "[1, 2]"), ("Numbers", '["1"]'), ("Series", '{"a": [1], "b": "x"}'),
                                  ("HasRoot", '{"numbers": [7]}')):  # fmt: skip
        _calls(root_case, root_model, [(root_text, root_text)], ("json", "json_strict"))
    cases.append(root_case)
    generics = Case(
        "pydantic/features/generic/validate",
        validate,
        "Generic models: a bound type variable (validated as the bound, dumped by inference), "
        "an unbound and a constrained one, the parametrized alias, a subclass that fixes the "
        "variable, and fields of each that take instances of the others.",
    )
    window = {"start": 1, "value": 2.5}
    for generic_model, generic_data in (
        ("Windows", {"windows": [window]}), ("Windows", {"windows": [ValueWindow(start=1, value=2.5)]}),
        ("Windows", {"windows": [{"start": "x"}]}), ("Windows", {"windows": [1]}),
        ("Windows[ValueWindow]", {"windows": [window]}),
        ("Windows[ValueWindow]", {"windows": [Window(start=1)]}),
        ("Windows[ValueWindow]", {"windows": [{"value": "x"}]}),
        ("ValueWindows", {"windows": [window]}), ("ValueWindows", {"windows": [Window(start=1)]}),
        ("Pair", {"item": [1, "a"], "num": "x"}), ("Pair", {"num": 1}), ("Pair", {"num": 1.5}),
        ("Pair", {"num": True}), ("Pair[int, str]", {"item": "3", "num": "x"}),
        ("Pair[int, str]", {"item": "x", "num": 2}),
        ("GenericFields", {"plain": Windows[ValueWindow](windows=[ValueWindow(start=2)])}),
        ("GenericFields", {"plain": ValueWindows(windows=[ValueWindow(start=2)])}),
        ("GenericFields", {"alias": Windows(windows=[Window(start=3)])}),
        ("GenericFields", {"alias": Windows(windows=[])}),
        ("GenericFields", {"alias": ValueWindows(windows=[])}),
        ("GenericFields", {"sub": Windows[ValueWindow](windows=[])}),
        ("GenericFields", {"sub": {"windows": [window]}}),
        ("GenericFields", {"alias": {"windows": [{"start": "x"}]}}),
        ("Constrained", {"x": ValueWindow(start=1, value=2.5)}), ("Constrained", {"x": Window(start=1)}),
        ("Constrained", {"x": {"start": 2, "value": 1.5}}), ("Constrained", {"x": "s"}),
        ("Constrained", {"x": 1}), ("Constrained", {"items": [ValueWindow(start=3), "t", Window()]}),
    ):  # fmt: skip
        _calls(generics, generic_model, [(repr(generic_data), generic_data)])
    for generic_model, generic_text in (
        ("Windows", '{"windows": [{"start": 1, "value": 2.5}]}'),
        ("Windows[ValueWindow]", '{"windows": [{"start": 1, "value": 2.5}]}'),
        ("Pair", '{"num": "x"}'),
        ("Constrained", '{"x": {"start": 2, "value": 1.5}, "items": ["t", {"start": 1}]}'),
    ):  # fmt: skip
        _calls(generics, generic_model, [(generic_text, generic_text)], ("json", "json_strict"))
    cases.append(generics)
    generic_classes = Case(
        "pydantic/features/generic/generic_class",
        generic_class,
        "__name__, __qualname__ and the field annotations of the generic classes.",
    )
    for generic_name in GENERIC_CLASSES:
        generic_classes.call(generic_name, generic_name)
    cases.append(generic_classes)
    generic_equal = Case(
        "pydantic/features/generic/equal_across",
        equal_across,
        "== between instances of the origin, the parametrized alias and a subclass (pydantic "
        "compares the origin of a parametrized class), and isinstance across them.",
    )
    for first_model, second_model in (
        ("Windows", "Windows[ValueWindow]"), ("Windows[ValueWindow]", "ValueWindows"),
        ("Windows", "ValueWindows"), ("Windows", "Windows"), ("Pair", "Pair[int, str]"),
    ):  # fmt: skip
        pair_data: list[tuple[dict[str, Any], dict[str, Any]]] = [({}, {})]
        pair_data.append(
            ({"num": 1}, {"num": 1})
            if first_model.startswith("Pair")
            else ({"windows": [window]}, {"windows": [window]})
        )
        for first_data, second_data in pair_data:
            generic_equal.call(
                f"{first_model} {first_data!r} == {second_model} {second_data!r}",
                first_model,
                encode(first_data),
                second_model,
                encode(second_data),
            )
    cases.append(generic_equal)
    factories = Case(
        "pydantic/features/factories/validate",
        validate,
        "A default factory and a private attribute factory that raise OSError: the exception "
        "leaves validation as it is.",
    )
    _calls(factories, "FactoryRaises", [("{}", {}), ("x=1", {"x": 1})])
    _calls(factories, "PrivateRaises", [("{}", {})])
    _calls(factories, "FactoryRaises", [("{}", "{}")], ("json",))
    cases.append(factories)
    huge_errors = Case(
        "pydantic/features/huge_int/validate",
        validate,
        'An int past 4300 digits has no repr: an error shows it as "<unprintable int object>", '
        "its dumps write all digits.",
    )
    _calls(huge_errors, "StrField", [("x=10**4300", {"x": 10**4300})])
    _calls(huge_errors, "IntBounds", [("gt=-(10**4300)", {"gt": -(10**4300)})])
    _calls(huge_errors, "AnyField", [("x=10**4300", {"x": 10**4300})])
    cases.append(huge_errors)
    declaration_case = Case(
        "pydantic/features/declared",
        declared,
        "The SchemaError of a declaration inside every validator around the refused one, "
        "after pydantic's own exceptions; the order of the constraints pydantic-core builds.",
    )
    for declaration in DECLARED:
        declaration_case.call(declaration, declaration)
    cases.append(declaration_case)

    assignment = Case(
        "pydantic/features/assign",
        assign,
        "validate_assignment, a model validator after it, frozen models and fields, assignment "
        "without validation, unknown attributes.",
    )
    for field, value in (
        ("low", 5),
        ("low", 20),
        ("low", "x"),
        ("high", "3"),
        ("high", -1),
        ("other", 1),
    ):
        assignment.call(f"Assigned {field}={value!r}", "Assigned", {}, field, encode(value))
    for field, value in (("shown", "2"), ("shown", "x"), ("hidden", "yes"), ("fixed", "g")):
        assignment.call(f"Excluded {field}={value!r}", "Excluded", {}, field, encode(value))
    assignment.call("Frozen a=1", "Frozen", {}, "a", 1)
    for nan_value in (math.nan, 1.5):
        assignment.call(f"SelfAfterNan n={nan_value!r}", "SelfAfterNan", {}, "n", encode(nan_value))
    assignment.call("IntField x='not validated'", "IntField", {"x": 1}, "x", "not validated")
    assignment.call("IntField y=1", "IntField", {"x": 1}, "y", 1)
    assignment.call("ExtraAllow c=1", "ExtraAllow", {}, "c", 1)
    # A read-only property raises AttributeError before any validator, after the frozen check.
    for computed_target, computed_value in (
        ("AssignComputed", 4), ("AssignComputed", "x"), ("NeedsField", 4), ("FrozenComputed", 4),
    ):  # fmt: skip
        assignment.call(
            f"{computed_target} doubled={computed_value!r}",
            computed_target,
            {"required": 1} if computed_target == "NeedsField" else {},
            "doubled",
            encode(computed_value),
        )
    for target, start, attribute, assigned in (
        ("GrowAfter", {}, "xs", [1]),
        ("GrowAfter", {}, "xs", [3, 4]),
        ("GrowAfter", {}, "xs", [7]),
        ("GrowAfter", {}, "xs", "x"),
        ("ReturnsOther", {}, "n", 5),
        ("ReturnsOther", {}, "n", 1),
        ("Chained", {}, "n", 5),
        ("Chained", {}, "n", 1),
        ("WrapCopy", {}, "n", 5),
        ("FailWrap", {}, "n", 5),
        ("WrapAssign", {}, "n", "3"),
        ("WrapAssign", {}, "n", "x"),
        ("Privates", {}, "_cache", 2),
        ("Privates", {}, "_other", None),
        ("Privates", {}, "other", None),
        ("Privates", {}, "x", "3"),
        ("PrivatesFrozen", {}, "_cache", 2),
        ("PrivatesFrozen", {}, "_other", None),
        ("PrivatesFrozen", {}, "x", 2),
        ("PrivateComputed", {}, "_y", 2),
        ("ClassVars", {}, "config", "other"),
        ("ClassVars", {}, "_hidden", 2),
        ("ClassVars", {}, "n", "3"),
        ("ClassVarsFrozen", {}, "config", "other"),
        ("ClassVarsFrozen", {}, "n", 1),
        ("ClassVarsChild", {}, "config", "other"),
        ("ClassVarsChild", {}, "m", "4"),
    ):
        assignment.call(
            f"{target} {attribute}={assigned!r}", target, start, attribute, encode(assigned)
        )
    cases.append(assignment)
    core_assignment = Case(
        "pydantic/features/validate_assignment",
        validate_assignment,
        "__pydantic_validator__.validate_assignment: also without validate_assignment in the "
        "config and on a frozen model; frozen fields and unknown attributes.",
    )
    for target, attribute, assigned in (
        ("IntField", "x", "5"), ("IntField", "x", "x"), ("IntField", "y", 1),
        ("Frozen", "a", "5"), ("Frozen", "a", "x"), ("Frozen", "b", 1),
        ("Excluded", "fixed", "g"), ("Excluded", "shown", "2"), ("ExtraAllow", "c", 1),
        ("Assigned", "low", 5), ("Assigned", "low", 20), ("Privates", "_cache", 2),
        ("ReturnsOther", "n", 5), ("ReturnsOther", "n", 1), ("Chained", "n", 5), ("Chained", "n", 1),
        ("WrapCopy", "n", 5), ("FailWrap", "n", 5), ("WrapAssign", "n", "3"), ("WrapAssign", "n", "x"),
        ("GrowAfter", "xs", [1]), ("GrowAfter", "xs", [7]),
        ("OtherThenMark", "n", 4), ("OtherThenMark", "n", 5), ("OtherThenMark", "n", 6),
    ):  # fmt: skip
        core_assignment.call(
            f"{target} {attribute}={assigned!r}", target, {"x": 1} if target == "IntField" else {},
            attribute, encode(assigned),
        )  # fmt: skip
    cases.append(core_assignment)
    subclasses = Case(
        "pydantic/features/subclass/validate",
        validate,
        "An instance of a subclass where its base is expected, with each "
        "revalidate_instances, at the top and in fields, lax and strict; a model nested in "
        "a class as the input of an int field (input_type is its __qualname__).",
    )
    child = Child(a=1, b="t")
    for target, instance in (
        ("Parent", child), ("Parent", Parent(a=2)), ("Child", Parent(a=2)),
        ("ParentAlways", ChildAlways(a=3, b="t")), ("ParentAlways", ParentAlways(a=4)),
        ("ParentSubclass", ChildSubclass(a=5, b="t")), ("ParentSubclass", ParentSubclass(a=6)),
        ("ParentFields", {"x": child, "u": child, "items": [child, Parent()],
                          "always": ChildAlways(b="t")}),
        ("ParentFields", {"x": ParentAlways()}),
        ("ParentSubclass", ParentSubclass.model_construct(a="4")),  # type: ignore[arg-type]
        ("ParentAlways", ParentAlways.model_construct(a="4")),  # type: ignore[arg-type]
        ("Parent", Parent.model_construct(a="4")),  # type: ignore[arg-type]
        ("IntField", {"x": Holder.Nested(x=2)}),
    ):  # fmt: skip
        for kind in ("python", "strict"):
            subclasses.call(f"{target} {kind} {instance!r}", target, encode(instance), kind)
    cases.append(subclasses)
    attributes = Case(
        "pydantic/features/class_attributes",
        class_attributes,
        "__module__, __qualname__ and __doc__ of a class, a class nested in another and a "
        "class of create_model without a docstring.",
    )
    for name in CLASSES:
        attributes.call(name, name)
    cases.append(attributes)
    enum_classes = Case(
        "pydantic/features/enum_attributes",
        enum_attributes,
        "__module__, __qualname__ and __doc__ of enum classes, also of the functional API "
        "without a docstring; repr of the class and of Optional and list of it.",
    )
    for enum_name in [*ENUMS, "Bare"]:
        enum_classes.call(enum_name, enum_name)
    cases.append(enum_classes)
    class_reprs = Case(
        "pydantic/features/class_repr",
        class_repr,
        "repr(type(value)) of every kind of value, and repr of UUID, Path and of the exception "
        "classes of pydantic and pydantic-core.",
    )
    typed_values: list[Any] = [None, True, 1, 2**70, 1.5, "a", b"a", [1], (1,), {"a": 1},
                               {1: 2}, {1}, frozenset({1}), Color.RED, Mode.AUTO, Level.LOW,
                               Priority.LOW, Extreme.INF, UUID(int=1), Path("/a"),
                               PurePosixPath("/a")]  # fmt: skip
    for typed in typed_values:
        class_reprs.call(f"type({typed!r})", encode(typed), None)
    for name in [*_EXT_CLASSES, *_EXCEPTION_CLASSES]:
        class_reprs.call(name, None, name)
    cases.append(class_reprs)
    aliased = Case(
        "pydantic/features/aliased_dumps",
        aliased_dumps,
        "to_jsonable_python (by_alias=True by default) and TypeAdapter dumps of models with "
        "aliased fields and an aliased computed field, under each dump option.",
    )
    alias_options: list[dict[str, Any]] = [
        {}, {"by_alias": True}, {"by_alias": False}, {"by_alias": True, "warnings": False},
        {"by_alias": True, "exclude_none": True}, {"exclude_none": True},
        {"by_alias": True, "include": encode({"from_"})}, {"by_alias": True, "exclude": encode({"y"})},
        {"exclude_unset": True}, {"exclude_defaults": True, "by_alias": True},
        {"round_trip": True, "by_alias": True},
    ]  # fmt: skip
    for aliased_model, aliased_data in (("TransitionShaped", {"from": "a"}),
                        ("TransitionShaped", {"from": "b", "transition_costs": 1.5}),
                        ("AliasedComputed", {"X": 3}), ("AliasedComputed", {})):  # fmt: skip
        for alias_option in alias_options:
            aliased.call(
                f"{aliased_model} {aliased_data!r} {alias_option!r}",
                aliased_model,
                encode(aliased_data),
                alias_option,
            )
    cases.append(aliased)
    direct_case = Case(
        "pydantic/features/direct",
        direct,
        "Calls of the direct API by name: PydanticKnownError's check of a number context, "
        "the by_alias and by_name check of TypeAdapter, and more.",
    )
    for direct_name in DIRECT:
        direct_case.call(direct_name, direct_name)
    cases.append(direct_case)
    iterables = Case(
        "pydantic/features/iterable/validate",
        validate,
        "An iterable that is no sequence of pydantic-core in a list, a tuple and a set: "
        "items in lax mode, the type error with the object as input in strict mode.",
    )
    sample_inputs: list[tuple[str, Any]] = [
        ("rates", {"rates": Samples(0.5, 1.0)}), ("pair", {"pair": Samples(0.25)}),
        ("unique", {"unique": Samples(1.0, 1.0)}), ("rates bad item", {"rates": Samples("x")}),
        ("short too long", {"short": Samples(1.0, 2.0)}), ("marked null", {"marked": None}),
        ("marked list", {"marked": [0.25]}),
        ("rates rows", {"rates": Shelf.Rows(0.5)}), ("rates rows bad item", {"rates": Shelf.Rows("x")}),
        ("pair rows", {"pair": Shelf.Rows(0.25)}), ("unique rows", {"unique": Shelf.Rows(1.0)}),
    ]  # fmt: skip
    _calls(iterables, "SampledRates", sample_inputs, ("python", "strict"))
    marked_inputs = [("marked null", {"marked": None}), ("marked list", {"marked": [0.25]})]
    _calls(
        iterables,
        "SampledRates",
        [(label, json.dumps(v)) for label, v in marked_inputs],
        ("json", "json_strict"),
    )
    cases.append(iterables)
    orders = Case(
        "pydantic/features/order",
        order,
        "a < b, a <= b, a > b and a >= b of numbers, str, bytes, tuples, lists, sets, enums, "
        "UUID and Path, extension objects (the reflected operation, an order of which all "
        "four comparisons are false, a comparison that raises), and the TypeError or other "
        "exception where Python raises.",
    )
    # Two NaN objects where both sides hold one: the recorder passes the objects as they
    # are, and a tuple compares an object equal to itself.
    nan = math.nan
    ordered_pairs: list[tuple[Any, Any]] = [
        (1, 2.5), (True, 0.5), (2**70, 1e21), (10**400, math.inf), (nan, 1), (1, 1.0),
        ("a", "b"), ("ab", "a"), ("é", "z"), ("", "\x00"), (Color.RED, "s"), (Mode.AUTO, "auto"),
        (Priority.LOW, 2), (Level.LOW, Level.HIGH), (Extreme.INF, 1),
        (b"a", b"b"), (b"ab", b"a"), (b"", b"\x00"), (b"\xff", b"a"), ("a", b"a"),
        ((1, 2), (1, 3)), ((1, 2), (1,)), ((1,), (1, "a")), ((1, "a"), (1, 2)), ((), ()),
        ((1, 2), (1, 2.0)), ((float("nan"),), (float("nan"),)), (("a", [1]), ("a", [2])), ((1,), [1]),
        ([1, 2], [1, 3]), ([2], [1, 5]), ([], [0]), ([1, None], [1, None]), ([None], [1]),
        ([{1}], [{1, 2}]), ([Celsius(1.0)], [Celsius(2.0)]), ([Celsius(nan)], [Celsius(1.0)]),
        ({1, 2}, set([1, 2, 3])), ({1}, {2}), ({1, 2}, {2, 1}), ({1}, frozenset({1, 2})),
        (frozenset({1, 2}), {1}), ({1}, [1]), (set(), set()),
        (None, None), ({"a": 1}, {"a": 1}), (1, "a"), ("a", 1), (1, None),
        (UUID(int=1), UUID(int=2)), (UUID(int=2), UUID(int=2)), (UUID(int=1), "a"),
        (Path("a/b"), Path("a/c")), (Path("a/b"), Path("a-b")), (Path("a"), Path("a/b")), (Path("/x"), Path("x")),
        (Path("b"), PurePosixPath("a")), (Path("a"), "a"), (Celsius(1.0), Celsius(2.0)),
        (Left(), Right()), (Right(), Left()), (Right(), Right()), (Left(), Left()),
        (Partial(), Partial()), (Partial(), Left()), ([Left()], [Right()]), (_stamp(), _stamp()),
        ([_stamp()], [_stamp()]),
    ]  # fmt: skip
    for left, right in ordered_pairs:
        for op in _ORDER_OPS:
            orders.call(f"{left!r} {op} {right!r}", encode(left), encode(right), op)
    cases.append(orders)
    bounds = Case(
        "pydantic/features/order/validate",
        validate,
        "Bounds of tuples, bytes, lists and frozensets that the validators of _validators.py "
        "check: met, not met, and not comparable.",
    )
    bound_inputs: list[tuple[str, Any]] = [
        ("pair=(1, 3)", {"pair": (1, 3)}), ("pair=(1, 2)", {"pair": (1, 2)}),
        ("pair=(1, 2, 0)", {"pair": (1, 2, 0)}), ("data=b'c'", {"data": b"c"}),
        ("data=b'a'", {"data": b"a"}), ("items=[1]", {"items": [1]}),
        ("items=[1, 'b']", {"items": [1, "b"]}), ("items=[None]", {"items": [None]}),
        ("items=[1, 'a', 0]", {"items": [1, "a", 0]}), ("items=[0.5, None]", {"items": [0.5, None]}),
        ("tags={1}", {"tags": frozenset({1})}), ("tags={1, 3}", {"tags": frozenset({1, 3})}),
    ]  # fmt: skip
    _calls(bounds, "OrderedBounds", bound_inputs, ("python", "strict"))
    json_inputs: list[tuple[str, Any]] = [
        ("pair=[1, 3]", {"pair": [1, 3]}), ("pair=[1, 2]", {"pair": [1, 2]}),
        ("data='c'", {"data": "c"}), ("data='a'", {"data": "a"}),
        ("items=[1, 'b']", {"items": [1, "b"]}), ("items=[null]", {"items": [None]}),
        ("tags=[1, 1]", {"tags": [1, 1]}), ("tags=[3]", {"tags": [3]}),
    ]  # fmt: skip
    _calls(bounds, "OrderedBounds", [(label, json.dumps(v)) for label, v in json_inputs], ("json",))
    cases.append(bounds)
    annotated = Case(
        "pydantic/features/annotated_reprs",
        annotated_reprs,
        "repr of the metadata of an Annotated below the top level: FieldInfo, annotated_types "
        "objects, Strict, StringConstraints.",
    )
    for field in AnnotatedReprs.model_fields:
        annotated.call(field, "AnnotatedReprs", field)
    cases.append(annotated)
    metadata = Case(
        "pydantic/features/metadata/validate",
        validate,
        "The order of the metadata of Field(...) and of Annotated, and Annotated items that "
        "hold a FieldInfo or StringConstraints.",
    )
    order_inputs: list[tuple[str, Any]] = [
        ("union='abc'", {"union": "abc"}), ("union=[1, 2, 3]", {"union": [1, 2, 3]}),
        ("union='abcdef'", {"union": "abcdef"}), ("nullable=5", {"nullable": 5}),
        ("nullable=2", {"nullable": 2}), ("nullable=None", {"nullable": None}),
        ("nested=5", {"nested": 5}), ("nested=14", {"nested": 14}),
        ("nested=None", {"nested": None}),
    ]  # fmt: skip
    repr_inputs: list[tuple[str, Any]] = [
        ("field_bounds=0", {"field_bounds": 0}), ("field_bounds=3", {"field_bounds": 3}),
        ("bare_bounds=6", {"bare_bounds": 6}), ("field_text=''", {"field_text": ""}),
        ("field_text='y'", {"field_text": "y"}), ("field_finite=1", {"field_finite": 1}),
        ("field_finite=inf", {"field_finite": math.inf}), ("mixed=0", {"mixed": 0}),
        ("mixed=6", {"mixed": 6}), ("grouped=''", {"grouped": ""}), ("grouped=1", {"grouped": 1}),
        ("grouped_pattern=' ab '", {"grouped_pattern": " ab "}),
        ("grouped_pattern='abcdef'", {"grouped_pattern": "abcdef"}),
        ("tagged=dog", {"tagged": {"kind": "dog"}}), ("tagged=bird", {"tagged": {"kind": "bird"}}),
        ("field_numbers=3", {"field_numbers": 3}),
        ("field_length=[1, 2, 3, 4]", {"field_length": [1, 2, 3, 4]}),
        ("field_lengths=''", {"field_lengths": ""}), ("field_lengths='abcdef'", {"field_lengths": "abcdef"}),
        ("field_keywords=0", {"field_keywords": 0}), ("field_keywords=inf", {"field_keywords": math.inf}),
        ("field_general='y'", {"field_general": "y"}), ("field_bounds_reversed=9", {"field_bounds_reversed": 9}),
        ("field_bounds_reversed=0", {"field_bounds_reversed": 0}),
        ("field_attributes=4", {"field_attributes": 4}), ("field_attributes=None", {"field_attributes": None}),
        ("field_more=1", {"field_more": 1}), ("v=1", {"v": 1}), ("field_factory=[1]", {"field_factory": [1]}),
    ]  # fmt: skip
    info_inputs: list[tuple[str, Any]] = [
        ("{}", {}), ("X=7", {"X": 7}), ("x=7", {"x": 7}), ("X=4", {"X": 4}), ("Y=1", {"Y": 1}),
        ("y=1", {"y": 1}), ("a=1", {"a": 1}), ("b=1", {"b": 1}), ("v=5", {"v": 5}),
        ("wa=5", {"wa": 5}), ("da=0", {"da": 0}), ("da=10", {"da": 10}), ("d=5", {"d": 5}),
        ("f=True", {"f": True}), ("sa=1", {"sa": 1}), ("ss=1", {"ss": 1}), ("tv=2", {"tv": 2}),
        ("ta=2", {"ta": 2}), ("n=0", {"n": 0}), ("n=None", {"n": None}),
        ("pet=dog", {"pet": {"kind": "dog"}}), ("pet=bird", {"pet": {"kind": "bird"}}),
    ]  # fmt: skip
    grouped_inputs: list[tuple[str, Any]] = [
        ("x=' ab'", {"x": " ab"}), ("x='ab '", {"x": "ab "}), ("x=' ba'", {"x": " ba"}),
        ("y=' ab'", {"y": " ab"}), ("y='  abcd  '", {"y": "  abcd  "}), ("y='ab'", {"y": "ab"}),
        ("y=' ba '", {"y": " ba "}),
    ]  # fmt: skip
    tag_order_inputs: list[tuple[str, Any]] = [
        (f"{field}={label}", {field: value})
        for field in ("after_assigned", "after_inner", "max_len", "optional_after", "before")
        for label, value in (("dog", {"kind": "dog"}), ("bird", {"kind": "bird"}), ("{}", {}),
                             ("'x'", "x"), ("None", None))
    ]  # fmt: skip
    _calls(metadata, "TaggedAfterMetadata", tag_order_inputs, ("python",))
    _calls(
        metadata,
        "TaggedAfterMetadata",
        [(label, json.dumps(v)) for label, v in tag_order_inputs],
        ("json",),
    )
    enum_bound_inputs: list[tuple[str, Any]] = [
        (f"{field}={value!r}", {field: value})
        for field in ("gt_int_enum", "gt_int_mixin", "multiple_int_enum", "multiple_int_mixin",
                      "le_int_enum")
        for value in (2, 0, 1, 3, 2.5, "1")
    ]  # fmt: skip
    _calls(metadata, "EnumBounds", enum_bound_inputs, ("python", "strict"))
    _calls(
        metadata,
        "EnumBounds",
        [(label, json.dumps(v)) for label, v in enum_bound_inputs],
        ("json",),
    )
    tags: list[tuple[str, Any]] = [
        ("1", 1), ("2", 2), ("1.0", 1.0), ("2.0", 2.0), ("1.5", 1.5), ("True", True),
        ("'1'", "1"), ("2**80", 2**80), ("-2**80", -(2**80)), ("2**63", 2**63), ("3", 3),
        ("None", None),
    ]  # fmt: skip
    overflows: list[tuple[str, Any]] = [
        ("'9223372036854775808'", "9223372036854775808"), ("2**63", 2**63),
        ("'-9223372036854775809'", "-9223372036854775809"), ("10**30", 10**30),
        ("'1'", "1"), ("' 2 '", " 2 "), ("'1.0'", "1.0"), ("'2**80'", str(2**80)),
    ]  # fmt: skip
    int_tag_inputs: list[tuple[str, Any]] = [
        *((f"x=kind {label}", {"x": {"kind": tag}}) for label, tag in tags),
        *((f"x=kind {label} v=1", {"x": {"kind": tag, "v": 1}}) for label, tag in tags),
        *((f"x=kind {label} v='a'", {"x": {"kind": tag, "v": "a"}}) for label, tag in tags),
        *((f"{field}={label}", {field: value}) for field in ("level", "rank")
          for label, value in overflows),
    ]  # fmt: skip
    _calls(metadata, "IntTags", int_tag_inputs, ("python", "strict"))
    _calls(
        metadata,
        "IntTags",
        [(label, json.dumps(v)) for label, v in int_tag_inputs],
        ("json", "json_strict"),
    )
    enum_tag_inputs: list[tuple[str, Any]] = [
        (f"x=kind {member!r} v={v!r}", {"x": {"kind": member, "v": v}})
        for member in (Priority.LOW, Rank.HIGH)
        for v in (1, "a")
    ]
    _calls(metadata, "IntTags", enum_tag_inputs, ("python", "strict"))
    root_inputs: list[tuple[str, Any]] = [("1", 1), ("2", 2), ("'x'", "x")]
    for root_model in ("RootBefore", "RootRepr", "RootPrivate", "RootPrivateRaises"):
        _calls(metadata, root_model, root_inputs, ("python", "strict"))
        _calls(
            metadata, root_model, [(label, json.dumps(v)) for label, v in root_inputs], ("json",)
        )
    private_inputs: list[tuple[str, Any]] = [("{}", {}), ("n='x'", {"n": "x"}), ("n=1", {"n": 1})]
    for private_model in ("PrivateValueError", "PrivateAssertionError", "PrivateRaises"):
        _calls(metadata, private_model, private_inputs, ("python",))
        _calls(
            metadata,
            private_model,
            [(label, json.dumps(v)) for label, v in private_inputs],
            ("json",),
        )
    for model, inputs in (("MetadataOrder", order_inputs), ("AnnotatedReprs", repr_inputs),
                          ("AnnotatedFieldInfo", info_inputs),
                          ("GroupedAfterValidator", grouped_inputs)):  # fmt: skip
        _calls(metadata, model, inputs, ("python", "strict"))
        _calls(metadata, model, [(label, json.dumps(v)) for label, v in inputs], ("json",))
    cases.append(metadata)
    ext_cases = Case(
        "pydantic/features/ext/validate",
        validate,
        "A type of another package with a plain validator and a serializer function that "
        "sees the mode, in a field, Optional, list, dict key, tuple, set, union, nested "
        "model, and where inference dumps it (Any, extra); a serializer that raises.",
    )
    for temperature_data in (
        {"x": 1}, {"x": "2.5 °C", "o": 3, "items": [4, "5 °C"], "keys": {6: 1},
                   "pair": [7, 2], "tags": [8, 9.5], "u": 10, "inner": {"c": 11}},
        {"x": 2000}, {"x": 1, "items": [2000]}, {"x": 1, "keys": {2000: 1}},
        {"x": 1, "u": "x"}, {"x": "hot"}, {"x": True}, {"x": [1]},
    ):  # fmt: skip
        for kind in ("python", "strict"):
            ext_cases.call(
                f"Temperatures {kind} {temperature_data!r}",
                "Temperatures",
                encode(temperature_data),
                kind,
            )
        for kind in ("json", "json_strict"):
            text = json.dumps(temperature_data, ensure_ascii=False)
            ext_cases.call(f"Temperatures {kind} {text}", "Temperatures", text, kind)
    untyped: list[dict[str, Any]] = [
        {"a": Celsius(1.0)}, {"zz": Celsius(2.0)}, {"a": _stamp()}, {"a": [_stamp()]}, {"a": {_stamp(): 1}},
    ]  # fmt: skip
    for untyped_data in untyped:
        ext_cases.call(
            f"Untyped python {untyped_data!r}", "Untyped", encode(untyped_data), "python"
        )
    for foreign in (Celsius(1.0), _stamp()):
        ext_cases.call(f"IntField python {foreign!r}", "IntField", encode({"x": foreign}), "python")
    cases.append(ext_cases)
    ext_equality = Case(
        "pydantic/features/ext_equal",
        ext_equal,
        "== of models with values of another package, whose __eq__ raises for NaN.",
    )
    for left, right in ((1.0, 1.0), (1.0, 2.0), (math.nan, 1.0), (1.0, math.nan)):
        ext_equality.call(f"{left!r} == {right!r}", "Temperatures", {"x": left}, {"x": right})
    ext_equality.call(
        "Stamp() == Stamp()", "Untyped", encode({"a": _stamp()}), encode({"a": _stamp()})
    )
    cases.append(ext_equality)
    adapters = Case(
        "pydantic/features/ext_adapter",
        ext_adapter,
        "TypeAdapter of a type of another package: dump_python in both modes, dump_json, "
        "to_jsonable_python and the JSON Schema of each mode.",
    )
    ext_adapter_inputs: tuple[tuple[str, Any], ...] = (
        ("Celsius", Celsius(1.5)), ("Celsius", Celsius(2000.0)), ("Celsius", None),
        ("list[Celsius]", [Celsius(1.0), Celsius(2.0)]), ("dict[Celsius, int]", {Celsius(3.0): 1}),
        ("Optional[Celsius]", None), ("Optional[Celsius]", Celsius(4.0)),
        *[(union, union_value) for union in ("Union[Celsius, int]", "Union[int, Celsius]")
          for union_value in (Celsius(2.0), Celsius(2000.0), None, 5, "s")],
        ("Union[list[Celsius], int]", [Celsius(2.0)]),
        ("Union[list[Celsius], int]", [Celsius(2000.0)]),
        ("Union[list[Celsius], int]", [None]),
    )  # fmt: skip
    for adapted_annotation, adapted_value in ext_adapter_inputs:
        adapters.call(
            f"{adapted_annotation} {adapted_value!r}", adapted_annotation, encode(adapted_value)
        )
    cases.append(adapters)
    union_dumps = Case(
        "pydantic/features/union_dump",
        union_dump,
        "TypeAdapter dumps of unions: the strict pass, then the lax one where a choice asks "
        "for it (int, tuple, an int enum, a list of one), else inference.",
    )
    union_dump_inputs: tuple[tuple[str, Any], ...] = (
        *[("Union[int, str]", v) for v in (True, Priority.HIGH, Rank.LOW, 1.5)],
        *[("Union[float, str]", v) for v in (True, Priority.HIGH, 3)],
        *[("Union[tuple[int, ...], float]", v) for v in (3, True, Priority.LOW)],
        ("Union[list[int], float]", 3), ("Union[list[int], float]", True),
        ("Union[list[str], float]", 3), ("Union[list[str], float]", True),
        ("Union[Optional[int], str]", True), ("Union[Priority, float]", 3), ("Union[Priority, float]", True),
        ("Union[dict[str, int], float]", 3), ("Union[set[int], float]", 3), ("Union[int, bool]", True),
        ("list[Union[int, str]]", [True, Priority.HIGH]), ("dict[str, Union[int, str]]", {"k": True}),
        # The literal serializer takes an int that is not a bool, a str, and the rest by `==`.
        ("dict[Union[Literal[1], Celsius], int]", {True: 3}), ("dict[Union[Literal[1], Celsius], int]", {1: 3}),
        ("dict[Union[Literal[1], Celsius], int]", {Priority.LOW: 3}),
        *[("Union[Literal[1], Celsius]", v) for v in (True, 1, 1.0, Priority.LOW)],
        *[("Union[Literal[True], Celsius]", v) for v in (True, 1)],
        *[("Union[Literal['a'], Celsius]", v) for v in ("a", Color.RED)],
    )  # fmt: skip
    for union_annotation, union_value in union_dump_inputs:
        union_dumps.call(
            f"{union_annotation} {union_value!r}", union_annotation, encode(union_value), {}
        )
    # The rules apply while a choice is tried: an item they leave out decides nothing, and
    # its float is not converted.
    filtered_inputs: tuple[tuple[str, Any, dict[str, Any]], ...] = (
        ("Union[list[int], list[float]]", [2, 1.5], {"include": {0}}),
        ("Union[list[int], list[float]]", [2, 1.5], {"exclude": {1}}),
        ("Union[list[int], list[float]]", [2, 1.5], {}),
        ("Union[list[Celsius], int]", [Celsius(2.0), Celsius(2000.0)], {"include": {0}}),
        ("list[float]", [10**400], {"exclude": {0}}),
        ("list[float]", [10**400], {}),
        ("list[float]", [1, 2], {"exclude": {0}}),
    )  # fmt: skip
    for union_annotation, union_value, union_rules in filtered_inputs:
        union_dumps.call(
            f"{union_annotation} {_short_repr(union_value)} {union_rules!r}",
            union_annotation,
            encode(union_value),
            {key: encode(rule) for key, rule in union_rules.items()},
        )
    cases.append(union_dumps)
    raising = Case(
        "pydantic/features/raising_eq",
        raising_eq,
        "Comparisons that raise inside dict and tuple ==, set construction, dict insertion "
        "and set validation.",
    )
    for raising_op in ("dict ==", "tuple ==", "list ==", "set", "insert", "insert list",
                       "validate set", "validate set list"):  # fmt: skip
        raising.call(raising_op, raising_op)
    cases.append(raising)
    defaults = Case(
        "pydantic/features/exclude_defaults_dump",
        exclude_defaults_dump,
        "exclude_defaults compares each value with its default; a comparison that raises ends "
        "the dump.",
    )
    for default_degrees in (1.0, 2.0, math.nan):
        defaults.call(f"CelsiusDefault c=Celsius({default_degrees!r})", default_degrees)
    cases.append(defaults)
    early = Case(
        "pydantic/features/early_dump",
        early_dump,
        "A dump stops at the first field that raises: a later computed property is not called.",
    )
    for early_degrees in (2.0, 2000.0):
        early.call(f"Early x=Celsius({early_degrees!r})", early_degrees)
    cases.append(early)
    core = Case("pydantic/features/ext_core_schema", ext_core_schema, "The core schema of Celsius.")
    core.call("Celsius")
    cases.append(core)
    date_errors = Case(
        "pydantic/features/date_errors/validate",
        validate,
        "The error types of pydantic's own date and time types, for their templates.",
    )
    date_inputs: tuple[tuple[str, Any], ...] = (
        ("dt", "x"), ("dt", "2020-01-01T25:00"), ("dt", [1]), ("dt", "2020-13-01"),
        ("d", "x"), ("d", "2020-01-01T01:00"), ("d", [1]), ("d", "2020-01-01T00:00:00x"),
        ("t", "x"), ("t", [1]), ("td", "x"), ("td", [1]), ("aware", "2020-01-01T00:00"),
        ("naive", "2020-01-01T00:00Z"), ("past_d", "2999-01-01"), ("future_d", "2000-01-01"),
        ("past_dt", "2999-01-01T00:00Z"), ("future_dt", "2000-01-01T00:00Z"),
        ("utc", "2020-01-01T00:00+01:00"), ("dt", 10**20),
    )  # fmt: skip
    for date_field, date_input in date_inputs:
        for kind in ("python", "json"):
            date_data = {date_field: date_input}
            arg = encode(date_data) if kind == "python" else json.dumps(date_data)
            date_errors.call(f"{date_field} {kind} {date_input!r}", "DateTypes", arg, kind)
    for date_text in ("x", "2020-13-01", "2020-01-01T00:00"):
        strict_text = json.dumps({"d": date_text})
        date_errors.call(f"d json_strict {date_text!r}", "DateTypes", strict_text, "json_strict")
    date_errors.call("aware python Stamp()", "DateTypes", encode({"aware": _stamp()}), "python")
    cases.append(date_errors)

    dumps = Case(
        "pydantic/features/dump",
        dump,
        "model_dump and model_dump_json with include, exclude, by_alias, exclude_unset, "
        "exclude_defaults, exclude_none, round_trip and indent.",
    )
    sample = {"number": 2.5, "text": "x", "inner": {"a": 1}, "mapping": {"k": [1, None], "z": None}}
    options: list[dict[str, Any]] = [
        {}, {"mode": "json"}, {"by_alias": True}, {"exclude_unset": True}, {"exclude_defaults": True},
        {"exclude_none": True}, {"round_trip": True}, {"indent": 2}, {"indent": 0},
        {"include": _names("number", "inner")}, {"exclude": _names("raw", "numbers", "path")},
        {"include": encode({"inner": {"a"}, "mapping": {"k": {0}}})}, {"exclude": encode({"mapping": {"z"}, "inner": True})},
        {"exclude_unset": True, "exclude_none": True, "by_alias": True, "indent": 1},
        {"mode": "json", "exclude_defaults": True, "round_trip": True},
    ]  # fmt: skip
    for option in options:
        dumps.call(f"Dumped {option!r}", "Dumped", encode(sample), option)
    for option in ({}, {"exclude_unset": True}, {"by_alias": True}, {"exclude": encode({"area"})},
                   {"exclude_computed_fields": True}, {"exclude_computed_fields": True, "mode": "json"}):  # fmt: skip
        dumps.call(f"Computed {option!r}", "Computed", {"width": 4.0}, option)
    # An alias of a computed field is its key by alias; include and exclude name the property.
    for option in ({"by_alias": True}, {"by_alias": True, "mode": "json"},
                   {"include": _names("doubled"), "by_alias": True}, {"exclude": _names("Doubled"), "by_alias": True},
                   {"exclude": _names("doubled")}):  # fmt: skip
        dumps.call(f"ComputedInfo {option!r}", "ComputedInfo", {"x": 3}, option)
    # The aliases and `exclude` of a Field inside the top-level Annotated.
    for option in (
        {},
        {"by_alias": True},
        {"by_alias": True, "mode": "json"},
        {"exclude_defaults": True},
    ):
        dumps.call(
            f"AnnotatedFieldInfo {option!r}", "AnnotatedFieldInfo", {"X": 6, "f": True}, option
        )
    excluded_inputs: list[Any] = [{}, {"threshold": None, "missing": {}}, {"threshold": 1.5, "missing": {"a": [1]}},
                                  {"ratio": 0}, {"ratio": -1}, {"raw": b"\xff", "ratio": 0},
                                  {"ratio": 0, "raw": b"\xff"}]  # fmt: skip
    pairs = {"x": [{"m": 1, "n": 2}, {"m": 3, "n": 4}]}
    sequence_rules: list[dict[str, Any]] = [
        {"include": {"x": {-1}}}, {"include": {"x": {-2: True}}}, {"include": {"x": {5}}},
        {"include": {"x": {"__all__": {"n"}, 0: {"m"}}}}, {"include": {"x": {"__all__": True, 0: {"m"}}}},
        {"include": {"x": {"__all__": {"m": True}, 0: {"n": True}}}}, {"exclude": {"x": {-1}}},
        {"exclude": {"x": {"__all__": {"n"}, 1: {"m"}}}}, {"exclude": {"x": {-1: {"m"}, 0: {"n"}}}},
        {"include": {"x": {"__all__"}}}, {"exclude": {"x": {"__all__"}}},
    ]  # fmt: skip
    for rule in sequence_rules:
        for dump_mode in ({}, {"mode": "json"}):
            option = {key: encode(value) for key, value in rule.items()} | dump_mode
            dumps.call(f"AnyField pairs {rule!r} {dump_mode!r}", "AnyField", encode(pairs), option)
    many = {"inner": {"a": 1}, "many": [{"a": 2, "b": "x"}, {"a": 3, "b": "y"}, {"a": 4}]}
    for rule in (
        {"include": {"many": {-1: {"a"}, 0: True}}},
        {"exclude": {"many": {"__all__": {"b"}, -3: {"a"}}}},
    ):
        dumps.call(
            f"Outer {rule!r}",
            "Outer",
            encode(many),
            {key: encode(value) for key, value in rule.items()},
        )
    for rule in ({"include": {"numbers": {0}}}, {"exclude": {"numbers": {0}}}):
        dumps.call(
            f"Dumped {rule!r}",
            "Dumped",
            encode({"numbers": set([1, 2, 3])}),
            {k: encode(v) for k, v in rule.items()},
        )
    tuples = {"x": {(1, 2), (3, 4)}}
    for rule in ({"include": {"x": {0: {0}}}}, {"exclude": {"x": {0: {0}}}}):
        dumps.call(
            f"AnyField tuples {rule!r}",
            "AnyField",
            encode(tuples),
            {k: encode(v) for k, v in rule.items()},
        )
        dumps.call(
            f"TupleSet {rule!r}",
            "TupleSet",
            encode(tuples),
            {k: encode(v) for k, v in rule.items()},
        )
    nested_pairs: dict[str, Any] = {
        "x": [{"m": {"q": 1, "r": 2, "s": 3}}, {"m": {"q": 4, "r": 5, "s": 6}}]
    }
    for rule in ({"include": {"x": {"__all__": {"m": {"q"}}, 0: {"m": {"r"}}}}},
                 {"exclude": {"x": {"__all__": {"m": {"q"}}, 1: {"m": {"r"}}}}}):  # fmt: skip
        dumps.call(
            f"AnyField nested {rule!r}",
            "AnyField",
            encode(nested_pairs),
            {k: encode(v) for k, v in rule.items()},
        )
    for late_input in ({"raw": b"\xff", "ratio": 0}, {"raw": b"ok", "ratio": 0}):
        for option in ({}, {"mode": "json"}):
            dumps.call(
                f"ExcludedIfLate {late_input!r} {option!r}",
                "ExcludedIfLate",
                encode(late_input),
                option,
            )
    for excluded_input in map(encode, excluded_inputs):
        for option in ({}, {"mode": "json"}, {"exclude_computed_fields": True}, {"exclude_defaults": True},
                       {"include": _names("threshold", "missing"), "exclude_computed_fields": True},
                       {"exclude": _names("ratio")}, {"exclude_none": True}):  # fmt: skip
            dumps.call(
                f"ExcludedIf {excluded_input!r} {option!r}", "ExcludedIf", excluded_input, option
            )
    for infinite in (math.inf, -math.inf, math.nan):
        leaves = {"f": infinite, "a": infinite}
        infinite_input = {
            "f": infinite, "o": infinite, "l": [1.0, infinite], "d": {"k": infinite}, "a": infinite,
            "al": [infinite], "constants_leaf": leaves, "strings_leaf": leaves,
            "any_leaf": InfNanLeafStrings(**leaves),
        }  # fmt: skip
        for infinite_model in ("InfNanNull", "InfNanConstants", "InfNanStrings"):
            for option in ({}, {"mode": "json"}, {"indent": 1}):
                dumps.call(
                    f"{infinite_model} {infinite!r} {option!r}",
                    infinite_model,
                    encode(infinite_input),
                    option,
                )
    inf, nan = math.inf, math.nan
    keyed: dict[str, Any] = {
        "x": {inf: 1, -inf: 2, nan: 3, (inf, 1): 4, Extreme.NAN: 5, 1.5: 6},
        "t": {inf: 1, -inf: 2, nan: 3, 2.5: 4}, "o": {inf: 1, None: 2}, "tup": {(nan, 1): 1},
        "ta": {(inf,): 1, (nan, "s"): 2}, "a": {-inf: 1}, "e": {Extreme.INF: 1, Extreme.NAN: 2},
    }  # fmt: skip
    for keys_model in ("KeysNull", "KeysConstants", "KeysStrings"):
        for option in ({}, {"mode": "json"}):
            dumps.call(f"{keys_model} {option!r}", keys_model, encode(keyed), option)
    for raw in (
        b"a\xffb",
        b"a\xe2\x82",
        b"a\xe2\x82z",
        b"\xc3",
        b"ab\xf0\x9f\x98",
        b"\xed\xa0\x80",
    ):
        for option in ({}, {"mode": "json"}):
            dumps.call(f"Dumped raw={raw!r} {option!r}", "Dumped", encode({"raw": raw}), option)
    for option in ({}, {"mode": "json"}, {"round_trip": True}):
        dumps.call(f"FloatDefaults {option!r}", "FloatDefaults", {}, option)
    # Without the huge int, mode json dumps the bools where the type says float.
    for option in ({"mode": "json"}, {}):
        without_huge = {"exclude": encode({"huge"}), **option}
        dumps.call(f"FloatDefaults {without_huge!r}", "FloatDefaults", {}, without_huge)
    for option in ({}, {"by_alias": True}, {"exclude_unset": True}):
        dumps.call(f"Aliases {option!r}", "Aliases", {"from": 1, "to": 2}, option)
    for option in ({}, {"exclude_defaults": True}, {"mode": "json"}):
        dumps.call(
            f"ExtraAllow {option!r}", "ExtraAllow", encode({"a": 1, "zz": (1, 2), "b": ""}), option
        )
        dumps.call(f"Excluded {option!r}", "Excluded", {"hidden": True}, option)
        dumps.call(f"EnumValues {option!r}", "EnumValues", {"color": "green"}, option)
        dumps.call(f"Numbers {option!r}", "Numbers", encode([3, 4]), option)
    # Rules that are not dicts or sets: `merge_all_value` raises a TypeError where it merges
    # one (with "'__all__' key of " where the `__all__` rule is the culprit), the filter of
    # the level that uses one raises "`include` argument must be a set or dict." where the
    # rule has no `__contains__` or that call raises, and other rules select by `in`.
    letters = {"x": {"r": 1, "e": 2, "q": 3}}
    invalid_rules: list[tuple[str, Any, dict[str, Any]]] = [
        ("AnyField", pairs, {"include": {"x": {"__all__": {"n"}, 0: False}}}),
        ("AnyField", pairs, {"include": {"x": {"__all__": {"n"}, 0: None}}}),
        ("AnyField", pairs, {"exclude": {"x": {"__all__": {"n"}, 0: False}}}),
        ("AnyField", pairs, {"include": {"x": {"__all__": False, 0: {"m"}}}}),
        ("AnyField", pairs, {"exclude": {"x": {"__all__": None, 0: {"m"}}}}),
        ("AnyField", pairs, {"include": {"x": {"__all__": {"n": False}, 0: {"n": {"q"}}}}}),
        ("AnyField", pairs, {"include": {"x": {"__all__": {"n": True}, 0: {"n": False}}}}),
        ("AnyField", pairs, {"exclude": {"x": {"__all__": {"n": True}, 0: {"n": {"q"}}}}}),
        ("AnyField", pairs, {"include": {"x": {"__all__": {"n"}, 0: frozenset({"m"})}}}),
        ("AnyField", pairs, {"include": {"x": {"__all__": frozenset({"n"}), 0: {"m"}}}}),
        ("AnyField", pairs, {"include": {"x": {"__all__": {"n"}, 2: False}}}),
        ("AnyField", pairs, {"include": {"x": {0: False}}}),
        ("AnyField", pairs, {"exclude": {"x": {1: 0}}}),
        ("AnyField", pairs, {"include": {"x": "ab"}}),
        ("AnyField", pairs, {"include": {"x": [1]}}),
        ("AnyField", pairs, {"exclude": {"x": (0, "__all__")}}),
        ("AnyField", pairs, {"include": {"x": b"\x00"}}),
        ("AnyField", pairs, {"exclude": {"x": b"\x00\x01"}}),
        ("AnyField", pairs, {"include": 5}),
        ("AnyField", pairs, {"exclude": True}),
        ("AnyField", {"x": []}, {"include": {"x": {"__all__": {"n"}, 0: False}}}),
        ("AnyField", {"x": []}, {"exclude": {"x": False}}),
        ("AnyField", {"x": {1}}, {"include": {"x": False}}),
        ("AnyField", letters, {"include": {"x": "rex"}}),
        ("AnyField", letters, {"exclude": {"x": Color.RED}}),
        ("AnyField", letters, {"include": {"x": Level.LOW}}),
        ("AnyField", letters, {"exclude": {"x": Priority.LOW}}),
        ("AnyField", letters, {"include": {"x": {"r": False}}}),
        ("Outer", many, {"include": {"inner": "a"}}),
        ("Outer", many, {"include": {"inner": "__all__", "many": {"__all__": {"b"}, 1: None}}}),
        ("Outer", many, {"exclude": {"inner": b"a"}}),
        ("Outer", many, {"include": {"inner": False}}),
        ("Outer", many, {"exclude": {"inner": Inner(a=1)}}),
        ("Outer", many, {"include": {"inner": True, "many": {"__all__": False, 0: {"a"}}}}),
        ("Outer", many, {"exclude": {"inner": {"a": False}}}),
        ("TupleSet", tuples, {"include": {"x": False}}),
    ]  # fmt: skip
    for model_name, data, rule in invalid_rules:
        for dump_mode in ({}, {"mode": "json"}):
            option = {key: encode(value) for key, value in rule.items()} | dump_mode
            dumps.call(
                f"{model_name} {data!r} {rule!r} {dump_mode!r}", model_name, encode(data), option
            )
    # `map_negative_indices` resolves the indices of a dict or set rule only: -1 in a
    # frozenset, list or tuple rule names no item.
    for rule in ({"include": {"x": frozenset({-1})}}, {"exclude": {"x": frozenset({-1, 0})}},
                 {"include": {"x": [-1, 1]}}, {"exclude": {"x": (-1,)}}):  # fmt: skip
        option = {key: encode(value) for key, value in rule.items()}
        dumps.call(f"AnyField pairs {rule!r} unresolved", "AnyField", encode(pairs), option)
    # `__mod__(len)` of every key: a float stays a float, an int enum member becomes an int,
    # a str is formatted where it has a conversion and kept where `%` raises.
    for rule in ({"include": {"x": {-1.0}}}, {"exclude": {"x": {-1.0: True, -0.0: True}}},
                 {"include": {"x": {-1.5, 1.0}}}, {"include": {"x": {Priority.HIGH}}},
                 {"exclude": {"x": {Rank.HIGH: True}}}, {"include": {"x": {"%d", 1}}},
                 {"include": {"x": {math.nan}}}, {"include": {"x": {math.inf, 1}}}):  # fmt: skip
        option = {key: encode(value) for key, value in rule.items()}
        dumps.call(f"AnyField pairs {rule!r} by __mod__", "AnyField", encode(pairs), option)
    for option in ({}, {"exclude_defaults": True}, {"exclude_defaults": True, "mode": "json"},
                   {"exclude_defaults": True, "exclude": encode({"x"})}):  # fmt: skip
        dumps.call(f"FactoryRaises {option!r}", "FactoryRaises", {"x": 1}, option)
    # A field with a field serializer is never left out by `exclude_defaults`.
    for serialized_input in ({"late": 1}, {"late": 1, "duration": 5, "start": "09:00"}):
        for option in ({"exclude_defaults": True}, {"exclude_defaults": True, "mode": "json"},
                       {"exclude_defaults": True, "by_alias": True, "exclude_computed_fields": True},
                       {"exclude_defaults": True, "exclude_unset": True},
                       {"exclude_defaults": True, "exclude_none": True, "mode": "json"},
                       {"exclude_defaults": True, "exclude": _names("duration")}):  # fmt: skip
            dumps.call(
                f"SerializedDefaults {serialized_input!r} {option!r}",
                "SerializedDefaults",
                serialized_input,
                option,
            )
    cases.append(dumps)

    entries = Case(
        "pydantic/features/error_entries",
        error_entries,
        "ValidationError.errors() with include_url, include_context and include_input.",
    )
    for entry_model, entry_input in (
        ("StrConstraints", {"short": "abcd"}),
        ("ExtraForbid", {"q": 1}),
        ("Defaults", {"required": "x"}),
    ):
        for option in ({}, {"include_input": False}, {"include_context": False}, {"include_url": False},
                       {"include_input": False, "include_context": False}):  # fmt: skip
            entries.call(
                f"{entry_model} {entry_input!r} {option!r}", entry_model, entry_input, option
            )
    cases.append(entries)

    adapted = Case(
        "pydantic/features/adapt",
        adapt,
        "TypeAdapter of annotations that are not models: values, errors and their titles.",
    )
    for adapter_name, adapter_inputs in (("algorithm", ["GENETIC", "OTHER", 1]), ("count", [None, 0, -1, "3", 1.5]),
                               ("workers", [0, 2, None]), ("flag", [True, "yes", "x", 2]), ("ratio", [0.5, 2, "x"]),
                               ("ints", [[1, "2"], ["a", 1, "b"], "x"]), ("inner", [{"a": 1}, {"b": "x"}, 1])):  # fmt: skip
        for adapter_input in adapter_inputs:
            for kind in ("python", "strict"):
                adapted.call(
                    f"{adapter_name} {kind} {adapter_input!r}",
                    adapter_name,
                    encode(adapter_input),
                    kind,
                )
            adapted.call(
                f"{adapter_name} json {adapter_input!r}",
                adapter_name,
                json.dumps(adapter_input),
                "json",
            )
    adapted.call("count json broken", "count", "[1", "json")
    cases.append(adapted)

    jsonables = Case(
        "pydantic/features/jsonable",
        jsonable,
        "to_jsonable_python of values and models: floats that are not finite, bytes, paths, UUIDs.",
    )
    for plain in (math.nan, [math.inf, -math.inf], {"a": b"x", "b": (1, 2)}, b"\xff", {1, 2}, {"k": {"n": None}},
                  Path("/srv/x"), UUID(int=1), [True, 1, 1.0, "s"],
                  {math.inf: 1, -math.inf: 2, math.nan: 3, (math.nan, 2): 4, Extreme.INF: 5}):  # fmt: skip
        jsonables.call(f"{plain!r}", None, encode(plain))
    for jsonable_model, jsonable_input in (("Computed", {"width": 4.0}), ("Numbers", [3, 4]), ("ExcludedIf", {"ratio": 0}),
                        ("FloatDefaults", {}), ("AnyField", {"x": math.nan}),
                        ("InfNanConstants", {"a": math.inf, "constants_leaf": {"a": math.nan}}),
                        ("InfNanStrings", {"a": -math.inf, "l": [math.nan]}),
                        ("AnyField", {"x": InfNanLeafStrings(a=math.nan)}),
                        ("KeysConstants", {"x": {math.inf: 1, (math.nan, 2): 3, Extreme.INF: 4}}),
                        ("KeysNull", {"x": {-math.inf: 1}})):  # fmt: skip
        jsonables.call(
            f"{jsonable_model} {jsonable_input!r}", jsonable_model, encode(jsonable_input)
        )
    cases.append(jsonables)

    constraint_matrix = Case(
        "pydantic/features/constrained",
        constrained,
        "Every constraint on every type: in the schema, in an after validator or chain of "
        "_validators.py, or the exception of the class definition (apply_known_metadata).",
    )
    constraint_inputs = encode(
        [1, 3, True, "ab", " ab ", b"abc", [1, 2, 3], (1, 2, 3), {"k": 1}, None, 2.5, math.inf,
         math.nan, Inner(a=1), Level.LOW, 10**400]
    )  # fmt: skip
    for constrained_type in CONSTRAINED_TYPES:
        matrix_constraints: list[tuple[str, Any]] = [("strict", True), ("gt", 1), ("ge", 1), ("lt", 1), ("le", 1),
                                  ("multiple_of", 2), ("min_length", 2), ("max_length", 2),
                                  ("pattern", "^a"), ("strip_whitespace", True),
                                  ("allow_inf_nan", False), ("allow_inf_nan", True)]  # fmt: skip
        for matrix_constraint, matrix_bound in matrix_constraints:
            constraint_matrix.call(
                f"{constrained_type} {matrix_constraint}={matrix_bound!r}",
                constrained_type,
                matrix_constraint,
                matrix_bound,
                constraint_inputs,
            )
    declarations: list[tuple[str, Any]] = [("gt", 1.5), ("gt", "a"), ("pattern", "(")]
    for declared_key, declared_bound in declarations:
        constraint_matrix.call(
            f"int {declared_key}={declared_bound!r}",
            "int",
            declared_key,
            declared_bound,
            encode([]),
        )
    constraint_matrix.call("float gt='a'", "float", "gt", "a", encode([]))
    # The bounds of an int schema convert as lax int validation does; a float schema's bound
    # is `float(bound)`; `%` of a huge int and a float raises OverflowError; the context of
    # a known error shows a bool as an int and an int beyond i64 as a float.
    numeric_bounds: list[tuple[str, str, Any, list[Any]]] = [
        ("int", "gt", "1", [1, 2]), ("int", "ge", " 2_0 ", [19, 20]), ("int", "lt", "x", []),
        ("int", "gt", 1e30, []), ("int", "gt", 1e10, [10**10, 10**10 + 1]),
        ("int", "le", 9.3e18, []), ("int", "gt", 1.0, [1, 2]), ("int", "multiple_of", "3", [6, 7]),
        ("float", "gt", 10**400, []), ("float", "lt", -(10**400), []), ("float", "ge", True, [0.5, 1.0]),
        ("Any", "multiple_of", 2.0, [10**400, 4, 3]), ("Any", "multiple_of", 10**400, [2.5, 4]),
        ("Any", "gt", 9007199254740992.0, [9007199254740993, 9007199254740992]),
        ("Any", "gt", True, [0, 2]), ("Any", "gt", 2**63, [0, 2**64]), ("Any", "gt", 10**400, [5]),
        ("Any", "lt", -(2**64), [0]), ("Any", "multiple_of", 2**64, [3]),
    ]  # fmt: skip
    # The validators of `_validators.py` on members of enums that are str or int (they take
    # the member and return it) and on a model whose str raises.
    member_inputs = [Color.RED, Mode.AUTO, Priority.HIGH, Priority.LOW, Level.LOW, "ab"]
    member_bounds: list[tuple[str, str, Any, list[Any]]] = [
        (member_type, member_key, member_bound, member_inputs)
        for member_type in ("Any", "Color", "Mode", "Priority")
        for member_key, member_bound in (("min_length", 2), ("max_length", 2), ("multiple_of", 2),
                                         ("gt", 1), ("allow_inf_nan", False))
    ]  # fmt: skip
    unset = [NeedsField.model_construct()]  # type: ignore[call-arg]
    member_bounds.append(("Any", "gt", 1, unset))
    member_bounds.append(("Any", "min_length", 1, unset))
    for bound_type, bound_key, bound_value, bound_inputs in member_bounds:
        on = "members" if bound_inputs is member_inputs else "NeedsField.model_construct()"
        constraint_matrix.call(
            f"{bound_type} {bound_key}={bound_value!r} on {on}",
            bound_type,
            bound_key,
            encode(bound_value),
            encode(bound_inputs),
        )
    for bound_type, bound_key, bound_value, bound_inputs in numeric_bounds:
        constraint_matrix.call(
            f"{bound_type} {bound_key}={bound_value!r}",
            bound_type,
            bound_key,
            encode(bound_value),
            encode(bound_inputs),
        )
    constraint_matrix.call("str pattern='('", "str", "pattern", "(", encode([]))
    # `str(Stamp())` raises (``isoformat`` asks ``BadZone`` for the offset): the message
    # "Unable to apply constraint ... to supplied value {value}" raises it instead.
    for stamp_key, stamp_bound in (("gt", 1), ("min_length", 1), ("multiple_of", 2)):
        constraint_matrix.call(
            f"Any {stamp_key}={stamp_bound!r} on Stamp()",
            "Any",
            stamp_key,
            encode(stamp_bound),
            encode([_stamp()]),
        )
    for constrained_type in ("int", "float", "Any"):
        constraint_matrix.call(
            f"{constrained_type} multiple_of=0",
            constrained_type,
            "multiple_of",
            0,
            encode([1, 2.0]),
        )
    # `multiple_of_validator` on a str or bytes: `x % multiple_of` formats it (printf-style,
    # one argument). A result that is not empty reports `multiple_of`, an empty one passes, a
    # TypeError becomes "Unable to apply", a ValueError a `value_error` and an OverflowError
    # propagates.
    formats: list[Any] = [
        "%s", "%r", "%a", "%d", "%i", "%u", "%o", "%x", "%X", "%e", "%E", "%f", "%F", "%g",
        "%G", "%c", "%%", "%z", "%", "abc", "", "%.0s", "%5.0s", "%-0.0r", "%(a)s", "%*d",
        "%.*f", "%*", "%.*", "%s%s", "%%%s", "%s%", "%ld", "%hd", "%Ld", "%5%", "%.0a", "x%.0s",
        "%é", "%\x1f", "%\x7f", "%#x", "%+d", "% d", "%05.2f", "%(", "%.", "%5", "%-", "%0",
        "%.0s%%", "%99999999999999999999d", "%.99999999999d", "%h", "%ls", "%s%z", "%z%s",
        "%.0c", "%-*d", Color.RED,
        b"%s", b"%b", b"%r", b"%a", b"%d", b"%x", b"%f", b"%c", b"%%", b"%z", b"%\x01",
        b"%\xe9", b"abc", b"%.0r", b"%.0b", b"%5%", b"%*d", b"%(a)s", b"%", b"%.",
        b"%99999999999999999999d", b"%.99999999999d", b"%lx", b"%-0.0a", b"%.*a",
    ]  # fmt: skip
    numeric_formats: list[Any] = ["%d", "%i", "%e", "%f", "%c", "%s", "%r", "%x", "%.0s",
                                  "%*d", "%.*f", b"%d", b"%f", b"%c", b"%r", b"%.0a"]  # fmt: skip
    format_bounds: list[tuple[str, Any, list[Any]]] = [
        ("2", 2, formats), ("2.5", 2.5, formats), ("True", True, formats), ("'x'", "x", formats),
        ("None", None, formats), ("0", 0, numeric_formats), ("-1", -1, numeric_formats),
        ("255", 255, numeric_formats), ("256", 256, numeric_formats),
        ("0x10FFFF", 0x10FFFF, numeric_formats), ("0x110000", 0x110000, numeric_formats),
        ("2**31", 2**31, numeric_formats), ("2**63", 2**63, numeric_formats),
        ("10**400", 10**400, numeric_formats), ("10**4300 - 1", 10**4300 - 1, numeric_formats),
        ("10**4300", 10**4300, numeric_formats), ("-(10**4300)", -(10**4300), numeric_formats),
        ("nan", math.nan, numeric_formats), ("inf", math.inf, numeric_formats),
        ("-inf", -math.inf, numeric_formats), ("''", "", ["%s", "%.0s", "%r", "%5s", "%c", b"%r"]),
        ("Level.LOW", Level.LOW, ["%s", "%d", "%c", "%.0s", "%r", "%f"]),
        ("Priority.LOW", Priority.LOW, ["%s", "%d", "%c", "%.0s", "%x"]),
        ("Color.RED", Color.RED, ["%s", "%d", "%c", "%.0s", "%r"]),
    ]  # fmt: skip
    for bound_label, format_bound, format_inputs in format_bounds:
        constraint_matrix.call(
            f"Any multiple_of={bound_label} on formats",
            "Any",
            "multiple_of",
            encode(format_bound),
            encode(format_inputs),
        )
    cases.append(constraint_matrix)

    tagged_unions = Case(
        "pydantic/features/discriminated",
        discriminated,
        "Discriminated unions: the exceptions of their declaration (a tag of two choices, a "
        "variant that is no model, aliases of the tag field), a single model, a shared alias.",
    )
    tagged_inputs = [
        {"kind": "a"}, {"kind": "a", "n": "2"}, {"kind": "c", "n": 1}, {"kind": "cc"}, {"tag": "d"},
        {"kind": "d"}, {"tag": "e"}, {"tag": "f"}, {}, {"kind": "x"}, None, 1, [{"kind": "a"}],
        {"kind": "u"}, {"kind": "v"}, {"kind": "b"}, {"kind": "t"},
    ]  # fmt: skip
    tagged_texts = [json.dumps({"x": tagged_input}) for tagged_input in tagged_inputs]
    for declaration in DISCRIMINATED:
        tagged_unions.call(declaration, declaration, encode(tagged_inputs), tagged_texts)
    cases.append(tagged_unions)

    depth = Case(
        "pydantic/features/depth/nested_dump",
        nested_dump,
        "The recursion guard of the dumps at its limit of 255: inferred values and shared "
        "models count, typed serializers and inlined models do not; model_dump returns an "
        "inferred value past it as it is.",
    )
    inner, leaf, twice = (encode(m()) for m in (DepthInner, DepthLeaf, DepthTwice))
    for label, model, field, leaf_value, container, levels in (
        ("int", "DepthTop", "a", 0, "list", (254, 255)),
        ("[]", "DepthTop", "a", encode([]), "list", (255, 256)),
        ("dict", "DepthTop", "a", 0, "dict", (254, 255)),
        ("list[Any]", "DepthTop", "l", 0, "list", (255, 256)),
        ("once", "DepthOnce", "i.a", 0, "list", (254, 255)),
        ("twice", "DepthTwice", "i.a", 0, "list", (253, 254)),
        ("DepthInner", "DepthTop", "a", inner, "list", (253, 254, 300)),
        ("DepthLeaf", "DepthTop", "a", leaf, "list", (254, 255)),
        ("DepthTwice", "DepthTop", "a", twice, "list", (253, 254)),
        ("enum", "DepthTop", "a", encode(Color.GREEN), "list", (253, 254)),
    ):
        for count in levels:
            for mode in ("python", "json", "serde"):
                depth.call(
                    f"{model} {field} {label} {container}*{count} {mode}",
                    model, field, count, leaf_value, container, mode,
                )  # fmt: skip
    cases.append(depth)

    deep_errors = Case(
        "pydantic/features/depth/deep_error",
        deep_error,
        "ValidationError.json() writes an input past the depth limit as '...'.",
    )
    for count in (254, 255, 256, 300):
        deep_errors.call(f"IntField x=list*{count}", count)
    cases.append(deep_errors)
    deep_keys = Case(
        "pydantic/features/depth/deep_key",
        deep_key,
        "A JSON dict key and the hash of a tuple nested deeper than a recursive walk reaches.",
    )
    # `to_jsonable_python` of the key 30,000 levels deep ends CPython with SIGSEGV.
    for deep_op, deep_levels in (("jsonable", 3000), ("jsonable", 9000), ("hash", 3000),
                                 ("hash", 9000), ("hash", 30000)):  # fmt: skip
        deep_keys.call(f"{deep_op} tuple*{deep_levels}", deep_op, deep_levels)
    cases.append(deep_keys)
    deep_values = Case(
        "pydantic/features/depth/deep_value",
        deep_value,
        "repr, str, == and < of values nested to the depth where Python raises RecursionError.",
    )

    def value_error() -> list[str]:
        """Return a new encoded ``ValueError("x")``."""
        return ["exception", "ValueError", "x"]

    deep_calls: list[tuple[str, int, str, Any, Any]] = [
        *[("repr", depth, kind, 1, 1) for kind in ("list", "tuple", "dict", "mix")
          for depth in (9997, 9998)],
        ("repr", 4998, "frozenset", 1, 1), ("repr", 4999, "frozenset", 1, 1),
        ("repr", 9997, "list", "ab", "ab"), ("repr", 9998, "list", None, None),
        ("str", 9998, "list", 1, 1), ("str", 9999, "list", 1, 1),
        ("str", 9998, "mix", 1, 1), ("str", 9999, "dict", 1, 1),
        ("str", 4999, "frozenset", 1, 1), ("str", 5000, "frozenset", 1, 1),
        *[("==", depth, kind, 1, 1) for kind in ("list", "tuple", "dict", "frozenset", "mix")
          for depth in (9999, 10000)],
        *[("==", depth, kind, 1, 2) for kind in ("list", "dict", "frozenset")
          for depth in (9998, 9999)],
        ("==", 12000, "frozenset", 1, 2),
        *[("==", depth, "list", leaf, leaf) for leaf in (1000, 1.5, "ab", 257)
          for depth in (9998, 9999)],
        *[("==", depth, "list", leaf, leaf) for leaf in ("a", "", None, True, -5, 256)
          for depth in (9999, 10000)],
        ("==", 9998, "frozenset", "ab", "ab"), ("==", 9999, "frozenset", "ab", "ab"),
        ("==", 10000, "frozenset", "ab", "ab"), ("==", 9999, "dict", 1.5, 1.5),
        *[(op, depth, "list", value_error(), value_error()) for op, depth in
          (("repr", 9996), ("repr", 9997), ("str", 9997), ("str", 9998))],
        ("repr", 4998, "frozenset", value_error(), value_error()),
        ("repr", 4999, "frozenset", value_error(), value_error()),
        *[("==", depth, kind, value_error(), value_error()) for kind in ("list", "frozenset")
          for depth in (9998, 9999, 10000)],
        *[("<", depth, "list", ["list", 1], ["list", 1, 2]) for depth in (9998, 9999)],
    ]  # fmt: skip
    for op, nesting, kind, leaf, other in deep_calls:
        deep_values.call(
            f"{op} {kind}*{nesting} {leaf!r} {other!r}", op, nesting, kind, leaf, other
        )
    cases.append(deep_values)

    constructed = Case(
        "pydantic/features/construct",
        construct,
        "model_construct: no validation, defaults filled in, fields set from the keywords, "
        "aliases, extra keys.",
    )
    for model, values in (("Defaults", {}), ("NeedsField", {}), ("NeedsField", {"required": 2}),
                          ("Defaults", {"required": "x", "plain": 2}),
                          ("Defaults", {"required": True, "plain": False, "factory": [True, 2.5]}),
                          ("Aliases", {"from": 1, "to": 2, "pv_wh": 3}), ("ExtraAllow", {"a": 1, "q": 2}),
                          ("ExtraForbid", {"a": 1, "q": 2}), ("Outer", {"inner": {"a": 1}}),
                          ("NeedsField", {"required": 2**62}), ("NeedsField", {"required": -(2**63)}),
                          ("AliasForms", {"p": 1, "n": 2, "o": 3, "a": [0, 4], "b": {"c": 5}, "r": [6], "z": 0}),
                          ("AliasFormsAllow", {"p": 1, "n": 2, "o": 3, "a": [0, 4], "b": {"c": 5}, "r": [6], "z": 0}),
                          ("AliasFormsAllow", {"plain": 1, "a": "56", "r": [], "m": 2, "d": [{"e": 3}]}),
                          ("AliasFormsAllow", {"d": [{"e": 3}], "b": {"c": 4}, "required": 5, "r": (9,)}),
                          ("AliasFormsAllow", {"r": b"\x07", "a": {1: 2}, "d": [{"e": 1}, {"e": 2}]})):  # fmt: skip
        constructed.call(f"{model} {values!r}", model, encode(values))
    for raising_model, raising_values in (("FactoryRaises", {}), ("FactoryRaises", {"x": 1}),
                                          ("PrivateRaises", {}), ("Numbers", {"root": [1, "x"]}),
                                          ("Numbers", {}), ("Series", {"root": {"a": [1]}}),
                                          ("Numbers", {"root": [1], "x": 2}),
                                          ("PrivateOverride", {"x": 5, "_id": 9}),
                                          ("PrivateOverride", {"_id": 9, "_other": 1}),
                                          ("RootPrivate", {"root": 1}),
                                          ("RootPrivateRaises", {"root": 1}),
                                          ("PrivateValueError", {}),
                                          ("PrivateAssertionError", {"n": 1})):  # fmt: skip
        constructed.call(
            f"{raising_model} {raising_values!r}", raising_model, encode(raising_values)
        )
    inf = math.inf
    for key_values in (
        {"opt_celsius": {Celsius(2.0): 4, None: 5}}, {"ann_celsius": {Celsius(2.0): 4}},
        {"union_celsius": {Celsius(2.0): 4, 3: 5}}, {"union_celsius": {Celsius(2000.0): 4}},
        {"union_celsius": {None: 4}}, {"int_celsius": {None: 4, 3: 5, Celsius(2.0): 6}},
        {"tuple_celsius": {(Celsius(2.0), 1): 4}}, {"tuple_celsius": {(Celsius(2.0),): 4}},
        {"opt_any": {inf: 4, None: 5}}, {"str_key": {inf: 4, -inf: 5, "s": 6}},
        {"opt_tuple_float": {(inf,): 4, None: 5}}, {"float_key": {inf: 4, 1: 5, 2.5: 6}},
        {"int_key": {True: 4, 1.5: 5, inf: 6}}, {"frozen_set": {frozenset([1]): 4}},
        {"frozen_model": {Frozen(a=1): 4}}, {"opt_any": {(1, (2, ()), "a"): 4}},
        {"int_key": {Priority.HIGH: 4, Rank.LOW: 5}}, {"float_key": {False: 4, Priority.LOW: 5}},
        {"opt_any": {Priority.HIGH: 4, Rank.LOW: 5}},
    ):  # fmt: skip
        constructed.call(f"KeySlots {key_values!r}", "KeySlots", encode(key_values))
    constructed.call("PrivateComputed {}", "PrivateComputed", encode({}))
    cases.append(constructed)
    constructed_set = Case(
        "pydantic/features/construct_fields_set",
        construct_fields_set,
        "model_construct(_fields_set=..., **values): the fields set as given, also of a "
        "RootModel, and the private attributes the values name.",
    )
    for set_model, set_values, set_fields in (
        ("PrivateOverride", {"x": 5, "_id": 9}, []), ("Numbers", {"root": [1]}, []),
        ("Defaults", {"required": 1}, ["plain"]), ("RootPrivate", {"root": 1}, []),
        ("RootPrivate", {"root": 1}, ["root"]), ("ExtraAllow", {"a": 1, "q": 2}, ["q"]),
    ):  # fmt: skip
        constructed_set.call(
            f"{set_model} {set_values!r} {set_fields!r}",
            set_model,
            encode(set_values),
            set_fields,
        )
    cases.append(constructed_set)

    copies = Case(
        "pydantic/features/copy",
        copy,
        "model_copy with and without update, shallow and deep, and the equality of the copy.",
    )
    for model, data, update, deep in (("Outer", {"inner": {"a": 1}}, None, False), ("Outer", {"inner": {"a": 1}}, None, True),
                                      ("Outer", {"inner": {"a": 1}}, {"maybe": "not validated"}, False),
                                      ("ExtraAllow", {"a": 1, "z": 2}, {"z": 3, "a": 2, "new": 4}, False),
                                      ("Outer", {"inner": {"a": 1}}, {"cache": 2}, False),
                                      ("Outer", {"inner": {"a": 1}}, {"cache": 2, "maybe": None}, False),
                                      ("Outer", {"inner": {"a": 1}}, {"cache": 2, "inner": {"a": 1}}, False),
                                      ("Defaults", {"required": 1}, {"plain": 9}, True)):  # fmt: skip
        copies.call(f"{model} {update!r} deep={deep}", model, encode(data), encode(update), deep)
    cases.append(copies)

    equality = Case(
        "pydantic/features/equal",
        equal,
        "Equality of models: same fields, other fields, extra, fields set.",
    )
    for model, first, second in (("Inner", {"a": 1}, {"a": 1}), ("Inner", {"a": 1}, {"a": 1, "b": "b"}),
                                 ("Inner", {"a": 1}, {"a": 2}), ("Inner", {"a": 1}, {"a": 1.0}),
                                 ("ExtraAllow", {"z": 1}, {"z": 2}), ("ExtraAllow", {"z": 1}, {"z": 1.0}),
                                 ("FloatField", {"x": float("nan")}, {"x": float("nan")})):  # fmt: skip
        equality.call(f"{model} {first!r} {second!r}", model, encode(first), encode(second))
    root_pairs: list[tuple[str, Any, Any]] = [("Numbers", [1, 2], [1, 2]), ("Numbers", [1], [2]),
                                              ("Numbers", [1], ["1"]), ("Series", {"a": [1]}, {"a": [1.0]})]  # fmt: skip
    for root_model, root_first, root_second in root_pairs:
        equality.call(
            f"{root_model} {root_first!r} {root_second!r}",
            root_model,
            encode(root_first),
            encode(root_second),
        )
    cases.append(equality)
    self_equality = Case(
        "pydantic/features/equal_self",
        equal_self,
        "A model compared with itself and with its copies: the identity shortcut of the "
        "dict comparison takes a NaN value as equal to itself.",
    )
    for self_model, self_data in (("FloatField", {"x": math.nan}), ("FloatField", {"x": 1.5}),
                                  ("AnyField", {"x": [math.nan]}), ("AnyField", {"x": {"k": math.nan}}),
                                  ("AnyField", {"x": {math.nan: 1}})):  # fmt: skip
        for self_other in ("itself", "copy", "deep copy", "field itself"):
            self_equality.call(
                f"{self_model} {self_data!r} == {self_other}",
                self_model,
                encode(self_data),
                self_other,
            )
    cases.append(self_equality)
    dicts = Case(
        "pydantic/features/dict_ops",
        dict_ops,
        "Set, pop and get on a dict: equal keys of other types, NaN keys, positions after a pop, "
        "and the value an assignment replaces.",
    )
    for label, steps in _dict_steps():
        dicts.call(label, encode(steps))
    cases.append(dicts)
    alias_classes = Case(
        "pydantic/features/alias_config_class",
        alias_config_class,
        "Class creation with populate_by_name, validate_by_alias and validate_by_name each not "
        "given (N), True (T) or False (F): pydantic refuses validation by neither alias nor name.",
    )
    for alias_states in ALIAS_CONFIG_STATES:
        alias_classes.call(alias_states, alias_states)
    cases.append(alias_classes)
    alias_validation = Case(
        "pydantic/features/alias_config/validate",
        validate,
        "Validation by alias and by name of the classes of alias_config_class that pydantic "
        "creates.",
    )
    for alias_states in ALIAS_CONFIG_STATES:
        if f"AliasConfig{alias_states}" in MODELS:
            for alias_data in ({"a": 1}, {"x": 1}):
                alias_validation.call(
                    f"AliasConfig{alias_states} {alias_data!r}",
                    f"AliasConfig{alias_states}",
                    encode(alias_data),
                    "python",
                )
    cases.append(alias_validation)
    hashes = Case(
        "pydantic/features/hash_value",
        hash_value,
        "hash() of ints (-1 hashes to -2, the modulus 2**61 - 1), floats, bools, None, strs and "
        "bytes under PYTHONHASHSEED=0, tuples, frozensets and enum members.",
    )
    modulus = 2**61 - 1
    hash_inputs: list[Any] = [
        0, 1, -1, -2, 2, modulus - 1, modulus, modulus + 1, -modulus, -modulus - 1, 2 * modulus - 1,
        2**63, -(2**63), 2**64 + 5, 10**40, -(10**40),
        True, False, None, 0.0, -0.0, 1.0, -1.0, 0.5, -0.5, 1.5, 1e-300, 1e308, 2.0**61,
        2.0**70, -(2.0**70), math.inf, -math.inf, 5e-324,
        "", "a", "ab", "é", "日本", "x" * 100, b"", b"a", b"\x00\xff",
        (), (1,), (-1,), (1, 2), (-1, -2), ((1,),), (1.5, "a", None), (True, 1, 1.0),
        frozenset(), frozenset({1}), frozenset({-1}), frozenset([1, 2, 3]), frozenset({"a", (1,)}),
        Color.RED, Mode.AUTO, Priority.LOW, Level.LOW,
    ]  # fmt: skip
    for hashed_value in hash_inputs:
        hashes.call(f"hash({hashed_value!r})", encode(hashed_value))
    cases.append(hashes)
    return cases
