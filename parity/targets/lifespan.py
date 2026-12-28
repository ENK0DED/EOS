"""Golden cases of ``lifespan(app)`` of ``akkudoktoreos.server.eos``: the order of its steps.

The steps of the module (``config_initialized``, ``setup_eos_config``, ``get_config``,
``set_cache_folder``, ``singletons_init``, ``load_eos_state``, ``save_eos_state``,
``stop_eosdash``) and ``RetentionManager`` are replaced by stand-ins that note their
calls, so the lifespan runs without the server. The announcement on the network, the log
handlers of the start and the restart at the end do nothing here and are not noted. The manager notes its arguments with the
defaults of the real ``RetentionManager`` filled in; its ``run`` calls the activation
condition once and waits to be cancelled. ``lifespan`` runs the startup, notes
``serving``, lets the tasks run, and ends; a step named in ``failing`` raises
``RuntimeError('boom')``.
"""

import asyncio
import inspect
from pathlib import Path
from typing import Any, Optional

from parity.case import Case

_STEPS = ("setup_eos_config", "set_cache_folder", "singletons_init")
_ASYNC_STEPS = ("load_eos_state", "save_eos_state", "stop_eosdash")


def lifespan(
    initialized: bool, cache_path: Optional[str], failing: Optional[str]
) -> dict[str, Any]:
    """Run the lifespan of the server with stand-in steps.

    Args:
        initialized: What ``config_initialized()`` answers.
        cache_path: What ``get_config().cache.path()`` answers.
        failing: The step that raises, or ``None``.

    Returns:
        ``events`` (the calls in their order) and ``raised`` (class and text of the
        exception out of the lifespan, or ``None``).
    """
    from akkudoktoreos.server import eos
    from akkudoktoreos.server.retentionmanager import RetentionManager

    events: list[str] = []

    def note(name: str, *args: Any) -> None:
        events.append(" ".join([name, *map(str, args)]))
        if name == failing:
            raise RuntimeError("boom")

    class Cache:
        def path(self) -> Optional[Path]:
            return None if cache_path is None else Path(cache_path)

    class General:
        data_folder_path = None

    class Config:
        cache = Cache()
        general = General()
        server = None

        def get_nested_value(self, key: str) -> Any:
            return None

    def get_config(init: bool = False) -> Config:
        return Config()

    register_defaults = {
        name: parameter.default
        for name, parameter in inspect.signature(RetentionManager.register).parameters.items()
    }
    run_defaults = {
        name: parameter.default
        for name, parameter in inspect.signature(RetentionManager.run).parameters.items()
    }

    class Manager:
        def __init__(self, config_getter: Any, shutdown_timeout: Any = None) -> None:
            note("RetentionManager", f"shutdown_timeout={shutdown_timeout!r}")

        def register(self, name: str, func: Any, **kwargs: Any) -> None:
            attr = kwargs.get("interval_attr", register_defaults["interval_attr"])
            fallback = kwargs.get("fallback_interval", register_defaults["fallback_interval"])
            hook = kwargs.get("on_exception", register_defaults["on_exception"])
            delay = kwargs.get("startup_delay_attr", register_defaults["startup_delay_attr"])
            note("register", name, func.__name__, attr, repr(fallback), repr(hook), str(delay))

        async def run(self, **kwargs: Any) -> None:
            merged = {
                name: kwargs.get(name, default)
                for name, default in run_defaults.items()
                if name != "self"
            }
            condition = merged.pop("activation_condition")
            note("run", *(f"{name}={value!r}" for name, value in merged.items()))
            note("activation_condition", condition.__name__, repr(condition()))
            try:
                await asyncio.Event().wait()
            except asyncio.CancelledError:
                note("run cancelled")
                raise

    class Announcement:
        """``MdnsAnnouncement`` without a network, not part of the recorded steps."""

        def __init__(self, **kwargs: Any) -> None:
            pass

        def start(self) -> None:
            pass

        async def stop(self) -> None:
            pass

    def sync_step(name: str) -> Any:
        def call(*args: Any) -> None:
            # The configuration passed to setup_eos_config is noted as its class: its
            # repr names an address.
            note(name, *(type(arg).__name__ if isinstance(arg, Config) else arg for arg in args))

        return call

    def async_step(name: str) -> Any:
        async def call(*args: Any) -> None:
            note(name, *args)

        return call

    replaced: dict[str, Any] = {
        "config_initialized": lambda: initialized,
        "get_config": get_config,
        "RetentionManager": Manager,
        "MdnsAnnouncement": Announcement,
        "logging_until_configured": lambda: None,
        "restart_in_place": lambda: None,
        **{name: sync_step(name) for name in _STEPS},
        **{name: async_step(name) for name in _ASYNC_STEPS},
    }
    original = {name: getattr(eos, name) for name in replaced}

    async def main() -> None:
        async with eos.lifespan(eos.app):
            events.append("serving")
            await asyncio.sleep(0)
            await asyncio.sleep(0)

    raised = None
    try:
        for name, value in replaced.items():
            setattr(eos, name, value)
        try:
            asyncio.run(main())
        except RuntimeError as error:
            raised = [type(error).__name__, str(error)]
    finally:
        for name, value in original.items():
            setattr(eos, name, value)
    return {"events": events, "raised": raised}


def record() -> list[Case]:
    """Record the cases of the lifespan."""
    case = Case(
        "http/lifespan/lifespan",
        lifespan,
        "The order of the startup and shutdown steps of lifespan(app), the jobs of the "
        "retention manager with their settings and fallbacks, the arguments of its run, "
        "and a failing step.",
    )
    case.call("configuration made by run_eos", True, None, None)
    case.call("configuration made here", False, "/data/cache", None)
    for failing in (*_STEPS, "load_eos_state", "save_eos_state", "stop_eosdash"):
        case.call(f"{failing} fails", False, None, failing)
    return [case]
