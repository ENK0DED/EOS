"""Golden cases of the pvlib functions the reference uses, and of its pvlib call sites.

The reference computes PV forecasts and irradiance values with pvlib (``VERSION``), which
has no Rust counterpart: ``rust/crates/eos-pvlib`` ports the code paths the reference takes
by hand. The cases follow the layers of that crate:

- ``pvlib/npmath``: numpy element functions on the argument ranges of the PV model, as
  arrays and as scalars. They show that numpy returns the bits of the C library here.
- ``pvlib/<module>``: the pvlib functions, called the way the reference calls them (pandas
  series where the reference passes series), on sweeps of realistic and edge inputs.
- ``pvlib/eos``: what the call sites in ``src/akkudoktoreos`` compute from their inputs.

pandas objects are not part of the case format. Wrappers build them from arrays and return
arrays; the description of a case says how. Times are whole seconds since 1970 UTC
(``_index``, an index of the unit ``s``) or nanoseconds with the unit of the index
(``_times``).
"""

import atexit
import copy
import functools
import hashlib
import importlib.metadata
import io
import math
import struct
import tempfile
import types
import warnings
from contextlib import contextmanager
from pathlib import Path
from typing import Any, Iterator
from unittest import mock

import h5py  # type: ignore[import-untyped]
import numpy as np
import pandas as pd
import pvlib
import pydantic
from loguru import logger
from pvlib import (
    atmosphere,
    clearsky,
    iam,
    inverter,
    irradiance,
    ivtools,
    location,
    modelchain,
    pvsystem,
    shading,
    solarposition,
    spa,
    temperature,
    tools,
    tracking,
)
from pvlib import singlediode as _singlediode
from scipy.optimize import elementwise

from akkudoktoreos.prediction import pvakkuadaptresponse, weatherabc
from akkudoktoreos.prediction import pvforecast
from akkudoktoreos.prediction import pvforecastakkudoktorlocal as local
from akkudoktoreos.prediction import pvforecastpvlib as reference

from parity.case import Case

# The stubs of scipy do not describe a bracket of arrays with a scalar, as pvlib passes it.
find_minimum: Any = elementwise.find_minimum

SEED = 20261212

# The pvlib version of ``uv.lock`` at the reference commit. The cases are only valid for it.
VERSION = "0.16.2"

# Number of random inputs of a sweep.
SWEEP = 384

# Latitude, longitude and altitude of the observers: Berlin (the test data of the
# reference), the equator at sea level, Svalbard (polar day and night), Sydney, La Paz
# (high altitude, western longitude) and the poles.
OBSERVERS = (
    ("Berlin", 52.52, 13.405, 34.0),
    ("equator", 0.0, 0.0, 0.0),
    ("Svalbard", 78.2232, 15.6267, 12.0),
    ("Sydney", -33.8688, 151.2093, 58.0),
    ("La Paz", -16.4897, -68.1193, 3640.0),
    ("north pole", 90.0, 0.0, 0.0),
    ("south pole", -90.0, 139.2667, 2835.0),
)

# The data folder of the reference with the SAM files.
_DATA = Path(reference.__file__).parent.parent / "data"

# Start of 2026 in seconds since 1970 UTC.
_Y2026 = 1767225600


def _rng(salt: int) -> np.random.Generator:
    """Return a generator of its own for one group of cases."""
    return np.random.default_rng([SEED, salt])


def _index(unix_seconds: np.ndarray) -> pd.DatetimeIndex:
    """Return the UTC index of times given in whole seconds since 1970."""
    return pd.DatetimeIndex(
        np.asarray(unix_seconds, dtype="int64").astype("datetime64[s]"), tz="UTC"
    )


def _times(nanoseconds: np.ndarray, unit: Any) -> pd.DatetimeIndex:
    """Return the UTC index of time stamps in nanoseconds since 1970, in a unit.

    pandas 3 builds an index from strings or ``datetime`` objects (the weather frames of
    the reference) in ``us``; ``ns`` holds what pandas held before. The time stamps are
    whole numbers of the unit.
    """
    index = pd.DatetimeIndex(
        np.asarray(nanoseconds, dtype="int64").astype("datetime64[ns]"), tz="UTC"
    )
    result = index.as_unit(unit)
    if not np.array_equal(result.as_unit("ns").to_numpy(copy=True), index.to_numpy(copy=True)):
        raise RuntimeError(f"the time stamps are not whole numbers of {unit}")
    return result


def _grid(day_of_2026: int, steps: int = 96, minutes: int = 15) -> np.ndarray:
    """Return the times of one day of 2026 on a grid of ``minutes``."""
    start = _Y2026 + (day_of_2026 - 1) * 86400
    return start + np.arange(steps, dtype="int64") * (minutes * 60)


def _random_times(rng: np.random.Generator, count: int) -> np.ndarray:
    """Return random whole seconds between 2000 and 2050, in rising order."""
    return np.sort(rng.integers(946684800, 2524608000, size=count, dtype="int64"))


def _columns(frame: pd.DataFrame) -> dict[str, np.ndarray]:
    """Return the columns of a frame as arrays."""
    return {str(name): frame[name].to_numpy(copy=True) for name in frame.columns}


# ----------------------------------------------------------------------------- npmath


def numpy_unary(name: str, x: np.ndarray) -> np.ndarray:
    """Return a numpy function of one argument, applied to an array."""
    return getattr(np, name)(x)


def numpy_unary_scalars(name: str, x: np.ndarray) -> np.ndarray:
    """Return a numpy function of one argument, applied to each element as a Python float."""
    function = getattr(np, name)
    return np.array([function(float(value)) for value in x])


def numpy_binary(name: str, a: np.ndarray, b: np.ndarray) -> np.ndarray:
    """Return a numpy function of two arguments, applied to two arrays."""
    return getattr(np, name)(a, b)


def numpy_broadcast(name: str, a: Any, b: Any) -> np.ndarray:
    """Return a numpy function of two arguments: two arrays, or an array and a Python float."""
    return np.asarray(getattr(np, name)(a, b))


def numpy_scalars(name: str, a: float, b: float) -> Any:
    """Return a numpy function of two arguments, applied to two numpy float scalars."""
    return getattr(np, name)(np.float64(a), np.float64(b))


def numpy_power(x: np.ndarray, exponent: Any) -> np.ndarray:
    """Return ``x ** exponent`` of an array and a Python number."""
    return x**exponent


def numpy_power_scalars(x: np.ndarray, exponent: Any) -> np.ndarray:
    """Return ``x ** exponent`` of each element as a numpy scalar."""
    return np.array([np.float64(value) ** exponent for value in x])


def python_power_floats(x: np.ndarray, exponent: Any) -> np.ndarray:
    """Return ``x ** exponent`` of each element as a Python float."""
    return np.array([float(value) ** exponent for value in x])


def _npmath_cases() -> list[Case]:
    rng = _rng(1)
    unary = Case(
        "pvlib/npmath/numpy_unary",
        numpy_unary,
        "numpy functions of one argument on arrays, on the ranges the PV model uses them: "
        "angles in radians and far outside one turn, cosines, ratios and exponents. "
        f"{SWEEP} random values with full mantissas each, seed {SEED}.",
    )
    scalars = Case(
        "pvlib/npmath/numpy_unary_scalars",
        numpy_unary_scalars,
        "The same functions and inputs as pvlib/npmath/numpy_unary, each element passed as a "
        "Python float: the path of latitude, tilt and other scalar parameters.",
    )
    angles = rng.uniform(-7.0, 7.0, SWEEP)
    far = rng.uniform(-1.0e6, 1.0e6, SWEEP)
    unit = np.concatenate([rng.uniform(-1.0, 1.0, SWEEP - 4), [-1.0, 1.0, 0.0, -0.0]])
    ranges = {
        "sin": (angles, far),
        "cos": (angles, far),
        "tan": (angles, far),
        "arcsin": (unit,),
        "arccos": (unit,),
        "arctan": (rng.uniform(-50.0, 50.0, SWEEP),),
        "exp": (rng.uniform(-60.0, 60.0, SWEEP), rng.uniform(-1.0, 1.0, SWEEP)),
        "log": (rng.uniform(1.0e-12, 1.0e6, SWEEP), rng.uniform(0.5, 2.0, SWEEP)),
        "log1p": (rng.uniform(-0.99, 1.0e3, SWEEP), rng.uniform(-1.0e-6, 1.0e-6, SWEEP)),
        "expm1": (rng.uniform(-30.0, 30.0, SWEEP), rng.uniform(-1.0e-6, 1.0e-6, SWEEP)),
        "radians": (rng.uniform(-720.0, 720.0, SWEEP),),
        "degrees": (angles,),
        "sqrt": (rng.uniform(0.0, 1.0e6, SWEEP),),
        "sign": (np.array([-2.5, -0.0, 0.0, 3.0, np.nan, np.inf, -np.inf]),),
    }
    for name, inputs in ranges.items():
        for number, values in enumerate(inputs):
            unary.call(f"{name} {number}", name, values)
            scalars.call(f"{name} {number}", name, values)

    binary = Case(
        "pvlib/npmath/numpy_binary",
        numpy_binary,
        "numpy functions of two arguments on arrays: random values with full mantissas "
        f"(seed {SEED}), and for the minimum and maximum functions NaN and zeros of both "
        "signs on either side.",
    )
    a = rng.uniform(-3.0, 3.0, SWEEP)
    b = rng.uniform(-3.0, 3.0, SWEEP)
    binary.call("arctan2", "arctan2", a, b)
    binary.call(
        "arctan2 axes",
        "arctan2",
        np.array([0.0, -0.0, 0.0, -0.0, 1.0, -1.0, 0.0, 2.0]),
        np.array([1.0, 1.0, -1.0, -1.0, 0.0, 0.0, 0.0, -0.0]),
    )
    binary.call(
        "remainder 360", "remainder", rng.uniform(-5000.0, 5000.0, SWEEP), np.full(SWEEP, 360.0)
    )
    binary.call(
        "remainder edges",
        "remainder",
        np.array([0.0, -0.0, 360.0, -360.0, 720.0, -1.0e-300, 1.0e-300, np.nan, np.inf, 5.0]),
        np.array([360.0, 360.0, 360.0, 360.0, 360.0, 360.0, 360.0, 360.0, 360.0, 0.0]),
    )
    edge_a = np.array([1.0, 2.0, np.nan, 1.0, np.nan, 0.0, -0.0, -0.0, 0.0, -np.inf])
    edge_b = np.array([2.0, 1.0, 1.0, np.nan, np.nan, -0.0, 0.0, -0.0, 0.0, np.inf])
    for name in ("maximum", "minimum", "fmax", "fmin"):
        binary.call(name, name, edge_a, edge_b)

    ties = Case(
        "pvlib/npmath/numpy_broadcast_zero_ties",
        numpy_broadcast,
        "np.fmax, np.fmin, np.maximum and np.minimum of zeros of different sign, which "
        "compare equal, on new output arrays: which operand an element of np.fmax and "
        "np.fmin is depends on its position and the length of the array (the AVX2 loops "
        "of numpy 2.4.6: elements in complete groups of four give b; of a remainder of "
        "one, two or three elements the first two give a, the third b). np.maximum and "
        "np.minimum give b everywhere. Arrays of 1 to 11 zeros against zeros of the other "
        "sign in both orders, against a Python float -0.0 or 0.0 and the float against "
        "them, and zeros among other values (NaN, ones) at every position.",
    )
    mixed_a = np.array([1.0, -0.0, 0.0, np.nan, -0.0, 2.0, 0.0, -0.0, 0.0, -0.0, 0.0])
    mixed_b = np.array([0.0, 0.0, -0.0, -0.0, 0.0, 1.0, -0.0, np.nan, -0.0, 0.0, -0.0])
    for name in ("fmax", "fmin", "maximum", "minimum"):
        for length in range(1, 12):
            plus = np.zeros(length)
            minus = -np.zeros(length)
            ties.call(f"{name}, {length} of +0 and -0", name, plus, minus)
            ties.call(f"{name}, {length} of -0 and +0", name, minus, plus)
            ties.call(f"{name}, {length} of +0 and float -0", name, plus, -0.0)
            ties.call(f"{name}, {length} of -0 and float +0", name, minus, 0.0)
            ties.call(f"{name}, float -0 and {length} of +0", name, -0.0, plus)
            ties.call(f"{name}, mixed, {length}", name, mixed_a[:length], mixed_b[:length])
    tie_scalars = Case(
        "pvlib/npmath/numpy_scalars_zero_ties",
        numpy_scalars,
        "np.fmax, np.fmin, np.maximum and np.minimum of two numpy float scalars that are "
        "zeros of different sign: np.fmax and np.fmin give a, np.maximum and np.minimum "
        "give b.",
    )
    for name in ("fmax", "fmin", "maximum", "minimum"):
        tie_scalars.call(f"{name}, +0 and -0", name, 0.0, -0.0)
        tie_scalars.call(f"{name}, -0 and +0", name, -0.0, 0.0)

    power = Case(
        "pvlib/npmath/numpy_power",
        numpy_power,
        "x ** exponent of an array for the exponents of the PV model and the exponents "
        "numpy has own loops for: 2 is the product x * x, 0.5 is sqrt, -1 is 1 / x, 1 is "
        "x and 0 is 1, every other exponent is pow of the C library. Values for which "
        "the own loops and pow differ, the values of the review of the port, edges "
        "(infinities, zeros of both signs, NaN, negative and subnormal bases), and "
        "exponent arrays that are not one broadcast value, which are pow for every "
        "exponent.",
    )
    power_scalars = Case(
        "pvlib/npmath/numpy_power_scalars",
        numpy_power_scalars,
        "x ** exponent of numpy scalars for the same inputs as pvlib/npmath/numpy_power: here "
        "every exponent is pow of the C library, 2, 0.5 and -1 too.",
    )
    power_floats = Case(
        "pvlib/npmath/python_power_floats",
        python_power_floats,
        "x ** exponent of Python floats for the positive bases of pvlib/npmath/numpy_power: "
        "pow of the C library for every exponent.",
    )
    base = rng.uniform(0.01, 100.0, SWEEP)
    signed = rng.uniform(-2.0, 2.0, SWEEP)
    for exponent in (2, 3, 4, 5, 10, -1.6364, -1.253, 1 / 0.1902632, 0.190263):
        power.call(f"positive base, {exponent!r}", base, exponent)
        power_scalars.call(f"positive base, {exponent!r}", base, exponent)
        power_floats.call(f"positive base, {exponent!r}", base, exponent)
    for exponent in (2, 3, 4, 5, 6, 7, 8, 9, 10):
        power.call(f"signed base, {exponent!r}", signed, exponent)
        power_scalars.call(f"signed base, {exponent!r}", signed, exponent)
    # About one value in 1200 has a square that pow rounds the other way.
    candidates = rng.uniform(-100.0, 100.0, 200000)
    unlike = np.array([value * value != math.pow(value, 2.0) for value in candidates])
    special = candidates[unlike][:64]
    if len(special) < 64:
        raise RuntimeError("too few values whose square differs from pow")
    power.call("squares that pow rounds the other way", special, 2)
    power_scalars.call("squares that pow rounds the other way", special, 2)
    power_floats.call("squares that pow rounds the other way", special, 2)
    for exponent in (0.5, -1, 1, 0, 2.0, 4.0, -2.0, 1.5, -0.5):
        power.call(f"positive base, {exponent!r}", base, exponent)
        power_scalars.call(f"positive base, {exponent!r}", base, exponent)
        power_floats.call(f"positive base, {exponent!r}", base, exponent)
    candidates = rng.uniform(0.01, 1000.0, 200000)
    for exponent, own in ((0.5, math.sqrt), (-1, lambda value: 1.0 / value)):
        unlike = np.array([own(value) != math.pow(value, exponent) for value in candidates])
        special = candidates[unlike][:64]
        if len(special) < 64:
            raise RuntimeError(f"too few values whose power {exponent} differs from pow")
        label = f"power {exponent!r} that pow rounds the other way"
        power.call(label, special, exponent)
        power_scalars.call(label, special, exponent)
        power_floats.call(label, special, exponent)
    review = {2: "4079e9f615c09e1c", 0.5: "407ff10e08e61058", -1: "40781e732de182c1"}
    for exponent, bits in review.items():
        value = np.array(struct.unpack(">d", bytes.fromhex(bits)))
        power.call(f"value of the review, {exponent!r}", value, exponent)
        power_scalars.call(f"value of the review, {exponent!r}", value, exponent)
        power_floats.call(f"value of the review, {exponent!r}", value, exponent)
    edges = np.array(
        [-np.inf, np.inf, -0.0, 0.0, np.nan, -1.0, -2.5, 5e-324, 1e-310, 1e-200, 1e200, 1.0]
    )
    with np.errstate(all="ignore"):
        for exponent in (2, 0.5, -1, 1, 0, 3, 1.5, -2.0):
            power.call(f"edges, {exponent!r}", edges, exponent)
            power_scalars.call(f"edges, {exponent!r}", edges, exponent)
    for exponent in (2.0, 0.5, -1.0):
        power.call(f"exponent array of {exponent!r}", base, np.full(SWEEP, exponent))
    return [unary, scalars, binary, ties, tie_scalars, power, power_scalars, power_floats]


# -------------------------------------------------------------------------------- spa


def spa_terms(unixtime: np.ndarray, delta_t: float) -> dict[str, np.ndarray]:
    """Return the terms of ``pvlib.spa.solar_position_numpy`` that only depend on the time."""
    jd = spa.julian_day(unixtime)
    jde = spa.julian_ephemeris_day(jd, delta_t)
    jc = spa.julian_century(jd)
    jce = spa.julian_ephemeris_century(jde)
    jme = spa.julian_ephemeris_millennium(jce)
    radius = spa.heliocentric_radius_vector(jme)
    longitude = spa.heliocentric_longitude(jme)
    latitude = spa.heliocentric_latitude(jme)
    theta = spa.geocentric_longitude(longitude)
    beta = spa.geocentric_latitude(latitude)
    x0 = spa.mean_elongation(jce)
    x1 = spa.mean_anomaly_sun(jce)
    x2 = spa.mean_anomaly_moon(jce)
    x3 = spa.moon_argument_latitude(jce)
    x4 = spa.moon_ascending_longitude(jce)
    nutation = np.empty((2, len(x0)))
    spa.longitude_obliquity_nutation(jce, x0, x1, x2, x3, x4, nutation)
    epsilon0 = spa.mean_ecliptic_obliquity(jme)
    epsilon = spa.true_ecliptic_obliquity(epsilon0, nutation[1])
    delta_tau = spa.aberration_correction(radius)
    lamd = spa.apparent_sun_longitude(theta, nutation[0], delta_tau)
    v0 = spa.mean_sidereal_time(jd, jc)
    v = spa.apparent_sidereal_time(v0, nutation[0], epsilon)
    alpha = spa.geocentric_sun_right_ascension(lamd, epsilon, beta)
    delta = spa.geocentric_sun_declination(lamd, epsilon, beta)
    mean_longitude = spa.sun_mean_longitude(jme)
    return {
        "julian_day": jd,
        "julian_ephemeris_millennium": jme,
        "heliocentric_radius_vector": radius,
        "heliocentric_longitude": longitude,
        "heliocentric_latitude": latitude,
        "mean_elongation": x0,
        "mean_anomaly_sun": x1,
        "mean_anomaly_moon": x2,
        "moon_argument_latitude": x3,
        "moon_ascending_longitude": x4,
        "longitude_nutation": nutation[0],
        "obliquity_nutation": nutation[1],
        "mean_ecliptic_obliquity": epsilon0,
        "true_ecliptic_obliquity": epsilon,
        "apparent_sun_longitude": lamd,
        "mean_sidereal_time": v0,
        "apparent_sidereal_time": v,
        "geocentric_sun_right_ascension": alpha,
        "geocentric_sun_declination": delta,
        "sun_mean_longitude": mean_longitude,
        "equation_of_time": spa.equation_of_time(mean_longitude, alpha, nutation[0], epsilon),
    }


def spa_function(name: str, arguments: list[Any]) -> np.ndarray:
    """Return a function of ``pvlib.spa`` (numpy code path) of the arguments."""
    return np.asarray(getattr(spa, name)(*arguments))


def _bits(*patterns: str) -> np.ndarray:
    """Return the floats of big-endian hexadecimal bit patterns."""
    return np.array([struct.unpack(">d", bytes.fromhex(pattern))[0] for pattern in patterns])


def _spa_cases() -> list[Case]:
    rng = _rng(2)
    rough = rng.uniform(946684800.0, 2524608000.0, SWEEP)
    terms = Case(
        "pvlib/spa/spa_terms",
        spa_terms,
        "The geocentric terms of pvlib.spa.solar_position_numpy, each computed by its "
        "function of pvlib.spa in the order of that function. Times are random floats "
        f"between 2000 and 2050 with full mantissas (seed {SEED}), and the days around "
        "1970 and 2000 where terms change sign.",
    )
    terms.call("2000 to 2050, delta_t 67", rough, 67.0)
    terms.call("2000 to 2050, delta_t 69.184", rough, 69.184)
    terms.call(
        "around the epochs",
        np.array([0.0, -86400.0, 86400.5, 946727935.816, 946728000.0, 946684800.0, 4102444800.0]),
        67.0,
    )

    position = Case(
        "pvlib/spa/solar_position",
        spa.solar_position,
        "pvlib.spa.solar_position (numpy code path) for the observers of the target: rows "
        "apparent zenith, zenith, apparent elevation, elevation, azimuth, equation of "
        "time. Random times with full mantissas, pressure in millibar, the temperature "
        "as a scalar and as an array with one value per time.",
    )
    for name, latitude, longitude, altitude in OBSERVERS:
        pressure = atmosphere.alt2pres(altitude) / 100
        position.call(
            f"{name}, 12 degrees", rough, latitude, longitude, altitude, pressure, 12, 67.0, 0.5667
        )
    temperatures = rng.uniform(-35.0, 45.0, SWEEP)
    position.call(
        "Berlin, temperature per time",
        rough,
        52.52,
        13.405,
        34.0,
        1009.25,
        temperatures,
        67.0,
        0.5667,
    )
    position.call(
        "Svalbard, temperature per time, other refraction",
        rough,
        78.2232,
        15.6267,
        12.0,
        1011.8,
        temperatures,
        69.184,
        0.6,
    )
    functions = Case(
        "pvlib/spa/spa_function",
        spa_function,
        "Functions of pvlib.spa on arrays at inputs where a product and pow, or a "
        "comparison and its strict form, differ: the review of the port found them.",
    )
    functions.call("heliocentric_longitude", "heliocentric_longitude", [_bits("bf31f2ab6743fffe")])
    functions.call(
        "heliocentric_radius_vector", "heliocentric_radius_vector", [_bits("bfd328fda30a906d")]
    )
    functions.call(
        "refraction at the elevation where it starts",
        "atmospheric_refraction_correction",
        [1010.0, 12.0, _bits("bfeaaaf78feef5ec"), 0.5667],
    )
    return [terms, position, functions]


# ----------------------------------------------------------------------- solarposition


def get_solarposition(
    unix_seconds: np.ndarray,
    latitude: float,
    longitude: float,
    altitude: Any,
    pressure: Any,
    temperature: Any,
) -> dict[str, np.ndarray]:
    """Return the columns of ``pvlib.solarposition.get_solarposition`` for a UTC index.

    An array of temperatures is passed as a series on that index, as ModelChain does.
    """
    times = _index(unix_seconds)
    if isinstance(temperature, np.ndarray):
        temperature = pd.Series(temperature, index=times)
    return _columns(
        solarposition.get_solarposition(
            times,
            latitude,
            longitude,
            altitude=altitude,
            pressure=pressure,
            temperature=temperature,
        )
    )


def _refraction_latitudes(unix_seconds: np.ndarray, longitude: float) -> tuple[float, float]:
    """Return two neighbouring latitudes between which pvlib starts to apply refraction.

    At the first one the sun is, at the time given, just below the elevation of
    ``-(0.26667 + atmos_refract)`` degrees and gets no refraction, at the second one
    it is just above.
    """
    times = _index(unix_seconds)

    def refracted(latitude: float) -> bool:
        position = solarposition.get_solarposition(times, latitude, longitude)
        return bool(position["apparent_elevation"].iloc[0] > position["elevation"].iloc[0])

    low, high = 60.0, 70.0
    if refracted(low) or not refracted(high):
        raise RuntimeError("the sun does not cross the horizon between the latitudes")
    while True:
        middle = 0.5 * (low + high)
        if middle in (low, high):
            return low, high
        if refracted(middle):
            high = middle
        else:
            low = middle


def _solarposition_cases() -> list[Case]:
    rng = _rng(3)
    case = Case(
        "pvlib/solarposition/get_solarposition",
        get_solarposition,
        "pvlib.solarposition.get_solarposition with the default method nrel_numpy on a "
        "UTC index built from whole seconds. Days of 2026 on a 15 minute grid (solstices, "
        "equinox) and random times, for each observer; altitude and pressure given or "
        "left to the function (None), the temperature as scalar and per time. Two "
        "neighbouring latitudes between which the sun crosses the elevation below which "
        "no refraction is applied.",
    )
    for name, latitude, longitude, altitude in OBSERVERS:
        for day in (80, 172, 355):
            case.call(
                f"{name}, day {day}, defaults", _grid(day), latitude, longitude, None, None, 12.0
            )
        case.call(
            f"{name}, random times, altitude",
            _random_times(rng, 96),
            latitude,
            longitude,
            altitude,
            None,
            12.0,
        )
    times = _random_times(rng, 96)
    case.call("Berlin, pressure only", times, 52.52, 13.405, None, 95000.0, 12.0)
    case.call("Berlin, altitude and pressure", times, 52.52, 13.405, 34.0, 100800.0, 3.5)
    case.call(
        "Berlin, temperature per time",
        times,
        52.52,
        13.405,
        34.0,
        None,
        rng.uniform(-25.0, 40.0, len(times)),
    )
    case.call(
        "Berlin, temperature with NaN",
        _grid(172, steps=8, minutes=180),
        52.52,
        13.405,
        34.0,
        None,
        np.array([10.0, np.nan, 12.5, -273.0, 20.0, np.inf, 15.0, 0.0]),
    )
    # Midnight of the summer solstice: the sun grazes the horizon near the polar circle.
    midnight = _grid(172, steps=1, minutes=15) + 23 * 3600 + 6 * 60
    below, above = _refraction_latitudes(midnight, 13.405)
    case.call(
        "last latitude without refraction at midnight", midnight, below, 13.405, None, None, 12.0
    )
    case.call(
        "first latitude with refraction at midnight", midnight, above, 13.405, None, None, 12.0
    )
    return [case]


# -------------------------------------------------------------------------- atmosphere


def alt2pres_each(altitude: np.ndarray) -> np.ndarray:
    """Return ``pvlib.atmosphere.alt2pres`` of each altitude as a Python float."""
    return np.array([atmosphere.alt2pres(float(value)) for value in altitude])


def pres2alt_each(pressure: np.ndarray) -> np.ndarray:
    """Return ``pvlib.atmosphere.pres2alt`` of each pressure as a Python float."""
    return np.array([atmosphere.pres2alt(float(value)) for value in pressure])


def get_relative_airmass(zenith: np.ndarray, model: str) -> np.ndarray:
    """Return ``pvlib.atmosphere.get_relative_airmass`` of a series of zenith angles."""
    return atmosphere.get_relative_airmass(pd.Series(zenith), model).to_numpy(copy=True)


def get_absolute_airmass(airmass_relative: np.ndarray, pressure: float) -> np.ndarray:
    """Return ``pvlib.atmosphere.get_absolute_airmass`` of a series."""
    return atmosphere.get_absolute_airmass(pd.Series(airmass_relative), pressure).to_numpy(
        copy=True
    )


def _atmosphere_cases() -> list[Case]:
    rng = _rng(4)
    alt2pres = Case(
        "pvlib/atmosphere/alt2pres_each",
        alt2pres_each,
        "pvlib.atmosphere.alt2pres of Python floats: random altitudes from the Dead Sea to "
        "above every PV plant, the altitudes of the observers and of the altitude grid "
        "of pvlib (steps of 28 m from -450 m). Above 44331.514 m Python returns a complex "
        "number; that is not recorded.",
    )
    alt2pres.call("random", rng.uniform(-450.0, 6600.0, SWEEP))
    alt2pres.call("grid", np.arange(255, dtype="float64") * 28.0 - 450.0)
    alt2pres.call("top of the model and sea level", np.array([44331.514, 44331.0, 0.0, -0.0]))
    pres2alt = Case(
        "pvlib/atmosphere/pres2alt_each",
        pres2alt_each,
        "pvlib.atmosphere.pres2alt of Python floats: random pressures in pascal.",
    )
    pres2alt.call("random", rng.uniform(40000.0, 108000.0, SWEEP))

    zenith = np.concatenate(
        [
            rng.uniform(0.0, 90.0, SWEEP - 96),
            rng.uniform(85.0, 95.0, 88),
            [90.0, 90.00000000000001, 89.99999999999999, 0.0, 180.0, -5.0, np.nan, 93.885],
        ]
    )
    relative = Case(
        "pvlib/atmosphere/get_relative_airmass",
        get_relative_airmass,
        "pvlib.atmosphere.get_relative_airmass of a series for the two models the "
        "reference uses: kastenyoung1989 (default) and kasten1966 (inside the DISC "
        "model). Zenith angles up to and beyond the horizon, where the result is NaN.",
    )
    relative.call("kastenyoung1989", zenith, "kastenyoung1989")
    relative.call("kasten1966", zenith, "kasten1966")
    absolute = Case(
        "pvlib/atmosphere/get_absolute_airmass",
        get_absolute_airmass,
        "pvlib.atmosphere.get_absolute_airmass of a series of relative air masses with NaN.",
    )
    airmass = np.concatenate([rng.uniform(1.0, 40.0, SWEEP - 2), [np.nan, np.inf]])
    absolute.call("sea level", airmass, 101325.0)
    absolute.call("La Paz", airmass, atmosphere.alt2pres(3640.0))

    water = Case(
        "pvlib/atmosphere/gueymard94_pw",
        atmosphere.gueymard94_pw,
        "pvlib.atmosphere.gueymard94_pw of arrays, as the weather providers call it: "
        "random temperatures and humidities, the lower bound of 0.1 cm, and values that "
        "are not valid (absolute zero, NaN).",
    )
    water.call("random", rng.uniform(-40.0, 50.0, SWEEP), rng.uniform(0.0, 100.0, SWEEP))
    water.call(
        "edges",
        np.array([-273.15, -300.0, 20.0, 20.0, np.nan, 20.0, -60.0, 60.0]),
        np.array([50.0, 50.0, 0.0, -10.0, 50.0, np.nan, 100.0, 100.0]),
    )
    return [alt2pres, pres2alt, relative, absolute, water]


# -------------------------------------------------------------------------------- tools


def calendar(unix_seconds: np.ndarray) -> dict[str, np.ndarray]:
    """Return the calendar terms pvlib takes from a UTC index."""
    times = _index(unix_seconds)
    return {
        "year": times.year.to_numpy(copy=True).astype("int64"),
        "month": times.month.to_numpy(copy=True).astype("int64"),
        "day": times.day.to_numpy(copy=True).astype("int64"),
        "dayofyear": times.dayofyear.to_numpy(copy=True).astype("int64"),
        "is_leap_year": np.asarray(times.is_leap_year).astype("int64"),
    }


def calendar_of_time_stamps(nanoseconds: np.ndarray, unit: str) -> dict[str, np.ndarray]:
    """Return the calendar terms of an index of time stamps in a unit (``_times``).

    ``unixtime`` holds the float seconds ``pvlib.solarposition._datetime_to_unixtime``
    makes of the index.
    """
    times = _times(nanoseconds, unit)
    return {
        "year": times.year.to_numpy(copy=True).astype("int64"),
        "month": times.month.to_numpy(copy=True).astype("int64"),
        "day": times.day.to_numpy(copy=True).astype("int64"),
        "dayofyear": times.dayofyear.to_numpy(copy=True).astype("int64"),
        "is_leap_year": np.asarray(times.is_leap_year).astype("int64"),
        "unixtime": solarposition._datetime_to_unixtime(times),
    }


def _nanoseconds(text: str) -> int:
    """Return a time stamp written as ISO 8601 in UTC as nanoseconds since 1970."""
    return int(pd.Timestamp(text, tz="UTC").as_unit("ns").value)


def _midnights() -> np.ndarray:
    """Return the nanoseconds around the midnights of year ends and leap days.

    Midnights of 31 December, 1 January, 28 and 29 February and 1 March: the last
    nanosecond before, midnight, the first after, and the times that a shift of 7.5
    minutes moves across midnight.
    """
    days = [
        "1969-12-31", "1970-01-01", "1999-12-31", "2000-02-28", "2000-02-29", "2000-03-01",
        "2023-12-31", "2024-02-28", "2024-02-29", "2024-03-01", "2024-12-31", "2025-02-28",
        "2025-03-01", "2100-02-28", "2100-03-01", "2100-12-31",
    ]  # fmt: skip
    nanoseconds = []
    for day in days:
        midnight = _nanoseconds(day)
        for offset in (-1, 0, 1, 450_000_000_000 - 1, 450_000_000_000, 450_000_000_001):
            nanoseconds += [midnight + offset, midnight - offset]
    return np.array(sorted(set(nanoseconds)), dtype="int64")


def _whole(nanoseconds: np.ndarray, unit: str) -> np.ndarray:
    """Return time stamps rounded down to whole numbers of a unit."""
    tick = {"s": 10**9, "ms": 10**6, "us": 10**3, "ns": 1}[unit]
    return np.asarray(nanoseconds, dtype="int64") // tick * tick


def _time_stamp_cases() -> list[Case]:
    rng = _rng(17)
    calendar_case = Case(
        "pvlib/tools/calendar_of_time_stamps",
        calendar_of_time_stamps,
        "The calendar terms of a UTC DatetimeIndex of each unit (s, ms, us, ns: _times of "
        "the target) and the float seconds pvlib.solarposition._datetime_to_unixtime "
        "makes of it: (index - epoch) / Timedelta('1s'), whose arithmetic depends on the "
        "unit. Times around midnight at year ends and leap days (the last nanosecond "
        "before), the time of review finding H1, and random time stamps with full "
        "fractions over the whole range of 64 bit nanoseconds.",
    )
    midnights = _midnights()
    full = np.concatenate(
        [
            rng.integers(-(2**63) + 2 * 10**10, 2**63 - 2 * 10**10, 500, dtype="int64"),
            rng.integers(946684800 * 10**9, 2524608000 * 10**9, 500, dtype="int64"),
        ]
    )
    for unit in ("s", "ms", "us", "ns"):
        calendar_case.call(f"midnights, {unit}", _whole(midnights, unit), unit)
        calendar_case.call(f"random, {unit}", _whole(full, unit), unit)

    h1 = _nanoseconds("2024-03-01 00:07:29.999999999")
    forecast = Case(
        "pvlib/eos/forecast_geometry_of_time_stamps",
        forecast_geometry_of_time_stamps,
        "pvlib/eos/forecast_geometry of indexes of time stamps with fractions of a second "
        "(_times of the target): the shift by half an interval is applied to the whole "
        "time stamp before pvlib converts it to float seconds, and the day of the year "
        "comes from the shifted time stamp. Review finding H1 (2024-03-01 "
        "00:07:29.999999999 UTC at longitude 180: day 60 after the shift, day 61 from "
        "the float seconds), the last nanoseconds before midnights and random times.",
    )
    forecast.call("H1, ns", np.array([h1], dtype="int64"), "ns", 15, 0.0, 180.0, 0.0)
    forecast.call("H1 in us", _whole(np.array([h1]), "us"), "us", 15, 0.0, 180.0, 0.0)
    forecast.call("midnights, ns", midnights, "ns", 15, 52.52, 13.405, 38.0)
    forecast.call("midnights, us, 60 minutes", _whole(midnights, "us"), "us", 60, 0.0, 180.0, 0)
    randoms = np.sort(rng.integers(946684800 * 10**9, 2524608000 * 10**9, 96, dtype="int64"))
    forecast.call("random, ns", randoms, "ns", 15, -33.8688, 151.2093, 58.0)
    forecast.call("random, us", _whole(randoms, "us"), "us", 15, -33.8688, 151.2093, 58.0)

    h2_minus = _nanoseconds("2004-01-10 13:40:47.095471")
    h2_plus = _nanoseconds("2004-01-10 13:34:38.714434")
    raw = _turbidity_raw(52.52, 13.405)
    physical = Case(
        "pvlib/eos/physical_geometry_of_time_stamps",
        physical_geometry_of_time_stamps,
        "pvlib/eos/physical_geometry of indexes of time stamps with fractions of a "
        "second: the shift of -7.5 minutes is applied to the whole time stamp. Review "
        "finding H2 (2004-01-10 13:40:47.095471 UTC, near 2**30 s, where shifting the "
        "float seconds gives another float), midnights and random times.",
    )
    physical.call("H2, us", np.array([h2_minus], dtype="int64"), "us", 52.52, 13.405, 38.0, raw)
    physical.call("H2, ns", np.array([h2_minus], dtype="int64"), "ns", 52.52, 13.405, 38.0, raw)
    physical.call("midnights, ns", midnights, "ns", 52.52, 13.405, 200, raw)
    physical.call("random, us", _whole(randoms, "us"), "us", 52.52, 13.405, 38.0, raw)

    basis = Case(
        "pvlib/eos/solar_basis_angles_of_time_stamps",
        solar_basis_angles_of_time_stamps,
        "pvlib/eos/solar_basis_angles of indexes of time stamps with fractions of a "
        "second: the shift of +7.5 minutes is applied to the whole time stamp. Review "
        "finding H2 (2004-01-10 13:34:38.714434 UTC), midnights and random times.",
    )
    basis.call("H2, us", np.array([h2_plus], dtype="int64"), "us", 52.52, 13.405)
    basis.call("H2, ns", np.array([h2_plus], dtype="int64"), "ns", 52.52, 13.405)
    basis.call("midnights, ms", _whole(midnights, "ms"), "ms", 0.0, 180.0)
    basis.call("random, ns", randoms, "ns", -33.8688, 151.2093)

    # Review 2, finding 5: pandas adds a duration to an index of nanoseconds with a check
    # of the int64 sum (add_overflowsafe), which raises OverflowError also for a sum that
    # is NaT, the smallest int64.
    shift = 450_000_000_000
    top = 2**63 - 1
    bottom = -(2**63)
    edges = {
        "review 2: the last time that fits, ns": top - shift,
        "review 2: one ns beyond, ns": top - shift + 1,
        "review 2: the largest time, ns": top,
    }
    for label, time in edges.items():
        basis.call(label, np.array([time], dtype="int64"), "ns", 52.52, 13.405)
    edges = {
        "review 2: the first time that fits, ns": bottom + shift + 1,
        "review 2: a difference that is NaT, ns": bottom + shift,
        "review 2: one ns beyond NaT, ns": bottom + shift - 1,
        "review 2: the smallest time, ns": bottom + 1,
    }
    for label, time in edges.items():
        times = np.array([time], dtype="int64")
        physical.call(label, times, "ns", 52.52, 13.405, 38.0, raw)
        forecast.call(label, times, "ns", 15, 0.0, 180.0, 0.0)
    return [calendar_case, forecast, physical, basis]


def _calendar_times(rng: np.random.Generator) -> np.ndarray:
    """Return times around the turns of years and leap days, and random ones."""
    turns = []
    for year in (1970, 1999, 2000, 2024, 2026, 2028, 2100):
        start = int(pd.Timestamp(year=year, month=1, day=1, tz="UTC").timestamp())
        march = int(pd.Timestamp(year=year, month=3, day=1, tz="UTC").timestamp())
        turns += [start - 1, start, start + 86399, march - 86400, march - 1, march]
    return np.concatenate(
        [
            np.array(turns, dtype="int64"),
            np.array([-1, -86400, -86401, 0], dtype="int64"),
            _random_times(rng, 96),
        ]
    )


def _tools_cases() -> list[Case]:
    rng = _rng(5)
    case = Case(
        "pvlib/tools/calendar",
        calendar,
        "Year, month, day, day of the year and leap year flag of a UTC DatetimeIndex, as "
        "pvlib/tools.py:_pandas_to_doy and the Linke turbidity look-up read them: the "
        "turns of years and leap days (2000 is a leap year, 2100 is not), times before "
        "1970 and random times.",
    )
    case.call("turns and random", _calendar_times(rng))
    return [case]


# -------------------------------------------------------------------------- irradiance


def _series(value: Any) -> Any:
    """Return an array as a pandas series and anything else unchanged."""
    return pd.Series(value) if isinstance(value, np.ndarray) else value


def get_extra_radiation(unix_seconds: np.ndarray, solar_constant: float) -> np.ndarray:
    """Return ``pvlib.irradiance.get_extra_radiation`` of a UTC index."""
    return np.array(irradiance.get_extra_radiation(_index(unix_seconds), solar_constant))


def aoi(
    surface_tilt: Any, surface_azimuth: Any, solar_zenith: np.ndarray, solar_azimuth: np.ndarray
) -> dict[str, np.ndarray]:
    """Return ``pvlib.irradiance.aoi`` and ``aoi_projection`` of series of sun positions."""
    arguments = (
        _series(surface_tilt),
        _series(surface_azimuth),
        pd.Series(solar_zenith),
        pd.Series(solar_azimuth),
    )
    return {
        "aoi": irradiance.aoi(*arguments).to_numpy(copy=True),
        "aoi_projection": irradiance.aoi_projection(*arguments).to_numpy(copy=True),
    }


def get_ground_diffuse(surface_tilt: Any, ghi: np.ndarray, albedo: Any) -> np.ndarray:
    """Return ``pvlib.irradiance.get_ground_diffuse`` of a series of irradiances."""
    return irradiance.get_ground_diffuse(
        _series(surface_tilt), pd.Series(ghi), _series(albedo)
    ).to_numpy(copy=True)


def get_sky_diffuse(
    surface_tilt: Any,
    surface_azimuth: Any,
    sky: dict[str, np.ndarray],
    model: str,
) -> np.ndarray:
    """Return ``pvlib.irradiance.get_sky_diffuse`` of series, as the reference calls it."""
    return np.array(
        irradiance.get_sky_diffuse(
            _series(surface_tilt),
            _series(surface_azimuth),
            pd.Series(sky["solar_zenith"]),
            pd.Series(sky["solar_azimuth"]),
            pd.Series(sky["dni"]),
            pd.Series(sky["ghi"]),
            pd.Series(sky["dhi"]),
            dni_extra=pd.Series(sky["dni_extra"]),
            airmass=pd.Series(sky["airmass"]),
            model=model,
        )
    )


def get_total_irradiance(
    surface_tilt: Any,
    surface_azimuth: Any,
    sky: dict[str, np.ndarray],
    albedo: Any,
    model: str,
) -> dict[str, np.ndarray]:
    """Return the columns of ``pvlib.irradiance.get_total_irradiance`` of series."""
    return _columns(
        irradiance.get_total_irradiance(
            _series(surface_tilt),
            _series(surface_azimuth),
            pd.Series(sky["solar_zenith"]),
            pd.Series(sky["solar_azimuth"]),
            pd.Series(sky["dni"]),
            pd.Series(sky["ghi"]),
            pd.Series(sky["dhi"]),
            dni_extra=pd.Series(sky["dni_extra"]),
            airmass=pd.Series(sky["airmass"]),
            albedo=_series(albedo),
            model=model,
        )
    )


def poa_components(
    aoi_: np.ndarray, dni: np.ndarray, poa_sky_diffuse: np.ndarray, poa_ground_diffuse: np.ndarray
) -> dict[str, np.ndarray]:
    """Return the columns of ``pvlib.irradiance.poa_components`` of series."""
    return _columns(
        irradiance.poa_components(
            pd.Series(aoi_),
            pd.Series(dni),
            pd.Series(poa_sky_diffuse),
            pd.Series(poa_ground_diffuse),
        )
    )


def clearness_index(
    ghi: np.ndarray,
    solar_zenith: np.ndarray,
    extra_radiation: np.ndarray,
    min_cos_zenith: float,
    max_clearness_index: float,
) -> np.ndarray:
    """Return ``pvlib.irradiance.clearness_index`` of series."""
    return irradiance.clearness_index(
        pd.Series(ghi),
        pd.Series(solar_zenith),
        pd.Series(extra_radiation),
        min_cos_zenith,
        max_clearness_index,
    ).to_numpy(copy=True)


def disc_kn(
    clearness: np.ndarray, airmass: np.ndarray, max_airmass: float
) -> dict[str, np.ndarray]:
    """Return ``pvlib.irradiance._disc_kn`` of series: transmittance and limited air mass."""
    kn, am = irradiance._disc_kn(pd.Series(clearness), pd.Series(airmass), max_airmass=max_airmass)
    return {"kn": np.array(kn), "airmass": np.array(am)}


def disc(
    ghi: np.ndarray, solar_zenith: np.ndarray, unix_seconds: np.ndarray, pressure: float
) -> dict[str, np.ndarray]:
    """Return the columns of ``pvlib.irradiance.disc`` of series on a UTC index."""
    times = _index(unix_seconds)
    return _columns(
        irradiance.disc(
            pd.Series(ghi, index=times), pd.Series(solar_zenith, index=times), times, pressure
        )
    )


def _sky(rng: np.random.Generator, count: int) -> dict[str, np.ndarray]:
    """Return random sun positions and irradiances with full mantissas.

    The last rows are edges: the sun at and below the horizon, no irradiance at all,
    diffuse without global irradiance, NaN in each input.
    """
    nan = np.nan
    edges = np.array(
        [
            # zenith, azimuth, dni, ghi, dhi, dni_extra
            [90.0, 180.0, 0.0, 0.0, 0.0, 1361.0],
            [90.0, 270.0, 15.0, 8.0, 8.0, 1361.0],
            [96.5, 300.0, 0.0, 0.0, 0.0, 1361.0],
            [130.0, 0.0, 0.0, 0.0, 0.0, 1400.0],
            [45.0, 180.0, 0.0, 0.0, 0.0, 1361.0],
            [45.0, 180.0, 0.0, 0.0, 50.0, 1361.0],
            [45.0, 180.0, 800.0, 600.0, 0.0, 1361.0],
            [0.0, 0.0, 900.0, 1000.0, 100.0, 1361.0],
            [60.0, 90.0, nan, 400.0, 100.0, 1361.0],
            [60.0, 90.0, 500.0, nan, 100.0, 1361.0],
            [60.0, 90.0, 500.0, 400.0, nan, 1361.0],
            [nan, 90.0, 500.0, 400.0, 100.0, 1361.0],
            [60.0, nan, 500.0, 400.0, 100.0, 1361.0],
            [60.0, 90.0, 500.0, 400.0, 100.0, nan],
            [89.9, 181.0, 1.0e-3, 2.0e-3, 2.0e-3, 1361.0],
            [20.0, 200.0, 1100.0, 150.0, 20.0, 1325.0],
        ]
    )
    plain = count - len(edges)
    zenith = np.concatenate(
        [rng.uniform(0.0, 89.0, plain - plain // 4), rng.uniform(80.0, 120.0, plain // 4)]
    )
    sky = {
        "solar_zenith": np.concatenate([zenith, edges[:, 0]]),
        "solar_azimuth": np.concatenate([rng.uniform(0.0, 360.0, plain), edges[:, 1]]),
        "dni": np.concatenate([rng.uniform(0.0, 1000.0, plain), edges[:, 2]]),
        "ghi": np.concatenate([rng.uniform(0.0, 1100.0, plain), edges[:, 3]]),
        "dhi": np.concatenate([rng.uniform(0.0, 500.0, plain), edges[:, 4]]),
        "dni_extra": np.concatenate([rng.uniform(1320.0, 1415.0, plain), edges[:, 5]]),
    }
    sky["airmass"] = atmosphere.get_relative_airmass(sky["solar_zenith"])
    return sky


SKY_MODELS = ("isotropic", "klucher", "haydavies", "reindl", "king", "perez")

# Tilt and azimuth of the fixed surfaces: flat, the test plane of the reference, a
# facade, and angles with full mantissas.
SURFACES = ((0.0, 180.0), (30.0, 180.0), (90.0, 90.0), (37.123456789, 251.987654321))


def _irradiance_cases() -> list[Case]:
    rng = _rng(6)
    extra = Case(
        "pvlib/irradiance/get_extra_radiation",
        get_extra_radiation,
        "pvlib.irradiance.get_extra_radiation (method spencer) of a UTC index: the day "
        "of the year is the one in UTC. Every day of the leap year 2024, the turns of "
        "years, and the solar constants of the model chain (1366.1) and of the DISC "
        "model (1370).",
    )
    year = (
        int(pd.Timestamp(year=2024, month=1, day=1, tz="UTC").timestamp())
        + np.arange(366, dtype="int64") * 86400
    )
    extra.call("every day of 2024", year + 43200, 1366.1)
    extra.call("every day of 2024, DISC", year + 86399, 1370.0)
    extra.call("turns and random", _calendar_times(rng), 1366.1)

    count = 192
    sky = _sky(rng, count)
    tilts = np.concatenate([rng.uniform(0.0, 90.0, count - 3), [0.0, 90.0, 180.0]])
    azimuths = rng.uniform(0.0, 360.0, count)

    angle = Case(
        "pvlib/irradiance/aoi",
        aoi,
        "pvlib.irradiance.aoi and aoi_projection of series of sun positions, for fixed "
        "surfaces (Python floats) and for surfaces that move (series, the trackers of the "
        f"reference). {count} sun positions, seed {SEED}, with the edges of _sky.",
    )
    for tilt, azimuth in SURFACES:
        angle.call(
            f"fixed {tilt!r}/{azimuth!r}", tilt, azimuth, sky["solar_zenith"], sky["solar_azimuth"]
        )
    angle.call("tilt per time", tilts, 180.0, sky["solar_zenith"], sky["solar_azimuth"])
    angle.call(
        "tilt and azimuth per time", tilts, azimuths, sky["solar_zenith"], sky["solar_azimuth"]
    )
    angle.call(
        "sun in the surface normal and behind the surface",
        30.0,
        180.0,
        np.array([30.0, 30.0, 150.0, 60.0, 0.0]),
        np.array([180.0, 0.0, 0.0, 180.0, 77.0]),
    )

    ground = Case(
        "pvlib/irradiance/get_ground_diffuse",
        get_ground_diffuse,
        "pvlib.irradiance.get_ground_diffuse of a series of global irradiances: albedo "
        "as a float (local model) and per time (column of the model chain), tilt fixed "
        "and per time.",
    )
    albedos = rng.uniform(0.05, 0.9, count)
    for tilt, _ in SURFACES:
        ground.call(f"tilt {tilt!r}, albedo 0.2", tilt, sky["ghi"], 0.2)
        ground.call(f"tilt {tilt!r}, albedo per time", tilt, sky["ghi"], albedos)
    ground.call("tilt per time", tilts, sky["ghi"], 0.25)

    diffuse = Case(
        "pvlib/irradiance/get_sky_diffuse",
        get_sky_diffuse,
        "pvlib.irradiance.get_sky_diffuse of series for the six models the reference "
        "offers (isotropic, klucher, haydavies, reindl, king, perez with the "
        "coefficients allsitescomposite1990), each with fixed and moving surfaces. The "
        "relative air mass is the one of the zenith angle, NaN below the horizon. A "
        "model pvlib does not know raises; the name in the message is lowered by "
        "str.lower() of Python 3.13 (letters of Unicode 15.1, a final sigma), which "
        "also selects the model (the Kelvin sign U+212A of a name is k).",
    )
    total = Case(
        "pvlib/irradiance/get_total_irradiance",
        get_total_irradiance,
        "The columns of pvlib.irradiance.get_total_irradiance of series for the same "
        "inputs as pvlib/irradiance/get_sky_diffuse, with the albedo as a float and per "
        "time.",
    )
    for model in SKY_MODELS:
        for tilt, azimuth in SURFACES:
            diffuse.call(f"{model}, fixed {tilt!r}/{azimuth!r}", tilt, azimuth, sky, model)
        diffuse.call(f"{model}, moving", tilts, azimuths, sky, model)
        total.call(f"{model}, fixed 30/180, albedo 0.2", 30.0, 180.0, sky, 0.2, model)
        total.call(f"{model}, moving, albedo per time", tilts, azimuths, sky, albedos, model)
    diffuse.call("upper case name", 30.0, 180.0, sky, "HayDavies")
    diffuse.call("unknown model", 30.0, 180.0, sky, "liujordan")
    # Names lowered by str.lower() of Python 3.13: letters whose lower case Rust's tables
    # of another Unicode version give otherwise, a final sigma, the Kelvin sign.
    for name in (
        "\u1c89",
        "\ua7cb",
        "\u039f\u0394\u039f\u03a3",
        "\u03a3A.",
        "\u212aing",
        "KLUCHER",
    ):
        diffuse.call(f"model {name!r}", 30.0, 180.0, sky, name)

    components = Case(
        "pvlib/irradiance/poa_components",
        poa_components,
        "The columns of pvlib.irradiance.poa_components of series: angles of incidence "
        "up to 180 degrees, where the beam is cut at zero, and NaN.",
    )
    components.call(
        "random",
        np.concatenate(
            [rng.uniform(0.0, 180.0, count - 4), [90.0, 0.0, np.nan, 89.99999999999999]]
        ),
        sky["dni"],
        rng.uniform(0.0, 400.0, count),
        rng.uniform(0.0, 80.0, count),
    )

    clearness = Case(
        "pvlib/irradiance/clearness_index",
        clearness_index,
        "pvlib.irradiance.clearness_index of series with the limits of the DISC model "
        "(0.065, 1) and the defaults of the function (0.065, 2).",
    )
    clearness.call("DISC", sky["ghi"], sky["solar_zenith"], sky["dni_extra"], 0.065, 1.0)
    clearness.call("defaults", sky["ghi"] * 3.0, sky["solar_zenith"], sky["dni_extra"], 0.065, 2.0)
    clearness.call(
        "negative irradiance", -sky["ghi"], sky["solar_zenith"], sky["dni_extra"], 0.065, 1.0
    )

    kn = Case(
        "pvlib/irradiance/disc_kn",
        disc_kn,
        "pvlib.irradiance._disc_kn of series: clearness indexes on both sides of 0.6 and "
        "at it, air masses beyond the limit of 12 and NaN.",
    )
    kn.call(
        "random",
        np.concatenate(
            [rng.uniform(0.0, 1.0, count - 5), [0.6, 0.6000000000000001, 0.0, 1.0, np.nan]]
        ),
        np.concatenate([rng.uniform(0.6, 40.0, count - 3), [12.0, np.nan, 5.0]]),
        12.0,
    )

    disc_case = Case(
        "pvlib/irradiance/disc",
        disc,
        "The columns of pvlib.irradiance.disc of series on a UTC index, as "
        "estimate_irradiance_from_cloud_cover calls it (pressure 101325 Pa): days of "
        "2026 in Berlin with the zenith of the sun and a global irradiance from a clear "
        "sky scaled by random factors, and random inputs with zenith angles beyond 87 "
        "degrees, negative irradiance and NaN.",
    )
    for day in (15, 172):
        times = _grid(day, steps=48, minutes=30)
        zenith = solarposition.get_solarposition(_index(times), 52.52, 13.405)["zenith"].to_numpy(
            copy=True
        )
        ghi = np.maximum(0.0, 1050.0 * np.cos(np.radians(zenith))) * rng.uniform(
            0.2, 1.0, len(times)
        )
        disc_case.call(f"Berlin, day {day}", ghi, zenith, times, 101325.0)
    times = _random_times(rng, count)
    ghi = sky["ghi"].copy()
    ghi[:8] = -ghi[:8]
    disc_case.call("random", ghi, sky["solar_zenith"], times, 101325.0)
    disc_case.call(
        "random, La Paz", sky["ghi"], sky["solar_zenith"], times, float(atmosphere.alt2pres(3640.0))
    )
    disc_case.call(
        "zenith 87, the edge of the cut",
        np.array([25.0]),
        np.array([87.0]),
        _grid(100, 1),
        101325.0,
    )
    edge = {
        "solar_zenith": np.array([0.0]),
        "solar_azimuth": np.array([180.0]),
        "dni": np.array([6.5]),
        "ghi": np.array([106.5]),
        "dhi": np.array([100.0]),
        "dni_extra": np.array([1366.1]),
        "airmass": np.array([1.0]),
    }
    diffuse.call("perez, clearness at the edge of the first bin", 30.0, 180.0, edge, "perez")
    return [extra, angle, ground, diffuse, total, components, clearness, kn, disc_case]


# --------------------------------------------------- iam, temperature, inverter, pvwatts


def iam_physical(aoi_: np.ndarray) -> np.ndarray:
    """Return ``pvlib.iam.physical`` of a series with the defaults of the function."""
    return iam.physical(pd.Series(aoi_)).to_numpy(copy=True)


def iam_ashrae(aoi_: np.ndarray) -> np.ndarray:
    """Return ``pvlib.iam.ashrae`` of a series with the default ``b``."""
    return iam.ashrae(pd.Series(aoi_)).to_numpy(copy=True)


def sapm_cell(
    poa_global: np.ndarray, temp_air: np.ndarray, wind_speed: np.ndarray, parameters: str
) -> np.ndarray:
    """Return ``pvlib.temperature.sapm_cell`` of series for a named parameter set."""
    return temperature.sapm_cell(
        pd.Series(poa_global),
        pd.Series(temp_air),
        pd.Series(wind_speed),
        **temperature.TEMPERATURE_MODEL_PARAMETERS["sapm"][parameters],
    ).to_numpy(copy=True)


def temperature_parameters() -> dict[str, dict[str, float]]:
    """Return the parameter sets of the SAPM temperature model the reference uses.

    pvlib holds ``deltaT`` as an int; it is returned as the float of the same value.
    """
    table = temperature.TEMPERATURE_MODEL_PARAMETERS["sapm"]
    names = ("open_rack_glass_glass", "close_mount_glass_glass")
    return {name: {key: float(value) for key, value in table[name].items()} for name in names}


def inverter_sandia(v_dc: np.ndarray, p_dc: np.ndarray, parameters: dict[str, float]) -> np.ndarray:
    """Return ``pvlib.inverter.sandia`` of series of DC voltages and powers."""
    return inverter.sandia(pd.Series(v_dc), pd.Series(p_dc), parameters).to_numpy(copy=True)


def inverter_pvwatts(pdc: np.ndarray, pdc0: float, eta_inv_nom: float) -> np.ndarray:
    """Return ``pvlib.inverter.pvwatts`` of an array of DC powers."""
    return inverter.pvwatts(pdc=pdc, pdc0=pdc0, eta_inv_nom=eta_inv_nom)


def pvwatts_dc(
    effective_irradiance: np.ndarray, temp_cell: np.ndarray, pdc0: float, gamma_pdc: float
) -> np.ndarray:
    """Return ``pvlib.pvsystem.pvwatts_dc`` of series."""
    return pvsystem.pvwatts_dc(
        effective_irradiance=pd.Series(effective_irradiance),
        temp_cell=pd.Series(temp_cell),
        pdc0=pdc0,
        gamma_pdc=gamma_pdc,
    ).to_numpy(copy=True)


# Sandia parameters of two inverters of the CEC database: Sungrow SH25T (the test
# inverter of the reference) and a small micro inverter with a night consumption.
SANDIA_PARAMETERS = ("Paco", "Pdco", "Vdco", "Pso", "C0", "C1", "C2", "C3", "Pnt")


def _sandia_inverters() -> dict[str, dict[str, Any]]:
    """Return the Sandia parameters of inverters of the reference's inverter database.

    The inverter of the reference's tests (from the EMHASS file, with int values), a
    micro inverter of the old library of pvlib and the first inverter without a night
    consumption (``Pnt`` is NaN).
    """
    inverters = _databases()[1]
    no_night_power = str(inverters.columns[inverters.loc["Pnt"].isna().to_numpy(copy=True)][0])
    names = ("Sungrow__SH25T", "ABB__MICRO_0_25_I_OUTD_US_208__208V_", no_night_power)
    return {
        name: {parameter: _plain(inverters[name][parameter]) for parameter in SANDIA_PARAMETERS}
        for name in names
    }


def _component_cases() -> list[Case]:
    rng = _rng(7)
    count = 256
    angles = np.concatenate(
        [
            rng.uniform(0.0, 90.0, count - 72),
            rng.uniform(85.0, 180.0, 64),
            [0.0, 90.0, 89.99999999999999, 90.00000000000001, 180.0, -30.0, -95.0, np.nan],
        ]
    )
    physical = Case(
        "pvlib/iam/iam_physical",
        iam_physical,
        "pvlib.iam.physical of a series with its defaults (n 1.526, K 4, L 0.002), the "
        "incidence angle model of the reference's ModelChain: angles of incidence up to "
        "180 degrees, where the result is 0, negative angles and NaN.",
    )
    physical.call("angles", angles)
    ashrae = Case(
        "pvlib/iam/iam_ashrae",
        iam_ashrae,
        "pvlib.iam.ashrae of a series with the default b of 0.05, the incidence angle "
        "model of the local Akkudoktor forecast, for the angles of pvlib/iam/iam_physical.",
    )
    ashrae.call("angles", angles)

    poa = np.concatenate([rng.uniform(0.0, 1300.0, count - 4), [0.0, -0.0, np.nan, 1000.0]])
    air = np.concatenate([rng.uniform(-40.0, 50.0, count - 4), [-89.2, 56.7, 20.0, np.nan]])
    wind = np.concatenate([rng.uniform(0.0, 25.0, count - 4), [0.0, 60.0, np.nan, 1.0]])
    cell = Case(
        "pvlib/temperature/sapm_cell",
        sapm_cell,
        "pvlib.temperature.sapm_cell of series for the two parameter sets the reference "
        "uses: in-plane irradiance up to 1300 W/m2, air temperatures from -89 to 57 "
        "degrees Celsius, wind up to 60 m/s, NaN in each input.",
    )
    cell.call("free: open_rack_glass_glass", poa, air, wind, "open_rack_glass_glass")
    cell.call("building: close_mount_glass_glass", poa, air, wind, "close_mount_glass_glass")
    parameters = Case(
        "pvlib/temperature/temperature_parameters",
        temperature_parameters,
        "The entries of pvlib.temperature.TEMPERATURE_MODEL_PARAMETERS['sapm'] the reference uses.",
    )
    parameters.call("sapm")

    sandia = Case(
        "pvlib/inverter/inverter_sandia",
        inverter_sandia,
        "pvlib.inverter.sandia of series of DC voltages and powers for the parameters of "
        "three inverters of the reference's database (the one of its tests, a micro "
        "inverter, one whose night consumption Pnt is NaN): powers from below the start "
        "power (night consumption) to above the AC rating (clipped), NaN (which passes "
        "through) and zero.",
    )
    for name, values in _sandia_inverters().items():
        rated = float(values["Pdco"])
        p_dc = np.concatenate(
            [
                rng.uniform(0.0, 1.3 * rated, count - 8),
                [
                    0.0,
                    values["Pso"],
                    np.nextafter(values["Pso"], 0.0),
                    rated,
                    2.0 * rated,
                    np.nan,
                    -5.0,
                    1.0,
                ],
            ]
        )
        v_dc = np.concatenate(
            [
                rng.uniform(0.3 * values["Vdco"], 1.6 * values["Vdco"], count - 3),
                [values["Vdco"], np.nan, 0.0],
            ]
        )
        sandia.call(name, v_dc, p_dc, values)

    pvwatts = Case(
        "pvlib/inverter/inverter_pvwatts",
        inverter_pvwatts,
        "pvlib.inverter.pvwatts of an array of DC powers, as the local Akkudoktor "
        "forecast calls it (pdc0 = paco / eta): powers up to above the limit, zero "
        "(efficiency term without division), tiny powers with a negative efficiency, "
        "negative powers and NaN.",
    )
    for paco, eta in ((10000.0, 0.96), (800.0, 0.9637), (3680.0, 0.975)):
        pdc0 = paco / eta
        pdc = np.concatenate(
            [
                rng.uniform(0.0, 1.4 * pdc0, count - 8),
                [0.0, -0.0, 0.001 * pdc0, 0.006 * pdc0, pdc0, -100.0, np.nan, np.inf],
            ]
        )
        pvwatts.call(f"paco {paco!r}, eta {eta!r}", pdc, pdc0, eta)

    dc = Case(
        "pvlib/pvsystem/pvwatts_dc",
        pvwatts_dc,
        "pvlib.pvsystem.pvwatts_dc of series (temp_ref 25, no Marion correction): "
        "effective irradiance up to 1300 W/m2, cell temperatures from -40 to 90 degrees "
        "Celsius, NaN in each input.",
    )
    irradiance_ = np.concatenate([rng.uniform(0.0, 1300.0, count - 3), [0.0, np.nan, 1000.0]])
    cells = np.concatenate([rng.uniform(-40.0, 90.0, count - 3), [25.0, 30.0, np.nan]])
    for pdc0, gamma in ((9800.0, -0.0037), (410.0, -0.0029), (25000.0, -0.37 / 100.0)):
        dc.call(f"pdc0 {pdc0!r}, gamma {gamma!r}", irradiance_, cells, pdc0, gamma)
    return [physical, ashrae, cell, parameters, sandia, pvwatts, dc]


# ---------------------------------------------------------------------------- tracking


def projected_solar_zenith_angle(
    solar_zenith: np.ndarray, solar_azimuth: np.ndarray, axis_tilt: float, axis_azimuth: float
) -> np.ndarray:
    """Return ``pvlib.shading.projected_solar_zenith_angle`` of arrays."""
    return shading.projected_solar_zenith_angle(
        solar_zenith=solar_zenith,
        solar_azimuth=solar_azimuth,
        axis_tilt=axis_tilt,
        axis_azimuth=axis_azimuth,
    )


def calc_surface_orientation(
    tracker_theta: np.ndarray, axis_tilt: float, axis_azimuth: float
) -> dict[str, np.ndarray]:
    """Return ``pvlib.tracking.calc_surface_orientation`` of an array of rotations."""
    return dict(tracking.calc_surface_orientation(tracker_theta, axis_tilt, axis_azimuth))


def singleaxis(
    apparent_zenith: np.ndarray,
    solar_azimuth: np.ndarray,
    axis_tilt: float,
    axis_azimuth: float,
    max_angle: Any,
) -> dict[str, np.ndarray]:
    """Return the columns of ``pvlib.tracking.singleaxis`` of series, without backtracking."""
    return _columns(
        tracking.singleaxis(
            apparent_zenith=pd.Series(apparent_zenith),
            solar_azimuth=pd.Series(solar_azimuth),
            axis_tilt=axis_tilt,
            axis_azimuth=axis_azimuth,
            max_angle=max_angle,
            backtrack=False,
        )
    )


# Tilt and azimuth of tracker axes: the three of the reference (horizontal north-south,
# horizontal east-west, inclined north-south) and one with full mantissas.
AXES = ((0.0, 0.0), (0.0, 90.0), (30.0, 0.0), (12.3456789, 187.654321))


def _tracking_cases() -> list[Case]:
    rng = _rng(8)
    count = 192
    zenith = np.concatenate(
        [
            rng.uniform(0.0, 90.0, count - 56),
            rng.uniform(88.0, 130.0, 48),
            [0.0, 90.0, 90.00000000000001, 89.99999999999999, 45.0, 45.0, np.nan, 60.0],
        ]
    )
    azimuth = np.concatenate(
        [rng.uniform(0.0, 360.0, count - 8), [0.0, 180.0, 270.0, 90.0, 0.0, 180.0, 120.0, np.nan]]
    )
    projected = Case(
        "pvlib/shading/projected_solar_zenith_angle",
        projected_solar_zenith_angle,
        "pvlib.shading.projected_solar_zenith_angle of arrays for the tracker axes of the "
        "reference: the sun above and below the horizon, in the zenith, along the axis "
        "and NaN.",
    )
    orientation = Case(
        "pvlib/tracking/calc_surface_orientation",
        calc_surface_orientation,
        "pvlib.tracking.calc_surface_orientation of an array of rotations between -180 "
        "and 180 degrees, with 0 (a flat surface takes its azimuth from the axis), the "
        "limits of 90 degrees and NaN.",
    )
    tracker = Case(
        "pvlib/tracking/singleaxis",
        singleaxis,
        "The columns of pvlib.tracking.singleaxis of series with backtrack=False and "
        "max_angle=90, as the local Akkudoktor forecast calls it, and with a limit of 45 "
        "degrees. All columns are NaN while the apparent zenith is above 90 degrees.",
    )
    rotations = np.concatenate(
        [rng.uniform(-180.0, 180.0, count - 6), [0.0, -0.0, 90.0, -90.0, np.nan, 180.0]]
    )
    for tilt, axis in AXES:
        projected.call(f"axis {tilt!r}/{axis!r}", zenith, azimuth, tilt, axis)
        orientation.call(f"axis {tilt!r}/{axis!r}", rotations, tilt, axis)
        tracker.call(f"axis {tilt!r}/{axis!r}, limit 90", zenith, azimuth, tilt, axis, 90)
    tracker.call("axis 0/0, limit 45", zenith, azimuth, 0.0, 0.0, 45)
    tracker.call("axis 30/0, limit 60.5", zenith, azimuth, 30.0, 0.0, 60.5)
    return [projected, orientation, tracker]


# ------------------------------------------------------------------------ single diode


@functools.cache
def _database_folder() -> Path:
    """Return a folder for the databases of the reference, removed when the recording ends."""
    folder = tempfile.TemporaryDirectory(prefix="eos-parity-pvlib-")
    atexit.register(folder.cleanup)
    return Path(folder.name)


@contextmanager
def _database_paths() -> Iterator[None]:
    """Let the reference keep its databases in ``_database_folder`` instead of the data folder."""
    modules = _database_folder() / "cec_modules.pbz2"
    inverters = _database_folder() / "cec_inverters.pbz2"
    with (
        mock.patch.object(reference, "_cec_modules_path", lambda: modules),
        mock.patch.object(reference, "_cec_inverters_path", lambda: inverters),
    ):
        yield


@functools.cache
def _databases() -> tuple[pd.DataFrame, pd.DataFrame]:
    """Return the module and the inverter database the reference builds.

    ``_update_cec_database`` writes them into the data folder of the configuration; here
    it writes into a temporary folder.
    """
    with _database_paths():
        return reference._cec_modules(), reference._cec_inverters()


CEC_PARAMETERS = ("alpha_sc", "a_ref", "I_L_ref", "I_o_ref", "R_sh_ref", "R_s", "Adjust")

DIODE_PARAMETERS = (
    "photocurrent",
    "saturation_current",
    "resistance_series",
    "resistance_shunt",
    "nNsVth",
)


def _first_name(table: pd.DataFrame, parameter: str, value: Any) -> str:
    """Return the name of the first product of a database with a value of a parameter."""
    row = table.loc[parameter].to_numpy(copy=True)
    return str(table.columns[row == value][0])


def _plain(value: Any) -> Any:
    """Return a numpy scalar as the Python number of the same value."""
    return value.item() if isinstance(value, np.generic) else value


def _diode_modules() -> dict[str, dict[str, Any]]:
    """Return the single diode parameters of modules of the reference's database.

    The test module of the reference, modules of the EMHASS file (whole numbers are ints
    there), one that only the database bundled with pvlib holds, thin film technologies
    and the two ends of the range of ``Adjust``.
    """
    modules, _ = _databases()
    names = [
        "AXITEC_AC_410MH_144S",
        "Jinko_Solar_JKM475N_60HL4_V",
        "Hanwha_Q_CELLS_Q_PEAK_L_G5_300W",
    ]
    old = pvsystem.retrieve_sam("CECMod")
    adjust = modules.loc["Adjust"].to_numpy(copy=True).astype(float)
    names += [
        next(
            name
            for name in old.columns
            if name not in pvsystem.retrieve_sam(path=str(_DATA / "cec_modules.csv")).columns
        ),
        _first_name(modules, "Technology", "CdTe"),
        _first_name(modules, "Technology", "CIGS"),
        str(modules.columns[int(np.nanargmin(adjust))]),
        str(modules.columns[int(np.nanargmax(adjust))]),
    ]
    return {name: {key: _plain(modules[name][key]) for key in CEC_PARAMETERS} for name in names}


def lambertw_pvlib(x: np.ndarray) -> np.ndarray:
    """Return ``pvlib.ivtools.utils._lambertw_pvlib`` of an array."""
    return ivtools.utils._lambertw_pvlib(x)


def log_lambertw(logx: np.ndarray) -> np.ndarray:
    """Return ``pvlib.ivtools.utils._log_lambertw`` of an array."""
    return ivtools.utils._log_lambertw(logx)


def lambertw_i_from_v(voltage: np.ndarray, diode: dict[str, np.ndarray]) -> np.ndarray:
    """Return ``pvlib.singlediode._lambertw_i_from_v`` of arrays."""
    return _singlediode._lambertw_i_from_v(voltage, *(diode[name] for name in DIODE_PARAMETERS))


def lambertw_v_from_i(current: np.ndarray, diode: dict[str, np.ndarray]) -> np.ndarray:
    """Return ``pvlib.singlediode._lambertw_v_from_i`` of arrays."""
    return _singlediode._lambertw_v_from_i(current, *(diode[name] for name in DIODE_PARAMETERS))


def _minimum(result: Any) -> dict[str, np.ndarray]:
    """Return the fields of a result of ``find_minimum`` that the port has."""
    return {
        "x": np.asarray(result.x, dtype="float64"),
        "f_x": np.asarray(result.f_x, dtype="float64"),
        "nit": np.asarray(result.nit).astype("int64"),
        "nfev": np.asarray(result.nfev).astype("int64"),
        "status": np.asarray(result.status).astype("int64"),
    }


def find_maximum_power(v_oc: np.ndarray, diode: dict[str, np.ndarray]) -> dict[str, np.ndarray]:
    """Return the search of ``pvlib.singlediode._lambertw`` for the voltage of maximum power."""
    return _minimum(
        find_minimum(
            _singlediode._vmp_opt,
            (-1.0, 0.8 * v_oc, v_oc),
            args=tuple(pd.Series(diode[name]) for name in DIODE_PARAMETERS),
        )
    )


def _objective(x: np.ndarray, center: np.ndarray, kind: str) -> np.ndarray:
    """Return a test function of the minimizer; the Rust test holds the same ones."""
    if kind == "parabola":
        return (x - center) * (x - center)
    if kind == "absolute":
        return np.abs(x - center)
    if kind == "quartic":
        return ((x - center) * (x - center)) * ((x - center) * (x - center)) + 0.25 * x
    if kind == "line":
        return x - center
    if kind == "pole":
        return (x - center) * (x - center) + 1.0 / (x - center)
    raise ValueError(kind)


def find_minimum_of(
    kind: str, x1: np.ndarray, x2: np.ndarray, x3: np.ndarray, center: np.ndarray, maxiter: int
) -> dict[str, np.ndarray]:
    """Return ``scipy.optimize.elementwise.find_minimum`` of a test function."""
    return _minimum(
        find_minimum(
            lambda x, center: _objective(x, center, kind),
            (x1, x2, x3),
            args=(center,),
            maxiter=maxiter,
        )
    )


def calcparams_cec(
    effective_irradiance: np.ndarray, temp_cell: np.ndarray, module: dict[str, Any]
) -> dict[str, np.ndarray]:
    """Return ``pvlib.pvsystem.calcparams_cec`` of series with the defaults of pvlib."""
    out = pvsystem.calcparams_cec(pd.Series(effective_irradiance), pd.Series(temp_cell), **module)
    return {name: values.to_numpy(copy=True) for name, values in zip(DIODE_PARAMETERS, out)}


def calcparams_desoto(
    effective_irradiance: np.ndarray, temp_cell: np.ndarray, module: dict[str, Any]
) -> dict[str, np.ndarray]:
    """Return ``pvlib.pvsystem.calcparams_desoto`` of series with the defaults of pvlib."""
    arguments = {key: value for key, value in module.items() if key != "Adjust"}
    out = pvsystem.calcparams_desoto(
        pd.Series(effective_irradiance), pd.Series(temp_cell), **arguments
    )
    return {name: values.to_numpy(copy=True) for name, values in zip(DIODE_PARAMETERS, out)}


def singlediode(diode: dict[str, np.ndarray]) -> dict[str, np.ndarray]:
    """Return the columns of ``pvlib.pvsystem.singlediode`` of series (method lambertw)."""
    return _columns(pvsystem.singlediode(*(pd.Series(diode[name]) for name in DIODE_PARAMETERS)))


def scale_voltage_current_power(
    data: dict[str, np.ndarray], voltage: int, current: int
) -> dict[str, np.ndarray]:
    """Return the columns of ``pvlib.pvsystem.scale_voltage_current_power`` of a frame."""
    return _columns(
        pvsystem.scale_voltage_current_power(pd.DataFrame(data), voltage=voltage, current=current)
    )


def _cell_conditions(rng: np.random.Generator, count: int) -> tuple[np.ndarray, np.ndarray]:
    """Return effective irradiances and cell temperatures: day, dusk, night and invalid."""
    edges = np.array(
        [
            [0.0, 25.0],
            [0.0, -10.0],
            [-0.0, 10.0],
            [1000.0, 25.0],
            [1.0e-9, 5.0],
            [np.nan, 25.0],
            [800.0, np.nan],
            [-5.0, 20.0],
        ]
    )
    plain = count - len(edges)
    dusk = plain // 4
    irradiance_ = np.concatenate(
        [rng.uniform(0.0, 1300.0, plain - dusk), 10.0 ** rng.uniform(-6.0, 1.0, dusk), edges[:, 0]]
    )
    cells = np.concatenate([rng.uniform(-40.0, 90.0, plain), edges[:, 1]])
    return irradiance_, cells


def _diode_cases() -> list[Case]:
    rng = _rng(9)
    count = 96
    wide = np.concatenate(
        [
            rng.uniform(0.0, 100.0, count),
            10.0 ** rng.uniform(-300.0, 0.0, count // 2),
            10.0 ** rng.uniform(2.0, 300.0, count),
            [
                0.0,
                -0.0,
                100.0,
                np.nextafter(100.0, 200.0),
                np.inf,
                np.nan,
                -0.2,
                -1.0,
                -2.0,
                1.0e-320,
            ],
        ]
    )
    w = Case(
        "pvlib/ivtools/lambertw_pvlib",
        lambertw_pvlib,
        "pvlib.ivtools.utils._lambertw_pvlib of an array: arguments on both sides of 100, "
        "where the method changes, down to subnormal and up to 1e300, and the arguments "
        "without a result (infinite, NaN, below -1/e).",
    )
    w.call("wide", wide)
    log_w = Case(
        "pvlib/ivtools/log_lambertw",
        log_lambertw,
        "pvlib.ivtools.utils._log_lambertw of an array of logarithms: beyond the range of "
        "floats (the reason for the function), small ones, and logarithms up to 0 where "
        "the result is NaN.",
    )
    log_w.call(
        "wide",
        np.concatenate(
            [
                rng.uniform(1.0, 800.0, count),
                10.0 ** rng.uniform(2.0, 12.0, count),
                [1.0, 0.5, 0.0, -3.0, np.inf, np.nan, 1.0000000000000002],
            ]
        ),
    )

    modules = _diode_modules()
    cec = Case(
        "pvlib/pvsystem/calcparams_cec",
        calcparams_cec,
        "pvlib.pvsystem.calcparams_cec of series of effective irradiance and cell "
        "temperature with the defaults of pvlib (EgRef 1.121, dEgdT -0.0002677, 1000 "
        "W/m2, 25 degrees), for modules of the reference's database: the test module, "
        "EMHASS modules (ints), an old module, thin film, and the ends of the range of "
        "Adjust. Results: photocurrent, saturation current, series and shunt resistance, "
        "nNsVth. Irradiance from night (0, infinite shunt resistance) to 1300 W/m2.",
    )
    desoto = Case(
        "pvlib/pvsystem/calcparams_desoto",
        calcparams_desoto,
        "pvlib.pvsystem.calcparams_desoto for the inputs of pvlib/pvsystem/calcparams_cec "
        "without the adjustment of alpha_sc.",
    )
    diode = Case(
        "pvlib/pvsystem/singlediode",
        singlediode,
        "The columns of pvlib.pvsystem.singlediode (method lambertw, the maximum power "
        "point by scipy.optimize.elementwise.find_minimum) of series: the results of "
        "pvlib/pvsystem/calcparams_cec for each module.",
    )
    power = Case(
        "pvlib/singlediode/find_maximum_power",
        find_maximum_power,
        "scipy.optimize.elementwise.find_minimum of pvlib.singlediode._vmp_opt with the "
        "bracket of pvlib.singlediode._lambertw (-1, 0.8 v_oc, v_oc): minimizer, minimum, "
        "iterations, function evaluations and status of each element, for the "
        "parameters and open circuit voltages of pvlib/pvsystem/singlediode.",
    )
    i_from_v = Case(
        "pvlib/singlediode/lambertw_i_from_v",
        lambertw_i_from_v,
        "pvlib.singlediode._lambertw_i_from_v of arrays: voltages from below zero to "
        "above the open circuit voltage for the parameters of each module, and "
        "parameters without series resistance (explicit solution), with a negative one "
        "and with NaN (no solution).",
    )
    v_from_i = Case(
        "pvlib/singlediode/lambertw_v_from_i",
        lambertw_v_from_i,
        "pvlib.singlediode._lambertw_v_from_i of arrays: currents from zero to above the "
        "short circuit current for the parameters of each module; an infinite shunt "
        "resistance (explicit solution), a negative one (NaN), and low irradiance where "
        "the argument of the Lambert W function overflows and its logarithm is used.",
    )
    first: tuple[dict[str, np.ndarray], dict[str, np.ndarray]] | None = None
    for name, module in modules.items():
        irradiance_, cells = _cell_conditions(rng, count)
        parameters = calcparams_cec(irradiance_, cells, module)
        cec.call(name, irradiance_, cells, module)
        desoto.call(name, irradiance_, cells, module)
        diode.call(name, parameters)
        points = singlediode(parameters)
        power.call(name, points["v_oc"], parameters)
        i_from_v.call(name, points["v_oc"] * rng.uniform(-0.2, 1.3, count), parameters)
        v_from_i.call(name, points["i_sc"] * rng.uniform(0.0, 1.2, count), parameters)
        first = first or (parameters, points)

    if first is None:
        raise RuntimeError("no module to take the parameters from")
    parameters, points = first
    special = {name: values.copy() for name, values in parameters.items()}
    special["resistance_series"][: count // 2] = 0.0
    special["resistance_series"][count // 2 : count // 2 + 4] = [-0.1, np.nan, -0.0, 1.0e-12]
    special["resistance_shunt"][::5] = np.inf
    special["resistance_shunt"][1::16] = -200.0
    special["nNsVth"][-3] = np.nan
    special["saturation_current"][-4] = 0.0
    special["photocurrent"][-5] = np.nan
    i_from_v.call("special resistances", points["v_oc"] * rng.uniform(-0.2, 1.3, count), special)
    v_from_i.call("special resistances", points["i_sc"] * rng.uniform(0.0, 1.2, count), special)
    diode.call("special resistances", special)

    scale = Case(
        "pvlib/pvsystem/scale_voltage_current_power",
        scale_voltage_current_power,
        "The columns of pvlib.pvsystem.scale_voltage_current_power of the frame of "
        "pvlib/pvsystem/singlediode, for modules per string and strings per inverter.",
    )
    scale.call("20 modules, 2 strings", points, 20, 2)
    scale.call("1 module, 1 string", points, 1, 1)
    scale.call("7 modules, 3 strings", points, 7, 3)

    minimum = Case(
        "pvlib/scipy/find_minimum_of",
        find_minimum_of,
        "scipy.optimize.elementwise.find_minimum of test functions that the Rust test "
        "repeats (parabola (x-c)^2, absolute |x-c|, quartic (x-c)^4 + x/4, line x-c, "
        "pole (x-c)^2 + 1/(x-c)): minimizer, minimum, iterations, evaluations and status "
        "of each element. Brackets in every order, brackets whose middle point is not "
        "the lowest (status -1), points and values that are not finite (-3), and a "
        "limit of iterations that is reached (-2).",
    )
    size = 48
    centers = rng.uniform(-3.0, 3.0, size)
    left = centers - rng.uniform(0.5, 4.0, size)
    right = centers + rng.uniform(0.5, 4.0, size)
    middle = centers + rng.uniform(-0.4, 0.4, size)
    for kind in ("parabola", "absolute", "quartic"):
        minimum.call(f"{kind}, ordered", kind, left, middle, right, centers, 100)
        minimum.call(f"{kind}, reversed", kind, right, middle, left, centers, 100)
        minimum.call(f"{kind}, middle first", kind, middle, right, left, centers, 100)
        minimum.call(f"{kind}, 6 iterations", kind, left, middle, right, centers, 6)
    minimum.call("parabola, no iteration", "parabola", left, middle, right, centers, 0)
    minimum.call(
        "parabola, minimum outside",
        "parabola",
        left - 20.0,
        middle - 15.0,
        right - 12.0,
        centers,
        100,
    )
    minimum.call("line", "line", left, middle, right, centers, 100)
    minimum.call("pole", "pole", left, middle, right, centers, 100)
    edge_center = np.zeros(8)
    minimum.call(
        "edges",
        "parabola",
        np.array([-1.0, -1.0, np.nan, -1.0, -np.inf, 0.0, -1.0, -1.0e308]),
        np.array([0.0, 0.0, 0.5, np.nan, 0.5, 0.0, -0.0, 0.0]),
        np.array([0.0, 2.0, 1.0, 1.0, 1.0, 0.0, 0.0, 1.0e308]),
        edge_center,
        100,
    )
    return [w, log_w, cec, desoto, diode, power, i_from_v, v_from_i, scale, minimum]


# ------------------------------------------------------------- clear sky and location

_PVLIB_DATA = Path(pvlib.__file__).parent / "data"


def _altitude_raw(latitude: float, longitude: float) -> int:
    """Return the byte of pvlib's ``Altitude.h5`` at the grid cell of a place."""
    row = tools._degrees_to_index(latitude, coordinate="latitude")
    column = tools._degrees_to_index(longitude, coordinate="longitude")
    with h5py.File(_PVLIB_DATA / "Altitude.h5", "r") as file:
        return int(file["Altitude"][row, column])


def _turbidity_raw(latitude: float, longitude: float) -> np.ndarray:
    """Return the twelve bytes of pvlib's ``LinkeTurbidities.h5`` at the grid cell of a place."""
    row = tools._degrees_to_index(latitude, coordinate="latitude")
    column = tools._degrees_to_index(longitude, coordinate="longitude")
    with h5py.File(_PVLIB_DATA / "LinkeTurbidities.h5", "r") as file:
        return np.asarray(file["LinkeTurbidity"][row, column]).astype("int64")


def degrees_to_index_each(degrees: np.ndarray, coordinate: str) -> np.ndarray:
    """Return ``pvlib.tools._degrees_to_index`` of each coordinate as a Python float."""
    return np.array(
        [tools._degrees_to_index(float(value), coordinate) for value in degrees], dtype="int64"
    )


def degrees_to_index(degrees: float, coordinate: str) -> int:
    """Return ``pvlib.tools._degrees_to_index`` of one coordinate."""
    return int(tools._degrees_to_index(degrees, coordinate))


def lookup_altitude(latitude: float, longitude: float, raw: int) -> float:
    """Return ``pvlib.location.lookup_altitude`` as a float.

    ``raw`` is the byte of the altitude file at the grid cell, which the Rust port takes
    as an input because it does not read HDF5. Over the sea pvlib returns the int 0.
    """
    if raw != _altitude_raw(latitude, longitude):
        raise RuntimeError("raw is not the byte of the altitude file")
    return float(location.lookup_altitude(latitude, longitude))


def lookup_linke_turbidity(
    unix_seconds: np.ndarray, latitude: float, longitude: float, raw: np.ndarray
) -> np.ndarray:
    """Return ``pvlib.clearsky.lookup_linke_turbidity`` of a UTC index.

    ``raw`` are the twelve bytes of the turbidity file at the grid cell, which the Rust
    port takes as an input because it does not read HDF5.
    """
    if not np.array_equal(raw, _turbidity_raw(latitude, longitude)):
        raise RuntimeError("raw are not the bytes of the turbidity file")
    return clearsky.lookup_linke_turbidity(_index(unix_seconds), latitude, longitude).to_numpy(
        copy=True
    )


def calendar_month_middles(year: int) -> np.ndarray:
    """Return ``pvlib.clearsky._calendar_month_middles`` of a year."""
    return clearsky._calendar_month_middles(year)


def ineichen(
    apparent_zenith: np.ndarray,
    airmass_absolute: np.ndarray,
    linke_turbidity: np.ndarray,
    altitude: Any,
    dni_extra: np.ndarray,
) -> dict[str, np.ndarray]:
    """Return the columns of ``pvlib.clearsky.ineichen`` of series."""
    return _columns(
        clearsky.ineichen(
            pd.Series(apparent_zenith),
            pd.Series(airmass_absolute),
            pd.Series(linke_turbidity),
            altitude=altitude,
            dni_extra=pd.Series(dni_extra),
        )
    )


def location_get_solarposition(
    unix_seconds: np.ndarray,
    latitude: float,
    longitude: float,
    altitude: float,
    pressure: Any,
    temperature: Any,
) -> dict[str, np.ndarray]:
    """Return the columns of ``pvlib.location.Location.get_solarposition`` for a UTC index."""
    times = _index(unix_seconds)
    if isinstance(temperature, np.ndarray):
        temperature = pd.Series(temperature, index=times)
    place = location.Location(latitude, longitude, altitude=altitude)
    return _columns(place.get_solarposition(times, pressure=pressure, temperature=temperature))


def location_get_airmass(
    unix_seconds: np.ndarray, latitude: float, longitude: float, altitude: float
) -> dict[str, np.ndarray]:
    """Return the columns of ``pvlib.location.Location.get_airmass`` for a UTC index."""
    place = location.Location(latitude, longitude, altitude=altitude)
    return _columns(place.get_airmass(_index(unix_seconds)))


def location_get_clearsky(
    unix_seconds: np.ndarray, latitude: float, longitude: float, altitude: float, raw: np.ndarray
) -> dict[str, np.ndarray]:
    """Return the columns of ``pvlib.location.Location.get_clearsky`` for a UTC index.

    ``raw`` are the bytes of the turbidity file at the grid cell, see lookup_linke_turbidity.
    """
    if not np.array_equal(raw, _turbidity_raw(latitude, longitude)):
        raise RuntimeError("raw are not the bytes of the turbidity file")
    place = location.Location(latitude, longitude, altitude=altitude)
    return _columns(place.get_clearsky(_index(unix_seconds)))


def _location_cases() -> list[Case]:
    rng = _rng(10)
    index = Case(
        "pvlib/tools/degrees_to_index_each",
        degrees_to_index_each,
        "pvlib.tools._degrees_to_index of Python floats: the row (latitude) or column "
        "(longitude) of a place in the grids of pvlib. Random coordinates, the borders "
        "of grid cells (half indexes are rounded to even) and the ends of the ranges, "
        "which are half a cell outside the centres of the last cells and may be missed "
        "by 1e-6 of a cell.",
    )
    borders = np.arange(49, dtype="float64") / 12.0
    index.call("latitude, random", rng.uniform(-90.0, 90.0, SWEEP), "latitude")
    index.call("longitude, random", rng.uniform(-180.0, 180.0, SWEEP), "longitude")
    index.call(
        "latitude, borders",
        np.concatenate([90.0 - borders, borders - 90.0, borders - 2.0]),
        "latitude",
    )
    index.call(
        "longitude, borders",
        np.concatenate([180.0 - borders, borders - 180.0, borders - 2.0]),
        "longitude",
    )
    index.call(
        "latitude, ends", np.array([90.0, -90.0, 90.00000005, -90.00000005, 0.0, -0.0]), "latitude"
    )
    index.call(
        "longitude, ends",
        np.array([180.0, -180.0, 180.00000005, -180.00000005, 0.0, -0.0]),
        "longitude",
    )
    outside = Case(
        "pvlib/tools/degrees_to_index_errors",
        degrees_to_index,
        "pvlib.tools._degrees_to_index of coordinates outside the range by more than "
        "1e-6 of a cell: ValueError with the coordinate formatted by %g (with values "
        "halfway between two of its six digits: 100000.5, -100001.5, 1234.125, 999999.5, "
        "which %g rounds to the even digit); NaN raises the ValueError of int(). The last "
        "call of each axis is just inside.",
    )
    for degrees in (
        90.05,
        91.0,
        -90.0000002,
        -123.456789,
        1.0e20,
        -1.2345e-5 - 90.0,
        np.inf,
        np.nan,
        100000.5,
        -100001.5,
        1234.125,
        90.00000008,
    ):
        outside.call(f"latitude {degrees!r}", degrees, "latitude")
    for degrees in (
        180.05,
        -180.0000002,
        360.0,
        -1234567.0,
        999999.5,
        0.00012345 + 180.0,
        np.nan,
        180.00000008,
    ):
        outside.call(f"longitude {degrees!r}", degrees, "longitude")

    places = [
        *OBSERVERS,
        ("Atlantic", 0.0, -30.0, 0.0),
        ("Dead Sea", 31.5, 35.5, -430.0),
        ("Everest", 27.9881, 86.925, 8849.0),
    ]
    altitude = Case(
        "pvlib/location/lookup_altitude",
        lookup_altitude,
        "pvlib.location.lookup_altitude (as a float) of places on land, on the sea (no "
        "data, altitude 0) and at the ends of the scale. raw is the byte of "
        "pvlib/data/Altitude.h5 at the grid cell: the Rust port takes it as an input.",
    )
    for name, latitude, longitude, _ in places:
        altitude.call(name, latitude, longitude, _altitude_raw(latitude, longitude))

    middles = Case(
        "pvlib/clearsky/calendar_month_middles",
        calendar_month_middles,
        "pvlib.clearsky._calendar_month_middles of a year without and with a leap day.",
    )
    middles.call("2015", 2015)
    middles.call("2016", 2016)

    turbidity = Case(
        "pvlib/clearsky/lookup_linke_turbidity",
        lookup_linke_turbidity,
        "pvlib.clearsky.lookup_linke_turbidity of a UTC index, interpolated between the "
        "middles of the months: every day of 2024 (leap year) and of 2026, and the turns "
        "of years. raw are the bytes of pvlib/data/LinkeTurbidities.h5 at the grid cell: "
        "the Rust port takes them as an input.",
    )
    days_2024 = (
        int(pd.Timestamp(year=2024, month=1, day=1, tz="UTC").timestamp())
        + np.arange(366, dtype="int64") * 86400
    )
    days_2026 = _Y2026 + np.arange(365, dtype="int64") * 86400
    for name, latitude, longitude, _ in OBSERVERS[:4]:
        raw = _turbidity_raw(latitude, longitude)
        turbidity.call(f"{name}, 2024", days_2024 + 43200, latitude, longitude, raw)
        turbidity.call(f"{name}, 2026", days_2026 + 86399, latitude, longitude, raw)
    turbidity.call(
        "Berlin, turns", _calendar_times(rng), 52.52, 13.405, _turbidity_raw(52.52, 13.405)
    )

    count = 192
    zenith = np.concatenate(
        [
            rng.uniform(0.0, 90.0, count - 40),
            rng.uniform(88.0, 110.0, 32),
            [90.0, 0.0, 89.99, np.nan, 60.0, 60.0, 60.0, 95.0],
        ]
    )
    airmass = atmosphere.get_relative_airmass(zenith)
    airmass[-4:] = [np.nan, 2.0, 2.0, 30.0]
    turbidities = np.concatenate([rng.uniform(1.0, 7.0, count - 3), [np.nan, 1.0, 3.0]])
    extra = np.concatenate([rng.uniform(1320.0, 1415.0, count - 2), [np.nan, 1366.1]])
    sky = Case(
        "pvlib/clearsky/ineichen",
        ineichen,
        "The columns of pvlib.clearsky.ineichen of series (without the Perez "
        "enhancement): apparent zenith up to below the horizon, absolute air mass (NaN "
        "below the horizon, which gives 0), Linke turbidity and extraterrestrial "
        "radiation with NaN (which stays NaN), for altitudes as floats and as an int.",
    )
    for height in (0.0, 34.0, 200, 3640.0, -430.0):
        pressure = atmosphere.alt2pres(height)
        sky.call(
            f"altitude {height!r}",
            zenith,
            atmosphere.get_absolute_airmass(airmass, pressure),
            turbidities,
            height,
            extra,
        )

    position = Case(
        "pvlib/location/location_get_solarposition",
        location_get_solarposition,
        "The columns of pvlib.location.Location.get_solarposition for a UTC index: "
        "without a pressure the one of the altitude of the location counts.",
    )
    air = Case(
        "pvlib/location/location_get_airmass",
        location_get_airmass,
        "The columns of pvlib.location.Location.get_airmass (kastenyoung1989) for a UTC "
        "index, from the solar position of the location.",
    )
    clear = Case(
        "pvlib/location/location_get_clearsky",
        location_get_clearsky,
        "The columns of pvlib.location.Location.get_clearsky (ineichen, looked up "
        "turbidity) for a UTC index: days of 2026 on a 30 minute grid. raw as in "
        "pvlib/clearsky/lookup_linke_turbidity.",
    )
    for name, latitude, longitude, height in OBSERVERS[:5]:
        raw = _turbidity_raw(latitude, longitude)
        for day in (15, 172):
            times = _grid(day, steps=48, minutes=30)
            position.call(f"{name}, day {day}", times, latitude, longitude, height, None, 12)
            air.call(f"{name}, day {day}", times, latitude, longitude, height)
            clear.call(f"{name}, day {day}", times, latitude, longitude, height, raw)
    times = _random_times(rng, 64)
    position.call("Berlin, pressure given", times, 52.52, 13.405, 34.0, 99000.0, 12)
    position.call(
        "Berlin, temperature per time",
        times,
        52.52,
        13.405,
        34.0,
        None,
        rng.uniform(-20.0, 35.0, 64),
    )
    clear.call(
        "Berlin, altitude 200 as int", times, 52.52, 13.405, 200, _turbidity_raw(52.52, 13.405)
    )
    return [index, outside, altitude, middles, turbidity, sky, position, air, clear]


# ------------------------------------------------------------------------ Python strings


def float_each(texts: list[str]) -> dict[str, Any]:
    """Return ``float(text)`` of Python for each text.

    ``values`` holds the value (NaN where ``float`` raises), ``errors`` the message of the
    ValueError ("" where it does not raise).
    """
    values = []
    errors = []
    for text in texts:
        try:
            values.append(float(text))
            errors.append("")
        except ValueError as error:
            values.append(math.nan)
            errors.append(str(error))
    return {"values": np.array(values, dtype=np.float64), "errors": errors}


def _outcome(text: str) -> bytes:
    """Return ``float(text)`` as bytes: ``v`` and the hex of the float, or ``e``."""
    try:
        return b"v" + struct.pack("<d", float(text)).hex().encode() + b"\n"
    except ValueError:
        return b"e\n"


def _code_points(first: int, last: int) -> Iterator[str]:
    """Return the characters of the code points from ``first`` to ``last``.

    Surrogates are left out: a Rust string cannot hold them.
    """
    for code in range(first, last + 1):
        if not 0xD800 <= code <= 0xDFFF:
            yield chr(code)


def float_digest(first: int, last: int) -> str:
    """Return the SHA-256 of the outcomes of ``float`` for each code point in a range.

    For a character ``c``: ``float(c)``, ``float(c + "1" + c)`` and ``float("1" + c +
    "2")``, each as ``_outcome`` writes it: whether ``float`` reads ``c`` as a digit, as
    white space or as neither, which covers its tables of Unicode decimals and spaces.
    """
    digest = hashlib.sha256()
    for character in _code_points(first, last):
        for text in (character, character + "1" + character, "1" + character + "2"):
            digest.update(_outcome(text))
    return digest.hexdigest()


def repr_each(texts: list[str]) -> list[str]:
    """Return ``repr(text)`` of Python for each text."""
    return [repr(text) for text in texts]


def repr_digest(first: int, last: int, size: int) -> str:
    """Return the SHA-256 of ``repr`` of the code points in a range, ``size`` to a string.

    The reprs are UTF-8, each followed by a line feed.
    """
    characters = list(_code_points(first, last))
    digest = hashlib.sha256()
    for start in range(0, len(characters), size):
        digest.update(repr("".join(characters[start : start + size])).encode() + b"\n")
    return digest.hexdigest()


def _long_text(parts: list[tuple[str, int]]) -> str:
    """Return the text of pieces, each repeated: ``[(piece, count), ...]``.

    The Rust tests build the same texts (``long_text`` of their helpers), so that a case
    file does not hold texts of a megabyte.
    """
    return "".join(piece * count for piece, count in parts)


def float_long(parts: list[tuple[str, int]]) -> float:
    """Return ``float(text)`` of Python for a long text built by ``_long_text``."""
    return float(_long_text(parts))


def float_reprs(values: np.ndarray) -> list[str]:
    """Return ``repr(float(value))`` of Python for each value."""
    return [repr(float(value)) for value in values]


def lower_each(texts: list[str]) -> list[str]:
    """Return ``text.lower()`` of Python for each text."""
    return [text.lower() for text in texts]


def lower_digest(first: int, last: int, size: int) -> str:
    """Return the SHA-256 of ``str.lower`` of the code points in a range, ``size`` to a string.

    The results are UTF-8, each followed by a line feed.
    """
    characters = list(_code_points(first, last))
    digest = hashlib.sha256()
    for start in range(0, len(characters), size):
        digest.update("".join(characters[start : start + size]).lower().encode() + b"\n")
    return digest.hexdigest()


def sigma_digest(first: int, last: int) -> str:
    """Return the SHA-256 of the lower case of a capital sigma next to each code point.

    For a character ``c``: ``("A" + c + "\u03a3").lower()``, ``("A\u03a3" + c).lower()``
    and ``("A\u03a3" + c + "b").lower()``, UTF-8, each followed by a line feed. Whether the
    sigma becomes the final form depends on whether ``c`` is cased or case-ignorable for
    Python, which these three texts tell apart.
    """
    digest = hashlib.sha256()
    for character in _code_points(first, last):
        for text in (
            "A" + character + "\u03a3",
            "A\u03a3" + character,
            "A\u03a3" + character + "b",
        ):
            digest.update(text.lower().encode() + b"\n")
    return digest.hexdigest()


# Long texts for float() and the number parser of pandas: mantissas of a million digits
# whose exponent brings them back to ordinary numbers, ties and their neighbours far
# behind the 17th digit, and exponents with a million leading zeros.
_LONG_NUMBERS = {
    "410 and a million zeros, e-1000000": [("410", 1), ("0", 1000000), ("e-1000000", 1)],
    "1 and a million zeros, e-1000000": [("1", 1), ("0", 1000000), ("e-1000000", 1)],
    "0. a million zeros 1e1000000": [("0.", 1), ("0", 1000000), ("1e1000000", 1)],
    "-0. a million zeros 1e1000000": [("-0.", 1), ("0", 1000000), ("1e1000000", 1)],
    "+1 and a million zeros, e-1000000": [("+1", 1), ("0", 1000000), ("e-1000000", 1)],
    "1.2 repeated, e-1000000": [("1", 1), ("2", 1000000), ("e-1000000", 1)],
    "2**53 + 1 and a million zeros, e-1000000 (a tie)": [
        ("9007199254740993", 1),
        ("0", 1000000),
        ("e-1000000", 1),
    ],
    "2**53 + 1 and a million zeros and 1, e-1000001": [
        ("9007199254740993", 1),
        ("0", 1000000),
        ("1e-1000001", 1),
    ],
    "1 + 2**-53 (a tie) and a million zeros": [
        ("1.00000000000000011102230246251565404236316680908203125", 1),
        ("0", 1000000),
    ],
    "1 + 2**-53, a million zeros and 1": [
        ("1.00000000000000011102230246251565404236316680908203125", 1),
        ("0", 1000000),
        ("1", 1),
    ],
    "a million leading zeros, 1.5": [("0", 1000000), ("1.5", 1)],
    "1e, a million zeros, 5": [("1e", 1), ("0", 1000000), ("5", 1)],
    "1e-, a million zeros, 5": [("1e-", 1), ("0", 1000000), ("5", 1)],
    "1 and a million zeros": [("1", 1), ("0", 1000000)],
    "0. a million zeros 1": [("0.", 1), ("0", 1000000), ("1", 1)],
    "1 and 400 zeros, e-400": [("1", 1), ("0", 400), ("e-400", 1)],
    "1 and 70000 zeros, e-70000": [("1", 1), ("0", 70000), ("e-70000", 1)],
}


# Pieces of texts for float(): digits, signs, points, exponents, underscores, the words
# of infinity and NaN, hexadecimal, ASCII and Unicode white space, Unicode digits (Arabic
# Indic, Devanagari, full width, mathematical bold), characters that look like digits but
# are not decimal (superscript two, Roman numeral twelve), NUL, DEL and numbers at the
# limits of a double.
_FLOAT_PIECES = (
    "", "0", "1", "7", "9", "00", "+", "-", ".", "e", "E", "_", "inf", "INF", "iNfInItY",
    "infinit", "nan", "NaN", "nan(1)", "x", "0x", "0b1", " ", "\t", "\n", "\x0b", "\x0c",
    "\r", "\x1c", "\x1f", "\x00", "\x7f", "\x85", "\xa0", "\u2003", "\u3000", "\u200b",
    "\u0663", "\u0966", "\uff15", "\U0001d7d3", "\xb2", "\u216b", "\xe9", "1e400", "1e-400",
    "12345678901234567890", "0.1", "5e-324", "2.2250738585072011e-308", "9007199254740993",
    "1.7976931348623157e308", "1.7976931348623159e308", "4.9406564584124654e-324",
)  # fmt: skip

# The texts of review finding H3 and the cases of the grammar that it names.
_FLOAT_TEXTS = (
    "\uff14\uff11\uff10", "1_", "1e_2", "1_e2", "_1", "1__0", "1_0", "1_0.5_5", "1.5_e3",
    "1e1_0", "\u2003410\u2003", "4\xa010", "\xa0410", "\x85 1 \x85", "\x1c1", " 1 ", "1.",
    ".5", ".", "e5", "1e", "1e+", "1e+5", "1E-5", "+1", "-0", "+-1", "--1", "-inf", "+INF",
    "-nan", "+nan", "infinity", "-Infinity", "infinityx", "0x10", "0X10", "1e99999999999",
    "1e-99999999999", "0e99999999999", "1\x00", "\x00", "", " ", "1 2", "١٢٣.٤٥",
)  # fmt: skip

# Texts for repr: the quotes Python chooses, escapes of ASCII, and the characters of
# review finding H4.
_REPR_TEXTS = (
    "", "plain", "it's", 'say "hi"', "both ' and \"", "back\\slash", "tab\tnew\nline\rreturn",
    "\x00\x01\x1f", " ", "~\x7f", "\x80\x9f\xa0\xad\xff", "A\u200bB", "A\xa0B", "\u2028\u2029",
    "\ufeff", "\ufffd\uffff", "\U0001f600", "\U000e0001", "\U0010ffff", "\u0378", "caf\xe9",
    "AXITEC AC-410MH/144S", "Sungrow: SH25T",
)  # fmt: skip


def _python_string_cases() -> list[Case]:
    rng = _rng(19)
    random_texts = [
        "".join(rng.choice(_FLOAT_PIECES, size=int(rng.integers(1, 6))).tolist())
        for _ in range(3000)
    ]
    floats = Case(
        "pvlib/python/float_each",
        float_each,
        "float(text) of Python 3.13 for strings, the grammar prediction/pvforecastpvlib.py:"
        "_get_model relies on for a power rating written as text: the texts of review "
        "finding H3, each piece alone and 3000 random concatenations of pieces (digits, "
        "signs, points, exponents, underscores, inf and nan in any case, hexadecimal, "
        "ASCII and Unicode white space and digits, NUL, DEL, limits of a double). values "
        "is NaN and errors the message where float raises a ValueError.",
    )
    floats.call("review and grammar", list(_FLOAT_TEXTS))
    floats.call("pieces", list(_FLOAT_PIECES))
    floats.call("random", random_texts)

    planes = ((0, 0x7F), (0x80, 0xFFFF), (0x10000, 0x10FFFF))
    float_codes = Case(
        "pvlib/python/float_digest",
        float_digest,
        "The SHA-256 of float(c), float(c + '1' + c) and float('1' + c + '2') of Python "
        "3.13 for every code point c (surrogates left out), see float_digest of the "
        "target: which characters float reads as decimal digits and as white space.",
    )
    for first, last in planes:
        float_codes.call(f"U+{first:04X} to U+{last:04X}", first, last)

    reprs = Case(
        "pvlib/python/repr_each",
        repr_each,
        "repr(text) of Python 3.13 for strings: the quotes it chooses, the escapes of "
        "ASCII, and the characters str.isprintable() refuses (review finding H4: a zero "
        "width space and a no-break space in a name).",
    )
    reprs.call("examples", list(_REPR_TEXTS))

    repr_codes = Case(
        "pvlib/python/repr_digest",
        repr_digest,
        "The SHA-256 of repr of every code point (surrogates left out), 64 to a string, "
        "see repr_digest of the target: every class of code point repr escapes or "
        "copies.",
    )
    for first, last in planes:
        repr_codes.call(f"U+{first:04X} to U+{last:04X}", first, last, 64)

    long_floats = Case(
        "pvlib/python/float_long",
        float_long,
        "float(text) of Python 3.13 for long texts that _long_text of the target builds "
        "from pieces and counts: mantissas of a million digits with an exponent that "
        "brings them back to ordinary numbers (review finding 2: '410' followed by a "
        "million zeros and e-1000000 is 410.0), ties and their neighbours a million digits "
        "behind the 17th, exponents with a million leading zeros, overflow and underflow.",
    )
    for label, parts in _LONG_NUMBERS.items():
        long_floats.call(label, parts)

    float_texts = Case(
        "pvlib/python/float_reprs",
        float_reprs,
        "repr(float) of Python 3.13, which pandas writes for a float in a series of dtype "
        "str: values at the switches between fixed and exponent notation, halfway values, "
        "the limits of a double, and 20000 random bit patterns (no NaN payloads).",
    )
    bits = rng.integers(0, 2**63, 20000, dtype="int64").view("float64")
    bits = bits[np.isfinite(bits)]
    signs = np.where(rng.random(len(bits)) < 0.5, -1.0, 1.0)
    edges = [
        0.0, -0.0, 1e16, 1e16 - 2, 9999999999999998.0, 1e-4, 1e-5, 0.0001234, 0.00001234,
        5e-324, 1.7976931348623157e308, 2.2250738585072014e-308, 100000.5, 1234.125, 0.5,
        2.5, 0.1, 0.3, 1 / 3, 2**53, 2**53 + 2, 1e22, 1e23, 123456.789, np.inf, -np.inf,
    ]  # fmt: skip
    float_texts.call("edges", np.array(edges))
    float_texts.call("random bits", bits * signs)

    lowered = Case(
        "pvlib/python/lower_each",
        lower_each,
        "str.lower() of Python 3.13 for strings: the letters of review finding 8 (U+1C89, "
        "U+A7CB, capitals of Unicode 16 that Python 3.13 with Unicode 15.1 leaves alone), "
        "the capital sigma at "
        "the end of a word, before case-ignorable characters and alone, the dotted capital "
        "I (two characters in lower case) and the Kelvin sign.",
    )
    lowered.call(
        "examples",
        [
            "\u1c89", "\ua7cb", "\u039f\u0394\u039f\u03a3", "\u039f\u0394\u039f\u03a3 \u039f\u0394\u039f\u03a3",
            "\u03a3", "A\u03a3", "\u03a3A", "A\u03a3.", "A\u03a3'", "A'\u03a3", "A\u03a3'B", "A\u03a3\u0301",
            "A\u0301\u03a3", "1\u03a3", "A\u03a3\u03a3", "\u0130", "I\u0307", "\u212aing", "HayDavies",
            "\u1e9e", "\u2c2f", "\U0001e921", "",
        ],
    )  # fmt: skip
    lower_codes = Case(
        "pvlib/python/lower_digest",
        lower_digest,
        "The SHA-256 of str.lower() of every code point (surrogates left out), 64 to a "
        "string, see lower_digest of the target: the lower case mapping of Python 3.13.",
    )
    sigma_codes = Case(
        "pvlib/python/sigma_digest",
        sigma_digest,
        "The SHA-256 of the lower case of a capital sigma next to every code point c "
        "(surrogates left out), see sigma_digest of the target: whether Python 3.13 "
        "treats c as cased or case-ignorable in the rule of the final sigma.",
    )
    for first, last in planes:
        lower_codes.call(f"U+{first:04X} to U+{last:04X}", first, last, 64)
        sigma_codes.call(f"U+{first:04X} to U+{last:04X}", first, last)
    return [
        floats,
        float_codes,
        reprs,
        repr_codes,
        long_floats,
        float_texts,
        lowered,
        lower_codes,
        sigma_codes,
    ]


# ------------------------------------------------------------------- the SAM databases


def _text_bytes(text: str) -> bytes:
    """Return a text as its UTF-8 bytes after their number and a colon: ``3:abc``."""
    encoded = text.encode()
    return str(len(encoded)).encode() + b":" + encoded


def _cell(value: Any) -> bytes:
    """Return a value of a database as bytes that name its type."""
    value = _plain(value)
    if isinstance(value, bool):
        return b"b1\n" if value else b"b0\n"
    if isinstance(value, int):
        return b"i" + str(value).encode() + b"\n"
    if isinstance(value, float):
        return b"n\n" if value != value else b"f" + struct.pack("<d", value).hex().encode() + b"\n"
    if isinstance(value, str):
        return b"s" + _text_bytes(value) + b"\n"
    raise TypeError(f"{type(value).__name__} in a SAM database")


def _digest(table: pd.DataFrame) -> dict[str, Any]:
    """Return what identifies a database: its labels and a checksum of each row.

    A database has too many values for a case file. ``rows`` holds the SHA-256 of the
    values of each parameter over all products, every value as ``_cell`` writes it: a
    letter for the type (b bool, i int, f float, n NaN, s str), the value (floats as the
    hex of their bytes, texts after the number of their UTF-8 bytes and a colon) and a
    line feed. Each value is taken from its product (a column) before a row of the
    frame would promote it to a common type. ``kinds`` counts the types per parameter in
    that order. ``names`` is the
    SHA-256 of the product names, each written as ``_text_bytes`` and followed by a line
    feed, ``dtypes`` the SHA-256 of the dtypes of the products, each followed by a line
    feed: neither can be the digest of other names or texts.
    """
    columns = [table.iloc[:, column].tolist() for column in range(table.shape[1])]
    rows = []
    kinds = []
    for row in range(table.shape[0]):
        cells = [_cell(values[row]) for values in columns]
        rows.append(hashlib.sha256(b"".join(cells)).hexdigest())
        kinds.append(
            [
                sum(1 for cell in cells if cell[:1] == letter)
                for letter in (b"b", b"i", b"f", b"n", b"s")
            ]
        )
    names = [str(name) for name in table.columns]
    dtypes = [str(table.iloc[:, column].dtype) for column in range(table.shape[1])]
    return {
        "parameters": [str(parameter) for parameter in table.index],
        "count": len(names),
        "names": hashlib.sha256(b"".join(_text_bytes(name) + b"\n" for name in names)).hexdigest(),
        "dtypes": hashlib.sha256("".join(dtype + "\n" for dtype in dtypes).encode()).hexdigest(),
        "rows": rows,
        "kinds": kinds,
    }


def _contents(table: pd.DataFrame) -> dict[str, Any]:
    """Return a small database in full: labels and the values of each product."""
    return {
        "parameters": [str(parameter) for parameter in table.index],
        "names": [str(name) for name in table.columns],
        "dtypes": [str(table.iloc[:, column].dtype) for column in range(table.shape[1])],
        "values": [
            [_plain(value) for value in table.iloc[:, column].tolist()]
            for column in range(table.shape[1])
        ],
    }


def retrieve_sam(source: str) -> dict[str, Any]:
    """Return the digest of ``pvlib.pvsystem.retrieve_sam`` of a SAM library file.

    ``eos/<file>`` is a file of the data folder of the reference, read by path;
    ``pvlib/<name>`` is a database bundled with pvlib, read by name.
    """
    origin, _, name = source.partition("/")
    if origin == "eos":
        return _digest(pvsystem.retrieve_sam(path=str(_DATA / name)))
    return _digest(pvsystem.retrieve_sam(name))


def parse_raw_sam_df(csv: str) -> dict[str, Any]:
    """Return ``pvlib.pvsystem._parse_raw_sam_df`` of the text of a file, in full."""
    return _contents(pvsystem._parse_raw_sam_df(io.StringIO(csv)))


def parse_raw_sam_df_long(parts: list[tuple[str, int]]) -> dict[str, Any]:
    """Return ``parse_raw_sam_df`` of a file whose product x has a long value of A.

    The value is the text ``_long_text`` builds from the pieces.
    """
    return parse_raw_sam_df("Name,A\nUnits,\n[0],\nx," + _long_text(parts) + "\n")


def cec_database(device_type: str) -> dict[str, Any]:
    """Return the digest of the database ``_update_cec_database`` of the reference builds."""
    modules, inverters = _databases()
    return _digest(modules if device_type == "module" else inverters)


def cec_models(device_type: str, names: list[str]) -> dict[str, Any]:
    """Return products of the reference's database in full: values by parameter."""
    modules, inverters = _databases()
    table = modules if device_type == "module" else inverters
    return {name: {str(key): _plain(value) for key, value in table[name].items()} for name in names}


class _Provider:
    """The methods of ``PVForecastPVLib`` that compute, without its configuration classes.

    The methods are the functions of the reference, bound to this class: they read
    ``self.config`` and call each other as in the provider.
    """

    _warned_features: set[str] = set()  # noqa: RUF012
    _get_model_power: Any = reference.PVForecastPVLib._get_model_power
    _find_closest_model: Any = reference.PVForecastPVLib._find_closest_model
    _get_model: Any = reference.PVForecastPVLib._get_model
    _warn_once: Any = reference.PVForecastPVLib._warn_once
    _calculate_pvlib_power: Any = reference.PVForecastPVLib._calculate_pvlib_power
    provider_id: Any = reference.PVForecastPVLib.provider_id

    def __init__(self, config: Any = None) -> None:
        self.config = config


def series_values(values: list[Any], dtype: str) -> list[Any]:
    """Return the values of ``pd.Series(values, dtype=dtype)``, as Python values."""
    return [_plain(value) for value in pd.Series(values, dtype=dtype).tolist()]


def _merged(texts: list[str]) -> pd.DataFrame:
    """Return the database ``_update_cec_database`` merges from SAM library files.

    The first file without its repeated names, then for each further file the products
    whose names the database does not hold yet, appended with ``pd.concat``.
    """
    database = pvsystem._parse_raw_sam_df(io.StringIO(texts[0]))
    database = database.loc[:, ~database.columns.duplicated()]
    for text in texts[1:]:
        other = pvsystem._parse_raw_sam_df(io.StringIO(text))
        cols_to_keep = [col for col in other.columns if col not in database.columns]
        database = pd.concat([database, other[cols_to_keep]], axis=1)
    return database


def merged_digest(texts: list[str]) -> dict[str, Any]:
    """Return the digest (see ``_digest``) of a database merged from texts (``_merged``)."""
    return _digest(_merged(texts))


def models_of_texts(target_power: Any, texts: list[str], device_type: str) -> dict[str, Any]:
    """Return the power ratings and the closest product of a database merged from texts.

    ``powers`` are ``PVForecastPVLib._get_model_power`` of each product in the order of
    the columns, ``closest`` is the name ``_find_closest_model`` finds for the target.
    """
    database = _merged(texts)
    provider = _Provider()
    found = provider._find_closest_model(target_power, database, device_type)
    return {
        "dtypes": [str(database.iloc[:, column].dtype) for column in range(database.shape[1])],
        "powers": [
            _plain(provider._get_model_power(database.iloc[:, column], device_type))
            for column in range(database.shape[1])
        ],
        "closest": None if found is None else str(found.name),
    }


def _table(models: dict[str, dict[str, Any]]) -> pd.DataFrame:
    """Return a database of products given as parameters by name."""
    return pd.DataFrame({name: pd.Series(values, dtype=object) for name, values in models.items()})


def _model(series: Any) -> Any:
    """Return a product as its name and its values by parameter, or None."""
    if series is None:
        return None
    return {
        "name": str(series.name),
        "values": {str(key): _plain(value) for key, value in series.items()},
    }


def get_model_power(params: dict[str, Any], device_type: str, dtype: str = "object") -> Any:
    """Return ``PVForecastPVLib._get_model_power`` of a series of parameters.

    ``dtype`` is the dtype of the series: ``object`` holds Python values, ``int64``,
    ``float64`` and ``bool`` numpy scalars, as the products of a database do.
    """
    series = pd.Series(params, dtype=dtype)
    return _plain(_Provider()._get_model_power(series, device_type))


def find_closest_model(
    target_power: float, models: dict[str, dict[str, Any]], device_type: str
) -> Any:
    """Return the name of ``PVForecastPVLib._find_closest_model`` in a small database."""
    found = _Provider()._find_closest_model(target_power, _table(models), device_type)
    return None if found is None else str(found.name)


def get_model(model_spec: Any, device_type: str) -> Any:
    """Return ``PVForecastPVLib._get_model`` in the database of the reference."""
    modules, inverters = _databases()
    return _model(
        _Provider()._get_model(
            model_spec, modules if device_type == "module" else inverters, device_type
        )
    )


def get_model_long(parts: list[tuple[str, int]], device_type: str) -> Any:
    """Return the name ``get_model`` finds for a long text built by ``_long_text``."""
    found = get_model(_long_text(parts), device_type)
    return None if found is None else found["name"]


SAM_FILES = (
    "eos/cec_modules.csv",
    "eos/cec_inverters.csv",
    "eos/emhass_modules.csv",
    "eos/emhass_inverters.csv",
    "pvlib/CECMod",
    "pvlib/cecinverter",
)

# Texts in the format of a SAM library file: a header, two lines that pandas skips, rows.
_SAM_TEXTS = {
    "types of columns": (
        "Name,Whole,Real,With Space,Text,Flag,Mixed\n"
        "Units,,,,,,\n"
        "[0],a,b,c,d,e,f\n"
        "Maker A: X-1 (2.0),1,1.5,7,alpha,True,1\n"
        'Maker B [3]+4/5 "q",-20,2,8,beta,False,x\n'
        "Maker C,+3,1e3,9,,TRUE,2.5\n"
    ),
    "missing values": (
        "Name,Whole,Real,Text,Flag,Empty\n"
        "Units,,,,,\n"
        "[0],a,b,c,d,e\n"
        "A,1,NaN,n/a,true,\n"
        "B,,2.5,NULL,,\n"
        "C,3,N/A,gamma,false,\n"
        "D,4,inf,NAN,,\n"
        "E,5,-inf\n"
    ),
    "blanks, quotes and line ends": (
        "Name,Whole,Real,Text\r\n"
        "Units,,,\r\n"
        "[0],a,b,c\r\n"
        "\r\n"
        '"Quoted, Maker",  12  ,  0.5  , padded text \r\n'
        'Plain,"7","2.25","said ""hi"""\r\n'
        "\r\n"
        "Plain,8,+.5,again\r\n"
    ),
    "numbers that are text": (
        "Name,Hex,Underscore,Words,Spaced\n"
        "Units,,,,\n"
        "[0],a,b,c,d\n"
        "A,0x10,1_000,nan,1 2\n"
        "B,16,1000,Infinity,3\n"
    ),
    "names only": "Name\nUnits\n[0]\nx\ny\n",
    "ADRCoefficients without products": "Name,ADRCoefficients\nUnits,\n[0],\n",
}


# Pieces of the random texts of _parse_raw_sam_df_texts: header names, product names,
# tokens and line ends, among them what pandas reads in special ways.
_FUZZ_HEADER_NAMES = (
    "A",
    "B",
    "A",
    "C D",
    "C_D",
    "",
    "A.1",
    "Unnamed: 2",
    "x",
    '"q,r"',
    '"a\nb"',
    " A",
)
_FUZZ_NAMES = (
    "x",
    "y",
    "Maker A",
    "x",
    "Maker: B (2.0)",
    "",
    "NA",
    "nan",
    "1",
    "1.5",
    "True",
    "TRUE",
    " z",
    "z ",
    '"q,r"',
    '"a\nb"',
    '"a""b"',
    "﻿tag",
    "tRuE",
    "inf",
    "-NAN",
    "0x10",
)
_FUZZ_TOKENS = (
    "1",
    "-2",
    "+3",
    " 4",
    "5 ",
    "\t6",
    "7\v",
    "1.5",
    "-0",
    "0",
    "1e5",
    "1E-3",
    "1e",
    "1e+",
    "1_000",
    "0x10",
    "NA",
    "nan",
    "NaN",
    "NAN",
    "nAn",
    "",
    " ",
    "inf",
    "-Infinity",
    "+inf",
    "True",
    "false",
    "TRUE",
    "tRue",
    "x",
    "1.",
    ".5",
    "-.5",
    "+.5",
    " +1.5",
    "+1.5 ",
    "1.7976931348623157e309",
    "4.9e-325",
    "123456789012345678901234567890",
    "9223372036854775807",
    "-9223372036854775808",
    "9223372036854775808",
    "-9223372036854775809",
    "18446744073709551615",
    "18446744073709551616",
    "-9223372036854775809 ",
    " 9223372036854775808",
    "99999999999999999999.5",
    "0.1000000000000000055511151231257827",
    "+0.30000000000000004441 ",
    " +2.5e-3",
    "+1e 5 ",
    "+1e400 ",
    "+1e-400 ",
    "1e99999999999999999999",
    '"7"',
    '"a""b"',
    '"x\ny"',
    '"x\r\ny"',
    '"',
    'ab"c',
    "#N/A",
    "<NA>",
    "None",
    "null",
    "-nan",
    "1.#IND",
)
_FUZZ_TYPED = ("1 -2 30", "2.5 1e3 -0.5 7", "x abc 1", "True false TRUE")
_FUZZ_LINE_ENDS = ("\n", "\n", "\n", "\r\n", "\r")


def _fuzz_text(rng: np.random.Generator) -> str:
    """Return a random text in the format of a SAM library file, or near it."""

    def pick(pieces: tuple[str, ...]) -> str:
        return pieces[int(rng.integers(len(pieces)))]

    width = int(rng.integers(1, 5))
    header = ["Name"] + [pick(_FUZZ_HEADER_NAMES) for _ in range(width)]
    end = pick(_FUZZ_LINE_ENDS)
    lines = [",".join(header)]
    lines.append(",".join(["Units"] + ["" for _ in range(width)]))
    lines.append(",".join(["[0]"] + [pick(("a", '"b\nc"', "", "d,e")) for _ in range(width)]))
    kind = int(rng.integers(6))
    # For kind 2 each column holds one type, as in the files of SAM.
    typed = [pick(_FUZZ_TYPED) for _ in range(width)]
    for _ in range(int(rng.integers(0, 5))):
        fields = int(rng.integers(max(width - 1, 1), width + 2)) if kind == 0 else width
        name = pick(_FUZZ_NAMES)
        if kind == 1:
            name = pick(("x", "y", "z", "w"))
        row = [name] + [pick(_FUZZ_TOKENS) for _ in range(fields)]
        if kind == 2:
            row = [name] + [pick(("", values, values, values)) for values in typed]
            row = [name] + [pick(tuple(values.split())) if values else "" for values in row[1:]]
        lines.append(",".join(row))
        if rng.random() < 0.15:
            lines.append(pick(("", "   ", "\t ", " , ")))
    text = end.join(lines)
    if rng.random() < 0.8:
        text += end
    if rng.random() < 0.05:
        text = "﻿" + text
    if rng.random() < 0.05:
        text += 'x,"open'
    return text


def _unsupported(text: str) -> str:
    """Return why SamDatabase.parse does not read a text that pandas reads, or ''.

    The reasons are those of ``Unsupported`` in rust/crates/eos-pvlib/src/sam.rs, found
    with pandas itself. A text can have several, joined by commas; the port names one of
    them. A text pvlib raises for has none: the port raises the same exception.
    """
    if "\0" in text:
        return "NUL"
    try:
        table = pvsystem._parse_raw_sam_df(io.StringIO(text))
    except Exception:  # noqa: BLE001 - pvlib raises the error the port raises too
        return ""
    reasons = []
    if any(isinstance(name, float) for name in table.columns):
        reasons.append("name missing")
    if any(
        isinstance(_plain(value), int) and not -(2**63) <= _plain(value) < 2**63
        for value in table.to_numpy(copy=True).ravel()
    ):
        reasons.append("ints beyond signed 64 bits")
    if table.index.duplicated().any():
        reasons.append("repeated parameter")
    if "ADRCoefficients" in table.index and table.shape[1] > 0:
        reasons.append("ADRCoefficients")
    return ", ".join(reasons)


_BLOCK = 256 * 1024


def _large_sam_text(kind: str) -> str:
    """Return a large text that shows how pandas reads blocks of 256 KiB and chunks of rows.

    The Rust tests build the same texts (``large_text`` of golden_sam.rs).
    """
    head = "Name,A\nUnits,\n[0],\n"
    if kind in ("blanks cut by a block boundary", "byte order mark after a line"):
        lines = [head]
        size = len(head)
        number = 0
        while size < _BLOCK - 40:
            line = f"x{number},1\n"
            lines.append(line)
            size += len(line)
            number += 1
        before = 2 if kind == "blanks cut by a block boundary" else 0
        filler = _BLOCK - before - size
        lines.append("y," + "a" * (filler - 3) + "\n")
        if before:
            return "".join(lines) + " " * before + "  q,1\n"
        return "".join(lines) + "﻿z,1\n"
    if kind == "byte order mark at a block boundary":
        return "N" * (_BLOCK - 1) + ",﻿A\nUnits,\n[0],\nx,1\n"
    # 64 columns: chunks of 8192 rows (buffer_lines of low_memory).
    rows = [",".join(["Name"] + [f"P{column}" for column in range(63)]), "Units", "[0]"]
    for number in range(8200):
        value = "1"
        if number == 8199 and kind == "chunks of ints and floats":
            value = "1.5"
        if number == 8199 and kind == "chunks of ints and text":
            value = "a"
        rows.append(",".join([f"x{number}"] + [value] * 63))
    return "\n".join(rows) + "\n"


_LARGE_TEXTS = (
    "blanks cut by a block boundary",
    "byte order mark after a line",
    "byte order mark at a block boundary",
    "chunks of ints",
    "chunks of ints and floats",
    "chunks of ints and text",
)


def parse_raw_sam_df_large(kind: str) -> Any:
    """Return the digest of ``_parse_raw_sam_df`` of a large text (``_large_sam_text``)."""
    if kind == "chunks of ints and text":
        return {"unsupported": "mixed chunks"}
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        return _digest(pvsystem._parse_raw_sam_df(io.StringIO(_large_sam_text(kind))))


def parse_raw_sam_df_text(csv: str) -> Any:
    """Return ``parse_raw_sam_df``, or for a text the port does not read why not."""
    reason = _unsupported(csv)
    return {"unsupported": reason} if reason else parse_raw_sam_df(csv)


def _parse_raw_sam_df_texts(count: int, salt: int) -> Case:
    """Return the case of ``count`` random texts for ``_parse_raw_sam_df``."""
    texts = Case(
        "pvlib/pvsystem/parse_raw_sam_df_text",
        parse_raw_sam_df_text,
        f"pvlib.pvsystem._parse_raw_sam_df of {count} random small texts (seed salt "
        f"{salt}, see _fuzz_text of the target) and the four of the review: quoted fields "
        "with line breaks and doubled quotes, an unterminated quote, blank lines and lines "
        "of blanks, CRLF and a lone CR, a byte order mark, the dtype after the transpose, "
        "the missing values and numbers of pandas (NA, nan, 1e5, 1_000, 0x10, blanks, signs, "
        "ints that overflow), repeated names, rows with too few or too many fields. A "
        "label with 'unsupported' marks a text the port does not read, recorded with the "
        "reason only (see _unsupported).",
    )
    head = "Name,A\nUnits,\n[0],\n"
    big = "18446744073709551616"
    unsigned = "9223372036854775808"
    review = {
        "review: quoted line break": 'Name,A\nUnits,\n[0],\nx,"a\nb"\n',
        "review: unterminated quote": 'Name,A\nUnits,\n[0],\nx,"a\n',
        "review: line of blanks": "Name,A\nUnits,\n[0],\nx,1\n   \ny,2\n",
        "review: one dtype after the transpose": "Name,A,B\nUnits,,\n[0],,\nx,1,2.5\n",
        # Review 2, finding 3: names after an int overflow are read without missing
        # values, and pandas infers the types of the index a second time.
        "review 2: NA among names after an overflow": f"{head}NA,1\n{big},2\nx,3",
        "review 2: names that are a big int and a float": f"{head}{big},1\n3.5,2",
        "review 2: -0 and an unsigned int": f"{head}-0,1\n{unsigned},2",
        "review 2: NA, an unsigned and a signed int": f"{head}NA,1\n{unsigned},2\n-1,3",
        "review 2: an unsigned int, NA and a signed int": f"{head}{unsigned},1\nNA,2\n-1,3",
        "review 2: an unsigned int and an empty name": f"{head}{unsigned},1\n,2",
        "review 2: an unsigned int and -x": f"{head}{unsigned},1\n-x,2",
        "review 2: an unsigned int and -0": f"{head}{unsigned},1\n-0,2",
        "review 2: an unsigned int and a float": f"{head}{unsigned},1\n1.0,2",
        "review 2: big ints, an unsigned int and NA": f"{head}{big},1\n{unsigned},2\nNA,3",
        "review 2: a big int and -1, unsigned": f"{head}{big},1\n-1,2\n{unsigned},3",
        "review 2: a big int, True and NA": f"{head}{big},1\nTrue,2\nNA,3",
        "review 2: a big int, an empty name and x": f"{head}{big},1\n,2\nx,3",
        "review 2: a big int and 0x10": f"{head}{big},1\n0x10,2",
        "review 2: a big int and inf": f"{head}{big},1\ninf,2",
        "review 2: a big int and 1e5": f"{head}{big},1\n1e5,2",
        "review 2: a big int and blanks around 12": f"{head}{big},1\n 12 ,2",
        "review 2: a big int and +5": f"{head}{big},1\n+5,2",
        "review 2: a big int and +1.5 with a blank": f"{head}{big},1\n+1.5 ,2",
        "review 2: a big int and -1.#IND": f"{head}{big},1\n-1.#IND,2",
        "review 2: a big int, #N/A and 1.5": f"{head}{big},1\n#N/A,2\n1.5,3",
        "review 2: a big int and a name of 4301 digits": f"{head}{big},1\n{'1' * 4301},2",
        "review 2: an unsigned int and a name of 4301 digits": f"{head}{unsigned},1\n{'1' * 4301},2",
        "review 2: an index without a name, NA after an overflow": (
            f"Name,A\nUnits,\n[0],\nNA,1,2\n{big},3,4\nx,5,6"
        ),
        "review 2: ADRCoefficients in an object frame": (
            "Name,ADRCoefficients,B\nUnits,,\n[0],,\nx,[1 2],3\ny, [ 1_0 -2e3 ] ,4\nz,[],5"
        ),
        "review 2: ADRCoefficients of text in an object frame": (
            "Name,ADRCoefficients,B\nUnits,,\n[0],,\nx,[1 2],3\ny,4,5\nz,5.5,6"
        ),
        "review 2: ADRCoefficients and a big int": (
            f"Name,ADRCoefficients,B\nUnits,,\n[0],,\nx,[1 2],{big}"
        ),
    }
    rng = _rng(salt)
    generated = {f"text {number}": _fuzz_text(rng) for number in range(count)}
    for label, text in {**review, **generated}.items():
        reason = _unsupported(text)
        texts.call(f"{label} (unsupported: {reason})" if reason else label, text)
    return texts


def _database_cases() -> list[Case]:
    files = Case(
        "pvlib/pvsystem/retrieve_sam",
        retrieve_sam,
        "pvlib.pvsystem.retrieve_sam of the six SAM library files the reference reads: "
        "the four of its data folder by path (eos/<file>), the two bundled with pvlib by "
        "name (pvlib/<name>). The result is the digest of the data frame (see _digest of "
        "the target): labels, count of products, SHA-256 of the names and of the values of "
        "each parameter, and the counts of bool, int, float, NaN and str values. It "
        "covers every value and every type pandas infers.",
    )
    for source in SAM_FILES:
        files.call(source, source)

    texts = Case(
        "pvlib/pvsystem/parse_raw_sam_df",
        parse_raw_sam_df,
        "pvlib.pvsystem._parse_raw_sam_df of small texts, returned in full (labels and "
        "the values of each product): the types pandas infers for a column (int, float, "
        "bool, str; an int column with a missing value is float), the strings it reads "
        "as missing, short lines, quoted fields, blank lines, CRLF, numbers with blanks, "
        "tokens that look like numbers but are text, and names that are normalized or "
        "repeat.",
    )
    for label, text in _SAM_TEXTS.items():
        texts.call(label, text)

    broken = Case(
        "pvlib/pvsystem/parse_raw_sam_df_errors",
        parse_raw_sam_df,
        "pvlib.pvsystem._parse_raw_sam_df of texts it cannot read: no header "
        "(EmptyDataError), a line with more fields than the header after the first line "
        "of data (ParserError), and a first column that holds numbers or truth values "
        "instead of names (AttributeError), a first row with two fields beyond the header "
        "(ParserError). A file with a header only is an empty database; a first row with "
        "one field beyond the header makes the first column an index without a name. "
        "The parameter ADRCoefficients, which pvlib turns into lists of floats: the "
        "AttributeError of a value that is not text, the ValueError of float() for a "
        "word that is not a number, and the errors of storing the lists in a frame of "
        "dtype str (ValueError 'assignment destination is read-only' if ADRCoefficients "
        "is the only parameter and the first list is empty or holds only NaN, TypeError "
        "otherwise). Names that are ints from 2**1024 - 2**970 on, of either sign, which "
        "float() rounds to infinity: the OverflowError of the second conversion of an "
        "index that the header names; one less, or an index without a name, gives the "
        "AttributeError.",
    )
    broken.call("empty", "")
    broken.call("blank lines only", "\n\n")
    broken.call("header only", "Name,A,B\n")
    broken.call("header, units and variables", "Name,A,B\nUnits,,\n[0],,\n")
    broken.call("too many fields in a skipped line", "Name,A,B\nUnits,,,,\n[0],,\nx,1,2\n")
    broken.call("too many fields", "Name,A,B\nUnits,,\n[0],,\nx,1,2\n\ny,1,2\nz,1,2,3,4\n")
    broken.call("too many fields, CRLF", "Name,A\r\nUnits,\r\n[0],\r\nx,1\r\ny,1,2\r\n")
    broken.call("names are ints", "Name,A\nUnits,\n[0],\n1,2\n3,4\n")
    broken.call("names are floats", "Name,A\nUnits,\n[0],\n1.5,2\n3,4\n")
    broken.call("names are missing", "Name,A\nUnits,\n[0],\n,2\n,4\n")
    broken.call("names are bools", "Name,A\nUnits,\n[0],\nTrue,2\nFalse,4\n")
    broken.call("an index without a name", "Name,A,B\nUnits,,\n[0],,\nx,1,2,3\ny,4,5,6\n")
    broken.call("two columns without a name", "Name,A\nUnits,\n[0],\nx,1,2,3\n")
    broken.call("an index of bools with NaN", "Name,A\nUnits,\n[0],\nTrue,1,2\nNA,3,4\n")
    big = "18446744073709551616"
    broken.call("names are big ints", f"Name,A\nUnits,\n[0],\n{big},1\n-{big},2\n")
    broken.call("names are big ints and NaN", f"Name,A\nUnits,\n[0],\n{big},1\nNA,2\n")
    broken.call("an index of big ints and NaN", f"Name,A\nUnits,\n[0],\n{big},1,2\nNA,3,4\n")
    # Review 3, finding 2: Python ints that float() rounds to infinity.
    infinite = 2**1024 - 2**970
    for sign in ("", "-"):
        for label, magnitude in (("beyond the floats", infinite), ("below it", infinite - 1)):
            names = f"{sign}{magnitude}"
            broken.call(f"names are {sign}ints {label}", f"Name,A\nUnits,\n[0],\n{names},1\n")
            broken.call(
                f"names are 5 and {sign}ints {label}", f"Name,A\nUnits,\n[0],\n5,1\n{names},2\n"
            )
            broken.call(
                f"names are text and {sign}ints {label}",
                f"Name,A\nUnits,\n[0],\nx,1\n{names},2\n",
            )
            broken.call(f"an index of {sign}ints {label}", f"Name,A\nUnits,\n[0],\n{names},1,2\n")
    adr = "Name,ADRCoefficients\nUnits,\n[0],\n"
    adr_b = "Name,ADRCoefficients,B\nUnits,,\n[0],,\n"
    for label, text in {
        "ADRCoefficients, an int": f"{adr}x,1",
        "ADRCoefficients, a float": f"{adr}x,1.5",
        "ADRCoefficients, a bool": f"{adr}x,True",
        "ADRCoefficients, missing": f"{adr}x,",
        "ADRCoefficients, missing after a list": f"{adr}x,[1 2]\ny,",
        "ADRCoefficients, not a number": f"{adr}x,[1 a]",
        "ADRCoefficients, NaN and inf in text": f"{adr}x,[nan -inf 1_0]",
        "ADRCoefficients, text": f"{adr}x,[1 2]",
        "ADRCoefficients, text and a number": f"{adr}x,[1 2]\ny,3",
        "ADRCoefficients, Unicode spaces": f"{adr}x,[1\u20032\x1c3]",
        "ADRCoefficients, an empty list first": f"{adr}x,[]\ny,[1]",
        "ADRCoefficients, only an empty list": f"{adr}x, [ ]",
        "ADRCoefficients, an empty list later": f"{adr}x,[1]\ny,[]",
        "ADRCoefficients, object, not a number": f"{adr_b}x,[1 a],3",
        "ADRCoefficients, object, missing": f"{adr_b}x,,3",
        "ADRCoefficients, object, an int": f"{adr_b}x,1,3",
        "ADRCoefficients, object, a bool": f"{adr_b}x,True,b",
        "ADRCoefficients, text frame": f"{adr_b}x,[1 2],b",
        "ADRCoefficients and a repeated parameter": (
            "Name,A B,A_B,ADRCoefficients\nUnits,,,\n[0],,,\nx,1,2,3"
        ),
        "ADRCoefficients, an unsigned int": f"{adr}x,{2**63}",
        "ADRCoefficients, a big int": f"{adr}x,{big}",
        "ADRCoefficients, missing and a big int": f"{adr}x,\ny,{big}",
        # Review 3, finding 1: a list of NaN counts as an empty one, and only where
        # ADRCoefficients is the only parameter.
        "ADRCoefficients, a NaN list first": f"{adr}x,[NaN]",
        "ADRCoefficients, a NaN list before a list": f"{adr}x,[+NaN -nan]\ny,[1]",
        "ADRCoefficients, NaN and a number first": f"{adr}x,[nan 1]",
        "ADRCoefficients, a list before a NaN list": f"{adr}x,[1]\ny,[NaN]",
        "ADRCoefficients, text frame, an empty list first": f"{adr_b}x,[],t",
        "ADRCoefficients, text frame, a NaN list first": f"{adr_b}x,[NaN],t\ny,[],t",
        "ADRCoefficients last, text frame, an empty list first": (
            "Name,B,ADRCoefficients\nUnits,,\n[0],,\nx,t,[]\ny,t,[1]"
        ),
        "ADRCoefficients last, text frame, a NaN list first": (
            "Name,B,ADRCoefficients\nUnits,,\n[0],,\nx,t,[NaN]"
        ),
    }.items():
        broken.call(label, text)

    fuzzed = _parse_raw_sam_df_texts(400, 23)

    large = Case(
        "pvlib/pvsystem/parse_raw_sam_df_large",
        parse_raw_sam_df_large,
        "The digest (see pvlib/pvsystem/retrieve_sam) of pvlib.pvsystem._parse_raw_sam_df "
        "of large texts that _large_sam_text of the target builds from their kind: pandas "
        "reads 256 KiB at a time (a byte order mark at the start of a block is removed while "
        "no line has ended; blanks of a line of blanks before a block boundary are lost) and "
        "converts 8192 rows at a time for 64 columns (int64 and float64 chunks join as "
        "float64; a chunk of text makes the column object, which the port does not read).",
    )
    for kind in _LARGE_TEXTS:
        label = f"{kind} (unsupported: mixed chunks)" if kind.endswith("text") else kind
        large.call(label, kind)

    database = Case(
        "pvlib/eos/cec_database",
        cec_database,
        "The digest (see pvlib/pvsystem/retrieve_sam) of the module and the inverter "
        "database that prediction/pvforecastpvlib.py:_update_cec_database builds: the "
        "current SAM library without repeated names, the products only the library of "
        "pvlib holds, the products of EMHASS.",
    )
    database.call("module", "module")
    database.call("inverter", "inverter")

    modules, inverters = _databases()
    models = Case(
        "pvlib/eos/cec_models",
        cec_models,
        "Products of the reference's databases in full: every 1999th module and every "
        "499th inverter, the last ones (EMHASS) and the products of the reference's "
        "tests. Whole numbers of the EMHASS files are ints.",
    )
    module_names = [*modules.columns[::1999], *modules.columns[-6:], "AXITEC_AC_410MH_144S"]
    inverter_names = [*inverters.columns[::499], *inverters.columns[-7:]]
    models.call("module", "module", [str(name) for name in module_names])
    models.call("inverter", "inverter", [str(name) for name in inverter_names])

    power = Case(
        "pvlib/eos/get_model_power",
        get_model_power,
        "PVForecastPVLib._get_model_power of series of parameters: the rating of a module "
        "(STC, else I_mp_ref * V_mp_ref) and of an inverter (Paco, else Pdco), None "
        "without them.",
    )
    power.call("module with STC", {"STC": 410.0, "I_mp_ref": 9.97, "V_mp_ref": 41.12}, "module")
    power.call(
        "module with STC NaN", {"STC": np.nan, "I_mp_ref": 9.97, "V_mp_ref": 41.12}, "module"
    )
    power.call("module from current and voltage", {"I_mp_ref": 9.97, "V_mp_ref": 41.12}, "module")
    power.call("module with ints", {"I_mp_ref": 9, "V_mp_ref": 41}, "module")
    power.call("module without voltage", {"I_mp_ref": 9.97}, "module")
    power.call("inverter with Paco", {"Paco": 27500, "Pdco": 26000}, "inverter")
    power.call("inverter with Pdco", {"Pdco": 3142.3}, "inverter")
    power.call("inverter without rating", {"Vac": 400}, "inverter")
    power.call("module asked for Paco", {"Paco": 27500}, "module")
    power.call("module with bool current", {"I_mp_ref": True, "V_mp_ref": 41}, "module")
    power.call("module with bools", {"I_mp_ref": True, "V_mp_ref": True}, "module")
    power.call("module with STC as text", {"STC": "410"}, "module")
    power.call("module with text times int", {"I_mp_ref": "ab", "V_mp_ref": 2}, "module")
    power.call("module with int times text", {"I_mp_ref": 3, "V_mp_ref": "c"}, "module")
    power.call("module with text times float", {"I_mp_ref": "ab", "V_mp_ref": 2.0}, "module")
    power.call("module with text times text", {"I_mp_ref": "ab", "V_mp_ref": "c"}, "module")
    power.call("module with int and float", {"I_mp_ref": 9, "V_mp_ref": 41.5}, "module")
    power.call("module with bool times float", {"I_mp_ref": True, "V_mp_ref": 41.5}, "module")
    power.call("module with float times bool", {"I_mp_ref": 41.5, "V_mp_ref": True}, "module")
    power.call("module with False times float", {"I_mp_ref": False, "V_mp_ref": 41.5}, "module")
    power.call("module with float times False", {"I_mp_ref": -2.5, "V_mp_ref": False}, "module")
    power.call("module with bool times NaN", {"I_mp_ref": True, "V_mp_ref": np.nan}, "module")
    power.call("int64 module", {"I_mp_ref": 9, "V_mp_ref": 41}, "module", "int64")
    power.call(
        "int64 module that wraps", {"I_mp_ref": 2**40, "V_mp_ref": 2**40 + 3}, "module", "int64"
    )
    power.call("float64 module", {"I_mp_ref": 9, "V_mp_ref": 41}, "module", "float64")
    power.call("bool module", {"I_mp_ref": True, "V_mp_ref": False}, "module", "bool")
    power.call("int64 inverter", {"Paco": 27500, "Pdco": 26000}, "inverter", "int64")

    closest = Case(
        "pvlib/eos/find_closest_model",
        find_closest_model,
        "The name PVForecastPVLib._find_closest_model finds in a small database: the "
        "first of two products at the same distance, products without a rating or with "
        "NaN are passed over, None if nothing can be compared.",
    )
    small = {
        "A": {"STC": 300.0, "Paco": 3000},
        "B": {"STC": 320.0, "Paco": 5000.0},
        "C": {"STC": np.nan, "Paco": np.nan},
        "D": {"STC": 320.0, "Paco": 5000},
        "E": {"STC": 400, "Paco": 8000},
    }
    for target in (310.0, 300, 319.9, 1.0e9, -5.0, np.nan, np.inf):
        closest.call(f"module {target!r}", target, small, "module")
    for target in (4000.0, 5000, 6500.0, 0):
        closest.call(f"inverter {target!r}", target, small, "inverter")
    closest.call("no rating", 100.0, {"A": {"Vac": 400}, "B": {"Vac": 230}}, "inverter")
    closest.call("only NaN", 100.0, {"A": {"STC": np.nan}}, "module")
    closest.call("text rating, float", 100.0, {"A": {"STC": "300"}}, "module")
    closest.call("text rating, int", 100, {"A": {"STC": "300"}}, "module")
    closest.call("bool rating", 1, {"A": {"STC": True}, "B": {"STC": 3}}, "module")
    # Python subtracts and compares ints exactly: B is 200 from the target, A 256; as
    # floats both would be 256 from it and A, the first, would win.
    exact = {"A": {"STC": float(2**60 + 256)}, "B": {"STC": 2**60 + 200}}
    closest.call("ints compared exactly", 2**60, exact, "module")

    merged = Case(
        "pvlib/eos/models_of_texts",
        models_of_texts,
        "The power ratings (PVForecastPVLib._get_model_power) of the products of a "
        "database merged from SAM library texts as _update_cec_database merges them (see "
        "_merged of the target), their dtypes, and the name _find_closest_model finds for "
        "a target. A product whose parameters pandas reads as a bool and a float, and the "
        "two files of the second review in both orders: a Python int rating (object "
        "dtype, a big int and text) and a numpy float rating (float64), compared with an "
        "int target as numpy compares them (the int rounded to a float), also where the "
        "int rounds to the float found before it.",
    )
    rated = "Name,I_mp_ref,V_mp_ref\nU,,\nV,,\n"
    merged.call("bool times float", 1, [f"{rated}x,True,41.5\n"], "module")
    merged.call("False times float", 1, [f"{rated}x,False,41.5\ny,True,2.5\n"], "module")
    merged.call("float times bool", 1, [f"{rated}x,1.5,True\n"], "module")
    merged.call("float times bools", 1, [f"{rated}x,1.5,True\ny,2.5,False\n"], "module")
    exact_int = "Name,STC,X\nU,,\nV,,\nA,9007199254740993,text\n"
    numpy_float = "Name,STC,X\nU,,\nV,,\nB,9007199254740992.0,1.0\n"
    merged.call("a Python int, then a numpy float", 0, [exact_int, numpy_float], "module")
    merged.call("a numpy float, then a Python int", 0, [numpy_float, exact_int], "module")
    merged.call(
        "a numpy float, then a Python int, float target", 0.0, [numpy_float, exact_int], "module"
    )
    merged.call(
        "a Python int, then a numpy float, big target",
        2**53 + 1,
        [exact_int, numpy_float],
        "module",
    )
    # Review 3, finding 3: numpy rounds the Python int 2**53 + 3 up to the float 2**53 + 4
    # (a tie, to even) and keeps the numpy float found first; an exact comparison would
    # take the int.
    merged.call(
        "a numpy float, then a Python int that rounds to it",
        0,
        [
            "Name,STC,X\nU,,\nV,,\nB,9007199254740996.0,1.0\n",
            "Name,STC,X\nU,,\nV,,\nA,9007199254740995,text\n",
        ],
        "module",
    )

    joined = Case(
        "pvlib/eos/merged_digest",
        merged_digest,
        "The digest (see pvlib/pvsystem/retrieve_sam) of a database merged from SAM library "
        "texts as _update_cec_database merges them (see _merged of the target): an int64 "
        "product next to a float64 one, whose values a row of the frame promotes to float, "
        "with the ints 2**53 and 2**53 + 1 that a float does not tell apart.",
    )
    for rating in (2**53, 2**53 + 1):
        joined.call(
            f"int {rating} and float 1.5",
            [f"Name,STC\nU\nV\nA,{rating}", "Name,STC\nU\nV\nB,1.5"],
        )

    coerced = Case(
        "pvlib/pandas/series_values",
        series_values,
        "The values of pd.Series(values, dtype=dtype): how pandas stores Python values in "
        "a series of the dtypes of a SAM database, the conversions and the errors "
        "(ValueError, OverflowError) that SamDatabase::from_models follows.",
    )
    for dtype, values in {
        "float64": [[9], [True], [False, 2], [1.5], ["1.5"], ["x"], [None], [2**63 - 1]],
        "int64": [
            [9.0],
            [True],
            [9.5],
            [np.nan],
            [float(2**63)],
            [-(2**63)],
            ["7"],
            # Review 3, finding 6: NaN and floats beyond int64 come before a float that is
            # not whole, wherever they are.
            [1.5, np.nan],
            [1.5, np.inf],
            [1.5, -np.inf],
        ],
        "bool": [[9], [np.nan], [0.0], [0], ["x"], [""], [None]],
        "str": [[9], [np.nan], [1.5], [True], [None], ["x"]],
    }.items():
        for value in values:
            coerced.call(f"{dtype} {value!r}", value, dtype)

    lookup = Case(
        "pvlib/eos/get_model",
        get_model,
        "PVForecastPVLib._get_model in the databases of the reference: by name, by a "
        "power rating as int, float and text (what float() of Python reads), the "
        "KeyError for a text that is neither, and None where no rating compares (nan).",
    )
    for spec in (
        "AXITEC_AC_410MH_144S",
        "Jinko_Solar_JKM475N_60HL4_V",
        "300",
        "410.5",
        " 1e2 ",
        "1_000",
        "-3",
        "inf",
        "nan",
        410,
        187.5,
        0,
        1.0e6,
        "AXITEC AC-410MH/144S",
        "it's",
        "1__0",
        "",
        "1_",
        "1e_2",
    ):
        lookup.call(f"module {spec!r}", spec, "module")
    for spec in (
        "Sungrow__SH25T",
        "Fox_ESS__KH_KA10",
        "ABB__MICRO_0_25_I_OUTD_US_208__208V_",
        "5000",
        "250.4",
        25000,
        3.0e3,
        "NaN",
        "Sungrow: SH25T",
    ):
        lookup.call(f"inverter {spec!r}", spec, "inverter")

    long_texts = Case(
        "pvlib/pvsystem/parse_raw_sam_df_long",
        parse_raw_sam_df_long,
        "pvlib.pvsystem._parse_raw_sam_df of a file whose one value is a long number, "
        "built from pieces (text, count) at the time of the test (_long_text of the "
        "target): mantissas and exponents of a million digits, which pandas reads correctly "
        "rounded and with an exponent that stops growing at 0x10000000.",
    )
    for label, parts in _LONG_NUMBERS.items():
        long_texts.call(label, parts)

    long_models = Case(
        "pvlib/eos/get_model_long",
        get_model_long,
        "The name PVForecastPVLib._get_model finds in the module database of the reference "
        "for a power rating as a long text (see pvlib/python/float_long), or None.",
    )
    for label in (
        "410 and a million zeros, e-1000000",
        "0. a million zeros 1e1000000",
        "1.2 repeated, e-1000000",
        "2**53 + 1 and a million zeros, e-1000000 (a tie)",
    ):
        long_models.call(label, _LONG_NUMBERS[label], "module")
    return [
        files,
        texts,
        broken,
        fuzzed,
        large,
        database,
        models,
        power,
        closest,
        merged,
        joined,
        coerced,
        lookup,
        long_texts,
        long_models,
    ]


# --------------------------------------------------- model chain and the EOS call sites


def _weather(
    rng: np.random.Generator, times: np.ndarray, latitude: float, longitude: float, altitude: float
) -> dict[str, np.ndarray]:
    """Return weather for times at a place: a clear sky dimmed by random clouds.

    Columns as ``PVForecastPVLib._update_data`` names them, with full mantissas.
    """
    clear = location.Location(latitude, longitude, altitude=altitude).get_clearsky(_index(times))
    count = len(times)
    clouds = rng.uniform(0.15, 1.0, count)
    beam = rng.uniform(0.0, 1.0, count)
    ghi = clear["ghi"].to_numpy(copy=True) * clouds
    return {
        "unix_seconds": times,
        "temp_air": rng.uniform(-12.0, 34.0, count),
        "wind_speed": rng.uniform(0.0, 12.0, count),
        "ghi": ghi,
        "dni": clear["dni"].to_numpy(copy=True) * clouds * beam,
        "dhi": clear["dhi"].to_numpy(copy=True) * clouds + 0.5 * ghi * (1.0 - beam),
    }


def _frame(weather: dict[str, np.ndarray]) -> pd.DataFrame:
    """Return weather columns as a frame on the UTC index of their times."""
    columns = {name: values for name, values in weather.items() if name != "unix_seconds"}
    return pd.DataFrame(columns, index=_index(weather["unix_seconds"]))


def run_model(
    weather: dict[str, np.ndarray],
    latitude: float,
    longitude: float,
    altitude: float,
    system: dict[str, Any],
) -> dict[str, Any]:
    """Return the results of the model chain the reference builds, and its models.

    ``ModelChain(system, location, aoi_model="physical").run_model(weather)`` for a
    system with a module and an inverter of the reference's databases, as
    ``PVForecastPVLib._calculate_pvlib_power`` builds it; the weather gets the column
    ``albedo`` of the system.
    """
    modules, inverters = _databases()
    frame = _frame(weather)
    frame["albedo"] = system["albedo"]
    pv = pvsystem.PVSystem(
        surface_tilt=system["surface_tilt"],
        surface_azimuth=system["surface_azimuth"],
        module_parameters=modules[system["module"]],
        inverter_parameters=inverters[system["inverter"]],
        temperature_model_parameters=temperature.TEMPERATURE_MODEL_PARAMETERS["sapm"][
            system["temperature"]
        ],
        modules_per_string=system["modules_per_string"],
        strings_per_inverter=system["strings_per_inverter"],
    )
    chain = modelchain.ModelChain(
        pv, location.Location(latitude, longitude, altitude=altitude), aoi_model="physical"
    )
    chain.run_model(frame)
    results = chain.results
    return {
        "models": {
            "solar_position": chain.solar_position_method,
            "airmass": chain.airmass_model,
            "transposition": chain.transposition_model,
            "aoi": chain.aoi_model.__name__,
            "spectral": chain.spectral_model.__name__,
            "temperature": chain.temperature_model.__name__,
            "dc": chain.dc_model.__name__,
            "dc_ohmic": chain.dc_ohmic_model.__name__,
            "losses": chain.losses_model.__name__,
            "ac": chain.ac_model.__name__,
        },
        "solar_position": _columns(results.solar_position),
        "airmass": _columns(results.airmass),
        "aoi": results.aoi.to_numpy(copy=True),
        "total_irrad": _columns(results.total_irrad),
        "aoi_modifier": results.aoi_modifier.to_numpy(copy=True),
        "effective_irradiance": results.effective_irradiance.to_numpy(copy=True),
        "cell_temperature": results.cell_temperature.to_numpy(copy=True),
        "diode_params": _columns(results.diode_params),
        "dc": _columns(results.dc),
        "ac": results.ac.to_numpy(copy=True),
    }


def _planes(planes: list[dict[str, Any]]) -> list[pvforecast.PVForecastPlaneSetting]:
    """Return planes of the settings class of EOS with the given settings.

    The other settings keep the defaults of ``PVForecastPlaneSetting``. A plane the class
    refuses, such as an unknown mounting place or a power rating as the module, is built
    without validation (``model_construct``), so the providers see it as given.
    """
    built = []
    for plane in planes:
        try:
            built.append(pvforecast.PVForecastPlaneSetting(**plane))
        except pydantic.ValidationError:
            built.append(pvforecast.PVForecastPlaneSetting.model_construct(**plane))
    return built


def calculate_pvlib_power(
    weather: dict[str, np.ndarray],
    latitude: float,
    longitude: float,
    altitude_raw: int,
    planes: list[dict[str, Any]],
) -> dict[str, np.ndarray]:
    """Return the frame of ``PVForecastPVLib._calculate_pvlib_power``.

    The method runs on a stand-in for the provider (``_Provider``) with the place and the
    planes as its configuration; a plane holds the settings that differ from the defaults of
    ``PVForecastPlaneSetting``.
    ``altitude_raw`` is the byte of the altitude file of pvlib at the place, which the
    Rust port takes as an input.
    """
    if (
        -90.0 <= latitude <= 90.0
        and -180.0 <= longitude <= 180.0
        and altitude_raw != _altitude_raw(latitude, longitude)
    ):
        raise RuntimeError("altitude_raw is not the byte of the altitude file")
    config = types.SimpleNamespace(
        general=types.SimpleNamespace(latitude=latitude, longitude=longitude),
        pvforecast=types.SimpleNamespace(planes=_planes(planes)),
    )
    _databases()
    with _database_paths():
        return _columns(_Provider(config)._calculate_pvlib_power(_frame(weather)))


def compute_solar_angles(
    unix_seconds: np.ndarray, latitude: float, longitude: float
) -> dict[str, np.ndarray]:
    """Return the columns ``PVForecastPVLib.compute_solar_angles`` adds to a frame."""
    frame = pd.DataFrame(index=_index(unix_seconds))
    return _columns(reference.PVForecastPVLib.compute_solar_angles(frame, latitude, longitude))


def estimate_irradiance_from_cloud_cover(
    lat: float,
    lon: float,
    unix_seconds: np.ndarray,
    cloud_cover: np.ndarray,
    offset: Any,
    altitude_raw: int,
    raw: np.ndarray,
) -> dict[str, np.ndarray]:
    """Return the lists of ``WeatherProvider.estimate_irradiance_from_cloud_cover``.

    ``altitude_raw`` and ``raw`` are the bytes of the altitude and the turbidity file of
    pvlib at the place, which the Rust port takes as inputs.
    """
    if altitude_raw != _altitude_raw(lat, lon) or not np.array_equal(raw, _turbidity_raw(lat, lon)):
        raise RuntimeError("the bytes are not the ones of the files of pvlib")
    series = pd.Series(cloud_cover, index=_index(unix_seconds))
    ghi, dni, dhi = weatherabc.WeatherProvider.estimate_irradiance_from_cloud_cover(
        lat, lon, series, offset
    )
    return {"ghi": np.array(ghi), "dni": np.array(dni), "dhi": np.array(dhi)}


def estimate_preciptable_water(
    temperature_: np.ndarray, relative_humidity: np.ndarray
) -> np.ndarray:
    """Return ``WeatherProvider.estimate_preciptable_water`` of series."""
    return weatherabc.WeatherProvider.estimate_preciptable_water(
        pd.Series(temperature_), pd.Series(relative_humidity)
    ).to_numpy(copy=True)


def solar_basis_angles(
    unix_seconds: np.ndarray, latitude: float, longitude: float
) -> dict[str, np.ndarray]:
    """Return the sun positions ``pvakkuadaptresponse.solar_basis`` computes with pvlib.

    The call of pvlib is repeated here; the basis built from its result as in
    ``solar_basis`` must be the one the function returns.
    """
    return _solar_basis_angles(_index(unix_seconds), latitude, longitude)


def solar_basis_angles_of_time_stamps(
    nanoseconds: np.ndarray, unit: str, latitude: float, longitude: float
) -> dict[str, np.ndarray]:
    """Return ``solar_basis_angles`` of an index of time stamps in a unit (``_times``)."""
    return _solar_basis_angles(_times(nanoseconds, unit), latitude, longitude)


def _solar_basis_angles(
    index: pd.DatetimeIndex, latitude: float, longitude: float
) -> dict[str, np.ndarray]:
    """Return ``solar_basis_angles`` of an index."""
    solar = solarposition.get_solarposition(index + pd.Timedelta(minutes=7.5), latitude, longitude)
    azimuth = solar.azimuth.to_numpy(copy=True)
    elevation = solar.apparent_elevation.to_numpy(copy=True)
    distance = (azimuth[:, None] - np.arange(0, 360, 40) + 180) % 360 - 180
    az = np.exp(-0.5 * (distance / 30) ** 2)
    el = np.exp(-0.5 * ((elevation[:, None] - np.arange(0, 81, 20)) / 14) ** 2)
    basis = (az[:, :, None] * el[:, None, :]).reshape(len(index), 45)
    basis = basis / np.maximum(basis.sum(axis=1, keepdims=True), 1e-9)
    if not np.array_equal(
        basis, pvakkuadaptresponse.solar_basis(index, latitude, longitude), equal_nan=True
    ):
        raise RuntimeError("the angles are not the ones solar_basis uses")
    return {"azimuth": azimuth, "apparent_elevation": elevation}


def _geometry(place: Any, times: pd.DatetimeIndex) -> dict[str, Any]:
    """Return the statements that the forecast frames of the reference share."""
    solar = place.get_solarposition(times)
    extra = np.array(irradiance.get_extra_radiation(times), dtype=float)
    airmass = place.get_airmass(times, solar_position=solar)["airmass_relative"].to_numpy(copy=True)
    return {"solar_position": _columns(solar), "dni_extra": extra, "airmass_relative": airmass}


def forecast_geometry(
    unix_seconds: np.ndarray,
    resolution_minutes: int,
    latitude: float,
    longitude: float,
    altitude: Any,
) -> dict[str, Any]:
    """Return the geometry of ``PVForecastAkkudoktorLocal._forecast_frame``.

    The statements of the method that call pvlib are repeated here: the method itself
    needs the provider with its configuration and an Open-Meteo response.
    """
    return _forecast_geometry(
        _index(unix_seconds), resolution_minutes, latitude, longitude, altitude
    )


def forecast_geometry_of_time_stamps(
    nanoseconds: np.ndarray,
    unit: str,
    resolution_minutes: int,
    latitude: float,
    longitude: float,
    altitude: Any,
) -> dict[str, Any]:
    """Return ``forecast_geometry`` of an index of time stamps in a unit (``_times``)."""
    return _forecast_geometry(
        _times(nanoseconds, unit), resolution_minutes, latitude, longitude, altitude
    )


def _forecast_geometry(
    index: pd.DatetimeIndex,
    resolution_minutes: int,
    latitude: float,
    longitude: float,
    altitude: Any,
) -> dict[str, Any]:
    """Return ``forecast_geometry`` of an index."""
    place = location.Location(latitude=latitude, longitude=longitude, tz="UTC", altitude=altitude)
    interval = pd.Timedelta(minutes=resolution_minutes)
    solar_times = pd.DatetimeIndex(index) - interval / 2
    return _geometry(place, solar_times)


def physical_geometry(
    unix_seconds: np.ndarray, latitude: float, longitude: float, altitude: Any, raw: np.ndarray
) -> dict[str, Any]:
    """Return geometry and clear sky of ``PVForecastAkkudoktorAdapt._physical_frames``.

    The statements of the method that call pvlib are repeated here. ``raw`` are the bytes
    of the turbidity file of pvlib at the place, which the Rust port takes as an input.
    """
    return _physical_geometry(_index(unix_seconds), latitude, longitude, altitude, raw)


def physical_geometry_of_time_stamps(
    nanoseconds: np.ndarray,
    unit: str,
    latitude: float,
    longitude: float,
    altitude: Any,
    raw: np.ndarray,
) -> dict[str, Any]:
    """Return ``physical_geometry`` of an index of time stamps in a unit (``_times``)."""
    return _physical_geometry(_times(nanoseconds, unit), latitude, longitude, altitude, raw)


def _physical_geometry(
    index: pd.DatetimeIndex, latitude: float, longitude: float, altitude: Any, raw: np.ndarray
) -> dict[str, Any]:
    """Return ``physical_geometry`` of an index."""
    if not np.array_equal(raw, _turbidity_raw(latitude, longitude)):
        raise RuntimeError("raw are not the bytes of the turbidity file")
    place = location.Location(latitude, longitude, tz="UTC", altitude=altitude)
    times = pd.DatetimeIndex(index) - pd.Timedelta(minutes=7.5)
    return {**_geometry(place, times), "clearsky": _columns(place.get_clearsky(times))}


class _LocalProvider:
    """The PV model methods of ``PVForecastAkkudoktorLocal`` on plain settings."""

    _horizon_elevation = staticmethod(local.PVForecastAkkudoktorLocal._horizon_elevation)
    _tracked_orientation = staticmethod(local.PVForecastAkkudoktorLocal._tracked_orientation)
    _plane_power_and_poa: Any = local.PVForecastAkkudoktorLocal._plane_power_and_poa

    def __init__(self, settings: dict[str, Any]) -> None:
        self._settings = types.SimpleNamespace(**settings)


def horizon_elevation(userhorizon: list[float], solar_azimuth: np.ndarray) -> np.ndarray:
    """Return ``PVForecastAkkudoktorLocal._horizon_elevation``."""
    return local.PVForecastAkkudoktorLocal._horizon_elevation(userhorizon, solar_azimuth)


def tracked_orientation(
    plane: dict[str, Any], solpos: dict[str, np.ndarray]
) -> dict[str, np.ndarray]:
    """Return ``PVForecastAkkudoktorLocal._tracked_orientation`` as one value per time.

    The method returns a float for an angle that does not move.
    """
    count = len(solpos["azimuth"])
    tilt, azimuth = local.PVForecastAkkudoktorLocal._tracked_orientation(
        _planes([plane])[0], pd.DataFrame(solpos)
    )
    return {
        "surface_tilt": np.broadcast_to(np.asarray(tilt, dtype=float), count).copy(),
        "surface_azimuth": np.broadcast_to(np.asarray(azimuth, dtype=float), count).copy(),
    }


def plane_power_and_poa(
    settings: dict[str, Any],
    plane: dict[str, Any],
    weather: dict[str, np.ndarray],
    solpos: dict[str, np.ndarray],
    dni_extra: np.ndarray,
    airmass: np.ndarray,
) -> dict[str, np.ndarray]:
    """Return ``PVForecastAkkudoktorLocal._plane_power_and_poa`` of frames on one index."""
    frame = _frame(weather)
    dc_power, ac_power, poa_global = _LocalProvider(settings)._plane_power_and_poa(
        _planes([plane])[0],
        frame,
        pd.DataFrame(solpos, index=frame.index),
        pd.Series(dni_extra, index=frame.index),
        pd.Series(airmass, index=frame.index),
    )
    return {
        "dc_power": dc_power.to_numpy(copy=True),
        "ac_power": ac_power.to_numpy(copy=True),
        "poa_global": poa_global.to_numpy(copy=True),
    }


TEST_PLANE = {
    "surface_tilt": 7,
    "surface_azimuth": 170,
    "userhorizon": [20, 27, 22, 20],
    "peakpower": 5.0,
    "module_model": "AXITEC_AC_410MH_144S",
    "inverter_model": "Sungrow__SH25T",
    "inverter_paco": 10000,
    "modules_per_string": 12,
    "strings_per_inverter": 1,
}

# The planes of tests/test_pvforecastpvlib.py:sample_settings_4planes.
TEST_PLANES = [
    TEST_PLANE,
    {**TEST_PLANE, "surface_azimuth": 90, "userhorizon": [30, 30, 30, 50], "peakpower": 4.8},
    {
        **TEST_PLANE,
        "surface_tilt": 60,
        "surface_azimuth": 140,
        "userhorizon": [60, 30, 0, 30],
        "peakpower": 1.4,
        "inverter_paco": 2000,
        "modules_per_string": 5,
    },
    {
        **TEST_PLANE,
        "surface_tilt": 45,
        "surface_azimuth": 185,
        "userhorizon": [45, 25, 30, 60],
        "peakpower": 1.6,
        "inverter_paco": 1400,
        "modules_per_string": 4,
    },
]

LOCAL_SETTINGS = {
    "albedo": 0.2,
    "transposition_model": "perez",
    "apply_iam": True,
    "temperature_coefficient": -0.37,
    "inverter_efficiency": 0.96,
}


def _chain_cases() -> list[Case]:
    rng = _rng(11)
    modules, inverters = _databases()
    thin_film = _first_name(modules, "Technology", "CdTe")
    old_module = str(modules.columns[30000])
    no_night_power = str(inverters.columns[inverters.loc["Pnt"].isna().to_numpy(copy=True)][0])

    berlin = OBSERVERS[0]
    summer = _weather(rng, _grid(172, steps=48, minutes=30), *berlin[1:])
    winter = _weather(rng, _grid(355, steps=48, minutes=30), *berlin[1:])
    quarter = _weather(rng, _grid(80), *berlin[1:])

    def system(**settings: Any) -> dict[str, Any]:
        return {
            "surface_tilt": 30.0,
            "surface_azimuth": 180.0,
            "module": "AXITEC_AC_410MH_144S",
            "inverter": "Sungrow__SH25T",
            "temperature": "open_rack_glass_glass",
            "modules_per_string": 12,
            "strings_per_inverter": 2,
            "albedo": 0.2,
            **settings,
        }

    chain = Case(
        "pvlib/modelchain/run_model",
        run_model,
        "The results of pvlib's ModelChain as the reference configures it (system with "
        "one fixed array, a CEC module, a Sandia inverter, SAPM temperature parameters, "
        'aoi_model="physical"), with the models pvlib infers: solar position, air mass, '
        "angle of incidence, irradiance in the plane, incidence angle modifier, "
        "effective irradiance, cell temperature, single diode parameters, DC points "
        "(NaN replaced by 0) and AC power. Weather: a clear sky dimmed by random clouds "
        f"(seed {SEED}) for days of 2026 at the observers of the target; modules and "
        "inverters of the reference's databases (current SAM library, pvlib's old "
        "library, EMHASS, thin film, an inverter without night consumption).",
    )
    chain.call("Berlin, summer, test module and inverter", summer, *berlin[1:], system())
    chain.call(
        "Berlin, winter, facade, close mount",
        winter,
        *berlin[1:],
        system(
            surface_tilt=90.0,
            surface_azimuth=135.0,
            temperature="close_mount_glass_glass",
            albedo=0.6,
        ),
    )
    chain.call(
        "Berlin, equinox, 15 minutes, flat, EMHASS products",
        quarter,
        *berlin[1:],
        system(
            surface_tilt=0.0,
            surface_azimuth=0.0,
            module="Jinko_Solar_JKM475N_60HL4_V",
            inverter="Fox_ESS__KH_KA10",
            modules_per_string=8,
            strings_per_inverter=1,
        ),
    )
    chain.call(
        "Berlin, summer, thin film, 1 module",
        summer,
        *berlin[1:],
        system(
            surface_tilt=45.5,
            surface_azimuth=270.0,
            module=thin_film,
            inverter="ABB__MICRO_0_25_I_OUTD_US_208__208V_",
            modules_per_string=1,
            strings_per_inverter=1,
        ),
    )
    chain.call(
        "Berlin, summer, old module, inverter without Pnt",
        summer,
        *berlin[1:],
        system(
            module=old_module, inverter=no_night_power, modules_per_string=7, strings_per_inverter=3
        ),
    )
    for name, latitude, longitude, altitude in OBSERVERS[1:5]:
        day = 355 if name == "Svalbard" else 172
        weather = _weather(rng, _grid(day, steps=48, minutes=30), latitude, longitude, altitude)
        chain.call(
            f"{name}, day {day}",
            weather,
            latitude,
            longitude,
            altitude,
            system(surface_azimuth=0.0 if latitude < 0 else 180.0),
        )
    svalbard = OBSERVERS[2]
    chain.call(
        "Svalbard, polar day",
        _weather(rng, _grid(172, steps=48, minutes=30), *svalbard[1:]),
        *svalbard[1:],
        system(surface_tilt=60.0),
    )
    edges = {name: values.copy() for name, values in summer.items()}
    edges["wind_speed"][10:14] = np.nan
    edges["ghi"][20:24] = 0.0
    edges["dni"][24:28] = 0.0
    edges["dhi"][28:30] = 0.0
    edges["dni"][30:32] = -50.0
    edges["temp_air"][32:36] = [-60.0, 70.0, -273.15, 1.0e6]
    edges["ghi"][36:38] = 5000.0
    chain.call("Berlin, summer, weather at its edges", edges, *berlin[1:], system())

    raw = _altitude_raw(52.52, 13.405)
    power = Case(
        "pvlib/eos/calculate_pvlib_power",
        calculate_pvlib_power,
        "PVForecastPVLib._calculate_pvlib_power on a stand-in for the provider: the "
        "planes of the reference's tests in Berlin (the altitude is looked up), planes "
        "that share an inverter rating, planes without one, losses, mounting places, "
        "products named by a power rating, and every error of the method: NaN in the "
        "weather, settings that are missing, an unknown mounting place, a product name "
        "the database does not hold, a rating no product compares with. A plane holds "
        "the settings that differ from the defaults of PVForecastPlaneSetting. Every "
        "call gets planes of its own: planes built from TEST_PLANE would otherwise share "
        "one horizon list, which the reference does not change.",
    )

    def call_power(label: str, *arguments: Any) -> None:
        *rest, planes = arguments
        power.call(label, *rest, [copy.deepcopy(plane) for plane in planes])

    call_power("1 plane of the tests, summer", summer, 52.52, 13.405, raw, [TEST_PLANE])
    call_power("4 planes of the tests, summer", summer, 52.52, 13.405, raw, TEST_PLANES)
    call_power("4 planes of the tests, winter", winter, 52.52, 13.405, raw, TEST_PLANES)
    strong = {
        **TEST_PLANE,
        "surface_tilt": 35,
        "surface_azimuth": 180,
        "modules_per_string": 20,
        "strings_per_inverter": 2,
        "loss": 0.0,
    }
    call_power(
        "clipped at a shared rating",
        summer,
        52.52,
        13.405,
        raw,
        [
            {**strong, "inverter_paco": 6000},
            {**strong, "surface_azimuth": 220, "inverter_paco": 6000},
            {**strong, "inverter_paco": 3000},
        ],
    )
    call_power(
        "no rating, building, albedo",
        summer,
        52.52,
        13.405,
        raw,
        [
            {
                **strong,
                "inverter_paco": None,
                "mountingplace": "Building",
                "albedo": 0.35,
                "loss": None,
            },
            {**strong, "inverter_paco": None, "mountingplace": None, "loss": 3.5},
        ],
    )
    call_power("loss above 100 percent", summer, 52.52, 13.405, raw, [{**strong, "loss": 120.0}])
    call_power(
        "products by rating",
        summer,
        52.52,
        13.405,
        raw,
        [{**strong, "module_model": "400", "inverter_model": "8000"}],
    )
    call_power("no planes", winter, 52.52, 13.405, raw, [])
    la_paz = OBSERVERS[4]
    call_power(
        "La Paz",
        _weather(rng, _grid(15, steps=48, minutes=30), *la_paz[1:]),
        la_paz[1],
        la_paz[2],
        _altitude_raw(la_paz[1], la_paz[2]),
        [{**strong, "surface_tilt": 15, "surface_azimuth": 0}],
    )
    holes = {name: values.copy() for name, values in winter.items()}
    holes["ghi"][3] = np.nan
    holes["temp_air"][7] = np.nan
    call_power("NaN in ghi and temp_air", holes, 52.52, 13.405, raw, [TEST_PLANE])
    calm = {name: values.copy() for name, values in winter.items()}
    calm["wind_speed"][:] = np.nan
    call_power("NaN in wind_speed", calm, 52.52, 13.405, raw, [TEST_PLANE])
    for loss in (math.nan, 2.57):
        call_power(f"loss {loss!r}", winter, 52.52, 13.405, raw, [{**TEST_PLANE, "loss": loss}])
    for setting in (
        "surface_tilt",
        "surface_azimuth",
        "module_model",
        "inverter_model",
        "modules_per_string",
        "strings_per_inverter",
    ):
        call_power(
            f"second plane without {setting}",
            winter,
            52.52,
            13.405,
            raw,
            [TEST_PLANE, {**TEST_PLANE, setting: None}],
        )
    # Review 2, finding 9: settings left out take the defaults of PVForecastPlaneSetting
    # (surface_tilt 30, surface_azimuth 180, loss 14; modules_per_string and
    # strings_per_inverter default to None, which the provider refuses), unlike settings
    # given as None.
    for omitted in (
        ("surface_tilt",),
        ("surface_azimuth",),
        ("modules_per_string", "strings_per_inverter"),
        ("surface_tilt", "surface_azimuth", "userhorizon", "inverter_paco", "loss"),
    ):
        call_power(
            f"plane without {', '.join(omitted)}",
            winter,
            52.52,
            13.405,
            raw,
            [{key: value for key, value in TEST_PLANE.items() if key not in omitted}],
        )
    call_power(
        "mounting place", winter, 52.52, 13.405, raw, [{**TEST_PLANE, "mountingplace": "Roof"}]
    )
    call_power(
        "unknown module",
        winter,
        52.52,
        13.405,
        raw,
        [{**TEST_PLANE, "module_model": "No such module"}],
    )
    call_power(
        "unknown inverter",
        winter,
        52.52,
        13.405,
        raw,
        [{**TEST_PLANE, "inverter_model": 'it\'s "new"'}],
    )
    call_power(
        "module rating nan", winter, 52.52, 13.405, raw, [{**TEST_PLANE, "module_model": "nan"}]
    )
    call_power(
        "inverter rating nan", winter, 52.52, 13.405, raw, [{**TEST_PLANE, "inverter_model": "nan"}]
    )
    call_power("latitude outside the grid", winter, 95.25, 13.405, 0, [TEST_PLANE])

    angles = Case(
        "pvlib/eos/compute_solar_angles",
        compute_solar_angles,
        "The columns PVForecastPVLib.compute_solar_angles adds to a frame with a UTC "
        "index: days of 2026 on a 15 minute grid at the observers of the target.",
    )
    for name, latitude, longitude, _ in OBSERVERS[:5]:
        angles.call(name, _grid(172 if latitude > 0 else 355), latitude, longitude)

    cloud = Case(
        "pvlib/eos/estimate_irradiance_from_cloud_cover",
        estimate_irradiance_from_cloud_cover,
        "The lists of WeatherProvider.estimate_irradiance_from_cloud_cover for a series "
        "of cloud cover on a UTC index: hours of days of 2026 with random cover, clear "
        "(0), closed (100) and NaN; the default offset and others. altitude_raw and raw "
        "are the bytes of pvlib's altitude and turbidity files at the place.",
    )
    for name, latitude, longitude, _ in OBSERVERS[:5]:
        hours = np.concatenate([_grid(day, steps=24, minutes=60) for day in (15, 172)])
        cover = np.concatenate(
            [rng.uniform(0.0, 100.0, len(hours) - 6), [0.0, 100.0, np.nan, 50.0, 0.0, 100.0]]
        )
        rng.shuffle(cover)
        cloud.call(
            f"{name}, offset 35",
            latitude,
            longitude,
            hours,
            cover,
            35,
            _altitude_raw(latitude, longitude),
            _turbidity_raw(latitude, longitude),
        )
    hours = _grid(172, steps=24, minutes=60)
    cover = rng.uniform(0.0, 100.0, len(hours))
    for offset in (0, 100, 12.5):
        cloud.call(
            f"Berlin, offset {offset!r}",
            52.52,
            13.405,
            hours,
            cover,
            offset,
            raw,
            _turbidity_raw(52.52, 13.405),
        )

    water = Case(
        "pvlib/eos/estimate_preciptable_water",
        estimate_preciptable_water,
        "WeatherProvider.estimate_preciptable_water of series: pvlib's gueymard94_pw.",
    )
    water.call("random", rng.uniform(-30.0, 40.0, 96), rng.uniform(0.0, 100.0, 96))

    basis = Case(
        "pvlib/eos/solar_basis_angles",
        solar_basis_angles,
        "The sun positions (azimuth, apparent elevation) that "
        "pvakkuadaptresponse.solar_basis computes with pvlib 7.5 minutes after each time "
        "of its index. The target checks that the basis built from them is the one "
        "solar_basis returns.",
    )
    for name, latitude, longitude, _ in OBSERVERS[:4]:
        basis.call(name, _grid(172), latitude, longitude)

    forecast = Case(
        "pvlib/eos/forecast_geometry",
        forecast_geometry,
        "Solar position, extraterrestrial radiation and relative air mass as "
        "PVForecastAkkudoktorLocal._forecast_frame computes them half an interval "
        "before each time of its index, for resolutions of 15 and 60 minutes and an "
        "altitude that Open-Meteo gives as a float or an int.",
    )
    forecast.call("Berlin, 15 minutes", _grid(172), 15, 52.52, 13.405, 38.0)
    forecast.call("Berlin, 60 minutes", _grid(15, steps=24, minutes=60), 60, 52.52, 13.405, 38)
    forecast.call("La Paz, 15 minutes", _grid(355), 15, la_paz[1], la_paz[2], 3640.0)
    forecast.call("Sydney, 5 minutes", _grid(80, steps=96, minutes=5), 5, -33.8688, 151.2093, 58.0)

    physical = Case(
        "pvlib/eos/physical_geometry",
        physical_geometry,
        "Solar position, extraterrestrial radiation, relative air mass and clear sky "
        "irradiance as PVForecastAkkudoktorAdapt._physical_frames computes them 7.5 "
        "minutes before each time of its index; the altitude of Open-Meteo or the "
        "default of 200 m. raw are the bytes of pvlib's turbidity file at the place.",
    )
    physical.call(
        "Berlin, default altitude", _grid(172), 52.52, 13.405, 200, _turbidity_raw(52.52, 13.405)
    )
    physical.call("Berlin, winter", _grid(355), 52.52, 13.405, 38.0, _turbidity_raw(52.52, 13.405))
    physical.call("Sydney", _grid(15), -33.8688, 151.2093, 58.0, _turbidity_raw(-33.8688, 151.2093))

    horizon = Case(
        "pvlib/eos/horizon_elevation",
        horizon_elevation,
        "PVForecastAkkudoktorLocal._horizon_elevation: horizons of the reference's "
        "tests and others, at azimuths from below 0 to above 360 degrees.",
    )
    azimuths = np.concatenate(
        [
            rng.uniform(-90.0, 450.0, 88),
            [0.0, 90.0, 180.0, 270.0, 360.0, 359.99999999999994, -0.0, np.nan],
        ]
    )
    for profile in (
        [20, 27, 22, 20],
        [60.0, 30.0, 0.0, 30.0],
        [5.5],
        [0.0, 10.0, 20.0, 15.5, 8.25, 3.0, 1.0],
    ):
        horizon.call(f"{len(profile)} entries, first {profile[0]!r}", profile, azimuths)

    times = _grid(172, steps=48, minutes=30)
    geometry = forecast_geometry(times, 30, 52.52, 13.405, 38.0)
    solpos = geometry["solar_position"]
    local_weather = {
        "unix_seconds": times,
        "shortwave_radiation": summer["ghi"],
        "diffuse_radiation": summer["dhi"],
        "direct_normal_irradiance": summer["dni"],
        "temperature_2m": summer["temp_air"],
        "wind_speed_10m": summer["wind_speed"],
    }
    orientation = Case(
        "pvlib/eos/tracked_orientation",
        tracked_orientation,
        "PVForecastAkkudoktorLocal._tracked_orientation as one value per time: every "
        "tracking type (none and 0 fixed, 1, 4 and 5 single axis, 2 two axes, 3 vertical "
        "axis, 9 unknown and treated as fixed), with and without configured angles, for "
        "a summer day in Berlin.",
    )
    for kind in (None, 0, 1, 2, 3, 4, 5, 9):
        orientation.call(
            f"tracking {kind!r}, 25/200",
            {"surface_tilt": 25.0, "surface_azimuth": 200.0, "trackingtype": kind},
            solpos,
        )
    for kind in (None, 3, 5):
        orientation.call(f"tracking {kind!r}, no angles", {"trackingtype": kind}, solpos)

    plane = Case(
        "pvlib/eos/plane_power_and_poa",
        plane_power_and_poa,
        "PVForecastAkkudoktorLocal._plane_power_and_poa (DC power, AC power, irradiance "
        "in the plane) for a summer day in Berlin with the geometry of "
        "pvlib/eos/forecast_geometry: every transposition model with and without the "
        "incidence angle modifier, every tracking type, horizons, inverter ratings, "
        "mounting places, losses, a plane without peak power, and weather with NaN. "
        "The results are copies: without peak power the method returns one Series of "
        "zeros three times, and its caller (_calculate_pvlib_power) only adds, reindexes "
        "and fills it, which make new Series.",
    )
    fixed = {"surface_tilt": 30.0, "surface_azimuth": 180.0, "peakpower": 9.8}
    arguments = (local_weather, solpos, geometry["dni_extra"], geometry["airmass_relative"])
    for model in SKY_MODELS:
        for apply_iam in (True, False):
            plane.call(
                f"{model}, iam {apply_iam}",
                {**LOCAL_SETTINGS, "transposition_model": model, "apply_iam": apply_iam},
                {**fixed, "inverter_paco": 8000},
                *arguments,
            )
    for kind in (0, 1, 2, 3, 4, 5, 9):
        plane.call(f"tracking {kind}", LOCAL_SETTINGS, {**fixed, "trackingtype": kind}, *arguments)
    plane.call(
        "horizon of the tests",
        LOCAL_SETTINGS,
        {**fixed, "userhorizon": [20, 27, 22, 20]},
        *arguments,
    )
    plane.call(
        "high horizon, rating",
        LOCAL_SETTINGS,
        {**fixed, "userhorizon": [60.0, 45.0, 30.0, 45.0, 50.0], "inverter_paco": 5000},
        *arguments,
    )
    plane.call("empty horizon", LOCAL_SETTINGS, {**fixed, "userhorizon": []}, *arguments)
    low_sun = int(np.flatnonzero((solpos["elevation"] > 4.0) & (solpos["elevation"] < 25.0))[0])
    between = 0.5 * (solpos["elevation"][low_sun] + solpos["apparent_elevation"][low_sun])
    plane.call(
        "horizon between true and apparent elevation",
        LOCAL_SETTINGS,
        {**fixed, "userhorizon": [float(between)]},
        *arguments,
    )
    plane.call("small rating", LOCAL_SETTINGS, {**fixed, "inverter_paco": 600}, *arguments)
    plane.call("building", LOCAL_SETTINGS, {**fixed, "mountingplace": "building"}, *arguments)
    plane.call(
        "Building is free", LOCAL_SETTINGS, {**fixed, "mountingplace": "Building"}, *arguments
    )
    plane.call("no mounting place", LOCAL_SETTINGS, {**fixed, "mountingplace": None}, *arguments)
    plane.call(
        "no loss, albedo of the plane",
        LOCAL_SETTINGS,
        {**fixed, "loss": None, "albedo": 0.5},
        *arguments,
    )
    plane.call(
        "loss above 100 percent",
        LOCAL_SETTINGS,
        {**fixed, "loss": 130.0, "inverter_paco": 8000},
        *arguments,
    )
    plane.call(
        "no peak power",
        LOCAL_SETTINGS,
        {"surface_tilt": 30.0, "surface_azimuth": 180.0},
        *arguments,
    )
    plane.call("no angles", LOCAL_SETTINGS, {"peakpower": 3.2}, *arguments)
    plane.call(
        "other coefficients",
        {
            **LOCAL_SETTINGS,
            "temperature_coefficient": -0.29,
            "inverter_efficiency": 0.985,
            "albedo": 0.31,
        },
        {**fixed, "inverter_paco": 7000},
        *arguments,
    )
    # The plane of the review of the port: only a peak power, the rest as EOS leaves it.
    noon = {
        "unix_seconds": times[24:25],
        "shortwave_radiation": np.array([1000.0]),
        "diffuse_radiation": np.array([0.0]),
        "direct_normal_irradiance": np.array([1000.0]),
        "temperature_2m": np.array([25.0]),
        "wind_speed_10m": np.array([0.0]),
    }
    overhead = {
        name: np.array([value])
        for name, value in {
            "apparent_zenith": 0.0,
            "zenith": 0.0,
            "apparent_elevation": 90.0,
            "elevation": 90.0,
            "azimuth": 180.0,
            "equation_of_time": 0.0,
        }.items()
    }
    plane.call(
        "horizon at the sun overhead, flat plane",
        {**LOCAL_SETTINGS, "transposition_model": "isotropic", "apply_iam": False},
        {"surface_tilt": 0.0, "peakpower": 0.35, "userhorizon": [90.0]},
        noon,
        overhead,
        np.array([1366.1]),
        np.array([1.0]),
    )
    plane.call(
        "defaults of the settings, sun overhead",
        {
            **LOCAL_SETTINGS,
            "transposition_model": "isotropic",
            "apply_iam": False,
            "temperature_coefficient": -0.36,
        },
        {"peakpower": 0.35},
        noon,
        overhead,
        np.array([1366.1]),
        np.array([1.0]),
    )
    broken = {name: values.copy() for name, values in local_weather.items()}
    broken["shortwave_radiation"][18:20] = np.nan
    broken["diffuse_radiation"][20:22] = np.nan
    broken["direct_normal_irradiance"][22:24] = np.nan
    broken["temperature_2m"][24:26] = np.nan
    broken["wind_speed_10m"][26:28] = np.nan
    broken["direct_normal_irradiance"][28:30] = -20.0
    for model in ("perez", "klucher", "reindl"):
        plane.call(
            f"weather with NaN, {model}",
            {**LOCAL_SETTINGS, "transposition_model": model},
            {**fixed, "inverter_paco": 8000, "userhorizon": [10, 12, 9, 11]},
            broken,
            *arguments[1:],
        )
    return [
        chain,
        power,
        angles,
        cloud,
        water,
        basis,
        forecast,
        physical,
        horizon,
        orientation,
        plane,
    ]


# ------------------------------------------------------------------------ large sweeps

# Rows of a large sweep, and the seconds between two of its times: 60000 times from 2000
# to 2049.
SWEEP_ROWS = 60000
SWEEP_STEP = 26000
_Y2000 = 946684800


def _stream(seed: int, count: int, low: float, high: float) -> np.ndarray:
    """Return ``count`` floats in ``[low, high)`` that the Rust tests can repeat.

    Element ``n`` (from 1) is ``low + (high - low) * u`` with ``u`` the upper 53 bits of
    splitmix64 of ``n * 0x9E3779B97F4A7C15 + seed`` times 2**-53.
    """
    with np.errstate(over="ignore"):
        z = np.arange(1, count + 1, dtype=np.uint64) * np.uint64(0x9E3779B97F4A7C15) + np.uint64(
            seed
        )
        z = (z ^ (z >> np.uint64(30))) * np.uint64(0xBF58476D1CE4E5B9)
        z = (z ^ (z >> np.uint64(27))) * np.uint64(0x94D049BB133111EB)
        z = z ^ (z >> np.uint64(31))
    unit = (z >> np.uint64(11)).astype(np.float64) * 2.0**-53
    return low + (high - low) * unit


def _sweep_times(seed: int, count: int) -> np.ndarray:
    """Return rising whole seconds from 2000 on: one in each interval of ``SWEEP_STEP``."""
    offsets = np.floor(_stream(seed, count, 0.0, float(SWEEP_STEP))).astype("int64")
    return _Y2000 + np.arange(count, dtype="int64") * SWEEP_STEP + offsets


def _digests(value: Any) -> Any:
    """Return a result with every float array replaced by the SHA-256 of its bytes.

    The bytes are the little-endian doubles, every NaN written as the quiet NaN
    ``0x7ff8000000000000``.
    """
    if isinstance(value, dict):
        return {name: _digests(entry) for name, entry in value.items()}
    if isinstance(value, np.ndarray):
        data = np.array(value, dtype="<f8")
        data[np.isnan(data)] = np.nan
        return hashlib.sha256(data.tobytes()).hexdigest()
    return value


def sweep_run_model(
    seed: int,
    count: int,
    latitude: float,
    longitude: float,
    altitude: float,
    system: dict[str, Any],
) -> Any:
    """Return ``run_model`` of this target for a large sweep, its arrays as SHA-256.

    The times are ``_sweep_times(seed, count)``, the weather comes from ``_stream`` with
    the seeds ``seed + 1`` to ``seed + 5``: temp_air in [-15, 38), wind_speed in [0, 14),
    ghi in [0, 1100), dni in [0, 950), dhi in [0, 500).
    """
    weather = {
        "unix_seconds": _sweep_times(seed, count),
        "temp_air": _stream(seed + 1, count, -15.0, 38.0),
        "wind_speed": _stream(seed + 2, count, 0.0, 14.0),
        "ghi": _stream(seed + 3, count, 0.0, 1100.0),
        "dni": _stream(seed + 4, count, 0.0, 950.0),
        "dhi": _stream(seed + 5, count, 0.0, 500.0),
    }
    return _digests(run_model(weather, latitude, longitude, altitude, system))


def sweep_plane_power_and_poa(
    seed: int,
    count: int,
    settings: dict[str, Any],
    plane: dict[str, Any],
    latitude: float,
    longitude: float,
    altitude: float,
) -> Any:
    """Return ``plane_power_and_poa`` of this target for a large sweep, as SHA-256.

    The index is ``_sweep_times(seed, count)``, the geometry ``forecast_geometry`` of it
    with a resolution of 15 minutes, the weather comes from ``_stream`` with the seeds
    ``seed + 1`` to ``seed + 5``: shortwave_radiation in [0, 1100), diffuse_radiation in
    [0, 500), direct_normal_irradiance in [0, 950), temperature_2m in [-15, 38),
    wind_speed_10m in [0, 14).
    """
    times = _sweep_times(seed, count)
    geometry = forecast_geometry(times, 15, latitude, longitude, altitude)
    weather = {
        "unix_seconds": times,
        "shortwave_radiation": _stream(seed + 1, count, 0.0, 1100.0),
        "diffuse_radiation": _stream(seed + 2, count, 0.0, 500.0),
        "direct_normal_irradiance": _stream(seed + 3, count, 0.0, 950.0),
        "temperature_2m": _stream(seed + 4, count, -15.0, 38.0),
        "wind_speed_10m": _stream(seed + 5, count, 0.0, 14.0),
    }
    return _digests(
        plane_power_and_poa(
            settings,
            plane,
            weather,
            geometry["solar_position"],
            geometry["dni_extra"],
            geometry["airmass_relative"],
        )
    )


def sweep_irradiance_from_cloud_cover(
    seed: int, count: int, lat: float, lon: float, offset: Any, altitude_raw: int, raw: np.ndarray
) -> Any:
    """Return ``estimate_irradiance_from_cloud_cover`` for a large sweep, as SHA-256.

    The times are ``_sweep_times(seed, count)``, the cloud cover is
    ``_stream(seed + 1, count, 0, 100)``.
    """
    times = _sweep_times(seed, count)
    cover = _stream(seed + 1, count, 0.0, 100.0)
    return _digests(
        estimate_irradiance_from_cloud_cover(lat, lon, times, cover, offset, altitude_raw, raw)
    )


def _sweep_cases() -> list[Case]:
    modules, _ = _databases()
    thin_film = _first_name(modules, "Technology", "CdTe")
    generated = (
        f"{SWEEP_ROWS} rows that the Rust tests generate again: one time in each interval "
        f"of {SWEEP_STEP} s from 2000 on and uniform values, both from splitmix64 (_stream "
        "and _sweep_times of the target). The result holds the SHA-256 (hex) of each array "
        "(little-endian doubles, every NaN as 0x7ff8000000000000) in place of the array. "
        "The size finds differences that only few inputs show, such as a square taken "
        "with pow where numpy multiplies (about 1 input in 1200)."
    )
    system = {
        "surface_tilt": 32.5,
        "surface_azimuth": 171.25,
        "module": "AXITEC_AC_410MH_144S",
        "inverter": "Sungrow__SH25T",
        "temperature": "open_rack_glass_glass",
        "modules_per_string": 12,
        "strings_per_inverter": 2,
        "albedo": 0.2,
    }
    chain = Case(
        "pvlib/sweep/sweep_run_model",
        sweep_run_model,
        "pvlib/modelchain/run_model for " + generated,
    )
    chain.call("Berlin", SEED + 100, SWEEP_ROWS, 52.52, 13.405, 34.0, system)
    chain.call(
        "La Paz, thin film, micro inverter",
        SEED + 200,
        SWEEP_ROWS,
        -16.4897,
        -68.1193,
        3640.0,
        {
            **system,
            "surface_tilt": 17.75,
            "surface_azimuth": 8.5,
            "module": thin_film,
            "inverter": "ABB__MICRO_0_25_I_OUTD_US_208__208V_",
            "temperature": "close_mount_glass_glass",
            "modules_per_string": 1,
            "strings_per_inverter": 1,
            "albedo": 0.31,
        },
    )

    plane = Case(
        "pvlib/sweep/sweep_plane_power_and_poa",
        sweep_plane_power_and_poa,
        "pvlib/eos/plane_power_and_poa with the geometry of pvlib/eos/forecast_geometry, "
        "for every transposition model and tracking type, for " + generated,
    )
    fixed = {
        "surface_tilt": 32.5,
        "surface_azimuth": 171.25,
        "peakpower": 9.8,
        "inverter_paco": 8000,
    }
    for number, model in enumerate(SKY_MODELS):
        plane.call(
            model,
            SEED + 300 + 10 * number,
            SWEEP_ROWS,
            {**LOCAL_SETTINGS, "transposition_model": model},
            fixed,
            52.52,
            13.405,
            38.0,
        )
    for kind in (1, 2, 3, 4, 5):
        plane.call(
            f"tracking {kind}, Sydney",
            SEED + 400 + 10 * kind,
            SWEEP_ROWS,
            LOCAL_SETTINGS,
            {**fixed, "trackingtype": kind, "userhorizon": [4.5, 12.25, 7.0, 2.5, 9.75]},
            -33.8688,
            151.2093,
            58.0,
        )

    cloud = Case(
        "pvlib/sweep/sweep_irradiance_from_cloud_cover",
        sweep_irradiance_from_cloud_cover,
        "pvlib/eos/estimate_irradiance_from_cloud_cover for " + generated,
    )
    for number, (name, latitude, longitude, _) in enumerate(OBSERVERS[:5]):
        cloud.call(
            name,
            SEED + 500 + 10 * number,
            SWEEP_ROWS,
            latitude,
            longitude,
            35,
            _altitude_raw(latitude, longitude),
            _turbidity_raw(latitude, longitude),
        )
    return [chain, plane, cloud]


# ------------------------------------------------------------------------------ record


def record() -> list[Case]:
    """Record the cases of the target."""
    found = importlib.metadata.version("pvlib")
    if found != VERSION or pvlib.__version__ != VERSION:
        raise RuntimeError(f"pvlib is {found}, the reference is {VERSION}")
    # pvlib and numpy warn about the edge inputs (divisions by zero, NaN, a deprecated
    # model) and the reference logs what it reads: neither is part of a case.
    logger.disable("akkudoktoreos")
    try:
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            return _cases()
    finally:
        logger.enable("akkudoktoreos")


def _cases() -> list[Case]:
    """Return the cases of the target."""
    return [
        *_npmath_cases(),
        *_spa_cases(),
        *_solarposition_cases(),
        *_atmosphere_cases(),
        *_tools_cases(),
        *_time_stamp_cases(),
        *_irradiance_cases(),
        *_component_cases(),
        *_tracking_cases(),
        *_diode_cases(),
        *_location_cases(),
        *_python_string_cases(),
        *_database_cases(),
        *_chain_cases(),
        *_sweep_cases(),
    ]
