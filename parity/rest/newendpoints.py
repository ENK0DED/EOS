"""The scenarios of the endpoints that report on EOS itself.

What the configuration still needs (``/v1/config/readiness``). A module of its own, so the
long list of ``parity.rest.cases`` names each scenario in one line.
"""

from __future__ import annotations

from parity.rest.scenario import Scenario, Step


def _get(label: str, target: str) -> Step:
    return Step(label, "GET", target)


def readiness() -> Scenario:
    """The readiness of a fresh, a changed and a complete configuration."""
    path = "/v1/config/readiness"
    return Scenario(
        "c/readiness",
        "The readiness of the configuration at the first start, with providers and devices "
        "that miss settings, with the Home Assistant adapter outside of an add-on, and when "
        "nothing is left to do. Reading it changes nothing.",
        (
            _get("first start", path),
            Step(
                "providers without their settings",
                "PUT",
                "/v1/config",
                json={
                    "general": {"latitude": 48.137, "longitude": 11.575},
                    "prediction": {"hours": 12},
                    "pvforecast": {"provider": "PVForecastForecastSolar", "planes": [{}]},
                    "elecprice": {"provider": "ElecPriceTibber"},
                    "elecfee": {"provider": "ElecFeeFixed"},
                    "feedintariff": {"provider": "FeedInTariffTibber"},
                    "load": {"provider": "LoadAkkudoktorAdjusted"},
                    "devices": {
                        "batteries": {"battery1": {"device_id": "battery1"}},
                        "inverters": {"inverter1": {"device_id": "inverter1"}},
                    },
                    "adapter": {"provider": ["HomeAssistant"]},
                },
            ),
            _get("missing settings", path),
            Step(
                "all settings",
                "PUT",
                "/v1/config",
                json={
                    "ems": {"mode": "OPTIMIZATION"},
                    "prediction": {"hours": 48},
                    "pvforecast": {"provider": "PVForecastImport"},
                    "weather": {"provider": "OpenMeteo"},
                    "elecprice": {"provider": "ElecPriceEnergyCharts"},
                    "elecfee": {"provider": "ElecFeeImport"},
                    "feedintariff": {"provider": "FeedInTariffEnergyCharts"},
                    "load": {"provider": "LoadImport"},
                    "devices": {
                        "batteries": {
                            "battery1": {
                                "device_id": "battery1",
                                "profile_adjustment": {"nominal_capacity_wh": 10000},
                            }
                        },
                        "inverters": {
                            "inverter1": {
                                "device_id": "inverter1",
                                "battery_id": "battery1",
                                "profile_adjustment": {"nominal_power_w": 9000},
                            }
                        },
                    },
                    "adapter": {"provider": ["NodeRED"]},
                },
            ),
            _get("ready", path),
            _get("with a query", path + "?area=pv"),
            Step("head", "HEAD", path),
            Step("post", "POST", path),
        ),
    )
