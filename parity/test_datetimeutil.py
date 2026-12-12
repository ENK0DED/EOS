"""Tests of the process state the datetimeutil target sets up for a call."""

import os
import time
from collections.abc import Iterator

import pytest

from parity.targets import datetimeutil

NEW_YEAR_UTC_US = 1_704_067_200_000_000
"""2024-01-01 00:00 UTC in microseconds since the epoch."""


def _state() -> tuple[object, ...]:
    """Return what a block of the target must leave as it found it."""
    return (
        os.environ.get("TZ"),
        os.environ.get("TZDIR"),
        time.tzname,
        time.timezone,
        time.altzone,
        time.daylight,
    )


@pytest.fixture
def berlin_process() -> Iterator[None]:
    """Run a test in a process whose C library zone is Europe/Berlin, then restore it."""
    saved = {name: os.environ.get(name) for name in ("TZ", "TZDIR")}
    os.environ["TZ"] = "Europe/Berlin"
    os.environ.pop("TZDIR", None)
    time.tzset()
    try:
        yield
    finally:
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
        time.tzset()


@pytest.mark.usefixtures("berlin_process")
def test_a_utc_call_does_not_inherit_the_zone_of_the_process() -> None:
    before = _state()
    with datetimeutil._bundled_zone_data(), datetimeutil._frozen_clock():
        result = datetimeutil.to_datetime(datetimeutil._ctx(None, tz="UTC"), "2024-01-01")
    assert result["epoch_us"] == NEW_YEAR_UTC_US
    assert result["tz"] == {"type": "Timezone", "key": "UTC"}
    assert _state() == before


@pytest.mark.usefixtures("berlin_process")
def test_a_failing_setup_restores_the_process() -> None:
    before = _state()
    # localtime of the year of 2**63 seconds fails while the fields are computed.
    with pytest.raises(OSError):  # noqa: PT012 - the block must not be entered
        with datetimeutil._c_library_zone("Europe/Berlin", 2**63):
            pytest.fail("the block ran")
    assert _state() == before
