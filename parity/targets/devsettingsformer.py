"""Golden cases of the compatibility with the device settings from before device profiles.

The module is ``devices/settings/formersettings.py``. ``rust/crates/eos-devsettings`` ports
its functions in ``formersettings.rs``.

The functions read the current settings (``DevicesCommonSettings`` of
``devices/devices.py``, outside this package) only by attribute: ``batteries``,
``electric_vehicles``, ``inverters`` and ``grid_connection``. The cases state them as data
(``current``) and the wrappers build a namespace of validated ``BatteriesCommonSettings``,
``InverterCommonSettings`` and ``GridConnectionSettings``; the Rust tests validate the same
documents. ``uses_direct_marketing`` reads one attribute of the current feed-in tariff,
stated as a dict of attributes or ``None`` for no tariff.

Python iterates the device collections in the order of a set
(``FORMER_FIELDS.keys() & devices.keys()``), which depends on the hash seed; the recorder
pins ``PYTHONHASHSEED=0``, and the cases with two and three failing collections record
which error that order raises first. Curve texts are read with ``json.loads``, whose
values and error messages the cases record as well.
"""

import itertools
import types
from typing import Any, Optional

from akkudoktoreos.devices.settings import formersettings as former
from akkudoktoreos.devices.settings.batterysettings import BatteriesCommonSettings
from akkudoktoreos.devices.settings.gridsettings import GridConnectionSettings
from akkudoktoreos.devices.settings.invertersettings import InverterCommonSettings
from parity import devsettingscodec as codec
from parity.case import Case
from parity.pydanticcodec import encode

REGISTRY = codec.Registry([BatteriesCommonSettings, InverterCommonSettings, GridConnectionSettings])
LIMIT = former.FORMER_IMPORT_LIMIT


def _devices(cls: Any, documents: Optional[dict[str, Any]]) -> Optional[dict[str, Any]]:
    if documents is None:
        return None
    return {key: cls.model_validate(document) for key, document in documents.items()}


def _current(spec: dict[str, Any]) -> Any:
    """Return the current settings that ``spec`` states."""
    return types.SimpleNamespace(
        batteries=_devices(BatteriesCommonSettings, spec.get("batteries")),
        electric_vehicles=_devices(BatteriesCommonSettings, spec.get("electric_vehicles")),
        inverters=_devices(InverterCommonSettings, spec.get("inverters")),
        grid_connection=GridConnectionSettings.model_validate(spec.get("grid_connection", {})),
    )


def is_former_version(settings: Any) -> bool:
    """Return ``is_former_version(settings)``."""
    return former.is_former_version(REGISTRY.decode(settings))


def uses_direct_marketing(settings: Any, current: Optional[dict[str, Any]]) -> bool:
    """Return ``uses_direct_marketing`` with a tariff of the attributes ``current``."""
    tariff = None if current is None else types.SimpleNamespace(**REGISTRY.decode(current))
    return former.uses_direct_marketing(REGISTRY.decode(settings), tariff)


def has_former_fields(group: str, item: Any) -> bool:
    """Return ``has_former_fields(group, item)``."""
    return former.has_former_fields(group, REGISTRY.decode(item))


def convert_former_device(group: str, item: Any, complete: bool, direct_marketing: bool) -> Any:
    """Return ``convert_former_device`` of the decoded item, encoded."""
    return encode(
        former.convert_former_device(group, REGISTRY.decode(item), complete, direct_marketing)
    )


def move_former_import_limit(devices: Any, grid_model: bool) -> dict[str, Any]:
    """Return ``move_former_import_limit`` and whether it is the given object.

    With ``grid_model``, ``devices["grid_connection"]`` is validated first.
    """
    given = REGISTRY.decode(devices)
    if grid_model:
        given["grid_connection"] = GridConnectionSettings.model_validate(given["grid_connection"])
    result = former.move_former_import_limit(given)
    return {"same": result is given, "result": encode(result)}


def convert_former_source(settings: Any) -> Any:
    """Return ``convert_former_source`` of the decoded settings, encoded."""
    return encode(former.convert_former_source(REGISTRY.decode(settings)))


def convert_former_source_curve_depth(depth: int) -> int:
    """Return the nesting depth of the curve ``convert_former_source`` reads.

    The curve text is ``depth`` nested JSON arrays around ``0``; the curve itself is too
    deep for a golden file.
    """
    curve = "[" * depth + "0" + "]" * depth
    settings = {"devices": {"inverters": {"i": {"dc_to_ac_efficiency_curve": curve}}}}
    result = former.convert_former_source(settings)
    value = result["devices"]["inverters"]["i"]["profile_adjustment"]["dc_to_ac_efficiency_curve"]
    found = 0
    while isinstance(value, list):
        value = value[0]
        found += 1
    return found


def convert_former_source_adjustment_depth(depth: int) -> int:
    """Return the nesting depth of a curve that the former field and the adjustment both hold.

    The curve is ``depth`` nested lists around ``0``, built here (too deep for a golden
    file), once for the former field and once for the profile adjustment, so the conversion
    compares the two item by item.
    """
    former_curve: Any = 0
    adjustment_curve: Any = 0
    for _ in range(depth):
        former_curve = [former_curve]
        adjustment_curve = [adjustment_curve]
    item = {
        "dc_to_ac_efficiency_curve": former_curve,
        "profile_adjustment": {"dc_to_ac_efficiency_curve": adjustment_curve},
    }
    result = former.convert_former_source({"devices": {"inverters": {"p": item}}})
    value = result["devices"]["inverters"]["p"]["profile_adjustment"]["dc_to_ac_efficiency_curve"]
    found = 0
    while isinstance(value, list):
        value = value[0]
        found += 1
    return found


def has_own_limits(group: str, document: Any) -> bool:
    """Return ``_has_own_limits`` of the device settings ``document`` of ``group``."""
    cls = InverterCommonSettings if group == "inverters" else BatteriesCommonSettings
    return former._has_own_limits(cls.model_validate(document))


def convert_client_devices(
    devices: Any,
    current: dict[str, Any],
    replace: bool,
    former_version: bool,
    direct_marketing: bool,
) -> dict[str, Any]:
    """Return ``convert_client_devices`` and whether it is the given object."""
    given = REGISTRY.decode(devices)
    result = former.convert_client_devices(
        given, _current(current), replace, former_version, direct_marketing
    )
    return {"same": result is given, "result": encode(result)}


def convert_client_value(
    path: str, value: Any, current: dict[str, Any], direct_marketing: bool
) -> Any:
    """Return ``convert_client_value``, encoded."""
    return encode(
        former.convert_client_value(
            path, REGISTRY.decode(value), _current(current), direct_marketing
        )
    )


# --------------------------------------------------------------------------------------
# Current settings
# --------------------------------------------------------------------------------------


def _battery(device_id: str, profile: str = "legacy-flat", **adjustment: Any) -> dict[str, Any]:
    return {"device_id": device_id, "battery_profile": profile, "profile_adjustment": adjustment}


EMPTY: dict[str, Any] = {}
MAIN: dict[str, Any] = {
    "batteries": {
        "bat1": _battery(
            "bat1",
            nominal_capacity_wh=10000,
            max_charge_power_w=4000.0,
            max_discharge_power_w=4000.0,
        ),
        "bat2": _battery("bat2", "lfp-own", max_charge_power_w=3000.0),
    },
    "electric_vehicles": {"ev1": _battery("ev1", "generic-lfp")},
    "inverters": {
        "inv1": {"device_id": "inv1"},
        "inv2": {"device_id": "inv2", "inverter_profile": "hybrid-10k"},
    },
    "grid_connection": {"import_limit_w": 4000.0, "export_limit_w": 2000.0},
}
OPEN: dict[str, Any] = {
    "batteries": {"bat1": _battery("bat1")},
    "electric_vehicles": None,
    "inverters": {"inv1": {"device_id": "inv1"}},
    "grid_connection": {"export_limit_w": 1500.0},
}
CURRENTS = {"empty": EMPTY, "main": MAIN, "open": OPEN}


# --------------------------------------------------------------------------------------
# Cases
# --------------------------------------------------------------------------------------


def _is_former_version_case() -> Case:
    case = Case("devsettings/former/is_former_version", is_former_version, "Former versions.")
    inputs: list[tuple[str, Any]] = [
        ("not a dict", ["list", "0.2.0"]),
        ("no general", {}),
        ("general not a dict", {"general": "0.2.0"}),
        ("no version", {"general": {}}),
        ("0.2.0", {"general": {"version": "0.2.0"}}),
        ("0.3.0", {"general": {"version": "0.3.0"}}),
        ("0.4.0rc1", {"general": {"version": "0.4.0rc1"}}),
        ("0.4.0rc3", {"general": {"version": "0.4.0rc3"}}),
        ("0.4.0", {"general": {"version": "0.4.0"}}),
        ("version none", {"general": {"version": None}}),
        ("version float", {"general": {"version": 0.2}}),
        ("version list", {"general": {"version": ["list", "0.2.0"]}}),
    ]
    for label, settings in inputs:
        case.call(label, settings)
    return case


def _uses_direct_marketing_case() -> Case:
    case = Case(
        "devsettings/former/uses_direct_marketing",
        uses_direct_marketing,
        "The tariff of the settings, else the current one.",
    )
    name = "direct_marketing_enabled"
    currents: list[tuple[str, Optional[dict[str, Any]]]] = [
        ("no current", None),
        ("current true", {name: True}),
        ("current false", {name: False}),
        ("current 1", {name: 1}),
        ("current without", {}),
    ]
    settings: list[tuple[str, Any]] = [
        ("not a dict", ["list"]),
        ("no tariff", {}),
        ("tariff not a dict", {"feedintariff": "x"}),
        ("tariff without", {"feedintariff": {"other": True}}),
        ("tariff true", {"feedintariff": {name: True}}),
        ("tariff false", {"feedintariff": {name: False}}),
        ("tariff 1", {"feedintariff": {name: 1}}),
        ("tariff none", {"feedintariff": {name: None}}),
    ]
    for settings_label, value in settings:
        for current_label, current in currents:
            case.call(f"{settings_label}, {current_label}", value, current)
    return case


def _has_former_fields_case() -> Case:
    case = Case("devsettings/former/has_former_fields", has_former_fields, "Former fields.")
    inputs: list[tuple[str, str, Any]] = [
        ("battery not a dict", "batteries", ["list", "capacity_wh"]),
        ("battery without", "batteries", {"device_id": "a", "battery_profile": "x"}),
        ("battery capacity", "batteries", {"capacity_wh": 1}),
        ("battery efficiency", "batteries", {"discharging_efficiency": None}),
        ("vehicle charge power", "electric_vehicles", {"max_charge_power_w": 1}),
        ("battery with an inverter field", "batteries", {"max_power_w": 1}),
        ("inverter power", "inverters", {"max_power_w": 1}),
        ("inverter curve", "inverters", {"dc_to_ac_efficiency_curve": None}),
        ("inverter import limit", "inverters", {LIMIT: 1}),
        ("inverter with a battery field", "inverters", {"capacity_wh": 1}),
        ("other group", "heat_sources", {"capacity_wh": 1}),
    ]
    for label, group, item in inputs:
        case.call(label, group, item)
    return case


def _convert_former_device_case() -> Case:
    case = Case(
        "devsettings/former/convert_former_device",
        convert_former_device,
        "Former fields into the profile adjustment.",
    )
    adjustment = "profile_adjustment"
    inputs: list[tuple[str, str, Any, bool, bool]] = [
        ("unknown group", "heat_sources", {"capacity_wh": 1}, False, False),
        ("battery empty complete", "batteries", {}, True, False),
        ("battery empty", "batteries", {}, False, False),
        (
            "battery complete",
            "batteries",
            {
                "device_id": "a",
                "capacity_wh": 12000,
                "levelized_cost_of_storage_kwh": 0.1,
                "max_charge_power_w": 6000.5,
                "charging_efficiency": 0.91,
                "discharging_efficiency": 0.93,
                "min_soc_percentage": 10,
            },
            True,
            False,
        ),
        (
            "battery no charge limit",
            "batteries",
            {"capacity_wh": 12000, "max_charge_power_w": None},
            True,
            False,
        ),
        (
            "battery no capacity",
            "batteries",
            {"capacity_wh": None, "max_charge_power_w": None},
            True,
            False,
        ),
        ("battery empty capacity", "batteries", {"capacity_wh": None}, False, False),
        ("battery empty efficiency", "batteries", {"charging_efficiency": None}, False, False),
        (
            "battery partial",
            "batteries",
            {"device_id": "a", "charging_efficiency": 0.9},
            False,
            False,
        ),
        (
            "battery profile replaced",
            "batteries",
            {"battery_profile": "generic-lfp", "capacity_wh": 5000},
            True,
            False,
        ),
        ("battery direct marketing", "batteries", {"capacity_wh": 5000}, True, True),
        (
            "battery direct marketing kept",
            "batteries",
            {"pv_charge_switchable": False, "capacity_wh": 5000},
            True,
            True,
        ),
        ("battery direct marketing partial", "batteries", {"capacity_wh": 5000}, False, True),
        ("vehicle direct marketing", "electric_vehicles", {"capacity_wh": 60000}, True, True),
        (
            "vehicle complete",
            "electric_vehicles",
            {"device_id": "ev", "max_charge_power_w": 11000},
            True,
            False,
        ),
        (
            "adjustment equal",
            "batteries",
            {
                "capacity_wh": 8000,
                adjustment: {"nominal_capacity_wh": 8000.0, "charge_efficiency": 0.9},
            },
            False,
            False,
        ),
        (
            "adjustment contradicts",
            "batteries",
            {"capacity_wh": 8000, adjustment: {"nominal_capacity_wh": 9000}},
            False,
            False,
        ),
        (
            "adjustment contradicts discharge",
            "batteries",
            {"max_charge_power_w": 5000, adjustment: {"max_discharge_power_w": 3000}},
            False,
            False,
        ),
        (
            "adjustment contradicts default",
            "batteries",
            {adjustment: {"charge_efficiency": 0.95}},
            True,
            False,
        ),
        ("adjustment none", "batteries", {"capacity_wh": 1, adjustment: None}, False, False),
        ("adjustment empty text", "batteries", {"capacity_wh": 1, adjustment: ""}, False, False),
        ("adjustment zero", "batteries", {"capacity_wh": 1, adjustment: 0}, False, False),
        (
            "adjustment empty list",
            "batteries",
            {"capacity_wh": 1, adjustment: ["list"]},
            False,
            False,
        ),
        (
            "adjustment pairs",
            "batteries",
            {
                "capacity_wh": 1,
                adjustment: ["list", ["list", "charge_efficiency", 0.9], ["list", "x", 1]],
            },
            False,
            False,
        ),
        (
            "adjustment text pair",
            "batteries",
            {"capacity_wh": 1, adjustment: ["list", "ab"]},
            False,
            False,
        ),
        (
            "adjustment dict pair",
            "batteries",
            {"capacity_wh": 1, adjustment: ["list", {"a": 1, "b": 2}]},
            False,
            False,
        ),
        ("adjustment text", "batteries", {"capacity_wh": 1, adjustment: "ab"}, False, False),
        ("adjustment int", "batteries", {"capacity_wh": 1, adjustment: 5}, False, False),
        ("adjustment true", "batteries", {"capacity_wh": 1, adjustment: True}, False, False),
        ("adjustment float", "batteries", {"capacity_wh": 1, adjustment: 1.5}, False, False),
        (
            "adjustment item int",
            "batteries",
            {"capacity_wh": 1, adjustment: ["list", 1]},
            False,
            False,
        ),
        (
            "adjustment item short",
            "batteries",
            {"capacity_wh": 1, adjustment: ["list", ["list", "a"]]},
            False,
            False,
        ),
        (
            "adjustment item long",
            "batteries",
            {"capacity_wh": 1, adjustment: ["list", ["list", "a", 1], ["list", "b", 1, 2]]},
            False,
            False,
        ),
        (
            "adjustment unhashable",
            "batteries",
            {"capacity_wh": 1, adjustment: ["list", ["list", ["list", "a"], 1]]},
            False,
            False,
        ),
        (
            "adjustment in place",
            "batteries",
            {adjustment: {}, "capacity_wh": 1, "device_id": "a"},
            False,
            False,
        ),
        ("battery nan", "batteries", {"charging_efficiency": float("nan")}, False, False),
        (
            "battery nan present",
            "batteries",
            {"charging_efficiency": float("nan"), adjustment: {"charge_efficiency": float("nan")}},
            False,
            False,
        ),
        (
            "inverter nan curve",
            "inverters",
            {"dc_to_ac_efficiency_curve": ["list", ["list", 0.1, float("nan")]]},
            False,
            False,
        ),
        (
            "inverter nan curve present",
            "inverters",
            {
                "dc_to_ac_efficiency_curve": ["list", ["list", 0.1, float("nan")]],
                adjustment: {"dc_to_ac_efficiency_curve": ["list", ["list", 0.1, float("nan")]]},
            },
            False,
            False,
        ),
        ("inverter empty complete", "inverters", {}, True, False),
        (
            "inverter complete",
            "inverters",
            {
                "device_id": "inv",
                "max_power_w": 10000,
                "dc_to_ac_efficiency_curve": ["list", ["list", 0.1, 0.9], ["list", 1.0, 0.95]],
                "ac_charge_limits_total_charge": True,
                "battery_id": "bat",
            },
            True,
            True,
        ),
        ("inverter empty power", "inverters", {"max_power_w": None}, False, False),
        ("inverter empty efficiency", "inverters", {"dc_to_ac_efficiency": None}, False, False),
        ("inverter empty flag", "inverters", {"ac_charge_limits_total_charge": None}, True, False),
        (
            "inverter flag equal",
            "inverters",
            {
                "ac_charge_limits_total_charge": True,
                adjustment: {"ac_charge_limits_total_charge": 1},
            },
            False,
            False,
        ),
        (
            "inverter import limit kept",
            "inverters",
            {"max_power_w": 5000.0, LIMIT: 3000},
            False,
            False,
        ),
    ]
    for label, group, item, complete, direct_marketing in inputs:
        case.call(label, group, item, complete, direct_marketing)
    return case


def _move_former_import_limit_case() -> Case:
    case = Case(
        "devsettings/former/move_former_import_limit",
        move_former_import_limit,
        "The lowest former import limit onto the grid connection.",
    )
    grid = "grid_connection"
    inputs: list[tuple[str, Any, bool]] = [
        ("no inverters", {"batteries": {}}, False),
        ("inverters text", {"inverters": "x"}, False),
        ("inverters none", {"inverters": None}, False),
        ("inverters without", {"inverters": {"a": {"max_power_w": 1}}}, False),
        ("inverters list without", {"inverters": ["list", {"max_power_w": 1}, 5]}, False),
        (
            "two limits",
            {
                "batteries": {},
                "inverters": {"a": {LIMIT: 5000, "x": 1}, "b": {"y": 2, LIMIT: 3000.5}, "c": 7},
            },
            False,
        ),
        ("list", {"inverters": ["list", {LIMIT: 4000}, "text", {"z": 1}]}, False),
        (
            "grid lower",
            {
                "inverters": {"a": {LIMIT: 5000}},
                grid: {"import_limit_w": 2000, "export_limit_w": 100},
            },
            False,
        ),
        (
            "grid higher",
            {
                grid: {"export_limit_w": 100, "import_limit_w": 9000.0},
                "inverters": {"a": {LIMIT: 5000}},
            },
            False,
        ),
        (
            "grid without limit",
            {"inverters": {"a": {LIMIT: 5000}}, grid: {"import_limit_w": None}},
            False,
        ),
        ("grid empty", {"inverters": {"a": {LIMIT: 5000}}, grid: {}}, False),
        ("grid none", {"inverters": {"a": {LIMIT: 5000}}, grid: None}, False),
        ("grid zero", {"inverters": {"a": {LIMIT: 5000}}, grid: 0}, False),
        (
            "grid pairs",
            {"inverters": {"a": {LIMIT: 5000}}, grid: ["list", ["list", "import_limit_w", 1000]]},
            False,
        ),
        ("grid text", {"inverters": {"a": {LIMIT: 5000}}, grid: "x"}, False),
        ("grid int", {"inverters": {"a": {LIMIT: 5000}}, grid: 5}, False),
        (
            "grid limit text",
            {"inverters": {"a": {LIMIT: 5000}}, grid: {"import_limit_w": "1500"}},
            False,
        ),
        (
            "grid limit bad text",
            {"inverters": {"a": {LIMIT: 5000}}, grid: {"import_limit_w": "abc"}},
            False,
        ),
        (
            "grid limit list",
            {"inverters": {"a": {LIMIT: 5000}}, grid: {"import_limit_w": ["list"]}},
            False,
        ),
        ("grid model", {"inverters": {"a": {LIMIT: 5000}}, grid: {"import_limit_w": 3000.0}}, True),
        (
            "grid model higher",
            {
                "inverters": {"a": {LIMIT: 5000}},
                grid: {"export_limit_w": 3000.0, "import_limit_w": 6000},
            },
            True,
        ),
        (
            "grid model unset",
            {"inverters": {"a": {LIMIT: 5000}}, grid: {"export_limit_w": 3000.0}},
            True,
        ),
        ("limit none", {"inverters": {"a": {LIMIT: None}}}, False),
        (
            "limit none with grid",
            {"inverters": {"a": {LIMIT: None}}, grid: {"import_limit_w": 2500}},
            False,
        ),
        (
            "limit none grid kept",
            {"inverters": {"a": {LIMIT: None}}, grid: {"export_limit_w": 1}},
            False,
        ),
        ("limit bool", {"inverters": {"a": {LIMIT: 3000}, "b": {LIMIT: True}}}, False),
        ("limit zero", {"inverters": {"a": {LIMIT: 0}}}, False),
        ("limit negative", {"inverters": {"a": {LIMIT: -1.5}}}, False),
        ("limit infinite text", {"inverters": {"a": {LIMIT: "inf"}}}, False),
        ("limit nan text", {"inverters": {"a": {LIMIT: "nan"}}}, False),
        ("limit text", {"inverters": {"a": {LIMIT: " 4_000.5 "}}}, False),
        ("limit bad text", {"inverters": {"a": {LIMIT: "4 kW"}}}, False),
        ("limit list", {"inverters": {"a": {LIMIT: ["list", 1]}}}, False),
        ("limit dict", {"inverters": {"a": {LIMIT: {}}}}, False),
        ("limit huge int", {"inverters": {"a": {LIMIT: ["int", "1" + "0" * 400]}}}, False),
        ("limit large int", {"inverters": {"a": {LIMIT: ["int", "1" + "0" * 30]}}}, False),
        ("limits equal", {"inverters": {"a": {LIMIT: 3000}, "b": {LIMIT: 3000.0}}}, False),
        ("limits tiny", {"inverters": {"a": {LIMIT: 5e-324}, "b": {LIMIT: 1e-300}}}, False),
    ]
    for label, devices, grid_model in inputs:
        case.call(label, devices, grid_model)
    return case


def _convert_former_source_case() -> Case:
    case = Case(
        "devsettings/former/convert_former_source",
        convert_former_source,
        "The former device fields of a settings source.",
    )
    curve = "dc_to_ac_efficiency_curve"
    inputs: list[tuple[str, Any]] = [
        ("no devices", {"general": {"version": "0.2.0"}}),
        ("devices not a dict", {"devices": ["list"], "x": 1}),
        (
            "groups",
            {
                "a": 1,
                "devices": {
                    "batteries": "x",
                    "inverters": None,
                    "heat_sources": {"h": {"capacity_wh": 1}},
                },
                "b": 2,
            },
        ),
        (
            "battery",
            {
                "devices": {
                    "batteries": {
                        "a": {"capacity_wh": 9000, "device_id": "a"},
                        "b": {"device_id": "b"},
                        "c": 5,
                    },
                    "max_batteries": 2,
                }
            },
        ),
        ("vehicle", {"devices": {"electric_vehicles": {"ev": {"max_charge_power_w": 11000}}}}),
        (
            "inverter curve text",
            {
                "devices": {
                    "inverters": {"i": {"max_power_w": 5000, curve: " [[0.1, 0.9], [1.0, 0.95]] "}}
                }
            },
        ),
        (
            "inverter curve object",
            {"devices": {"inverters": {"i": {curve: '{"a": 1, "b": [true, null], "a": 2.5}'}}}},
        ),
        (
            "inverter curve numbers",
            {
                "devices": {
                    "inverters": {
                        "i": {
                            curve: "[NaN, Infinity, -Infinity, 1e400, -0.0, 12345678901234567890123]"
                        }
                    }
                }
            },
        ),
        ("inverter curve number", {"devices": {"inverters": {"i": {curve: "1"}}}}),
        ("inverter curve nan", {"devices": {"inverters": {"i": {curve: "NaN"}}}}),
        ("inverter curve nested nan", {"devices": {"inverters": {"i": {curve: '{"a": [NaN]}'}}}}),
        (
            "inverter curve list",
            {"devices": {"inverters": {"i": {curve: ["list", ["list", 0.1, 0.9]]}}}},
        ),
        ("inverter curve invalid", {"devices": {"inverters": {"i": {curve: "[0.1, "}}}}),
        ("inverter curve trailing comma", {"devices": {"inverters": {"i": {curve: "[1,]"}}}}),
        ("inverter curve 4300 digits", {"devices": {"inverters": {"i": {curve: "1" * 4300}}}}),
        ("inverter curve 4301 digits", {"devices": {"inverters": {"i": {curve: "1" * 4301}}}}),
        ("inverter curve bom", {"devices": {"inverters": {"i": {curve: "\ufeff[1]"}}}}),
        ("inverter curve extra", {"devices": {"inverters": {"i": {curve: "[1] [2]"}}}}),
        ("inverter curve single quotes", {"devices": {"inverters": {"i": {curve: "['a']"}}}}),
        ("inverter curve empty", {"devices": {"inverters": {"i": {curve: ""}}}}),
        # A lone surrogate that a later duplicate key replaces does not reach the result.
        (
            "inverter curve replaced surrogate",
            {"devices": {"inverters": {"i": {curve: '{"x":"\\ud800","x":1}'}}}},
        ),
        (
            "inverter curve replaced nested surrogate",
            {"devices": {"inverters": {"i": {curve: '{"x":[1,{"y":"\\udc00"}],"z":2,"x":[3]}'}}}},
        ),
        (
            "inverter curve replaced surrogate pair kept",
            {"devices": {"inverters": {"i": {curve: '{"x":"\\ud800","x":"\\ud83d\\ude00"}'}}}},
        ),
        (
            "inverter curve without former",
            {"devices": {"inverters": {"i": {"device_id": "i", LIMIT: 1}}}},
        ),
        (
            "all groups",
            {
                "devices": {
                    "inverters": {"i": {"max_ac_charge_power_w": 3000}},
                    "electric_vehicles": {"ev": {"discharging_efficiency": 0.9}},
                    "batteries": {"b": {"charging_efficiency": 0.95}},
                }
            },
        ),
        (
            "contradiction",
            {
                "devices": {
                    "batteries": {
                        "b": {"capacity_wh": 1, "profile_adjustment": {"nominal_capacity_wh": 2}}
                    }
                }
            },
        ),
        ("empty value", {"devices": {"inverters": {"i": {"ac_to_dc_efficiency": None}}}}),
    ]
    for label, settings in inputs:
        case.call(label, settings)
    for label, devices in _failing_group_inputs():
        case.call(label, {"devices": devices})
    return case


# One failing device per collection: the first error tells which collection Python
# converts first, the order of ``FORMER_FIELDS.keys() & devices.keys()``.
FAILING_GROUPS: dict[str, Any] = {
    "batteries": {"b": {"capacity_wh": None}},
    "electric_vehicles": {"ev": {"charging_efficiency": None}},
    "inverters": {"i": {"ac_to_dc_efficiency": None}},
}


def _failing_group_inputs() -> list[tuple[str, dict[str, Any]]]:
    """Return devices with two or three failing collections in every order.

    Each also beside other keys: more than three keys swap the operands of ``&``.
    """
    inputs: list[tuple[str, dict[str, Any]]] = []
    for count in (2, 3):
        for groups in itertools.permutations(FAILING_GROUPS, count):
            devices = {group: FAILING_GROUPS[group] for group in groups}
            inputs.append((f"failing {' '.join(groups)}", devices))
            wide = {"x": 1, **devices, "y": 2}
            inputs.append((f"failing x {' '.join(groups)} y", wide))
    return inputs


def _convert_former_source_adjustment_depth_case() -> Case:
    case = Case(
        "devsettings/former/convert_former_source_adjustment_depth",
        convert_former_source_adjustment_depth,
        "A deeply nested curve in a former field and in the profile adjustment: the "
        "comparison of the two within and beyond Python's recursion limit.",
    )
    for depth in (200, 5000, 9000, 10100, 20000):
        case.call(f"depth {depth}", depth)
    return case


def _convert_former_source_curve_depth_case() -> Case:
    case = Case(
        "devsettings/former/convert_former_source_curve_depth",
        convert_former_source_curve_depth,
        "Deeply nested curve texts of a settings source: the depth json.loads reads.",
    )
    for depth in (199, 200, 201, 1000, 9000, 10001, 20000):
        case.call(f"depth {depth}", depth)
    return case


def _has_own_limits_case() -> Case:
    case = Case(
        "devsettings/former/has_own_limits", has_own_limits, "Limits beyond the former fields."
    )
    inputs: list[tuple[str, str, Any]] = [
        ("inverter default", "inverters", {"device_id": "i"}),
        (
            "inverter other profile",
            "inverters",
            {"device_id": "i", "inverter_profile": "hybrid-10k"},
        ),
        ("inverter legacy", "inverters", {"device_id": "i", "inverter_profile": "legacy-flat"}),
        (
            "inverter legacy max power",
            "inverters",
            {
                "device_id": "i",
                "inverter_profile": "legacy-flat",
                "profile_adjustment": {"max_power_w": 5000.0},
            },
        ),
        (
            "inverter max power",
            "inverters",
            {"device_id": "i", "profile_adjustment": {"max_power_w": 5000.0}},
        ),
        (
            "inverter nominal power",
            "inverters",
            {"device_id": "i", "profile_adjustment": {"nominal_power_w": 5000.0}},
        ),
        ("battery default", "batteries", {"device_id": "b"}),
        (
            "battery legacy",
            "batteries",
            _battery("b", max_charge_power_w=3000.0, max_discharge_power_w=3000.0),
        ),
        ("battery other profile", "batteries", _battery("b", "lfp-own")),
        ("battery unequal", "batteries", _battery("b", "generic-lfp", max_charge_power_w=3000.0)),
        (
            "battery equal int",
            "batteries",
            _battery("b", max_charge_power_w=3000, max_discharge_power_w=3000.0),
        ),
        ("battery export rates empty", "batteries", {"device_id": "b", "grid_export_rates": []}),
        ("battery export rates", "batteries", {"device_id": "b", "grid_export_rates": [0.1]}),
    ]
    for label, group, document in inputs:
        case.call(label, group, document)
    return case


def _convert_client_devices_case() -> Case:
    case = Case(
        "devsettings/former/convert_client_devices",
        convert_client_devices,
        "The former fields a client sends.",
    )
    # (label, devices, current, replace, former_version, direct_marketing)
    inputs: list[tuple[str, Any, str, bool, bool, bool]] = [
        (
            "nothing former",
            {"batteries": {"bat1": {"min_soc_percentage": 5}}, "x": 1},
            "main",
            False,
            False,
            False,
        ),
        (
            "nothing former replace",
            {"batteries": {"new": {"device_id": "new"}}},
            "main",
            True,
            False,
            False,
        ),
        ("groups not dicts", {"batteries": ["list"], "inverters": "x"}, "main", True, False, False),
        ("item not a dict", {"batteries": {"bat1": 5}}, "main", True, True, False),
        ("new battery", {"batteries": {"new": {"capacity_wh": 7000}}}, "main", False, False, False),
        (
            "new battery replace",
            {"batteries": {"new": {"capacity_wh": 7000}}},
            "main",
            True,
            False,
            False,
        ),
        (
            "new battery direct marketing",
            {"batteries": {"new": {"capacity_wh": 7000}}},
            "empty",
            False,
            False,
            True,
        ),
        (
            "new vehicle",
            {"electric_vehicles": {"ev2": {"max_charge_power_w": 11000}}},
            "main",
            False,
            False,
            True,
        ),
        (
            "new battery with profile",
            {"batteries": {"new": {"capacity_wh": 7000, "battery_profile": "x"}}},
            "main",
            False,
            False,
            False,
        ),
        (
            "existing legacy merged",
            {"batteries": {"bat1": {"charging_efficiency": 0.9}}},
            "main",
            False,
            False,
            False,
        ),
        (
            "existing legacy replace",
            {"batteries": {"bat1": {"capacity_wh": 10000}}},
            "main",
            True,
            False,
            False,
        ),
        (
            "existing legacy charge power",
            {"batteries": {"bat1": {"max_charge_power_w": 4000.0}}},
            "main",
            False,
            False,
            False,
        ),
        (
            "existing own merged",
            {"batteries": {"bat2": {"charging_efficiency": 0.9}}},
            "main",
            False,
            False,
            False,
        ),
        (
            "existing own charge power",
            {"batteries": {"bat2": {"max_charge_power_w": 3000.0}}},
            "main",
            False,
            False,
            False,
        ),
        (
            "existing own replace",
            {"batteries": {"bat2": {"capacity_wh": 10000}}},
            "main",
            True,
            False,
            False,
        ),
        (
            "existing own replace profile",
            {"batteries": {"bat2": {"capacity_wh": 10000, "profile_adjustment": {}}}},
            "main",
            True,
            False,
            False,
        ),
        (
            "existing vehicle replace",
            {"electric_vehicles": {"ev1": {"capacity_wh": 50000}}},
            "main",
            True,
            False,
            False,
        ),
        (
            "former version new",
            {"batteries": {"new": {"device_id": "new"}}},
            "main",
            False,
            True,
            False,
        ),
        (
            "former version new with profile",
            {"batteries": {"new": {"profile_adjustment": {}}}},
            "main",
            False,
            True,
            False,
        ),
        (
            "former version existing",
            {"batteries": {"bat1": {"device_id": "bat1"}}},
            "main",
            False,
            True,
            False,
        ),
        (
            "former version inverter",
            {"inverters": {"new": {"device_id": "new"}}},
            "empty",
            True,
            True,
            False,
        ),
        (
            "existing inverter own power",
            {"inverters": {"inv2": {"ac_to_dc_efficiency": 0.95}}},
            "main",
            False,
            False,
            False,
        ),
        (
            "existing inverter own charge power",
            {"inverters": {"inv2": {"ac_to_dc_efficiency": 0.95, "max_charge_power_w": 1}}},
            "main",
            False,
            False,
            False,
        ),
        (
            "existing inverter own replace",
            {"inverters": {"inv2": {"ac_to_dc_efficiency": 0.95}}},
            "main",
            True,
            False,
            False,
        ),
        (
            "existing inverter replace",
            {"inverters": {"inv1": {"max_power_w": 8000}}},
            "main",
            True,
            False,
            False,
        ),
        ("import limit lower", {"inverters": {"inv1": {LIMIT: 3000}}}, "main", False, False, False),
        ("import limit equal", {"inverters": {"inv1": {LIMIT: 4000}}}, "main", False, False, False),
        (
            "import limit higher",
            {"inverters": {"inv1": {LIMIT: 5000}}},
            "main",
            False,
            False,
            False,
        ),
        ("import limit none", {"inverters": {"inv1": {LIMIT: None}}}, "main", False, False, False),
        (
            "import limit none open",
            {"inverters": {"inv1": {LIMIT: None}}},
            "open",
            True,
            False,
            False,
        ),
        (
            "import limit replace",
            {"inverters": {"inv1": {LIMIT: 3000}}},
            "main",
            True,
            False,
            False,
        ),
        (
            "import limit replace open",
            {"inverters": {"inv1": {LIMIT: 3000}}},
            "open",
            True,
            False,
            False,
        ),
        (
            "import limit replace empty",
            {"inverters": {"x": {LIMIT: 3000}}},
            "empty",
            True,
            False,
            False,
        ),
        (
            "import limit replace own",
            {"inverters": {"inv2": {LIMIT: 3000}}},
            "main",
            True,
            False,
            False,
        ),
        (
            "import limit own merged",
            {"inverters": {"inv2": {LIMIT: 3000}}},
            "main",
            False,
            False,
            False,
        ),
        (
            "import limit with grid",
            {"inverters": {"inv1": {LIMIT: 3000}}, "grid_connection": {"export_limit_w": 5}},
            "main",
            True,
            False,
            False,
        ),
        (
            "import limit grid higher",
            {"inverters": {"inv1": {LIMIT: 3000}}, "grid_connection": {"import_limit_w": 3500}},
            "main",
            True,
            False,
            False,
        ),
        (
            "import limit grid none",
            {"inverters": {"inv1": {LIMIT: 3000}}, "grid_connection": None},
            "main",
            True,
            False,
            False,
        ),
        (
            "import limit and former",
            {"inverters": {"inv1": {LIMIT: 3000, "max_ac_charge_power_w": 2000}}},
            "open",
            False,
            False,
            False,
        ),
        ("import limit list", {"inverters": ["list", {LIMIT: 3500}]}, "main", True, False, False),
        (
            "import limit grid list",
            {
                "inverters": {"x": {LIMIT: None}},
                "grid_connection": ["list", ["list", "export_limit_w", 1]],
            },
            "open",
            False,
            False,
            False,
        ),
        ("import limit bool", {"inverters": {"inv1": {LIMIT: False}}}, "main", False, False, False),
        (
            "conversion error",
            {"batteries": {"new": {"capacity_wh": None}}},
            "main",
            False,
            False,
            False,
        ),
        (
            "everything",
            {
                "grid_connection": None,
                "batteries": {"bat1": {"capacity_wh": 10000}, "new": {"capacity_wh": 3000, "x": 1}},
                "electric_vehicles": {"ev9": {"capacity_wh": 40000}},
                "inverters": {"inv1": {"max_power_w": 8000, LIMIT: 2000}, "inv3": {"y": 1}},
                "max_inverters": 3,
            },
            "main",
            True,
            False,
            True,
        ),
    ]
    for label, devices, current, replace, former_version, direct_marketing in inputs:
        case.call(label, devices, CURRENTS[current], replace, former_version, direct_marketing)
    for label, devices in _failing_group_inputs():
        case.call(label, devices, CURRENTS["main"], True, False, False)
    return case


def _convert_client_value_case() -> Case:
    case = Case(
        "devsettings/former/convert_client_value",
        convert_client_value,
        "A value a client sets by its configuration path.",
    )
    # (label, path, value, current, direct_marketing)
    inputs: list[tuple[str, str, Any, str, bool]] = [
        ("other path", "general/version", "0.2.0", "main", False),
        ("devices", "/devices/", {"batteries": {"new": {"capacity_wh": 5000}}}, "main", True),
        ("devices unchanged", "devices", {"batteries": {}}, "main", False),
        ("devices not a dict", "devices", ["list"], "main", False),
        ("devices empty group", "devices//a/b", 5, "main", False),
        ("batteries", "devices/batteries", {"new": {"capacity_wh": 5000}}, "main", True),
        ("batteries unchanged", "devices/batteries", {"new": {"device_id": "new"}}, "main", False),
        ("batteries not a dict", "devices/batteries", 5, "main", False),
        ("inverters limit", "devices/inverters", {"inv1": {LIMIT: 3000}}, "main", False),
        ("inverters limit open", "/devices/inverters/", {"inv1": {LIMIT: 3000}}, "open", False),
        ("inverters limit none", "devices/inverters", {"inv1": {LIMIT: None}}, "open", False),
        ("inverters list", "devices/inverters", ["list", {LIMIT: 3000}], "main", False),
        ("heat sources", "devices/heat_sources", {"h": {"capacity_wh": 1}}, "main", False),
        ("grid", "devices/grid_connection/import_limit_w", 3000, "main", False),
        ("field limit", "devices/inverters/inv1/max_grid_import_power_w", 3000, "main", False),
        (
            "field limit open",
            "devices/inverters/inv1/max_grid_import_power_w",
            "2500",
            "open",
            False,
        ),
        ("field limit none", "devices/inverters/inv1/max_grid_import_power_w", None, "open", False),
        (
            "field limit raised",
            "devices/inverters/inv1/max_grid_import_power_w",
            9000,
            "main",
            False,
        ),
        (
            "field limit battery",
            "devices/batteries/bat1/max_grid_import_power_w",
            3000,
            "main",
            False,
        ),
        ("field existing", "devices/batteries/bat1/charging_efficiency", 0.9, "main", False),
        ("field existing open", "devices/batteries/bat1/capacity_wh", 6000, "open", False),
        (
            "field existing charge power",
            "devices/batteries/bat1/max_charge_power_w",
            4000.0,
            "main",
            False,
        ),
        (
            "field own charge power",
            "devices/batteries/bat2/max_charge_power_w",
            3000.0,
            "main",
            False,
        ),
        ("field own efficiency", "devices/batteries/bat2/charging_efficiency", 0.9, "main", False),
        ("field new", "devices/batteries/new/capacity_wh", 6000, "main", True),
        ("field new empty", "devices/batteries/new/capacity_wh", None, "main", False),
        (
            "field vehicle",
            "devices/electric_vehicles/ev1/discharging_efficiency",
            0.85,
            "main",
            False,
        ),
        ("field inverter", "devices/inverters/inv1/max_power_w", 9000, "main", False),
        ("field inverter own", "devices/inverters/inv2/max_power_w", 9000, "main", False),
        ("field other", "devices/batteries/bat1/min_soc_percentage", 10, "main", False),
        ("too short", "devices/batteries/bat1", {"capacity_wh": 1}, "main", False),
        ("too long", "devices/batteries/bat1/capacity_wh/x", 1, "main", False),
        ("other group field", "devices/heat_sources/h/capacity_wh", 1, "main", False),
    ]
    for label, path, value, current, direct_marketing in inputs:
        case.call(label, path, value, CURRENTS[current], direct_marketing)
    return case


def record() -> list[Case]:
    """Return the cases of the target."""
    return [
        _is_former_version_case(),
        _uses_direct_marketing_case(),
        _has_former_fields_case(),
        _convert_former_device_case(),
        _move_former_import_limit_case(),
        _convert_former_source_case(),
        _convert_former_source_curve_depth_case(),
        _convert_former_source_adjustment_depth_case(),
        _has_own_limits_case(),
        _convert_client_devices_case(),
        _convert_client_value_case(),
    ]
