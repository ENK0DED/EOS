"""Golden cases of the curve, electricity, dew-point and frost functions of the heat pump.

``rust/crates/eos-heatpump`` replays ``evaluate_water_heating_curve``,
``evaluate_heat_pump_electricity``, ``calculate_dew_point``, ``frost_defrost_rate_per_hour``,
``frost_energy_per_defrost_kwh``, ``frost_physics_skip_flag``, ``outside_operating_range``
and ``describe_rated_temperatures`` of
``akkudoktoreos.devices.heatpump``. Models are passed in the tagged form of
``parity/pydanticcodec.py`` (validated instances, and ``model_construct``ed ones the
validators would refuse); a weather record is built from its ``weather_temp_air`` here, as
a validated ``WeatherDataRecord`` (which turns ints and bools into floats).

Each case has single calls for the edges (NaN, infinities, -0.0, the bounds, overflow,
underflow of the hours, a divisor of 0 in a constructed model) and seeded sweeps by the
thousand. A sweep returns per element the field values of the result model in their order,
or ``["raised", class, message]``.
"""

from typing import Any, Callable

import numpy as np

from pydantic import BaseModel

from akkudoktoreos.devices import heatpump as hp
from akkudoktoreos.prediction.weatherabc import WeatherDataRecord
from parity.case import Case
from parity.pydanticcodec import decode, encode
from parity.targets.heatpumpmodels import (
    CURVE,
    MODELS,
    OPERATING,
    PERFORMANCE,
    PROFILE,
    nan,
)

SEED = 20261214
SWEEP = 800

INF = float("inf")


def _model(value: Any) -> Any:
    """Return the instance of an encoded model."""
    return decode(value, {}, MODELS)


def _weather(temp_air: Any) -> WeatherDataRecord:
    """Return a validated weather record with this outdoor air temperature."""
    return WeatherDataRecord(weather_temp_air=temp_air)


def _fields(result: Any) -> Any:
    """Return the field values of a result model in their order, or the float result."""
    if isinstance(result, BaseModel):
        return encode([getattr(result, name) for name in type(result).model_fields])
    return encode(result)


def _outcome(func: Callable[[], Any]) -> Any:
    """Return ``_fields`` of the result of ``func``, or ``["raised", class, message]``."""
    try:
        return _fields(func())
    except Exception as error:  # noqa: BLE001 - every exception is an observation
        return ["raised", type(error).__name__, str(error)]


# --------------------------------------------------------------------------------------
# Recorded functions
# --------------------------------------------------------------------------------------


def evaluate_water_heating_curve(curve: Any, temp_air: Any, room_target_c: Any) -> Any:
    """Return the encoded result of the curve at a weather record of ``temp_air``."""
    return encode(hp.evaluate_water_heating_curve(_model(curve), _weather(temp_air), room_target_c))


def evaluate_water_heating_curve_sweep(
    curve: Any, temps_air: list[Any], room_targets_c: list[Any]
) -> list[Any]:
    """Return the outcome of the curve for each outdoor temperature and room target."""
    model = _model(curve)
    return [
        _outcome(lambda: hp.evaluate_water_heating_curve(model, _weather(temp), target))
        for temp, target in zip(temps_air, room_targets_c, strict=True)
    ]


def evaluate_heat_pump_electricity(
    performance: Any,
    thermal_power_w: Any,
    duration_seconds: Any,
    running: bool,
    was_running: bool,
    settings: Any,
) -> Any:
    """Return the encoded breakdown of one interval."""
    return encode(
        hp.evaluate_heat_pump_electricity(
            _model(performance),
            thermal_power_w,
            duration_seconds,
            running,
            was_running,
            _model(settings),
        )
    )


def evaluate_heat_pump_electricity_sweep(
    performance: Any,
    thermal_powers_w: list[float],
    durations_seconds: list[float],
    runnings: list[bool],
    were_running: list[bool],
    settings: Any,
) -> list[Any]:
    """Return the outcome of the electricity of each interval."""
    rating, electrical = _model(performance), _model(settings)
    return [
        _outcome(
            lambda: hp.evaluate_heat_pump_electricity(
                rating, power, duration, running, was, electrical
            )
        )
        for power, duration, running, was in zip(
            thermal_powers_w, durations_seconds, runnings, were_running, strict=True
        )
    ]


def calculate_dew_point_sweep(temperatures_c: list[Any], relative_humidities: list[Any]) -> Any:
    """Return the dew point, or the raise, of each temperature and humidity."""
    return [
        _outcome(lambda: hp.calculate_dew_point(temperature, humidity))
        for temperature, humidity in zip(temperatures_c, relative_humidities, strict=True)
    ]


def frost_defrost_rate_per_hour_sweep(
    outdoors_c: list[Any], relative_humidities: list[Any], settings: Any
) -> list[Any]:
    """Return the defrost rate, or the raise, of each outdoor temperature and humidity."""
    model = _model(settings)
    return [
        _outcome(lambda: hp.frost_defrost_rate_per_hour(outdoor, humidity, model))
        for outdoor, humidity in zip(outdoors_c, relative_humidities, strict=True)
    ]


def frost_energy_per_defrost_kwh(profile: Any, settings: Any) -> Any:
    """Return the energy per defrost of a profile and settings."""
    return hp.frost_energy_per_defrost_kwh(_model(profile), _model(settings))


def frost_physics_skip_flag(profile: Any, settings: Any, humidity_available: bool) -> Any:
    """Return why frost_physics adds nothing, or None."""
    return hp.frost_physics_skip_flag(_model(profile), _model(settings), humidity_available)


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------


def _validated(model: type[BaseModel], data: dict[str, Any]) -> Any:
    """Return the encoded validated instance."""
    return encode(model.model_validate(data))


def _constructed(model: type[BaseModel], **values: Any) -> Any:
    """Return the encoded ``model_construct`` instance (defaults set, nothing validated)."""
    return encode(model.model_construct(**values))


def _specials(rng: np.random.Generator, values: list[float], low: float, high: float) -> list:
    """Return ``SWEEP`` uniform floats in [low, high) with some ``values`` mixed in."""
    out: list[Any] = [float(x) for x in rng.uniform(low, high, SWEEP)]
    for index in rng.choice(SWEEP, size=SWEEP // 10, replace=False):
        out[int(index)] = values[int(rng.integers(len(values)))]
    return out


def _curve_case() -> Case:
    """Return the single calls of ``evaluate_water_heating_curve``."""
    case = Case(
        "heatpump/functions/evaluate_water_heating_curve",
        evaluate_water_heating_curve,
        "The water heating curve at the edges: missing, not finite, int and bool outdoor "
        "temperatures, the heating limit, clamping, overflow and constructed curves.",
    )
    curve = _validated(hp.WaterHeatingCurve, CURVE)
    for label, temp in [
        ("none", None),
        ("nan", nan()),
        ("inf", INF),
        ("-inf", -INF),
        ("true", True),
        ("int", 3),
        ("-0.0", -0.0),
        ("heating limit", 16.0),
        ("below limit", 15.999999999999998),
        ("design", -12.0),
        ("very cold", -1.7e308),
        ("very warm", 1.7e308),
        ("string", "5.5"),
    ]:
        case.call(f"outdoor {label}", curve, temp, 20.0)
    for label, target in [
        ("nan", nan()),
        ("inf", INF),
        ("int", 21),
        ("overflow", 1.6e308),
        ("-overflow", -1.6e308),
        ("unclamped", 20.0 + 1 / 3),
    ]:
        case.call(f"room target {label}", curve, 10.0, target)
    case.call("unbounded equals minimum", curve, 16.0, 20.0)
    case.call("unbounded equals maximum", curve, -12.0, 20.0)
    zero_minimum = {
        **CURVE,
        "min_flow_temperature_c": -0.0,
        "max_flow_temperature_c": 1.0,
        "room_target_correction_gain": 0.0,
    }
    case.call(
        "minimum -0.0, unbounded 0.0", _validated(hp.WaterHeatingCurve, zero_minimum), 16.0, 20.0
    )
    constructed: list[tuple[str, dict[str, Any]]] = [
        ("no width", {**CURVE, "design_outdoor_temperature_c": 16.0}),
        ("inverted", {**CURVE, "design_outdoor_temperature_c": 20.0}),
        ("min above max", {**CURVE, "min_flow_temperature_c": 50.0}),
        ("nan max", {**CURVE, "max_flow_temperature_c": nan()}),
        ("nan min", {**CURVE, "min_flow_temperature_c": nan()}),
        ("nan gain", {**CURVE, "room_target_correction_gain": nan()}),
        ("negative gain", {**CURVE, "room_target_correction_gain": -2.0}),
        ("infinite limit", {**CURVE, "heating_limit_outdoor_temperature_c": INF}),
        ("-0.0 bounds", {**CURVE, "min_flow_temperature_c": -0.0, "max_flow_temperature_c": 0.0}),
    ]
    for label, values in constructed:
        case.call(f"constructed {label}", _constructed(hp.WaterHeatingCurve, **values), 5.0, 22.0)
    return case


def _curve_sweep_case() -> Case:
    """Return the sweeps of ``evaluate_water_heating_curve``."""
    case = Case(
        "heatpump/functions/evaluate_water_heating_curve_sweep",
        evaluate_water_heating_curve_sweep,
        "The water heating curve over seeded random outdoor temperatures and room targets, "
        "for several curves, with NaN, infinities, None and the bounds mixed in.",
    )
    rng = np.random.default_rng(SEED)
    curves = [
        ("default", CURVE),
        ("steep", {**CURVE, "max_flow_temperature_c": 60.0, "room_target_correction_gain": 0.0}),
        ("equal bounds", {**CURVE, "min_flow_temperature_c": 35.0, "max_flow_temperature_c": 35.0}),
        (
            "narrow",
            {**CURVE, "design_outdoor_temperature_c": 15.0, "room_target_correction_gain": 7.0},
        ),
    ]
    for label, data in curves:
        temps: list[Any] = _specials(rng, [nan(), INF, -INF, -0.0, 16.0, -12.0, 15.0], -35, 30)
        for index in rng.choice(SWEEP, size=SWEEP // 50, replace=False):
            temps[int(index)] = None
        targets = _specials(rng, [nan(), 20.0, -0.0, INF], 14.0, 26.0)
        case.sweep(
            label,
            ("temps_air", "room_targets_c"),
            _validated(hp.WaterHeatingCurve, data),
            temps,
            targets,
        )
    return case


ELECTRICAL: list[tuple[str, dict[str, Any]]] = [
    ("defaults", {}),
    (
        "all extras",
        {
            "standby_power_w": 8.0,
            "running_auxiliary_power_w": 15.0,
            "startup_energy_wh": 12.0,
            "extras_are_outside_cop": True,
        },
    ),
    (
        "warm-up",
        {"standby_power_w": 0.0, "startup_warmup_seconds": 300.0, "extras_are_outside_cop": True},
    ),
    (
        "warm-up zero",
        {"startup_warmup_seconds": 0.0, "startup_energy_wh": 0.0, "extras_are_outside_cop": True},
    ),
]


def _electricity_case() -> Case:
    """Return the single calls of ``evaluate_heat_pump_electricity``."""
    case = Case(
        "heatpump/functions/evaluate_heat_pump_electricity",
        evaluate_heat_pump_electricity,
        "The electricity of one interval at the edges: each ValueError in its order, the "
        "tolerance of 1e-5 W, underflow of the hours, overflow, every settings variant and "
        "constructed ratings.",
    )
    rating = _validated(hp.HeatPumpPerformance, {**PERFORMANCE, "min_thermal_power_w": 1000.0})
    plain = _validated(hp.HeatPumpPerformance, PERFORMANCE)
    unsupported = _validated(hp.HeatPumpPerformance, {**PERFORMANCE, "supported": False})
    settings = {
        label: _validated(hp.HeatPumpElectricalSettings, data) for label, data in ELECTRICAL
    }
    extras = settings["all extras"]
    calls: list[tuple[str, Any, Any, Any, bool, bool, Any]] = [
        ("power nan", rating, nan(), 900.0, True, False, extras),
        ("power inf", rating, INF, 900.0, True, False, extras),
        ("duration nan", rating, 2000.0, nan(), True, False, extras),
        ("duration -inf", rating, 2000.0, -INF, True, False, extras),
        ("duration zero", rating, 2000.0, 0.0, True, False, extras),
        ("duration -0.0", rating, 2000.0, -0.0, True, False, extras),
        ("power negative", rating, -1e-300, 900.0, True, False, extras),
        ("power -0.0", plain, -0.0, 900.0, False, False, extras),
        ("unsupported", unsupported, 2000.0, 900.0, True, False, extras),
        ("unsupported and negative", unsupported, -1.0, 900.0, True, False, extras),
        ("off with heat", rating, 1.0, 900.0, False, True, extras),
        ("off without heat", rating, 0.0, 900.0, False, True, extras),
        ("above max", rating, 3000.00002, 900.0, True, False, extras),
        ("max within tolerance", rating, 3000.000005, 900.0, True, False, extras),
        ("at max", rating, 3000.0, 900.0, True, True, extras),
        ("below min", rating, 999.99998, 900.0, True, False, extras),
        ("min within tolerance", rating, 999.999995, 900.0, True, True, extras),
        ("below min off", rating, 0.0, 900.0, False, False, extras),
        ("no min", plain, 1.0, 900.0, True, False, extras),
        ("hours underflow", rating, 2000.0, 5e-324, True, True, extras),
        ("hours underflow off", rating, 0.0, 5e-324, False, False, settings["defaults"]),
        ("hours underflow warm-up", rating, 2000.0, 5e-324, True, False, settings["warm-up"]),
        ("tiny duration", rating, 2000.0, 1e-300, True, False, settings["warm-up"]),
        ("huge duration", rating, 2000.0, 1e308, True, False, extras),
        ("int power and duration", rating, 2000, 900, True, False, extras),
    ]
    # The heat may pass each bound by 1e-5 W: at each limit and the floats beside it.
    two = _validated(
        hp.HeatPumpPerformance,
        {**PERFORMANCE, "cop": 2.0, "min_thermal_power_w": 1000.0, "max_thermal_power_w": 2000.0},
    )
    for limit in (1000.0 - 1e-5, 2000.0 + 1e-5):
        for power in (float(np.nextafter(limit, 0.0)), limit, float(np.nextafter(limit, INF))):
            calls.append(
                (f"limit {power!r}", two, power, 3600.0, True, False, settings["defaults"])
            )
    for label, data in ELECTRICAL:
        for running, was in [(True, False), (True, True), (False, False), (False, True)]:
            power = 1500.0 if running else 0.0
            calls.append(
                (f"{label} {running} {was}", rating, power, 900.0, running, was, settings[label])
            )
    constructed_rating: list[tuple[str, dict[str, Any]]] = [
        ("cop zero", {**PERFORMANCE, "cop": 0.0}),
        ("cop zero, no heat", {**PERFORMANCE, "cop": 0.0}),
        ("cop tiny", {**PERFORMANCE, "cop": 1e-308, "max_thermal_power_w": 1e300}),
        ("max nan", {**PERFORMANCE, "max_thermal_power_w": nan()}),
        ("min nan", {**PERFORMANCE, "min_thermal_power_w": nan()}),
        ("cop negative", {**PERFORMANCE, "cop": -3.0}),
        ("cop tiny, warm-up zero", {**PERFORMANCE, "cop": 1e-308, "max_thermal_power_w": 1e300}),
    ]
    for label, values in constructed_rating:
        power = 0.0 if "no heat" in label else 1500.0
        constructed = _constructed(hp.HeatPumpPerformance, **values)
        chosen = settings["warm-up zero"] if "warm-up" in label else extras
        calls.append((f"constructed {label}", constructed, power, 900.0, True, False, chosen))
    constructed_settings: list[tuple[str, dict[str, Any]]] = [
        ("negative standby", {"standby_power_w": -5.0}),
        ("nan warm-up", {"startup_warmup_seconds": nan()}),
        ("-0.0 warm-up", {"startup_warmup_seconds": -0.0, "startup_energy_wh": 3.0}),
        ("nan energy", {"startup_energy_wh": nan()}),
    ]
    negative_zero = _validated(hp.HeatPumpElectricalSettings, {"startup_energy_wh": -0.0})
    calls.append(("startup energy -0.0", rating, 1500.0, 900.0, True, False, negative_zero))
    for label, values in constructed_settings:
        constructed = _constructed(hp.HeatPumpElectricalSettings, **values)
        calls.append((f"constructed {label}", rating, 1500.0, 900.0, True, False, constructed))
    for label, *args in calls:
        case.call(label, *args)
    return case


def _electricity_sweep_case() -> Case:
    """Return the sweeps of ``evaluate_heat_pump_electricity``."""
    case = Case(
        "heatpump/functions/evaluate_heat_pump_electricity_sweep",
        evaluate_heat_pump_electricity_sweep,
        "The electricity of seeded random intervals (heat, duration, running states) for "
        "every settings variant and two ratings.",
    )
    rng = np.random.default_rng(SEED + 1)
    ratings = [
        ("with min", {**PERFORMANCE, "min_thermal_power_w": 1000.0, "cop": 3.7}),
        ("no min", {**PERFORMANCE, "cop": 0.3, "quality_flags": []}),
    ]
    for rating_label, rating in ratings:
        for label, data in ELECTRICAL:
            powers = _specials(rng, [0.0, -0.0, 1000.0, 3000.0, nan(), 3000.00001], -50, 3100)
            durations = _specials(rng, [0.0, 1.0, 900.0, 3600.0, 5e-324, INF], -10, 7200)
            runnings = [bool(x) for x in rng.integers(0, 2, SWEEP)]
            were = [bool(x) for x in rng.integers(0, 2, SWEEP)]
            for index in range(SWEEP):
                if not runnings[index] and rng.random() < 0.7:
                    powers[index] = 0.0
            case.sweep(
                f"{rating_label}, {label}",
                ("thermal_powers_w", "durations_seconds", "runnings", "were_running"),
                _validated(hp.HeatPumpPerformance, rating),
                powers,
                durations,
                runnings,
                were,
                _validated(hp.HeatPumpElectricalSettings, data),
            )
    return case


def _dew_point_case() -> Case:
    """Return the sweeps of ``calculate_dew_point``."""
    case = Case(
        "heatpump/functions/calculate_dew_point_sweep",
        calculate_dew_point_sweep,
        "The Magnus dew point over seeded random temperatures and humidities, and the edges: "
        "humidity 0, 5e-324, 100, above 100, the temperature -243.12, overflow, ints.",
    )
    temperatures: list[Any] = [
        20.0, 20.0, 20.0, 20.0, 20.0, 20.0, 20.0, -243.12, -243.11999999999998, 1e308, 5e307,
        1e20, 1e300, nan(), INF, -INF, -0.0, 0.0, 20, -40, 1e-300, -243.12,
    ]  # fmt: skip
    humidities: list[Any] = [
        0.0, -0.0, 5e-324, 1e-300, 100.0, 100.00000000000001, 50.0, 50.0, 50.0, 50.0, 100.0,
        100.0, 100.0, 50.0, 50.0, 50.0, 50.0, nan(), 80, 100, INF, -1.0,
    ]  # fmt: skip
    case.sweep("edges", ("temperatures_c", "relative_humidities"), temperatures, humidities)
    rng = np.random.default_rng(SEED + 2)
    for label, low, high in [("air", -40.0, 45.0), ("wide", -300.0, 300.0)]:
        case.sweep(
            label,
            ("temperatures_c", "relative_humidities"),
            _specials(rng, [-243.12, 0.0, -0.0, 100.0], low, high),
            _specials(rng, [0.0, 100.0, 5e-324, 1e-10, nan()], -5.0, 105.0),
        )
    return case


def _frost_rate_case() -> Case:
    """Return the sweeps of ``frost_defrost_rate_per_hour``."""
    case = Case(
        "heatpump/functions/frost_defrost_rate_per_hour_sweep",
        frost_defrost_rate_per_hour_sweep,
        "The defrost rate over seeded random outdoor temperatures and humidities for "
        "default, configured and constructed settings (ramps of no width, NaN).",
    )
    rng = np.random.default_rng(SEED + 3)
    settings = [
        ("defaults", _validated(hp.HeatPumpDefrostSettings, {})),
        (
            "configured",
            _validated(
                hp.HeatPumpDefrostSettings,
                {
                    "frost_rate_per_run_hour": 2.5,
                    "frost_zone_full_below_c": -10.0,
                    "frost_zone_end_c": 8.0,
                    "frost_humidity_gate_start_percent": 40.0,
                    "frost_humidity_gate_full_percent": 95.0,
                },
            ),
        ),
        (
            "constructed zone of no width",
            _constructed(
                hp.HeatPumpDefrostSettings, frost_zone_end_c=-7.0, frost_zone_full_below_c=-7.0
            ),
        ),
        (
            "constructed gate of no width",
            _constructed(
                hp.HeatPumpDefrostSettings,
                frost_humidity_gate_start_percent=70.0,
                frost_humidity_gate_full_percent=70.0,
            ),
        ),
        (
            "constructed inverted zone",
            _constructed(
                hp.HeatPumpDefrostSettings, frost_zone_full_below_c=5.0, frost_zone_end_c=-7.0
            ),
        ),
        (
            "constructed nan zone end",
            _constructed(hp.HeatPumpDefrostSettings, frost_zone_end_c=nan()),
        ),
        (
            "constructed nan rate",
            _constructed(hp.HeatPumpDefrostSettings, frost_rate_per_run_hour=nan()),
        ),
    ]
    edges_outdoor: list[Any] = [
        nan(),
        INF,
        -INF,
        0.0,
        -0.0,
        5.0,
        20,
        -1e308,
        1e308,
        0.0,
        0.0,
        0.0,
        -7.0,
    ]
    edges_humidity: list[Any] = [
        50.0,
        50.0,
        50.0,
        -0.0,
        0.0,
        100.0,
        70,
        90.0,
        90.0,
        100.0000001,
        -1e-300,
        nan(),
        90.0,
    ]
    for label, model in settings:
        case.sweep(
            f"{label} edges",
            ("outdoors_c", "relative_humidities"),
            edges_outdoor,
            edges_humidity,
            model,
        )
        case.sweep(
            label,
            ("outdoors_c", "relative_humidities"),
            _specials(rng, [-7.0, 2.0, 5.0, -0.0, -10.0, 8.0], -25.0, 15.0),
            _specials(rng, [60.0, 70.0, 80.0, 90.0, 0.0, 100.0], -2.0, 102.0),
            model,
        )
    return case


def _frost_energy_case() -> Case:
    """Return the calls of ``frost_energy_per_defrost_kwh``."""
    case = Case(
        "heatpump/functions/frost_energy_per_defrost_kwh",
        frost_energy_per_defrost_kwh,
        "The energy per defrost: configured, from the largest heat of the maximum and operating "
        "points, max() with NaN first and later, and a constructed profile without points.",
    )
    default = _validated(hp.HeatPumpDefrostSettings, {})
    configured = _validated(hp.HeatPumpDefrostSettings, {"frost_energy_per_defrost_kwh": 0.25})
    profile = hp.HeatPumpProfile.model_validate(PROFILE)
    points = [
        hp.HeatPumpCapacityPoint.model_construct(
            outdoor_temperature_c=float(i), delivery_temperature_c=35.0, thermal_power_w=power
        )
        for i, power in enumerate([nan(), 7000.0, 9000.0, nan()])
    ]
    operating = [
        hp.HeatPumpOperatingPoint.model_validate({**OPERATING, "thermal_power_w": 2000.0}),
        hp.HeatPumpOperatingPoint.model_validate(
            {**OPERATING, "thermal_power_w": 12000.0, "electric_power_w": 3000.0}
        ),
    ]
    profiles: list[tuple[str, Any]] = [
        ("profile", encode(profile)),
        ("operating", _validated(hp.HeatPumpProfile, {**PROFILE, "operating_points": [OPERATING]})),
        ("operating only", encode(profile.model_copy(update={"thermal_max_points": (), "operating_points": tuple(operating)}))),
        ("nan first", encode(profile.model_copy(update={"thermal_max_points": tuple(points)}))),
        ("nan later", encode(profile.model_copy(update={"thermal_max_points": tuple(points[1:3])}))),
        ("nan only later", encode(profile.model_copy(update={"thermal_max_points": tuple(points[1:])}))),
        ("no points", encode(profile.model_copy(update={"thermal_max_points": ()}))),
        ("huge", encode(profile.model_copy(update={"thermal_max_points": (points[1].model_copy(update={"thermal_power_w": 1.7e308}),)}))),
    ]  # fmt: skip
    for label, data in profiles:
        case.call(label, data, default)
        case.call(f"{label}, configured", data, configured)
    case.call(
        "constructed nan energy",
        encode(profile),
        _constructed(hp.HeatPumpDefrostSettings, frost_energy_per_defrost_kwh=nan()),
    )
    return case


def _skip_flag_case() -> Case:
    """Return the calls of ``frost_physics_skip_flag``."""
    case = Case(
        "heatpump/functions/frost_physics_skip_flag",
        frost_physics_skip_flag,
        "Why frost_physics adds nothing, for every rating basis, permission and humidity.",
    )
    for includes in (True, False, None):
        profile = _validated(hp.HeatPumpProfile, {**PROFILE, "cop_includes_defrost": includes})
        for allow in (True, False):
            settings = _validated(hp.HeatPumpDefrostSettings, {"allow_unknown_cop_basis": allow})
            for humidity in (True, False):
                case.call(f"{includes} {allow} {humidity}", profile, settings, humidity)
    return case


def outside_operating_range(profile: Any, source_temperature_c: float) -> bool:
    """Return whether the operating range forbids running."""
    return hp.outside_operating_range(_model(profile), source_temperature_c)


def describe_rated_temperatures(profile: Any) -> str:
    """Return the text of the rated temperatures."""
    return hp.describe_rated_temperatures(_model(profile))


def _operating_range_case() -> Case:
    """Return the calls of ``outside_operating_range``."""
    case = Case(
        "heatpump/functions/outside_operating_range",
        outside_operating_range,
        "No bound, each bound and both, at the bounds and next to them.",
    )
    bounds = {
        "none": {},
        "lowest": {"minimum_operating_outdoor_temperature_c": -20.5},
        "highest": {"maximum_operating_outdoor_temperature_c": 0.0},
        "both": {
            "minimum_operating_outdoor_temperature_c": -20.5,
            "maximum_operating_outdoor_temperature_c": 0.0,
        },
    }
    for name, limits in bounds.items():
        profile = _validated(hp.HeatPumpProfile, {**PROFILE, **limits})
        for temperature in (-20.500000000000004, -20.5, -0.0, 5e-324):
            case.call(f"{name}: {temperature!r}", profile, temperature)
    return case


def _describe_case() -> Case:
    """Return the calls of ``describe_rated_temperatures``."""
    case = Case(
        "heatpump/functions/describe_rated_temperatures",
        describe_rated_temperatures,
        "The rated temperatures as text: maps with common and with other delivery "
        "temperatures and other ends, no common one, operating points exact and linear, "
        "and numbers of more than six digits.",
    )

    def points(coordinates: list[tuple[float, float]], **power: float) -> list[dict[str, Any]]:
        return [
            {"outdoor_temperature_c": outdoor, "delivery_temperature_c": delivery, **power}
            for outdoor, delivery in coordinates
        ]

    def call(label: str, **changes: Any) -> None:
        case.call(label, _validated(hp.HeatPumpProfile, {**PROFILE, **changes}))

    call("one point")
    call(
        "two maps with other ends",
        cop_points=points([(7, 35), (-7.25, 35), (2, 35), (2, 55), (10, 45), (-15, 45)], cop=3.0),
        thermal_max_points=points(
            [(-10, 45), (-15, 35), (2, 35), (12, 45), (2, 60)], thermal_power_w=5000.0
        ),
    )
    call("no common delivery", cop_points=points([(2, 45)], cop=3.0))
    call(
        "more than six digits",
        cop_points=points([(-12.3456789, 34.99999999), (0.000012345, 34.99999999)], cop=3.0),
        thermal_max_points=points(
            [(-12.3456789, 34.99999999), (0.000012345, 34.99999999)], thermal_power_w=5000.0
        ),
    )
    paired = [
        {
            **OPERATING,
            "outdoor_temperature_c": outdoor,
            "delivery_temperature_c": delivery,
            "thermal_power_w": heat,
            "point_id": f"{outdoor} {delivery} {heat}",
        }
        for outdoor, delivery, heat in (
            (7.0, 45.0, 3000.0),
            (7.0, 35.0, 3000.0),
            (-7.0, 35.0, 3000.0),
            (7.0, 35.0, 4000.0),
            (2.5, 35.0, 3000.0),
        )
    ]
    for interpolation in ("exact", "linear_common_heat"):
        call(
            f"operating points: {interpolation}",
            operating_points=paired,
            operating_point_interpolation=interpolation,
        )
    return case


def record() -> list[Case]:
    """Record the cases of the curve, electricity, dew-point and frost functions."""
    return [
        _curve_case(),
        _curve_sweep_case(),
        _electricity_case(),
        _electricity_sweep_case(),
        _dew_point_case(),
        _frost_rate_case(),
        _frost_energy_case(),
        _skip_flag_case(),
        _operating_range_case(),
        _describe_case(),
    ]
