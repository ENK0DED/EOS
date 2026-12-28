"""The log messages of the reference while a call runs, for golden cases.

``messages`` keeps what ``akkudoktoreos`` logs at INFO and above, each as ``[level, module,
message]`` with the module below ``akkudoktoreos``, as ``eos_log::capture`` of the port does.
Messages the port leaves out on purpose are listed in ``LEFT_OUT`` with the reason.
"""

import contextlib
from typing import Any, Iterator

from loguru import logger

#: ``(module, start of the message)`` of the messages the port does not write.
LEFT_OUT: tuple[tuple[str, str], ...] = (
    # The parsers and conversions of times: they raise the same text, and their caller logs or
    # answers it.
    ("utils.datetimeutil", ""),
    # The request of the remote service with the coordinates, and its headers.
    ("prediction.pvforecastakkudoktor", "[PVForecastAkkudoktor] URL: "),
    ("prediction.pvforecastakkudoktor", "[PVForecastAkkudoktor] Headers: "),
    ("prediction.pvforecastakkudoktor", "[PVForecastAkkudoktor] Status: "),
    ("prediction.pvforecastakkudoktor", "[PVForecastAkkudoktor] Response headers: "),
)


@contextlib.contextmanager
def messages(debug: tuple[str, ...] = ()) -> Iterator[list[list[str]]]:
    """Collect the messages of the block.

    Args:
        debug: Starts of DEBUG messages to keep too: warnings that the reference lowers to
            DEBUG when they repeat.

    Yields:
        The messages in their order, filled while the block runs.
    """
    kept: list[list[str]] = []

    def keep(message: Any) -> None:
        record = message.record
        level, text = record["level"], record["message"]
        module = (record["name"] or "").removeprefix("akkudoktoreos.")
        if level.no < 20 and not text.startswith(debug or ("\0",)):
            return
        # The port has no traceback of Python.
        text = text.split("\nTraceback (most recent call last):", 1)[0]
        if any(module == name and text.startswith(start) for name, start in LEFT_OUT):
            return
        kept.append([level.name, module, text])

    # A recorder may have silenced the package to keep the terminal readable.
    silenced = ("akkudoktoreos.", False) in logger._core.activation_list  # type: ignore[attr-defined]
    logger.enable("akkudoktoreos")
    # ``catch=False``: an error in here must stop the recording.
    sink = logger.add(keep, level=10, format="{message}", filter="akkudoktoreos", catch=False)
    try:
        yield kept
    finally:
        logger.remove(sink)
        if silenced:
            logger.disable("akkudoktoreos")
