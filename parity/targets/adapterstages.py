"""Golden cases of the adapters (``akkudoktoreos/adapter``) at the two stages of a run.

``run`` drives the real adapter container of the reference through the steps of a scenario:
the Home Assistant, Node-RED and MQTT adapters with the real configuration, energy management
and measurements. Nothing leaves the process: ``requests`` answers from the fixtures of a
step, and ``StandInClient`` takes the place of the MQTT client of paho and keeps what the
publisher hands to it. ``wire`` and ``exchange`` let the real client of paho talk to a
stand-in broker on 127.0.0.1 and keep the packets.

Every scenario runs in its own forked process, so that each one starts with new singletons.
"""

import asyncio
import functools
import importlib
import json
import os
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from pathlib import Path
from types import SimpleNamespace
from typing import Any, Optional
from unittest.mock import patch

from akkudoktoreos.adapter.homeassistant import HomeAssistantAdapter, convert_to_expected_unit
from akkudoktoreos.adapter.mqtt import MQTTAdapterCommonSettings, discovery_node_id

from parity.case import Case

SLOT_US = 1_735_689_600_000_000  # 2025-01-01T00:00:00Z
SECOND = 1_000_000
OBSERVED_US = SLOT_US + 123_456_789
API = "http://supervisor/core/api/states"
MQTT_SERVICE = "http://supervisor/services/mqtt"
NODE_GET = "http://127.0.0.1:1880/eos/data_aquisition"
NODE_POST = "http://127.0.0.1:1880/eos/control_dispatch"

# --------------------------------------------------------------------------------------
# The child process
# --------------------------------------------------------------------------------------


class StandInClient:
    """Takes the place of ``paho.mqtt.client.Client``: keeps the calls, connects nowhere."""

    live: list["StandInClient"] = []
    actions: list[Any] = []

    def __init__(self, callback_api_version: Any = None) -> None:
        self.options: dict[str, Any] = {"username": None, "password": None}
        self.waiting: list[Any] = []
        self.in_callback = False
        self.mid = 0
        StandInClient.live.append(self)

    def username_pw_set(self, username: Any, password: Any = None) -> None:
        self.options.update(username=username, password=password)

    def will_set(self, topic: str, payload: str, qos: int, retain: bool) -> None:
        self.options["will"] = [topic, payload, qos, retain]

    def reconnect_delay_set(self, min_delay: int = 1, max_delay: int = 120) -> None:
        self.options["delays"] = [min_delay, max_delay]

    def connect_async(self, host: str, port: int) -> None:
        self.options.update(host=host, port=port)

    def loop_start(self) -> None:
        StandInClient.actions.append(["connect", self.options])

    def loop_stop(self) -> None:
        pass

    def disconnect(self) -> None:
        if not self.in_callback:  # a refused login: the broker closed the connection
            StandInClient.actions.append(["stop"])

    def publish(self, topic: str, payload: str, qos: int, retain: bool) -> Any:
        from paho.mqtt.client import MQTTMessageInfo

        if "+" in topic or "#" in topic:
            raise ValueError("Publish topic cannot contain wildcards.")
        StandInClient.actions.append(["publish", topic, payload, qos, retain])
        self.mid += 1
        info = MQTTMessageInfo(self.mid)
        self.waiting.append((topic, info))
        return info

    def event(self, event: list[Any]) -> None:
        """Tell the publisher what happened to the connection."""
        from paho.mqtt import client as paho
        from paho.mqtt.enums import MQTTErrorCode

        callbacks: Any = self
        name = event[0]
        self.in_callback = True
        if name in ("connected", "refused"):
            code = 0 if name == "connected" else event[1]
            reason = paho.convert_connack_rc_to_reason_code(code)
            callbacks.on_connect(self, None, None, reason, None)
        elif name == "lost":
            reason = paho.convert_disconnect_error_code_to_reason_code(
                MQTTErrorCode.MQTT_ERR_CONN_LOST
            )
            callbacks.on_disconnect(self, None, None, reason, None)
        elif name == "unreachable":
            callbacks.on_connect_fail(self, None)
        elif name == "ack":
            kept = []
            for topic, info in self.waiting:
                if len(event) == 1 or topic in event[1]:
                    info._set_as_published()
                else:
                    kept.append((topic, info))
            self.waiting = kept
        else:
            raise ValueError(name)
        self.in_callback = False


def _failure(kind: str) -> Exception:
    """An exception as ``requests`` raises it, with the causes of urllib3."""
    import requests
    from urllib3 import exceptions
    from urllib3.connection import HTTPConnection

    connection = HTTPConnection("ha.test", 8123)
    pool: Any = "HTTPConnectionPool(host='ha.test', port=8123)"
    url = "/api/states"

    def retries(reason: Exception) -> Exception:
        return exceptions.MaxRetryError(pool, url, reason)

    if kind == "refused":
        text = "Failed to establish a new connection: [Errno 111] Connection refused"
        return requests.ConnectionError(retries(exceptions.NewConnectionError(connection, text)))
    if kind == "unknown host":
        error = socket.gaierror(-2, "Name or service not known")
        return requests.ConnectionError(
            retries(exceptions.NameResolutionError("ha.test", connection, error))
        )
    if kind == "connect timeout":
        reason = exceptions.ConnectTimeoutError(connection, "Connection to ha.test timed out.")
        return requests.ConnectTimeout(retries(reason))
    if kind == "read timeout":
        return requests.ReadTimeout("Read timed out. (read timeout=10)")
    if kind == "aborted":
        import http.client

        gone = http.client.RemoteDisconnected("Remote end closed connection without response")
        return requests.ConnectionError(exceptions.ProtocolError("Connection aborted.", gone))
    raise ValueError(kind)


def _transport(sent: list[Any], fixtures: dict[str, Any]) -> Any:
    """``HTTPAdapter.send`` that answers from ``fixtures`` and keeps the requests."""
    import requests

    def send(self: Any, request: Any, *args: Any, **kwargs: Any) -> Any:
        body = json.loads(request.body) if request.body else None
        headers = {name: request.headers.get(name) for name in ("Authorization", "Content-Type")}
        sent.append([request.method, request.url, headers, body, kwargs["timeout"]])
        fixture = fixtures.get(f"{request.method} {request.url}")
        if fixture is None:
            raise requests.ConnectionError(f"no fixture for {request.method} {request.url}")
        if isinstance(fixture, str):
            raise _failure(fixture)
        response = requests.Response()
        response.status_code = fixture[0]
        response.reason = "Error" if fixture[0] >= 400 else "OK"
        response._content = fixture[1].encode()
        response.encoding = "utf-8"
        response.url = request.url
        response.request = request
        return response

    return send


def _solution(data: Optional[dict[str, Any]]) -> Any:
    """The part of an ``OptimizationSolution`` the adapters read."""
    if data is None:
        return None
    import numpy as np
    import pandas as pd
    from akkudoktoreos.core.pydantic import PydanticDateTimeDataFrame
    from akkudoktoreos.utils.datetimeutil import to_datetime

    index = pd.to_datetime([us * 1000 for us in data["index"]], utc=True).tz_convert(data["zone"])
    columns = {
        name: pd.Series(
            [np.nan if v == "nan" else np.inf if v == "inf" else v for v in values],
            index=index,
            dtype=object if None in values else float,
        )
        for name, values in data["columns"].items()
    }
    frame = pd.DataFrame(columns, index=index)
    frame.insert(0, "date_time", index)
    until = data["valid_until"]
    return SimpleNamespace(
        solution=PydanticDateTimeDataFrame.from_dataframe(frame),
        valid_until=None if until is None else to_datetime(until / SECOND, in_timezone="UTC"),
    )


def _run(scenario: dict[str, Any]) -> Any:
    """The outcome of every step of a scenario, in this process."""
    import pandas as pd
    import paho.mqtt.client
    import requests.adapters
    from akkudoktoreos.adapter import adapterabc, mqtt
    from akkudoktoreos.core import coreabc
    from akkudoktoreos.core.emplan import EnergyManagementPlan
    from akkudoktoreos.core.ems import EnergyManagement, EnergyManagementStage
    from akkudoktoreos.utils.datetimeutil import to_datetime
    from loguru import logger

    from parity.targets import datetimeutil as clock

    if scenario["token"] is not None:
        os.environ["SUPERVISOR_TOKEN"] = scenario["token"]
    logged: list[Any] = []
    connection: list[Any] = []

    def keep(message: Any) -> None:
        record = message.record
        # The representation of a connection of urllib3 holds its address in memory.
        level, text = record["level"].name, re.sub(" at 0x[0-9a-f]+", "", record["message"])
        if record["name"].endswith(".mqtt") and not text.startswith("MQTT publish of"):
            connection.append([level, text])
        elif record["name"].endswith((".homeassistant", ".mqtt")) and record["level"].no >= 30:
            # The reference logs a failed request where it fails and again where it is caught.
            if not logged or logged[-1] != [level, text]:
                logged.append([level, text])

    results = []
    with clock.frozen_process(OBSERVED_US):
        sources = ["env", "dotenv", "file", "file_secret", "init"]
        config = coreabc.get_config(init={f"with_{source}_settings": False for source in sources})
        config.merge_settings_from_dict(scenario["settings"])
        coreabc.get_database(init=True)  # without a provider: nothing is stored
        container = coreabc.get_adapter(init=True)
        coreabc.get_ems(init=True)
        measurement = coreabc.get_measurement(init=True)
        logger.remove()
        logger.add(keep, level="INFO", format="{message}")
        monotonic = [1000.0]
        no_trace = SimpleNamespace(from_exception=lambda e: SimpleNamespace(format=lambda: []))
        with (
            patch.object(paho.mqtt.client, "Client", StandInClient),
            patch.object(mqtt, "time", SimpleNamespace(monotonic=lambda: monotonic[0])),
            patch.object(adapterabc.traceback, "TracebackException", no_trace),
            patch.object(
                pd.Timestamp,
                "now",
                classmethod(lambda cls, tz=None: cls(clock._FrozenDatetime.now(tz))),
            ),
        ):
            for step in scenario["steps"]:
                clock.set_frozen_now(step["now"])
                monotonic[0] = step.get("monotonic", monotonic[0])
                sent: list[Any] = []
                logged.clear()
                connection.clear()
                StandInClient.actions = []
                for path, value in step.get("change", {}).items():
                    config.set_nested_value(path, value)
                for event in step.get("events", []):
                    StandInClient.live[-1].event(event)
                stage = EnergyManagementStage[step["stage"]]
                EnergyManagement._stage = stage
                EnergyManagement._observation_datetime = to_datetime(
                    step["now"] / SECOND, in_timezone="UTC"
                )
                EnergyManagement._optimization_solution = _solution(step.get("solution"))
                plan = step.get("plan")
                EnergyManagement._plan = (
                    None
                    if plan is None
                    else EnergyManagementPlan.model_validate_json(json.dumps(plan))
                )
                send = _transport(sent, step.get("fixtures", {}))
                outcome = None
                with patch.object(requests.adapters.HTTPAdapter, "send", send):
                    try:
                        asyncio.run(container.update_data(force_enable=step.get("force", False)))
                    except Exception as error:  # noqa: BLE001 - every exception is an outcome
                        outcome = [type(error).__name__, str(error)]
                readings = [
                    [
                        int(record.date_time.timestamp() * SECOND + 0.5),
                        {
                            key: record[key]
                            for key in scenario["readings"]
                            if key in record and record[key] is not None
                        },
                    ]
                    for record in measurement.records
                ]
                updated = [
                    provider.provider_id()
                    for provider in container.providers
                    if provider.update_datetime is not None
                    and int(provider.update_datetime.timestamp() * SECOND + 0.5) == step["now"]
                ]
                watched = {
                    path: attempt_value(config, path) for path in scenario.get("watched", [])
                }
                results.append(
                    {
                        "outcome": outcome,
                        "requests": sent,
                        "mqtt": list(StandInClient.actions),
                        "logged": list(logged),
                        "connection": list(connection),
                        "readings": readings,
                        "updated": updated,
                        "watched": watched,
                    }
                )
    return results


def attempt_value(config: Any, path: str) -> Any:
    """A setting, or the class of the exception for one that does not exist."""
    try:
        return config.get_nested_value(path)
    except Exception as error:  # noqa: BLE001 - every exception is an outcome
        return {"raises": type(error).__name__}


# --------------------------------------------------------------------------------------
# The wire of paho
# --------------------------------------------------------------------------------------


def _packet(stream: socket.socket) -> Optional[bytes]:
    """The next MQTT packet, ``None`` at the end of the connection."""

    def read(count: int) -> bytes:
        data = b""
        while len(data) < count:
            part = stream.recv(count - len(data))
            if not part:
                raise EOFError
            data += part
        return data

    try:
        head = read(1)
        length = shift = 0
        while True:
            byte = read(1)
            head += byte
            length |= (byte[0] & 0x7F) << shift
            shift += 7
            if byte[0] < 0x80:
                break
        return head + read(length)
    except (EOFError, OSError):
        return None


def _wire(login: list[Any], base_topic: str, sessions: list[list[int]]) -> Any:
    """The packets of the publisher with the real paho client, per connection.

    The publisher publishes one entity before the broker answers. Each session is the return
    code of the login and the number of further packets the broker reads before it closes;
    it confirms none. In the last session the publisher is stopped after them.
    """
    import paho.mqtt.client
    from akkudoktoreos.adapter.mqtt import MQTTPublisher

    listener = socket.create_server(("127.0.0.1", 0))
    listener.settimeout(20)
    username, password = login
    settings = MQTTAdapterCommonSettings(
        host="127.0.0.1",
        port=listener.getsockname()[1],
        username=username,
        password=password,
        base_topic=base_topic,
        homeassistant_discovery=False,
    )
    publisher = MQTTPublisher(settings)
    # paho sends a message at once if it is published between CONNECT and the answer of the
    # broker. Its thread connects only after the publication, so that the order repeats.
    published = threading.Event()
    connect = socket.create_connection

    def connect_later(*args: Any, **kwargs: Any) -> socket.socket:
        published.wait()
        return connect(*args, **kwargs)

    patch.object(paho.mqtt.client.socket, "create_connection", connect_later).start()
    publisher.publish_entity("eos_battery1", "idle", {"operation_mode_factor": 0.5})
    published.set()
    packets = []
    for number, (code, count) in enumerate(sessions):
        stream, _ = listener.accept()
        stream.settimeout(20)
        read = [_packet(stream)]
        stream.sendall(bytes([0x20, 2, 0, code]))
        read += [_packet(stream) for _ in range(count)]
        if number == len(sessions) - 1 and code == 0:
            stopping = threading.Thread(target=publisher.stop)
            stopping.start()
            while (packet := _packet(stream)) is not None:
                read.append(packet)
            stopping.join()
        stream.close()
        packets.append([None if packet is None else packet.hex() for packet in read])
    listener.close()
    return packets


def _exchange(steps: list[list[Any]]) -> Any:
    """What the real paho client of the publisher does, step by step.

    ``publish n`` hands over ``n`` messages, ``accept`` waits for the next connection and
    accepts the login, ``read n`` reads packets, ``send`` sends bytes, ``settled i`` waits
    until message ``i`` is confirmed (true) or the connection has ended (false), ``close``
    closes the connection, and ``stop`` stops the publisher and reads up to the end.

    Returns the outcome of each step, the events of the client and the confirmed messages.
    """
    import paho.mqtt.client
    from akkudoktoreos.adapter.mqtt import MQTTPublisher

    listener = socket.create_server(("127.0.0.1", 0))
    listener.settimeout(20)
    # The thread of paho connects once the messages before the first ``accept`` are handed over.
    accepting = threading.Event()
    connect = socket.create_connection

    def connect_later(*args: Any, **kwargs: Any) -> socket.socket:
        accepting.wait()
        return connect(*args, **kwargs)

    patch.object(paho.mqtt.client.socket, "create_connection", connect_later).start()
    port = listener.getsockname()[1]
    publisher = MQTTPublisher(MQTTAdapterCommonSettings(host="127.0.0.1", port=port))
    events: list[Any] = []
    on_connect, on_disconnect = publisher._on_connect, publisher._on_disconnect

    def connected(client: Any, userdata: Any, flags: Any, reason: Any, props: Any) -> None:
        events.append(["refused", str(reason)] if reason.is_failure else ["connected"])
        on_connect(client, userdata, flags, reason, props)

    def disconnected(client: Any, userdata: Any, flags: Any, reason: Any, props: Any) -> None:
        if reason.is_failure:
            events.append(["disconnected", str(reason)])
        on_disconnect(client, userdata, flags, reason, props)

    patch.object(publisher, "_on_connect", connected).start()
    patch.object(publisher, "_on_disconnect", disconnected).start()
    publisher._connect()
    client: Any = publisher._client
    messages: list[Any] = []
    outcomes: list[Any] = []
    stream: Any = None
    for name, *arguments in steps:
        outcome: Any = None
        if name == "publish":
            for _ in range(arguments[0]):
                number = len(messages)
                info = publisher._pub(client, f"eos/{number}", str(number))
                info.rc = paho.mqtt.client.MQTT_ERR_SUCCESS  # as ``publish_entity``
                messages.append(info)
        elif name == "accept":
            accepting.set()
            stream, _ = listener.accept()
            stream.settimeout(20)
            _packet(stream)
            stream.sendall(bytes([0x20, 2, 0, 0]))
        elif name == "read":
            outcome = [_packet(stream).hex() for _ in range(arguments[0])]
        elif name == "send":
            stream.sendall(bytes.fromhex(arguments[0]))
        elif name == "settled":
            for _ in range(20_000):
                outcome = messages[arguments[0]].is_published()
                if outcome or any(event[0] != "connected" for event in list(events)):
                    break
                time.sleep(0.001)
            else:
                raise TimeoutError(steps)
        elif name == "close":
            stream.close()
        elif name == "stop":
            stopping = threading.Thread(target=publisher.stop)
            stopping.start()
            outcome = []
            while (packet := _packet(stream)) is not None:
                outcome.append(packet.hex())
            stopping.join()
        else:
            raise ValueError(name)
        outcomes.append(outcome)
    confirmed = [number for number, info in enumerate(messages) if info.is_published()]
    return [outcomes, list(events), confirmed]  # the end of this fork ends the client


def _main() -> None:
    """Run the scenarios of the standard input, each in a fork, and print the outcomes."""
    for module in ("adapter.adapter", "config.config", "core.ems", "measurement.measurement"):
        importlib.import_module(f"akkudoktoreos.{module}")  # once, not in every fork
    for line in sys.stdin:
        kind, arguments = json.loads(line)
        reader, writer = os.pipe()
        if (child := os.fork()) == 0:
            try:
                function = {"run": _run, "wire": _wire, "exchange": _exchange}[kind]
                text = json.dumps(function(*arguments))
                with os.fdopen(writer, "w") as stream:
                    stream.write(text)
            except BaseException:  # noqa: BLE001 - the fork must not go on as its parent
                traceback.print_exc()
            os._exit(0)
        os.close(writer)
        with os.fdopen(reader) as stream:
            text = stream.read()
        os.waitpid(child, 0)
        print(text, flush=True)


@functools.cache
def _children(lines: tuple[str, ...]) -> list[Any]:
    root = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory() as home:
        env = {key: value for key, value in os.environ.items() if not key.startswith("EOS")}
        env.update(HOME=home, TMPDIR=home, EOS_DIR=home, EOS_CONFIG_DIR=home)
        env["PYTHONPATH"] = str(root)
        env.pop("SUPERVISOR_TOKEN", None)
        child = subprocess.run(  # noqa: S603 - the interpreter of this process
            [sys.executable, "-m", "parity.targets.adapterstages"],
            cwd=home,
            env=env,
            input="\n".join(lines),
            capture_output=True,
            text=True,
            check=False,
        )
    outcomes = [line for line in child.stdout.splitlines() if line.startswith(("[", "{"))]
    if len(outcomes) != len(lines):
        raise RuntimeError(child.stderr[-4000:])
    return [json.loads(outcome) for outcome in outcomes]


def run(scenario: dict[str, Any]) -> Any:
    """The outcome of each step of a scenario: see ``_run``."""
    line = json.dumps(["run", [scenario]])
    lines = tuple(json.dumps(["run", [other]]) for other in SCENARIOS.values())
    return _children(lines)[lines.index(line)] if line in lines else _children((line,))[0]


def wire(login: list[Any], base_topic: str, sessions: list[list[int]]) -> Any:
    """The packets paho sends: see ``_wire``."""
    lines = tuple(json.dumps(["wire", list(arguments)]) for arguments in WIRES.values())
    return _children(lines)[lines.index(json.dumps(["wire", [login, base_topic, sessions]]))]


def exchange(steps: list[list[Any]]) -> Any:
    """What paho does with the packets of a broker and at a stop: see ``_exchange``."""
    lines = tuple(json.dumps(["exchange", [steps]]) for steps in EXCHANGES.values())
    return _children(lines)[lines.index(json.dumps(["exchange", [steps]]))]


def expected_unit(key: str) -> Optional[str]:
    """``HomeAssistantAdapter._expected_unit``."""
    return HomeAssistantAdapter._expected_unit(key)


def node_id(base_topic: str) -> str:
    """``discovery_node_id``."""
    return discovery_node_id(base_topic)


# --------------------------------------------------------------------------------------
# Scenarios
# --------------------------------------------------------------------------------------

WIRES: dict[str, tuple[Any, ...]] = {
    "login": (["user", "stand-in"], "eos", [[0, 3]]),
    "user only": (["user", None], "site/\u00fc", [[0, 3]]),
    "anonymous": ([None, None], "eos", [[0, 3]]),
    "reconnect": ([None, None], "eos", [[0, 3], [0, 4]]),
    "older protocol": ([None, None], "eos", [[1, 0], [0, 3]]),
    "refused": (["user", "stand-in"], "eos", [[5, 0]]),
}

EXCHANGES: dict[str, list[list[Any]]] = {
    # At most 20 messages wait for their confirmation. A stop sends none of the others.
    "stop": [["accept"], ["read", 1], ["publish", 5], ["read", 5], ["stop"]],
    "stop with a full window": [["accept"], ["read", 1], ["publish", 25], ["read", 19], ["stop"]],
    "stop with some confirmed": [
        ["accept"],
        ["read", 1],
        ["publish", 25],
        ["read", 19],
        ["send", "400200014002000440020003"],
        ["read", 3],
        ["stop"],
    ],
    "stop with all but one sent": [
        ["accept"],
        ["read", 1],
        ["publish", 19],
        ["read", 19],
        ["send", "40020005"],
        ["settled", 3],
        ["stop"],
    ],
    "lost with a full window": [
        ["accept"],
        ["read", 1],
        ["publish", 19],
        ["read", 19],
        ["send", "400200014002000240020003"],
        ["settled", 1],
        ["close"],
        ["accept"],
        ["read", 18],
        ["stop"],
    ],
}
# One packet of the broker, then the confirmation of a message: read if the connection stays.
EXCHANGES |= {
    label: [
        ["accept"],
        ["read", 1],
        ["publish", 1],
        ["read", 1],
        ["send", packet + "40020002"],
        ["settled", 0],
        *more,
    ]
    for label, packet, *more in (
        ("DISCONNECT", "e000"),
        ("DISCONNECT with a reason", "e0018b"),
        ("PUBACK for no message", "40020000"),
        ("PUBACK for an unknown message", "40020063"),
        ("PUBACK with reserved flags", "4f020063"),
        ("PUBACK too long", "4003006300"),
        ("PUBACK too short", "400163"),
        ("PUBCOMP", "70020001"),
        ("PUBCOMP too long", "7003000100"),
        ("PUBREC for an unknown message", "50020063"),
        ("PUBREC too short", "500100"),
        ("PUBREL", "62020001"),
        ("PUBREL too long", "6203000100"),
        ("PINGRESP", "d000"),
        ("PINGRESP with reserved flags", "df00"),
        ("PINGRESP too long", "d00100"),
        ("PINGREQ", "c000"),
        ("PINGREQ too long", "c00100"),
        ("CONNACK again", "20020000", ["read", 1]),
        ("CONNACK again, refused", "20020005"),
        ("CONNACK too long", "2003000000"),
        ("PUBLISH", "3003000161"),
        ("PUBLISH with a payload", "310500016162ff"),
        ("PUBLISH without a topic", "30020000"),
        ("PUBLISH too short", "3003000561"),
        ("PUBLISH of QoS 1", "32050001610007"),
        ("PUBLISH of QoS 1 without a number", "3203000161"),
        ("PUBLISH of QoS 2", "34050001610007"),
        ("PUBLISH of QoS 3", "36050001610007"),
        ("SUBACK", "9003000100"),
        ("SUBACK of two topics", "900400010280"),
        ("SUBACK without a topic", "90020001"),
        ("SUBACK with an unknown code", "9003000107"),
        ("SUBACK too short", "900100"),
        ("UNSUBACK", "b0020001"),
        ("UNSUBACK too long", "b003000100"),
        ("SUBSCRIBE", "82020001"),
        ("UNSUBSCRIBE", "a2020001"),
        ("CONNECT", "1000"),
        ("type 0", "0100"),
        ("type 15", "f000"),
        ("a length of five bytes", "30ffffffff01"),
    )
}


def _state(value: Any, unit: Any = None, **attributes: Any) -> list[Any]:
    if unit is not None:
        attributes["unit_of_measurement"] = unit
    return [200, json.dumps({"state": value, "attributes": attributes})]


def _instruction(resource: str, kind: str = "FRBC", mode: str = "IDLE", **more: Any) -> Any:
    return {
        "id": f"{resource}@1",
        "type": f"{kind}Instruction",
        "execution_time": "2025-01-01T00:00:00Z",
        "operation_mode_id": mode,
        "operation_mode_factor": 0.0,
        **({} if kind == "OMBC" else {"actuator_id": "a"}),
        **more,
    }


PLAN = {
    "id": "plan",
    "generated_at": "2025-01-01T00:00:00Z",
    "valid_until": "2025-01-01T01:00:00Z",
    "instructions": [
        _instruction(
            "battery1", mode="PEAK_SHAVING", operation_mode_factor=0.8, peak_shaving_threshold_w=0.0
        ),
        _instruction("pump", "DDBC", "HEAT", operation_mode_factor=0.25),
        _instruction("site@garage", mode="Grid_Support", pv_charge_limit_w=1500.5),
        _instruction("other", "OMBC", "UNKNOWN"),
        _instruction("later", "DDBC", execution_time="2025-01-01T00:45:00Z"),
    ],
}


def _values(until: Optional[int] = SLOT_US + 1800 * SECOND, **columns: Any) -> dict[str, Any]:
    return {
        "index": [SLOT_US - 900 * SECOND, SLOT_US, SLOT_US + 900 * SECOND],
        "zone": "Europe/Berlin",
        "valid_until": until,
        "columns": {name: [0.5, value, 9.5] for name, value in columns.items()},
    }


SOLUTION = _values(
    load_energy_wh=250.0,
    costs_amt=0.123456789,
    battery1_soc_factor=1e-07,
    battery1_idle_op_mode=1.0,
    battery1_pv_charge_limit_w=1200.0,
    revenue_amt="nan",
    pump_power_w="inf",
    comfort_factor=None,
)
WITHOUT_LIMIT = {
    **SOLUTION,
    "columns": {k: v for k, v in SOLUTION["columns"].items() if "limit" not in k},
}


def _dispatch(at: int = OBSERVED_US, solution: Any = SOLUTION, **more: Any) -> dict[str, Any]:
    return {"stage": "CONTROL_DISPATCH", "now": at, "solution": solution, "plan": PLAN, **more}


def _acquire(at: int = OBSERVED_US, **more: Any) -> dict[str, Any]:
    return {"stage": "DATA_ACQUISITION", "now": at, **more}


def _written(base: str = API, *names: str, status: int = 200) -> dict[str, Any]:
    return {f"POST {base}/sensor.eos_{name}": [status, "answer"] for name in names}


def _scenario(settings: dict[str, Any], steps: list[Any], **more: Any) -> dict[str, Any]:
    return {
        "token": "supervisor-stand-in",
        "settings": settings,
        "readings": [],
        "steps": steps,
        **more,
    }


def _adapters(*provider: str, **sections: Any) -> dict[str, Any]:
    return {"adapter": {"provider": list(provider), **sections}}


BATTERY = {
    "batteries": {
        "battery1": {
            "device_id": "battery1",
            "profile_adjustment": {"nominal_capacity_wh": 8000},
            "min_soc_percentage": 10,
        }
    }
}
METERS = {
    "load_emr_entity_ids": ["sensor.load", "sensor.load2"],
    "grid_export_emr_entity_ids": ["sensor.export"],
    "grid_import_emr_entity_ids": ["sensor.import"],
    "pv_production_emr_entity_ids": ["sensor.pv"],
}
METER_IDS = ["sensor.load", "sensor.load2", "sensor.export", "sensor.import", "sensor.pv"]
METER_KEYS = [
    f"measurement/{name}_emr_keys"
    for name in ("load", "grid_export", "grid_import", "pv_production")
]
READINGS = {
    f"GET {API}/sensor.load": _state("12.5", "kWh"),
    f"GET {API}/sensor.load2": _state("12500", "Wh"),
    f"GET {API}/sensor.export": _state("0.0125", "MWh"),
    f"GET {API}/sensor.import": _state("3.5"),
    f"GET {API}/sensor.pv": _state("3.5", "W"),
}
ENTITIES = {
    "solution_entity_ids": [
        "sensor.eos_costs_amt",
        "sensor.eos_battery1_pv_charge_limit_w",
        "sensor.eos_date_time",
        "sensor.eos_missing",
        "sensor.eos_comfort_factor",
        "sensor.eos_revenue_amt",
        "sensor.eos_pump_power_w",
        "sensor.eos_missing",
    ],
    "device_instruction_entity_ids": [
        "sensor.eos_site@garage",
        "sensor.eos_battery1",
        "sensor.eos_other",
        "sensor.eos_later",
        "sensor.eos_pump",
    ],
}
ENTITY_NAMES = [
    entity.removeprefix("sensor.eos_") for entities in ENTITIES.values() for entity in entities
]
BROKER = {"host": "broker.test", "username": "user", "password": "stand-in"}
MINUTE = 60 * SECOND

SCENARIOS: dict[str, dict[str, Any]] = {
    "readings with units": _scenario(
        {
            "devices": BATTERY,
            **_adapters(
                "HomeAssistant",
                homeassistant={
                    **METERS,
                    "device_measurement_entity_ids": {
                        "battery1_soc_factor": "sensor.soc",
                        "battery1-power-l1-w": "sensor.power",
                        "battery1-power-l2-w": "sensor.odd",
                        "battery1-power-l3-w": "sensor.playing",
                        "battery1-power-3-phase-sym-w": "",
                        "custom": "sensor.custom",
                    },
                },
            ),
        },
        [
            _acquire(
                fixtures={
                    **READINGS,
                    f"GET {API}/sensor.soc": _state(" 75 ", "%"),
                    f"GET {API}/sensor.power": _state("1.5", "kW"),
                    f"GET {API}/sensor.odd": _state("1.5", "hp"),
                    f"GET {API}/sensor.playing": _state("playing", "W"),
                }
            ),
            _acquire(
                OBSERVED_US + MINUTE,
                fixtures={
                    **READINGS,
                    f"GET {API}/sensor.load": _state("unavailable", "kWh"),
                    f"GET {API}/sensor.soc": [200, '{"state": "0.5", "attributes": null}'],
                    f"GET {API}/sensor.power": _state("-2", 5),
                    f"GET {API}/sensor.odd": [404, "not found"],
                    f"GET {API}/sensor.playing": _state(""),
                },
            ),
        ],
        readings=[*METER_IDS, "battery1-soc-factor", "battery1-power-l1-w", "battery1-power-l2-w"],
        watched=METER_KEYS,
    ),
    "settings from entities": _scenario(
        {
            "devices": BATTERY,
            **_adapters(
                "HomeAssistant",
                homeassistant={
                    "config_entity_ids": {
                        "devices/batteries/battery1/min_soc_percentage": "sensor.minimum",
                        "devices/batteries/other/min_soc_percentage": "sensor.minimum",
                        "devices/batteries/battery1/max_soc_percentage": "sensor.away",
                        "server/port": "sensor.playing",
                    }
                },
            ),
        },
        [
            _acquire(
                fixtures={
                    f"GET {API}/sensor.minimum": _state("0"),
                    f"GET {API}/sensor.away": _state("unknown"),
                    f"GET {API}/sensor.playing": _state("50000"),
                }
            )
        ],
        watched=[
            "devices/batteries/battery1/min_soc_percentage",
            "devices/batteries/other/device_id",
        ],
    ),
    # Each request uses the settings of its moment, also those an entity has just changed.
    "another server from entities": _scenario(
        {
            "devices": BATTERY,
            **_adapters(
                "HomeAssistant",
                homeassistant={
                    "base_url": "http://ha.test:8123",
                    "token": "own-stand-in",
                    "config_entity_ids": {
                        "adapter/homeassistant/base_url": "sensor.server",
                        "devices/batteries/battery1/min_soc_percentage": "sensor.minimum",
                        "adapter/homeassistant/token": "sensor.token",
                    },
                    "device_measurement_entity_ids": {"battery1-soc-factor": "sensor.soc"},
                },
            ),
        },
        [
            _acquire(
                fixtures={
                    "GET http://ha.test:8123/api/states/sensor.server": _state(
                        "http://other.test:8123"
                    ),
                    "GET http://other.test:8123/api/states/sensor.minimum": _state("5"),
                    "GET http://other.test:8123/api/states/sensor.token": _state("other-stand-in"),
                    "GET http://ha.test:8123/api/states/sensor.soc": _state("10", "%"),
                    "GET http://other.test:8123/api/states/sensor.soc": _state("100", "%"),
                }
            )
        ],
        readings=["battery1-soc-factor"],
        watched=[
            "adapter/homeassistant/base_url",
            "devices/batteries/battery1/min_soc_percentage",
        ],
    ),
    "meters stay registered": _scenario(
        {
            "measurement": {
                "channels": {
                    "sensor.export": {
                        "quantity": "power",
                        "unit": "W",
                        "integration_method": "linear",
                        "max_gap_seconds": 300,
                    }
                },
                "load_emr_keys": ["existing"],
            },
            **_adapters("HomeAssistant", homeassistant=METERS),
        },
        [
            _acquire(fixtures={f"GET {API}/sensor.load": "refused"}),
            _acquire(OBSERVED_US + MINUTE, fixtures=READINGS),
        ],
        readings=METER_IDS,
        watched=METER_KEYS,
    ),
    **{
        f"reading fails: {kind}": _scenario(
            _adapters("HomeAssistant", "NodeRED", homeassistant=METERS),
            [
                _acquire(
                    fixtures={
                        **READINGS,
                        f"GET {API}/sensor.load2": kind,
                        f"GET {NODE_GET}": [200, "no JSON"],
                    }
                )
            ],
            readings=METER_IDS,
        )
        for kind in ("refused", "unknown host", "connect timeout", "read timeout", "aborted")
    },
    "own token": _scenario(
        _adapters(
            "HomeAssistant",
            homeassistant={
                **ENTITIES,
                "base_url": "http://ha.test:8123//",
                "token": "own-stand-in",
                "load_emr_entity_ids": ["sensor.load"],
            },
        ),
        [
            _acquire(
                fixtures={"GET http://ha.test:8123/api/states/sensor.load": _state("1", "kWh")}
            ),
            _dispatch(fixtures=_written("http://ha.test:8123/api/states", *ENTITY_NAMES)),
        ],
        readings=["sensor.load"],
    ),
    "no token": _scenario(
        _adapters(
            "HomeAssistant",
            homeassistant={
                "base_url": "http://ha.test:8123",
                "load_emr_entity_ids": ["sensor.load"],
                "solution_entity_ids": ["sensor.eos_costs_amt"],
            },
        ),
        [
            _acquire(),
            _dispatch(),
            _acquire(OBSERVED_US + MINUTE, change={"adapter/homeassistant/base_url": ""}),
        ],
    ),
    "no supervisor": _scenario(
        _adapters(
            "HomeAssistant",
            "MQTT",
            homeassistant={"load_emr_entity_ids": ["sensor.load"], **ENTITIES},
        ),
        [_acquire(), _dispatch(), _dispatch(OBSERVED_US + SECOND), _dispatch(monotonic=1061.0)],
        token=None,
    ),
    "delivery": _scenario(
        _adapters("HomeAssistant", "NodeRED", homeassistant=ENTITIES),
        [
            _dispatch(
                fixtures={
                    **_written(API, *ENTITY_NAMES, status=201),
                    f"POST {API}/sensor.eos_battery1": [500, "broken"],
                    f"POST {NODE_POST}": [204, ""],
                }
            ),
            _dispatch(
                solution=WITHOUT_LIMIT,
                fixtures={**_written(API, *ENTITY_NAMES), f"POST {NODE_POST}": [200, "[]"]},
            ),
            # An outdated solution keeps its values, the instructions are still active.
            _dispatch(
                SLOT_US + 1800 * SECOND,
                fixtures={**_written(API, *ENTITY_NAMES), f"POST {NODE_POST}": [200, ""]},
            ),
            _dispatch(
                solution=None,
                fixtures={**_written(API, *ENTITY_NAMES), f"POST {NODE_POST}": [200, ""]},
            ),
            _dispatch(
                solution={**SOLUTION, "valid_until": None},
                fixtures={
                    f"POST {API}/sensor.eos_costs_amt": [200, ""],
                    f"POST {API}/sensor.eos_battery1_pv_charge_limit_w": "connect timeout",
                    f"POST {NODE_POST}": [200, ""],
                },
            ),
        ],
    ),
    "failing adapters do not stop the others": _scenario(
        _adapters("HomeAssistant", "NodeRED", "MQTT", mqtt=BROKER),
        [
            _acquire(fixtures={f"GET {NODE_GET}": [500, '{"detail": "flow unavailable"}']}),
            _dispatch(fixtures={f"POST {NODE_POST}": [503, "down"]}),
        ],
    ),
    "no plan": _scenario(
        _adapters("HomeAssistant", "NodeRED", "MQTT", homeassistant=ENTITIES, mqtt=BROKER),
        [
            _dispatch(plan=None, fixtures=_written(API, *ENTITY_NAMES)),
            _dispatch(plan=None, solution=None),
        ],
    ),
    "forced": _scenario(
        _adapters(homeassistant={"solution_entity_ids": ["sensor.eos_costs_amt"]}, mqtt=BROKER),
        [
            _dispatch(),
            _dispatch(
                force=True,
                fixtures={**_written(API, "costs_amt"), f"POST {NODE_POST}": [200, ""]},
            ),
            _acquire(force=True, fixtures={f"GET {NODE_GET}": [200, "{}"]}),
            _acquire(),
        ],
    ),
    "mqtt": _scenario(
        _adapters("MQTT", mqtt=BROKER),
        [
            _acquire(),
            # The messages wait for the connection.
            _dispatch(),
            _dispatch(OBSERVED_US + MINUTE, events=[["connected"], ["ack"]]),
            # The limit is gone: None, once it is known that the broker has a value.
            _dispatch(OBSERVED_US + 2 * MINUTE, solution=WITHOUT_LIMIT),
            _dispatch(OBSERVED_US + 3 * MINUTE, solution=WITHOUT_LIMIT, events=[["ack"]]),
            # The None was confirmed: not sent again.
            _dispatch(OBSERVED_US + 4 * MINUTE, solution=WITHOUT_LIMIT, events=[["ack"]]),
            _dispatch(OBSERVED_US + 5 * MINUTE, solution=None),
        ],
    ),
    "mqtt outage": _scenario(
        _adapters("HomeAssistant", "MQTT", homeassistant=ENTITIES, mqtt=BROKER),
        [
            # Not yet connected: MQTT delivers.
            _dispatch(fixtures=_written(API, *ENTITY_NAMES)),
            # Never connected: Home Assistant is written directly.
            _dispatch(
                events=[["unreachable"], ["unreachable"]], fixtures=_written(API, *ENTITY_NAMES)
            ),
            _dispatch(events=[["connected"], ["ack"]], fixtures=_written(API, *ENTITY_NAMES)),
            _dispatch(
                solution=WITHOUT_LIMIT,
                events=[["ack"], ["lost"]],
                fixtures=_written(API, *ENTITY_NAMES),
            ),
            _dispatch(
                solution=WITHOUT_LIMIT,
                events=[["connected"]],
                fixtures=_written(API, *ENTITY_NAMES),
            ),
        ],
    ),
    "mqtt refused": _scenario(
        _adapters(
            "HomeAssistant",
            "MQTT",
            homeassistant={"solution_entity_ids": ["sensor.eos_costs_amt"]},
            mqtt={**BROKER, "solution_keys": ["costs_amt", "battery1_pv_charge_limit_w"]},
        ),
        [
            _dispatch(),
            _dispatch(events=[["refused", 5]], fixtures=_written(API, "costs_amt")),
            _dispatch(monotonic=1059.0, fixtures=_written(API, "costs_amt")),
            _dispatch(monotonic=1060.0, fixtures=_written(API, "costs_amt")),
            _dispatch(
                monotonic=1061.0,
                solution=WITHOUT_LIMIT,
                events=[["connected"], ["ack"]],
                fixtures=_written(API, "costs_amt"),
            ),
            _dispatch(monotonic=1062.0, solution=WITHOUT_LIMIT, events=[["refused", 4]]),
        ],
    ),
    "a value that waits": _scenario(
        _adapters("MQTT", mqtt={**BROKER, "device_ids": []}),
        [
            _dispatch(),
            _dispatch(events=[["connected"], ["ack"]]),
            # The second value has no confirmation yet: no None ahead of it.
            _dispatch(solution=WITHOUT_LIMIT),
            _dispatch(solution=WITHOUT_LIMIT, events=[["ack"]]),
            _dispatch(solution=WITHOUT_LIMIT, events=[["lost"], ["connected"]]),
            _dispatch(solution=WITHOUT_LIMIT, events=[["ack"]]),
        ],
    ),
    "a message that is lost": _scenario(
        _adapters("MQTT", mqtt={**BROKER, "device_ids": []}),
        [
            _dispatch(),
            # The broker never got the value: no None for it.
            _dispatch(solution=WITHOUT_LIMIT, events=[["refused", 5]]),
            _dispatch(monotonic=1061.0, solution=WITHOUT_LIMIT),
            _dispatch(monotonic=1062.0, events=[["connected"], ["ack"]]),
            _dispatch(monotonic=1063.0, solution=WITHOUT_LIMIT, events=[["ack"]]),
            # The None is lost with the connection of the former login: sent again.
            _dispatch(
                monotonic=1064.0,
                solution=WITHOUT_LIMIT,
                change={"adapter/mqtt/username": "other"},
            ),
            _dispatch(monotonic=1065.0, solution=WITHOUT_LIMIT, events=[["connected"], ["ack"]]),
        ],
    ),
    "mqtt settings change": _scenario(
        _adapters("MQTT", mqtt={"host": "broker.test", "base_topic": "site/e\u00f6s 1"}),
        [
            _dispatch(),
            _dispatch(
                events=[["connected"], ["ack"]],
                change={
                    "adapter/mqtt/solution_keys": ["costs_amt"],
                    "adapter/mqtt/device_ids": ["pump"],
                },
            ),
            _dispatch(change={"adapter/mqtt/port": 1884, "adapter/mqtt/username": "user"}),
            _dispatch(
                events=[["connected"]],
                change={
                    "adapter/mqtt/homeassistant_discovery": False,
                    "adapter/mqtt/discovery_prefix": "other",
                },
            ),
            _acquire(change={"adapter/provider": ["HomeAssistant"]}),
            _dispatch(),
            _dispatch(change={"adapter/provider": ["MQTT"], "adapter/mqtt/solution_keys": []}),
            _dispatch(change={"adapter/mqtt/device_ids": []}),
        ],
    ),
    "a login of the supervisor": _scenario(
        _adapters(
            "HomeAssistant", "MQTT", homeassistant=ENTITIES, mqtt={"port": 9, "username": "x"}
        ),
        [
            _dispatch(
                fixtures={
                    f"GET {MQTT_SERVICE}": [
                        200,
                        '{"data": {"host": "core-mosquitto", "port": null, "username": "addons",'
                        ' "password": "stand-in", "ssl": false}}',
                    ]
                }
            ),
            _dispatch(events=[["refused", 4]], fixtures=_written(API, *ENTITY_NAMES)),
            _dispatch(
                monotonic=1100.0,
                fixtures={
                    **_written(API, *ENTITY_NAMES),
                    f"GET {MQTT_SERVICE}": [
                        200,
                        '{"data": {"host": "core-mosquitto", "port": 1885, "username": ""}}',
                    ],
                },
            ),
        ],
    ),
    **{
        f"no service of the supervisor: {name}": _scenario(
            _adapters("MQTT", mqtt={"device_ids": []}),
            [
                _dispatch(fixtures={f"GET {MQTT_SERVICE}": answer} if answer else {}),
                _dispatch(monotonic=1059.0),
                _dispatch(monotonic=1060.0),
            ],
        )
        for name, answer in {
            "refused": [403, '{"result": "error"}'],
            "no answer": None,
            "a wrong host": [200, '{"data": {"host": "a..b", "port": 1883}}'],
        }.items()
    },
    "discovery off": _scenario(
        _adapters(
            "HomeAssistant",
            "MQTT",
            homeassistant=ENTITIES,
            mqtt={**BROKER, "homeassistant_discovery": False, "solution_keys": ["costs_amt"]},
        ),
        [_dispatch(fixtures=_written(API, *ENTITY_NAMES))],
    ),
    "filters": _scenario(
        _adapters(
            "HomeAssistant",
            "MQTT",
            homeassistant=ENTITIES,
            mqtt={**BROKER, "solution_keys": ["costs_amt", "missing"], "device_ids": ["pump"]},
        ),
        [_dispatch(fixtures=_written(API, *ENTITY_NAMES))],
    ),
    "a name no topic can have": _scenario(
        _adapters("MQTT", mqtt=BROKER),
        [_dispatch(solution=_values(**{"a+b_energy_wh": 1.0, "c_energy_wh": 2.0}))],
    ),
}

_UNITS: list[Any] = [
    None, "", "W", "kW", "MW", "Wh", "kWh", "MWh", "%", "factor", "\u00b0C", "\u00b0F", "K", "w", "GWh"
]  # fmt: skip


def record() -> list[Case]:
    """Record the cases of the adapters."""
    # A mistake in a scenario ends the recording here, instead of being recorded as raised.
    run(next(iter(SCENARIOS.values())))
    wire(*WIRES["login"])
    exchange(EXCHANGES["stop"])
    steps = Case(
        "adapterstages/run",
        run,
        "The adapters of the reference through the steps of a scenario: requests, MQTT "
        "messages, messages, readings and settings of each step.",
    )
    for name, scenario in SCENARIOS.items():
        # A copy: no object of the constants above is in it twice.
        steps.call(name, json.loads(json.dumps(scenario)))
    packets = Case(
        "adapterstages/wire",
        wire,
        "The packets the client of paho sends to a broker on 127.0.0.1, per connection.",
    )
    for name, arguments in WIRES.items():
        packets.call(name, *arguments)
    talks = Case(
        "adapterstages/exchange",
        exchange,
        "What the client of paho does with the packets of a broker on 127.0.0.1 and at a stop.",
    )
    for name, script in EXCHANGES.items():
        talks.call(name, json.loads(json.dumps(script)))
    units = Case(
        "adapterstages/convert_to_expected_unit",
        convert_to_expected_unit,
        "Readings of every unit in every unit EOS stores, and units that do not fit.",
    )
    for expected in ("W", "kWh", "degC", "factor"):
        for unit in _UNITS:
            for value in (0.0, 21.7, -40.1):
                units.call(f"{value} {unit!r} in {expected}", value, unit, expected)
    suffixes = Case(
        "adapterstages/expected_unit", expected_unit, "The unit EOS stores under a key."
    )
    for key in ("a-soc-factor", "soc-factor", "a-degc", "a-power-w", "a_w", "a-W", "x", ""):
        suffixes.call(repr(key), key)
    nodes = Case(
        "adapterstages/node_id", node_id, "The node of the discovery topics for a base topic."
    )
    for topic in ("eos", "site/eos", "a-b_C 9", "\u00fc/\u0661", "", "a//b."):
        nodes.call(repr(topic), topic)
    return [steps, packets, talks, units, suffixes, nodes]


if __name__ == "__main__":
    _main()
