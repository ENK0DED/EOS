"""Record the readiness checks of ``config/readiness.py``.

The configurations are the values the checks read, as ``GET /v1/config`` reports them. Each
call changes one that is ready, so the result shows the texts of the changed settings alone.
"""

import copy
import json
from typing import Any

from akkudoktoreos.config import readiness
from parity.case import Case

GEOMETRY = {"surface_tilt": 30, "surface_azimuth": 180}
PLANE = {**GEOMETRY, "peakpower": 8.0, "inverter_paco": 8000}
PVLIB = {
    **GEOMETRY,
    "module_model": "module",
    "inverter_model": "inverter",
    "modules_per_string": 10,
    "strings_per_inverter": 1,
}
WINDOWS = {"windows": [{"start_time": "00:00", "duration": "24 hours", "value": 0.1}]}

READY: dict[str, Any] = {
    "general": {"latitude": 48.137, "longitude": 11.575, "timezone": "Europe/Berlin"},
    "ems": {"mode": "OPTIMIZATION"},
    "optimization": {"horizon_hours": 24},
    "prediction": {"hours": 48},
    "pvforecast": {
        "provider": "PVForecastAkkudoktor",
        "akkudoktor": {"backend": "remote"},
        "planes": [PLANE],
    },
    "weather": {"provider": "OpenMeteo"},
    "elecprice": {"provider": "ElecPriceEnergyCharts"},
    "elecfee": {"provider": None},
    "feedintariff": {"provider": "FeedInTariffEnergyCharts"},
    "load": {
        "provider": "LoadAkkudoktor",
        "loadakkudoktor": {"loadakkudoktor_year_energy_kwh": 4500},
    },
    "devices": {
        "batteries": {"battery1": {"effective_nominal_capacity_wh": 10000}},
        "inverters": {"inverter1": {"battery_id": "battery1", "effective_nominal_power_w": 9000}},
    },
    "adapter": {"provider": ["NodeRED"]},
}


def config_readiness(config: str, default_location: tuple[Any, Any], addon: bool) -> dict[str, Any]:
    """Return ``readiness.config_readiness`` of a configuration in JSON as plain data."""
    return readiness.config_readiness(
        json.loads(config), default_location=default_location, addon=addon
    ).model_dump(mode="json")


def _changed(changes: dict[str, Any]) -> str:
    """Return the ready configuration with values set by their dotted names."""
    config = copy.deepcopy(READY)
    for name, value in changes.items():
        *path, key = name.split(".")
        level = config
        for part in path:
            if not isinstance(level.get(part), dict):
                level[part] = {}
            level = level[part]
        level[key] = value
    return json.dumps(config)


def _location() -> dict[str, dict[str, Any]]:
    return {
        "location: default": {"general.latitude": 52.52, "general.longitude": 13.405},
        "location: default latitude only": {"general.latitude": 52.52},
        "location: no latitude": {"general.latitude": None},
        "location: no longitude": {"general.longitude": None},
        "location: no time zone": {"general.timezone": None},
        "location: default without a time zone": {
            "general.latitude": 52.52,
            "general.longitude": 13.405,
            "general.timezone": "",
        },
        "horizon: prediction too short": {"prediction.hours": 12},
        "horizon: prediction as long": {"prediction.hours": 24},
        "horizon: no prediction hours": {"prediction.hours": None},
        "horizon: no horizon": {"optimization.horizon_hours": None, "prediction.hours": 1},
        "horizon: disabled": {"ems.mode": "DISABLED", "prediction.hours": 2.5},
        "horizon: no mode": {"ems.mode": None},
    }


def _pv() -> dict[str, dict[str, Any]]:
    provider, planes = "pvforecast.provider", "pvforecast.planes"
    adaptive = {provider: "PVForecastAdaptiveAkkudoktor"}
    total = "pvforecast.adaptive.total_measurement_key"
    homeassistant = {provider: "PVForecastHomeAssistant"}
    entity = {"pvforecast.homeassistant.entity_id": "sensor.pv"}
    changes: dict[str, dict[str, Any]] = {"pv: no provider": {provider: None}}
    for name in readiness.PROVIDER_REQUIREMENTS["pvforecast"]:
        changes[f"pv: {name} without settings"] = {provider: name, planes: None}
        changes[f"pv: {name} with an empty plane"] = {provider: name, planes: [{}, PLANE]}
    changes |= {
        "pv: unknown provider": {provider: "PVForecastOther", planes: None},
        "pv: peakpower 0": {planes: [{**PLANE, "peakpower": 0}]},
        "pv: local backend": {
            planes: [{"peakpower": 5}, {}],
            "pvforecast.akkudoktor.backend": "local",
        },
        "pv: pvlib": {provider: "PVForecastPVLib", planes: [PVLIB]},
        "pv: pvlib second plane": {provider: "PVForecastPVLib", planes: [PVLIB, PLANE]},
        "pv: vrm example": {
            provider: "PVForecastVrm",
            "pvforecast.vrm": {"token": "your-token", "site_id": 12345},
        },
        "pv: vrm": {provider: "PVForecastVrm", "pvforecast.vrm": {"token": "t", "site_id": 1}},
        "pv: solcast blank key": {
            provider: "PVForecastSolcast",
            "pvforecast.solcast": {"api_key": "  ", "site_id": "s"},
        },
        "pv: pvnode with a site": {
            provider: "PVForecastPVNode",
            planes: None,
            "pvforecast.pvnode": {"api_key": "k", "site_id": "s"},
        },
        "pv: pvnode with a plane": {
            provider: "PVForecastPVNode",
            planes: [{**GEOMETRY, "peakpower": 0}],
            "pvforecast.pvnode.api_key": "k",
        },
        "pv: adaptive total": {**adaptive, total: "pv_total"},
        "pv: adaptive own keys": {
            **adaptive,
            planes: [{**PLANE, "measurement_key": "a"}, {**PLANE, "measurement_key": "b"}],
        },
        "pv: adaptive one key missing": {
            **adaptive,
            planes: [{**PLANE, "measurement_key": "a"}, PLANE],
        },
        "pv: adaptive same keys": {
            **adaptive,
            planes: [{**PLANE, "measurement_key": "a"}, {**PLANE, "measurement_key": "a"}],
        },
        "pv: adaptive total is a plane": {**adaptive, total: "plane_0"},
        "pv: homeassistant url without a token": {
            **homeassistant,
            **entity,
            "pvforecast.homeassistant.base_url": "http://ha:8123",
        },
        "pv: homeassistant": {
            **homeassistant,
            **entity,
            "pvforecast.homeassistant.base_url": "http://ha:8123",
            "pvforecast.homeassistant.token": "secret",
        },
        "pv: homeassistant token only": {
            **homeassistant,
            **entity,
            "pvforecast.homeassistant.token": "secret",
        },
    }
    return changes


def _prices_and_load() -> dict[str, dict[str, Any]]:
    changes: dict[str, dict[str, Any]] = {}
    for prediction in ("weather", "elecprice", "elecfee", "feedintariff", "load"):
        changes[f"{prediction}: no provider"] = {f"{prediction}.provider": None}
        for name in readiness.PROVIDER_REQUIREMENTS[prediction]:
            changes[f"{prediction}: {name} without settings"] = {
                f"{prediction}.provider": name,
                f"{prediction}.loadakkudoktor": None,
            }
    fees = {"elecfee.provider": "ElecFeeFixed"}
    fee = "elecfee.elecfeefixed"
    tibber = {
        "elecprice.provider": "ElecPriceTibber",
        "feedintariff.provider": "FeedInTariffTibber",
    }
    changes |= {
        "elecfee: a fee for the feed-in": {**fees, f"{fee}.feedin_percent_amt": WINDOWS},
        "elecfee: empty windows": {**fees, f"{fee}.consumption_amt_kwh": {"windows": []}},
        "prices: one token missing for both": tibber,
        "prices: tibber": {**tibber, "elecprice.tibber.access_token": "t"},
        "prices: fixed": {
            "elecprice.provider": "ElecPriceFixed",
            "elecprice.elecpricefixed.elecprice_marketprice_amt_kwh": WINDOWS,
            "feedintariff.provider": "FeedInTariffFixed",
            "feedintariff.feedintarifffixed.feed_in_tariff_amt_kwh": WINDOWS,
        },
        "prices: nothing selected": {
            "elecprice.provider": None,
            "feedintariff.provider": None,
            **fees,
        },
        "load: adjusted": {
            "load.provider": "LoadAkkudoktorAdjusted",
            "measurement.load_emr_keys": ["load"],
        },
        "load: year energy 0": {"load.loadakkudoktor.loadakkudoktor_year_energy_kwh": 0},
        "load: vrm example": {
            "load.provider": "LoadVrm",
            "load.vrm": {"token": "your-token", "site_id": 12345},
        },
    }
    return changes


def _devices() -> dict[str, dict[str, Any]]:
    battery = {"effective_nominal_capacity_wh": 10000}
    inverter = {"effective_nominal_power_w": 9000}
    return {
        "devices: none": {"devices": {}},
        "devices: only an inverter": {"devices": {"inverters": {"inverter1": inverter}}},
        "devices: no inverter": {
            "devices": {"batteries": {"battery1": battery, "battery2": battery}}
        },
        "devices: wrong links": {
            "devices": {
                "batteries": {"battery1": battery, "battery2": battery},
                "inverters": {
                    "inverter1": {**inverter, "battery_id": "battery1"},
                    "inverter2": {**inverter, "battery_id": "battery1"},
                    "inverter3": {**inverter, "battery_id": "battery9"},
                },
            }
        },
        "devices: appliance without a battery": {
            "devices": {"home_appliances": {"dishwasher": {}}, "inverters": {"i": inverter}}
        },
        "devices: no sizes": {
            "devices": {
                "batteries": {"battery1": {}},
                "electric_vehicles": {
                    "ev1": {"effective_nominal_capacity_wh": None},
                    "ev2": battery,
                },
                "inverters": {"inverter1": {"battery_id": "battery1"}},
            }
        },
    }


def _adapters() -> dict[str, dict[str, Any]]:
    name = "adapter.homeassistant"
    selected = {"adapter.provider": ["NodeRED", "HomeAssistant"]}
    vehicle = {"devices.electric_vehicles": {"ev1": {"effective_nominal_capacity_wh": 60000}}}
    mapping = f"{name}.device_measurement_entity_ids"
    done = {
        **selected,
        mapping: {"battery1-soc-factor": "sensor.soc"},
        f"{name}.device_instruction_entity_ids": ["sensor.eos_battery1"],
    }
    legacy = {**done, mapping: {"battery1_soc_factor": "sensor.soc"}}
    keys = "devices.measurement_keys"
    return {
        "measurements: no adapter": {"adapter.provider": None, **vehicle},
        "measurements: empty adapter list": {"adapter.provider": []},
        "measurements: no adapter and no devices": {"adapter": {}, "devices": {}},
        "homeassistant: nothing mapped": {**selected, **vehicle},
        "homeassistant: mapped": done,
        "homeassistant: one device missing": {**done, **vehicle},
        "homeassistant: mapped to nothing": {**done, mapping: {"battery1-soc-factor": ""}},
        "homeassistant: url and token": {
            **done,
            f"{name}.base_url": "http://ha:8123",
            f"{name}.token": "secret",
        },
        "homeassistant: url without a token": {**done, f"{name}.base_url": "http://ha:8123"},
        "homeassistant: token without a url": {**done, f"{name}.token": "secret"},
        "homeassistant: legacy key": {**legacy, keys: ["battery1-soc-factor"]},
        "homeassistant: legacy key not registered": {**legacy, keys: ["ev1-soc-factor"]},
        "homeassistant: legacy key of two": {
            **legacy,
            keys: ["battery1-soc-factor", "battery1-soc_factor"],
        },
    }


def record() -> list[Case]:
    """Each check and its texts, inside and outside of an add-on where that matters."""
    case = Case(
        "config/readiness/config_readiness",
        config_readiness,
        "A ready configuration with changed settings: every provider without its settings, "
        "and the settings each check reads.",
    )
    default = (52.52, 13.405)
    case.call("empty configuration", "{}", default, False)
    case.call("ready", _changed({}), default, False)
    for label, changes in (_location() | _prices_and_load() | _devices()).items():
        case.call(label, _changed(changes), default, False)
    for label, changes in (_pv() | _adapters()).items():
        case.call(label, _changed(changes), default, False)
        if "omeassistant" in label.lower():
            case.call(f"{label}, add-on", _changed(changes), default, True)
    return [case]
