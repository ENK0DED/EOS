/** Name what the pickers choose: sensors, measured values, devices and rooms. */
import { inject } from "vue";
import { useI18n } from "vue-i18n";
import { catalog, entryAt, useCatalog } from "../catalog";
import { settingsKey } from "../context";
import { getAt } from "../draft";
import { entityNamed } from "../entities";
import { useNames } from "../entries";
import {
  channelsPath,
  deviceValues,
  entityOf,
  linkOf,
  linksPath,
  listAt,
  meterEntities,
  meterKeys,
  meterOf,
  slotAt,
  usesOf,
} from "../measurements";
import { nodeAt, type Path } from "../schema";
import { useSideName } from "../summaries";
import { unitOf } from "../units";
import { groupOf, membersOf, ownPrefix } from "./members";
import { useReading } from "./reading";

export const isIn = (path: Path, parent: Path): boolean =>
  path.length === parent.length + 1 && parent.every((key, index) => key === path[index]);
const filled = (value: unknown): string | null =>
  typeof value === "string" && value !== "" ? value : null;

export function usePickerWords() {
  const { t, te, locale } = useI18n();
  const { labelOf, text } = useCatalog();
  const reading = useReading();
  const context = inject(settingsKey, null);
  const draft = () => context?.draft.value;

  const { nameOf: entryName, deviceName } = useNames(draft);
  const sideName = useSideName();
  const nameOf = (id: string): string => entityNamed(id)?.name ?? id;
  /** The name of an entity with its present value. */
  function sensor(id: string): string {
    const entity = entityNamed(id);
    if (!entity) return id;
    return t("settings.picker.words.with", { name: entity.name, value: reading.value(entity) });
  }
  const count = (n: number) => t("settings.picker.words.sensors", { n }, n);
  const few = (names: readonly string[]) =>
    names.length > 3 ? count(names.length) : names.join(", ");
  const sensors = (ids: readonly string[]) => few(ids.map(ids.length === 1 ? sensor : nameOf));

  /** Where a setting is: "Home battery: Battery power sensor". */
  function place(path: Path): string {
    const field = labelOf(path);
    const owner = path.findLastIndex((_, index) => {
      const parent = index > 0 ? nodeAt(path.slice(0, index)) : undefined;
      return Boolean(parent?.map ?? parent?.items);
    });
    if (owner < 0 || owner === path.length - 1) return field;
    const entry = path.slice(0, owner + 1);
    const listed = Boolean(nodeAt(path.slice(0, owner))?.items);
    const index = Number(path[owner]);
    const name = !listed
      ? entryName(entry)
      : path[1] === "planes"
        ? sideName(getAt(draft(), entry), index)
        : `${labelOf(entry)} ${index + 1}`;
    return `${name}: ${field}`;
  }

  /** What is measured under a key: "Home battery: Charge level". The key itself if nothing uses it. */
  function measured(key: string): string {
    const value = deviceValues(draft()).find(
      (own) => own.key === key || linkOf(draft(), own.key) === key,
    );
    if (value) return `${deviceName(value.id)}: ${t(`settings.picker.value.${value.ending}`)}`;
    const [use] = usesOf(draft(), key);
    return use ? place(use) : key;
  }
  /** A use of a key as `usesOf` returns it. */
  const usedAt = (use: Path): string => (isIn(use, linksPath) ? measured(use.at(-1)!) : place(use));

  /** The name of a sensor that Wattwerk creates: a result of the plan, or a device. */
  function created(id: string): { label: string; help?: string } {
    const names = catalog["adapter/homeassistant/solution_entity_ids"]?.options ?? {};
    const direct = names[id];
    if (direct) return { label: text(direct.label)!, help: text(direct.help) };
    const rest = id.startsWith(ownPrefix) ? id.slice(ownPrefix.length) : id;
    for (const [pattern, option] of Object.entries(names)) {
      const ending = pattern.split("<device>")[1];
      if (!ending || !rest.endsWith(ending) || rest.length === ending.length) continue;
      const device = deviceName(rest.slice(0, -ending.length));
      return { label: `${device}: ${text(option.label)}`, help: text(option.help) };
    }
    return { label: deviceName(rest) };
  }

  /** What a channel measures: "Power in W". */
  function channel(value: unknown): string | undefined {
    const { quantity, unit } = (value ?? {}) as Record<string, unknown>;
    const option = (field: string, name: unknown) =>
      text(entryAt([...channelsPath, "x", field]).options?.[String(name)]?.label);
    const what = option("quantity", quantity);
    if (!what || unit === "1" || !unit) return what;
    return t("settings.picker.channels.words", { what, unit: String(unit) });
  }

  /** The words for a setting that holds one measurement key. */
  function reader(path: Path, key: string | null): string | undefined {
    const used = key ?? slotAt(draft(), path)?.key;
    if (!used) return undefined;
    const entity = entityOf(draft(), used);
    if (entity) return sensor(entity);
    // The usual name for a program is no answer yet.
    return key ? t("settings.picker.words.program") : undefined;
  }
  function members(path: Path, ids: readonly string[]): string | undefined {
    const group = groupOf(path);
    if (!group || ids.length === 0) return undefined;
    const known = new Map(
      membersOf(draft(), group, entryName).map((member) => [member.id, member.name]),
    );
    return ids
      .map((id) => known.get(id) ?? t("settings.picker.words.missing", { name: id }))
      .join(", ");
  }

  /** The value of a setting with a picker in words, undefined for every other setting. */
  function describe(path: Path, value: unknown): string | undefined {
    const { input } = entryAt(path);
    const list = Array.isArray(value) ? value.filter((item) => typeof item === "string") : [];
    const one = filled(value);
    if (isIn(path, linksPath)) return one ? sensor(one) : t("settings.picker.words.none");
    switch (input) {
      case "sent": {
        if (value === null || value === undefined) return t("settings.picker.sent.all");
        if (list.length === 0) return t("settings.picker.sent.none");
        if (list.length > 3) return t("settings.picker.sent.count", { n: list.length });
        const devices = path.at(-1) === "device_ids";
        return list
          .map((id) => (devices ? deviceName(id) : created(ownPrefix + id).label))
          .join(", ");
      }
      case "entity":
        return one ? sensor(one) : undefined;
      case "meters": {
        const meter = meterOf(path);
        if (!meter) return undefined;
        const ids = listAt(draft(), meterEntities(meter));
        const keys = listAt(draft(), meterKeys(meter)).filter((key) => !ids.includes(key));
        return ids.length + keys.length ? sensors([...ids, ...keys]) : undefined;
      }
      case "meterkeys":
        return list.length ? sensors(list) : undefined;
      case "sensors": {
        const n = Object.keys((value as object | null) ?? {}).length;
        return n ? count(n) : undefined;
      }
      case "own":
        return list.length ? few(list.map((id) => created(id).label)) : undefined;
      case "measurement":
        return reader(path, one);
      case "device":
      case "zone":
        return members(path, one ? [one] : list);
      default:
        return undefined;
    }
  }

  /** What a device is, with its size where it has one: "Battery, 8 kWh". */
  function kind(group: string, member: unknown): string {
    const name = te(`settings.picker.kind.${group}`) ? t(`settings.picker.kind.${group}`) : group;
    const size =
      getAt(member, ["profile_adjustment", "nominal_capacity_wh"]) ??
      getAt(member, ["effective_nominal_capacity_wh"]);
    if (typeof size !== "number") return name;
    const { factor, unit } = unitOf({ input: "energy" }, {}, size, "");
    const shown = (size * factor).toLocaleString(locale.value, { maximumFractionDigits: 1 });
    return `${name}, ${shown} ${unit}`;
  }

  return { describe, entryName, nameOf, place, measured, usedAt, created, channel, kind };
}
