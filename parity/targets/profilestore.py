"""Golden cases of ``akkudoktoreos.devices.profile.profilestore``.

The module functions (kinds, the registry of profile types, the cache key of compile
options) are recorded call by call. The store is recorded as scenarios: a fresh
``ProfileStore`` on a fresh temporary directory runs a list of steps (save, load, get,
delete, list, writes and permission changes of files from outside) and the scenario
returns the outcome of every step: the result or the exception, the bytes and mode of
files, the debug messages the store logs (captured from loguru) and which compiled
profiles are the same object.

The data folder and the package root of a scenario are arguments: the store under test
is ``ProfileStore`` with ``user_dir`` and ``package_dir`` computed from them by the
formulas of the reference, so no configuration is read. The package root is either the
installed package (the bundled profiles) or a folder of the temporary directory. Paths in
results are written relative to ``$ROOT`` (the temporary directory) and ``$PACKAGE`` (the
package), and the random part of a temporary file name as ``XXXXXXXX``.
"""

import dataclasses
import enum
import json
import os
import re
import shutil
import sys
import tempfile
import time
from pathlib import Path
from typing import Any, Callable, TypeVar
from unittest import mock

import cachebox
from loguru import logger

import akkudoktoreos
from akkudoktoreos.devices.profile import batteryprofile, profilestore
from akkudoktoreos.devices.profile.batteryprofile import BatteryProfileSettings
from akkudoktoreos.devices.profile.inverterprofile import InverterProfile, InverterProfileSettings
from akkudoktoreos.devices.profile.profilestore import (
    PROFILE_RECHECK_INTERVAL_S,
    ProfileBaseModel,
    ProfileDocument,
    ProfileStore,
    profile_kind,
)
from akkudoktoreos.devices.profile.batteryprofileruntime import BatteryProfile, Interpolation
from akkudoktoreos.devices.profile.profilecurve import CurveInterpolation, OutOfRangeBehavior
from parity.case import Case
from parity.pydanticcodec import decode, encode

PACKAGE_ROOT = Path(akkudoktoreos.__file__).parent

TYPES: dict[str, type[ProfileDocument[Any]]] = {
    "BatteryProfileSettings": BatteryProfileSettings,
    "InverterProfileSettings": InverterProfileSettings,
    "ProfileDocument": ProfileDocument,
}
# The base and its parametrized forms, whose compile_profile is the one of ProfileDocument.
BASES: dict[str, type[ProfileDocument[Any]]] = {
    "ProfileDocument": ProfileDocument,
    "ProfileDocument[BatteryProfile]": ProfileDocument[BatteryProfile],
    "ProfileDocument[InverterProfile]": ProfileDocument[InverterProfile],
}
KINDS: dict[str, type[ProfileDocument[Any]]] = {
    "battery": BatteryProfileSettings,
    "inverter": InverterProfileSettings,
}

ENUMS: dict[str, type[enum.Enum]] = {
    "CurveInterpolation": CurveInterpolation,
    "OutOfRangeBehavior": OutOfRangeBehavior,
    "Interpolation": Interpolation,
}

_TEMPORARY = re.compile(r"(\.[A-Za-z0-9._-]+\.)[a-z0-9_]{8}(\.tmp)")


# ---------------------------------------------------------------------------------------
# Module functions
# ---------------------------------------------------------------------------------------


def validated_kind(kind: Any, owner: str) -> str:
    """``_validated_kind``."""
    return profilestore._validated_kind(kind, owner)


def validated_kind_member(enum_class: str, member: str, owner: str) -> Any:
    """``_validated_kind`` of a member of a str enum (a str), encoded with its class."""
    return encode(profilestore._validated_kind(ENUMS[enum_class][member], owner))


def profile_kind_of(document_type: str) -> str:
    """``profile_kind`` of the class named ``document_type``."""
    return profile_kind(TYPES[document_type])


def profile_type(kind: str) -> str:
    """``profile_type``, the class as its qualified name."""
    cls = profilestore.profile_type(kind)
    return f"{cls.__module__}.{cls.__qualname__}"


def profile_kinds() -> list[str]:
    """``profile_kinds``."""
    return profilestore.profile_kinds()


def options_key(document_type: str, options: dict[str, Any]) -> list[list[Any]]:
    """``_options_key`` of the class named ``document_type``, pairs as lists."""
    return [list(pair) for pair in profilestore._options_key(TYPES[document_type], options)]


def _define(module: str, qualname: str, kind: Any, own_kind: bool) -> type[ProfileDocument[Any]]:
    """Define a profile type; ``__pydantic_init_subclass__`` registers it.

    The class has the module and qualified name given, the last part of the qualified
    name as its name (as a nested ``class`` statement gives), and sets ``profile_kind``
    to ``kind`` if ``own_kind``; an encoded enum member (``["enum", class, member]``) is
    decoded.
    """
    if isinstance(kind, list):
        kind = decode(kind, ENUMS, {})
    namespace: dict[str, Any] = {"__module__": module, "__qualname__": qualname}
    if own_kind:
        namespace["profile_kind"] = kind
    return type(qualname.rsplit(".", 1)[-1], (ProfileBaseModel, ProfileDocument[Any]), namespace)


def inherited_compile_profile(document_type: str, options: dict[str, float]) -> Any:
    """``compile_profile(**options)`` of an instance of a class of ``BASES``."""
    return BASES[document_type]().compile_profile(**options)


def defined_compile_profile(
    module: str, qualname: str, kind: Any, own_kind: bool, options: dict[str, float]
) -> Any:
    """``compile_profile(**options)`` of a profile type that does not override it.

    The type is defined as ``_define`` does; the registry is restored afterwards.
    """
    saved = dict(profilestore._PROFILE_TYPES)
    try:
        return _define(module, qualname, kind, own_kind)().compile_profile(**options)
    finally:
        profilestore._PROFILE_TYPES.clear()
        profilestore._PROFILE_TYPES.update(saved)


def _registry() -> dict[str, Any]:
    """The registered kinds (encoded, a kind may be an enum member) and their classes."""
    kinds = profilestore.profile_kinds()
    return {
        "kinds": [encode(kind) for kind in kinds],
        "types": [[encode(kind), profile_type(kind)] for kind in kinds],
    }


def register_subclass(module: str, qualname: str, kind: Any, own_kind: bool) -> dict[str, Any]:
    """Define a profile type (see ``_define``) and report the registry.

    The registry is restored afterwards, so that each call starts from the two profile
    types of the package.
    """
    saved = dict(profilestore._PROFILE_TYPES)
    try:
        _define(module, qualname, kind, own_kind)
        return _registry()
    finally:
        profilestore._PROFILE_TYPES.clear()
        profilestore._PROFILE_TYPES.update(saved)


def register_subclass_sequence(classes: list[list[Any]]) -> dict[str, Any]:
    """Define profile types one after the other (see ``_define``) and report each outcome.

    Returns:
        ``outcomes``: per class ``{"ok": None}`` or ``{"raises": {"type", "message"}}``;
        the registry afterwards. The registry is restored afterwards.
    """
    saved = dict(profilestore._PROFILE_TYPES)
    try:
        outcomes: list[dict[str, Any]] = []
        for module, qualname, kind, own_kind in classes:
            try:
                _define(module, qualname, kind, own_kind)
            except ValueError as error:
                outcomes.append({"raises": {"type": type(error).__name__, "message": str(error)}})
            else:
                outcomes.append({"ok": None})
        return {"outcomes": outcomes, **_registry()}
    finally:
        profilestore._PROFILE_TYPES.clear()
        profilestore._PROFILE_TYPES.update(saved)


# ---------------------------------------------------------------------------------------
# Time to live: recordings that do not depend on the load of the machine
# ---------------------------------------------------------------------------------------

# cachebox ages entries by the wall clock (SystemTime), the guard measures with
# time.monotonic(): a live entry must be younger than its time to live by this much.
TTL_SAFETY_S = 0.05
# A sequence keeps every age a live entry is checked at this far below the time to live,
# and every age of an expired one at least TTL_SAFETY_S above it.
TTL_MARGIN_S = 0.25
# Attempts of a sequence that the load of the machine slowed down too much.
TTL_ATTEMPTS = 5

ResultT = TypeVar("ResultT")


class _TooSlow(Exception):
    """A sequence took longer in real time than its waits allow."""


def _check_waits(virtual: list[float], ttl: float) -> None:
    """Refuse a sequence whose ages come too close to the time to live.

    Args:
        virtual: The time of each step that is no wait: the sum of the waits before it.
        ttl: The time to live of the cache.

    Raises:
        ValueError: If two steps are apart by an age the guard cannot tell from the time
            to live.
    """
    for i, earlier in enumerate(virtual):
        for j in range(i + 1, len(virtual)):
            span = virtual[j] - earlier
            if ttl - TTL_MARGIN_S <= span < ttl + TTL_SAFETY_S:
                raise ValueError(
                    f"steps {i} and {j} are {span} s apart, too close to the time to "
                    f"live of {ttl} s"
                )


def _check_timeline(timeline: list[tuple[float, float, float]], ttl: float) -> None:
    """Check that real time kept every entry live that the waits keep live.

    Real time between two steps is never shorter than the waits between them, so an entry
    the waits expire has expired. An entry the waits keep live is live only if the real
    time from the start of the step that inserted it to the end of the step that reads it
    stays below the time to live.

    Args:
        timeline: Per step that is no wait: its time by the waits, and the monotonic
            time at its start and at its end.
        ttl: The time to live of the cache.

    Raises:
        _TooSlow: If two steps took too long.
    """
    for i, (earlier, start, _) in enumerate(timeline):
        for j in range(i + 1, len(timeline)):
            later, _, end = timeline[j]
            if later - earlier < ttl and end - start >= ttl - TTL_SAFETY_S:
                raise _TooSlow(
                    f"steps {i} to {j} took {end - start:.3f} s where the waits give "
                    f"{later - earlier:.3f} s and the time to live is {ttl} s"
                )


def _with_attempts(
    label: str, run: Callable[[], tuple[ResultT, list[tuple[float, float, float]], float]]
) -> ResultT:
    """Run a timed sequence until real time agrees with its waits.

    Args:
        label: What runs, for the messages.
        run: Runs the sequence once on fresh state and returns its result, its timeline
            (see ``_check_timeline``) and the time to live.

    Raises:
        RuntimeError: If every one of ``TTL_ATTEMPTS`` attempts was too slow.
    """
    problems: list[str] = []
    for _ in range(TTL_ATTEMPTS):
        result, timeline, ttl = run()
        try:
            _check_timeline(timeline, ttl)
        except _TooSlow as problem:
            problems.append(str(problem))
            print(f"{label}: too slow, again: {problem}", file=sys.stderr)
            continue
        return result
    raise RuntimeError(
        f"{label}: the machine was too busy to record it in {TTL_ATTEMPTS} attempts "
        f"({'; '.join(problems)}); record again when it is less loaded"
    )


def ttl_cache(maxsize: int, ttl: float, ops: list[list[Any]]) -> list[Any]:
    """Run ``ops`` on ``cachebox.TTLCache(maxsize, ttl)`` and return what each gives.

    Ops: ``["set", key, value]``, ``["get", key]`` (the value or None), ``["len"]``,
    ``["clear"]`` and ``["wait", seconds]``. The sequence runs again if the load of the
    machine made real time disagree with the waits (``_with_attempts``).
    """
    virtual: list[float] = []
    elapsed = 0.0
    for op in ops:
        if op[0] == "wait":
            elapsed += op[1]
        else:
            virtual.append(elapsed)
    _check_waits(virtual, ttl)

    def run() -> tuple[list[Any], list[tuple[float, float, float]], float]:
        cache: cachebox.TTLCache = cachebox.TTLCache(maxsize, ttl)
        outcomes: list[Any] = []
        timeline: list[tuple[float, float, float]] = []
        elapsed = 0.0
        for op in ops:
            name, *args = op
            if name == "wait":
                time.sleep(args[0])
                elapsed += args[0]
                outcomes.append(None)
                continue
            start = time.monotonic()
            if name == "set":
                cache[args[0]] = args[1]
                outcomes.append(None)
            elif name == "get":
                outcomes.append(cache.get(args[0]))
            elif name == "len":
                outcomes.append(len(cache))
            elif name == "clear":
                cache.clear()
                outcomes.append(None)
            else:
                raise ValueError(f"unknown op {name!r}")
            timeline.append((elapsed, start, time.monotonic()))
        return outcomes, timeline, ttl

    return _with_attempts(f"ttl_cache({maxsize}, {ttl})", run)


# ---------------------------------------------------------------------------------------
# Scenarios of the store
# ---------------------------------------------------------------------------------------


class _RootedStore(ProfileStore):
    """``ProfileStore`` with the data folder and the package root as attributes.

    ``user_dir`` and ``package_dir`` are the formulas of the reference with
    ``get_config().general.data_folder_path`` and ``get_config().package_root_path``
    replaced by the attributes.
    """

    data_folder: Path
    package_root: Path

    def user_dir(self, document_type: type[ProfileDocument[Any]]) -> Path:
        return self.data_folder / "profile" / profile_kind(document_type)

    def package_dir(self, document_type: type[ProfileDocument[Any]]) -> Path:
        return self.package_root / "data" / "profile" / profile_kind(document_type)


def _new_store(data_folder: Path, package_root: Path) -> _RootedStore:
    """A store of its own: ``ProfileStore()`` would return the process singleton."""
    store = object.__new__(_RootedStore)
    ProfileStore.__init__(store)
    store.data_folder = data_folder
    store.package_root = package_root
    return store


def form(value: Any) -> Any:
    """Return a compiled object as plain values: dataclass fields, enum values, lists."""
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return {f.name: form(getattr(value, f.name)) for f in dataclasses.fields(value)}
    if isinstance(value, enum.Enum):
        return value.value
    if isinstance(value, tuple):
        return [form(item) for item in value]
    return value


def scenario(layout: str, steps: list[list[Any]]) -> list[dict[str, Any]]:
    """Run ``steps`` on a fresh store in a fresh temporary directory.

    Args:
        layout: The package root and the data folder ``data`` of the temporary
            directory: ``"installed"`` for the package of the reference as package
            root, ``"temporary"`` for the folder ``package`` of the temporary
            directory; ``"relative"`` for that folder and the data folder given relative
            to the working directory as ``<relative root>/./data//`` (written ``$REL``
            in results); ``"nul"`` for that folder and a data folder ``da<NUL>ta``.
        steps: Each a list: the name of the step and its arguments, see ``_step``. A
            first step ``["recent_ttl", seconds]`` gives the recent checks another time
            to live than ``PROFILE_RECHECK_INTERVAL_S``.

    Returns:
        Per step ``{"ok": result}`` or ``{"raises": {"type": ..., "message": ...}}``.

    The recent checks age by real time, the port by the waits of the steps: the scenario
    runs again on a fresh directory when the load of the machine made them disagree
    (``_with_attempts``).
    """
    if any(step[0] == "recent_ttl" for step in steps[1:]):
        raise ValueError("recent_ttl is a first step only")
    ttl = steps[0][1] if steps and steps[0][0] == "recent_ttl" else PROFILE_RECHECK_INTERVAL_S
    virtual: list[float] = []
    elapsed = 0.0
    for step in steps:
        if step[0] == "wait":
            elapsed += step[1]
        else:
            virtual.append(elapsed)
    _check_waits(virtual, ttl)
    return _with_attempts(
        f"scenario on {layout!r} of {len(steps)} steps",
        lambda: (*_scenario_once(layout, steps, ttl), ttl),
    )


def _scenario_once(
    layout: str, steps: list[list[Any]], ttl: float
) -> tuple[list[dict[str, Any]], list[tuple[float, float, float]]]:
    """Run ``scenario`` once: the outcomes and the timeline of the steps.

    The timeline has per step that is no wait its time by the waits, and the monotonic
    time at its start and its end (see ``_check_timeline``).
    """
    root = Path(tempfile.mkdtemp(prefix="eos-profile-"))
    relative_root = os.path.relpath(root)
    package_root = PACKAGE_ROOT if layout == "installed" else root / "package"
    # The configuration holds the data folder as a Path, which drops "." parts and
    # repeated or trailing slashes.
    data_folder = {
        "relative": Path(f"{relative_root}/./data//"),
        "nul": root / "da\0ta",
    }.get(layout, root / "data")
    store = _new_store(data_folder, package_root)
    # The store of the reference reads PROFILE_RECHECK_INTERVAL_S when it is made.
    store._recent = cachebox.TTLCache(profilestore.PROFILE_RECENT_MAXSIZE, ttl)
    messages: list[str] = []
    handler = logger.add(
        lambda message: messages.append(message.record["message"]),
        level="DEBUG",
        format="{message}",
    )
    compiled: list[Any] = []
    saved_getter = batteryprofile.get_profile_store
    batteryprofile.get_profile_store = lambda: store  # the delegates of BatteryProfileSettings
    outcomes: list[dict[str, Any]] = []

    def text(value: str) -> str:
        # The relative form ends in the absolute one, so it is replaced first.
        value = value.replace(relative_root, "$REL").replace(str(root), "$ROOT")
        value = value.replace(str(PACKAGE_ROOT), "$PACKAGE")
        return _TEMPORARY.sub(r"\1XXXXXXXX\2", value)

    timeline: list[tuple[float, float, float]] = []
    elapsed = 0.0
    try:
        for step in steps:
            if step[0] == "recent_ttl":  # applied above
                outcomes.append({"ok": None})
                continue
            if step[0] == "wait":
                time.sleep(step[1])
                elapsed += step[1]
                outcomes.append({"ok": None})
                continue
            messages.clear()
            start = time.monotonic()
            try:
                result = _step(store, root, step, compiled, text)
            except Exception as error:  # every exception of the store is an outcome
                outcomes.append(
                    {"raises": {"type": type(error).__name__, "message": text(str(error))}}
                )
                continue
            finally:
                timeline.append((elapsed, start, time.monotonic()))
            if messages:
                result = {"result": result, "log": [text(m) for m in messages]}
            outcomes.append({"ok": result})
    finally:
        batteryprofile.get_profile_store = saved_getter
        logger.remove(handler)
        for path in [root, *root.rglob("*")]:
            if path.is_dir() and not path.is_symlink():
                path.chmod(0o755)
        shutil.rmtree(root)
    return outcomes, timeline


def _compiled_outcome(value: Any, compiled: list[Any]) -> dict[str, Any]:
    """The form of a compiled profile, or the index of the earlier one it is."""
    for index, earlier in enumerate(compiled):
        if earlier is value:
            return {"same_as": index}
    compiled.append(value)
    return {"new": len(compiled) - 1, "profile": form(value)}


def _step(
    store: _RootedStore,
    root: Path,
    step: list[Any],
    compiled: list[Any],
    text: Callable[[str], str],
) -> Any:
    """Run one step of a scenario and return its result."""
    name, *args = step
    if name == "save":
        kind, profile, document = args
        return text(str(store.save(profile, KINDS[kind].model_validate_json(document))))
    if name == "load":
        return encode(store.load(KINDS[args[0]], args[1]))
    if name == "load_file":
        # A str, so that the store makes the Path: "<root>/<args[1]>" as written.
        return encode(store.load_file(KINDS[args[0]], f"{root}/{args[1]}"))
    if name == "load_file_exact":
        return encode(store.load_file(KINDS[args[0]], args[1]))
    if name == "get":
        kind, profile, options = args
        return _compiled_outcome(store.get(KINDS[kind], profile, **options), compiled)
    if name == "get_id":
        # As "get", without the form of a new profile.
        kind, profile, options = args
        outcome = _compiled_outcome(store.get(KINDS[kind], profile, **options), compiled)
        outcome.pop("profile", None)
        return outcome
    if name == "save_failing_sync_into_directory":
        # os.fsync puts a folder in place of the temporary file and raises, so that the
        # cleanup, Path(tmp).unlink(missing_ok=True), fails too.
        kind, profile, document, errno = args

        def fail(fd: int) -> None:
            temporary = os.readlink(f"/proc/self/fd/{fd}")
            os.unlink(temporary)
            os.mkdir(temporary)
            raise OSError(errno, os.strerror(errno))

        with mock.patch("os.fsync", side_effect=fail):
            return text(str(store.save(profile, KINDS[kind].model_validate_json(document))))
    if name == "save_failing_sync":
        # os.fsync of the save raises OSError(errno, strerror).
        kind, profile, document, errno = args
        failure = OSError(errno, os.strerror(errno))
        with mock.patch("os.fsync", side_effect=failure):
            return text(str(store.save(profile, KINDS[kind].model_validate_json(document))))
    if name == "delete":
        return text(str(store.delete(KINDS[args[0]], args[1])))
    if name == "list":
        return [encode(entry) for entry in store.list_profiles(KINDS[args[0]])]
    if name == "path":
        path, exists = store.path(KINDS[args[0]], args[1])
        return [text(str(path)), exists]
    if name == "existing_path":
        return text(str(store.existing_path(KINDS[args[0]], args[1])))
    if name == "user_dir":
        return text(str(store.user_dir(KINDS[args[0]])))
    if name == "package_dir":
        return text(str(store.package_dir(KINDS[args[0]])))
    if name == "filename":
        return ProfileStore._filename(KINDS[args[0]], args[1])
    if name == "clear_cache":
        store.clear_cache(None if args[0] is None else KINDS[args[0]])
        return None
    if name == "write":
        path = root / args[0]
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(args[1])
        return None
    if name == "mkdir":
        (root / args[0]).mkdir(parents=True, exist_ok=True)
        return None
    if name == "chmod":
        (root / args[0]).chmod(args[1])
        return None
    if name == "utime":
        os.utime(root / args[0], ns=(args[1], args[1]))
        return None
    if name == "pathlib":
        # A method of pathlib on a path as written: "$ROOT/..." in the directory of the
        # scenario, any other text as it is (relative to the working directory).
        method, written = args
        path = Path(f"{root}{written[len('$ROOT') :]}" if written.startswith("$ROOT") else written)
        if method == "mkdir":
            path.mkdir(parents=True, exist_ok=True)
            return None
        if method == "read_text":
            return path.read_text(encoding="utf-8")
        return getattr(path, method)()
    if name == "write_named":
        # A file whose name is bytes (no UTF-8 needed) in the folder args[0].
        folder, file_name, content = args
        (root / folder / os.fsdecode(file_name)).write_bytes(content)
        return None
    if name == "load_file_named":
        kind, folder, file_name = args
        return encode(store.load_file(KINDS[kind], root / folder / os.fsdecode(file_name)))
    if name == "symlink":
        (root / args[0]).symlink_to(root / args[1])
        return None
    if name == "readlink":
        path = root / args[0]
        return text(os.readlink(path)) if path.is_symlink() else None
    if name == "read":
        path = root / args[0]
        return {"bytes": path.read_bytes(), "mode": path.stat().st_mode & 0o7777}
    if name == "listdir":
        return sorted(text(entry.name) for entry in (root / args[0]).iterdir())
    if name == "save_profile":
        document = BatteryProfileSettings.model_validate_json(args[1])
        return text(str(document.save_profile(args[0])))
    if name == "load_profile":
        return encode(BatteryProfileSettings.load_profile(args[0]))
    if name == "from_profile_name":
        return _compiled_outcome(BatteryProfileSettings.from_profile_name(*args), compiled)
    if name == "from_json_file":
        return _compiled_outcome(
            BatteryProfileSettings.from_json_file(f"{root}/{args[0]}", *args[1:]), compiled
        )
    raise ValueError(f"unknown step {name!r}")


# ---------------------------------------------------------------------------------------
# Documents and scenarios
# ---------------------------------------------------------------------------------------

SMALL: dict[str, Any] = {
    "battery_model": "small",
    "technical_min_soc_percent": 5.0,
    "technical_max_soc_percent": 95.0,
    "units": {"limit": "C-rate"},
    "axes": {"temperature_degC": [0.0, 10.0, 25.0], "soc_percent": [0.0, 50.0, 100.0]},
    "charge_limit_crate": {"values": [[0.1, 0.2, 0.3], [0.4, 0.5, 0.6], [0.7, 0.8, 0.9]]},
    "discharge_limit_crate": {"values": [[1.0, 0.9, 0.8], [0.7, 0.6, 0.5], [0.4, 0.3, 0.2]]},
    "charge_efficiency": {"c_rate": [0.1, 1.0], "efficiency": [0.95, 0.9]},
    "discharge_efficiency": {
        "c_rate": [0.1, 1.0],
        "efficiency": [0.96, 0.91],
        "interpolation": "nearest",
    },
    "hard_cutoffs": {
        "charge_allowed_below_degC": -2.0,
        "charge_allowed_above_degC": 27.5,
        "discharge_allowed_below_degC": -4.5,
        "discharge_allowed_above_degC": 30.0,
    },
}
ROUGH = {
    **SMALL,
    "battery_model": 'Akku ä€\U0001f50b "quoted"\n',
    "chemistry": None,
    "nominal_voltage_v": float("inf"),
    "nominal_capacity_wh": 10240.000000000002,
    "max_charge_power_w": 5000,
    "full_charge_interval_days": 1e-7,
    "technical_max_soc_percent": 95.00000000000001,
    "axes": {
        "temperature_degC": [-1e16, 0.1, 1e16],
        "soc_percent": [0.0, 33.333333333333336, 100.0],
    },
    "hard_cutoffs": {**SMALL["hard_cutoffs"], "charge_allowed_below_degC": float("nan")},
}
INVERTER: dict[str, Any] = {
    "inverter_model": "Wechselrichter ä",
    "nominal_power_w": 10000,
    "dc_to_ac_efficiency": {"load_fraction": [0.05, 0.5, 1.0], "efficiency": [0.9, 0.97, 0.96]},
    "ac_to_dc_efficiency": {"load_fraction": [0.05, 1.0], "efficiency": [0.88, 0.95]},
    "power_derating": {"temperature_degC": [45.0, 60.0], "power_fraction": [1.0, 0.5]},
}
SMALL_JSON = json.dumps(SMALL)
OTHER_JSON = json.dumps({**SMALL, "battery_model": "other one"})
SAME_SIZE_JSON = json.dumps({**SMALL, "battery_model": "other two"})  # the size of OTHER_JSON
USER = "data/profile/battery"
T0 = 1_700_000_000_123_456_789


# The waits of "recent checks", for a time to live of PROFILE_RECHECK_INTERVAL_S (1 s);
# each age a check is read at stays TTL_MARGIN_S below it or TTL_SAFETY_S above it.
# A check this old is still trusted.
TRUSTED_S = 0.4
# Together with TRUSTED_S past the time to live, alone not: the age counts from the check.
PAST_TTL_S = 0.7
# Past the time to live on its own.
EXPIRE_S = 1.2


def _get_battery_id(t_step: float) -> list[Any]:
    """The step "get_id" of the battery profile ``a`` with its own recent key."""
    return ["get_id", "battery", "a", {"t_step": t_step, "s_step": 50.0}]


def _cache_scenarios() -> list[tuple[str, str, list[list[Any]]]]:
    """The scenarios of the recent checks and of saving over links and failing syncs."""
    elsewhere = "elsewhere/target.json"
    return [
        (
            "recent checks",
            "temporary",
            [
                ["save", "battery", "a", OTHER_JSON],
                ["utime", f"{USER}/a.json", T0],
                ["get", "battery", "a", {}],
                # An edit right after a read: the recent check is trusted.
                ["write", f"{USER}/a.json", SAME_SIZE_JSON.encode()],
                ["utime", f"{USER}/a.json", T0 + 1],
                ["get", "battery", "a", {}],
                ["wait", TRUSTED_S],
                ["get", "battery", "a", {}],
                # The age counts from the check, not from the last hit.
                ["wait", PAST_TTL_S],
                # The same size, one nanosecond later: compiled again.
                ["get", "battery", "a", {}],
                # The same size and time again: the cached profile, after the recent
                # check expired.
                ["write", f"{USER}/a.json", OTHER_JSON.encode()],
                ["utime", f"{USER}/a.json", T0 + 1],
                ["wait", EXPIRE_S],
                ["get", "battery", "a", {}],
                ["get", "battery", "a", {"t_step": 2.0}],
                ["write", f"{USER}/a.json", SAME_SIZE_JSON.encode()],
                ["utime", f"{USER}/a.json", T0 + 2],
                ["get", "battery", "a", {"t_step": 2.0}],
                ["wait", EXPIRE_S],
                ["get", "battery", "a", {"t_step": 2.0}],
                ["get", "battery", "a", {}],
            ],
        ),
        (
            "eviction of recent checks",
            "temporary",
            [
                # No check expires while the cache fills, however slow the machine is.
                ["recent_ttl", 3600.0],
                ["save", "battery", "a", OTHER_JSON],
                ["utime", f"{USER}/a.json", T0],
                # 257 recent keys: the first is dropped for the last.
                *[_get_battery_id(10.0 + index) for index in range(257)],
                ["write", f"{USER}/a.json", SAME_SIZE_JSON.encode()],
                ["utime", f"{USER}/a.json", T0 + 1],
                _get_battery_id(10.0),  # dropped: compiled again, drops the second key
                _get_battery_id(12.0),  # still trusted
                _get_battery_id(266.0),  # still trusted
                _get_battery_id(11.0),  # dropped for the first key
                _get_battery_id(12.0),  # dropped for the second key
            ],
        ),
        (
            "saving over a symbolic link",
            "temporary",
            [
                ["write", elsewhere, SMALL_JSON.encode()],
                ["chmod", elsewhere, 0o644],
                ["mkdir", USER],
                ["symlink", f"{USER}/a.json", elsewhere],
                ["symlink", f"{USER}/b.json", "elsewhere/missing.json"],
                ["readlink", f"{USER}/a.json"],
                ["get", "battery", "a", {}],
                ["save", "battery", "a", OTHER_JSON],
                ["save", "battery", "b", OTHER_JSON],
                # The links are replaced by files; their targets stay as they were.
                ["readlink", f"{USER}/a.json"],
                ["readlink", f"{USER}/b.json"],
                ["read", f"{USER}/a.json"],
                ["read", elsewhere],
                ["listdir", USER],
                ["listdir", "elsewhere"],
                ["get", "battery", "a", {}],
            ],
        ),
        (
            "a failing sync",
            "temporary",
            [
                ["save", "battery", "a", SMALL_JSON],
                ["get", "battery", "a", {}],
                ["save_failing_sync", "battery", "a", OTHER_JSON, 5],
                ["save_failing_sync", "battery", "b", OTHER_JSON, 28],
                # No temporary file is left and the file keeps its text.
                ["listdir", USER],
                ["read", f"{USER}/a.json"],
                ["get", "battery", "a", {}],
                ["save", "battery", "a", OTHER_JSON],
                ["read", f"{USER}/a.json"],
                # The error of the cleanup replaces that of the sync; the folder stays.
                ["save_failing_sync_into_directory", "battery", "a", SMALL_JSON, 5],
                ["listdir", USER],
                ["read", f"{USER}/a.json"],
            ],
        ),
    ]


def _path_scenarios() -> list[tuple[str, str, list[list[Any]]]]:
    """The scenarios of paths as pathlib takes them and of names that are no UTF-8."""
    small = SMALL_JSON.encode()
    return [
        (
            "paths as pathlib takes them",
            "temporary",
            [
                ["write", "a.json", b"{}"],
                *[
                    ["pathlib", method, written]
                    for written in ("$ROOT/a.json/", "$ROOT/a.json/.", "$ROOT//a.json")
                    for method in ("exists", "is_file", "is_dir", "read_text")
                ],
                # The empty path is the working directory.
                *[["pathlib", method, ""] for method in ("exists", "is_file", "is_dir")],
                ["pathlib", "read_text", ""],
                ["pathlib", "mkdir", ""],
                ["pathlib", "mkdir", "$ROOT/x/y/"],
                ["pathlib", "is_dir", "$ROOT/x/y/."],
                ["pathlib", "mkdir", "$ROOT/a.json/"],
                ["pathlib", "mkdir", "$ROOT/a.json/b/"],
            ],
        ),
        (
            "file names that are no UTF-8",
            "temporary",
            [
                ["mkdir", USER],
                ["write_named", USER, b"\xff.json", small],
                ["write_named", USER, b"b\xff.json", small],
                ["list", "battery"],
                ["write", f"{USER}/a.json", small],
                ["list", "battery"],
                ["load_file_named", "battery", USER, b"\xff.json"],
                # The name in the error as os.fsdecode gives it: surrogates for the bytes.
                ["load_file_named", "battery", USER, b"\xffmissing.json"],
                ["load_file_named", "battery", USER, b"\xc3\xa4\xff.json"],
                ["load_file_named", "battery", USER, b"it's\xff.json"],
                ["load_file_named", "battery", USER, b"a'b\"\xff.json"],
                ["load_file_named", "battery", USER, b"tab\t\xfe\x80.json"],
            ],
        ),
        (
            "a name that is no UTF-8 in a folder without search permission",
            "temporary",
            [
                ["mkdir", USER],
                ["write_named", USER, b"\xff.json", small],
                ["chmod", USER, 0o644],
                # is_file of the match raises before its name is checked.
                ["list", "battery"],
                ["chmod", USER, 0o755],
                ["list", "battery"],
            ],
        ),
    ]


def _scenarios() -> list[tuple[str, str, list[list[Any]]]]:
    return [
        (
            "bundled profiles",
            "installed",
            [
                ["user_dir", "battery"],
                ["package_dir", "inverter"],
                ["list", "battery"],
                ["list", "inverter"],
                ["path", "battery", "generic-lfp"],
                ["path", "battery", "missing"],
                ["existing_path", "inverter", "missing"],
                ["get", "battery", "generic-lfp", {}],
                ["get", "battery", "generic-lfp", {"t_step": 1.0, "s_step": 1.0}],
                ["get", "inverter", "generic-hybrid", {}],
                ["get", "inverter", "generic-hybrid", {}],
                ["load", "battery", "legacy-flat"],
                ["load_profile", "legacy-flat"],
                ["from_profile_name", "legacy-flat", 5.0, 10.0],
                ["delete", "battery", "generic-lfp"],
                ["delete", "battery", "missing"],
                ["get", "battery", "generic-lfp", {"t_step": 2.5}],
            ],
        ),
        (
            "user profile over a bundled one",
            "installed",
            [
                ["save", "battery", "generic-lfp", SMALL_JSON],
                ["read", f"{USER}/generic-lfp.json"],
                ["listdir", USER],
                ["list", "battery"],
                ["path", "battery", "generic-lfp"],
                ["get", "battery", "generic-lfp", {}],
                ["delete", "battery", "generic-lfp"],
                ["list", "battery"],
                ["get", "battery", "generic-lfp", {"s_step": 50.0, "t_step": 10.0}],
                ["delete", "battery", "generic-lfp"],
            ],
        ),
        (
            "names",
            "temporary",
            [
                ["filename", "battery", name]
                for name in [
                    "a",
                    "a.b_c-d",
                    "9" * 100,
                    "9" * 101,
                    "",
                    "-a",
                    ".a",
                    "a b",
                    "a/b",
                    "..",
                    "a\n",
                    "ä",
                    "schema",
                    "Schema",
                ]
            ]
            + [
                ["path", "inverter", "schema"],
                ["save", "battery", "bad name", SMALL_JSON],
                ["delete", "inverter", "a/b"],
                ["get", "battery", "", {}],
                ["load", "battery", "schema"],
            ],
        ),
        (
            "bytes of saved documents",
            "temporary",
            [
                ["save", "battery", "rough", json.dumps(ROUGH)],
                ["read", f"{USER}/rough.json"],
                ["load", "battery", "rough"],
                ["save", "inverter", "inv", json.dumps(INVERTER)],
                ["read", "data/profile/inverter/inv.json"],
                ["save", "battery", "rough", SMALL_JSON],
                ["read", f"{USER}/rough.json"],
                ["listdir", USER],
                ["get", "inverter", "inv", {}],
            ],
        ),
        (
            "files of other origin",
            "temporary",
            [
                ["write", f"{USER}/crlf.json", SMALL_JSON.replace(", ", ",\r\n").encode()],
                ["write", f"{USER}/cr.json", b'{"battery_model":\r 1}'],
                ["write", f"{USER}/bom.json", b"\xef\xbb\xbf" + SMALL_JSON.encode()],
                [
                    "write",
                    f"{USER}/latin.json",
                    SMALL_JSON.replace('"small"', '"sm\xe4ll"').encode("latin-1"),
                ],
                ["write", f"{USER}/syntax.json", b'{"battery_model": "x",\n  "units": }'],
                # Universal newlines show in the position and the text of a syntax error.
                ["write", f"{USER}/crsyntax.json", b'{"battery_model":\r }'],
                ["write", f"{USER}/crlfsyntax.json", b'{"battery_model": "x",\r\n  "units": }'],
                # The spans of UnicodeDecodeError: a truncated sequence at the end, an
                # invalid start byte, two valid bytes before an invalid one.
                ["write", f"{USER}/truncated.json", b'{"a": "\xe4\xb8'],
                ["write", f"{USER}/badstart.json", b'{"a": "\xff"}'],
                ["write", f"{USER}/twobytes.json", b'{"a": "\xf0\x9f\x41"}'],
                ["write", f"{USER}/empty.json", b""],
                [
                    "write",
                    f"{USER}/invalid.json",
                    json.dumps({**SMALL, "technical_min_soc_percent": 99.0}).encode(),
                ],
                ["write", f"{USER}/schema.json", SMALL_JSON.encode()],
                ["write", f"{USER}/.hidden.json", SMALL_JSON.encode()],
                ["write", f"{USER}/notes.txt", b"x"],
                ["write", f"{USER}/UPPER.JSON", SMALL_JSON.encode()],
                ["write", f"{USER}/Upper.json", SMALL_JSON.encode()],
                ["write", f"{USER}/{'x' * 101}.json", SMALL_JSON.encode()],
                ["mkdir", f"{USER}/folder.json"],
                ["write", "package/data/profile/battery/packaged.json", SMALL_JSON.encode()],
                ["write", "package/data/profile/battery/crlf.json", OTHER_JSON.encode()],
                ["list", "battery"],
                ["list", "inverter"],
                ["load", "battery", "crlf"],
                ["load", "battery", "cr"],
                ["load", "battery", "bom"],
                ["load", "battery", "latin"],
                ["load", "battery", "syntax"],
                ["load", "battery", "crsyntax"],
                ["load", "battery", "crlfsyntax"],
                ["load", "battery", "truncated"],
                ["load", "battery", "badstart"],
                ["load", "battery", "twobytes"],
                ["load", "battery", "empty"],
                ["load", "battery", "invalid"],
                ["load", "battery", "packaged"],
                ["load", "battery", "folder"],
                ["load_file", "battery", f"{USER}/folder.json"],
                ["load_file", "battery", f"{USER}/none.json"],
                ["load_file", "battery", f"{USER}/notes.txt"],
                ["get", "battery", "invalid", {}],
                ["delete", "battery", "folder"],
                ["delete", "battery", "packaged"],
                ["delete", "battery", "crlf"],
                ["load", "battery", "crlf"],
                ["chmod", f"{USER}/Upper.json", 0],
                ["load", "battery", "Upper"],
                ["get", "battery", "Upper", {}],
                ["chmod", f"{USER}/Upper.json", 0o644],
                ["from_json_file", f"{USER}/Upper.json", 2.0, 20.0],
                ["from_json_file", f"{USER}/none.json", 1.0, 1.0],
                ["from_json_file", f"{USER}/Upper.json", 0.0, 1.0],
            ],
        ),
        (
            "directories that cannot be written",
            "temporary",
            [
                ["write", "data/profile", b"a file"],
                ["save", "battery", "a", SMALL_JSON],
                ["list", "battery"],
                ["get", "battery", "a", {}],
                ["write", "other/data/profile/inverter", b"a file"],
                ["mkdir", "data2"],
            ],
        ),
        (
            "a kind folder that is a file",
            "temporary",
            [
                ["write", USER, b"a file"],
                ["save", "battery", "a", SMALL_JSON],
                ["list", "battery"],
                ["delete", "battery", "a"],
            ],
        ),
        (
            "a read-only kind folder",
            "temporary",
            [
                ["save", "battery", "a", SMALL_JSON],
                ["chmod", USER, 0o555],
                ["save", "battery", "b", SMALL_JSON],
                ["save", "battery", "a", OTHER_JSON],
                ["delete", "battery", "a"],
                ["chmod", USER, 0o755],
                ["listdir", USER],
                ["load", "battery", "a"],
            ],
        ),
        (
            "explicit paths",
            "temporary",
            [
                ["write", f"{USER}/a.json", SMALL_JSON.encode()],
                # Path drops a trailing slash, repeated slashes and "." parts, keeps "..".
                ["load_file", "battery", f"{USER}/a.json/"],
                ["load_file", "battery", f"./{USER}//a.json"],
                ["load_file", "battery", f"{USER}/./missing//"],
                ["load_file", "battery", f"{USER}/../battery/a.json"],
                ["load_file", "battery", f"{USER}/none/../a.json"],
                ["load_file", "battery", "x\0y"],
                ["load_file_exact", "battery", ""],
                ["load_file_exact", "battery", "."],
                ["load_file_exact", "battery", "x\0y"],
                ["from_json_file", f"{USER}/a.json/", 1.0, 1.0],
                ["from_json_file", f"{USER}//missing/.", 1.0, 1.0],
                ["from_json_file", "a\0.json", 1.0, 1.0],
            ],
        ),
        (
            "a data folder with a NUL byte",
            "nul",
            [
                ["user_dir", "battery"],
                ["path", "battery", "a"],
                ["existing_path", "battery", "a"],
                ["list", "battery"],
                ["load", "battery", "a"],
                ["get", "battery", "a", {}],
                ["save", "battery", "a", SMALL_JSON],
                ["delete", "battery", "a"],
                ["write", "package/data/profile/battery/a.json", SMALL_JSON.encode()],
                ["path", "battery", "a"],
                ["get", "battery", "a", {}],
                ["list", "battery"],
            ],
        ),
        (
            "a relative data folder",
            "relative",
            [
                ["save", "battery", "a", SMALL_JSON],
                ["path", "battery", "a"],
                ["get", "battery", "a", {}],
                ["chmod", USER, 0o555],
                # mkstemp makes the folder absolute (os.path.abspath) before it opens a file.
                ["save", "battery", "b", SMALL_JSON],
                ["delete", "battery", "a"],
                ["chmod", USER, 0o755],
                ["delete", "battery", "a"],
                ["list", "battery"],
            ],
        ),
        (
            "a user folder without search permission",
            "temporary",
            [
                ["save", "battery", "a", SMALL_JSON],
                ["write", "package/data/profile/battery/a.json", OTHER_JSON.encode()],
                ["write", "package/data/profile/battery/p.json", OTHER_JSON.encode()],
                ["chmod", USER, 0],
                # A packaged profile of the same name, one of another name, none at all.
                ["path", "battery", "a"],
                ["path", "battery", "p"],
                ["path", "battery", "c"],
                ["existing_path", "battery", "a"],
                ["load", "battery", "a"],
                ["load_profile", "p"],
                ["get", "battery", "a", {}],
                ["from_profile_name", "p", 1.0, 1.0],
                ["load_file", "battery", f"{USER}/a.json"],
                ["list", "battery"],
                ["delete", "battery", "a"],
                ["delete", "battery", "p"],
                ["save", "battery", "a", SMALL_JSON],
                # Readable but not searchable: glob lists the names, is_file fails.
                ["chmod", USER, 0o644],
                ["list", "battery"],
                ["path", "battery", "a"],
                # Searchable but not readable: glob finds nothing, the files are found.
                ["chmod", USER, 0o311],
                ["list", "battery"],
                ["path", "battery", "a"],
                ["get", "battery", "a", {}],
                ["chmod", USER, 0o755],
                ["list", "battery"],
                # The folder above the kind folder.
                ["chmod", "data/profile", 0],
                ["list", "battery"],
                ["path", "battery", "p"],
                ["delete", "battery", "a"],
                ["save", "battery", "a", SMALL_JSON],
                ["chmod", "data/profile", 0o755],
                ["delete", "battery", "a"],
            ],
        ),
        (
            "cache",
            "temporary",
            [
                ["save", "battery", "a", SMALL_JSON],
                ["utime", f"{USER}/a.json", T0],
                ["get", "battery", "a", {}],
                ["get", "battery", "a", {}],
                ["get", "battery", "a", {"t_step": 1.0}],
                ["clear_cache", "battery"],
                ["get", "battery", "a", {}],
                ["write", f"{USER}/a.json", OTHER_JSON.encode()],
                ["utime", f"{USER}/a.json", T0],
                ["clear_cache", "inverter"],
                ["get", "battery", "a", {}],
                ["write", f"{USER}/a.json", SAME_SIZE_JSON.encode()],
                ["utime", f"{USER}/a.json", T0],
                ["clear_cache", "inverter"],
                ["get", "battery", "a", {}],
                ["load", "battery", "a"],
                ["get", "battery", "a", {"t_step": 2.0}],
                ["get", "battery", "a", {"s_step": 1.0, "t_step": 2.0}],
                ["get", "battery", "a", {"zeta": 1.0}],
                ["get", "battery", "a", {"self": 1.0}],
                ["get", "battery", "missing", {"zeta": 1.0}],
                ["get", "battery", "a", {"t_step": -1.0}],
                ["clear_cache", None],
                ["get", "battery", "a", {}],
                ["save", "battery", "a", SMALL_JSON],
                ["get", "battery", "a", {}],
                ["save", "inverter", "a", json.dumps(INVERTER)],
                ["get", "inverter", "a", {}],
                ["get", "inverter", "a", {"t_step": 1.0}],
                ["get", "battery", "a", {}],
                ["save_profile", "b", SMALL_JSON],
                ["from_profile_name", "b", 1.0, 1.0],
                ["get", "battery", "b", {}],
                ["from_profile_name", "b", 1.0, 2.0],
                ["load_profile", "missing"],
            ],
        ),
    ]


def _ttl_sequences() -> list[tuple[str, int, list[list[Any]]]]:
    """Labelled sequences of ``ttl_cache`` with a time to live of 1 s."""
    return [
        (
            # The sequence of the review: the renewed key 0 is first, the expired keys
            # 1 to 255 behind it stay, so key 256 drops 0.
            "a renewed front entry is dropped for a new key",
            256,
            [
                *[["set", key, key] for key in range(256)],
                ["wait", 0.55],
                ["set", 0, 1000],
                ["get", 0],
                ["wait", 0.6],
                ["get", 0],
                ["len"],
                ["set", 256, 256],
                ["get", 0],
                ["get", 1],
                ["get", 256],
                ["len"],
                # The expired prefix 1 to 255 goes at the next insert.
                ["set", 1, 1001],
                ["len"],
                ["get", 1],
            ],
        ),
        (
            "expired entries behind a renewed front entry",
            4,
            [
                ["set", "a", 1],
                ["set", "b", 2],
                ["set", "c", 3],
                ["wait", 0.5],
                ["set", "a", 11],
                ["wait", 0.6],
                ["get", "b"],
                ["len"],
                # b has expired but is still in the queue: renewed in its place.
                ["set", "b", 12],
                ["get", "b"],
                ["get", "c"],
                ["len"],
                ["set", "d", 4],
                ["len"],
                ["set", "e", 5],
                ["get", "a"],
                ["len"],
                ["wait", 0.5],
                # The front b is live again: a full cache drops it.
                ["set", "f", 6],
                ["get", "b"],
                ["get", "c"],
                ["get", "d"],
                ["len"],
                ["clear"],
                ["len"],
            ],
        ),
        (
            "a second insert renews the time to live, a get does not",
            4,
            [
                ["set", "k", 1],
                ["set", "h", 2],
                ["wait", 0.5],
                ["set", "k", 3],
                ["get", "h"],
                ["wait", 0.7],
                ["get", "k"],
                ["get", "h"],
                ["len"],
            ],
        ),
    ]


def record() -> list[Case]:
    """Record the cases of the profile store."""
    kinds = Case(
        "profile/store/validated_kind",
        validated_kind,
        "_validated_kind: valid kinds, a trailing newline (which `$` of re accepts), upper "
        "case, digits first, separators, empty, and values that are no str.",
    )
    for kind in [
        "battery",
        "inverter",
        "h2o",
        "battery\n",
        "battery\n\n",
        "Battery",
        "1x",
        "",
        "a-b",
        "a b",
        None,
        7,
        ["battery"],
    ]:
        kinds.call(repr(kind), kind, "Owner")

    members = Case(
        "profile/store/validated_kind_member",
        validated_kind_member,
        "_validated_kind of members of the str enums of the package: a str subclass, matched "
        "by its value and returned as the member; a value that is no kind.",
    )
    for enum_class, members_of in ENUMS.items():
        for member in members_of:
            members.call(f"{enum_class}.{member.name}", enum_class, member.name, "Owner")

    of = Case(
        "profile/store/profile_kind_of",
        profile_kind_of,
        "profile_kind of the two profile types and of ProfileDocument itself (no kind).",
    )
    for name in TYPES:
        of.call(name, name)

    types = Case(
        "profile/store/profile_type",
        profile_type,
        "profile_type of the registered kinds and of unknown ones (KeyError).",
    )
    for kind in ["battery", "inverter", "heatpump", "", "battery\n"]:
        types.call(repr(kind), kind)

    listed = Case("profile/store/profile_kinds", profile_kinds, "profile_kinds: the kinds, sorted.")
    listed.call("all")

    inherited = Case(
        "profile/store/inherited_compile_profile",
        inherited_compile_profile,
        "compile_profile of ProfileDocument and its parametrized forms: NotImplementedError "
        "naming __name__ of the class, for any options; an option self is a TypeError.",
    )
    defined = Case(
        "profile/store/defined_compile_profile",
        defined_compile_profile,
        "compile_profile of a profile type that does not override it: NotImplementedError "
        "naming __name__ (the last part of a nested qualified name).",
    )
    for label, options in [
        ("no options", {}),
        ("options", {"t_step": 2.0, "unknown": 1.0}),
        ("self", {"self": 1.0}),
    ]:
        for name in BASES:
            inherited.call(f"{name}, {label}", name, options)
        for qualname, kind, own in [
            ("HeatPumpProfileSettings", "heatpump", True),
            ("Outer.Inner", "heatpump", True),
            ("Plain", None, False),
        ]:
            defined.call(f"{qualname}, {label}", "tests.profiles", qualname, kind, own, options)

    ttl = Case(
        "profile/store/ttl_cache",
        ttl_cache,
        "cachebox.TTLCache 6.2.11 as the store uses it (entries of size 1): an insert drops "
        "only the expired entries at the front, a key still in the queue (live or expired) "
        "is renewed in its place, a new key drops the front entry of a full cache, get "
        "changes nothing, len counts expired entries.",
    )
    for label, maxsize, cache_ops in _ttl_sequences():
        ttl.call(label, maxsize, 1.0, cache_ops)

    register = Case(
        "profile/store/register_subclass",
        register_subclass,
        "__pydantic_init_subclass__ of ProfileDocument: a new kind, a kind of another class, "
        "the same class again (a reload), invalid kinds and a subclass without a kind.",
    )
    battery_module = BatteryProfileSettings.__module__
    for label, module, qualname, kind, own in [
        ("new kind", "tests.profiles", "HeatPumpProfileSettings", "heatpump", True),
        ("taken kind", "tests.profiles", "OtherBattery", "battery", True),
        ("same class again", battery_module, "BatteryProfileSettings", "battery", True),
        (
            "same name in another module",
            "tests.profiles",
            "BatteryProfileSettings",
            "battery",
            True,
        ),
        ("invalid kind", "tests.profiles", "Bad", "Heat-Pump", True),
        ("kind None", "tests.profiles", "Bad", None, True),
        ("kind with newline", "tests.profiles", "Newline", "battery\n", True),
        ("no kind of its own", "tests.profiles", "Plain", None, False),
        # A nested class: the invalid kind names __name__, a taken kind __qualname__.
        ("nested class, invalid kind", "tests.profiles", "Outer.Inner", "Heat-Pump", True),
        ("nested class, taken kind", "tests.profiles", "Outer.Inner", "battery", True),
        ("nested class, new kind", "tests.profiles", "Outer.Inner", "heatpump", True),
        (
            "member of a str enum",
            "tests.profiles",
            "Outer.Linear",
            ["enum", "CurveInterpolation", "LINEAR"],
            True,
        ),
        (
            "member of a str enum that is no kind",
            "tests.profiles",
            "Outer.Clamp",
            ["enum", "OutOfRangeBehavior", "CLAMP_TO_NEAREST"],
            True,
        ),
    ]:
        register.call(label, module, qualname, kind, own)

    linear = ["enum", "CurveInterpolation", "LINEAR"]
    sequence = Case(
        "profile/store/register_subclass_sequence",
        register_subclass_sequence,
        "__pydantic_init_subclass__ of several classes in turn: a str kind and an enum member "
        "of the same value (the message formats the new kind, the dict keeps the first key), "
        "the same class again with the other form.",
    )
    for label, classes in [
        (
            "member, then str",
            [["tests.profiles", "Outer.Linear", linear, True], ["tests.b", "B", "linear", True]],
        ),
        (
            "str, then member",
            [["tests.profiles", "A", "linear", True], ["tests.b", "Outer.B", linear, True]],
        ),
        (
            "member, then the same class with a str",
            [
                ["tests.profiles", "Outer.Linear", linear, True],
                ["tests.profiles", "Outer.Linear", "linear", True],
            ],
        ),
        (
            "str, then the same class with a member",
            [
                ["tests.profiles", "Outer.Linear", "linear", True],
                ["tests.profiles", "Outer.Linear", linear, True],
            ],
        ),
    ]:
        sequence.call(label, classes)

    keys = Case(
        "profile/store/options_key",
        options_key,
        "_options_key: defaults filled in, options sorted by name, unknown options kept, and "
        "the TypeError of an option named like the self parameter.",
    )
    for label, name, options in [
        ("battery defaults", "BatteryProfileSettings", {}),
        ("battery steps", "BatteryProfileSettings", {"s_step": 2.0, "t_step": 0.5}),
        ("battery unknown", "BatteryProfileSettings", {"zeta": 1.0, "alpha": 2.0, "t_step": 3.0}),
        ("battery self", "BatteryProfileSettings", {"self": 1.0}),
        ("inverter none", "InverterProfileSettings", {}),
        ("inverter options", "InverterProfileSettings", {"t_step": 1.0, "b": 2.0, "a": 0.5}),
        ("base", "ProfileDocument", {"x": 1.0}),
    ]:
        keys.call(label, name, options)

    scenarios = Case(
        "profile/store/scenario",
        scenario,
        "ProfileStore on temporary directories: locations, listing, loading (CRLF, BOM, "
        "other encodings, syntax and validation errors, folders, missing and unreadable "
        "files), saving (bytes and mode of the file, the log message, folders that cannot "
        "be written, over a symbolic link, a failing fsync), deleting, the cache of "
        "compiled profiles (same object, recompiled after a change of size or time, stale "
        "after a change that keeps size and time), the recent checks (their age, the "
        "eviction of the oldest) and the delegates of BatteryProfileSettings.",
    )
    for label, layout, steps in [*_scenarios(), *_cache_scenarios(), *_path_scenarios()]:
        scenarios.call(label, layout, steps)
    return [
        kinds,
        members,
        of,
        types,
        listed,
        inherited,
        defined,
        ttl,
        register,
        sequence,
        keys,
        scenarios,
    ]
