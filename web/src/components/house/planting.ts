/** Tree positions, species and seasonal foliage shared by the SVG and WebGPU gardens. */
import type { Layout } from "./layout";

// A pine keeps its needles on spreading boughs, while fir and spruce grow in tiers.
export const speciesTraits = {
  birch: {
    form: "weeping",
    bark: 0xeadfc8,
    hue: 0.216,
    autumn: 0.113,
    lightness: 0.18,
    spread: 0.39,
    depth: 0.118,
  },
  maple: {
    form: "rounded",
    bark: 0x664234,
    hue: 0.249,
    autumn: 0.014,
    lightness: 0.113,
    spread: 0.49,
    depth: 0.118,
  },
  oak: {
    form: "spreading",
    bark: 0x553f2d,
    hue: 0.279,
    autumn: 0.073,
    lightness: 0.083,
    spread: 0.49,
    depth: 0.118,
  },
  cherry: {
    form: "vase",
    bark: 0x743c32,
    hue: 0.237,
    autumn: 0.04,
    lightness: 0.113,
    spread: 0.49,
    depth: 0.103,
  },
  pine: {
    form: "flat",
    bark: 0x975734,
    hue: 0.294,
    autumn: null,
    lightness: 0.068,
    spread: 0.54,
    depth: 0.058,
  },
  spruce: { form: "tiered", bark: 0x594531, hue: 0.39, autumn: null, lightness: 0.029 },
  fir: { form: "tiered", bark: 0x544237, hue: 0.442, autumn: null, lightness: 0.067 },
} as const;
type Species = keyof typeof speciesTraits;
type Site = [species: Species, x: number, z: number, height: number, spread: number];

// Stagger the tall trees along the rear and left edges of the plot. Even with
// two parking bays, the right border leaves the service path and heat pump clear.
const plots: Record<Layout["shape"], Site[]> = {
  house: [
    ["oak", -8.42, -4.98, 7.24, 1.96],
    ["birch", -9, 0.86, 7.08, 1.21],
    ["cherry", -8.31, 5.57, 5.26, 1.84],
    ["maple", -1.08, -8.16, 6.66, 1.55],
    ["birch", 5.34, -8.19, 7.34, 1.41],
    ["maple", 8.53, -7.33, 5.62, 1.61],
  ],
  row: [
    ["birch", -8.81, -4.83, 7.4, 1.38],
    ["maple", -8.42, 0.96, 6.83, 1.63],
    ["cherry", -8.7, 6.36, 4.52, 1.42],
    ["birch", 0.21, -7.71, 6.7, 1.36],
    ["cherry", 4.94, -7.58, 5.92, 1.79],
    ["birch", 8.56, -7.66, 7.16, 1.32],
  ],
  bungalow: [
    ["pine", -8.74, -5.74, 6.71, 1.64],
    ["birch", -8.61, 0.49, 5.97, 1.42],
    ["cherry", -8.21, 4.69, 4.6, 1.8],
    ["maple", -8.34, 8.04, 3.04, 1.21],
    ["pine", -2.01, -7.79, 6.1, 1.66],
    ["oak", 4.26, -7.61, 6.34, 1.93],
    ["cherry", 8.57, -7.03, 4.86, 1.64],
  ],
  villa: [
    ["pine", -8.6, -4.75, 7.58, 1.86],
    ["birch", -9.05, 0.81, 7.18, 1.25],
    ["maple", -8.29, 5.93, 5.98, 1.78],
    ["birch", 0.58, -7.77, 7.7, 1.4],
    ["pine", 4.44, -7.88, 7.91, 1.74],
    ["cherry", 8.55, -7.14, 5.36, 1.69],
  ],
  apartment: [
    ["birch", -8.71, -5.82, 8.82, 1.56],
    ["birch", -8.94, -1.31, 7.4, 1.34],
    ["oak", -8.36, 4.53, 7.94, 1.96],
    ["cherry", -8.62, 8.12, 4.22, 1.43],
    ["maple", 1.47, -7.84, 7.86, 1.76],
    ["oak", 5.16, -7.85, 7.88, 1.86],
    ["birch", 8.82, -7.14, 8.81, 1.42],
  ],
  cabin: [
    ["oak", -8.22, -7.2, 4.26, 1.66],
    ["spruce", -8.9, -3.69, 8.23, 1.53],
    ["birch", -8.23, -0.5, 6.99, 1.28],
    ["fir", -9, 2.12, 8.06, 1.44],
    ["pine", -8.51, 5.21, 6.42, 1.69],
    ["spruce", -9.14, 8.09, 4.27, 1.04],
    ["cherry", -6.9, 7.57, 3.52, 1.13],
    ["fir", -4.81, -7.87, 7.02, 1.56],
    ["maple", -1.4, -8.32, 6.33, 1.38],
    ["spruce", 1.52, -8.17, 7.78, 1.34],
    ["pine", 4.75, -7.87, 8.31, 1.69],
    ["fir", 8.45, -8.27, 7.21, 1.44],
    ["birch", 8.97, -6.15, 5.92, 1.02],
  ],
  castle: [
    ["fir", -8.51, -6.37, 8.68, 1.66],
    ["oak", -8.51, -1.19, 6.89, 1.93],
    ["spruce", -8.9, 3.67, 7.82, 1.46],
    ["cherry", -8.11, 7.5, 4.78, 1.62],
    ["pine", 0.83, -8.24, 7.42, 1.37],
    ["fir", 4.7, -7.83, 8.03, 1.66],
    ["oak", 8.46, -7.4, 6.91, 1.86],
  ],
};

export function planting({ shape, season }: Layout) {
  return plots[shape].map(([species, x, z, height, spread]) => {
    const traits = speciesTraits[species];
    const evergreen = traits.autumn === null;
    const blossom = season === "spring" && species === "cherry";
    const hue =
      season === "autumn" && !evergreen
        ? traits.autumn
        : shape === "villa" && species === "maple"
          ? 0.982
          : traits.hue;
    return { species, traits, x, z, height, spread, hue, blossom, evergreen };
  });
}

export type Tree = ReturnType<typeof planting>[number];

export function turfColor({ shape, season }: Layout) {
  const [r, g, b] = {
    spring: [114, 163, 71],
    summer: [106, 151, 68],
    autumn: [150, 143, 72],
    winter: [134, 143, 109],
  }[season];
  return shape === "cabin" ? [r - 16, g - 38, b - 7] : [r, g, b];
}

/** Accumulations at kerbs and leeward garden edges, away from wheel tracks. */
export function leafDrifts(plan: Layout) {
  const { entries, left, right, walkWidth, driveX } = plan;
  const patches: [x: number, z: number, radiusX: number, radiusZ: number, y: number][] = [
    [left + 0.39, 3.91, 0.22, 1.32, 0.075],
    [left + 0.54, 8.74, 0.4, 1.02, 0.075],
    [driveX + 0.51, 9.16, 1.31, 0.59, 0.075],
    [right - 0.34, 7.22, 0.2, 1.36, 0.075],
    [right - 0.46, 2.92, 0.32, 0.79, 0.075],
    [right + 0.49, 5.36, 0.32, 2.44, 0],
    [right + 0.83, 9.53, 0.57, 0.3, 0],
    [-8.52, 8.83, 1.72, 0.95, 0],
    [-7.87, 5.35, 1.35, 1.38, 0],
    [-8.83, -0.51, 1.57, 3.01, 0],
    [3.77, -8.92, 4.77, 0.81, 0],
  ];
  for (const x of entries) {
    patches.push([x - walkWidth / 2 + 0.24, 8.17, 0.15, 1.48, 0.065]);
    patches.push([x + walkWidth / 2 - 0.24, 5.61, 0.15, 0.89, 0.065]);
  }
  return patches;
}

/** Patches of perennial flowers on the sunny side of paths and hedges. */
export function flowerBeds({ shape, entries, walkWidth, left, right }: Layout) {
  const patches: { x: number; z: number; accent: boolean }[] = [];
  const edge = entries[0] - walkWidth / 2;
  for (let i = 0; i < 9; i++) {
    patches.push({
      x: right + 0.56 + 0.12 * Math.sin(i * 1.72),
      z: 2.22 + 0.87 * i,
      accent: i % 3 === 0,
    });
  }
  for (let i = 0; i < 8; i++) {
    // Leave the apartment's bench and the pair of entry lights clear.
    if (i === 6 || (shape === "apartment" && i > 0 && i < 5)) continue;
    patches.push({
      x: edge - (shape === "castle" ? 1.02 : 0.73),
      z: 4.97 + i * 0.58,
      accent: i % 2 === 1,
    });
  }
  for (let i = 0; i < 4; i++) {
    patches.push({ x: -9.76 + 0.22 * Math.cos(i * 3.2), z: 4.56 + 1.54 * i, accent: i % 2 === 0 });
  }
  if (shape === "row") {
    for (const x of entries)
      for (let i = 0; i < 4; i++)
        patches.push({ x: x + 1.04, z: 5.18 + i * 1.31, accent: i % 2 === 0 });
  } else if (shape !== "castle") {
    const center = (entries[0] + walkWidth / 2 + left) / 2;
    for (let i = 0; i < 7; i++) {
      patches.push({
        x: center + (i - 3) * 0.47,
        z: 9.33 + 0.13 * Math.sin(i * 2.15),
        accent: i % 3 === 0,
      });
    }
  }
  return patches;
}
