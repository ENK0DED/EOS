"""Golden cases of the performance maps of the heat pump.

``rust/crates/eos-heatpump`` replays ``evaluate_heat_pump`` and
``get_heat_pump_operating_points`` of ``akkudoktoreos.devices.heatpump``, and with them
``_linear``, ``_map_value`` and ``_source_temperature``. Profiles are catalog presets,
profiles built here and ``model_construct``ed ones (NaN coordinates and values, a COP of 0,
no maximum points), in the tagged form of ``parity/pydanticcodec.py``. The weather record
is a validated ``WeatherDataRecord`` of the three values the module reads.

Inputs whose answer depends on object addresses (a NaN in a ``set`` together with numbers,
whose place in ``sorted`` follows its hash) are not recorded; the Rust tests check that the
port refuses them. Every NaN is an object of its own.

Each result is the list of the field values of the result model (of each point), or the
raise.
"""

from typing import Any

import numpy as np

from akkudoktoreos.devices import heatpump as hp
from akkudoktoreos.prediction.weatherabc import WeatherDataRecord
from parity.case import Case
from parity.pydanticcodec import encode
from parity.targets.heatpumpfunctions import _constructed, _fields, _model, _outcome, _validated
from parity.targets.heatpumpmodels import PROVENANCE, nan

SEED = 20261215
SWEEP = 500
INF = float("inf")


def _weather(temp_air: Any, dew_point: Any, humidity: Any) -> WeatherDataRecord:
    """Return a validated weather record of the three values the module reads."""
    return WeatherDataRecord(
        weather_temp_air=temp_air, weather_dew_point=dew_point, weather_relative_humidity=humidity
    )


# --------------------------------------------------------------------------------------
# Recorded functions
# --------------------------------------------------------------------------------------


def evaluate_heat_pump(
    profile: Any,
    temp_air: Any,
    dew_point: Any,
    humidity: Any,
    delivery_temperature_c: float,
    thermal_load_w: float | None,
    defrost: Any,
    source_temperature_c: float | None,
) -> Any:
    """Return the fields of the rating of one evaluation."""
    return _fields(
        hp.evaluate_heat_pump(
            _model(profile),
            _weather(temp_air, dew_point, humidity),
            delivery_temperature_c,
            thermal_load_w,
            None if defrost is None else _model(defrost),
            source_temperature_c=source_temperature_c,
        )
    )


def evaluate_heat_pump_sweep(
    profile: Any,
    temps_air: list[Any],
    dew_points: list[Any],
    humidities: list[Any],
    deliveries_c: list[float],
    thermal_loads_w: list[Any],
    defrost: Any,
) -> list[Any]:
    """Return the outcome of the evaluation of each weather, delivery and load."""
    model = _model(profile)
    settings = None if defrost is None else _model(defrost)
    return [
        _outcome(
            lambda: hp.evaluate_heat_pump(
                model, _weather(temp, dew, humidity), delivery, load, settings
            )
        )
        for temp, dew, humidity, delivery, load in zip(
            temps_air, dew_points, humidities, deliveries_c, thermal_loads_w, strict=True
        )
    ]


def get_heat_pump_operating_points(
    profile: Any, temp_air: Any, delivery_temperature_c: float, source_temperature_c: Any
) -> list[Any]:
    """Return the fields of each operating point of the slice."""
    points = hp.get_heat_pump_operating_points(
        _model(profile),
        _weather(temp_air, None, None),
        delivery_temperature_c,
        source_temperature_c=source_temperature_c,
    )
    return [_fields(point) for point in points]


def get_heat_pump_operating_points_sweep(
    profile: Any, temps_air: list[Any], deliveries_c: list[float]
) -> list[Any]:
    """Return the outcome of the operating points of each outdoor and delivery temperature."""
    model = _model(profile)

    def points(temp: Any, delivery: float) -> Any:
        try:
            found = hp.get_heat_pump_operating_points(model, _weather(temp, None, None), delivery)
        except Exception as error:  # noqa: BLE001 - every exception is an observation
            return ["raised", type(error).__name__, str(error)]
        return [_fields(point) for point in found]

    return [points(temp, delivery) for temp, delivery in zip(temps_air, deliveries_c, strict=True)]


# --------------------------------------------------------------------------------------
# Profiles
# --------------------------------------------------------------------------------------


def cop(outdoor: float, delivery: float, value: float) -> dict[str, float]:
    """Return a COP point."""
    return {"outdoor_temperature_c": outdoor, "delivery_temperature_c": delivery, "cop": value}


def capacity(outdoor: float, delivery: float, power: float) -> dict[str, float]:
    """Return a capacity point."""
    return {
        "outdoor_temperature_c": outdoor,
        "delivery_temperature_c": delivery,
        "thermal_power_w": power,
    }


def operating(
    outdoor: float, delivery: float, heat: float, electric: float, name: str, flags: tuple = ()
) -> dict[str, Any]:
    """Return an operating point."""
    return {
        "outdoor_temperature_c": outdoor,
        "delivery_temperature_c": delivery,
        "thermal_power_w": heat,
        "electric_power_w": electric,
        "point_id": name,
        "source": "datasheet",
        "quality_flags": flags,
    }


MAP: dict[str, Any] = {
    "profile_id": "map",
    "heat_pump_type": "air_to_water",
    "cop_points": [
        cop(-7.0, 35.0, 2.6),
        cop(2.0, 35.0, 3.4),
        cop(7.0, 35.0, 4.5),
        cop(-7.0, 55.0, 1.9),
        cop(7.0, 55.0, 2.9),
        cop(12.0, 45.0, 4.0),
    ],
    "thermal_max_points": [capacity(-7.0, 35.0, 6000.0), capacity(7.0, 35.0, 8000.0)],
    "thermal_min_points": [capacity(-7.0, 35.0, 1500.0), capacity(7.0, 35.0, 1800.0)],
    "cop_includes_defrost": False,
    "provenance": {**PROVENANCE, "electric_power_basis": "compressor_only"},
}


def _grid(interpolation: str) -> dict[str, Any]:
    """Return an operating-point profile on a grid of sinks, sources and loads."""
    points = []
    for sink in (35.0, 45.0, 55.0):
        for source in (-7.0, 2.0, 7.0):
            base = 1000.0 + 50.0 * source - 20.0 * (sink - 35.0)
            for step, factor in enumerate((1.0, 2.0, 3.5)):
                heat = base * factor
                electric = heat / (3.0 + 0.05 * source - 0.03 * (sink - 35.0)) + 10.0 * step
                flags = (f"sink:{sink:g}",) if step == 0 else ()
                points.append(
                    operating(source, sink, heat, electric, f"{sink:g}/{source:g}/{step}", flags)
                )
    return {
        "profile_id": "grid",
        "heat_pump_type": "air_to_water",
        "operating_points": points,
        "thermal_max_points": [capacity(0.0, 45.0, 9000.0)],
        "operating_point_interpolation": interpolation,
        "cop_includes_defrost": True,
        "provenance": PROVENANCE,
    }  # fmt: skip


def _evaluate_case() -> Case:
    """Return the single calls of ``evaluate_heat_pump``."""
    case = Case(
        "heatpump/maps/evaluate_heat_pump",
        evaluate_heat_pump,
        "evaluate_heat_pump at the edges: source temperature, non-air sources, the map "
        "interpolation and clamping, the operating range, dew point and humidity, both "
        "defrost modes, and constructed profiles (NaN coordinates, a COP of 0, no maxima).",
    )
    profile = _validated(hp.HeatPumpProfile, MAP)
    preset = encode(hp.get_heat_pump_preset("vaillant_75"))
    air = encode(hp.get_heat_pump_preset("panasonic_vz12ske"))
    water = _validated(hp.HeatPumpProfile, {**MAP, "heat_pump_type": "water_to_water"})
    html = _validated(hp.HeatPumpDefrostSettings, {"mode": "html_heuristic"})
    html_unknown = _validated(
        hp.HeatPumpDefrostSettings, {"mode": "html_heuristic", "allow_unknown_cop_basis": True}
    )
    frost = _validated(hp.HeatPumpDefrostSettings, {"mode": "frost_physics"})
    frost_energy = _validated(
        hp.HeatPumpDefrostSettings,
        {
            "mode": "frost_physics",
            "frost_energy_per_defrost_kwh": 0.3,
            "allow_unknown_cop_basis": True,
        },
    )
    off = _validated(hp.HeatPumpDefrostSettings, {"mode": "off"})
    calls: list[tuple[str, Any, Any, Any, Any, Any, Any, Any, Any]] = [
        ("plain", profile, 2.0, None, None, 35.0, None, None, None),
        ("preset", preset, -3.0, None, None, 40.0, 3000.0, None, None),
        ("air to air", air, 5.0, None, None, 20.0, 2000.0, None, None),
        ("exact level, between outdoors", profile, 0.0, None, None, 35.0, None, None, None),
        ("between levels", profile, 0.0, None, None, 45.0, None, None, None),
        ("between levels at -0.0", profile, -0.0, None, None, 50.0, None, None, None),
        ("below levels", profile, 2.0, None, None, 30.0, None, None, None),
        ("above levels", profile, 2.0, None, None, 60.0, None, None, None),
        ("outdoor below map", profile, -20.0, None, None, 35.0, None, None, None),
        ("outdoor above map", profile, 30.0, None, None, 35.0, None, None, None),
        ("outdoor at the map end", profile, 7.0, None, None, 35.0, None, None, None),
        ("one-point level", profile, 12.0, None, None, 45.0, None, None, None),
        ("one-point level elsewhere", profile, -1.0, None, None, 45.0, None, None, None),
        ("no outdoor", profile, None, None, None, 35.0, None, None, None),
        ("outdoor nan", profile, nan(), None, None, 35.0, None, None, None),
        ("outdoor inf", profile, INF, None, None, 35.0, None, None, None),
        ("outdoor int", profile, 3, None, None, 35.0, None, None, None),
        ("source given", profile, None, None, None, 35.0, None, None, 4.0),
        ("source given over weather", profile, 0.0, None, None, 35.0, None, None, 4.0),
        ("source nan", profile, 0.0, None, None, 35.0, None, None, nan()),
        ("water without source", water, 2.0, None, None, 35.0, None, None, None),
        ("water with source", water, 2.0, 1.0, 90.0, 35.0, 3000.0, None, 9.0),
        ("water with defrost", water, 2.0, None, None, 35.0, None, html, 9.0),
        ("water with defrost off", water, 2.0, None, None, 35.0, None, off, 9.0),
        ("delivery nan", profile, 2.0, None, None, nan(), None, None, None),
        ("delivery -inf", profile, 2.0, None, None, -INF, None, None, None),
        ("load nan", profile, 2.0, None, None, 35.0, nan(), None, None),
        ("load negative", profile, 2.0, None, None, 35.0, -1e-300, None, None),
        ("load -0.0", profile, 2.0, None, None, 35.0, -0.0, None, None),
        ("dew point", profile, 2.0, 1.0, None, 35.0, None, None, None),
        ("dew point too high", profile, 2.0, 2.5000000001, None, 35.0, None, None, None),
        ("dew point at the limit", profile, 2.0, 2.5, None, 35.0, None, None, None),
        ("dew point nan", profile, 2.0, nan(), 50.0, 35.0, None, None, None),
        ("dew point with humidity nan", profile, 2.0, 1.0, nan(), 35.0, None, None, None),
        ("dew point with humidity 150", profile, 2.0, 1.0, 150.0, 35.0, None, None, None),
        ("humidity", profile, 2.0, None, 80.0, 35.0, None, None, None),
        ("humidity zero", profile, 2.0, None, 0.0, 35.0, None, None, None),
        ("humidity -0.0", profile, 2.0, None, -0.0, 35.0, None, None, None),
        ("humidity 150", profile, 2.0, None, 150.0, 35.0, None, None, None),
        ("humidity negative", profile, 2.0, None, -5.0, 35.0, None, None, None),
        ("humidity inf", profile, 2.0, None, INF, 35.0, None, None, None),
        ("html penalty", profile, 0.0, None, 95.0, 35.0, 6900.0, html, None),
        ("html no penalty, dry", profile, 0.0, None, 70.0, 35.0, 6900.0, html, None),
        ("html humidity 88", profile, 0.0, None, 88.0, 35.0, 6900.0, html, None),
        ("html humidity above 88", profile, 0.0, None, 88.00000000000001, 35.0, 6900.0, html, None),
        ("html at -4", profile, -4.0, None, 99.0, 35.0, 6900.0, html, None),
        ("html below -4", profile, -4.000000000000001, None, 99.0, 35.0, 6900.0, html, None),
        ("html at 3", profile, 3.0, None, 99.0, 35.0, 1e9, html, None),
        ("html no penalty, warm", profile, 4.0, None, 95.0, 35.0, 6900.0, html, None),
        ("html no penalty, low load", profile, 0.0, None, 95.0, 35.0, 1900.0, html, None),
        ("html missing load", profile, 0.0, None, 95.0, 35.0, None, html, None),
        ("html missing humidity", profile, 0.0, -1.0, None, 35.0, 5000.0, html, None),
        ("html load above max", profile, 0.0, None, 95.0, 35.0, 1e9, html, None),
        ("html preset unknown basis", preset, 0.0, None, 95.0, 35.0, 3000.0, html, None),
        ("html preset allowed", preset, 0.0, None, 95.0, 35.0, 3000.0, html_unknown, None),
        ("html no minimum", air, 0.0, None, 95.0, 20.0, 3000.0, html_unknown, None),
        ("frost", profile, 0.0, None, 90.0, 35.0, 4000.0, frost, None),
        ("frost energy", preset, -3.0, None, 85.0, 35.0, 4000.0, frost_energy, None),
        ("frost warm", profile, 10.0, None, 90.0, 35.0, 4000.0, frost, None),
        ("frost dry", profile, 0.0, None, 30.0, 35.0, 4000.0, frost, None),
        ("frost no load", profile, 0.0, None, 90.0, 35.0, None, frost, None),
        ("frost zero load", profile, 0.0, None, 90.0, 35.0, 0.0, frost, None),
        ("frost tiny load, warm", profile, 10.0, None, 90.0, 35.0, 5e-324, frost, None),
        ("frost tiny load", profile, 0.0, None, 90.0, 35.0, 5e-324, frost, None),
        ("frost no humidity", profile, 0.0, -2.0, None, 35.0, 4000.0, frost, None),
        ("frost unknown basis", preset, 0.0, None, 90.0, 35.0, 4000.0, frost, None),
        ("frost dew point and humidity", profile, 0.0, -1.0, 90.0, 35.0, 4000.0, frost, None),
        ("operating range below", _validated(hp.HeatPumpProfile, {**MAP, "minimum_operating_outdoor_temperature_c": 5.0}), 2.0, None, None, 35.0, None, None, None),
        ("operating range above", _validated(hp.HeatPumpProfile, {**MAP, "maximum_operating_outdoor_temperature_c": -0.0}), 2.0, None, None, 35.0, None, None, None),
        ("operating range at the end", _validated(hp.HeatPumpProfile, {**MAP, "maximum_operating_outdoor_temperature_c": 2.0}), 2.0, None, None, 35.0, None, None, None),
        ("operating only", _validated(hp.HeatPumpProfile, _grid("linear_common_heat")), 2.0, None, None, 35.0, None, None, None),
        (
            "interpolated minimum above maximum",
            _validated(hp.HeatPumpProfile, {**MAP, "thermal_min_points": [capacity(0.0, 35.0, 7500.0)]}),
            0.0, None, None, 35.0, None, None, None,
        ),
        (
            "maximum zero",
            _validated(hp.HeatPumpProfile, {**MAP, "thermal_max_points": [capacity(0.0, 35.0, 0.0)], "thermal_min_points": [capacity(0.0, 35.0, 0.0)]}),
            0.0, None, 95.0, 35.0, 0.0, html, None,
        ),
    ]  # fmt: skip
    point = hp.HeatPumpCOPPoint.model_construct
    max_point = hp.HeatPumpCapacityPoint.model_construct
    base = hp.HeatPumpProfile.model_validate(MAP)
    constructed: list[tuple[str, Any, float, float]] = [
        ("cop zero", (point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, cop=0.0),), 0.0, 35.0),
        ("cop nan", (point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, cop=nan()),), 0.0, 35.0),
        ("cop negative", (point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, cop=-2.0),), 0.0, 35.0),
        (
            "nan delivery level",
            (
                point(outdoor_temperature_c=0.0, delivery_temperature_c=nan(), cop=2.0),
                point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, cop=3.0),
                point(outdoor_temperature_c=0.0, delivery_temperature_c=nan(), cop=4.0),
            ),
            0.0, 40.0,
        ),
        (
            "nan delivery level first",
            (
                point(outdoor_temperature_c=0.0, delivery_temperature_c=nan(), cop=2.0),
                point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, cop=3.0),
            ),
            0.0, 30.0,
        ),
        (
            "nan outdoor",
            (
                point(outdoor_temperature_c=-5.0, delivery_temperature_c=35.0, cop=2.0),
                point(outdoor_temperature_c=nan(), delivery_temperature_c=35.0, cop=3.0),
                point(outdoor_temperature_c=5.0, delivery_temperature_c=35.0, cop=4.0),
            ),
            1.0, 35.0,
        ),
        (
            "equal outdoors reversed",
            (
                point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, cop=3.0),
                point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, cop=2.0),
                point(outdoor_temperature_c=5.0, delivery_temperature_c=35.0, cop=4.0),
            ),
            0.0,
            35.0,
        ),
        (
            "equal outdoors",
            (
                point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, cop=2.0),
                point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, cop=3.0),
                point(outdoor_temperature_c=5.0, delivery_temperature_c=35.0, cop=4.0),
            ),
            2.0, 35.0,
        ),
        (
            "zero levels",
            (
                point(outdoor_temperature_c=0.0, delivery_temperature_c=0.0, cop=2.0),
                point(outdoor_temperature_c=0.0, delivery_temperature_c=-0.0, cop=3.0),
                point(outdoor_temperature_c=0.0, delivery_temperature_c=10.0, cop=4.0),
            ),
            0.0, -0.0,
        ),
        ("huge map", (point(outdoor_temperature_c=-1e308, delivery_temperature_c=35.0, cop=2.0), point(outdoor_temperature_c=1.7e308, delivery_temperature_c=35.0, cop=4.0)), 0.0, 35.0),
    ]  # fmt: skip
    for label, cops, outdoor, delivery in constructed:
        data = encode(base.model_copy(update={"cop_points": cops}))
        calls.append(
            (f"constructed {label}", data, outdoor, None, None, delivery, None, None, None)
        )
    no_maxima = encode(base.model_copy(update={"thermal_max_points": ()}))
    calls.append(("constructed no maxima", no_maxima, 0.0, None, None, 35.0, None, None, None))
    nan_maximum = encode(
        base.model_copy(
            update={
                "thermal_max_points": (
                    max_point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, thermal_power_w=nan()),
                )
            }
        )
    )  # fmt: skip
    calls.append(("constructed nan maximum", nan_maximum, 0.0, None, None, 35.0, None, None, None))
    huge = encode(
        base.model_copy(
            update={
                "cop_points": (point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, cop=1e-300),),
                "thermal_max_points": (max_point(outdoor_temperature_c=0.0, delivery_temperature_c=35.0, thermal_power_w=1e300),),
                "thermal_min_points": (),
            }
        )
    )  # fmt: skip
    calls.append(("constructed electric overflow", huge, 0.0, None, None, 35.0, None, None, None))
    constructed_frost = _constructed(
        hp.HeatPumpDefrostSettings, mode="frost_physics", frost_energy_per_defrost_kwh=-1e10
    )
    calls.append(("constructed negative energy", profile, 0.0, None, 90.0, 35.0, 4000.0, constructed_frost, None))  # fmt: skip
    # COP 2 and 1000/2000 W at (0, 35); air and dew point 0 °C, 100 % humidity.
    single = {
        **MAP,
        "cop_points": [cop(0.0, 35.0, 2.0)],
        "thermal_min_points": [capacity(0.0, 35.0, 1000.0)],
        "thermal_max_points": [capacity(0.0, 35.0, 2000.0)],
    }
    in_cop = _validated(hp.HeatPumpProfile, {**single, "cop_includes_defrost": True})
    excluded = _validated(hp.HeatPumpProfile, single)
    zero = _validated(
        hp.HeatPumpProfile,
        {
            **single,
            "thermal_min_points": [capacity(0.0, 35.0, 0.0)],
            "thermal_max_points": [capacity(0.0, 35.0, 0.0)],
        },
    )
    calls += [
        # Defrost already in the COP is not counted again.
        ("html defrost in cop", in_cop, 0.0, 0.0, 100.0, 35.0, 1500.0, html, None),
        # A zero maximum gives frost physics no rate.
        ("frost maximum zero", zero, 0.0, 0.0, 100.0, 35.0, 1500.0, frost, None),
        # The penalty needs a load above 1.2 times the minimum (1200 W).
        *[
            (f"html load {load!r}", excluded, 0.0, 0.0, 100.0, 35.0, load, html, None)
            for load in (float(np.nextafter(1200.0, 0.0)), 1200.0, float(np.nextafter(1200.0, INF)))
        ],
    ]
    for label, *args in calls:
        case.call(label, *args)
    return case


def _evaluate_sweep_case() -> Case:
    """Return the sweeps of ``evaluate_heat_pump``."""
    case = Case(
        "heatpump/maps/evaluate_heat_pump_sweep",
        evaluate_heat_pump_sweep,
        "evaluate_heat_pump over seeded random weather (with and without dew point and "
        "humidity), deliveries and loads, for presets and both defrost modes.",
    )
    rng = np.random.default_rng(SEED)
    modes: list[tuple[str, Any]] = [
        ("off", None),
        ("html", _validated(hp.HeatPumpDefrostSettings, {"mode": "html_heuristic", "allow_unknown_cop_basis": True})),
        ("frost", _validated(hp.HeatPumpDefrostSettings, {"mode": "frost_physics", "allow_unknown_cop_basis": True})),
    ]  # fmt: skip
    profiles = [
        ("map", _validated(hp.HeatPumpProfile, MAP)),
        ("vaillant_75", encode(hp.get_heat_pump_preset("vaillant_75"))),
        ("pana_l7", encode(hp.get_heat_pump_preset("pana_l7"))),
        ("weishaupt_11", encode(hp.get_heat_pump_preset("weishaupt_11"))),
    ]
    for profile_label, profile in profiles:
        for mode_label, defrost in modes:
            temps: list[Any] = [float(x) for x in rng.uniform(-15.0, 15.0, SWEEP)]
            for index in rng.choice(SWEEP, size=SWEEP // 4, replace=False):
                temps[int(index)] = float(rng.choice([-7.0, 2.0, 7.0, -4.0, 3.0, 0.0, -0.0]))
            humidities: list[Any] = [float(x) for x in rng.uniform(40.0, 100.0, SWEEP)]
            dews: list[Any] = [None] * SWEEP
            loads: list[Any] = [float(x) for x in rng.uniform(0.0, 9000.0, SWEEP)]
            for index in range(SWEEP):
                draw = rng.random()
                if draw < 0.2:
                    humidities[index] = None
                elif draw < 0.35:
                    dews[index] = temps[index] - float(rng.uniform(-1.0, 8.0))
                if rng.random() < 0.1:
                    loads[index] = None
            deliveries = [float(x) for x in rng.choice([35.0, 45.0, 55.0, 30.0, 60.0, 40.0], SWEEP)]
            case.sweep(
                f"{profile_label}, {mode_label}",
                ("temps_air", "dew_points", "humidities", "deliveries_c", "thermal_loads_w"),
                profile, temps, dews, humidities, deliveries, loads, defrost,
            )  # fmt: skip
    return case


def _operating_case() -> Case:
    """Return the single calls of ``get_heat_pump_operating_points``."""
    case = Case(
        "heatpump/maps/get_heat_pump_operating_points",
        get_heat_pump_operating_points,
        "The operating points of a slice: exact slices, exact interpolation without a slice, "
        "linear interpolation between sinks and sources, the operating range, disjoint "
        "loads, and constructed points with NaN heat, or a NaN level among numbers, whose "
        "result is the same in every order of its sets.",
    )
    linear = _validated(hp.HeatPumpProfile, _grid("linear_common_heat"))
    exact = _validated(hp.HeatPumpProfile, _grid("exact"))
    air = encode(hp.get_heat_pump_preset("panasonic_vz12ske"))
    calls: list[tuple[str, Any, Any, float, Any]] = [
        ("exact slice", linear, 2.0, 45.0, None),
        ("exact slice at -0.0", _validated(hp.HeatPumpProfile, {**_grid("linear_common_heat"), "operating_points": [operating(0.0, 35.0, 1000.0, 300.0, "z")]}), -0.0, 35.0, None),
        ("exact profile without slice", exact, 0.0, 45.0, None),
        ("between sources", linear, 0.0, 45.0, None),
        ("between sinks", linear, 2.0, 40.0, None),
        ("between both", linear, 4.5, 50.0, None),
        ("at a grid corner", linear, -7.0, 55.0, None),
        ("source below", linear, -8.0, 45.0, None),
        ("source above", linear, 8.0, 45.0, None),
        ("sink below", linear, 2.0, 30.0, None),
        ("sink above", linear, 2.0, 60.0, None),
        ("source given", linear, None, 45.0, 1.0),
        ("no source", linear, None, 45.0, None),
        ("source nan", linear, 0.0, 45.0, nan()),
        ("delivery nan", linear, 0.0, nan(), None),
        ("preset exact", air, 7.0, 20.0, None),
        ("preset no slice", air, 3.0, 20.0, None),
        ("operating range", _validated(hp.HeatPumpProfile, {**_grid("linear_common_heat"), "minimum_operating_outdoor_temperature_c": 0.0}), -1.0, 45.0, None),
        ("water without source", _validated(hp.HeatPumpProfile, {**_grid("linear_common_heat"), "heat_pump_type": "brine_to_water"}), 0.0, 45.0, None),
        ("water with source", _validated(hp.HeatPumpProfile, {**_grid("linear_common_heat"), "heat_pump_type": "brine_to_water"}), 0.0, 45.0, 4.5),
    ]  # fmt: skip
    disjoint = {
        **_grid("linear_common_heat"),
        "operating_points": [
            operating(0.0, 35.0, 1000.0, 300.0, "a"),
            operating(0.0, 35.0, 2000.0, 600.0, "b"),
            operating(10.0, 35.0, 3000.0, 700.0, "c"),
            operating(10.0, 35.0, 4000.0, 900.0, "d"),
        ],
    }
    calls.append(("disjoint loads", _validated(hp.HeatPumpProfile, disjoint), 5.0, 35.0, None))
    touching = {
        **disjoint,
        "operating_points": [
            operating(0.0, 35.0, 1000.0, 300.0, "a", ("x",)),
            operating(0.0, 35.0, 3000.0, 600.0, "b", ("y", "x")),
            operating(10.0, 35.0, 3000.0, 700.0, "c"),
            operating(10.0, 35.0, 4000.0, 900.0, "d", ("a",)),
        ],
    }
    calls.append(("one common load", _validated(hp.HeatPumpProfile, touching), 5.0, 35.0, None))
    one = {**disjoint, "operating_points": [operating(0.0, 35.0, 1000.0, 300.0, "a"), operating(10.0, 35.0, 1000.0, 500.0, "b")]}  # fmt: skip
    calls.append(("single points", _validated(hp.HeatPumpProfile, one), 2.5, 35.0, None))
    zero_sinks = {**disjoint, "operating_points": [operating(0.0, 0.0, 1000.0, 300.0, "a"), operating(0.0, -0.0, 2000.0, 500.0, "b"), operating(0.0, 10.0, 1500.0, 400.0, "c")]}  # fmt: skip
    calls.append(("zero sinks", _validated(hp.HeatPumpProfile, zero_sinks), 0.0, 5.0, None))
    calls.append(
        ("zero sinks at -0.0", _validated(hp.HeatPumpProfile, zero_sinks), 1.0, -0.0, None)
    )
    construct = hp.HeatPumpOperatingPoint.model_construct
    grid = hp.HeatPumpProfile.model_validate(_grid("linear_common_heat"))

    def point(outdoor: float, sink: float, heat: float, electric: float) -> Any:
        return construct(
            outdoor_temperature_c=outdoor, delivery_temperature_c=sink, thermal_power_w=heat,
            electric_power_w=electric, point_id="p", source="s", quality_flags=(),
        )  # fmt: skip

    nan_cases: list[tuple[str, tuple, float, float]] = [
        ("one nan heat", (point(0.0, 35.0, nan(), 300.0),), 0.0, 35.0),
        ("one nan heat, interpolated", (point(0.0, 35.0, nan(), 300.0), point(10.0, 35.0, 500.0, 200.0)), 5.0, 35.0),
        ("one nan heat between sinks", (point(0.0, 35.0, nan(), 300.0), point(0.0, 45.0, 500.0, 200.0)), 0.0, 40.0),
        ("two nan heats", (point(0.0, 35.0, nan(), 300.0), point(0.0, 35.0, nan(), 400.0), point(10.0, 35.0, 1.0, 1.0)), 5.0, 35.0),
        ("one nan heat, two points elsewhere", (point(0.0, 35.0, nan(), 300.0), point(10.0, 35.0, 500.0, 200.0), point(10.0, 35.0, 600.0, 250.0)), 5.0, 35.0),
        ("zero loads", (point(0.0, 35.0, -0.0, 100.0), point(0.0, 35.0, 1000.0, 300.0), point(10.0, 35.0, 0.0, 150.0), point(10.0, 35.0, 1000.0, 350.0)), 5.0, 35.0),
        ("nan electric", (point(0.0, 35.0, 1000.0, nan()), point(10.0, 35.0, 1000.0, 200.0)), 5.0, 35.0),
        ("negative electric", (point(0.0, 35.0, 1000.0, -500.0), point(10.0, 35.0, 1000.0, 200.0)), 5.0, 35.0),
        ("infinite heat", (point(0.0, 35.0, INF, 300.0), point(10.0, 35.0, INF, 200.0)), 5.0, 35.0),
        ("all nan sinks", (point(0.0, nan(), 1000.0, 300.0), point(0.0, nan(), 1000.0, 200.0)), 5.0, 35.0),
        ("all nan sources", (point(nan(), 35.0, 1000.0, 300.0), point(nan(), 35.0, 1000.0, 200.0)), 5.0, 35.0),
        ("nan exact", (point(0.0, 35.0, nan(), 300.0), point(0.0, 35.0, 5.0, 300.0)), 0.0, 35.0),
        ("huge weights", (point(-1e308, 35.0, 1000.0, 300.0), point(1.7e308, 35.0, 1000.0, 200.0)), 5.0, 35.0),
        # A NaN level among numbers whose result is the same in every order of the set.
        ("nan sink, query below", (point(0.0, nan(), 1.0, 300.0), point(0.0, 45.0, 1.0, 300.0)), 5.0, 40.0),
        ("nan sink, query above", (point(0.0, 35.0, 1.0, 300.0), point(0.0, nan(), 1.0, 300.0)), 0.0, 40.0),
        # A later set (sources, loads) with a NaN whose orders all agree.
        ("nan load, both orders", (point(0.0, 35.0, 800.0, 300.0), point(0.0, 35.0, nan(), 300.0), point(10.0, 35.0, 800.0, 300.0)), 5.0, 35.0),
        ("nan source, both orders", (point(0.0, 35.0, 1.0, 300.0), point(nan(), 35.0, 1.0, 300.0), point(8.0, 45.0, 1.0, 300.0)), 5.0, 40.0),
        # Seven items, every order tried (161 sorted results, all empty).
        ("nan sink, seven items", tuple(point(5.0, 32.0 + sink, 1.0, 300.0) for sink in range(6)) + (point(5.0, nan(), 1.0, 300.0),), 5.0, 40.0),
        # Determined in Python by the set table, which the port does not model (it refuses).
        ("set table: sinks 32, 33, nan", (point(5.0, 32.0, 1.0, 300.0), point(5.0, 33.0, 1.0, 300.0), point(5.0, nan(), 1.0, 300.0)), 5.0, 32.5),
        ("set table: sources 0, nan", (point(0.0, 35.0, 1.0, 300.0), point(nan(), 35.0, 1.0, 300.0)), 5.0, 35.0),
        ("set table: eight sinks", tuple(point(5.0, 30.0 + sink, 1.0, 300.0) for sink in range(7)) + (point(5.0, nan(), 1.0, 300.0),), 5.0, 40.5),
    ]  # fmt: skip
    for label, points, outdoor, sink in nan_cases:
        data = encode(grid.model_copy(update={"operating_points": points}))
        calls.append((f"constructed {label}", data, outdoor, sink, None))
    for label, *args in calls:
        case.call(label, *args)
    return case


def _random_grid(rng: np.random.Generator) -> dict[str, Any]:
    """Return a random operating-point profile with linear interpolation."""
    sinks = sorted({float(x) for x in rng.choice([30.0, 35.0, 40.0, 45.0, 50.0, 55.0], 3)})
    sources = sorted({float(x) for x in rng.choice([-15.0, -7.0, -2.0, 2.0, 7.0, 12.0], 3)})
    points = []
    for sink in sinks:
        for source in sources:
            low, high = float(rng.uniform(500.0, 2500.0)), float(rng.uniform(5000.0, 9000.0))
            middle = rng.uniform(low, high, int(rng.integers(0, 3)))
            heats = sorted({round(low, 1), round(high, 1), *(float(round(x, 1)) for x in middle)})
            electric = float(rng.uniform(100.0, 400.0))
            for index, heat in enumerate(heats):
                electric += float(rng.uniform(0.0, 900.0))
                flags = (f"q{int(rng.integers(3))}",) if rng.random() < 0.3 else ()
                points.append(
                    operating(source, sink, heat, electric, f"{sink:g}/{source:g}/{index}", flags)
                )
    return {
        "profile_id": "random",
        "heat_pump_type": "air_to_water",
        "operating_points": points,
        "thermal_max_points": [capacity(0.0, 45.0, 9000.0)],
        "operating_point_interpolation": "linear_common_heat",
        "cop_includes_defrost": True,
        "provenance": PROVENANCE,
    }  # fmt: skip


def _operating_sweep_case() -> Case:
    """Return the sweeps of ``get_heat_pump_operating_points``."""
    case = Case(
        "heatpump/maps/get_heat_pump_operating_points_sweep",
        get_heat_pump_operating_points_sweep,
        "The operating points over seeded random outdoor and delivery temperatures for the "
        "grid profile and seeded random profiles.",
    )
    rng = np.random.default_rng(SEED + 1)
    profiles = [("grid", _grid("linear_common_heat"))] + [
        (f"random {i}", _random_grid(rng)) for i in range(8)
    ]
    for label, data in profiles:
        sources = [p["outdoor_temperature_c"] for p in data["operating_points"]]
        sinks = [p["delivery_temperature_c"] for p in data["operating_points"]]
        low, high = min(sources) - 1.0, max(sources) + 1.0
        temps: list[Any] = [float(x) for x in rng.uniform(low, high, SWEEP // 2)]
        deliveries = [float(x) for x in rng.uniform(min(sinks) - 1.0, max(sinks) + 1.0, SWEEP // 2)]
        for index in rng.choice(SWEEP // 2, size=SWEEP // 6, replace=False):
            temps[int(index)] = float(rng.choice([-15.0, -7.0, -2.0, 2.0, 7.0, 12.0]))
        for index in rng.choice(SWEEP // 2, size=SWEEP // 6, replace=False):
            deliveries[int(index)] = float(rng.choice([30.0, 35.0, 40.0, 45.0, 50.0, 55.0]))
        case.sweep(
            label,
            ("temps_air", "deliveries_c"),
            _validated(hp.HeatPumpProfile, data),
            temps,
            deliveries,
        )
    return case


def record() -> list[Case]:
    """Record the cases of the performance maps."""
    return [_evaluate_case(), _evaluate_sweep_case(), _operating_case(), _operating_sweep_case()]
