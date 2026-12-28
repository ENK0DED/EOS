"""How long stored forecast values are valid."""

import numpy as np

from akkudoktoreos.optimization.forecast import validity_seconds
from parity.case import Case

START = 1733785200


def validity(stamps: list[float], records: list[float]) -> list[float]:
    """The validity of each stored value."""
    return validity_seconds(np.array(stamps), np.array(records)).tolist()


def record() -> list[Case]:
    """Record regular, sparse and unfinished grids."""
    case = Case(
        "forecastvalidity/validity", validity, "Validity on mixed, sparse and unfinished grids."
    )
    for label, distances in (
        ("one", []),
        ("quarters", [900] * 6),
        ("quarters then hours", [900, 900, 900, 3600, 3600, 3600, 3600]),
        ("three hours are a gap", [900, 900, 900, 3600, 3600, 3600]),
        ("hours then quarters", [3600, 3600, 900, 900]),
        ("days", [86400, 86400, 86400, 86400, 86400]),
        ("fractions", [899.9995, 900.0004, 900.0011, 900.0]),
    ):
        stamps = [float(START)]
        for distance in distances:
            stamps.append(stamps[-1] + distance)
        case.call(label, stamps, [*stamps])
        case.call(f"{label}, records without a value", stamps, sorted({*stamps, START + 600.0}))
    return [case]
