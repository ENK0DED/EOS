"""Golden cases of ``akkudoktoreos.server.containerhealthcheck``.

``main`` runs the probe with ``EOS_HEALTHCHECK_PORT_FILE`` pointing to a file in a new
folder (``@DIR@`` in what is recorded) that holds ``content`` (``{port}`` in it is the
port of a small HTTP server answering ``GET /v1/health`` with ``status``, or of a port
nothing listens on when ``status`` is ``None``). It records the exit status and stderr.
``publish_port`` records the files it leaves in the folder and their content.
"""

import contextlib
import http.server
import io
import os
import socket
import tempfile
import threading
from pathlib import Path
from typing import Any, Optional

from akkudoktoreos.server import containerhealthcheck
from parity.case import Case

_FOLDER = "@DIR@"


def _free_port() -> int:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port: int = probe.getsockname()[1]
    return port


def _server(status: int) -> http.server.ThreadingHTTPServer:
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802 - the name http.server calls
            self.send_response(status)
            self.send_header("Content-Length", "0")
            self.end_headers()

        def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def main(content: Optional[bytes], status: Optional[int], variable: str) -> dict[str, Any]:
    """Run the probe.

    Args:
        content: The bytes of the port file (``{port}`` replaced), ``None``: no file.
        status: The status of the health answer, ``None``: nothing listens.
        variable: ``"file"`` (the variable names the file), ``"unset"``, ``"folder"``
            (it names the folder).

    Returns:
        ``status`` (exit status) and ``stderr``.
    """
    server = None if status is None else _server(status)
    port = _free_port() if server is None else server.server_address[1]
    saved = os.environ.get(containerhealthcheck.PORT_FILE_ENV)
    stderr = io.StringIO()
    try:
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "port"
            if content is not None:
                path.write_bytes(content.replace(b"{port}", str(port).encode("ascii")))
            if variable == "unset":
                os.environ.pop(containerhealthcheck.PORT_FILE_ENV, None)
            else:
                named = folder if variable == "folder" else str(path)
                os.environ[containerhealthcheck.PORT_FILE_ENV] = named
            with contextlib.redirect_stderr(stderr):
                code = containerhealthcheck.main()
            text = stderr.getvalue().replace(folder, _FOLDER)
    finally:
        if server is not None:
            server.shutdown()
            server.server_close()
        if saved is None:
            os.environ.pop(containerhealthcheck.PORT_FILE_ENV, None)
        else:
            os.environ[containerhealthcheck.PORT_FILE_ENV] = saved
    return {"status": code, "stderr": text}


def _scripted(answers: list[bytes]) -> tuple[socket.socket, int, list[bytes]]:
    """A server answering its n-th connection with ``answers[n]`` (the last one again).

    It reads each request head, writes the answer (``{port}`` replaced by its port) and
    closes the connection.
    """
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen(16)
    port: int = listener.getsockname()[1]
    seen: list[bytes] = []

    def run() -> None:
        count = 0
        while True:
            try:
                connection, _ = listener.accept()
            except OSError:
                return
            with connection:
                head = b""
                while b"\r\n\r\n" not in head:
                    chunk = connection.recv(4096)
                    if not chunk:
                        break
                    head += chunk
                seen.append(head.replace(str(port).encode("ascii"), b"{port}"))
                answer = answers[min(count, len(answers) - 1)]
                count += 1
                connection.sendall(answer.replace(b"{port}", str(port).encode("ascii")))

    threading.Thread(target=run, daemon=True).start()
    return listener, port, seen


def answers(script: list[bytes]) -> dict[str, Any]:
    """Run the probe against a server that answers with the bytes of ``script``.

    ``{free}`` in an answer is a port nothing listens on.

    Args:
        script: The answer to each connection in turn (the last one repeated).

    Returns:
        ``status`` and ``stderr``, or ``status`` 1 and ``uncaught`` (the class of an
        exception ``main`` does not catch: Python ends with its traceback), and
        ``requests``, the heads the server received (``{port}`` for its port).
    """
    free = str(_free_port()).encode("ascii")
    listener, port, seen = _scripted([answer.replace(b"{free}", free) for answer in script])
    saved = os.environ.get(containerhealthcheck.PORT_FILE_ENV)
    stderr = io.StringIO()
    result: dict[str, Any]
    try:
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "port"
            path.write_text(str(port), encoding="utf-8")
            os.environ[containerhealthcheck.PORT_FILE_ENV] = str(path)
            try:
                with contextlib.redirect_stderr(stderr):
                    code = containerhealthcheck.main()
                result = {"status": code, "stderr": stderr.getvalue()}
            except Exception as error:  # noqa: BLE001 - recorded, Python's traceback
                result = {"status": 1, "uncaught": type(error).__name__}
    finally:
        listener.close()
        if saved is None:
            os.environ.pop(containerhealthcheck.PORT_FILE_ENV, None)
        else:
            os.environ[containerhealthcheck.PORT_FILE_ENV] = saved
    result["requests"] = [head.decode("latin-1") for head in seen]
    return result


def _answer(status: bytes, headers: bytes = b"", body: bytes = b"") -> bytes:
    """An HTTP/1.1 answer with ``Content-Length`` of ``body``."""
    length = str(len(body)).encode("ascii")
    return (
        b"HTTP/1.1 "
        + status
        + b"\r\n"
        + headers
        + b"Content-Length: "
        + length
        + b"\r\n\r\n"
        + body
    )


def _redirect(status: bytes, location: bytes) -> bytes:
    return _answer(status, b"Location: " + location + b"\r\n")


def publish_port(port: int, name: Optional[str]) -> dict[str, Any]:
    """Publish ``port`` to ``name`` below a new folder.

    Args:
        port: The port.
        name: The file relative to the folder, ``None``: the variable is unset.

    Returns:
        ``files``: path (relative), content and mode of every file in the folder
        afterwards.
    """
    saved = os.environ.get(containerhealthcheck.PORT_FILE_ENV)
    try:
        with tempfile.TemporaryDirectory() as folder:
            if name is None:
                os.environ.pop(containerhealthcheck.PORT_FILE_ENV, None)
            else:
                os.environ[containerhealthcheck.PORT_FILE_ENV] = str(Path(folder) / name)
            containerhealthcheck.publish_port(port)
            files = sorted(
                [
                    str(path.relative_to(folder)),
                    path.read_text("utf-8"),
                    oct(path.stat().st_mode & 0o777),
                ]
                for path in Path(folder).rglob("*")
                if path.is_file()
            )
    finally:
        if saved is None:
            os.environ.pop(containerhealthcheck.PORT_FILE_ENV, None)
        else:
            os.environ[containerhealthcheck.PORT_FILE_ENV] = saved
    return {"files": files}


def record() -> list[Case]:
    """Record the cases of the container health check."""
    probe = Case(
        "http/healthcheck/main",
        main,
        "The probe: the variable, the port file (missing, a folder, not a number, out of "
        "range, not UTF-8, white space around), the answer (200, another success, an "
        "error status, nothing listening).",
    )
    probe.call("healthy", b"{port}", 200, "file")
    probe.call("healthy with white space", b" {port}\n", 200, "file")
    probe.call("another success", b"{port}", 204, "file")
    probe.call("not found", b"{port}", 404, "file")
    probe.call("unavailable", b"{port}", 503, "file")
    probe.call("nothing listens", b"{port}", None, "file")
    probe.call("variable unset", None, None, "unset")
    probe.call("no port file", None, None, "file")
    probe.call("port file is a folder", None, None, "folder")
    probe.call("not a number", b"abc\r\n", None, "file")
    probe.call("long text", b"x" * 300, None, "file")
    probe.call("empty file", b"", None, "file")
    probe.call("port zero", b"0", None, "file")
    probe.call("port too high", b"65536", None, "file")
    probe.call("negative port", b"-1", None, "file")
    probe.call("not utf-8", b"\xff80", None, "file")
    probe.call("too many digits", b"1" * 4301, None, "file")
    scripted = Case(
        "http/healthcheck/answers",
        answers,
        "The answer as http.client reads it and the redirects urllib's opener follows: "
        "100 Continue skipped, the reason as Latin-1, the forms of the status line, "
        "301/302/303/307/308 with Location or URI, relative and absolute targets, the "
        "limits of 4 visits of one URL and 10 redirects, the body of a redirect read.",
    )
    ok = _answer(b"200 OK")
    for name, script in [
        ("continue then ok", [b"HTTP/1.1 100 Continue\r\n\r\n" + ok]),
        (
            "two continues with a header then ok",
            [b"HTTP/1.1 100 Continue\r\nX: y\r\n\r\nHTTP/1.1 100 Continue\r\n\r\n" + ok],
        ),
        ("continue then unavailable", [b"HTTP/1.1 100 Continue\r\n\r\n" + _answer(b"503 Busy")]),
        ("continue then close", [b"HTTP/1.1 100 Continue\r\n\r\n"]),
        ("early hints then ok", [b"HTTP/1.1 103 Early Hints\r\n\r\n" + ok]),
        ("latin-1 reason", [_answer("503 Café".encode("latin-1"))]),
        ("utf-8 reason", [_answer("503 Café".encode("utf-8"))]),
        ("no reason", [b"HTTP/1.1 503\r\nContent-Length: 0\r\n\r\n"]),
        ("reason with spaces", [_answer(b"500 Very  Bad  ")]),
        ("http 1.0", [b"HTTP/1.0 200 OK\r\n\r\n"]),
        ("line feeds only", [b"HTTP/1.1 200 OK\nContent-Length: 0\n\n"]),
        ("tabs in the status line", [b"HTTP/1.1\t200\tOK\r\n\r\n"]),
        ("status with sign", [b"HTTP/1.1 +200 OK\r\n\r\n"]),
        ("status with underscore", [b"HTTP/1.1 2_00 OK\r\n\r\n"]),
        ("status alone", [b"HTTP/1.1 200\r\n\r\n"]),
        ("closed in the headers", [b"HTTP/1.1 200 OK\r\nX: y\r\n"]),
        ("ok with a short body", [b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc"]),
        ("closed at once", [b""]),
        ("version 2", [b"HTTP/2 200 OK\r\n\r\n"]),
        ("not http", [b"garbage\r\n\r\n"]),
        ("status 99", [b"HTTP/1.1 099 X\r\n\r\n"]),
        ("status 1000", [b"HTTP/1.1 1000 X\r\n\r\n"]),
        ("302 to a relative path", [_redirect(b"302 Found", b"/ok"), ok]),
        ("301", [_redirect(b"301 Moved Permanently", b"/ok"), ok]),
        ("303", [_redirect(b"303 See Other", b"/ok"), ok]),
        ("307", [_redirect(b"307 Temporary Redirect", b"/ok"), ok]),
        ("308", [_redirect(b"308 Permanent Redirect", b"/ok"), ok]),
        ("300 not followed", [_redirect(b"300 Multiple Choices", b"/ok"), ok]),
        ("305 not followed", [_redirect(b"305 Use Proxy", b"/ok"), ok]),
        ("302 without location", [_answer(b"302 Found")]),
        ("302 with uri", [_answer(b"302 Found", b"URI: /ok\r\n"), ok]),
        ("302 lower case location", [_answer(b"302 Found", b"location: /ok\r\n"), ok]),
        ("302 two locations", [_answer(b"302 Found", b"Location: /one\r\nLocation: /two\r\n"), ok]),
        ("302 absolute", [_redirect(b"302 Found", b"http://127.0.0.1:{port}/abs"), ok]),
        ("302 host without path", [_redirect(b"302 Found", b"http://127.0.0.1:{port}"), ok]),
        ("302 relative to the folder", [_redirect(b"302 Found", b"ok"), ok]),
        ("302 dot segments", [_redirect(b"302 Found", b"../a/./b/../c"), ok]),
        ("302 space and latin-1", [_redirect(b"302 Found", "/a b/é".encode("latin-1")), ok]),
        ("302 query and fragment", [_redirect(b"302 Found", b"/a?x=1#f"), ok]),
        ("302 query only", [_redirect(b"302 Found", b"?x=1"), ok]),
        ("302 to a file url", [_redirect(b"302 Found", b"file:///etc/passwd")]),
        ("302 to a mail url", [_redirect(b"302 Found", b"mailto:someone")]),
        ("302 to not found", [_redirect(b"302 Found", b"/x"), _answer(b"404 Not Found")]),
        ("302 to no content", [_redirect(b"302 Found", b"/x"), _answer(b"204 No Content")]),
        ("302 to nothing listening", [_redirect(b"302 Found", b"http://127.0.0.1:{free}/")]),
        ("302 to itself", [_redirect(b"302 Found", b"/v1/health")]),
        ("302 chain of ten", [_redirect(b"302 Found", b"/a%d" % i) for i in range(10)] + [ok]),
        ("302 chain of eleven", [_redirect(b"302 Found", b"/a%d" % i) for i in range(11)] + [ok]),
        ("302 with a body", [_answer(b"302 Found", b"Location: /ok\r\n", b"moved"), ok]),
        (
            "302 with a chunked body",
            [
                b"HTTP/1.1 302 Found\r\nLocation: /ok\r\nTransfer-Encoding: chunked\r\n\r\n"
                b"3\r\nabc\r\n0\r\n\r\n",
                ok,
            ],
        ),
        (
            "302 with a body until close",
            [b"HTTP/1.1 302 Found\r\nLocation: /ok\r\n\r\nmoved", ok],
        ),
        (
            "302 with a short body",
            [b"HTTP/1.1 302 Found\r\nLocation: /ok\r\nContent-Length: 10\r\n\r\nabc", ok],
        ),
    ]:
        scripted.call(name, list(script))
    publish = Case(
        "http/healthcheck/publish_port",
        publish_port,
        "Publishing the port: nothing without the variable, the folders made, the file "
        "replaced atomically, no temporary file left.",
    )
    publish.call("unset", 8503, None)
    publish.call("in the folder", 8503, "port")
    publish.call("nested folders", 8504, "a/b/port")
    publish.call("trailing slash", 8505, "port/")
    publish.call("empty and dot parts", 8506, "a//./b/port")
    publish.call("folder with a trailing slash", 8507, "c/port//")
    return [probe, scripted, publish]
