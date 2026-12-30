"""Run the weather providers with recorded HTTP replies and a frozen process."""

import asyncio
import json
import socket
from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

import numpy as np
import pandas as pd
import requests
from loguru import logger

from akkudoktoreos.core import cache, coreabc
from akkudoktoreos.prediction.weather import weather_provider_ids
from akkudoktoreos.prediction.weatherabc import WeatherDataRecord, WeatherProvider
from akkudoktoreos.prediction.weatherbrightsky import WeatherBrightSky
from akkudoktoreos.prediction.weatherclearoutside import WeatherClearOutside
from akkudoktoreos.prediction.weatheropenmeteo import WeatherOpenMeteo
from akkudoktoreos.utils.datetimeutil import to_datetime
from parity import reference
from parity.case import Case
from parity.datastandin import _ClosedDatabase
from parity.logcapture import messages
from parity.rest import harness
from parity.targets.pvlibmodel import _altitude_raw, _turbidity_raw

_PROVIDERS: dict[str, type[WeatherProvider]] = {
    cls.provider_id(): cls for cls in (WeatherBrightSky, WeatherOpenMeteo, WeatherClearOutside)
}
_NOW = harness.instant_us("2024-10-25T10:00:00+00:00")
_ZONE = "Europe/Berlin"
_START = "2024-10-26T00:00:00"
_KEYS = [k for k in WeatherDataRecord.model_fields if k.startswith("weather_")]


class _Config(SimpleNamespace):
    """The settings read by the provider, data sequence and request cache."""

    def settings_generation(self) -> int:
        """Return the generation of these settings."""
        return 0

    def get_nested_value(self, path: str) -> Any:
        """Resolve a cache context path."""
        obj: Any = self
        for part in path.split("/"):
            obj = getattr(obj, part)
        return obj


def _records(provider: WeatherProvider) -> dict[str, Any]:
    """Record all rows, with absent columns omitted and null positions explicit."""
    rows = provider.records
    result: dict[str, Any] = {
        "time": [r.date_time.int_timestamp for r in rows if r.date_time is not None]
    }
    for key in _KEYS:
        values = [getattr(row, key) for row in rows]
        present = [v for v in values if v is not None]
        if not present:
            continue
        if len(present) != len(rows):
            result[key + "_nulls"] = [i for i, v in enumerate(values) if v is None]
        result[key] = present if isinstance(present[0], str) else np.array(present, dtype="float64")
    return result


def _short(msg: str) -> str:
    """The message without the tables and the page that BeautifulSoup renders in it."""
    if "Can't extract direction angle from" in msg:
        return msg.split(" from `")[0] + " for detail `Wind Direction (°)`."
    if "Table is" in msg:
        return msg.split("Table is")[0]
    if "of 'ul'" in msg:
        return msg.split("of 'ul'")[-1]
    return msg


def update_data(
    name: str,
    url: str,
    body: np.ndarray,
    latitude: float | None,
    longitude: float | None,
    altitude: int,
    turbidity: list[int],
    start: str,
    hours: int | None,
    status: int,
    seed: np.ndarray,
    forces: list[bool],
    selected: str | None,
    now: int,
) -> dict[str, Any]:
    """Call the real _update_data, including its cache, recording partial writes on error."""
    if (
        latitude is not None
        and longitude is not None
        and (
            altitude != _altitude_raw(latitude, longitude)
            or turbidity != _turbidity_raw(latitude, longitude).tolist()
        )
    ):
        raise ValueError("Wrong pvlib cell")
    cls = _PROVIDERS[name]
    with TemporaryDirectory() as root, ExitStack() as stack:
        cfg = _Config(
            general=SimpleNamespace(
                timezone=_ZONE, latitude=latitude, longitude=longitude, data_folder_path=Path(root)
            ),
            prediction=SimpleNamespace(hours=hours, historic_hours=48),
            weather=SimpleNamespace(provider=selected),
            database=SimpleNamespace(
                provider=None,
                keep_duration_h=None,
                autosave_interval_sec=None,
                initial_load_window_h=None,
            ),
            cache=SimpleNamespace(path=lambda: Path(root)),
        )
        ems = SimpleNamespace(start_datetime=to_datetime(start, in_timezone=_ZONE))
        for key, value in (
            ("get_config", cfg),
            ("get_ems", ems),
            ("get_database", _ClosedDatabase(0)),
        ):
            stack.enter_context(patch.object(coreabc, key, return_value=value))
        stack.enter_context(patch.dict(coreabc.SingletonMixin._instances, clear=True))
        stack.enter_context(patch.dict(cache._key_context_states, clear=True))
        stack.enter_context(patch.object(harness, "PINS", harness.Pins()))
        for obj, attr in (
            (requests.adapters.HTTPAdapter, "send"),
            (socket, "getaddrinfo"),
            (socket.socket, "connect"),
            (socket.socket, "connect_ex"),
        ):
            stack.enter_context(patch.object(obj, attr, getattr(obj, attr)))
        harness._pin_network([harness.Fixture("GET", url, status, body=body.tobytes())])
        harness.set_clock(now)
        provider = cls()
        for row in json.loads(seed.tobytes()):
            asyncio.run(provider.insert_by_datetime(WeatherDataRecord(**row)))
        errors: list[list[str] | None] = []
        logged: list[list[list[str]]] = []
        for force in forces:
            with messages() as kept:
                try:
                    asyncio.run(provider._update_data(force_update=force))
                except Exception as exc:  # noqa: BLE001 - response and schema failures are outcomes
                    errors.append([type(exc).__name__, _short(str(exc))])
                else:
                    errors.append(None)
            logged.append([[level, module, _short(text)] for level, module, text in kept])
        if harness.PINS.unanswered:
            raise RuntimeError(harness.PINS.unanswered)
        return {
            "id": provider.provider_id(),
            "enabled": provider.enabled(),
            "outgoing": harness.PINS.take_outgoing(),
            "errors": errors,
            "messages": logged,
            "updated": provider.update_datetime is not None,
            "records": _records(provider),
        }


def _data(file: str) -> bytes:
    return (
        reference.source_checkout() / "tests" / "testdata" / ("weatherforecast_" + file)
    ).read_bytes()


def _case(name: str, source: str, saved: str) -> Case:
    case = Case(
        "weather/" + name.lower() + "/update_data",
        update_data,
        "GET and cache calls, exceptions and every stored weather field. Times are UTC seconds, "
        "numeric columns float64 with null positions separate. BeautifulSoup table markup omitted.",
    )
    raw = _data(source)
    seed = json.loads(_data(saved))["records"]

    def add(
        label: str,
        body: Any = raw,
        *,
        start: str = _START,
        hours: int | None = 48,
        status: int = 200,
        rows: list[Any] | None = None,
        forces: tuple[bool, ...] = (True,),
        place: tuple[float | None, float | None] = (50.0, 10.0),
        enabled: bool = True,
    ) -> None:
        lat, lon = place
        url = {
            "BrightSky": "https://api.brightsky.dev/weather",
            "OpenMeteo": "https://api.open-meteo.com/v1/forecast",
            "ClearOutside": f"https://clearoutside.com/forecast/{round(lat or 0.0, 2)}/{round(lon or 0.0, 2)}",
        }[name]
        case.call(
            label,
            name,
            url,
            np.frombuffer(
                body if isinstance(body, bytes) else json.dumps(body).encode(), dtype=np.uint8
            ).copy(),
            lat,
            lon,
            _altitude_raw(lat or 0.0, lon or 0.0),
            _turbidity_raw(lat or 0.0, lon or 0.0).tolist(),
            start,
            hours,
            status,
            np.frombuffer(json.dumps(rows or []).encode(), dtype=np.uint8).copy(),
            list(forces),
            name if enabled else None,
            _NOW,
        )

    add("upstream", start="2026-03-02T09:00:00" if name == "OpenMeteo" else _START)
    add("merge or replace saved forecast", rows=seed)
    add("first update changes cache key then hit and force", forces=(False, False, False, True))
    add("error status", b"", status=503, enabled=False)
    add("empty body", b"")
    add("no latitude", place=(None, 10.0))
    add("no longitude", place=(50.0, None))
    add("no horizon", hours=None)
    add("zero horizon", hours=0)
    add("horizon over the spring change", start="2024-03-30T12:00:00", hours=34)
    add("horizon ends within the cache hour", start="2024-10-26T20:00:00", hours=3)
    if name == "ClearOutside":
        for lat, lon, offset in [
            (22.57, 88.36, "+5.50"),
            (-8.91, -140.10, "-9.50"),
            (27.72, 85.32, "+5.75"),
        ]:
            add(offset, raw.replace(b"+2.00", offset.encode(), 1), place=(lat, lon))
        for label, old, new in [
            ("spring", b"Forecast: 26/10/24", b"Forecast: 30/03/24"),
            ("date", b"Forecast:", b"Next:"),
            (
                "heading",
                b"<h2>Generated:",
                b'<h2 class="banner">Generated: service &amp; maintenance</h2><h2>',
            ),
            ("zone", b"Timezone:", b"Zone:"),
            ("days", b'day_0"', b'bad_0"'),
            ("labels", b'fc_detail_label"', b'bad_label"'),
            ("unknown", b"ISS Passover", b"Satellite"),
            ("wind", b"82&deg;", b"East"),
            ("cloud key", b"Total Clouds (% Sky Obscured)", b"Clouds"),
            ("temperature key", b"Temperature (&deg;C)", b"Temp"),
            ("humidity key", b"Relative Humidity (%)", b"Humidity"),
            ("short table", b'<li class="fc_cl_25">76</li>', b""),
            ("extra table", b'id="day_0">', b'id="day_0"><ul></ul>'),
            ("bad cloud", b">76</li>", b">bad</li>"),
        ]:
            add(label, raw.replace(old, new, 1))
        last = raw.index(b'id="day_6"')
        last = raw.index(b"fc_detail_label", last)
        before, final = raw[:last], raw[last:]
        add("last day short column", before + final.replace(b"</li>", b"</li><li>1</li>", 1))
        add("last day too long", before + final.replace(b"</li>", b"</li>" + b"<li>1</li>" * 4, 1))
        incomplete = before + final.replace(b"fc_detail_label", b"old_label", 1)
        add("last day missing label", incomplete)
        add("last day missing label, saved forecast", incomplete, rows=seed)
        add("not a forecast", b"<html>maintenance</html>")
        return case

    for label, answer in [
        ("schema", {}),
        ("invalid json", b"{"),
        ("null", None),
        ("wrong type", []),
        ("text", "temporarily unavailable"),
    ]:
        add(label, answer)
    if name == "BrightSky":
        rows = json.loads(raw)["weather"]
        for label, items in [
            ("none", None),
            ("empty", []),
            ("row type", [None]),
            ("gap", [rows[0], rows[3]]),
            ("out of order", rows[4::-1]),
            ("duplicate", [rows[1], rows[1]]),
            ("DST fold", rows[24:30]),
        ]:
            add(label, {"weather": items}, hours=6)
        for key in rows[0]:
            variants: list[tuple[str, dict[str, Any]]] = [
                ("missing", {}),
                ("null", {key: None}),
                ("wrong", {key: "bad"}),
            ]
            for label, patches in variants:
                row = {k: v for k, v in rows[1].items() if k != key}
                add(label + " " + key, {"weather": [rows[0], row | patches]}, hours=3)
        add("off grid", {"weather": rows[:6]}, start="2024-10-26T01:15", hours=3)
        add("raw solar", {"weather": [rows[0] | {"cloud_cover": None, "solar": 0.45}]}, hours=1)
    else:
        hourly = json.loads(raw)["hourly"]
        small = {key: values[:3] for key, values in hourly.items()}
        for label, items in [
            ("none", None),
            ("time missing", {}),
            ("empty", {"time": []}),
            ("time type", {"time": None}),
            ("row type", []),
        ]:
            add(label, {"hourly": items})
        for label, times in [
            ("gap", ["00", "01", "04"]),
            ("duplicate", ["00", "00", "02"]),
            ("reversed", ["02", "01", "00"]),
            ("ambiguous", ["01", "02", "03"]),
        ]:
            add(label, {"hourly": small | {"time": ["2024-10-27T" + h + ":00" for h in times]}})
        add(
            "nonexistent", {"hourly": small | {"time": ["2024-03-31T0" + h + ":00" for h in "123"]}}
        )
        add("historic", {"hourly": small}, start="2024-10-01T01:15")
        add("cap", {"hourly": small}, hours=500)
        add(
            "instant radiation",
            {
                "hourly": small
                | {
                    key: [0, 1.20357019, None]
                    for key in (
                        "shortwave_radiation_instant",
                        "direct_normal_irradiance_instant",
                        "diffuse_radiation_instant",
                        "cloud_cover_low",
                        "cloud_cover_mid",
                        "cloud_cover_high",
                    )
                }
            },
        )
        for key in small:
            for label, values in [
                ("missing", {}),
                ("null", {key: [None] * 3}),
                ("short", {key: small[key][:1]}),
                ("wrong", {key: ["bad"] * 3}),
            ]:
                add(
                    label + " " + key,
                    {"hourly": {k: v for k, v in small.items() if k != key} | values},
                )
    return case


def record() -> list[Case]:
    """Record the available ids, provider replies, cache hits and updates."""
    with ExitStack() as stack:
        stack.enter_context(patch.object(harness, "_CLOCKS", stack.enter_context(ExitStack())))
        stack.enter_context(patch.object(pd.Timestamp, "now", pd.Timestamp.__dict__["now"]))
        stack.enter_context(patch.object(harness, "CLOCK", harness.Clock()))
        harness._pin_clock(_NOW)
        ids = Case("weather/weather_provider_ids", weather_provider_ids, "Provider union order")
        ids.call("all")
        logger.disable("akkudoktoreos")
        try:
            return [
                ids,
                _case("BrightSky", "brightsky_1.json", "brightsky_2.json"),
                _case("OpenMeteo", "openmeteo_1.json", "openmeteo_2.json"),
                _case("ClearOutside", "clearout_1.html", "clearout_1.json"),
            ]
        finally:
            logger.enable("akkudoktoreos")
