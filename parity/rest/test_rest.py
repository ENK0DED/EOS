"""Tests of the REST golden cases: format, coverage, determinism and the replay client."""

import copy
import json
import re
import subprocess  # noqa: S404 - runs the recorder with fixed arguments
import sys
from pathlib import Path
from typing import Any

import pytest

from parity.rest import format as fmt
from parity.rest import replay
from parity.rest.cases import scenarios

ROOT = Path(__file__).resolve().parents[2]

# One case of every group: recorded twice by the determinism test, replayed on a port.
SAMPLE = ("a/health", "b/config", "c/migration", "d/measurement", "e/run", "f/optimize")
SERVE = f"{sys.executable} -m parity.rest.serve --port {{port}}"


def _record(*arguments: str) -> subprocess.CompletedProcess[str]:
    """Run the recorder in a new process."""
    return subprocess.run(  # noqa: S603 - fixed arguments, no shell
        [sys.executable, "-m", "parity.rest.record", *arguments],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )


def _operations() -> list[tuple[str, str]]:
    """The operations of the recorded ``/openapi.json`` (method, path template)."""
    for exchange in fmt.load("a/docs")["exchanges"]:
        if (
            exchange["request"]["method"] == "GET"
            and exchange["request"]["target"] == "/openapi.json"
        ):
            spec = json.loads(fmt.decode_bytes(exchange["response"]["body"], ""))
            return [
                (method.upper(), path)
                for path, item in spec["paths"].items()
                for method in item
                if method in {"get", "put", "post", "delete", "patch"}
            ]
    raise AssertionError("a/docs has no /openapi.json exchange")


class TestFormat:
    """Every case file is a valid case, written as the recorder writes it."""

    def test_every_file_reads_and_is_written_as_the_recorder_writes_it(self) -> None:
        names = fmt.case_names()
        assert names
        for name in names:
            text = fmt.case_path(name).read_text(encoding="ascii")
            document = fmt.loads(text, name)
            assert document["case"] == name
            assert fmt.dumps(document) == text, name

    def test_every_scenario_has_its_file_and_every_file_its_scenario(self) -> None:
        assert sorted(scenario.name for scenario in scenarios()) == fmt.case_names()

    @pytest.mark.parametrize(
        "data",
        [b"", b'{"a":1}', "Grüße".encode(), bytes(range(256)), b"x" * (fmt.TEXT_LIMIT + 1)],
    )
    def test_bytes_round_trip(self, data: bytes) -> None:
        assert fmt.decode_bytes(fmt.encode_bytes(data, ""), "") == data

    def test_the_package_folder_is_a_placeholder_that_stays(self) -> None:
        stored = fmt.encode_bytes(b"in /opt/eos/akkudoktoreos/data", "", "/opt/eos/akkudoktoreos")
        assert stored == {"text": "in @EOS_PARITY_PACKAGE@/data"}
        assert fmt.decode_bytes(stored, "/srv/y") == b"in @EOS_PARITY_PACKAGE@/data"

    def test_the_root_is_a_placeholder(self) -> None:
        stored = fmt.encode_bytes(b'{"path":"/data/x/root/output"}', "/data/x/root")
        assert stored == {"text": '{"path":"@EOS_PARITY_ROOT@/output"}'}
        assert fmt.decode_bytes(stored, "/srv/y") == b'{"path":"/srv/y/output"}'

    def test_compressed_bytes_must_match_their_digest(self) -> None:
        stored = fmt.encode_bytes(bytes(range(256)), "")
        stored["size"] += 1
        with pytest.raises(fmt.FormatError):
            fmt.decode_bytes(stored, "")

    def test_an_unknown_key_is_refused(self) -> None:
        document = fmt.load("a/health")
        document["extra"] = 1
        with pytest.raises(fmt.FormatError):
            fmt.loads(json.dumps(document))

    def test_a_key_twice_is_refused(self) -> None:
        text = fmt.case_path("a/health").read_text(encoding="ascii")
        with pytest.raises(fmt.FormatError):
            fmt.loads(text.replace('{\n "format"', '{\n "format": "x",\n "format"', 1))


class TestCoverage:
    """The cases cover every operation of the OpenAPI document."""

    def test_the_openapi_document_has_the_operations_of_the_brief(self) -> None:
        operations = _operations()
        assert len(operations) == 75
        assert len({path for _, path in operations}) == 66

    def test_every_operation_has_a_successful_exchange(self) -> None:
        requests = [
            (exchange["request"]["method"], exchange["request"]["target"].split("?")[0])
            for name in fmt.case_names()
            for exchange in fmt.load(name)["exchanges"]
            if exchange["response"]["status"] < 300
        ]
        missing = []
        for method, path in _operations():
            pattern = re.compile("^" + re.sub(r"\\\{[^}]+\\\}", "[^/]+", re.escape(path)) + "$")
            if not any(sent == method and pattern.match(target) for sent, target in requests):
                missing.append(f"{method} {path}")
        assert missing == []


class TestDeterminism:
    """Recording twice gives the same bytes, and the bytes of the files."""

    def test_recording_twice_gives_the_files(self, tmp_path: Path) -> None:
        first, second = tmp_path / "first", tmp_path / "second"
        for folder in (first, second):
            outcome = _record("--out", str(folder), *SAMPLE)
            assert outcome.returncode == 0, outcome.stdout + outcome.stderr
        for name in SAMPLE:
            recorded = fmt.case_path(name, first).read_bytes()
            assert recorded == fmt.case_path(name, second).read_bytes(), name
            assert recorded == fmt.case_path(name).read_bytes(), name


class TestReplay:
    """The replay client against the Python reference on a port."""

    def test_the_reference_on_a_port_answers_as_recorded(self, tmp_path: Path) -> None:
        for name in SAMPLE:
            problems, log = replay.launch_case(
                fmt.load(name), "http://127.0.0.1:{port}", SERVE, tmp_path
            )
            assert problems == [], f"{name}: {problems}\n{log[-2000:]}"

    def test_a_changed_recording_shows_every_difference(self, tmp_path: Path) -> None:
        document: dict[str, Any] = copy.deepcopy(fmt.load("c/migration"))
        exchanges = document["exchanges"]
        exchanges[0]["response"]["status"] = 201
        exchanges[0]["response"]["headers"].append(["x-parity", "1"])
        body = json.loads(fmt.decode_bytes(exchanges[1]["response"]["body"], ""))
        body["20260916082030"]["version"] = "other"
        exchanges[1]["response"]["body"] = fmt.encode_bytes(json.dumps(body).encode(), "")
        save = next(exchange for exchange in exchanges if exchange["label"] == "save")
        save["files"] = {}
        problems, _ = replay.launch_case(document, "http://127.0.0.1:{port}", SERVE, tmp_path)
        text = "\n".join(problems)
        assert "config: status 200, recorded 201" in text
        assert "config: header x-parity: '1' missing" in text
        assert "backups: body differs at /20260916082030/version" in text
        assert "save: file EOS.config.json: changed, the recording did not change it" in text
        assert len(problems) == 4, text
