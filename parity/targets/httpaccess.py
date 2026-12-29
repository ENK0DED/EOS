"""Golden cases of uvicorn's access log, as ``eos.py`` runs uvicorn (``access_log=True``).

``access`` starts uvicorn 0.58 (httptools, ``proxy_headers=True``,
``forwarded_allow_ips="*"``, as ``eos.py`` passes them) on a small FastAPI application
(``GET /ok`` answers, ``GET /boom`` raises, ``GET /header`` answers 200 only if the field
``X-Probe`` has the value ``a b``), sends ``raw`` on one connection and records
the lines of the ``uvicorn.access`` logger (level and message, the client port written
``{client}``) and the status lines of the answers.
"""

import logging
import socket
import threading
import time
from typing import Any

import uvicorn
from fastapi import FastAPI, Request, Response

from parity.case import Case


def _app() -> FastAPI:
    app = FastAPI()

    @app.get("/ok")
    async def ok() -> dict[str, int]:
        return {"ok": 1}

    @app.get("/boom")
    async def boom() -> None:
        raise RuntimeError("boom")

    @app.get("/header")
    async def header(request: Request) -> Response:
        return Response(status_code=200 if request.headers.get("x-probe") == "a b" else 417)

    return app


class _Lines(logging.Handler):
    """Keeps the records of a logger."""

    def __init__(self) -> None:
        super().__init__()
        self.lines: list[list[str]] = []

    def emit(self, record: logging.LogRecord) -> None:
        self.lines.append([record.levelname, record.getMessage()])


def access(raw: bytes) -> dict[str, Any]:
    """Send ``raw`` to a running uvicorn and record its access lines.

    Args:
        raw: The bytes sent on one connection.

    Returns:
        ``lines`` (level and message of each ``uvicorn.access`` record) and ``status``
        (the status lines of the answers, in their order).
    """
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    config = uvicorn.Config(
        _app(),
        log_config=None,
        log_level="info",
        access_log=True,
        proxy_headers=True,
        forwarded_allow_ips="*",
        http="httptools",
        lifespan="off",
    )
    server = uvicorn.Server(config)
    lines = _Lines()
    access_logger = logging.getLogger("uvicorn.access")
    access_logger.addHandler(lines)
    # uvicorn's own lines (the 400, the traceback of the 500) are not recorded here.
    error_logger = logging.getLogger("uvicorn.error")
    silent = logging.NullHandler()
    error_logger.addHandler(silent)
    saved_propagate = error_logger.propagate
    error_logger.propagate = False
    thread = threading.Thread(target=server.run, kwargs={"sockets": [listener]}, daemon=True)
    thread.start()
    try:
        deadline = time.monotonic() + 10
        while not server.started and time.monotonic() < deadline:
            time.sleep(0.01)
        port = listener.getsockname()[1]
        answer = b""
        with socket.create_connection(("127.0.0.1", port)) as client:
            client_port = client.getsockname()[1]
            client.settimeout(0.5)
            client.sendall(raw)
            try:
                while chunk := client.recv(65536):
                    answer += chunk
            except TimeoutError:
                pass
        deadline = time.monotonic() + 2
        expected = answer.count(b"HTTP/1.1 ")
        while len(lines.lines) < expected and time.monotonic() < deadline:
            time.sleep(0.01)
    finally:
        server.should_exit = True
        thread.join(10)
        access_logger.removeHandler(lines)
        error_logger.removeHandler(silent)
        error_logger.propagate = saved_propagate
        listener.close()
    status = [
        line.decode("latin-1")
        for line in answer.split(b"\r\n")
        if line.startswith(b"HTTP/1.1 ") and line[9:12].isdigit()
    ]
    return {
        "lines": [
            [level, message.replace(f":{client_port} ", ":{client} ")]
            for level, message in lines.lines
        ],
        "status": status,
    }


def record() -> list[Case]:
    """Record the cases of the access log."""
    case = Case(
        "http/access/access",
        access,
        "uvicorn's access line: client, method, path and query as sent (a quote as %22), HTTP "
        "version, status; for 404, 405, 500, HEAD, a forwarded client, pipelined "
        "requests, and a request the parser refuses.",
    )
    host = b"Host: localhost:8503\r\n"
    for name, raw in [
        ("ok", b"GET /ok HTTP/1.1\r\n" + host + b"\r\n"),
        ("query", b"GET /ok?x=1&y=%20&z=%C3%A9 HTTP/1.1\r\n" + host + b"\r\n"),
        ("encoded path", b"GET /a%20b/%C3%A9/%2F HTTP/1.1\r\n" + host + b"\r\n"),
        ("quotes", b'GET /ok"?x="1" HTTP/1.1\r\n' + host + b"\r\n"),
        ("bytes above ascii", b"GET /ok\xc3\xa9 HTTP/1.1\r\n" + host + b"\r\n"),
        (
            "white space after a value",
            b"GET /header HTTP/1.1\r\n" + host + b"X-Probe: a b \t \r\n\r\n",
        ),
        ("head", b"HEAD /ok HTTP/1.1\r\n" + host + b"\r\n"),
        ("post", b"POST /ok HTTP/1.1\r\n" + host + b"Content-Length: 2\r\n\r\n{}"),
        ("raises", b"GET /boom HTTP/1.1\r\n" + host + b"\r\n"),
        ("http 1.0", b"GET /nope HTTP/1.0\r\n\r\n"),
        (
            "forwarded client",
            b"GET /ok HTTP/1.1\r\n" + host + b"X-Forwarded-For: 203.0.113.7, 10.0.0.1\r\n\r\n",
        ),
        (
            "pipelined",
            b"GET /ok HTTP/1.1\r\n" + host + b"\r\nGET /nope HTTP/1.1\r\n" + host + b"\r\n",
        ),
        ("refused by the parser", b"GARBAGE\r\n\r\n"),
        ("refused after one", b"GET /ok HTTP/1.1\r\n" + host + b"\r\nGET / HTTP/9.9\r\n\r\n"),
    ]:
        case.call(name, raw)
    return [case]
