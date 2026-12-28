"""Golden cases of ``akkudoktoreos.server.retentionmanager``: the manager of periodic jobs.

``scenario`` drives one ``RetentionManager`` through a list of steps and records what it
logged (loguru: level, message, exception class), what the jobs and hooks noted (events)
and the result of each step. The manager's clock is an input: ``time.monotonic`` of the
module reads the value the steps set; the sleeps of its tick loop (``run``) are recorded
and end the loop by cancellation after a given number. The jobs are of fixed kinds:

- ``ok``, ``async-ok``: note ``run <name>``;
- ``fail``, ``async-fail``: note and raise ``ValueError('job failed')``,
  ``RuntimeError('async failed')``;
- ``slow``: moves the clock 2.5 s on while it runs;
- ``block``: an async job that waits until the step ``release``.

Hooks (``on_exception``): ``hook``, ``async-hook`` note ``hook <name> <repr(exc)>``;
``hook-fail`` raises ``KeyError('hook')``. The configuration is a dict; the values
``"<KeyError>"``, ``"<IndexError>"`` and ``"<RuntimeError>"`` make the getter raise.

Steps: ``config key value``, ``time t``, ``register name kind attr fallback hook`` and
optionally the key of the startup delay,
``unregister name``, ``tick`` (and wait for the jobs it started), ``tick-nowait``,
``release``, ``status``, ``run_job name`` (what the control route ``step`` calls),
``shutdown``, ``run tick_interval activation check_interval sleeps`` (``activation``: a
list of results of the condition, ``"raise"`` for an exception, or ``None`` for no
condition).
"""

import asyncio
from typing import Any, Optional

from loguru import logger

from akkudoktoreos.server import retentionmanager
from parity.case import Case

_RAISING = {
    "<KeyError>": KeyError,
    "<IndexError>": IndexError,
    "<RuntimeError>": RuntimeError,
}


class _Clock:
    """The monotonic clock the steps set."""

    def __init__(self) -> None:
        self.now = 0.0

    def monotonic(self) -> float:
        return self.now


class _TimeProxy:
    """``time`` of the module with the steps' clock."""

    def __init__(self, clock: _Clock) -> None:
        self._clock = clock

    def monotonic(self) -> float:
        return self._clock.monotonic()


async def _scenario(
    clock: _Clock, shutdown_timeout: float, steps: list[list[Any]]
) -> dict[str, Any]:
    config: dict[str, Any] = {}
    events: list[str] = []
    results: list[Any] = []
    release = asyncio.Event()

    def getter(key: str) -> Any:
        value = config.get(key, "<KeyError>")
        if isinstance(value, str) and value in _RAISING:
            if value == "<RuntimeError>":
                raise RuntimeError("broken getter")
            raise _RAISING[value](key)
        return value

    def job(name: str, kind: str) -> Any:
        if kind == "ok":

            def run_ok() -> None:
                events.append(f"run {name}")

            return run_ok
        if kind == "async-ok":

            async def run_async_ok() -> None:
                events.append(f"run {name}")

            return run_async_ok
        if kind == "fail":

            def run_fail() -> None:
                events.append(f"run {name}")
                raise ValueError("job failed")

            return run_fail
        if kind == "async-fail":

            async def run_async_fail() -> None:
                events.append(f"run {name}")
                raise RuntimeError("async failed")

            return run_async_fail
        if kind == "slow":

            def run_slow() -> None:
                events.append(f"run {name}")
                clock.now += 2.5

            return run_slow
        if kind == "block":

            async def run_block() -> None:
                events.append(f"start {name}")
                await release.wait()
                events.append(f"end {name}")

            return run_block
        raise ValueError(f"unknown job kind {kind}")

    def hook(name: str, kind: Optional[str]) -> Any:
        if kind is None:
            return None
        if kind == "hook":

            def on_exception(exc: Exception) -> None:
                events.append(f"hook {name} {exc!r}")

            return on_exception
        if kind == "async-hook":

            async def on_exception_async(exc: Exception) -> None:
                events.append(f"hook {name} {exc!r}")

            return on_exception_async
        if kind == "hook-fail":

            def on_exception_fail(exc: Exception) -> None:
                raise KeyError("hook")

            return on_exception_fail
        raise ValueError(f"unknown hook kind {kind}")

    manager = retentionmanager.RetentionManager(getter, shutdown_timeout=shutdown_timeout)

    async def settle() -> None:
        for _ in range(5):
            await asyncio.sleep(0)
        await asyncio.gather(*list(manager._running_tasks), return_exceptions=True)
        for _ in range(5):
            await asyncio.sleep(0)

    async def run_loop(
        tick_interval: float,
        activation: Optional[list[Any]],
        check_interval: float,
        sleeps: int,
    ) -> Any:
        real_sleep = asyncio.sleep
        count = [0]

        async def fake_sleep(delay: float) -> None:
            events.append(f"sleep {delay!r}")
            clock.now += delay
            count[0] += 1
            await real_sleep(0)
            await real_sleep(0)
            if count[0] >= sleeps:
                raise asyncio.CancelledError()

        answers = list(activation) if activation is not None else []

        def condition() -> bool:
            answer = answers.pop(0)
            if answer == "raise":
                raise RuntimeError("not ready")
            return bool(answer)

        proxy: Any = type("AsyncioProxy", (), {})()
        for name in dir(asyncio):
            if not name.startswith("__"):
                setattr(proxy, name, getattr(asyncio, name))
        proxy.sleep = fake_sleep
        retentionmanager.asyncio = proxy
        try:
            await manager.run(
                tick_interval=tick_interval,
                activation_condition=condition if activation is not None else None,
                activation_check_interval=check_interval,
            )
        except asyncio.CancelledError:
            return ["cancelled"]
        except Exception as error:  # noqa: BLE001 - recorded
            return ["raised", type(error).__name__, str(error)]
        finally:
            retentionmanager.asyncio = asyncio
        return ["returned"]

    for step in steps:
        op = step[0]
        result: Any = None
        if op == "config":
            config[step[1]] = step[2]
        elif op == "time":
            clock.now = step[1]
        elif op == "register":
            name, kind, attr, fallback, hook_kind, *delay = step[1:]
            kwargs: dict[str, Any] = {"interval_attr": attr}
            if fallback is not None:
                kwargs["fallback_interval"] = fallback
            if hook_kind is not None:
                kwargs["on_exception"] = hook(name, hook_kind)
            if delay:
                kwargs["startup_delay_attr"] = delay[0]
            try:
                manager.register(name, job(name, kind), **kwargs)
                result = ["ok"]
            except Exception as error:  # noqa: BLE001 - recorded
                result = ["raised", type(error).__name__, str(error)]
        elif op == "unregister":
            manager.unregister(step[1])
        elif op == "tick":
            await manager.tick()
            await settle()
        elif op == "tick-nowait":
            await manager.tick()
            for _ in range(5):
                await asyncio.sleep(0)
        elif op == "release":
            release.set()
            await settle()
        elif op == "status":
            result = manager.status()
        elif op == "run_job":
            try:
                await manager._run_job(manager._jobs[step[1]])
                result = ["ok"]
            except Exception as error:  # noqa: BLE001 - recorded
                result = ["raised", type(error).__name__, str(error)]
        elif op == "shutdown":
            await manager.shutdown()
        elif op == "run":
            result = await run_loop(step[1], step[2], step[3], step[4])
            await settle()
        else:
            raise ValueError(f"unknown step {op}")
        results.append(result)
    release.set()
    await settle()
    return {"events": events, "results": results}


def scenario(shutdown_timeout: float, steps: list[list[Any]]) -> dict[str, Any]:
    """Drive a ``RetentionManager`` through ``steps`` and record what happened.

    Args:
        shutdown_timeout: ``shutdown_timeout`` of the manager.
        steps: The steps (see the module docstring).

    Returns:
        ``log`` (level, message, exception class of each loguru record), ``events`` (what
        the jobs, hooks and sleeps noted) and ``results`` (one per step).
    """
    lines: list[list[Optional[str]]] = []

    def sink(message: Any) -> None:
        record = message.record
        exception = record["exception"]
        lines.append(
            [
                record["level"].name,
                record["message"],
                type(exception.value).__name__ if exception is not None else None,
            ]
        )

    clock = _Clock()
    original_time = retentionmanager.time
    retentionmanager.time = _TimeProxy(clock)  # type: ignore[assignment]
    sink_id = logger.add(sink, level="DEBUG", format="{message}")
    try:
        outcome = asyncio.run(_scenario(clock, shutdown_timeout, steps))
    finally:
        logger.remove(sink_id)
        retentionmanager.time = original_time
    return {"log": lines, **outcome}


def record() -> list[Case]:
    """Record the cases of the retention manager."""
    case = Case(
        "http/retention/scenario",
        scenario,
        "The retention manager: registration (duplicate names, missing keys, a getter that "
        "fails), intervals (null disables, falsy values fall back, text that is no number "
        "falls back with a warning), due jobs by the monotonic clock, sync and async jobs, "
        "failures and their hooks (a tick that starts a sync job starts no other job: "
        "the thread pool and the event loop would race), durations, a running job skipped, shutdown with a job "
        "still running, the tick loop with and without an activation condition, and "
        "cancellation.",
    )
    case.call(
        "registration",
        30.0,
        [
            ["config", "a", 10],
            ["config", "b", None],
            ["config", "c", 0],
            ["config", "d", "abc"],
            ["config", "e", "<RuntimeError>"],
            ["config", "f", "<IndexError>"],
            ["config", "g", " 2.5e1 "],
            ["register", "j1", "ok", "a", None, None],
            ["register", "j1", "ok", "a", None, None],
            ["register", "j2", "ok", "missing", 7.5, None],
            ["register", "j3", "ok", "e", None, None],
            ["register", "j4", "ok", "f", None, None],
            ["register", "j5", "ok", "b", None, None],
            ["register", "j6", "ok", "c", 2, None],
            ["register", "j7", "ok", "d", None, None],
            ["register", "j8", "ok", "g", None, None],
            ["status"],
        ],
    )
    case.call(
        "ticks",
        30.0,
        [
            ["config", "a", 10],
            ["config", "b", 5.5],
            ["config", "n", None],
            ["register", "x", "ok", "a", None, None],
            ["register", "y", "async-ok", "b", None, None],
            ["register", "z", "ok", "n", None, None],
            ["time", 0.0],
            ["tick"],
            ["time", 5.5],
            ["tick"],
            ["time", 10.0],
            ["tick"],
            ["status"],
            ["time", 11.0],
            ["tick"],
            ["config", "a", "abc"],
            ["time", 30.0],
            ["tick"],
            ["unregister", "y"],
            ["unregister", "nope"],
            ["time", 400.0],
            ["tick"],
            ["status"],
        ],
    )
    case.call(
        "failures",
        30.0,
        [
            ["config", "k", 1],
            ["config", "off", None],
            ["register", "f1", "fail", "off", None, "hook"],
            ["register", "f2", "async-fail", "k", None, "async-hook"],
            ["register", "f3", "fail", "off", None, "hook-fail"],
            ["register", "f4", "fail", "off", None, None],
            ["time", 100.0],
            ["tick"],
            ["status"],
            ["run_job", "f3"],
            ["run_job", "f4"],
            ["run_job", "f1"],
            ["status"],
        ],
    )
    case.call(
        "slow job",
        30.0,
        [
            ["config", "k", 1],
            ["register", "s", "slow", "k", None, None],
            ["time", 50.0],
            ["tick"],
            ["status"],
            ["run_job", "s"],
            ["status"],
        ],
    )
    case.call(
        "running job skipped and shutdown timeout",
        0.05,
        [
            ["config", "k", 1],
            ["register", "blocker", "block", "k", None, None],
            ["register", "quick", "async-ok", "k", None, None],
            ["time", 10.0],
            ["tick-nowait"],
            ["time", 20.0],
            ["tick-nowait"],
            ["status"],
            ["shutdown"],
            ["release"],
            ["status"],
            ["shutdown"],
        ],
    )
    case.call(
        "run without condition",
        30.0,
        [
            ["config", "k", 1],
            ["register", "a", "async-ok", "k", None, None],
            ["time", 5.0],
            ["run", 5.0, None, 5.0, 3],
            ["status"],
        ],
    )
    case.call(
        "run with condition",
        30.0,
        [
            ["config", "k", 1],
            ["register", "a", "async-ok", "k", None, None],
            ["time", 5.0],
            ["run", 1, [False, False, True], 2.0, 4],
        ],
    )
    case.call(
        "run condition raises first",
        30.0,
        [
            ["config", "k", 1],
            ["register", "a", "async-ok", "k", None, None],
            ["run", 5.0, ["raise", True], 5.0, 3],
        ],
    )
    case.call(
        "run condition raises later",
        30.0,
        [
            ["config", "k", 1],
            ["register", "a", "async-ok", "k", None, None],
            ["run", 5.0, [False, "raise", True], 1.5, 4],
        ],
    )
    case.call(
        "run with a startup delay",
        30.0,
        [
            ["config", "k", 1000],
            ["config", "delay", 12],
            ["register", "a", "async-ok", "k", None, None, "delay"],
            ["register", "b", "async-ok", "k", None, None],
            ["time", 500.0],
            ["run", 5.0, None, 5.0, 5],
            ["status"],
            ["time", 1500.0],
            ["tick"],
            ["time", 1515.0],
            ["tick"],
        ],
    )
    case.call(
        "startup delay that is no number",
        30.0,
        [
            ["config", "k", 10],
            ["config", "delay", "abc"],
            ["register", "a", "async-ok", "k", None, None],
            ["register", "b", "async-ok", "k", None, None, "delay"],
            ["time", 500.0],
            ["run", 5.0, None, 5.0, 2],
            ["status"],
        ],
    )
    case.call(
        "run cancelled while waiting",
        30.0,
        [["register", "a", "async-ok", "k", None, None], ["run", 5.0, [False, False], 5.0, 1]],
    )
    return [case]
