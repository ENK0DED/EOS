/** The entities of Home Assistant by name, once they are known. */
import { shallowRef } from "vue";

const names = shallowRef<ReadonlyMap<string, string>>(new Map());

/** The name Home Assistant shows for an entity. */
export const entityName = (id: string): string | undefined => names.value.get(id);
export function rememberNames(entities: readonly { entity_id: string; name: string }[]) {
  names.value = new Map(entities.map(({ entity_id, name }) => [entity_id, name]));
}
