"""Recording of one golden case: the calls of one function.

A target creates a ``Case`` for a function of the reference and calls the function through
it. The case keeps the arguments as they were before each call, the result or the exception,
and the arguments the call changed.
"""

import inspect
from typing import Any, Callable, Optional

from parity import codec, reference


def function_name(function: Callable[..., Any]) -> str:
    """Return ``module:qualified name`` of a function, also of a numba compiled one."""
    plain = getattr(function, "py_func", function)
    return f"{plain.__module__}:{plain.__qualname__}"


class Case:
    """The calls of one function, to be written as one golden case file.

    Attributes:
        name: Path of the case below the golden folder without ``.json``, e.g.
            ``models/inverter/ac_charge_factor``.
        function: The function of the reference that is called.
        description: What the case covers and how its inputs were made (e.g. a seed).
    """

    def __init__(self, name: str, function: Callable[..., Any], description: str) -> None:
        """Start a case without calls."""
        self.name = name
        self.function = function
        self.description = description
        self._signature = inspect.signature(getattr(function, "py_func", function))
        self._calls: list[dict[str, Any]] = []

    def call(self, label: str, *args: Any, **kwargs: Any) -> Any:
        """Call the function and record the call.

        Arguments are recorded by parameter name, defaults included. An argument the call
        changed (an output array) is also recorded as it is afterwards. An exception of the
        call is recorded and not raised.

        Args:
            label: What this call covers, unique in the case.
            *args: Positional arguments of the function.
            **kwargs: Keyword arguments of the function.

        Returns:
            The result of the function, None if it raised.
        """
        if any(call["label"] == label for call in self._calls):
            raise ValueError(f"case {self.name}: label {label!r} is used twice")
        bound = self._signature.bind(*args, **kwargs)
        bound.apply_defaults()
        before = {name: codec.encode(value) for name, value in bound.arguments.items()}
        record: dict[str, Any] = {"label": label, "args": before}
        result: Any = None
        error: Optional[Exception] = None
        try:
            result = self.function(*bound.args, **bound.kwargs)
        except Exception as raised:  # noqa: BLE001 - the exception is the recorded outcome
            error = raised
        if error is None:
            record["result"] = codec.encode(result)
        else:
            record["raises"] = {"type": type(error).__name__, "message": str(error)}
        after = {name: codec.encode(value) for name, value in bound.arguments.items()}
        changed = {name: value for name, value in after.items() if value != before[name]}
        if changed:
            record["after"] = changed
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
        return codec.share(
            {
                "format": codec.FORMAT,
                "case": self.name,
                "function": function_name(self.function),
                "description": self.description,
                "reference": reference.describe(),
                "pinned": dict(pinned),
                "calls": self._calls,
            }
        )
