"""Offline updates of fixed fees and feed-in tariffs, with their optimizer reads."""

import asyncio
import contextlib
import inspect
import json
import socket
from collections.abc import Sequence
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

import numpy as np
import pandas as pd
import requests
from akkudoktoreos.core import coreabc
from akkudoktoreos.prediction.elecfeefixed import ElecFeeFixed, ElecFeeFixedCommonSettings
from akkudoktoreos.prediction.elecpriceakkudoktor import ElecPriceAkkudoktor
from akkudoktoreos.prediction.elecpriceenergycharts import ElecPriceEnergyCharts
from akkudoktoreos.prediction.elecpricesmard import ElecPriceSMARD
from akkudoktoreos.prediction.feedintariffakkudoktor import FeedInTariffAkkudoktor
from akkudoktoreos.prediction.feedintariffdvhubonline import FeedInTariffDvhubOnline
from akkudoktoreos.prediction.feedintariffenergycharts import FeedInTariffEnergyCharts
from akkudoktoreos.prediction.feedintarifffixed import (
    FeedInTariffFixed,
    FeedInTariffFixedCommonSettings,
)
from akkudoktoreos.prediction.feedintarifftibber import FeedInTariffTibber
from akkudoktoreos.prediction.predictionabc import PredictionContainer
from akkudoktoreos.utils.datetimeutil import to_datetime, to_duration

from parity import reference
from parity.case import Case
from parity.datastandin import stand_ins
from parity.logcapture import messages
from parity.rest import harness
from parity.targets.datasequence import _quiet

BERLIN = "Europe/Berlin"
START = 1733785200
PROVIDERS: dict[str, Any] = {
    "fee": ElecFeeFixed,
    "fixed": FeedInTariffFixed,
    "akkudoktor": FeedInTariffAkkudoktor,
    "energycharts": FeedInTariffEnergyCharts,
    "tibber": FeedInTariffTibber,
    "dvhubonline": FeedInTariffDvhubOnline,
}
URLS = {
    "akkudoktor": "https://api.akkudoktor.net/prices",
    "energycharts": "https://api.energy-charts.info/price",
    "tibber": "https://api.tibber.com/v1-beta/gql",
    "dvhubonline": "https://dvhub.online/api/prices",
}
FEES = ["consumption_amt_kwh", "consumption_percent_amt", "feedin_amt_kwh", "feedin_percent_amt"]
RAW = "feed_in_tariff_raw_wh"
GROSS = "feed_in_tariff_wh"
PURCHASE = "elecprice_marketprice_raw_wh"


def _windows(rows: list[list[Any]]) -> dict[str, Any]:
    return {"windows": [{"start_time": t, "duration": d, "value": v} for t, d, v in rows]}


def _stamp(value: Any) -> int | None:
    return None if value is None or pd.isna(value) else int(value.timestamp() * 1_000_000)


async def _update(name: str, setup: dict[str, Any], config: Any) -> dict[str, Any]:
    cls = PROVIDERS[name]
    config.prediction = SimpleNamespace(hours=setup["hours"])
    config.feedintariff = SimpleNamespace(
        provider=cls.provider_id() if setup["enabled"] else None,
        direct_marketing_enabled=setup["direct"],
        energycharts=SimpleNamespace(bidding_zone=setup["zone"]),
        dvhubonline=SimpleNamespace(base_url="https://dvhub.online", zone=setup["zone"]),
        feedintarifffixed=FeedInTariffFixedCommonSettings.model_validate(
            {"feed_in_tariff_amt_kwh": _windows(setup["windows"])}
        ),
    )
    config.elecfee = SimpleNamespace(
        provider="ElecFeeFixed" if setup["fees"] is not None else None,
        elecfeefixed=ElecFeeFixedCommonSettings.model_validate(
            {key: _windows(rows) for key, rows in zip(FEES, setup["fees"] or [])}
        ),
    )
    config.elecprice = SimpleNamespace(
        provider=setup["purchase"],
        tibber=SimpleNamespace(access_token=setup["token"], home_id=setup["home"]),
        energycharts=SimpleNamespace(bidding_zone=setup["purchase_zone"]),
        smard=SimpleNamespace(filter_id=setup["filter_id"], region=setup["region"]),
    )
    provider = cls()
    fee = ElecFeeFixed()
    prediction: Any = PredictionContainer(providers=[fee])
    if name != "fee" and setup["fees"] is not None:
        await fee._update_data()
    if setup["mirror"] or setup["purchase"]:
        purchase = {
            "ElecPriceSMARD": ElecPriceSMARD,
            "ElecPriceEnergyCharts": ElecPriceEnergyCharts,
        }.get(setup["purchase"], ElecPriceAkkudoktor)()
        for stamp, value in setup["mirror"]:
            await purchase.update_value(to_datetime(stamp, in_timezone=BERLIN), PURCHASE, value)
        prediction.providers.append(purchase)
    for stamp, value in setup["prior"]:
        await provider.update_value(to_datetime(stamp, in_timezone=BERLIN), RAW, value)
    if setup["highest"] is not None:
        provider.highest_orig_datetime = to_datetime(setup["highest"], in_timezone=BERLIN)
    error = None
    with patch.object(coreabc, "get_prediction", return_value=prediction):
        for _ in range(setup["updates"]):
            error = None
            try:
                await provider._update_data(force_update=setup["force"])
            except Exception as exc:  # noqa: BLE001 - record failures including partial writes
                error = [type(exc).__name__, str(exc)]
    keys = [key for key in provider.record_keys if key != "date_time"]
    rows = [[_stamp(r.date_time), *(getattr(r, key) for key in keys)] for r in provider.records]
    arrays = []
    start = provider.ems_start_datetime
    if start and error is None and setup["hours"]:
        for key in keys[:4] if name == "fee" else [GROSS]:
            for seconds in (900, 3600):
                values = await provider.key_to_array(
                    key=key,
                    start_datetime=start,
                    end_datetime=start.add(hours=setup["hours"]),
                    interval=to_duration(seconds),
                    fill_method="ffill",
                )
                arrays.append(values.tolist())
    return {
        "provider": provider.provider_id(),
        "enabled": provider.enabled(),
        "history": provider.historic_hours_min(),
        "error": error,
        "keys": keys,
        "rows": rows,
        "arrays": arrays,
        "highest": _stamp(getattr(provider, "highest_orig_datetime", None)),
        "updated": _stamp(provider.update_datetime),
    }


def update_data(name: str, setup: dict[str, Any], fixtures: str) -> dict[str, Any]:
    """Run the real request body without the framework's disk cache, using only fixtures."""
    cls = PROVIDERS[name]
    start = setup["start"]
    ems = None if start is None else [start, BERLIN]
    waits: list[int] = []
    harness.set_clock(setup["now"] * 1_000_000)
    with contextlib.ExitStack() as stack:
        stack.enter_context(patch.object(coreabc.SingletonMixin, "_instances", {}))
        stack.enter_context(patch("time.sleep", waits.append))
        stack.enter_context(patch.object(harness, "PINS", harness.Pins()))
        for obj, attr in (
            (requests.adapters.HTTPAdapter, "send"),
            (socket, "getaddrinfo"),
            (socket.socket, "connect"),
            (socket.socket, "connect_ex"),
        ):
            stack.enter_context(patch.object(obj, attr, getattr(obj, attr)))
        harness._pin_network([harness.Fixture.from_json(f) for f in json.loads(fixtures)])
        if name in URLS:
            request = inspect.getclosurevars(cls._request_forecast).nonlocals["func"]

            def uncached(self: Any, **kwargs: Any) -> Any:
                kwargs.pop("force_update", None)
                return request(self, **kwargs)

            stack.enter_context(patch.object(cls, "_request_forecast", uncached))
        # The warning about the zone is logged once per process.
        stack.enter_context(patch.object(cls, "_zone_warning_logged", False, create=True))
        with stand_ins({"timezone": BERLIN, "ems_start": ems}) as config, messages() as logged:
            result = asyncio.run(_update(name, setup, config))
        if harness.PINS.unanswered:
            raise RuntimeError(str(harness.PINS.unanswered))
        return {**result, "outgoing": harness.PINS.outgoing, "waits": waits, "messages": logged}


def _setup(**kwargs: Any) -> dict[str, Any]:
    return {
        "start": START,
        "now": START,
        "hours": 2,
        "zone": "DE-LU",
        "enabled": True,
        "windows": [],
        "fees": None,
        "token": "fixture",
        "home": None,
        "direct": False,
        "purchase": None,
        "purchase_zone": "DE-LU",
        "region": "DE",
        "filter_id": 4169,
        "mirror": [],
        "prior": [],
        "highest": None,
        "force": False,
        "updates": 1,
        **kwargs,
    }


def _fixtures(name: str, data: Any, status: int = 200, error: str | None = None) -> str:
    body = data if isinstance(data, str) else json.dumps(data)
    fixture = harness.Fixture(
        "POST" if name == "tibber" else "GET",
        URLS[name],
        status=status,
        body=body.encode(),
        error=error,
    )
    return json.dumps([fixture.to_json()])


def _answer(
    name: str, template: dict[str, Any], points: Sequence[tuple[int, Any]]
) -> dict[str, Any]:
    def iso(t: int) -> str:
        return to_datetime(t, in_timezone="UTC").isoformat()

    if name == "akkudoktor":
        return {
            "meta": template["meta"],
            "values": [
                {**template["values"][0], "start": iso(t), "marketprice": price}
                for t, price in points
            ],
        }
    if name == "energycharts":
        return {**template, "unix_seconds": [t for t, _ in points], "price": [p for _, p in points]}
    if name == "tibber":
        nodes = [{"startsAt": iso(t), "energy": p / 1000, "total": 0.41} for t, p in points]
        subscription = {
            "priceInfoRange": {"nodes": nodes[:2]},
            "priceInfo": {"today": nodes[2:6], "tomorrow": nodes[6:]},
        }
        return {
            "data": {
                "viewer": {
                    "homes": [
                        {"id": "inactive"},
                        {"id": "active", "currentSubscription": subscription},
                    ]
                }
            }
        }
    return {"data": [{"ts": t, "price": p} for t, p in points]}


def _schedules(rng: np.random.Generator) -> list[list[list[Any]]]:
    return [
        [["00:00", "1 hour", rng.random() * scale], ["01:00", "23 hours", rng.random() * scale]]
        for scale in (0.03, 20.0, 0.01, 12.0)
    ]


def _fixed(case: Case, name: str, rng: np.random.Generator) -> None:
    case.call("empty schedules", name, _setup(), "[]")
    schedules = [[["00:00", "24 hours", 0.1]], [], [], []] if name == "fee" else None
    case.call("null hours", name, _setup(hours=None, fees=schedules), "[]")
    case.call("no start", name, _setup(start=None, fees=schedules), "[]")
    if name == "fee":
        case.call("empty without start", name, _setup(start=None), "[]")
    for i in range(96):
        fees = _schedules(rng)
        if i % 3 == 0:
            fees[i % 4] = []
        windows = [["00:00", "1 hour", rng.random()], ["01:00", "23 hours", rng.random()]]
        if i % 7 == 0:
            windows.pop()
        start = (START, 1711843200, 1729987200, START + 407)[i % 4]
        setup = _setup(
            start=start,
            hours=1 + i % 5,
            fees=fees if name == "fee" or i % 2 else None,
            windows=windows if name == "fixed" else [],
        )
        case.call(f"window {i}", name, setup, "[]")
    case.call(
        "zero hours",
        name,
        _setup(hours=0, windows=[["00:00", "24 hours", 0.1]], fees=_schedules(rng)),
        "[]",
    )


def _remote(case: Case, name: str, rng: np.random.Generator) -> None:
    template = {}
    if name in ("energycharts", "akkudoktor"):
        folder = reference.source_checkout() / "tests" / "testdata"
        filename = (
            "elecpriceforecast_akkudoktor_1.json"
            if name == "akkudoktor"
            else "elecpriceforecast_energycharts.json"
        )
        template = json.loads((folder / filename).read_text())
        case.call("upstream", name, _setup(), _fixtures(name, template))

    def call(label: str, data: Any, **settings: Any) -> None:
        case.call(label, name, _setup(**settings), _fixtures(name, data))

    step = 3600 if name == "akkudoktor" else 900
    for i in range(90):
        start = (START, 1711843200, 1729987200)[i % 3]
        interval = 3600 if name == "energycharts" and i % 2 else step
        points = [(start + j * interval, rng.uniform(-150, 300)) for j in range(-2, 2 + i % 10)]
        if i % 4 == 0:
            points.pop(2)
        if i % 5 == 0:
            points.reverse()
        if i % 6 == 0:
            points.append((points[0][0], 91.25))
        call(
            f"prices {i}",
            _answer(name, template, points),
            start=start,
            now=start,
            hours=1 + i % 4,
            fees=_schedules(rng) if i % 3 == 0 else None,
            zone="AT" if i % 5 == 0 else "DE-LU",
            enabled=i != 0,
        )
    if name in ("energycharts", "akkudoktor"):
        daily = [(START + i * 3600, float((i % 24) ** 2) / 7.0) for i in range(-50, 1)]
        call("daily ETS", _answer(name, template, daily), hours=3)
    call("null hours", _answer(name, template, [(START, 1.0), (START + step, 2.0)]), hours=None)
    call("empty", _answer(name, template, []))
    call("one value", _answer(name, template, [(START, 49.0)]))
    call("missing start", {}, start=None)
    call("missing fields", {})
    call("null", None)
    call("wrong type", {"price": "x", "data": 4})
    call("malformed", "{")
    case.call("status", name, _setup(), _fixtures(name, {}, status=503))
    case.call("connection", name, _setup(), _fixtures(name, {}, error="connection"))
    if name != "dvhubonline":
        prior = [[START + i * step, i / 1e5] for i in range(-6, -1)]
        call("retain history on outage", {}, prior=prior, highest=prior[-1][0], hours=3)
        case.call(
            "two updates in an outage",
            name,
            _setup(prior=prior, highest=prior[-1][0], hours=3, updates=2),
            _fixtures(name, {}, error="connection"),
        )
    if name == "tibber":
        data = _answer(name, template, [(START, 1.0), (START + 3600, 2.0)])
        call("no token", data, token=None)
        call("unknown home", data, home="other")
        call("unsubscribed", data, home="inactive")
        call("no subscriptions", {"data": {"viewer": {}}})
        call("hourly", data, home="active")
        call("graphql errors", {"errors": [{"message": "a"}, {"message": "b"}]})
        del data["data"]["viewer"]["homes"][1]["currentSubscription"]["priceInfoRange"]["nodes"][0][
            "energy"
        ]
        call("no energy", data)
    elif name == "dvhubonline":
        call(
            "skip entries",
            {
                "data": [
                    None,
                    [],
                    {},
                    {"ts": "bad", "price": 2},
                    {"ts": START, "price": "bad"},
                    {"ts": START, "price": " 4_2 "},
                    {"ts": START + 900, "price": True},
                    {"ts": START + 1800, "price": None},
                ]
            },
        )
        call("overflow", {"data": [{"ts": 10**30, "price": 2}]})
    elif name == "akkudoktor":
        data = _answer(name, template, [(START, 10.0)])
        data["values"][0]["start"] = "bad"
        call("invalid timestamp", data)
        data["values"][0]["marketprice"] = None
        call("null price", data)
    else:
        call("mirror null hours", {}, hours=None, direct=True, purchase="ElecPriceSMARD")
        call("unequal lengths", {**template, "price": [1.0, 2.0]})
        call("null price", {**template, "price": [None]})
        call(
            "some null prices",
            _answer(
                name,
                template,
                [(START + i * 900, None if i in (1, 6) else 9.5 * i) for i in range(8)],
            ),
        )
        mirror = [[START + i * 900, i / 1e5] for i in range(-3, 8)]
        for purchase in ("ElecPriceAkkudoktor", "ElecPriceSMARD", "ElecPriceEnergyCharts"):
            call(purchase, {}, direct=True, purchase=purchase, mirror=mirror, fees=_schedules(rng))
        for label, rows, zone in (
            ("too short", mirror[:1], "DE-LU"),
            ("gap", mirror[:-3], "DE-LU"),
            ("zone", mirror, "AT"),
            ("no series", [], "DE-LU"),
        ):
            call(
                label, {}, direct=True, purchase="ElecPriceSMARD", mirror=rows, zone=zone, updates=2
            )
        call(
            "other filter",
            {},
            direct=True,
            purchase="ElecPriceSMARD",
            mirror=mirror,
            filter_id=4170,
        )
        # The whole mirror is compared: the first slot that differs is written with all after it.
        week = [[START + i * 3600, i % 7 / 1e5] for i in range(-160, 8)]
        held = [list(row) for row in week if row[0] < START]
        for label, prior in (("held week", held), ("changed week", [*held[:60], *held[62:]])):
            call(label, {}, direct=True, purchase="ElecPriceSMARD", mirror=week, prior=prior)
        prior = [[START + i * 3600, i / 1e6] for i in range(-337, 24)]
        for label, hour, force in (
            ("complete", 13, False),
            ("published", 14, False),
            ("force", 13, True),
        ):
            call(label, {}, prior=prior, highest=prior[-1][0], now=START + hour * 3600, force=force)


def record() -> list[Case]:
    """Record each provider independently, with the network and clocks restored afterwards."""
    cases = []
    rng = np.random.default_rng(20261213)
    with _quiet(), contextlib.ExitStack() as stack:
        stack.enter_context(patch.object(harness, "_CLOCKS", stack))
        stack.enter_context(patch.object(pd.Timestamp, "now", pd.Timestamp.now))
        harness._pin_clock(START * 1_000_000)
        for name in PROVIDERS:
            case = Case(
                f"tarifffeed/{name}/update_data",
                update_data,
                "Provider records, errors, requests, clock and optimizer arrays.",
            )
            if name in URLS:
                _remote(case, name, rng)
            else:
                _fixed(case, name, rng)
            cases.append(case)
    return cases
