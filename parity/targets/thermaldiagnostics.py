"""Golden cases of ``akkudoktoreos/thermal/thermaldiagnostics.py``.

``planning_components`` receives the weather rows and the model parameters encoded with
``parity.pydantictimecodec`` and returns its dict encoded the same way. ``calculate_dew_point``
of ``devices/heatpump.py``, which it calls, is recorded on its own as well: the Rust port
holds it in its diagnostics module until a heat-pump crate exists.
"""

import datetime
from typing import Any

import numpy as np

from akkudoktoreos.devices.heatpump import calculate_dew_point as reference_dew_point
from akkudoktoreos.thermal import thermaldiagnostics as tdg
from parity.case import Case
from parity.pydantictimecodec import decode, encode


def planning_components(
    mode: str,
    model: Any,
    weather: Any,
    maximum_w: Any,
    minimum_w: Any,
    distribution: str,
) -> Any:
    """``planning_components`` of the decoded arguments, its result encoded."""
    return encode(
        tdg.planning_components(
            mode=mode,
            model=decode(model, {}),
            weather=decode(weather, {}),
            maximum_w=decode(maximum_w, {}),
            minimum_w=decode(minimum_w, {}),
            distribution=distribution,
        )
    )


def calculate_dew_point(temperature_c: Any, relative_humidity: Any) -> float:
    """``calculate_dew_point`` of ``devices/heatpump.py``."""
    return reference_dew_point(decode(temperature_c, {}), decode(relative_humidity, {}))


def calculate_dew_point_sweep(temperature_c: np.ndarray, relative_humidity: np.ndarray) -> Any:
    """``calculate_dew_point`` per element: the float, or ``[class, text]`` of the error."""
    results: list[Any] = []
    for temperature, humidity in zip(temperature_c, relative_humidity):
        try:
            results.append(reference_dew_point(float(temperature), float(humidity)))
        except ValueError as error:
            results.append([type(error).__name__, str(error)])
    return results


def _rows() -> list[dict[str, Any]]:
    at = datetime.datetime(2024, 1, 15, 12, tzinfo=datetime.timezone.utc)
    return [
        {"date_time": at, "weather_temp_air": 4.5, "weather_relative_humidity": 82.0},
        {"date_time": "2024-01-15T13:00:00Z", "weather_temp_air": -12.25,
         "weather_relative_humidity": 100, "weather_dew_point": None},
        {"weather_temp_air": 3.0, "weather_relative_humidity": 50.0, "weather_dew_point": 1.5},
        {"weather_temp_air": 3.0, "weather_relative_humidity": 0.0},
        {"weather_temp_air": 3.0, "weather_relative_humidity": 100.5},
        {"weather_temp_air": None, "weather_relative_humidity": 50.0},
        {"weather_temp_air": 3.0},
        {"weather_temp_air": 21, "weather_relative_humidity": 45},
        {"weather_temp_air": 3.0, "weather_relative_humidity": float("nan")},
        {"weather_dew_point": "provider text"},
        {},
    ]  # fmt: skip


def _components_case() -> Case:
    case = Case(
        "thermaldiagnostics/planning_components",
        planning_components,
        "Weather provenance with dew points from the provider or the Magnus formula, and the "
        "defrost and COP statements of both modes.",
    )
    model = {"room_loss_per_hour": 0.1, "gain": [1, 2.5], "note": None}
    rows = _rows()
    for mode in ("effective_electric", "source_horizon", ""):
        case.call(f"{mode or 'empty'} mode", mode, encode(model), encode(rows), 6000.0, 900.0,
                  "water")  # fmt: skip
    case.call("no weather", "effective_electric", encode({}), encode([]), 3000, None, "direct")
    for label, row in (
        ("bool temperature", {"weather_temp_air": False, "weather_relative_humidity": 50.0}),
        ("bool humidity", {"weather_temp_air": 3.0, "weather_relative_humidity": True}),
        ("false humidity", {"weather_temp_air": 3.0, "weather_relative_humidity": False}),
        ("str temperature", {"weather_temp_air": "3", "weather_relative_humidity": 50.0}),
        ("str humidity", {"weather_temp_air": 3.0, "weather_relative_humidity": "50"}),
        ("list humidity", {"weather_temp_air": 3.0, "weather_relative_humidity": [50]}),
        ("inf temperature", {"weather_temp_air": float("inf"), "weather_relative_humidity": 50.0}),
        ("cold", {"weather_temp_air": -243.12, "weather_relative_humidity": 50.0}),
        ("hot", {"weather_temp_air": 1e6, "weather_relative_humidity": 100.0}),
        ("big int temperature", {"weather_temp_air": 10**400, "weather_relative_humidity": 50}),
    ):  # fmt: skip
        case.call(label, "source_horizon", encode(model), encode([row]), 6000.0, None, "air")
    return case


def _dew_point_cases() -> list[Case]:
    case = Case(
        "thermaldiagnostics/calculate_dew_point",
        calculate_dew_point,
        "The Magnus dew point of devices/heatpump.py with its finite and range checks.",
    )
    for label, temperature, humidity in (
        ("typical", 4.5, 82.0), ("saturated", -12.25, 100), ("dry", 30.0, 1e-300),
        ("zero humidity", 20.0, 0.0), ("above saturation", 20.0, 100.0000001),
        ("negative humidity", 20.0, -1.0), ("at the pole", -243.12, 50.0),
        ("just above the pole", -243.11999999999998, 50.0), ("hot", 1e6, 100.0),
        ("nan temperature", float("nan"), 50.0), ("inf humidity", 20.0, float("inf")),
        ("bool temperature", True, 50.0), ("bool humidity", 20.0, False),
        ("int values", 20, 50), ("str temperature", "20", 50.0),
        ("big int", 10**400, 50.0),
    ):  # fmt: skip
        case.call(label, encode(temperature), encode(humidity))
    sweep = Case(
        "thermaldiagnostics/calculate_dew_point_sweep",
        calculate_dew_point_sweep,
        "calculate_dew_point over seeded full-mantissa temperatures and humidities.",
    )
    rng = np.random.default_rng(1618)
    size = 512
    temperatures = rng.uniform(-60.0, 60.0, size)
    humidities = rng.uniform(-5.0, 105.0, size)
    sweep.sweep("uniform", ("temperature_c", "relative_humidity"), temperatures, humidities)
    return [case, sweep]


def record() -> list[Case]:
    """Record the cases of the planning diagnostics."""
    return [_components_case(), *_dew_point_cases()]
