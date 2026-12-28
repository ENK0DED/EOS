"""Tests of the REST golden cases: format, coverage, determinism and the replay client."""

import ast
import copy
import json
import os
import re
import shutil
import subprocess  # noqa: S404 - runs the recorder with fixed arguments
import sys
import urllib.parse
from pathlib import Path
from typing import Any, Optional

import pytest

from parity.rest import format as fmt
from parity.rest import replay, wattwerk
from parity.rest import scenario as scenario_module
from parity.rest.cases import scenarios

ROOT = Path(__file__).resolve().parents[2]

# One case of every group: recorded twice by the determinism test, replayed on a port.
SAMPLE = ("a/health", "b/config", "c/migration", "d/measurement", "e/run", "f/optimize")
SERVE = f"{sys.executable} -m parity.rest.serve --port {{port}}"


def _record(
    *arguments: str, environment: dict[str, str] | None = None, cwd: Path = ROOT
) -> subprocess.CompletedProcess[str]:
    """Run the recorder in a new process."""
    return subprocess.run(  # noqa: S603 - fixed arguments, no shell
        [sys.executable, "-m", "parity.rest.record", *arguments],
        cwd=cwd,
        env=environment,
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

    def test_a_recorded_content_length_is_the_length_of_the_stored_body(self) -> None:
        for name in fmt.case_names():
            for exchange in fmt.load(name)["exchanges"]:
                if exchange["request"]["method"] == "HEAD":
                    continue
                response = exchange["response"]
                stored = fmt.decode_bytes(response["body"], fmt.ROOT_TOKEN)
                lengths = [v for n, v in response["headers"] if n.lower() == "content-length"]
                assert lengths in ([], [str(len(stored))]), (name, exchange["label"])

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
        assert len(operations) == 80
        assert len({path for _, path in operations}) == 71

    def test_every_operation_has_a_successful_exchange(self) -> None:
        requests = [
            (exchange["request"]["method"], exchange["request"]["target"])
            for name in fmt.case_names()
            for exchange in fmt.load(name)["exchanges"]
            if exchange["response"]["status"] < 300
        ]
        credited = _credited(requests)
        assert [f"{m} {p}" for m, p in _operations() if (m, p) not in credited] == []

    def test_a_request_is_credited_to_the_first_route_only(self) -> None:
        # GET /v1/config/backup matches the static route and the greedy /v1/config/{path}
        # after it; the router gives it to the static one only.
        assert _credited([("GET", "/v1/config/backup")]) == {("GET", "/v1/config/backup")}
        assert _credited([("GET", "/v1/config/general/latitude/")]) == {
            ("GET", "/v1/config/{path}")
        }
        assert _credited([("GET", "/v1/energy-management/optimization/solution/X")]) == {
            ("GET", UNKNOWN_ALGORITHM)
        }


GREEDY = "/v1/config/{path}"
# The route of an unknown optimization algorithm: outside /openapi.json, before the PDF.
UNKNOWN_ALGORITHM = "/v1/energy-management/optimization/solution/{algorithm}"


def _credited(requests: list[tuple[str, str]]) -> set[tuple[str, str]]:
    """The routes that the requests (method, target) are given to.

    Each request goes to the first route in router order (the order of /openapi.json,
    plus the unknown-algorithm route outside it) whose method and path match.
    """
    order: list[tuple[str, str]] = []
    # The document groups by path: the greedy route stands where its PUT is registered.
    operations = sorted(_operations(), key=lambda operation: operation[1] == GREEDY)
    for operation in operations:
        if operation == ("GET", "/v1/energy-management/optimization/solution/GENETIC/pdf"):
            order.append(("GET", UNKNOWN_ALGORITHM))
        order.append(operation)
    patterns = [(method, path, _route_pattern(path)) for method, path in order]
    credited = set()
    for method, target in requests:
        path = urllib.parse.unquote(target.split("?")[0])
        for route_method, route, pattern in patterns:
            if route_method == method and pattern.match(path):
                credited.add((route_method, route))
                break
    return credited


def _route_pattern(path: str) -> re.Pattern[str]:
    """The paths a route template matches; ``/v1/config/{path}`` is greedy (``path:path``)."""
    segment = ".+" if path == GREEDY else "[^/]+"
    return re.compile("^" + re.sub(r"\\\{[^}]+\\\}", segment, re.escape(path)) + "$")


class TestRecorder:
    """What the recorder writes and removes."""

    def test_a_failed_recording_changes_no_file(
        self, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        from parity import reference
        from parity.rest import record

        folder = tmp_path / "golden"
        shutil.copytree(fmt.GOLDEN, folder)
        before = {path: path.read_bytes() for path in folder.rglob("*.json")}

        def record_one(name: str, scratch: Path) -> tuple[str, str | None, str]:
            if name == "a/health":
                return name, None, "injected failure"
            return name, fmt.case_path(name).read_text(encoding="ascii"), ""

        monkeypatch.setenv(record.golden_record._PINNED_MARK, "1")
        monkeypatch.setattr(record.golden_record, "check_pinned", lambda: None)
        monkeypatch.setattr(reference, "check", lambda: None)
        monkeypatch.setattr(record, "_record_one", record_one)
        assert record.main(["--out", str(folder), "all"]) == 1
        assert {path: path.read_bytes() for path in folder.rglob("*.json")} == before


class TestIsolation:
    """A server under test gets the environment of the contract and nothing else."""

    def test_the_server_gets_no_variable_of_the_calling_shell(
        self, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        monkeypatch.setenv("EOS_GENERAL__LATITUDE", "13.25")
        monkeypatch.setenv("EOS_PARITY_FIXTURES", str(tmp_path / "stray.json"))
        monkeypatch.setenv("PARITY_STRAY", "1")
        dump = tmp_path / "environment.json"
        script = tmp_path / "dump.py"
        script.write_text(
            f"import json, os\nopen({str(dump)!r}, 'w').write(json.dumps(dict(os.environ)))\n"
        )
        problems, _ = replay.launch_case(
            fmt.load("a/health"), "http://127.0.0.1:{port}", f"{sys.executable} {script}", tmp_path
        )
        assert problems  # the stand-in serves nothing
        seen = json.loads(dump.read_text())
        assert "EOS_GENERAL__LATITUDE" not in seen
        assert "EOS_PARITY_FIXTURES" not in seen
        assert "PARITY_STRAY" not in seen
        assert seen["EOS_PARITY_NOW"] == fmt.load("a/health")["setup"]["now"]
        # LC_CTYPE: Python sets it itself in a process without a locale (PEP 538).
        allowed = {*replay.PROCESS_VARIABLES, "EOS_DIR", "EOS_CONFIG_DIR", "EOS_PARITY_NOW"}
        assert set(seen) - {"LC_CTYPE"} <= allowed


# Cases whose answers and files name the root folder.
ROOTED = ("a/config", "c/migration")


def _matches_the_files(tmp_path: Path, temporary: Path, names: tuple[str, ...]) -> None:
    """Record ``names`` with ``TMPDIR=temporary`` and compare them with the files."""
    folder = tmp_path / "recorded"
    outcome = _record(
        "--out", str(folder), *names, environment={**os.environ, "TMPDIR": str(temporary)}
    )
    assert outcome.returncode == 0, outcome.stdout + outcome.stderr
    for name in names:
        assert fmt.case_path(name, folder).read_bytes() == fmt.case_path(name).read_bytes(), name


class TestDeterminism:
    """No byte of a case depends on where or by whom it is recorded."""

    def test_the_place_of_the_recording_changes_no_byte(self, tmp_path: Path) -> None:
        # Two temporary folders of different length give roots of different length; the
        # second run also starts in another folder, with another job count and with
        # settings of a shell that the recorder must not take over.
        short = tmp_path / "t"
        long = tmp_path / ("a-much-longer-temporary-folder-" * 3) / "of-another-user"
        shell = {
            "TZ": "America/New_York",
            "LANG": "de_DE.UTF-8",
            "LC_ALL": "de_DE.UTF-8",
            "USER": "someone-else",
            "PYTHONHASHSEED": "123",
            "OPENBLAS_NUM_THREADS": "7",
            "EOS_GENERAL__LATITUDE": "1.5",
            "EOS_DIR": str(tmp_path / "elsewhere"),
            "PYTHONPATH": str(ROOT),
            # Another home folder; the compiled code of numba stays where it is (its folder
            # changes no result, see parity.record).
            "HOME": str(tmp_path / "home"),
            "NUMBA_CACHE_DIR": os.environ.get(
                "NUMBA_CACHE_DIR", str(Path.home() / ".cache" / "eos-numba-parity")
            ),
        }
        runs = [
            (tmp_path / "first", {"TMPDIR": str(short)}, ROOT, "4"),
            (tmp_path / "second", {**shell, "TMPDIR": str(long)}, tmp_path, "1"),
        ]
        for folder, variables, cwd, jobs in runs:
            Path(variables["TMPDIR"]).mkdir(parents=True)
            environment = {**os.environ, **variables}
            outcome = _record(
                "--out", str(folder), "--jobs", jobs, *SAMPLE, environment=environment, cwd=cwd
            )
            assert outcome.returncode == 0, outcome.stdout + outcome.stderr
        for name in SAMPLE:
            recorded = fmt.case_path(name, tmp_path / "first").read_bytes()
            assert recorded == fmt.case_path(name, tmp_path / "second").read_bytes(), name
            assert recorded == fmt.case_path(name).read_bytes(), name

    def test_a_temporary_folder_behind_a_symlink_changes_no_byte(self, tmp_path: Path) -> None:
        (tmp_path / "real").mkdir()
        (tmp_path / "link").symlink_to(tmp_path / "real")
        _matches_the_files(tmp_path, tmp_path / "link", ROOTED)

    def test_a_temporary_folder_that_json_escapes_changes_no_byte(self, tmp_path: Path) -> None:
        temporary = tmp_path / 'quote"back\\slash ü'
        temporary.mkdir()
        _matches_the_files(tmp_path, temporary, ROOTED)


class TestWattwerk:
    def test_native_large_prediction_reads_only_add_vary(self) -> None:
        expected = wattwerk.load_case("a/prediction", native=False)
        for exchange in expected["exchanges"]:
            if exchange["request"]["target"] in {
                "/v1/prediction/pvforecast/pvlib/modules",
                "/v1/prediction/pvforecast/pvlib/inverters",
            }:
                exchange["response"]["headers"].append(["vary", "Accept-Encoding"])
        assert wattwerk.load_case("a/prediction", native=True) == expected

    def test_native_document_matches_generated_file(self) -> None:
        case = wattwerk.load_case("a/docs", native=True)
        body = next(
            e["response"]["body"]
            for e in case["exchanges"]
            if e["request"]["target"] == "/openapi.json"
        )
        expected = fmt.decode_bytes(body, fmt.ROOT_TOKEN)
        assert expected == wattwerk.DOCUMENT.read_bytes()
        assert b"LMDB" not in expected
        assert "/v1/models" in json.loads(expected)["paths"]

    def test_only_the_available_database_list_changes(self) -> None:
        original = wattwerk.load_case("a/config", native=False)
        projected = wattwerk.load_case("a/config", native=True)

        def config(case: dict[str, Any]) -> dict[str, Any]:
            body = next(
                e["response"]["body"]
                for e in case["exchanges"]
                if e["request"]["target"] == "/v1/config" and e["request"]["method"] == "GET"
            )
            return json.loads(fmt.decode_bytes(body, fmt.ROOT_TOKEN))

        expected = config(original)
        assert expected["database"]["providers"].pop(0) == "LMDB"
        assert expected == config(projected)


class TestReplay:
    """The replay client against the Python reference on a port."""

    def test_the_reference_on_a_port_answers_as_recorded(self, tmp_path: Path) -> None:
        for name in SAMPLE:
            problems, log = replay.launch_case(
                fmt.load(name), "http://127.0.0.1:{port}", SERVE, tmp_path
            )
            assert problems == [], f"{name}: {problems}\n{log[-2000:]}"

    def test_a_scratch_folder_behind_a_symlink_answers_as_recorded(self, tmp_path: Path) -> None:
        (tmp_path / "real").mkdir()
        (tmp_path / "link").symlink_to(tmp_path / "real")
        for name in ROOTED:
            problems, log = replay.launch_case(
                fmt.load(name), "http://127.0.0.1:{port}", SERVE, tmp_path / "link"
            )
            assert problems == [], f"{name}: {problems}\n{log[-2000:]}"

    def test_a_scratch_folder_that_json_escapes_answers_as_recorded(self, tmp_path: Path) -> None:
        scratch = tmp_path / 'quote"back\\slash ü'
        scratch.mkdir()
        for name in ROOTED:
            problems, log = replay.launch_case(
                fmt.load(name), "http://127.0.0.1:{port}", SERVE, scratch
            )
            assert problems == [], f"{name}: {problems}\n{log[-2000:]}"

    def test_a_root_spelled_wrongly_in_json_shows(self) -> None:
        exchange = copy.deepcopy(
            next(e for e in fmt.load("a/config")["exchanges"] if e["label"] == "config")
        )
        root = '/srv/quote"dir'
        body = fmt.decode_bytes(exchange["response"]["body"], fmt.ROOT_TOKEN)
        right = body.replace(fmt.ROOT_TOKEN.encode(), json.dumps(root)[1:-1].encode())
        wrong = body.replace(fmt.ROOT_TOKEN.encode(), root.encode())
        headers = [("content-type", "application/json")]
        for name, value in exchange["response"]["headers"]:
            if name.lower() == "content-length":
                headers.append((name, ""))

        def compare(data: bytes) -> list[str]:
            answer = [(n, v or str(len(data))) for n, v in headers]
            return replay._compare_response(exchange, 200, answer, data, root)

        assert compare(right) == []
        assert any("not JSON" in problem for problem in compare(wrong))

    def test_prepare_resolves_a_relative_root_and_wants_an_empty_one(
        self, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
    ) -> None:
        monkeypatch.chdir(tmp_path)
        assert replay.main(["--prepare", "rel/root", "a/health"]) == 0
        printed = dict(line.split("=", 1) for line in capsys.readouterr().out.splitlines())
        assert printed["EOS_DIR"] == str((tmp_path / "rel" / "root").resolve())
        (tmp_path / "rel" / "root" / "left-over").write_text("x")
        with pytest.raises(SystemExit):
            replay.main(["--prepare", "rel/root", "a/health"])

    def test_a_server_started_by_hand_is_replayed_with_a_relative_root(
        self, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
    ) -> None:
        monkeypatch.chdir(tmp_path)
        assert replay.main(["--prepare", "root", "a/config"]) == 0
        setup = dict(line.split("=", 1) for line in capsys.readouterr().out.splitlines())
        port = replay._free_port()
        command = [sys.executable, "-m", "parity.rest.serve", "--port", str(port)]
        process = subprocess.Popen(  # noqa: S603 - fixed arguments
            command, cwd=ROOT, env=replay.target_environment(setup), stderr=subprocess.DEVNULL
        )
        try:
            assert replay._wait_for_port("127.0.0.1", port, process) is None
            url = f"http://127.0.0.1:{port}"
            # a/config answers the root: a relative --root must be resolved to match.
            assert replay.main([url, "a/config", "--root", "root"]) == 0
            # The start is compared in this mode too.
            (tmp_path / "root" / "EOS.config.json").write_text("{}")
            assert replay.main([url, "a/config", "--root", "root"]) == 1
            assert "start: file EOS.config.json" in capsys.readouterr().out
        finally:
            process.terminate()
            process.wait()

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
        # The body was changed without its recorded length.
        assert "backups: recorded content-length ['82'], the recorded body has 84 bytes" in text
        assert "save: file EOS.config.json: changed, the recording did not change it" in text
        assert problems[-1] == "attempted 8 of 8 requests"
        assert len(problems) == 6, text


def _exchange(name: str, label: str) -> dict[str, Any]:
    document = fmt.load(name)
    return copy.deepcopy(next(e for e in document["exchanges"] if e["label"] == label))


def _answer(exchange: dict[str, Any], data: bytes) -> list[tuple[str, str]]:
    """The recorded headers of an exchange, with the content-length of ``data``."""
    return [
        (name, str(len(data)) if name.lower() == "content-length" else value)
        for name, value in exchange["response"]["headers"]
    ]


class TestExclusions:
    """An excluded part of an answer is still checked for its form and its sameness."""

    ROOT = "/srv/eos-root"

    def _compare(
        self, exchange: dict[str, Any], data: bytes, values: Optional[dict[str, str]] = None
    ) -> list[str]:
        status = exchange["response"]["status"]
        return replay._compare_response(
            exchange, status, _answer(exchange, data), data, self.ROOT, values
        )

    def test_a_process_id_must_be_a_positive_json_integer(self) -> None:
        exchange = _exchange("a/health", "health")
        body = fmt.decode_bytes(exchange["response"]["body"], self.ROOT)
        assert b'"pid":4242,' in body
        assert self._compare(exchange, body.replace(b'"pid":4242', b'"pid":31337')) == []
        for wrong in (b'"pid":0001', b'"pid":0', b'"pid":12x'):
            assert self._compare(exchange, body.replace(b'"pid":4242', wrong)) != [], wrong

    def test_every_answer_of_a_case_gives_the_same_process_id(self) -> None:
        exchange = _exchange("a/health", "health")
        body = fmt.decode_bytes(exchange["response"]["body"], self.ROOT)
        values: dict[str, str] = {}
        assert self._compare(exchange, body.replace(b"4242", b"500", 1), values) == []
        assert self._compare(exchange, body.replace(b"4242", b"500", 1), values) == []
        problems = self._compare(exchange, body.replace(b"4242", b"501", 1), values)
        assert any("earlier answer gave '500'" in problem for problem in problems)

    def test_only_the_installation_prefix_of_the_bundled_profiles_is_masked(self) -> None:
        exchange = _exchange("b/presence_profile", "unknown profile")
        body = fmt.decode_bytes(exchange["response"]["body"], self.ROOT)
        token = fmt.PACKAGE_TOKEN.encode()
        assert token + b"/data/profile/battery." in body
        # Any absolute installation, also with a space, under the recorded kind and suffix.
        for good in (b"/opt/EOS Server", b"/usr/lib/python3/site-packages/akkudoktoreos"):
            assert self._compare(exchange, body.replace(token, good)) == [], good
        # The placeholder, another kind or suffix, a relative or empty folder, a NUL.
        for wrong in (
            body.replace(token, b"@EOS_PARITY_PACKAGE@/bad"),
            body.replace(token + b"/data/profile/battery", b"/wrong/inverter"),
            body.replace(b"/data/profile/battery.", b"/data/profile/inverter."),
            body.replace(token, b"relative/dir"),
            body.replace(token, b""),
            body.replace(token, b"/opt/e\\u0000s"),
        ):
            assert self._compare(exchange, wrong) != [], wrong


class TestRootInJson:
    """The root in an answer is compared decoded, and a placeholder is never accepted."""

    def _compare(self, exchange: dict[str, Any], data: bytes, root: str) -> list[str]:
        status = exchange["response"]["status"]
        return replay._compare_response(exchange, status, _answer(exchange, data), data, root)

    def test_a_root_must_be_escaped_as_json_escapes_it(self) -> None:
        exchange = _exchange("a/config", "config")
        stored = fmt.decode_bytes(exchange["response"]["body"], fmt.ROOT_TOKEN)
        token = fmt.ROOT_TOKEN.encode()
        for root in ("/srv/new-root", '/srv/quote"dir', "/srv/back\\new", "/srv/grüße"):
            right = stored.replace(token, json.dumps(root)[1:-1].encode())
            assert self._compare(exchange, right, root) == [], root
        # Raw inside JSON: "\\n" reads as a newline, the client sees another folder.
        root = "/srv/back\\new"
        raw = stored.replace(token, root.encode())
        assert json.loads(raw)["general"]["data_folder_path"] == "/srv/back\new"
        problems = self._compare(exchange, raw, root)
        assert any(problem.startswith("root in JSON at /general/") for problem in problems)

    def test_an_unexpanded_placeholder_is_refused(self) -> None:
        exchange = _exchange("a/config", "config")
        stored = fmt.decode_bytes(exchange["response"]["body"], fmt.ROOT_TOKEN)
        problems = self._compare(exchange, stored, "/srv/new-root")
        assert "body holds the placeholder @EOS_PARITY_ROOT@ unexpanded" in problems
        body = stored.replace(fmt.ROOT_TOKEN.encode(), b"/srv/new-root")
        headers = _answer(exchange, body) + [("x-folder", fmt.ROOT_TOKEN)]
        status = exchange["response"]["status"]
        problems = replay._compare_response(exchange, status, headers, body, "/srv/new-root")
        assert "header x-folder holds the placeholder @EOS_PARITY_ROOT@ unexpanded" in problems

    def test_a_watched_file_is_checked_as_an_answer(self) -> None:
        root = "/srv/back\\new"
        stored: dict[str, Optional[dict[str, Any]]] = {
            "f.json": {"text": '{"folder": "@EOS_PARITY_ROOT@/output"}'}
        }
        right = json.dumps({"folder": root + "/output"}).encode()
        assert replay._files_difference(stored, {}, {"f.json": right}, root) == []
        unexpanded = b'{"folder": "@EOS_PARITY_ROOT@/output"}'
        raw = b'{"folder": "/srv/back\\new/output"}'
        for wrong in (unexpanded, raw):
            assert replay._files_difference(stored, {}, {"f.json": wrong}, root) != [], wrong


class TestHeaders:
    """Headers are compared as multisets; the stored content-length is that of the body."""

    ROOT = "/srv/eos-root"

    def _compare(self, exchange: dict[str, Any], headers: list[tuple[str, str]]) -> list[str]:
        body = b"" if exchange["request"]["method"] == "HEAD" else self._body(exchange)
        status = exchange["response"]["status"]
        return replay._compare_response(exchange, status, headers, body, self.ROOT)

    def _body(self, exchange: dict[str, Any]) -> bytes:
        return fmt.decode_bytes(exchange["response"]["body"], self.ROOT)

    def test_a_header_sent_twice_is_not_one_recorded_once(self) -> None:
        exchange = _exchange("a/health", "health")
        headers = _answer(exchange, self._body(exchange))
        assert self._compare(exchange, headers) == []
        doubled = headers + [h for h in headers if h[0].lower() == "content-type"]
        assert any("not recorded" in problem for problem in self._compare(exchange, doubled))
        exchange["response"]["headers"] += [
            h for h in exchange["response"]["headers"] if h[0].lower() == "content-type"
        ]
        assert any("missing" in problem for problem in self._compare(exchange, headers))

    def test_a_head_answer_is_compared_as_a_multiset(self) -> None:
        document = fmt.load("a/docs")
        exchange = next(e for e in document["exchanges"] if e["request"]["method"] == "HEAD")
        headers = [(name, value) for name, value in exchange["response"]["headers"]]
        assert self._compare(exchange, headers) == []
        assert self._compare(exchange, headers + headers[:1]) != []
        assert self._compare(exchange, headers[1:]) != []

    def test_the_stored_content_length_is_checked(self) -> None:
        exchange = _exchange("a/health", "health")
        headers = _answer(exchange, self._body(exchange))
        exchange["response"]["headers"] = [
            [name, str(int(value) + 1) if name.lower() == "content-length" else value]
            for name, value in exchange["response"]["headers"]
        ]
        problems = self._compare(exchange, headers)
        assert any("recorded content-length" in problem for problem in problems)


WRAPPER = """
import signal, subprocess, sys
child = subprocess.Popen([sys.executable, "-m", "parity.rest.serve", *sys.argv[1:]])
signal.signal(signal.SIGTERM, lambda *_: child.terminate())
child.wait()
sys.exit(37)
"""


class TestServerEnd:
    """The way the server ends is part of the case."""

    def test_an_unexpected_exit_status_fails_the_case(self, tmp_path: Path) -> None:
        wrapper = tmp_path / "wrapper.py"
        wrapper.write_text(WRAPPER)
        command = f"{sys.executable} {wrapper} --port {{port}}"
        document = fmt.load("a/health")
        problems, _ = replay.launch_case(
            document, "http://127.0.0.1:{port}", command, tmp_path / "scratch"
        )
        total = len(document["exchanges"])
        assert problems == [
            "end: exit status 37, expected one of [0, -15, 143]",
            f"attempted {total} of {total} requests",
        ]

    def test_a_server_ended_early_shows_how_many_requests_were_attempted(
        self, tmp_path: Path
    ) -> None:
        document = fmt.load("a/config")
        root = tmp_path / "root"
        scenario_module.prepare_root(document["setup"], root)
        process = subprocess.Popen(  # noqa: S603 - fixed arguments
            [sys.executable, "-c", "pass"]
        )
        process.wait()
        port = replay._free_port()
        problems = replay.replay_case(document, f"http://127.0.0.1:{port}", root, process)
        # No server wrote the start files; the first request finds no server.
        assert any(problem.startswith("config: no answer") for problem in problems)
        assert "end: the server had ended before (exit status 0)" in problems
        assert problems[-1] == f"attempted 1 of {len(document['exchanges'])} requests"


LATE_SHUTDOWN = """
import asyncio, os, pathlib, sys, tempfile
from parity import record
from parity.rest import cases, harness, scenario
if os.environ.get("EOS_PARITY_PINNED") != "1":
    os.execve(sys.executable, [sys.executable, "-c", sys.argv[1], sys.argv[1]],
              record.pinned_environment(os.environ))
sys.argv = sys.argv[:1]
pin_server = harness._pin_server


def late(in_process):
    eos = pin_server(in_process)
    stand_in = eos.server_shutdown_task

    async def later():
        await asyncio.sleep(0.5)
        await stand_in()

    eos.server_shutdown_task = later
    return eos


harness._pin_server = late
chosen = next(case for case in cases.scenarios() if case.name == "a/admin_shutdown")
with tempfile.TemporaryDirectory() as folder:
    scenario.run(chosen, pathlib.Path(folder) / "root")
print("recorded")
"""


class TestShutdownTask:
    """The recorder waits for the shutdown task that restart and shutdown schedule."""

    def test_a_shutdown_task_that_runs_after_the_answer_is_waited_for(self) -> None:
        result = subprocess.run(  # noqa: S603 - fixed arguments
            [sys.executable, "-c", LATE_SHUTDOWN, LATE_SHUTDOWN],
            cwd=ROOT,
            capture_output=True,
            text=True,
            timeout=300,
        )
        assert result.returncode == 0, result.stderr[-3000:]
        assert result.stdout.strip().endswith("recorded")


# Records a case with a server weakened in one way and prints the labels of the exchanges
# that differ from the recording: a case that pins the behaviour must show a difference.
WEAKENED = """
import contextlib, os, pathlib, sys, tempfile
from parity import record
from parity.rest import cases, format as fmt, harness, scenario
if os.environ.get("EOS_PARITY_PINNED") != "1":
    os.execve(
        sys.executable,
        [sys.executable, "-c", sys.argv[1], *sys.argv[1:]],
        record.pinned_environment(os.environ),
    )
_, _, mutation, name = sys.argv
sys.argv = sys.argv[:1]
pin_server = harness._pin_server


def weakened(in_process):
    eos = pin_server(in_process)
    from akkudoktoreos.core import dataabc
    from akkudoktoreos.core.coreabc import get_prediction
    from akkudoktoreos.prediction.prediction import Prediction
    from akkudoktoreos.utils.datetimeutil import to_duration
    original_import = dataabc.DataImportMixin.import_from_json
    original_delete = Prediction.key_delete_by_datetime

    async def import_from_json(self, json_str, *args, **kwargs):
        try:
            return await original_import(self, json_str, *args, **kwargs)
        except Exception:
            if mutation == "discard":
                # The first failure comes before any load is stored.
                with contextlib.suppress(KeyError):
                    await get_prediction().key_delete_by_datetime(key="loadforecast_power_w")
            raise

    async def key_delete_by_datetime(self, key, start_datetime=None, end_datetime=None):
        if mutation == "end-inclusive" and end_datetime is not None:
            end_datetime = end_datetime + to_duration("1 second")
        return await original_delete(
            self, key=key, start_datetime=start_datetime, end_datetime=end_datetime
        )

    dataabc.DataImportMixin.import_from_json = import_from_json
    Prediction.key_delete_by_datetime = key_delete_by_datetime
    return eos


harness._pin_server = weakened
chosen = next(case for case in cases.scenarios() if case.name == name)
with tempfile.TemporaryDirectory() as folder:
    result = scenario.run(chosen, pathlib.Path(folder) / "root")
recorded = fmt.load(name)["exchanges"]
print([mine["label"] for mine, theirs in zip(result["exchanges"], recorded) if mine != theirs])
"""


class TestWeakenedServer:
    """A server that loses data a case pins fails that case."""

    @pytest.mark.parametrize(
        ("mutation", "name", "first"),
        [
            ("none", "d/update", None),
            # A failed import that drops the data of the provider.
            ("discard", "d/update", "load after the failure"),
            # A delete of a range that removes the point at its end as well.
            ("end-inclusive", "d/prediction_reads", "delete one hour"),
        ],
    )
    def test_the_case_shows_the_weakened_server(
        self, mutation: str, name: str, first: Optional[str]
    ) -> None:
        result = subprocess.run(  # noqa: S603 - fixed arguments
            [sys.executable, "-c", WEAKENED, WEAKENED, mutation, name],
            cwd=ROOT,
            capture_output=True,
            text=True,
            timeout=300,
        )
        assert result.returncode == 0, result.stderr[-3000:]
        differing = ast.literal_eval(result.stdout.strip().splitlines()[-1])
        assert (differing[0] if differing else None) == first, differing
