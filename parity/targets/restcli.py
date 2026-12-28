"""Golden cases of the command line of the server: ``akkudoktoreos.server.rest.cli``.

``cli_parse_args`` parses the arguments with the parser of ``cli_argument_parser`` as
the reference does (``parse_known_args``), with ``sys.argv[0]`` set to ``argv0`` while
the parser is made (argparse names the program by its base name) and the terminal width
of the help from ``COLUMNS`` (``LINES`` is set, stdout is no terminal). It records the
parsed arguments (``repr`` of each value, so ints of any size and the types show), the
unknown arguments, and for an exit of argparse (help, an error) the status and what it
wrote to stdout and stderr.
"""

import contextlib
import io
import os
import sys
from typing import Any, Optional

from akkudoktoreos.server.rest import cli
from parity.case import Case


def _no_terminal(fd: int = 1) -> os.terminal_size:
    raise OSError("not a terminal")


def cli_parse_args(argv0: str, argv: list[str], columns: Optional[str]) -> dict[str, Any]:
    """Parse ``argv`` as the server does.

    Args:
        argv0: ``sys.argv[0]``: the program name of the usage is its base name.
        argv: The arguments after the program name.
        columns: ``COLUMNS``, or ``None`` for unset.

    Returns:
        ``args`` (``repr`` of each parsed value by name) and ``unknown``, or ``exit``,
        ``stdout`` and ``stderr`` when argparse ends the program.
    """
    saved_argv = sys.argv
    saved_env = {name: os.environ.get(name) for name in ("COLUMNS", "LINES")}
    saved_size = os.get_terminal_size
    stdout = io.StringIO()
    stderr = io.StringIO()
    try:
        sys.argv = [argv0]
        os.environ["LINES"] = "24"
        if columns is None:
            os.environ.pop("COLUMNS", None)
        else:
            os.environ["COLUMNS"] = columns
        os.get_terminal_size = _no_terminal
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            try:
                args, unknown = cli.cli_parse_args(list(argv))
            except SystemExit as stop:
                return {
                    "exit": stop.code,
                    "stdout": stdout.getvalue(),
                    "stderr": stderr.getvalue(),
                }
    finally:
        sys.argv = saved_argv
        os.get_terminal_size = saved_size
        for name, value in saved_env.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    return {
        "args": {name: repr(value) for name, value in vars(args).items()},
        "unknown": unknown,
    }


# Label and arguments of each call with the program ``eos`` and 80 columns.
_ARGUMENTS: list[tuple[str, list[str]]] = [
    ("no arguments", []),
    ("host and port", ["--host", "0.0.0.0", "--port", "8503"]),  # noqa: S104 - a text
    (
        "all options",
        [
            "--host",
            "h",
            "--port",
            "1",
            "--log_level",
            "debug",
            "--reload",
            "on",
            "--startup_eosdash",
            "no",
            "--run_as_user",
            "eos",
        ],
    ),
    ("port with equals", ["--port=8504"]),
    ("port with spaces", ["--port", " 12 "]),
    ("port with underscore", ["--port", "1_000"]),
    ("port with plus", ["--port", "+5"]),
    ("negative port", ["--port", "-5"]),
    ("port in arabic digits", ["--port", "١٢"]),
    ("port with unicode space", ["--port", " 7　"]),
    ("port with ascii file separator", ["--port", "\x1c12"]),
    ("port with vertical tab", ["--port", "\x0b12"]),
    ("port with underscore in arabic digits", ["--port", "\u0661_\u0662"]),
    ("port with zero width space", ["--port", "\u200b1"]),
    ("port in hex", ["--port", "0x10"]),
    ("port with double underscore", ["--port", "1__0"]),
    ("port with leading underscore", ["--port", "_1"]),
    ("port with trailing underscore", ["--port", "1_"]),
    ("empty port", ["--port", ""]),
    ("port with fraction", ["--port", "12.0"]),
    ("port with leading zeros", ["--port", "0080"]),
    ("huge port", ["--port", "99999999999999999999999"]),
    ("port too many digits", ["--port", "1" * 4301]),
    ("port without value", ["--port"]),
    ("port before an option", ["--port", "--host", "x"]),
    ("host like an option", ["--host", "-x"]),
    ("host like a negative number", ["--host", "-5"]),
    ("host like a negative fraction", ["--host", "-.5"]),
    ("host like a negative float", ["--host", "-1.5"]),
    ("host with a space", ["--host", "-a b"]),
    ("empty host with equals", ["--host="]),
    ("empty host", ["--host", ""]),
    ("host with equals in value", ["--host=a=b"]),
    ("host before double dash", ["--host", "--"]),
    ("abbreviated host", ["--ho", "x"]),
    ("ambiguous h", ["--h", "x"]),
    ("ambiguous r", ["--r", "1"]),
    ("ambiguous r with equals", ["--r=1"]),
    ("abbreviated reload", ["--re", "yes"]),
    ("abbreviated run as user", ["--run", "bob"]),
    ("abbreviated startup", ["--startup", "off"]),
    ("abbreviated log level", ["--log", "debug"]),
    ("abbreviated with equals", ["--lo=x"]),
    ("log level with equals", ["--log_level=INFO"]),
    ("log level with a dash", ["--log-level", "debug"]),
    ("log level with a dash and equals", ["--log-level=debug"]),
    ("log level with a dash abbreviated", ["--log-", "debug"]),
    ("log level abbreviated for both spellings", ["--log", "debug"]),
    ("log level with a dash without a value", ["--log-level"]),
    ("reload yes", ["--reload", "yes"]),
    ("reload with spaces and capitals", ["--reload", " TRUE "]),
    ("reload maybe", ["--reload", "maybe"]),
    ("reload empty", ["--reload", ""]),
    ("startup 0", ["--startup_eosdash", "0"]),
    ("startup Off", ["--startup_eosdash", "Off"]),
    ("startup T", ["--startup_eosdash", "T"]),
    ("unknown option with value", ["--foo", "bar"]),
    ("unknown with equals", ["--foo=bar", "--port", "1"]),
    ("positionals around", ["x", "--port", "2", "y"]),
    ("double dash first", ["--", "--port", "3"]),
    ("double dash later", ["--port", "4", "--", "z"]),
    ("two double dashes", ["--", "--"]),
    ("unknown short option", ["-x"]),
    ("single dash", ["-"]),
    ("triple dash", ["---port", "5"]),
    ("short p", ["-p", "1"]),
    ("negative number alone", ["-5"]),
    ("repeated port", ["--port", "1", "--port", "2"]),
    ("error after unknown", ["--foo", "--port", "x"]),
    ("first error wins", ["--port", "x", "--reload", "maybe"]),
    ("help", ["-h"]),
    ("long help", ["--help"]),
    ("abbreviated help", ["--he"]),
    ("help before error", ["-h", "--port", "x"]),
    ("error before help", ["--port", "x", "-h"]),
    ("help with attached flag", ["-hx"]),
    ("help with attached option", ["-h-x"]),
    ("help with equals", ["-h=1"]),
    ("long help with value", ["--help=1"]),
    ("help with empty equals", ["--help="]),
]

# Label, program, arguments and COLUMNS of the calls on the layout.
_LAYOUT: list[tuple[str, str, list[str], Optional[str]]] = [
    ("help unset columns", "eos", ["-h"], None),
    ("help 120 columns", "eos", ["-h"], "120"),
    ("help 60 columns", "eos", ["-h"], "60"),
    ("help 40 columns", "eos", ["-h"], "40"),
    ("help 30 columns", "eos", ["-h"], "30"),
    ("help 20 columns", "eos", ["-h"], "20"),
    ("help 1 column", "eos", ["-h"], "1"),
    ("help columns not a number", "eos", ["-h"], "wide"),
    ("help columns zero", "eos", ["-h"], "0"),
    ("help columns with spaces", "eos", ["-h"], " 50 "),
    ("help module path", "/srv/eos/src/akkudoktoreos/server/eos.py", ["-h"], None),
    ("help long program", "p" * 70, ["-h"], "80"),
    ("help long program 120", "q" * 70, ["-h"], "120"),
    # 7 + 54 = 61: above 0.75 of the 78 columns of the text, below 0.8.
    ("help program at three quarters", "s" * 54, ["-h"], "80"),
    ("help program just within", "t" * 51, ["-h"], "80"),
    ("help non-ascii program", "éos", ["-h"], "50"),
    ("help program ending in slash", "/usr/bin/", ["-h"], None),
    ("error 40 columns", "eos", ["--port", "x"], "40"),
    ("error long program", "r" * 70, ["--port"], "80"),
]


def record() -> list[Case]:
    """Record the cases of the command line."""
    case = Case(
        "http/cli/cli_parse_args",
        cli_parse_args,
        "argparse's parse_known_args with the parser of cli_argument_parser: values and "
        "their conversion (int, str2bool), abbreviations, unknown arguments, '--', errors "
        "(usage and message on stderr, status 2), help (stdout, status 0), and the layout "
        "of usage and help by terminal width and program name.",
    )
    for label, argv in _ARGUMENTS:
        case.call(label, "eos", argv, "80")
    for label, argv0, argv, columns in _LAYOUT:
        case.call(label, argv0, argv, columns)
    return [case]
