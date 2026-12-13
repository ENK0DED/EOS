r"""Golden cases of ``akkudoktoreos/server/rest/secrets.py``.

Values cross in the form of ``parity/pydantictimecodec.py``; an enum member
``["enum", "<class>", "<member>"]`` is one of the classes ``ENUMS`` below, an exception
``["exception", "<class>", "<argument>"]`` the class (``ValueError`` or ``KeyError``) called
with that one argument in an input and ``["exception", "<class>", "<str()>"]`` in a result
(``str(KeyError("x"))`` is ``"'x'"``), and ``["pow10", k, add, sign]`` is the int
``sign * (10**k + add)`` (built without its decimal text, which Python refuses beyond 4300
digits). A deep value is ``{"depth": n, "kinds": "dltf", "key": key, "leaf": value}``:
``n`` containers around the leaf, level ``i`` from the outside a dict ``{key: ...}``, a
list ``[...]``, a tuple ``(...,)`` or a frozenset ``frozenset({...})`` after the letter
``(first + kinds * n)[i]``, ``first`` a prefix of letters (none by default). With
``as_key`` the chain is the key of a dict ``{chain: as_key}``, and ``outer`` puts that many
dicts ``{"a": ...}`` around the whole. A result that holds such a chain comes back as
``{"kinds", "keys", "leaf"}`` (``_chain``): the letters of the containers from the outside
and the keys of the dicts, each as runs ``[[item, count], ...]`` (a key that is a tuple or
frozenset as ``{"chain": ...}``), and the encoded value inside the last container that
holds exactly one item.

``redact`` and ``strip_masked`` run as the sync REST handlers of the reference server call
them (``server/eos.py``): in a worker thread of anyio, below ``_run_sync_endpoint``, the
endpoint and, for ``redact``, ``_config_response``. Python's ``RecursionError`` depends on
the frames below the call; these are the server's (``_in_handler``).

``mask_value_each`` runs over all code points but the surrogates: for each one ``c`` it
computes bits of ``mask_value("dsn", ...)`` (see the wrapper) that show whether ``\s``,
each letter of ``password`` under ``re.IGNORECASE`` and the ``.`` of ``\\.`` match ``c``.
"""

import datetime
import enum
import functools
from typing import Any, Callable

import zoneinfo

import anyio
import anyio.to_thread
import numpy as np
import pendulum
from pendulum.tz.timezone import FixedTimezone
from pydantic_core import TzInfo
from pydantic_extra_types import pendulum_dt

from akkudoktoreos.server.rest import secrets as sec
from akkudoktoreos.utils import datetimeutil as dtu
from parity.case import Case
from parity.pydantictimecodec import decode, encode


class Kind(enum.Enum):
    """A plain enum: ``str(Kind.API_TOKEN)`` is ``Kind.API_TOKEN``, it has no ``lower``."""

    API_TOKEN = 1


class Name(enum.StrEnum):
    """A ``StrEnum``: its ``str`` is its value."""

    T = "api_token"
    D = "DSN"


class Mixed(str, enum.Enum):
    """A ``str`` mix-in: ``str()`` is ``Mixed.T``, ``lower()`` that of the value."""

    T = "token"
    P = "x_password"


class Code(enum.IntEnum):
    """An ``IntEnum``: its ``str`` is its int."""

    A = 5


class IntMixed(int, enum.Enum):
    """An ``int`` mix-in: ``str()`` is ``IntMixed.API_TOKEN`` (``Enum.__str__``)."""

    API_TOKEN = 1
    OTHER = 2


ENUMS: dict[str, type[enum.Enum]] = {
    "Kind": Kind,
    "Name": Name,
    "Mixed": Mixed,
    "Code": Code,
    "IntMixed": IntMixed,
}

KEYWORD = "password"


# --------------------------------------------------------------------------------------
# The compact forms
# --------------------------------------------------------------------------------------


def _decode(value: Any) -> Any:
    if isinstance(value, dict) and "depth" in value:
        return _deep(value)
    if isinstance(value, dict):
        return {key: _decode(item) for key, item in value.items()}
    if isinstance(value, list) and value:
        tag, *items = value
        if tag == "enum":
            return ENUMS[items[0]][items[1]]
        if tag == "exception":
            return {"ValueError": ValueError, "KeyError": KeyError}[items[0]](items[1])
        if tag == "pow10":
            return items[2] * (10 ** items[0] + items[1])
        if tag == "dict":
            return {_decode(key): _decode(item) for key, item in items}
        if tag == "list":
            return [_decode(item) for item in items]
        if tag == "tuple":
            return tuple(_decode(item) for item in items)
    return decode(value, {})


def _encode(value: Any) -> Any:
    if isinstance(value, enum.Enum):
        return ["enum", type(value).__name__, value.name]
    if isinstance(value, Exception):
        return ["exception", type(value).__name__, str(value)]
    if type(value) is dict:
        if all(type(key) is str for key in value):
            return {key: _encode(item) for key, item in value.items()}
        return ["dict", *([_encode(key), _encode(item)] for key, item in value.items())]
    if type(value) is list:
        return ["list", *(_encode(item) for item in value)]
    if type(value) is tuple:
        return ["tuple", *(_encode(item) for item in value)]
    return encode(value)


def _deep(spec: dict[str, Any]) -> Any:
    value = _decode(spec["leaf"])
    depth = int(spec["depth"])
    letters = spec.get("first", "") + spec["kinds"] * depth
    key = _decode(spec["key"])
    for level in reversed(range(depth)):
        letter = letters[level]
        if letter == "d":
            value = {key: value}
        elif letter == "l":
            value = [value]
        elif letter == "t":
            value = (value,)
        else:
            value = frozenset([value])
    if "as_key" in spec:
        value = {value: _decode(spec["as_key"])}
    for _ in range(int(spec.get("outer", 0))):
        value = {"a": value}
    return value


def _runs(runs: list[list[Any]], item: Any) -> None:
    if runs and runs[-1][0] == item:
        runs[-1][1] += 1
    else:
        runs.append([item, 1])


def _chain(value: Any) -> dict[str, Any]:
    kinds: list[list[Any]] = []
    keys: list[list[Any]] = []
    while isinstance(value, (dict, list, tuple, frozenset)) and len(value) == 1:
        if isinstance(value, dict):
            _runs(kinds, "d")
            key, value = next(iter(value.items()))
            chained = isinstance(key, (tuple, frozenset))
            _runs(keys, {"chain": _chain(key)} if chained else _encode(key))
        elif isinstance(value, list):
            _runs(kinds, "l")
            value = value[0]
        elif isinstance(value, tuple):
            _runs(kinds, "t")
            value = value[0]
        else:
            _runs(kinds, "f")
            (value,) = value
    return {"kinds": kinds, "keys": keys, "leaf": _encode(value)}


def _result(arg: Any, value: Any) -> Any:
    return _chain(value) if isinstance(arg, dict) and "depth" in arg else _encode(value)


def _in_handler(function: Callable[[Any], Any], obj: Any, helper: bool) -> Any:
    """``function(obj)`` as a sync REST handler of the reference server calls it.

    The thread, the frames and the C levels below the call are those of
    ``fastapi_config_put`` (``strip_masked``) or of ``_config_response`` below an endpoint
    (``redact``, with ``helper``): ``_bootstrap``, ``_bootstrap_inner``, anyio's
    ``WorkerThread.run`` (``context.run`` of a ``functools.partial`` with keywords),
    ``_run_sync_endpoint`` and the endpoint (``endpoint(**values)``).
    """
    outcome: dict[str, Any] = {}

    def config_response() -> None:
        try:
            outcome["result"] = function(obj)
        except Exception as error:
            outcome["error"] = error

    def endpoint(**values: Any) -> None:
        if helper:
            config_response()
            return
        try:
            outcome["result"] = function(obj)
        except Exception as error:
            outcome["error"] = error

    def run_sync_endpoint(**values: Any) -> None:
        endpoint(**values)

    anyio.run(anyio.to_thread.run_sync, functools.partial(run_sync_endpoint, value=None))
    if "error" in outcome:
        raise outcome["error"]
    return outcome["result"]


# --------------------------------------------------------------------------------------
# Wrappers
# --------------------------------------------------------------------------------------


def is_secret_key(name: str) -> bool:
    """``is_secret_key`` of a name."""
    return sec.is_secret_key(name)


def mask_value(key: str, value: Any) -> Any:
    """``mask_value`` of an encoded value, its result encoded."""
    return _encode(sec.mask_value(key, _decode(value)))


def _bits(c: str) -> int:
    word = 0
    if sec.mask_value("dsn", f"x{c}password=1") != f"x{c}password=1":
        word |= 1
    for k in range(len(KEYWORD)):
        text = "?" + KEYWORD[:k] + c + KEYWORD[k + 1 :] + "=1"
        if sec.mask_value("dsn", text) != text:
            word |= 2 << k
    if sec.mask_value("dsn", f"password='\\{c}' z") == "password=*** z":
        word |= 1 << 9
    return word


def mask_value_each(first: int, last: int) -> list[list[int]]:
    r"""Bits of ``mask_value("dsn", ...)`` for the code points ``first..=last``, as runs.

    Bit 0: ``x{c}password=1`` is masked (``c`` is ``\s`` before the keyword). Bit 1 + k:
    ``?password=1`` with letter ``k`` replaced by ``c`` is masked (``c`` matches the
    letter under ``re.IGNORECASE``). Bit 9: ``password='\{c}' z`` masks the quoted
    value whole (``.`` matches ``c``). The result is ``[[code, bits], ...]``: the code
    points where the bits change, starting with ``first``; surrogates are skipped.
    """
    runs: list[list[int]] = []
    for code in range(first, last + 1):
        if 0xD800 <= code <= 0xDFFF:
            continue
        word = _bits(chr(code))
        if not runs or runs[-1][1] != word:
            runs.append([code, word])
    return runs


def is_masked(key: str, value: Any) -> bool:
    """``is_masked`` of an encoded value."""
    return sec.is_masked(key, _decode(value))


def redact(obj: Any) -> Any:
    """``redact`` of an encoded or deep value."""
    return _result(obj, _in_handler(sec.redact, _decode(obj), helper=True))


def strip_masked(obj: Any) -> Any:
    """``strip_masked`` of an encoded or deep value."""
    return _result(obj, _in_handler(sec.strip_masked, _decode(obj), helper=False))


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------

FRAGMENTS = (
    "postgresql://", "mysql+pymysql://", "1http://", "redis://", "user", "us er", ":", "pw",
    "p:w", "@", "@@", "host", "/", "db", "?", "&", "#", "=", "password", "PASSWORD",
    "Password", "pwd", "PWD", "paſſword", "pasſword", "pass", "word", "passwd", " ", "  ",
    "\t", "\n", " ", "​", "\x1c", "\x85", "'", "''", "\\", "\\'", "\\\n", "x",
    "***", "*", "é", "ſ", "K", "a=b", "password=", "pwd =", "password = ", "?password=",
    "&pwd=", "'quoted'", "'it\\'s'", "=x",
)  # fmt: skip

DSNS = (
    "postgresql://user:secret@host:5432/db",
    "postgresql://user:@host/db",
    "postgresql://:secret@host/db",
    "postgresql://user:se:cr@et@host/db",
    "postgresql://user:secret@host/db?password=two&pwd=three#frag",
    "postgresql://user@host/db",
    "postgresql://user:secret",
    "postgresql://us/er:secret@host",
    "1postgresql://user:secret@host",
    "post_gres://user:secret@host",
    "Postgres+Psycopg.v-2://u:p@h",
    "host=db password=secret user=x",
    "host=db password = 'se cret' user=x",
    "host=db password='it\\'s' user=x",
    "host=db password='open user=x",
    "host=db password='a\\\nb' user=x",
    "password=first pwd=second",
    "xpassword=notakeyword",
    "PASSWORD=Upper Pwd=Mixed",
    "paſſword=long-s",
    "password= x",
    "password　=　x",
    "a\x1cpassword=x",
    "a​password=x",
    "password=",
    "password= ",
    "?password=",
    "?password=&pwd=x#y",
    "&PWD=x&password=y",
    "jdbc:mysql://host/db?user=x&password=s#t",
    "password=***",
    "postgresql://user:***@host",
    "postgresql://user:***x@host",
    "host=db password='***'",
    "?pwd=***&x=1",
    "password=x pwd=***",
    "?password=x&pwd=***",
    "",
    "***",
)


def _random_dsns(seed: int, count: int) -> list[str]:
    rng = np.random.default_rng(seed)
    return [
        "".join(FRAGMENTS[i] for i in rng.integers(0, len(FRAGMENTS), rng.integers(1, 12)))
        for _ in range(count)
    ]


# --------------------------------------------------------------------------------------
# Cases
# --------------------------------------------------------------------------------------


def _is_secret_key_case() -> Case:
    case = Case(
        "server/secrets/is_secret_key",
        is_secret_key,
        "Secret names, suffixes and near misses in every case, with Unicode lower-casing.",
    )
    names = [
        *sorted(sec._SECRET_NAMES), *(n.upper() for n in sorted(sec._SECRET_NAMES)),
        *("x" + s for s in sec._SECRET_SUFFIXES), *("X" + s.upper() for s in sec._SECRET_SUFFIXES),
        "", "tokens", "mytoken", "token_", "_token", "my_token", "my-token", "api-key",
        "Api_Key", "eosdash_sesskey", "x_sesskey", "access_token ", " token", "pass",
        "TOKEN", "my_toKen", "İ_token", "paſſword", "x_paſsword",
        "Σ_token", "dsn2", "DSN", "Dsn", "x_dsn", "secret_key", "x_secret",
    ]  # fmt: skip
    for name in dict.fromkeys(names):
        case.call(repr(name), name)
    return case


def _mask_value_case() -> Case:
    case = Case(
        "server/secrets/mask_value",
        mask_value,
        "Masks of every kind of value, of DSNs written by hand and of seeded DSNs.",
    )
    values: list[tuple[str, Any]] = [
        ("None", None), ("empty", ""), ("text", "x"), ("0", 0), ("False", False),
        ("0.0", 0.0), ("empty list", _encode([])), ("empty dict", {}),
        ("list", _encode([1])), ("str enum empty-like", ["enum", "Name", "T"]),
        ("tuple", _encode(("a",))),
    ]  # fmt: skip
    for key in ("token", "dsn", "DSN", "Dsn", "x_password"):
        for label, value in values:
            case.call(f"{key}, {label}", key, value)
    for dsn in DSNS:
        case.call(f"dsn {dsn!r}", "dsn", dsn)
        case.call(f"DSN {dsn!r}", "DSN", dsn)
    case.call("dsn, str enum", "dsn", ["enum", "Name", "D"])
    case.call("dsn, str mix-in", "dsn", ["enum", "Mixed", "T"])
    for i, dsn in enumerate(_random_dsns(81, 1500)):
        case.call(f"seeded {i}", "dsn", dsn)
    return case


def _mask_value_each_case() -> Case:
    case = Case(
        "server/secrets/mask_value_each",
        mask_value_each,
        "Every code point but the surrogates: whitespace, the letters of password under "
        "IGNORECASE and the dot of an escape.",
    )
    case.call("all code points", 0, 0x10FFFF)
    return case


def _is_masked_case() -> Case:
    case = Case(
        "server/secrets/is_masked",
        is_masked,
        "The mask itself, masked DSNs (each pattern) and the outputs of mask_value.",
    )
    for key in ("token", "dsn", "DSN"):
        for label, value in (
            ("mask", "***"), ("other", "x"), ("None", None), ("int", 3),
            ("mask in a list", _encode(["***"])), ("str enum", ["enum", "Name", "T"]),
        ):  # fmt: skip
            case.call(f"{key}, {label}", key, value)
    for dsn in DSNS:
        case.call(f"dsn {dsn!r}", "dsn", dsn)
        case.call(f"masked dsn {dsn!r}", "dsn", sec.mask_value("dsn", dsn))
        case.call(f"token {dsn!r}", "token", dsn)
    for i, dsn in enumerate(_random_dsns(82, 600)):
        case.call(f"seeded {i}", "dsn", dsn)
        case.call(f"seeded masked {i}", "dsn", sec.mask_value("dsn", dsn))
    return case


CONFIG = {
    "general": {"latitude": 52.5, "home_assistant_token": "abc", "Name": "x"},
    "elecprice": {"provider": "X", "provider_settings": {"api_key": "k", "ApiKey": "y"}},
    "database": {"dsn": "postgresql://u:pw@h/db?password=q", "DSN": "", "password": None},
    "devices": [{"device_id": "a", "access_token": "t"}, {"token": {"inner": "x"}}],
    "secret": ["a", {"password": "p"}],
    "x_secret": 0,
    "passwd": False,
    "server": {"eosdash_sesskey": "s", "sesskey": ["l"], "token": {}},
}


def _containers() -> list[tuple[str, Any]]:
    return [
        ("config", _encode(CONFIG)),
        ("empty dict", {}),
        ("empty list", _encode([])),
        ("leaf", "token"),
        ("None", None),
        ("int keys", _encode({1: {"token": "x"}, 1.5: "y", False: "z", None: "n"})),
        ("tuple values", _encode({"token": ("a",), "a": ("x", {"token": "s"})})),
        ("tuple key", _encode({("a_token",): "x"})),
        (
            "enum keys",
            [
                "dict",
                [["enum", "Name", "T"], "x"],
                [["enum", "Code", "A"], "y"],
                [["enum", "Mixed", "T"], "z"],
                [["enum", "Mixed", "P"], "w"],
            ],
        ),
        ("plain enum secret key", ["dict", [["enum", "Kind", "API_TOKEN"], "x"]]),
        ("plain enum secret key, empty", ["dict", [["enum", "Kind", "API_TOKEN"], ""]]),
        ("plain enum secret key, mask", ["dict", [["enum", "Kind", "API_TOKEN"], "***"]]),
        ("str enum dsn key", ["dict", [["enum", "Name", "D"], "postgresql://u:pw@h"]]),
        ("int mix-in secret key", ["dict", [["enum", "IntMixed", "API_TOKEN"], "test"]]),
        ("int mix-in secret key, mask", ["dict", [["enum", "IntMixed", "API_TOKEN"], "***"]]),
        ("int mix-in plain key", ["dict", [["enum", "IntMixed", "OTHER"], "test"]]),
        (
            "masked config",
            _encode(
                {
                    "token": "***",
                    "dsn": "postgresql://u:***@h",
                    "x": {"api_key": "***", "keep": "***"},
                    "dsn2": "***",
                    "list": [{"password": "***", "password2": "***"}],
                    "pwd": {"token": "***"},
                    "api_key": "",
                }
            ),
        ),  # fmt: skip
        ("dates", _encode({"token": None, "at": encode_date()})),
    ]


def encode_date() -> Any:
    """A date-time value: returned as it is."""
    import datetime

    return datetime.datetime(2026, 1, 2, 3, tzinfo=datetime.timezone.utc)


REDACT_FRAMES = 994
"""Python frames ``redact`` may use below ``_config_response`` of the server (of 1000)."""
STRIP_FRAMES = 995
"""Python frames ``strip_masked`` may use below an endpoint of the server."""
REPR_LEVELS = 9994
"""C levels of ``repr`` below an endpoint of the server (Python 3.13 allows 10000)."""
EXT_LEVELS = 100
"""Levels below ``REPR_LEVELS`` inside which the port refuses an extension object in a key."""
EXT_FRAMES = 50
"""Frames below the limit inside which the port refuses an extension object in a key."""


def _deep_inputs(frames: int) -> list[tuple[str, Any]]:
    out: list[tuple[str, Any]] = []
    for depth in (1, 2, 10, 100, 899, 900, 1000, 2000):
        for kinds in ("d", "l", "dl"):
            out.append((f"depth {depth}, {kinds}", {"depth": depth, "kinds": kinds, "key": "a",
                                                    "leaf": "x"}))  # fmt: skip
    out.append(("depth 900 of secrets", {"depth": 900, "kinds": "d", "key": "token", "leaf": "x"}))
    out.append(("depth 900 of secrets, masked",
                {"depth": 900, "kinds": "d", "key": "token", "leaf": "***"}))  # fmt: skip
    out.append(("depth 899 of secrets, empty dict leaf",
                {"depth": 899, "kinds": "d", "key": "token", "leaf": {}}))  # fmt: skip
    out.append(("depth 899, empty dict leaf", {"depth": 899, "kinds": "d", "key": "a", "leaf": {}}))
    # n containers: the innermost is called at frame n, what it holds at frame n + 1.
    bound = frames - 1
    for first, kinds in (("", "d"), ("", "l"), ("", "dl"), ("d", "l"), ("l", "d")):
        for depth in (bound, bound + 1, 100_000):
            out.append((f"{first + ' then ' if first else ''}{kinds} at frame bound, depth {depth}",
                        {"depth": depth, "first": first, "kinds": kinds, "key": "a",
                         "leaf": "x"}))  # fmt: skip
    for label, leaf in (("empty dict", {}), ("empty list", _encode([]))):
        for depth in (bound, bound + 1):
            out.append((f"{label} leaf at frame bound, depth {depth}",
                        {"depth": depth, "kinds": "d", "key": "a", "leaf": leaf}))  # fmt: skip
    # n dicts around a dict of one item: is_secret_key at frame n + 2, `extra` more
    # frames below it (a lambda of re.sub, a generator of is_masked, Enum.__str__).
    bottoms: tuple[tuple[str, Any, int], ...] = (
        ("plain key", {"k": 1}, 0),
        ("secret", {"token": "x"}, 0),
        ("mask", {"token": "***"}, 0),
        ("dsn", {"dsn": "a://u:p@h"}, 1),
        ("dsn without password", {"dsn": "a://h"}, 0 if frames == REDACT_FRAMES else 1),
        ("masked dsn", {"dsn": "?pwd=***"}, 1),
        ("plain enum secret key", ["dict", [["enum", "Kind", "API_TOKEN"], "x"]], 1),
        ("plain enum secret key, empty", ["dict", [["enum", "Kind", "API_TOKEN"], ""]], 1),
        ("str enum secret key", ["dict", [["enum", "Name", "T"], "x"]], 0),
        ("str mix-in key", ["dict", [["enum", "Mixed", "T"], "x"]], 1),
        ("int enum key", ["dict", [["enum", "Code", "A"], "x"]], 0),
        ("int mix-in key", ["dict", [["enum", "IntMixed", "OTHER"], "x"]], 1),
        ("tuple key of a plain enum", ["dict", [["tuple", ["enum", "Kind", "API_TOKEN"]], 1]], 1),
    )  # fmt: skip
    for label, bottom, extra in bottoms:
        for depth in (frames - 2 - extra, frames - 1 - extra):
            out.append((f"{label} at frame bound, depth {depth}",
                        {"depth": depth, "kinds": "d", "key": "a", "leaf": bottom}))  # fmt: skip
    # Leaves Python returns as they are, at any depth.
    for depth in (1, 3, 100_000):
        out.append((f"tuple leaf, depth {depth}", {"depth": depth, "kinds": "t", "key": "a",
                                                   "leaf": "leaf"}))  # fmt: skip
        for key in ("a", "token"):
            out.append((f"tuples under {key}, depth {depth}",
                        {"depth": depth + 1, "first": "d", "kinds": "t", "key": key,
                         "leaf": "leaf"}))  # fmt: skip
    out.append(
        (
            "frozensets under a, depth 50000",
            {"depth": 50_001, "first": "d", "kinds": "f", "key": "a", "leaf": "leaf"},
        )
    )
    # Keys: str(key) walks repr in C, one level per tuple, two per frozenset.
    keys: tuple[tuple[str, str, str, Any, int], ...] = (
        ("tuples", "", "t", "leaf", REPR_LEVELS),
        ("frozensets", "", "f", "leaf", REPR_LEVELS // 2),
        ("a frozenset of tuples", "f", "t", "leaf", REPR_LEVELS - 1),
        ("tuples of a pair", "", "t", _encode(("a", "b")), REPR_LEVELS - 1),
        ("tuples of an exception", "", "t", ["exception", "ValueError", "x"], REPR_LEVELS - 1),
        ("tuples of a plain enum", "", "t", ["enum", "Kind", "API_TOKEN"], REPR_LEVELS - 4),
        ("tuples of a str enum", "", "t", ["enum", "Name", "T"], REPR_LEVELS - 3),
        ("tuples of a str mix-in", "", "t", ["enum", "Mixed", "T"], REPR_LEVELS - 3),
        ("tuples of an int enum", "", "t", ["enum", "Code", "A"], REPR_LEVELS - 3),
        ("tuples of an int mix-in", "", "t", ["enum", "IntMixed", "OTHER"], REPR_LEVELS - 3),
    )  # fmt: skip
    for label, first, kinds, leaf, bound_depth in keys:
        last = bound_depth + (6 if "enum" in label else 2)
        for depth in range(bound_depth, last):
            out.append((f"key of {label}, depth {depth}",
                        {"depth": depth, "first": first, "kinds": kinds, "key": "a",
                         "leaf": leaf, "as_key": "x"}))  # fmt: skip
    for outer in (frames - 3, frames - 2):
        out.append((f"tuple key of a plain enum below {outer} dicts",
                    {"depth": 1, "kinds": "t", "key": "a", "leaf": ["enum", "Kind", "API_TOKEN"],
                     "as_key": "x", "outer": outer}))  # fmt: skip
    # Extension objects in keys, as deep as the port reads them: their str and repr run
    # levels and frames of their own, which it refuses to guess nearer the limits.
    for name, ext in _extensions():
        depth = REPR_LEVELS - EXT_LEVELS
        out.append((f"extension key {name}, tuples, depth {depth}",
                    {"depth": depth, "kinds": "t", "key": "a", "leaf": _encode(ext),
                     "as_key": "x"}))  # fmt: skip
        depth = frames - 2 - EXT_FRAMES
        out.append((f"extension key {name}, lists, depth {depth}",
                    {"depth": depth, "kinds": "l", "key": "a", "leaf": _encode({ext: 1})}))  # fmt: skip
    return out


def _extensions() -> list[tuple[str, Any]]:
    """One object of each class of date, time, duration and zone the codec writes."""
    epoch = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)
    moment = pendulum.instance(epoch)
    return [
        ("datetime", epoch),
        ("pendulum DateTime", moment),
        ("pydantic DateTime", pendulum_dt.DateTime(1970, 1, 1)),
        ("date", epoch.date()),
        ("pendulum Date", moment.date()),
        ("pydantic Date", pendulum_dt.Date(1970, 1, 1)),
        ("time", epoch.time()),
        ("pendulum Time", moment.time()),
        ("EOS Time", dtu.Time(1, 2)),
        ("timedelta", datetime.timedelta(days=1, microseconds=5)),
        ("pendulum Duration", pendulum.duration(days=1, hours=2)),
        ("pydantic Duration", pendulum_dt.Duration(days=1)),
        ("timezone.utc", datetime.timezone.utc),
        ("named timezone", datetime.timezone(ZERO, "x")),
        ("ZoneInfo", zoneinfo.ZoneInfo("Europe/Berlin")),
        ("pendulum Timezone", pendulum.timezone("Europe/Berlin")),
        ("FixedTimezone", FixedTimezone(3600)),
        ("TzInfo", TzInfo(0)),
    ]


def _keys() -> list[tuple[str, Any]]:
    """Keys that are no ``str``: ``str(key)`` and what it raises."""
    limit = ["pow10", 4300, -1, 1]
    return [
        ("exception key, secret", ["dict", [["exception", "ValueError", "token"], "test"]]),
        ("exception key", ["dict", [["exception", "ValueError", "x"], "test"]]),
        ("exception key, mask", ["dict", [["exception", "ValueError", "my_token"], "***"]]),
        ("int key of 4300 digits", ["dict", [limit, "test"]]),
        ("int key of 4301 digits", ["dict", [["pow10", 4300, 0, 1], "test"]]),
        ("negative int key of 4300 digits", ["dict", [["pow10", 4300, -1, -1], "test"]]),
        ("negative int key of 4301 digits", ["dict", [["pow10", 4300, 0, -1], "test"]]),
        ("big int key", ["dict", [["pow10", 20000, 7, 1], "test"]]),
        ("int key of 4301 digits after a secret", ["dict", ["token", "x"], [["pow10", 4300, 0, 1], 1]]),
        ("tuple key of a 4301-digit int", ["dict", [["tuple", "a", ["pow10", 4300, 0, 1]], 1]]),
        ("tuple key of a 4300-digit int", ["dict", [["tuple", limit], 1]]),
        ("tuple key of an exception", ["dict", [["tuple", ["exception", "ValueError", "token"]], 1]]),
        # str() of a KeyError is the repr of its argument, quotes included: never a secret.
        ("KeyError key", ["dict", [["exception", "KeyError", "x"], "test"]]),
        ("KeyError key of a secret name", ["dict", [["exception", "KeyError", "token"], "test"]]),
        ("KeyError key with a quote", ["dict", [["exception", "KeyError", "it's"], "test"]]),
        ("KeyError key with a backslash", ["dict", [["exception", "KeyError", "a\\b\n"], "test"]]),
        ("tuple key of a KeyError", ["dict", [["tuple", ["exception", "KeyError", "token"]], 1]]),
    ] + [
        # str() of a named zone is its name: the AttributeError names the class as CPython does.
        (f"named zone key {name!r}, {value!r}", _encode({datetime.timezone(ZERO, name): value}))
        for name in ("token", "dsn", "x")
        for value in ("test", "***", "", None)
    ]  # fmt: skip


ZERO = datetime.timedelta(0)


def _redact_case() -> Case:
    case = Case(
        "server/secrets/redact",
        redact,
        "redact of configurations, keys of every kind, containers under secret keys, and "
        "chains of dicts, lists, tuples and frozensets to the bounds of the server and beyond, "
        "keys whose str fails.",
    )
    for label, obj in _containers() + _keys() + _deep_inputs(REDACT_FRAMES):
        case.call(label, obj)
    return case


def _strip_masked_case() -> Case:
    case = Case(
        "server/secrets/strip_masked",
        strip_masked,
        "strip_masked of masked configurations, keys of every kind and deep chains.",
    )
    for label, obj in _containers() + _keys() + _deep_inputs(STRIP_FRAMES):
        case.call(label, obj)
    return case


def record() -> list[Case]:
    """Record the cases of ``server/rest/secrets.py``."""
    return [
        _is_secret_key_case(),
        _mask_value_case(),
        _mask_value_each_case(),
        _is_masked_case(),
        _redact_case(),
        _strip_masked_case(),
    ]
