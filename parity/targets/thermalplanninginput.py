"""Record complete thermal devices built from the validated scenario models."""

from typing import Any

import numpy as np

from akkudoktoreos.devices.heatpump import (
    HeatPumpDefrostSettings,
    HeatPumpElectricalSettings,
    HeatPumpProfile,
)
from akkudoktoreos.devices.models.thermal import ThermalParams
from akkudoktoreos.thermal import planninginput
from akkudoktoreos.thermal.thermalmodels import ThermalComfortBand
from parity.case import Case
from parity.targets import thermalscenarios as ts
from parity.targets.thermaldistribution import _building, _distribution, _settings


def build_thermal_device(
    building: dict[str, Any],
    distribution: dict[str, Any],
    profile: dict[str, Any],
    bands: list[dict[str, Any]],
    options: dict[str, Any],
) -> ThermalParams:
    """Pass the validated models and per-slot series to the reference builder."""
    args = options.copy()
    if "electrical" in args:
        args["electrical"] = HeatPumpElectricalSettings.model_validate(args["electrical"])
    if "defrost" in args:
        args["defrost"] = HeatPumpDefrostSettings.model_validate(args["defrost"])
    if "under_weight" in args:
        args["under_weight"] = np.asarray(args["under_weight"], dtype=float)
    return planninginput.build_thermal_device(
        _building(building),
        _distribution(distribution),
        HeatPumpProfile.model_validate(profile),
        comfort_bands=[ThermalComfortBand.model_validate(b) for b in bands],
        **args,
    )


def _devices() -> Case:
    case = Case(
        "thermalplanninginput/build_thermal_device",
        build_thermal_device,
        "Direct and air devices with map ratings, paired points, defrost, electric limits and refusals.",
    )
    building = {"class": "ThermalBuildingRC2Parameters", **ts.BUILDING.model_dump(mode="json")}
    air = ts.AIR.model_dump(mode="json")
    rating = ts.MAP_PROFILE.model_dump(mode="json")
    paired = ts.POINTS_PROFILE.model_dump(mode="json")
    extras = ts.ELECTRICAL.model_dump(mode="json")
    frost = {"mode": "frost_physics", "allow_unknown_cop_basis": True}
    variants = _settings()

    def call(
        label: str,
        *,
        dist: dict[str, Any] | None = None,
        profile: dict[str, Any] | None = None,
        slots: int = 4,
        band_count: int | None = None,
        **kwargs: Any,
    ) -> None:
        chosen = variants["direct"] if dist is None else dist
        args = {
            "outdoor_c": ts.outdoor_forecast(20261216, slots, 0, 4).tolist() if slots else [],
            "initial_temperature_c": [20.77, 19.37] + ([22.13] if chosen["kind"] == "air" else []),
            "delivery_temperature_c": 20.0,
            **kwargs,
        }
        bands = ts.comfort_bands(slots if band_count is None else band_count)
        case.call(
            label,
            building,
            chosen,
            profile or rating,
            [b.model_dump(mode="json") for b in bands],
            args,
        )

    call("default device", slots=1)
    call("hourly direct over two days", slots=48, slot_seconds=3600.0, electrical=extras)
    call(
        "air with shortened first slot",
        dist=air,
        slots=12,
        first_slot_fraction=0.4,
        electrical=extras,
    )
    call(
        "air with changing fans",
        dist=variants["air fixed"],
        fan_levels=["high", "cop", "low", "high"],
        first_slot_fraction=0.25,
    )
    call("rated at part load", assumed_thermal_load_fraction=0.31742)
    call("zero minimum modulation", profile={**rating, "thermal_min_points": []})
    call(
        "one operating point",
        profile={**rating, "thermal_min_points": rating["thermal_max_points"]},
    )
    call("paired interpolation", profile=paired, outdoor_c=[-10.0, -2.712, 0.0, 8.0])
    call(
        "paired exact only",
        profile={**paired, "operating_point_interpolation": "exact"},
        outdoor_c=[-10.0, -1.0, 0.0, 3.0],
    )
    call(
        "outside operating range",
        profile={**paired, "minimum_operating_outdoor_temperature_c": 0.0},
        outdoor_c=[-4.0, 0.0, 1.0, 3.0],
    )
    call("no protection", protection_min_c=None)
    call(
        "protection capped against band",
        slots=6,
        protection_min_c=[-2.0, 30.0, 19.0, 18.5, 20.5, 24.0],
        comfort_shortfall_c=21.5,
        reference_room_c=20.33,
    )
    call(
        "delivery series",
        delivery_temperature_c=[20.0] * 4,
        blocked=[False, True, False, True],
        initial_running=True,
    )
    call("negative reference heat", outdoor_c=[20.0] * 4, reference_room_c=19.0)
    call(
        "room targets per slot over three days",
        slots=72,
        slot_seconds=3600.0,
        reference_room_c=(20.0 + 1.37 * np.sin(np.arange(72) / 7.0)).tolist(),
    )
    call(
        "room targets per slot of an odd window",
        slots=12,
        slot_seconds=17280.0,
        reference_room_c=[19.13, 20.71, 21.0, 18.5, 17.93, 22.4] * 2,
    )
    call("short room targets", reference_room_c=[20.0, 21.0])
    call("last day window rounds ties to even", slots=8, slot_seconds=19200.0)
    call("clamped rating", outdoor_c=[-25.0, 2.0, 7.0, 22.0], allow_clamped_rating=True)
    call("unsupported second slot", outdoor_c=[1.0, -28.0, 2.0, 3.0])
    call(
        "paired without point at a blocked slot",
        profile=paired,
        outdoor_c=[0.0, -40.0, 0.0, 0.0],
        blocked=[False, True, False, False],
    )
    call(
        "paired without point",
        profile=paired,
        outdoor_c=[0.0, 0.0, -40.25, 0.0],
        blocked=[False, True, False, False],
    )
    call(
        "paired without point of an exact profile",
        profile={**paired, "operating_point_interpolation": "exact"},
        outdoor_c=[0.0, -1.0, 0.0, 3.0],
    )
    call(
        "paired without point at this delivery",
        profile=paired,
        outdoor_c=[0.0] * 4,
        delivery_temperature_c=[20.0, 20.0, 20.0, 71.25],
    )
    call(
        "paired source without point",
        profile={**paired, "heat_pump_type": "water_to_water"},
        outdoor_c=[0.0] * 4,
        source_temperature_c=[0.0, 0.0, 99.96, 0.0],
    )
    call("paired with short blocked", profile=paired, outdoor_c=[0.0] * 4, blocked=[False])
    call(
        "unsupported source",
        profile={**rating, "heat_pump_type": "water_to_water"},
        source_temperature_c=[0.0, 2.0, 77.77, 0.0],
    )
    for limit in (0.0, 499.99, 500.0, 500.00000001, 800.0, 1000.0, 1000.01, 1700.0, 4000.0):
        call(
            f"paired compressor limit {limit}",
            profile=paired,
            slots=1,
            outdoor_c=[0.0],
            max_electric_power_w=limit,
        )
    call(
        "fixed costs before compressor",
        dist=air,
        profile=paired,
        outdoor_c=[0.0] * 4,
        electrical=extras,
        max_electric_power_w=555.0,
    )
    call("fixed cut at 720 W", electrical=extras, max_electric_power_w=720.0)
    call("map all blocked", max_electric_power_w=1.0)
    humidity = [79.0, 85.0, 98.5, 100.0]
    temps = [-1.0, 0.0, 2.5, 5.0]
    for name, pump in (("fixed", rating), ("paired", paired)):

        def correction(label: str, **options: Any) -> None:
            args = {
                "profile": pump,
                "defrost": frost,
                "outdoor_c": temps,
                "relative_humidity": humidity,
                **options,
            }
            call(f"{name} {label}", **args)

        correction("frost")
        correction("explicit energy", defrost={**frost, "frost_energy_per_defrost_kwh": 0.41})
        correction("cut with frost", max_electric_power_w=980.5, electrical=extras)
        correction("blocked with frost", max_electric_power_w=40.0)
        correction("missing humidity", relative_humidity=None)
        correction("already in COP", profile={**pump, "cop_includes_defrost": True})
        correction("unknown COP basis", defrost={"mode": "frost_physics"})
        correction("heuristic", defrost={"mode": "html_heuristic"})
        correction("humidity outside range", relative_humidity=[100.5] * 4)
    rng = np.random.default_rng(20261217)
    call(
        "frost air scenario",
        dist=air,
        profile=paired,
        slots=12,
        first_slot_fraction=0.4,
        electrical=extras,
        blocked=(rng.random(12) < 0.15).tolist(),
        relative_humidity=rng.uniform(75, 100, 12).tolist(),
        defrost=frost,
        max_electric_power_w=1400.0,
        initial_running=True,
        under_weight=rng.uniform(0.2, 3, (12, 3)).tolist(),
        name="frost",
    )
    water = {**rating, "heat_pump_type": "water_to_water"}
    call("water source", profile=water, source_temperature_c=[1.1, 2.2, 3.3, 4.4])
    call("water missing source", profile=water)
    call("brine with frost", profile={**rating, "heat_pump_type": "brine_to_water"}, defrost=frost)
    call("air needs air delivery", dist=air, profile=water)
    call("water distribution", dist=variants["water"])
    call("buffer distribution", dist=variants["water flow buffer"])
    call("empty horizon", slots=0)
    call("too few bands", band_count=3)
    call("missing delivery", delivery_temperature_c=None)
    call("short delivery", delivery_temperature_c=[20.0])
    call("short protection", protection_min_c=[16.0, 17.0])
    call("short initial state", dist=air, initial_temperature_c=[21.0, 20.0])
    call("empty fraction", first_slot_fraction=0.0)
    call("fraction above one", first_slot_fraction=1.01)
    call("bad duration", slot_seconds=-1.0)
    call("zero duration", slot_seconds=0.0)
    call("unknown fan", dist=air, fan_levels=["mid", "absent", "mid", "mid"])
    call("fan with direct", fan_levels=["mid"] * 4)
    call("short fans", dist=air, fan_levels=["mid"])
    call("short humidity", relative_humidity=[90.0])
    call("short source", source_temperature_c=[3.0])
    call("short blocked", blocked=[False])
    call("wrong weights", under_weight=[[1.0, 1.0]] * 4)
    call("negative limit", max_electric_power_w=-1.0)
    call("negative assumed load", assumed_thermal_load_fraction=-0.5)
    for count in (16, 17):
        points = [
            {
                **paired["operating_points"][0],
                "outdoor_temperature_c": 0.0,
                "thermal_power_w": float(i * 200),
                "electric_power_w": float(i * 100),
                "point_id": f"point{i}",
            }
            for i in range(1, count + 1)
        ]
        call(f"{count} points", profile={**paired, "operating_points": points}, outdoor_c=[0.0] * 4)
    return case


def record() -> list[Case]:
    """Record the builder, electric cut and steady-state solve."""
    steady = Case(
        "thermalplanninginput/steady_reference",
        planninginput.steady_reference,
        "Steady temperatures and heat, including singular dynamics.",
    )
    for n in (2, 3):
        a = np.eye(n) * 0.75
        for room in (10.0, 20.0, 24.5):
            steady.call(
                f"{n} states room {room}",
                a,
                np.arange(1, n + 1) * 0.0007,
                np.full(n, 0.25),
                20.0,
                room,
            )
    steady.call("singular", np.eye(2), np.zeros(2), np.ones(2), 3.0, 21.0)
    cut = Case(
        "thermalplanninginput/within_electric_limit",
        planninginput._within_electric_limit,
        "First point above the limit, interpolation and tolerances.",
    )
    for limit in (0.0, 99.9999999995, 100.0, 100.00000001, 155.5, 200.0, 290.0, 300.0):
        cut.call(f"limit {limit}", [350.0, 700.0, 1000.0], [100.0, 200.0, 300.0], limit)
    cut.call("empty", [], [], 0.0)
    return [_devices(), steady, cut]
