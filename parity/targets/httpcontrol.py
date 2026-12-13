"""Golden cases of the test-only control routes of the REST cases.

``parity.rest.harness._add_control`` adds ``PUT /__parity/clock`` and
``POST /__parity/step`` to a small FastAPI application with the exception handlers of
``akkudoktoreos.server.rest.error``, as it adds them to the server of a case. The
retention manager of the steps is made here with stand-in jobs (``jobs``: name, kind and
interval setting of each, in the order of registration); ``harness.set_clock`` is
replaced by a recorder, so the clocks of this process stay as they are.

``answer`` sends the requests one after the other and records each answer (status,
headers, body, the class of an exception raised out of the application), the instants
the clock route set (microseconds since 1970-01-01 UTC), the log lines (level, message
without the endpoint context of ``str(RequestValidationError)``, exception class) and
what the jobs and hooks noted.
"""

from typing import Any, Optional

from fastapi import FastAPI
from loguru import logger

from akkudoktoreos.server import retentionmanager
from akkudoktoreos.server.rest import error as rest_error
from parity.case import Case
from parity.rest import harness
from parity.targets.httprequests import asgi_answer


class _StandStill:
    """``time`` of the retention manager: ``monotonic`` stands at 0.0."""

    @staticmethod
    def monotonic() -> float:
        return 0.0


def _job(name: str, kind: str, events: list[str]) -> tuple[Any, Any]:
    """The function and the ``on_exception`` hook of a stand-in job of ``kind``."""

    def run_ok() -> None:
        events.append(f"run {name}")

    async def run_async_ok() -> None:
        events.append(f"run {name}")

    def run_fail() -> None:
        events.append(f"run {name}")
        raise ValueError("job failed")

    def on_exception(exc: Exception) -> None:
        events.append(f"hook {name} {exc!r}")

    def on_exception_fail(exc: Exception) -> None:
        raise KeyError("hook")

    kinds = {
        "ok": (run_ok, None),
        "async-ok": (run_async_ok, None),
        "fail": (run_fail, None),
        "fail-hook": (run_fail, on_exception),
        "fail-hook-raises": (run_fail, on_exception_fail),
    }
    return kinds[kind]


def answer(jobs: Optional[list[list[Any]]], requests: list[list[Any]]) -> dict[str, Any]:
    """Send ``requests`` to an application with the control routes.

    Args:
        jobs: ``[name, kind, interval]`` of each job of the retention manager, or
            ``None``: the lifespan made no retention manager.
        requests: ``[method, target, headers, body]`` of each request, headers as
            ``[name, value]`` text pairs, the body as text (UTF-8).

    Returns:
        ``answers`` (``[status, headers, body, raised]`` of each request), ``clock``,
        ``log`` and ``events``.
    """
    events: list[str] = []
    clock: list[int] = []
    lines: list[list[Optional[str]]] = []
    config: dict[str, Any] = {}

    def sink(message: Any) -> None:
        record = message.record
        exception = record["exception"]
        lines.append(
            [
                record["level"].name,
                # The file, line and function of the endpoint (``str(ValidationException)``)
                # name this checkout: the text before them is recorded.
                record["message"].split('\n\n  File "')[0],
                type(exception.value).__name__ if exception is not None else None,
            ]
        )

    app = FastAPI()
    harness._add_control(app)
    rest_error.register_problem_handlers(app)
    manager = None
    if jobs is not None:
        manager = retentionmanager.RetentionManager(config.__getitem__)
        for name, kind, interval in jobs:
            config[f"interval.{name}"] = interval
            func, hook = _job(name, kind, events)
            manager.register(name, func, interval_attr=f"interval.{name}", on_exception=hook)

    original = (harness.PINS.retention_manager, harness.set_clock, retentionmanager.time)
    harness.PINS.retention_manager = manager
    harness.set_clock = clock.append  # type: ignore[assignment]
    retentionmanager.time = _StandStill  # type: ignore[assignment]
    sink_id = logger.add(sink, level="DEBUG", format="{message}")
    answers: list[list[Any]] = []
    try:
        for method, target, headers, body in requests:
            sent = [[b"host", b"localhost:8503"]] + [
                [name.encode("latin-1"), value.encode("latin-1")] for name, value in headers
            ]
            status, answered, content, raised = asgi_answer(
                app, method, target.encode("ascii"), sent, body.encode("utf-8")
            )
            answers.append([status, answered, content, raised])
    finally:
        logger.remove(sink_id)
        harness.PINS.retention_manager, harness.set_clock, retentionmanager.time = original
    return {"answers": answers, "clock": clock, "log": lines, "events": events}


def _json() -> list[list[str]]:
    # A new list for each request: a recorded input shares no object with another.
    return [["content-type", "application/json"]]


def _clock(body: str, headers: Optional[list[list[str]]] = None) -> list[Any]:
    return ["PUT", "/__parity/clock", _json() if headers is None else headers, body]


def _step() -> list[Any]:
    return ["POST", "/__parity/step", [], ""]


def record() -> list[Case]:
    """Record the cases of the control routes."""
    clock = Case(
        "http/control/answer_clock",
        answer,
        "PUT /__parity/clock: an instant with offset moves the clock and is answered as "
        "compact JSON; other offsets, fractions, extra keys; a missing key, an instant "
        "without offset or not ISO 8601 as unexpected exceptions; bodies that are no "
        "dict[str, str] as validation errors.",
    )
    clock.call(
        "instants",
        None,
        [
            _clock('{"now":"2026-09-16T09:20:30.500000+00:00"}'),
            _clock('{ "now" : "2026-09-16T11:20:30+02:00" }'),
            _clock('{"now":"2026-09-16T08:20:30Z","other":"x"}'),
            _clock('{"now":"1969-12-31T23:59:59.999999+00:00"}'),
            _clock('{"now":"2026-09-16 08:20:30-05:30"}'),
            _clock('{"now":"2026-09-16T08:20:30.123456+00:00"}', headers=[]),
        ],
    )
    clock.call(
        "refused",
        None,
        [
            _clock('{"later":"2026-09-16T09:20:30+00:00"}'),
            _clock('{"now":"2026-09-16T09:20:30"}'),
            _clock('{"now":"tomorrow"}'),
            _clock('{"now":5}'),
            _clock('["2026-09-16T09:20:30+00:00"]'),
            _clock(""),
            _clock("{"),
            ["GET", "/__parity/clock", [], ""],
        ],
    )
    step = Case(
        "http/control/answer_step",
        answer,
        "POST /__parity/step: every enabled job once in the order of registration, "
        "supervise_eosdash and jobs with interval None skipped, failed jobs named "
        "'<name>: failed' and logged; a hook that raises as unexpected exception; no "
        "retention manager answers no jobs.",
    )
    step.call("no retention manager", None, [_step()])
    step.call("no jobs", [], [_step()])
    step.call(
        "jobs",
        [
            ["supervise_eosdash", "ok", 5.0],
            ["first", "ok", 60],
            ["disabled", "ok", None],
            ["second", "async-ok", 300.0],
            ["failing", "fail", 10],
            ["hooked", "fail-hook", 0],
            ["last", "ok", 3600],
        ],
        [_step(), _step()],
    )
    step.call(
        "hook raises",
        [["before", "ok", 1], ["broken", "fail-hook-raises", 1], ["after", "ok", 1]],
        [_step(), ["POST", "/__parity/step", _json(), "{}"], ["GET", "/__parity/step", [], ""]],
    )
    return [clock, step]
