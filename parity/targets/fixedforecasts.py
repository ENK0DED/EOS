"""Record fixed fees, prices and tariffs as forecast updates."""

import asyncio
import json
from types import SimpleNamespace
from typing import Any
from unittest.mock import Mock, patch

from akkudoktoreos.core import coreabc
from akkudoktoreos.prediction import elecpricefixed
from akkudoktoreos.prediction.elecfeefixed import ElecFeeFixed, ElecFeeFixedCommonSettings
from akkudoktoreos.prediction.elecpricefixed import ElecPriceFixed, ElecPriceFixedCommonSettings
from akkudoktoreos.prediction.feedintarifffixed import (
    FeedInTariffFixed,
    FeedInTariffFixedCommonSettings,
)
from akkudoktoreos.prediction.predictionabc import PredictionContainer, PredictionProvider
from akkudoktoreos.utils.datetimeutil import to_datetime
from parity.case import Case
from parity.datastandin import stand_ins
from parity.targets.datasequence import _quiet

ZONE = "Europe/Berlin"
SETTINGS: dict[str, Any] = {
    "elecfee": ElecFeeFixedCommonSettings,
    "elecprice": ElecPriceFixedCommonSettings,
    "feedintariff": FeedInTariffFixedCommonSettings,
}


async def _update(config: Any, steps: list[tuple[int, dict[str, Any]]]) -> list[list[Any]]:
    providers: list[PredictionProvider] = [ElecFeeFixed(), ElecPriceFixed(), FeedInTariffFixed()]
    container = PredictionContainer(providers=providers)
    results = []
    with patch.object(coreabc, "get_prediction", return_value=container):
        for start, settings in steps:
            ems: Any = coreabc.get_ems()
            ems.start_datetime = to_datetime(start, in_timezone=ZONE)
            config.prediction = SimpleNamespace(**settings["prediction"])
            for name, cls in SETTINGS.items():
                key = name + "fixed"
                section = {**settings[name], key: cls.model_validate(settings[name][key])}
                setattr(config, name, SimpleNamespace(**section))
            result = []
            for provider in providers:
                await provider._update_data()
                keys = [key for key in provider.record_keys if key != "date_time"]
                result.append(
                    [
                        [row.date_time.int_timestamp, *(getattr(row, key) for key in keys)]
                        for row in provider.records
                    ]
                )
            results.append(result)
    return results


def _run(steps: list[tuple[int, dict[str, Any]]]) -> list[list[Any]]:
    setup = {"timezone": ZONE, "ems_start": [steps[0][0], ZONE]}
    with patch.object(coreabc.SingletonMixin, "_instances", {}), stand_ins(setup) as config:
        return asyncio.run(_update(config, steps))


def fixed_forecasts(start: int, settings: str) -> list[Any]:
    """Apply the reference schedules in order with the same EMS start and fee records."""
    return _run([(start, json.loads(settings))])[0]


def fixed_schedule_changes(steps: str) -> dict[str, Any]:
    """Update again with other schedules and record the warnings about uncovered slots."""
    log = Mock()
    with patch.object(elecpricefixed, "logger", log):
        results = _run(json.loads(steps))
    messages = [call.args[0].format(*call.args[1:]) for call in log.warning.call_args_list]
    return {"results": results, "warnings": [m for m in messages if "no time window for" in m]}


def record() -> list[Case]:
    """Include both DST transitions, an off-grid start and uncovered slots."""
    case = Case(
        "prediction/fixed_forecasts",
        fixed_forecasts,
        "Quarter-hour records including empty samples and fees applied to gross prices.",
    )

    def schedule(value: float) -> dict[str, Any]:
        return {
            "windows": [
                {"start_time": "00:00", "duration": "90 minutes", "value": value},
                {"start_time": "02:00", "duration": "2 hours", "value": value * 2},
            ]
        }

    settings = json.dumps(
        {
            "prediction": {"hours": 5},
            "elecfee": {
                "provider": "ElecFeeFixed",
                "elecfeefixed": {
                    "consumption_amt_kwh": schedule(0.04),
                    "consumption_percent_amt": schedule(10),
                    "feedin_amt_kwh": schedule(0.01),
                    "feedin_percent_amt": schedule(5),
                },
            },
            "elecprice": {
                "provider": "ElecPriceFixed",
                "elecpricefixed": {"elecprice_marketprice_amt_kwh": schedule(0.15)},
            },
            "feedintariff": {
                "provider": "FeedInTariffFixed",
                "feedintarifffixed": {"feed_in_tariff_amt_kwh": schedule(0.09)},
            },
        }
    )
    with _quiet():
        case.call("winter gaps", 1733785200, settings)
        case.call("between quarters", 1733785607, settings)
        case.call("spring gap", 1711843200, settings)
        case.call("autumn repeated hour", 1729987200, settings)
        return [case, _changes()]


def _changes() -> Case:
    case = Case(
        "prediction/fixed_schedule_changes",
        fixed_schedule_changes,
        "Schedules that replace stored ones, and the slots that no window covers.",
    )

    def settings(windows: list[dict[str, Any]], hours: int = 5) -> dict[str, Any]:
        schedule = {"windows": windows}
        return {
            "prediction": {"hours": hours},
            "elecfee": {
                "provider": "ElecFeeFixed",
                "elecfeefixed": {
                    "consumption_amt_kwh": schedule,
                    "consumption_percent_amt": schedule,
                    "feedin_amt_kwh": schedule,
                    "feedin_percent_amt": schedule,
                },
            },
            "elecprice": {
                "provider": "ElecPriceFixed",
                "elecpricefixed": {"elecprice_marketprice_amt_kwh": schedule},
            },
            "feedintariff": {
                "provider": "FeedInTariffFixed",
                "feedintarifffixed": {"feed_in_tariff_amt_kwh": schedule},
            },
        }

    def end(first: str, last: str, value: float) -> dict[str, Any]:
        return {"start_time": first, "end_time": last, "value": value}

    winter, autumn = 1733785200, 1729980000
    whole = {"start_time": "00:00", "duration": "24 hours", "value": 0.3}
    for label, steps in (
        # No price, fee or tariff of the schedule before stays.
        ("emptied", [(winter, settings([whole])), (winter + 3600, settings([]))]),
        ("empty", [(winter + 607, settings([]))]),
        # The day has 25 hours: a duration ends early, an end time does not.
        ("long day by duration", [(autumn, settings([whole], 25))]),
        (
            "long day by end time",
            [(autumn, settings([end("00:00", "06:00", 0.3), end("06:00", "00:00", 0.2)], 25))],
        ),
        # A window may set a price of 0, only the slots outside of it are reported.
        (
            "free window",
            [(winter, settings([end("00:00", "02:00", 0.0), end("03:00", "04:00", 0.1)]))],
        ),
    ):
        case.call(label, json.dumps(steps))
    return case
