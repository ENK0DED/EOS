"""Calendar of the energy management plan."""

from __future__ import annotations

from datetime import datetime, timedelta

from homeassistant.components.calendar import CalendarEntity, CalendarEvent
from homeassistant.core import HomeAssistant
from homeassistant.helpers.entity_platform import AddConfigEntryEntitiesCallback
from homeassistant.helpers.translation import async_get_translations
from homeassistant.util import dt as dt_util

from .const import DOMAIN, SYSTEM
from .coordinator import WattwerkConfigEntry
from .entity import WattwerkPlanEntity

PARALLEL_UPDATES = 0


class WattwerkPlanCalendar(WattwerkPlanEntity, CalendarEntity):
    """One event per device and mode of the plan, from its start until the next change."""

    _attr_translation_key = "plan"

    def __init__(self, entry: WattwerkConfigEntry) -> None:
        """Create the calendar.

        Args:
            entry: The config entry.
        """
        super().__init__(entry, SYSTEM, None, "plan_calendar")
        self._mode_names: dict[str, str] = {}

    async def async_added_to_hass(self) -> None:
        """Load the translated names of the modes."""
        await super().async_added_to_hass()
        translations = await async_get_translations(
            self.hass, self.hass.config.language, "entity", {DOMAIN}
        )
        # The names of the modes are the states of the mode sensors.
        for sensor in ("appliance_mode_now", "storage_mode_now"):
            prefix = f"component.{DOMAIN}.entity.sensor.{sensor}.state."
            self._mode_names.update(
                (key[len(prefix) :], value)
                for key, value in translations.items()
                if key.startswith(prefix)
            )

    def _events(self) -> list[CalendarEvent]:
        """Return all events of the plan, in time order."""
        data = self.coordinator.data
        config = self.entry.runtime_data.config.data
        if data is None:
            return []
        events: list[CalendarEvent] = []
        for resource_id, schedule in data.schedules.items():
            name = config.device_name(resource_id) if config else resource_id
            for step in schedule.segments():
                end = step.end or step.start + timedelta(hours=1)
                mode = self._mode_names.get(step.mode.lower(), step.mode.replace("_", " ").lower())
                description = None
                if step.factor is not None and step.factor != 1.0:
                    description = f"{round(step.factor * 100)} %"
                events.append(
                    CalendarEvent(
                        start=step.start,
                        end=end,
                        summary=f"{name}: {mode}",
                        description=description,
                        uid=f"{resource_id}@{step.start.isoformat()}",
                    )
                )
        events.sort(key=lambda event: (event.start_datetime_local, event.summary))
        return events

    @property
    def event(self) -> CalendarEvent | None:
        """The current or next event."""
        now = dt_util.utcnow()
        upcoming = [event for event in self._events() if event.end_datetime_local > now]
        return upcoming[0] if upcoming else None

    async def async_get_events(
        self, hass: HomeAssistant, start_date: datetime, end_date: datetime
    ) -> list[CalendarEvent]:
        """Return the events between two moments.

        Args:
            hass: Home Assistant.
            start_date: Begin of the range.
            end_date: End of the range.
        """
        return [
            event
            for event in self._events()
            if event.end_datetime_local > start_date and event.start_datetime_local < end_date
        ]


async def async_setup_entry(
    hass: HomeAssistant,
    entry: WattwerkConfigEntry,
    async_add_entities: AddConfigEntryEntitiesCallback,
) -> None:
    """Set up the calendar.

    Args:
        hass: Home Assistant.
        entry: The config entry.
        async_add_entities: Callback of the platform.
    """
    async_add_entities([WattwerkPlanCalendar(entry)])
