/** Names of the rooms on the pages outside the settings, the same as there. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { distinctNames, nameFromId } from "@/domain/names";
import { at, record, text } from "@/domain/wire";
import { useHome } from "@/state";
import { thermalZones } from "./model";

export function useRoomNames() {
  return useZoneNames("room", thermalZones);
}

/** Names of the areas in which presence is measured. */
export function useAreaNames() {
  return useZoneNames("area", (config) =>
    Object.keys(record(at(config, "presence", "zones")) ?? {}),
  );
}

function useZoneNames(kind: "room" | "area", idsOf: (config: unknown) => readonly string[]) {
  const { config, model } = useHome();
  const { t } = useI18n();
  const nameOf = (id: string): string => {
    // The stored name belongs to the device when a room has the same id.
    const taken = model.value.devices.some((device) => device.id === id);
    const names = record(at(config.value, "eosdash", "plan", "device_alias"));
    return (!taken && text(names?.[id])) || nameFromId(id, t(`settings.source.kinds.${kind}.one`));
  };
  const names = computed(() => distinctNames(idsOf(config.value), nameOf));
  return (id: string): string => names.value.get(id) ?? nameOf(id);
}
