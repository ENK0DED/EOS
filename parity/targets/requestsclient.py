"""Golden cases of outgoing HTTP as the providers and adapters of EOS use it.

The forecast providers and the adapters call ``requests.get``/``requests.post``
(requests 2.34.2 on urllib3 2.8.0 and ``http.client`` of CPython 3.13), and
``core/ems.py`` posts its notification with ``urllib.request``. The wrappers here call
them as the call sites do, against a scripted HTTP server started for the call on
``127.0.0.1`` (standard library sockets, an ephemeral port), and return everything a
caller reads: the request as the server saw it (request line, headers in order, body
bytes), the response attributes, the outcomes of ``text``, ``json()`` and
``raise_for_status()``, and every exception with its class, the classes it is an
instance of and its text.

No case reaches the network outside ``127.0.0.1``: a URL either names the scripted
server (``{port}`` in the URL), a port that refuses (``{closed}``), or fails before a
connection is opened (``prepare_request`` opens none).

What depends on the run is normalized in the results, the same way in the Rust replay:
the ephemeral ports (``PORT``, ``CLOSED``) and object addresses (``0xADDR``, in the
texts of connection errors of urllib3). A duration is never part of a result; a timeout
case compares the class and the text only, with a scripted delay far above the limit.

The scripted server answers the requests it reads, in the order it reads them, over all
connections: each answer is ``{"pieces": [[delay, bytes], ...], "close": bool}``: it
waits ``delay`` seconds before each piece, sends it, and closes the connection after the
answer if ``close`` (or when the answers run out). A request is read up to the end of
its headers, then its body by ``Content-Length`` or by chunks.
"""

from __future__ import annotations

import re
import socket
import threading
import time
import urllib.error
import urllib.request
from typing import Any, Optional

import requests

from parity.case import Case

# The classes whose ``isinstance`` the call sites test, or that a caller may catch.
CLASSES: list[tuple[str, type]] = [
    ("RequestException", requests.exceptions.RequestException),
    ("ConnectionError", requests.exceptions.ConnectionError),
    ("Timeout", requests.exceptions.Timeout),
    ("ConnectTimeout", requests.exceptions.ConnectTimeout),
    ("ReadTimeout", requests.exceptions.ReadTimeout),
    ("HTTPError", requests.exceptions.HTTPError),
    ("TooManyRedirects", requests.exceptions.TooManyRedirects),
    ("InvalidURL", requests.exceptions.InvalidURL),
    ("MissingSchema", requests.exceptions.MissingSchema),
    ("InvalidSchema", requests.exceptions.InvalidSchema),
    ("InvalidHeader", requests.exceptions.InvalidHeader),
    ("InvalidJSONError", requests.exceptions.InvalidJSONError),
    ("JSONDecodeError", requests.exceptions.JSONDecodeError),
    ("ChunkedEncodingError", requests.exceptions.ChunkedEncodingError),
    ("ContentDecodingError", requests.exceptions.ContentDecodingError),
    ("SSLError", requests.exceptions.SSLError),
    ("URLError", urllib.error.URLError),
    ("urllib.HTTPError", urllib.error.HTTPError),
    ("ValueError", ValueError),
    ("OSError", OSError),
    ("UnicodeError", UnicodeError),
    ("TimeoutError", TimeoutError),
    ("RuntimeError", RuntimeError),
    ("TypeError", TypeError),
]

_ADDRESS = re.compile(r"0x[0-9a-f]+")
_SERVER_WAIT = 10.0


class _Server:
    """The scripted HTTP server of one call (see the module docstring)."""

    def __init__(self, answers: list[dict[str, Any]]) -> None:
        self.answers = list(answers)
        self.seen: list[dict[str, Any]] = []
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(("127.0.0.1", 0))
        self.sock.listen(8)
        self.sock.settimeout(_SERVER_WAIT)
        self.port = self.sock.getsockname()[1]
        self.done = threading.Event()
        self.thread = threading.Thread(target=self._serve, daemon=True)
        self.thread.start()

    def _serve(self) -> None:
        connection = 0
        try:
            while self.answers:
                try:
                    conn, _ = self.sock.accept()
                except OSError:
                    return
                connection += 1
                with conn:
                    conn.settimeout(_SERVER_WAIT)
                    self._connection(conn, connection)
        finally:
            self.done.set()

    def _connection(self, conn: socket.socket, number: int) -> None:
        buffer = b""
        while self.answers:
            request, buffer = _read_request(conn, buffer)
            if request is None:
                return
            request["connection"] = number
            self.seen.append(request)
            answer = self.answers.pop(0)
            try:
                for delay, piece in answer["pieces"]:
                    if delay:
                        time.sleep(delay)
                    conn.sendall(piece)
            except OSError:
                return
            if answer.get("close", False):
                return

    def close(self) -> None:
        self.sock.close()
        self.done.wait(_SERVER_WAIT)


def _read_request(conn: socket.socket, buffer: bytes) -> tuple[Optional[dict[str, Any]], bytes]:
    """Read one request: the head up to the empty line, then its body."""
    try:
        while b"\r\n\r\n" not in buffer:
            data = conn.recv(65536)
            if not data:
                return None, buffer
            buffer += data
        head, _, buffer = buffer.partition(b"\r\n\r\n")
        lines = head.split(b"\r\n")
        length = 0
        chunked = False
        for line in lines[1:]:
            name, _, value = line.partition(b":")
            if name.strip().lower() == b"content-length":
                length = int(value.strip())
            if name.strip().lower() == b"transfer-encoding" and b"chunked" in value.lower():
                chunked = True
        if chunked:
            while b"0\r\n\r\n" not in buffer:
                data = conn.recv(65536)
                if not data:
                    break
                buffer += data
            body, _, buffer = buffer.partition(b"0\r\n\r\n")
            body += b"0\r\n\r\n"
        else:
            while len(buffer) < length:
                data = conn.recv(65536)
                if not data:
                    break
                buffer += data
            body, buffer = buffer[:length], buffer[length:]
    except OSError:
        return None, buffer
    return {"head": lines, "body": body}, buffer


def _closed_port() -> int:
    """A port of ``127.0.0.1`` that refuses connections (bound once, then closed)."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


class _Normalize:
    """Replace the ports of a call and object addresses in texts and bytes."""

    def __init__(self, port: int, closed: int) -> None:
        self.pairs = [(str(port), "PORT"), (str(closed), "CLOSED")]

    def text(self, value: Optional[str]) -> Optional[str]:
        if value is None:
            return None
        for number, name in self.pairs:
            value = value.replace(f"127.0.0.1:{number}", f"127.0.0.1:{name}")
            value = value.replace(f"port={number}", f"port={name}")
        return _ADDRESS.sub("0xADDR", value)

    def data(self, value: bytes) -> bytes:
        for number, name in self.pairs:
            value = value.replace(f"127.0.0.1:{number}".encode(), f"127.0.0.1:{name}".encode())
        return value

    def url(self, template: str, port: int, closed: int) -> str:
        return template.replace("{port}", str(port)).replace("{closed}", str(closed))


def _exception(error: BaseException, norm: _Normalize) -> dict[str, Any]:
    """Class, the classes of ``CLASSES`` it is an instance of, text, and its response."""
    response = getattr(error, "response", None)
    return {
        "class": type(error).__name__,
        "isinstance": [name for name, cls in CLASSES if isinstance(error, cls)],
        "message": norm.text(str(error)),
        "response_status": getattr(response, "status_code", None),
    }


def _attempt(norm: _Normalize, function: Any) -> dict[str, Any]:
    """``{"value": ...}`` of a call or ``{"raised": ...}`` of its exception."""
    try:
        return {"value": function()}
    except Exception as error:  # noqa: BLE001 - every exception is a result here
        return {"raised": _exception(error, norm)}


def _headers(headers: Any, norm: _Normalize) -> list[list[Any]]:
    return [
        [name, norm.text(value) if isinstance(value, str) else value]
        for name, value in headers.items()
    ]


def _response(response: requests.Response, norm: _Normalize) -> dict[str, Any]:
    """Everything the call sites read of a response."""
    request = response.request
    return {
        "status_code": response.status_code,
        "reason": response.reason,
        "ok": response.ok,
        "url": norm.text(response.url),
        "headers": _headers(response.headers, norm),
        "headers_repr": norm.text(repr(response.headers)),
        "encoding": response.encoding,
        "content": response.content,
        "text": _attempt(norm, lambda: response.text),
        "json": _attempt(norm, response.json),
        "raise_for_status": _attempt(norm, response.raise_for_status),
        "repr": repr(response),
        "history": [[item.status_code, norm.text(item.url)] for item in response.history],
        "request": {
            "method": request.method,
            "url": norm.text(request.url),
            "headers": _headers(request.headers, norm),
            "headers_repr": norm.text(repr(request.headers)),
            "body": request.body,
        },
    }


def prepare_request(method: str, url: str, options: dict[str, Any]) -> dict[str, Any]:
    """The request ``requests.<method>(url, **options)`` builds, without sending it.

    ``Session().prepare_request`` is the step of ``Session.request`` that builds the URL
    with the parameters, merges the headers with the defaults and writes the body.

    Returns:
        ``method``, ``url``, ``path_url`` (the target of the request line before urllib3
        encodes it), ``headers`` (in order) and ``body`` of the prepared request.
    """
    session = requests.Session()
    prepared = session.prepare_request(
        requests.Request(
            method=method.upper(),
            url=url,
            headers=options.get("headers"),
            data=options.get("data") or {},
            json=options.get("json"),
            params=options.get("params") or {},
        )
    )
    return {
        "method": prepared.method,
        "url": prepared.url,
        "path_url": prepared.path_url,
        "headers": [[name, value] for name, value in prepared.headers.items()],
        "body": prepared.body,
    }


def _options(options: dict[str, Any]) -> dict[str, Any]:
    """The keyword arguments of ``requests.request``: lists of the recording to tuples."""
    kwargs = dict(options)
    if isinstance(kwargs.get("timeout"), list):
        kwargs["timeout"] = tuple(kwargs["timeout"])
    if isinstance(kwargs.get("params"), list):
        kwargs["params"] = [tuple(item) for item in kwargs["params"]]
    if isinstance(kwargs.get("headers"), list):
        kwargs["headers"] = dict(kwargs["headers"])
    return kwargs


def exchange(
    answers: list[dict[str, Any]], method: str, url: str, options: dict[str, Any]
) -> dict[str, Any]:
    """``requests.request(method, url, **options)`` against the scripted server.

    Args:
        answers: The script of the server.
        method: The method, as the call site passes it (``requests.get`` is ``GET``).
        url: The URL with ``{port}`` for the server and ``{closed}`` for a refusing port.
        options: Keyword arguments of the call (``params``, ``headers``, ``json``,
            ``timeout`` as a number or ``[connect, read]``, ``allow_redirects``).

    Returns:
        ``seen``: each request as the server read it (``connection`` number, ``head``
        lines, ``body``); ``outcome``: the response (see ``_response``) or ``raised``.
    """
    server = _Server(answers)
    closed = _closed_port()
    norm = _Normalize(server.port, closed)
    try:
        try:
            response = requests.request(  # noqa: S113 - a timeout is one of the options
                method, norm.url(url, server.port, closed), **_options(options)
            )
            outcome: dict[str, Any] = {"response": _response(response, norm)}
        except Exception as error:  # noqa: BLE001 - every exception is a result here
            outcome = {"raised": _exception(error, norm)}
    finally:
        server.close()
    seen = [
        {
            "connection": item["connection"],
            "head": [norm.data(line) for line in item["head"]],
            "body": item["body"],
        }
        for item in server.seen
    ]
    return {"seen": seen, "outcome": outcome}


def hierarchy() -> dict[str, list[str]]:
    """For each class of ``CLASSES``: the classes of ``CLASSES`` it is a subclass of."""
    return {
        name: [other for other, base in CLASSES if issubclass(cls, base)] for name, cls in CLASSES
    }


def _answer(raw: bytes, close: bool = False, delay: float = 0.0) -> dict[str, Any]:
    return {"pieces": [[delay, raw]], "close": close}


def _ok(
    body: bytes = b"{}", content_type: Optional[str] = "application/json", extra: bytes = b""
) -> dict[str, Any]:
    head = b"HTTP/1.1 200 OK\r\n"
    if content_type is not None:
        head += b"Content-Type: " + content_type.encode("latin-1") + b"\r\n"
    head += b"Content-Length: %d\r\n" % len(body) + extra + b"\r\n"
    return _answer(head + body)


def _record_prepare() -> Case:
    case = Case(
        "requests/client/prepare_request",
        prepare_request,
        "The URL, headers and body requests builds: params (order, repeated keys, None "
        "dropped, lists, every character class, an existing query), the URL normalization "
        "of urllib3 (scheme and host case, dot segments, percent-encoding), the merge of "
        "the caller's headers into the defaults, the JSON body, and every refusal with "
        "its text (MissingSchema, InvalidURL, InvalidSchema, InvalidHeader, "
        "InvalidJSONError).",
    )
    base = "http://example.test/api"
    # Parameters.
    case.call("no params", "GET", base, {})
    case.call("params dict", "GET", base, {"params": {"b": "2", "a": "1"}})
    case.call(
        "params pairs, repeated keys",
        "GET",
        base,
        {"params": [("k", "1"), ("k", "2"), ("j", "x")]},
    )
    case.call("params None dropped", "GET", base, {"params": {"a": None, "b": "x", "c": None}})
    case.call("params list value", "GET", base, {"params": {"a": ["1", "2", None, "3"], "b": []}})
    case.call(
        "params numbers and bools",
        "GET",
        base,
        {"params": {"i": 7, "f": 0.1, "g": 1e-07, "h": 52.5, "t": True, "n": -3}},
    )
    every = "".join(chr(c) for c in range(32, 127))
    case.call("params every printable ASCII", "GET", base, {"params": {every: every}})
    case.call(
        "params controls and non-ASCII",
        "GET",
        base,
        {"params": {"z": "\t\n\x00\x7f", "u": "äöü€😀", "s": "a b+c/d?e#f&g=h%i"}},
    )
    case.call("params with existing query", "GET", base + "?x=1&y", {"params": {"a": "b"}})
    case.call("params with empty query", "GET", base + "?", {"params": {"a": "b"}})
    case.call("params with fragment", "GET", base + "?x=1#frag", {"params": {"a": "b"}})
    case.call("params string", "GET", base, {"params": "a=1&b=%zz c"})
    case.call("params empty dict", "GET", base + "?q=1", {"params": {}})
    case.call(
        "params as the providers pass them",
        "GET",
        "https://api.open-meteo.com/v1/forecast",
        {
            "params": {
                "latitude": 52.52,
                "longitude": 13.41,
                "hourly": "temperature_2m,relative_humidity_2m",
                "timezone": "Europe/Berlin",
                "forecast_days": 3,
                "models": "best_match",
            }
        },
    )
    # URL forms.
    for label, url in [
        ("upper case scheme and host", "HTTP://Example.TEST:8080/A/B"),
        ("leading whitespace", "  \t http://example.test/"),
        ("no path", "http://example.test"),
        ("dot segments", "http://example.test/a/./b/../c/./"),
        ("dot segments above root", "http://example.test/../../a"),
        ("percent escapes kept and upper-cased", "http://example.test/%7e%41%2f%2F?q=%7e%2b"),
        ("invalid percent escape", "http://example.test/a%zzb%2"),
        ("lone percent", "http://example.test/100%/x?y=5%"),
        ("unreserved escapes decoded", "http://example.test/%41%5A%30%2D%2E%5F%7E"),
        ("spaces and quotes in path", 'http://example.test/a b/"c"<d>{e}|f\\g^h`i'),
        ("non-ASCII path", "http://example.test/äöü/€"),
        ("brackets in query", "http://example.test/p?a[]=1&b=[2]"),
        ("user and password", "http://user:p%40ss@example.test/"),
        ("user with special characters", "http://us er:pa ss@example.test/"),
        ("empty port", "http://example.test:/x"),
        ("port zero padded", "http://example.test:0080/x"),
        ("port zero", "http://example.test:0/x"),
        ("default port", "http://example.test:80/"),
        ("ipv4 host", "http://127.0.0.1:8503/v1"),
        ("query only", "http://example.test?a=b"),
        ("fragment only", "http://example.test#top"),
        ("https", "https://example.test/x"),
        ("tab and newline in path", "http://example.test/a\tb\nc"),
        ("plus and ampersand in path", "http://example.test/a+b&c=d;e"),
        ("question mark in query", "http://example.test/p?a=?b"),
        ("hash in query value", "http://example.test/p?a=b%23c"),
    ]:
        case.call(label, "GET", url, {})
    # Refused URLs.
    for label, url in [
        ("empty url", ""),
        ("no scheme", "example.test/api"),
        ("no scheme with port", "example.test:8080/api"),
        ("other scheme", "ftp://example.test/"),
        ("other scheme with colon", "mailto:someone@example.test"),
        ("scheme only", "http://"),
        ("no host", "http:///path"),
        ("port out of range", "http://example.test:65536/"),
        ("port not a number", "http://example.test:80a/"),
        ("port too many digits", "http://example.test:000000080/"),
        ("host starting with a dot", "http://.example.test/"),
        ("host starting with a star", "http://*.example.test/"),
        ("host with space", "http://exa mple.test/"),
        ("host with control character", "http://exa\x01mple.test/"),
        ("host with percent", "http://exa%mple.test/"),
        ("host with percent escape", "http://exa%41mple.test/"),
        ("host with brackets", "http://[example.test]/"),
        ("only whitespace", "   "),
        ("relative path", "/v1/health"),
        ("httpx scheme", "httpx://example.test/"),
    ]:
        case.call(label, "GET", url, {})
    # Methods.
    case.call("post lower case", "post", base, {})
    case.call("put", "PUT", base, {})
    case.call("delete", "DELETE", base, {})
    case.call("head", "HEAD", base, {})
    # Headers.
    case.call(
        "headers merged into defaults", "GET", base, {"headers": {"Accept": "application/json"}}
    )
    case.call(
        "headers other spelling",
        "GET",
        base,
        {"headers": {"accept": "text/html", "user-agent": "EOS", "X-Extra": "1"}},
    )
    case.call(
        "header None removes a default",
        "GET",
        base,
        {"headers": {"Accept-Encoding": None, "Connection": None}},
    )
    case.call(
        "headers as the providers pass them",
        "GET",
        base,
        {
            "headers": {
                "Authorization": "Bearer abc.def",
                "Content-Type": "application/json",
                "Cache-Control": "no-cache",
                "Pragma": "no-cache",
            }
        },
    )
    for label, headers in [
        ("header value leading space", {"X": " a"}),
        ("header value newline", {"X": "a\nb"}),
        ("header value carriage return", {"X": "a\rb"}),
        ("header value trailing newline", {"X": "a\n"}),
        ("header name with colon", {"X:Y": "a"}),
        ("header name leading space", {" X": "a"}),
        ("header name newline", {"X\n": "a"}),
        ("header value empty", {"X": ""}),
        ("header value control characters", {"X": "a\x00\x7fb\tc"}),
        ("header name non-ASCII whitespace first", {" X": "a"}),
        ("header value non-ASCII whitespace first", {"X": " a"}),
    ]:
        case.call(label, "GET", base, {"headers": headers})
    # JSON bodies.
    case.call(
        "json body",
        "POST",
        base,
        {"json": {"state": "on", "attributes": {"a": 1, "b": [1.5, None, True]}}},
    )
    case.call("json body non-ASCII", "POST", base, {"json": {"name": "Wärme €", "emoji": "😀"}})
    case.call("json body list", "POST", base, {"json": [1, 2.0, "x"]})
    case.call("json body null is no body", "POST", base, {"json": None})
    case.call("json body empty dict", "POST", base, {"json": {}})
    case.call("json body with NaN", "POST", base, {"json": {"x": float("nan")}})
    case.call("json body with infinity", "POST", base, {"json": [float("-inf")]})
    case.call(
        "json body with content type of caller",
        "POST",
        base,
        {"json": {"a": 1}, "headers": {"content-type": "text/plain"}},
    )
    case.call("json body on GET", "GET", base, {"json": {"a": 1}})
    case.call("json body string", "POST", base, {"json": "text"})
    case.call("json body floats", "POST", base, {"json": [0.1, 1e-07, 1e16, -0.0, 123456789.125]})
    case.call("no body POST", "POST", base, {})
    case.call("no body DELETE", "DELETE", base, {})
    case.call("no body HEAD", "HEAD", base, {})
    return case


def record() -> list[Case]:
    """Record the cases."""
    cases = [_record_prepare()]
    case = Case(
        "requests/client/hierarchy",
        hierarchy,
        "The exception classes of requests and urllib and the built-in classes callers "
        "catch: for each, the classes it is a subclass of.",
    )
    case.call("classes")
    cases.append(case)
    return cases
