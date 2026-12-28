"""Scenarios: what a REST case sends, and how it is run against the app in this process.

A ``Scenario`` names its set-up (instant, environment, files, fixtures) and its steps (one
HTTP request each). ``run`` starts a fresh server for it in this process, through the ASGI
app (Starlette's ``TestClient``, no port), sends the steps in order and returns the case
document (``parity.rest.format``).
"""

from __future__ import annotations

import fnmatch
import json
import os
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Optional

from parity.rest import format as fmt
from parity.rest import harness

# The instant of most cases: Wednesday 2026-09-16 10:20:30.123456 in Berlin.
NOW = "2026-09-16T08:20:30.123456+00:00"

# Where the recorder's client says it sends to (the ``host`` header of every request).
BASE_URL = "http://localhost:8503"

# The files of a case that are recorded after every step: the configuration file and its
# backups.
WATCH_CONFIG = ("EOS.config.json", "EOS.config.*")

_ABSENT = object()


@dataclass(frozen=True)
class Exclusion:
    """A part of a response body that is not compared, and why.

    Attributes:
        pattern: Regular expression on the body text.
        replace: What the pattern is replaced with, in the recorded and the replayed body.
        reason: Why the part cannot be compared.
        check: What the replay requires of the value besides the pattern, or None:
            ``"absolute-path"``, the decoded JSON string content is an absolute path
            without NUL.

    The pattern names the excluded part with the group ``value``: every answer of one case
    must give the same value for one rule.
    """

    pattern: str
    replace: str
    reason: str
    check: Optional[str] = None

    def to_json(self) -> dict[str, str]:
        rule = {"pattern": self.pattern, "replace": self.replace, "reason": self.reason}
        if self.check is not None:
            rule["check"] = self.check
        return rule


# Each pattern names the excluded part ``value``. It admits only a value of the right form,
# so a malformed one is not hidden; every answer of a case must give the same value.
BUNDLED_PROFILES = Exclusion(
    r'(Available profiles are the \.json files in (?:[^"\\]|\\.)* and )'
    r'(?P<value>(?:[^"\\]|\\.)+?)(/data/profile/battery\.")',
    r"\1<installation>\3",
    "the installation folder of the package, before the bundled battery profiles "
    "(data/profile/battery): any absolute path without NUL, compared after JSON decoding",
    check="absolute-path",
)

PID = Exclusion(
    r'"pid":(?P<value>[1-9][0-9]*)(?=[,}])',
    f'"pid":{harness.PINNED_PID}',
    "the process id of the server, different in every process: a positive JSON integer",
)

NEW_PID = Exclusion(
    r'"pid":(?P<value>[1-9][0-9]*)(?=[,}])',
    f'"pid":{harness.PINNED_PID + 1}',
    "the process id of the server that a restart starts: a positive JSON integer",
)


@dataclass(frozen=True)
class Step:
    """One HTTP request of a scenario.

    Attributes:
        label: Name of the exchange, unique in the case.
        method: HTTP method.
        target: Path and query as sent (``/v1/config?x=1``), percent-encoded.
        json: A body sent as JSON (``application/json``), or absent.
        content: Raw body bytes (with ``content_type``), instead of ``json``.
        content_type: Content type of ``content``; ``None`` sends no content type.
        headers: Further request headers.
        exclude: Parts of the response body that are not compared.
        ends_server: The request ends the server process (restart, shutdown).
    """

    label: str
    method: str
    target: str
    json: Any = _ABSENT
    content: Optional[bytes] = None
    content_type: Optional[str] = None
    headers: tuple[tuple[str, str], ...] = ()
    exclude: tuple[Exclusion, ...] = ()
    ends_server: bool = False

    def body(self) -> tuple[Optional[bytes], list[tuple[str, str]]]:
        """The body bytes and the headers that describe them."""
        headers = list(self.headers)
        if self.json is not _ABSENT:
            if self.content is not None:
                raise ValueError(f"step {self.label!r} has both json and content")
            data = json.dumps(self.json, separators=(",", ":"), ensure_ascii=False)
            headers.append(("content-type", "application/json"))
            return data.encode("utf-8"), headers
        if self.content_type is not None:
            headers.append(("content-type", self.content_type))
        return self.content, headers


@dataclass(frozen=True)
class Scenario:
    """A REST case before it is recorded.

    Attributes:
        name: ``<group>/<name>``, the path of the case file below the golden folder.
        description: What the case covers.
        steps: The requests, in order.
        now: The frozen instant of the server.
        environment: Further environment variables of the server (configuration).
        files: Files in the root before the server starts (path relative to the root).
        fixtures: Answers to the outgoing requests of the server.
        watch: Glob patterns of files below the root that are recorded after every step.
    """

    name: str
    description: str
    steps: tuple[Step, ...]
    now: str = NOW
    environment: tuple[tuple[str, str], ...] = ()
    files: tuple[tuple[str, bytes], ...] = ()
    fixtures: tuple[harness.Fixture, ...] = ()
    watch: tuple[str, ...] = WATCH_CONFIG
    group: str = field(init=False)

    def __post_init__(self) -> None:
        object.__setattr__(self, "group", self.name.split("/", 1)[0])
        labels = [step.label for step in self.steps]
        if len(set(labels)) != len(labels):
            raise ValueError(f"case {self.name} has a label twice")
        if any(step.ends_server for step in self.steps[:-1]):
            raise ValueError(f"case {self.name}: only the last step may end the server")

    def setup_json(self) -> dict[str, Any]:
        """The ``setup`` of the case document."""
        return {
            "now": self.now,
            "environment": dict(self.environment),
            "files": {path: fmt.encode_bytes(data, "") for path, data in self.files},
            "fixtures": [fixture.to_json() for fixture in self.fixtures],
            "watch": list(self.watch),
        }


class RecordingError(RuntimeError):
    """A scenario cannot be recorded as asked (network access without a fixture, ...)."""


def snapshot(root: Path, patterns: tuple[str, ...]) -> dict[str, bytes]:
    """The watched files below ``root`` (relative POSIX path to bytes)."""
    files = {}
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root).as_posix()
        if path.is_file() and any(fnmatch.fnmatchcase(relative, pattern) for pattern in patterns):
            files[relative] = path.read_bytes()
    return files


def changes(
    before: dict[str, bytes], after: dict[str, bytes], root: str
) -> dict[str, Optional[dict[str, Any]]]:
    """The watched files that a step created, changed (bytes) or removed (``None``)."""
    changed: dict[str, Optional[dict[str, Any]]] = {}
    for path in sorted(set(before) | set(after)):
        if path not in after:
            changed[path] = None
        elif before.get(path) != after[path]:
            changed[path] = fmt.encode_bytes(after[path], root)
    return changed


def pin_backup_times(root: Path, now: str) -> None:
    """Set the modification time of every configuration backup to the case's instant.

    ``GET /v1/config/backup`` answers the modification time of each backup file
    (``EOS.config.<id>`` next to ``EOS.config.json``), which the file system takes
    from the real clock. Recorder and replay client call this before every request,
    so the answer is the pinned instant. Only the backups are touched: other files'
    times feed change detection (profile store, model cache) and stay real.
    """
    instant_ns = harness.instant_us(now) * 1000
    for path in root.glob("EOS.config.*"):
        if path.name != "EOS.config.json" and path.is_file():
            os.utime(path, ns=(instant_ns, instant_ns))


def prepare_root(setup: dict[str, Any], root: Path) -> dict[str, str]:
    """Write the files of a set-up into ``root`` and return the server's environment.

    The environment holds the variables of the set-up contract: ``EOS_DIR`` and
    ``EOS_CONFIG_DIR`` (the root), ``EOS_PARITY_NOW`` and, if the case has fixtures,
    ``EOS_PARITY_FIXTURES`` (a file in the parent of the root), and the case's own
    variables.
    """
    root.mkdir(parents=True, exist_ok=True)
    for path, stored in setup["files"].items():
        target = root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(fmt.decode_bytes(stored, str(root)))
    environment = {"EOS_DIR": str(root), "EOS_CONFIG_DIR": str(root)}
    environment[harness.ENV_NOW] = setup["now"]
    if setup["fixtures"]:
        fixtures = root.parent / f"{root.name}.fixtures.json"
        fixtures.write_text(json.dumps(setup["fixtures"]), encoding="utf-8")
        environment[harness.ENV_FIXTURES] = str(fixtures)
    for name, value in setup["environment"].items():
        environment[name] = value.replace(fmt.ROOT_TOKEN, str(root))
    return environment


def run(scenario: Scenario, root: Path) -> dict[str, Any]:
    """Record a scenario with a fresh server in this process.

    The process must be a fresh, pinned recording process: the server's singletons live
    in it, so one process records one case.

    Returns:
        The case document without ``reference`` and ``pinned`` (the recorder adds them).
    """
    setup = scenario.setup_json()
    os.environ.update(prepare_root(setup, root))
    eos = harness.install(scenario.now, scenario.fixtures, in_process=True)

    from fastapi.testclient import TestClient

    client = TestClient(
        eos.app, base_url=BASE_URL, raise_server_exceptions=False, follow_redirects=False
    )
    shown_root = str(root)
    package = str(Path(str(eos.__file__)).resolve().parents[1])
    exchanges = []
    tags = fmt.EntityTags()
    with client:
        files = snapshot(root, scenario.watch)
        startup = {
            "files": changes({}, files, shown_root),
            "outgoing": harness.PINS.take_outgoing(),
        }
        _check_network(scenario, "the start")
        for step in scenario.steps:
            content, headers = step.body()
            pin_backup_times(root, scenario.now)
            sent = [(name, tags.expanded(name, value)) for name, value in headers]
            response = client.request(step.method, step.target, content=content, headers=sent)
            request = response.request
            stored_body = fmt.encode_bytes(response.content, shown_root, package)
            after = snapshot(root, scenario.watch)
            exchanges.append(
                {
                    "label": step.label,
                    "request": {
                        "method": request.method,
                        "target": request.url.raw_path.decode("ascii"),
                        "headers": [
                            [name, dict(headers).get(name, value)]
                            for name, value in (
                                (name.decode("latin-1"), value.decode("latin-1"))
                                for name, value in request.headers.raw
                            )
                        ],
                        "body": fmt.encode_bytes(content or b"", ""),
                    },
                    "response": {
                        "status": response.status_code,
                        "headers": _shown_headers(
                            response.headers.raw,
                            stored_body,
                            step.method,
                            shown_root,
                            package,
                            tags,
                        ),
                        "body": stored_body,
                    },
                    "files": changes(files, after, shown_root),
                    "outgoing": harness.PINS.take_outgoing(),
                    "exclude": [rule.to_json() for rule in step.exclude],
                    "ends_server": step.ends_server,
                }
            )
            files = after
            _check_network(scenario, f"step {step.label!r}")
            length = response.headers.get("content-length")
            if (
                length is not None
                and step.method != "HEAD"
                and int(length) != len(response.content)
            ):
                raise RecordingError(f"{scenario.name}: content-length of {step.label!r}")
            # The handler schedules the shutdown task and answers at once: wait for it.
            if step.ends_server and not harness.PINS.wait_for_shutdown():
                raise RecordingError(f"{scenario.name}: {step.label!r} did not end the server")
    after = snapshot(root, scenario.watch)
    shutdown = {
        "files": changes(files, after, shown_root),
        "outgoing": harness.PINS.take_outgoing(),
    }
    _check_network(scenario, "the shutdown")
    return {
        "format": fmt.FORMAT,
        "case": scenario.name,
        "description": scenario.description,
        "setup": setup,
        "startup": startup,
        "exchanges": exchanges,
        "shutdown": shutdown,
    }


def _shown_headers(
    raw: list[tuple[bytes, bytes]],
    stored_body: dict[str, Any],
    method: str,
    root: str,
    package: str,
    tags: fmt.EntityTags,
) -> list[list[str]]:
    """The response headers as a case holds them.

    Transport headers are left out; the root and the package folder in a value and the tag
    of a configuration value become their placeholders. ``content-length`` is the length of the body *as stored* (with
    the placeholders), not of the body sent: the real length depends on the length of the
    root folder, so on where the recording runs. The recorder checks that the real header
    is the length of the real body, and the replay checks the same of the server under
    test. A HEAD answer has no body: its length is kept as sent.
    """
    headers = []
    for name_bytes, value_bytes in raw:
        name, value = name_bytes.decode("latin-1"), value_bytes.decode("latin-1")
        if name.lower() in fmt.TRANSPORT_HEADERS:
            continue
        if name.lower() == "content-length" and method != "HEAD":
            value = str(len(fmt.decode_bytes(stored_body, fmt.ROOT_TOKEN)))
        else:
            value = tags.shown(name, fmt.shown_text(value, root, package))
        headers.append([name, value])
    return headers


def _check_network(scenario: Scenario, where: str) -> None:
    if harness.PINS.unanswered:
        raise RecordingError(
            f"{scenario.name}: outgoing network access in {where} without a fixture: "
            + "; ".join(harness.PINS.unanswered)
        )
