"""Golden cases of the request side of the HTTP layer: FastAPI reading and validating.

A small FastAPI application (``APP``) declares parameters of the shapes the routes of EOS
declare (``akkudoktoreos/server/eos.py`` and ``server/rest/*.py``: required and optional
query strings, a flag, bounded integers, a list query, a float, path parameters with the
``str`` and ``path`` convertors, a model body, a body of any value, a list of models with a
length limit, a body with a default factory, a dict body, and parameters of several
places) and registers the exception handlers of ``akkudoktoreos.server.rest.error``. Each
handler answers the values FastAPI gave it.

``answer`` sends one request as raw parts (method, target, header fields, body) and records
the answer: status, headers, body, and for a request that fails validation the errors of
the ``RequestValidationError`` as the log line of ``validation_handler`` shows them
(``repr`` of each error dict). The answer body of a validation failure is the fixed
problem document; the errors are where FastAPI's validation shows.

The application is called through ASGI with the scope uvicorn builds for the request
(``httptools.parse_url`` of the target, the path decoded with ``urllib.parse.unquote``
when it holds ``%``, the header names in lower case), not through ``TestClient``: httpx
normalizes a target (it encodes ``%`` that starts no escape and other bytes), so the
application would see another request than the one recorded.
"""

import asyncio
import urllib.parse
from collections.abc import MutableMapping
from typing import Annotated, Any, Optional

import httptools
from fastapi import Body, FastAPI, Header, Path, Query, Request
from fastapi.exceptions import RequestValidationError
from pydantic import BaseModel, ConfigDict, Field

from akkudoktoreos.server.rest import error as rest_error
from parity.case import Case


class Entry(BaseModel):
    """A body model with a bounded float and an optional field (extra fields ignored)."""

    start: str
    hours: float = Field(gt=0)
    note: Optional[str] = None


class StrictEntry(BaseModel):
    """A body model that refuses extra fields."""

    model_config = ConfigDict(extra="forbid")

    start: str
    hours: float = 1.0


class Sample(BaseModel):
    """An item of a list body."""

    key: str
    value: float


class Defaulted(BaseModel):
    """A body model whose every field has a default, for ``Body(default_factory=...)``."""

    hours: float = 1.0
    note: Optional[str] = None


_ERRORS: list[list[str]] = []


def _build_app() -> FastAPI:
    app = FastAPI()

    @app.get("/query/required")
    async def query_required(key: Annotated[str, Query()]) -> dict[str, Any]:
        return {"key": key}

    @app.get("/query/optional")
    async def query_optional(value: Annotated[Optional[str], Query()] = None) -> dict[str, Any]:
        return {"value": value}

    @app.get("/query/flag")
    def query_flag(tail: bool = Query(False)) -> dict[str, Any]:
        return {"tail": tail}

    @app.get("/query/bounded")
    def query_bounded(limit: int = Query(default=2000, ge=1, le=20000)) -> dict[str, Any]:
        return {"limit": limit}

    @app.get("/query/hour")
    def query_hour(hour: Annotated[Optional[int], Query(ge=0, le=23)] = None) -> dict[str, Any]:
        return {"hour": hour}

    @app.get("/query/keys")
    async def query_keys(keys: Annotated[list[str], Query()]) -> dict[str, Any]:
        return {"keys": keys}

    @app.get("/query/number")
    async def query_number(value: float) -> dict[str, Any]:
        return {"value": value}

    @app.get("/query/positive")
    async def query_positive(interval_seconds: Annotated[int, Query(gt=0)] = 900) -> dict[str, Any]:
        return {"interval_seconds": interval_seconds}

    @app.get("/query/unvalidated")
    def query_unvalidated(count: int = Query("none")) -> dict[str, Any]:
        return {"count": count}

    @app.get("/order/{number}")
    async def order(flag: bool = Query(False), number: int = Path()) -> dict[str, Any]:
        return {"flag": flag, "number": number}

    @app.get("/path/config/{path:path}")
    def path_config(path: str) -> dict[str, Any]:
        return {"path": path}

    @app.get("/path/{kind}/{name}")
    async def path_pair(kind: str, name: str) -> dict[str, Any]:
        return {"kind": kind, "name": name}

    @app.put("/body/model")
    async def body_model(body: Annotated[Entry, Body()]) -> dict[str, Any]:
        return {"body": body}

    @app.put("/body/strict")
    async def body_strict(body: Annotated[StrictEntry, Body()]) -> dict[str, Any]:
        return {"body": body}

    @app.put("/body/any")
    def body_any(value: Optional[Any] = Body(None)) -> dict[str, Any]:
        return {"value": value}

    @app.put("/body/list")
    async def body_list(values: list[Sample] = Body(max_length=3)) -> dict[str, Any]:
        return {"values": values}

    @app.post("/body/default")
    async def body_default(
        params: Defaulted = Body(default_factory=Defaulted),  # noqa: B008
    ) -> dict[str, Any]:
        return {"params": params}

    @app.put("/body/dict")
    async def body_dict(document: Annotated[dict[str, Any], Body()]) -> dict[str, Any]:
        return {"document": document}

    @app.put("/mixed/{ident}")
    def mixed(
        ident: str, body: Annotated[Entry, Body()], flag: bool = Query(False)
    ) -> dict[str, Any]:
        return {"ident": ident, "flag": flag, "body": body}

    @app.get("/header/scalar")
    async def header_scalar(x_token: Annotated[str, Header()]) -> dict[str, Any]:
        return {"x_token": x_token}

    @app.get("/header/list")
    async def header_list(x_tag: Annotated[Optional[list[str]], Header()] = None) -> dict[str, Any]:
        return {"x_tag": x_tag}

    @app.get("/header/alias")
    def header_alias(token: Annotated[str, Header(alias="X-Api-Key")]) -> dict[str, Any]:
        return {"token": token}

    @app.get("/header/mixed/{number}")
    async def header_mixed(
        x_count: Annotated[int, Header()], number: int, limit: Annotated[int, Query()]
    ) -> dict[str, Any]:
        return {"x_count": x_count, "number": number, "limit": limit}

    rest_error.register_problem_handlers(app)

    async def recording_validation_handler(request: Request, exc: Exception) -> Any:
        if isinstance(exc, RequestValidationError):
            _ERRORS.append([repr(item) for item in exc.errors()])
        return await rest_error.validation_handler(request, exc)

    app.add_exception_handler(RequestValidationError, recording_validation_handler)
    return app


APP = _build_app()


async def _call(
    app: Any, scope: MutableMapping[str, Any], body: bytes
) -> tuple[int, list[list[str]], bytes, Optional[str]]:
    messages = [{"type": "http.request", "body": body, "more_body": False}]
    status = 0
    headers: list[list[str]] = []
    chunks: list[bytes] = []

    async def receive() -> MutableMapping[str, Any]:
        if messages:
            return messages.pop(0)
        return {"type": "http.disconnect"}

    async def send(message: MutableMapping[str, Any]) -> None:
        nonlocal status
        if message["type"] == "http.response.start":
            status = message["status"]
            headers.extend(
                [name.decode("latin-1"), value.decode("latin-1")]
                for name, value in message.get("headers", [])
            )
        elif message["type"] == "http.response.body":
            chunks.append(message.get("body", b""))

    raised: Optional[str] = None
    try:
        await app(scope, receive, send)
    except Exception as error:  # noqa: BLE001 - ServerErrorMiddleware raises again
        raised = type(error).__name__
    return status, headers, b"".join(chunks), raised


def asgi_answer(
    app: Any, method: str, target: bytes, headers: list[list[bytes]], body: bytes
) -> tuple[int, list[list[str]], bytes, Optional[str]]:
    """Call an ASGI application with the scope uvicorn builds for one request.

    Args:
        app: The ASGI application.
        method: The method.
        target: The request target as sent (origin form).
        headers: The header fields as sent, names in any case.
        body: The body bytes.

    Returns:
        The status, the headers (names and values as text), the body, and the class name of
        the exception the application raised after answering (``ServerErrorMiddleware``
        raises an unexpected exception again), or ``None``.
    """
    parsed = httptools.parse_url(target)
    raw_path = parsed.path
    path = raw_path.decode("ascii")
    if "%" in path:
        path = urllib.parse.unquote(path)
    scope = {
        "type": "http",
        "asgi": {"version": "3.0", "spec_version": "2.3"},
        "http_version": "1.1",
        "server": ("127.0.0.1", 8503),
        "client": ("127.0.0.1", 50000),
        "scheme": "http",
        "root_path": "",
        "method": method,
        "path": path,
        "raw_path": raw_path,
        "query_string": parsed.query or b"",
        "headers": [(name.lower(), value) for name, value in headers],
        "state": {},
    }
    return asyncio.run(_call(app, scope, body))


def answer(method: str, target: bytes, headers: list[list[bytes]], body: bytes) -> dict[str, Any]:
    """Send one request to ``APP`` as uvicorn would and return the answer.

    Args:
        method: The method.
        target: The request target as sent (origin form).
        headers: The header fields as sent, names in any case.
        body: The body bytes.

    Returns:
        ``status``, ``headers`` (names and values as text), ``body`` and ``errors`` (the
        ``repr`` of each error of a ``RequestValidationError``, or ``None``).
    """
    _ERRORS.clear()
    status, answer_headers, answer_body, _raised = asgi_answer(APP, method, target, headers, body)
    return {
        "status": status,
        "headers": answer_headers,
        "body": answer_body,
        "errors": _ERRORS[0] if _ERRORS else None,
    }


_HOST = [b"host", b"localhost:8503"]
_JSON = [b"content-type", b"application/json"]


def _get(target: bytes) -> tuple[str, bytes, list[list[bytes]], bytes]:
    return ("GET", target, [_HOST], b"")


def _put(
    target: bytes, body: bytes, content_type: Optional[bytes] = b"application/json"
) -> tuple[str, bytes, list[list[bytes]], bytes]:
    headers = [_HOST]
    if content_type is not None:
        headers.append([b"content-type", content_type])
    headers.append([b"content-length", str(len(body)).encode("ascii")])
    return ("PUT", target, headers, body)


def _query_case() -> Case:
    case = Case(
        "http/requests/answer_query",
        answer,
        "Query parameters: required, optional, a flag, bounded and positive integers, an "
        "optional bounded hour, a list, a float; missing, blank, repeated (the last value "
        "of a scalar, all values of a list), '+' and percent escapes, invalid UTF-8 escapes "
        "(replaced), values pydantic parses from text (bool words, whitespace around an "
        "int, float notations), out of bounds, a default that is not validated.",
    )
    requests: list[tuple[str, bytes]] = [
        ("required present", b"/query/required?key=load0_emr"),
        ("required missing", b"/query/required"),
        ("required blank", b"/query/required?key="),
        ("required blank without equals", b"/query/required?key"),
        ("required repeated: the last", b"/query/required?key=a&key=b"),
        ("required plus and escapes", b"/query/required?key=a+b%20c%2Bd"),
        ("required invalid utf-8 escape", b"/query/required?key=%FF%C3%A4"),
        ("required escaped name", b"/query/required?k%65y=x"),
        ("required with fragment-like text", b"/query/required?key=a;b&x=1"),
        ("required semicolon is no separator", b"/query/required?x=1;key=2"),
        ("optional missing", b"/query/optional"),
        ("optional blank", b"/query/optional?value="),
        ("optional present", b"/query/optional?value=x"),
        ("flag missing", b"/query/flag"),
        ("flag true", b"/query/flag?tail=true"),
        ("flag yes", b"/query/flag?tail=yes"),
        ("flag on", b"/query/flag?tail=on"),
        ("flag 1", b"/query/flag?tail=1"),
        ("flag False", b"/query/flag?tail=False"),
        ("flag off", b"/query/flag?tail=off"),
        ("flag 2", b"/query/flag?tail=2"),
        ("flag blank", b"/query/flag?tail="),
        ("flag t", b"/query/flag?tail=t"),
        ("bounded missing", b"/query/bounded"),
        ("bounded present", b"/query/bounded?limit=5"),
        ("bounded with spaces", b"/query/bounded?limit=%205%20"),
        ("bounded zero", b"/query/bounded?limit=0"),
        ("bounded above", b"/query/bounded?limit=20001"),
        ("bounded float text", b"/query/bounded?limit=5.0"),
        ("bounded fraction", b"/query/bounded?limit=5.5"),
        ("bounded underscore", b"/query/bounded?limit=1_000"),
        ("bounded word", b"/query/bounded?limit=many"),
        ("bounded blank", b"/query/bounded?limit="),
        ("bounded plus sign", b"/query/bounded?limit=%2B7"),
        ("hour missing", b"/query/hour"),
        ("hour present", b"/query/hour?hour=23"),
        ("hour above", b"/query/hour?hour=24"),
        ("hour negative", b"/query/hour?hour=-1"),
        ("hour blank", b"/query/hour?hour="),
        ("keys one", b"/query/keys?keys=a"),
        ("keys several", b"/query/keys?keys=a&keys=b&keys="),
        ("keys missing", b"/query/keys"),
        ("keys other name", b"/query/keys?key=a"),
        ("number int", b"/query/number?value=1"),
        ("number exponent", b"/query/number?value=1e3"),
        ("number nan", b"/query/number?value=nan"),
        ("number inf", b"/query/number?value=-inf"),
        ("number word", b"/query/number?value=x"),
        ("number missing", b"/query/number"),
        ("number escaped plus", b"/query/number?value=1e%2B20"),
        ("number plus is a space", b"/query/number?value=1e+20"),
        ("positive default", b"/query/positive"),
        ("positive zero", b"/query/positive?interval_seconds=0"),
        ("positive big", b"/query/positive?interval_seconds=123456789012345678901234567890"),
        ("unvalidated default", b"/query/unvalidated"),
        ("unvalidated given", b"/query/unvalidated?count=none"),
    ]
    for label, target in requests:
        case.call(label, *_get(target))
    return case


def _path_case() -> Case:
    case = Case(
        "http/requests/answer_path",
        answer,
        "Path parameters: two str parameters (percent escapes decoded by the server, an "
        "escaped slash, non-ASCII), a path parameter of the path convertor (slashes, an "
        "empty value, a trailing slash), and the errors of a path parameter before those of a "
        "query parameter declared before it.",
    )
    requests: list[tuple[str, bytes]] = [
        ("pair", b"/path/battery/default"),
        ("pair escaped", b"/path/a%20b/c%2Fd"),
        ("pair non-ascii", b"/path/%C3%A4/%E2%98%80"),
        ("pair invalid utf-8", b"/path/%FF/x"),
        ("config path", b"/path/config/general/latitude"),
        ("config path trailing slash", b"/path/config/general/latitude/"),
        ("config path empty", b"/path/config/"),
        ("config path escaped", b"/path/config/a%2Fb%3Fc"),
        ("order errors of path and query", b"/order/x?flag=maybe"),
        ("order valid", b"/order/7?flag=on"),
    ]
    for label, target in requests:
        case.call(label, *_get(target))
    return case


def _body_case() -> Case:
    case = Case(
        "http/requests/answer_body",
        answer,
        "Bodies: a model (valid, missing fields, wrong types, out of bounds, extra fields "
        "ignored or refused), any value (null, numbers, strings, no body), a list with a "
        "length limit, a default factory with no body, a dict; content types (JSON with a "
        "charset, upper case, a vendor +json type, a type with two slashes, text/plain, "
        "none); bytes JSON reads (malformed JSON with its position, NaN, big numbers, "
        "duplicate keys, a UTF-8 BOM, UTF-16 with and without BOM, UTF-32, invalid UTF-8), "
        "and errors of several places together.",
    )
    entry = b'{"start":"2026-09-16T10:00:00+02:00","hours":2.5}'
    requests: list[tuple[str, tuple[str, bytes, list[list[bytes]], bytes]]] = [
        ("model valid", _put(b"/body/model", entry)),
        ("model with note", _put(b"/body/model", b'{"start":"x","hours":1,"note":"n"}')),
        ("model extra field ignored", _put(b"/body/model", b'{"start":"x","hours":1,"zz":1}')),
        ("model missing field", _put(b"/body/model", b'{"hours":1}')),
        ("model empty object", _put(b"/body/model", b"{}")),
        ("model wrong type", _put(b"/body/model", b'{"start":1,"hours":"many"}')),
        ("model out of bounds", _put(b"/body/model", b'{"start":"x","hours":0}')),
        ("model hours as text", _put(b"/body/model", b'{"start":"x","hours":"2.5"}')),
        ("model array", _put(b"/body/model", b"[1,2]")),
        ("model null", _put(b"/body/model", b"null")),
        ("model no body", _put(b"/body/model", b"")),
        ("model malformed", _put(b"/body/model", b'{"start": ')),
        ("model malformed later", _put(b"/body/model", b'{"start":"x",\n "hours": 1,}')),
        ("model trailing data", _put(b"/body/model", entry + b" x")),
        ("model text plain", _put(b"/body/model", entry, b"text/plain")),
        ("model no content type", _put(b"/body/model", entry, None)),
        ("model charset", _put(b"/body/model", entry, b"application/json; charset=utf-8")),
        ("model upper case type", _put(b"/body/model", entry, b"Application/JSON")),
        ("model vendor json", _put(b"/body/model", entry, b"application/vnd.eos+json")),
        ("model two slashes", _put(b"/body/model", entry, b"application/json/x")),
        ("model spaces in type", _put(b"/body/model", entry, b" application/json ;x=1")),
        ("model json-seq", _put(b"/body/model", entry, b"application/json-seq")),
        ("model text json", _put(b"/body/model", entry, b"text/json")),
        ("model utf-8 bom", _put(b"/body/model", b"\xef\xbb\xbf" + entry)),
        ("model utf-16 bom", _put(b"/body/model", entry.decode().encode("utf-16"))),
        ("model utf-16-le", _put(b"/body/model", entry.decode().encode("utf-16-le"))),
        ("model utf-16-be", _put(b"/body/model", entry.decode().encode("utf-16-be"))),
        ("model utf-32", _put(b"/body/model", entry.decode().encode("utf-32"))),
        ("model invalid utf-8", _put(b"/body/model", b'{"start":"\xff","hours":1}')),
        ("strict valid", _put(b"/body/strict", b'{"start":"x"}')),
        ("strict extra refused", _put(b"/body/strict", b'{"start":"x","zz":1,"yy":2}')),
        ("any null", _put(b"/body/any", b"null")),
        ("any number", _put(b"/body/any", b"5")),
        ("any big number", _put(b"/body/any", b"123456789012345678901234567890")),
        ("any float", _put(b"/body/any", b"1e400")),
        ("any nan", _put(b"/body/any", b"NaN")),
        ("any string", _put(b"/body/any", b'"\\u00e4\\ud83d\\ude00"')),
        ("any duplicate keys", _put(b"/body/any", b'{"a":1,"a":2}')),
        # Failures of json.loads that are no JSONDecodeError: FastAPI's 400.
        ("any int of too many digits", _put(b"/body/any", b"1" * 4301)),
        ("any nested too deep", _put(b"/body/any", b"[" * 10001 + b"]" * 10001)),
        ("model int of too many digits", _put(b"/body/model", b'{"hours":' + b"2" * 4301 + b"}")),
        ("any no body", _put(b"/body/any", b"")),
        ("any text plain", _put(b"/body/any", b"5", b"text/plain")),
        ("any no content type", _put(b"/body/any", b"6", None)),
        ("any form", _put(b"/body/any", b"value=5", b"application/x-www-form-urlencoded")),
        ("list valid", _put(b"/body/list", b'[{"key":"a","value":1}]')),
        (
            "list too long",
            _put(b"/body/list", b"[" + b",".join([b'{"key":"a","value":1}'] * 4) + b"]"),
        ),
        ("list item invalid", _put(b"/body/list", b'[{"key":"a"},{"value":"x"}]')),
        ("list not a list", _put(b"/body/list", b'{"key":"a","value":1}')),
        ("dict valid", _put(b"/body/dict", b'{"a":[1,{"b":null}]}')),
        ("dict not a dict", _put(b"/body/dict", b"[1]")),
        ("dict empty", _put(b"/body/dict", b"{}")),
        (
            "mixed errors of every place",
            _put(b"/mixed/x?flag=maybe", b'{"hours":-1}'),
        ),
        ("mixed valid", _put(b"/mixed/x%20y?flag=1", entry)),
    ]
    for label, request in requests:
        case.call(label, *request)
    method, target, headers, body = ("POST", b"/body/default", [_HOST], b"")
    case.call("default factory without body", method, target, headers, body)
    case.call(
        "default factory with body",
        "POST",
        b"/body/default",
        [_HOST, _JSON, [b"content-length", b"14"]],
        b'{"hours": 3.0}',
    )
    return case


def _header_case() -> Case:
    case = Case(
        "http/requests/answer_header",
        answer,
        "Header parameters: the name with '_' written '-' and matched in any case, a name "
        "sent with '_' not matched, a missing required header, repeated headers for a "
        "scalar and for a list, an explicit alias (not converted), and the order of the "
        "errors of path, query and header parameters.",
    )
    requests: list[tuple[str, list[list[bytes]]]] = [
        ("scalar", [[b"x-token", b"abc"]]),
        ("scalar in upper case", [[b"X-TOKEN", b"abc"]]),
        ("scalar empty", [[b"x-token", b""]]),
        ("scalar missing", []),
        ("scalar sent with underscore", [[b"x_token", b"abc"]]),
        ("scalar repeated", [[b"x-token", b"one"], [b"x-token", b"two"]]),
        ("scalar latin-1", [[b"x-token", b"caf\xe9"]]),
    ]
    for label, headers in requests:
        case.call(label, "GET", b"/header/scalar", [_HOST, *headers], b"")
    lists: list[tuple[str, list[list[bytes]]]] = [
        ("list repeated", [[b"x-tag", b"a"], [b"X-Tag", b"b"]]),
        ("list comma in one", [[b"x-tag", b"a, b"]]),
        ("list missing", []),
    ]
    for label, headers in lists:
        case.call(label, "GET", b"/header/list", [_HOST, *headers], b"")
    aliases: list[tuple[str, list[list[bytes]]]] = [
        ("alias", [[b"X-Api-Key", b"k1"]]),
        ("alias in lower case", [[b"x-api-key", b"k2"]]),
        ("alias missing", []),
        ("alias by the name", [[b"token", b"k3"]]),
    ]
    for label, headers in aliases:
        case.call(label, "GET", b"/header/alias", [_HOST, *headers], b"")
    case.call(
        "mixed errors in order",
        "GET",
        b"/header/mixed/x?limit=y",
        [_HOST, [b"x-count", b"z"]],
        b"",
    )
    case.call("mixed missing", "GET", b"/header/mixed/1", [_HOST], b"")
    case.call("mixed valid", "GET", b"/header/mixed/1?limit=2", [_HOST, [b"x-count", b" 3 "]], b"")
    return case


def record() -> list[Case]:
    """Record the cases of the request side of the HTTP layer."""
    return [_query_case(), _path_case(), _body_case(), _header_case()]
