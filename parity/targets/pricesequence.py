"""Price and tariff providers over several updates: what one update leaves for the next.

A step sets settings, the clock and the answers of the services, and updates providers in
their order. The providers keep their records and private attributes between the steps:
the market of the stored prices, the pause after a source outage and the last published
slot. The file cache is left out, so every request of a provider is in the result.
"""

import asyncio
import contextlib
import inspect
import json
import socket
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

import pandas as pd
import requests

from akkudoktoreos.core import coreabc
from akkudoktoreos.prediction.elecfeefixed import ElecFeeFixed, ElecFeeFixedCommonSettings
from akkudoktoreos.prediction.elecpriceakkudoktor import ElecPriceAkkudoktor
from akkudoktoreos.prediction.elecpriceenergycharts import ElecPriceEnergyCharts
from akkudoktoreos.prediction.elecpricesmard import ElecPriceSMARD
from akkudoktoreos.prediction.elecpricetibber import ElecPriceTibber
from akkudoktoreos.prediction.feedintariffakkudoktor import FeedInTariffAkkudoktor
from akkudoktoreos.prediction.feedintariffdvhubonline import FeedInTariffDvhubOnline
from akkudoktoreos.prediction.feedintariffenergycharts import FeedInTariffEnergyCharts
from akkudoktoreos.prediction.feedintariffsmard import FeedInTariffSMARD
from akkudoktoreos.prediction.feedintarifftibber import FeedInTariffTibber
from akkudoktoreos.prediction.predictionabc import PredictionContainer
from akkudoktoreos.utils.datetimeutil import to_datetime
from parity import reference
from parity.case import Case
from parity.datastandin import stand_ins
from parity.logcapture import messages
from parity.rest import harness
from parity.targets.datasequence import _quiet
from parity.targets.tarifffeed import BERLIN, URLS, _stamp

CLASSES: list[Any] = [
    ElecFeeFixed,
    ElecPriceAkkudoktor,
    ElecPriceEnergyCharts,
    ElecPriceSMARD,
    ElecPriceTibber,
    FeedInTariffAkkudoktor,
    FeedInTariffDvhubOnline,
    FeedInTariffEnergyCharts,
    FeedInTariffSMARD,
    FeedInTariffTibber,
]
RAW = {"elecprice": "elecprice_marketprice_raw_wh", "feedintariff": "feed_in_tariff_raw_wh"}
GROSS = {"elecprice": "elecprice_marketprice_wh", "feedintariff": "feed_in_tariff_wh"}
#: Midnight of 2024-12-10 in Berlin.
DAY = 1733785200
HOUR = 3600
SMARD = "https://www.smard.de/app/chart_data"
DEFAULTS: dict[str, Any] = {
    "elecprice": None,
    "elecprice_zone": "DE-LU",
    "filter_id": 4169,
    "region": "DE",
    "feedintariff": None,
    "feedintariff_zone": "DE-LU",
    "dvhub_zone": "DE-LU",
    "direct": False,
    "fees": None,
    "hours": 4,
}


def _section(cls: Any) -> str:
    return "elecprice" if cls.provider_id().startswith("ElecPrice") else "feedintariff"


def _configure(config: Any, values: dict[str, Any]) -> None:
    config.prediction = SimpleNamespace(hours=values["hours"])
    config.elecfee = SimpleNamespace(
        provider="ElecFeeFixed" if values["fees"] else None,
        elecfeefixed=ElecFeeFixedCommonSettings.model_validate(values["fees"] or {}),
    )
    config.elecprice = SimpleNamespace(
        provider=values["elecprice"],
        energycharts=SimpleNamespace(bidding_zone=values["elecprice_zone"]),
        smard=SimpleNamespace(filter_id=values["filter_id"], region=values["region"]),
        tibber=SimpleNamespace(access_token="fixture", home_id=None),  # noqa: S106
    )
    config.feedintariff = SimpleNamespace(
        provider=values["feedintariff"],
        direct_marketing_enabled=values["direct"],
        energycharts=SimpleNamespace(bidding_zone=values["feedintariff_zone"]),
        dvhubonline=SimpleNamespace(base_url="https://dvhub.online", zone=values["dvhub_zone"]),
    )


async def _step(step: dict[str, Any], container: Any) -> list[Any]:
    result = []
    for provider in container.providers:
        if not provider.enabled():
            continue
        error = None
        with messages() as logged:
            try:
                await provider._update_data(force_update=step.get("force", False))
            except Exception as exc:  # noqa: BLE001 - record failures including partial writes
                error = [type(exc).__name__, str(exc)]
        if isinstance(provider, ElecFeeFixed):
            continue
        section = _section(provider)
        rows = [
            [_stamp(r.date_time), getattr(r, RAW[section]), getattr(r, GROSS[section])]
            for r in provider.records
            if r.date_time.timestamp() >= step["from"]
        ]
        result.append(
            {
                "provider": provider.provider_id(),
                "error": error,
                "messages": logged,
                "outgoing": harness.PINS.take_outgoing(),
                "highest": _stamp(getattr(provider, "highest_orig_datetime", None)),
                "records": len(provider.records),
                "rows": rows,
            }
        )
    return result


def price_sequence(steps: str) -> list[Any]:
    """Update the selected providers once per step and return their records from ``from`` on."""
    values = dict(DEFAULTS)
    results = []
    with contextlib.ExitStack() as stack:
        stack.enter_context(patch.object(coreabc.SingletonMixin, "_instances", {}))
        stack.enter_context(patch("time.sleep", lambda _: None))
        stack.enter_context(patch.object(harness, "PINS", harness.Pins()))
        for obj, attr in (
            (requests.adapters.HTTPAdapter, "send"),
            (socket, "getaddrinfo"),
            (socket.socket, "connect"),
            (socket.socket, "connect_ex"),
        ):
            stack.enter_context(patch.object(obj, attr, getattr(obj, attr)))
        # Logged once per process.
        for zoned in (FeedInTariffEnergyCharts, FeedInTariffSMARD):
            stack.enter_context(patch.object(zoned, "_zone_warning_logged", False, create=True))
        send = requests.adapters.HTTPAdapter.send
        for cls in CLASSES:
            if cls in (ElecFeeFixed, FeedInTariffSMARD):
                continue
            request = inspect.getclosurevars(cls._request_forecast).nonlocals["func"]

            def uncached(self: Any, request: Any = request, **kwargs: Any) -> Any:
                kwargs.pop("force_update", None)
                return request(self, **kwargs)

            stack.enter_context(patch.object(cls, "_request_forecast", uncached))
        with stand_ins({"timezone": BERLIN, "ems_start": [DAY, BERLIN]}):
            container: Any = PredictionContainer(providers=[cls() for cls in CLASSES])
        stack.enter_context(patch.object(coreabc, "get_prediction", return_value=container))
        for step in json.loads(steps):
            values.update(step.get("set", {}))
            harness.set_clock(step["now"] * 1_000_000 + step.get("micros", 0))
            requests.adapters.HTTPAdapter.send = send  # type: ignore[method-assign]
            harness._pin_network([harness.Fixture.from_json(f) for f in step["fixtures"]])
            with stand_ins({"timezone": BERLIN, "ems_start": [step["start"], BERLIN]}) as config:
                _configure(config, values)

                async def run() -> list[Any]:
                    for name, first, count in step.get("history", []):
                        provider = container.provider_by_id(name)
                        key = RAW[_section(provider)]
                        for i in range(count):
                            moment = to_datetime(first + i * HOUR, in_timezone=BERLIN)
                            await provider.update_value(moment, key, _past(i))
                        last = to_datetime(first + (count - 1) * HOUR, in_timezone=BERLIN)
                        provider.highest_orig_datetime = last
                    return await _step(step, container)

                results.append(asyncio.run(run()))
            if harness.PINS.unanswered:
                raise RuntimeError(str(harness.PINS.unanswered))
    return results


def _past(i: int) -> float:
    return 0.0001 + (i % 24) / 1e6


def _get(url: str, body: Any, method: str = "GET", **options: Any) -> dict[str, Any]:
    text = body if isinstance(body, str) else json.dumps(body, separators=(",", ":"))
    return harness.Fixture(method, url, body=text.encode(), **options).to_json()


def _prices(first: int, count: int, step: int = HOUR, base: float = 50.0) -> list[Any]:
    return [(first + i * step, base + 7.0 * (i % 5) - 3.0 * (i % 3)) for i in range(count)]


def _energy(points: list[Any], **options: Any) -> dict[str, Any]:
    body = {
        "license_info": "CC BY",
        "unit": "EUR/MWh",
        "deprecated": False,
        "unix_seconds": [t for t, _ in points],
        "price": [p for _, p in points],
    }
    return _get(URLS["energycharts"], body, **options)


def _smard(points: list[Any], filter_id: int = 4169, region: str = "DE") -> list[dict[str, Any]]:
    stamp = (points[0][0] - 7 * 86400) * 1000
    chunk = {
        "meta_data": {"version": 1, "created": points[0][0] * 1000},
        "series": [[t * 1000, p] for t, p in points],
    }
    base = f"{SMARD}/{filter_id}/{region}"
    return [
        _get(f"{base}/index_quarterhour.json", {"timestamps": [stamp]}),
        _get(f"{base}/{filter_id}_{region}_quarterhour_{stamp}.json", chunk),
    ]


def _tibber(history: list[Any], today: list[Any], tomorrow: list[Any]) -> dict[str, Any]:
    def nodes(points: list[Any]) -> list[dict[str, Any]]:
        return [
            {
                "startsAt": to_datetime(t, in_timezone=BERLIN).isoformat(),
                "total": p / 1000 + 0.2,
                "energy": p / 1000,
            }
            for t, p in points
        ]

    subscription = {
        "priceInfoRange": {"nodes": nodes(history)},
        "priceInfo": {"today": nodes(today), "tomorrow": nodes(tomorrow)},
    }
    homes = [{"id": "home", "currentSubscription": subscription}]
    return _get(URLS["tibber"], {"data": {"viewer": {"homes": homes}}}, "POST")


def _dvhub(points: list[Any], **options: Any) -> dict[str, Any]:
    body = {"data": [{"ts": t, "price": p} for t, p in points]}
    return _get(URLS["dvhubonline"], body, **options)


def _fees(minutes: str) -> dict[str, Any]:
    """Fees that change within an hour."""

    def windows(first: float, second: float) -> dict[str, Any]:
        return {
            "windows": [
                {"start_time": "00:00", "end_time": f"00:{minutes}", "value": first},
                {"start_time": f"00:{minutes}", "end_time": "00:00", "value": second},
            ]
        }

    return {
        "consumption_amt_kwh": windows(0.05, 0.11),
        "consumption_percent_amt": windows(19, 7),
        "feedin_amt_kwh": windows(0.004, 0.002),
        "feedin_percent_amt": windows(0, 3),
    }


def _at(seconds: int, fixtures: list[Any], **options: Any) -> dict[str, Any]:
    """A step ``seconds`` after midnight, with the start of the energy management in its hour."""
    now = DAY + seconds
    start = now - now % HOUR
    return {"now": now, "start": start, "from": start - HOUR, "fixtures": fixtures, **options}


def _markets(case: Case) -> None:
    both = {"elecprice": "ElecPriceEnergyCharts", "feedintariff": "FeedInTariffEnergyCharts"}
    old = _energy(_prices(DAY - 48 * HOUR, 72))
    new = _energy(_prices(DAY - 24 * HOUR, 48, base=90.0))
    down = _energy([], error="connection")
    later = 13 * HOUR
    for label, options in (("own", {}), ("mirrored", {"direct": True})):
        case.call(
            f"energy-charts zone {label}",
            json.dumps(
                [
                    _at(0, [old], set={**both, **options}),
                    # Only the purchase price has the new zone, so nothing is mirrored.
                    _at(600, [new], set={"elecprice_zone": "AT"}),
                    _at(1200, [down], set={"elecprice_zone": "FR", "feedintariff_zone": "FR"}),
                    _at(1800, [new]),
                    _at(later, [old]),
                    # The new zone fails, so the old prices are gone.
                    _at(later + 60, [down], set={"elecprice_zone": "HR"}),
                    _at(later + 120, [new], set={"feedintariff_zone": "HR", "hours": 12}),
                ]
            ),
        )
    smard = {"elecprice": "ElecPriceSMARD", "feedintariff": "FeedInTariffSMARD"}
    quarters = _prices(DAY - 6 * HOUR, 120, 900)
    late = {"from": DAY + 20 * HOUR}
    for label, options in (("own", {}), ("mirrored", {"direct": True})):
        case.call(
            f"smard series {label}",
            json.dumps(
                [
                    _at(0, _smard(quarters), set={**smard, **options}, **late),
                    _at(60, _smard(quarters, region="AT"), set={"region": "AT"}, **late),
                    _at(120, _smard(quarters, 4170, "AT"), set={"filter_id": 4170}, **late),
                    # The mirror needs the same zone: another filter is no bidding zone.
                    _at(
                        180,
                        [*_smard(quarters, 4170, "AT"), old],
                        set={"feedintariff": "FeedInTariffEnergyCharts", "feedintariff_zone": "AT"},
                        **late,
                    ),
                    _at(
                        240,
                        [*_smard(quarters, region="AT"), old],
                        set={"filter_id": 4169, "hours": 25},
                        **late,
                    ),
                ]
            ),
        )


def _outages(case: Case) -> None:
    down = _energy([], error="connection")
    refused = _energy([], status=503)
    both = {"elecprice": "ElecPriceEnergyCharts", "feedintariff": "FeedInTariffEnergyCharts"}
    # Enough history for a request from the last published price on.
    past = [[name, DAY - 400 * HOUR, 400] for name in both.values()]
    case.call(
        "pause after an outage",
        json.dumps(
            [
                _at(0, [down], set=both, history=past),
                _at(899, [_energy(_prices(DAY, 24))]),
                _at(899, [refused], force=True),
                _at(899, [refused]),
                _at(900, [down]),
                _at(1799, []),
                _at(1800, [_energy(_prices(DAY, 24))]),
                _at(1860, []),
            ]
        ),
    )
    case.call(
        "days an outage missed",
        json.dumps(
            [
                _at(0, [_energy(_prices(DAY, 24))], set=both, history=past),
                _at(50 * HOUR, [down]),
                _at(51 * HOUR, [_energy(_prices(DAY + 24 * HOUR, 48, base=80.0))]),
                _at(51 * HOUR + 60, []),
            ]
        ),
    )
    case.call(
        "mirror after an outage",
        json.dumps(
            [
                _at(0, [_energy(_prices(DAY, 24))], set={**both, "direct": True}, history=past),
                _at(74 * HOUR, [down], **{"from": DAY + 20 * HOUR}),
                _at(
                    75 * HOUR,
                    [_energy(_prices(DAY + 24 * HOUR, 72, base=80.0))],
                    **{"from": DAY + 20 * HOUR},
                ),
                _at(75 * HOUR + 60, [], **{"from": DAY + 20 * HOUR}),
            ]
        ),
    )
    template = json.loads(
        (
            reference.source_checkout() / "tests/testdata/elecpriceforecast_akkudoktor_1.json"
        ).read_text()
    )
    hourly = {
        "meta": template["meta"],
        "values": [
            {
                **template["values"][0],
                "start": to_datetime(t, in_timezone="UTC").isoformat(),
                "marketprice": p,
                "marketpriceEurocentPerKWh": p / 10,
            }
            for t, p in _prices(DAY - 24 * HOUR, 48)
        ],
    }
    quarters = _tibber([], _prices(DAY, 96, 900), [])
    for name, answer in (("Akkudoktor", _get(URLS["akkudoktor"], hourly)), ("Tibber", quarters)):
        url = URLS[name.lower()]
        method = "POST" if name == "Tibber" else "GET"
        case.call(
            f"{name} tariff bridges the days without prices",
            json.dumps(
                [
                    _at(10 * HOUR, [answer], set={"feedintariff": f"FeedInTariff{name}"}),
                    _at(27 * HOUR, [_get(url, "", method, error="connection")]),
                ]
            ),
        )


def _history(case: Case) -> None:
    both = {"elecprice": "ElecPriceEnergyCharts", "feedintariff": "FeedInTariffEnergyCharts"}
    today = _prices(DAY, 24)
    incomplete = _energy([point for i, point in enumerate(today) if i != 3])
    corrected = _energy(_prices(DAY - 24 * HOUR, 48, base=80.0))
    midnight = {"start": DAY, "from": DAY - 24 * HOUR}
    # The published prices cover the horizon in each of these updates.
    case.call(
        "short history behind published prices",
        json.dumps(
            [
                _at(0, [incomplete], set=both, **midnight),
                _at(3720, [corrected], **midnight),
            ]
        ),
    )
    case.call(
        "outage with a short history",
        json.dumps(
            [
                _at(0, [incomplete], set=both, **midnight),
                _at(3720, [_energy([], error="connection")], **midnight),
                _at(3780, [], **midnight),
                _at(3720 + 900, [corrected], **midnight),
            ]
        ),
    )
    past = [[name, DAY - 400 * HOUR, 400] for name in both.values()]
    case.call(
        "enough history behind published prices",
        json.dumps([_at(0, [_energy(today)], set=both, history=past), _at(3720, [])]),
    )
    # The history has 336 prices, then one more. The next ones are published.
    edge = _energy(_prices(DAY - 336 * HOUR, 360))
    case.call(
        "history of two weeks",
        json.dumps([_at(0, [edge], set=both), _at(60, [edge]), _at(HOUR, [])]),
    )
    quarters = _prices(DAY - 100 * HOUR, 401, 900)
    sparse = [(t, p if i < 8 or i == 400 else None) for i, (t, p) in enumerate(quarters)]
    case.call(
        "quarter-hours before a long gap",
        json.dumps([_at(0, [_energy(sparse)], set=both, **{"from": DAY - 100 * HOUR})]),
    )
    # The pause ends with the second it falls into.
    down = _energy([], error="connection")
    case.call(
        "pause within a second",
        json.dumps(
            [
                _at(0, [down], set=both, history=past, micros=900_000),
                _at(899, [], micros=999_999),
                _at(900, [_energy(today)], micros=100_000),
            ]
        ),
    )


def _slots(case: Case) -> None:
    tibber = {"elecprice": "ElecPriceTibber", "feedintariff": "FeedInTariffTibber"}
    quarters = _prices(DAY, 96, 900)
    hours = _prices(DAY, 24, base=70.0)
    recent = _prices(DAY - 24 * HOUR + 900, 95 + 41, 900)
    case.call(
        "tibber answers hourly after quarter-hours",
        json.dumps(
            [
                _at(10 * HOUR, [_tibber(recent[:95], quarters, [])], set=tibber),
                # The history of the hourly fallback has quarter-hours up to now.
                _at(10 * HOUR + 60, [_tibber(recent, hours, [])]),
                _at(11 * HOUR, [_tibber(recent, hours[:3], [])]),
                _at(12 * HOUR, [_tibber(recent[:95], hours[:1], [])]),
                _at(13 * HOUR, [_tibber(recent[:95], quarters, _prices(DAY + 24 * HOUR, 24))]),
            ]
        ),
    )
    missing = [point for i, point in enumerate(quarters) if i not in (3, 4, 9, 10, 11, 12)]
    dvhub = {"feedintariff": "FeedInTariffDvhubOnline"}
    case.call(
        "dvhub withdraws prices",
        json.dumps(
            [
                _at(HOUR, [_dvhub(quarters)], set={**dvhub, "fees": _fees("15")}),
                _at(HOUR + 60, [_dvhub(missing)]),
                _at(HOUR + 120, [_dvhub(quarters[:20:2])]),
                _at(HOUR + 180, [_dvhub(quarters[4:5])]),
                _at(HOUR + 240, [_dvhub([], error="connection")], set={"dvhub_zone": "AT"}),
                _at(HOUR + 300, [_dvhub(quarters[4:8])]),
            ]
        ),
    )
    both = {"elecprice": "ElecPriceEnergyCharts", "feedintariff": "FeedInTariffEnergyCharts"}
    gaps = [(t, None if i in (2, 5) else p) for i, (t, p) in enumerate(_prices(DAY - 6 * HOUR, 14))]
    case.call(
        "hourly prices with quarter-hour fees",
        json.dumps(
            [
                _at(0, [_energy(_prices(DAY, 6))], set={**both, "fees": _fees("45")}),
                _at(60, [_energy(gaps)]),
                _at(120, [_energy([(t, None) for t, _ in gaps])], set={"hours": 9}),
            ]
        ),
    )


def record() -> list[Case]:
    """Record the sequences, with the network and clocks restored afterwards."""
    case = Case(
        "pricesequence/price_sequence",
        price_sequence,
        "Purchase prices and feed-in tariffs over several updates.",
    )
    with _quiet(), contextlib.ExitStack() as stack:
        stack.enter_context(patch.object(harness, "_CLOCKS", stack))
        stack.enter_context(patch.object(pd.Timestamp, "now", pd.Timestamp.now))
        harness._pin_clock(DAY * 1_000_000)
        _markets(case)
        _outages(case)
        _history(case)
        _slots(case)
    return [case]
