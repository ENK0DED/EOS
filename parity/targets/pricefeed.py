"""Offline updates of the four electricity price services and the shared price base."""

import asyncio
import json
import random
from pathlib import Path
from typing import Any
from unittest.mock import patch

import numpy as np

from akkudoktoreos.optimization.forecast import bounded_forecast_array
from akkudoktoreos.prediction import elecpriceenergycharts, elecpricesmard
from akkudoktoreos.prediction.elecpriceakkudoktor import ElecPriceAkkudoktor
from akkudoktoreos.prediction.elecpricetibber import ElecPriceTibber
from akkudoktoreos.utils.datetimeutil import to_datetime, to_duration
from parity.case import Case
from parity.pricestandin import Network, fee_provider, instant, stand_ins, uncached
from parity.rest.harness import Fixture
from parity.targets.datetimeutil import frozen_process

CLASSES: dict[str, Any] = {
    "akkudoktor": ElecPriceAkkudoktor,
    "energycharts": elecpriceenergycharts.ElecPriceEnergyCharts,
    "smard": elecpricesmard.ElecPriceSMARD,
    "tibber": ElecPriceTibber,
}
URLS = {
    "akkudoktor": "https://api.akkudoktor.net/prices",
    "energycharts": "https://api.energy-charts.info/price",
    "tibber": "https://api.tibber.com/v1-beta/gql",
}
RAW = "elecprice_marketprice_raw_wh"
GROSS = "elecprice_marketprice_wh"
START = 1733785200
ZONE = "Europe/Berlin"


async def _run(name: str, setup: dict[str, Any], network: Network) -> list[Any]:
    cls = CLASSES[name]
    cls.reset_instance()
    now = setup["now"] * 1_000_000
    with frozen_process(now), stand_ins(setup, None, now):
        fees = await fee_provider(setup["fees"]) if "fees" in setup else None
        with (
            stand_ins(setup, fees, now),
            patch.object(cls, "_request_forecast", uncached(cls)),
            network.pinned([elecpriceenergycharts, elecpricesmard]),
        ):
            provider = cls()
            start = provider.ems_start_datetime
            if "highest" in setup:
                provider.highest_orig_datetime = to_datetime(setup["highest"], in_timezone=ZONE)
                for pos in range(setup["history"]):
                    await provider.update_value(
                        to_datetime(setup["highest"] - pos * 3600), {RAW: 0.0001 + pos / 1e8}
                    )
            error = None
            try:
                await provider._update_data(force_update=setup.get("force", False))
            except Exception as exc:
                error = [type(exc).__name__, str(exc)]
            records = [
                [
                    instant(r.date_time),
                    getattr(r, RAW),
                    getattr(r, GROSS),
                    r.elecprice_marketprice_kwh,
                ]
                for r in provider.records
            ]
            arrays = []
            if start:
                for step in (3600, 900):
                    values = await bounded_forecast_array(
                        provider,
                        key=GROSS,
                        start_datetime=start,
                        end_datetime=start + to_duration("6 hours"),
                        interval=to_duration(step),
                    )
                    arrays.append(values.tolist())
            highest = getattr(provider, "highest_orig_datetime", None)
            updated = provider.update_datetime
            return [
                provider.provider_id(),
                provider.enabled(),
                error,
                network.outgoing(),
                network.sleeps,
                instant(highest) if highest else None,
                instant(updated) if updated else None,
                records,
                arrays,
            ]


def update(name: str, config: str, fixtures: str) -> list[Any]:
    """Record the request, exception, metadata, records and two optimizer grids."""
    return asyncio.run(_run(name, json.loads(config), Network(json.loads(fixtures))))


def _iso(stamp: int) -> str:
    return to_datetime(stamp, in_timezone="UTC").isoformat()


def _fixtures(name: str, body: Any, status: int, failure: bool) -> str:
    def answer(url: str, data: Any) -> dict[str, Any]:
        text = data if isinstance(data, str) else json.dumps(data, separators=(",", ":"))
        return Fixture(
            "POST" if name == "tibber" else "GET",
            url,
            status=status,
            body=text.encode(),
            error="connection" if failure else None,
        ).to_json()

    if name == "smard":
        base = "https://www.smard.de/app/chart_data/4169/DE/"
        rows = [answer(base + "index_quarterhour.json", body["index"])]
        for stamp, chunk in body.get("chunks", {}).items():
            rows.append(answer(base + f"4169_DE_quarterhour_{stamp}.json", chunk))
    else:
        rows = [answer(URLS[name], body)]
    return json.dumps(rows, separators=(",", ":"))


def _provider(name: str) -> Case:
    case = Case(
        f"pricefeed/update_{name}",
        update,
        "Fresh and retained prices, charges, errors and the optimizer grids.",
    )
    data = Path(__file__).resolve().parents[2] / "tests/testdata"
    ak = json.loads((data / "elecpriceforecast_akkudoktor_1.json").read_text())
    ec = json.loads((data / "elecpriceforecast_energycharts.json").read_text())
    sm = json.loads((data / "elecpriceresidualload_smard.json").read_text())

    def send(
        label: str,
        body: Any,
        start: int = START,
        status: int = 200,
        failure: bool = False,
        **options: Any,
    ) -> None:
        setup = {
            "provider": CLASSES[name].provider_id(),
            "ems_start": [_iso(start), ZONE],
            "now": start,
            "hours": 4,
            "timezone": ZONE,
            "access_token": "fixture",
            **options,
        }
        case.call(label, name, json.dumps(setup), _fixtures(name, body, status, failure))

    def packet(times: list[int], prices: list[Any]) -> Any:
        if name == "akkudoktor":
            return {
                "meta": ak["meta"],
                "values": [
                    dict(ak["values"][0], start=_iso(t), marketpriceEurocentPerKWh=p)
                    for t, p in zip(times, prices)
                ],
            }
        if name == "energycharts":
            return dict(ec, unix_seconds=times, price=prices)
        if name == "smard":
            stamp = (min(times, default=START) - 7 * 86400) * 1000
            return {
                "index": {"timestamps": [stamp, stamp]},
                "chunks": {
                    stamp: dict(sm["chunk"], series=[[t * 1000, p] for t, p in zip(times, prices)])
                },
            }
        points = [{"startsAt": _iso(t), "total": p, "energy": None} for t, p in zip(times, prices)]
        sub = {
            "priceInfoRange": {"nodes": points[:1]},
            "priceInfo": {"today": points[1:3], "tomorrow": points[3:]},
        }
        return {
            "data": {
                "viewer": {"homes": [{"id": "empty"}, {"id": "active", "currentSubscription": sub}]}
            }
        }

    if name == "akkudoktor":
        send("real", ak)
    if name == "energycharts":
        send("real", ec)
        send("unequal lengths", packet([START, START + 3600, START + 7200], [2, 5]))
    if name == "smard":
        stamp = sm["index"]["timestamps"][0]
        send("real", {"index": sm["index"], "chunks": {stamp: sm["chunk"]}}, stamp // 1000)
        send("no chunks", {"index": {"timestamps": []}})
        send(
            "missing metadata",
            {"index": {"timestamps": [stamp]}, "chunks": {stamp: {"series": []}}},
            stamp // 1000,
        )
        send(
            "broken chunk",
            {"index": {"timestamps": [stamp]}, "chunks": {stamp: "["}},
            stamp // 1000,
        )
    base = packet([START, START + 3600, START + 7200], [1.2, -4.5, 2.2])
    if name == "tibber":
        for label, body in [
            ("graphql", {"errors": [{"message": "one"}, {"message": "two"}]}),
            ("no home", {"data": {"viewer": {}}}),
            ("null subscription", {"data": {"viewer": {"homes": [{"id": "empty"}]}}}),
            ("errors empty", dict(base, errors=[])),
        ]:
            send(label, body)
        for home in ("empty", "absent", "active"):
            send("home " + home, base, home_id=home)
        send("token", base, access_token=None)
    if name in ("energycharts", "smard"):
        for history, highest, force in [
            (8, START + 3600, False),
            (400, START + 24 * 3600, False),
            (400, START + 24 * 3600, True),
            (400, START + 3600, False),
            (0, START, False),
        ]:
            send(
                f"retained {history} {highest} {force}",
                base,
                history=history,
                highest=highest,
                force=force,
                hours=1,
            )
        send("outage", base, history=6, highest=START - 3600, failure=True)
    for label, bad in [("broken", "{"), ("missing", {}), ("wrong type", []), ("null", None)]:
        send(label, {"index": bad} if name == "smard" else bad)
    send("empty", packet([], []))
    send("no start", base, ems_start=None)
    send("HTTP", base, status=503)
    send("connection", base, failure=True)
    send("null price", packet([START, START + 3600], [None, 1.0]))
    send("wrong price", packet([START], ["text"]))
    send("one", packet([START], [1.0]))
    rng = random.Random(257)  # noqa: S311 - deterministic parity data
    for n in range(90):
        start = [START, 1711843200, 1729987200][n % 3]
        step = [900, 1800, 3600, 1200, 900][n % 5]
        times = [start + (j - 2) * step for j in range(3 + n % 14)]
        if n % 4 == 0:
            times.pop(1)
        if n % 7 == 0:
            times.append(times[0])
        if n % 2 == 0:
            rng.shuffle(times)
        prices = [rng.uniform(-20, 110) for _ in times]
        extra: dict[str, Any] = {}
        if n % 3 != 1:
            extra["fees"] = [
                [(start + j * 3600) * 1000000, 0.000021 + 0.000002 * j, 19.0 if j < 2 else 7.0]
                for j in (-3, 0, 3, 6)
            ]
        send(
            f"native {n}",
            packet(times, prices),
            start,
            hours=n % 8 + 1,
            provider=None if n % 8 == 0 else CLASSES[name].provider_id(),
            **extra,
        )
    return case


def forecast(history: list[float], count: int, rate: int, tibber: bool) -> Any:
    """Compare seasonal selection at the reference thresholds."""
    provider = ElecPriceTibber()
    method = provider._predict_missing_prices if tibber else provider._predict
    try:
        return method(np.asarray(history), count, rate).tolist()
    except ValueError as exc:
        return str(exc)


def record() -> list[Case]:
    """Record all provider updates and the common fallback."""
    cases = [_provider(name) for name in CLASSES]
    case = Case("pricefeed/forecast", forecast, "Median and daily or weekly ETS.")
    rng = random.Random(251)  # noqa: S311 - deterministic parity data
    for tibber, sizes in [(False, [0, 1, 47, 48, 335, 336]), (True, [0, 168, 169, 840, 841])]:
        for size in sizes:
            case.call(
                f"{tibber} {size}",
                [rng.uniform(-0.0001, 0.0002) for _ in range(size)],
                4,
                1,
                tibber,
            )
    return [*cases, case]
