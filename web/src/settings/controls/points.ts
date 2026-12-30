/** Tables of points, such as an efficiency curve or the data sheet of a heat pump. */
import { kindOf, resolve, type Path, type SchemaNode } from "../schema";

export type Point = Readonly<Record<string, unknown>> | readonly unknown[];

/** The number columns of a table: the numbers every point needs. */
export function columnsOf(node: SchemaNode): string[] {
  const item = resolve(resolve(node).items ?? {});
  if (item.tuple) return item.tuple.map((_, index) => String(index));
  return Object.entries(item.props ?? {})
    .filter(([key, child]) => kindOf(child) === "number" && item.required?.includes(key))
    .map(([key]) => key);
}
export const cell = (point: Point, column: string): unknown =>
  (point as Readonly<Record<string, unknown>> | null)?.[column];
export const numberIn = (point: Point, column: string): number | null => {
  const value = cell(point, column);
  return typeof value === "number" ? value : null;
};
export function withCell(point: Point, column: string, value: unknown): Point {
  if (!Array.isArray(point)) return { ...point, [column]: value };
  const copy = [...(point as readonly unknown[])];
  copy[Number(column)] = value;
  return copy;
}

/** A new, empty line. Texts that the backend needs get a start. */
export function newPoint(node: SchemaNode, points: readonly Point[], source: string): Point {
  const item = resolve(resolve(node).items ?? {});
  if (item.tuple) return item.tuple.map(() => null);
  const taken = new Set(points.map((point) => cell(point, "point_id")));
  let number = points.length + 1;
  while (taken.has(String(number))) number++;
  return Object.fromEntries(
    (item.required ?? []).map((key) => [
      key,
      key === "point_id" ? String(number) : key === "source" ? source : null,
    ]),
  );
}

/** Points in the order of their columns, those that are not complete last. */
export function sorted(points: readonly Point[], columns: readonly string[]): readonly Point[] {
  // The value is what the other columns lead to. Two temperatures sort by the water first.
  const keys = columns.length > 2 ? [columns[1]!, columns[0]!] : [columns[0]!];
  const next = points.toSorted((a, b) => {
    for (const key of keys) {
      const difference = (numberIn(a, key) ?? Infinity) - (numberIn(b, key) ?? Infinity);
      if (difference && !Number.isNaN(difference)) return difference;
    }
    return 0;
  });
  return next.every((point, index) => point === points[index]) ? points : next;
}

export type PointProblem =
  | "twoPoints"
  | "incomplete"
  | "share"
  | "efficiency"
  | "charge"
  | "price"
  | "double"
  | "rising"
  | "positive";

/** What the backend would refuse about the table. */
export function pointProblem(
  path: Path,
  points: readonly Point[],
  columns: readonly string[],
): PointProblem | null {
  if (points.length === 0) return null;
  if (points.some((point) => columns.some((column) => numberIn(point, column) === null)))
    return "incomplete";
  const list = (column: string) => points.map((point) => numberIn(point, column)!);
  const keys = points.map((point) =>
    columns
      .slice(0, columns.length > 2 ? columns.length - 1 : 1)
      .map((column) => numberIn(point, column))
      .join("/"),
  );
  // Exact points may repeat their temperatures with another heat output.
  const repeated = new Set(keys).size < keys.length;
  switch (path.at(-1)) {
    case "dc_to_ac_efficiency_curve":
      if (list("0").some((value) => value < 0 || value > 1)) return "share";
      if (list("1").some((value) => value <= 0 || value > 1)) return "efficiency";
      if (repeated) return "double";
      return points.length < 2 ? "twoPoints" : null;
    case "soc_value_steps":
      if (list("0").some((value) => value <= 0 || value > 100)) return "charge";
      if (list("1").some((value) => value < 0)) return "price";
      if (repeated) return "double";
      return list("1").some((value, index, all) => index > 0 && value > all[index - 1]!)
        ? "rising"
        : null;
    default:
      // A heat output of zero is possible, a COP or a power draw of zero is not.
      if (
        columns
          .slice(2)
          .some((column) =>
            list(column).some((value) =>
              /thermal_m(ax|in)_points/.test(path.at(-1)!) ? value < 0 : value <= 0,
            ),
          )
      )
        return "positive";
      return repeated ? "double" : null;
  }
}

export interface Line {
  /** The delivery temperature the line is for. */
  group: number | null;
  points: { x: number; y: number }[];
}
/** The points as lines over the first column, one for each value of the second of three. */
export function linesOf(points: readonly Point[], columns: readonly string[]): Line[] {
  const three = columns.length > 2;
  const [x, group, y] = three
    ? [columns[0]!, columns[1]!, columns[2]!]
    : [columns[0]!, "", columns[1]!];
  const lines = new Map<number | null, Line>();
  for (const point of points) {
    const at = numberIn(point, x);
    const height = numberIn(point, y);
    const key = three ? numberIn(point, group) : null;
    if (at === null || height === null || (three && key === null)) continue;
    const line = lines.get(key) ?? { group: key, points: [] };
    line.points.push({ x: at, y: height });
    lines.set(key, line);
  }
  return [...lines.values()]
    .map((line) => ({ ...line, points: line.points.toSorted((a, b) => a.x - b.x) }))
    .toSorted((a, b) => (a.group ?? 0) - (b.group ?? 0));
}
