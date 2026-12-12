"""Python values and pydantic outcomes in the form of a golden case.

The golden codec (``parity/codec.py``) holds plain JSON, floats with their bits and bytes. A
value that pydantic receives or returns can be more: a tuple, a set, an int of any size, an
enum member, a model instance, a path. The targets ``parity/targets/pydantic*.py`` write such
values in a tagged form that the Rust test (``eos-pydantic/tests``) reads back:

- ``None``, ``bool``, ``str``, ``float``, ``bytes``: as themselves.
- ``int``: a JSON number if it fits 64 bits with a sign, else ``["int", "<decimal>"]``, also
  beyond the 4300 digits of ``sys.get_int_max_str_digits``.
- ``list``, ``tuple``, ``set``, ``frozenset``: ``["list", item, ...]`` and so on, the items in
  the order Python iterates them.
- ``dict``: a JSON object if every key is a ``str`` that is not a tag of the golden codec,
  else ``["dict", [key, value], ...]``, in the order of the dict.
- an enum member: ``["enum", "<class>", "<member name>"]``.
- a model instance: ``["model", "<class>", {field: value, ...}, [field set, sorted], extra]``
  with the fields in the order of ``__dict__`` and ``extra`` the encoded
  ``__pydantic_extra__`` (``None`` when the model keeps no extra).
- ``pathlib.PurePath`` and its subclasses: ``["path", "<class>", "<str>"]``; ``uuid.UUID``:
  ``["uuid", "<str>"]``.
- an exception: ``["exception", "<class>", "<str>"]`` (the ``ctx`` of a ``value_error``).
- an object of a class a target registers with ``register_ext``: ``["<tag>", item, ...]``.

A list is always tagged, so the forms do not overlap. Anything else raises ``TypeError``.
"""

import enum
import sys
from pathlib import PurePath
from collections.abc import Callable
from typing import Any
from uuid import UUID

from pydantic import BaseModel, ValidationError

# Keys that the golden codec reserves for its tagged values.
_RESERVED_KEYS = frozenset({"$f64", "$np", "$nd", "$bytes", "$shared"})

# Classes of the targets, by class: their tag and the encoded items of an object.
_EXT_CLASSES: dict[type, tuple[str, Callable[[Any], list[Any]]]] = {}
# The same classes by tag: the object of the decoded items.
_EXT_TAGS: dict[str, Callable[..., Any]] = {}

_INT64_MIN = -(2**63)
_INT64_MAX = 2**63 - 1


def register_ext(
    cls: type, tag: str, items: Callable[[Any], list[Any]], build: Callable[..., Any]
) -> None:
    """Give the objects of ``cls`` the form ``[tag, *items(object)]``, read back by ``build``.

    Args:
        cls: The class of the objects (exactly, not its subclasses).
        tag: The tag, distinct from the tags of the module docstring.
        items: The encoded items of an object.
        build: The object of the decoded items.
    """
    _EXT_CLASSES[cls] = (tag, items)
    _EXT_TAGS[tag] = build


def _unlimited(convert: Callable[[Any], Any], value: Any) -> Any:
    """Return ``convert(value)`` with the limit of ``sys.set_int_max_str_digits`` lifted."""
    limit = sys.get_int_max_str_digits()
    sys.set_int_max_str_digits(0)
    try:
        return convert(value)
    finally:
        sys.set_int_max_str_digits(limit)


def encode(value: Any) -> Any:
    """Return ``value`` in the tagged form described in the module docstring."""
    kind = type(value)
    if value is None or kind is bool or kind is str or kind is float or kind is bytes:
        return value
    if kind is int:
        if _INT64_MIN <= value <= _INT64_MAX:
            return value
        return ["int", _unlimited(str, value)]
    if kind is list:
        return ["list", *(encode(item) for item in value)]
    if kind is tuple:
        return ["tuple", *(encode(item) for item in value)]
    if kind is set:
        return ["set", *(encode(item) for item in value)]
    if kind is frozenset:
        return ["frozenset", *(encode(item) for item in value)]
    if kind is dict:
        if all(type(key) is str and key not in _RESERVED_KEYS for key in value):
            return {key: encode(item) for key, item in value.items()}
        return ["dict", *([encode(key), encode(item)] for key, item in value.items())]
    if isinstance(value, enum.Enum):
        return ["enum", kind.__name__, value.name]
    if isinstance(value, BaseModel):
        extra = value.__pydantic_extra__
        return [
            "model",
            kind.__name__,
            {key: encode(item) for key, item in value.__dict__.items()},
            sorted(value.model_fields_set),
            None if extra is None else encode(extra),
        ]
    if isinstance(value, PurePath):
        return ["path", kind.__name__, str(value)]
    if kind is UUID:
        return ["uuid", str(value)]
    if isinstance(value, BaseException):
        return ["exception", kind.__name__, str(value)]
    if kind in _EXT_CLASSES:
        tag, items = _EXT_CLASSES[kind]
        return [tag, *items(value)]
    raise TypeError(f"no golden form for a value of type {kind.__qualname__}: {value!r}")


def decode(
    value: Any,
    enums: dict[str, type[enum.Enum]],
    models: dict[str, type[BaseModel]],
) -> Any:
    """Return the Python value of an encoded input.

    Args:
        value: The encoded value.
        enums: The enum classes an encoded member may name.
        models: The model classes an encoded instance may name.
    """
    if isinstance(value, dict):
        return {key: decode(item, enums, models) for key, item in value.items()}
    if not isinstance(value, list):
        return value
    tag, *items = value
    if tag == "int":
        return _unlimited(int, items[0])
    if tag == "list":
        return [decode(item, enums, models) for item in items]
    if tag == "tuple":
        return tuple(decode(item, enums, models) for item in items)
    if tag == "set":
        return {decode(item, enums, models) for item in items}
    if tag == "frozenset":
        return frozenset(decode(item, enums, models) for item in items)
    if tag == "dict":
        return {decode(key, enums, models): decode(item, enums, models) for key, item in items}
    if tag == "enum":
        return enums[items[0]][items[1]]
    if tag == "path":
        return PurePath(items[1]) if items[0] == "PurePosixPath" else _path(items[1])
    if tag == "uuid":
        return UUID(items[0])
    if tag == "model":
        fields, fields_set, extra = items[1:]
        return _instance(
            models[items[0]],
            decode(fields, enums, models),
            fields_set,
            decode(extra, enums, models),
        )
    if tag in _EXT_TAGS:
        return _EXT_TAGS[tag](*(decode(item, enums, models) for item in items))
    raise ValueError(f"unknown tag {tag!r}")


def _instance(
    cls: type[BaseModel],
    fields: dict[str, Any],
    fields_set: list[str],
    extra: dict[str, Any] | None,
) -> BaseModel:
    """Return an instance of ``cls`` with exactly the given state, as ``model_construct`` sets it."""
    instance = cls.__new__(cls)
    object.__setattr__(instance, "__dict__", fields)
    object.__setattr__(instance, "__pydantic_fields_set__", set(fields_set))
    if not cls.__pydantic_root_model__:
        object.__setattr__(instance, "__pydantic_extra__", extra)
    if cls.__pydantic_post_init__:
        instance.model_post_init(None)
    elif not cls.__pydantic_root_model__:
        object.__setattr__(instance, "__pydantic_private__", None)
    return instance


def _path(text: str) -> Any:
    """Return ``pathlib.Path(text)``."""
    from pathlib import Path

    return Path(text)


def error_outcome(error: ValidationError) -> dict[str, Any]:
    """Return what a caller sees of a ``ValidationError``."""
    return {
        "title": error.title,
        "count": error.error_count(),
        "errors": encode(error.errors()),
        "str": str(error),
        "json": attempt(error.json),
    }


def attempt(func: Callable[[], Any]) -> dict[str, Any]:
    """Return ``{"ok": func()}``, or ``{"raised": [class, message]}`` of what it raises."""
    try:
        return {"ok": func()}
    except Exception as error:  # noqa: BLE001 - every exception is an observation
        return {"raised": [type(error).__name__, str(error)]}


def instance_outcome(instance: BaseModel, private: bool = True) -> dict[str, Any]:
    """Return what a caller sees of a model, each observation on its own.

    The ``repr`` and the three dumps (``model_dump``, ``model_dump(mode="json")`` and
    ``model_dump_json``) are each ``{"ok": ...}`` or ``{"raised": [class, message]}``, so
    one that fails hides none of the others. ``private`` adds ``__pydantic_private__``
    (left out where its values are random).
    """
    outcome = {
        "repr": attempt(lambda: repr(instance)),
        "fields_set": sorted(instance.model_fields_set),
        "value": encode(instance),
        "dump": attempt(lambda: encode(BaseModel.model_dump(instance))),
        "dump_json_mode": attempt(lambda: encode(BaseModel.model_dump(instance, mode="json"))),
        "dump_json": attempt(lambda: BaseModel.model_dump_json(instance)),
    }
    if private:
        outcome["private"] = encode(instance.__pydantic_private__)
    return outcome
