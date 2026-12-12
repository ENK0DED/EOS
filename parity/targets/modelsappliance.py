"""Golden cases of ``akkudoktoreos.devices.models.appliance``.

``appliance_load_wh`` writes its result into an argument: the case records that argument
before and after each call.
"""

import numpy as np

from akkudoktoreos.devices.models import appliance as app
from parity.case import Case

SLOTS = 12
SEED = 20261215

# Number of random runs of the appliance with a rough cycle.
ROUGH_RUNS = 12


def _rough_cycle() -> tuple[float, ...]:
    """Return a cycle whose energies differ by many orders of magnitude.

    The sum of overlapping cycles then depends on the order in which they are added.
    """
    rng = np.random.default_rng(SEED)
    energies = rng.standard_normal(5) * 10.0 ** rng.integers(-6, 12, 5)
    return tuple(float(value) for value in np.abs(energies))


APPLIANCES = (
    # 0: a cycle of three slots, nothing pinned
    app.ApplianceParams(run_energy_wh=(500.0, 1200.5, 300.25)),
    # 1: a cycle of one slot, a run in progress that is shorter than the horizon
    app.ApplianceParams(run_energy_wh=(0.1,), pinned_load_wh=(700.0, 350.0)),
    # 2: no cycle, a pinned load that is longer than the horizon
    app.ApplianceParams(
        run_energy_wh=(), pinned_load_wh=tuple(10.0 * slot + 0.3 for slot in range(SLOTS + 4))
    ),
    # 3: a cycle that is longer than the horizon
    app.ApplianceParams(run_energy_wh=tuple(0.7 * (offset + 1) for offset in range(SLOTS + 3))),
    # 4: overlapping cycles add 1 + 1 + 1e16 in one slot: the order of the starts shows.
    app.ApplianceParams(run_energy_wh=(1.0, 1.0, 1e16), pinned_load_wh=(0.5,)),
    # 5: a rough cycle, see _rough_cycle
    app.ApplianceParams(run_energy_wh=_rough_cycle(), pinned_load_wh=(1e-3, 2e5, 3.0)),
)


def pack_appliances_slots(
    appliances: tuple[app.ApplianceParams, ...], power: int, less: int
) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Call ``appliance.pack_appliances`` for ``2**power - less`` slots.

    A golden value holds ints of 64 bits with a sign, so the slots are given by a power.
    """
    return app.pack_appliances(appliances, 2**power - less)


def _slots_case() -> Case:
    case = Case(
        "models/appliance/pack_appliances_slots",
        pack_appliances_slots,
        "Numbers of slots numpy has no array for, with an appliance and without one: 2**63 "
        "is no dimension, and from 2**60 on the floats of a row have more bytes than 63 bits "
        "count, also in an array without rows. Without an appliance 2**60 - 1 and 2**57 "
        "slots give arrays without elements. (An appliance and 2**57 slots are more memory "
        "than a machine has, MemoryError: not recorded.)",
    )
    one = (app.ApplianceParams(run_energy_wh=()),)
    for label, power, less in (
        ("2**63 slots: no dimension of numpy", 63, 0),
        ("2**63 - 1 slots: more bytes than 63 bits count", 63, 1),
        ("2**60 slots: more bytes than 63 bits count", 60, 0),
    ):
        case.call(f"an appliance, {label}", one, power, less)
        case.call(f"no appliance, {label}", (), power, less)
    case.call("no appliance, 2**60 - 1 slots: arrays without elements", (), 60, 1)
    case.call("no appliance, 2**57 slots: arrays without elements", (), 57, 0)
    return case


def _pack_case() -> Case:
    case = Case(
        "models/appliance/pack_appliances",
        app.pack_appliances,
        "No appliance, each appliance alone and all together, with horizons of 0 slots and more.",
    )
    case.call("no appliance", (), SLOTS)
    for index, appliance in enumerate(APPLIANCES):
        case.call(f"appliance {index}", (appliance,), SLOTS)
    case.call("all appliances", APPLIANCES, SLOTS)
    case.call("all appliances, no slots", APPLIANCES, 0)
    case.call("all appliances, one slot", APPLIANCES, 1)
    return case


def _load_case() -> Case:
    case = Case(
        "models/appliance/appliance_load_wh",
        app.appliance_load_wh,
        "Each appliance with no start, one start, a start that is not run (negative), "
        "overlapping cycles, a cycle cut off by the end of the horizon and starts at and "
        "behind the end. Starts one slot apart, in rising and in falling order, and random "
        f"starts of numpy default_rng({SEED + 1}) on a cycle of very different energies: there "
        "the result depends on the order in which the cycles are added. The output array "
        "holds other values before each call.",
    )
    rng = np.random.default_rng(SEED + 1)
    run_energy, run_slots, pinned = app.pack_appliances(APPLIANCES, SLOTS)
    for index in range(len(APPLIANCES)):
        for label, starts in (
            ("no start", ()),
            ("start at 0", (0,)),
            ("not run", (-1,)),
            ("two cycles", (2, 7)),
            ("overlapping cycles", (4, 5, 5)),
            ("cut off at the end", (SLOTS - 2,)),
            ("at and behind the end", (SLOTS, SLOTS + 5)),
            ("mixed", (-1, 0, -3, SLOTS - 1, 3)),
            ("one slot apart, rising", (0, 1, 2)),
            ("one slot apart, falling", (2, 1, 0)),
        ):
            out = np.full(SLOTS, -99.5)
            case.call(
                f"appliance {index}, {label}",
                run_energy,
                run_slots,
                pinned,
                np.array(starts, dtype=np.int64),
                index,
                SLOTS,
                out,
            )
    rough = len(APPLIANCES) - 1
    for run in range(ROUGH_RUNS):
        out = np.full(SLOTS, 0.25 * run)
        case.call(
            f"appliance {rough}, random starts {run}",
            run_energy,
            run_slots,
            pinned,
            rng.integers(-2, SLOTS + 1, int(rng.integers(3, 9))),
            rough,
            SLOTS,
            out,
        )
    return case


def record() -> list[Case]:
    """Record one case per function of the appliance model."""
    return [_pack_case(), _slots_case(), _load_case()]
