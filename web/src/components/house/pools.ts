/** Standing water along the drive and entry walks, shared by both house views. */
import { snowCover, type Layout } from "./layout";

interface Pool {
  x: number;
  z: number;
  y: number;
  start: number;
  extent: number;
  bank: [number, number][];
}

export function pools(plan: Layout): Pool[] {
  const { weather, entries, stalls, shape } = plan;
  if (weather.icy || snowCover(weather) > 0) return [];
  const wet = Math.max(weather.wet ?? 0, weather.intensity * 0.77);
  if (wet <= 0.08) return [];
  const patches: Pool[] = [];
  // Shrink in place as water evaporates. Gravel drains faster than paving.
  function pool(x: number, z: number, rx: number, rz: number, walk = false) {
    const y = walk ? 0.069 : 0.079;
    const size = Math.sqrt((wet - 0.08) / 0.92) * (shape === "cabin" && !walk ? 0.69 : 1);
    const start = (0.28 + 0.618 * patches.length) % 1;
    const bank: Pool["bank"] = [];
    for (let i = 0; i < 64; i++) {
      const t = (i / 64) * Math.PI * 2;
      const radius =
        size *
        (0.8 +
          0.14 * Math.sin(2 * t + start * 19) +
          0.095 * Math.sin(3 * t + start * 6) +
          0.07 * Math.cos(7 * t + start * 23) +
          0.038 * Math.sin(17 * t + start * 8));
      bank.push([x + radius * rx * Math.cos(t), z + radius * rz * Math.sin(t)]);
    }
    patches.push({ x, y, z, bank, start, extent: 0.5 * Math.min(rx, rz) * size });
  }
  const x = stalls[0];
  pool(x - 0.16, 8.99, 1.18, 0.55);
  pool(x + 0.98, 8.52, 0.38, 0.22);
  pool(x - 0.47, 2.71, 0.74, 0.32);
  if (plan.double) {
    pool(stalls[1] + 0.26, 8.86, 0.82, 0.76);
    pool(stalls[1] - 0.76, 9.16, 0.38, 0.18);
    pool(stalls[1] - 0.09, 2.76, 1.16, 0.25);
  }
  for (const x of entries) {
    const radius = Math.min(0.69, plan.walkWidth * 0.4);
    pool(x, 6.43 + Math.sin(x) * 0.36, radius, 0.89, true);
    pool(x + radius * 0.53, 8.73 + Math.cos(x) * 0.2, radius * 0.48, 0.45, true);
  }
  return patches;
}
