"""Capture all thermal builder inputs after target adjustment and presence weighting."""

import asyncio
import json
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

from akkudoktoreos.core import coreabc
from akkudoktoreos.devices.heatpump import get_heat_pump_preset
from akkudoktoreos.optimization.request import thermal as th
from akkudoktoreos.utils.datetimeutil import DateTime
from parity.case import Case
from parity.targets import datetimeutil as dtu
from parity.targets.optimizationdevices import START, _grid
from parity.targets.optimizationplanner import CTX
from parity.targets.optimizationrequest import _Prediction


def device(
    ctx: dict[str, Any],
    start: Any,
    source: str,
    zone: str,
    target: float,
    estimates: list[list[Any]],
) -> dict[str, Any]:
    """Run the reference resolver with measured heat and a partially elapsed first hour."""
    with dtu._context(ctx):
        grid = _grid(start)
        now = grid.observation
        pump = th.HeatSourceSettings.model_validate_json(source)
        living = th.ThermalZoneSettings.model_validate_json(zone)
        config = SimpleNamespace(
            devices=SimpleNamespace(heat_sources={"hp": pump}),
            thermal=SimpleNamespace(
                zones={"living": living},
                measurement_max_age_seconds=300,
                presence_max_age_seconds=180,
                absence_delay_seconds=900,
            ),
            presence=th.PresenceCommonSettings.model_validate(
                {"provider": "PresenceHistory", "zones": {"home": {"measurement_key": "present"}}}
            ),
            general=SimpleNamespace(timezone="Europe/Berlin"),
        )

        class History:
            async def get_samples(
                self, key: str, begin: DateTime, end: DateTime
            ) -> list[th.MeasurementSample]:
                values = {
                    "target": target,
                    "room": 20.8,
                    "outside": 4.0,
                    "power": 1200.0,
                    "heat": 3200.0,
                }
                dates = (now.subtract(minutes=i) for i in range(840, -1, -5))
                return [
                    th.MeasurementSample(date_time=t, key=key, value=values[key])
                    for t in dates
                    if begin <= t < end
                ]

        class Weather(_Prediction):
            def provider_by_id(self, name: str) -> "Weather":
                return self

            async def forecast_zone(
                self, area: str, *, starts: list[DateTime], **kwargs: Any
            ) -> list[th.PresenceEstimate]:
                return [
                    th.PresenceEstimate(
                        date_time=t,
                        source=row[0],
                        probability=row[1],
                        history_is_provisional=row[2],
                    )
                    for t, row in zip(starts, estimates, strict=True)
                ]

        weather = Weather(
            {"weather_temp_air": [4.0] * 48, "weather_relative_humidity": [63.0] * 48}, grid
        )
        block = SimpleNamespace(start=now.add(seconds=3000), end=grid.start.add(hours=3))
        captured: dict[str, Any] = {}
        original = th.build_thermal_device

        def build(*args: Any, **kwargs: Any) -> Any:
            for name, value in kwargs.items():
                if name == "comfort_bands":
                    captured[name] = [
                        [
                            float(v.min_temperature_c),
                            float(v.target_temperature_c),
                            float(v.max_temperature_c),
                        ]
                        for v in value
                    ]
                elif name in ("electrical", "defrost"):
                    captured[name] = value.model_dump(mode="json")
                elif hasattr(value, "tolist"):
                    captured[name] = value.tolist()
                else:
                    captured[name] = value
            return original(*args, **kwargs)

        with (
            patch.object(coreabc, "get_config", lambda: config),
            patch.object(coreabc, "get_prediction", lambda: weather),
            patch.object(coreabc, "get_measurement", History),
            patch.object(th, "build_thermal_device", build),
        ):
            info = asyncio.run(th.ThermalResolver(grid, {"hp": [block]})._device(pump))
        captured["presence_probability"] = list(info.presence_probability or ())
        captured["presence_comfort_weight"] = (
            info.presence_comfort_weight.tolist()
            if info.presence_comfort_weight is not None
            else None
        )
        return captured


def record() -> list[Case]:
    """Exercise mixed and wholly reported-away hours, warm coasting and the room target bounds."""
    with dtu._bundled_zone_data(), dtu._frozen_clock():
        case = Case(
            "optimization/comfort/device",
            device,
            "Every build_thermal_device keyword, with validated zone and pump and measured histories.",
        )
        profile = get_heat_pump_preset("aira_6").model_dump(mode="json")
        profile["heat_pump_type"] = "brine_to_water"
        source = {
            "device_id": "hp",
            "enabled": True,
            "kind": "heat_pump",
            "zone_ids": ["living"],
            "heat_pump": {
                "custom_profile": profile,
                "delivery_temperature_c": 35.0,
                "source_temperature_c": 5.0,
                "electrical": {
                    "standby_power_w": 5.0,
                    "running_auxiliary_power_w": 20.0,
                    "startup_energy_wh": 30.0,
                    "extras_are_outside_cop": True,
                },
            },
            "min_electric_power_w": 400,
            "max_electric_power_w": 3000,
            "electric_power_measurement_key": "power",
            "thermal_power_measurement_key": "heat",
            "comfort_penalty_eur_per_kh": 1.5,
        }
        estimates: list[list[Any]] = [
            ["reported_absence", 0.0, False]
            if i in (0, 3, 4, 5, 6)
            else ["history", 0.25 if i % 4 else 0.375, 7 <= i <= 10]
            for i in range(95)
        ]
        for label, target, coast in (
            ("shift", 22.5, False),
            ("warm", 22.5, True),
            ("high", 24.5, False),
            ("low", 13.5, False),
        ):
            zone = {
                "zone_id": "living",
                "enabled": True,
                "model_reference": "calibrated",
                "model_parameters": {
                    "room_loss_per_hour": 0.12,
                    "room_mass_exchange_per_hour": 0.6,
                    "mass_capacity_ratio": 4.0,
                    "heat_gain_kelvin_per_kwh": 1.8,
                },
                "comfort": {
                    "min_temperature_c": 20.0,
                    "target_temperature_c": 21.0,
                    "max_temperature_c": 23.0,
                },
                "unoccupied_comfort": {
                    "min_temperature_c": 17.0,
                    "target_temperature_c": 17.5,
                    "max_temperature_c": 18.0,
                },
                "room_temperature_measurement_key": "room",
                "outdoor_temperature_measurement_key": "outside",
                "presence_area_id": "home",
                "target_measurement_key": "target",
                "allow_warm_coasting": coast,
                "state_history_hours": 48,
                "minimum_state_history_hours": 12,
            }
            case.call(label, CTX, START, json.dumps(source), json.dumps(zone), target, estimates)
        return [case]
