/** A small Rhineland castle with dressed stone jambs, timber galleries and slate spires. */
import {
  BufferGeometry,
  ConeGeometry,
  CylinderGeometry,
  ExtrudeGeometry,
  Float32BufferAttribute,
  Group,
  Shape,
  type Material,
} from "three/webgpu";
import { box, group, mesh, warmLight } from "./parts";
import { detail, paint, randomSequence, surface } from "./materials";
import {
  ceilingLight,
  chalk,
  chestnut,
  elevation,
  glazingBatch,
  iron,
  limestone,
  oak,
  red,
  type Interior,
} from "./facades";
import { castleTowers, spireRadius } from "./layout";
import { exposed } from "./weather";

export const ashlar = detail(surface(0xd8cbb1), "stone");
const bronze = surface(0xa67234);
const gold = surface(0xe4b455);
gold.metalness = 0.42;
gold.roughness = 0.32;
const cream = detail(surface(0xebe0c5), "stone");

/** Irregular courses in muted sandstone and slate colours, also used on the gatehouse. */
export function masonry() {
  const map = paint(512, (ctx) => {
    const random = randomSequence();
    ctx.fillStyle = "#766959";
    ctx.fillRect(0, 0, 512, 512);
    const stones = ["#b7ac97", "#978c7a", "#bdb19f", "#ac9d89", "#a99782", "#968f81", "#c0b59f"];
    for (let row = 0; row < 20; row++) {
      const y = row * 25.6;
      for (let x = -32 * random(); x < 512;) {
        const width = 31 + 47 * random();
        ctx.beginPath();
        ctx.roundRect(x + 1, y + 1, width - 2, 24, 1 + random() * 4);
        ctx.fillStyle = stones[Math.floor(random() * stones.length)];
        ctx.fill();
        ctx.fillStyle = "#f1e7c851";
        ctx.fillRect(x + 4, y + 1.5, width - 8, 1.8);
        ctx.fillStyle = "#42261552";
        ctx.fillRect(x + 4, y + 22, width - 8, 2);
        x += width;
      }
    }
    for (let i = 0; i < 9000; i++) {
      ctx.fillStyle = i % 2 ? "#fff0c72c" : "#3f36262f";
      ctx.fillRect(random() * 512, random() * 512, random() * 3, random() * 3);
    }
  });
  return detail(surface(0xffffff, map), "stone");
}

/** Double oak doors under a dressed arch, with voussoirs cut radially around its centre. */
function gate(home: Group, stone: Material, decor: Interior) {
  const front = group(home, [0, 0, 3.55]);
  box(front, stone, [4.64, 3.18, 0.34], [0, 1.59, 0]);
  const radius = 1.02,
    spring = 1.67;
  for (let i = 0; i < 16; i++) {
    const x = ((i - 7.5) * radius) / 8;
    const h = spring + Math.sqrt(radius ** 2 - x ** 2);
    box(front, i % 3 ? chestnut : oak, [radius / 8 - 0.005, h, 0.13], [x, h / 2, 0.207]);
  }
  for (const sign of [-1, 1]) {
    for (let course = 0; course < 6; course++) {
      const width = course % 2 ? 0.28 : 0.36;
      box(
        front,
        course % 2 ? ashlar : limestone,
        [width, spring / 6 - 0.017, 0.34],
        [sign * (radius + width / 2), (spring * (course + 0.5)) / 6, 0.251],
      );
    }
    box(front, ashlar, [0.45, 0.128, 0.39], [sign * 1.16, spring, 0.271]);
    for (const y of [0.42, 1.32, 1.99]) {
      box(front, iron, [0.838, 0.093, 0.083], [sign * 0.545, y, 0.305]);
      for (let j = 0; j < 3; j++)
        box(front, gold, [0.062, 0.062, 0.054], [sign * (0.23 + j * 0.3), y, 0.366]);
    }
    box(front, iron, [0.06, 1.86, 0.074], [sign * 0.057, 0.95, 0.299]);
    box(front, bronze, [0.102, 0.22, 0.11], [sign * 0.21, 1, 0.352]);
    const lantern = group(front, [sign * 1.67, 1.66, 0.443]);
    box(lantern, iron, [0.204, 0.494, 0.289], [0, 0, -0.091]);
    box(lantern, decor.rooms[0].lamp, [0.211, 0.327, 0.218], [0, 0, 0.097]);
    for (const y of [-0.203, 0.203]) box(lantern, bronze, [0.323, 0.082, 0.37], [0, y, 0.07]);
    if (decor.plan.night) warmLight(lantern, [0, 0, 0.402], 2.97);
  }
  for (let i = 0; i < 15; i++) {
    const angle = (Math.PI * (i + 0.5)) / 15;
    const key = i === 7;
    const block = box(
      front,
      i % 2 ? ashlar : limestone,
      [key ? 0.43 : 0.31, 0.227, key ? 0.455 : 0.342],
      [1.16 * Math.cos(angle), spring + 1.16 * Math.sin(angle), 0.263],
    );
    block.rotation.z = angle;
  }
  box(front, ashlar, [2.52, 0.164, 0.77], [0, 0.055, 0.56]);
}

const facets = 8;
const step = (2 * Math.PI) / facets;
const radius = 1.115;
const wallRadius = radius * Math.cos(step / 2);
const halfSide = radius * Math.sin(step / 2);

/** Keep the stone courses continuous across all eight sides and cut the arrow slits out of them. */
function shaft(tower: Group, decor: Interior, stone: Material, height: number) {
  const vertices: number[] = [],
    uv: number[] = [];
  const slits = glazingBatch(tower, decor.glass, facets * 3);
  for (let side = 0; side < facets; side++) {
    const angle = step * side,
      sin = Math.sin(angle),
      cos = Math.cos(angle);
    const facet = group(tower, [wallRadius * sin, 0, wallRadius * cos]);
    facet.rotation.y = angle;
    const panel = (left: number, right: number, bottom: number, top: number) => {
      for (const [x, y] of [
        [left, bottom],
        [right, bottom],
        [right, top],
        [left, bottom],
        [right, top],
        [left, top],
      ]) {
        vertices.push(wallRadius * sin + x * cos, y, wallRadius * cos - x * sin);
        uv.push((side + 0.5 + x / (2 * halfSide)) / facets, y / height);
      }
    };
    let bottom = 0;
    for (const y of [1.73, 3.82, 5.91]) {
      if (y + 1.07 >= height) break;
      panel(-halfSide, halfSide, bottom, y - 0.45);
      panel(-halfSide, -0.104, y - 0.45, y + 0.45);
      panel(0.104, halfSide, y - 0.45, y + 0.45);
      bottom = y + 0.45;
      for (const sign of [-1, 1]) {
        box(facet, limestone, [0.091, 0.936, 0.21], [sign * 0.14, y, -0.066]);
        box(facet, ashlar, [0.41, 0.107, 0.24], [0, y + sign * 0.462, -0.064]);
      }
      slits([(wallRadius - 0.109) * sin, y, (wallRadius - 0.109) * cos], 0.19, 0.86, angle);
      box(facet, decor.rooms[side % 3].plaster, [0.34, 1, 0.068], [0, y, -0.34]);
      box(facet, iron, [0.2, 0.051, 0.041], [0, y + 0.147, -0.07]);
    }
    panel(-halfSide, halfSide, bottom, height);
    box(facet, ashlar, [0.18, 0.366, 0.269], [0.27, height - 0.35, 0.012]).rotation.x = 0.34;
  }
  const geo = new BufferGeometry();
  geo.setAttribute("position", new Float32BufferAttribute(vertices, 3));
  geo.setAttribute("uv", new Float32BufferAttribute(uv, 2));
  geo.computeVertexNormals();
  mesh(tower, geo, stone, [0, 0, 0]);
}

const collar = new CylinderGeometry(1.196, 1.17, 0.142, 8);
const base = new CylinderGeometry(1.159, 1.234, 0.43, 8);
const drip = new CylinderGeometry(1.29, 1.22, 0.148, 8);
const spire = new ConeGeometry(spireRadius, 1, 8);
const skirt = new CylinderGeometry(0.953, 1.355, 0.362, 8);

function tower(
  home: Group,
  decor: Interior,
  stone: Material,
  slate: Material,
  { x, z, peak, spire: roof }: (typeof castleTowers)[number],
) {
  const turret = group(home, [x, 0, z]);
  const tall = z < 0;
  const wall = peak - roof - 0.86;
  shaft(turret, decor, stone, wall);
  mesh(turret, base, limestone, [0, 0.215, 0]).rotation.y = step / 2;
  for (const y of [0.48, 2.92, wall - 0.075])
    mesh(turret, collar, ashlar, [0, y, 0]).rotation.y = step / 2;
  // Projecting timber crown below the slate roof.
  const windows = glazingBatch(turret, decor.glass, facets / 2);
  for (let i = 0; i < facets; i++) {
    const side = group(turret, [0, wall, 0]);
    side.rotation.y = step * i;
    box(side, red, [0.096, 0.94, 0.13], [-0.447, 0.415, 1.117]);
    box(side, red, [0.95, 0.094, 0.13], [0, 0.064, 1.114]);
    if (i % 2 === 0) {
      for (const sign of [-1, 1]) {
        box(side, cream, [0.315, 0.895, 0.12], [sign * 0.315, 0.4, 1.06]);
        box(side, cream, [0.318, 0.211, 0.12], [0, 0.439 + sign * 0.335, 1.06]);
        box(side, iron, [0.051, 0.54, 0.11], [sign * 0.156, 0.447, 1.117]);
        box(side, iron, [0.362, 0.054, 0.11], [0, 0.447 + sign * 0.235, 1.117]);
      }
      windows(
        [1.107 * Math.sin(i * step), wall + 0.447, 1.107 * Math.cos(i * step)],
        0.311,
        0.477,
        i * step,
      );
      box(side, decor.rooms[i % 3].plaster, [0.461, 0.56, 0.059], [0, 0.447, 0.882]);
      box(side, red, [0.048, 0.45, 0.061], [0, 0.456, 1.16]);
    } else {
      box(side, cream, [0.937, 0.91, 0.12], [0, 0.4, 1.06]);
      for (const sign of [-1, 1])
        box(side, red, [0.092, 1.079, 0.073], [0, 0.424, 1.152]).rotation.z = sign * 0.819;
    }
  }
  const eave = wall + 0.86;
  mesh(turret, drip, chestnut, [0, eave - 0.066, 0]).rotation.y = step / 2;
  mesh(turret, skirt, slate, [0, eave + 0.16, 0]).rotation.y = step / 2;
  const top = mesh(turret, spire, slate, [0, eave + roof / 2, 0]);
  top.rotation.y = step / 2;
  top.scale.y = roof;
  for (let i = 1; i <= 5; i++) {
    const fraction = i / 6;
    const course = mesh(turret, collar, slate, [0, eave + fraction * roof, 0]);
    course.rotation.y = step / 2;
    course.scale.set(1.11 * (1 - fraction), 0.49, 1.11 * (1 - fraction));
  }
  box(turret, bronze, [0.062, 0.58, 0.062], [0, peak + 0.136, 0]);
  box(turret, gold, [0.133, 0.135, 0.133], [0, peak + 0.092, 0]);
  if (tall) {
    box(turret, iron, [0.043, 0.51, 0.043], [0, peak + 0.509, 0]);
    box(turret, red, [0.654, 0.264, 0.039], [0.337, peak + 0.601, 0]).rotation.z = -0.109;
  }
}

/** Carved two-light windows and the stone brackets under the wall walk. */
function tracery(wall: Group) {
  for (const x of [-1.1775, 1.1775]) {
    const opening = group(wall, [x, 0.74, 0.1]);
    box(opening, ashlar, [1.45, 0.132, 0.368], [0, -0.08, 0.109]);
    box(opening, limestone, [0.084, 1.97, 0.142], [0, 0.942, 0.043]);
    for (const sign of [-1, 1]) {
      for (let j = 0; j < 6; j++) {
        box(
          opening,
          j % 2 ? limestone : ashlar,
          [j % 2 ? 0.16 : 0.209, 0.294, 0.206],
          [sign * 0.586, 0.142 + 0.313 * j, 0.042],
        );
      }
      box(opening, ashlar, [0.761, 0.139, 0.24], [sign * 0.337, 1.969, 0.069]).rotation.z =
        -sign * 0.327;
      box(opening, bronze, [0.633, 0.053, 0.082], [sign * 0.302, 1.874, 0.101]).rotation.z =
        -sign * 0.327;
      for (const slope of [-1, 1])
        box(
          opening,
          limestone,
          [0.042, 0.459, 0.084],
          [sign * 0.259 + slope * 0.117, 1.56, 0.075],
        ).rotation.z = slope * 0.521;
    }
    box(opening, ashlar, [0.174, 0.244, 0.268], [0, 2.095, 0.079]);
  }
  box(wall, limestone, [4.719, 0.141, 0.327], [0, 3.027, 0.073]);
  for (let i = -3; i <= 3; i++) {
    box(wall, ashlar, [0.243, 0.353, 0.206], [i * 0.612, 2.833, 0.106]).rotation.x = 0.455;
    box(wall, bronze, [0.245, 0.047, 0.236], [i * 0.612, 2.959, 0.156]);
  }
}

/** Enamel escutcheon on the courtyard wall, suspended from a projecting gilded bar. */
function escutcheon(wall: Group) {
  const crest = group(wall, [0, 1.787, 0.306]);
  box(crest, red, [0.846, 1.963, 0.06], [0, 0.024, 0]);
  for (const sign of [-1, 1]) {
    box(crest, gold, [0.043, 1.963, 0.065], [sign * 0.397, 0.024, 0.016]);
    box(crest, bronze, [0.086, 0.1, 0.414], [sign * 0.26, 1.011, -0.119]);
    box(crest, gold, [0.096, 0.137, 0.114], [sign * 0.599, 1.018, 0.061]);
  }
  box(crest, gold, [1.203, 0.071, 0.071], [0, 1.018, 0.059]);
  const shield = new Shape();
  shield.moveTo(-0.427, 0.427);
  shield.lineTo(0.427, 0.427);
  shield.lineTo(0.427, 0);
  shield.quadraticCurveTo(0.419, -0.45, 0, -0.623);
  shield.quadraticCurveTo(-0.419, -0.45, -0.427, 0);
  shield.closePath();
  const plate = new ExtrudeGeometry(shield, {
    depth: 0.077,
    bevelEnabled: false,
    curveSegments: 4,
  });
  mesh(crest, plate, gold, [0, 0.111, 0.048]);
  mesh(crest, plate, iron, [0, 0.111, 0.097]).scale.set(0.852, 0.863, 1);
  for (const sign of [-1, 1]) {
    box(crest, gold, [0.378, 0.09, 0.04], [sign * 0.143, 0.168, 0.182]).rotation.z = -sign * 0.713;
    box(crest, gold, [0.378, 0.09, 0.04], [sign * 0.143, -0.06, 0.182]).rotation.z = -sign * 0.713;
  }
}

function gallery(home: Group) {
  for (const sign of [-1, 1]) {
    box(home, chestnut, [0.168, 0.171, 1.96], [sign * 1.61, 2.59, 4.29]).rotation.x = -0.597;
    box(home, ashlar, [0.389, 0.396, 0.384], [sign * 1.61, 2.12, 3.782]);
    box(home, chestnut, [0.115, 0.113, 1.19], [sign * 2.519, 4.11, 4.55]);
  }
  box(home, chestnut, [5.31, 0.188, 1.622], [0, 3.121, 4.361]);
  box(home, oak, [5.37, 0.071, 1.677], [0, 3.221, 4.361]);
  for (let i = -6; i <= 6; i++) {
    const x = i * 0.42;
    box(home, chestnut, [0.089, 0.917, 0.094], [x, 3.676, 5.06]);
    box(home, oak, [0.125, 0.125, 0.186], [x, 3.074, 5.18]);
  }
  for (const y of [3.342, 4.119]) box(home, red, [5.28, 0.116, 0.153], [0, y, 5.06]);
  for (let i = -3; i < 3; i++)
    box(home, chestnut, [0.082, 0.97, 0.08], [(i + 0.5) * 0.84, 3.72, 5.056]).rotation.z =
      i % 2 ? 0.878 : -0.878;
}

export function fortress(home: Group, decor: Interior) {
  const stone = masonry(),
    slate = exposed(detail(surface(0x33465a), "tile"), decor.plan.weather);
  if (decor.plan.inspect) {
    for (const side of [false, true])
      for (const floor of [0, 1]) {
        const wall = elevation(home, decor, {
          at: side ? [-3.29, floor * 3.14, 0] : [0, floor * 3.14, -3.39],
          width: 4.71,
          height: 3.14,
          count: 2,
          seed: floor + Number(side) * 3,
          finish: stone,
          side,
        });
        wall.rotation.y = side ? -Math.PI / 2 : Math.PI;
        tracery(wall);
      }
    for (let i = -3; i <= 3; i++)
      box(home, stone, [0.332, 0.41, 0.329], [-3.291, 6.455, i * 0.612]);
  } else {
    box(home, stone, [6.68, 6.276, 0.24], [0, 3.138, -3.39]);
    box(home, stone, [0.24, 6.276, 6.84], [-3.29, 3.138, 0]);
  }
  box(home, limestone, [6.8, 0.309, 6.872], [0, 0.147, 0]);
  gate(home, stone, decor);
  for (const level of [0, 1]) {
    const y = level * 3.16;
    const wall = elevation(home, decor, {
      at: [3.29, y, 0.08],
      width: 4.71,
      height: 3.16,
      count: 2,
      seed: level + 3,
      side: true,
      finish: stone,
    });
    tracery(wall);
    if (level === 1) escutcheon(wall);
    ceilingLight(home, [0.18, y + 2.55, 2.613], decor.plan.lamps[level]);
    if (level === 0) continue;
    elevation(home, decor, {
      at: [0, y, 3.646],
      width: 4.436,
      height: 3.13,
      count: 3,
      seed: 0,
      finish: cream,
      frenchWindows: true,
    });
    for (let i = 0; i < 4; i++)
      box(home, red, [0.139, 3.14, 0.18], [(i - 1.5) * 1.479, 4.736, 3.761]);
    for (const height of [3.33, 5.806, 6.116])
      box(home, red, [4.56, 0.129, 0.19], [0, height, 3.77]);
  }
  box(home, slate, [6.94, 0.163, 7.176], [0, 6.178, 0.128]);
  for (let i = -3; i <= 3; i++) {
    box(home, stone, [0.329, 0.41, 0.335], [i * 0.612, 6.455, -3.291]);
    box(home, stone, [0.332, 0.41, 0.329], [3.291, 6.455, i * 0.612]);
    box(home, ashlar, [0.435, 0.29, 0.45], [i * 0.61, 6.397, 3.62]);
  }
  gallery(home);
  for (const turret of castleTowers) tower(home, decor, stone, slate, turret);
  box(home, chalk, [6.76, 0.126, 0.26], [0, 6.25, 3.621]);
}
