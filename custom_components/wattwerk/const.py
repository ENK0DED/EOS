"""Constants of the Wattwerk integration."""

from __future__ import annotations

from datetime import timedelta
from typing import Final

DOMAIN: Final = "wattwerk"
#: Product name shown to users. The one place in Python code that names the product.
NAME: Final = "Wattwerk"
#: Credit for the server the product is based on.
UPSTREAM_NAME: Final = "Akkudoktor-EOS"

CONF_VERIFY_SSL: Final = "verify_ssl"
CONF_SCAN_INTERVAL: Final = "scan_interval"
CONF_INSTANT_UPDATES: Final = "instant_updates"
CONF_WEBHOOK_ID: Final = "webhook_id"
CONF_MEASUREMENTS: Final = "measurements"

DEFAULT_SCAN_INTERVAL: Final = 30
MIN_SCAN_INTERVAL: Final = 10
MAX_SCAN_INTERVAL: Final = 3600

#: Longest time before plan, solution and forecasts are fetched again without a new run.
PLAN_MAX_AGE: Final = timedelta(minutes=15)
#: Interval of the configuration refresh.
CONFIG_SCAN_INTERVAL: Final = timedelta(minutes=5)
#: Interval in which unchanged measurements are sent again, so they stay fresh on the server.
MEASUREMENT_HEARTBEAT: Final = timedelta(seconds=60)
#: Delay that collects several state changes into one measurement request.
MEASUREMENT_DEBOUNCE_SECONDS: Final = 2.0

REQUEST_TIMEOUT_SECONDS: Final = 30
#: An optimization run can take minutes on small hardware.
RUN_TIMEOUT_SECONDS: Final = 600

EVENT_PLAN_UPDATED: Final = f"{DOMAIN}_plan_updated"

#: Device kinds of the server configuration, keyed by their configuration collection.
KIND_BATTERY: Final = "battery"
KIND_VEHICLE: Final = "electric_vehicle"
KIND_INVERTER: Final = "inverter"
KIND_APPLIANCE: Final = "home_appliance"
KIND_HEAT_SOURCE: Final = "heat_source"
SYSTEM: Final = "system"

DEVICE_COLLECTIONS: Final[dict[str, str]] = {
    KIND_BATTERY: "batteries",
    KIND_VEHICLE: "electric_vehicles",
    KIND_INVERTER: "inverters",
    KIND_APPLIANCE: "home_appliances",
    KIND_HEAT_SOURCE: "heat_sources",
}

#: Forecast kinds and their prediction keys on the server.
FORECAST_PV: Final = "pv"
FORECAST_LOAD: Final = "load"
FORECAST_PRICE: Final = "price"
FORECAST_FEED_IN: Final = "feed_in"

FORECAST_KEYS: Final[dict[str, str]] = {
    FORECAST_PV: "pvforecast_ac_power",
    FORECAST_LOAD: "loadforecast_power_w",
    FORECAST_PRICE: "elecprice_marketprice_kwh",
    FORECAST_FEED_IN: "feed_in_tariff_kwh",
}

#: Configuration section that names the provider of each forecast kind.
FORECAST_PROVIDER_SECTIONS: Final[dict[str, str]] = {
    FORECAST_PV: "pvforecast",
    FORECAST_LOAD: "load",
    FORECAST_PRICE: "elecprice",
    FORECAST_FEED_IN: "feedintariff",
}

#: Operation modes of batteries and vehicles (FRBC instructions).
BATTERY_MODES: Final[tuple[str, ...]] = (
    "IDLE",
    "SELF_CONSUMPTION",
    "NON_EXPORT",
    "PEAK_SHAVING",
    "GRID_SUPPORT_EXPORT",
    "GRID_SUPPORT_IMPORT",
    "FREQUENCY_REGULATION",
    "RAMP_RATE_CONTROL",
    "RESERVE_BACKUP",
    "OUTAGE_SUPPLY",
    "FORCED_CHARGE",
    "FORCED_DISCHARGE",
    "FAULT",
)

#: Operation modes of home appliances (DDBC instructions).
APPLIANCE_MODES: Final[tuple[str, ...]] = (
    "OFF",
    "RUN",
    "DEFER",
    "PAUSE",
    "RESUME",
    "LIMIT_POWER",
    "FORCED_RUN",
    "FAULT",
)

EMS_MODES: Final[tuple[str, ...]] = ("DISABLED", "PREDICTION", "OPTIMIZATION")
