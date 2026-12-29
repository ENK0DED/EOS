"""Coordinators of the Wattwerk integration."""

from __future__ import annotations

import asyncio
from collections.abc import Callable
from dataclasses import dataclass, field
from datetime import datetime, timedelta
import logging
import re
from typing import Any, TYPE_CHECKING, TypeAlias

from homeassistant.config_entries import ConfigEntry
from homeassistant.core import CALLBACK_TYPE, HomeAssistant, callback
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers.aiohttp_client import async_get_clientsession
from homeassistant.helpers.event import async_track_point_in_utc_time
from homeassistant.helpers.update_coordinator import DataUpdateCoordinator, UpdateFailed
from homeassistant.util import dt as dt_util

from .api import (
    WattwerkApiError,
    WattwerkClient,
    WattwerkConnectionError,
    WattwerkError,
    WattwerkNotFoundError,
)
from .const import (
    CONF_SCAN_INTERVAL,
    CONFIG_SCAN_INTERVAL,
    DEFAULT_SCAN_INTERVAL,
    DEVICE_COLLECTIONS,
    DOMAIN,
    EVENT_PLAN_UPDATED,
    FORECAST_KEYS,
    FORECAST_LOAD,
    FORECAST_PROVIDER_SECTIONS,
    FORECAST_PV,
    KIND_HEAT_SOURCE,
    PLAN_MAX_AGE,
)
from .models import PlanData, config_value, delivered_span, device_schedules, value_at

if TYPE_CHECKING:
    from .measurements import MeasurementPusher

_LOGGER = logging.getLogger(__name__)

#: Power forecasts with daily energy totals.
DAILY_TOTAL_KINDS = (FORECAST_PV, FORECAST_LOAD)

_PROVIDER_FAILURE = re.compile(r"Provider (\S+) fails on update")


#: Returned by the ``choose`` callback of ``async_replace_server_value`` to write nothing.
UNCHANGED: Any = object()


@dataclass(slots=True)
class WattwerkRuntimeData:
    """Runtime data of one config entry."""

    client: WattwerkClient
    plan: WattwerkPlanCoordinator
    config: WattwerkConfigCoordinator
    pusher: MeasurementPusher | None = None
    #: Device registry id of the system device, the parent of all other devices.
    system_device_id: str | None = None
    #: Whether this entry pointed ``ems.notify_url`` of the server to its webhook.
    notify_url_set: bool = False


WattwerkConfigEntry: TypeAlias = ConfigEntry[WattwerkRuntimeData]


def create_client(hass: HomeAssistant, url: str, verify_ssl: bool) -> WattwerkClient:
    """Create a client on the session of Home Assistant.

    Args:
        hass: Home Assistant.
        url: Base URL of the server.
        verify_ssl: Whether to verify the TLS certificate.
    """
    return WattwerkClient(
        async_get_clientsession(hass, verify_ssl=verify_ssl), url, verify_ssl=verify_ssl
    )


def server_error(err: WattwerkError) -> HomeAssistantError:
    """Turn a client error into an error shown to the user.

    Args:
        err: Error of the client.

    Returns:
        A translated Home Assistant error.
    """
    if isinstance(err, WattwerkApiError):
        return HomeAssistantError(
            translation_domain=DOMAIN,
            translation_key="server_refused",
            translation_placeholders={"detail": err.detail or err.title},
        )
    if isinstance(err, WattwerkConnectionError) and err.status is not None:
        return HomeAssistantError(
            translation_domain=DOMAIN,
            translation_key="server_failed",
            translation_placeholders={"error": str(err)},
        )
    return HomeAssistantError(
        translation_domain=DOMAIN,
        translation_key="cannot_connect",
        translation_placeholders={"error": str(err)},
    )


class WattwerkPlanCoordinator(DataUpdateCoordinator[PlanData]):
    """Polls the health of the server; fetches plan, solution and forecasts on change."""

    config_entry: WattwerkConfigEntry

    def __init__(
        self,
        hass: HomeAssistant,
        entry: WattwerkConfigEntry,
        client: WattwerkClient,
        config_data: Callable[[], dict[str, Any] | None],
    ) -> None:
        """Create the coordinator.

        Args:
            hass: Home Assistant.
            entry: The config entry.
            client: Client of the server.
            config_data: Returns the current configuration of the server, if known.
        """
        super().__init__(
            hass,
            _LOGGER,
            config_entry=entry,
            name=f"{DOMAIN} plan",
            update_interval=timedelta(
                seconds=entry.options.get(CONF_SCAN_INTERVAL, DEFAULT_SCAN_INTERVAL)
            ),
        )
        self.client = client
        self._config_data = config_data
        self._full_refresh = True
        self._log_available = True
        self._cancel_boundary: CALLBACK_TYPE | None = None

    @callback
    def async_update_listeners(self) -> None:
        """Update the entities, then wake them again at the next window boundary."""
        super().async_update_listeners()
        self._schedule_boundary()

    @callback
    def _schedule_boundary(self) -> None:
        """Update the entities when the next validity window starts or ends.

        A plan or thermal lease that ends between two polls (the interval can be an
        hour) would otherwise stay in force until the next poll.
        """
        self._async_cancel_boundary()
        # A refresh can end after the entry was unloaded.
        if self.data is None or self._shutdown_requested:
            return
        now = dt_util.utcnow()
        upcoming = [moment for moment in self.data.window_boundaries() if moment > now]
        if upcoming:
            self._cancel_boundary = async_track_point_in_utc_time(
                self.hass, self._async_at_boundary, min(upcoming)
            )

    @callback
    def _async_at_boundary(self, _now: datetime) -> None:
        """Write the states of the entities at a window boundary."""
        self._cancel_boundary = None
        self.async_update_listeners()

    @callback
    def _async_cancel_boundary(self) -> None:
        """Cancel the update at the next window boundary."""
        if self._cancel_boundary is not None:
            self._cancel_boundary()
            self._cancel_boundary = None

    async def async_shutdown(self) -> None:
        """Stop polling and the update at the next window boundary."""
        self._async_cancel_boundary()
        await super().async_shutdown()

    def request_full_refresh(self) -> None:
        """Fetch plan, solution and forecasts on the next refresh."""
        self._full_refresh = True

    async def _async_update_data(self) -> PlanData:
        """Fetch the data.

        Raises:
            UpdateFailed: The server cannot be reached.
        """
        try:
            health = await self.client.get_health()
        except WattwerkError as err:
            raise UpdateFailed(
                translation_domain=DOMAIN,
                translation_key="update_failed",
                translation_placeholders={"error": str(err)},
            ) from err

        previous = self.data
        now = dt_util.utcnow()
        data = PlanData(health=health)
        stale = (
            previous is None
            or previous.fetched_at is None
            or now - previous.fetched_at >= PLAN_MAX_AGE
        )
        if not self._full_refresh and not stale and not await self._new_run(previous, data):
            data.plan = previous.plan
            data.solution = previous.solution
            data.details = previous.details
            data.thermal_plans = previous.thermal_plans
            data.forecasts = previous.forecasts
            data.provider_problems = previous.provider_problems
            data.fetched_at = previous.fetched_at
            data.delivered = previous.delivered
            data.schedules = previous.schedules
            return data

        try:
            await self._fetch_details(data, now)
        except WattwerkConnectionError as err:
            raise UpdateFailed(
                translation_domain=DOMAIN,
                translation_key="update_failed",
                translation_placeholders={"error": str(err)},
            ) from err
        self._full_refresh = False
        data.fetched_at = now
        data.schedules = device_schedules(data.plan)
        self._fire_plan_event(previous, data)
        return data

    async def _new_run(self, previous: PlanData, data: PlanData) -> bool:
        """Return whether the server finished an optimization since the last fetch.

        With a plan, a changed run time in the health means a new run. A server that
        has never optimized reports the current time as its last run on every request,
        so without a plan only a plan that appears means a run.

        Args:
            previous: Data of the last fetch.
            data: Data with the new health.

        Raises:
            UpdateFailed: The server cannot be reached.
        """
        if previous.plan:
            return previous.reported_run != data.reported_run
        try:
            await self.client.get_plan()
        except WattwerkApiError:
            return False
        except WattwerkConnectionError as err:
            raise UpdateFailed(
                translation_domain=DOMAIN,
                translation_key="update_failed",
                translation_placeholders={"error": str(err)},
            ) from err
        return True

    async def _fetch_details(self, data: PlanData, now: datetime) -> None:
        """Fetch plan, solution, optimizer details, thermal plans and forecasts.

        A missing document (no run yet, other optimizer) is no error.

        Args:
            data: Data to fill.
            now: Current time.
        """
        try:
            data.plan = await self.client.get_plan()
        except WattwerkApiError:
            data.plan = None
        try:
            data.solution = await self.client.get_solution()
        except WattwerkApiError:
            data.solution = None
        try:
            data.details = await self.client.get_optimizer_details()
        except WattwerkApiError:
            data.details = None

        config = self._config_data() or {}
        if config_value(config, f"devices/{DEVICE_COLLECTIONS[KIND_HEAT_SOURCE]}"):
            try:
                data.thermal_plans = await self.client.get_thermal_plans()
            except WattwerkApiError:
                data.thermal_plans = []

        # From the start of the local day, so that daily totals cover the whole day,
        # until the end of tomorrow or the prediction horizon, whichever is later.
        hours = config_value(config, "prediction/hours")
        horizon = timedelta(hours=int(hours) if isinstance(hours, int) and hours > 0 else 48)
        start = dt_util.start_of_local_day(dt_util.as_local(now))
        day_after_tomorrow = dt_util.start_of_local_day(start + timedelta(days=2, hours=12))
        end = max(day_after_tomorrow, now.replace(minute=0, second=0, microsecond=0) + horizon)
        try:
            data.forecasts = await self.client.get_prediction_dataframe(
                FORECAST_KEYS.values(), start=start, end=end
            )
        except WattwerkApiError as err:
            _LOGGER.debug("Forecasts not available: %s", err)
            data.forecasts = None
        if data.forecasts is not None:
            data.delivered = await self._delivered_spans(start, end)

        data.provider_problems = await self._provider_problems(data, config, now)

    async def _delivered_spans(
        self, start: datetime, end: datetime
    ) -> dict[str, tuple[datetime, datetime]]:
        """Find which hours of the power forecasts the provider delivered.

        The data frame fills the hours before the first forecast value of a fresh
        server with invented values; the raw series has only delivered ones.

        Args:
            start: Start of the fetched forecasts.
            end: End of the fetched forecasts.

        Returns:
            Delivered span by prediction key; a key whose raw series cannot be read
            is missing, so its daily totals are unknown.
        """
        spans: dict[str, tuple[datetime, datetime]] = {}
        for kind in DAILY_TOTAL_KINDS:
            key = FORECAST_KEYS[kind]
            try:
                series = await self.client.get_prediction_series(key, start=start, end=end)
            except WattwerkApiError as err:
                _LOGGER.debug("Raw forecast %s not available: %s", key, err)
                continue
            if span := delivered_span(series):
                spans[key] = span
        return spans

    async def _provider_problems(
        self, data: PlanData, config: dict[str, Any], now: datetime
    ) -> dict[str, str]:
        """Find the forecast kinds whose provider fails.

        A provider fails if its forecast has no value for the current slot, or if the
        server log (when the server logs to a file) reports a failing update since the
        last run.

        Args:
            data: Fetched data.
            config: Configuration of the server.
            now: Current time.

        Returns:
            Reasons by forecast kind.
        """
        providers = {
            kind: config_value(config, f"{section}/provider")
            for kind, section in FORECAST_PROVIDER_SECTIONS.items()
        }
        problems: dict[str, str] = {}
        for kind, key in FORECAST_KEYS.items():
            if not providers.get(kind):
                continue
            if value_at(data.forecast(key), now) is None:
                problems[kind] = "no_current_value"

        if self._log_available and any(providers.values()):
            since = (data.last_run or now) - timedelta(minutes=10)
            try:
                entries = await self.client.get_log_tail()
            except WattwerkApiError:
                # The server does not log to a file: the log cannot be read.
                self._log_available = False
                entries = []
            except WattwerkConnectionError as err:
                # Without its log file the server answers with an internal error
                # (500); it is not asked again until the entry is reloaded. A network
                # error or a passing 502, 503 or 504 is tried again on the next full
                # refresh.
                if err.status == 500:
                    self._log_available = False
                entries = []
            failing = failing_providers(entries, since)
            for kind, provider in providers.items():
                if provider and provider in failing:
                    problems[kind] = "update_failed"
        return problems

    def _fire_plan_event(self, previous: PlanData | None, data: PlanData) -> None:
        """Fire ``wattwerk_plan_updated`` when the plan changed.

        Args:
            previous: Data before the refresh.
            data: Data after the refresh.
        """
        if not data.plan:
            return
        old_id = (previous.plan or {}).get("id") if previous else None
        if old_id == data.plan.get("id"):
            return
        self.hass.bus.async_fire(
            EVENT_PLAN_UPDATED,
            {
                "config_entry_id": self.config_entry.entry_id,
                "plan_id": data.plan.get("id"),
                "generated_at": data.plan.get("generated_at"),
                "valid_from": data.plan.get("valid_from"),
                "valid_until": data.plan.get("valid_until"),
                "first": previous is None,
            },
        )


def failing_providers(entries: list[dict[str, Any]], since: datetime) -> set[str]:
    """Return the providers that the log reports as failing since a moment.

    Args:
        entries: Entries of the server log with ``record`` (loguru serialization).
        since: Oldest moment of interest.

    Returns:
        Provider ids, e.g. ``ElecPriceImport``.
    """
    failing: set[str] = set()
    for entry in entries:
        record = entry.get("record")
        if not isinstance(record, dict):
            continue
        level = record.get("level")
        if not isinstance(level, dict) or level.get("name") != "ERROR":
            continue
        moment = record.get("time")
        timestamp = moment.get("timestamp") if isinstance(moment, dict) else None
        if not isinstance(timestamp, (int, float)) or timestamp < since.timestamp():
            continue
        if match := _PROVIDER_FAILURE.search(str(record.get("message") or "")):
            failing.add(match.group(1))
    return failing


@dataclass(slots=True)
class ConfigData:
    """Configuration of the server and its backups."""

    config: dict[str, Any]
    backups: dict[str, dict[str, Any]] = field(default_factory=dict)

    def value(self, path: str) -> Any:
        """Return a value by ``/``-separated path.

        Args:
            path: Path of the setting.
        """
        return config_value(self.config, path)

    def devices(self, kind: str) -> dict[str, dict[str, Any]]:
        """Return the configured devices of a kind by device id.

        Args:
            kind: Device kind, e.g. ``battery``.
        """
        devices = self.value(f"devices/{DEVICE_COLLECTIONS[kind]}")
        if not isinstance(devices, dict):
            return {}
        return {str(key): value for key, value in devices.items() if isinstance(value, dict)}

    def device_name(self, device_id: str) -> str:
        """Return the display name of a device.

        Args:
            device_id: Device id of the server.
        """
        alias = self.value(f"eosdash/plan/device_alias/{device_id}")
        return alias if isinstance(alias, str) and alias.strip() else device_id


class WattwerkConfigCoordinator(DataUpdateCoordinator[ConfigData]):
    """Keeps the configuration of the server; writes configuration values.

    Reads and writes of one entry run one after the other under ``lock``, so a late
    answer never replaces the configuration of a newer write.
    """

    config_entry: WattwerkConfigEntry

    def __init__(
        self, hass: HomeAssistant, entry: WattwerkConfigEntry, client: WattwerkClient
    ) -> None:
        """Create the coordinator.

        Args:
            hass: Home Assistant.
            entry: The config entry.
            client: Client of the server.
        """
        super().__init__(
            hass,
            _LOGGER,
            config_entry=entry,
            name=f"{DOMAIN} configuration",
            update_interval=CONFIG_SCAN_INTERVAL,
        )
        self.client = client
        self.lock = asyncio.Lock()

    async def _async_update_data(self) -> ConfigData:
        """Fetch the configuration and its backups.

        Raises:
            UpdateFailed: The server cannot be reached.
        """
        async with self.lock:
            try:
                config = await self.client.get_config()
            except WattwerkError as err:
                raise UpdateFailed(
                    translation_domain=DOMAIN,
                    translation_key="update_failed",
                    translation_placeholders={"error": str(err)},
                ) from err
            try:
                backups = await self.client.get_config_backups()
            except WattwerkError:
                backups = self.data.backups if self.data else {}
        return ConfigData(config=config, backups=backups if isinstance(backups, dict) else {})

    def _replace_config(self, config: dict[str, Any]) -> None:
        """Take over the configuration a write answered with.

        Args:
            config: The whole configuration after the write.
        """
        backups = self.data.backups if self.data else {}
        self.async_set_updated_data(ConfigData(config=config, backups=backups))

    async def async_set_value(self, path: str, value: Any) -> None:
        """Write one configuration value.

        Args:
            path: ``/``-separated path of the setting.
            value: New value.

        Raises:
            HomeAssistantError: The server refused the value or cannot be reached.
        """
        async with self.lock:
            await self._async_write(path, value)

    async def async_update_value(self, path: str, update: Callable[[Any], Any]) -> Any:
        """Read, change and write one configuration value as one step.

        Args:
            path: ``/``-separated path of the setting.
            update: Returns the new value from the current one (None if unset).

        Returns:
            The value written.

        Raises:
            HomeAssistantError: The server refused the value or cannot be reached.
        """
        async with self.lock:
            value = update(self.data.value(path) if self.data else None)
            await self._async_write(path, value)
            return value

    async def async_replace_server_value(self, path: str, choose: Callable[[Any], Any]) -> Any:
        """Read a value from the server and write what ``choose`` returns, as one step.

        The value is read from the server just before the write, under ``lock``, so a
        write by this entry cannot come between the read and the write.

        Args:
            path: ``/``-separated path of the setting.
            choose: Returns the new value from the one read, or ``UNCHANGED`` to
                write nothing.

        Returns:
            The value read from the server.

        Raises:
            HomeAssistantError: The server refused or cannot be reached.
        """
        async with self.lock:
            try:
                current = await self.client.get_config_value(path)
            except WattwerkError as err:
                raise server_error(err) from err
            value = choose(current)
            if value is not UNCHANGED:
                await self._async_write(path, value)
            return current

    async def _async_write(self, path: str, value: Any) -> None:
        """Write a value and take over the answer; the caller holds ``lock``.

        Args:
            path: ``/``-separated path of the setting.
            value: New value.
        """
        try:
            config = await self.client.set_config_value(path, value)
        except WattwerkError as err:
            raise server_error(err) from err
        self._replace_config(config)

    async def async_save(self) -> None:
        """Save the configuration to the file of the server.

        Raises:
            HomeAssistantError: The server refused or cannot be reached.
        """
        async with self.lock:
            try:
                config = await self.client.save_config()
            except WattwerkError as err:
                raise server_error(err) from err
            self._replace_config(config)

    async def async_reset(self) -> None:
        """Reload the configuration from the file of the server.

        Raises:
            HomeAssistantError: The server refused or cannot be reached.
        """
        async with self.lock:
            try:
                config = await self.client.reset_config()
            except WattwerkError as err:
                raise server_error(err) from err
            self._replace_config(config)

    async def async_revert(self, backup_id: str | None) -> str:
        """Restore a configuration backup.

        Args:
            backup_id: Id of the backup; the newest one if None.

        Returns:
            Id of the restored backup.

        Raises:
            HomeAssistantError: No backup exists, or the server refused.
        """
        async with self.lock:
            return await self._async_revert(backup_id)

    async def _async_revert(self, backup_id: str | None) -> str:
        """Restore a backup; the caller holds ``lock``.

        Args:
            backup_id: Id of the backup; the newest one if None.
        """
        try:
            backups = await self.client.get_config_backups()
        except WattwerkError as err:
            raise server_error(err) from err
        if backup_id is None:
            if not backups:
                raise HomeAssistantError(translation_domain=DOMAIN, translation_key="no_backup")
            backup_id = max(backups)
        elif backup_id not in backups:
            # The server answers an unknown id with an internal error (500).
            raise HomeAssistantError(
                translation_domain=DOMAIN,
                translation_key="unknown_backup",
                translation_placeholders={"backup_id": backup_id},
            )
        try:
            config = await self.client.revert_config(backup_id)
        except WattwerkNotFoundError as err:
            raise HomeAssistantError(
                translation_domain=DOMAIN,
                translation_key="unknown_backup",
                translation_placeholders={"backup_id": backup_id},
            ) from err
        except WattwerkError as err:
            raise server_error(err) from err
        self.async_set_updated_data(ConfigData(config=config, backups=backups))
        return backup_id
