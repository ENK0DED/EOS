r"""Send raw HTTP/1.1 bytes to two servers and compare what they answer on the wire.

The REST cases (``replay.py``) send well-formed requests, one per connection, and compare
status, headers and body. What the HTTP server of the reference (uvicorn 0.58 with
httptools 0.8, i.e. llhttp) does with the bytes of a connection is not in them: malformed
request heads, framing of request bodies, ``Expect: 100-continue``, keep-alive and
pipelining, ``connection: close``. This client sends each probe of ``PROBES`` as raw bytes
on a new connection, reads until the server closes the connection or stays silent for
``QUIET`` seconds, and compares the raw answers of a reference server and a server under
test, with the ``date`` and ``server`` header lines blanked (the wall clock and the name
of the server, which the cases ignore as well).

Usage, from the repository root with the environment outside the workspace::

    uv run --frozen --no-sync python -m parity.rest.wire \
        --launch 'python -m parity.rest.serve --port {port}' \
        --against '<command that starts the server under test on {port}>'

Both servers start from the set-up of the case ``a/docs`` (an empty root, default
settings). Without ``--against`` the answers of the reference are printed.

The answers of the reference are kept in ``ANSWERS`` (``--record``), so that a server
can be compared without starting the reference (``--check``), and the Rust tests of
``eos-http`` replay them in process::

    uv run --frozen --no-sync python -m parity.rest.wire \
        --launch 'python -m parity.rest.serve --port {port}' --record
    uv run --frozen --no-sync python -m parity.rest.wire --check \
        --against '<command that starts the server under test on {port}>'
"""

from __future__ import annotations

import argparse
import base64
import json
import re
import shlex
import socket
import subprocess  # noqa: S404 - starts the servers to compare
import sys
import tempfile
import time
import zlib
from pathlib import Path
from typing import Optional

from parity.rest import format as fmt
from parity.rest import replay
from parity.rest import scenario as scenario_module

# Seconds without new bytes after which an answer counts as complete.
QUIET = 0.6
# Seconds a probe may take in all.
LIMIT = 15.0

_HOST = b"Host: localhost:8503\r\n"

# The recorded answers of the reference to every probe (``--record``).
ANSWERS = Path(__file__).with_name("wireanswers.json")
_FORMAT = "eos-wire/1"

# (label, bytes sent at once). Every probe uses paths that the framework answers alone
# (catch-all routes, documentation, 405), so that a server without the handlers of EOS
# can be compared.
PROBES: list[tuple[str, bytes]] = [
    ("plain get", b"GET /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("unknown method", b"FOO /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("lower case method", b"get /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("patch", b"PATCH /v1/health HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("propfind", b"PROPFIND /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("garbage", b"garbage\r\n\r\n"),
    ("http 1.0 without host", b"GET /nope HTTP/1.0\r\n\r\n"),
    ("http 1.1 without host", b"GET /nope HTTP/1.1\r\n\r\n"),
    ("http 1.0 keep-alive", b"GET /nope HTTP/1.0\r\nConnection: keep-alive\r\n" + _HOST + b"\r\n"),
    ("connection close", b"GET /nope HTTP/1.1\r\nConnection: close\r\n" + _HOST + b"\r\n"),
    ("http 2.0", b"GET /nope HTTP/2.0\r\n" + _HOST + b"\r\n"),
    ("http 1.2", b"GET /nope HTTP/1.2\r\n" + _HOST + b"\r\n"),
    ("space in header name", b"GET /nope HTTP/1.1\r\n" + _HOST + b"Bad Name: x\r\n\r\n"),
    ("space before colon", b"GET /nope HTTP/1.1\r\nHost : localhost:8503\r\n\r\n"),
    ("header without colon", b"GET /nope HTTP/1.1\r\n" + _HOST + b"NoColon\r\n\r\n"),
    ("bare LF", b"GET /nope HTTP/1.1\nHost: localhost:8503\n\n"),
    ("obs-fold", b"GET /nope HTTP/1.1\r\n" + _HOST + b"X-A: a\r\n b\r\n\r\n"),
    ("control in value", b"GET /nope HTTP/1.1\r\n" + _HOST + b"X-A: a\x01b\r\n\r\n"),
    ("tab and spaces around value", b"GET /nope HTTP/1.1\r\nHost: \t localhost:8503 \t\r\n\r\n"),
    ("two hosts", b"GET /nope HTTP/1.1\r\nHost: localhost:8503\r\nHost: evil.example\r\n\r\n"),
    ("invalid host", b"GET /nope HTTP/1.1\r\nHost: local host\r\n\r\n"),
    ("non-ASCII in path", b"GET /\xc3\xa4 HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("non-ASCII in query", b"GET /nope?a=\xc3\xa4 HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("latin-1 header value", b"GET /nope HTTP/1.1\r\n" + _HOST + b"X-A: \xe4\r\n\r\n"),
    ("percent forms", b"GET /a%2Fb%20c%zz%C3%A4%FF HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("newline inside path", b"GET /a%0Ab HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("newline at the end", b"GET /nope%0A HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("NUL in path", b"GET /a%00b HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("question mark encoded", b"GET /a%3Fb%23c HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("fragment", b"GET /nope?x=1#frag HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("absolute form", b"GET http://evil.example:9/nope?x=1 HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("asterisk", b"OPTIONS * HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("empty path", b"GET ?x=1 HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("double slash", b"GET //nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("connect", b"CONNECT localhost:8503 HTTP/1.1\r\n" + _HOST + b"\r\n"),
    (
        "upgrade websocket",
        b"GET /nope HTTP/1.1\r\n" + _HOST + b"Connection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
    ),
    (
        "upgrade h2c",
        b"GET /nope HTTP/1.1\r\n" + _HOST + b"Connection: Upgrade\r\nUpgrade: h2c\r\n\r\n",
    ),
    (
        "body with content-length",
        b"PUT /nope HTTP/1.1\r\n" + _HOST + b"Content-Length: 5\r\n\r\nhello",
    ),
    (
        "body shorter than content-length",
        b"PUT /nope HTTP/1.1\r\n" + _HOST + b"Content-Length: 9\r\n\r\nhello",
    ),
    ("invalid content-length", b"PUT /nope HTTP/1.1\r\n" + _HOST + b"Content-Length: abc\r\n\r\n"),
    ("negative content-length", b"PUT /nope HTTP/1.1\r\n" + _HOST + b"Content-Length: -1\r\n\r\n"),
    (
        "two content-lengths",
        b"PUT /nope HTTP/1.1\r\n" + _HOST + b"Content-Length: 1\r\nContent-Length: 1\r\n\r\nx",
    ),
    (
        "chunked body",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Transfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
    ),
    (
        "chunk extension and trailer",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Transfer-Encoding: chunked\r\n\r\n5;x=y\r\nhello\r\n0\r\nX-T: 1\r\n\r\n",
    ),
    (
        "bad chunk size",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Transfer-Encoding: chunked\r\n\r\nzz\r\nhello\r\n0\r\n\r\n",
    ),
    (
        "chunked and content-length",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Transfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
    ),
    (
        "gzip transfer-encoding",
        b"PUT /nope HTTP/1.1\r\n" + _HOST + b"Transfer-Encoding: gzip\r\n\r\n",
    ),
    (
        "expect continue, no body read",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Expect: 100-continue\r\nContent-Length: 5\r\n\r\nhello",
    ),
    (
        "expect other",
        b"PUT /nope HTTP/1.1\r\n" + _HOST + b"Expect: something\r\nContent-Length: 0\r\n\r\n",
    ),
    (
        "pipelined",
        b"GET /site-map HTTP/1.1\r\n"
        + _HOST
        + b"\r\nHEAD /docs HTTP/1.1\r\n"
        + _HOST
        + b"\r\nGET /nope HTTP/1.1\r\n"
        + _HOST
        + b"Connection: close\r\n\r\n",
    ),
    (
        "pipelined after a body",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Content-Length: 3\r\n\r\nabcGET /site-map HTTP/1.1\r\n"
        + _HOST
        + b"\r\n",
    ),
    ("pipelined after garbage", b"GET /site-map HTTP/1.1\r\n" + _HOST + b"\r\ngarbage\r\n\r\n"),
    ("head", b"HEAD /docs HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("head of a 404 page", b"HEAD /v1/nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("patch of docs", b"PATCH /docs HTTP/1.1\r\n" + _HOST + b"\r\n"),
    (
        "forwarded proto",
        b"GET /nope HTTP/1.1\r\n"
        + _HOST
        + b"X-Forwarded-Proto: https\r\nX-Forwarded-For: 10.0.0.1\r\n\r\n",
    ),
    (
        "forwarded host",
        b"GET /nope HTTP/1.1\r\n" + _HOST + b"X-Forwarded-Host: evil.example\r\n\r\n",
    ),
    ("long header", b"GET /nope HTTP/1.1\r\n" + _HOST + b"X-Long: " + b"a" * 100_000 + b"\r\n\r\n"),
    (
        "many headers",
        b"GET /nope HTTP/1.1\r\n"
        + _HOST
        + b"".join(b"X-%d: v\r\n" % index for index in range(300))
        + b"\r\n",
    ),
    ("long path", b"GET /" + b"a" * 70_000 + b" HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("empty request", b""),
    ("only CRLF before request", b"\r\n\r\nGET /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("incomplete head", b"GET /nope HTTP/1.1\r\n" + _HOST),
    ("query method", b"QUERY /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("rtsp method", b"DESCRIBE /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("source method", b"SOURCE /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("pri method", b"PRI /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("m-search method", b"M-SEARCH /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("trace method", b"TRACE /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("http 0.9", b"GET /nope HTTP/0.9\r\n" + _HOST + b"\r\n"),
    ("http 3.0", b"GET /nope HTTP/3.0\r\n" + _HOST + b"\r\n"),
    ("http 1.10", b"GET /nope HTTP/1.10\r\n" + _HOST + b"\r\n"),
    ("lower case http", b"GET /nope http/1.1\r\n" + _HOST + b"\r\n"),
    ("two spaces after method", b"GET  /nope HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("no version", b"GET /nope\r\n" + _HOST + b"\r\n"),
    ("bare LF after headers", b"GET /nope HTTP/1.1\r\n" + _HOST + b"\n"),
    ("bare CR", b"GET /nope HTTP/1.1\r\nX-A: a\rb\r\n" + _HOST + b"\r\n"),
    (
        "websocket with key",
        b"GET /nope HTTP/1.1\r\n"
        + _HOST
        + b"Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
    ),
    (
        "websocket without connection",
        b"GET /nope HTTP/1.1\r\n" + _HOST + b"Upgrade: websocket\r\n\r\n",
    ),
    (
        "content-length with spaces",
        b"PUT /nope HTTP/1.1\r\n" + _HOST + b"Content-Length:  1 \r\n\r\nx",
    ),
    ("content-length plus", b"PUT /nope HTTP/1.1\r\n" + _HOST + b"Content-Length: +1\r\n\r\nx"),
    (
        "content-length huge",
        b"PUT /nope HTTP/1.1\r\n" + _HOST + b"Content-Length: 99999999999999999999999\r\n\r\nx",
    ),
    (
        "chunked upper case",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Transfer-Encoding: CHUNKED\r\n\r\n1\r\nx\r\n0\r\n\r\n",
    ),
    (
        "gzip then chunked",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Transfer-Encoding: gzip, chunked\r\n\r\n1\r\nx\r\n0\r\n\r\n",
    ),
    (
        "chunked then gzip",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Transfer-Encoding: chunked, gzip\r\n\r\n1\r\nx\r\n0\r\n\r\n",
    ),
    (
        "chunk without CRLF after data",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Transfer-Encoding: chunked\r\n\r\n1\r\nxy\r\n0\r\n\r\n",
    ),
    (
        "chunk size upper hex",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Transfer-Encoding: chunked\r\n\r\nA\r\n0123456789\r\n0\r\n\r\n",
    ),
    (
        "chunk size with space",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Transfer-Encoding: chunked\r\n\r\n1 \r\nx\r\n0\r\n\r\n",
    ),
    ("empty header value", b"GET /nope HTTP/1.1\r\n" + _HOST + b"X-A:\r\n\r\n"),
    ("underscore in header name", b"GET /nope HTTP/1.1\r\n" + _HOST + b"X_A: 1\r\n\r\n"),
    (
        "get with a body",
        b"GET /nope HTTP/1.1\r\n"
        + _HOST
        + b"Content-Length: 2\r\n\r\nabGET /site-map HTTP/1.1\r\n"
        + _HOST
        + b"\r\n",
    ),
    (
        "pipelined two gets",
        b"GET /site-map HTTP/1.1\r\n" + _HOST + b"\r\nGET /site-map HTTP/1.1\r\n" + _HOST + b"\r\n",
    ),
    (
        "pipelined put then get",
        b"PUT /nope HTTP/1.1\r\n"
        + _HOST
        + b"Content-Length: 0\r\n\r\nGET /site-map HTTP/1.1\r\n"
        + _HOST
        + b"\r\n",
    ),
    (
        "request after connection close",
        b"GET /site-map HTTP/1.1\r\n"
        + _HOST
        + b"Connection: close\r\n\r\nGET /site-map HTTP/1.1\r\n"
        + _HOST
        + b"\r\n",
    ),
    (
        "request after http 1.0",
        b"GET /site-map HTTP/1.0\r\n" + _HOST + b"\r\nGET /site-map HTTP/1.1\r\n" + _HOST + b"\r\n",
    ),
    (
        "CRLF after connection close",
        b"GET /site-map HTTP/1.1\r\n" + _HOST + b"Connection: close\r\n\r\n\r\n",
    ),
    (
        "garbage after connection close",
        b"GET /site-map HTTP/1.1\r\n" + _HOST + b"Connection: close\r\n\r\ngarbage\r\n\r\n",
    ),
    (
        "expect continue with a body route",
        b"PUT /v1/config/x HTTP/1.1\r\n"
        + _HOST
        + b"Expect: 100-continue\r\nContent-Type: application/json\r\nContent-Length: 1\r\n\r\n",
    ),
    (
        "expect continue on a 405",
        b"PATCH /docs HTTP/1.1\r\n" + _HOST + b"Expect: 100-continue\r\nContent-Length: 5\r\n\r\n",
    ),
    ("tab in url", b"GET /a\tb HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("DEL in url", b"GET /a\x7fb HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("brackets and quotes in url", b'GET /a[b]"c"{d}|e^f`g HTTP/1.1\r\n' + _HOST + b"\r\n"),
    ("query with question marks", b"GET /nope?a=1?b#c?d HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("absolute without path", b"GET http://evil.example HTTP/1.1\r\n" + _HOST + b"\r\n"),
    ("absolute with userinfo", b"GET http://u:p@evil.example/x HTTP/1.1\r\n" + _HOST + b"\r\n"),
]

_VOLATILE = re.compile(rb"(?im)^(date|server): [^\r\n]*\r\n")


def exchange(host: str, port: int, data: bytes) -> bytes:
    """Send ``data`` on a new connection; the bytes answered until close or quiet."""
    answer = b""
    deadline = time.monotonic() + LIMIT
    with socket.create_connection((host, port), timeout=QUIET) as connection:
        if data:
            connection.sendall(data)
        while time.monotonic() < deadline:
            try:
                chunk = connection.recv(65536)
            except TimeoutError:
                break
            except ConnectionResetError:
                answer += b"<reset>"
                break
            if not chunk:
                answer += b"<closed>"
                break
            answer += chunk
    return answer


_LENGTH = re.compile(rb"(?im)^content-length: (\d+)\r\n(?:[^\r\n]+\r\n)*\r\n")


def normalized(answer: bytes, port: int) -> bytes:
    """The answer with the ``date`` and ``server`` lines and the port blanked.

    A request without a valid ``host`` makes Starlette name the address the server
    listens on, which holds the port of each server: ``:<port>/`` is written
    ``:{port}/``, and the ``content-length`` of a body that holds it is the length with
    ``{port}`` in place of the port.
    """
    answer = _VOLATILE.sub(lambda match: match.group(1).lower() + b": *\r\n", answer)
    marker = b":%d/" % port

    def length(match: re.Match[bytes]) -> bytes:
        size = int(match.group(1))
        count = answer[match.end() : match.end() + size].count(marker)
        written = size + count * (len(b":{port}/") - len(marker))
        start = match.start(1) - match.start()
        whole = match.group(0)
        return whole[:start] + str(written).encode("ascii") + whole[start + len(match.group(1)) :]

    answer = _LENGTH.sub(length, answer)
    return answer.replace(marker, b":{port}/")


def _start(command: str, root: Path) -> tuple[subprocess.Popen[bytes], int]:
    document = fmt.load("a/docs")
    environment = replay.target_environment(scenario_module.prepare_root(document["setup"], root))
    port = replay._free_port()
    process = subprocess.Popen(  # noqa: S603 - the command the user gave
        shlex.split(command.replace("{port}", str(port))),
        env=environment,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        cwd=fmt.GOLDEN.parents[2],
    )
    failed = replay._wait_for_port("127.0.0.1", port, process)
    if failed:
        process.kill()
        raise SystemExit(failed)
    return process, port


def answers(command: str, scratch: Path, labels: Optional[set[str]]) -> dict[str, bytes]:
    """Start a server with ``command`` and collect its answer to every probe."""
    process, port = _start(command, scratch)
    try:
        return {
            label: normalized(exchange("127.0.0.1", port, data), port)
            for label, data in PROBES
            if labels is None or label in labels
        }
    finally:
        process.terminate()
        try:
            process.wait(timeout=60)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def write_answers(path: Path, recorded: dict[str, bytes]) -> None:
    """Write the answers of the reference, with the bytes of each probe."""
    sent = dict(PROBES)
    document = {
        "format": _FORMAT,
        "description": (
            "Answers of the reference server (uvicorn 0.58, httptools 0.8) to the raw "
            "probes of parity/rest/wire.py, date and server lines blanked, the port and "
            "the length of a body holding it normalized; the bytes "
            "sent and the answer zlib-compressed, in base64."
        ),
        "probes": [
            {
                "label": label,
                "sent_zlib": base64.b64encode(zlib.compress(sent[label], 9)).decode("ascii"),
                "answer_zlib": base64.b64encode(zlib.compress(answer, 9)).decode("ascii"),
            }
            for label, answer in recorded.items()
        ],
    }
    path.write_text(json.dumps(document, indent=1) + "\n", encoding="utf-8")


def read_answers(path: Path) -> dict[str, bytes]:
    """The recorded answers by label."""
    document = json.loads(path.read_text(encoding="utf-8"))
    if document.get("format") != _FORMAT:
        raise SystemExit(f"{path}: not a file of format {_FORMAT}")
    return {
        item["label"]: zlib.decompress(base64.b64decode(item["answer_zlib"]))
        for item in document["probes"]
    }


def main(arguments: Optional[list[str]] = None) -> int:
    """Compare (or print, or record) the answers; returns 1 if any probe differs."""
    parser = argparse.ArgumentParser(prog="python -m parity.rest.wire", description=__doc__)
    parser.add_argument("--launch", help="command of the reference, with {port}")
    parser.add_argument("--against", help="command of the server under test, with {port}")
    parser.add_argument("--probe", action="append", help="only this probe (repeatable)")
    parser.add_argument(
        "--record", action="store_true", help=f"write the answers of --launch to {ANSWERS.name}"
    )
    parser.add_argument(
        "--check", action="store_true", help=f"compare --against with {ANSWERS.name}"
    )
    options = parser.parse_args(sys.argv[1:] if arguments is None else arguments)
    labels = set(options.probe) if options.probe else None
    if options.check == bool(options.launch):
        parser.error("give --launch or --check")
    if options.record and (options.check or options.against or labels):
        parser.error("--record takes --launch alone")
    if options.check and not options.against:
        parser.error("--check needs --against")
    with tempfile.TemporaryDirectory(prefix="eos-rest-wire-") as scratch:
        if options.check:
            recorded = read_answers(ANSWERS)
            reference = {
                label: answer
                for label, answer in recorded.items()
                if labels is None or label in labels
            }
        else:
            reference = answers(options.launch, Path(scratch) / "reference", labels)
        if options.record:
            write_answers(ANSWERS, reference)
            print(f"wire: {len(reference)} answers written to {ANSWERS}")
            return 0
        if not options.against:
            for label, answer in reference.items():
                print(f"--- {label}\n{answer[:600]!r}")
            return 0
        tested = answers(options.against, Path(scratch) / "tested", set(reference))
    differing = [label for label in reference if reference[label] != tested.get(label)]
    for label in reference:
        state = "DIFFERS" if label in differing else "same"
        print(f"{state}: {label}")
        if label in differing:
            print(f"    reference: {reference[label][:400]!r}")
            print(f"    tested:    {tested.get(label, b'')[:400]!r}")
    print(f"wire: {len(reference)} probes, {len(differing)} differ")
    return 1 if differing else 0


if __name__ == "__main__":
    sys.exit(main())
