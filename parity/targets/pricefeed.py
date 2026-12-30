"""Offline updates of the four electricity price services and the shared price base."""

import asyncio
import json
import random
import tempfile
from types import SimpleNamespace
from pathlib import Path
from typing import Any
from unittest.mock import patch

import numpy as np
import pandas as pd

from akkudoktoreos.optimization.forecast import bounded_forecast_array
from akkudoktoreos.prediction import (
    elecpriceenergycharts,
    elecpriceresidualloadcore as core,
    elecpricerevision as revision,
    elecpricerevisionlive as live,
    elecpricesmard,
)
from akkudoktoreos.prediction.elecprice import elecprice_provider_ids
from akkudoktoreos.prediction.elecpriceabc import ElecPriceDataRecord
from akkudoktoreos.prediction.elecpriceakkudoktor import ElecPriceAkkudoktor
from akkudoktoreos.prediction.elecpricetibber import ElecPriceTibber
from akkudoktoreos.utils.datetimeutil import to_datetime, to_duration
from parity.case import Case
from parity.logcapture import messages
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


async def _update(provider: Any, setup: dict[str, Any]) -> list[str] | None:
    try:
        await provider._update_data(force_update=setup.get("force", False))
    except Exception as exc:
        return [type(exc).__name__, str(exc)]
    return None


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
            messages() as logged,
        ):
            provider = cls()
            start = provider.ems_start_datetime
            if "highest" in setup:
                provider.highest_orig_datetime = to_datetime(setup["highest"], in_timezone=ZONE)
                for pos in range(setup["history"]):
                    await provider.update_value(
                        to_datetime(setup["highest"] - pos * 3600), {RAW: 0.0001 + pos / 1e8}
                    )
            error = await _update(provider, setup)
            sent = network.outgoing()
            for later, fixtures in setup.get("then", []):
                then = Network(fixtures)
                with (
                    frozen_process(now + later * 1_000_000),
                    then.pinned([elecpriceenergycharts, elecpricesmard]),
                ):
                    error = await _update(provider, setup)
                    sent += then.outgoing()
                network.sleeps += then.sleeps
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
                sent,
                network.sleeps,
                instant(highest) if highest else None,
                instant(updated) if updated else None,
                records,
                arrays,
                logged,
            ]


def update(name: str, config: str, fixtures: str) -> list[Any]:
    """Record the request, exception, metadata, records, optimizer grids and messages."""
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
        send("refused", {"errors": [{"message": "x" * 400}]}, status=400)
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
        # No request while the pause lasts, then a second failure and the recovery.
        down, up = (json.loads(_fixtures(name, base, 200, failure)) for failure in (True, False))
        send(
            "outage and recovery",
            base,
            history=6,
            highest=START - 3600,
            failure=True,
            then=[[60, up], [900, down], [1860, up]],
        )
    for label, bad in [("broken", "{"), ("missing", {}), ("wrong type", []), ("null", None)]:
        send(label, {"index": bad} if name == "smard" else bad)
    send("empty", packet([], []))
    send("no start", base, ems_start=None)
    send("HTTP", base, status=503)
    send("connection", base, failure=True)
    # 35 elapsed days before the start are one calendar day more across this change of the clocks.
    spring = 1712700000
    send("spring", packet([spring, spring + 3600, spring + 7200], [1.0, 2.0, 3.0]), spring)
    send("null price", packet([START, START + 3600], [None, 1.0]))
    send("wrong price", packet([START], ["text"]))
    send("one", packet([START], [1.0]))
    send("zero horizon", base, hours=0)
    send("unset horizon", base, hours=None)
    send("empty fees", base, fees=[])
    if name == "energycharts":
        send("alternate zone", base, bidding_zone="AT")
        send("Croatia", base, bidding_zone="HR")
        send(
            "some null prices",
            packet(
                [START + i * 900 for i in range(9)], [None if i % 4 == 1 else i for i in range(8)]
            ),
        )
        send(
            "recent transition",
            packet(
                [START + i * 3600 for i in range(8)]
                + [START + 7 * 3600 + i * 900 for i in range(1, 6)],
                list(range(13)),
            ),
        )
    if name == "smard":
        stamps = [(START - 86400) * 1000, START * 1000]
        send(
            "overlap and missing prices",
            {
                "index": {"timestamps": [*reversed(stamps), stamps[0]]},
                "chunks": {
                    stamps[0]: dict(
                        sm["chunk"], series=[[START * 1000, 1.0], [(START - 3600) * 1000, 2.0]]
                    ),
                    stamps[1]: dict(
                        sm["chunk"],
                        series=[
                            [START * 1000, 3.0],
                            [(START + 900) * 1000, None],
                            [(START + 1800) * 1000, 4.0],
                        ],
                    ),
                },
            },
        )
    if name in ("tibber", "akkudoktor"):
        invalid = packet([START], [1.0])
        if name == "akkudoktor":
            invalid["values"][0]["start"] = "invalid"
        else:
            invalid["data"]["viewer"]["homes"][1]["currentSubscription"]["priceInfoRange"]["nodes"][
                0
            ]["startsAt"] = "invalid"
        send("invalid timestamp", invalid)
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
    result: Any
    with messages() as logged:
        try:
            result = method(np.asarray(history), count, rate).tolist()
        except ValueError as exc:
            result = str(exc)
    return [result, logged]


def metadata(descriptions: list[str]) -> list[Any]:
    """Return registered ids, the record keys and exact description matches."""
    return [
        elecprice_provider_ids(),
        ElecPriceDataRecord.record_keys(),
        ElecPriceDataRecord.record_keys_writable(),
        ElecPriceDataRecord.keys_from_descriptions(descriptions, threshold=1.0),
    ]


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
    fields = Case("pricefeed/metadata", metadata, "Price registry and record fields.")
    fields.call(
        "raw and gross",
        [
            "Raw electricity market price per Wh, always excluding fees [amount/Wh]",
            "Electricity market price per Wh, including fees if configured [amount/Wh]",
        ],
    )
    return [*cases, fields, case, _base(), *_revisions()]


def hours(day: str) -> list[int]:
    """Record UTC instants of a written market date."""
    return [instant(t) for t in revision.hours(day)]


def _grid(day: Any) -> tuple[pd.DatetimeIndex, pd.DatetimeIndex, list[int]]:
    grids = [revision.hours(day + to_duration((h, 0, 0, 0))) for h in range(1, 6)]
    return (
        grids[0],
        pd.DatetimeIndex(grids[1].append(grids[2:])),
        [h for h, index in enumerate(grids[1:], 2) for _ in index],
    )


def features(issue: str, mode: str) -> Any:
    """All model columns in fitting order, with gaps and changes of the clock."""
    day = to_datetime(issue, in_timezone=ZONE).date()
    d1, grid, horizon = _grid(day)
    frame = pd.DataFrame(
        {
            key: [float((i * (k + 1)) % 19) for i in range(len(grid))]
            for k, key in enumerate(revision.COMPONENTS)
        },
        index=grid,
    )
    frame["horizon"] = horizon
    frame["anchor"] = 1.25
    frame["curve_up10"] = 3.0
    frame["curve_down10"] = 4.0
    prev = frame.copy()
    prev["horizon"] += 1
    prev["anchor"] = 2.5
    for key in revision.COMPONENTS:
        prev[key] = 1.0
    known = pd.DataFrame({"actual": np.arange(len(d1), dtype=float), "curve": 3.0}, index=d1)
    if mode == "incomplete":
        known.iloc[0, 0] = np.nan
    if mode == "horizon":
        frame.loc[grid[0], "horizon"] = 5
    if mode == "duplicate":
        prev = pd.concat([prev, prev])
    result = revision.feature_frame(frame, known, prev, issue)
    if result is None:
        return None
    return np.array(result[revision.FEATURES["revision"]], dtype=float, order="C", copy=True)


def correct(issue: str, mode: str, fit: str) -> Any:
    """Publish with stub stage and curve and then read the same issue again."""
    day = to_datetime(issue, in_timezone=ZONE).date()
    d1, grid, horizon = _grid(day)
    now = to_datetime(issue + ("T12:59:00" if mode == "early" else "T13:00:00"), in_timezone=ZONE)
    known = pd.Series(12.0, index=d1)
    if mode == "incomplete":
        known.iloc[0] = np.nan
    if mode == "short":
        grid = grid[:-1]
    stage = pd.DataFrame(
        {
            "n": [1] * len(d1) + horizon,
            "resid_mw": 20000.0,
            "load_mw": 30000.0,
            "wind_on_mw": 5000.0,
            "wind_off_mw": 3000.0,
            "pv_mw": 2000.0,
        },
        index=d1.append(grid if mode != "short" else _grid(day)[1]),
    )
    if mode == "missing":
        stage.loc[grid[0], "pv_mw"] = np.nan
    with tempfile.TemporaryDirectory() as root:
        folder = Path(root) / revision.REVISION_DIRECTORY
        folder.mkdir()
        engine = SimpleNamespace(
            folder=Path(root),
            clock=lambda: pd.Timestamp(now),
            stage_a=SimpleNamespace(predict=lambda *a, **kw: stage),
            curve=SimpleNamespace(price_from_resid=lambda a, b, r: r / 2000.0),
        )
        monday = core.week_start(day).isoformat()
        if fit:
            (folder / f"weights-{monday}.json").write_text(fit)
        snap = folder / f"issue-{issue}.json"
        if mode == "old":
            snap.write_text("{}")
        if mode == "previous":
            yesterday = (day - to_duration("1 day")).isoformat()
            prev: dict[str, Any] = {
                "basis_version": core.BASIS_VERSION,
                "issue": yesterday,
                "hours": [t.isoformat() for t in grid],
                "raw": {
                    key: [1.0] * len(grid)
                    for key in [*revision.COMPONENTS, "curve_up10", "curve_down10", "anchor"]
                },
            }
            prev["raw"]["horizon"] = [h + 1 for h in horizon]
            (folder / f"issue-{yesterday}.json").write_text(json.dumps(prev))
        adjustments = (
            pd.Series([0.24 if i % 2 == 0 else 1.37 for i in range(len(grid))], index=grid)
            if mode == "previous"
            else None
        )
        fc = core.DayForecast(
            day,
            pd.Series(10.0, index=grid),
            pd.Series(20000.0, index=grid),
            1.25,
            24,
            adjustment=adjustments,
        )
        bands = None if mode == "no bands" else np.full((2, len(grid)), 7.0)

        def run() -> Any:
            result, q, meta = live.correct(engine, None, None, day, known, fc, bands)  # type: ignore[arg-type]
            return [result.point.tolist(), None if q is None else q.tolist(), meta]

        first = run()
        if not snap.exists() or mode == "old":
            return [first]
        saved = snap.read_bytes()
        doc = json.loads(saved)
        fc.point.iloc[:] = 8.0
        second = run()
        return [
            first,
            second,
            saved == snap.read_bytes(),
            doc["anchor_adjustment_ct"],
            doc["raw"]["anchor"],
            doc["d1"]["actual"],
            doc["hours"],
        ]


def _revisions() -> list[Case]:
    dates = Case("pricefeed/hours", hours, "Berlin 23, 24 and 25 hour days and written offsets.")
    for day in (
        "2026-03-29",
        "2026-11-23",
        "10/25/2026",
        "2026-10-25T00:00:00+09:00",
        "2026-10-25T23:30:00-05:00",
        "20261025T233000-0500",
        "2026-10-25t23:30:00-05:00",
        "2026/10/25 23:30:00-05:00",
        " 2026-10-25T23:30:00-05:00 ",
    ):
        dates.call(day, day)
    frame = Case(
        "pricefeed/features",
        features,
        "Ramps, published shapes and changes in every fitted column.",
    )
    for issue in ("2026-03-28", "2026-10-24", "2026-03-26", "2026-10-22", "2026-11-24"):
        frame.call(issue, issue, "normal")
    for mode in ("incomplete", "horizon", "duplicate"):
        frame.call(mode, "2026-11-24", mode)
    case = Case(
        "pricefeed/correct", correct, "Daily issue, fallback, weekly fits and aligned bands."
    )
    for mode in (
        "early",
        "incomplete",
        "missing",
        "short",
        "old",
        "no weights",
        "bad json",
        "wrong basis",
        "empty",
        "bad fit",
        "previous",
        "no bands",
        "half",
    ):
        fit: dict[str, Any] = {
            "basis_version": core.BASIS_VERSION,
            "week": "2026-11-23",
            "models": {
                "2": {
                    "half": {"intercept": 4.0, "coef": [0.0] * 27},
                    "revision": {"intercept": 1.0, "coef": [0.0] * 27 + [1.0] + [0.0] * 9},
                }
            },
        }
        if mode == "bad fit":
            fit["models"]["2"]["half"]["coef"] = []
        if mode == "wrong basis":
            fit["basis_version"] = "old"
        if mode == "empty":
            fit["models"] = {}
        case.call(
            mode,
            "2026-11-24",
            mode,
            "" if mode == "no weights" else "{" if mode == "bad json" else json.dumps(fit),
        )
    return [dates, frame, case]


def base(seconds: list[int]) -> list[Any]:
    """Fee grid normalization and the two distinct cadence estimates."""

    async def apply() -> list[Any]:
        index = pd.to_datetime(seconds, unit="s", utc=True)
        raw = pd.Series(np.arange(len(index), dtype=float), index=index)
        provider = elecpriceenergycharts.ElecPriceEnergyCharts()
        result: Any
        try:
            gross = await provider._apply_fees(raw)
            result = [[instant(t) for t in gross.index], gross.tolist()]
        except ValueError as exc:
            result = str(exc)
        return [
            provider._resolution_seconds(raw),
            provider._coverage_resolution_seconds(raw),
            result,
        ]

    with (
        frozen_process(START * 1000000),
        stand_ins({"timezone": ZONE}, None, START * 1000000),
        messages() as logged,
    ):
        return [*asyncio.run(apply()), logged]


def _base() -> Case:
    case = Case("pricefeed/base", base, "Raw fee normalization and coverage cadence.")
    for label, seconds in [
        ("empty", []),
        ("one", [0]),
        ("same", [0, 0]),
        ("sorted ties", [0, 0, 1800]),
        ("unsorted ties", [900, 0, 0]),
        ("undividable", [1, 258, 515]),
        ("irregular", [1200, 0, 3600]),
        ("new cadence", [3600 * i for i in range(12)] + [39600 + 900 * j for j in range(1, 5)]),
        ("last 96", [3600 * i for i in range(110)] + [392400 + 900 * j for j in range(1, 97)]),
        # The message with one, some and too many different spacings, and with whole days.
        ("many cadences", [450 * i * (i + 1) for i in range(12)]),
        ("too many cadences", [30 * i * (i + 1) for i in range(103)]),
        ("days", [86400 * i * i for i in range(4)]),
    ]:
        case.call(label, [START + t for t in seconds])
    return case
