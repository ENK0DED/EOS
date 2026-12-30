/** The sentences with which the server judges the size of a run, as messages of this page. */

export interface WorkloadNote {
  /** Key below `devices.run.work`. */
  key: string;
  /** The device the sentence is about. */
  device?: string;
  numbers: Readonly<Record<string, number>>;
  /** A reason that only the server words. */
  detail?: string;
}

const patterns: readonly (readonly [key: string, pattern: RegExp])[] = [
  ["slots", /^Planning (?<control>\d+) control slots and (?<tail>\d+) tail slots may be slow\./],
  ["forecast", /^Each live forecast needs (?<count>\d+) slots\./],
  ["cycles", /^Home appliances require (?<count>\d+) cycle-slot combinations\./],
  ["omitted", /^Heat source (?<device>.+?) will be omitted\. (?<detail>.+)$/s],
  [
    "horizon",
    /^prediction\.hours=(?<hours>[\d.]+) must be at least optimization\.horizon_hours=(?<horizon>[\d.]+) for/,
  ],
  [
    "count",
    /^devices\.home_appliances\.(?<device>.+) has (?<count>-?[\d.]+) effective cycles\. Set/,
  ],
  [
    "work",
    /^devices\.home_appliances\.(?<device>.+) requires (?<cycles>\d+) effective cycles × (?<slots>\d+) control slots = /,
  ],
];

/** What a sentence of the server means, null when this page has no words for it. */
export function workloadNote(sentence: string): WorkloadNote | null {
  for (const [key, pattern] of patterns) {
    const groups = pattern.exec(sentence)?.groups;
    if (!groups) continue;
    const { device, detail, ...numbers } = groups;
    return {
      key,
      ...(device && { device }),
      ...(detail && { detail }),
      numbers: Object.fromEntries(
        Object.entries(numbers).map(([name, value]) => [name, Number(value)]),
      ),
    };
  }
  return null;
}
