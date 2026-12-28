"""The scenarios of the endpoints that report on EOS itself.

What the configuration still needs (``/v1/config/readiness``) and the overview of the coming
days (``/v1/prediction/overview``). A module of its own, so the long list of
``parity.rest.cases`` names each scenario in one line.
"""

from __future__ import annotations

import json
import math
from datetime import datetime, timedelta
from typing import Any

from parity.rest.format import ROOT_TOKEN
from parity.rest.harness import Fixture
from parity.rest.scenario import Scenario, Step


def _get(label: str, target: str) -> Step:
    return Step(label, "GET", target)


def readiness() -> Scenario:
    """The readiness of a fresh, a changed and a complete configuration."""
    path = "/v1/config/readiness"
    return Scenario(
        "c/readiness",
        "The readiness of the configuration at the first start, with providers and devices "
        "that miss settings, with the Home Assistant adapter outside of an add-on, and when "
        "nothing is left to do. Reading it changes nothing.",
        (
            _get("first start", path),
            Step(
                "providers without their settings",
                "PUT",
                "/v1/config",
                json={
                    "general": {"latitude": 48.137, "longitude": 11.575},
                    "prediction": {"hours": 12},
                    "pvforecast": {"provider": "PVForecastForecastSolar", "planes": [{}]},
                    "elecprice": {"provider": "ElecPriceTibber"},
                    "elecfee": {"provider": "ElecFeeFixed"},
                    "feedintariff": {"provider": "FeedInTariffTibber"},
                    "load": {"provider": "LoadAkkudoktorAdjusted"},
                    "devices": {
                        "batteries": {"battery1": {"device_id": "battery1"}},
                        "inverters": {"inverter1": {"device_id": "inverter1"}},
                    },
                    "adapter": {"provider": ["HomeAssistant"]},
                },
            ),
            _get("missing settings", path),
            Step(
                "all settings",
                "PUT",
                "/v1/config",
                json={
                    "ems": {"mode": "OPTIMIZATION"},
                    "prediction": {"hours": 48},
                    "pvforecast": {"provider": "PVForecastImport"},
                    "weather": {"provider": "OpenMeteo"},
                    "elecprice": {"provider": "ElecPriceEnergyCharts"},
                    "elecfee": {"provider": "ElecFeeImport"},
                    "feedintariff": {"provider": "FeedInTariffEnergyCharts"},
                    "load": {"provider": "LoadImport"},
                    "devices": {
                        "batteries": {
                            "battery1": {
                                "device_id": "battery1",
                                "profile_adjustment": {"nominal_capacity_wh": 10000},
                            }
                        },
                        "inverters": {
                            "inverter1": {
                                "device_id": "inverter1",
                                "battery_id": "battery1",
                                "profile_adjustment": {"nominal_power_w": 9000},
                            }
                        },
                    },
                    "adapter": {"provider": ["NodeRED"]},
                },
            ),
            _get("ready", path),
            _get("with a query", path + "?area=pv"),
            Step("head", "HEAD", path),
            Step("post", "POST", path),
        ),
    )


def reports() -> Scenario:
    """The routes of the reports of failed energy management runs, with saved ones."""
    path = "/v1/energy-management/reports"
    folder = "output/ems-reports"

    def name(number: int) -> str:
        return f"00000000-0000-4000-8000-{number:012x}"

    def report(number: int, timestamp: str, **more: Any) -> tuple[str, bytes]:
        content = {"report_id": name(number), "timestamp": timestamp, **more}
        return f"{folder}/{name(number)}.json", json.dumps(content, indent=2).encode()

    return Scenario(
        "a/reports",
        "The saved reports, newest first and without damaged and other files. One report for "
        "review and for download, unknown and invalid ids, names that lead elsewhere.",
        (
            _get("list", path),
            _get("list with a query", path + "?limit=1"),
            _get("report", f"{path}/{name(2)}"),
            _get("download", f"{path}/{name(2)}?download=true"),
            _get("no download", f"{path}/{name(2)}?download=0"),
            _get("download wrong", f"{path}/{name(2)}?download=maybe"),
            _get("id in capitals", f"{path}/{name(0xABC).upper()}"),
            _get("id without hyphens", f"{path}/{name(2).replace('-', '')}"),
            _get("damaged report", f"{path}/{name(3)}"),
            _get("unknown id", f"{path}/{name(9)}"),
            _get("unknown id, download", f"{path}/{name(9)}?download=true"),
            _get("no id", f"{path}/other"),
            _get("no id, download wrong", f"{path}/other?download=maybe"),
            _get("path in the id", f"{path}/..%2F..%2FEOS.config.json"),
            _get("path below the id", f"{path}/{name(2)}/config"),
            _get("empty id", f"{path}/"),
            Step("head", "HEAD", path),
            Step("delete", "DELETE", f"{path}/{name(2)}"),
            Step("post", "POST", path),
        ),
        files=(
            report(1, "2026-09-14T12:00:00Z", error="RuntimeError"),
            report(2, "2026-09-16T08:00:00.250000+02:00", error="KeyError", config={"a": [1.0]}),
            (f"{folder}/{name(3)}.json", b"{"),
            report(4, "2026-09-15"),
            report(0xABC, "2026-09-15T12:00:00Z"),
            (f"{folder}/other.json", b"{}"),
        ),
    )


def no_reports() -> Scenario:
    """The routes of the reports of an installation without a failed run."""
    path = "/v1/energy-management/reports"
    return Scenario(
        "a/no_reports",
        "No run has failed: an empty list, no report, and no folder made for them.",
        (
            _get("list", path),
            _get("report", f"{path}/00000000-0000-4000-8000-000000000001"),
        ),
    )


def _location(name: str, text: str, **more: Any) -> Scenario:
    """Two reads of the location, with the configuration between them."""
    path = "/v1/homeassistant/location"
    return Scenario(
        name,
        text,
        (
            _get("location", path),
            _get("latitude of EOS afterwards", "/v1/config/general/latitude"),
            _get("location with a query", path + "?latitude=1"),
        ),
        **more,
    )


def _home(status: int = 200, **more: Any) -> dict[str, Any]:
    """An add-on whose Supervisor gives this answer about the home.

    An add-on without its folder ``/data`` keeps its configuration in a new temporary folder,
    here below the root.
    """
    url = "http://supervisor/core/api/config"
    return {
        "environment": (("SUPERVISOR_TOKEN", "test-supervisor"), ("TMPDIR", ROOT_TOKEN)),
        "fixtures": (Fixture("GET", url, status, **more),),
    }


def location() -> tuple[Scenario, ...]:
    """The home coordinates of Home Assistant, and every way to get none."""
    home = {"latitude": 48.137, "longitude": "11.575", "location_name": "Home", "components": []}
    access = {"base_url": "http://ha.test:8123/"}
    moved = (("content-type", "application/json"), ("location", "http://other.test/config"))
    body = json.dumps(home).encode()
    invalid = json.dumps({**home, "latitude": 91}).encode()
    missing = json.dumps({"latitude": 48.137}).encode()
    return (
        _location("a/location", "The home of the add-on's Home Assistant.", **_home(body=body)),
        _location("a/location_no_access", "Neither an address nor an add-on."),
        _location("a/location_invalid", "A latitude above 90.", **_home(body=invalid)),
        _location("a/location_missing", "No longitude.", **_home(body=missing)),
        _location("a/location_list", "A list instead of an object.", **_home(body=b"[]")),
        _location("a/location_text", "An answer that is not JSON.", **_home(body=b"<html>")),
        _location("a/location_denied", "The token is refused.", **_home(401, body=body)),
        _location(
            "a/location_moved",
            "A redirect, which is not followed.",
            **_home(302, headers=moved, body=body),
        ),
        _location("a/location_down", "No connection.", **_home(error="connection")),
        _location(
            "a/location_url",
            "The address and the token of the settings, outside of an add-on.",
            files=_config_file({"adapter": {"homeassistant": {**access, "token": "test-token"}}}),
            fixtures=(Fixture("GET", "http://ha.test:8123/api/config", body=body),),
        ),
        _location(
            "a/location_url_no_token",
            "An address without its token.",
            files=_config_file({"adapter": {"homeassistant": access}}),
        ),
    )


def _config_file(settings: dict[str, Any]) -> tuple[tuple[str, bytes], ...]:
    """The configuration file of a server that starts with settings of the current version."""
    from akkudoktoreos.core.version import __version__

    general = {"version": __version__, **settings.get("general", {})}
    return (("EOS.config.json", json.dumps({**settings, "general": general}).encode()),)


def _day_curve(start: str, minutes: int, count: int, base: float, swing: float) -> list[float]:
    """Values of a daily curve with its highest at noon UTC, never below zero."""
    first = datetime.fromisoformat(start)
    values = []
    for i in range(count):
        time = (first + timedelta(minutes=minutes * i)).timestamp() % 86400
        value = base - swing * math.cos(time / 86400 * 2 * math.pi) + (i % 7) * swing / 100
        values.append(round(max(0.0, value), 3))
    return values


def _import(provider: str, start: str, minutes: int, values: dict[str, list[float]]) -> Step:
    data = {"start_datetime": start, "interval": f"{minutes} minutes", **values}
    return Step(f"import {provider}", "PUT", f"/v1/prediction/import/{provider}", json=data)


def _measure(label: str, start: str, minutes: int, values: dict[str, list[float]]) -> Step:
    data = {"start_datetime": start, "interval": f"{minutes} minutes", **values}
    return Step(f"measure {label}", "PUT", "/v1/measurement/data", json=data)


def _readings(start: str, count: int, base: float, swing: float) -> list[float]:
    """Hourly readings of an energy meter [kWh]."""
    total, readings = 100.0, [100.0]
    for power in _day_curve(start, 60, count - 1, base, swing):
        total += power / 1000
        readings.append(round(total, 6))
    return readings


OVERVIEW = "/v1/prediction/overview"
IMPORTS: dict[str, Any] = {
    "pvforecast": {"provider": "PVForecastImport"},
    "load": {"provider": "LoadImport"},
    "elecprice": {"provider": "ElecPriceImport"},
    "elecfee": {"provider": "ElecFeeImport"},
    "feedintariff": {"provider": "FeedInTariffImport"},
    "weather": {"provider": "WeatherImport"},
    "measurement": {
        "pv_production_emr_keys": ["pv_south_kwh", "pv_west_kwh"],
        "load_emr_keys": ["house_kwh"],
    },
}


def _imports(start: str, minutes: int, count: int) -> tuple[Step, ...]:
    """Every forecast the overview shows, each by its own provider."""

    def curve(base: float, swing: float) -> list[float]:
        return _day_curve(start, minutes, count, base, swing)

    return (
        _import("PVForecastImport", start, minutes, {"pvforecast_ac_power": curve(0, 4000)}),
        _import("LoadImport", start, minutes, {"loadforecast_power_w": curve(600, 250)}),
        _import(
            "ElecPriceImport",
            start,
            minutes,
            {"elecprice_marketprice_wh": [v / 1e6 for v in curve(200, 90)]},
        ),
        _import(
            "ElecFeeImport", start, minutes, {"elecfee_consumption_amt_wh": [0.0001234] * count}
        ),
        _import("FeedInTariffImport", start, minutes, {"feed_in_tariff_wh": [0.0000786] * count}),
        _import(
            "WeatherImport",
            start,
            minutes,
            {
                "weather_temp_air": curve(12, 6),
                "weather_total_clouds": curve(50, 40),
                "weather_ghi": curve(0, 700),
            },
        ),
    )


def _meters(start: str, count: int) -> Step:
    """Hourly readings; the second PV meter starts an hour late (with the first value again)."""
    west = _readings(start, count, 0, 1500)
    return _measure(
        "meters",
        start,
        60,
        {
            "pv_south_kwh": _readings(start, count, 0, 2300),
            "pv_west_kwh": west,
            "house_kwh": _readings(start, count, 550, 300),
        },
    )


def overview() -> tuple[Scenario, ...]:
    """The overview of the imported forecasts, across changes of the clock, and of a run."""
    berlin = {**IMPORTS, "general": {"latitude": 52.52, "longitude": 13.405}}
    return (
        Scenario(
            "d/overview",
            "The overview of the coming days: before anything is stored, with imported "
            "forecasts and prices, with meter readings; other numbers of days, numbers that are "
            "refused, a provider that is not in use any more and a meter that is gone.",
            (
                _get("nothing stored", OVERVIEW),
                *_imports("2026-09-14T00:00:00+02:00", 60, 120),
                _get("forecasts", OVERVIEW),
                _meters("2026-09-14T00:00:00+02:00", 58),
                _get("measured", OVERVIEW),
                _get("one day", f"{OVERVIEW}?past_days=1&future_days=1"),
                _get("most days", f"{OVERVIEW}?past_days=14&future_days=7"),
                _get("no past day", f"{OVERVIEW}?past_days=0"),
                _get("too many past days", f"{OVERVIEW}?past_days=15"),
                _get("too many days", f"{OVERVIEW}?future_days=8"),
                _get("no number", f"{OVERVIEW}?past_days=week&future_days=1.5"),
                Step("post", "POST", OVERVIEW),
            ),
            files=_config_file(berlin),
        ),
        Scenario(
            "d/overview_autumn",
            "The overview at the end of summer time: a day of 25 hours, forecasts per quarter "
            "hour, hourly meters.",
            (
                *_imports("2026-10-24T00:00:00+02:00", 15, 300),
                _meters("2026-10-24T00:00:00+02:00", 36),
                _get("overview", f"{OVERVIEW}?past_days=2&future_days=2"),
            ),
            now="2026-10-25T10:20:30.123456+00:00",
            files=_config_file(berlin),
        ),
        Scenario(
            "d/overview_zone",
            "The overview in India, half an hour off UTC, and of a day of 23 hours in Berlin.",
            (
                *_imports("2026-03-28T00:00:00+00:00", 30, 150),
                _meters("2026-03-27T18:30:00+00:00", 40),
                _get("Kolkata", f"{OVERVIEW}?past_days=2&future_days=2"),
            ),
            now="2026-03-29T10:50:00+00:00",
            files=_config_file({**IMPORTS, "general": {"latitude": 28.61, "longitude": 77.21}}),
        ),
        _planned_overview(),
    )


def _heated_home() -> dict[str, Any]:
    """A battery and a heat pump that heats one zone, with a short horizon."""

    def by_temperature(name: str, values: list[tuple[float, float]]) -> list[dict[str, float]]:
        return [
            {"outdoor_temperature_c": t, "delivery_temperature_c": 20.0, name: v} for t, v in values
        ]

    profile = {
        "profile_id": "scenario_air_to_air",
        "heat_pump_type": "air_to_air",
        "cop_points": by_temperature("cop", [(-20, 2.0), (2, 3.3), (20, 5.0)]),
        "thermal_max_points": by_temperature("thermal_power_w", [(-20, 4000.0), (20, 7000.0)]),
        "thermal_min_points": by_temperature("thermal_power_w", [(-20, 1200.0), (20, 1200.0)]),
        "provenance": {
            "source": "scenario",
            "quality": "user_supplied",
            "electric_power_basis": "total_system",
        },
    }
    band = {"min_temperature_c": 20.0, "target_temperature_c": 21.0, "max_temperature_c": 23.0}
    away = {"min_temperature_c": 17.0, "target_temperature_c": 17.5, "max_temperature_c": 23.0}
    return {
        **IMPORTS,
        "general": {"latitude": 52.52, "longitude": 13.405},
        "prediction": {"hours": 48},
        "optimization": {
            "horizon_hours": 12,
            "tail_horizon_hours": 0,
            "terminal_value_mode": "FIXED",
            "interval_sec": 3600,
        },
        "thermal": {
            "zones": {
                "living": {
                    "enabled": True,
                    "room_temperature_measurement_key": "living-temp",
                    "outdoor_temperature_measurement_key": "outdoor-temp",
                    "model_reference": "calibrated",
                    "model_parameters": {
                        "room_loss_per_hour": 0.12,
                        "room_mass_exchange_per_hour": 0.6,
                        "mass_capacity_ratio": 4.0,
                        "heat_gain_kelvin_per_kwh": 1.8,
                    },
                    "comfort": band,
                    "unoccupied_comfort": away,
                    "presence_area_id": "home",
                }
            },
        },
        "presence": {"provider": "PresenceHistory", "zones": {"home": {"measurement_key": "away"}}},
        "measurement": {
            **IMPORTS["measurement"],
            "channels": {"away": {"quantity": "presence", "unit": "1"}},
        },
        "devices": {
            "batteries": {
                "bat1": {
                    "profile_adjustment": {
                        "nominal_capacity_wh": 8000,
                        "max_charge_power_w": 5000,
                    },
                    "charge_rates": [0.0, 0.5, 1.0],
                    "min_soc_percentage": 10,
                }
            },
            "inverters": {
                "inv1": {"battery_id": "bat1", "profile_adjustment": {"nominal_power_w": 8000}}
            },
            "heat_sources": {
                "hp1": {
                    "kind": "heat_pump",
                    "enabled": True,
                    "max_electric_power_w": 3000,
                    "min_electric_power_w": 400,
                    "zone_ids": ["living"],
                    "electric_power_measurement_key": "hp-power",
                    "thermal_power_measurement_key": "hp-heat",
                    "heat_pump": {
                        "custom_profile": profile,
                        "delivery_temperature_c": 20.0,
                        "electrical": {
                            "standby_power_w": 5.0,
                            "running_auxiliary_power_w": 20.0,
                            "startup_energy_wh": 30.0,
                            "extras_are_outside_cop": True,
                        },
                    },
                }
            },
        },
    }


def _planned_overview() -> Scenario:
    # A value every five minutes for a day, the last one at 08:20 UTC, ten seconds ago.
    start, count = "2026-09-15T08:20:00+00:00", 289
    absence = {
        "label": "Holiday",
        "start": "2026-09-20T08:00:00+02:00",
        "end": "2026-09-27T18:00:00+02:00",
    }
    running = {**absence, "label": "Out", "start": "2026-09-16T08:00:00+02:00", "end": None}
    return Scenario(
        "e/overview",
        "The overview of a home with a battery and a heat pump: measured before the first run, "
        "the plan of a run for both, with stored absences, and after a run that failed.",
        (
            *_imports("2026-09-15T00:00:00+02:00", 60, 96),
            _measure(
                "home",
                start,
                5,
                {
                    "bat1-soc-factor": [round(0.3 + i / 1000, 4) for i in range(count)],
                    "living-temp": [round(20.4 + i / 1000, 3) for i in range(count)],
                    "outdoor-temp": [round(9 + (i % 50) / 25, 3) for i in range(count)],
                    "hp-power": [5.0 if i % 60 < 40 else 1200.0 for i in range(count)],
                    "hp-heat": [0.0 if i % 60 < 40 else 4000.0 for i in range(count)],
                    "away": [1.0] * count,
                },
            ),
            _get("before the first run", OVERVIEW),
            Step("run", "POST", "/v1/energy-management/run", json={}),
            _get("heat plan", "/v1/energy-management/thermal-plan"),
            _get("after the run", OVERVIEW),
            Step("next absence", "POST", "/v1/thermal/absences", json=absence),
            Step("running absence", "POST", "/v1/thermal/absences", json=running),
            _get("with absences", OVERVIEW),
            Step(
                "failing run", "POST", "/v1/energy-management/run", json={"changed_devices": ["x"]}
            ),
            _get("after the failing run", OVERVIEW),
        ),
        files=_config_file(_heated_home()),
    )
