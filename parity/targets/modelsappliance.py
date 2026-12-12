"""Golden cases of ``akkudoktoreos.devices.models.appliance``.

``appliance_load_wh`` writes its result into an argument: the case records that argument
before and after each call.
"""

import numpy as np

from akkudoktoreos.devices.models import appliance as app
from parity.case import Case

SLOTS = 12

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
)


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
        "behind the end. The output array holds other values before each call.",
    )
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
    return case


def record() -> list[Case]:
    """Record one case per function of the appliance model."""
    return [_pack_case(), _load_case()]
