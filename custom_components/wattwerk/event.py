"""Event entity that fires when the server made a new plan."""

from __future__ import annotations

from homeassistant.components.event import EventEntity
from homeassistant.core import HomeAssistant, callback
from homeassistant.helpers.entity_platform import AddConfigEntryEntitiesCallback

from .const import SYSTEM
from .coordinator import WattwerkConfigEntry
from .entity import WattwerkPlanEntity

PARALLEL_UPDATES = 0

EVENT_TYPE_PLAN_UPDATED = "plan_updated"


class WattwerkPlanEvent(WattwerkPlanEntity, EventEntity):
    """Fires ``plan_updated`` with the id and validity of each new plan."""

    _attr_translation_key = "plan_updates"
    _attr_event_types = [EVENT_TYPE_PLAN_UPDATED]

    def __init__(self, entry: WattwerkConfigEntry) -> None:
        """Create the entity.

        Args:
            entry: The config entry.
        """
        super().__init__(entry, SYSTEM, None, "plan_updates")
        plan = self.coordinator.data.plan if self.coordinator.data else None
        self._plan_id = plan.get("id") if plan else None

    @callback
    def _handle_coordinator_update(self) -> None:
        """Trigger the event when the plan id changed."""
        data = self.coordinator.data
        plan = data.plan if data else None
        plan_id = plan.get("id") if plan else None
        if plan and plan_id != self._plan_id:
            self._plan_id = plan_id
            self._trigger_event(
                EVENT_TYPE_PLAN_UPDATED,
                {
                    "plan_id": plan_id,
                    "generated_at": plan.get("generated_at"),
                    "valid_from": plan.get("valid_from"),
                    "valid_until": plan.get("valid_until"),
                },
            )
        super()._handle_coordinator_update()


async def async_setup_entry(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    async_add_entities: AddConfigEntryEntitiesCallback,
) -> None:
    """Set up the event entity.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        async_add_entities: Callback of the platform.
    """
    async_add_entities([WattwerkPlanEvent(entry)])
