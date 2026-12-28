"""Record ``coordinates`` of ``server/location.py``, the check of the home of Home Assistant."""

import json
from typing import Any, Optional

from akkudoktoreos.server import location
from parity.case import Case

VALUES = {
    "float": "52.5",
    "int": "13",
    "text": '"48.137"',
    "text with spaces, underscore and sign": '" +1_0.5\\n"',
    "text with other digits": '"\u0661\u0662.\u0665"',
    "text with an exponent": '"1e1"',
    "empty text": '""',
    "word": '"unknown"',
    "comma": '"52,5"',
    "true": "true",
    "false": "false",
    "null": "null",
    "list": "[52.5]",
    "dict": "{}",
    "NaN": "NaN",
    "NaN as text": '"nan"',
    "Infinity": "Infinity",
    "infinity as text": '"-inf"',
    "negative zero": "-0.0",
    "at the limit of latitude": "90",
    "at the lower limit of latitude": "-90.0",
    "above the limit of latitude": "90.00000000000001",
    "below the lower limit of latitude": "-90.00000000000001",
    "at the limit of longitude": "180.0",
    "at the lower limit of longitude": '"-180"',
    "above the limit of longitude": "180.00000000000003",
    "below the lower limit of longitude": "-180.00000000000003",
    "int beyond float": "1" + "0" * 400,
}


def coordinates(latitude: str, longitude: str) -> Optional[tuple[float, float]]:
    """Return ``location.coordinates`` of values in JSON, None for what the route refuses."""
    values: list[Any] = [json.loads(latitude), json.loads(longitude)]
    try:
        return location.coordinates(*values)
    except (ValueError, TypeError, OverflowError):
        return None


def record() -> list[Case]:
    """Every value as latitude and as longitude, beside a valid one."""
    case = Case(
        "server/location/coordinates",
        coordinates,
        "Numbers, texts and other values of JSON as latitude and as longitude.",
    )
    for label, value in VALUES.items():
        case.call(f"latitude: {label}", value, "11.575")
        case.call(f"longitude: {label}", "48.137", value)
    return [case]
