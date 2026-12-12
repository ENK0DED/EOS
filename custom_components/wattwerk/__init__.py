"""The Wattwerk integration: an energy management server in Home Assistant."""

from __future__ import annotations

import logging

from aiohttp import web

from homeassistant.components import webhook
from homeassistant.const import CONF_URL, Platform
from homeassistant.core import HomeAssistant
from homeassistant.helpers import config_validation as cv
from homeassistant.helpers import device_registry as dr
from homeassistant.helpers import issue_registry as ir
from homeassistant.helpers.typing import ConfigType

from .api import WattwerkError
from .const import (
    CONF_INSTANT_UPDATES,
    CONF_MEASUREMENTS,
    CONF_VERIFY_SSL,
    CONF_WEBHOOK_ID,
    DEVICE_COLLECTIONS,
    DOMAIN,
    NAME,
    SYSTEM,
)
from .coordinator import (
    WattwerkConfigCoordinator,
    WattwerkConfigEntry,
    WattwerkPlanCoordinator,
    WattwerkRuntimeData,
    create_client,
)
from .entity import device_identifier, device_info
from .measurements import MeasurementPusher, MeasurementUnits
from .services import async_setup_services

_LOGGER = logging.getLogger(__name__)

PLATFORMS: list[Platform] = [
    Platform.BINARY_SENSOR,
    Platform.BUTTON,
    Platform.CALENDAR,
    Platform.DATETIME,
    Platform.EVENT,
    Platform.NUMBER,
    Platform.SELECT,
    Platform.SENSOR,
    Platform.SWITCH,
    Platform.TEXT,
]

NOTIFY_URL_PATH = "ems/notify_url"

CONFIG_SCHEMA = cv.config_entry_only_config_schema(DOMAIN)


async def async_setup(hass: HomeAssistant, config: ConfigType) -> bool:
    """Register the actions of the integration.

    Args:
        hass: Home Assistant.
        config: Configuration (unused; the integration is set up in the UI).
    """
    async_setup_services(hass)
    return True


async def async_setup_entry(hass: HomeAssistant, entry: WattwerkConfigEntry) -> bool:
    """Set up one server.

    Args:
        hass: Home Assistant.
        entry: The config entry.

    Raises:
        ConfigEntryNotReady: The server cannot be reached yet (from the first refresh).
    """
    client = create_client(hass, entry.data[CONF_URL], entry.data.get(CONF_VERIFY_SSL, True))
    config = WattwerkConfigCoordinator(hass, entry, client)
    plan = WattwerkPlanCoordinator(
        hass, entry, client, lambda: config.data.config if config.data else None
    )
    entry.runtime_data = WattwerkRuntimeData(client=client, plan=plan, config=config)

    await config.async_config_entry_first_refresh()
    await plan.async_config_entry_first_refresh()

    # The system device first, so that the devices of the server can link to it.
    system_device = dr.async_get(hass).async_get_or_create(
        config_entry_id=entry.entry_id, **device_info(entry, SYSTEM, None)
    )
    entry.runtime_data.system_device_id = system_device.id

    mapping = entry.options.get(CONF_MEASUREMENTS) or {}
    if mapping:
        pusher = MeasurementPusher(
            hass,
            client,
            mapping,
            lambda: measurement_units(config),
            config_entry_id=entry.entry_id,
        )
        entry.runtime_data.pusher = pusher
        pusher.async_start()
        entry.async_on_unload(pusher.async_stop)

    await _async_setup_instant_updates(hass, entry)

    await hass.config_entries.async_forward_entry_setups(entry, PLATFORMS)
    entry.async_on_unload(entry.add_update_listener(_async_options_updated))
    return True


def measurement_units(config: WattwerkConfigCoordinator) -> MeasurementUnits:
    """Return what the server expects for its measurement keys.

    Args:
        config: The configuration coordinator.
    """
    return MeasurementUnits.from_settings(config.data.value("measurement") if config.data else None)


def webhook_url(hass: HomeAssistant, webhook_id: str) -> str:
    """Return the URL of the webhook the server calls after an optimization.

    Args:
        hass: Home Assistant.
        webhook_id: Id of the webhook.
    """
    return webhook.async_generate_url(hass, webhook_id, allow_internal=True, prefer_external=False)


def _is_our_notify_url(value: object, webhook_id: str) -> bool:
    """Return whether a ``notify_url`` of the server points to this entry's webhook.

    Args:
        value: Current ``ems.notify_url`` of the server.
        webhook_id: Webhook id of the entry.
    """
    return isinstance(value, str) and f"/api/webhook/{webhook_id}" in value


def _notify_issue_id(entry: WattwerkConfigEntry) -> str:
    """Return the id of the repair issue about a foreign notification address.

    Args:
        entry: The config entry.
    """
    return f"notify_url_in_use_{entry.entry_id}"


async def _async_setup_instant_updates(hass: HomeAssistant, entry: WattwerkConfigEntry) -> None:
    """Register the webhook and point ``ems.notify_url`` of the server to it.

    A ``notify_url`` that points elsewhere is never replaced: instant updates stay
    off and a repair issue explains why. When instant updates are off, a
    ``notify_url`` that still points to this webhook is cleared.

    Args:
        hass: Home Assistant.
        entry: The config entry.
    """
    webhook_id = entry.options.get(CONF_WEBHOOK_ID)
    if not webhook_id:
        ir.async_delete_issue(hass, DOMAIN, _notify_issue_id(entry))
        return
    runtime = entry.runtime_data
    current = runtime.config.data.value(NOTIFY_URL_PATH) if runtime.config.data else None
    if not entry.options.get(CONF_INSTANT_UPDATES):
        ir.async_delete_issue(hass, DOMAIN, _notify_issue_id(entry))
        if _is_our_notify_url(current, webhook_id):
            await _async_retire_notify_url(runtime.config, webhook_id)
        return
    if current and not _is_our_notify_url(current, webhook_id):
        _LOGGER.warning("The server already notifies another address; instant updates stay off")
        ir.async_create_issue(
            hass,
            DOMAIN,
            _notify_issue_id(entry),
            is_fixable=False,
            severity=ir.IssueSeverity.WARNING,
            translation_key="notify_url_in_use",
            translation_placeholders={"title": entry.title},
        )
        return
    ir.async_delete_issue(hass, DOMAIN, _notify_issue_id(entry))

    async def handle_webhook(
        hass: HomeAssistant, webhook_id: str, request: web.Request
    ) -> web.Response | None:
        """Fetch the new plan when the server reports a finished optimization."""
        runtime.plan.request_full_refresh()
        await runtime.plan.async_request_refresh()
        return None

    webhook.async_register(hass, DOMAIN, NAME, webhook_id, handle_webhook, allowed_methods=["POST"])
    entry.async_on_unload(lambda: webhook.async_unregister(hass, webhook_id))
    try:
        url = webhook_url(hass, webhook_id)
    except Exception as err:  # noqa: BLE001 - no URL of Home Assistant is configured
        _LOGGER.warning("Instant updates need a URL of Home Assistant: %s", err)
        return
    runtime.notify_url_set = True
    if current != url:
        try:
            await runtime.config.async_set_value(NOTIFY_URL_PATH, url)
        except Exception as err:  # noqa: BLE001 - polling still works
            _LOGGER.warning("Could not set the notification URL of the server: %s", err)


async def _async_retire_notify_url(config: WattwerkConfigCoordinator, webhook_id: str) -> None:
    """Clear ``ems.notify_url`` of the server if it still points to this webhook.

    The current value is read again first, so a destination set by someone else in
    the meantime is kept.

    Args:
        config: The configuration coordinator of the entry.
        webhook_id: Webhook id of the entry.
    """
    try:
        current = await config.client.get_config_value(NOTIFY_URL_PATH)
        if _is_our_notify_url(current, webhook_id):
            await config.async_set_value(NOTIFY_URL_PATH, None)
    except Exception as err:  # noqa: BLE001 - the server may be gone
        _LOGGER.warning("Could not clear the notification URL of the server: %s", err)


async def _async_options_updated(hass: HomeAssistant, entry: WattwerkConfigEntry) -> None:
    """Reload the entry after the options changed.

    Args:
        hass: Home Assistant.
        entry: The config entry.
    """
    await hass.config_entries.async_reload(entry.entry_id)


async def async_unload_entry(hass: HomeAssistant, entry: WattwerkConfigEntry) -> bool:
    """Unload a config entry.

    Args:
        hass: Home Assistant.
        entry: The config entry.
    """
    unloaded = await hass.config_entries.async_unload_platforms(entry, PLATFORMS)
    webhook_id = entry.options.get(CONF_WEBHOOK_ID)
    if unloaded and webhook_id and entry.runtime_data.notify_url_set:
        # Retire the hook: after a change of the server address, the old server would
        # still call this Home Assistant.
        await _async_retire_notify_url(entry.runtime_data.config, webhook_id)
    return unloaded


async def async_remove_entry(hass: HomeAssistant, entry: WattwerkConfigEntry) -> None:
    """Clear the notification URL of the server when the entry is removed.

    Args:
        hass: Home Assistant.
        entry: The removed config entry.
    """
    ir.async_delete_issue(hass, DOMAIN, _notify_issue_id(entry))
    webhook_id = entry.options.get(CONF_WEBHOOK_ID)
    if not webhook_id:
        return
    client = create_client(hass, entry.data[CONF_URL], entry.data.get(CONF_VERIFY_SSL, True))
    try:
        current = await client.get_config_value(NOTIFY_URL_PATH)
        if _is_our_notify_url(current, webhook_id):
            await client.set_config_value(NOTIFY_URL_PATH, None)
    except WattwerkError as err:
        _LOGGER.debug("Notification URL not cleared: %s", err)


async def async_remove_config_entry_device(
    hass: HomeAssistant, entry: WattwerkConfigEntry, device: dr.DeviceEntry
) -> bool:
    """Allow removing a device that the server no longer has.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        device: Device to remove.
    """
    if device_identifier(entry, None) in device.identifiers:
        return False
    config = entry.runtime_data.config.data
    if config is None:
        return False
    for kind in DEVICE_COLLECTIONS:
        for device_id in config.devices(kind):
            if device_identifier(entry, device_id) in device.identifiers:
                return False
    return True
