"""The harness of the golden cases of the forecast providers that ask a service.

A provider of ``akkudoktoreos/prediction`` reads the configuration, the start of the
energy management and its own records, asks a service with ``requests`` and writes
records. ``run_update`` runs ``_update_data`` of a fresh provider instance with:

- the clock and local zone of ``ctx`` (``parity/targets/datetimeutil.py``);
- the stand-ins of ``parity/datastandin.py`` for ``get_config``, ``get_ems`` and
  ``get_database`` (no database: the records stay in memory), with the sections of the
  configuration of ``setup`` (``general``: ``timezone``, ``latitude``, ``longitude``;
  ``prediction``: ``hours``, ``historic_hours``; the settings models of the provider,
  validated by their pydantic classes);
- the fixture transport of the REST cases (``parity/rest/harness.py``, ``_pin_network``)
  for every outgoing request, restored after the call;
- the request cache (``cache_request`` of ``prediction/predictionabc.py``) bypassed:
  ``_request_forecast`` runs its undecorated body, as on a cache miss.

Records cross as columns (``records``): the instants in microseconds since 1970 UTC,
the zone of each ``date_time``, and one column per key of ``model_dump`` (floats with
NaN, a mask of ``None``). Bodies of fixtures cross as ``uint8`` arrays, so that a body
used in several calls is stored once.
"""

import asyncio
import contextlib
import inspect
import socket
from types import SimpleNamespace
from typing import Any, Iterator, Optional

import numpy as np
import requests
import requests.adapters

from parity.datastandin import decode, stand_ins
from parity.logcapture import messages
from parity.rest import harness
from parity.targets.datetimeutil import _context, frozen_process


def body_array(text: str) -> np.ndarray:
    """The bytes of a body (UTF-8) as a ``uint8`` array."""
    return np.frombuffer(text.encode("utf-8"), dtype=np.uint8).copy()


def reply(
    method: str,
    url: str,
    body: Any,
    status: int = 200,
    headers: Optional[list[list[str]]] = None,
) -> dict[str, Any]:
    """A fixture that answers; ``body`` is a ``uint8`` array (``body_array``)."""
    return {
        "method": method,
        "url": url,
        "status": status,
        "headers": [["content-type", "application/json"]] if headers is None else headers,
        "body": body,
    }


def failing(method: str, url: str) -> dict[str, Any]:
    """A fixture whose request fails as without a network."""
    return {"method": method, "url": url, "error": "connection"}


def _fixtures(table: list[dict[str, Any]]) -> list[harness.Fixture]:
    fixtures = []
    for item in table:
        if "error" in item:
            fixtures.append(harness.Fixture(method=item["method"], url=item["url"], error="x"))
            continue
        fixtures.append(
            harness.Fixture(
                method=item["method"],
                url=item["url"],
                status=item["status"],
                headers=tuple((name, value) for name, value in item["headers"]),
                body=bytes(np.asarray(item["body"], dtype=np.uint8).tobytes()),
            )
        )
    return fixtures


@contextlib.contextmanager
def network(table: list[dict[str, Any]]) -> Iterator[Any]:
    """Answer ``requests`` from the fixtures for the duration of the block."""
    saved_send = requests.adapters.HTTPAdapter.send
    saved_socket = (socket.getaddrinfo, socket.socket.connect, socket.socket.connect_ex)
    harness.PINS.outgoing = []
    harness.PINS.unanswered = []
    try:
        harness._pin_network(_fixtures(table))
        yield harness.PINS
    finally:
        requests.adapters.HTTPAdapter.send = saved_send  # type: ignore[method-assign]
        socket.getaddrinfo, socket.socket.connect, socket.socket.connect_ex = saved_socket  # type: ignore[method-assign]


@contextlib.contextmanager
def uncached(cls: type) -> Iterator[None]:
    """Run ``cls._request_forecast`` without the request cache of ``cache_request``."""
    decorated = cls.__dict__.get("_request_forecast")
    if decorated is None:
        yield
        return
    nonlocals = inspect.getclosurevars(decorated).nonlocals
    body = nonlocals.get("func")
    if body is None:  # not wrapped by cache_in_file
        yield
        return

    def call(self: Any, *args: Any, force_update: Any = False) -> Any:
        return body(self, *args)

    setattr(cls, "_request_forecast", call)
    try:
        yield
    finally:
        setattr(cls, "_request_forecast", decorated)


@contextlib.contextmanager
def module_names(module: Any, **replaced: Any) -> Iterator[None]:
    """Replace names in a module for the duration of the block."""
    saved = {name: getattr(module, name) for name in replaced}
    for name, value in replaced.items():
        setattr(module, name, value)
    try:
        yield
    finally:
        for name, value in saved.items():
            setattr(module, name, value)


def _float_or_none(value: Any) -> Any:
    if isinstance(value, np.generic):
        value = value.item()
    return value


def records(dumped: list[dict[str, Any]], keys: list[str]) -> dict[str, Any]:
    """The records of ``to_dict`` as columns (see the module docstring)."""
    instants = []
    zones = []
    columns: dict[str, Any] = {}
    for key in keys:
        columns[key] = []
    for record in dumped:
        moment = record["date_time"]
        instants.append(_instant_us(moment))
        zones.append(getattr(moment, "timezone_name", None) or str(moment.tzinfo))
        for key in keys:
            columns[key].append(_float_or_none(record.get(key)))
    encoded: dict[str, Any] = {
        "instants": np.array(instants, dtype=np.int64),
        "zones": zones,
    }
    for key in keys:
        values = columns[key]
        encoded[key] = {
            "float": np.array([np.nan if v is None else float(v) for v in values], dtype=float),
            "none": np.array([v is None for v in values], dtype=bool),
        }
    return encoded


def _instant_us(moment: Any) -> int:
    return int(moment.int_timestamp) * 1_000_000 + int(moment.microsecond)


def error(exception: BaseException) -> list[str]:
    """Class and ``str`` of an exception."""
    return [type(exception).__name__, str(exception)]


def configure(config: Any, setup: dict[str, Any]) -> None:
    """The sections ``general`` and ``prediction`` of the stand-in configuration."""
    config.general.latitude = setup.get("latitude")
    config.general.longitude = setup.get("longitude")
    config.prediction = SimpleNamespace(
        hours=setup.get("hours", 48), historic_hours=setup.get("historic_hours", 48)
    )


def run_update(  # noqa: PLR0913
    cls: type,
    ctx: dict[str, Any],
    setup: dict[str, Any],
    fixtures: list[dict[str, Any]],
    before: list[list[Any]],
    keys: list[str],
    sections: dict[str, Any],
    patches: Optional[list[tuple[Any, dict[str, Any]]]] = None,
    measurement: Any = None,
) -> dict[str, Any]:
    """``_update_data()`` of a fresh ``cls`` (see the module docstring).

    Args:
        cls: The provider class.
        ctx: The process (``datetimeutil._context``).
        setup: ``timezone``, ``ems_start`` (``[iso, zone]``), ``latitude``,
            ``longitude``, ``hours``, ``historic_hours``.
        fixtures: The answers to the outgoing requests.
        before: Records written before the update: ``[[iso, zone], {key: value}]``.
        keys: The keys of the records, in the order of ``model_dump``.
        sections: Attributes of the configuration (``pvforecast``, ``load``, ...).
        patches: Names replaced in modules for the call: ``(module, {name: value})``.
        measurement: The stand-in of ``get_measurement()``.

    Returns:
        ``outcome``: ``None`` or the exception; ``records``: the records afterwards;
        ``outgoing``: the outgoing requests; ``messages``: what the update logged
        (``parity/logcapture.py``).
    """
    from akkudoktoreos.core import coreabc

    standin = {"timezone": setup.get("timezone"), "ems_start": setup.get("ems_start")}
    saved_measurement = coreabc.get_measurement
    with contextlib.ExitStack() as stack:
        stack.enter_context(frozen_process(ctx["now"]))
        stack.enter_context(_context(ctx))
        config = stack.enter_context(stand_ins(standin))
        configure(config, setup)
        for name, value in sections.items():
            setattr(config, name, value)
        for module, names in patches or []:
            stack.enter_context(module_names(module, **names))
        if measurement is not None:
            coreabc.get_measurement = lambda *args, **kwargs: measurement
            stack.callback(setattr, coreabc, "get_measurement", saved_measurement)
        stack.enter_context(uncached(cls))
        cls.reset_instance()  # type: ignore[attr-defined]
        provider = cls()
        stack.callback(cls.reset_instance)  # type: ignore[attr-defined]

        async def run() -> dict[str, Any]:
            for date, values in before:
                await provider.update_value(decode({"dt": date}), values)
            outcome: Optional[list[str]] = None
            with network(fixtures) as pins, messages() as logged:
                try:
                    await provider._update_data()
                except Exception as exception:  # noqa: BLE001 - every exception is an outcome
                    outcome = error(exception)
                outgoing = list(pins.outgoing)
            dumped = (await provider.to_dict_async())["records"]
            return {
                "outcome": outcome,
                "records": records(dumped, keys),
                "outgoing": outgoing,
                "messages": logged,
            }

        return asyncio.run(run())
