"""The pinned set-up of an EOS server for the REST golden cases.

A REST case is a sequence of HTTP exchanges with one freshly started server. For the
answers to repeat, the server runs with:

- its own empty folders (``EOS_DIR`` and ``EOS_CONFIG_DIR`` point to one new folder, the
  *root* of the case),
- a frozen wall clock: every ``pendulum.DateTime.now`` (``to_datetime()``), the parsers
  of pendulum and dateutil (missing date parts and two-digit years), every
  ``pandas.Timestamp.now`` and the ``time.time`` of the residual-load price engine read
  the instant of the case and never advance (the pinning of the datetimeutil target,
  ``parity.targets.datetimeutil.frozen_process``, plus pandas and ``time.time``),
- zone data of the package ``tzdata`` only, not of the host,
- frozen measuring clocks: the ``time.perf_counter`` of the planner's search stands still,
  so measured durations are ``0.0`` and its time limit is never reached,
- deterministic random ids: the instruction ids of the energy management plan and the ids
  of reported absences, which the reference draws with ``uuid.uuid4()``, are
  ``parity_uuid(kind, n)`` for the n-th id of each kind in the process,
- no configuration from the host: the working folder is the root, and the user's
  configuration and data folders, where the reference looks for a configuration file
  when the root has none, are a folder below the root that does not exist,
- no periodic jobs: the retention manager of the lifespan does not start, so no energy
  management run, autosave, cache cleanup or database compaction happens between requests
  (each has a REST operation that a case can call instead),
- no network: an outgoing request of ``requests`` is answered from the fixtures of the case
  or fails as without a network (``requests.exceptions.ConnectionError``) and is noted as
  unanswered; any other socket connection or name lookup fails and is noted as well,
  except the UDP connection by which the server finds the address of its host (it sends
  nothing; without a network the address is ``127.0.0.1``).

The new process that restart starts is never started (a stand-in with the process id
``PINNED_PID + 1`` takes its place): it would be a second server without these pins.
Recording in the process (``in_process=True``) also pins what a server on a port cannot:
the process id that health, restart and shutdown report (``PINNED_PID``, excluded from the
comparison by the cases) and the shutdown task (not run, so the recording process lives
on). A server on a port (``parity.rest.serve``) answers its real process id and ends
after shutdown and restart as the reference does.

``install`` applies all of it; it must run before ``akkudoktoreos.server.eos`` is imported,
because that module reads the clock at import (``SERVER_STARTED_AT``).
"""

from __future__ import annotations

import contextlib
import datetime
import hashlib
import importlib
import json
import os
import random
import socket
import tempfile
import threading
import time
import types
import uuid
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Optional, Sequence
from urllib.parse import urlsplit, urlunsplit

# Variables of the set-up contract (``parity/README.md``).
ENV_NOW = "EOS_PARITY_NOW"
ENV_FIXTURES = "EOS_PARITY_FIXTURES"
# "1": the server offers the test-only control routes (``CONTROL_PREFIX``).
ENV_CONTROL = "EOS_PARITY_CONTROL"
CONTROL_PREFIX = "/__parity"
# The retention manager jobs that a step of the control does not run: the dashboard is
# not part of the REST cases.
UNSTEPPED_JOBS = ("supervise_eosdash",)

# The process id the in-process recording reports.
PINNED_PID = 4242

# Seconds the recorder waits for the shutdown task that restart or shutdown scheduled.
SHUTDOWN_WAIT = 10.0

# Seed of Python's ``random`` and of the names of temporary files.
SEED = 20261216

# The kinds of ids the reference draws with ``uuid.uuid4()``, by the module that draws them.
UUID_KINDS = {
    "akkudoktoreos.core.emplan": "plan-instruction",
    "akkudoktoreos.thermal.thermalabsences": "absence",
}

# The pins work below ``akkudoktoreos.utils.datetimeutil``: they replace the clocks it
# reads (``pendulum.DateTime.now``), before any of the package is imported. So this module
# uses the standard library's ``datetime`` directly (the boundary exception of AGENTS.md).
EPOCH = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)


def parity_uuid(kind: str, number: int) -> uuid.UUID:
    """The ``number``-th (from 1) random id of ``kind`` in a pinned server process.

    The first 16 bytes of the SHA-256 of ``eos-parity/<kind>/<number>`` with the bits of a
    version 4 UUID.
    """
    digest = hashlib.sha256(f"eos-parity/{kind}/{number}".encode("ascii")).digest()
    return uuid.UUID(bytes=digest[:16], version=4)


def instant_us(text: str) -> int:
    """Microseconds since 1970-01-01 UTC of an ISO 8601 instant with an offset."""
    moment = datetime.datetime.fromisoformat(text)
    if moment.tzinfo is None:
        raise ValueError(f"the instant {text!r} has no offset")
    return (moment - EPOCH) // datetime.timedelta(microseconds=1)


def url_without_query(url: str) -> str:
    """The URL without query and fragment: what a fixture is looked up by."""
    parts = urlsplit(url)
    return urlunsplit((parts.scheme, parts.netloc, parts.path, "", ""))


@dataclass(frozen=True)
class Fixture:
    """The answer to an outgoing HTTP request of the server.

    Attributes:
        method: HTTP method of the request.
        url: URL of the request without query (``url_without_query``). The query is not
            compared: some providers add random digits to it.
        status: Status of the answer.
        headers: Headers of the answer.
        body: Body of the answer.
        error: ``"connection"``: the request fails as without a network instead.
    """

    method: str
    url: str
    status: int = 200
    headers: tuple[tuple[str, str], ...] = (("content-type", "application/json"),)
    body: bytes = b""
    error: Optional[str] = None

    def to_json(self) -> dict[str, Any]:
        """The fixture as it is written into a case and into a fixtures file."""
        data: dict[str, Any] = {"method": self.method, "url": self.url}
        if self.error is not None:
            data["error"] = self.error
            return data
        data["status"] = self.status
        data["headers"] = [list(header) for header in self.headers]
        data["body"] = self.body.decode("utf-8")
        return data

    @classmethod
    def from_json(cls, data: dict[str, Any]) -> "Fixture":
        """Read a fixture written by ``to_json``."""
        if "error" in data:
            return cls(method=data["method"], url=data["url"], error=data["error"])
        return cls(
            method=data["method"],
            url=data["url"],
            status=data["status"],
            headers=tuple((name, value) for name, value in data["headers"]),
            body=data["body"].encode("utf-8"),
        )


@dataclass
class Pins:
    """What the pinned process noted while it served.

    Attributes:
        outgoing: Every outgoing HTTP request (``METHOD URL``), answered or not.
        unanswered: Outgoing requests and connections that no fixture answered.
        shutdown_requested: How often the shutdown task that restart or shutdown scheduled
            has run (in process: the stand-in, which only counts).
        shutdown_ran: Set when the stand-in of the shutdown task has run. The handlers
            schedule it with ``asyncio.create_task`` and answer at once, so it may run
            after the client has the answer; ``wait_for_shutdown`` waits for it.
        started: Command lines of processes that restart started (in process: not started).
        retention_manager: The retention manager of the lifespan, once it is made.
    """

    outgoing: list[str] = field(default_factory=list)
    unanswered: list[str] = field(default_factory=list)
    shutdown_requested: int = 0
    shutdown_ran: threading.Event = field(default_factory=threading.Event)
    started: list[list[str]] = field(default_factory=list)
    retention_manager: Any = None

    def wait_for_shutdown(self, timeout: float = SHUTDOWN_WAIT) -> bool:
        """Wait until the scheduled shutdown task has run, at most ``timeout`` seconds.

        Returns:
            Whether the shutdown task ran.
        """
        return self.shutdown_ran.wait(timeout) and self.shutdown_requested > 0

    def take_outgoing(self) -> list[str]:
        """Return and forget the outgoing requests noted so far."""
        taken, self.outgoing = self.outgoing, []
        return taken


PINS = Pins()


@dataclass
class Clock:
    """The frozen wall clock of the process (``set_clock`` moves it)."""

    now_us: int = 0


CLOCK = Clock()


# Kept open for the life of the process: the frozen clocks of the datetimeutil target.
_CLOCKS = contextlib.ExitStack()


def _pin_clock(now_us: int) -> None:
    """Freeze the clocks at ``now_us``.

    pendulum, its parser and dateutil's parser (with the year of a process started at
    ``now_us``) and the zone data (package ``tzdata`` only) as in the datetimeutil target
    (``frozen_process``); ``pandas.Timestamp.now`` here, which that target does not need.
    """
    import pandas as pd

    from parity.targets import datetimeutil as datetimeutil_target

    CLOCK.now_us = now_us

    def pandas_now(cls: type, tz: Any = None) -> pd.Timestamp:
        stamp = pd.Timestamp(CLOCK.now_us, unit="us", tz="UTC")
        if tz is None:  # local wall time of the process, TZ=UTC
            return stamp.tz_localize(None)
        return stamp.tz_convert(tz)

    _CLOCKS.enter_context(datetimeutil_target.frozen_process(now_us))
    pd.Timestamp.now = classmethod(pandas_now)  # type: ignore[method-assign,assignment]


def set_clock(now_us: int) -> None:
    """Move every frozen wall clock of ``_pin_clock`` and ``_pin_module_clocks`` to ``now_us``."""
    from parity.targets import datetimeutil as datetimeutil_target

    CLOCK.now_us = now_us
    datetimeutil_target.set_frozen_now(now_us)


def _module_proxy(module: types.ModuleType, **replaced: Any) -> types.SimpleNamespace:
    """A stand-in for ``module`` in one importing module, with some names replaced."""
    proxy = types.SimpleNamespace(**vars(module))
    for name, value in replaced.items():
        setattr(proxy, name, value)
    return proxy


def _pin_module_clocks(now_us: int) -> None:
    """Freeze the ``time`` functions of the modules that measure with them."""
    import importlib

    search = importlib.import_module("akkudoktoreos.optimization.search.search")
    search.time = _module_proxy(time, perf_counter=lambda: 0.0)  # type: ignore[attr-defined]
    for name in (
        "akkudoktoreos.prediction.elecpriceresidualload",
        "akkudoktoreos.prediction.elecpriceresidualloadengine",
    ):
        module = importlib.import_module(name)
        module.time = _module_proxy(time, time=lambda: CLOCK.now_us / 1e6)  # type: ignore[attr-defined]


def _pin_uuids() -> None:
    """Draw the random ids of the reference from ``parity_uuid``."""
    import importlib

    for name, kind in UUID_KINDS.items():
        module = importlib.import_module(name)
        counter = [0]

        def uuid4(kind: str = kind, counter: list[int] = counter) -> uuid.UUID:
            counter[0] += 1
            return parity_uuid(kind, counter[0])

        module.uuid = _module_proxy(uuid, uuid4=uuid4)  # type: ignore[attr-defined]


def _pin_random() -> None:
    """Seed Python's ``random`` and the names of temporary files."""
    random.seed(SEED)
    sequence = tempfile._RandomNameSequence()  # type: ignore[attr-defined]
    sequence._rng = random.Random(SEED)  # noqa: S311 - names of temporary files, no secret
    sequence._rng_pid = os.getpid()
    tempfile._name_sequence = sequence  # type: ignore[attr-defined]


def _pin_network(fixtures: Sequence[Fixture]) -> None:
    """Answer ``requests`` from the fixtures and refuse every other connection."""
    import requests
    import requests.adapters
    from requests.structures import CaseInsensitiveDict
    from requests.utils import get_encoding_from_headers

    table = {(fixture.method.upper(), fixture.url): fixture for fixture in fixtures}

    def send(self: Any, request: Any, *args: Any, **kwargs: Any) -> requests.Response:
        method = str(request.method).upper()
        shown = f"{method} {request.url}"
        PINS.outgoing.append(shown)
        fixture = table.get((method, url_without_query(str(request.url))))
        if fixture is None:
            PINS.unanswered.append(shown)
            raise requests.exceptions.ConnectionError(
                f"EOS parity: no network and no fixture for {shown}", request=request
            )
        if fixture.error is not None:
            raise requests.exceptions.ConnectionError(
                f"EOS parity: fixture fails {shown}", request=request
            )
        response = requests.Response()
        response.status_code = fixture.status
        response.headers = CaseInsensitiveDict(dict(fixture.headers))
        response._content = fixture.body
        response.encoding = get_encoding_from_headers(response.headers)
        response.reason = "OK" if fixture.status < 400 else "Error"
        response.url = str(request.url)
        response.request = request
        return response

    requests.adapters.HTTPAdapter.send = send  # type: ignore[method-assign]

    def refuse(what: str) -> OSError:
        PINS.unanswered.append(what)
        return OSError(f"EOS parity: no network ({what})")

    def getaddrinfo(host: Any, port: Any, *args: Any, **kwargs: Any) -> Any:
        raise refuse(f"name lookup of {host}:{port}")

    def connect(self: socket.socket, address: Any) -> None:
        if self.type == socket.SOCK_DGRAM:
            # ``server.get_host_ip`` connects a UDP socket (sends nothing) to find the
            # address of the host; without a network it is 127.0.0.1.
            raise OSError("EOS parity: no network")
        raise refuse(f"connection to {address}")

    def connect_ex(self: socket.socket, address: Any) -> int:
        raise refuse(f"connection to {address}")

    socket.getaddrinfo = getaddrinfo
    socket_class: Any = socket.socket
    socket_class.connect = connect
    socket_class.connect_ex = connect_ex


def _pin_host_folders() -> None:
    """Keep the server from finding a configuration outside the root of the case.

    Without ``EOS.config.json`` in ``EOS_CONFIG_DIR`` the reference looks for one in the
    user's configuration folder and in the working folder. The working folder becomes the
    root, and the user's folders (``platformdirs``) are a folder below the root that does
    not exist.
    """
    root = os.environ.get("EOS_DIR")
    if not root:
        raise RuntimeError("EOS_DIR is not set: a REST case needs a root folder")
    os.chdir(root)
    config_module: Any = importlib.import_module("akkudoktoreos.config.config")
    absent = str(Path(root) / ".no-user-folder")
    config_module.user_config_dir = lambda *args, **kwargs: absent
    config_module.user_data_dir = lambda *args, **kwargs: absent


def _pin_server(in_process: bool) -> types.ModuleType:
    """Import the server and stop its periodic jobs; pin what a port cannot (in process)."""
    import asyncio
    import subprocess  # noqa: S404 - only a stand-in of Popen is installed

    import psutil

    eos: Any = importlib.import_module("akkudoktoreos.server.eos")

    class QuietRetentionManager(eos.RetentionManager):
        """The retention manager of the lifespan without its tick loop."""

        def __init__(self, *args: Any, **kwargs: Any) -> None:
            super().__init__(*args, **kwargs)
            PINS.retention_manager = self

        async def run(self, **kwargs: Any) -> None:
            return None

    eos.RetentionManager = QuietRetentionManager

    class NotStarted:
        """Stand-in of the new process of restart: nothing is started."""

        pid = PINNED_PID + 1

        def __init__(self, command: list[str], **kwargs: Any) -> None:
            PINS.started.append([str(part) for part in command])

    eos.subprocess = _module_proxy(subprocess, Popen=NotStarted)
    module: types.ModuleType = eos
    if os.environ.get(ENV_CONTROL) == "1":
        _add_control(eos.app)
    if not in_process:
        return module

    class PinnedProcess:
        pid = PINNED_PID

    def process(*args: Any, **kwargs: Any) -> Any:
        return PinnedProcess() if not args and not kwargs else psutil.Process(*args, **kwargs)

    async def shutdown_task() -> None:
        PINS.shutdown_requested += 1
        PINS.shutdown_ran.set()
        await asyncio.sleep(0)

    eos.psutil = _module_proxy(psutil, Process=process)
    eos.server_shutdown_task = shutdown_task
    return module


def _add_control(app: Any) -> None:
    """Add the test-only control routes before every route of the server.

    ``PUT /__parity/clock`` with ``{"now": "<ISO 8601 instant with offset>"}`` moves the
    frozen clock and answers ``{"now": <the value>}``, written anew as compact JSON.
    ``POST /__parity/step`` (empty body) runs every enabled job of the retention manager
    once, in the order of registration, one after the other. This is a deterministic
    stand-in, not the real tick, which starts the jobs that are due by monotonic time
    as concurrent tasks. Jobs whose interval setting is ``null`` and ``UNSTEPPED_JOBS``
    are skipped. It answers ``{"ran": [names]}``, a job that failed as
    ``"<name>: failed"``; a failure is logged as by the tick loop.
    """
    from fastapi import Body
    from fastapi.routing import APIRoute

    async def clock(body: dict[str, str] = Body(...)) -> dict[str, str]:  # noqa: B008
        set_clock(instant_us(body["now"]))
        return {"now": body["now"]}

    async def step() -> dict[str, list[str]]:
        manager = PINS.retention_manager
        ran = []
        for job in list(manager._jobs.values()) if manager is not None else []:
            if job.name in UNSTEPPED_JOBS or job.interval() is None:
                continue
            await manager._run_job(job)
            ran.append(job.name if job.last_error is None else f"{job.name}: failed")
        return {"ran": ran}

    routes = [
        APIRoute(f"{CONTROL_PREFIX}/clock", clock, methods=["PUT"], include_in_schema=False),
        APIRoute(f"{CONTROL_PREFIX}/step", step, methods=["POST"], include_in_schema=False),
    ]
    app.router.routes[0:0] = routes


def install(now: str, fixtures: Sequence[Fixture], *, in_process: bool) -> types.ModuleType:
    """Pin this process for serving the REST cases and import the server.

    Args:
        now: The frozen instant (ISO 8601 with offset).
        fixtures: Answers of outgoing HTTP requests.
        in_process: The app is served in this process by the recorder, not on a port.

    Returns:
        The module ``akkudoktoreos.server.eos`` with its ``app``.
    """
    now_us = instant_us(now)
    _pin_random()
    _pin_clock(now_us)
    _pin_network(fixtures)
    _pin_module_clocks(now_us)
    _pin_uuids()
    _pin_host_folders()
    return _pin_server(in_process)


def read_fixtures(path: Optional[str]) -> list[Fixture]:
    """Read a fixtures file of the set-up contract (a JSON list of ``Fixture.to_json``)."""
    if not path:
        return []
    return [Fixture.from_json(item) for item in json.loads(Path(path).read_text("utf-8"))]
