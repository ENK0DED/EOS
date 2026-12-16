/** Shared vehicle surfaces, with the nose along +Z and transverse axles along X. */
import type { Car } from "@/domain/appearance";
import type { Layout } from "./layout";
import type { Point } from "./parts";

export type PatchPoint = (u: number, v: number) => Point;
export const mix = (from: number, to: number, t: number) => from + (to - from) * t;
const ridge = (x: number) => Math.max(0, 1 - x * x);

export const parkingHeight = 0.077;
export const chargerMount = { centerY: 1.52, z: 2.15, width: 0.49, height: 0.72, depth: 0.26 };

/** Keep the socket car-local for bodywork and both cable endpoints in plot space. */
export function chargePort(plan: Layout, index: number) {
  const car = plan.cars[index];
  const p = profile(car.body);
  const { state } = car;
  const sign = index === 0 ? -1 : 1;
  // The socket and cable meet on the curved outer panel.
  const [station, height] = vehicles[car.body].socket;
  const [x, y, z] = p.sideAt(sign, station, height, 0.01);
  const plugged = state !== "parked";
  const stand = index === 0 ? plan.left + 0.17 : plan.right - 0.17;
  const outlet: Point = [stand, plugged ? 1.23 : 1.22, chargerMount.z + chargerMount.depth / 2];
  const socket: Point = [plan.stalls[index] + x, parkingHeight + y, plan.carZ + z];
  return {
    state,
    plugged,
    active: state === "charging" || state === "discharging",
    sign,
    outlet,
    socket,
    station,
    y,
  };
}

// Geometry common to several bodies. Keep each departure beside its dimensions
// so a model can change one contour without changing another model's trim.
const commonContours = {
  tailLip: 0,
  broadScallop: false,
  roundedCorners: false,
  uprightEnds: false,
  straightGutters: false,
  seamOnArch: false,
  seamInset: 0,
  spoilerDrop: 0.047,
  spoilerLength: 0.427,
  bonnetStop: 0.996,
  nosePower: 5.2,
  shoulderWidth: () => 0.048,
  scallopDepth: () => 0.054,
  bonnetRib: () => 0.732,
  bonnetRelief: 0.027,
  pillarCurve: 1,
  pillarHook: 0,
  glassWidth: (inset: number) => 1 - 0.093 * inset,
  shoulderRange: [-0.879, 0.831],
  shoulderLine: (z: number) => 0.872 - 0.03 * z,
  shoulderLift: () => 0.003,
  rearRecess: 0.639,
  shoulderRadius: 0.008,
  archRamp: 0.024,
  spokeTwist: 0,
} as const;

const curvedCrease = (height: number) => (t: number) => height - t * 0.112 - t * t * 0.192;

// Longitudinal stations run from -1 at the tail to +1 at the nose. Heights,
// offsets and wheel dimensions are metres. Offset moves the pair of axles
// towards the nose, leaving space for the cargo bay on the estate.
// Bumper insets account for the fascia and licence plate surround. Width
// is the reference dimension for the side surface and mirror offsets. The
// sculpted wings flare beyond it. Tests measure the span over both mirrors.
// Plate mounts pair relative height with the bracket clearance in metres.
// Each wheel facet spans the leading and trailing edges of one spoke,
// in tyre radii. Both renderers repeat the same sector around the hub.
export const vehicles = {
  hatchback: {
    ...commonContours,
    fascia: "id3",
    nosePower: 4.7,
    spoilerLength: 0.522,
    roundedCorners: true,
    scallopDepth: (t: number) => 0.069 - 0.038 * ridge(t / 0.563),
    skirt: {
      meetsSeam: true,
      height: (t: number) => 0.23 + (1.11 - 0.293 * t) * (1 - (2 * t - 1) ** 6),
    },
    hardware: ["darkHatch", "squareLampReturn", "skirtTrim", "spoilerFins"],
    fastback: false,
    mirrorOffset: 0.014,
    bumperInset: 0.0408,
    plate: { front: [0.498, 0.009], rear: [0.337, 0.009] },
    handle: { finish: "alloy", level: 0.863, length: 0.169, lift: 0.012, anchor: "seam" },
    rockerFinish: "trim",

    length: 4.264,
    width: 1.809,
    height: 1.564,
    wheelbase: 2.77,
    socket: [-0.638, 0.971],
    offset: 0.011,
    radius: 0.371,
    sill: 0.175,
    spokes: 5,
    rear: -0.952,
    roofBack: -0.674,
    crest: -0.205,
    roofFront: 0.129,
    front: 0.61,
    rake: 0.119,
    belt: 1.033,
    slope: 0.051,
    haunch: 0.05,
    nose: 0.796,
    tail: 1.036,
    pillarBase: -0.586,
    pillarTop: -0.476,
    post: -0.085,
    hinge: 0.431,
    mirrorStation: 0.307,
    quarter: [0.362, -0.159],
    rearDivider: { base: -0.436, slope: -0.014, lift: 0.012, width: 0.013 },
    rearSeam: -0.586,
    doorInset: 0.239,
    rearSeamCurve: 1.37,
    quarterWidth: 0.019,
    trimHeight: 0.104,
    bonnetEnd: 0.441,
    notch: 0.518,
    frontCurve: 2.19,
    rearCurve: 0.111,
    crease: curvedCrease(0.204),
    roof: "dark",
    spoiler: "roof",
    rails: false,
    cladding: false,
    facets: [
      // The Sanya wheel has five broad black inserts with a narrow
      // machined spoke and a separate crescent of metal at the rim.
      {
        finish: "trim",
        edges: [
          [-0.024, 0.107, 0.102, 0.034],
          [-0.077, 0.432, 0.418, 0.177],
          [-0.103, 0.663, 0.617, 0.269],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [0.055, 0.675, 0.143, 0.515],
          [0.228, 0.641, 0.286, 0.442],
          [0.409, 0.542, 0.464, 0.354],
          [0.537, 0.42, 0.567, 0.302],
          [0.611, 0.304, 0.619, 0.277],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [-0.031, 0.173, 0.018, 0.177],
          [-0.072, 0.403, 0.011, 0.432],
          [-0.083, 0.573, 0.088, 0.56],
        ],
      },
    ],
  },
  sedan: {
    ...commonContours,
    fascia: "ioniq6",
    tailLip: 0.012,
    scallopDepth: () => 0.046,
    bonnetRelief: 0.017,
    pillarCurve: 1.41,
    glassWidth: (inset: number) => 0.931 - 0.198 * inset ** 1.546,
    rearRecess: 0.216,
    shoulderLine: (z: number) => 0.952 - 0.111 * z ** 2,
    shoulderRadius: 0.004,
    skirt: { meetsSeam: false, height: (t: number) => 0.61 + 0.83 * (1 - t) ** 5 + 0.11 * t ** 7 },
    hardware: ["machinedRim", "sillInsert", "aerial", "roundPort"],
    fastback: true,
    mirrorOffset: 0.0155,
    bumperInset: 0.037,
    plate: { front: [0.458, 0.022], rear: [0.216, 0.022] },
    handle: { finish: "flush", level: 0.835, length: 0.169, lift: 0.006, anchor: "seam" },
    rockerFinish: "alloy",

    length: 4.855,
    width: 1.88,
    height: 1.495,
    wheelbase: 2.95,
    socket: [-0.568, 0.878],
    offset: 0.1025,
    radius: 0.352,
    sill: 0.151,
    spokes: 5,
    rear: -0.886,
    roofBack: -0.459,
    crest: -0.094,
    roofFront: 0.178,
    front: 0.491,
    rake: 0.157,
    belt: 1.061,
    slope: 0.004,
    haunch: -0.079,
    nose: 0.734,
    tail: 0.938,
    pillarBase: -0.673,
    pillarTop: -0.487,
    post: -0.043,
    hinge: 0.453,
    mirrorStation: 0.43,
    quarter: [-0.489, 0.094],
    rearSeam: -0.492,
    doorInset: 0.103,
    rearSeamCurve: 2.4,
    quarterWidth: 0.012,
    trimHeight: 0.12,
    bonnetEnd: 0.462,
    notch: 0.44,
    frontCurve: 2.01,
    rearCurve: 1.71,
    crease: (t: number) => 0.334 - 0.087 * t - 0.358 * t * t,
    roof: "paint",
    spoiler: "wing",
    rails: false,
    cladding: false,
    // Five split spokes. A narrow bright V outlines each dark pocket and
    // forks again at the machined edge of the aerodynamic wheel.
    facets: [
      {
        finish: "trim",
        edges: [
          [-0.126, 0.09, -0.025, 0.088],
          [-0.315, 0.467, -0.025, 0.464],
          [-0.391, 0.62, 0.354, 0.627],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [-0.118, 0.106, -0.058, 0.11],
          [-0.402, 0.618, -0.37, 0.637],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [-0.116, 0.111, -0.051, 0.108],
          [-0.086, 0.497, -0.038, 0.515],
          [-0.242, 0.699, -0.192, 0.711],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [-0.069, 0.535, -0.029, 0.51],
          [0.162, 0.721, 0.197, 0.711],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [-0.058, 0.482, -0.046, 0.439],
          [0.117, 0.562, 0.352, 0.594],
          [0.222, 0.705, 0.402, 0.622],
        ],
      },
    ],
  },
  estate: {
    ...commonContours,
    fascia: "i5",
    shoulderWidth: () => 0.054,
    uprightEnds: true,
    straightGutters: true,
    shoulderRange: [-0.895, 0.845],
    bonnetRib: (t: number) => 0.174 + 0.263 * (1 - t),
    pillarCurve: 1.75,
    pillarHook: 0.059,
    seamInset: 0.012,
    spoilerDrop: 0.064,
    hardware: ["darkRim", "calipers", "bumperSeam", "blade", "fin"],
    fastback: false,
    mirrorOffset: 0.0115,
    bumperInset: 0.046,
    plate: { front: [0.342, 0.027], rear: [0.601, 0.014] },
    handle: {
      finish: "recessed",
      level: 0.836,
      length: 0.217,
      lift: 0.009,
      anchor: "post",
      recess: 0.063,
    },
    rockerFinish: "trim",

    length: 5.06,
    width: 1.9,
    height: 1.515,
    wheelbase: 2.995,
    socket: [-0.575, 0.955],
    offset: 0.0875,
    radius: 0.366,
    sill: 0.146,
    spokes: 5,
    rear: -0.955,
    roofBack: -0.742,
    crest: -0.266,
    roofFront: 0.096,
    front: 0.38,
    rake: 0.154,
    belt: 1.07,
    slope: 0.106,
    haunch: 0.012,
    nose: 0.846,
    tail: 1.082,
    pillarBase: -0.718,
    pillarTop: -0.549,
    post: -0.11,
    hinge: 0.354,
    mirrorStation: 0.247,
    quarter: [-0.523, 0.068],
    rearDivider: { base: -0.388, slope: -0.013, lift: 0.013, width: 0.014 },
    rearSeam: -0.523,
    doorInset: 0.188,
    rearSeamCurve: 1.17,
    quarterWidth: 0.011,
    trimHeight: 0.139,
    bonnetEnd: 0.23,
    notch: 0.78,
    frontCurve: 3.26,
    rearCurve: 0.131,
    crease: (t: number) => 0.319 - t * 0.146,
    roof: "paint",
    spoiler: "roof",
    rails: true,
    cladding: false,
    // Five pairs of dark spokes frame open trapezoids. Both polished
    // edges follow the bends of each spoke from hub to rim.
    facets: [
      {
        finish: "trim",
        edges: [
          [-0.096, 0.109, 0.002, 0.089],
          [-0.183, 0.286, 0.002, 0.255],
          [-0.206, 0.389, -0.082, 0.387],
          [-0.294, 0.618, -0.141, 0.672],
        ],
      },
      {
        finish: "trim",
        edges: [
          [-0.002, 0.089, 0.096, 0.109],
          [-0.002, 0.255, 0.183, 0.286],
          [0.082, 0.387, 0.206, 0.389],
          [0.141, 0.672, 0.294, 0.618],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [-0.105, 0.115, -0.077, 0.123],
          [-0.188, 0.282, -0.149, 0.289],
          [-0.215, 0.382, -0.181, 0.399],
          [-0.301, 0.61, -0.268, 0.63],
          [-0.27, 0.634, -0.141, 0.676],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [-0.055, 0.287, -0.017, 0.303],
          [-0.084, 0.376, -0.055, 0.38],
          [-0.145, 0.671, -0.113, 0.675],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [0.077, 0.123, 0.105, 0.115],
          [0.149, 0.289, 0.188, 0.282],
          [0.181, 0.399, 0.215, 0.382],
          [0.268, 0.63, 0.301, 0.61],
          [0.141, 0.676, 0.27, 0.634],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [0.017, 0.303, 0.055, 0.287],
          [0.055, 0.38, 0.084, 0.376],
          [0.113, 0.675, 0.145, 0.671],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [-0.048, 0.289, 0.048, 0.289],
          [-0.047, 0.319, 0.047, 0.319],
        ],
      },
    ],
  },
  suv: {
    ...commonContours,
    fascia: "modelY",
    tailLip: 0.048,
    broadScallop: true,
    shoulderWidth: (t: number) => 0.048 - 0.034 * Math.max(0, t) ** 9,
    seamOnArch: true,
    bonnetStop: 1,
    bonnetRib: (t: number) => 0.884 - 0.079 * t,
    bonnetRelief: 0.032,
    pillarCurve: 0.484,
    glassWidth: (inset: number) => 0.927 - 0.202 * inset ** 1.39,
    shoulderRange: [-0.845, 0.883],
    // Fade the shoulder into the sheet metal before the lamp returns.
    shoulderLift: (t: number) => 0.002 - 0.024 * (2 * t - 1) ** 14,
    archRamp: 0,
    spokeTwist: 0.037,
    hardware: ["slimMirrors", "darkRim", "sail", "rearMarker", "repeater"],
    fastback: true,
    mirrorOffset: 0.006,
    bumperInset: 0.0438,
    plate: { front: [0.458, 0.009], rear: [0.189, 0.022] },
    handle: { finish: "black", level: 0.862, length: 0.196, lift: 0.012, anchor: "arch" },
    rockerFinish: "trim",

    length: 4.79,
    width: 1.92,
    height: 1.624,
    wheelbase: 2.89,
    socket: [-0.801, 1.015],
    offset: 0.061,
    radius: 0.398,
    sill: 0.204,
    spokes: 5,
    rear: -0.845,
    roofBack: -0.451,
    crest: -0.154,
    roofFront: 0.165,
    front: 0.484,
    rake: 0.174,
    belt: 1.097,
    slope: 0.077,
    haunch: 0.078,
    nose: 0.831,
    tail: 1.157,
    pillarBase: -0.501,
    pillarTop: -0.692,
    post: -0.108,
    hinge: 0.419,
    mirrorStation: 0.338,
    quarter: [-0.478, -0.011],
    rearSeam: -0.555,
    doorInset: 0.103,
    rearSeamCurve: 2.4,
    quarterWidth: 0.019,
    trimHeight: 0.101,
    bonnetEnd: 0.708,
    notch: 0.793,
    frontCurve: 2.084,
    rearCurve: 1.81,
    crease: curvedCrease(0.317),
    roof: "glass",
    spoiler: "none",
    rails: false,
    cladding: true,
    // Five broad vanes with a recessed channel and a narrow bright ridge.
    facets: [
      {
        finish: "graphite",
        edges: [
          [-0.092, 0.109, 0.092, 0.107],
          [-0.086, 0.29, 0.164, 0.249],
          [-0.156, 0.556, 0.302, 0.464],
          [-0.152, 0.66, 0.326, 0.592],
          [0.048, 0.685, 0.221, 0.644],
        ],
      },
      {
        finish: "trim",
        edges: [
          [-0.075, 0.152, -0.054, 0.182],
          [-0.26, 0.411, -0.121, 0.473],
          [-0.373, 0.552, -0.186, 0.638],
        ],
      },
      {
        finish: "graphite",
        edges: [
          [-0.051, 0.144, -0.022, 0.149],
          [-0.199, 0.463, -0.146, 0.476],
          [-0.368, 0.568, -0.257, 0.628],
        ],
      },
      {
        finish: "alloy",
        edges: [
          [-0.067, 0.143, -0.023, 0.158],
          [-0.235, 0.457, -0.153, 0.465],
          [-0.362, 0.568, -0.259, 0.626],
        ],
      },
    ],
  },
} as const;

export function stations(steps: number, get: (t: number) => Point): Point[] {
  return Array.from({ length: steps + 1 }, (_, i) => get(i / steps));
}

export function profile(body: Car["body"]) {
  const shape = vehicles[body];
  const { width, height, length, fascia, rails, cladding, trimHeight, roof } = shape;
  const { wheelbase, offset, radius, sill, front, rear, roofBack, roofFront, crest, spokes } =
    shape;
  const half = length / 2;
  const axles = [offset - wheelbase / 2, offset + wheelbase / 2];
  const opening = radius + (cladding ? 0.038 : 0.03);
  const { fastback, tailLip, crease, hardware } = shape;
  const has = (part: (typeof hardware)[number]) => hardware.some((key) => key === part);
  const skirt = "skirt" in shape ? shape.skirt : null;
  const slimMirrors = has("slimMirrors");

  // Side view. The shoulder rises above the rear wheel and descends more
  // rapidly beyond the front one. Both glass and steel use this boundary.
  function waist(t: number) {
    const belt = shape.belt - shape.slope * t;
    const flare = shape.haunch * Math.exp(-(((t + 0.723) / 0.273) ** 2));
    const lip = tailLip * Math.max(0, (rear - t) / (1 + rear)) ** 3;
    return (
      mix(
        mix(belt + flare, shape.tail, Math.max(0, -t) ** 9),
        shape.nose,
        Math.max(0, t) ** shape.nosePower,
      ) + lip
    );
  }
  function base(t: number) {
    return sill + (t < 0 ? 0.114 : 0.025) * Math.abs(t) ** 7;
  }
  function swage(sign: number, u: number, v: number) {
    const t = mix((axles[0] + opening + 0.133) / half, (axles[1] - opening - 0.106) / half, u);
    return side(sign, t, crease(t) + v * 0.162 * Math.sin(Math.PI * u) ** 0.52);
  }
  function contours(t: number, u: number) {
    const distance = Math.abs(t * half - offset) - wheelbase / 2;
    const fender = Math.exp(-(distance ** 2) / 0.191);
    const door = (1 - fender) * (1 - t ** 4);
    const shoulder = ridge((u - 0.862 + t * 0.03) / 0.161);
    const sweep = crease(t);
    // The broad concavity fades gently behind the front arch. Keep the
    // shoulder over the rear wheel independent of the lower door fold.
    const scallop = shape.broadScallop
      ? ridge((u - sweep - 0.055) / 0.216) ** 2
      : ridge((u - sweep) / 0.137);
    return { fender, door, shoulder, scallop };
  }
  function sideWidth(t: number, u: number) {
    const { fender, door, shoulder, scallop } = contours(t, u);
    // Let the hatchback's shoulder fade into the rounded bumper ends.
    const corner = shape.roundedCorners ? (Math.max(0, Math.abs(t) - 0.76) / 0.24) ** 2 : 0;
    const inset = (t > 0 ? 0.091 : 0.074) * t ** 14 - (t > 0 ? 0.055 : 0.038) * corner;
    const flank =
      (width / 2) *
      (0.88 +
        0.071 * Math.sin(u * Math.PI * 0.856) +
        0.055 * fender -
        inset +
        shape.shoulderWidth(t) * shoulder * (1 - corner) -
        shape.scallopDepth(t) * scallop * door +
        0.028 * door * ridge((u - 0.09) / 0.091));
    if (!shape.uprightEnds) return flank;
    // Let the fender flare die out before the upright lamp and intake faces.
    const end = 0.854 - 0.032 * (2 * u - 1) ** 2 - 0.045 * (1 - u) ** 6;
    return mix(flank, end, Math.max(0, (Math.abs(t) - 0.772) / 0.228) ** 2);
  }
  // Diffuse falloff below the shoulder and in the door scallop. This
  // supplements the moving specular reflection under uniform skylight.
  function sideShade(t: number, y: number) {
    const u = (y - base(t)) / (waist(t) - base(t));
    const { door, shoulder, scallop } = contours(t, u);
    return (
      0.51 +
      0.361 * u +
      0.355 * shoulder +
      door * (0.107 * scallop - 0.165 * ridge((u - 0.537) / 0.264))
    );
  }

  // A projecting bumper fold turns up under each projector. The plate
  // lives down in the diffuser, leaving the liftgate almost vertical.
  function juniperFold(t: number, x: number, y: number, fold: number) {
    if (t > 0) {
      const lip = 0.413 + 0.076 * x ** 4;
      const bevel =
        y < lip
          ? 0.185 * (lip - y)
          : 0.029 * Math.min(1, (y - lip) / 0.103) - 0.026 * ridge((y - 0.728) / 0.154);
      return 0.0064 + bevel;
    }
    if (t >= rear) return fold;
    const tailgate = -0.043 * ridge((y - 0.57) / 0.166) + 0.012 * ridge((y - 0.935) / 0.222);
    const overhang = 0.047 * Math.max(0, (y - 1.15) / 0.11) ** 2;
    return mix(fold, tailgate - overhang, Math.min(1, (rear - t) / 0.083));
  }

  // The Touring has a nearly upright grille above the lower intake, and
  // a shallow bumper step below the recessed tailgate plate.
  function touringFold(nose: boolean, x: number, y: number, notch: number) {
    if (nose)
      return (
        0.025 * ridge((y - 0.47 + x * x * 0.055) / 0.119) +
        0.072 * (y - 0.5) +
        0.012 * ridge((y - 0.325) / 0.079)
      );
    return (
      0.025 * ridge((y - 0.91) / 0.25) +
      notch -
      0.042 * ridge((y - 0.54) / 0.172) +
      0.122 * Math.max(0, y - 0.95)
    );
  }

  // Wrap the corners, roll the lower valance in under the bumper, then
  // step the nose back above its central crease. The tail has a separate lip.
  function ioniqBumper(nose: boolean, y: number, plate: number) {
    // The air curtains and diffuser vanes stand on nearly vertical faces.
    // Round the nose above the sensor strip and roll in the chin beneath it.
    if (nose)
      return (
        0.106 * Math.max(0, (y - 0.53) / 0.26) ** 1.5 +
        0.023 * Math.max(0, (0.23 - y) / 0.065) ** 2 +
        0.009 * ridge((y - 0.326) / 0.084)
      );
    return (
      0.031 * ridge((y - 0.833) / 0.24) +
      0.041 * plate * ridge((y - shape.notch) / 0.18) +
      0.017 * Math.max(0, (0.36 - y) / 0.11) ** 2 -
      0.011 * ridge((y - 0.58) / 0.081)
    );
  }
  function station(t: number, x: number, y: number): Point {
    const nose = t >= 0;
    if (shape.roundedCorners && t > front) {
      y += 0.34 * x * x * Math.max(0, y - 0.56) * ((t - front) / (1 - front)) ** 3;
    }
    const curved = (nose ? 0.269 : 0.133) * x * x + 0.137 * x ** 6;
    const plate = ridge((Math.abs(x) - 0.024) / 0.633);
    const notch = shape.roundedCorners
      ? 0.076 * ridge((y - shape.notch + 0.564 * x ** 4) / 0.148) * ridge((x / 0.81) ** 3)
      : 0.083 * plate * ridge((y - shape.notch) / 0.179);
    const fold = shape.uprightEnds
      ? touringFold(nose, x, y, notch)
      : nose
        ? 0.032 * ridge((y - 0.501 + x * x * 0.046) / 0.095) +
          0.136 * (y - 0.52) +
          (fastback ? 0.056 : 0.031) * ridge((y - 0.338) / 0.075)
        : 0.057 * ridge((y - 0.86) / 0.297) +
          notch -
          0.043 * ridge((y - 0.57) / 0.084) -
          0.019 * ridge((y - 1.11) / 0.064);
    const distance =
      shape.bumperInset +
      curved +
      (fascia === "ioniq6"
        ? ioniqBumper(nose, y, plate)
        : 0.101 * ridge((y - 0.071) / 0.224) +
          (fascia === "modelY" ? juniperFold(t, x, y, fold) : fold));
    return [
      x,
      y,
      half * t - Math.sign(t) * distance * Math.max(0, (Math.abs(t) - 0.757) / 0.243) ** 2,
    ];
  }
  function side(sign: number, t: number, u: number, lift = 0): Point {
    return station(t, sign * (sideWidth(t, u) + lift), mix(base(t), waist(t), u));
  }
  function sideAt(sign: number, t: number, y: number, lift = 0) {
    return side(sign, t, (y - base(t)) / (waist(t) - base(t)), lift);
  }
  function rise(t: number) {
    if (t <= rear || t >= front) return 0;
    // The short tailgate breaks sharply at the spoiler. A fastback has
    // continuous curvature through the rear window instead.
    if (!fastback && t < roofBack) {
      const q = (t - rear) / (roofBack - rear);
      return (1 - shape.rearCurve) * (q + 0.06 * Math.sin(Math.PI * q));
    }
    if (t < crest) {
      const q = (crest - t) / (crest - (fastback ? rear : roofBack));
      return fastback ? 1 - q ** shape.rearCurve : 1 - shape.rearCurve * q ** 2;
    }
    const q = (t - crest) / (front - crest);
    return 1 - q ** shape.frontCurve;
  }
  function roofEdge(t: number) {
    const lift = rise(t);
    const crown = 0.052 + (fastback ? 0.008 : 0.019) * lift;
    return {
      // The wagon's gutters run straight above the flared wheel arches.
      x: shape.straightGutters
        ? mix(sideWidth(t, 1), width / 2 - shape.rake - 0.053 + 0.022 * t, lift)
        : sideWidth(t, 1) - shape.rake * lift,
      y: mix(waist(t), height - crown - (rails ? 0.018 : 0), lift),
      crown,
    };
  }
  function deck(t: number, cross: number, lift = 0): Point {
    const edge = roofEdge(t);
    const bonnet = Math.max(0, (t - front) / (1 - front));
    const crown = (1 - cross * cross) * (edge.crown - 0.059 * bonnet);
    const rib = shape.bonnetRib(bonnet);
    const crease =
      Math.exp(-(((Math.abs(cross) - rib) / 0.117) ** 2)) *
      Math.sin(Math.PI * bonnet) *
      shape.bonnetRelief;
    return station(t, edge.x * cross, edge.y + crown + crease + lift);
  }
  function windowAt(sign: number, t: number, u: number, lift = 0): Point {
    const edge = roofEdge(t);
    return station(
      t,
      sign * (mix(sideWidth(t, 1), edge.x, u) + lift + 0.014 * Math.sin(Math.PI * u) * rise(t)),
      mix(waist(t), edge.y, u),
    );
  }
  function face(end: number, cross: number, v: number, lift = 0): Point {
    const w = sideWidth(end, v);
    const y = mix(base(end), waist(end), v);
    const crown = (end > 0 ? -0.007 : 0.052) * (1 - cross * cross);
    const point = station(end, w * cross, y + crown * v);
    point[2] += end * lift;
    return point;
  }

  function faceShade(end: number, x: number, v: number) {
    if (shape.roundedCorners && end < 0) {
      // The top edge of the plate recess slopes down into both corners.
      const fold = 0.465 - 0.264 * x ** 4;
      return (
        0.68 + 0.24 * v - 0.294 * ridge((v - fold) / 0.066) + 0.221 * ridge((v - 0.215) / 0.079)
      );
    }
    const recess =
      end > 0
        ? 0.218 * ridge((v - 0.329) / 0.144)
        : 0.309 * ridge((v - shape.rearRecess) / 0.139) * ridge(x / 0.798);
    const lip = end > 0 ? 0.193 * ridge((v - 0.717) / 0.083) : 0.286 * ridge((v - 0.387) / 0.073);
    return 0.616 + 0.379 * v + lip - recess;
  }

  // Painted pillars meet the side glass at a different rake on each body.
  function pillar(sign: number, u: number, v: number) {
    // Hook the back corner of the long quarter glass forward at sill level.
    const top = mix(shape.pillarBase, shape.pillarTop, v ** shape.pillarCurve);
    const edge = shape.pillarHook ? top - shape.pillarHook * Math.sin(Math.PI * v ** 0.762) : top;
    return windowAt(sign, mix(rear, edge, u), v, 0.009);
  }
  // Backlight narrows towards the boot. The painted shoulder continues
  // from the quarter window over the haunch on either side of the glass.
  function glassWidth(t: number) {
    const inset = Math.max(0, (roofBack - t) / (roofBack - rear));
    return shape.glassWidth(inset);
  }
  function windowSill(sign: number, u: number) {
    return windowAt(sign, mix(shape.pillarBase, front, u), 0, 0.007);
  }
  // Black triangular sail ahead of the mirror at the foot of the A-pillar.
  function sail(sign: number, u: number, v: number) {
    return windowAt(sign, mix(front - 0.088 + 0.023 * u, front, v), u, 0.009);
  }
  function quarter(sign: number, v: number) {
    const t = shape.quarter[0] + shape.quarter[1] * v;
    return windowAt(sign, t, v, 0.012);
  }
  // The fixed pane in the rear door is separate from the cargo window.
  const divider = "rearDivider" in shape ? shape.rearDivider : null;
  const rearDivider = divider
    ? {
        width: divider.width,
        point: (sign: number, v: number) =>
          windowAt(sign, divider.base + divider.slope * v, v, divider.lift),
      }
    : null;
  const joins = [
    [shape.rearSeam, (axles[0] + opening + shape.doorInset) / half],
    [shape.post, shape.post + 0.015],
    [shape.hinge, shape.hinge - 0.018],
  ];
  const doorStation = (index: number, u: number, curve = 2.4) =>
    mix(joins[index][1], joins[index][0], u ** (index === 0 ? curve : 2.4));
  function seam(sign: number, index: number, u: number) {
    if (shape.seamOnArch && index === 0) {
      // The rear shut line ends on the arch trim.
      const t = shape.rearSeam + 0.032 * (1 - u) ** 2;
      const archTop = radius + Math.sqrt((opening + 0.048) ** 2 - (t * half - axles[0]) ** 2);
      return sideAt(sign, t, mix(archTop, waist(t), u), 0.005);
    }
    const t = doorStation(index, u, shape.rearSeamCurve);
    const d = Math.abs(t * half - offset) - wheelbase / 2;
    const gap = opening ** 2 - d ** 2;
    const start = skirt?.meetsSeam
      ? skirt.height((joins[index][1] * half - axles[0] - opening) / (wheelbase - 2 * opening))
      : 1;
    const y = mix(base(t) + trimHeight * start - shape.seamInset, waist(t), u);
    return sideAt(sign, t, gap > 0 ? Math.max(y, radius + Math.sqrt(gap)) : y, 0.004);
  }
  function handle(sign: number, index: number, u: number, v = 0.5) {
    const mount = shape.handle;
    const { level, length, lift } = mount;
    if (mount.anchor === "arch") {
      // The rear door release sits just ahead of the wheel arch.
      const t = (index === 0 ? shape.rearSeam : shape.post) + (0.117 + u * length) / half;
      return side(sign, t, level + 0.011 * (1 - u) ** 6, lift);
    }
    const curve = mount.anchor === "seam" ? shape.rearSeamCurve : undefined;
    const t = doorStation(index, level, curve) + (0.084 + u * length) / half;
    if (!("recess" in mount)) return side(sign, t, level, lift);
    // The flush handle sits over a dark finger recess with rounded ends.
    const opening = 0.012 + mount.recess * Math.sqrt(1 - (2 * u - 1) ** 4);
    return side(sign, t, level + opening * (v - 0.5), lift);
  }
  function rocker(sign: number, t: number, v: number) {
    return sideAt(
      sign,
      mix(axles[0] + opening, axles[1] - opening, t) / half,
      sill + v * trimHeight * (skirt?.height(t) ?? 1),
      0.022,
    );
  }
  // The dark insert sweeps down from the rear wheel into the bright sill.
  function sillInsert(sign: number, t: number, v: number) {
    const [, y, z] = rocker(sign, t, 1);
    return sideAt(sign, z / half, y + v * (0.057 + 0.058 * (1 - t) ** 3), 0.022);
  }
  // A low swept blade sits proud of the black side skirt.
  function blade(sign: number, u: number, v: number) {
    const t = 0.025 + 0.94 * u;
    const point = rocker(sign, t, 0.491 + 0.384 * Math.sin(Math.PI * u ** 0.7) ** 0.52 * v);
    point[0] += sign * (0.008 + 0.021 * Math.sin(u * Math.PI) * (1 - v));
    return point;
  }
  function rail(sign: number, t: number) {
    return deck(
      mix(roofBack, roofFront, t),
      sign * 0.874,
      0.077 * Math.sin(Math.PI * t) ** 0.52 - 0.04,
    );
  }
  function fin(u: number, v: number, sign = 1) {
    const t = -0.587 + (u - 0.5) * (0.062 - v * 0.048) - 0.012 * v;
    return deck(t, sign * (0.045 - 0.032 * v), 0.034 * v - 0.002);
  }
  function shoulder(sign: number, t: number) {
    const z = mix(shape.shoulderRange[0], shape.shoulderRange[1], t);
    return side(sign, z, shape.shoulderLine(z), shape.shoulderLift(t));
  }
  function mirror(sign: number) {
    const mount = side(sign, shape.mirrorStation, 0.988);
    const center: Point = [
      sign * (width / 2 + shape.mirrorOffset),
      slimMirrors ? waist(shape.mirrorStation) + 0.061 : mount[1] + 0.067,
      mount[2],
    ];
    return { mount, center };
  }
  /** The small outboard reflector sits in a swept black panel beside the light shelf. */
  function rearMarker(sign: number, lit: boolean): PatchPoint {
    return (u, v) => {
      const across = lit ? 0.168 + 0.634 * u : u;
      const rise = lit ? 0.398 + 0.214 * v : v;
      if (across === 0) return face(-1, sign, 0.788 + rise * 0.158, 0.012);
      const t = -1 + across * (0.068 + 0.081 * rise ** 0.66);
      return side(sign, t, 0.788 + rise * 0.158 + 0.018 * across, lit ? 0.021 : 0.011);
    };
  }

  function rearLight(sign: number, t: number) {
    return shape.uprightEnds
      ? side(sign, -0.996 + 0.145 * t, 0.777 + 0.068 * t ** 1.65, 0.019)
      : side(sign, -0.996 + 0.112 * t, 0.877, 0.015);
  }
  function bumperSeam(sign: number, t: number) {
    return sideAt(sign, -0.927 + 0.273 * t, 0.888 - 0.205 * (1 - (1 - t) ** 1.65), 0.006);
  }
  function repeater(sign: number, u: number, v: number) {
    return side(sign, shape.hinge + 0.008 + 0.067 * v, 0.808 - 0.068 * (1 - u) * (1 - v), 0.012);
  }
  function spoiler(u: number, v: number): Point {
    if (shape.spoiler === "wing") {
      // The upper brake strip stands clear of the lower ducktail and rear glass.
      const cross = (v - 0.5) * 2;
      const root = deck(-0.741, 0.758 * cross);
      root[1] += 0.007 - 0.017 * u + 0.014 * Math.sin(Math.PI * u) - 0.011 * cross ** 4;
      root[2] -= 0.367 * u * (1 - 0.783 * cross ** 2);
      return root;
    }
    const point = deck(roofBack + 0.066, 1.99 * (v - 0.5), 0.005 - shape.spoilerDrop * u);
    point[2] -= u * shape.spoilerLength * (1 - 0.49 * (v - 0.5) ** 2);
    return point;
  }
  // Dark triangular supports bridge the rear glass and the spoiler.
  const spoilerFin = has("spoilerFins")
    ? (sign: number, u: number, v: number): Point => {
        const base = deck(roofBack - 0.027 - 0.092 * u, sign);
        const cap = spoiler(0.433 + 0.498 * u, (sign + 1) / 2);
        return [mix(base[0], cap[0], v), mix(base[1], cap[1] - 0.012, v), mix(base[2], cap[2], v)];
      }
    : null;
  // A continuous pedestal carries the wing above the rear glass.
  function wingBase(u: number, v: number): Point {
    const angle = v * Math.PI * 2;
    const cross = Math.sin(angle);
    const foot = deck(-0.81 - 0.066 * Math.cos(angle), cross * 0.526, -0.022);
    const cap = spoiler(0.39 + 0.32 * Math.cos(angle), 0.5 + cross * 0.362);
    return [mix(foot[0], cap[0], u), mix(foot[1], cap[1] - 0.009, u), mix(foot[2], cap[2], u)];
  }
  function bootLip(u: number, v: number) {
    const cross = (v * 2 - 1) * 0.968;
    return deck(-0.949 - 0.05 * u, cross, 0.003 + 0.014 * u * (1 - cross ** 2));
  }
  function aerial(u: number, v: number): Point {
    const angle = Math.PI * v;
    const taper = Math.sin(Math.PI * u) ** 0.46;
    return deck(
      -0.448 + 0.089 * u,
      (0.003 + 0.048 * taper) * Math.cos(angle),
      (0.002 + 0.115 * taper * (1 - u)) * Math.sin(angle) - 0.004,
    );
  }
  // Map a square grid onto the circular hatch without a pole at its centre.
  // The lid hinges up while the cable anchor stays fixed on the rear quarter.
  function roundPort(sign: number, plugged: boolean) {
    const [station, height] = shape.socket;
    const radius = 0.095;
    const hinge = sideAt(sign, station, height + radius, 0.012);
    const disk =
      (lid: boolean, underside = false): PatchPoint =>
      (u, v) => {
        const a = 2 * u - 1;
        const b = 2 * v - 1;
        const r = lid ? radius - 0.008 : radius;
        const z = a * Math.sqrt(1 - b * b * 0.5) * r;
        const y = b * Math.sqrt(1 - a * a * 0.5) * r;
        if (lid && plugged) {
          const distance = r - y;
          return [
            hinge[0] + sign * (distance * 0.6 + (underside ? 0.004 : 0)),
            hinge[1] + distance * 0.8 - (underside ? 0.003 : 0),
            hinge[2] + z,
          ];
        }
        return sideAt(sign, station + z / half, height + y, lid ? 0.016 : 0.01);
      };
    return { recess: disk(false), cover: disk(true), underside: disk(true, true) };
  }
  function bonnetSeam(sign: number, t: number) {
    return deck(
      mix(front, shape.bonnetStop, t),
      sign * mix(0.879, shape.bonnetEnd, t ** 1.77),
      0.004,
    );
  }

  // Roof and bonnet drifts stop in irregular lobes on the glazing and body folds.
  function drifts(cover: number): PatchPoint[] {
    if (cover <= 0) return [];
    return [
      [roofBack, roofFront],
      [front + 0.016, 0.952],
    ].map(([from, to]) => (u, v) => {
      const x = v * 2 - 1;
      const edge = 0.026 * Math.sin(29 * v) + 0.023 * Math.cos(47 * v);
      const t = mix(from, to, 0.5 + (u - 0.5) * (0.34 + 0.74 * cover - 0.153 * x * x) + edge);
      const span = 0.38 + 0.56 * cover - 0.266 * (u - 0.5) ** 2 + 0.042 * Math.sin(u * 21);
      const padding = Math.sin(Math.PI * u) * Math.sin(Math.PI * v);
      return deck(t, x * span, 0.008 + 0.043 * cover * padding);
    });
  }

  return {
    body,
    drifts,
    fascia,
    plate: shape.plate,
    mirror,
    slimMirrors,
    darkHatch: has("darkHatch"),
    squareLampReturn: has("squareLampReturn"),
    skirtTrim: has("skirtTrim"),
    handles: shape.handle.finish,
    shoulderRadius: shape.shoulderRadius,
    archRamp: shape.archRamp,
    rockerFinish: shape.rockerFinish,
    roof,
    fastback,
    rails,
    cladding,
    spoilerStyle: shape.spoiler,
    quarterWidth: shape.quarterWidth,
    face,
    faceShade,
    width,
    height,
    half,
    sill,
    axles,
    radius,
    arch: opening,
    front,
    rear,
    roofBack,
    roofFront,
    spokes,
    machinedRim: has("machinedRim"),
    darkRim: has("darkRim"),
    calipers: has("calipers"),
    spokeTwist: shape.spokeTwist,
    facets: shape.facets,
    waist,
    base,
    side,
    sideShade,
    sideAt,
    deck,
    windowAt,
    glassWidth,
    windowSill,
    pillar,
    sail: has("sail") ? sail : undefined,
    quarter,
    rearDivider,
    post: shape.post,
    hinge: shape.hinge,
    seam,
    handle,
    shoulder,
    bumperSeam: has("bumperSeam") ? bumperSeam : undefined,
    rearLight,
    rearMarker: has("rearMarker") ? rearMarker : undefined,
    swage,
    repeater: has("repeater") ? repeater : undefined,
    rocker,
    sillInsert: has("sillInsert") ? sillInsert : undefined,
    aerial: has("aerial") ? aerial : undefined,
    blade: has("blade") ? blade : undefined,
    roundPort: has("roundPort") ? roundPort : undefined,
    rail,
    fin: has("fin") ? fin : undefined,
    spoiler,
    spoilerFin,
    wingBase,
    bootLip,
    bonnetSeam,
  };
}
export type Profile = ReturnType<typeof profile>;
