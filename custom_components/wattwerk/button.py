"""Buttons of the Wattwerk integration."""

from __future__ import annotations

from collections.abc import Awaitable, Callable, Iterable
from dataclasses import dataclass

from homeassistant.components.button import ButtonEntity, ButtonEntityDescription
from homeassistant.const import EntityCategory
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity import Entity
from homeassistant.helpers.entity_platform import AddConfigEntryEntitiesCallback

from .const import KIND_VEHICLE, SYSTEM
from .coordinator import WattwerkConfigEntry
from .entity import WattwerkConfigEntity, async_setup_device_entities
from .services import async_run_optimization, async_update_forecasts

PARALLEL_UPDATES = 1


@dataclass(frozen=True, kw_only=True)
class WattwerkButtonDescription(ButtonEntityDescription):
    """Button with its action."""

    press_fn: Callable[[WattwerkButton], Awaitable[None]]
    setting: str = "general"


async def _run(button: WattwerkButton) -> None:
    await async_run_optimization(button.hass, button.entry, {})


async def _update_forecasts(button: WattwerkButton) -> None:
    await async_update_forecasts(button.hass, button.entry, force=True)


async def _save(button: WattwerkButton) -> None:
    await button.coordinator.async_save()


async def _reset(button: WattwerkButton) -> None:
    await button.coordinator.async_reset()


async def _clear(button: WattwerkButton) -> None:
    await button.async_write(None)


SYSTEM_BUTTONS: tuple[WattwerkButtonDescription, ...] = (
    WattwerkButtonDescription(
        key="run_optimization", translation_key="run_optimization", press_fn=_run
    ),
    WattwerkButtonDescription(
        key="update_forecasts", translation_key="update_forecasts", press_fn=_update_forecasts
    ),
    WattwerkButtonDescription(
        key="save_config",
        translation_key="save_config",
        entity_category=EntityCategory.CONFIG,
        press_fn=_save,
    ),
    WattwerkButtonDescription(
        key="reset_config",
        translation_key="reset_config",
        entity_category=EntityCategory.CONFIG,
        press_fn=_reset,
    ),
)

VEHICLE_BUTTONS: tuple[WattwerkButtonDescription, ...] = (
    WattwerkButtonDescription(
        key="clear_departure",
        translation_key="clear_departure",
        press_fn=_clear,
        setting="min_soc_deadline_datetime",
    ),
    WattwerkButtonDescription(
        key="clear_charge_start",
        translation_key="clear_charge_start",
        press_fn=_clear,
        setting="charge_start_datetime",
    ),
)


class WattwerkButton(WattwerkConfigEntity, ButtonEntity):
    """Button that starts an action on the server."""

    entity_description: WattwerkButtonDescription

    def __init__(
        self,
        entry: WattwerkConfigEntry,
        kind: str,
        device_id: str | None,
        description: WattwerkButtonDescription,
    ) -> None:
        """Create the button.

        Args:
            entry: The config entry.
            kind: Device kind, or ``system``.
            device_id: Device id of the server, None for the system.
            description: Description of the button.
        """
        super().__init__(entry, kind, device_id, description.key, description.setting)
        self.entity_description = description

    async def async_press(self) -> None:
        """Run the action."""
        await self.entity_description.press_fn(self)


async def async_setup_entry(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    async_add_entities: AddConfigEntryEntitiesCallback,
) -> None:
    """Set up the buttons.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        async_add_entities: Callback of the platform.
    """

    def factory(kind: str, device_id: str | None) -> Iterable[Entity]:
        descriptions = {SYSTEM: SYSTEM_BUTTONS, KIND_VEHICLE: VEHICLE_BUTTONS}.get(kind, ())
        return [WattwerkButton(entry, kind, device_id, description) for description in descriptions]

    async_setup_device_entities(hass, entry, async_add_entities, factory)
