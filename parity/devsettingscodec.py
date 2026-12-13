"""What the targets ``parity/targets/devsettings*.py`` record of the settings models of devices.

The models of ``akkudoktoreos/devices/settings`` are what a user writes into the
configuration file. The targets record, for each model, what pydantic accepts and refuses
(``validate``), assignment (``assign``), the dumps (``dump``) and the field descriptions
(``describe``), in the tagged form of ``parity/pydanticcodec.py``. The Rust crate
``eos-devsettings`` declares the models on ``eos-pydantic`` and replays them.

Some fields wait for other packages of the port (dates, time windows, nested models with
dates). A model names them in ``waiting``: the outcomes leave them out (``__dict__``, fields
set, dumps with ``exclude``) and the inputs never set them, so the Rust declaration without
them gives the same outcome. ``repr`` is recorded only for a model without such fields.

The default factory ``device_default_id`` draws a random id; ``describe`` records its name in
place of a drawn value.

The validator of ``charge_rates`` returns a numpy array, which strict validation refuses with
the array as input; such an array has the form ``["ndarray", *floats]`` (one-dimensional
float64 arrays only).

Some models read device profiles through the profile store, a process-wide singleton that
needs the configuration. ``profile_store`` replaces ``get_profile_store`` of
``akkudoktoreos.devices.profile.profilestore`` for the duration of a call by a store of fixed
profiles that the case states as data (``StubProfileStore``), and puts the original back.
"""

import contextlib
import enum
from typing import Any, Callable, Iterator, Optional

from pydantic import BaseModel, ValidationError
from pydantic.fields import ComputedFieldInfo, FieldInfo
from pydantic_core import PydanticUndefined

import numpy as np

from parity.pydanticcodec import decode, encode, error_outcome, register_ext


def _array_items(array: Any) -> list[Any]:
    """Return the floats of a one-dimensional float64 array."""
    if array.ndim != 1 or array.dtype != np.float64:
        raise TypeError(f"no golden form for the array {array!r}")
    return list(array.tolist())


def _array(*items: float) -> Any:
    """Return the float64 array of the items."""
    return np.array(items, dtype=float)


register_ext(np.ndarray, "ndarray", _array_items, _array)

# The text ``describe`` records for the default factory that draws a random device id.
RANDOM_DEVICE_ID = "<random device id>"


class Registry:
    """The model and enum classes a target names, and the fields each model leaves out.

    Attributes:
        models: Model classes by name.
        enums: Enum classes by name.
        waiting: Per model name, the fields that wait for another package.
        store: Wraps each call in the profile store of its case, see ``profile_store``.
    """

    def __init__(
        self,
        models: list[type[BaseModel]],
        enums: Optional[list[type[enum.Enum]]] = None,
        waiting: Optional[dict[str, tuple[str, ...]]] = None,
    ) -> None:
        """Register the classes."""
        self.models = {cls.__name__: cls for cls in models}
        self.enums = {cls.__name__: cls for cls in enums or []}
        self.waiting = waiting or {}

    def decode(self, value: Any) -> Any:
        """Return the Python value of an encoded input."""
        return decode(value, self.enums, self.models)


def _encode_instance(instance: BaseModel, waiting: tuple[str, ...]) -> Any:
    """Return ``encode(instance)`` without the waiting fields."""
    extra = instance.__pydantic_extra__
    return [
        "model",
        type(instance).__name__,
        {key: encode(item) for key, item in instance.__dict__.items() if key not in waiting},
        sorted(set(instance.model_fields_set) - set(waiting)),
        None if extra is None else encode(extra),
    ]


def instance_outcome(instance: BaseModel, waiting: tuple[str, ...]) -> dict[str, Any]:
    """Return the repr, fields set, value and dumps of a model, the waiting fields left out."""
    exclude = set(waiting) or None
    return {
        "repr": None if waiting else repr(instance),
        "fields_set": sorted(set(instance.model_fields_set) - set(waiting)),
        "value": _encode_instance(instance, waiting),
        "dump": encode(BaseModel.model_dump(instance, exclude=exclude)),
        "dump_json": BaseModel.model_dump_json(instance, exclude=exclude),
    }


def validate(registry: Registry, model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with a model: ``python``, ``strict``, ``json`` or ``json_strict``."""
    cls = registry.models[model]
    try:
        if kind == "python":
            instance = cls.model_validate(registry.decode(data))
        elif kind == "strict":
            instance = cls.model_validate(registry.decode(data), strict=True)
        elif kind == "json":
            instance = cls.model_validate_json(data)
        else:
            instance = cls.model_validate_json(data, strict=True)
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": instance_outcome(instance, registry.waiting.get(model, ()))}


def error_outcome_without_input(error: ValidationError) -> dict[str, Any]:
    """Return ``error_outcome`` without the inputs: the errors without ``input``, no texts.

    An error of a model validator on assignment holds the whole instance as its input,
    with the waiting fields; ``str`` and ``json`` show it too.
    """
    return {
        "title": error.title,
        "count": error.error_count(),
        "errors": encode(
            [{key: item for key, item in line.items() if key != "input"} for line in error.errors()]
        ),
    }


def assign(registry: Registry, model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate ``data``, then assign ``value`` to the attribute ``field``.

    For a model with waiting fields an error is recorded without its inputs, see
    ``error_outcome_without_input``.
    """
    instance = registry.models[model].model_validate(registry.decode(data))
    try:
        setattr(instance, field, registry.decode(value))
    except ValidationError as error:
        if registry.waiting.get(model):
            return {"error": error_outcome_without_input(error)}
        return {"error": error_outcome(error)}
    return {"ok": instance_outcome(instance, registry.waiting.get(model, ()))}


def dump(registry: Registry, model: str, data: Any, options: dict[str, Any]) -> dict[str, Any]:
    """Validate ``data``, then return ``model_dump`` and ``model_dump_json`` with ``options``.

    ``options`` holds the keywords of both (``mode`` only for ``model_dump``, ``indent`` only
    for ``model_dump_json``). The waiting fields are excluded.
    """
    instance = registry.models[model].model_validate(registry.decode(data))
    keywords = {key: registry.decode(value) for key, value in options.items()}
    waiting = registry.waiting.get(model, ())
    if waiting:
        keywords["exclude"] = set(waiting)
    indent = keywords.pop("indent", None)
    python = BaseModel.model_dump(instance, **keywords)
    keywords.pop("mode", None)
    return {
        "python": encode(python),
        "json": BaseModel.model_dump_json(instance, indent=indent, **keywords),
    }


def _factory_value(factory: Callable[[], Any]) -> Any:
    """Return what ``describe`` records of a default factory."""
    if getattr(factory, "__name__", "") == "device_default_id":
        return RANDOM_DEVICE_ID
    return encode(factory())


def _field_description(name: str, info: FieldInfo) -> dict[str, Any]:
    """Return what ``model_fields`` states of one field, the default factory called."""
    validation_alias = info.validation_alias
    if validation_alias is None:
        aliases: list[str] = []
    elif isinstance(validation_alias, str):
        aliases = [validation_alias]
    else:
        aliases = [str(choice) for choice in getattr(validation_alias, "choices")]
    factory = info.default_factory
    return {
        "name": name,
        "required": info.is_required(),
        "default": None if info.default is PydanticUndefined else encode(info.default),
        "factory": None if factory is None else _factory_value(factory),  # type: ignore[arg-type]
        "alias": info.alias,
        "validation_alias": aliases,
        "serialization_alias": info.serialization_alias,
        "title": info.title,
        "description": info.description,
        "examples": None if info.examples is None else encode(info.examples),
        "deprecated": None if info.deprecated is None else str(info.deprecated),
        "json_schema_extra": None
        if info.json_schema_extra is None
        else encode(info.json_schema_extra),
        "exclude": bool(info.exclude),
        "frozen": bool(info.frozen),
        "repr": info.repr,
    }


def _computed_description(name: str, info: ComputedFieldInfo) -> dict[str, Any]:
    """Return what ``model_computed_fields`` states of one computed field."""
    return {
        "name": name,
        "description": info.description,
        "json_schema_extra": None
        if info.json_schema_extra is None
        else encode(info.json_schema_extra),
        "repr": info.repr,
    }


# The configuration keys the models of EOS set, with pydantic's defaults.
CONFIG_DEFAULTS: dict[str, Any] = {
    "extra": "ignore",
    "frozen": False,
    "validate_assignment": False,
    "populate_by_name": False,
    "use_enum_values": False,
    "arbitrary_types_allowed": False,
    "allow_inf_nan": True,
    "strict": False,
    "validate_default": False,
}


def describe(registry: Registry, model: str) -> dict[str, Any]:
    """Return the field descriptions of a model, its configuration and its waiting fields.

    The waiting fields are listed by name and left out of ``fields``.
    """
    cls = registry.models[model]
    waiting = registry.waiting.get(model, ())
    model_config: dict[str, Any] = dict(cls.model_config)
    config = {
        key: encode(model_config[key])
        for key, default in CONFIG_DEFAULTS.items()
        if model_config.get(key, default) != default
    }
    return {
        "fields": [
            _field_description(name, info)
            for name, info in cls.model_fields.items()
            if name not in waiting
        ],
        "waiting": [name for name in cls.model_fields if name in waiting],
        "computed": [
            _computed_description(name, info) for name, info in cls.model_computed_fields.items()
        ],
        "config": config,
    }


# --------------------------------------------------------------------------------------
# Profile store
# --------------------------------------------------------------------------------------


class StubProfileStore:
    """A profile store of fixed profiles: ``get(document_type, name)`` as the real store.

    Attributes:
        profiles: Per profile kind (``battery``, ``inverter``) and name, the compiled
            profile or the exception the real store would raise.
    """

    def __init__(self, profiles: dict[str, dict[str, Any]]) -> None:
        """Keep the profiles."""
        self.profiles = profiles

    def get(self, document_type: Any, name: str, **options: Any) -> Any:
        """Return the profile, or raise the exception stated for it."""
        profile = self.profiles.get(document_type.profile_kind, {}).get(name)
        if profile is None:
            raise FileNotFoundError(f"No {document_type.profile_kind} profile '{name}'.")
        if isinstance(profile, BaseException):
            raise profile
        return profile


@contextlib.contextmanager
def profile_store(store: StubProfileStore) -> Iterator[None]:
    """Let ``get_profile_store()`` return ``store`` while the block runs."""
    from akkudoktoreos.devices.profile import profilestore

    original = profilestore.get_profile_store
    setattr(profilestore, "get_profile_store", lambda: store)
    try:
        yield
    finally:
        setattr(profilestore, "get_profile_store", original)


EXCEPTIONS: dict[str, type[Exception]] = {
    "FileNotFoundError": FileNotFoundError,
    "ValueError": ValueError,
    "OSError": OSError,
    "RuntimeError": RuntimeError,
    "TimeoutError": TimeoutError,
    "BlockingIOError": BlockingIOError,
    "InterruptedError": InterruptedError,
    "ConnectionResetError": ConnectionResetError,
    "ProcessLookupError": ProcessLookupError,
    "UnicodeError": UnicodeError,
}


def exception(spec: list[str]) -> Exception:
    """Return the exception ``[class, message]``."""
    return EXCEPTIONS[spec[0]](spec[1])


def raised_measurement(value: Any) -> Optional[Exception]:
    """Return the exception of a measurement sentinel, None for a value.

    Only the exact triple ``["raise", class, message]`` with a class of ``EXCEPTIONS`` and a
    text message is a sentinel; every other value, a list among them, is a measured value.
    """
    if (
        isinstance(value, list)
        and len(value) == 3
        and value[0] == "raise"
        and value[1] in EXCEPTIONS
        and isinstance(value[2], str)
    ):
        return exception(value[1:])
    return None
