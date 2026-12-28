"""Golden cases of the announcement via mDNS (``akkudoktoreos/server/mdns.py``).

Nothing leaves the process: zeroconf gets no sockets (``_no_sockets``), the interfaces of the
host are those of a call, and ``run`` replaces zeroconf by a stand-in.
"""

import asyncio
import ipaddress
import socket
from pathlib import Path
from types import SimpleNamespace
from typing import Any, Optional
from unittest.mock import patch

from akkudoktoreos.server import mdns
from loguru import logger
from zeroconf import InterfaceChoice, IPVersion, const
from zeroconf._dns import DNSPointer, DNSQuestion
from zeroconf._handlers.answers import construct_outgoing_unicast_answers
from zeroconf._protocol.incoming import DNSIncoming
from zeroconf._protocol.outgoing import DNSOutgoing
from zeroconf.asyncio import AsyncServiceInfo, AsyncZeroconf

from parity.case import Case

INSTANCE_ID = "3f0a9d52-7c1e-4b57-9a43-0c5f8e21d6b4"
NAME = f"EOS (home) 3f0a.{mdns.SERVICE_TYPE}"
SERVER = "eos-3f0a9d52.local."
SERVICES = "_services._dns-sd._udp.local."
IN = const._CLASS_IN
KINDS = {"A": 1, "PTR": 12, "TXT": 16, "AAAA": 28, "SRV": 33, "NSEC": 47, "ANY": 255}
ANY_V4 = "0.0.0.0"  # noqa: S104 - an argument, nothing is bound


def _no_sockets(*args: Any, **kwargs: Any) -> tuple[None, list[Any]]:
    return None, []


class _Host:
    """The interfaces, default routes and names of a host."""

    def __init__(self, host: dict[str, Any]) -> None:
        self.host = host

    def interfaces(self) -> dict[str, list[Any]]:
        families = {4: socket.AF_INET, 6: socket.AF_INET6}
        found: dict[str, list[Any]] = {}
        for name, address in self.host["interfaces"]:
            version = ipaddress.ip_address(address.split("%")[0]).version
            entry = SimpleNamespace(family=families[version], address=address)
            found.setdefault(name, []).append(entry)
        return found

    def default_route(self, version: int) -> Any:
        address = self.host["routes"].get(str(version))
        return None if address is None else ipaddress.ip_address(address)

    def getaddrinfo(self, host: str, *args: Any, **kwargs: Any) -> list[Any]:
        if host not in self.host["names"]:
            raise socket.gaierror(-2, "Name or service not known")
        return [(0, 0, 0, "", (address, 0)) for address in self.host["names"][host]]


def _choice(interfaces: Any) -> Any:
    return "all" if interfaces is InterfaceChoice.All else list(interfaces)


def detect(host: dict[str, Any], bind: str, mdns_host: Optional[str]) -> Any:
    """The addresses to announce, the interfaces to use and the IP versions."""
    stand_in = _Host(host)
    with (
        patch.object(mdns, "_interfaces", stand_in.interfaces),
        patch.object(mdns, "_default_route_address", stand_in.default_route),
        patch.object(mdns.socket, "getaddrinfo", stand_in.getaddrinfo),
    ):
        addresses, interfaces = mdns._detect(bind, mdns_host)
    versions = mdns._ip_version(addresses).name if addresses else None
    return [addresses, _choice(interfaces), versions]


def is_loopback_host(host: str) -> bool:
    """Whether no other host can connect to the server."""
    return mdns._is_loopback_host(host)


class _Info(AsyncServiceInfo):
    """The addresses in their order and the NSEC record last, not in the order of a set."""

    def get_address_and_nsec_records(self, override_ttl: Optional[int] = None) -> Any:
        addresses = self.dns_addresses(override_ttl)
        others = super().get_address_and_nsec_records(override_ttl)
        return [*addresses, *(record for record in others if record not in addresses)]


def _service(service: dict[str, Any]) -> AsyncServiceInfo:
    with patch.object(mdns, "AsyncServiceInfo", _Info):
        return mdns.build_service_info(
            SimpleNamespace(**service["settings"]),  # type: ignore[arg-type]
            service["instance_id"],
            service["addresses"],
            service["hostname"],
        )


def _text(record: Any) -> list[Any]:
    """A record as name, type, cache-flush bit, time to live and data."""
    kind = {number: name for name, number in KINDS.items()}[record.type]
    if kind in ("A", "AAAA"):
        data: Any = str(ipaddress.ip_address(record.address))
    elif kind == "PTR":
        data = record.alias
    elif kind == "SRV":
        data = [record.priority, record.weight, record.port, record.server]
    elif kind == "TXT":
        data = record.text.hex()
    else:
        data = [record.next_name, list(record.rdtypes)]
    return [record.name, kind, record.unique, record.ttl, data]


def _hex(out: DNSOutgoing) -> list[str]:
    return [packet.hex() for packet in out.packets()]


async def _with_zeroconf(work: Any) -> Any:
    with patch("zeroconf._core.create_sockets", _no_sockets):
        zeroconf = AsyncZeroconf(interfaces=["127.0.0.1"], ip_version=IPVersion.V4Only)
        await zeroconf.zeroconf.async_wait_for_start()
        try:
            return work(zeroconf.zeroconf)
        finally:
            await zeroconf.zeroconf._async_close()  # async_close() would wait a while


def packets(service: dict[str, Any]) -> Any:
    """The packets of the probe, the announcement and the goodbye."""

    def work(zeroconf: Any) -> Any:
        info = _service(service)
        return {
            "probe": _hex(zeroconf.generate_service_query(info)),
            "announcement": _hex(zeroconf.generate_service_broadcast(info, None)),
            "goodbye": _hex(zeroconf.generate_service_broadcast(info, 0)),
        }

    return asyncio.run(_with_zeroconf(work))


def answers(service: dict[str, Any], query: str, legacy: bool, sent_before: Optional[int]) -> Any:
    """The answers to a query: by unicast, at once, aggregated, and delayed by a second.

    ``sent_before``: every record of the service was multicast that many milliseconds ago.
    """

    def work(zeroconf: Any) -> Any:
        now = 10_000_000.0
        info = _service(service)
        zeroconf.registry.async_add(info)
        if sent_before is not None:
            sent = _service(service)  # Records of their own: the cache keeps their time.
            records = [sent.dns_pointer(), sent.dns_service(), sent.dns_text()]
            records += sent.get_address_and_nsec_records()
            for record in records:
                record.created = now - sent_before
            zeroconf.cache.async_add_records(records)
        message = DNSIncoming(bytes.fromhex(query), ("192.0.2.9", 5353), None, now)
        found = zeroconf.query_handler.async_response([message], legacy)
        if found is None:
            return None
        return {
            name: sorted(
                [_text(record), sorted(_text(other) for other in additionals)]
                for record, additionals in getattr(found, name).items()
            )
            for name in ("ucast", "mcast_now", "mcast_aggregate", "mcast_aggregate_last_second")
        }

    return asyncio.run(_with_zeroconf(work))


def unicast_reply(service: dict[str, Any], query: str) -> Any:
    """The packets of the answer to a plain DNS client, which come by unicast."""

    def work(zeroconf: Any) -> Any:
        zeroconf.registry.async_add(_service(service))
        message = DNSIncoming(bytes.fromhex(query), ("192.0.2.9", 40000), None, 10_000_000.0)
        found = zeroconf.query_handler.async_response([message], True)
        return _hex(
            construct_outgoing_unicast_answers(found.ucast, True, message.questions, message.id)
        )

    return asyncio.run(_with_zeroconf(work))


class _StandIn:
    """Takes the place of ``AsyncZeroconf``: keeps the calls and fails as a step wants."""

    calls: list[Any] = []
    fails: dict[str, str] = {}

    @classmethod
    def act(cls, name: str, *details: Any) -> None:
        cls.calls.append([name, *details])
        if name in cls.fails:
            raise OSError(cls.fails[name])

    def __init__(self, interfaces: Any, ip_version: IPVersion) -> None:
        self.act("open", _choice(interfaces), ip_version.name)

    async def _done(self) -> None:
        pass

    async def async_register_service(self, info: Any, allow_name_change: bool) -> Any:
        self.act("register", info.name, info.parsed_addresses(), allow_name_change)
        return self._done()

    async def async_update_interfaces(self, interfaces: Any, ip_version: IPVersion) -> None:
        self.act("interfaces", _choice(interfaces), ip_version.name)

    async def async_update_service(self, info: Any) -> Any:
        self.act("update", info.parsed_addresses())
        return self._done()

    async def async_unregister_service(self, info: Any) -> Any:
        self.act("unregister")
        return self._done()

    async def async_close(self) -> None:
        self.act("close")


def run(settings: dict[str, Any], steps: list[dict[str, Any]]) -> Any:
    """The calls and messages of the refreshes with the addresses of each step, then the stop."""
    logged: list[Any] = []

    def keep(message: Any) -> None:
        logged.append([message.record["level"].name, message.record["message"]])

    logger.remove()
    sink = logger.add(keep, level="DEBUG", format="{message}")
    found: list[Any] = []
    announcement = mdns.MdnsAnnouncement(
        SimpleNamespace(**settings),  # type: ignore[arg-type]
        Path("unused"),
    )

    async def refresh(step: dict[str, Any]) -> float:
        interfaces = step.get("interfaces", step["addresses"])
        choice = InterfaceChoice.All if interfaces == "all" else interfaces
        with patch.object(mdns, "_detect", lambda *args: (step["addresses"], choice)):
            await announcement._refresh()
        registered = announcement._service_info is not None and announcement._problem is None
        return mdns.REFRESH_INTERVAL_SEC if registered else mdns.RETRY_INTERVAL_SEC

    async def refreshes() -> None:
        for step in [*steps, None]:
            logged.clear()
            _StandIn.calls = []
            _StandIn.fails = step.get("fails", {}) if step else {}
            waits = await refresh(step) if step else await announcement.stop()
            found.append({"calls": _StandIn.calls, "logged": list(logged), "waits": waits})

    try:
        with (
            patch.object(mdns, "AsyncZeroconf", _StandIn),
            patch.object(mdns, "load_instance_id", lambda folder: INSTANCE_ID),
            patch.object(mdns.socket, "gethostname", lambda: "home.lan"),
        ):
            asyncio.run(refreshes())
    finally:
        logger.remove(sink)
    return found


def _query(
    *questions: tuple[str, str, bool],
    known: Optional[list[Any]] = None,
    probe: bool = False,
    class_: int = IN,
) -> str:
    out = DNSOutgoing(const._FLAGS_QR_QUERY, True, 0)
    for name, kind, unicast in questions:
        flag = const._CLASS_UNIQUE if unicast else 0
        out.add_question(DNSQuestion(name, KINDS[kind], class_ | flag))
    for record in known or []:
        out.add_answer_at_time(record, 0)
    if probe:
        other = f"another.{mdns.SERVICE_TYPE}"
        out.add_authorative_answer(DNSPointer(mdns.SERVICE_TYPE, 12, IN, 4500, other))
    return out.packets()[0].hex()


HOST = {
    "interfaces": [
        ["lo", "127.0.0.1"],
        ["eth0", "192.0.2.10"],
        ["docker0", "172.17.0.1"],
        ["wlan0", "192.0.2.77"],
        ["br-12ab", "172.18.0.1"],
        ["lo", "::1"],
        ["eth0", "2001:db8::10"],
        ["eth0", "fe80::1%eth0"],
        ["wlan0", "2001:db8::77"],
        ["wg0", "2001:db8:1::1"],
        ["wlan0", "169.254.3.4"],
    ],
    "routes": {"4": "192.0.2.77", "6": "2001:db8::77"},
    "names": {
        "eos.lan": ["192.0.2.10", "2001:db8::10", "192.0.2.10", "127.0.0.1", "fe80::1%eth0"],
        "localhost": ["127.0.0.1"],
    },
}
OFFLINE = {"interfaces": [["lo", "127.0.0.1"]], "routes": {}, "names": {}}
BINDS: list[tuple[str, Any, str, Optional[str]]] = [
    ("every IPv4 address", HOST, ANY_V4, None),
    ("every IPv6 address", HOST, "::", None),
    ("one address", HOST, "192.0.2.10", None),
    ("one IPv6 address", HOST, "2001:DB8:0::10", None),
    ("an address of no interface", HOST, "198.51.100.1", None),
    ("a link-local address", HOST, "fe80::1%eth0", None),
    ("loopback", HOST, "127.0.0.1", None),
    ("a name", HOST, "eos.lan", None),
    ("an unknown name", HOST, "other.lan", None),
    ("a name of the loopback", HOST, "localhost", None),
    ("a configured address", HOST, ANY_V4, "198.51.100.7"),
    ("a configured address of an interface", HOST, "127.0.0.1", "172.17.0.1"),
    ("a configured IPv6 address", HOST, "127.0.0.1", "2001:db8::77"),
    ("a configured address with a zone", HOST, ANY_V4, "2001:db8::1%eth0"),
    ("a configured address of an interface with a zone", HOST, "::", "2001:db8::10%eth0"),
    ("no network", OFFLINE, ANY_V4, None),
    ("a route of a virtual interface", {**HOST, "routes": {"4": "172.17.0.1"}}, ANY_V4, None),
]
SETTINGS = {"port": 8503, "startup_eosdash": True, "eosdash_port": 8504}


def _described(*addresses: str, **more: Any) -> dict[str, Any]:
    return {
        "settings": dict(SETTINGS),
        "instance_id": INSTANCE_ID,
        "addresses": list(addresses),
        "hostname": "home.lan",
        **more,
    }


ONE = _described("192.0.2.10")
BOTH = _described("192.0.2.10", "192.0.2.77", "2001:db8::10")
A, B, V6 = "192.0.2.10", "192.0.2.77", "2001:db8::10"
RUNS: dict[str, list[dict[str, Any]]] = {
    "registered once": [{"addresses": [A]}, {"addresses": [A]}],
    "an address later": [{"addresses": []}, {"addresses": []}, {"addresses": [A, B]}],
    "changed addresses": [
        {"addresses": [A]},
        {"addresses": [B]},
        {"addresses": [B, A]},
        {"addresses": [A, B]},
        {"addresses": [A, V6], "interfaces": "all"},
        {"addresses": [A], "interfaces": "all"},
        {"addresses": []},
        {"addresses": []},
        {"addresses": [A], "interfaces": "all"},
    ],
    "no sockets": [
        {"addresses": [A], "fails": {"open": "in use"}},
        {"addresses": [A], "fails": {"open": "in use"}},
        {"addresses": [A], "fails": {"open": "denied"}},
        {"addresses": [A]},
    ],
    "a failed registration": [
        {"addresses": [A], "fails": {"register": "no"}},
        {"addresses": [A]},
    ],
    "a failed update": [
        {"addresses": [A]},
        {"addresses": [B], "fails": {"update": "no"}},
        {"addresses": [B], "fails": {"interfaces": "no"}},
        {"addresses": [B]},
        {"addresses": [A], "fails": {"interfaces": "no"}},
        {"addresses": [A]},
    ],
    "never registered": [{"addresses": []}],
    # The settings take such an address, zeroconf does not.
    "an address with a zone": [
        {"addresses": ["2001:db8::1%eth0"], "interfaces": "all"},
        {"addresses": ["2001:db8::1%eth0"], "interfaces": "all"},
    ],
}


def record() -> list[Case]:
    """Record the cases of the announcement."""
    names = Case("mdns/instance_name", mdns.instance_name, "The name of the service instance.")
    for hostname in ("home", "home.lan", "", ".lan", "a" * 80, "ü" * 40, "a" + "ü" * 40, "€" * 30):
        names.call(repr(hostname)[:20], hostname, INSTANCE_ID)
    loopback = Case(
        "mdns/is_loopback_host", is_loopback_host, "Bind addresses no other host can connect to."
    )
    for host in ("localhost", "LocalHost", "127.0.0.1", "127.8.0.1", "::1", "::1%lo", ANY_V4, "x"):
        loopback.call(host, host)
    addresses = Case(
        "mdns/detect", detect, "The addresses to announce, the interfaces and the IP versions."
    )
    for label, interfaces, bind, mdns_host in BINDS:
        addresses.call(label, interfaces, bind, mdns_host)
    wire = Case("mdns/packets", packets, "The packets of the probe, announcement and goodbye.")
    for label, service in {
        "one address": ONE,
        "both families": BOTH,
        "IPv6 only": _described(V6),
        "no EOSdash": _described(A, settings={**SETTINGS, "startup_eosdash": False}),
        "a long name": _described(A, hostname="ü" * 40),
        "more than one packet": _described(*[f"192.0.2.{n}" for n in range(1, 120)]),
    }.items():
        wire.call(label, service)
    replies = Case("mdns/answers", answers, "The answers to queries of other hosts.")
    half = DNSPointer(mdns.SERVICE_TYPE, 12, IN, 2250, NAME)
    more = DNSPointer(mdns.SERVICE_TYPE, 12, IN, 2251, NAME.upper())
    queries: dict[str, str] = {
        "the type": _query((mdns.SERVICE_TYPE, "PTR", False)),
        "the type in capitals": _query((mdns.SERVICE_TYPE.upper(), "PTR", False)),
        "the type by unicast": _query((mdns.SERVICE_TYPE, "PTR", True)),
        "a known answer of half the time": _query((mdns.SERVICE_TYPE, "PTR", False), known=[half]),
        "a known answer of more": _query((mdns.SERVICE_TYPE, "PTR", False), known=[more]),
        "a probe": _query((mdns.SERVICE_TYPE, "PTR", True), probe=True),
        "all types": _query((SERVICES, "PTR", False)),
        "another type": _query(("_http._tcp.local.", "PTR", False)),
        "the service": _query((NAME, "SRV", False)),
        "the text": _query((NAME, "TXT", False)),
        "all of the name": _query((NAME, "ANY", False)),
        "all of the type": _query((mdns.SERVICE_TYPE, "ANY", False)),
        "the IPv4 address": _query((SERVER, "A", False)),
        "the IPv6 address": _query((SERVER, "AAAA", False)),
        "all of the host": _query((SERVER, "ANY", False)),
        "another host": _query(("home.local.", "A", False)),
        "two questions": _query((NAME, "SRV", False), (NAME, "TXT", False)),
        # Zeroconf does not look at the class of a question.
        "the type of the class CHAOS": _query((mdns.SERVICE_TYPE, "PTR", False), class_=3),
        "the IPv4 address of the class CHAOS": _query((SERVER, "A", False), class_=3),
        "two ways": _query((NAME, "SRV", True), (NAME, "TXT", False)),
    }
    for label, query in queries.items():
        for name, service in (("one address", ONE), ("both families", BOTH)):
            replies.call(f"{label}, {name}", service, query, False, None)
        for before in (999, 1000, 29_999, 30_000, 1_124_999, 1_125_000):
            replies.call(f"{label}, sent {before} ms ago", ONE, query, False, before)
        replies.call(f"{label}, legacy", BOTH, query, True, None)
    direct = Case(
        "mdns/unicast_reply", unicast_reply, "The packets of the answers to plain DNS clients."
    )
    for label, query in {
        "the IPv4 address": _query((SERVER, "A", False)),
        "the text by unicast": _query((NAME, "TXT", True)),
        "the text of the class CHAOS": _query((NAME, "TXT", False), class_=3),
        "the text of the class CHAOS by unicast": _query((NAME, "TXT", True), class_=3),
    }.items():
        direct.call(label, ONE, "0007" + query[4:])
    steps = Case("mdns/run", run, "The refreshes of the announcement and its end.")
    for label, list_ in RUNS.items():
        steps.call(label, {**SETTINGS, "host": ANY_V4, "mdns_host": None}, list_)
    return [names, loopback, addresses, wire, replies, direct, steps]
