"""Resolve devices on the packaged profiles, a fixed grid and local measurement histories."""

import asyncio
import json
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

from akkudoktoreos.core import coreabc
from akkudoktoreos.core.emplan import FRBCStorageStatus
from akkudoktoreos.devices.devices import DevicesCommonSettings, ResourceKey, ResourceRegistry
from akkudoktoreos.devices.heatpump import HeatPumpElectricalSettings
from akkudoktoreos.devices.profile import profilestore
from akkudoktoreos.optimization import planner as pl
from akkudoktoreos.optimization.request import request as rq
from akkudoktoreos.optimization.request import thermal as th
from akkudoktoreos.optimization.request.devices import DeviceResolver
from akkudoktoreos.optimization.request.grid import build_time_grid
from akkudoktoreos.optimization.request.thermal import ThermalResolver
from parity.case import Case
from parity.targets import datetimeutil as dtu
from parity.targets import optimizationplanner as op
from parity.targets import optimizationrequest as oq
from parity.targets.optimizationplanner import BERLIN, CTX
from parity.targets.searchsearch import _scripted, _StepClock

START = dtu._dt((2026, 9, 16, 10, 0, 0), BERLIN)


def _grid(start: Any) -> Any:
    first = dtu.decode(start)
    return build_time_grid(
        interval_seconds=3600,
        horizon_hours=24,
        tail_horizon_hours=0,
        prediction_hours=48,
        start=first,
        observation=first.add(seconds=1200),
    )


def resolve(
    ctx: dict[str, Any],
    start: Any,
    document: str,
    history: dict[str, Any],
    soc: dict[str, float],
    plug: dict[str, list[bool]],
    charge: int | None,
    deadline: int | None,
) -> Any:
    """Resolve the actual device models with missing operating point readings."""
    with dtu._context(ctx):
        grid = _grid(start)
        config = SimpleNamespace(
            devices=DevicesCommonSettings.model_validate_json(document),
            package_root_path=Path(profilestore.__file__).parents[2],
            general=SimpleNamespace(data_folder_path=Path(profilestore.__file__).parent / "absent"),
        )
        for vehicle in (config.devices.electric_vehicles or {}).values():
            for field, offset in (
                ("charge_start_datetime", charge),
                ("min_soc_deadline_datetime", deadline),
            ):
                if offset is not None:
                    object.__setattr__(vehicle, field, grid.start.add(seconds=offset))

        class Store:
            async def key_to_value(self, **kwargs: Any) -> None:
                return None

            async def key_to_lists(
                self, key: str, start_datetime: Any, end_datetime: Any, **kwargs: Any
            ) -> Any:
                dates, values = [], []
                for seconds, v in history[key]:
                    date = grid.observation.add(seconds=seconds)
                    if start_datetime.timestamp() <= date.timestamp() < end_datetime.timestamp():
                        dates.append(date)
                        values.append(
                            grid.observation.timestamp() + v
                            if key.endswith("run_started_at") and v
                            else v
                        )
                return dates, values

        with (
            patch.object(coreabc, "get_config", lambda: config),
            patch.object(profilestore, "get_config", lambda: config),
            patch.object(coreabc, "get_measurement", Store),
        ):
            resolver = DeviceResolver(grid, soc, plug, 600, import_price_per_wh=[0.0003] * 24)
            d = asyncio.run(resolver.resolve())
        return {
            "ids": [d.battery_ids, d.vehicle_ids, d.inverter_ids, d.appliance_ids],
            "storage": [
                [
                    float(s.capacity_wh),
                    float(s.initial_soc_pct),
                    float(s.min_soc_pct),
                    float(s.max_soc_pct),
                    s.full_charge_hold_slots,
                    None if s.available is None else list(s.available),
                    None if s.discharge_floor_pct is None else list(s.discharge_floor_pct),
                ]
                for s in d.batteries + d.vehicles
            ],
            "vehicles": [
                None
                if t is None
                else [t.target_soc_pct, t.deadline_slot, list(map(list, t.value_steps))]
                for t in d.vehicle_targets
            ],
            "full": [
                None if x is None else [x.target_soc_pct, x.deadline_slot, x.hold_slots]
                for x in d.full_charge_targets
            ],
            "reserve": [None if r is None else list(r.required_percent) for r in d.reserve_targets],
            "inverters": [[i.battery_index, float(i.max_power_w)] for i in d.inverters],
            "rates": list(d.charge_rates),
            "appliances": [
                [
                    list(map(float, p.model.run_energy_wh)),
                    list(map(float, p.model.pinned_load)),
                    [list(map(int, r.allowed_starts)) for r in p.runs],
                ]
                for p in d.appliance_inputs
            ],
            "warnings": [w.model_dump(mode="json") for w in d.warnings],
        }


def thermal(
    ctx: dict[str, Any],
    start: Any,
    blocks: dict[str, list[list[int]]],
    rows: list[list[Any]],
    allow: bool,
) -> Any:
    """Overlap, quarter-hour presence aggregation and the three shortfall prices."""
    with dtu._context(ctx):
        grid = _grid(start)
        hp: Any = SimpleNamespace(
            device_id="hp",
            enabled=True,
            comfort_penalty_eur_per_kh=0.1,
            shortfall_price_first_eur_per_kh=0.03,
            shortfall_price_second_eur_per_kh=0.2,
        )
        config = SimpleNamespace(
            devices=SimpleNamespace(heat_sources={"hp": hp}),
            presence=SimpleNamespace(allow_provisional_setback=allow),
        )
        periods = {
            k: [
                SimpleNamespace(start=grid.start.add(seconds=a), end=grid.start.add(seconds=b))
                for a, b in v
            ]
            for k, v in blocks.items()
        }
        estimates: list[Any] = [
            SimpleNamespace(source=s, probability=p, history_is_provisional=h) for s, p, h in rows
        ]
        with patch.object(coreabc, "get_config", lambda: config):
            resolver = ThermalResolver(grid, periods)
            mask = resolver._blocked("hp")
            raw, effective, away = resolver._slot_presence(estimates, 1)
            return [
                None if mask is None else mask.tolist(),
                list(raw),
                effective.tolist(),
                away.tolist(),
                resolver._under_weight(effective, hp).tolist(),
            ]


def registry(ctx: dict[str, Any], keep: bool, size: int) -> Any:
    """Resource history, including the zero-length Python slice and disabled history."""
    with dtu._context(ctx):
        registry: Any = ResourceRegistry.model_construct(
            keep_history=keep, history_size=size, latest={}, history={}
        )
        key = ResourceKey(resource_id="bat")
        other = ResourceKey(resource_id="bat", actuator_id="a")
        for value in (1.0, 2.0, 3.0):
            registry.update_status(key, FRBCStorageStatus(present_fill_level=value))
        return [
            registry.status_exists(other),
            registry.status_latest(key).present_fill_level,
            [s.present_fill_level for _, s in registry.status_history(key)],
        ]


def save(ctx: dict[str, Any], populated: bool) -> str:
    """Serialize as ResourceRegistry.save does before writing the cache file."""
    with dtu._context(ctx):
        registry: Any = ResourceRegistry.model_construct(
            keep_history=True, history_size=100, latest={}, history={}
        )
        if populated:
            registry.update_status(
                ResourceKey(resource_id="bat"), FRBCStorageStatus(present_fill_level=2.0)
            )
        return registry.model_dump_json(indent=4)


def example(ctx: dict[str, Any], start: Any, document: str, request: str) -> Any:
    """Resolve and plan a complete example on the package's device profiles."""
    with dtu._context(ctx), op._counted_uuids(), _scripted(_StepClock(*op.CLOCK), []):
        grid = _grid(start)
        config = oq._config(oq.settings_desc(), grid)
        config.optimization.horizon_hours = 24
        config.devices = DevicesCommonSettings.model_validate_json(document)
        config.package_root_path = Path(profilestore.__file__).parents[2]
        config.general = SimpleNamespace(
            data_folder_path=Path(profilestore.__file__).parent / "absent"
        )
        ems = SimpleNamespace(start_datetime=grid.start, observation_datetime=grid.observation)

        class Store:
            async def key_to_value(self, **kwargs: Any) -> None:
                return None

            async def key_to_lists(self, key: str, **kwargs: Any) -> Any:
                raise KeyError(key)

        with (
            patch.object(coreabc, "get_config", lambda: config),
            patch.object(profilestore, "get_config", lambda: config),
            patch.object(coreabc, "get_measurement", Store),
            patch.object(coreabc, "get_prediction", SimpleNamespace),
            patch.object(rq, "get_ems", lambda: ems),
        ):
            inputs = rq.EnergyManagementRunRequest.model_validate_json(request)
            task = asyncio.run(inputs.resolve())
            result = oq._task_value(task)
            result["outcome"] = op._outcome(pl.run_planning(task, None, [], 1800))
            return result


def _examples() -> Case:
    """Take the device groups from the stripped test config and the two manual examples."""
    root = Path(__file__).resolve().parents[2]
    stripped = json.loads((root / "tests/testdata/eos_config_stripped.json").read_text())["devices"]
    manual = (root / "docs/akkudoktoreos/optimauto.md").read_text()
    devices = {}
    for heading in ("Battery", "Electric vehicle"):
        section = manual.split(f"#### {heading} simulation configuration", 1)[1]
        devices.update(json.loads(section.split("```json", 1)[1].split("```", 1)[0])["devices"])
    devices["inverters"] = stripped["inverters"]
    cases = Case(
        "optimization/devices/example",
        example,
        "Example devices to problem, plan, solution and EMS instructions.",
    )
    for label, groups in (("stripped", stripped), ("manual with linked inverter", devices)):
        request = {
            "soc": {"battery1": 47.0, next(iter(groups["electric_vehicles"])): 30.0},
            "forecasts": {
                "pv_forecast_wh": [max(0, 4000 - 800 * abs(i % 24 - 13)) for i in range(48)],
                "total_load": [530.0, 700.0, 480.0, 360.0] * 12,
                "electricity_price_per_wh": [0.0003, 0.0004, 0.00017, 0.00023] * 12,
                "feed_in_tariff_per_wh": [0.00007] * 48,
            },
        }
        cases.call(label, CTX, START, json.dumps(groups), json.dumps(request))
    return cases


def heat_input(ctx: dict[str, Any], start: Any, profile: str, mode: str) -> Any:
    """Capture the thermal model builder's inputs after the real state estimation."""
    with dtu._context(ctx):
        grid = _grid(start)
        now = grid.observation
        model = th.ThermalBuildingRC2Parameters(
            room_loss_per_hour=0.12,
            room_mass_exchange_per_hour=0.6,
            mass_capacity_ratio=4.0,
            heat_gain_kelvin_per_kwh=1.8,
        )
        comfort = th.ThermalComfortBand(
            min_temperature_c=20, target_temperature_c=21, max_temperature_c=23
        )
        zone = SimpleNamespace(
            zone_id="living",
            enabled=True,
            model_parameters=model,
            comfort=comfort,
            distribution=None,
            state_history_hours=48,
            minimum_state_history_hours=12,
            state_room_observation_window_seconds=None,
            room_temperature_measurement_key="room",
            outdoor_temperature_measurement_key="outside",
            target_measurement_key=None,
            absence_minimum_temperature_c=None,
            presence_area_id=None,
        )
        hp = SimpleNamespace(
            resolve_profile=lambda: th.HeatPumpProfile.model_validate_json(profile),
            electrical=HeatPumpElectricalSettings(
                standby_power_w=5,
                running_auxiliary_power_w=20,
                startup_energy_wh=30,
                extras_are_outside_cop=True,
            ),
            delivery_temperature_c=20.0,
            heating_curve=None,
            defrost=None,
        )
        source = SimpleNamespace(
            device_id="hp",
            kind="heat_pump",
            enabled=True,
            heat_pump=hp,
            zone_ids=["living"],
            min_electric_power_w=400.0,
            max_electric_power_w=3000.0,
            electric_power_measurement_key="power",
            thermal_power_measurement_key=None if mode == "infer" else "heat",
            thermal_power_idle_electric_threshold_w=20.0,
            idle_power_tolerance_w=0.0,
            comfort_penalty_eur_per_kh=0.1,
            protection_penalty_eur_per_kh=1.0,
        )
        config = SimpleNamespace(
            devices=SimpleNamespace(heat_sources={"hp": source}),
            thermal=SimpleNamespace(zones={"living": zone}, measurement_max_age_seconds=300),
        )

        class History:
            async def get_samples(self, key: str, begin: Any, end: Any) -> Any:
                rows = []
                for minute in range(840, -1, -1):
                    stamp = now.subtract(minutes=minute)
                    values = {
                        "room": 20.8,
                        "outside": 4.0,
                        "heat": 3200.0,
                        "power": 1200.0 if minute < 100 else 5.0,
                    }
                    if mode == "sensor" and key == "heat" and minute == 0:
                        values[key] = -9000.0
                    if begin <= stamp < end and not (
                        mode == "stale" and key == "room" and minute < 6
                    ):
                        rows.append(
                            th.MeasurementSample(date_time=stamp, key=key, value=values[key])
                        )
                return rows

        captured: dict[str, Any] = {}

        def build(*args: Any, **kwargs: Any) -> Any:
            for name in ("initial_temperature_c", "delivery_temperature_c", "outdoor_c"):
                captured[name] = kwargs[name].tolist()
            captured["running"] = bool(kwargs["initial_running"])
            return th_build(*args, **kwargs)

        th_build = th.build_thermal_device
        weather = oq._Prediction({"weather_temp_air": [4.0] * 48}, grid)
        with (
            patch.object(coreabc, "get_config", lambda: config),
            patch.object(coreabc, "get_prediction", lambda: weather),
            patch.object(coreabc, "get_measurement", History),
            patch.object(th, "build_thermal_device", build),
        ):
            _, warnings = asyncio.run(ThermalResolver(grid).resolve_available())
        captured["warnings"] = [w.model_dump(mode="json") for w in warnings]
        return captured


def _heat_inputs() -> Case:
    """Air-to-air performance map and two-node building of test_searchscenarios."""
    profile = {
        "profile_id": "scenario_air_to_air",
        "heat_pump_type": "air_to_air",
        "cop_points": [
            {"outdoor_temperature_c": t, "delivery_temperature_c": 20.0, "cop": c}
            for t, c in [(-20, 2.0), (-7, 2.6), (2, 3.3), (7, 4.0), (20, 5.0)]
        ],
        "thermal_max_points": [
            {"outdoor_temperature_c": t, "delivery_temperature_c": 20.0, "thermal_power_w": q}
            for t, q in [(-20, 4000), (-7, 5000), (2, 5800), (7, 6300), (20, 7000)]
        ],
        "thermal_min_points": [
            {"outdoor_temperature_c": t, "delivery_temperature_c": 20.0, "thermal_power_w": 1200.0}
            for t in (-20, 20)
        ],
        "provenance": {
            "source": "scenario",
            "quality": "user_supplied",
            "electric_power_basis": "total_system",
        },
    }
    cases = Case(
        "optimization/devices/heat_input",
        heat_input,
        "Measured and inferred heat, stale samples and an impossible defrost.",
    )
    for mode in ("measured", "infer", "sensor", "stale"):
        cases.call(mode, CTX, START, json.dumps(profile), mode)
    return cases


def record() -> list[Case]:
    """Record representative configurations and refusals."""
    with dtu._bundled_zone_data(), dtu._frozen_clock():
        devices = Case(
            "optimization/devices/resolve",
            resolve,
            "Configured devices, links, SoC, full charges, reserve, EV plug-in times, appliance history and refusals.",
        )
        inv = {"inv": {"battery_id": "bat", "profile_adjustment": {"nominal_power_w": 8000}}}
        bat: dict[str, Any] = {
            "profile_adjustment": {"nominal_capacity_wh": 8000, "max_charge_power_w": 5000},
            "min_soc_percentage": 10,
        }
        base = {"inverters": inv, "batteries": {"bat": bat}}
        ev = {
            "profile_adjustment": {"nominal_capacity_wh": 60000, "max_charge_power_w": 7000},
            "min_soc_percentage": 80,
        }

        def call(
            label: str,
            config: Any = base,
            *,
            history: Any = None,
            soc: Any = None,
            plug: Any = None,
            charge: int | None = None,
            deadline: int | None = None,
        ) -> None:
            devices.call(
                label,
                ctx=CTX,
                start=START,
                document=json.dumps(config),
                history=history or {},
                soc=soc or {},
                plug=plug or {},
                charge=charge,
                deadline=deadline,
            )

        call("no channel")
        call("explicit", soc={"bat": 25.0})
        for label, samples in (
            ("none", []),
            ("stale", [[-601, 0.6]]),
            ("invalid", [[0, 1.1]]),
            ("nan", [[0, float("nan")]]),
            ("fresh", [[-600, 0.6], [-20, None], [1, 0.7]]),
            ("same time", [[0, 0.2], [0, 0.3]]),
        ):
            call(label, history={"bat-soc-factor": samples})
        call("unknown", soc={"other": 40.0})
        call("unknown plug", plug={"other": []})
        call("max", {**base, "max_batteries": 0})
        call("no inverter", {})
        call("unknown link", {"inverters": inv})
        call("no battery", {"inverters": {"pv": {}}})
        call("unlinked", {**base, "inverters": {"pv": {}}})
        call("double", {**base, "inverters": {**inv, "two": inv["inv"]}})
        call("duplicate", {**base, "electric_vehicles": {"bat": ev}})
        for label, fields in (
            ("reserve", {"reserve_soc_percentage": 40}),
            (
                "empty reserve windows",
                {"reserve_soc_percentage": 30, "reserve_soc_time_windows": {"windows": []}},
            ),
            ("full", {"full_charge_allow_grid": True}),
            (
                "hold",
                {
                    "full_charge_allow_grid": True,
                    "full_charge_completion": "measurement",
                    "full_charge_hold_hours": 2.5,
                },
            ),
        ):
            call(
                label,
                {
                    **base,
                    "batteries": {
                        "bat": {
                            **bat,
                            **fields,
                            "profile_adjustment": {
                                **bat["profile_adjustment"],
                                "full_charge_interval_days": 7.0,
                            },
                        }
                    },
                },
                history={
                    "bat-soc-factor": [[-604800, 0.1], [-300, 1.0 if label == "hold" else 0.3]]
                },
            )
        for label, charge, deadline, duration, window in (
            ("away", None, None, None, [False] * 24),
            ("short mask", None, None, None, [True]),
            ("late", 3601, 7201, None, None),
            ("past", None, -60, None, None),
            ("before start", 7201, 7100, None, None),
            ("duration", None, None, 0.4, None),
            ("both", None, 7201, 5.0, None),
        ):
            call(
                label,
                {
                    **base,
                    "electric_vehicles": {
                        "ev": {
                            **ev,
                            "min_soc_max_duration_h": duration,
                            "soc_value_steps": [[90, 0.2]],
                        }
                    },
                },
                charge=charge,
                deadline=deadline,
                plug={} if window is None else {"ev": window},
            )
        for label, cycles, gap, history in (
            ("washer", 1, 0, {}),
            ("running", 1, 0, {"washer.run_started_at": [[-60, -1800]]}),
            ("finished", 1, 0, {"washer.cycles_completed": [[-1, 1.0]]}),
            ("invalid count", 1, 0, {"washer.cycles_completed": [[0, -1.0]]}),
            ("reduced", 3, 14, {}),
            ("strict", 9, 0, {}),
        ):
            call(
                label,
                {
                    **base,
                    "home_appliances": {
                        "washer": {
                            "consumption_wh": 1500,
                            "duration_h": 2,
                            "num_cycles": cycles,
                            "min_cycle_gap_h": gap,
                        }
                    },
                },
                history=history,
            )
        heat = Case(
            "optimization/devices/thermal",
            thermal,
            "Partial blocks, touching intervals, disabled IDs, absence, unknown and provisional presence.",
        )
        rows = (
            [["history", 0.4, True], ["history", 0.2, False], ["manual_away", 0.7, False]]
            + [["reported_absence", 0.0, False]] * 4
            + [["unknown", None, False], ["reported_return", 0.0, False], ["history", 0.34, False]]
        )
        for label, blocks in (
            ("none", {}),
            ("partial", {"hp": [[-1, 1], [3600, 7200], [10801, 16000]]}),
            ("unknown", {"other": []}),
        ):
            heat.call(label, CTX, START, blocks, rows, label == "partial")
        statuses = Case(
            "optimization/devices/registry",
            registry,
            "Latest and history of a storage resource, with and without a history limit.",
        )
        for n in (0, 1, 2, 100, -1):
            statuses.call(str(n), CTX, True, n)
        statuses.call("disabled", CTX, False, 100)
        files = Case(
            "optimization/devices/save", save, "Empty and populated registry cache values."
        )
        files.call("empty", CTX, False)
        files.call("populated", CTX, True)
        return [devices, heat, statuses, files, _examples(), _heat_inputs()]
