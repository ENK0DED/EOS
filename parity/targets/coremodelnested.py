"""Golden cases of ``PydanticModelNestedValueMixin`` of ``akkudoktoreos/core/pydantic.py``.

``rust/crates/eos-coremodel`` walks the same paths through the same models
(``parity/coremodelmodels.py``): small models written for the purpose and five date-free
models of EOS. Every path kind is recorded: paths that exist, that do not exist, that hit
``None`` (and initialize a value on the way), a list index out of range or one that is no
number, a value of a wrong type, a value that fails validation, a frozen model, a root
model; and the callbacks of ``track_nested_value`` with their arguments and order.

``set_nested_value`` changes the model in place and may raise after it changed it, so its
outcome is the model afterwards, the calls of the callbacks and the exception (class,
``str`` and the chain of ``__cause__``) or ``None``. Values are in the tagged form of
``parity/pydanticcodec.py``; a type hint is written as its ``repr``.
"""

from typing import Any

from akkudoktoreos.core.pydantic import PydanticModelNestedValueMixin
from parity.case import Case
from parity.coremodelmodels import MODELS, build, encode, exception

# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------


def get_nested_value(model: str, data: Any, path: str) -> Any:
    """Return ``instance.get_nested_value(path)`` of the instance ``build(model, data)``."""
    return encode(build(model, data).get_nested_value(path))


def validate_path_structure(model: str, data: Any, path: str) -> None:
    """Call ``instance._validate_path_structure(path)``."""
    build(model, data)._validate_path_structure(path)


def get_key_types(model: str, key: str) -> list[str]:
    """Return the ``repr`` of each type of ``_get_key_types(Model, key)``."""
    types = PydanticModelNestedValueMixin._get_key_types(MODELS[model], key)
    return [repr(item) for item in types]


def initialize_value(model: str, key: str, position: int) -> Any:
    """Return ``_initialize_value`` of the type at ``position`` of ``_get_key_types``."""
    types = PydanticModelNestedValueMixin._get_key_types(MODELS[model], key)
    return encode(PydanticModelNestedValueMixin._initialize_value(types[position]))


def track_nested_value(model: str, data: Any, paths: list[str]) -> list[Any]:
    """Register one callback per path in order and return the registry afterwards.

    The registry (``get_private_attr(instance, "nested_value_callbacks")``) is written as
    its paths in order with the number of callbacks of each.
    """
    from akkudoktoreos.core.pydantic import get_private_attr

    instance = build(model, data)

    def callback(*_: Any) -> None:
        pass

    for path in paths:
        instance.track_nested_value(path, callback)
    registry = get_private_attr(instance, "nested_value_callbacks", {})
    return [[path, len(callbacks)] for path, callbacks in registry.items()]


def set_nested_value(
    model: str, data: Any, track: list[list[str]], path: str, value: Any
) -> dict[str, Any]:
    """Register callbacks, call ``instance.set_nested_value(path, value)``, return the outcome.

    ``track`` holds ``[path, name]`` pairs: a callback per name (``a``, ``b``, ...) is one
    function object, registered for each path in order, so a name given twice for one path
    is one function registered twice. A callback logs its name, the set path and the old
    and new value; the callback named ``raise`` then raises ``ValueError("callback
    failed")``.
    """
    from parity.coremodelmodels import ENUMS
    from parity.pydanticcodec import decode

    instance = build(model, data)
    log: list[Any] = []
    callbacks: dict[str, Any] = {}

    def make(name: str) -> Any:
        def callback(target: Any, set_path: str, old: Any, new: Any) -> None:
            log.append([name, target is instance, set_path, encode(old), encode(new)])
            if name == "raise":
                raise ValueError("callback failed")

        return callback

    for tracked, name in track:
        if name not in callbacks:
            callbacks[name] = make(name)
        instance.track_nested_value(tracked, callbacks[name])
    error = None
    try:
        instance.set_nested_value(path, decode(value, ENUMS, MODELS))
    except Exception as raised:
        error = exception(raised)
    return {"model": encode(instance), "log": log, "error": error}


def set_nested_value_reads(track: list[str], path: str) -> dict[str, Any]:
    """Return how often ``Counted()``'s computed fields were read by ``set_nested_value``.

    A callback that does nothing is registered for each path of ``track`` first; then the
    counter is reset and ``set_nested_value(path, 3)`` called. ``set_nested_value`` reads
    the old value at ``path`` on every call, with or without callbacks, and drops the
    errors of that read.
    """
    from parity.coremodelmodels import COUNTED_READS, Counted

    instance = Counted()

    def callback(target: Any, set_path: str, old: Any, new: Any) -> None:
        """Do nothing."""

    for tracked in track:
        instance.track_nested_value(tracked, callback)
    COUNTED_READS[0] = 0
    error = None
    try:
        instance.set_nested_value(path, 3)
    except Exception as raised:
        error = exception(raised)
    return {"error": error, "reads": COUNTED_READS[0], "model": encode(instance)}


def copy_set_nested_value(
    model: str,
    data: Any,
    track: list[list[str]],
    before: list[list[Any]],
    path: str,
    value: Any,
) -> dict[str, Any]:
    """Register callbacks on an instance, then ``set_nested_value`` on its ``model_copy()``.

    ``before`` holds ``[path, value]`` pairs set on the instance with ``set_nested_value``
    before it is copied. The copy has the ``_uuid`` of the instance, so the private state
    of the instance is found for the copy while the copy compares equal to it. The outcome
    holds the copy, the instance, the calls of the callbacks (``target is copy``) and the
    exception or None.
    """
    from parity.coremodelmodels import ENUMS
    from parity.pydanticcodec import decode

    instance = build(model, data)
    log: list[Any] = []

    def make(name: str) -> Any:
        def callback(target: Any, set_path: str, old: Any, new: Any) -> None:
            log.append([name, target is copy, set_path, encode(old), encode(new)])

        return callback

    copy: Any = None
    for tracked, name in track:
        instance.track_nested_value(tracked, make(name))
    for before_path, before_value in before:
        instance.set_nested_value(before_path, decode(before_value, ENUMS, MODELS))
    copy = instance.model_copy()
    error = None
    try:
        copy.set_nested_value(path, decode(value, ENUMS, MODELS))
    except Exception as raised:
        error = exception(raised)
    return {"model": encode(copy), "original": encode(instance), "log": log, "error": error}


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------

SETTINGS: dict[str, Any] = {
    "name": "base",
    "count": 3,
    "address": {"city": "Berlin"},
    "items": ["list", {"name": "one", "value": 1}, {"name": "two", "tags": ["list", "t"]}],
    "numbers": ["list", 1, 2, 3],
    "nested_numbers": ["list", ["list", 0.5, 1.5], ["list"]],
    "mapping": {"a": 1, "b": 2},
    "models": {"home": {"city": "Paris", "zip_code": "75001"}},
    "deep": {"x": ["list", {"name": "deep"}]},
    "plain": {"x": 4},
    "frozen": {"level": 2},
    "open": {"a": 2, "extra_key": "kept"},
    "tags": ["list", "t1", "t2"],
    "union_list": ["list", 7],
    "tup": ["tuple", 1, 2],
    "bare_list": ["list", 1, "two"],
    "bare_dict": {"k": ["list", 1]},
    "literal_map": {"p": "x"},
    "level_list": ["list", 1],
    "text_list": ["list", "a"],
}

TIBBER: dict[str, Any] = {
    "data": {
        "viewer": {
            "homes": [
                "list",
                {
                    "id": "home-1",
                    "currentSubscription": {
                        "priceInfo": {
                            "today": [
                                "list",
                                {"startsAt": "2025-01-01T00:00", "total": 0.25, "energy": 0.2},
                                {"startsAt": "2025-01-01T01:00", "total": 0.3125},
                            ],
                            "tomorrow": ["list"],
                        }
                    },
                },
                {"id": "home-2"},
            ]
        }
    }
}

FRBC: dict[str, Any] = {
    "id": "mode-1",
    "elements": [
        "list",
        {
            "fill_level_range": {"start_of_range": 0.0, "end_of_range": 1.0},
            "fill_rate": {"start_of_range": -0.5, "end_of_range": 0.5},
            "power_ranges": [
                "list",
                {
                    "start_of_range": -1000.0,
                    "end_of_range": 1000.0,
                    "commodity_quantity": "ELECTRIC.POWER.L1",
                },
            ],
        },
    ],
    "abnormal_condition_only": False,
}

FORECAST: dict[str, Any] = {
    "meta": {
        "lat": 52.5,
        "lon": 13.4,
        "power": 5000,
        "azimuth": ["list", -10, 20],
        "tilt": 30,
        "timezone": "Europe/Berlin",
        "albedo": 0.25,
        "past_days": 0,
        "inverterEfficiency": 0.96,
        "powerInverter": 4500,
        "cellCoEff": -0.36,
        "range": False,
        "horizont": ["list", {"altitude": 3, "azimuthFrom": 0.0, "azimuthTo": 90.0}],
        "horizontString": "0, 10 ,20",
    },
    "values": [
        "list",
        [
            "list",
            {
                "datetime": "2025-01-01T00:00:00",
                "dcPower": 0.0,
                "power": 0.0,
                "sunTilt": None,
                "sunAzimuth": None,
                "temperature": 1.5,
                "relativehumidity_2m": None,
                "windspeed_10m": None,
            },
        ],
    ],
}

TERMINAL: dict[str, Any] = {
    "control_horizon_hours": 24.0,
    "requested_tail_hours": 12.0,
    "effective_tail_hours": 6.0,
    "tail_end_hour": 30.0,
    "continuation_mode": "none",
    "mode": "curve",
    "battery_energy_wh": 5000.0,
    "credited_euro": 1.25,
    "curve": {
        "energy_wh": ["list", 0.0, 2500.0],
        "value_euro": ["list", 0.0, 0.5],
        "operating_value_euro": ["list", 0.0, 0.25],
        "continuation_value_euro": ["list", 0.0, 0.25],
        "marginal_euro_per_kwh": ["list", 0.2],
        "residual_energy_wh": 10.0,
        "window_slots": 4,
    },
}

DASH: dict[str, Any] = {
    "visible": {"pv": True},
    "alias": {"pv": "PV"},
    "width": {"pv": 2},
}


#: An address whose declared field got no value (``model_construct``).
_NO_CITY: list[Any] = ["model", "Address", {"zip_code": None}, [], None]


def _settings(**changes: Any) -> dict[str, Any]:
    """Return the settings input with some fields changed."""
    data = dict(SETTINGS)
    data.update(changes)
    return data


def _instance(model: str, data: Any, **fields: Any) -> Any:
    """Return an encoded instance of ``build(model, data)`` with fields set without validation.

    The fields are written into ``__dict__`` as ``object.__setattr__`` would, so that the
    instance holds values validation would refuse (``None`` in a list field).
    """
    encoded = encode(build(model, data))
    encoded[2] = dict(encoded[2], **fields)
    return encoded


# --------------------------------------------------------------------------------------
# The cases
# --------------------------------------------------------------------------------------


def _get_case() -> Case:
    case = Case(
        "coremodel/nested/get_nested_value",
        get_nested_value,
        "get_nested_value on small and real models: fields, nested models, list indices "
        "(negative, out of range, no number, with white space and underscores), dict keys "
        "that exist and not, extra attributes, private and computed attributes, a value "
        "that is no container, empty segments and leading and trailing slashes.",
    )
    calls = [
        ("field", "Settings", SETTINGS, "name"),
        ("slashes around", "Settings", SETTINGS, "/name/"),
        ("nested model field", "Settings", SETTINGS, "address/city"),
        ("nested model", "Settings", SETTINGS, "address"),
        ("none model", "Settings", SETTINGS, "home"),
        ("into none", "Settings", SETTINGS, "home/city"),
        ("list item", "Settings", SETTINGS, "items/1/name"),
        ("list item tags", "Settings", SETTINGS, "items/1/tags/0"),
        ("negative index", "Settings", SETTINGS, "numbers/-1"),
        ("negative out of range", "Settings", SETTINGS, "numbers/-4"),
        ("index out of range", "Settings", SETTINGS, "numbers/3"),
        ("index no number", "Settings", SETTINGS, "numbers/x"),
        ("index float", "Settings", SETTINGS, "numbers/1.0"),
        ("index white space", "Settings", SETTINGS, "numbers/ 1 "),
        ("index underscore", "Settings", SETTINGS, "numbers/0_1"),
        ("index plus", "Settings", SETTINGS, "numbers/+2"),
        ("index arabic digit", "Settings", SETTINGS, "numbers/١"),
        ("index empty", "Settings", SETTINGS, "numbers//"),
        ("index huge", "Settings", SETTINGS, "numbers/" + "9" * 30),
        ("index too many digits", "Settings", SETTINGS, "numbers/" + "1" * 4301),
        ("nested list", "Settings", SETTINGS, "nested_numbers/0/1"),
        ("nested list empty", "Settings", SETTINGS, "nested_numbers/1/0"),
        ("dict key", "Settings", SETTINGS, "mapping/b"),
        ("dict missing key", "Settings", SETTINGS, "mapping/c"),
        ("dict of models", "Settings", SETTINGS, "models/home/zip_code"),
        ("dict of models missing", "Settings", SETTINGS, "models/work/city"),
        ("dict of lists", "Settings", SETTINGS, "deep/x/0/name"),
        ("missing field", "Settings", SETTINGS, "nothing"),
        ("missing nested field", "Settings", SETTINGS, "address/street"),
        ("empty path", "Settings", SETTINGS, ""),
        ("only slashes", "Settings", SETTINGS, "///"),
        ("into str", "Settings", SETTINGS, "name/0"),
        ("into int", "Settings", SETTINGS, "count/x"),
        ("into tuple", "Settings", SETTINGS, "tup/0"),
        ("plain model", "Settings", SETTINGS, "plain/x"),
        ("frozen model", "Settings", SETTINGS, "frozen/level"),
        ("extra attribute", "Settings", SETTINGS, "open/extra_key"),
        ("missing extra attribute", "Settings", SETTINGS, "open/other"),
        ("root model root", "Settings", SETTINGS, "tags/root/1"),
        ("root model index", "Settings", SETTINGS, "tags/0"),
        ("computed field", "Settings", SETTINGS, "total"),
        ("computed of nested", "Settings", SETTINGS, "items/0/value"),
        ("private uuid length", "Settings", SETTINGS, "_uuid/x"),
        ("enum value", "Settings", SETTINGS, "color"),
        ("plain enum value", "Settings", SETTINGS, "level"),
        ("list of enum values", "Settings", SETTINGS, "level_list/0"),
        ("union list", "Settings", SETTINGS, "union_list/0"),
        ("bare dict", "Settings", SETTINGS, "bare_dict/k/0"),
        ("missing dunder", "Settings", SETTINGS, "__nope__"),
        ("class-only signature", "Settings", SETTINGS, "__signature__"),
        ("class-only signature of nested", "Settings", SETTINGS, "address/__signature__"),
        ("instance dict", "Settings", SETTINGS, "__dict__/name"),
        ("instance dict of nested", "Settings", SETTINGS, "address/__dict__"),
        ("instance dict missing key", "Settings", SETTINGS, "__dict__/nothing"),
        ("plain model has no mixin", "Settings", SETTINGS, "plain/get_nested_value"),
        ("plain model missing", "Settings", SETTINGS, "plain/nothing"),
        ("mixin without private", "PlainMixin", {}, "_uuid"),
        ("declared field without value", "Address", _NO_CITY, "city"),
        ("undeclared field without value", "Address", _NO_CITY, "street"),
        ("mixin on plain model", "PlainMixin", {"items": ["list", 5]}, "items/0"),
        (
            "tibber deep",
            "TibberGraphQLResponse",
            TIBBER,
            "data/viewer/homes/0/currentSubscription/priceInfo/today/1/total",
        ),
        (
            "tibber none subscription",
            "TibberGraphQLResponse",
            TIBBER,
            "data/viewer/homes/1/currentSubscription/priceInfo",
        ),
        ("tibber errors none", "TibberGraphQLResponse", TIBBER, "errors/0"),
        ("frbc enum", "FRBCOperationMode", FRBC, "elements/0/power_ranges/0/commodity_quantity"),
        ("frbc none", "FRBCOperationMode", FRBC, "elements/0/running_costs"),
        ("forecast list of lists", "AkkudoktorForecast", FORECAST, "values/0/0/temperature"),
        ("forecast validated list", "AkkudoktorForecast", FORECAST, "meta/horizontString/2"),
        ("forecast horizon", "AkkudoktorForecast", FORECAST, "meta/horizont/0/0/azimuthTo"),
        ("terminal curve", "TerminalValueReport", TERMINAL, "curve/value_euro/1"),
        ("terminal default list", "TerminalValueReport", TERMINAL, "tail_plan"),
        ("dash dict", "EOSdashPlanSettings", DASH, "alias/pv"),
        ("dash missing key", "EOSdashPlanSettings", DASH, "color/pv"),
    ]
    for label, model, data, path in calls:
        case.call(label, model, data, path)
    return case


def _validate_case() -> Case:
    case = Case(
        "coremodel/nested/validate_path_structure",
        validate_path_structure,
        "_validate_path_structure: paths that are valid, valid only by the class (None on "
        "the way, missing list items and dict keys), and invalid ones: unknown and computed "
        "fields, a segment below a value that is no container, a list index that is no "
        "number or out of range below zero, a type the walk cannot initialize.",
    )
    unset = _instance("Settings", SETTINGS, items=None, mapping=None)
    calls = [
        ("field", "Settings", SETTINGS, "name"),
        ("nested", "Settings", SETTINGS, "address/city"),
        ("nested unknown", "Settings", SETTINGS, "address/street"),
        ("none model", "Settings", SETTINGS, "home/city"),
        ("none model unknown", "Settings", SETTINGS, "home/street"),
        ("none model too deep", "Settings", SETTINGS, "home/city/x"),
        ("pep 604 none model", "Settings", SETTINGS, "home/city"),
        ("unknown", "Settings", SETTINGS, "nothing"),
        ("computed", "Settings", SETTINGS, "total"),
        ("empty", "Settings", SETTINGS, ""),
        ("list index", "Settings", SETTINGS, "items/0/name"),
        ("list index beyond", "Settings", SETTINGS, "items/9/name"),
        ("list index final", "Settings", SETTINGS, "items/0"),
        ("list no number", "Settings", SETTINGS, "items/x/name"),
        ("list negative", "Settings", SETTINGS, "items/-1/name"),
        ("list negative out of range", "Settings", SETTINGS, "items/-3/name"),
        ("list item unknown", "Settings", SETTINGS, "items/0/nothing"),
        ("optional list none", "Settings", SETTINGS, "opt_items/0/name"),
        ("typing list none", "Settings", SETTINGS, "typing_items/0/name"),
        ("dict key", "Settings", SETTINGS, "models/home/city"),
        ("dict key final", "Settings", SETTINGS, "mapping/zzz"),
        ("dict missing key", "Settings", SETTINGS, "models/nope/city"),
        ("dict none", "Settings", SETTINGS, "opt_models/k/name"),
        ("pep 604 dict none", "Settings", SETTINGS, "pep_map/k"),
        ("into str", "Settings", SETTINGS, "name/x"),
        ("into tuple", "Settings", SETTINGS, "tup/0"),
        ("none bool", "Settings", SETTINGS, "flag/x"),
        ("none any", "Settings", SETTINGS, "anything/x"),
        ("nonempty annotated", "Settings", SETTINGS, "nonempty/0"),
        ("union list", "Settings", SETTINGS, "union_list/0"),
        ("root model", "Settings", SETTINGS, "tags/0"),
        ("root model none", "Settings", _settings(tags=None), "tags/root/0"),
        ("list set to none", "Settings", unset, "items/0/name"),
        ("dict set to none", "Settings", unset, "mapping/a"),
        ("plain model", "Settings", SETTINGS, "plain/y"),
        ("plain model unknown", "Settings", SETTINGS, "plain/z"),
        (
            "tibber",
            "TibberGraphQLResponse",
            TIBBER,
            "data/viewer/homes/1/currentSubscription/priceInfo/today/0/total",
        ),
        ("tibber errors", "TibberGraphQLResponse", TIBBER, "errors/0/message"),
        ("frbc", "FRBCOperationMode", FRBC, "elements/0/power_ranges/5/start_of_range"),
        ("forecast", "AkkudoktorForecast", FORECAST, "values/0/0/nothing"),
        ("terminal", "TerminalValueReport", TERMINAL, "tail_diagnostics/slots"),
        ("dash", "EOSdashPlanSettings", DASH, "visible/pv/x"),
    ]
    for label, model, data, path in calls:
        case.call(label, model, data, path)
    return case


def _key_types_case() -> Case:
    case = Case(
        "coremodel/nested/get_key_types",
        get_key_types,
        "_get_key_types of every field of the small models and of the real models: Optional "
        "and Union unwrapped, X | None kept whole, list and dict origins, typing.List, "
        "bare list and dict, Annotated kept whole, frozenset, type variables as their bound "
        "or Any, unknown and computed fields.",
    )
    for model in ("Settings", "Defaults", "Dumped", "Open", "Tags", "PlainMixin", "Boxed"):
        cls = MODELS[model]
        for key in list(cls.model_fields) + list(cls.model_computed_fields):
            case.call(f"{model}.{key}", model, key)
    case.call("unknown", "Settings", "nothing")
    case.call("empty", "Settings", "")
    case.call("private", "Settings", "_uuid")
    for model in (
        "TibberGraphQLResponse",
        "TibberViewer",
        "TibberHome",
        "TibberPriceInfo",
        "FRBCOperationMode",
        "FRBCOperationModeElement",
        "PowerRange",
        "AkkudoktorForecast",
        "AkkudoktorForecastMeta",
        "AkkudoktorForecastValue",
        "TerminalValueReport",
        "TerminalValueCurveReport",
        "EOSdashPlanSettings",
    ):
        for key in MODELS[model].model_fields:
            case.call(f"{model}.{key}", model, key)
    return case


def _initialize_case() -> Case:
    case = Case(
        "coremodel/nested/initialize_value",
        initialize_value,
        "_initialize_value of the types _get_key_types returns: list, dict, a model "
        "(model_construct, required fields missing), int, float, str, bool, an enum, a "
        "root model, Any, Literal, X | None, Annotated, tuple[int, ...], frozenset, the "
        "bound of a type variable.",
    )
    calls = [
        ("list", "Settings", "items", 0),
        ("model", "Settings", "items", 1),
        ("model with required", "Settings", "address", 0),
        ("pep 604", "Settings", "home", 0),
        ("dict", "Settings", "mapping", 0),
        ("int", "Settings", "mapping", 1),
        ("float", "Settings", "ratio", 0),
        ("str", "Settings", "name", 0),
        ("bool", "Settings", "flag", 0),
        ("str enum", "Settings", "color", 0),
        ("plain enum", "Settings", "level", 0),
        ("literal", "Settings", "choice", 0),
        ("any", "Settings", "anything", 0),
        ("union int", "Settings", "either", 0),
        ("union str", "Settings", "either", 1),
        ("tuple", "Settings", "tup", 0),
        ("annotated", "Settings", "nonempty", 0),
        ("bare list", "Settings", "bare_list", 0),
        ("bare dict", "Settings", "bare_dict", 0),
        ("root model", "Settings", "tags", 0),
        ("plain model", "Settings", "plain", 0),
        ("frozen model", "Settings", "frozen", 0),
        ("open model", "Settings", "open", 0),
        ("set", "Dumped", "tags", 0),
        ("bytes", "Dumped", "blob", 0),
        ("tuple pair", "Dumped", "pair", 0),
        ("tibber home", "TibberViewer", "homes", 1),
        ("frbc element", "FRBCOperationMode", "elements", 1),
        ("commodity", "PowerRange", "commodity_quantity", 0),
        ("forecast meta", "AkkudoktorForecast", "meta", 0),
        ("terminal diagnostics", "TerminalValueReport", "tail_diagnostics", 0),
        ("dash annotated", "EOSdashPlanSettings", "alias", 1),
        ("type var", "Boxed", "item", 0),
        ("type var in list", "Boxed", "items", 1),
        ("bound type var", "Boxed", "bound", 0),
        ("frozenset", "Boxed", "tags", 0),
    ]
    for label, model, key, position in calls:
        case.call(label, model, key, position)
    return case


def _track_case() -> Case:
    case = Case(
        "coremodel/nested/track_nested_value",
        track_nested_value,
        "track_nested_value: paths stripped of slashes, several callbacks on one path, "
        "invalid paths wrapped in ValueError (KeyError, IndexError and TypeError inside), "
        "and the mixin on a plain model that has no hash.",
    )
    calls = [
        ("one", "Settings", SETTINGS, ["name"]),
        ("stripped", "Settings", SETTINGS, ["/address/city/", "address/city", "address"]),
        ("subtree", "Settings", SETTINGS, ["items", "items/0/value", "models/home"]),
        ("not set yet", "Settings", _settings(address=None), ["address/city", "opt_items/3/name"]),
        ("pep 604 none refused", "Settings", SETTINGS, ["home/city"]),
        ("unknown", "Settings", SETTINGS, ["name", "nothing"]),
        ("computed", "Settings", SETTINGS, ["total"]),
        ("into str", "Settings", SETTINGS, ["name/x"]),
        ("bad index", "Settings", SETTINGS, ["items/x"]),
        ("negative index", "Settings", SETTINGS, ["items/-5/name"]),
        ("unsupported", "Settings", SETTINGS, ["anything/x"]),
        ("empty", "Settings", SETTINGS, [""]),
        ("plain mixin", "PlainMixin", {}, ["x"]),
        ("tibber", "TibberGraphQLResponse", TIBBER, ["data/viewer/homes", "data"]),
        ("dash", "EOSdashPlanSettings", DASH, ["visible", "visible/pv"]),
    ]
    for label, model, data, paths in calls:
        case.call(label, model, data, paths)
    return case


def _set_case() -> Case:
    case = Case(
        "coremodel/nested/set_nested_value",
        set_nested_value,
        "set_nested_value: assignment with validation, initialization of None on the way "
        "(models by model_construct, lists, dicts), lists extended to an index, raw "
        "assignment into lists and dicts with the isinstance check of the item type, "
        "validation, frozen, root model and type errors with their causes, a change that "
        "stays when the call raises later, and the callbacks: exact path, parents, "
        "children (not called), the same function twice, order of registration.",
    )
    unset = _instance("Settings", SETTINGS, items=None, mapping=None, models=None)
    calls: list[tuple[str, str, Any, list[list[str]], str, Any]] = [
        ("field", "Settings", SETTINGS, [], "name", "new"),
        ("field converted", "Settings", SETTINGS, [], "count", "7"),
        ("field invalid", "Settings", SETTINGS, [], "count", -1),
        ("field validator", "Settings", SETTINGS, [], "name", ""),
        ("model validator", "Settings", SETTINGS, [], "count", 101),
        ("slashes", "Settings", SETTINGS, [], "/ratio/", 2.5),
        ("unknown field", "Settings", SETTINGS, [], "nothing", 1),
        ("computed field", "Settings", SETTINGS, [], "total", 1),
        ("empty path", "Settings", SETTINGS, [], "", 1),
        ("nested", "Settings", SETTINGS, [], "address/city", "Rome"),
        ("nested invalid", "Settings", SETTINGS, [], "address/city", 5),
        ("nested unknown", "Settings", SETTINGS, [], "address/street", "x"),
        ("pep 604 none model refused", "Settings", SETTINGS, [], "home/zip_code", "1"),
        ("pep 604 none model refused then", "Settings", SETTINGS, [], "home/city", 1),
        (
            "none model initialized",
            "Settings",
            _settings(address=None),
            [],
            "address/zip_code",
            "1",
        ),
        (
            "none model initialized then invalid",
            "Settings",
            _settings(address=None),
            [],
            "address/city",
            1,
        ),
        ("optional model present", "Settings", SETTINGS, [], "address/zip_code", "2"),
        ("none model replaced", "Settings", SETTINGS, [], "home", {"city": "Oslo"}),
        ("list item field", "Settings", SETTINGS, [], "items/0/value", 10),
        (
            "list item replaced",
            "Settings",
            SETTINGS,
            [],
            "items/1",
            ["model", "Item", {"name": "x", "value": 2, "tags": ["list"]}, ["name", "value"], None],
        ),
        ("list item wrong type", "Settings", SETTINGS, [], "items/1", {"name": "x"}),
        ("list extended", "Settings", SETTINGS, [], "items/4/name", "five"),
        ("list extended final", "Settings", SETTINGS, [], "numbers/5", 6),
        ("list extended wrong type", "Settings", SETTINGS, [], "numbers/5", "6"),
        ("list bool is int", "Settings", SETTINGS, [], "numbers/0", True),
        ("list negative", "Settings", SETTINGS, [], "numbers/-1", 9),
        ("list negative out of range", "Settings", SETTINGS, [], "numbers/-9", 9),
        ("list negative intermediate", "Settings", SETTINGS, [], "items/-2/name", "z"),
        ("list no number", "Settings", SETTINGS, [], "items/x/name", "z"),
        ("list no number final", "Settings", SETTINGS, [], "numbers/one", 1),
        ("list of lists extended", "Settings", SETTINGS, [], "nested_numbers/3/1", 2.5),
        ("list of lists float check", "Settings", SETTINGS, [], "nested_numbers/0/0", 1),
        ("optional list none", "Settings", SETTINGS, [], "opt_items/1/value", 3),
        (
            "typing list none",
            "Settings",
            SETTINGS,
            [],
            "typing_items/0",
            ["model", "Item", {"name": "y", "value": 0, "tags": ["list"]}, [], None],
        ),
        ("list set to none", "Settings", unset, [], "items/0/name", "n"),
        ("dict key", "Settings", SETTINGS, [], "mapping/c", 3),
        ("dict key wrong type", "Settings", SETTINGS, [], "mapping/c", "3"),
        ("dict key bool", "Settings", SETTINGS, [], "mapping/a", False),
        ("dict of models new", "Settings", SETTINGS, [], "models/work/city", "Bonn"),
        ("dict of models existing", "Settings", SETTINGS, [], "models/home/city", "Lyon"),
        (
            "dict of models final",
            "Settings",
            SETTINGS,
            [],
            "models/work",
            ["model", "Address", {"city": "Kiel", "zip_code": None}, ["city"], None],
        ),
        ("dict of models wrong", "Settings", SETTINGS, [], "models/work", {"city": "Kiel"}),
        ("dict none initialized", "Settings", SETTINGS, [], "opt_models/k/value", 4),
        ("pep 604 dict none", "Settings", SETTINGS, [], "pep_map/k", 1),
        ("dict set to none", "Settings", unset, [], "mapping/a", 1),
        ("dict of lists", "Settings", SETTINGS, [], "deep/y/1/name", "n"),
        ("literal dict raw", "Settings", SETTINGS, [], "literal_map/q", "not a literal"),
        ("enum list raw", "Settings", SETTINGS, [], "level_list/0", 2),
        ("bare list", "Settings", SETTINGS, [], "bare_list/1", ["list", 1]),
        ("bare list extended", "Settings", SETTINGS, [], "bare_list/3", 1),
        ("bare dict", "Settings", SETTINGS, [], "bare_dict/k/0", 2),
        ("bare dict new", "Settings", SETTINGS, [], "bare_dict/n", None),
        ("any dict raw", "Settings", SETTINGS, [], "any_map/k", 1),
        ("into str", "Settings", SETTINGS, [], "name/x", 1),
        ("into tuple", "Settings", SETTINGS, [], "tup/0", 1),
        ("none any", "Settings", SETTINGS, [], "anything/x", 1),
        ("none bool", "Settings", SETTINGS, [], "flag/x", 1),
        ("none annotated", "Settings", SETTINGS, [], "nonempty/0", 1),
        ("union list", "Settings", SETTINGS, [], "union_list/0", 8),
        ("union list none", "Settings", _settings(union_list=None), [], "union_list/0", 8),
        ("plain model", "Settings", SETTINGS, [], "plain/y", 1.5),
        ("plain model invalid", "Settings", SETTINGS, [], "plain/x", "x"),
        ("plain model none", "Settings", _settings(plain=None), [], "plain/x", 2),
        ("frozen model", "Settings", SETTINGS, [], "frozen/level", 3),
        ("frozen model none", "Settings", _settings(frozen=None), [], "frozen/level", 3),
        ("extra attribute", "Settings", SETTINGS, [], "open/extra_key", "changed"),
        ("root model final", "Settings", SETTINGS, [], "tags/0", "t"),
        ("root model list", "Settings", SETTINGS, [], "tags/root/0", "t"),
        ("root model list index", "Settings", SETTINGS, [], "tags/0/1", "t"),
        ("root model none", "Settings", _settings(tags=None), [], "tags/root", ["list"]),
        ("plain mixin", "PlainMixin", {"items": ["list", 1]}, [], "items/0", 2),
        ("dict member of a union", "PlainMixin", {}, [], "prices/a", "7.5"),
        (
            "dict member of a union, second type",
            "PlainMixin",
            {"prices": {"b": 1}},
            [],
            "prices/a",
            8,
        ),
        ("dict member of no type of a union", "PlainMixin", {}, [], "prices/a", None),
        (
            "member of an inner dict converted",
            "PlainMixin",
            {"groups": {"g": {"a": 1}}},
            [],
            "groups/g/b",
            "2",
        ),
        ("member of a new inner dict invalid", "PlainMixin", {}, [], "groups/g/b", "x"),
        ("inner dict", "PlainMixin", {"groups": {"g": {"a": 1}}}, [], "groups/g", {"b": "3"}),
        (
            "member of a dict below a list",
            "PlainMixin",
            {"rows": ["list", {"a": 1}]},
            [],
            "rows/0/b",
            2,
        ),
        (
            "member of a dict below a list, wrong type",
            "PlainMixin",
            {"rows": ["list", {"a": 1}]},
            [],
            "rows/0/b",
            "2",
        ),
        ("dict of models, none", "Settings", SETTINGS, [], "models/work", None),
        ("callback exact", "Settings", SETTINGS, [["name", "a"]], "name", "n"),
        (
            "callback parent",
            "Settings",
            SETTINGS,
            [["address", "a"], ["address/city", "b"]],
            "address/city",
            "c",
        ),
        (
            "callback child not called",
            "Settings",
            SETTINGS,
            [["address/city", "a"]],
            "address",
            {"city": "d"},
        ),
        (
            "callback prefix of name",
            "Settings",
            SETTINGS,
            [["numbers/1", "a"], ["numbers", "b"]],
            "numbers/10",
            1,
        ),
        (
            "callback same function twice",
            "Settings",
            SETTINGS,
            [["count", "a"], ["count", "a"]],
            "count",
            1,
        ),
        (
            "callback same function two paths",
            "Settings",
            SETTINGS,
            [["items", "a"], ["items/0", "a"]],
            "items/0/value",
            2,
        ),
        (
            "callback order",
            "Settings",
            SETTINGS,
            [["items/0", "b"], ["items", "a"], ["items/0/value", "c"], ["items", "b"]],
            "items/0/value",
            3,
        ),
        (
            "callback old value missing",
            "Settings",
            _settings(address=None),
            [["address", "a"]],
            "address/city",
            "x",
        ),
        ("callback pep 604 refused", "Settings", SETTINGS, [["home", "a"]], "home/city", "x"),
        ("callback raises", "Settings", SETTINGS, [["count", "raise"]], "count", 4),
        (
            "callback raises between",
            "Settings",
            SETTINGS,
            [["count", "a"], ["count", "raise"], ["count", "b"]],
            "count",
            4,
        ),
        (
            "validator raises lookup error",
            "Blocked",
            ["model", "Blocked", {"x": 2}, ["x"], None],
            [],
            "x",
            1,
        ),
        ("extension of any refused", "AnyItems", {}, [], "a/1048576", 0),
        ("extension of annotated refused", "AnyItems", {}, [], "b/1048576", 0),
        ("extension of enum refused", "Settings", SETTINGS, [], "level_list/1048577", 1),
        ("extension of any", "AnyItems", {}, [], "a/0", 0),
        ("callback after error", "Settings", SETTINGS, [["count", "a"]], "count", -5),
        ("callback slashes", "Settings", SETTINGS, [["/count/", "a"]], "/count/", 4),
        ("callback list extended", "Settings", SETTINGS, [["numbers", "a"]], "numbers/4", 5),
        ("callback raw value", "Settings", SETTINGS, [["count", "a"]], "count", "8"),
        (
            "tibber deep",
            "TibberGraphQLResponse",
            TIBBER,
            [["data", "a"]],
            "data/viewer/homes/0/currentSubscription/priceInfo/today/0/total",
            1.5,
        ),
        (
            "tibber none chain",
            "TibberGraphQLResponse",
            TIBBER,
            [],
            "data/viewer/homes/1/currentSubscription/priceInfo/today/0/total",
            2.5,
        ),
        ("tibber errors none", "TibberGraphQLResponse", TIBBER, [], "errors/0/message", "m"),
        ("tibber no data", "TibberGraphQLResponse", {}, [], "data/viewer/homes/0/id", "h"),
        (
            "frbc enum",
            "FRBCOperationMode",
            FRBC,
            [],
            "elements/0/power_ranges/0/commodity_quantity",
            "HEAT.TEMPERATURE",
        ),
        (
            "frbc enum invalid",
            "FRBCOperationMode",
            FRBC,
            [],
            "elements/0/power_ranges/0/commodity_quantity",
            "NOPE",
        ),
        (
            "frbc running costs",
            "FRBCOperationMode",
            FRBC,
            [],
            "elements/0/running_costs/end_of_range",
            3.0,
        ),
        (
            "frbc new power range",
            "FRBCOperationMode",
            FRBC,
            [],
            "elements/0/power_ranges/1/start_of_range",
            1.0,
        ),
        ("forecast before validator", "AkkudoktorForecast", FORECAST, [], "meta/power", 3000),
        (
            "forecast string list",
            "AkkudoktorForecast",
            FORECAST,
            [],
            "meta/horizontString",
            " a , b ",
        ),
        (
            "forecast horizon flat",
            "AkkudoktorForecast",
            FORECAST,
            [],
            "meta/horizont",
            ["list", {"altitude": 1, "azimuthFrom": 1.0, "azimuthTo": 2.0}],
        ),
        ("forecast list of lists", "AkkudoktorForecast", FORECAST, [], "values/0/1/power", 1.0),
        (
            "terminal diagnostics",
            "TerminalValueReport",
            TERMINAL,
            [["tail_diagnostics", "a"]],
            "tail_diagnostics/slots",
            4,
        ),
        ("terminal tail plan", "TerminalValueReport", TERMINAL, [], "tail_plan/0/slot", 1),
        ("terminal curve", "TerminalValueReport", TERMINAL, [], "curve/value_euro/1", 0.75),
        ("dash dict", "EOSdashPlanSettings", DASH, [], "alias/load", "Load"),
        ("dash dict replaced", "EOSdashPlanSettings", DASH, [], "alias", {"pv": "  Solar  "}),
        ("dash dict invalid", "EOSdashPlanSettings", DASH, [], "width", {"pv": 9}),
        ("dash dict raw", "EOSdashPlanSettings", DASH, [], "width/pv", 9),
        ("type var bound initialized", "Boxed", {}, [], "bound/name", "x"),
        ("type var bound in dict", "Boxed", {}, [], "bounds/k", {"value": 3}),
        ("type var any extended", "Boxed", {}, [], "items/1", ["list", 5]),
        ("type var any", "Boxed", {}, [], "item", ["tuple", 1]),
        ("frozenset field", "Boxed", {}, [], "tags", ["list", "b", "a"]),
        ("into frozenset", "Boxed", {}, [], "tags/0", "x"),
    ]
    for label, model, data, track, path, value in calls:
        case.call(label, model, data, track, path, value)
    return case


def _copy_case() -> Case:
    case = Case(
        "coremodel/nested/copy_set_nested_value",
        copy_set_nested_value,
        "set_nested_value on a model_copy of an instance that registered callbacks: the "
        "copy shares the _uuid; its private state is the instance's only while the copy "
        "compares equal to the instance, also after the instance changed through "
        "set_nested_value.",
    )
    item: dict[str, Any] = {"name": "i", "value": 1}
    tracked = [["value", "a"]]
    calls: list[tuple[str, str, Any, list[list[str]], list[list[Any]], str, Any]] = [
        ("copy changed", "Item", item, tracked, [], "value", 4),
        ("copy unchanged", "Item", item, tracked, [], "value", 1),
        ("copy other field", "Item", item, tracked, [], "name", "j"),
        ("copy no callbacks", "Item", item, [], [], "value", 4),
        ("original changed, copy equal", "Item", item, tracked, [["value", 4]], "value", 4),
        ("original changed, copy differs", "Item", item, tracked, [["value", 4]], "value", 5),
    ]
    for label, model, data, track, before, path, value in calls:
        case.call(label, model, data, track, before, path, value)
    return case


def _reads_case() -> Case:
    case = Case(
        "coremodel/nested/set_nested_value_reads",
        set_nested_value_reads,
        "The reads of computed fields by set_nested_value: the old value at the path is "
        "read on every call, with and without callbacks, also where the set then fails.",
    )
    for label, track, path in (
        ("computed field, no callbacks", [], "total"),
        ("computed field, a callback on flag", ["flag"], "total"),
        ("below a computed field, no callbacks", [], "pair/a/1"),
        ("below a computed field, a callback on flag", ["flag"], "pair/a/1"),
        ("field, no callbacks", [], "flag"),
        ("field, a callback on it", ["flag"], "flag"),
        ("missing name", [], "nothing"),
    ):
        case.call(label, track, path)
    return case


def record() -> list[Case]:
    """Record the cases of the nested-value mixin."""
    return [
        _get_case(),
        _validate_case(),
        _key_types_case(),
        _initialize_case(),
        _track_case(),
        _set_case(),
        _reads_case(),
        _copy_case(),
    ]
