"""Config flow, reconfiguration and options of the Wattwerk integration."""

from __future__ import annotations

import logging
from typing import Any
from urllib.parse import urlparse

import probatio as vol

from homeassistant.components import webhook
from homeassistant.config_entries import (
    ConfigEntryState,
    ConfigFlow,
    ConfigFlowResult,
    OptionsFlow,
)
from homeassistant.const import CONF_URL
from homeassistant.core import HomeAssistant, callback
from homeassistant.helpers import entity_registry as er
from homeassistant.helpers import selector
from homeassistant.helpers.hassio import is_hassio

from .api import WattwerkError
from .const import (
    CONF_INSTANT_UPDATES,
    CONF_MEASUREMENTS,
    CONF_SCAN_INTERVAL,
    CONF_VERIFY_SSL,
    CONF_WEBHOOK_ID,
    DEFAULT_SCAN_INTERVAL,
    DOMAIN,
    MAX_SCAN_INTERVAL,
    MIN_SCAN_INTERVAL,
    NAME,
)
from .coordinator import WattwerkConfigEntry, create_client

_LOGGER = logging.getLogger(__name__)

#: Domains whose entities can be mapped to measurements.
MEASUREMENT_DOMAINS = [
    "sensor",
    "binary_sensor",
    "number",
    "input_number",
    "input_boolean",
    "device_tracker",
]


def default_title(url: str) -> str:
    """Return the title a new entry gets for a server URL.

    Args:
        url: Normalized base URL.
    """
    return f"{NAME} ({urlparse(url).hostname})"


def own_entity_ids(hass: HomeAssistant, entry_id: str) -> set[str]:
    """Return the entity ids that a config entry of this integration created.

    Args:
        hass: Home Assistant.
        entry_id: Id of the config entry.
    """
    return {
        entity.entity_id
        for entity in er.async_entries_for_config_entry(er.async_get(hass), entry_id)
    }


class InvalidServer(Exception):
    """The URL answers, but not like an energy management server."""


def normalize_url(url: str) -> str:
    """Return the URL without trailing slash, with ``http://`` if no scheme is given.

    Args:
        url: URL as the user typed it.

    Raises:
        vol.Invalid: The URL has no host.
    """
    url = url.strip()
    if "://" not in url:
        url = f"http://{url}"
    try:
        parsed = urlparse(url)
        port = parsed.port
    except ValueError as err:
        raise vol.Invalid("invalid_url") from err
    if (
        parsed.scheme not in ("http", "https")
        or not parsed.hostname
        or port == 0
        or parsed.query
        or parsed.fragment
        or parsed.username is not None
        or parsed.path.startswith("/api/hassio_ingress/")
    ):
        raise vol.Invalid("invalid_url")
    return url.rstrip("/")


async def validate_server(hass: HomeAssistant, url: str, verify_ssl: bool) -> str:
    """Check that the URL is a running energy management server.

    Args:
        hass: Home Assistant.
        url: Normalized base URL.
        verify_ssl: Whether to verify the TLS certificate.

    Returns:
        The version of the server.

    Raises:
        WattwerkError: The server cannot be reached.
        InvalidServer: The answer is not the one of an energy management server.
    """
    health = await create_client(hass, url, verify_ssl).get_health()
    if not isinstance(health, dict) or health.get("status") != "alive":
        raise InvalidServer
    return str(health.get("version") or "")


def _connection_schema(defaults: dict[str, Any]) -> vol.Schema:
    """Return the form of the connection step.

    Args:
        defaults: Values shown in the form.
    """
    return vol.Schema(
        {
            vol.Required(
                CONF_URL, default=defaults.get(CONF_URL, "http://")
            ): selector.TextSelector(
                selector.TextSelectorConfig(type=selector.TextSelectorType.URL)
            ),
            vol.Required(CONF_VERIFY_SSL, default=defaults.get(CONF_VERIFY_SSL, True)): bool,
        }
    )


class WattwerkConfigFlow(ConfigFlow, domain=DOMAIN):
    """Add a server."""

    VERSION = 1
    MINOR_VERSION = 1

    async def _async_check(
        self, user_input: dict[str, Any]
    ) -> tuple[dict[str, Any], dict[str, str]]:
        """Validate the connection form.

        Args:
            user_input: Values of the form.

        Returns:
            The cleaned data and the errors by field.
        """
        errors: dict[str, str] = {}
        data = dict(user_input)
        try:
            data[CONF_URL] = normalize_url(user_input[CONF_URL])
        except vol.Invalid:
            errors[CONF_URL] = "invalid_url"
            return data, errors
        try:
            await validate_server(self.hass, data[CONF_URL], data[CONF_VERIFY_SSL])
        except WattwerkError:
            errors["base"] = "cannot_connect"
        except InvalidServer:
            errors["base"] = "invalid_server"
        except Exception:
            _LOGGER.exception("Unexpected error while checking the server")
            errors["base"] = "unknown"
        return data, errors

    async def async_step_user(self, user_input: dict[str, Any] | None = None) -> ConfigFlowResult:
        """Ask for the URL of the server and test it.

        Args:
            user_input: Values of the form, None when the form is shown first.
        """
        errors: dict[str, str] = {}
        if user_input is not None:
            data, errors = await self._async_check(user_input)
            if not errors:
                self._async_abort_entries_match({CONF_URL: data[CONF_URL]})
                return self.async_create_entry(title=default_title(data[CONF_URL]), data=data)
            user_input = data
        defaults = user_input if user_input is not None else {}
        if user_input is None and is_hassio(self.hass):
            defaults = {CONF_URL: "http://local-wattwerk:8503"}
        return self.async_show_form(
            step_id="user",
            data_schema=_connection_schema(defaults),
            errors=errors,
        )

    async def async_step_reconfigure(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Change the URL of an existing server.

        Args:
            user_input: Values of the form, None when the form is shown first.
        """
        entry = self._get_reconfigure_entry()
        errors: dict[str, str] = {}
        if user_input is not None:
            data, errors = await self._async_check(user_input)
            if not errors:
                if data[CONF_URL] != entry.data[CONF_URL]:
                    self._async_abort_entries_match({CONF_URL: data[CONF_URL]})
                # A title still in the generated form follows the new host.
                title = (
                    default_title(data[CONF_URL])
                    if entry.title == default_title(entry.data[CONF_URL])
                    else entry.title
                )
                if entry.state is ConfigEntryState.LOADED:
                    # The update listener of the loaded entry reloads it once.
                    return self.async_update_and_abort(entry, data_updates=data, title=title)
                return self.async_update_reload_and_abort(entry, data_updates=data, title=title)
            user_input = data
        return self.async_show_form(
            step_id="reconfigure",
            data_schema=_connection_schema(user_input or dict(entry.data)),
            errors=errors,
        )

    @staticmethod
    @callback
    def async_get_options_flow(config_entry: WattwerkConfigEntry) -> WattwerkOptionsFlow:
        """Return the options flow.

        Args:
            config_entry: The config entry.
        """
        return WattwerkOptionsFlow()


class WattwerkOptionsFlow(OptionsFlow):
    """Options: updates and measurements."""

    async def async_step_init(self, user_input: dict[str, Any] | None = None) -> ConfigFlowResult:
        """Show the menu.

        Args:
            user_input: Unused.
        """
        return self.async_show_menu(step_id="init", menu_options=["updates", "measurements"])

    async def async_step_updates(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Polling interval and instant updates.

        Args:
            user_input: Values of the form, None when the form is shown first.
        """
        options = dict(self.config_entry.options)
        if user_input is not None:
            options[CONF_SCAN_INTERVAL] = int(user_input[CONF_SCAN_INTERVAL])
            options[CONF_INSTANT_UPDATES] = bool(user_input[CONF_INSTANT_UPDATES])
            if options[CONF_INSTANT_UPDATES] and not options.get(CONF_WEBHOOK_ID):
                options[CONF_WEBHOOK_ID] = webhook.async_generate_id()
            return self.async_create_entry(data=options)
        schema = vol.Schema(
            {
                vol.Required(
                    CONF_SCAN_INTERVAL,
                    default=options.get(CONF_SCAN_INTERVAL, DEFAULT_SCAN_INTERVAL),
                ): selector.NumberSelector(
                    selector.NumberSelectorConfig(
                        min=MIN_SCAN_INTERVAL,
                        max=MAX_SCAN_INTERVAL,
                        step=1,
                        unit_of_measurement="s",
                        mode=selector.NumberSelectorMode.BOX,
                    )
                ),
                vol.Required(
                    CONF_INSTANT_UPDATES, default=options.get(CONF_INSTANT_UPDATES, False)
                ): bool,
            }
        )
        return self.async_show_form(step_id="updates", data_schema=schema)

    async def async_step_measurements(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Map entities to the measurement keys of the server.

        Args:
            user_input: Values of the form, None when the form is shown first.
        """
        runtime = getattr(self.config_entry, "runtime_data", None)
        keys: list[str] = []
        errors: dict[str, str] = {}
        if runtime is not None:
            try:
                keys = [
                    key for key in await runtime.client.get_measurement_keys() if key != "date_time"
                ]
            except WattwerkError:
                errors["base"] = "cannot_connect"
        current: dict[str, str] = dict(self.config_entry.options.get(CONF_MEASUREMENTS) or {})
        if runtime is None:
            errors["base"] = "not_loaded"
        # Planned and forecast values of this entry must not come back as measurements;
        # the selector refuses them on submission too.
        own = own_entity_ids(self.hass, self.config_entry.entry_id)
        if user_input is not None and not errors:
            mapping = {key: entity for key, entity in user_input.items() if entity}
            options = dict(self.config_entry.options)
            options[CONF_MEASUREMENTS] = mapping
            return self.async_create_entry(data=options)
        # Keys that are mapped but no longer reported by the server stay visible.
        for key in current:
            if key not in keys:
                keys.append(key)
        schema = vol.Schema(
            {
                vol.Optional(
                    key,
                    description={"suggested_value": current.get(key)},
                ): selector.EntitySelector(
                    selector.EntitySelectorConfig(
                        domain=MEASUREMENT_DOMAINS, exclude_entities=sorted(own)
                    )
                )
                for key in keys
            }
        )
        return self.async_show_form(
            step_id="measurements",
            data_schema=schema,
            errors=errors,
            description_placeholders={"count": str(len(keys))},
        )
