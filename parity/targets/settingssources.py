"""Golden cases of pydantic-settings 2.16.3: the sources of a settings class and their merge.

``rust/crates/eos-settings`` reproduces how a ``BaseSettings`` class of EOS gets its values:
from the init arguments, the environment and JSON files, merged in priority order with the
defaults, then validated by pydantic. Each settings class below has a few features (a
prefix, a nested delimiter, case sensitivity, a JSON file, a source order); the Rust test
declares the same classes and replays every call.

A call gets the environment as pairs in order and the files as bytes below a temporary
folder that is the working directory during the call. It returns the values of each source
by name in priority order (as ``_settings_build_values`` collects them), the merged values
passed to the model, and the outcome of the validation in the form of
``parity/pydanticcodec.py``. Exceptions of a source are recorded with their causes.

Besides, ``json.loads`` of CPython, which the environment and the JSON source decode with, and
the hash of a ``str`` (with ``PYTHONHASHSEED=0``), which orders the sets of
``_settings_restore_init_kwarg_names``.
"""

import codecs
import contextlib
import encodings
import encodings.aliases
import enum
import io
import json
import os
import pkgutil
import tempfile
from pathlib import Path
from typing import Annotated, Any, Iterator, Literal, Optional, Union
from unittest import mock

from pydantic import (
    AfterValidator,
    AliasChoices,
    AliasPath,
    BaseModel,
    Field,
    StrictBool,
    ValidationError,
)
from pydantic_settings import (
    BaseSettings,
    JsonConfigSettingsSource,
    PydanticBaseSettingsSource,
    SettingsConfigDict,
)
from pydantic_settings import main as settings_main
from pydantic_settings.sources.types import EnvNoneType

from parity.case import Case
from parity.pydanticcodec import decode, encode, error_outcome, instance_outcome


# --------------------------------------------------------------------------------------
# Models and settings classes
# --------------------------------------------------------------------------------------
class Color(enum.StrEnum):
    """A ``StrEnum`` as most enums of EOS are."""

    RED = "red"
    GREEN = "green"


class Level(enum.IntEnum):
    """An ``IntEnum``, whose members in a ``Literal`` make the environment source coerce."""

    LOW = 1
    HIGH = 2


class Deep(BaseModel):
    """The third level of nesting."""

    z: list[int] = []
    w: dict[str, float] = {}


class Sub(BaseModel):
    """A nested model with a default for every field."""

    x: int = 1
    y: str = "a"
    deep: Optional[Deep] = None


class Cat(BaseModel):
    """A member of a discriminated union."""

    kind: Literal["cat"] = "cat"
    lives: int = 9


class Dog(BaseModel):
    """The other member of the discriminated union."""

    kind: Literal["dog"] = "dog"
    bark: bool = True


class Flat(BaseSettings):
    """Scalars, no prefix, the default config."""

    number: int = 1
    text: str = "x"
    ratio: Optional[float] = None
    flag: bool = False
    color: Color = Color.RED


class Nested(BaseSettings):
    """Nested models, containers, unions, aliases, with a prefix and a nested delimiter."""

    model_config = SettingsConfigDict(env_prefix="APP_", env_nested_delimiter="__")

    sub: Sub = Sub()
    opt: Optional[Sub] = None
    items: list[int] = []
    mapping: dict[str, int] = {}
    either: Union[int, list[int]] = 0
    aliased: int = Field(1, alias="ALIASED_KEY")
    choice: int = Field(0, validation_alias=AliasChoices("first_choice", "second_choice"))
    pet: Union[Cat, Dog] = Field(Cat(), discriminator="kind")


class Partial(BaseSettings):
    """``Nested`` with ``nested_model_default_partial_update``, as ``SettingsEOS`` has."""

    model_config = SettingsConfigDict(
        env_prefix="APP_", env_nested_delimiter="__", nested_model_default_partial_update=True
    )

    sub: Sub = Sub()
    opt: Optional[Sub] = None
    items: list[int] = []
    mapping: dict[str, int] = {}
    either: Union[int, list[int]] = 0
    aliased: int = Field(1, alias="ALIASED_KEY")
    choice: int = Field(0, validation_alias=AliasChoices("first_choice", "second_choice"))
    pet: Union[Cat, Dog] = Field(Cat(), discriminator="kind")


class Sensitive(BaseSettings):
    """Case-sensitive names with a mixed-case prefix."""

    model_config = SettingsConfigDict(
        case_sensitive=True, env_prefix="App_", env_nested_delimiter="__"
    )

    Value: int = 0
    sub: Sub = Sub()


class NoneStr(BaseSettings):
    """``env_parse_none_str`` and ``env_ignore_empty``."""

    model_config = SettingsConfigDict(
        env_parse_none_str="null", env_ignore_empty=True, env_nested_delimiter="__"
    )

    number: Optional[int] = 5
    sub: Optional[Sub] = None
    items: Optional[list[int]] = None
    text: str = "x"


class Strict(BaseSettings):
    """A strict config: environment values are coerced by a ``TypeAdapter`` first."""

    model_config = SettingsConfigDict(strict=True, env_nested_delimiter="__")

    number: int = 0
    items: list[int] = []
    ratio: float = 0.0
    flag: bool = False
    level: Literal[1, 2] = 1


class Split(BaseSettings):
    """``env_nested_max_split``: a delimiter that is also part of the names."""

    model_config = SettingsConfigDict(env_nested_delimiter="_", env_nested_max_split=1)

    deep: dict[str, str] = {}
    sub: Sub = Sub()


class PrefixAll(BaseSettings):
    """``env_prefix_target="all"``: the prefix in front of aliases too."""

    model_config = SettingsConfigDict(env_prefix="P_", env_prefix_target="all")

    aliased: int = Field(0, alias="the_alias")
    plain: int = 0


class PrefixAlias(BaseSettings):
    """``env_prefix_target="alias"``: the prefix only in front of aliases."""

    model_config = SettingsConfigDict(env_prefix="P_", env_prefix_target="alias")

    aliased: int = Field(0, alias="the_alias")
    plain: int = 0


class Populate(BaseSettings):
    """``populate_by_name``: the field name and the alias both populate the field."""

    model_config = SettingsConfigDict(populate_by_name=True)

    aliased: int = Field(0, alias="the_alias")
    other: int = Field(0, validation_alias=AliasChoices("o1", "o2"))


class NoDecode(BaseSettings):
    """``enable_decoding=False``: complex values are not decoded from JSON."""

    model_config = SettingsConfigDict(enable_decoding=False)

    items: list[int] = []


class FromJson(BaseSettings):
    """A JSON file below the environment."""

    model_config = SettingsConfigDict(json_file="config.json", env_nested_delimiter="__")

    number: int = 1
    text: str = "x"
    sub: Sub = Sub()
    items: list[int] = []

    @classmethod
    def settings_customise_sources(
        cls,
        settings_cls: type[BaseSettings],
        init_settings: PydanticBaseSettingsSource,
        env_settings: PydanticBaseSettingsSource,
        dotenv_settings: PydanticBaseSettingsSource,
        file_secret_settings: PydanticBaseSettingsSource,
    ) -> tuple[PydanticBaseSettingsSource, ...]:
        """Init, environment, then the JSON file."""
        return (init_settings, env_settings, JsonConfigSettingsSource(settings_cls))


class FromJsonList(BaseSettings):
    """Two JSON files, one above the other, with partial updates of nested defaults."""

    model_config = SettingsConfigDict(
        json_file=["a.json", "b.json"], nested_model_default_partial_update=True
    )

    number: int = 1
    sub: Sub = Sub()

    @classmethod
    def settings_customise_sources(
        cls,
        settings_cls: type[BaseSettings],
        init_settings: PydanticBaseSettingsSource,
        env_settings: PydanticBaseSettingsSource,
        dotenv_settings: PydanticBaseSettingsSource,
        file_secret_settings: PydanticBaseSettingsSource,
    ) -> tuple[PydanticBaseSettingsSource, ...]:
        """The JSON files, then init."""
        return (JsonConfigSettingsSource(settings_cls), init_settings)


class JsonHome(BaseSettings):
    """A JSON file below the home folder (``~``)."""

    model_config = SettingsConfigDict(json_file="~/home.json")

    number: int = 1

    @classmethod
    def settings_customise_sources(
        cls,
        settings_cls: type[BaseSettings],
        init_settings: PydanticBaseSettingsSource,
        env_settings: PydanticBaseSettingsSource,
        dotenv_settings: PydanticBaseSettingsSource,
        file_secret_settings: PydanticBaseSettingsSource,
    ) -> tuple[PydanticBaseSettingsSource, ...]:
        """The JSON file only."""
        return (JsonConfigSettingsSource(settings_cls),)


class JsonLongName(JsonHome):
    """A JSON file, then a name too long for the file system."""

    model_config = SettingsConfigDict(json_file=["config.json", "x" * 300])


class JsonRelativeLong(JsonHome):
    """A relative name of 4,081 bytes: below ``PATH_MAX``, above it with the working folder."""

    model_config = SettingsConfigDict(json_file="a/" * 2040 + "x")


class JsonRelativeTooLong(JsonHome):
    """A relative name of 4,097 bytes, above ``PATH_MAX`` by itself."""

    model_config = SettingsConfigDict(json_file="a/" * 2048 + "x")


class JsonClosed(JsonHome):
    """A JSON file in a folder that may not be searchable."""

    model_config = SettingsConfigDict(json_file=["closed/c.json"])


class JsonNotThere(JsonHome):
    """Names that ``Path.is_file`` takes as missing (``ENOTDIR``, a NUL), then a file."""

    model_config = SettingsConfigDict(json_file=["f/x.json", "a\0b.json", "config.json"])


class JsonEncodingUpper(JsonHome):
    """A JSON file with the encoding spelled ``UTF-8``."""

    model_config = SettingsConfigDict(json_file="config.json", json_file_encoding="UTF-8")


class JsonEncodingOther(JsonHome):
    """An encoding other than UTF-8, which only a file that exists needs."""

    model_config = SettingsConfigDict(json_file="config.json", json_file_encoding="latin-1")


class JsonEncodingDash(JsonHome):
    """UTF-8 spelled with an en dash, a separator that is not ASCII."""

    model_config = SettingsConfigDict(json_file="config.json", json_file_encoding="UTF\u20138")


class JsonEncodingNul(JsonHome):
    """An encoding name with a NUL, which ``open`` rejects before it opens the file."""

    model_config = SettingsConfigDict(json_file="config.json", json_file_encoding="utf-8\x00")


class JsonEncodingUnknown(JsonHome):
    """An encoding name no codec has, which ``open`` looks up after it opened the file."""

    model_config = SettingsConfigDict(json_file="config.json", json_file_encoding="utf.8")


class JsonEncodingHex(JsonHome):
    """A codec that is no text encoding."""

    model_config = SettingsConfigDict(json_file="config.json", json_file_encoding="hex")


class JsonFirst(BaseSettings):
    """The JSON file above init and the environment."""

    model_config = SettingsConfigDict(json_file="config.json")

    number: int = 1
    text: str = "x"

    @classmethod
    def settings_customise_sources(
        cls,
        settings_cls: type[BaseSettings],
        init_settings: PydanticBaseSettingsSource,
        env_settings: PydanticBaseSettingsSource,
        dotenv_settings: PydanticBaseSettingsSource,
        file_secret_settings: PydanticBaseSettingsSource,
    ) -> tuple[PydanticBaseSettingsSource, ...]:
        """JSON, init, environment."""
        return (JsonConfigSettingsSource(settings_cls), init_settings, env_settings)


class Rated(BaseModel):
    """A nested model with a capital in a field name."""

    Rate: int = 0


class Unions(BaseSettings):
    """A dict of a union with a complex member, a capital in a nested name, a strict union."""

    model_config = SettingsConfigDict(env_prefix="P_", env_nested_delimiter="__")

    un: dict[str, Union[str, list[int]]] = {}
    sub: Rated = Rated()
    flag: Optional[StrictBool] = None


def _raise_for(value: int) -> int:
    """An after validator that raises an exception of another class for 1 and 2."""
    if value == 1:
        raise RuntimeError("boom")
    if value == 2:
        raise KeyError("k")
    return value


class Raising(BaseSettings):
    """A validator that raises an exception which propagates out of the validation."""

    number: Annotated[int, AfterValidator(_raise_for)] = 0


class EmptyAlias(BaseSettings):  # type: ignore[no-redef]  # the plugin names a parameter ""
    """Empty aliases: a str alias that is empty counts as none, a choice that is empty not."""

    model_config = SettingsConfigDict(env_prefix="P_")

    extra: int = Field(2, alias="")
    va: int = Field(0, validation_alias="")
    choice: int = Field(0, validation_alias=AliasChoices("", "c2"))


class LoneChoice(BaseSettings):
    """``AliasChoices`` of one name: an alias, also when the name is empty."""

    model_config = SettingsConfigDict(env_prefix="P_")

    lone: int = Field(0, validation_alias=AliasChoices(""))
    one: int = Field(0, validation_alias=AliasChoices("only"))


class PathSub(BaseModel):
    """A nested model whose fields read an item of a list under an ``AliasPath``."""

    pick: int = Field(0, validation_alias=AliasPath("vals", 1))
    chosen: int = Field(0, validation_alias=AliasChoices("ch", AliasPath("chs", 0)))


class AliasPaths(BaseSettings):
    """``AliasPath`` validation aliases: bare, among choices, only paths, of one item."""

    model_config = SettingsConfigDict(env_prefix="P_", env_nested_delimiter="__")

    first: int = Field(0, validation_alias=AliasPath("pair", 0))
    second: int = Field(0, validation_alias=AliasChoices("sec", AliasPath("pair", 1)))
    third: int = Field(
        0, validation_alias=AliasChoices(AliasPath("deep", "k"), AliasPath("other", 0))
    )
    whole: int = Field(0, validation_alias=AliasPath("whole_key"))
    fourth: int = Field(0, validation_alias=AliasChoices(AliasPath("fp", 0), "fname"))
    sub: PathSub = PathSub()


class ByName(BaseSettings):
    """``validate_by_alias=False``: only the field names populate the fields."""

    model_config = SettingsConfigDict(
        env_prefix="P_", env_nested_delimiter="__", validate_by_alias=False
    )

    aliased: int = Field(0, alias="the_alias")
    pathed: int = Field(0, validation_alias=AliasPath("pp", 0))
    sub: PathSub = PathSub()


class ByAliasAndName(BaseSettings):
    """``validate_by_name=True``: the field name populates the field next to its aliases."""

    model_config = SettingsConfigDict(validate_by_name=True)

    aliased: int = Field(0, alias="the_alias")
    one: int = Field(0, validation_alias=AliasChoices("only"))
    pathed: int = Field(0, validation_alias=AliasPath("pp", 0))


class BareDict(BaseSettings):
    """A bare ``dict``, below which nested values are decoded, and ``dict[Any, Any]``."""

    model_config = SettingsConfigDict(env_prefix="P_", env_nested_delimiter="__")

    bare: dict = {}
    typed: dict[Any, Any] = {}


class Leveled(BaseModel):
    """A ``Literal`` of an ``IntEnum`` member and one of an int."""

    level: Optional[Literal[Level.HIGH]] = None
    plain: Optional[Literal[2]] = None


class Levels(BaseSettings):
    """A nested model of ``Literal`` fields below a nested delimiter."""

    model_config = SettingsConfigDict(env_prefix="P_", env_nested_delimiter="__")

    sub: Leveled = Leveled()


class Deeper(BaseSettings):
    """Values nested as deep as ``json.loads`` decodes, from init, the environment and a file.

    The default of ``sub`` is a model, so the default source and the dump of the init values
    of ``nested_model_default_partial_update`` take part.
    """

    model_config = SettingsConfigDict(
        env_prefix="P_",
        env_nested_delimiter="__",
        json_file="deep.json",
        nested_model_default_partial_update=True,
    )

    items: list[Any] = []
    obj: dict[str, Any] = {}
    sub: Sub = Sub()
    filed: Any = None
    given: Any = None
    flag: Optional[StrictBool] = None

    @classmethod
    def settings_customise_sources(
        cls,
        settings_cls: type[BaseSettings],
        init_settings: PydanticBaseSettingsSource,
        env_settings: PydanticBaseSettingsSource,
        dotenv_settings: PydanticBaseSettingsSource,
        file_secret_settings: PydanticBaseSettingsSource,
    ) -> tuple[PydanticBaseSettingsSource, ...]:
        """Init, environment, then the JSON file."""
        return (init_settings, env_settings, JsonConfigSettingsSource(settings_cls))


class Container(BaseSettings):
    """A field of any value and a dict of nested delimiters, without partial updates.

    The init values may hold an instance of the class itself, so a model holds the deep
    value.
    """

    model_config = SettingsConfigDict(env_prefix="P_", env_nested_delimiter="__")

    given: Any = None
    obj: dict[str, Any] = {}


SETTINGS: dict[str, type[BaseSettings]] = {
    cls.__name__: cls
    for cls in (
        Flat,
        Nested,
        Partial,
        Sensitive,
        NoneStr,
        Strict,
        Split,
        PrefixAll,
        PrefixAlias,
        Populate,
        NoDecode,
        FromJson,
        FromJsonList,
        JsonHome,
        JsonLongName,
        JsonRelativeLong,
        JsonRelativeTooLong,
        JsonClosed,
        JsonNotThere,
        JsonEncodingUpper,
        JsonEncodingOther,
        JsonEncodingDash,
        JsonEncodingNul,
        JsonEncodingUnknown,
        JsonEncodingHex,
        JsonFirst,
        Unions,
        Raising,
        EmptyAlias,
        LoneChoice,
        AliasPaths,
        ByName,
        ByAliasAndName,
        BareDict,
        Levels,
        Deeper,
        Container,
    )
}
MODEL_CLASSES: tuple[type[BaseModel], ...] = (
    Deep,
    Sub,
    Cat,
    Dog,
    Rated,
    PathSub,
    Leveled,
    *SETTINGS.values(),
)
MODELS: dict[str, type[BaseModel]] = {cls.__name__: cls for cls in MODEL_CLASSES}
ENUMS: dict[str, type[enum.Enum]] = {"Color": Color, "Level": Level}


# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------
def _encode(value: Any) -> Any:
    """Encode ``value``, an ``EnvNoneType`` as ``["env_none", text]``."""
    if isinstance(value, EnvNoneType):
        return ["env_none", str(value)]
    if type(value) is dict:
        if all(type(key) is str for key in value):
            return {key: _encode(item) for key, item in value.items()}
        return ["dict", *([encode(key), _encode(item)] for key, item in value.items())]
    if type(value) is list:
        return ["list", *(_encode(item) for item in value)]
    return encode(value)


@contextlib.contextmanager
def world(
    environ: list[list[str]], files: dict[str, bytes], unreadable: list[str]
) -> Iterator[Path]:
    """Run with ``environ`` as ``os.environ`` in a temporary working folder with ``files``.

    ``HOME`` in ``environ`` may be ``<root>``, the temporary folder. Restores the
    environment and the working folder afterwards.
    """
    saved_environ = dict(os.environ)
    saved_cwd = os.getcwd()
    with tempfile.TemporaryDirectory(prefix="eos-settings-") as folder:
        root = Path(folder)
        for name, data in files.items():
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        for name in unreadable:
            (root / name).chmod(0)
        os.environ.clear()
        for key, value in environ:
            os.environ[key] = value.replace("<root>", folder)
        os.chdir(root)
        try:
            yield root
        finally:
            os.chdir(saved_cwd)
            os.environ.clear()
            os.environ.update(saved_environ)
            for name in unreadable:
                (root / name).chmod(0o700)


def build(
    settings: str,
    environ: list[list[str]],
    files: dict[str, bytes],
    unreadable: list[str],
    init: Any,
    options: dict[str, Any],
) -> dict[str, Any]:
    """Build the settings class named ``settings`` and return what each step returns.

    ``options`` holds the underscore keywords of ``BaseSettings.__init__``
    (``_case_sensitive`` and so on). Returns the values of each source by name in priority
    order, the merged values and the outcome of validating them.
    """
    cls = SETTINGS[settings]
    states: list[list[Any]] = []

    def capture(_cls: type[BaseSettings], collected: dict[str, dict[str, Any]]) -> None:
        states.extend([name, _encode(state)] for name, state in collected.items())

    with world(environ, files, unreadable):
        sources, init_kwargs = cls._settings_init_sources(
            **options, _init_kwargs=decode(init, ENUMS, MODELS)
        )
        with (
            mock.patch.object(settings_main, "_settings_debug_enabled", lambda: True),
            mock.patch.object(
                settings_main, "logger", mock.Mock(**{"isEnabledFor.return_value": True})
            ),
            mock.patch.object(BaseSettings, "_settings_log_debug", classmethod(capture)),
        ):
            values = cls._settings_build_values(sources, init_kwargs)
        encoded_values = _encode(values)
        instance = cls.__new__(cls)
        try:
            BaseModel.__init__(instance, **values)
        except ValidationError as error:
            outcome = {"error": error_outcome(error)}
        else:
            outcome = {"ok": instance_outcome(instance)}
    return {"states": states, "values": encoded_values, "outcome": outcome}


def construct(
    settings: str,
    environ: list[list[str]],
    files: dict[str, bytes],
    init: Any,
    options: dict[str, Any],
) -> dict[str, Any]:
    """``cls(**options, **init)`` of the settings class named ``settings``: the outcome."""
    cls = SETTINGS[settings]
    with world(environ, files, []):
        try:
            instance = cls(**options, **decode(init, ENUMS, MODELS))
        except ValidationError as error:
            return {"error": error_outcome(error)}
        return {"ok": instance_outcome(instance)}


CONSTRUCT_CALLS: list[tuple[str, str, list[list[str]], dict[str, bytes], Any, dict[str, Any]]] = [
    ("Flat from the environment", "Flat", [["NUMBER", "5"]], {}, {}, {}),
    ("Flat from init", "Flat", [], {}, {"text": "init"}, {}),
    ("Flat invalid", "Flat", [["NUMBER", "x"]], {}, {}, {}),
    ("Nested from the environment", "Nested", [["APP_SUB__X", "7"]], {}, {}, {}),
    ("FromJson from a file", "FromJson", [], {"config.json": b'{"number": 2}'}, {}, {}),
    ("Flat case-sensitive", "Flat", [["number", "3"]], {}, {}, {"_case_sensitive": True}),
]


SHAPE_DEPTH = 50
"""Nesting up to which ``_shape`` returns the whole value."""


def _depth(value: Any) -> int:
    """The levels of lists and dicts in ``value``, an empty one counting one."""
    deepest = 0
    pending = [(value, 1)]
    while pending:
        item, level = pending.pop()
        if isinstance(item, (list, dict)):
            deepest = max(deepest, level)
            pending.extend(
                (child, level + 1) for child in (item.values() if isinstance(item, dict) else item)
            )
    return deepest


def _shape(value: Any) -> dict[str, Any]:
    """``value`` in the golden form, or for one nested deeper than ``SHAPE_DEPTH`` a summary.

    The summary of a deep dict of other than one item is ``{"dict": {key: summary}}``; of
    any other deep value the run of lists and dicts of one item each down from it, as
    ``[kind, key, count]`` runs (``"list"`` with key ``None``, ``"dict"`` with the key),
    and the summary of the value at its end. Recursion only at the dicts of several items,
    so deeper than Python's recursion limit.
    """
    if _depth(value) <= SHAPE_DEPTH:
        return {"value": _encode(value)}
    if isinstance(value, dict) and len(value) != 1:
        return {"dict": {key: _shape(item) for key, item in value.items()}}
    runs: list[list[Any]] = []
    while isinstance(value, (list, dict)) and len(value) == 1:
        if isinstance(value, list):
            step: list[Any] = ["list", None]
            value = value[0]
        else:
            key = next(iter(value))
            step = ["dict", key]
            value = value[key]
        if runs and runs[-1][:2] == step:
            runs[-1][2] += 1
        else:
            runs.append([*step, 1])
    if isinstance(value, list) and _depth(value) > SHAPE_DEPTH:
        raise ValueError("a deep list of several items")
    return {"chain": runs, "end": _shape(value)}


def build_deep(
    settings: str,
    environ: list[list[str]],
    files: dict[str, bytes],
    init: str,
    model_level: Optional[int],
) -> dict[str, Any]:
    """``build`` of values nested deeper than Python's recursion limit.

    ``init`` is the JSON text of the init values; with ``model_level``, ``given`` of them is
    ``Sub(x=2)`` at that level (``_in_lists``). Returns the values of each source, the
    merged values and the fields of the validated instance, each top-level value as
    ``_shape`` gives it.
    """
    cls = SETTINGS[settings]
    states: list[list[Any]] = []

    def shapes(values: dict[str, Any]) -> dict[str, Any]:
        return {key: _shape(value) for key, value in values.items()}

    def capture(_cls: type[BaseSettings], collected: dict[str, dict[str, Any]]) -> None:
        states.extend([name, shapes(state)] for name, state in collected.items())

    with world(environ, files, []):
        init_values = json.loads(init)
        if model_level is not None:
            init_values["given"] = _in_lists(model_level)
        sources, init_kwargs = cls._settings_init_sources(_init_kwargs=init_values)
        with (
            mock.patch.object(settings_main, "_settings_debug_enabled", lambda: True),
            mock.patch.object(
                settings_main, "logger", mock.Mock(**{"isEnabledFor.return_value": True})
            ),
            mock.patch.object(BaseSettings, "_settings_log_debug", classmethod(capture)),
        ):
            values = cls._settings_build_values(sources, init_kwargs)
        instance = cls.__new__(cls)
        try:
            BaseModel.__init__(instance, **values)
        except ValidationError as error:
            validated: dict[str, Any] = {"error": error_outcome(error)}
        else:
            fields = {name: getattr(instance, name) for name in type(instance).model_fields}
            validated = {"ok": shapes(fields)}
    return {"states": states, "values": shapes(values), "validated": validated}


DEEP = 9000
"""Levels of the deep cases: below the nesting limit of ``json.loads`` for every caller."""


def _deep_builds(case: Case) -> None:
    def nested(open_: str, leaf: str, close: str) -> str:
        return open_ * DEEP + leaf + close * DEEP

    deep_list = nested("[", "0", "]")
    deep_object = nested('{"k": ', "0", "}")
    below = "__k" * DEEP
    for label, environ, files, init in [
        ("env list", [["P_ITEMS", deep_list]], {}, "{}"),
        ("env strict union", [["P_FLAG", deep_list]], {}, "{}"),
        ("env object", [["P_OBJ", deep_object]], {}, "{}"),
        ("env delimiters, model", [["P_SUB" + below, "0"]], {}, "{}"),
        ("env delimiters, dict", [["P_OBJ" + below, "[1]"]], {}, "{}"),
        ("env delimiters over a list", [["P_OBJ" + below, deep_list]], {}, "{}"),
        (
            "env object and delimiters",
            [["P_OBJ", nested('{"j": ', "1", "}")], ["P_OBJ" + below, "2"]],
            {},
            "{}",
        ),
        ("file", [], {"deep.json": ('{"filed": ' + deep_list + "}").encode()}, "{}"),
        ("init", [], {}, '{"given": ' + deep_object + "}"),
        (
            "all",
            [["P_ITEMS", deep_list], ["P_SUB" + below, "0"]],
            {"deep.json": ('{"filed": ' + deep_object + "}").encode()},
            '{"given": ' + deep_list + ', "sub": ' + nested('{"j": ', "0", "}") + "}",
        ),
    ]:
        case.call(label, "Deeper", environ, files, init, None)
    for level in (254, 255, 256):
        case.call(f"init model at level {level}", "Deeper", [], {}, "{}", level)


def _deep_value(spec: Any) -> Any:
    """The value a spec of ``construct_deep`` stands for.

    ``["lists", n]`` is ``0`` in ``n`` nested lists, ``["dicts", n]`` is ``0`` in ``n``
    nested dicts of the key ``"a"``, ``["model", name, spec]`` is ``name(given=value)``
    built in the current world; any other value stands for itself.
    """
    if isinstance(spec, list) and spec and spec[0] == "lists":
        value: Any = 0
        for _ in range(spec[1]):
            value = [value]
        return value
    if isinstance(spec, list) and spec and spec[0] == "dicts":
        value = 0
        for _ in range(spec[1]):
            value = {"a": value}
        return value
    if isinstance(spec, list) and spec and spec[0] == "model":
        return SETTINGS[spec[1]](given=_deep_value(spec[2]))
    return spec


def _deep_shape(value: Any) -> dict[str, Any]:
    """``_shape`` of a value that may be a model.

    A model is its class, its fields set and the shape of each field.
    """
    if isinstance(value, BaseModel):
        fields = {name: _deep_shape(getattr(value, name)) for name in type(value).model_fields}
        return {
            "model": type(value).__name__,
            "fields_set": sorted(value.model_fields_set),
            "fields": fields,
        }
    return _shape(value)


def construct_deep(settings: str, environ: list[list[Any]], init: dict[str, Any]) -> dict[str, Any]:
    """``cls(**init)`` of values deeper than ``json.loads`` decodes: the shape of each field.

    A variable of ``environ`` is ``[prefix, unit, count, value]``: the name ``prefix``
    followed by ``count`` times ``unit`` if ``value`` is not empty, else the name ``prefix``
    and the value ``count`` times ``unit``; a value of ``init`` is a spec of ``_deep_value``.
    """
    cls = SETTINGS[settings]
    names = [
        [prefix + unit * count, value] if value else [prefix, unit * count]
        for prefix, unit, count, value in environ
    ]
    with world(names, {}, []):
        values = {key: _deep_value(spec) for key, spec in init.items()}
        instance = cls(**values)
        return _deep_shape(instance)


CONSTRUCT_DEEP_CALLS: list[tuple[str, list[list[Any]], dict[str, Any]]] = [
    ("30000 delimiters", [["P_OBJ", "__k", 30000, "0"]], {}),
    ("30000 delimiters, then a variable over them", [
        ["P_OBJ", "__k", 30000, "0"], ["P_OBJ__k", "", 0, "1"]], {}),
    ("30000 delimiters, then a variable that raises", [
        ["P_OBJ", "__k", 30000, "0"], ["P_OBJ__a__b", "[", 10000, ""]], {}),
    ("9000 delimiters", [["P_OBJ", "__k", 9000, "0"]], {}),
    ("9000 delimiters, then a variable over them", [
        ["P_OBJ", "__k", 9000, "0"], ["P_OBJ__k", "", 0, "1"]], {}),
    ("a model of 9000 lists as init", [], {"given": ["model", "Container", ["lists", 9000]]}),
    ("a model of 30000 dicts as init", [], {"given": ["model", "Container", ["dicts", 30000]]}),
    ("30000 dicts as init", [], {"given": ["dicts", 30000]}),
]  # fmt: skip
"""The calls of ``construct_deep``: labels, variables and init values."""


LOADS_DEPTH = 50
"""Nesting up to which ``loads`` returns the whole value."""


def _lone_surrogate(value: Any) -> bool:
    """Whether a ``str`` in ``value`` (a key or a value) holds a lone surrogate."""
    stack = [value]
    while stack:
        item = stack.pop()
        if isinstance(item, str):
            try:
                item.encode("utf-8")
            except UnicodeEncodeError:
                return True
        elif isinstance(item, list):
            stack.extend(item)
        elif isinstance(item, dict):
            stack.extend(item.keys())
            stack.extend(item.values())
    return False


def loads(text: str) -> Any:
    """``json.loads(text)`` in the golden form.

    ``{"value": ...}`` encoded, or for a value nested deeper than ``LOADS_DEPTH`` its depth
    and innermost value (``{"depth": n, "leaf": ...}``). A list or a dict counts one level; the innermost value is the first item of the
    deepest list or the first value of the deepest dict, the empty one itself. A value that
    holds a lone surrogate, which a golden file and a Rust string cannot hold, is
    ``{"lone_surrogate": true}``.
    """
    value = json.loads(text)
    if _lone_surrogate(value):
        return {"lone_surrogate": True}
    depth = 0
    leaf = value
    while isinstance(leaf, (list, dict)) and leaf:
        depth += 1
        leaf = leaf[0] if isinstance(leaf, list) else next(iter(leaf.values()))
    if isinstance(leaf, (list, dict)):
        depth += 1
    if depth <= LOADS_DEPTH:
        return {"value": encode(value)}
    return {"depth": depth, "leaf": encode(leaf)}


def expanduser(path: str, home: str) -> str:
    """``str(Path(path).expanduser())`` with ``HOME=home``."""
    with mock.patch.dict(os.environ, {"HOME": home}):
        return str(Path(path).expanduser())


def path_checks(files: dict[str, bytes], unreadable: list[str], name: str) -> dict[str, Any]:
    """``Path(name).exists()``, ``is_file()`` and ``is_dir()`` in a temporary working folder.

    Each is the bool or the exception raised, as ``[class, message]``.
    """
    with world([], files, unreadable):
        path = Path(name)
        result: dict[str, Any] = {}
        for check in ("exists", "is_file", "is_dir"):
            try:
                result[check] = getattr(path, check)()
            except Exception as error:
                result[check] = [type(error).__name__, str(error)]
        return result


def _codec_names() -> list[str]:
    """Each alias of ``encodings.aliases`` and each module of the ``encodings`` package."""
    modules = {module.name for module in pkgutil.iter_modules(encodings.__path__)}
    return sorted(modules | set(encodings.aliases.aliases))


def is_utf8_encoding(name: str) -> bool:
    """Whether ``open(..., encoding=name)`` reads UTF-8: the lookup of ``io.TextIOWrapper``.

    ``False`` for another text codec; ``LookupError`` for an unknown name or a codec that
    is no text encoding, ``ValueError`` for a NUL. ``"locale"`` is the encoding of the
    locale.
    """
    wrapper = io.TextIOWrapper(io.BytesIO(), encoding=name)
    return codecs.lookup(wrapper.encoding).name == "utf-8"


ENCODING_NAMES: list[str] = [
    "utf-8", "UTF-8", "utf8", "Utf_8", "U8", "u8", "utf", "UTF", "UTF 8", "utf--8", " utf-8 ",
    "utf\t8", "-utf-8", "utf-8-", "_utf8_", "utf__8", "cp65001", "CP65001", "utf8-ucs2",
    "UTF8_UCS4", "utf8.ucs2", "UTF8.UCS4", "utf.8", "u.8", "utf8.", "utf_8.", ".utf_8",
    "utf-8-sig", "utf_8_sig", "x-utf-8", "u-8", "8", "utf8ucs2", "utf 8 ucs2", "", "ascii",
    "latin-1", "locale", "utf-16", "utf-8\x00",
    # Characters that are not ASCII: each of their bytes separates, upper case stays.
    "UTF\u20138", "\u00faUTF-8", "UTF\u00e98", "\u03c5tf8", "utf\u200b8", "UTF\U0001f4a18",
    "UTF-8\u00a0", "\u00a0utf-8", "\u00dcTF-8", "utf\uff18", "\uff35\uff34\uff26-8",
    "utf-\u0668", "utf\u01318", "UTF\u01308", "latin\u20131", "\u00e9" * 3,
    # Codecs that are no text encodings, modules without a codec, failed imports.
    "hex", "HEX", "base64", "rot13", "rot-13", "rot_13", "uu", "zlib", "bz2", "quopri",
    "aliases", "mbcs", "dbcs", "oem", "codecs", "sys", "init", "__init__", "LOCALE",
    "undefined", "idna", "punycode", "U8.SIG", "utf8.sig", "utf-16-le",
    "cp1252", "windows-1252", "latin", "l1", "iso-8859-1", "ascii.", "us-ascii",
    # Long names: the message of a codec that is no text encoding shows 400 bytes.
    "x" * 500, "hex" + "-" * 500, "\u00e9" * 300 + "hex", "hex" + "\u00e9" * 300,
    "hex" + "\U0001f600" * 200, "hex-" + "\u00e9" * 300, "utf-8" + "-" * 500,
]  # fmt: skip


def str_hash(text: str) -> int:
    """``hash(text)``."""
    return hash(text)


def set_order(items: list[str], other: list[str]) -> dict[str, list[str]]:
    """The iteration order of ``set(items)``, of ``set(other)`` and of their intersection."""
    first, second = set(items), set(other)
    return {"items": list(first), "other": list(second), "both": list(first & second)}


# --------------------------------------------------------------------------------------
# The calls
# --------------------------------------------------------------------------------------
def _env(*pairs: str) -> list[list[str]]:
    """Return ``"KEY=value"`` texts as pairs."""
    return [list(pair.split("=", 1)) for pair in pairs]


def _calls(
    case: Case,
    settings: str,
    calls: list[tuple[str, list[list[str]], Any]],
    files: Optional[dict[str, bytes]] = None,
    options: Optional[dict[str, Any]] = None,
    unreadable: Optional[list[str]] = None,
) -> None:
    """Record ``build`` of ``settings`` for each labelled environment and init values."""
    for label, environ, init in calls:
        case.call(
            f"{settings} {label}",
            settings,
            environ,
            files or {},
            unreadable or [],
            encode(init),
            options or {},
        )


def _in_lists(level: int) -> Any:
    """``Sub(x=2)`` at ``level`` below the init values: in ``level - 1`` nested lists.

    The dump of ``nested_model_default_partial_update`` dumps a model up to level 255 and
    returns it as it is below (the recursion guard of pydantic-core).
    """
    value: Any = Sub(x=2)
    for _ in range(level - 1):
        value = [value]
    return value


def _flat(case: Case) -> None:
    _calls(
        case,
        "Flat",
        [
            ("nothing", [], {}),
            (
                "every field",
                _env("NUMBER=5", "TEXT=hello", "RATIO=0.5", "FLAG=true", "COLOR=green"),
                {},
            ),
            ("lower case", _env("number=7", "text=t"), {}),
            ("mixed case", _env("NuMbEr=7"), {}),
            ("lower then upper", _env("number=7", "NUMBER=8"), {}),
            ("upper then lower", _env("NUMBER=8", "number=7"), {}),
            ("not an int", _env("NUMBER=abc"), {}),
            ("empty string", _env("NUMBER=", "TEXT="), {}),
            ("spaces", _env("NUMBER= 5 ", "TEXT= t "), {}),
            ("null", _env("RATIO=null", "TEXT=null"), {}),
            ("enum name", _env("COLOR=RED"), {}),
            ("bool words", _env("FLAG=yes"), {}),
            ("bool bad", _env("FLAG=maybe"), {}),
            ("other variables", _env("OTHER=1", "NUMBERS=2", "_NUMBER=3"), {}),
            ("init above env", _env("NUMBER=5", "TEXT=env"), {"number": 3}),
            ("init upper case", [], {"NUMBER": 3}),
            ("init and its upper case", [], {"number": 3, "NUMBER": 4}),
            ("init extra", [], {"unknown": 1}),
            ("init wrong type", [], {"number": "x"}),
            ("init None", [], {"ratio": None, "number": None}),
            ("init int key", [], {1: 2}),
            ("unicode", _env("TEXT=Grüße €"), {}),
            ("unicode name", _env("TEXTİ=x", "NUMBER=2"), {}),
        ],
    )
    _calls(
        case, "Flat", [("parse enums", _env("COLOR=RED"), {})], options={"_env_parse_enums": True}
    )
    _calls(
        case,
        "Flat",
        [("parse enums value", _env("COLOR=green"), {})],
        options={"_env_parse_enums": True},
    )
    _calls(
        case,
        "Flat",
        [("no parse enums", _env("COLOR=RED"), {})],
        options={"_env_parse_enums": False},
    )
    _calls(
        case,
        "Flat",
        [("prefix", _env("X_NUMBER=4", "NUMBER=5"), {})],
        options={"_env_prefix": "X_"},
    )
    _calls(
        case,
        "Flat",
        [("case sensitive", _env("NUMBER=5", "number=6"), {"NUMBER": 1})],
        options={"_case_sensitive": True},
    )
    _calls(
        case,
        "Flat",
        [("ignore empty", _env("NUMBER=", "TEXT="), {})],
        options={"_env_ignore_empty": True},
    )
    _calls(
        case,
        "Flat",
        [("parse none", _env("RATIO=None", "TEXT=None", "NUMBER=None"), {})],
        options={"_env_parse_none_str": "None"},
    )


NESTED_CALLS: list[tuple[str, list[list[str]], Any]] = [
    ("nothing", [], {}),
    ("one nested value", _env("APP_SUB__X=5"), {}),
    ("nested json", _env('APP_SUB={"x": 2, "y": "b"}'), {}),
    ("nested json broken", _env('APP_SUB={"x": 2'), {}),
    ("nested json and value", _env('APP_SUB={"x": 2}', "APP_SUB__Y=c"), {}),
    ("value and nested json", _env("APP_SUB__Y=c", 'APP_SUB={"x": 2, "y": "d"}'), {}),
    ("nested json not an object", _env("APP_SUB=[1]", "APP_SUB__Y=c"), {}),
    ("nested null", _env("APP_SUB=null"), {}),
    ("third level list", _env("APP_SUB__DEEP__Z=[1, 2]"), {}),
    ("third level list broken", _env("APP_SUB__DEEP__Z=[1, 2"), {}),
    ("third level dict", _env("APP_SUB__DEEP__W__A=1.5", "APP_SUB__DEEP__W__B=2"), {}),
    ("fourth level", _env("APP_SUB__DEEP__W__A__B=1"), {}),
    ("unknown nested", _env("APP_SUB__NOPE=1", "APP_SUB__X=2"), {}),
    ("lower case", _env("app_sub__x=4", "app_items=[7]"), {}),
    ("optional json", _env('APP_OPT={"x": 1}'), {}),
    ("optional not json", _env("APP_OPT=not json"), {}),
    ("optional nested", _env("APP_OPT__X=3"), {}),
    ("list", _env("APP_ITEMS=[1, 2, 3]"), {}),
    ("list broken", _env("APP_ITEMS=1,2"), {}),
    ("list empty string", _env("APP_ITEMS="), {}),
    ("list nested", _env("APP_ITEMS__0=1"), {}),
    ("dict", _env('APP_MAPPING={"a": 1}', "APP_MAPPING__B=2"), {}),
    ("dict only nested", _env("APP_MAPPING__A=1", "APP_MAPPING__B=x"), {}),
    ("union int", _env("APP_EITHER=5"), {}),
    ("union list", _env("APP_EITHER=[1, 2]"), {}),
    ("union not json", _env("APP_EITHER=x"), {}),
    ("union broken json", _env("APP_EITHER=[1,"), {}),
    ("alias", _env("ALIASED_KEY=3"), {}),
    ("alias with prefix", _env("APP_ALIASED_KEY=3"), {}),
    ("field name of alias", _env("APP_ALIASED=3", "ALIASED=4"), {}),
    ("choice first", _env("FIRST_CHOICE=1"), {}),
    ("choice second", _env("SECOND_CHOICE=2"), {}),
    ("choice both", _env("SECOND_CHOICE=2", "FIRST_CHOICE=1"), {}),
    ("discriminated json", _env('APP_PET={"kind": "dog"}'), {}),
    ("discriminated nested", _env("APP_PET__KIND=dog", "APP_PET__BARK=false"), {}),
    ("discriminated without tag", _env("APP_PET__LIVES=3"), {}),
    ("discriminated wrong tag", _env("APP_PET__KIND=cow"), {}),
    ("prefix collision", _env("APP_SUBX=1", "APP_SUB_X=2", "APP_=3", "APPSUB__X=4"), {}),
    ("delimiters", _env("APP___SUB=1", "APP_SUB__=2", "APP_SUB____X=3"), {}),
    ("init above env", _env("APP_SUB__X=5", "APP_ITEMS=[1]"), {"sub": {"y": "z"}, "items": [2]}),
    ("init model", _env("APP_SUB__X=5"), {"sub": Sub(y="m")}),
    ("init by alias", [], {"ALIASED_KEY": 5, "first_choice": 6}),
    ("init by field name", [], {"aliased": 5, "choice": 6}),
    ("init lower alias", [], {"aliased_key": 5, "SECOND_CHOICE": 6}),
]


def _nested(case: Case) -> None:
    _calls(case, "Nested", NESTED_CALLS)
    _calls(case, "Partial", NESTED_CALLS)
    _calls(
        case,
        "Partial",
        [
            ("partial pet lives", _env("APP_PET__LIVES=3"), {}),
            ("partial pet to dog", _env("APP_PET__KIND=dog"), {}),
            ("partial init sub", [], {"sub": {"y": "q"}}),
            ("partial init and env", _env("APP_SUB__X=4"), {"sub": {"y": "q"}}),
            ("partial default equal", _env("APP_SUB__X=1"), {}),
            ("partial init defaults", [], {"sub": {"x": 1, "y": "a", "deep": None}}),
        ],
    )
    _calls(
        case,
        "Nested",
        [("max split", _env("APP_SUB__DEEP__Z=[1]", "APP_MAPPING__A__B=2"), {})],
        options={"_env_nested_max_split": 1},
    )
    for bound in (-(2**63), 2**63 - 1):
        _calls(
            case,
            "Nested",
            [
                (f"max split {bound}, nested name", _env("APP_SUB__X=2"), {}),
                (f"max split {bound}, no nested name", _env("APP_ITEMS=[1]"), {}),
            ],
            options={"_env_nested_max_split": bound},
        )
    _calls(
        case,
        "Nested",
        [("other delimiter", _env("APP_SUB.X=5", "APP_SUB__Y=b"), {})],
        options={"_env_nested_delimiter": "."},
    )
    _calls(
        case,
        "Nested",
        [("nested partial option", _env("APP_SUB__X=5"), {})],
        options={"_nested_model_default_partial_update": True},
    )
    _calls(
        case,
        "Nested",
        [("prefix target all", _env("APP_ALIASED_KEY=3", "APP_FIRST_CHOICE=2"), {})],
        options={"_env_prefix_target": "all"},
    )


def _others(case: Case) -> None:
    _calls(
        case,
        "Sensitive",
        [
            ("exact", _env("App_Value=1", "App_sub__x=2"), {}),
            ("other case", _env("APP_VALUE=1", "App_value=2", "App_SUB__x=3", "app_Value=4"), {}),
            ("init other case", [], {"value": 1}),
            ("init exact", [], {"Value": 1}),
            ("init int key", [], {1: 1}),
        ],
    )
    _calls(
        case,
        "NoneStr",
        [
            ("null", _env("NUMBER=null", "SUB=null", "ITEMS=null"), {}),
            ("null other case", _env("NUMBER=Null", "ITEMS=NULL"), {}),
            ("null str field", _env("TEXT=null"), {}),
            ("null nested", _env("SUB__X=null", "SUB__Y=null"), {}),
            ("null deep", _env("SUB__DEEP__Z=null"), {}),
            (
                "null in a dict below the field",
                _env("SUB__DEEP__W__k=null", "SUB__DEEP__W__m=2"),
                {},
            ),
            ("empty ignored", _env("NUMBER=", "TEXT=", "SUB__X="), {}),
            ("values", _env("NUMBER=2", "ITEMS=[1]", 'SUB={"x": 3}'), {}),
        ],
    )
    _calls(
        case,
        "Strict",
        [
            ("coerced", _env("NUMBER=5", "ITEMS=[1, 2]", "RATIO=1.5", "FLAG=true", "LEVEL=2"), {}),
            ("not coercible", _env("NUMBER=abc", "RATIO=x", "FLAG=maybe", "LEVEL=3"), {}),
            ("json texts", _env('ITEMS=["1", 2]', "NUMBER=5.0"), {}),
            ("init strict", [], {"number": "5"}),
        ],
    )
    _calls(
        case,
        "Split",
        [
            ("split once", _env("DEEP_VALUE_A_B=x", "DEEP_A=y"), {}),
            ("split model", _env("SUB_X=3", "SUB_DEEP_Z=[1]"), {}),
        ],
    )
    for name in ("PrefixAll", "PrefixAlias"):
        _calls(
            case,
            name,
            [
                ("prefixed", _env("P_THE_ALIAS=1", "P_PLAIN=2"), {}),
                ("unprefixed", _env("THE_ALIAS=3", "PLAIN=4"), {}),
                ("both", _env("THE_ALIAS=3", "P_THE_ALIAS=1", "PLAIN=4", "P_PLAIN=2"), {}),
            ],
        )
    _calls(
        case,
        "Populate",
        [
            ("env alias and name", _env("THE_ALIAS=1", "ALIASED=2", "O2=3", "OTHER=4"), {}),
            ("init name", [], {"aliased": 1}),
            ("init alias", [], {"the_alias": 1}),
            ("init both", [], {"the_alias": 1, "aliased": 2}),
            ("init both reversed", [], {"aliased": 2, "the_alias": 1}),
            ("init choices", [], {"o2": 1, "other": 2, "o1": 3}),
            ("init and env", _env("O1=5"), {"other": 2}),
        ],
    )
    _calls(
        case,
        "Unions",
        [
            ("union list", _env("P_UN__K=[1]"), {}),
            ("union text", _env("P_UN__K=text"), {}),
            ("union number", _env("P_UN__K=12"), {}),
            ("union object", _env('P_UN__K={"a": 1}'), {}),
            ("union broken", _env("P_UN__K=[1,"), {}),
            ("union too deep", [["P_UN__K", "[" * 10000]], {}),
            ("union text of a lone high surrogate", [["P_UN__K", '"\\ud800"']], {}),
            ("union text of a lone low surrogate", [["P_UN__K", '"\\udc00"']], {}),
            ("union text of a lone surrogate, broken", [["P_UN__K", '"\\ud800",']], {}),
            ("union text of a pair", [["P_UN__K", '"\\ud83d\\ude00"']], {}),
            ("nested name in capitals", _env("P_SUB__RATE=1"), {}),
            ("strict bool", _env("P_FLAG=true"), {}),
        ],
    )
    _calls(
        case,
        "Raising",
        [
            ("validator passes", _env("NUMBER=3"), {}),
            ("validator raises RuntimeError", _env("NUMBER=1"), {}),
            ("validator raises KeyError", [], {"number": 2}),
        ],
    )
    _calls(
        case,
        "EmptyAlias",
        [
            ("by field names", _env("P_EXTRA=3", "P_VA=6"), {}),
            ("by the second choice", _env("C2=5"), {}),
            ("nothing", [], {}),
            ("init by field name", [], {"extra": 4}),
            ("init by field name in capitals", [], {"EXTRA": 4}),
        ],
    )
    _calls(
        case,
        "LoneChoice",
        [
            ("env", _env("P_LONE=1", "ONLY=2", "P_ONE=3"), {}),
            ("init by the empty choice", [], {"": 4}),
            ("init by field name", [], {"lone": 4}),
            ("init by the choice in capitals", [], {"ONLY": 5}),
        ],
    )
    _calls(
        case,
        "AliasPaths",
        [
            ("pair", _env("PAIR=[1, 2]"), {}),
            ("name before path", _env("SEC=5", "PAIR=[1, 2]"), {}),
            ("first path of choices", _env('DEEP={"k": 3}'), {}),
            ("second path of choices", _env("OTHER=[4]"), {}),
            ("path of one item", _env("WHOLE_KEY=6"), {}),
            ("name after a path", _env("FNAME=7"), {}),
            ("path before a name", _env("FP=[8]", "FNAME=7"), {}),
            ("pair broken", _env("PAIR=[1,"), {}),
            ("pair not json", _env("PAIR=x"), {}),
            ("field names", _env("P_FIRST=1", "FIRST=2", "P_WHOLE=3"), {}),
            ("nested path head", _env("P_SUB__VALS=[3, 4]"), {}),
            ("nested path head not json", _env("P_SUB__VALS=x"), {}),
            ("nested path of choices", _env("P_SUB__CHS=[7]"), {}),
            ("nested name of choices", _env("P_SUB__CH=8"), {}),
            ("nested field name", _env("P_SUB__PICK=9"), {}),
            ("init by path head", [], {"pair": [1, 2]}),
            ("init by path head in capitals", [], {"PAIR": [1, 2], "Deep": {"k": 3}}),
            ("init by field name", [], {"first": 1}),
            ("init and env", _env("PAIR=[5, 6]"), {"sec": 7}),
        ],
    )
    _calls(
        case,
        "ByName",
        [
            ("env", _env("P_ALIASED=1", "THE_ALIAS=2", "P_PATHED=3", "PP=[4]"), {}),
            ("env aliases only", _env("THE_ALIAS=2", "PP=[4]"), {}),
            ("nested path head", _env("P_SUB__VALS=[3, 4]"), {}),
            ("init by field names", [], {"aliased": 1, "pathed": 2}),
            ("init by alias", [], {"the_alias": 1}),
            ("init by field name in capitals", [], {"ALIASED": 1}),
        ],
    )
    _calls(
        case,
        "ByAliasAndName",
        [
            ("env aliases", _env("THE_ALIAS=1", "ONLY=3", "PP=[5]"), {}),
            ("env names", _env("ALIASED=2", "ONE=4", "PATHED=6"), {}),
            (
                "env both",
                _env("ALIASED=2", "THE_ALIAS=1", "ONE=4", "ONLY=3", "PATHED=6", "PP=[5]"),
                {},
            ),
            ("init by name", [], {"one": 1}),
            ("init by both", [], {"only": 2, "one": 3}),
            ("init by both reversed", [], {"one": 3, "only": 2}),
            ("init by path head", [], {"pp": [8]}),
            ("init by path head and name", [], {"pathed": 7, "pp": [8]}),
            ("init and env", _env("ONLY=5"), {"one": 2}),
        ],
    )
    _calls(
        case,
        "BareDict",
        [
            ("nested list", _env("P_BARE__X=[1]", "P_TYPED__X=[1]"), {}),
            ("nested text", _env("P_BARE__X=text", "P_TYPED__X=text"), {}),
            ("nested broken", _env("P_BARE__X=[1,", "P_TYPED__X=[1,"), {}),
            ("two levels", _env("P_BARE__X__Y=1", "P_TYPED__X__Y=1"), {}),
            ("object and nested", _env('P_BARE={"a": 1}', "P_BARE__B=2"), {}),
        ],
    )
    _calls(
        case,
        "Levels",
        [
            ("enum literal", _env("P_SUB__LEVEL=2"), {}),
            ("enum literal other member", _env("P_SUB__LEVEL=1"), {}),
            ("enum literal not json", _env("P_SUB__LEVEL=x"), {}),
            ("int literal", _env("P_SUB__PLAIN=2"), {}),
        ],
    )
    _calls(
        case,
        "NoDecode",
        [("not decoded", _env("ITEMS=[1, 2]"), {}), ("nothing", [], {})],
    )


def _json_files(case: Case) -> None:
    def files(text: bytes) -> dict[str, bytes]:
        return {"config.json": text}

    for label, text in [
        ("object", b'{"number": 2, "sub": {"x": 3}}'),
        ("empty file", b""),
        ("blank file", b"  \n\t\r\n "),
        ("empty object", b"{}"),
        ("broken", b'{"number": }'),
        ("trailing comma", b'{"number": 2,}'),
        ("extra data", b'{"number": 2} {}'),
        ("bom", b'\xef\xbb\xbf{"number": 2}'),
        ("invalid utf-8", b'{"text": "a\xffb"}'),
        ("invalid continuation", b'{"text": "\xc3\x28"}'),
        ("truncated utf-8", b'{"text": "\xe2\x82'),
        ("crlf", b'{"number":\r\n2,\r"text": "a"}'),
        ("cr before an error", b'{"number": 1,\r\r\n"text": }'),
        ("control character", b'{"text": "a\tb"}'),
        ("escapes", b'{"text": "\\u00e9\\ud83d\\ude00\\n"}'),
        ("bad escape", b'{"text": "\\x"}'),
        ("extra key", b'{"unknown": 1}'),
        ("pairs", b"[[1, 2]]"),
        ("str pairs", b'["ab"]'),
        ("str", b'"abc"'),
        ("empty str", b'""'),
        ("int", b"5"),
        ("null", b"null"),
        ("float", b"1.5"),
        ("true", b"true"),
        ("list of ints", b"[1]"),
        ("triple", b"[[1, 2, 3]]"),
        ("object in list", b'[{"a": 1, "b": 2}]'),
        ("unhashable", b"[[[1], 2]]"),
        ("huge float", b'{"number": 1e400}'),
        ("nan", b'{"number": NaN, "text": "x"}'),
        ("huge int", b'{"number": ' + b"9" * 4301 + b"}"),
        ("big int", b'{"number": ' + b"9" * 4300 + b"}"),
        ("deep", b'{"text": ' + b"[" * 40 + b"]" * 40 + b"}"),
        ("duplicate keys", b'{"number": 2, "number": 3}'),
        ("nested list", b'{"items": [1, "2", 3.0]}'),
    ]:
        _calls(case, "FromJson", [(f"file {label}", [], {})], files=files(text))
    _calls(case, "FromJson", [("no file", [], {})])
    _calls(case, "FromJson", [("directory", [], {})], files={"config.json/inner": b"{}"})
    _calls(
        case,
        "FromJson",
        [("unreadable", [], {})],
        files={"config.json": b"{}"},
        unreadable=["config.json"],
    )
    _calls(
        case,
        "FromJson",
        [
            ("env above file", _env("NUMBER=4", "SUB__Y=b"), {}),
            ("init above all", _env("NUMBER=4"), {"number": 9, "sub": {"y": "i"}}),
            ("env json above file", _env('SUB={"y": "j"}'), {}),
        ],
        files=files(b'{"number": 2, "sub": {"x": 3, "y": "f"}, "items": [1]}'),
    )
    _calls(
        case,
        "FromJsonList",
        [
            ("two files", [], {}),
            ("two files and init", [], {"sub": {"x": 7}}),
        ],
        files={"a.json": b'{"number": 2, "sub": {"x": 3}}', "b.json": b'{"sub": {"y": "b"}}'},
    )
    _calls(
        case,
        "FromJsonList",
        [("second file only", [], {})],
        files={"b.json": b'{"number": 5}'},
    )
    _calls(
        case,
        "FromJsonList",
        [("second file broken", [], {})],
        files={"a.json": b'{"number": 2}', "b.json": b"{"},
    )
    _calls(
        case,
        "JsonHome",
        [
            ("home", _env("HOME=<root>/home"), {}),
            ("home with slash", _env("HOME=<root>/home/"), {}),
            ("other home", _env("HOME=<root>"), {}),
        ],
        files={"home/home.json": b'{"number": 3}'},
    )
    _calls(
        case,
        "JsonHome",
        [
            ("home in the working folder", _env("HOME=."), {}),
            ("home in the working folder with slashes", _env("HOME=././"), {}),
        ],
        files={"home.json": b'{"number": 4}'},
    )
    _calls(
        case,
        "JsonHome",
        [
            ("home in the working folder, file not readable", _env("HOME=."), {}),
            ("home in the working folder with a slash, file not readable", _env("HOME=./"), {}),
        ],
        files={"home.json": b'{"number": 4}'},
        unreadable=["home.json"],
    )
    _calls(
        case,
        "JsonLongName",
        [("long name after a broken file", [], {})],
        files={"config.json": b"{"},
    )
    _calls(case, "JsonRelativeLong", [("no folder a", [], {})])
    _calls(case, "JsonRelativeLong", [("a file a", [], {})], files={"a": b"{}"})
    _calls(case, "JsonRelativeTooLong", [("no folder a", [], {})])
    _calls(
        case,
        "JsonClosed",
        [("folder not searchable", [], {})],
        files={"closed/c.json": b"{}"},
        unreadable=["closed"],
    )
    _calls(
        case,
        "JsonNotThere",
        [("names that are not there", [], {})],
        files={"f": b"x", "config.json": b'{"number": 2}'},
    )
    _calls(
        case,
        "JsonEncodingUpper",
        [("text in UTF-8", [], {})],
        files={"config.json": '{"number": 5, "text": "Québec"}'.encode()},
    )
    _calls(case, "JsonEncodingOther", [("no file to decode", [], {})])
    _calls(
        case,
        "JsonEncodingDash",
        [("text in UTF-8", [], {})],
        files={"config.json": '{"number": 5, "text": "Québec"}'.encode()},
    )
    for name in ("JsonEncodingNul", "JsonEncodingUnknown", "JsonEncodingHex"):
        _calls(case, name, [("no file to open", [], {})])
        _calls(case, name, [("a file", [], {})], files={"config.json": b'{"number": 5}'})
        _calls(
            case,
            name,
            [("a file not readable", [], {})],
            files={"config.json": b'{"number": 5}'},
            unreadable=["config.json"],
        )
    _calls(
        case,
        "JsonFirst",
        [
            ("json above init", _env("NUMBER=3", "TEXT=env"), {"number": 2, "text": "init"}),
        ],
        files=files(b'{"number": 1}'),
    )


JSON_TEXTS: list[str] = [
    "0", "-0", "1.5", "-1.5e-3", "1E400", "-1e400", "1e-400", "12345678901234567890",
    "0.1", "1.0", "1e5", "1E+2", "01", "1.", ".5", "-", "+1", "1e", "1e+", "--1",
    "true", "false", "null", "NaN", "Infinity", "-Infinity", "nan", "TRUE", "nul",
    '"a"', '""', '"\\""', '"\\\\"', '"\\/"', '"\\b\\f\\n\\r\\t"', '"\\u0041"', '"\\u00e9"',
    '"\\ud83d\\ude00"', '"\\u12"', '"\\u12G4"', '"\\x"', '"a',
    '"a\nb"', '"a\x01"', '"\x7f"', '"é€😀"', "[]", "[1, 2]", "[1,]", "[1 2]", "[", "]",
    "{}", '{"a": 1}', '{"a": 1,}', '{"a" 1}', '{"a": }', "{a: 1}", "{'a': 1}", '{"a": 1, "a": 2}',
    '{"b": 1, "a": 2}', '{"a": [1, {"b": null}]}', " \t\n\r 1 \t\n\r ", "", " ", "1 2",
    "﻿1", " 1", "1 ", "[1]x", '{"a": 1}}', "[\n1,\n2,\n]", '{\n"a":\n}',
    " 1", "9" * 4300, "9" * 4301, "-" + "9" * 4301, "1" * 30 + ".5", "0x10", "1_000",
    "[" * 9000 + "]" * 9000, "[" * 10000 + "]" * 10000, '{"a":' * 9000 + "1" + "}" * 9000,
    '{"a":' * 10000 + "1" + "}" * 10000, "[" * 10000, "[" * 9000, "[{" * 3000,
    "[" * 9000 + "1" + "]" * 8999 + ",]",
    '"😀"', "[1, \"x\", 2.5, true, null, [], {}]",
    '"\\ud800"', '"\\udc00"', '"\\udc00\\ud800"', '"\\ud800\\u0041"', '"\\ud800',
    '{"\\ud800": 1}', '{"\\ud800": 1, "\\ud801": 2}', '{"\\ud800": 1, "\\ud800": 2}',
    '{"a": "\\udc00", "a": 0}', '["\\ud800",]', '{"a": {"b": "\\ud800"}, "a": 1}',
    '{"a": "\\ud800", "a": "\\uffff"}', '["\\uffff", "\\ud800x"]', '"\\uffff\uffff"',
    '[{"a": "\\ud800"}, "\\ud800" 1]', '{"\\ud800": 1, "\\ud800": 2, "\\ud800": 3}',
]  # fmt: skip

HASHED_TEXTS: list[str] = [
    "", "a", "b", "ab", "number", "the_alias", "aliased", "o1", "o2", "other", "general",
    "12345678", "123456789", "é", "€", "😀", "aé", "a€", "a😀", "x" * 100, "\x00", "ÿ",
    "Ā", "￿", "\U00010000", "optimization", "data_folder_path",
]  # fmt: skip


def record() -> list[Case]:
    """Record the cases of the sources and of the JSON reader."""
    builds = Case(
        "settings/sources/build",
        build,
        "BaseSettings(...): the values of each source, the merged values and the validation "
        "of scalar, nested, case-sensitive, prefixed and strict settings classes over many "
        "environments and init values.",
        causes=True,
    )
    _flat(builds)
    _nested(builds)
    _others(builds)
    json_builds = Case(
        "settings/sources/json/build",
        build,
        "BaseSettings(...) with JSON files: broken, empty and odd files, file errors, the "
        "order against init and the environment, two files, a file below the home folder.",
        causes=True,
    )
    _json_files(json_builds)
    deep_builds = Case(
        "settings/sources/build_deep",
        build_deep,
        "BaseSettings(...) of values nested 9000 levels deep: JSON texts of the environment, "
        "9000 nested delimiters in a name, a JSON file, init values; each value as its chain "
        "of single items. And the depth up to which the dump of the init values dumps a model.",
        causes=True,
    )
    _deep_builds(deep_builds)
    deep_constructs = Case(
        "settings/sources/construct_deep",
        construct_deep,
        "cls(...) of values nested 30000 levels deep: below the nested delimiters of a "
        "name, a variable over them, a model holding a deep value as init: the shape of "
        "each field of the instance.",
    )
    for label, environ, init in CONSTRUCT_DEEP_CALLS:
        deep_constructs.call(label, "Container", environ, init)
    expansions = Case(
        "settings/sources/json/expanduser",
        expanduser,
        "Path.expanduser() of pathlib 3.13 with HOME: the home folder at the root, empty, "
        "with slashes, starting with ~, and paths with and without ~.",
    )
    for home in [
        "/", "", "///", "/home/u", "/home/u/", "//x", "//", "~", "~/z", "rel/h",
        ".", "./", "././", "./h", "h/.", "a/./b", "..",
    ]:  # fmt: skip
        for path in ["~", "~/", "~/file", "~/a/b", "/abs", "rel", "./~"]:
            expansions.call(f"{path!r} with HOME={home!r}", path, home)
    checks = Case(
        "settings/sources/fs/path_checks",
        path_checks,
        "Path.exists(), is_file() and is_dir() of pathlib 3.13: a folder, a file, a name "
        "below a file or below a folder that cannot be entered, NUL, a name too long.",
    )
    tree = {"d/f": b"x", "closed/x": b"x"}
    for name in [
        "d", "d/", "d/f", "d/f/", "d/f/x", "closed", "closed/x", "closed/missing", "missing",
        "", ".", "a\x00b", "x" * 300, "d/" + "x" * 300,
    ]:  # fmt: skip
        checks.call(repr(name), tree, ["closed"], name)
    constructs = Case(
        "settings/sources/construct",
        construct,
        "cls(...) of a settings class: the instance or the ValidationError, from the "
        "environment, init values and a JSON file.",
    )
    for label, settings, environ, files, init, options in CONSTRUCT_CALLS:
        constructs.call(label, settings, environ, files, encode(init), options)
    encoding_names = Case(
        "settings/sources/json/is_utf8_encoding",
        is_utf8_encoding,
        "Whether the codec lookup of open() takes an encoding name for UTF-8: case, "
        "separators, the aliases of the encodings package, other codecs and unknown names.",
    )
    for name in ENCODING_NAMES:
        encoding_names.call(repr(name), name)
    for name in _codec_names():
        for spelling in dict.fromkeys((name, name.upper().replace("_", "-"))):
            if spelling not in ENCODING_NAMES:
                encoding_names.call(f"codec name {spelling!r}", spelling)
    json_loads = Case(
        "settings/sources/pyjson/loads",
        loads,
        "json.loads of CPython: numbers, constants, strings and escapes, containers, the "
        "message and position of each error, the digit limit of ints, and nesting that every "
        "caller decodes (9000 levels) or that raises for every caller (10000 levels).",
        causes=True,
    )
    for text in JSON_TEXTS:
        json_loads.call(f"{text[:40]!r} ({len(text)})", text)
    hashes = Case(
        "settings/sources/pyset/str_hash",
        str_hash,
        "hash() of str with PYTHONHASHSEED=0: SipHash-1-3 over the PEP 393 bytes.",
    )
    for text in HASHED_TEXTS:
        hashes.call(repr(text), text)
    orders = Case(
        "settings/sources/pyset/set_order",
        set_order,
        "The order of a set of str and of an intersection: small and resized tables, "
        "linear probing, collisions, the smaller set walked first.",
    )
    words = [f"w{i}" for i in range(40)]
    letters = [chr(c) for c in range(ord("a"), ord("z") + 1)]
    for label, items, other in [
        ("empty", [], []),
        ("one", ["a"], ["a"]),
        ("field names", ["the_alias", "aliased"], ["aliased", "the_alias", "o1"]),
        ("five", words[:5], words[2:4]),
        ("resized", words[:6], words[:40:3]),
        ("forty", words, words[::-1][:7]),
        ("letters", letters, letters[5:20]),
        ("duplicates", ["a", "b", "a", "c", "b"], ["c", "a"]),
        ("other larger", words[:3], words),
        ("equal sizes, colliding", ["k443", "k622"], ["k622", "k443"]),
        ("unicode", ["é", "€", "😀", "a", "aé"], ["😀", "€"]),
    ]:
        orders.call(label, items, other)
    return [
        builds,
        json_builds,
        deep_builds,
        deep_constructs,
        constructs,
        expansions,
        checks,
        encoding_names,
        json_loads,
        hashes,
        orders,
    ]
