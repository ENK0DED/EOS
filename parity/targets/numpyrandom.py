"""numpy's random number generator as the reference uses it.

The planning code draws random numbers in one place: ``vehicle_rule_plan``
(``optimization/search/warmstart.py:126``) makes ``np.random.default_rng(seed)`` with a
Python int seed and, with noise, calls ``standard_normal(n)`` on it once per vehicle that
has a target. These cases
record that generator: the seeding (``SeedSequence``, ``PCG64``), the raw 64-bit stream,
``standard_normal`` over long streams and in sequences of calls, the C library functions
the normal distribution calls (``log1p`` and ``exp``), and the calls ``vehicle_rule_plan``
makes for a few problems of ``tests/test_searchscenarios.py``.

Seeds that do not fit 64 bits are passed as hex strings, because a case holds no larger
integers.
"""

import ctypes
import importlib
import sys
from dataclasses import replace
from typing import Any, Optional
from unittest import mock

import numpy as np

from parity import reference
from parity.case import Case

SEED = 20261215

# numpy's ziggurat_constants.h: draws at or beyond it come from the tail of the normal.
ZIGGURAT_NOR_R = 3.6541528853610087963519472518

_LIBM = ctypes.CDLL("libm.so.6")
_LIBM.log1p.restype = ctypes.c_double
_LIBM.log1p.argtypes = (ctypes.c_double,)
_LIBM.exp.restype = ctypes.c_double
_LIBM.exp.argtypes = (ctypes.c_double,)

_MASK64 = (1 << 64) - 1


def seeding(seed_hex: str) -> dict[str, Any]:
    """Return what ``np.random.default_rng(int(seed_hex, 16))`` derives from the seed.

    ``pool`` and ``generate_state`` are those of ``SeedSequence(seed)``, ``state`` and
    ``inc`` the 128-bit state of the ``PCG64`` of ``default_rng`` as ``[high, low]``,
    ``random_raw`` its first 64-bit outputs.
    """
    seed = int(seed_hex, 16)
    sequence = np.random.SeedSequence(seed)
    rng = np.random.default_rng(seed)
    state = rng.bit_generator.state
    pcg = state["state"]
    return {
        "bit_generator": state["bit_generator"],
        "pool": sequence.pool,
        "generate_state": sequence.generate_state(4, np.uint64),
        "state": np.array([pcg["state"] >> 64, pcg["state"] & _MASK64], dtype=np.uint64),
        "inc": np.array([pcg["inc"] >> 64, pcg["inc"] & _MASK64], dtype=np.uint64),
        "random_raw": rng.bit_generator.random_raw(16),
    }


def random_raw(seed: int, size: int) -> np.ndarray:
    """Return the first ``size`` raw 64-bit outputs of ``default_rng(seed)``."""
    return np.random.default_rng(seed).bit_generator.random_raw(size)


def standard_normal(seed: int, size: int) -> np.ndarray:
    """Return ``np.random.default_rng(seed).standard_normal(size)``."""
    return np.random.default_rng(seed).standard_normal(size)


def standard_normal_tail(seed: int, size: int) -> dict[str, np.ndarray]:
    """Return the draws of ``standard_normal(size)`` at or beyond ``ZIGGURAT_NOR_R``.

    Only the tail of the ziggurat (``log1p``) gives such values. ``last`` are the last 64
    draws: a port that takes another number of raw outputs anywhere in the stream (in the
    tail or in a wedge, which calls ``exp``) gives other values there.
    """
    draws = np.random.default_rng(seed).standard_normal(size)
    tail = np.nonzero(np.abs(draws) >= ZIGGURAT_NOR_R)[0]
    return {"index": tail, "value": draws[tail], "last": draws[-64:]}


def standard_normal_from_state(state_hex: str, inc_hex: str, size: int) -> np.ndarray:
    """Return ``standard_normal(size)`` of a ``PCG64`` set to a state and an increment.

    A state can lie anywhere in the stream of a seed (``bit_generator.advance``), so a case
    can start right before a draw that a seed reaches only after many outputs.
    """
    bit_generator = np.random.PCG64(0)
    bit_generator.state = {
        "bit_generator": "PCG64",
        "state": {"state": int(state_hex, 16), "inc": int(inc_hex, 16)},
        "has_uint32": 0,
        "uinteger": 0,
    }
    return np.random.Generator(bit_generator).standard_normal(size)


def standard_normal_sequence(seed: int, sizes: list[int]) -> list[np.ndarray]:
    """Return ``standard_normal(size)`` for each size, in order, of one generator."""
    rng = np.random.default_rng(seed)
    return [rng.standard_normal(size) for size in sizes]


def log1p_each(x: np.ndarray) -> np.ndarray:
    """Return ``log1p`` of the C library (the function numpy's ziggurat calls) of each value."""
    return np.array([_LIBM.log1p(float(v)) for v in x])


def exp_each(x: np.ndarray) -> np.ndarray:
    """Return ``exp`` of the C library (the function numpy's ziggurat calls) of each value."""
    return np.array([_LIBM.exp(float(v)) for v in x])


class _GeneratorSpy:
    """A ``Generator`` that records each method call with its arguments and result."""

    def __init__(self, generator: np.random.Generator, calls: list[dict[str, Any]]) -> None:
        self._generator = generator
        self._calls = calls

    def __getattr__(self, name: str) -> Any:
        method = getattr(self._generator, name)

        def recorded(*args: Any, **kwargs: Any) -> Any:
            result = method(*args, **kwargs)
            self._calls.append(
                {"method": name, "args": list(args), "kwargs": kwargs, "result": result}
            )
            return result

        return recorded


def _scenario(
    plant: str, scenario: str, slots: int, inactive: Optional[int], unplugged: Optional[int]
) -> Any:
    """Return the problem, objective and search of a plant of ``test_searchscenarios``.

    ``inactive``: a vehicle whose target is set below its initial charge. The objective has
    no target for it, so ``vehicle_rule_plan`` skips it before the draw. ``unplugged``: a
    vehicle that is plugged in in no slot. It keeps its target, so ``vehicle_rule_plan``
    draws for it and skips it afterwards.
    """
    # tests/ of the checkout the reference is imported from, as the module
    # ``tests.test_searchscenarios``: ``reference.check_loaded`` then checks its origin.
    root = str(reference.source_checkout())
    if root not in sys.path:
        sys.path.insert(0, root)
    sc: Any = importlib.import_module("tests.test_searchscenarios")

    from akkudoktoreos.optimization.objective import Objective, VehicleTarget
    from akkudoktoreos.optimization.search import DeviceSearch, SearchSettings

    problem, objective = sc.build(sc.make_series(scenario), plant, slots=slots)
    if unplugged is not None:
        vehicles = list(problem.vehicles)
        vehicles[unplugged] = replace(vehicles[unplugged], available=(False,) * slots)
        problem = replace(problem, vehicles=tuple(vehicles))
        objective = Objective(problem, objective.settings)
    if inactive is not None:
        targets = list(objective.settings.vehicle_targets)
        targets[inactive] = VehicleTarget(
            problem.vehicles[inactive].initial_soc_pct / 2.0, targets[inactive].deadline_slot
        )
        objective = Objective(problem, replace(objective.settings, vehicle_targets=tuple(targets)))
    search = DeviceSearch(problem, objective, settings=SearchSettings())
    return problem, objective, search


def vehicle_rule_plan_rng_calls(
    plant: str,
    scenario: str,
    slots: int,
    inactive: Optional[int],
    noise: float,
    seed: int,
    unplugged: Optional[int] = None,
) -> dict[str, Any]:
    """Return the generator calls of ``vehicle_rule_plan`` as ``DeviceSearch`` calls it.

    The problem is ``test_searchscenarios.build(make_series(scenario), plant, slots=slots)``
    and the call that of ``search.py:257``. ``rng_calls`` lists ``default_rng`` and each
    method call on the generator it returned, with arguments and result. ``inactive`` and
    ``unplugged`` change one vehicle, see ``_scenario``.
    """
    from akkudoktoreos.optimization.search import warmstart

    problem, objective, search = _scenario(plant, scenario, slots, inactive, unplugged)
    calls: list[dict[str, Any]] = []
    make = np.random.default_rng

    def default_rng(*args: Any, **kwargs: Any) -> _GeneratorSpy:
        calls.append({"method": "default_rng", "args": list(args), "kwargs": kwargs})
        return _GeneratorSpy(make(*args, **kwargs), calls)

    with mock.patch.object(warmstart.np.random, "default_rng", default_rng):
        plan = warmstart.vehicle_rule_plan(
            problem, objective, search.space, search.settings, noise=noise, seed=seed
        )
    return {
        "rng_calls": calls,
        "import_price_per_wh": np.asarray(problem.import_price_per_wh, dtype=float),
        "vehicle_charge": None if plan is None else plan.vehicle_charge,
    }


# Seeds of the seeding case: small ones, word boundaries of the conversion to 32-bit
# words, the seeds the reference passes (0 to random_starts - 1), and full-width ones.
_SEEDS = (
    *range(64),
    *(2**k - 1 for k in (32, 63, 64, 96, 128, 160)),
    *(2**k for k in (31, 32, 33, 63, 64, 65, 95, 96, 127, 128, 129, 200)),
    20261214,
    12345,
    0xDEADBEEF,
    0x0123456789ABCDEF,
)


def _seeding_case(rng: np.random.Generator) -> Case:
    case = Case(
        "random/seeding",
        seeding,
        "SeedSequence pool and state, PCG64 state and increment and the first raw outputs "
        "of default_rng for 0 to 63, powers of two and their neighbours up to 2**200 (32-bit "
        "word boundaries) and seeds of 64 and 128 random bits (seed "
        f"{SEED}).",
    )
    seeds = [*_SEEDS]
    # uint64 with the default endpoint: all 64 bits are random (int64 would give 63).
    seeds += [int(v) for v in rng.integers(0, 2**64, 8, dtype=np.uint64)]
    seeds += [int(a) << 64 | int(b) for a, b in rng.integers(0, 2**64, (8, 2), dtype=np.uint64)]
    for seed in seeds:
        case.call(f"seed {seed:#x}", f"{seed:x}")
    return case


def _random_raw_case() -> Case:
    case = Case(
        "random/random_raw",
        random_raw,
        "Long raw 64-bit streams of the PCG64 of default_rng for the seeds the search uses "
        "(0 to 3) and two others.",
    )
    for seed in (0, 1, 2, 3, 12345):
        case.call(f"seed {seed}, 4096 outputs", seed, 4096)
    case.call("seed 7, no output", 7, 0)
    return case


def _standard_normal_case() -> Case:
    case = Case(
        "random/standard_normal",
        standard_normal,
        "standard_normal(size) of default_rng(seed): 8192 draws for the seeds the search "
        "uses (0 to 3), 512 for other seeds, sizes 0 and 1. Each of the 256 ziggurat boxes "
        "occurs often; about 1.5 % of the draws need a second raw output (wedge, exp).",
    )
    for seed in range(4):
        case.call(f"seed {seed}, 8192 draws", seed, 8192)
    for seed in (4, 5, 6, 7, 42, 12345, 20261214, 2**32, 2**63 - 1):
        case.call(f"seed {seed}, 512 draws", seed, 512)
    case.call("seed 0, no draw", 0, 0)
    case.call("seed 0, one draw", 0, 1)
    case.call("seed 3, one draw", 3, 1)
    return case


def _standard_normal_tail_case() -> Case:
    case = Case(
        "random/standard_normal_tail",
        standard_normal_tail,
        "standard_normal(2**21) of default_rng(seed): the index and value of each draw with "
        f"|x| >= {ZIGGURAT_NOR_R} (the tail of the ziggurat, which calls log1p), and the last "
        "64 draws, which show that a port took as many raw outputs as numpy in the whole "
        "stream.",
    )
    for seed in (0, 1, 2, 3, 99):
        case.call(f"seed {seed}", seed, 2**21)
    return case


# Outputs of default_rng(0) to skip (``bit_generator.advance``) to reach a draw on a
# boundary of the ziggurat: what the draw decides there, and the box.
_BOUNDARY_ADVANCES = (
    (
        "wedge of box 236, the uniform double decides in its last bits",
        10390784593,
    ),
    (
        "box 0, the mantissa equals its bound (not below it): the tail",
        96396813916689794765578947886183523224,
    ),
)


def _standard_normal_from_state_case() -> Case:
    case = Case(
        "random/standard_normal_from_state",
        standard_normal_from_state,
        "standard_normal(8) of a PCG64 set to a state of the stream of default_rng(0) right "
        "before a draw on a boundary of the ziggurat, which no short stream of a seed "
        "reaches: a wedge whose test `(f[i-1] - f[i]) * u + f[i] < exp(-x*x/2)` holds with u "
        "as a double and fails with u rounded to a float of 32 bits, and a mantissa equal to "
        "the bound k[0] of box 0, which goes to the tail (`rabs < k[i]`, not `<=`). The "
        "states are those after bit_generator.advance(n). One more state is not of a seed: "
        "its increment is even (a seed gives an odd one, the state setter keeps any), and "
        "its first draw is a wedge of box 1 that is refused only with all 53 bits of u "
        "(with 52 or 32 bits it is accepted).",
    )
    for what, advance in _BOUNDARY_ADVANCES:
        # PCG64(0) is the bit generator of default_rng(0).
        bit_generator = np.random.PCG64(0)
        bit_generator.advance(advance)
        state = bit_generator.state["state"]
        case.call(f"{what} (advance {advance})", f"{state['state']:x}", f"{state['inc']:x}", 8)
    state = np.random.default_rng(1).bit_generator.state["state"]
    case.call("the first draws of default_rng(1)", f"{state['state']:x}", f"{state['inc']:x}", 8)
    # Found by solving the generator backwards for a wedge draw of box 1 with a uniform
    # just on the refusing side (review of the port, 2026-12-12).
    case.call(
        "even increment; wedge of box 1 refused by the last bit of the uniform double",
        "9a28fc3804f6f25967ba333ca6c2b401",
        "b5ded48d9878572a274be81e9c5aafbc",
        8,
    )
    return case


def _standard_normal_sequence_case() -> Case:
    case = Case(
        "random/standard_normal_sequence",
        standard_normal_sequence,
        "Several standard_normal calls on one generator, as vehicle_rule_plan makes them "
        "(one per vehicle with a target, all of the size of the horizon), and calls of "
        "other sizes, empty ones between them.",
    )
    case.call("seed 0, three vehicles of 96 slots", 0, [96, 96, 96])
    case.call("seed 3, three vehicles of 192 slots", 3, [192, 192, 192])
    case.call("seed 1, sizes 0 1 2 3 5 8 13 0 21", 1, [0, 1, 2, 3, 5, 8, 13, 0, 21])
    case.call("seed 2, one of 1000 then 24 of 1", 2, [1000, *([1] * 24)])
    return case


def _libm_case(rng: np.random.Generator) -> list[Case]:
    # The ziggurat's tail takes log1p(-u) of u = next_double, a multiple of 2**-53 in [0, 1).
    u = np.concatenate(
        [
            [0.0, 2.0**-53, 2.0**-30, 0.5, 1.0 - 2.0**-53],
            (rng.integers(0, 2**53, 4096, dtype=np.int64) >> rng.integers(0, 53, 4096)) * 2.0**-53,
        ]
    )
    log1p = Case(
        "random/log1p_each",
        log1p_each,
        "log1p of the C library (the symbol numpy's _generator links) of -u for u of the "
        "form k / 2**53 in [0, 1) as next_double returns them, with all magnitudes "
        f"(seed {SEED}).",
    )
    log1p.sweep("-u", ("x",), -u)
    # The wedge takes exp(-0.5 * x * x) of an x below the ziggurat's r.
    x = rng.uniform(0.0, ZIGGURAT_NOR_R, 4096)
    exp = Case(
        "random/exp_each",
        exp_each,
        "exp of the C library (the symbol numpy's _generator links) of -0.5 * x * x for x "
        f"uniform in [0, r) of the ziggurat (seed {SEED}).",
    )
    exp.sweep("-0.5 * x * x", ("x",), -0.5 * x * x)
    return [log1p, exp]


def _vehicle_rule_plan_case() -> Case:
    case = Case(
        "random/vehicle_rule_plan_rng_calls",
        vehicle_rule_plan_rng_calls,
        "The generator calls of vehicle_rule_plan in the order DeviceSearch.solve makes them "
        "(search.py:249 and 257: the rule start without noise, then random_starts = 4 starts "
        "with noise 0.3 and seeds 0 to 3) for plants A (one vehicle) and B (three vehicles) of "
        "tests/test_searchscenarios.py, for B with vehicle 1 given a target below its "
        "initial charge (the objective has no target for it: no draw), and for B with "
        "vehicle 1 plugged in in no slot (it keeps its target: a draw, then skipped without "
        "a charge, so vehicle 2 orders its slots by the third draw).",
    )
    for plant, scenario, slots, inactive, unplugged in (
        ("A", "price_spike", 96, None, None),
        ("B", "price_spike", 96, None, None),
        ("B", "winter_clear", 48, 1, None),
        ("B", "price_spike", 96, None, 1),
    ):
        what = (
            f"plant {plant}, {scenario}, {slots} slots"
            + (f", vehicle {inactive} inactive" if inactive is not None else "")
            + (f", vehicle {unplugged} unplugged" if unplugged is not None else "")
        )
        case.call(f"{what}, rule start", plant, scenario, slots, inactive, 0.0, 0, unplugged)
        for seed in range(4):
            case.call(
                f"{what}, seed {seed}", plant, scenario, slots, inactive, 0.3, seed, unplugged
            )
    return case


def record() -> list[Case]:
    """Record the cases of numpy's random number generator."""
    rng = np.random.default_rng(SEED)
    return [
        _seeding_case(rng),
        _random_raw_case(),
        _standard_normal_case(),
        _standard_normal_tail_case(),
        _standard_normal_from_state_case(),
        _standard_normal_sequence_case(),
        *_libm_case(rng),
        _vehicle_rule_plan_case(),
    ]
