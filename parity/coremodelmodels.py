"""The models of the golden cases of ``akkudoktoreos/core/pydantic.py`` (``coremodel*``).

Two groups, both declared again in Rust (``rust/crates/eos-coremodel/tests/common``):

- small models written for the cases: every kind of annotation the nested-value mixin walks
  (``Optional`` and ``X | None``, ``Union``, ``list`` and ``typing.List``, ``dict``,
  nested models, a plain ``BaseModel``, a ``RootModel``, a frozen model, ``Literal``,
  ``Any``, an enum, ``Annotated`` and bare ``list`` / ``dict``, ``frozenset``, a generic
  model with open and bound type variables), with a field validator, a model validator and
  a computed field;
- five date-free models of EOS with nested lists of models and dicts:
  ``TibberGraphQLResponse``, ``FRBCOperationMode``, ``AkkudoktorForecast``,
  ``TerminalValueReport`` and ``EOSdashPlanSettings``.

The values of the cases are in the tagged form of ``parity/pydanticcodec.py``.
"""

import enum
from typing import Annotated, Any, Generic, List, Literal, Optional, TypeVar, Union

from pydantic import (
    BaseModel,
    ConfigDict,
    Field,
    RootModel,
    computed_field,
    field_validator,
    model_validator,
)

from akkudoktoreos.core.emplan import (
    CommodityQuantity,
    FRBCOperationMode,
    FRBCOperationModeElement,
    NumberRange,
    PowerRange,
)
from akkudoktoreos.core.pydantic import PydanticBaseModel, PydanticModelNestedValueMixin
from akkudoktoreos.optimization.solutionmodel import (
    TailDiagnostics,
    TailPlanSlot,
    TerminalValueCurveReport,
    TerminalValueReport,
)
from akkudoktoreos.prediction.elecpricetibber import (
    TibberData,
    TibberGraphQLError,
    TibberGraphQLResponse,
    TibberHome,
    TibberPriceConnection,
    TibberPriceInfo,
    TibberPricePoint,
    TibberSubscription,
    TibberViewer,
)
from akkudoktoreos.prediction.pvforecastakkudoktor import (
    AkkudoktorForecast,
    AkkudoktorForecastHorizon,
    AkkudoktorForecastMeta,
    AkkudoktorForecastValue,
)
from akkudoktoreos.server.dash.dashsettings import EOSdashPlanSettings
from pydantic_core import PydanticUndefined

from parity.pydanticcodec import decode
from parity.pydanticcodec import encode as codec_encode


class Color(enum.StrEnum):
    """A str enum (``use_enum_values`` of the base stores its values)."""

    RED = "red"
    GREEN = "green"


class Level(enum.Enum):
    """A plain enum, which ``use_enum_values`` stores as its value too."""

    LOW = 1
    HIGH = 2


class Address(PydanticBaseModel):
    """A nested model with a required field."""

    city: str
    zip_code: Optional[str] = None


class Item(PydanticBaseModel):
    """A nested model whose fields all have defaults."""

    name: str = "item"
    value: int = 0
    tags: list[str] = Field(default_factory=list)


class Frozen(PydanticBaseModel):
    """A frozen model: assignment raises ``frozen_instance``."""

    model_config = ConfigDict(frozen=True)

    level: int = 1


class Plain(BaseModel):
    """A plain pydantic model without the mixin and without ``validate_assignment``."""

    x: int = 0
    y: Optional[float] = None


class PlainMixin(PydanticModelNestedValueMixin, BaseModel):
    """The mixin on a plain model: no ``_uuid``, no hash."""

    x: int = 0
    items: list[int] = Field(default_factory=list)
    prices: dict[str, Union[float, int, str]] = Field(default_factory=dict)
    groups: dict[str, dict[str, int]] = Field(default_factory=dict)
    rows: list[dict[str, int]] = Field(default_factory=list)


class Open(PydanticBaseModel):
    """A model that keeps extra attributes."""

    model_config = ConfigDict(extra="allow")

    a: int = 1


class Tags(RootModel[list[str]]):
    """A root model, which the mixin treats apart."""


class Settings(PydanticBaseModel):
    """The model most nested-value calls walk."""

    name: str = Field(
        json_schema_extra={"description": "The name.", "examples": ["x"], "deprecated": "old"}
    )
    count: int = Field(default=0, ge=0, description="How many.")
    ratio: float = 0.5
    address: Optional[Address] = None
    home: Address | None = None
    items: list[Item] = Field(default_factory=list)
    opt_items: Optional[list[Item]] = None
    typing_items: Optional[List[Item]] = None
    numbers: list[int] = Field(default_factory=list)
    nested_numbers: list[list[float]] = Field(default_factory=list)
    mapping: dict[str, int] = Field(default_factory=dict)
    models: dict[str, Address] = Field(default_factory=dict)
    opt_models: Optional[dict[str, Item]] = None
    pep_map: dict[str, int] | None = None
    deep: dict[str, list[Item]] = Field(default_factory=dict)
    choice: Literal["a", "b"] = "a"
    color: Color = Color.RED
    level: Level = Level.LOW
    anything: Any = None
    plain: Optional[Plain] = None
    frozen: Optional[Frozen] = None
    open: Optional[Open] = None
    flag: Optional[bool] = None
    either: Union[int, str] = 0
    union_list: Union[list[int], dict[str, Item], None] = None
    tup: tuple[int, ...] = ()
    nonempty: Optional[Annotated[list[int], Field(min_length=1)]] = None
    bare_list: list = Field(default_factory=list)
    bare_dict: dict = Field(default_factory=dict)
    tags: Optional[Tags] = None
    literal_map: dict[str, Literal["x", "y"]] = Field(default_factory=dict)
    level_list: list[Level] = Field(default_factory=list)
    text_list: Optional[list[str]] = None
    any_map: dict[str, Any] = Field(default_factory=dict)

    @field_validator("name")
    @classmethod
    def name_not_blank(cls, value: str) -> str:
        """Refuse an empty name."""
        if not value:
            raise ValueError("name must not be empty")
        return value

    @model_validator(mode="after")
    def count_bound(self) -> "Settings":
        """Refuse a count above 100 (runs on every assignment)."""
        if self.count > 100:
            raise ValueError("count too large")
        return self

    @computed_field  # type: ignore[prop-decorator]
    @property
    def total(self) -> int:
        """Sum of the numbers."""
        return sum(self.numbers)

    @computed_field(  # type: ignore[prop-decorator]
        description="Number of items.", json_schema_extra={"description": "unused"}
    )
    @property
    def item_count(self) -> int:
        return len(self.items)

    @computed_field(json_schema_extra={"description": "From the extra."})  # type: ignore[prop-decorator]
    @property
    def undocumented(self) -> int:
        return 1

    @computed_field  # type: ignore[prop-decorator]
    @property
    def bare(self) -> int:
        return 2


class Defaults(PydanticBaseModel):
    """Every kind of default that ``reset_to_defaults`` meets."""

    required: int
    required_any: Any
    with_default: int = 5
    with_factory: list[int] = Field(default_factory=lambda: [1, 2])
    invalid_default: int = None  # type: ignore[assignment]
    frozen_field: int = Field(default=3, frozen=True)
    nested: Address = Address(city="Berlin")
    validated: str = Field(default="ok", min_length=2)

    @field_validator("validated")
    @classmethod
    def no_x(cls, value: str) -> str:
        """Refuse an x."""
        if "x" in value:
            raise ValueError("no x")
        return value

    @computed_field  # type: ignore[prop-decorator]
    @property
    def doubled(self) -> int:
        """Twice the default."""
        return self.with_default * 2


class FrozenDefaults(PydanticBaseModel):
    """A frozen model: ``reset_to_defaults`` skips every field."""

    model_config = ConfigDict(frozen=True)

    a: int = 1
    b: list[int] = Field(default_factory=list)


class TypeErrorDefaults(PydanticBaseModel):
    """A validator that raises ``TypeError``, which ``reset_to_defaults`` swallows."""

    a: int = 1
    b: int = 2

    @field_validator("a")
    @classmethod
    def refuse_one(cls, value: int) -> int:
        """Raise TypeError for 1 (pydantic passes a TypeError on)."""
        if value == 1:
            raise TypeError("one is not allowed")
        return value


class KeyErrorDefaults(PydanticBaseModel):
    """A validator that raises ``KeyError``, which ``reset_to_defaults`` passes on."""

    a: int = 1

    @field_validator("a")
    @classmethod
    def refuse_one(cls, value: int) -> int:
        """Raise KeyError for 1."""
        if value == 1:
            raise KeyError("one")
        return value


class Dumped(PydanticBaseModel):
    """Values that the JSON dump of the base model writes with ``default=str``."""

    number: int = 1
    ratio: float = 0.25
    tags: set[int] = Field(default_factory=set)
    pair: tuple[int, str] = (1, "a")
    blob: bytes = b"ab"
    keyed: dict[int, str] = Field(default_factory=dict)
    float_keyed: dict[float, int] = Field(default_factory=dict)
    tuple_keyed: dict[tuple[int, int], int] = Field(default_factory=dict)
    color: Color = Color.GREEN
    anything: Any = None
    address: Optional[Address] = None

    @computed_field  # type: ignore[prop-decorator]
    @property
    def doubled(self) -> float:
        """Twice the ratio."""
        return self.ratio * 2


class Blocked(PydanticBaseModel):
    """A validator that raises an exception pydantic does not wrap (``LookupError``)."""

    x: int = 1

    @field_validator("x")
    @classmethod
    def blocked(cls, value: int) -> int:
        """Refuse every value."""
        raise LookupError("blocked")


class Aliased(PydanticBaseModel):
    """A field with an alias, for ``by_alias``."""

    model_config = ConfigDict(populate_by_name=True)

    long_name: int = Field(default=1, alias="longName")
    plain: str = "p"


class AnyItems(PydanticBaseModel):
    """Lists whose items the walk cannot initialize (``Any``, ``Annotated``)."""

    a: list[Any] = Field(default_factory=list)
    b: list[Annotated[int, Field(ge=0)]] = Field(default_factory=list)


#: The number of reads of the computed fields of ``Counted`` since the last reset.
COUNTED_READS: list[int] = [0]


class Counted(PydanticBaseModel):
    """Computed fields that count how often they are read (``COUNTED_READS``)."""

    flag: int = 0

    @computed_field  # type: ignore[prop-decorator]
    @property
    def total(self) -> int:
        """Two, counted."""
        COUNTED_READS[0] += 1
        return 2

    @computed_field  # type: ignore[prop-decorator]
    @property
    def pair(self) -> dict[str, list[int]]:
        """``{"a": [1, 2]}``, counted."""
        COUNTED_READS[0] += 1
        return {"a": [1, 2]}


Open_T = TypeVar("Open_T")
Item_T = TypeVar("Item_T", bound=Item)


class Boxed(PydanticBaseModel, Generic[Open_T, Item_T]):
    """A generic model left open: ``_get_key_types`` takes a type variable as its bound."""

    item: Optional[Open_T] = None
    items: list[Open_T] = Field(default_factory=list)
    bound: Optional[Item_T] = None
    bounds: dict[str, Item_T] = Field(default_factory=dict)
    tags: frozenset[str] = frozenset()


SMALL: tuple[type[BaseModel], ...] = (
    Address,
    Item,
    Frozen,
    Plain,
    PlainMixin,
    Open,
    Tags,
    Settings,
    Defaults,
    FrozenDefaults,
    TypeErrorDefaults,
    KeyErrorDefaults,
    Dumped,
    Blocked,
    Aliased,
    AnyItems,
    Counted,
    Boxed,
)

REAL: tuple[type[BaseModel], ...] = (
    TibberGraphQLResponse,
    TibberData,
    TibberViewer,
    TibberHome,
    TibberSubscription,
    TibberPriceInfo,
    TibberPriceConnection,
    TibberPricePoint,
    TibberGraphQLError,
    FRBCOperationMode,
    FRBCOperationModeElement,
    PowerRange,
    NumberRange,
    AkkudoktorForecast,
    AkkudoktorForecastMeta,
    AkkudoktorForecastValue,
    AkkudoktorForecastHorizon,
    TerminalValueReport,
    TerminalValueCurveReport,
    TailPlanSlot,
    TailDiagnostics,
    EOSdashPlanSettings,
)

MODELS: dict[str, type[BaseModel]] = {cls.__name__: cls for cls in SMALL + REAL}
ENUMS: dict[str, type[enum.Enum]] = {
    "Color": Color,
    "Level": Level,
    "CommodityQuantity": CommodityQuantity,
}


def build(model: str, data: Any) -> Any:
    """Return ``Model.model_validate(data)`` of the encoded ``data``, or the decoded model.

    ``data`` that is an encoded instance (``["model", ...]``) is the instance itself with
    exactly its recorded state, so that a case can hold a value validation would refuse
    (``None`` in a field that is not optional, a model built by ``model_construct``).
    """
    if isinstance(data, list) and data and data[0] == "model":
        return decode(data, ENUMS, MODELS)
    return MODELS[model].model_validate(decode(data, ENUMS, MODELS))


def encode(value: Any) -> Any:
    """Return ``value`` in the form of ``parity/pydanticcodec.py``, ``PydanticUndefined`` too.

    ``reset_to_defaults`` assigns ``PydanticUndefined``, the default of a required field, to
    a field of type ``Any``; it is written ``["undefined"]``. Everything else is written as
    ``parity.pydanticcodec.encode`` writes it.
    """
    if value is PydanticUndefined:
        return ["undefined"]
    kind = type(value)
    if kind is list:
        return ["list", *(encode(item) for item in value)]
    if kind is tuple:
        return ["tuple", *(encode(item) for item in value)]
    if kind is dict and all(type(key) is str for key in value):
        encoded = codec_encode({key: None for key in value})
        if isinstance(encoded, dict):
            return {key: encode(item) for key, item in value.items()}
    if isinstance(value, BaseModel):
        extra = value.__pydantic_extra__
        return [
            "model",
            kind.__name__,
            {key: encode(item) for key, item in value.__dict__.items()},
            sorted(value.model_fields_set),
            None if extra is None else encode(extra),
        ]
    return codec_encode(value)


def exception(error: BaseException) -> dict[str, Any]:
    """Return the class, ``str`` and the chain of ``__cause__`` of an exception."""
    node: dict[str, Any] = {"type": type(error).__name__, "message": str(error)}
    if error.__cause__ is not None:
        node["cause"] = exception(error.__cause__)
    return node
