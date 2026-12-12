"""Recording of one golden case: the calls of one function.

A target creates a ``Case`` for a function of the reference and calls the function through
it. The case keeps the arguments as they were before each call, the result or the exception,
the arguments the call changed, and which arguments and results were one object or shared
memory, before the call and after it.
"""

import dataclasses
import inspect
from pathlib import Path
from typing import Any, Callable, Optional

import numpy as np

from numba.core.errors import TypingError

from parity import codec, reference

# Exceptions that show a mistake in a target when its own code raises them (a missing
# name or import), never an answer of the reference to an input.
TARGET_MISTAKES = (AttributeError, ImportError, NameError)

# Kinds of an alias group: the paths are one Python object, or arrays that share memory.
ALIAS_SAME = "same"
ALIAS_OVERLAP = "overlap"

# A path of a part of a call: names (of an argument, a dict key, a field) and positions (in
# a list or tuple), starting with "args" or "result". A list, so that a dict key with a dot
# or a bracket in it cannot look like a nested value.
PartPath = tuple[str | int, ...]

TYPING_MESSAGE = "numba cannot compile the function for the types of these arguments"
"""Recorded as the message of a ``TypingError`` of numba.

The text of a ``TypingError`` is exempt from "the same message": it is the report of a
failed compilation. For ``table_entry`` of a two-dimensional array it starts::

    Failed in nopython mode pipeline (step: nopython frontend)
    No implementation of function Function(<built-in function getitem>) found for signature:

     >>> getitem(array(float64, 2d, C), Tuple(int64, int64, Literal[int](0)))

and goes on with every candidate numba tried, each with a path below ``site-packages/numba``
of the installation, and the source lines of the reference. A port reproduces the class and
the moment (before an argument is converted, before the function runs), with a text of its
own, here ``tables has 2 dimensions, the compiled reference is written for 3``.
"""


def function_name(function: Callable[..., Any]) -> str:
    """Return ``module:qualified name`` of a function, also of a numba compiled one."""
    plain = getattr(function, "py_func", function)
    return f"{plain.__module__}:{plain.__qualname__}"


def names_function(case: str, function: str) -> bool:
    """Return whether a case name names its function.

    One part of the case name (between the ``/``) must be the simple name of the function,
    or start with it followed by ``_``: the case ``models/inverter/ac_charge_factor`` and
    the function ``akkudoktoreos.devices.models.inverter:ac_charge_factor``. So a case file
    cannot stand for another function without its name showing it. The leading underscores
    of a private function are left out: ``_find_binning_thresholds`` is named by
    ``gbm/binning/find_binning_thresholds``.

    Args:
        case: The name of the case.
        function: ``module:qualified name`` of the function.
    """
    simple = function.rpartition(":")[2].rpartition(".")[2].lstrip("_")
    return bool(simple) and any(
        part == simple or part.startswith(simple + "_") for part in case.split("/")
    )


def _mutable_parts(value: Any, path: PartPath, found: list[tuple[PartPath, Any]]) -> None:
    """Collect the parts of a value that can be changed in place, with their paths."""
    if isinstance(value, np.ndarray):
        found.append((path, value))
    elif isinstance(value, list):
        found.append((path, value))
        for position, item in enumerate(value):
            _mutable_parts(item, (*path, position), found)
    elif isinstance(value, tuple):
        for position, item in enumerate(value):
            _mutable_parts(item, (*path, position), found)
    elif isinstance(value, dict):
        found.append((path, value))
        for key, item in value.items():
            _mutable_parts(item, (*path, key), found)
    elif dataclasses.is_dataclass(value) and not isinstance(value, type):
        if not value.__dataclass_params__.frozen:  # type: ignore[attr-defined]
            found.append((path, value))
        for field in dataclasses.fields(value):
            _mutable_parts(getattr(value, field.name), (*path, field.name), found)


def _memory_bounds(array: np.ndarray) -> tuple[int, int]:
    """Return the addresses of the first byte of an array and of the byte after its last."""
    first = int(array.__array_interface__["data"][0])
    low = high = first
    for length, stride in zip(array.shape, array.strides, strict=True):
        if length == 0:
            return first, first
        if stride < 0:
            low += (length - 1) * stride
        else:
            high += (length - 1) * stride
    return low, high + array.itemsize


def aliases(parts: list[tuple[PartPath, Any]]) -> list[dict[str, Any]]:
    """Return the alias groups of the mutable parts of a call.

    Args:
        parts: Paths and objects, as ``_mutable_parts`` collects them.

    Returns:
        First a group of kind ``same`` for each object that has several paths, with its
        ``paths``. Then a group of kind ``overlap`` for each set of different arrays that
        are connected by shared elements (views), with its ``members`` in the order of
        ``parts``: the ``path`` of each array and its ``offset``, the distance in bytes of
        its first element from the lowest address of the group. With the shape and the
        strides of each array (a recorded array holds both) the offsets say which elements
        of two members are the same memory. Members need not overlap in pairs: of ``x[:2]``,
        ``x[1:4]`` and ``x[3:]`` the first and the last share nothing.
    """
    by_object: dict[int, list[PartPath]] = {}
    objects: dict[int, Any] = {}
    for path, part in parts:
        by_object.setdefault(id(part), []).append(path)
        objects[id(part)] = part
    groups: list[dict[str, Any]] = [
        {"kind": ALIAS_SAME, "paths": [list(path) for path in paths]}
        for paths in by_object.values()
        if len(paths) > 1
    ]
    arrays = [key for key, part in objects.items() if isinstance(part, np.ndarray)]
    component = {key: key for key in arrays}

    def root(key: int) -> int:
        while component[key] != key:
            key = component[key]
        return key

    for position, one in enumerate(arrays):
        for other in arrays[position + 1 :]:
            if np.may_share_memory(objects[one], objects[other]) and np.shares_memory(
                objects[one], objects[other]
            ):
                component[root(other)] = root(one)
    members: dict[int, list[int]] = {}
    for key in arrays:
        members.setdefault(root(key), []).append(key)
    for keys in members.values():
        if len(keys) > 1:
            lowest = min(_memory_bounds(objects[key])[0] for key in keys)
            groups.append(
                {
                    "kind": ALIAS_OVERLAP,
                    "members": [
                        {
                            "path": list(path),
                            "offset": int(part.__array_interface__["data"][0]) - lowest,
                        }
                        for path, part in parts
                        if id(part) in keys
                    ],
                }
            )
    return groups


def _raised_by_target(error: Exception) -> bool:
    """Return whether an exception is a mistake of a target and not of the reference.

    True for a missing attribute, name or import that code of ``parity`` raised itself
    (the innermost frame of the traceback is a file of this package). The same exception
    from the reference or from a library is an outcome like any other.
    """
    if not isinstance(error, TARGET_MISTAKES):
        return False
    traceback = error.__traceback__
    if traceback is None:
        return False
    while traceback.tb_next is not None:
        traceback = traceback.tb_next
    raised_in = Path(traceback.tb_frame.f_code.co_filename).resolve()
    return raised_in.is_relative_to(Path(__file__).resolve().parent)


def _raised(error: BaseException, causes: bool) -> dict[str, Any]:
    """Return the class and message of an exception, and the chain of its ``__cause__``.

    The chain only with ``causes`` (``Case(..., causes=True)``), and ``cause`` only for an
    exception raised ``from`` another one. An implicit ``__context__`` is no cause.
    """
    # The one exemption from the recorded message, see TYPING_MESSAGE.
    message = TYPING_MESSAGE if isinstance(error, TypingError) else str(error)
    node: dict[str, Any] = {"type": type(error).__name__, "message": message}
    if causes and error.__cause__ is not None:
        node["cause"] = _raised(error.__cause__, causes)
    return node


def _length(value: Any) -> Optional[int]:
    """Return the length of the first dimension of an array or a list, None for other values."""
    if isinstance(value, np.ndarray):
        return int(value.shape[0]) if value.ndim else None
    if isinstance(value, (list, tuple)):
        return len(value)
    return None


class Case:
    """The calls of one function, to be written as one golden case file.

    Attributes:
        name: Path of the case below the golden folder without ``.json``, e.g.
            ``models/inverter/ac_charge_factor``.
        function: The function of the reference that is called.
        description: What the case covers and how its inputs were made (e.g. a seed).
        causes: Whether an exception is recorded with the chain of its ``__cause__``
            (``raise ... from cause``), see ``_raised``. Off by default: a case without it
            records class and message only, and its replay compares only these.
    """

    def __init__(
        self,
        name: str,
        function: Callable[..., Any],
        description: str,
        causes: bool = False,
    ) -> None:
        """Start a case without calls.

        Raises:
            ValueError: If the name of the case does not name the function, see
                ``names_function``.
        """
        if not names_function(name, function_name(function)):
            raise ValueError(
                f"case {name} does not name its function {function_name(function)}: one part "
                "of the case name must be the name of the function, or start with it and '_'"
            )
        self.name = name
        self.function = function
        self.description = description
        self.causes = causes
        self._signature = inspect.signature(getattr(function, "py_func", function))
        self._calls: list[dict[str, Any]] = []

    def call(self, label: str, *args: Any, **kwargs: Any) -> Any:
        """Call the function and record the call.

        Arguments are recorded by parameter name, defaults included. An argument the call
        changed (an output array) is also recorded as it is afterwards. An exception of the
        call is recorded and not raised; of a ``TypingError`` of numba the class and
        ``TYPING_MESSAGE``. Arguments and results that are one object or
        arrays that share memory are recorded as ``aliases``: as the function got its
        arguments, and as arguments and result are after the call.

        Output arrays must hold defined values before the call: ``np.empty`` holds whatever
        the memory held, which would be recorded as the argument.

        Args:
            label: What this call covers, unique in the case.
            *args: Positional arguments of the function.
            **kwargs: Keyword arguments of the function.

        Returns:
            The result of the function, None if it raised.
        """
        return self._record(label, None, args, kwargs)

    def sweep(self, label: str, swept: tuple[str, ...], *args: Any, **kwargs: Any) -> Any:
        """Call a function that applies the reference once per element, and record the call.

        The function takes arrays (or lists) of one length for the parameters named in
        ``swept`` and returns one result per element: an array or a list of that length, or
        a dict whose arrays and lists all have that length. The length is recorded as the
        ``count`` of the sweep, so that a replay cannot run over fewer elements.

        Args:
            label: What this call covers, unique in the case.
            swept: The names of the parameters with one element per call of the reference.
            *args: Positional arguments of the function.
            **kwargs: Keyword arguments of the function.

        Returns:
            The result of the function.

        Raises:
            ValueError: If the swept arguments or the results do not have one length of at
                least 1, or if the function raised.
        """
        if not swept:
            raise ValueError(f"case {self.name}: a sweep names its swept parameters")
        return self._record(label, tuple(swept), args, kwargs)

    def _sweep_count(self, label: str, swept: tuple[str, ...], arguments: dict[str, Any]) -> int:
        """Return the number of elements of a sweep."""
        lengths = set()
        for name in swept:
            if name not in arguments:
                raise ValueError(f"case {self.name}, {label!r}: no parameter {name!r} to sweep")
            lengths.add(_length(arguments[name]))
        if len(lengths) != 1 or None in lengths or 0 in lengths:
            raise ValueError(
                f"case {self.name}, {label!r}: the swept arguments {swept} must be arrays or "
                f"lists of one length of at least 1, found the lengths {sorted(map(str, lengths))}"
            )
        (count,) = lengths
        if count is None:  # ruled out above; tells the type checker
            raise ValueError(f"case {self.name}, {label!r}: no length")
        return count

    def _check_sweep_result(self, label: str, count: int, result: Any) -> None:
        """Check that a sweep returned one result per element."""
        entries = result.values() if isinstance(result, dict) else [result]
        lengths = [_length(entry) for entry in entries]
        measured = [length for length in lengths if length is not None]
        if not measured or any(length != count for length in measured):
            raise ValueError(
                f"case {self.name}, {label!r}: a sweep over {count} elements must return "
                f"{count} results (an array, a list or a dict of them), found {lengths}"
            )

    def _record(
        self,
        label: str,
        swept: Optional[tuple[str, ...]],
        args: tuple[Any, ...],
        kwargs: dict[str, Any],
    ) -> Any:
        """Call the function and record the call, as a sweep if ``swept`` is given."""
        if any(call["label"] == label for call in self._calls):
            raise ValueError(f"case {self.name}: label {label!r} is used twice")
        bound = self._signature.bind(*args, **kwargs)
        bound.apply_defaults()
        before = {name: codec.encode(value) for name, value in bound.arguments.items()}
        record: dict[str, Any] = {"label": label}
        if swept is not None:
            count = self._sweep_count(label, swept, bound.arguments)
            record["sweep"] = {"count": count, "args": list(swept)}
        record["args"] = before
        parts: list[tuple[PartPath, Any]] = []
        for name, value in bound.arguments.items():
            _mutable_parts(value, ("args", name), parts)
        # Before the call: it can put one argument into another, or replace a part. The
        # list keeps the objects alive, so that no new object takes the identity of one.
        aliases_before = aliases(parts)
        result: Any = None
        error: Optional[Exception] = None
        try:
            result = self.function(*bound.args, **bound.kwargs)
        except Exception as raised:  # noqa: BLE001 - the exception is the recorded outcome
            if _raised_by_target(raised):
                raise ValueError(
                    f"case {self.name}, {label!r}: the target raised "
                    f"{type(raised).__name__}: {raised}. This is a mistake in the target, not "
                    "an exception of the reference, and is not recorded."
                ) from raised
            error = raised
        if error is None:
            if swept is not None:
                self._check_sweep_result(label, record["sweep"]["count"], result)
            record["result"] = codec.encode(result)
        elif swept is not None:
            raise ValueError(f"case {self.name}, {label!r}: a sweep must not raise") from error
        else:
            record["raises"] = _raised(error, self.causes)
        after = {name: codec.encode(value) for name, value in bound.arguments.items()}
        changed = {
            name: value
            for name, value in after.items()
            if codec.first_difference(before[name], value) is not None
        }
        if changed:
            record["after"] = changed
        parts_after: list[tuple[PartPath, Any]] = []
        for name, value in bound.arguments.items():
            _mutable_parts(value, ("args", name), parts_after)
        if error is None:
            _mutable_parts(result, ("result",), parts_after)
        aliases_after = aliases(parts_after)
        if aliases_before or aliases_after:
            record["aliases"] = {"before": aliases_before}
            if aliases_after != aliases_before:
                record["aliases"]["after"] = aliases_after
        self._calls.append(record)
        return result

    def document(self, pinned: dict[str, str]) -> dict[str, Any]:
        """Return the case as it is written to its file.

        Args:
            pinned: The settings the recording process pinned (time zone, threads, ...).

        Raises:
            ValueError: If the case has no calls.
        """
        if not self._calls:
            raise ValueError(f"case {self.name} has no calls")
        document: dict[str, Any] = {
            "format": codec.FORMAT,
            "case": self.name,
            "function": function_name(self.function),
            "description": self.description,
        }
        if self.causes:
            document["causes"] = True
        document.update(
            {
                "reference": reference.describe(),
                "pinned": dict(pinned),
                "calls": self._calls,
            }
        )
        return codec.share(document)
