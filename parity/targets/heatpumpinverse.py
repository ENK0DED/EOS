"""Golden cases of ``infer_thermal_power_from_electric`` of the heat pump.

``rust/crates/eos-heatpump`` replays the inverse of ``akkudoktoreos.devices.heatpump``: the
heat of an electrical snapshot after the declared extras, by the fixed COP of a COP profile
or by inverting the operating points of the slice. Profiles and settings are passed in the
tagged form of ``parity/pydanticcodec.py``; the weather record is a validated
``WeatherDataRecord`` of its outdoor air temperature. A result is the list of the field
values of the estimate, or the raise.
"""

from typing import Any

import numpy as np

from akkudoktoreos.devices import heatpump as hp
from akkudoktoreos.prediction.weatherabc import WeatherDataRecord
from parity.case import Case
from parity.pydanticcodec import encode
from parity.targets.heatpumpfunctions import _fields, _model, _outcome, _validated
from parity.targets.heatpumpmaps import MAP, _grid, capacity, cop, operating
from parity.targets.heatpumpmodels import nan

SEED = 20261216
SWEEP = 600
INF = float("inf")


def _weather(temp_air: Any) -> WeatherDataRecord:
    """Return a validated weather record of the outdoor air temperature."""
    return WeatherDataRecord(weather_temp_air=temp_air)


def infer_thermal_power_from_electric(
    profile: Any,
    temp_air: Any,
    delivery_temperature_c: float,
    electric_power_w: float,
    electrical: Any,
    source_temperature_c: float | None,
) -> Any:
    """Return the fields of the estimate of one snapshot."""
    return _fields(
        hp.infer_thermal_power_from_electric(
            _model(profile),
            _weather(temp_air),
            delivery_temperature_c,
            electric_power_w,
            _model(electrical),
            source_temperature_c=source_temperature_c,
        )
    )


def infer_thermal_power_from_electric_sweep(
    profile: Any,
    temps_air: list[float],
    deliveries_c: list[float],
    electric_powers_w: list[float],
    electrical: Any,
) -> list[Any]:
    """Return the outcome of the inverse of each snapshot."""
    model, settings = _model(profile), _model(electrical)
    return [
        _outcome(
            lambda: hp.infer_thermal_power_from_electric(
                model, _weather(temp), delivery, electric, settings
            )
        )
        for temp, delivery, electric in zip(temps_air, deliveries_c, electric_powers_w, strict=True)
    ]


SETTINGS: dict[str, dict[str, Any]] = {
    "defaults": {},
    "extras": {"standby_power_w": 10.0, "running_auxiliary_power_w": 25.0, "extras_are_outside_cop": True},
    "warm-up": {"startup_warmup_seconds": 120.0, "extras_are_outside_cop": True},
    "warm-up zero": {"startup_warmup_seconds": 0.0, "startup_energy_wh": 0.0, "extras_are_outside_cop": True},
    "warm-up zero only": {"startup_warmup_seconds": 0.0, "extras_are_outside_cop": True},
    "standby only": {"standby_power_w": 10.0, "extras_are_outside_cop": True},
    "auxiliary only": {"running_auxiliary_power_w": 25.0, "extras_are_outside_cop": True},
}  # fmt: skip


def _inverse_case() -> Case:
    """Return the single calls of ``infer_thermal_power_from_electric``."""
    case = Case(
        "heatpump/inverse/infer_thermal_power_from_electric",
        infer_thermal_power_from_electric,
        "The inverse at the edges: not finite and negative inputs, startup, the standby band, "
        "the auxiliary boundary and its tolerance, COP profiles in and out of support, "
        "operating slices (exact points, segments, plateaus, ambiguity, the tolerance at the "
        "ends) and constructed points.",
    )
    settings = {
        label: _validated(hp.HeatPumpElectricalSettings, data) for label, data in SETTINGS.items()
    }
    cop_profile = _validated(hp.HeatPumpProfile, MAP)
    preset = encode(hp.get_heat_pump_preset("vaillant_75"))
    grid = _validated(hp.HeatPumpProfile, _grid("exact"))
    linear = _validated(hp.HeatPumpProfile, _grid("linear_common_heat"))
    water = _validated(hp.HeatPumpProfile, {**_grid("exact"), "heat_pump_type": "water_to_water"})
    first_electric = (
        hp.HeatPumpProfile.model_validate(_grid("exact")).operating_points[0].electric_power_w
    )
    plateau = {
        **_grid("exact"),
        "operating_points": [
            operating(0.0, 35.0, 1000.0, 300.0, "a", ("x",)),
            operating(0.0, 35.0, 2000.0, 500.0, "b"),
            operating(0.0, 35.0, 3000.0, 500.0, "c"),
            operating(0.0, 35.0, 4000.0, 900.0, "d", ("y",)),
        ],
    }
    plateau_profile = _validated(hp.HeatPumpProfile, plateau)
    near = {**plateau, "operating_points": [operating(0.0, 35.0, 1000.0, 300.0, "a"), operating(0.0, 35.0, 2000.0, 300.000000005, "b")]}  # fmt: skip
    spread = {**plateau, "operating_points": [operating(0.0, 35.0, 1000.0, 300.0, "a"), operating(0.0, 35.0, 1000.001, 300.000000012, "b")]}  # fmt: skip
    single = {**plateau, "operating_points": [operating(0.0, 35.0, 1000.0, 300.0, "a", ("one",))]}
    calls: list[tuple[str, Any, Any, float, float, Any, Any]] = [
        ("electric nan", cop_profile, 2.0, 35.0, nan(), settings["defaults"], None),
        ("electric inf", cop_profile, 2.0, 35.0, INF, settings["defaults"], None),
        ("electric negative", cop_profile, 2.0, 35.0, -1e-300, settings["defaults"], None),
        ("electric -0.0", cop_profile, 2.0, 35.0, -0.0, settings["defaults"], None),
        ("electric zero", cop_profile, 2.0, 35.0, 0.0, settings["defaults"], None),
        ("delivery nan", cop_profile, 2.0, nan(), 500.0, settings["defaults"], None),
        ("electric nan and delivery nan", cop_profile, 2.0, nan(), nan(), settings["defaults"], None),
        ("no outdoor", cop_profile, None, 35.0, 500.0, settings["defaults"], None),
        ("source given", cop_profile, None, 35.0, 500.0, settings["defaults"], 2.0),
        ("water without source", water, 0.0, 35.0, 500.0, settings["defaults"], None),
        ("water with source", water, None, 35.0, first_electric, settings["defaults"], -7.0),
        ("startup modelled", cop_profile, 2.0, 35.0, 500.0, settings["warm-up"], None),
        ("startup warm-up zero only", cop_profile, 2.0, 35.0, 500.0, settings["warm-up zero only"], None),
        ("startup zero", cop_profile, 2.0, 35.0, 500.0, settings["warm-up zero"], None),
        ("standby band", cop_profile, 2.0, 35.0, 10.0, settings["extras"], None),
        ("standby band tolerance", cop_profile, 2.0, 35.0, 10.00000001, settings["extras"], None),
        ("above standby band", cop_profile, 2.0, 35.0, 10.0000001, settings["extras"], None),
        ("below auxiliary", cop_profile, 2.0, 35.0, 30.0, settings["extras"], None),
        ("at auxiliary", cop_profile, 2.0, 35.0, 35.0, settings["extras"], None),
        ("auxiliary tolerance", cop_profile, 2.0, 35.0, 34.999999995, settings["extras"], None),
        ("auxiliary only, tolerance", cop_profile, 2.0, 35.0, 24.999999995, settings["auxiliary only"], None),
        ("standby only", cop_profile, 2.0, 35.0, 1000.0, settings["standby only"], None),
        ("cop profile", cop_profile, 2.0, 35.0, 1000.0, settings["extras"], None),
        ("cop profile defaults", cop_profile, 2.0, 35.0, 1000.0, settings["defaults"], None),
        ("cop profile outside map", cop_profile, -10.0, 35.0, 1000.0, settings["defaults"], None),
        ("cop profile above max", cop_profile, 2.0, 35.0, 5000.0, settings["defaults"], None),
        ("cop profile below min", cop_profile, 2.0, 35.0, 100.0, settings["defaults"], None),
        ("preset", preset, 7.0, 35.0, 800.0, settings["defaults"], None),
        ("preset unsupported", preset, 7.0, 40.0, 800.0, settings["defaults"], None),
        ("operating no slice", grid, 0.0, 35.0, 500.0, settings["defaults"], None),
        ("operating first point", grid, -7.0, 35.0, first_electric, settings["defaults"], None),
        ("operating below support", grid, -7.0, 35.0, first_electric - 1e-7, settings["defaults"], None),
        ("operating tolerance at the start", grid, -7.0, 35.0, first_electric - 5e-9, settings["defaults"], None),
        ("operating between", grid, 2.0, 45.0, 700.0, settings["defaults"], None),
        ("operating above support", grid, 2.0, 45.0, 1e5, settings["defaults"], None),
        ("operating with extras", grid, 7.0, 55.0, 900.0, settings["extras"], None),
        ("interpolated slice", linear, 4.5, 50.0, 800.0, settings["defaults"], None),
        ("plateau", plateau_profile, 0.0, 35.0, 500.0, settings["defaults"], None),
        ("plateau inside", plateau_profile, 0.0, 35.0, 400.0, settings["defaults"], None),
        ("after plateau", plateau_profile, 0.0, 35.0, 700.0, settings["defaults"], None),
        ("near plateau", _validated(hp.HeatPumpProfile, near), 0.0, 35.0, 300.0, settings["defaults"], None),
        ("near the first point", plateau_profile, 0.0, 35.0, 300.000000005, settings["defaults"], None),
        ("spread candidates", _validated(hp.HeatPumpProfile, spread), 0.0, 35.0, 300.000000005, settings["defaults"], None),
        ("single point", _validated(hp.HeatPumpProfile, single), 0.0, 35.0, 300.0, settings["defaults"], None),
        ("single point within tolerance", _validated(hp.HeatPumpProfile, single), 0.0, 35.0, 300.000000005, settings["defaults"], None),
        ("single point off", _validated(hp.HeatPumpProfile, single), 0.0, 35.0, 301.0, settings["defaults"], None),
    ]  # fmt: skip
    construct = hp.HeatPumpOperatingPoint.model_construct
    base = hp.HeatPumpProfile.model_validate(plateau)

    def point(heat: float, electric: float, name: str) -> Any:
        return construct(
            outdoor_temperature_c=0.0, delivery_temperature_c=35.0, thermal_power_w=heat,
            electric_power_w=electric, point_id=name, source="s", quality_flags=(name,),
        )  # fmt: skip

    constructed: list[tuple[str, tuple, float]] = [
        ("ambiguous", (point(1000.0, 300.0, "a"), point(2000.0, 600.0, "b"), point(3000.0, 400.0, "c"), point(4000.0, 700.0, "d")), 500.0),
        ("decreasing", (point(1000.0, 600.0, "a"), point(2000.0, 300.0, "b")), 450.0),
        ("nan electric", (point(1000.0, nan(), "a"), point(2000.0, 600.0, "b")), 450.0),
        ("nan heat", (point(nan(), 300.0, "a"), point(2000.0, 600.0, "b")), 450.0),
        ("negative heat", (point(-1000.0, 300.0, "a"), point(-500.0, 600.0, "b")), 450.0),
        ("equal points", (point(1000.0, 300.0, "a"), point(1000.0, 300.0, "b")), 300.0),
    ]  # fmt: skip
    for label, points, electric in constructed:
        data = encode(base.model_copy(update={"operating_points": points}))
        calls.append(
            (f"constructed {label}", data, 0.0, 35.0, electric, settings["defaults"], None)
        )

    def sink_point(sink: float) -> Any:
        return construct(
            outdoor_temperature_c=0.0, delivery_temperature_c=sink, thermal_power_w=1.0,
            electric_power_w=300.0, point_id="p", source="s", quality_flags=(),
        )  # fmt: skip

    linear_model = hp.HeatPumpProfile.model_validate(_grid("linear_common_heat"))
    nan_sink = encode(
        linear_model.model_copy(update={"operating_points": (sink_point(nan()), sink_point(45.0))})
    )
    # Empty in every order of the set {NaN, 45}.
    calls.append(("constructed nan sink", nan_sink, 5.0, 40.0, 300.0, settings["defaults"], None))

    def table_point(outdoor: float, sink: float) -> Any:
        return construct(
            outdoor_temperature_c=outdoor, delivery_temperature_c=sink, thermal_power_w=1.0,
            electric_power_w=300.0, point_id="p", source="s", quality_flags=(),
        )  # fmt: skip

    # Determined in Python by the set table, which the port does not model (it refuses).
    tables = [
        ("sinks 32, 33, nan", (table_point(5.0, 32.0), table_point(5.0, 33.0), table_point(5.0, nan())), 32.5),
        ("sources 0, nan", (table_point(0.0, 35.0), table_point(nan(), 35.0)), 35.0),
        ("eight sinks", tuple(table_point(5.0, 30.0 + sink) for sink in range(7)) + (table_point(5.0, nan()),), 40.5),
    ]  # fmt: skip
    for label, points, delivery in tables:
        data = encode(linear_model.model_copy(update={"operating_points": points}))
        calls.append(
            (f"set table: {label}", data, 5.0, delivery, 300.0, settings["defaults"], None)
        )
    # COP 2 and 1000/2000 W at (0, 35): the heat may pass each bound by 1e-5 W.
    fixed = _validated(
        hp.HeatPumpProfile,
        {
            **MAP,
            "cop_points": [cop(0.0, 35.0, 2.0)],
            "thermal_min_points": [capacity(0.0, 35.0, 1000.0)],
            "thermal_max_points": [capacity(0.0, 35.0, 2000.0)],
        },
    )
    for bound in (1000.0 - 1e-5, 2000.0 + 1e-5):
        electric = bound / 2
        for value in (
            float(np.nextafter(electric, 0.0)),
            electric,
            float(np.nextafter(electric, INF)),
        ):
            calls.append(
                (f"fixed cop at {value!r}", fixed, 0.0, 35.0, value, settings["defaults"], None)
            )
    for value in (499.9999975, 1000.0000025):
        calls.append(
            (f"fixed cop at {value!r}", fixed, 0.0, 35.0, value, settings["defaults"], None)
        )
    # The cutoffs of the operating-point inverse at tiny powers (heat, electric).
    cutoffs = [
        ("endpoint within tolerance", [(1e-5, 1e-8), (1.0, 4e-8)], 2e-8),
        ("plateau at the tolerance", [(1e-5, 1e-8), (2e-5, 2e-8)], 1.5e-8),
        ("heat spread at 1e-5", [(1e-5, 1e-8), (2e-5, 2.5e-8)], 1.75e-8),
    ]
    for label, pairs, value in cutoffs:
        tiny = {
            **plateau,
            "operating_points": [
                operating(0.0, 35.0, heat, electric, f"p{index}")
                for index, (heat, electric) in enumerate(pairs)
            ],
        }
        calls.append(
            (
                label,
                _validated(hp.HeatPumpProfile, tiny),
                0.0,
                35.0,
                value,
                settings["defaults"],
                None,
            )
        )
    nan_standby = encode(hp.HeatPumpElectricalSettings.model_construct(standby_power_w=nan(), extras_are_outside_cop=True))  # fmt: skip
    calls.append(("constructed nan standby", cop_profile, 2.0, 35.0, 500.0, nan_standby, None))
    for label, *args in calls:
        case.call(label, *args)
    return case


def _inverse_sweep_case() -> Case:
    """Return the sweeps of ``infer_thermal_power_from_electric``."""
    case = Case(
        "heatpump/inverse/infer_thermal_power_from_electric_sweep",
        infer_thermal_power_from_electric_sweep,
        "The inverse of seeded random snapshots on the exact grid, the interpolating grid, "
        "the COP map and a preset, with and without declared extras.",
    )
    rng = np.random.default_rng(SEED)
    profiles = [
        ("exact grid", _validated(hp.HeatPumpProfile, _grid("exact")), [-7.0, 2.0, 7.0], [35.0, 45.0, 55.0]),
        ("interpolating grid", _validated(hp.HeatPumpProfile, _grid("linear_common_heat")), None, None),
        ("cop map", _validated(hp.HeatPumpProfile, MAP), None, None),
        ("preset", encode(hp.get_heat_pump_preset("lambda_10L")), None, None),
    ]  # fmt: skip
    for label, profile, sources, sinks in profiles:
        for settings_label in ("defaults", "extras"):
            if sources is None or sinks is None:
                temps = [float(x) for x in rng.uniform(-8.0, 8.0, SWEEP)]
                deliveries = [float(x) for x in rng.choice([35.0, 40.0, 45.0, 50.0, 55.0], SWEEP)]
            else:
                temps = [float(x) for x in rng.choice(sources, SWEEP)]
                deliveries = [float(x) for x in rng.choice(sinks, SWEEP)]
            electric = [float(x) for x in rng.uniform(-5.0, 3000.0, SWEEP)]
            case.sweep(
                f"{label}, {settings_label}",
                ("temps_air", "deliveries_c", "electric_powers_w"),
                profile,
                temps,
                deliveries,
                electric,
                _validated(hp.HeatPumpElectricalSettings, SETTINGS[settings_label]),
            )
    return case


def record() -> list[Case]:
    """Record the cases of the inverse."""
    return [_inverse_case(), _inverse_sweep_case()]
