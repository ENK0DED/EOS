/** The sentences with which the server judges the size of a run, as messages of this page. */

export interface WorkloadNote {
  /** Key below `devices.run.work`. */
  key: string;
  /** The device the sentence is about. */
  device?: string;
  numbers: Readonly<Record<string, number>>;
  /** What only the server says: a reason, or a sentence with more than this page knows. */
  detail?: string;
}

/** What the page has words for, and the advice after it that these words contain as well. */
const patterns: readonly (readonly [key: string, pattern: RegExp, advice?: RegExp])[] = [
  [
    "slots",
    /^Planning (?<control>\d+) control slots and (?<tail>\d+) tail slots may be slow\./,
    /^ Shorten optimization\.horizon_hours or optimization\.tail_horizon_hours\.$/,
  ],
  [
    "forecast",
    /^Each live forecast needs (?<count>\d+) slots\./,
    /^ Reduce prediction\.hours to limit memory use\.$/,
  ],
  [
    "cycles",
    /^Home appliances require (?<count>\d+) cycle-slot combinations\./,
    /^ Reduce num_cycles or shorten optimization\.horizon_hours to speed up scheduling\.$/,
  ],
  ["omitted", /^Heat source (?<device>.+?) will be omitted\. (?<detail>.+)$/s],
  [
    "horizon",
    /^prediction\.hours=(?<hours>[\d.]+) must be at least optimization\.horizon_hours=(?<horizon>[\d.]+) for/,
    /^ live forecasts\.$/,
  ],
  [
    "count",
    /^devices\.home_appliances\.(?<device>.+) has (?<count>-?[\d.]+) effective cycles\./,
    /^ Set num_cycles or cycle_time_windows to give 1 to 4096 cycles\.$/,
  ],
  [
    "work",
    /^devices\.home_appliances\.(?<device>.+) requires (?<cycles>\d+) effective cycles × (?<slots>\d+) control slots = /,
    /^\d+ cycle-slot combinations\. The maximum per appliance is 1000000\. Reduce num_cycles, cycle_time_windows or optimization\.horizon_hours\.$/,
  ],
];

/** What a sentence of the server means, null when this page has no words for it. */
export function workloadNote(sentence: string): WorkloadNote | null {
  for (const [key, pattern, advice] of patterns) {
    const match = pattern.exec(sentence);
    if (!match?.groups) continue;
    const { device, detail: reason, ...numbers } = match.groups;
    // The words of this page do not cover advice that is new, so the sentence stays readable.
    const covered = !advice || advice.test(sentence.slice(match[0].length));
    const detail = covered ? reason : sentence;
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
