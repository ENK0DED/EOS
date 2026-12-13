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


def publish_port(port: int, name: Optional[str]) -> dict[str, Any]:
    """Publish ``port`` to ``name`` below a new folder.

    Args:
        port: The port.
        name: The file relative to the folder, ``None``: the variable is unset.

    Returns:
        ``files``: path (relative) and content of every file in the folder afterwards.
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
                [str(path.relative_to(folder)), path.read_text("utf-8")]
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
    publish = Case(
        "http/healthcheck/publish_port",
        publish_port,
        "Publishing the port: nothing without the variable, the folders made, the file "
        "replaced atomically, no temporary file left.",
    )
    publish.call("unset", 8503, None)
    publish.call("in the folder", 8503, "port")
    publish.call("nested folders", 8504, "a/b/port")
    return [probe, publish]
