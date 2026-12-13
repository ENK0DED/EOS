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
server (``{port}`` in the URL), a port that refuses (``{closed}``), a port whose listen
queue is full so that a connect waits until its timeout (``{stuck}``), or fails before a
connection is opened (``prepare_request`` opens none).

What depends on the run is normalized in the results, the same way in the Rust replay:
the ephemeral ports (``PORT``, ``CLOSED``, ``STUCK``) and object addresses (``at 0xADDR``, in the
texts of connection errors of urllib3). A duration is never part of a result; a timeout
case compares the class and the text only, with a scripted delay far above the limit.

The scripted server answers the requests it reads, in the order it reads them, over all
connections: each answer is ``{"pieces": [[delay, bytes], ...], "close": bool}``: it
waits ``delay`` seconds before each piece, sends it, and closes the connection after the
answer if ``close`` (or when the answers run out). A request is read up to the end of
its headers, then its body by ``Content-Length`` or, without one, by chunks.
"""

from __future__ import annotations

import codecs
import encodings.aliases
import json
import pkgutil
import random
import re
import socket
import struct
import threading
import time
import urllib.error
import urllib.request
import zlib
from typing import Any, Optional

import requests
import requests.adapters
import requests.utils
from requests.structures import CaseInsensitiveDict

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

_ADDRESS = re.compile(r" at 0x[0-9a-f]+")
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
        self.active: Optional[socket.socket] = None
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
                self.active = conn
                with conn:
                    conn.settimeout(_SERVER_WAIT)
                    self._connection(conn, connection)
                self.active = None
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
        """Stop serving: wake an ``accept`` or ``recv`` that waits, then wait for the end."""
        for sock in [self.sock, self.active]:
            if sock is not None:
                try:
                    sock.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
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
        length: Optional[int] = None
        chunked = False
        for line in lines[1:]:
            name, _, value = line.partition(b":")
            if name.strip().lower() == b"content-length":
                length = int(value.strip())
            if name.strip().lower() == b"transfer-encoding" and b"chunked" in value.lower():
                chunked = True
        if chunked and length is None:
            while b"0\r\n\r\n" not in buffer:
                data = conn.recv(65536)
                if not data:
                    break
                buffer += data
            body, _, buffer = buffer.partition(b"0\r\n\r\n")
            body += b"0\r\n\r\n"
        else:
            length = length or 0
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


class _Stuck:
    """A port of ``127.0.0.1`` that takes no connection: its listen queue is full.

    Linux drops the SYN of a connect to a listening socket whose accept queue is full, so
    the connect waits until its timeout.
    """

    def __init__(self) -> None:
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.sock.bind(("127.0.0.1", 0))
        self.sock.listen(0)
        self.port = self.sock.getsockname()[1]
        self.fill: list[socket.socket] = []
        for _ in range(3):
            filler = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            filler.setblocking(False)
            try:
                filler.connect(("127.0.0.1", self.port))
            except BlockingIOError:
                pass
            self.fill.append(filler)
        time.sleep(0.1)

    def close(self) -> None:
        for sock in [*self.fill, self.sock]:
            sock.close()


class _Normalize:
    """Replace the ports of a call and object addresses in texts and bytes."""

    def __init__(self, port: int, closed: int, stuck: int = 0) -> None:
        self.pairs = [(str(port), "PORT"), (str(closed), "CLOSED")]
        if stuck:
            self.pairs.append((str(stuck), "STUCK"))

    def text(self, value: Optional[str]) -> Optional[str]:
        if value is None:
            return None
        for number, name in self.pairs:
            for host in ("127.0.0.1", "localhost"):
                value = value.replace(f"{host}:{number}", f"{host}:{name}")
            value = value.replace(f"port={number}", f"port={name}")
        return _ADDRESS.sub(" at 0xADDR", value)

    def data(self, value: bytes) -> bytes:
        for number, name in self.pairs:
            for host in ("127.0.0.1", "localhost"):
                value = value.replace(f"{host}:{number}".encode(), f"{host}:{name}".encode())
        return value

    def url(self, template: str, port: int, closed: int, stuck: int = 0) -> str:
        url = template.replace("{port}", str(port)).replace("{closed}", str(closed))
        return url.replace("{stuck}", str(stuck))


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
        answers: The script of the server; ``{port}`` and ``{closed}`` in its bytes stand for
            the ports.
        method: The method, as the call site passes it (``requests.get`` is ``GET``).
        url: The URL with ``{port}`` for the server, ``{closed}`` for a refusing port and
            ``{stuck}`` for one that takes no connection.
        options: Keyword arguments of the call (``params``, ``headers``, ``json``,
            ``timeout`` as a number or ``[connect, read]``, ``allow_redirects``).

    Returns:
        ``seen``: each request as the server read it (``connection`` number, ``head``
        lines, ``body``); ``outcome``: the response (see ``_response``) or ``raised``.
    """
    closed = _closed_port()
    stuck = _Stuck() if "{stuck}" in url else None
    stuck_port = stuck.port if stuck is not None else 0
    server = _Server(answers)
    server.answers = [_with_ports(answer, server.port, closed) for answer in answers]
    norm = _Normalize(server.port, closed, stuck_port)
    try:
        try:
            response = requests.request(  # noqa: S113 - a timeout is one of the options
                method, norm.url(url, server.port, closed, stuck_port), **_options(options)
            )
            outcome: dict[str, Any] = {"response": _response(response, norm)}
        except Exception as error:  # noqa: BLE001 - every exception is a result here
            outcome = {"raised": _exception(error, norm)}
    finally:
        server.close()
        if stuck is not None:
            stuck.close()
    seen = [
        {
            "connection": item["connection"],
            "head": [norm.data(line) for line in item["head"]],
            "body": item["body"],
        }
        for item in server.seen
    ]
    return {"seen": seen, "outcome": outcome}


def _with_ports(answer: dict[str, Any], port: int, closed: int) -> dict[str, Any]:
    """An answer with ``{port}`` and ``{closed}`` in its bytes replaced by the ports."""
    pieces = [
        [delay, piece.replace(b"{port}", b"%d" % port).replace(b"{closed}", b"%d" % closed)]
        for delay, piece in answer["pieces"]
    ]
    return {**answer, "pieces": pieces}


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


# --- Step 2: zlib, text and JSON, exchanges with the scripted server. ---------------------


def _digest(data: bytes) -> list[Any]:
    """``[length, crc32]`` of bytes: what a call of ``inflate`` records of an output."""
    return [len(data), zlib.crc32(data)]


def inflate(wbits: int, data: bytes, chunk: int, max_length: int) -> dict[str, Any]:
    """``zlib.decompressobj(wbits)`` fed as urllib3 feeds it.

    The data goes in pieces of ``chunk`` bytes (all at once for 0); each piece is passed
    with the ``unconsumed_tail`` of the call before, and a call is repeated with the tail
    while there is one (``max_length`` 0 is no limit). Then ``flush()``.

    Returns:
        ``calls``: per call ``[output length, output crc32, eof, tail length, unused_data
        length, unused_data crc32]``, or ``["error", text]`` (and no further call);
        ``flush``: ``[length, crc32]`` of what ``flush()`` returns; ``output``: ``[length,
        crc32]`` of all output before the flush.
    """
    obj = zlib.decompressobj(wbits)
    calls: list[list[Any]] = []
    output = b""
    pieces = [data] if chunk == 0 else [data[i : i + chunk] for i in range(0, len(data), chunk)]
    for piece in pieces:
        buf = obj.unconsumed_tail + piece
        while True:
            try:
                out = obj.decompress(buf, max_length)
            except zlib.error as error:
                calls.append(["error", str(error)])
                return {"calls": calls, "flush": None, "output": _digest(output)}
            output += out
            calls.append(
                [len(out), zlib.crc32(out), obj.eof, len(obj.unconsumed_tail)]
                + _digest(obj.unused_data)
            )
            if not obj.unconsumed_tail:
                break
            buf = obj.unconsumed_tail
    return {"calls": calls, "flush": _digest(obj.flush()), "output": _digest(output)}


def _gzip_member(
    payload: bytes,
    flags: int = 0,
    extra: bytes = b"",
    name: bytes = b"",
    comment: bytes = b"",
    mtime: int = 0,
    level: int = 6,
) -> bytes:
    """A gzip member with the optional fields of RFC 1952, written by hand."""
    header = b"\x1f\x8b\x08" + bytes([flags]) + struct.pack("<I", mtime) + b"\x00\x03"
    if flags & 4:
        header += struct.pack("<H", len(extra)) + extra
    if flags & 8:
        header += name + b"\x00"
    if flags & 16:
        header += comment + b"\x00"
    if flags & 2:
        header += struct.pack("<H", zlib.crc32(header) & 0xFFFF)
    deflater = zlib.compressobj(level, zlib.DEFLATED, -15)
    body = deflater.compress(payload) + deflater.flush()
    return header + body + struct.pack("<II", zlib.crc32(payload), len(payload) & 0xFFFFFFFF)


def _compress(payload: bytes, wbits: int, level: int = 6, strategy: int = 0, mem: int = 8) -> bytes:
    deflater = zlib.compressobj(level, zlib.DEFLATED, wbits, mem, strategy)
    return deflater.compress(payload) + deflater.flush()


def _payloads() -> dict[str, bytes]:
    rng = random.Random(20260131)  # noqa: S311 - fixed test data, no secret
    words = [b"forecast", b"pv", b"load", b"battery", b"price", b"hour", b"kW", b"0.25", b"{", b"}"]
    salad = b" ".join(rng.choice(words) for _ in range(4000))
    block = rng.randbytes(500)
    return {
        "empty": b"",
        "one byte": b"a",
        "short text": b"hello hello hello world",
        "json": b'{"pv_forecast": [0.0, 0.1, 0.25, 1.5], "unit": "kW", "ok": true}' * 20,
        "word salad 25 KiB": salad,
        "match 32 KiB back": block + b"\x00" * 31500 + block,
        "random 3 KiB": rng.randbytes(3000),
        "zeros 70 KiB": b"\x00" * 70000,
    }


def _record_inflate() -> Case:
    case = Case(
        "requests/client/inflate",
        inflate,
        "zlib 1.3.1 as urllib3 drives it: zlib, gzip and raw deflate streams of every block "
        "type, level and strategy, fed whole, in pieces and with an output limit; trailing "
        "data, gzip header fields, preset dictionaries, truncations and every single-byte "
        "corruption of short streams, with the error texts of zlib.",
    )
    payloads = _payloads()
    for name, payload in payloads.items():
        for wbits, wrap in [(15, "zlib"), (31, "gzip"), (-15, "raw")]:
            data = _compress(payload, wbits)
            case.call(f"{wrap} {name}", wbits, data, 0, 0)
    json_payload = payloads["json"]
    salad = payloads["word salad 25 KiB"]
    for level in (0, 1, 9):
        case.call(f"zlib level {level}", 15, _compress(json_payload, 15, level), 0, 0)
    for strategy, label in [
        (zlib.Z_FILTERED, "filtered"),
        (zlib.Z_HUFFMAN_ONLY, "huffman only"),
        (zlib.Z_RLE, "rle"),
        (zlib.Z_FIXED, "fixed codes"),
    ]:
        case.call(f"zlib strategy {label}", 15, _compress(json_payload, 15, 6, strategy), 0, 0)
    for window in (9, 12):
        case.call(f"zlib window {window}", 15, _compress(salad, window), 0, 0)
    case.call("zlib memlevel 1", 15, _compress(salad, 15, 6, 0, 1), 0, 0)
    # Pieces and output limits.
    stream = _compress(json_payload, 15)
    for chunk, max_length in [(1, 0), (7, 0), (100, 0), (0, 1), (0, 100), (13, 64), (0, 10240)]:
        case.call(f"zlib json chunk {chunk} max {max_length}", 15, stream, chunk, max_length)
    gz = _compress(salad, 31)
    for chunk, max_length in [(1000, 0), (0, 10240), (4096, 10240)]:
        case.call(f"gzip salad chunk {chunk} max {max_length}", 31, gz, chunk, max_length)
    case.call(
        "gzip header byte by byte",
        31,
        _gzip_member(b"abc", 2 | 4 | 8 | 16, b"xy", b"n", b"c"),
        1,
        0,
    )
    # Trailing data and members.
    case.call("zlib trailing bytes", 15, _compress(b"abc", 15) + b"garbage", 0, 0)
    case.call("raw trailing bytes", -15, _compress(b"abc", -15) + b"\x00\x01", 0, 0)
    case.call("gzip two members", 31, _compress(b"one", 31) + _compress(b"two", 31), 0, 0)
    case.call("gzip trailing zeros", 31, _compress(b"one", 31) + b"\x00" * 8, 0, 0)
    case.call("gzip trailing bytes in pieces", 31, _compress(b"one", 31) + b"xyz", 5, 0)
    # Gzip header fields.
    for label, member in [
        ("text flag and mtime", _gzip_member(b"abc", 1, mtime=1700000000)),
        ("extra field", _gzip_member(b"abc", 4, extra=b"AB\x02\x00xy")),
        ("name", _gzip_member(b"abc", 8, name=b"file.json")),
        ("comment", _gzip_member(b"abc", 16, comment=b"a comment")),
        ("header crc", _gzip_member(b"abc", 2)),
        ("every field", _gzip_member(b"abc", 1 | 2 | 4 | 8 | 16, b"xy", b"n", b"c")),
        ("reserved flag", _gzip_member(b"abc", 32)),
    ]:
        case.call(f"gzip {label}", 31, member, 0, 0)
    bad_hcrc = bytearray(_gzip_member(b"abc", 2))
    bad_hcrc[10] ^= 1
    case.call("gzip wrong header crc", 31, bytes(bad_hcrc), 0, 0)
    # Wrong wrappers.
    case.call("gzip read as zlib", 15, _compress(b"abc", 31), 0, 0)
    case.call("zlib read as gzip", 31, _compress(b"abc", 15), 0, 0)
    case.call("zlib read as raw", -15, _compress(b"abc", 15), 0, 0)
    case.call("raw read as zlib", 15, _compress(b"abc", -15), 0, 0)
    case.call("plain text read as zlib", 15, b"not compressed at all", 0, 0)
    case.call("plain text read as raw", -15, b"not compressed at all", 0, 0)
    case.call("plain text read as gzip", 31, b"not compressed at all", 0, 0)
    case.call("json read as raw", -15, b'{"a": 1}', 0, 0)
    # Preset dictionary.
    deflater = zlib.compressobj(6, zlib.DEFLATED, 15, 8, 0, b"dictionary")
    case.call(
        "zlib preset dictionary",
        15,
        deflater.compress(b"dictionary words") + deflater.flush(),
        0,
        0,
    )
    # Truncations.
    for wbits, wrap in [(15, "zlib"), (31, "gzip"), (-15, "raw")]:
        data = _compress(json_payload, wbits)
        for cut in (1, 2, 5, 10, len(data) // 2, len(data) - 4, len(data) - 1):
            case.call(f"{wrap} json cut at {cut}", wbits, data[:cut], 0, 0)
    # Hand-made blocks.
    for label, data in [
        ("stored block lengths wrong", b"\x01\x05\x00\x00\x00hello"),
        ("stored block", b"\x01\x05\x00\xfa\xffhello"),
        ("block type 3", b"\x07\x00"),
        ("empty fixed block", b"\x03\x00"),
        ("fixed block distance too far", b"\x63\x00\x02\x00"),
        ("dynamic block too many length symbols", b"\xfd\xff\xff\xff\xff"),
        ("dynamic block empty", b"\x05\x00\x00\x00\x00"),
        ("empty input", b""),
    ]:
        case.call(f"raw {label}", -15, data, 0, 0)
    # Every single-byte corruption of short streams.
    rng = random.Random(7)  # noqa: S311 - fixed test data, no secret
    for wbits, wrap, payload in [
        (15, "zlib", b"hello hello hello world"),
        (31, "gzip", b"hello hello hello world"),
        (-15, "raw", payloads["json"][:200]),
        (-15, "raw fixed", b"abcabcabcabc" * 3),
    ]:
        strategy = zlib.Z_FIXED if wrap == "raw fixed" else 0
        data = _compress(payload, wbits, 6, strategy)
        for position in range(len(data)):
            for flip in (0xFF, 1 << rng.randrange(8)):
                corrupt = bytearray(data)
                corrupt[position] ^= flip
                case.call(f"{wrap} byte {position} xor {flip:#04x}", wbits, bytes(corrupt), 0, 0)
    return case


def response_text(content: bytes, encoding: Optional[str]) -> dict[str, Any]:
    """``text`` and ``json()`` of a response with this content and ``encoding``."""
    response = requests.Response()
    response.status_code = 200
    response._content = content
    response.encoding = encoding
    norm = _Normalize(0, 0)
    return {
        "text": _attempt(norm, lambda: response.text),
        "json": _attempt(norm, response.json),
    }


def encoding_from_headers(content_type: Optional[str]) -> Optional[str]:
    """``requests.utils.get_encoding_from_headers`` of a ``Content-Type`` (none for None)."""
    headers: CaseInsensitiveDict[str] = CaseInsensitiveDict()
    if content_type is not None:
        headers["Content-Type"] = content_type
    return requests.utils.get_encoding_from_headers(headers)


def apparent_encoding(content: bytes) -> Optional[str]:
    """``Response.apparent_encoding`` (charset_normalizer) of the content."""
    response = requests.Response()
    response.status_code = 200
    response._content = content
    return response.apparent_encoding


def _record_text() -> list[Case]:
    text = Case(
        "requests/client/response_text",
        response_text,
        "Response.text and Response.json() for contents and encodings: codec names and "
        "aliases as the codec registry normalizes them, codecs that are not text codecs, "
        "unknown names, errors replaced, the JSON encodings guess_json_utf finds without "
        "an encoding, and the JSONDecodeError texts.",
    )
    sample = "Wärme € ✓ 😀".encode()
    for encoding in [
        "utf-8",
        "UTF-8",
        "utf8",
        "UTF8",
        "utf_8",
        "U8",
        "utf 8",
        " utf-8 ",
        "utf..8",
        "u-t-f-8",
        "utf-8-sig",
        "ISO-8859-1",
        "iso-8859-1",
        "latin-1",
        "latin1",
        "L1",
        "iso_8859_1",
        "ISO_8859-1:1987",
        "cp819",
        "ascii",
        "US-ASCII",
        "646",
        "cp1252",
        "windows-1252",
        "hex",
        "rot13",
        "base64",
        "zlib",
        "bogus",
        "",
        "ütf8",
        "utf-8\x00",
    ]:
        text.call(f"text sample as {encoding!r}", sample, encoding)
    text.call("text cp1252 high bytes", bytes(range(0x80, 0xA0)), "cp1252")
    text.call("text latin-1 every byte", bytes(range(256)), "latin-1")
    text.call("text ascii high bytes", b"a\x80b\xffc", "ascii")
    text.call("text invalid utf-8", b"a\xc3(b\xe2\x82\xf0\x9f\x98c\xed\xa0\x80d\xff", "utf-8")
    text.call("text utf-8-sig with BOM", b"\xef\xbb\xbf{}", "utf-8-sig")
    text.call("text utf-8 with BOM", b"\xef\xbb\xbf{}", "utf-8")
    text.call("text empty content", b"", "utf-8")
    text.call("text empty content no encoding", b"", None)
    text.call("text ascii no encoding", b'{"a": [1, 2.5, "x"]}', None)
    text.call("text ascii controls no encoding", b"line\r\nline\tx\n", None)
    for label, content in [
        ("json utf-8", b'{"a": 1, "b": "\xc3\xa4"}'),
        ("json utf-8 BOM", b'\xef\xbb\xbf{"a": 1}'),
        ("json utf-16 BOM", '{"a": 1}'.encode("utf-16")),
        ("json utf-16-le", '{"a": 1}'.encode("utf-16-le")),
        ("json utf-16-be", '{"a": 1}'.encode("utf-16-be")),
        ("json utf-32 BOM", '{"a": 1}'.encode("utf-32")),
        ("json utf-32-le", '{"a": 1}'.encode("utf-32-le")),
        ("json utf-32-be", '{"a": 1}'.encode("utf-32-be")),
        ("json utf-16-le odd length", '{"a": 1}'.encode("utf-16-le") + b"x"),
        ("json invalid utf-8 ascii rest", b'{"a": "\xff"}'),
        ("json short", b"[1]"),
        ("json three bytes", b"123"),
        ("json empty", b""),
        ("json whitespace", b"   "),
        ("json extra data", b'{"a": 1} x'),
        ("json bad", b'{"a": }'),
        ("json html", b"<html>Bad Gateway</html>"),
        ("json nan and infinity", b"[NaN, Infinity, -Infinity]"),
        ("json nested", b'{"a": {"b": [1, {"c": null}]}, "d": false}'),
        ("json escapes", b'["\\u00e4\\n\\t\\"", "\\ud83d\\ude00"]'),
        ("json duplicate keys", b'{"a": 1, "a": 2}'),
        ("json multi-line error", b'{\n  "a": 1,\n  "b": \n}'),
    ]:
        text.call(label, content, None)
    text.call("json with encoding utf-8", b'{"a": "\xc3\xa4"}', "utf-8")
    text.call("json with encoding latin-1", b'{"a": "\xc3\xa4"}', "ISO-8859-1")
    text.call("json with empty encoding", b'{"a": 1}', "")
    text.call("json bad with encoding", b"not json", "utf-8")
    headers = Case(
        "requests/client/encoding_from_headers",
        encoding_from_headers,
        "The encoding requests takes from the Content-Type header: charset parameters "
        "(quotes, case, spaces, repeated, bare), text types, JSON types.",
    )
    for content_type in [
        None,
        "",
        "application/json",
        "application/json; charset=utf-8",
        "application/json;charset=UTF-8",
        "text/html",
        'text/plain; charset="latin-1"',
        "text/plain; charset='cp1252'",
        "text/plain; CHARSET=utf-8",
        "text/plain; charset",
        "text/plain; charset=",
        "text/plain; charset=utf-8; charset=ascii",
        "text/csv;format=x",
        "application/vnd.api+json",
        "application/geo+json",
        "Application/JSON",
        "TEXT/HTML",
        "image/png",
        "application/xml; charset = utf-8 ",
        " text/plain ",
        "application/x-www-form-urlencoded",
        "application/json;;; ;",
        'multipart/form-data; boundary="a;b"',
        "contexts/thing",
        "charset=utf-8",
    ]:
        headers.call(f"content type {content_type!r}", content_type)
    apparent = Case(
        "requests/client/apparent_encoding",
        apparent_encoding,
        "Response.apparent_encoding (charset_normalizer 3.5.1) of contents the port "
        "answers: printable ASCII with tabs and line ends.",
    )
    for label, content in [
        ("json", b'{"a": [1, 2.5, "x"]}'),
        ("text with line ends", b"line one\r\nline two\n\tthree"),
        ("one letter", b"a"),
        ("csv", b"time,value\n2026-01-01T00:00:00Z,0.25\n"),
        ("html", b"<html><body>Bad Gateway</body></html>"),
    ]:
        apparent.call(label, content)
    return [text, headers, apparent]


def codec_lookup(name: str) -> Optional[dict[str, Any]]:
    """``codecs.lookup(name)``: the codec's name and whether it is a text encoding.

    Returns:
        ``{"name", "text"}``, or None for a ``LookupError``.
    """
    try:
        info = codecs.lookup(name)
    except LookupError:
        return None
    return {"name": info.name, "text": info._is_text_encoding}


def _record_codec_lookup() -> Case:
    case = Case(
        "requests/client/codec_lookup",
        codec_lookup,
        "The codec registry as str(content, encoding) consults it: every alias and module "
        "of encodings, in other spellings, and names that normalize to none.",
    )
    for name in sorted(encodings.aliases.aliases):
        case.call(f"alias {name}", name)
    for name in sorted({module.name for module in pkgutil.iter_modules(encodings.__path__)}):
        case.call(f"module {name}", name)
    for name in [
        "UTF-8",
        "Utf 8",
        "utf--8",
        "utf_8_",
        "_utf8",
        "utf.8",
        "utf8.",
        "latin-1 ",
        "ISO 8859-1",
        "iso8859-1",
        "cp-1252",
        "WINDOWS_1252",
        "Shift-JIS",
        "x-mac-roman",
        "ascii.",
        "a.s.c.i.i",
        "aliases",
        "encodings",
        "",
        " ",
        "-",
        "...",
        "ütf8",
        "utf8ü",
        "\u0130",
        "utf\u200b8",
        "mbcs",
        "oem",
        "tactis",
        "rot-13",
        "unicode-escape",
        "UNICODE_ESCAPE",
        "punycode",
    ]:
        case.call(f"variant {name!r}", name)
    return case


def _status(code: int, reason: str = "OK") -> bytes:
    return f"HTTP/1.1 {code} {reason}\r\n".encode("latin-1")


def _reply(
    code: int = 200,
    reason: str = "OK",
    headers: Optional[list[tuple[str, str]]] = None,
    body: bytes = b"",
    length: bool = True,
    close: bool = False,
) -> dict[str, Any]:
    """An answer with a status line, headers (latin-1) and a body with its length."""
    raw = _status(code, reason)
    for name, value in headers or []:
        raw += f"{name}: {value}\r\n".encode("latin-1")
    if length:
        raw += b"Content-Length: %d\r\n" % len(body)
    return _answer(raw + b"\r\n" + body, close=close)


def _chunked(body: bytes, size: int, headers: bytes = b"", trailer: bytes = b"") -> bytes:
    raw = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n" + headers
    raw += b"Transfer-Encoding: chunked\r\n\r\n"
    for i in range(0, len(body), size):
        piece = body[i : i + size]
        raw += b"%x\r\n" % len(piece) + piece + b"\r\n"
    return raw + b"0\r\n" + trailer + b"\r\n"


def _record_responses() -> Case:
    case = Case(
        "requests/client/exchange_responses",
        exchange,
        "Responses as requests hands them over: the request on the wire, status lines and "
        "reasons, header parsing (duplicates, folding, case, the email parser's stops), "
        "framing by length, chunks and close, HEAD, 204 and 304, keep-alive reuse, and "
        "text, json() and raise_for_status() of each.",
    )
    url = "http://127.0.0.1:{port}/api"
    case.call(
        "200 json",
        [_reply(headers=[("Content-Type", "application/json")], body=b'{"a": 1}')],
        "GET",
        url,
        {},
    )
    for code, reason in [
        (201, "Created"),
        (204, "No Content"),
        (301, "Moved Permanently"),
        (304, "Not Modified"),
        (399, "Odd"),
        (400, "Bad Request"),
        (401, "Unauthorized"),
        (404, "Not Found"),
        (418, "I'm a teapot"),
        (429, "Too Many Requests"),
        (499, "Client Closed"),
        (500, "Internal Server Error"),
        (502, "Bad Gateway"),
        (503, "Service Unavailable"),
        (599, "Network Timeout"),
        (600, "Beyond"),
        (999, "Last"),
        (100 + 99, "Early"),
    ]:
        case.call(
            f"status {code}",
            [_reply(code, reason, [("Content-Type", "application/json")], b'{"error": "x"}')],
            "GET",
            url,
            {},
        )
    # ``adapter/nodered.py`` reads ``json()`` and ``text`` of every error answer.
    detail = '{"detail":"Ung\u00fcltiger Wert f\u00fcr Ger\u00e4t"}'.encode()
    for label, headers in [
        ("400 problem+json German detail", [("Content-Type", "application/problem+json")]),
        ("400 no content type German detail", []),
    ]:
        case.call(
            label,
            [_reply(400, "Bad Request", headers, detail)],
            "POST",
            "http://127.0.0.1:{port}/eos/control_dispatch",
            {"json": {"pv": 1.5}, "timeout": 5},
        )
    for label, line in [
        ("reason empty", b"HTTP/1.1 404 \r\n"),
        ("reason missing", b"HTTP/1.1 404\r\n"),
        ("reason with spaces", b"HTTP/1.1 500  Internal   Error  \r\n"),
        ("reason latin-1", b"HTTP/1.1 500 Fehler \xe4\xf6\xfc\r\n"),
        ("reason utf-8 bytes", b"HTTP/1.1 500 Fehler \xc3\xa4\r\n"),
        ("status with leading zero", b"HTTP/1.1 0200 OK\r\n"),
        ("status with plus", b"HTTP/1.1 +200 OK\r\n"),
        ("status with underscore", b"HTTP/1.1 2_00 OK\r\n"),
        ("tab separated", b"HTTP/1.1\t200\tOK\r\n"),
        ("HTTP/1.0", b"HTTP/1.0 200 OK\r\n"),
        ("HTTP/1.9", b"HTTP/1.9 200 OK\r\n"),
        ("bare LF", b"HTTP/1.1 200 OK\n"),
    ]:
        raw = line + b"Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{}"
        if line.endswith(b"\n") and not line.endswith(b"\r\n"):
            raw = line + b"Content-Type: application/json\nContent-Length: 2\n\n{}"
        case.call(label, [_answer(raw, close=label == "HTTP/1.0")], "GET", url, {})
    case.call(
        "100 continue first",
        [
            _answer(
                b"HTTP/1.1 100 Continue\r\nX: y\r\n\r\n"
                + _status(200)
                + b"Content-Length: 2\r\n\r\n{}"
            )
        ],
        "GET",
        url,
        {},
    )
    # Headers.
    for label, head in [
        ("duplicate headers merged", b"X-A: 1\r\nx-a: 2\r\nX-A: 3\r\n"),
        ("header folding", b"X-Fold: one\r\n two\r\n\tthree\r\n"),
        ("header folding after spaces", b"X-Fold: one  \r\n two\r\n"),
        ("header empty value", b"X-Empty:\r\nX-Space:   \r\n"),
        ("header value spaces", b"X-S:   a  b   \r\n"),
        ("header value latin-1", b"X-L: \xe4\xf6\xfc\r\n"),
        ("header name case kept", b"x-LoWeR: v\r\n"),
        ("header without colon stops the parse", b"X-1: a\r\nnot a header\r\nX-2: b\r\n"),
        ("header with space before colon", b"X-Sp : v\r\n"),
        ("header starting with From", b"From nobody\r\nX-After: v\r\n"),
        ("header value with colon", b"X-C: a: b: c\r\n"),
        ("header bare CR line end", b"X-CR: a\rX-Next: b\r\n"),
        ("many headers", b"".join(b"X-%d: %d\r\n" % (i, i) for i in range(97))),
        ("set cookie without redirect", b"Set-Cookie: a=1; Path=/\r\n"),
        ("location without redirect status", b"Location: /elsewhere\r\n"),
    ]:
        raw = _status(200) + head + b"Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{}"
        case.call(label, [_answer(raw)], "GET", url, {})
    # Content types and encodings on real responses.
    for label, content_type, body in [
        ("text/plain ascii", "text/plain", b"plain text"),
        ("text/plain latin-1 body", "text/plain", "Wärme".encode("latin-1")),
        ("text/html utf-8 charset", "text/html; charset=utf-8", "Wärme".encode()),
        ("json with charset", "application/json; charset=utf-8", '{"a": "ä"}'.encode()),
        ("json latin-1 charset", "application/json; charset=ISO-8859-1", '{"a": "ä"}'.encode()),
        ("no content type ascii", None, b'{"a": 1}'),
        ("json utf-16", "application/json", '{"a": 1}'.encode("utf-16")),
        ("octet stream ascii", "application/octet-stream", b"[1, 2]"),
        ("html error page", "text/html", b"<html>Bad Gateway</html>"),
    ]:
        headers = [] if content_type is None else [("Content-Type", content_type)]
        case.call(label, [_reply(200, "OK", headers, body)], "GET", url, {})
    case.call(
        "json error body 500",
        [
            _reply(
                500,
                "Internal Server Error",
                [("Content-Type", "application/json")],
                b'{"detail": "x"}',
            )
        ],
        "GET",
        url,
        {},
    )
    # Framing.
    body = b'{"values": [' + b", ".join(b"%d" % i for i in range(600)) + b"]}"
    case.call("chunked", [_answer(_chunked(body, 1000))], "GET", url, {})
    case.call("chunked small pieces", [_answer(_chunked(b'{"a": [1, 2, 3]}', 3))], "GET", url, {})
    case.call(
        "chunked with extensions and trailer",
        [
            _answer(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4;ext=1\r\n[1, \r\n2 ; x\r\n2]\r\n0\r\nX-Trailer: t\r\n\r\n"
            )
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "chunked upper case hex",
        [
            _answer(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nA\r\n0123456789\r\n0\r\n\r\n"
            )
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "chunked and length",
        [
            _answer(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 99\r\n\r\n2\r\n{}\r\n0\r\n\r\n"
            )
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "transfer encoding gzip, chunked",
        [_answer(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: x, chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n")],
        "GET",
        url,
        {},
    )
    case.call(
        "no length, close",
        [_answer(_status(200) + b"Content-Type: application/json\r\n\r\n" + body, close=True)],
        "GET",
        url,
        {},
    )
    case.call(
        "no length, close, pieces",
        [
            {
                "pieces": [[0.0, _status(200) + b"\r\n["], [0.05, b"1, "], [0.05, b"2]"]],
                "close": True,
            }
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "length zero",
        [_reply(200, "OK", [("Content-Type", "application/json")], b"")],
        "GET",
        url,
        {},
    )
    case.call(
        "length repeated same",
        [_answer(_status(200) + b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}")],
        "GET",
        url,
        {},
    )
    case.call(
        "length list same",
        [_answer(_status(200) + b"Content-Length: 2, 2\r\n\r\n{}")],
        "GET",
        url,
        {},
    )
    case.call(
        "length with spaces and plus",
        [_answer(_status(200) + b"Content-Length:  +2 \r\n\r\n{}")],
        "GET",
        url,
        {},
    )
    case.call(
        "length shorter than body kept for next",
        [_answer(_status(200) + b"Content-Length: 1\r\n\r\n{}", close=True)],
        "GET",
        url,
        {},
    )
    case.call(
        "body in pieces",
        [
            {
                "pieces": [
                    [0.0, _status(200) + b"Content-Length: 6\r\n\r\n[1"],
                    [0.05, b", 2"],
                    [0.05, b"]"],
                ],
                "close": False,
            }
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "HEAD with length",
        [_answer(_status(200) + b"Content-Length: 100\r\n\r\n")],
        "HEAD",
        url,
        {},
    )
    case.call(
        "HEAD chunked",
        [_answer(_status(200) + b"Transfer-Encoding: chunked\r\n\r\n")],
        "HEAD",
        url,
        {},
    )
    case.call(
        "204 with length",
        [_answer(_status(204, "No Content") + b"Content-Length: 5\r\n\r\n")],
        "GET",
        url,
        {},
    )
    case.call(
        "304 without length", [_answer(_status(304, "Not Modified") + b"\r\n")], "GET", url, {}
    )
    case.call(
        "connection close header",
        [_reply(headers=[("Connection", "close")], body=b"{}")],
        "GET",
        url,
        {},
    )
    case.call(
        "HTTP/1.0 keep-alive",
        [_answer(b"HTTP/1.0 200 OK\r\nConnection: keep-alive\r\nContent-Length: 2\r\n\r\n{}")],
        "GET",
        url,
        {},
    )
    # The request on the wire.
    case.call(
        "POST json",
        [_reply(201, "Created", [("Content-Type", "application/json")], b"{}")],
        "POST",
        url,
        {"json": {"a": [1, 2.5, "ä"]}},
    )
    case.call("POST no body", [_reply(body=b"{}")], "POST", url, {})
    case.call("DELETE", [_reply(body=b"{}")], "DELETE", url, {})
    case.call("PUT json", [_reply(body=b"{}")], "PUT", url, {"json": [1]})
    case.call(
        "params and headers",
        [_reply(body=b"{}")],
        "GET",
        url,
        {
            "params": {"a": "1", "b": ["x", "y"]},
            "headers": {"Authorization": "Bearer t", "Accept": "application/json"},
        },
    )
    case.call(
        "headers removed",
        [_reply(body=b"{}")],
        "GET",
        url,
        {
            "headers": {
                "User-Agent": None,
                "Accept-Encoding": None,
                "Connection": None,
                "Accept": None,
            }
        },
    )
    case.call(
        "host header given", [_reply(body=b"{}")], "GET", url, {"headers": {"Host": "example.test"}}
    )
    case.call(
        "transfer encoding given",
        [_reply(body=b"{}")],
        "POST",
        url,
        {"json": {"a": 1}, "headers": {"Transfer-Encoding": "chunked"}},
    )
    case.call(
        "transfer encoding given no body",
        [_reply(body=b"{}")],
        "POST",
        url,
        {"headers": {"Transfer-Encoding": "chunked", "Content-Length": None}},
    )
    case.call(
        "latin-1 header value", [_reply(body=b"{}")], "GET", url, {"headers": {"X-L": "Wärme"}}
    )
    case.call(
        "non-latin-1 header value", [_reply(body=b"{}")], "GET", url, {"headers": {"X-L": "€"}}
    )
    case.call("non-ascii header name", [_reply(body=b"{}")], "GET", url, {"headers": {"X-Ä": "v"}})
    case.call("method lower case", [_reply(body=b"{}")], "get", url, {})
    case.call("method with space", [_reply(body=b"{}")], "GE T", url, {})
    case.call(
        "target with spaces and unicode",
        [_reply(body=b"{}")],
        "GET",
        "http://127.0.0.1:{port}/a b/ä?q=ä b",
        {},
    )
    case.call("userinfo", [_reply(body=b"{}")], "GET", "http://user:pass@127.0.0.1:{port}/", {})
    case.call("url without path", [_reply(body=b"{}")], "GET", "http://127.0.0.1:{port}", {})
    # Keep-alive.
    case.call(
        "two responses one connection",
        [_reply(301, "Moved", [("Location", "/b")], b"x"), _reply(body=b"{}")],
        "GET",
        url,
        {},
    )
    # A close the server does not announce races with the reuse of the connection (in the
    # reference too): only announced closes are recorded.
    case.call(
        "closed after first",
        [
            _reply(301, "Moved", [("Location", "/b"), ("Connection", "close")], b"x", close=True),
            _reply(body=b"{}"),
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "no length then new connection",
        [
            {"pieces": [[0.0, _status(302, "Found") + b"Location: /b\r\n\r\nxx"]], "close": True},
            _reply(body=b"{}"),
        ],
        "GET",
        url,
        {},
    )
    return case


def _record_encodings() -> Case:
    case = Case(
        "requests/client/exchange_encodings",
        exchange,
        "Content-Encoding as urllib3 decodes it for requests: gzip, x-gzip, deflate (zlib "
        "and raw), chains, case and spaces, identity, unknown and not installed codings "
        "(br, zstd), and bodies that fail to decode.",
    )
    url = "http://127.0.0.1:{port}/api"
    payload = b'{"pv": [' + b", ".join(b"%d.25" % i for i in range(300)) + b"]}"
    gz = _compress(payload, 31)
    zl = _compress(payload, 15)
    raw = _compress(payload, -15)

    def enc(encoding: str, body: bytes, chunked: int = 0) -> list[dict[str, Any]]:
        head = [("Content-Type", "application/json"), ("Content-Encoding", encoding)]
        if chunked:
            return [_answer(_chunked(body, chunked, f"Content-Encoding: {encoding}\r\n".encode()))]
        return [_reply(200, "OK", head, body)]

    case.call("gzip", enc("gzip", gz), "GET", url, {})
    case.call("gzip chunked", enc("gzip", gz, 500), "GET", url, {})
    case.call("x-gzip", enc("x-gzip", gz), "GET", url, {})
    case.call("GZIP upper case", enc("GZIP", gz), "GET", url, {})
    case.call("gzip with spaces", enc(" gzip ", gz), "GET", url, {})
    case.call("deflate zlib", enc("deflate", zl), "GET", url, {})
    case.call("deflate raw", enc("deflate", raw), "GET", url, {})
    case.call("deflate raw chunked", enc("deflate", raw, 7), "GET", url, {})
    case.call("deflate zlib chunked tiny", enc("deflate", zl, 1), "GET", url, {})
    case.call("gzip, deflate chain", enc("gzip, deflate", _compress(gz, 15)), "GET", url, {})
    case.call("deflate, gzip chain", enc("deflate, gzip", _compress(zl, 31)), "GET", url, {})
    case.call("gzip, gzip chain", enc("gzip,gzip", _compress(gz, 31)), "GET", url, {})
    case.call("identity", enc("identity", payload), "GET", url, {})
    case.call("identity, gzip", enc("identity, gzip", gz), "GET", url, {})
    case.call("br not installed", enc("br", b"\x0b\x02\x80{}\x03"), "GET", url, {})
    case.call("zstd not installed", enc("zstd", b"(\xb5/\xfd\x00X\x11\x00\x00{}"), "GET", url, {})
    case.call("unknown coding", enc("compress", b"{}"), "GET", url, {})
    case.call(
        "gzip twice in headers",
        [
            _answer(
                _status(200)
                + b"Content-Encoding: gzip\r\nContent-Encoding: gzip\r\nContent-Length: %d\r\n\r\n"
                % len(_compress(gz, 31))
                + _compress(gz, 31)
            )
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "gzip two members",
        enc("gzip", _compress(b'{"a": ', 31) + _compress(b"1}", 31)),
        "GET",
        url,
        {},
    )
    case.call("gzip trailing zeros", enc("gzip", gz + b"\x00" * 10), "GET", url, {})
    case.call("gzip trailing garbage", enc("gzip", gz + b"garbage"), "GET", url, {})
    case.call("gzip empty body", enc("gzip", b""), "GET", url, {})
    case.call("deflate empty body", enc("deflate", b""), "GET", url, {})
    case.call(
        "gzip on HEAD",
        [_answer(_status(200) + b"Content-Encoding: gzip\r\nContent-Length: 50\r\n\r\n")],
        "HEAD",
        url,
        {},
    )
    case.call(
        "gzip on 204",
        [_answer(_status(204, "No Content") + b"Content-Encoding: gzip\r\n\r\n")],
        "GET",
        url,
        {},
    )
    case.call(
        "gzip 500 json",
        [
            _reply(
                500,
                "Internal Server Error",
                [("Content-Type", "application/json"), ("Content-Encoding", "gzip")],
                _compress(b'{"detail": "x"}', 31),
            )
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "gzip latin-1 text",
        [
            _reply(
                200,
                "OK",
                [("Content-Type", "text/plain"), ("Content-Encoding", "gzip")],
                _compress("Wärme".encode("latin-1"), 31),
            )
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "deflate long six-chain",
        enc("deflate, deflate, deflate, deflate, deflate, deflate", b"{}"),
        "GET",
        url,
        {},
    )
    case.call(
        "deflate five-chain",
        enc(
            "deflate,deflate,deflate,deflate,deflate",
            _compress(_compress(_compress(_compress(_compress(b"{}", 15), 15), 15), 15), 15),
        ),
        "GET",
        url,
        {},
    )
    return case


def _record_failures() -> Case:
    case = Case(
        "requests/client/exchange_failures",
        exchange,
        "Failures as a caller of requests sees them: refused and timed-out connects, "
        "timeouts while waiting for the head and the body, connections closed early, "
        "broken status lines and headers, short bodies, broken chunks and compressed "
        "bodies, unmatching lengths, invalid timeouts, with class, bases and text.",
    )
    url = "http://127.0.0.1:{port}/api"
    case.call("refused", [], "GET", "http://127.0.0.1:{closed}/api", {})
    case.call(
        "refused with timeout", [], "GET", "http://127.0.0.1:{closed}/api?q=1", {"timeout": 5}
    )
    case.call("refused POST", [], "POST", "http://127.0.0.1:{closed}/", {"json": {"a": 1}})
    case.call(
        "redirect to refused",
        [_reply(302, "Found", [("Location", "http://127.0.0.1:{closed}/x")])],
        "GET",
        url,
        {},
    )
    for label, timeout in [
        ("connect timeout float", 0.3),
        ("connect timeout tuple", [0.3, 5]),
        ("connect timeout int and float", [0.3, 10]),
    ]:
        case.call(label, [], "GET", "http://127.0.0.1:{stuck}/api", {"timeout": timeout})
    slow_head = {"pieces": [[1.5, _status(200) + b"Content-Length: 2\r\n\r\n{}"]], "close": True}
    case.call("read timeout on head", [slow_head], "GET", url, {"timeout": 0.3})
    case.call("read timeout tuple", [slow_head], "GET", url, {"timeout": [5, 0.3]})
    case.call(
        "read timeout int",
        [{"pieces": [[1.5, _status(200) + b"\r\n"]], "close": True}],
        "GET",
        url,
        {"timeout": [5, 1]},
    )
    case.call(
        "read timeout in body",
        [
            {
                "pieces": [
                    [0.0, _status(200) + b"Content-Length: 10\r\n\r\n12345"],
                    [1.5, b"67890"],
                ],
                "close": True,
            }
        ],
        "GET",
        url,
        {"timeout": 0.3},
    )
    case.call(
        "read timeout in chunks",
        [
            {
                "pieces": [
                    [0.0, _status(200) + b"Transfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n"],
                    [1.5, b"0\r\n\r\n"],
                ],
                "close": True,
            }
        ],
        "GET",
        url,
        {"timeout": 0.3},
    )
    case.call(
        "slow pieces within the timeout",
        [
            {
                "pieces": [[0.1, _status(200)], [0.1, b"Content-Length: 2\r\n\r\n"], [0.1, b"{}"]],
                "close": False,
            }
        ],
        "GET",
        url,
        {"timeout": 1.5},
    )
    for label, timeout in [
        ("timeout zero", 0),
        ("timeout negative", -1),
        ("timeout zero float", 0.0),
        ("timeout read zero", [5, 0]),
        ("timeout connect negative", [-0.5, 5]),
        ("timeout none and zero", [None, 0]),
        ("timeout none pair", [None, None]),
    ]:
        case.call(label, [_reply(body=b"{}")], "GET", url, {"timeout": timeout})
    case.call("timeout zero refused port", [], "GET", "http://127.0.0.1:{closed}/", {"timeout": 0})
    # Closed early.
    case.call("closed without answer", [{"pieces": [], "close": True}], "GET", url, {})
    case.call(
        "closed without answer POST", [{"pieces": [], "close": True}], "POST", url, {"json": [1]}
    )
    case.call("closed after status line", [_answer(_status(200), close=True)], "GET", url, {})
    case.call("closed in status line", [_answer(b"HTTP/1.1 200", close=True)], "GET", url, {})
    case.call(
        "closed in headers",
        [_answer(_status(200) + b"Content-Type: appl", close=True)],
        "GET",
        url,
        {},
    )
    case.call(
        "closed in body",
        [_answer(_status(200) + b"Content-Length: 100\r\n\r\n0123456789", close=True)],
        "GET",
        url,
        {},
    )
    case.call(
        "closed in gzip body",
        [
            _answer(
                _status(200)
                + b"Content-Encoding: gzip\r\nContent-Length: 100\r\n\r\n"
                + _compress(b"x" * 50, 31)[:15],
                close=True,
            )
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "closed in chunk",
        [_answer(_status(200) + b"Transfer-Encoding: chunked\r\n\r\na\r\n01234", close=True)],
        "GET",
        url,
        {},
    )
    case.call(
        "closed before chunk size",
        [_answer(_status(200) + b"Transfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n", close=True)],
        "GET",
        url,
        {},
    )
    case.call(
        "closed after chunk data",
        [_answer(_status(200) + b"Transfer-Encoding: chunked\r\n\r\n2\r\n{}", close=True)],
        "GET",
        url,
        {},
    )
    case.call(
        "closed before trailer end",
        [_answer(_status(200) + b"Transfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n", close=True)],
        "GET",
        url,
        {},
    )
    case.call(
        "closed at once after redirect",
        [_reply(302, "Found", [("Location", "/n")]), {"pieces": [], "close": True}],
        "GET",
        url,
        {},
    )
    # Broken heads.
    for label, raw in [
        ("garbage status line", b"garbage\r\n\r\n"),
        ("empty status line", b"\r\n\r\n"),
        ("status not a number", b"HTTP/1.1 abc OK\r\n\r\n"),
        ("status 99", b"HTTP/1.1 99 Low\r\n\r\n"),
        ("status 1000", b"HTTP/1.1 1000 High\r\n\r\n"),
        ("version only", b"HTTP/1.1\r\n\r\n"),
        ("HTTP/2.0", b"HTTP/2.0 200 OK\r\n\r\n"),
        ("lower case http", b"http/1.1 200 OK\r\n\r\n"),
        ("ICY", b"ICY 200 OK\r\n\r\n"),
        ("status line too long", b"HTTP/1.1 200 " + b"x" * 65536 + b"\r\n\r\n"),
        ("header line too long", _status(200) + b"X: " + b"y" * 65536 + b"\r\n\r\n"),
        (
            "too many headers",
            _status(200) + b"".join(b"X-%d: v\r\n" % i for i in range(99)) + b"\r\n",
        ),
        ("lengths unmatching", _status(200) + b"Content-Length: 2, 3\r\n\r\n{}"),
        (
            "lengths unmatching in two headers",
            _status(200) + b"Content-Length: 2\r\nContent-Length: 3\r\n\r\n{}",
        ),
        ("length not a number", _status(200) + b"Content-Length: abc\r\n\r\n{}"),
        ("length negative", _status(200) + b"Content-Length: -5\r\n\r\n{}"),
        ("length list with junk", _status(200) + b"Content-Length: 2, x\r\n\r\n{}"),
    ]:
        case.call(label, [_answer(raw, close=True)], "GET", url, {})
    # Broken chunks and bodies.
    for label, body in [
        ("chunk size not hex", b"zz\r\n{}\r\n0\r\n\r\n"),
        ("chunk size empty", b"\r\n{}\r\n0\r\n\r\n"),
        ("chunk size negative", b"-2\r\n{}\r\n0\r\n\r\n"),
        ("chunk size with spaces", b" 2 \r\n{}\r\n0\r\n\r\n"),
        ("chunk size huge", b"ffffffffffffffffff\r\n{}\r\n0\r\n\r\n"),
        ("chunk without CRLF after data", b"2\r\n{}XX1\r\na\r\n0\r\n\r\n"),
        ("chunk size line too long", b"2;" + b"e" * 70000 + b"\r\n{}\r\n0\r\n\r\n"),
    ]:
        raw = _status(200) + b"Transfer-Encoding: chunked\r\n\r\n" + body
        case.call(label, [_answer(raw, close=True)], "GET", url, {})
    for label, encoding, body in [
        ("gzip garbage", "gzip", b"not gzip at all"),
        ("gzip bad crc", "gzip", _compress(b'{"a": 1}', 31)[:-8] + b"\x00" * 8),
        ("gzip truncated", "gzip", _compress(b'{"a": 1}' * 20, 31)[:-6]),
        ("deflate garbage", "deflate", b"not deflate"),
        ("deflate truncated", "deflate", _compress(b'{"a": 1}' * 20, 15)[:-6]),
        ("gzip, deflate inner broken", "gzip, deflate", _compress(b"junk", 31)),
    ]:
        case.call(
            label, [_reply(200, "OK", [("Content-Encoding", encoding)], body)], "GET", url, {}
        )
    return case


def _record_redirects() -> Case:
    case = Case(
        "requests/client/exchange_redirects",
        exchange,
        "Redirects as requests follows them: every redirect code with GET, POST and HEAD, "
        "relative, absolute and scheme-relative locations, fragments, quoting, latin-1 and "
        "UTF-8 bytes in Location, the headers kept and dropped, authorization across "
        "hosts and ports, allow_redirects=False, the limit of 30.",
    )
    url = "http://127.0.0.1:{port}/start?x=1"
    done = _reply(200, "OK", [("Content-Type", "application/json")], b'{"done": true}')

    def to(code: int, location: str, body: bytes = b"moved") -> dict[str, Any]:
        return _reply(code, "Redirect", [("Location", location)], body)

    for code in (301, 302, 303, 307, 308):
        for method in ("GET", "POST", "HEAD"):
            options = {"json": {"a": 1}} if method == "POST" else {}
            case.call(f"{code} {method}", [to(code, "/next"), done], method, url, options)
    case.call("300 is no redirect", [to(300, "/next")], "GET", url, {})
    case.call("305 is no redirect", [to(305, "/next")], "GET", url, {})
    case.call(
        "relative path",
        [to(302, "next/page?y=2"), done],
        "GET",
        "http://127.0.0.1:{port}/a/b/c",
        {},
    )
    case.call(
        "dot segments", [to(302, "../../x/./y"), done], "GET", "http://127.0.0.1:{port}/a/b/c", {}
    )
    case.call("query only", [to(302, "?q=2"), done], "GET", url, {})
    case.call("fragment only", [to(302, "#frag"), done], "GET", url, {})
    case.call(
        "fragment carried over",
        [to(302, "/next"), done],
        "GET",
        "http://127.0.0.1:{port}/a#keep",
        {},
    )
    case.call(
        "fragment replaced",
        [to(302, "/next#new"), to(302, "/last"), done],
        "GET",
        "http://127.0.0.1:{port}/a#old",
        {},
    )
    case.call("absolute", [to(302, "http://127.0.0.1:{port}/abs"), done], "GET", url, {})
    case.call("scheme relative", [to(302, "//127.0.0.1:{port}/sr"), done], "GET", url, {})
    case.call("absolute upper case", [to(302, "HTTP://127.0.0.1:{port}/Up"), done], "GET", url, {})
    case.call("spaces and unicode", [to(302, "/a b/ä?q=ä b"), done], "GET", url, {})
    case.call("percent escapes", [to(302, "/%7e%41%zz?%2f"), done], "GET", url, {})
    case.call("params of the path", [to(302, "/p;type=a?x"), done], "GET", url, {})
    case.call(
        "location latin-1 bytes",
        [_answer(_status(302, "Found") + b"Location: /\xe4\r\nContent-Length: 0\r\n\r\n"), done],
        "GET",
        url,
        {},
    )
    case.call(
        "location utf-8 bytes",
        [
            _answer(_status(302, "Found") + b"Location: /\xc3\xa4\r\nContent-Length: 0\r\n\r\n"),
            done,
        ],
        "GET",
        url,
        {},
    )
    case.call("location empty", [to(302, ""), done], "GET", url, {})
    case.call(
        "location spaces only",
        [_answer(_status(302, "Found") + b"Location:    \r\nContent-Length: 0\r\n\r\n"), done],
        "GET",
        url,
        {},
    )
    case.call("location to other scheme", [to(302, "ftp://127.0.0.1/x")], "GET", url, {})
    case.call("location mailto", [to(302, "mailto:a@b.test")], "GET", url, {})
    case.call("location bad port", [to(302, "http://127.0.0.1:99999/x")], "GET", url, {})
    case.call("location bad ipv6", [to(302, "http://[::1/x")], "GET", url, {})
    case.call(
        "location twice",
        [
            _answer(
                _status(302, "Found")
                + b"Location: /one\r\nLocation: /two\r\nContent-Length: 0\r\n\r\n"
            ),
            done,
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "chain of three",
        [to(301, "/1"), to(302, "/2"), to(307, "/3"), done],
        "POST",
        url,
        {"json": [1]},
    )
    case.call(
        "307 then 302 keeps then drops body",
        [to(307, "/1"), to(302, "/2"), done],
        "POST",
        url,
        {"json": {"k": "v"}},
    )
    case.call(
        "headers of caller kept",
        [to(302, "/n"), done],
        "GET",
        url,
        {"headers": {"Authorization": "Bearer t", "X-Key": "k", "Cookie": "c=1"}},
    )
    case.call(
        "authorization same host", [to(302, "/n"), done], "GET", "http://u:p@127.0.0.1:{port}/a", {}
    )
    case.call(
        "authorization other host",
        [{**to(302, "http://localhost:{port}/n"), "close": True}, done],
        "GET",
        "http://u:p@127.0.0.1:{port}/a",
        {"headers": {"Authorization": "Bearer t"}},
    )
    case.call(
        "proxy authorization dropped",
        [to(302, "/n"), done],
        "GET",
        url,
        {"headers": {"Proxy-Authorization": "Basic x"}},
    )
    case.call("allow_redirects False", [to(302, "/n")], "GET", url, {"allow_redirects": False})
    case.call(
        "allow_redirects False bad location",
        [to(302, "http://127.0.0.1:99999/x")],
        "GET",
        url,
        {"allow_redirects": False},
    )
    case.call(
        "allow_redirects False latin-1 location",
        [_answer(_status(302, "Found") + b"Location: /\xe4\r\nContent-Length: 0\r\n\r\n")],
        "GET",
        url,
        {"allow_redirects": False},
    )
    case.call(
        "redirect body gzip",
        [
            _reply(
                302,
                "Found",
                [("Location", "/n"), ("Content-Encoding", "gzip")],
                _compress(b"moved", 31),
            ),
            done,
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "redirect body chunked",
        [
            _answer(
                _status(302, "Found")
                + b"Location: /n\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n"
            ),
            done,
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "redirect to error",
        [
            to(302, "/n"),
            _reply(404, "Not Found", [("Content-Type", "application/json")], b'{"e": 1}'),
        ],
        "GET",
        url,
        {},
    )
    case.call(
        "redirect with cookie",
        [_reply(302, "Found", [("Location", "/n"), ("Set-Cookie", "s=1; Path=/")], b""), done],
        "GET",
        url,
        {},
    )
    case.call("thirty redirects", [to(302, f"/r{i}") for i in range(30)] + [done], "GET", url, {})
    case.call(
        "thirty-one redirects", [to(302, f"/r{i}") for i in range(31)] + [done], "GET", url, {}
    )
    case.call("redirect loop", [to(301, "/start") for _ in range(31)], "GET", url, {})
    return case


def urlopen_exchange(
    answers: list[dict[str, Any]], url: str, event: dict[str, Any], timeout: float
) -> dict[str, Any]:
    """The notification POST of ``core/ems.py`` (``_post_notification``) to the server.

    Args:
        answers: The script of the server, as for ``exchange``.
        url: The ``notify_url``, with ``{port}``, ``{closed}`` and ``{stuck}`` as for
            ``exchange``.
        event: The event, written with ``json.dumps``.
        timeout: The timeout of ``urlopen`` (``NOTIFY_TIMEOUT_SECONDS`` is 5.0).

    Returns:
        ``seen`` as for ``exchange``; ``outcome``: ``response`` (``status``, ``reason``,
        ``url`` and the body ``read()`` returns) or ``raised``, whose text the call site
        logs.
    """
    closed = _closed_port()
    stuck = _Stuck() if "{stuck}" in url else None
    stuck_port = stuck.port if stuck is not None else 0
    server = _Server(answers)
    server.answers = [_with_ports(answer, server.port, closed) for answer in answers]
    norm = _Normalize(server.port, closed, stuck_port)
    try:
        try:
            request = urllib.request.Request(  # noqa: S310 - the URL of the case
                norm.url(url, server.port, closed, stuck_port),
                data=json.dumps(event).encode("utf-8"),
                headers={"Content-Type": "application/json"},
                method="POST",
            )
            with urllib.request.urlopen(request, timeout=timeout) as response:  # noqa: S310
                body = response.read()
                outcome: dict[str, Any] = {
                    "response": {
                        "status": response.status,
                        "reason": response.reason,
                        "url": norm.text(response.url),
                        "body": body,
                    }
                }
        except Exception as error:  # noqa: BLE001 - every exception is a result here
            outcome = {"raised": _exception(error, norm)}
    finally:
        server.close()
        if stuck is not None:
            stuck.close()
    seen = [
        {
            "connection": item["connection"],
            "head": [norm.data(line) for line in item["head"]],
            "body": item["body"],
        }
        for item in server.seen
    ]
    return {"seen": seen, "outcome": outcome}


def _record_urlopen() -> Case:
    case = Case(
        "requests/client/urlopen_exchange",
        urlopen_exchange,
        "The notification POST of core/ems.py with urllib.request against the scripted "
        "server: what the server reads, and the answer or the exception whose text the "
        "call site logs.",
    )
    event = {
        "event": "optimization_completed",
        "algorithm": "ohmrakel42",
        "completed_at": "2026-09-16T08:20:30+00:00",
        "duration_s": 12.3,
    }
    url = "http://127.0.0.1:{port}/hook"
    ok = _reply(200, "OK", [("Content-Type", "application/json")], b'{"ok": true}')
    calls: list[tuple[str, list[dict[str, Any]], str, float]] = [
        ("200", [ok], url, 5.0),
        ("204 no body", [_reply(204, "No Content")], url, 5.0),
        (
            "200 chunked",
            [_answer(_status(200) + b"Transfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n")],
            url,
            5.0,
        ),
        ("200 until close", [_answer(_status(200) + b"\r\nbody to the end", close=True)], url, 5.0),
        ("path and query", [ok], "http://127.0.0.1:{port}/api/webhook/eos?token=a%20b", 5.0),
        ("no path", [ok], "http://127.0.0.1:{port}", 5.0),
        ("host name", [ok], "http://localhost:{port}/hook", 5.0),
        ("400", [_reply(400, "Bad Request", body=b"no")], url, 5.0),
        ("404", [_reply(404, "Not Found")], url, 5.0),
        ("500", [_reply(500, "Internal Server Error", body=b"{}")], url, 5.0),
        ("302 to GET", [_reply(302, "Found", [("Location", "/other")]), ok], url, 5.0),
        (
            "303 absolute",
            [_reply(303, "See Other", [("Location", "http://127.0.0.1:{port}/x")]), ok],
            url,
            5.0,
        ),
        (
            "307 not followed",
            [_reply(307, "Temporary Redirect", [("Location", "/other")])],
            url,
            5.0,
        ),
        ("refused", [], "http://127.0.0.1:{closed}/hook", 5.0),
        ("connect timeout", [], "http://127.0.0.1:{stuck}/hook", 0.3),
        (
            "read timeout",
            [{"pieces": [[1.5, _status(200) + b"Content-Length: 0\r\n\r\n"]], "close": True}],
            url,
            0.3,
        ),
        (
            "read timeout in body",
            [
                {
                    "pieces": [[0.0, _status(200) + b"Content-Length: 4\r\n\r\nok"], [1.5, b"ok"]],
                    "close": True,
                }
            ],
            url,
            0.3,
        ),
        ("closed without answer", [{"pieces": [], "close": True}], url, 5.0),
        ("garbage status line", [_answer(b"garbage\r\n\r\n", close=True)], url, 5.0),
        (
            "short body",
            [_answer(_status(200) + b"Content-Length: 10\r\n\r\nabc", close=True)],
            url,
            5.0,
        ),
        ("no host", [], "http:///hook", 5.0),
        ("path outside ASCII", [ok], "http://127.0.0.1:{port}/ger\u00e4t", 5.0),
        ("query outside ASCII", [ok], "http://127.0.0.1:{port}/hook?ger\u00e4t=1", 5.0),
    ]
    # ``notify_url`` takes only http:// and https:// URLs (``EnergyManagementCommonSettings``).
    for label, answers, target, timeout in calls:
        case.call(label, answers, target, event, timeout)
    return case


class _Unchanged:
    """The normalization of the fixture cases: nothing depends on the run."""

    def text(self, value: Optional[str]) -> Optional[str]:
        return value

    def data(self, value: bytes) -> bytes:
        return value


def _rest_fixtures(rest_case: str) -> list[dict[str, Any]]:
    """The fixtures of a recorded REST case (``setup.fixtures``)."""
    from parity.rest import format as rest_format

    fixtures: list[dict[str, Any]] = rest_format.load(rest_case)["setup"]["fixtures"]
    return fixtures


def fixture_exchange(
    rest_case: Optional[str],
    fixtures: list[dict[str, Any]],
    method: str,
    url: str,
    options: dict[str, Any],
    reads: str,
) -> dict[str, Any]:
    """A call of ``requests.request`` answered by the fixture harness of the REST cases.

    ``parity.rest.harness._pin_network`` itself answers: it replaces
    ``HTTPAdapter.send`` (and refuses sockets) for the call; both are restored after it.

    Args:
        rest_case: The REST case whose fixtures answer (``parity/rest/golden``), or
            ``None`` for ``fixtures``.
        fixtures: The fixtures as a fixtures file holds them (``Fixture.to_json``).
        method: The method.
        url: The URL.
        options: Keyword arguments of the call, as for ``exchange``.
        reads: ``"all"``: everything a caller reads (``_response``); ``"content"``: what
            the providers of the REST cases read (status, headers, content).

    Returns:
        ``outcome``: the response or ``raised``; ``outgoing`` and ``unanswered``: what the
        harness noted.
    """
    from parity.rest import harness

    table = _rest_fixtures(rest_case) if rest_case is not None else fixtures
    saved_send = requests.adapters.HTTPAdapter.send
    saved_socket = (socket.getaddrinfo, socket.socket.connect, socket.socket.connect_ex)
    harness.PINS.outgoing = []
    harness.PINS.unanswered = []
    norm: Any = _Unchanged()
    try:
        harness._pin_network([harness.Fixture.from_json(item) for item in table])
        try:
            response = requests.request(method, url, **_options(options))  # noqa: S113
            if reads == "all":
                outcome: dict[str, Any] = {"response": _response(response, norm)}
            else:
                outcome = {
                    "response": {
                        "status_code": response.status_code,
                        "reason": response.reason,
                        "ok": response.ok,
                        "url": response.url,
                        "headers": _headers(response.headers, norm),
                        "encoding": response.encoding,
                        "content": response.content,
                        "raise_for_status": _attempt(norm, response.raise_for_status),
                        "history": [[r.status_code, r.url] for r in response.history],
                    }
                }
        except Exception as error:  # noqa: BLE001 - every exception is a result here
            outcome = {"raised": _exception(error, norm)}
    finally:
        requests.adapters.HTTPAdapter.send = saved_send  # type: ignore[method-assign]
        socket.getaddrinfo, socket.socket.connect, socket.socket.connect_ex = saved_socket  # type: ignore[method-assign]
    return {
        "outcome": outcome,
        "outgoing": list(harness.PINS.outgoing),
        "unanswered": list(harness.PINS.unanswered),
    }


def _fixture(
    method: str,
    url: str,
    status: int = 200,
    headers: Optional[list[list[str]]] = None,
    body: str = "",
) -> dict[str, Any]:
    return {
        "method": method,
        "url": url,
        "status": status,
        "headers": [["content-type", "application/json"]] if headers is None else headers,
        "body": body,
    }


def _record_fixtures() -> Case:
    """The fixture transport: the fixtures of the REST cases, then what the call sites use."""
    from parity.rest import format as rest_format

    case = Case(
        "requests/client/fixture_exchange",
        fixture_exchange,
        "Calls of requests answered by the fixture harness of the REST cases "
        "(parity/rest/harness.py): every outgoing request the REST cases recorded, "
        "against the fixtures of their case, then matching, errors, headers, statuses "
        "and redirects as the call sites meet them.",
    )
    seen: set[tuple[str, str]] = set()
    for name in rest_format.case_names():
        data = rest_format.load(name)
        fixtures = data["setup"].get("fixtures") or []
        if not fixtures:
            continue
        requests_made = list(data["startup"].get("outgoing") or [])
        for exchange_data in data["exchanges"]:
            requests_made += exchange_data.get("outgoing") or []
        requests_made += [f"{item['method']} {item['url']}" for item in fixtures]
        for shown in requests_made:
            method, url = shown.split(" ", 1)
            path = url.split("?", 1)[0]
            matched = [f for f in fixtures if f["method"] == method and f["url"] == path]
            key = (shown, repr(matched[-1:]))
            if key in seen:
                continue
            seen.add(key)
            case.call(f"{name}: {shown}", name, [], method, url, {}, "content")
    base = "https://api.example.test/data"
    json_body = '{"a": 1, "b": [1.5, null]}'
    one = [_fixture("GET", base, body=json_body)]
    calls: list[tuple[str, list[dict[str, Any]], str, str, dict[str, Any]]] = [
        ("query ignored", one, "GET", base + "?x=1&y=2", {}),
        ("params added", one, "GET", base, {"params": {"lat": 52.5, "hours": 48}}),
        ("fragment ignored", one, "GET", base + "#part", {}),
        (
            "with headers and timeout",
            one,
            "GET",
            base,
            {
                "headers": {"Authorization": "Bearer t", "Accept": "application/json"},
                "timeout": [5, 30],
            },
        ),
        ("timeout not looked at", one, "GET", base, {"timeout": 0}),
        ("host upper case", one, "GET", "https://API.Example.TEST/data", {}),
        ("default port named", one, "GET", "https://api.example.test:443/data", {}),
        ("other path", one, "GET", "https://api.example.test/other", {}),
        ("trailing slash", one, "GET", base + "/", {}),
        ("other method", one, "POST", base, {"json": {"q": 1}}),
        ("no fixtures", [], "GET", base, {}),
        ("fixture method lower case", [_fixture("get", base, body="[]")], "GET", base, {}),
        (
            "fixture fails",
            [{"method": "GET", "url": base, "error": "connection"}],
            "GET",
            base + "?q=1",
            {},
        ),
        (
            "fixture error null",
            [{"method": "GET", "url": base, "error": None}],
            "GET",
            base,
            {},
        ),
        (
            "last fixture wins",
            [_fixture("GET", base, body="[1]"), _fixture("GET", base, 500, body="[2]")],
            "GET",
            base,
            {},
        ),
        (
            "headers dict then case-insensitive",
            [
                _fixture(
                    "GET",
                    base,
                    headers=[
                        ["Content-Type", "text/plain"],
                        ["X-Count", "1"],
                        ["content-type", "application/json; charset=utf-8"],
                        ["Content-Type", "text/html"],
                        ["X-Count", "2"],
                    ],
                    body="<p>x</p>",
                )
            ],
            "GET",
            base,
            {},
        ),
        ("no headers", [_fixture("GET", base, headers=[], body="plain")], "GET", base, {}),
        (
            "text latin-1 charset",
            [
                _fixture(
                    "GET",
                    base,
                    headers=[["Content-Type", "text/plain; charset=latin-1"]],
                    body="äöü",
                )
            ],
            "GET",
            base,
            {},
        ),
        (
            "gzip header not applied",
            [_fixture("GET", base, headers=[["Content-Encoding", "gzip"]], body=json_body)],
            "GET",
            base,
            {},
        ),
        (
            "POST json",
            [_fixture("POST", "http://127.0.0.1:1880/eos/optimization", body='{"ok": true}')],
            "POST",
            "http://127.0.0.1:1880/eos/optimization",
            {"json": {"stage": "optimization", "values": [1, 2.5]}, "timeout": 5},
        ),
        (
            "home assistant states",
            [
                _fixture(
                    "GET",
                    "http://homeassistant.local:8123/api/states/sensor.pv",
                    body='{"entity_id": "sensor.pv", "state": "1234.5"}',
                )
            ],
            "GET",
            "http://homeassistant.local:8123/api/states/sensor.pv",
            {"headers": {"Authorization": "Bearer token", "Content-Type": "application/json"}},
        ),
    ]
    for status in (201, 204, 399, 400, 404, 429, 500, 503):
        calls.append(
            (f"status {status}", [_fixture("GET", base, status, body="{}")], "GET", base, {})
        )
    nxt = "https://api.example.test/next"
    redirect = _fixture("GET", base, 302, headers=[["Location", nxt]])
    calls += [
        ("redirect followed", [redirect, _fixture("GET", nxt, body="[3]")], "GET", base, {}),
        (
            "redirect after POST is GET",
            [
                _fixture("POST", base, 303, headers=[["Location", nxt]]),
                _fixture("GET", nxt, body="[]"),
            ],
            "POST",
            base,
            {"json": {"a": 1}},
        ),
        ("redirect to no fixture", [redirect], "GET", base, {}),
        (
            "redirect with set-cookie",
            [
                _fixture("GET", base, 302, headers=[["Location", nxt], ["Set-Cookie", "a=1"]]),
                _fixture("GET", nxt, body="[4]"),
            ],
            "GET",
            base,
            {},
        ),
        ("redirect not followed", [redirect], "GET", base, {"allow_redirects": False}),
    ]
    for label, fixtures, method, url, options in calls:
        case.call(label, None, fixtures, method, url, options, "all")
    return case


def record() -> list[Case]:
    """Record the cases."""
    cases = [_record_prepare(), _record_inflate(), *_record_text(), _record_codec_lookup()]
    cases += [_record_responses(), _record_encodings(), _record_redirects(), _record_failures()]
    cases += [_record_fixtures(), _record_urlopen()]
    case = Case(
        "requests/client/hierarchy",
        hierarchy,
        "The exception classes of requests and urllib and the built-in classes callers "
        "catch: for each, the classes it is a subclass of.",
    )
    case.call("classes")
    cases.append(case)
    return cases
