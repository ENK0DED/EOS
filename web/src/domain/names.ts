/** Readable names of devices, rooms and areas that have none of their own. */

/** Usual short ids, which say less than the kind and a number. */
const short =
  /^(?:bat|battery|batterie|speicher|ev|car|auto|inv|inverter|wr|heat_?pump|waermepumpe|hp|wp)[_-]?(\d*)$/i;
/** A readable name from an id: `bat1` is the first battery, `guest_room` is “Guest room”. */
export function nameFromId(id: string, general: string): string {
  const known = short.exec(id);
  if (known) return [general, known[1]].filter(Boolean).join(" ");
  const words = id.replace(/[_-]+/g, " ").trim();
  return words ? words.charAt(0).toUpperCase() + words.slice(1) : id;
}

/** The name of each id. Those that share a name, as `bat1` and `battery_1`, also have their id. */
export function distinctNames(
  ids: readonly string[],
  nameOf: (id: string) => string,
): ReadonlyMap<string, string> {
  // The page shows several spaces as one.
  const names = ids.map((id) => nameOf(id).trim().replace(/\s+/g, " "));
  // A name with an id can be the own name of another entry, which then needs its id too.
  for (let open = true; open;) {
    const shared = new Set(names.filter((name, index) => names.indexOf(name) !== index));
    open = false;
    for (const [index, id] of ids.entries()) {
      const name = names[index]!;
      if (!shared.has(name) || name === id || name.endsWith(` (${id})`)) continue;
      names[index] = `${name} (${id})`;
      open = true;
    }
  }
  return new Map(ids.map((id, index) => [id, names[index]!]));
}
