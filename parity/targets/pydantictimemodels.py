"""Golden cases of five models of EOS with date-time fields and validators that read them.

``rust/crates/eos-pydantic-time`` declares these models in its tests from the fields of
``parity.targets.pydantictime``:

- ``ThermalObservation`` and ``ThermalState`` (``thermal/thermalmodels.py``): ``UTCDatetime``
  fields, strict finite numbers, and model validators that need a channel or compare two
  date-times;
- ``PresenceCorrection`` (``prediction/presence.py``): ``AwareDatetime`` fields and a lease of
  at most seven days measured in UTC;
- ``AbsenceRecord`` (``thermal/thermalabsences.py``): ``datetime`` fields that must be aware,
  compared as pendulum date-times in UTC;
- ``CacheFileRecord`` (``core/cache.py``): pendulum_dt's ``DateTime`` and ``Duration`` next to
  ``Any``.

Each is recorded with ``model_validate`` (lax and strict), ``model_validate_json`` (lax and
strict), the errors, ``model_dump`` in both modes and pydantic's ``model_dump_json``, and with a
round trip through both dumps. ``PresenceCorrection`` and ``CacheFileRecord`` derive from
``PydanticBaseModel``, whose ``model_dump_json`` (``json.dumps(..., default=str)``) is not
recorded here: the cases call ``BaseModel.model_dump_json``.
"""

import datetime
import json
import zoneinfo
from typing import Any

import pendulum
from pydantic import BaseModel
from pydantic_extra_types import pendulum_dt

from akkudoktoreos.core.cache import CacheFileRecord
from akkudoktoreos.prediction.presence import PresenceCorrection
from akkudoktoreos.thermal.thermalabsences import AbsenceRecord
from akkudoktoreos.thermal.thermalmodels import ThermalObservation, ThermalState
from parity.case import Case
from parity.pydantictimecodec import encode
from parity.targets.datetimeutil import _bundled_zone_data, _frozen_clock
from parity.targets.pydantictime import BERLIN_CTX, UTC_CTX, round_trip_in, validate_in

MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in (
        ThermalObservation,
        ThermalState,
        PresenceCorrection,
        AbsenceRecord,
        CacheFileRecord,
    )
}

# Folder of the cases of each model below ``pydantic/time_models``.
FOLDERS: dict[str, str] = {
    "ThermalObservation": "thermal_observation",
    "ThermalState": "thermal_state",
    "PresenceCorrection": "presence_correction",
    "AbsenceRecord": "absence_record",
    "CacheFileRecord": "cache_file_record",
}


def validate(ctx: dict[str, Any], model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the EOS model named ``model`` in the process of ``ctx``.

    ``kind`` is ``python``, ``strict``, ``json`` (``data`` is the JSON text) or
    ``json_strict``, as in ``parity.targets.pydantictime.validate``.
    """
    return validate_in(MODELS, ctx, model, data, kind)


def round_trip(ctx: dict[str, Any], model: str, data: Any) -> dict[str, Any]:
    """Validate ``data``, validate both dumps again and compare with ``==``."""
    return round_trip_in(MODELS, ctx, model, data)


def _objects() -> dict[str, Any]:
    """Date-time and duration objects as EOS passes them."""
    berlin = pendulum.timezone("Europe/Berlin")
    return {
        "naive": datetime.datetime(2024, 1, 1, 12, 0),
        "utc": datetime.datetime(2024, 1, 1, 12, 0, tzinfo=datetime.timezone.utc),
        "zoneinfo": datetime.datetime(2024, 7, 1, 12, 0, tzinfo=zoneinfo.ZoneInfo("Europe/Berlin")),
        "berlin fold 0": pendulum.DateTime(2024, 10, 27, 2, 30, tzinfo=berlin, fold=0),
        "berlin fold 1": pendulum.DateTime(2024, 10, 27, 2, 30, tzinfo=berlin, fold=1),
        "pydantic": pendulum_dt.DateTime(2024, 1, 1, 13, 0, tzinfo=pendulum.timezone("UTC")),
        "pendulum naive": pendulum.DateTime(2024, 1, 1, 12, 0),
        "date": datetime.date(2024, 1, 1),
        "timedelta": datetime.timedelta(hours=1, microseconds=5),
        "duration": pendulum.Duration(days=1, hours=-2),
    }


def _thermal_observation() -> list[tuple[str, Any]]:
    obj = _objects()
    at = "2024-01-01T00:00:00Z"
    return [
        ("room", {"observed_at": at, "room_temperature_c": 20.5}),
        ("zero power", {"observed_at": at, "electric_power_w": 0.0}),
        ("all channels", {"observed_at": "2024-10-27T02:30:00+01:00", "room_temperature_c": 1,
                          "outdoor_temperature_c": -3.25, "electric_power_w": 1500}),
        ("no channel", {"observed_at": at}),
        ("None channels", {"observed_at": at, "room_temperature_c": None,
                           "electric_power_w": None}),
        ("negative power", {"observed_at": at, "electric_power_w": -1.0}),
        ("str number", {"observed_at": at, "room_temperature_c": "20.5"}),
        ("nan", {"observed_at": at, "room_temperature_c": float("nan")}),
        ("inf", {"observed_at": at, "outdoor_temperature_c": float("-inf")}),
        ("bool", {"observed_at": at, "room_temperature_c": True}),
        ("extra", {"observed_at": at, "room_temperature_c": 20.0, "sensor": "x"}),
        ("naive str", {"observed_at": "2024-01-01T00:00:00", "room_temperature_c": 20.0}),
        ("timestamp", {"observed_at": 1704067200, "room_temperature_c": 20.0}),
        ("timestamp ms", {"observed_at": 1704067200123, "room_temperature_c": 20.0}),
        ("offset", {"observed_at": "2024-06-01T12:00:00.123456+05:45",
                    "room_temperature_c": 20.0}),
        ("bad text", {"observed_at": "yesterday", "room_temperature_c": 20.0}),
        ("missing", {"room_temperature_c": 20.0}),
        ("naive object", {"observed_at": obj["naive"], "room_temperature_c": 20.0}),
        ("zoneinfo object", {"observed_at": obj["zoneinfo"], "room_temperature_c": 20.0}),
        ("berlin fold 1", {"observed_at": obj["berlin fold 1"], "room_temperature_c": 20.0}),
        ("pydantic object", {"observed_at": obj["pydantic"], "room_temperature_c": 20.0}),
        ("date object", {"observed_at": obj["date"], "room_temperature_c": 20.0}),
        ("errors on both", {"observed_at": "2024-13-01T00:00:00Z", "electric_power_w": -2}),
    ]  # fmt: skip


def _thermal_state() -> list[tuple[str, Any]]:
    obj = _objects()
    temps = {"room_temperature_c": 21.0, "mass_temperature_c": 20.0}
    return [
        ("same", {"estimated_at": "2024-01-01T00:00:00Z",
                  "based_on_observed_at": "2024-01-01T00:00:00Z", **temps}),
        ("before", {"estimated_at": "2024-01-01T01:00:00Z",
                    "based_on_observed_at": "2024-01-01T00:59:59.999999Z", **temps}),
        ("after", {"estimated_at": "2024-01-01T00:00:00Z",
                   "based_on_observed_at": "2024-01-01T00:00:00.000001Z", **temps}),
        ("offsets equal", {"estimated_at": "2024-01-01T01:00:00+01:00",
                           "based_on_observed_at": "2024-01-01T00:00:00Z", **temps}),
        ("offsets after", {"estimated_at": "2024-01-01T01:00:00+01:00",
                           "based_on_observed_at": "2024-01-01T00:30:00-00:30", **temps}),
        ("fold", {"estimated_at": obj["berlin fold 0"],
                  "based_on_observed_at": obj["berlin fold 1"], **temps}),
        ("fold reversed", {"estimated_at": obj["berlin fold 1"],
                           "based_on_observed_at": obj["berlin fold 0"], **temps}),
        ("naive", {"estimated_at": "2024-01-01T00:00:00",
                   "based_on_observed_at": "2024-01-01T00:00:00Z", **temps}),
        ("missing temps", {"estimated_at": "2024-01-01T00:00:00Z",
                           "based_on_observed_at": "2024-01-01T00:00:00Z"}),
        ("int temps", {"estimated_at": "2024-01-01T00:00:00Z",
                       "based_on_observed_at": "2024-01-01T00:00:00Z",
                       "room_temperature_c": 21, "mass_temperature_c": 20}),
    ]  # fmt: skip


def _presence_correction() -> list[tuple[str, Any]]:
    obj = _objects()
    base = {"zone_id": "living", "kind": "comfort"}
    return [
        ("one hour", {**base, "issued_at": "2024-01-01T00:00:00Z",
                      "valid_until": "2024-01-01T01:00:00Z"}),
        ("seven days", {**base, "issued_at": "2024-01-01T00:00:00Z",
                        "valid_until": "2024-01-08T00:00:00Z"}),
        ("seven days and a microsecond", {**base, "issued_at": "2024-01-01T00:00:00Z",
                                          "valid_until": "2024-01-08T00:00:00.000001Z"}),
        ("zero", {**base, "issued_at": "2024-01-01T00:00:00Z",
                  "valid_until": "2024-01-01T01:00:00+01:00"}),
        ("negative", {**base, "issued_at": "2024-01-01T01:00:00Z",
                      "valid_until": "2024-01-01T00:00:00Z"}),
        ("across DST", {**base, "kind": "away", "issued_at": "2024-03-30T12:00:00+01:00",
                        "valid_until": "2024-04-06T12:00:00+02:00"}),
        ("across DST long", {**base, "issued_at": "2024-03-30T12:00:00+02:00",
                             "valid_until": "2024-04-06T12:00:00+01:00"}),
        ("objects", {**base, "issued_at": obj["utc"], "valid_until": obj["zoneinfo"]}),
        ("fold objects", {**base, "issued_at": obj["berlin fold 0"],
                          "valid_until": obj["berlin fold 1"]}),
        ("naive", {**base, "issued_at": "2024-01-01T00:00:00",
                   "valid_until": "2024-01-01T01:00:00Z"}),
        ("naive object", {**base, "issued_at": obj["naive"],
                          "valid_until": "2024-01-01T13:00:00Z"}),
        ("timestamps", {**base, "issued_at": 1704067200, "valid_until": 1704070800.5}),
        ("empty zone", {**base, "zone_id": "", "issued_at": "2024-01-01T00:00:00Z",
                        "valid_until": "2024-01-01T01:00:00Z"}),
        ("bad kind", {**base, "kind": "home", "issued_at": "2024-01-01T00:00:00Z",
                      "valid_until": "2024-01-01T01:00:00Z"}),
        ("extra", {**base, "issued_at": "2024-01-01T00:00:00Z",
                   "valid_until": "2024-01-01T01:00:00Z", "reason": "x"}),
        ("missing", {**base}),
    ]  # fmt: skip


def _absence_record() -> list[tuple[str, Any]]:
    obj = _objects()
    return [
        ("open", {"id": "a1", "start": "2024-01-01T00:00:00Z"}),
        ("closed", {"id": "a1", "start": "2024-01-01T00:00:00+01:00",
                    "end": "2024-01-02T00:00:00+01:00", "zone_ids": ["living", "bath"],
                    "label": "trip"}),
        ("naive start", {"id": "a1", "start": "2024-01-01T00:00:00"}),
        ("naive end", {"id": "a1", "start": "2024-01-01T00:00:00Z",
                       "end": "2024-01-02T00:00:00"}),
        ("equal", {"id": "a1", "start": "2024-01-01T00:00:00Z",
                   "end": "2024-01-01T01:00:00+01:00"}),
        ("end before", {"id": "a1", "start": "2024-01-01T00:00:00Z",
                        "end": "2023-12-31T23:59:59.999999Z"}),
        ("fold", {"id": "a1", "start": obj["berlin fold 0"], "end": obj["berlin fold 1"]}),
        ("fold reversed", {"id": "a1", "start": obj["berlin fold 1"],
                           "end": obj["berlin fold 0"]}),
        ("objects", {"id": "a1", "start": obj["utc"], "end": obj["zoneinfo"]}),
        ("naive object", {"id": "a1", "start": obj["naive"]}),
        ("pendulum naive", {"id": "a1", "start": obj["pendulum naive"]}),
        ("date start", {"id": "a1", "start": obj["date"]}),
        ("timestamp", {"id": "a1", "start": 1704067200, "end": 1704067200}),
        ("too many zones", {"id": "a1", "start": "2024-01-01T00:00:00Z",
                            "zone_ids": [f"z{i}" for i in range(17)]}),
        ("long label", {"id": "a1", "start": "2024-01-01T00:00:00Z", "label": "x" * 81}),
        ("extra", {"id": "a1", "start": "2024-01-01T00:00:00Z", "note": "x"}),
        ("missing", {"start": "2024-01-01T00:00:00Z"}),
    ]  # fmt: skip


def _cache_file_record() -> list[tuple[str, Any]]:
    obj = _objects()
    return [
        ("text", {"cache_file": "file", "until_datetime": "2024-01-01T00:00:00Z"}),
        ("ttl", {"cache_file": None, "until_datetime": "2024-01-01T00:00:00.5+01:30",
                 "ttl_duration": "PT1H"}),
        ("negative ttl", {"cache_file": 1, "until_datetime": "2024-10-27T02:30:00",
                          "ttl_duration": "-P1DT2H"}),
        ("ttl object", {"cache_file": [1], "until_datetime": obj["pydantic"],
                        "ttl_duration": obj["timedelta"]}),
        ("ttl duration", {"cache_file": {}, "until_datetime": obj["berlin fold 1"],
                          "ttl_duration": obj["duration"]}),
        ("ttl number", {"cache_file": "f", "until_datetime": "2024-01-01T00:00:00Z",
                        "ttl_duration": 3600}),
        ("bad ttl", {"cache_file": "f", "until_datetime": "2024-01-01T00:00:00Z",
                     "ttl_duration": "an hour"}),
        ("naive object", {"cache_file": "f", "until_datetime": obj["naive"]}),
        ("date", {"cache_file": "f", "until_datetime": obj["date"]}),
        ("pendulum text", {"cache_file": "f", "until_datetime": "2024-01-01 12:00"}),
        ("bad datetime", {"cache_file": "f", "until_datetime": "soon"}),
        ("missing file", {"until_datetime": "2024-01-01T00:00:00Z"}),
        ("extra", {"cache_file": "f", "until_datetime": "2024-01-01T00:00:00Z", "x": 1}),
    ]  # fmt: skip


INPUTS = {
    "ThermalObservation": _thermal_observation,
    "ThermalState": _thermal_state,
    "PresenceCorrection": _presence_correction,
    "AbsenceRecord": _absence_record,
    "CacheFileRecord": _cache_file_record,
}


def _json_text(data: dict[str, Any]) -> str | None:
    """The JSON text of ``data``, ``None`` if it holds an object JSON cannot write."""
    try:
        return json.dumps(data)
    except (TypeError, ValueError):
        return None


def _validate_case(model: str) -> Case:
    case = Case(
        f"pydantic/time_models/{FOLDERS[model]}/validate",
        validate,
        f"{model} of EOS: model_validate (lax, strict), model_validate_json (lax, strict).",
    )
    for label, data in INPUTS[model]():
        for ctx in (UTC_CTX, BERLIN_CTX):
            zone = "UTC" if ctx is UTC_CTX else "Berlin"
            case.call(f"{model} {zone} python {label}", ctx, model, encode(data), "python")
        case.call(f"{model} UTC strict {label}", UTC_CTX, model, encode(data), "strict")
        text = _json_text(data)
        if text is not None:
            for kind in ("json", "json_strict"):
                case.call(f"{model} UTC {kind} {label}", UTC_CTX, model, text, kind)
    case.call(f"{model} UTC python not a dict", UTC_CTX, model, encode([1]), "python")
    return case


def record() -> list[Case]:
    """Record the cases of the five models."""
    with _bundled_zone_data(), _frozen_clock():
        cases = [_validate_case(model) for model in MODELS]
        trips = Case(
            "pydantic/time_models/round_trip",
            round_trip,
            "Validate an EOS model, dump it in both modes, validate the dump again and compare "
            "with == (PydanticBaseModel's private _uuid differs between instances).",
        )
        for model, inputs in INPUTS.items():
            for label, data in inputs()[:2]:
                for ctx in (UTC_CTX, BERLIN_CTX):
                    zone = "UTC" if ctx is UTC_CTX else "Berlin"
                    trips.call(f"{model} {zone} {label}", ctx, model, encode(data))
        cases.append(trips)
        return cases
