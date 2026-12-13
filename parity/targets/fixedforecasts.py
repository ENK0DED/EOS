"""Record fixed fees, prices and tariffs as one forecast update."""

import asyncio
import json
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

from akkudoktoreos.core import coreabc
from akkudoktoreos.prediction.elecfeefixed import ElecFeeFixed, ElecFeeFixedCommonSettings
from akkudoktoreos.prediction.elecpricefixed import ElecPriceFixed, ElecPriceFixedCommonSettings
from akkudoktoreos.prediction.feedintarifffixed import (
    FeedInTariffFixed,
    FeedInTariffFixedCommonSettings,
)
from akkudoktoreos.prediction.predictionabc import PredictionContainer, PredictionProvider
from parity.case import Case
from parity.datastandin import stand_ins
from parity.targets.datasequence import _quiet


async def _update(config: Any, settings: dict[str, Any]) -> list[Any]:
    config.prediction = SimpleNamespace(**settings["prediction"])
    for name, cls in (
        ("elecfee", ElecFeeFixedCommonSettings),
        ("elecprice", ElecPriceFixedCommonSettings),
        ("feedintariff", FeedInTariffFixedCommonSettings),
    ):
        section = settings[name]
        key = name + "fixed"
        section[key] = cls.model_validate(section[key])
        setattr(config, name, SimpleNamespace(**section))
    providers: list[PredictionProvider] = [ElecFeeFixed(), ElecPriceFixed(), FeedInTariffFixed()]
    container = PredictionContainer(providers=providers)
    result = []
    with patch.object(coreabc, "get_prediction", return_value=container):
        for provider in providers:
            await provider._update_data()
            keys = [key for key in provider.record_keys if key != "date_time"]
            result.append(
                [
                    [row.date_time.int_timestamp, *(getattr(row, key) for key in keys)]
                    for row in provider.records
                ]
            )
    return result


def fixed_forecasts(start: int, settings: str) -> list[Any]:
    """Apply the reference schedules in order with the same EMS start and fee records."""
    setup = {"timezone": "Europe/Berlin", "ems_start": [start, "Europe/Berlin"]}
    with patch.object(coreabc.SingletonMixin, "_instances", {}), stand_ins(setup) as config:
        return asyncio.run(_update(config, json.loads(settings)))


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
    return [case]
