r"""Replay the REST golden cases against a running server and report every difference.

Usage, from the repository root with the environment outside the workspace::

    export UV_PROJECT_ENVIRONMENT="$HOME/.cache/eos-venv-d7ec2cbe"
    # Start one server per case and replay every case (the Python reference here):
    uv run --frozen --no-sync python -m parity.rest.replay 'http://127.0.0.1:{port}' all \
        --launch 'python -m parity.rest.serve --port {port}'
    # Or by hand, one case: write its root, start the server with the printed variables,
    # then replay against it.
    uv run --frozen --no-sync python -m parity.rest.replay --prepare ROOT a/health
    uv run --frozen --no-sync python -m parity.rest.replay http://127.0.0.1:8503 a/health \
        --root ROOT

With ``--launch`` the client takes, per case, a free port, a new root folder (below
``TMPDIR``) with the files of the case, and starts the command (``{port}`` replaced) with
the variables of the set-up contract (``parity/README.md``, "REST cases"). It waits until
the port accepts connections, compares the files the server wrote at its start, sends
every recorded request and compares the answer and the files after it, and ends the
server (``SIGTERM``, unless the last request ended it), comparing the files it writes at
its end.

Every request is sent as recorded: method, target, headers in their order, body bytes.
Before each request the configuration backups get the case's instant as modification
time (``scenario.pin_backup_times``). An answer is compared by status, by its headers
except the transport headers (``format.TRANSPORT_HEADERS``; names without case, order
free) and by its body bytes, after the recorded exclusions are applied to both sides and
the root placeholder is replaced by the root. ``content-length`` must be the length of the
body. The outgoing requests a case records are not compared: a server on a port reports
none.

``--report`` prints for every request of every case whether its answer (and the files
after it) matched, so that a server that answers only some requests (a port in progress)
can name the ones it answers.
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import http.client
import json
import os
import re
import shlex
import signal
import socket
import subprocess  # noqa: S404 - starts the server under test
import sys
import tempfile
import time
import urllib.parse
from pathlib import Path
from typing import Any, Optional

from parity.rest import format as fmt
from parity.rest import scenario as scenario_module
from parity.rest.wattwerk import SETTINGS_HEADER, load_case

_START_TIMEOUT = 180.0
_END_TIMEOUT = 60.0
_REQUEST_TIMEOUT = 600.0


def _selected(names: list[str]) -> list[str]:
    """The case names of the arguments (``all``, a group letter or a case name)."""
    available = fmt.case_names()
    chosen: list[str] = []
    for name in names:
        if name == "all":
            matches = available
        elif name in fmt.GROUPS:
            matches = [case for case in available if case.startswith(f"{name}/")]
        elif name in available:
            matches = [name]
        else:
            raise SystemExit(f"no case {name!r}")
        chosen += [case for case in matches if case not in chosen]
    return chosen


def _show(data: bytes, limit: int = 160) -> str:
    text = data[:limit].decode("utf-8", errors="replace")
    return repr(text) + ("..." if len(data) > limit else "")


def _apply(data: bytes, exclusions: list[dict[str, str]]) -> bytes:
    if not exclusions:
        return data
    return fmt.apply_exclusions(data.decode("latin-1"), exclusions).encode("latin-1")


def _json_difference(expected: Any, actual: Any, path: str = "") -> Optional[str]:
    """The first place where two JSON values differ."""
    if isinstance(expected, dict) and isinstance(actual, dict):
        if list(expected) != list(actual):
            missing = [key for key in expected if key not in actual]
            extra = [key for key in actual if key not in expected]
            if missing or extra:
                return f"{path or '/'}: keys missing {missing}, extra {extra}"
            return f"{path or '/'}: keys in another order"
        for key in expected:
            found = _json_difference(expected[key], actual[key], f"{path}/{key}")
            if found:
                return found
        return None
    if isinstance(expected, list) and isinstance(actual, list):
        if len(expected) != len(actual):
            return f"{path or '/'}: {len(expected)} items expected, {len(actual)} answered"
        for index, (left, right) in enumerate(zip(expected, actual)):
            found = _json_difference(left, right, f"{path}/{index}")
            if found:
                return found
        return None
    if type(expected) is not type(actual) or expected != actual:
        return f"{path or '/'}: expected {json.dumps(expected)[:120]}, answered {json.dumps(actual)[:120]}"
    return None


def _body_difference(expected: bytes, actual: bytes) -> str:
    """How two bodies differ, for the report."""
    try:
        found = _json_difference(json.loads(expected), json.loads(actual))
    except ValueError:
        found = None
    if found:
        return f"body differs at {found}"
    offset = next(
        (index for index, (left, right) in enumerate(zip(expected, actual)) if left != right),
        min(len(expected), len(actual)),
    )
    return (
        f"body differs at byte {offset} ({len(expected)} bytes expected, {len(actual)} "
        f"answered): expected {_show(expected[offset:])}, answered {_show(actual[offset:])}"
    )


def _files_difference(
    expected: dict[str, Optional[dict[str, Any]]],
    before: dict[str, bytes],
    after: dict[str, bytes],
    root: str,
) -> list[str]:
    """How the changes of the watched files differ from the recorded ones."""
    problems = []
    for path in sorted(set(expected) | set(before) | set(after)):
        actual = after.get(path)
        if path not in expected:
            if before.get(path) != actual:
                problems.append(f"file {path}: changed, the recording did not change it")
            continue
        stored = expected[path]
        if stored is None:
            if actual is not None:
                problems.append(f"file {path}: still there, the recording removed it")
        else:
            # Compared with placeholders: the root may be spelled escaped in a JSON file.
            wanted = fmt.decode_bytes(stored, fmt.ROOT_TOKEN)
            if actual is None:
                problems.append(f"file {path}: missing")
                continue
            problems += [f"file {path}: {item}" for item in _token_problems(actual, "it")]
            problems += [
                f"file {path}: {item}" for item in _decoded_root_problems(wanted, actual, root, [])
            ]
            if fmt.placeholders(actual, root) != wanted:
                problems.append(
                    f"file {path}: " + _body_difference(wanted, fmt.placeholders(actual, root))
                )
    return problems


def _send(
    base: urllib.parse.SplitResult, request: dict[str, Any], tags: fmt.EntityTags
) -> tuple[int, list[tuple[str, str]], bytes]:
    """Send a recorded request as it is and return status, headers and body.

    Only the entity tags are those of this server, in the request and in the answer.
    """
    connection = http.client.HTTPConnection(
        base.hostname or "127.0.0.1", base.port or 80, timeout=_REQUEST_TIMEOUT
    )
    try:
        connection.putrequest(
            request["method"], request["target"], skip_host=True, skip_accept_encoding=True
        )
        for name, value in request["headers"]:
            connection.putheader(name, tags.expanded(name, value))
        body = fmt.decode_bytes(request["body"], "")
        connection.endheaders(body if body else None)
        response = connection.getresponse()
        data = response.read()
        headers = [(name, tags.shown(name, value)) for name, value in response.getheaders()]
        return response.status, headers, data
    finally:
        connection.close()


def _is_json(data: bytes) -> bool:
    try:
        json.loads(data)
    except ValueError:
        return False
    return True


_TOKENS = (fmt.ROOT_TOKEN, fmt.PACKAGE_TOKEN)


def _token_problems(data: bytes, where: str) -> list[str]:
    """An unexpanded placeholder in what the server sent: it names no folder of its own."""
    return [
        f"{where} holds the placeholder {token} unexpanded"
        for token in _TOKENS
        if token.encode("ascii") in data
    ]


def _rooted_strings(expected: Any, actual: Any, root: str, path: str = "") -> list[str]:
    """The strings of the recorded JSON that name the root, against the answered ones.

    Compared decoded: a root spelled with other escapes than JSON allows (a raw backslash
    that JSON reads as an escape) or not at all shows, whatever the bytes look like.
    """
    token = fmt.ROOT_TOKEN
    if isinstance(expected, str):
        wanted = expected.replace(token, root)
        if token in expected and actual != wanted:
            return [f"{path or '/'}: {actual!r}, the root gives {wanted!r}"]
        return []
    if isinstance(expected, dict) and isinstance(actual, dict):
        problems = []
        for key, value in expected.items():
            answered = key.replace(token, root)
            if answered not in actual:
                if token in key:
                    problems.append(f"{path}/{key}: no key {answered!r}")
                continue
            problems += _rooted_strings(value, actual[answered], root, f"{path}/{key}")
        return problems
    if isinstance(expected, list) and isinstance(actual, list):
        problems = []
        for index, (value, answered) in enumerate(zip(expected, actual)):
            problems += _rooted_strings(value, answered, root, f"{path}/{index}")
        return problems
    return []


def _decoded_root_problems(
    stored: bytes, actual: bytes, root: str, exclusions: list[dict[str, Any]]
) -> list[str]:
    """For JSON recorded with the root: its strings decoded against the actual root."""
    if fmt.ROOT_TOKEN.encode("ascii") not in stored:
        return []
    try:
        expected = json.loads(_apply(stored, exclusions))
        answered = json.loads(_apply(actual, exclusions))
    except ValueError:
        return []
    return [f"root in JSON at {item}" for item in _rooted_strings(expected, answered, root)]


def _excluded_values(
    text: str, exclusions: list[dict[str, str]], values: dict[str, str]
) -> list[str]:
    """Differences of the excluded values in one answer from those of earlier answers.

    ``values`` holds, per rule, the value the first answer of the case gave; it is updated.
    """
    problems = []
    for rule in exclusions:
        key = rule["pattern"] + "\0" + rule["replace"]
        for found in re.finditer(rule["pattern"], text):
            value = found.group("value")
            if rule.get("check") == "absolute-path":
                problems += _path_problems(value)
            first = values.setdefault(key, value)
            if value != first:
                problems.append(f"excluded value {value!r}, an earlier answer gave {first!r}")
    return problems


def _path_problems(value: str) -> list[str]:
    """A folder as a server sends it inside a JSON string: absolute, without NUL."""
    try:
        folder = json.loads(f'"{value}"')
    except ValueError:
        return [f"excluded folder {value!r} is no JSON string content"]
    if not folder.startswith("/") or "\0" in folder:
        return [f"excluded folder {folder!r} is no absolute path without NUL"]
    return []


def _compare_response(
    exchange: dict[str, Any],
    status: int,
    headers: list[tuple[str, str]],
    body: bytes,
    root: str,
    values: Optional[dict[str, str]] = None,
) -> list[str]:
    """The differences of one answer from the recorded one.

    ``values`` collects the excluded values of the answers of one case (``_excluded_values``).
    """
    problems = []
    recorded = exchange["response"]
    if status != recorded["status"]:
        problems.append(f"status {status}, recorded {recorded['status']}")
    exclusions = exchange["exclude"]
    # Bodies are compared with placeholders: the root may be spelled as is or escaped as
    # in a JSON string. An answer recorded as JSON must still be JSON, so a root spelled
    # wrongly in it shows.
    expected_body = _apply(fmt.decode_bytes(recorded["body"], fmt.ROOT_TOKEN), exclusions)
    answered_body = fmt.placeholders(body, root)
    actual_body = _apply(answered_body, exclusions)
    problems += _excluded_values(
        answered_body.decode("latin-1"), exclusions, {} if values is None else values
    )
    if _is_json(expected_body) and not _is_json(body):
        problems.append("body is not JSON, the recorded body is")
    problems += _token_problems(body, "body")
    problems += _decoded_root_problems(
        fmt.decode_bytes(recorded["body"], fmt.ROOT_TOKEN), body, root, exclusions
    )
    for name, value in headers:
        problems += _token_problems(value.encode("utf-8"), f"header {name.lower()}")
    head = exchange["request"]["method"] == "HEAD"
    # Headers are compared as multisets: a header sent twice must be recorded twice. The
    # ``content-length`` of a body is checked against the body below: the recorded value is
    # the length with the root placeholder, the real one depends on the root. A HEAD
    # answer has no body, its ``content-length`` is compared as recorded.
    wanted = collections.Counter(
        (name.lower(), value)
        for name, value in recorded["headers"]
        if name.lower() != "content-length" or head
    )
    answered = collections.Counter(
        (name.lower(), fmt.shown_text(value, root))
        for name, value in headers
        if name.lower() not in fmt.TRANSPORT_HEADERS
        and name.lower() != SETTINGS_HEADER.lower()
        and (name.lower() != "content-length" or head)
    )
    for (name, value), count in sorted((wanted - answered).items()):
        problems.append(f"header {name}: {value!r} missing" + (f" ({count}x)" if count > 1 else ""))
    for (name, value), count in sorted((answered - wanted).items()):
        problems.append(
            f"header {name}: {value!r} not recorded" + (f" ({count}x)" if count > 1 else "")
        )
    length = [value for name, value in headers if name.lower() == "content-length"]
    recorded_length = [
        value for name, value in recorded["headers"] if name.lower() == "content-length"
    ]
    if not head:
        stored = len(fmt.decode_bytes(recorded["body"], fmt.ROOT_TOKEN))
        if recorded_length not in ([], [str(stored)]):
            problems.append(
                f"recorded content-length {recorded_length}, the recorded body has {stored} bytes"
            )
        if recorded_length and length != [str(len(body))]:
            problems.append(f"content-length {length}, the body has {len(body)} bytes")
        if not recorded_length and length:
            problems.append("header content-length: not recorded")
    if expected_body != actual_body:
        problems.append(_body_difference(expected_body, actual_body))
    return problems


def replay_case(
    document: dict[str, Any],
    base_url: str,
    root: Path,
    process: Optional[subprocess.Popen[bytes]] = None,
    report: Optional[list[tuple[str, bool]]] = None,
) -> list[str]:
    """Replay one case against a server that serves ``root``; returns the differences.

    Args:
        document: The case (``format.load``).
        base_url: Where the server listens (``http://host:port``).
        root: The root folder of the server (``prepare_root`` wrote the case's files).
        process: The server process if this client started it: it is ended afterwards
            and the files written at its end are compared.
        report: Gets ``(label, matched)`` for every request sent, if given.
    """
    setup = document["setup"]
    shown_root = str(root)
    watch = tuple(setup["watch"])
    base = urllib.parse.urlsplit(base_url)
    problems = []
    # Before the first request the watched files are those of the start, also for a
    # server started by hand. The end is compared only for a server this client started.
    files = scenario_module.snapshot(root, watch)
    problems += [
        f"start: {item}"
        for item in _files_difference(document["startup"]["files"], {}, files, shown_root)
    ]
    ended = restarted = False
    last_files: dict[str, Any] = {}
    values: dict[str, str] = {}
    tags = fmt.EntityTags()
    attempted = 0
    for exchange in document["exchanges"]:
        label = exchange["label"]
        scenario_module.pin_backup_times(root, setup["now"])
        try:
            attempted += 1
            status, headers, body = _send(base, exchange["request"], tags)
        except (OSError, http.client.HTTPException) as error:
            problems.append(f"{label}: no answer ({error})")
            if report is not None:
                report.append((label, False))
            break
        ended = exchange["ends_server"]
        restarted = ended and exchange["request"]["target"] == "/v1/admin/server/restart"
        differences = [
            f"{label}: {item}"
            for item in _compare_response(exchange, status, headers, body, shown_root, values)
        ]
        if ended and process is not None:
            # The server may save before or after it answers: compare at its end.
            last_files = exchange["files"]
        else:
            after = scenario_module.snapshot(root, watch)
            differences += [
                f"{label}: {item}"
                for item in _files_difference(exchange["files"], files, after, shown_root)
            ]
            files = after
        problems += differences
        if report is not None:
            report.append((label, not differences))
    if process is not None:
        expected = {**last_files, **document["shutdown"]["files"]}
        problems += _end_problems(process, (ended, restarted), expected, files, watch, root)
    if problems:
        problems.append(f"attempted {attempted} of {len(document['exchanges'])} requests")
    return problems


def _end_problems(
    process: subprocess.Popen[bytes],
    requested: tuple[bool, bool],
    expected: dict[str, Any],
    files: dict[str, Any],
    watch: tuple[str, ...],
    root: Path,
) -> list[str]:
    """End the server (unless its last exchange ended it) and compare its end.

    ``requested``: whether its last exchange ended it, and whether by a restart. ``files`` are
    the watched files before, ``expected`` those it writes at its end.

    A server that a restart ended must exit with status 0; one ended by ``SIGTERM`` or by the
    shutdown endpoint with 0 or by the signal (``-15``, or ``143`` from a shell that ran it).
    """
    ended, restarted = requested
    problems = []
    if not ended:
        if process.poll() is not None:
            problems.append(f"end: the server had ended before (exit status {process.returncode})")
        process.send_signal(signal.SIGTERM)
    try:
        process.wait(timeout=_END_TIMEOUT)
    except subprocess.TimeoutExpired:
        problems.append(f"end: the server did not end within {_END_TIMEOUT:.0f} s")
        process.kill()
        process.wait()
        return problems
    allowed = (0,) if restarted else (0, -signal.SIGTERM, 128 + signal.SIGTERM)
    if process.returncode not in allowed and not problems:
        problems.append(f"end: exit status {process.returncode}, expected one of {list(allowed)}")
    after = scenario_module.snapshot(root, watch)
    problems += [f"end: {item}" for item in _files_difference(expected, files, after, str(root))]
    return problems


# Variables of the client a server under test gets besides the set-up of the case: where
# programs, the home folder and temporary files are, and numba's cache (changes no result).
PROCESS_VARIABLES = ("PATH", "HOME", "TMPDIR", "NUMBA_CACHE_DIR")


def target_environment(setup: dict[str, str]) -> dict[str, str]:
    """The whole environment of a server under test: ``PROCESS_VARIABLES`` and the set-up.

    Nothing else of the client's environment is passed on: an ``EOS_*`` variable of the
    calling shell would change the configuration, an ``EOS_PARITY_FIXTURES`` the answers.
    """
    environment = {name: os.environ[name] for name in PROCESS_VARIABLES if name in os.environ}
    environment.update(setup)
    return environment


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.bind(("127.0.0.1", 0))
        port: int = probe.getsockname()[1]
        return port


def _wait_for_port(host: str, port: int, process: subprocess.Popen[bytes]) -> Optional[str]:
    deadline = time.monotonic() + _START_TIMEOUT
    while time.monotonic() < deadline:
        if process.poll() is not None:
            return f"the server ended at its start (exit code {process.returncode})"
        try:
            with socket.create_connection((host, port), timeout=1.0):
                return None
        except OSError:
            time.sleep(0.2)
    return f"the server did not listen within {_START_TIMEOUT:.0f} s"


def launch_case(
    document: dict[str, Any],
    base_url: str,
    command: str,
    scratch: Path,
    report: Optional[list[tuple[str, bool]]] = None,
) -> tuple[list[str], str]:
    """Start a server for one case, replay the case, end the server.

    Args:
        document: The case (``format.load``).
        base_url: Where the server listens, with ``{port}`` for the port.
        command: The command that starts the server, with ``{port}``.
        scratch: Folder for the root of the case and the log of the server.
        report: Gets ``(label, matched)`` for every request sent, if given.

    Returns:
        The differences, and the log of the server if there are any.
    """
    # The resolved path: the server resolves its folders, a symlink in TMPDIR included.
    folder = scratch.resolve() / document["case"].replace("/", "__")
    root = folder / "root"
    environment = target_environment(scenario_module.prepare_root(document["setup"], root))
    port = _free_port()
    url = base_url.replace("{port}", str(port))
    log_path = folder / "server.log"
    with log_path.open("wb") as log:
        process = subprocess.Popen(  # noqa: S603 - the command the user gave
            shlex.split(command.replace("{port}", str(port))),
            env=environment,
            stdout=log,
            stderr=subprocess.STDOUT,
            cwd=fmt.GOLDEN.parents[2],
        )
        try:
            failed = _wait_for_port(
                urllib.parse.urlsplit(url).hostname or "127.0.0.1", port, process
            )
            problems = [failed] if failed else replay_case(document, url, root, process, report)
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
    log_text = log_path.read_text(encoding="utf-8", errors="replace") if problems else ""
    return problems, log_text


def _launch_named(
    name: str,
    base_url: str,
    command: str,
    scratch: Path,
    reports: dict[str, list[tuple[str, bool]]],
    native: bool,
) -> tuple[str, list[str], str]:
    report: list[tuple[str, bool]] = []
    problems, log = launch_case(load_case(name, native=native), base_url, command, scratch, report)
    reports[name] = report
    return name, problems, log


def main(arguments: Optional[list[str]] = None) -> int:
    """Run the replay client; returns 1 if any case differs."""
    parser = argparse.ArgumentParser(prog="python -m parity.rest.replay", description=__doc__)
    parser.add_argument("base_url", nargs="?", help="the server, e.g. http://127.0.0.1:{port}")
    parser.add_argument("cases", nargs="*", help="case names or groups (a ... f), or 'all'")
    parser.add_argument("--launch", help="command that starts a server, with {port}")
    parser.add_argument("--root", type=Path, help="root folder of a server started by hand")
    parser.add_argument(
        "--prepare", type=Path, metavar="ROOT", help="write the root of a case, print its variables"
    )
    parser.add_argument("--jobs", type=int, default=4, help="cases replayed at once with --launch")
    parser.add_argument(
        "--wattwerk",
        action="store_true",
        help="expect native storage options and model API documentation",
    )
    parser.add_argument("--report", action="store_true", help="print whether each request matched")
    options = parser.parse_args(sys.argv[1:] if arguments is None else arguments)
    if options.prepare:
        names = _selected([options.base_url, *options.cases] if options.base_url else options.cases)
        if len(names) != 1:
            parser.error("--prepare takes one case")
        # The resolved, absolute root: the server resolves its folders and changes into
        # the root, a relative path would name another folder there.
        root = options.prepare.resolve()
        if root.exists() and any(root.iterdir()):
            parser.error(f"--prepare wants a new or empty root, {root} holds files")
        environment = scenario_module.prepare_root(fmt.load(names[0])["setup"], root)
        for variable, value in environment.items():
            print(f"{variable}={value}")
        return 0
    if not options.base_url or not options.cases:
        parser.error("a base URL and cases are needed")
    names = _selected(options.cases)
    results: list[tuple[str, list[str], str]] = []
    reports: dict[str, list[tuple[str, bool]]] = {}
    if options.launch:
        with tempfile.TemporaryDirectory(prefix="eos-rest-replay-") as scratch:
            with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, options.jobs)) as pool:
                results = list(
                    pool.map(
                        lambda name: _launch_named(
                            name,
                            options.base_url,
                            options.launch,
                            Path(scratch),
                            reports,
                            options.wattwerk,
                        ),
                        names,
                    )
                )
    else:
        if len(names) != 1 or options.root is None:
            parser.error("without --launch, give one case and --root")
        root = options.root.resolve()
        report: list[tuple[str, bool]] = []
        problems = replay_case(
            load_case(names[0], native=options.wattwerk), options.base_url, root, report=report
        )
        reports[names[0]] = report
        results = [(names[0], problems, "")]
    if options.report:
        for name in names:
            report = reports.get(name, [])
            matched = sum(1 for _, ok in report if ok)
            print(f"  REPORT: {name}: {matched} of {len(fmt.load(name)['exchanges'])} match")
            for label, ok in report:
                print(f"    {'match' if ok else 'DIFFERS'}: {label}")
    exchanges = 0
    differing = 0
    for name, problems, log in results:
        exchanges += len(fmt.load(name)["exchanges"])
        if problems:
            differing += 1
            print(f"  DIFFERS: {name}")
            for problem in problems:
                print(f"    {problem}")
            if log:
                print("    server log (end):")
                for line in log.splitlines()[-20:]:
                    print(f"      {line}")
    state = f"{differing} differ" if differing else "no difference"
    print(f"replay: {len(results)} cases, {exchanges} exchanges, {state}")
    return 1 if differing else 0


if __name__ == "__main__":
    sys.exit(main())
