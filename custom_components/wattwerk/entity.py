"""Base entities and device information of the Wattwerk integration."""

from __future__ import annotations

from collections.abc import Callable, Iterable
from typing import Any, TypeAlias

from homeassistant.core import HomeAssistant, callback
from homeassistant.helpers.device_registry import DeviceInfo
from homeassistant.helpers.entity import Entity
from homeassistant.helpers.entity_platform import AddConfigEntryEntitiesCallback
from homeassistant.helpers.update_coordinator import CoordinatorEntity

from .const import DEVICE_COLLECTIONS, DOMAIN, NAME, SYSTEM
from .coordinator import (
    WattwerkConfigCoordinator,
    WattwerkConfigEntry,
    WattwerkPlanCoordinator,
)


def device_identifier(entry: WattwerkConfigEntry, device_id: str | None) -> tuple[str, str]:
    """Return the device registry identifier of a device.

    Args:
        entry: The config entry.
        device_id: Device id of the server, None for the system device.
    """
    if device_id is None:
        return (DOMAIN, entry.entry_id)
    return (DOMAIN, f"{entry.entry_id}_{device_id}")


def device_info(entry: WattwerkConfigEntry, kind: str, device_id: str | None) -> DeviceInfo:
    """Return the device information of the system or of a configured device.

    Args:
        entry: The config entry.
        kind: Device kind, or ``system``.
        device_id: Device id of the server, None for the system device.
    """
    runtime = entry.runtime_data
    if kind == SYSTEM or device_id is None:
        health = runtime.plan.data.health if runtime.plan.data else {}
        return DeviceInfo(
            identifiers={device_identifier(entry, None)},
            name=entry.title or NAME,
            manufacturer=NAME,
            sw_version=health.get("version"),
            configuration_url=runtime.client.base_url,
        )
    config = runtime.config.data
    return DeviceInfo(
        identifiers={device_identifier(entry, device_id)},
        name=config.device_name(device_id) if config else device_id,
        manufacturer=NAME,
        **({"via_device_id": runtime.system_device_id} if runtime.system_device_id else {}),
    )


class WattwerkEntity(Entity):
    """Common parts of all entities: device and unique id."""

    _attr_has_entity_name = True

    def __init__(
        self, entry: WattwerkConfigEntry, kind: str, device_id: str | None, key: str
    ) -> None:
        """Set device and unique id.

        Args:
            entry: The config entry.
            kind: Device kind, or ``system``.
            device_id: Device id of the server, None for the system.
            key: Key of the entity within its device.
        """
        self.entry = entry
        self.kind = kind
        self.device_id = device_id
        self._attr_unique_id = f"{entry.entry_id}_{device_id or SYSTEM}_{key}"
        self._attr_device_info = device_info(entry, kind, device_id)

    @property
    def device_present(self) -> bool:
        """Whether the device still exists in the configuration of the server."""
        if self.device_id is None:
            return True
        config = self.entry.runtime_data.config.data
        return config is not None and self.device_id in config.devices(self.kind)

    def config_path(self, setting: str) -> str:
        """Return the configuration path of a setting of this device.

        Args:
            setting: Path below the device, e.g. ``min_soc_percentage``.
        """
        if self.device_id is None:
            return setting
        return f"devices/{DEVICE_COLLECTIONS[self.kind]}/{self.device_id}/{setting}"


class WattwerkPlanEntity(WattwerkEntity, CoordinatorEntity[WattwerkPlanCoordinator]):
    """Entity fed by the plan coordinator."""

    def __init__(
        self, entry: WattwerkConfigEntry, kind: str, device_id: str | None, key: str
    ) -> None:
        """Create the entity.

        Args:
            entry: The config entry.
            kind: Device kind, or ``system``.
            device_id: Device id of the server, None for the system.
            key: Key of the entity within its device.
        """
        CoordinatorEntity.__init__(self, entry.runtime_data.plan)
        WattwerkEntity.__init__(self, entry, kind, device_id, key)

    @property
    def available(self) -> bool:
        """Available while the server answers and the device exists."""
        return super().available and self.coordinator.data is not None and self.device_present


class WattwerkConfigEntity(WattwerkEntity, CoordinatorEntity[WattwerkConfigCoordinator]):
    """Entity that shows and writes one configuration value."""

    def __init__(
        self,
        entry: WattwerkConfigEntry,
        kind: str,
        device_id: str | None,
        key: str,
        setting: str,
    ) -> None:
        """Create the entity.

        Args:
            entry: The config entry.
            kind: Device kind, or ``system``.
            device_id: Device id of the server, None for the system.
            key: Key of the entity within its device.
            setting: Path of the setting below the device (or the root for the system).
        """
        CoordinatorEntity.__init__(self, entry.runtime_data.config)
        WattwerkEntity.__init__(self, entry, kind, device_id, key)
        self.path = self.config_path(setting)

    @property
    def available(self) -> bool:
        """Available while the configuration is known and the device exists."""
        return super().available and self.coordinator.data is not None and self.device_present

    @property
    def config_value(self) -> Any:
        """Current value of the setting."""
        data = self.coordinator.data
        return data.value(self.path) if data else None

    async def async_write(self, value: Any) -> None:
        """Write a new value of the setting.

        Args:
            value: New value.
        """
        await self.coordinator.async_set_value(self.path, value)


EntityFactory: TypeAlias = Callable[[str, str | None], Iterable[Entity]]


@callback
def async_setup_device_entities(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    async_add_entities: AddConfigEntryEntitiesCallback,
    factory: EntityFactory,
) -> None:
    """Add the entities of the system and of every configured device.

    Devices that appear later in the configuration of the server get their entities on
    the next refresh of the configuration.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        async_add_entities: Callback of the platform.
        factory: Builds the entities of one device from its kind and id.
    """
    runtime = entry.runtime_data
    known: set[tuple[str, str | None]] = set()

    @callback
    def add_new() -> None:
        config = runtime.config.data
        if config is None:
            return
        new: list[Entity] = []
        candidates: list[tuple[str, str | None]] = [(SYSTEM, None)]
        for kind in DEVICE_COLLECTIONS:
            candidates.extend((kind, device_id) for device_id in config.devices(kind))
        for candidate in candidates:
            if candidate in known:
                continue
            known.add(candidate)
            new.extend(factory(*candidate))
        if new:
            async_add_entities(new)

    add_new()
    entry.async_on_unload(runtime.config.async_add_listener(add_new))
