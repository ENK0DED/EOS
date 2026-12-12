r"""Golden cases of ``akkudoktoreos/server/rest/secrets.py``.

Values cross in the form of ``parity/pydantictimecodec.py``; an enum member
``["enum", "<class>", "<member>"]`` is one of the classes ``ENUMS`` below. A deep value
is ``{"depth": n, "kinds": "dl", "key": key, "leaf": value}``: ``n`` containers around the
leaf, level ``i`` from the outside a dict ``{key: ...}`` or a list ``[...]`` after
``kinds[i % len(kinds)]``. A result that holds such a chain comes back as ``{"kinds",
"keys", "leaf"}`` (``_chain``): the kind of each container from the outside (``d`` or
``l``), the keys of the dicts and the encoded value inside the last container that holds
exactly one item.

``mask_value_each`` runs over all code points but the surrogates: for each one ``c`` it
computes bits of ``mask_value("dsn", ...)`` (see the wrapper) that show whether ``\s``,
each letter of ``password`` under ``re.IGNORECASE`` and the ``.`` of ``\\.`` match ``c``.
"""

import enum
from typing import Any

import numpy as np

from akkudoktoreos.server.rest import secrets as sec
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


ENUMS: dict[str, type[enum.Enum]] = {"Kind": Kind, "Name": Name, "Mixed": Mixed, "Code": Code}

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
    kinds = spec["kinds"]
    for level in reversed(range(int(spec["depth"]))):
        value = {spec["key"]: value} if kinds[level % len(kinds)] == "d" else [value]
    return value


def _chain(value: Any) -> dict[str, Any]:
    kinds, keys = [], []
    while isinstance(value, (dict, list)) and len(value) == 1:
        if isinstance(value, dict):
            kinds.append("d")
            key, value = next(iter(value.items()))
            keys.append(_encode(key))
        else:
            kinds.append("l")
            value = value[0]
    return {"kinds": "".join(kinds), "keys": keys, "leaf": _encode(value)}


def _result(arg: Any, value: Any) -> Any:
    return _chain(value) if isinstance(arg, dict) and "depth" in arg else _encode(value)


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
    return _result(obj, sec.redact(_decode(obj)))


def strip_masked(obj: Any) -> Any:
    """``strip_masked`` of an encoded or deep value."""
    return _result(obj, sec.strip_masked(_decode(obj)))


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


def _deep_inputs() -> list[tuple[str, Any]]:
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
    return out


def _redact_case() -> Case:
    case = Case(
        "server/secrets/redact",
        redact,
        "redact of configurations, keys of every kind, containers under secret keys, and "
        "chains of dicts and lists up to the bound of the port and beyond Python's.",
    )
    for label, obj in _containers() + _deep_inputs():
        case.call(label, obj)
    return case


def _strip_masked_case() -> Case:
    case = Case(
        "server/secrets/strip_masked",
        strip_masked,
        "strip_masked of masked configurations, keys of every kind and deep chains.",
    )
    for label, obj in _containers() + _deep_inputs():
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
