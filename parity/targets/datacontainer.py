"""Provider selection, failure handling and bulk operations of DataContainer."""

import asyncio
from typing import Any, ClassVar, Optional

from pydantic import Field

from akkudoktoreos.core.dataabc import DataContainer, DataProvider, DataRecord
from parity.case import Case
from parity.datastandin import ParityRecord, decode, encode, error, stand_ins
from parity.logcapture import messages
from parity.targets.datasequence import FALL, _ctx, _quiet, dt
from parity.targets.datetimeutil import _bundled_zone_data, _context, _frozen_clock


class Source(DataProvider[ParityRecord]):
    """A provider whose updates can fail independently of its enabled flag."""

    records: list[ParityRecord] = Field(default_factory=list)
    calls: ClassVar[list[list[Any]]] = []
    active: ClassVar[list[str]] = []
    failing: ClassVar[list[str]] = []

    def provider_id(self) -> str:
        """Return the class name."""
        return type(self).__name__

    def enabled(self) -> bool:
        """Read the active provider list."""
        return self.provider_id() in self.active

    async def _update_data(self, force_update: Optional[bool] = False) -> None:
        self.calls.append([self.provider_id(), force_update])
        if self.provider_id() in self.failing:
            raise ValueError("offline")


class Second(Source):
    """Second independent provider of the same keys."""


class OtherRecord(DataRecord):
    """A record without the keys of the other sources."""

    other_w: Optional[float] = Field(default=None, description="Other power (W)")


class Other(DataProvider[OtherRecord]):
    """Source of another key, the last provider of the container."""

    records: list[OtherRecord] = Field(default_factory=list)

    def provider_id(self) -> str:
        """Return the class name."""
        return "Other"

    def enabled(self) -> bool:
        """Read the active provider list."""
        return "Other" in Source.active

    async def _update_data(self, force_update: Optional[bool] = False) -> None:
        Source.calls.append(["Other", force_update])


class Group(DataContainer[DataProvider]):
    """Container with three sources."""

    providers: list[DataProvider] = Field(default_factory=list)


async def _exercise(force: bool) -> list[Any]:
    for cls in (Source, Second, Other, Group):
        cls.reset_instance()
    group = Group(providers=[Source(), Second(), Other()])
    for i, provider in enumerate(group.providers[:2]):
        await provider.update_value(decode(dt(FALL)), "power_w", 4.5 + i)
    outcomes: list[Any] = []
    try:
        await group.update_data(force, not force)
        outcomes.append(None)
    except RuntimeError as exc:
        # Tracebacks include installation paths. Keep each failing provider in order.
        outcomes.append([line for line in str(exc).splitlines() if line.startswith("Provider ")])
    outcomes.extend([Source.calls, sorted(group.keys()), sorted(group.record_keys_writable)])
    for name in ("Second", "unknown"):
        try:
            outcomes.append(group.provider_by_id(name).db_namespace())
        except ValueError as exc:
            outcomes.append(error(exc))
    for op, arg in (
        ("key_to_raw_series", "power_w"),
        ("key_to_series", "power_w"),
        ("key_to_array", "power_w"),
        ("key_to_series", "absent"),
        ("keys_to_dataframe", []),
        ("keys_to_dataframe", ["power_w", "power_w"]),
        ("keys_to_dataframe", ["absent"]),
        ("key_delete_by_datetime", "power_w"),
        ("key_to_raw_series", "power_w"),
        ("save", None),
        ("load", None),
        ("db_get_stats", None),
        ("db_vacuum", None),
        ("db_compact", None),
    ):
        try:
            value = await getattr(group, op)(*(() if arg is None else (arg,)))
            if op == "keys_to_dataframe":
                value = [value[key] for key in value]
            outcomes.append(encode(value))
        except Exception as exc:  # noqa: BLE001 - record each outcome
            outcomes.append(error(exc))
    return outcomes


def run(ctx: dict[str, Any], active: list[str], failing: list[str], force: bool) -> list[Any]:
    """Run one provider configuration with fresh instances. The second item is the log."""
    Source.calls, Source.active, Source.failing = [], active, failing
    with _context(ctx), stand_ins({}), messages() as logged:
        return [asyncio.run(_exercise(force)), logged]


def record() -> list[Case]:
    """Record the dispatch and update scenarios."""
    case = Case("data/container/run", run, "Dispatch, forced and failed updates and storage.")
    with _bundled_zone_data(), _frozen_clock(), _quiet():
        for active in ([], ["Source"], ["Second"], ["Source", "Second"], ["Source", "Other"]):
            for force in (False, True):
                case.call(f"{active} force {force}", _ctx(), active, ["Source", "Second"], force)
    return [case]
