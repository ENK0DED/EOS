"""Tests of the wire probes (``parity/rest/wire.py``) and their recorded answers."""

from __future__ import annotations

import base64
import json
import zlib

from parity.rest import wire


def test_recorded_answers_belong_to_the_probes() -> None:
    """The recorded file holds one answer per probe, for the bytes the probe sends now."""
    document = json.loads(wire.ANSWERS.read_text(encoding="utf-8"))
    recorded = {
        item["label"]: zlib.decompress(base64.b64decode(item["sent_zlib"]))
        for item in document["probes"]
    }
    assert list(recorded) == [label for label, _ in wire.PROBES]
    assert recorded == dict(wire.PROBES)
    assert set(wire.read_answers(wire.ANSWERS)) == set(recorded)


def test_normalized_blanks_date_server_and_port() -> None:
    """``date`` and ``server`` lines of any case are blanked, the port is a placeholder."""
    answer = (
        b"HTTP/1.1 200 OK\r\ndate: Sun, 13 Dec 2026 10:00:00 GMT\r\nserver: uvicorn\r\n"
        b"Date: x\r\n\r\nhttp://127.0.0.1:4711/x"
    )
    assert wire.normalized(answer, 4711) == (
        b"HTTP/1.1 200 OK\r\ndate: *\r\nserver: *\r\ndate: *\r\n\r\nhttp://127.0.0.1:{port}/x"
    )
