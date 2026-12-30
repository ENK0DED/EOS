/** The entities of Home Assistant, once they are known, for the words of closed rows. */
import { shallowRef } from "vue";
import type { HomeAssistantEntity } from "@/api";

const known = shallowRef<ReadonlyMap<string, HomeAssistantEntity>>(new Map());

export const entityNamed = (id: string): HomeAssistantEntity | undefined => known.value.get(id);
export function rememberEntities(entities: readonly HomeAssistantEntity[]) {
  known.value = new Map(entities.map((entity) => [entity.entity_id, entity]));
}
