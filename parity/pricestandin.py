"""Stand-ins and the plain encoding for the golden cases of the price providers.

A provider of ``prediction/elecprice*.py`` reads the configuration, the energy
management, the database and the prediction container through ``get_config``,
``get_ems``, ``get_database`` and ``get_prediction`` of ``core/coreabc.py``.
``stand_ins`` replaces them for one call with plain objects built from a ``setup`` dict:

- ``timezone``: ``config.general.timezone``;
- ``hours``, ``historic_hours``: ``config.prediction.hours`` and ``historic_hours``;
- ``provider``: ``config.elecprice.provider``;
- ``bidding_zone``: ``config.elecprice.energycharts.bidding_zone``;
- ``filter_id``, ``region``: ``config.elecprice.smard``;
- ``access_token``, ``home_id``: ``config.elecprice.tibber``;
- ``ems_start``: ``get_ems().start_datetime`` as ``[iso, zone]`` (or ``None``);
- ``fees``: the records of an enabled fee provider (``FeeSequence``) as a list of
  ``[instant_us, consumption_amt_wh, consumption_percent_amt]`` (a value ``None`` is not
  set), or ``None`` for no enabled fee provider.

The prediction container is ``DataContainer.keys_to_dataframe`` of the reference over the
enabled fee provider. The database is closed: the sequences keep their records in memory.
``pandas.Timestamp.now`` reads the frozen clock of the call (``ctx["now"]``).

The network is the fixture harness of the REST cases (``parity/rest/harness.py``,
``_pin_network``); ``time.sleep`` of the retries does not wait and is noted. The file
cache of ``cache_request`` is left out: the request method runs on every call, as with an
empty cache (``uncached``).
"""

import contextlib
import functools
from types import SimpleNamespace
from typing import Any, Callable, Iterator, Optional

import pandas as pd
import requests
import requests.adapters
from pydantic import Field

from akkudoktoreos.core import coreabc
from akkudoktoreos.core.dataabc import DataContainer, DataSequence
from akkudoktoreos.prediction.elecfeeabc import ElecFeeDataRecord
from akkudoktoreos.utils.datetimeutil import to_datetime
from parity.datastandin import _ClosedDatabase


class FeeSequence(DataSequence[ElecFeeDataRecord]):
    """An enabled fee provider: ``ElecFeeDataRecord`` records in memory."""

    records: list[ElecFeeDataRecord] = Field(default_factory=list)

    @classmethod
    def provider_id(cls) -> str:
        """The id of the stand-in."""
        return "ParityFee"

    def enabled(self) -> bool:
        """Always enabled."""
        return True

    def db_namespace(self) -> str:
        """The namespace."""
        return "ParityFee"


def instant(dt: Any) -> int:
    """Microseconds since 1970-01-01 UTC of an aware date-time or ``pd.Timestamp``."""
    return int(pd.Timestamp(dt).as_unit("us").asm8.view("i8"))


def _dt(spec: Optional[list[str]]) -> Any:
    if spec is None:
        return None
    iso, zone = spec
    return to_datetime(iso, in_timezone=zone)


def _config(setup: dict[str, Any]) -> Any:
    return SimpleNamespace(
        general=SimpleNamespace(timezone=setup.get("timezone"), data_folder_path=None),
        prediction=SimpleNamespace(
            hours=setup.get("hours", 48), historic_hours=setup.get("historic_hours", 48)
        ),
        elecprice=SimpleNamespace(
            provider=setup.get("provider"),
            energycharts=SimpleNamespace(bidding_zone=setup.get("bidding_zone", "DE-LU")),
            smard=SimpleNamespace(
                filter_id=setup.get("filter_id", 4169), region=setup.get("region", "DE")
            ),
            tibber=SimpleNamespace(
                access_token=setup.get("access_token"), home_id=setup.get("home_id")
            ),
        ),
        database=SimpleNamespace(
            provider=None,
            keep_duration_h=None,
            autosave_interval_sec=None,
            initial_load_window_h=None,
        ),
    )


async def fee_provider(rows: list[list[Any]]) -> FeeSequence:
    """A fresh ``FeeSequence`` with the rows of ``setup["fees"]``."""
    provider = FeeSequence()
    for us, amount, percent in rows:
        values: dict[str, Any] = {}
        if amount is not None:
            values["elecfee_consumption_amt_wh"] = amount
        if percent is not None:
            values["elecfee_consumption_percent_amt"] = percent
        moment = pd.Timestamp(us, unit="us", tz="UTC").to_pydatetime()
        await provider.update_value(to_datetime(moment), values)
    return provider


class Network:
    """The fixture harness of ``parity/rest/harness.py`` for one call."""

    def __init__(self, fixtures: list[dict[str, Any]]) -> None:
        self.fixtures = fixtures
        self.sleeps: list[float] = []

    @contextlib.contextmanager
    def pinned(self, modules: list[Any]) -> Iterator["Network"]:
        """Answer ``requests`` from the fixtures; ``time.sleep`` of ``modules`` notes."""
        import socket

        from parity.rest import harness

        saved_send = requests.adapters.HTTPAdapter.send
        saved_socket = (socket.getaddrinfo, socket.socket.connect, socket.socket.connect_ex)
        saved_time = [module.time for module in modules]
        harness.PINS.outgoing = []
        harness.PINS.unanswered = []
        try:
            harness._pin_network([harness.Fixture.from_json(item) for item in self.fixtures])
            for module in modules:
                module.time = harness._module_proxy(module.time, sleep=self.sleeps.append)
            yield self
        finally:
            requests.adapters.HTTPAdapter.send = saved_send  # type: ignore[method-assign]
            socket.getaddrinfo, socket.socket.connect, socket.socket.connect_ex = saved_socket  # type: ignore[method-assign]
            for module, saved in zip(modules, saved_time):
                module.time = saved

    @staticmethod
    def outgoing() -> list[str]:
        """The requests sent since ``pinned``."""
        from parity.rest import harness

        return harness.PINS.take_outgoing()


def uncached(cls: type, name: str = "_request_forecast") -> Callable[..., Any]:
    """The request method of ``cls`` without the file cache of ``cache_request``.

    ``cache_in_file`` keeps the decorated function in the closure of its wrapper
    (``func``); the method returned drops the control argument ``force_update`` the
    wrapper takes.
    """
    wrapper = cls.__dict__[name]
    func = wrapper.__closure__[wrapper.__code__.co_freevars.index("func")].cell_contents

    @functools.wraps(func)
    def method(self: Any, *args: Any, force_update: Optional[bool] = None, **kwargs: Any) -> Any:
        return func(self, *args, **kwargs)

    return method


@contextlib.contextmanager
def stand_ins(setup: dict[str, Any], fees: Optional[FeeSequence], now_us: int) -> Iterator[Any]:
    """Replace ``get_config``, ``get_ems``, ``get_database`` and ``get_prediction``."""
    saved = (coreabc.get_config, coreabc.get_ems, coreabc.get_database, coreabc.get_prediction)
    saved_now = pd.Timestamp.__dict__["now"]
    config = _config(setup)
    ems = SimpleNamespace(start_datetime=_dt(setup.get("ems_start")))
    database = _ClosedDatabase(0)
    container: Any = SimpleNamespace(enabled_providers=[] if fees is None else [fees])
    container.key_to_series = functools.partial(DataContainer.key_to_series, container)
    prediction = SimpleNamespace(
        keys_to_dataframe=functools.partial(DataContainer.keys_to_dataframe, container)
    )

    def pandas_now(cls: type, tz: Any = None) -> pd.Timestamp:
        stamp = pd.Timestamp(now_us, unit="us", tz="UTC")
        if tz is None:
            return stamp.tz_localize(None)
        return stamp.tz_convert(tz)

    try:
        coreabc.get_config = lambda *args, **kwargs: config
        coreabc.get_ems = lambda *args, **kwargs: ems  # type: ignore[assignment]
        coreabc.get_database = lambda *args, **kwargs: database  # type: ignore[assignment]
        coreabc.get_prediction = lambda *args, **kwargs: prediction  # type: ignore[assignment]
        pd.Timestamp.now = classmethod(pandas_now)  # type: ignore[method-assign,assignment]
        yield config
    finally:
        coreabc.get_config, coreabc.get_ems, coreabc.get_database, coreabc.get_prediction = saved
        pd.Timestamp.now = saved_now  # type: ignore[method-assign]
