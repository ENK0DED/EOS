/** Original EV profiles, in metres with the nose along +Z and the axle along X. */
import {
  BufferGeometry,
  Float32BufferAttribute,
  MeshPhysicalMaterial,
  Vector3,
  type Group,
  type Material,
} from "three/webgpu";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import {
  chargePort,
  mix,
  parkingHeight,
  profile,
  stations,
  type PatchPoint,
  type Profile,
} from "./profiles";
import { fascia } from "./fascia";
import { snowCover, type Layout } from "./layout";
import { surface } from "./materials";
import { box, group, mesh, type Point } from "./parts";

const rubber = surface(0x161b23);
const trim = surface(0x242c38);
trim.roughness = 0.29;
const alloy = surface(0xc3cbd2);
alloy.metalness = 0.68;
alloy.roughness = 0.27;
const graphite = surface(0x54606b);
graphite.metalness = 0.57;
graphite.roughness = 0.32;
const seats = surface(0x968673);
const leather = surface(0xc9c6bf);
const blue = surface(0x2353a7);
const ceramic = surface(0xeff4f7);
const ice = surface(0xe4f0fc);
const lens = surface(0xb7e2fc);
lens.emissive.set(0x9ac4ff).multiplyScalar(0.29);
const tail = surface(0xcf0a23);
tail.emissive.set(0x9d0616);
const mirrorGlass = surface(0xd8e3f2);
mirrorGlass.metalness = 1;
mirrorGlass.roughness = 0.058;
const headrest = new RoundedBoxGeometry(0.28, 0.195, 0.114, 1, 0.05);
const backrest = new RoundedBoxGeometry(0.486, 0.493, 0.168, 1, 0.08);
const sides = [-1, 1];
const tau = 2 * Math.PI;

/** Weld each sampled patch and collect all patches of one finish into one draw. */
class Coachwork {
  private readonly surfaces = new Map<
    Material,
    { positions: number[]; indices: number[]; colors: number[] }
  >();
  patch(
    material: Material,
    rows: number,
    columns: number,
    point: PatchPoint,
    flip = false,
    shade?: (u: number, v: number) => number,
  ) {
    let data = this.surfaces.get(material);
    if (!data) {
      data = { positions: [], indices: [], colors: [] };
      this.surfaces.set(material, data);
    }
    const { positions, indices, colors } = data;
    if (shade && !colors.length) for (let k = 0; k < positions.length; k++) colors.push(1);
    // At hub centres and the ends of windows entire rows or columns can
    // converge. Share their tip within this patch, leaving trim edges sharp.
    const row: number[] = [];
    const matches = (index: number, x: number, y: number, z: number) =>
      Math.abs(positions[3 * index] - x) < 1e-7 &&
      Math.abs(positions[3 * index + 1] - y) < 1e-7 &&
      Math.abs(positions[3 * index + 2] - z) < 1e-7;
    const triangle = (a: number, b: number, c: number) => {
      if (a === b || a === c || b === c) return;
      if (flip) indices.push(a, c, b);
      else indices.push(a, b, c);
    };
    for (let i = 0; i <= rows; i++) {
      let diagonal = -1;
      for (let j = 0; j <= columns; j++) {
        const [x, y, z] = point(i / rows, j / columns);
        const left = row[j - 1];
        const above = row[j];
        if (j && matches(left, x, y, z)) row[j] = left;
        else if (i && matches(above, x, y, z)) row[j] = above;
        else {
          row[j] = positions.length / 3;
          positions.push(x, y, z);
          if (shade || colors.length) {
            const luminance = shade?.(i / rows, j / columns) ?? 1;
            colors.push(luminance, luminance, luminance);
          }
        }
        if (i && j) {
          triangle(diagonal, left, above);
          triangle(above, left, row[j]);
        }
        diagonal = above;
      }
    }
  }

  /** Follow a body contour with a bead, a window gasket or a shut line. */
  line(material: Material, points: Point[], radius: number) {
    const path = points.map((point) => new Vector3(...point));
    const along = new Vector3(),
      across = new Vector3(),
      up = new Vector3(),
      p = new Vector3();
    this.patch(material, points.length - 1, 4, (u, v) => {
      const n = Math.round(u * (points.length - 1));
      if (v === 0) {
        along
          .subVectors(path[Math.min(path.length - 1, n + 1)], path[Math.max(0, n - 1)])
          .normalize();
        if (n === 0) across.set(1, 0, 0);
        if (Math.abs(along.dot(across)) > 0.96) across.set(0, 0, 1);
        up.crossVectors(across, along).normalize();
        across.crossVectors(along, up);
      }
      p.copy(path[n])
        .addScaledVector(across, radius * Math.cos(v * tau))
        .addScaledVector(up, radius * Math.sin(v * tau));
      return [p.x, p.y, p.z];
    });
  }

  attach(parent: Group, glass: Material) {
    for (const [finish, { positions, indices, colors }] of this.surfaces) {
      const geometry = new BufferGeometry();
      geometry.setAttribute("position", new Float32BufferAttribute(positions, 3));
      geometry.setIndex(indices);
      geometry.computeVertexNormals();
      const material = colors.length ? finish.clone() : finish;
      if (colors.length) {
        geometry.setAttribute("color", new Float32BufferAttribute(colors, 3));
        material.vertexColors = true;
      }
      mesh(parent, geometry, material, [0, 0, 0]).castShadow = finish !== glass;
    }
  }
}

function wheel(shell: Coachwork, p: Profile, sign: number, center: number) {
  const { radius, spokes, width } = p;
  const outer = width / 2 - 0.012;
  const ring = (r: number, angle: number, depth: number): Point => [
    sign * (outer + depth),
    radius + r * Math.cos(angle),
    center + r * Math.sin(angle),
  ];
  // Revolve the tread and the two sidewalls. The rim and spokes sit inside the lip.
  const section = [
    [-0.215, 0.68],
    [-0.227, 0.87],
    [-0.222, 0.943],
    [-0.195, 1],
    [-0.052, 1],
    [-0.024, 0.983],
    [-0.006, 0.937],
    [0, 0.833],
    [-0.004, 0.773],
    [-0.013, 0.685],
  ];
  shell.patch(
    rubber,
    section.length - 1,
    36,
    (u, v) => {
      const [depth, r] = section[Math.round(u * (section.length - 1))];
      return ring(r * radius, v * tau, depth);
    },
    sign > 0,
  );
  const lip = p.darkRim ? graphite : alloy;
  const cylinder = (material: Material, r: number, to: number, depth: number, step = 0) =>
    shell.patch(
      material,
      1,
      36,
      (u, v) => ring(mix(r, to, u) * radius, v * tau, depth + step * u),
      sign < 0,
    );
  cylinder(rubber, 0, 0.718, -0.06);
  cylinder(graphite, 0.213, 0.52, -0.052);
  if (p.calipers) {
    cylinder(trim, 0.17, 0.309, -0.051);
    // Calipers face the centre of the wheelbase on opposite axles.
    const angle = center > 0 ? -Math.PI / 2 : Math.PI / 2;
    shell.patch(
      blue,
      2,
      6,
      (u, v) => ring((0.335 + 0.231 * u) * radius, angle + (v - 0.5) * 0.782, -0.039),
      sign < 0,
    );
  } else cylinder(rubber, 0.17, 0.61, -0.051);
  cylinder(trim, 0.665, 0.672, -0.06, 0.051);
  if (p.machinedRim) cylinder(lip, 0.706, 0.753, -0.004, 0.009);
  else cylinder(lip, 0.656, 0.719, -0.012, 0.011);
  cylinder(trim, p.machinedRim ? 0.749 : 0.716, 0.787, -0.006, 0.001);
  cylinder(graphite, 0.787, 0.798, -0.006, 0.005);
  for (let i = 0; i < spokes; i++) {
    const angle = (i * tau) / spokes;
    const c = Math.cos(angle),
      s = Math.sin(angle);
    for (const [index, facet] of p.facets.entries()) {
      shell.patch(
        { alloy, graphite, trim }[facet.finish],
        facet.edges.length - 1,
        2,
        (u, v) => {
          const [left, y0, right, y1] = facet.edges[Math.round(u * (facet.edges.length - 1))];
          const z = p.machinedRim ? -mix(right, left, v) : mix(left, right, v);
          const y = p.machinedRim ? mix(y1, y0, v) : mix(y0, y1, v);
          // Recess the dark pockets below the straight diamond-cut spokes.
          const depth = p.machinedRim
            ? (facet.finish === "trim" ? -0.013 : 0.01 + index * 0.001) + 0.004 * v - 0.009 * u
            : 0.002 + index * 0.003 + 0.018 * Math.sin(Math.PI * u) + 0.008 * (1 - v) - 0.009 * u;
          const twist = index === 0 ? p.spokeTwist * (v - 0.62) * Math.sin(Math.PI * u) : 0;
          return [
            sign * (outer + depth + twist),
            radius * (1 + y * c - z * s),
            center + radius * (z * c + y * s),
          ];
        },
        sign < 0,
      );
    }
  }
  cylinder(trim, 0, 0.161, 0.017, 0.007);
  cylinder(lip, 0.096, 0.134, 0.025, -0.002);
  cylinder(graphite, 0, 0.096, 0.022, 0.004);
}

// Swept painted cap, black lower lip and recessed mirror glass. The stem
// ends under the cap, leaving its outer edge as the widest point of the car.
function juniperMirror(shell: Coachwork, p: Profile, sign: number, finish: Material) {
  const {
    center: [anchor, y, z],
    mount,
  } = p.mirror(sign);
  const x = sign * anchor;
  const rim = [
    [-0.095, -0.037],
    [-0.085, -0.058],
    [0.077, -0.057],
    [0.089, -0.042],
    [0.0985, -0.018],
    [0.089, 0.018],
    [0.062, 0.04],
    [-0.048, 0.069],
    [-0.077, 0.065],
    [-0.09, 0.052],
    [-0.095, -0.037],
  ];
  const section = (i: number, scale: number, depth: number): Point => {
    const [dx, dy] = rim[i];
    return [sign * (x + dx * scale), y + dy * scale, z + depth - 0.175 * dx * scale];
  };
  const n = rim.length - 1;
  shell.patch(
    finish,
    5,
    n,
    (u, v) => {
      const a = (u * Math.PI) / 2;
      return section(Math.round(n * v), Math.sin(a), 0.146 * Math.cos(a) - 0.063);
    },
    sign < 0,
  );
  shell.patch(
    trim,
    1,
    n,
    (u, v) => section(Math.round(n * v), 1 - u * 0.129, -0.063 - 0.009 * u),
    sign < 0,
  );
  shell.patch(mirrorGlass, 1, n, (u, v) => section(Math.round(n * v), 0.871 * u, -0.072), sign > 0);
  shell.line(trim, [mount, [sign * x, y - 0.051, z]], 0.026);
  shell.line(
    trim,
    stations(3, (v) => section(Math.round(3 * v), 1, -0.047)),
    0.011,
  );
}

// A swept cap and a dark lower shell meet at the indicator. The back
// faces slightly inwards, with a convex mirror inside the retaining rim.
function wingMirror(shell: Coachwork, p: Profile, sign: number, finish: Material) {
  const { mount, center } = p.mirror(sign);
  const [x, y, z] = center;
  shell.line(trim, [mount, [x - sign * 0.078, y - 0.042, z + 0.019], center], 0.033);
  const rounded = (n: number) => Math.sign(n) * Math.abs(n) ** 0.74;
  const pod = (angle: number, scale: number, depth: number): Point => {
    const span = scale * rounded(Math.cos(angle));
    return [
      x + sign * span * 0.1165,
      y + 0.059 * scale * rounded(Math.sin(angle)) + 0.009 * span,
      z - 0.061 - 0.039 * span + depth,
    ];
  };
  for (const half of [0, 1]) {
    shell.patch(
      half ? trim : finish,
      5,
      10,
      (u, v) => {
        const t = (u * Math.PI) / 2;
        return pod((v + half) * Math.PI, Math.cos(t), 0.145 * Math.sin(t));
      },
      sign > 0,
    );
  }
  shell.line(
    lens,
    stations(10, (u) => {
      const angle = 0.34 + 2.21 * u;
      return pod(0, Math.cos(angle), 0.146 * Math.sin(angle));
    }),
    0.006,
  );
  shell.patch(trim, 1, 20, (u, v) => pod(tau * v, 1 - u * 0.125, -0.009 * u), sign < 0);
  shell.patch(
    mirrorGlass,
    3,
    20,
    (u, v) => pod(tau * v, u * 0.875, -0.013 + 0.004 * u ** 2),
    sign > 0,
  );
}

function flanks(shell: Coachwork, frame: Group, p: Profile, finish: Material) {
  const { arch, axles, half, radius, width } = p;
  const [back, front] = axles;
  const well = (center: number, u: number, r = arch): Point => {
    const angle = u * Math.PI;
    return [0, radius + r * Math.sin(angle), center - r * Math.cos(angle)];
  };
  // Follow the wheel openings including the vertical returns at bumper level.
  const path: Point[] = [];
  // Hide the short ramp into each opening under the painted arch lip.
  const ramp = p.archRamp;
  let from = -half;
  for (const center of axles) {
    path.push(
      ...stations(12, (t) => [0, 0, mix(from, center - arch - ramp, t)]),
      ...stations(20, (t) => well(center, t)),
    );
    from = center + arch + ramp;
  }
  path.push(...stations(12, (t) => [0, 0, mix(from, half, t)]));
  const flank = (u: number, v: number) => {
    const [, y, z] = path[Math.round(v * (path.length - 1))];
    const t = z / half;
    if (!ramp) {
      // Separate the two samples at each vertical wheel-arch return as
      // they rise, so their surface normals converge smoothly at the belt.
      const axle = z < (front + back) / 2 ? back : front;
      const offset = z - axle;
      const spread = y
        ? (arch - 0.032) * (2 / Math.PI) * Math.asin(Math.max(-1, Math.min(1, offset / arch))) -
          offset
        : 0.032 * Math.sign(offset) * Math.max(0, 1 - (Math.abs(offset) - arch) / 0.213);
      const station = t + (spread * u) / half;
      return { t: station, y: mix(y || p.base(t), p.waist(station), u) };
    }
    return { t, y: mix(y || p.base(t), p.waist(t), u) };
  };
  for (const sign of sides) {
    shell.patch(
      finish,
      20,
      path.length - 1,
      (u, v) => {
        const { t, y } = flank(u, v);
        return p.sideAt(sign, t, y);
      },
      sign < 0,
      (u, v) => {
        const { t, y } = flank(u, v);
        return p.sideShade(t, y);
      },
    );
    for (const center of axles) {
      wheel(shell, p, sign, center);
      const cladding = p.cladding;
      const moulding = cladding ? 0.052 : 0.035;
      // The lip rolls in towards the tyre below the hub. Close the wheel
      // well behind it so the ground cannot shine through at low angles.
      shell.patch(
        rubber,
        1,
        1,
        (u, v) => [sign * (width / 2 - 0.276), mix(p.sill, radius, u), center + arch * (2 * v - 1)],
        sign < 0,
      );
      shell.patch(
        cladding ? trim : finish,
        20,
        3,
        (u, v) => {
          const [, y, z] = well(center, u, arch + v * moulding);
          return p.sideAt(sign, z / half, y, 0.006 + 0.009 * Math.sin(v * Math.PI));
        },
        sign > 0,
      );
      for (const end of sides) {
        const edge = (u: number, v: number) => {
          const height = mix(p.base((center + end * arch) / half), radius, u);
          const roll = 0.103 * (1 - u) ** 2;
          const t = (center + end * (arch + v * moulding - roll * (1 - v))) / half;
          return p.sideAt(sign, t, height, 0.006 + 0.009 * Math.sin(v * Math.PI));
        };
        shell.patch(cladding ? trim : finish, 6, 3, edge, end * sign < 0);
        shell.patch(
          rubber,
          6,
          1,
          (u, v) => {
            const [x, y, z] = edge(u, 0);
            return [mix(x, sign * (width / 2 - 0.274), v), y, z];
          },
          end * sign > 0,
        );
      }
      shell.patch(
        rubber,
        20,
        1,
        (u, v) => {
          const [, y, z] = well(center, u);
          const edge = p.sideAt(sign, z / half, y);
          edge[0] = mix(edge[0], sign * (width / 2 - 0.274), v);
          return edge;
        },
        sign < 0,
      );
      shell.patch(
        rubber,
        1,
        20,
        (u, v) => [
          sign * (width / 2 - 0.274),
          radius + u * arch * Math.sin(v * Math.PI),
          center - u * arch * Math.cos(v * Math.PI),
        ],
        sign < 0,
      );
    }
    shell.patch(
      p.rockerFinish === "alloy" ? alloy : trim,
      5,
      20,
      (u, v) => p.rocker(sign, v, u),
      sign < 0,
    );
    const { sillInsert, blade, repeater } = p;
    if (sillInsert) shell.patch(graphite, 4, 20, (u, v) => sillInsert(sign, v, u), sign < 0);
    shell.line(
      finish,
      stations(27, (t) => p.shoulder(sign, t)),
      p.shoulderRadius,
    );
    if (blade) shell.patch(graphite, 12, 2, (u, v) => blade(sign, u, v), sign > 0);
    if (p.skirtTrim)
      shell.line(
        alloy,
        stations(10, (u) => p.rocker(sign, u, 1)),
        0.012,
      );
    for (const i of [0, 1, 2])
      shell.line(
        trim,
        stations(15, (u) => p.seam(sign, i, u)),
        0.005,
      );
    for (const i of [0, 1]) {
      if (p.handles === "recessed") {
        shell.patch(trim, 8, 3, (u, v) => p.handle(sign, i, u, v), sign > 0);
        shell.patch(
          finish,
          8,
          2,
          (u, v) => {
            const point = p.handle(sign, i, 0.046 + 0.908 * u, 0.541 + 0.403 * v);
            point[0] += sign * 0.006;
            return point;
          },
          sign > 0,
        );
        continue;
      }
      shell.line(
        trim,
        stations(5, (u) => p.handle(sign, i, u)),
        0.02,
      );
      const flush = p.handles === "flush";
      if (p.handles !== "black")
        shell.line(
          flush ? finish : alloy,
          stations(5, (u) => {
            const point = p.handle(sign, i, flush ? 0.056 + 0.888 * u : u);
            point[0] += sign * (flush ? 0.012 : 0.019);
            return point;
          }),
          0.012,
        );
    }
    if (repeater) shell.patch(trim, 3, 1, (u, v) => repeater(sign, u, v), sign < 0);
    if (p.slimMirrors) juniperMirror(shell, p, sign, finish);
    else wingMirror(shell, p, sign, finish);
  }
  // Inset the floor only in the wheel wells so no daylight shows between
  // the valances and the undertray when the camera is low.
  for (const [a, b, inset] of [
    [-half, back - arch, 0],
    [back - arch, back + arch, -0.263],
    [back + arch, front - arch, 0],
    [front - arch, front + arch, -0.263],
    [front + arch, half, 0],
  ])
    shell.patch(rubber, 6, 8, (u, v) => p.side(v * 2 - 1, mix(a, b, u) / half, 0, inset), true);
}

function cabin(shell: Coachwork, frame: Group, p: Profile, finish: Material, glass: Material) {
  const { rear, roofBack, roofFront, front, deck, windowAt, width, half, height } = p;
  const canopy = p.roof === "glass" ? glass : p.roof === "paint" ? finish : trim;
  const upholstery = p.fastback ? leather : seats;
  // Coincident samples along the glass, roof and pillars keep the joins closed.
  const spans: [number, number, number, Material][] = [
    [-1, rear, 5, p.darkHatch ? trim : finish],
    [rear, roofBack, 8, glass],
    [roofBack, roofFront, 12, canopy],
    [roofFront, front, 10, glass],
    [front, 1, 14, finish],
  ];
  for (const [a, b, n, material] of spans) {
    const pane = a >= rear && b <= front;
    shell.patch(material, n, 20, (u, v) => {
      const t = mix(a, b, u);
      return deck(t, (v * 2 - 1) * (pane ? p.glassWidth(t) : 1));
    });
    if (a < rear || b > front) continue;
    for (const sign of sides) {
      if (p.fastback || a === rear)
        shell.patch(
          p.darkHatch ? trim : finish,
          n,
          4,
          (u, v) => {
            const t = mix(a, b, u);
            return deck(t, sign * mix(p.glassWidth(t), 1, v));
          },
          sign < 0,
        );
      shell.patch(glass, 4, n, (u, v) => windowAt(sign, mix(a, b, v), u), sign < 0);
      const gutter = stations(n, (t) => deck(mix(a, b, t), sign));
      shell.line(p.fastback ? finish : trim, gutter, p.fastback ? 0.017 : 0.023);
      if (!p.fastback && (!p.darkHatch || a !== rear))
        shell.line(
          alloy,
          gutter.map(([x, y, z]) => [x + sign * 0.02, y + 0.008, z]),
          0.017,
        );
    }
  }
  for (const sign of sides)
    shell.line(
      trim,
      stations(32, (t) => p.windowSill(sign, t)),
      0.016,
    );
  for (const t of [rear, roofBack, roofFront, front]) {
    shell.line(
      trim,
      stations(20, (v) => deck(t, (v * 2 - 1) * p.glassWidth(t))),
      0.008,
    );
  }
  if (p.aerial) shell.patch(trim, 10, 6, p.aerial, true);
  if (p.spoilerStyle !== "none") {
    shell.patch(trim, 3, 16, p.spoiler, true);
    shell.patch(trim, 1, 16, (u, v) => {
      const top = p.spoiler(u, v);
      top[1] -= 0.024;
      return top;
    });
    shell.line(
      trim,
      stations(16, (v) => p.spoiler(1, v)),
      0.023,
    );
    shell.line(
      tail,
      stations(8, (v) => {
        const led = p.spoiler(1, 0.277 + 0.446 * v);
        led[2] -= 0.023;
        return led;
      }),
      0.012,
    );
    if (p.spoilerStyle === "wing") {
      shell.patch(trim, 3, 32, p.wingBase);
      shell.patch(trim, 3, 24, p.bootLip, true);
      shell.line(
        trim,
        stations(24, (v) => p.bootLip(1, v)),
        0.021,
      );
    }
  }
  if (p.spoilerStyle === "roof") {
    shell.line(
      trim,
      stations(9, (t) => deck(rear + 0.03 + 0.005 * t, 0.074 + 0.577 * t, 0.032)),
      0.014,
    );
    shell.line(trim, [deck(rear, 0, 0.019), deck(rear + 0.033, 0.31, 0.034)], 0.019);
  }
  const { fin: antenna, sail } = p;
  if (antenna) {
    // Fin antenna over the cargo bay, with two sloping end faces.
    for (const sign of sides) {
      shell.patch(trim, 1, 1, (u, v) => antenna(u, v, sign), sign > 0);
      shell.patch(trim, 1, 1, (u, v) => antenna((sign + 1) / 2, v, 2 * u - 1), sign < 0);
    }
    shell.patch(trim, 1, 1, (u, v) => antenna(u, 1, 2 * v - 1));
  }
  for (const sign of sides) {
    shell.patch(finish, 12, 12, (u, v) => p.pillar(sign, u, v), sign > 0);
    if (sail) shell.patch(trim, 3, 5, (u, v) => sail(sign, u, v), sign < 0);
    const fin = p.spoilerFin;
    if (fin) shell.patch(trim, 6, 2, (u, v) => fin(sign, u, v), sign < 0);
    if (p.spoilerStyle !== "none") {
      shell.line(
        trim,
        stations(7, (u) => {
          const lip = p.spoiler(u, (sign + 1) / 2);
          lip[1] -= 0.012;
          return lip;
        }),
        0.014,
      );
    }
    shell.line(
      trim,
      stations(6, (t) => p.pillar(sign, 1, t)),
      0.013,
    );
    shell.patch(
      trim,
      4,
      2,
      (u, v) => windowAt(sign, p.post - 0.024 + 0.048 * v - 0.028 * u, u, 0.012),
      sign < 0,
    );
    shell.line(
      trim,
      stations(5, (u) => p.quarter(sign, u)),
      p.quarterWidth,
    );
    const divider = p.rearDivider;
    if (divider)
      shell.line(
        trim,
        stations(5, (v) => divider.point(sign, v)),
        divider.width,
      );
    if (p.rails) {
      const rail = stations(14, (u) => p.rail(sign, u));
      shell.patch(
        trim,
        14,
        1,
        (u, v) => {
          const [x, y, z] = p.rail(sign, u);
          return [x + 0.012 * sign, y - 0.041 * v, z];
        },
        sign < 0,
      );
      shell.line(trim, rail, 0.026);
      shell.line(
        alloy,
        rail.map(([x, y, z]) => [x + sign * 0.008, y + 0.017, z]),
        0.019,
      );
    }
    shell.line(
      trim,
      stations(8, (v) => deck(front - 0.053 + 0.013 * v, sign * 0.453 + 0.4 * (2 * v - 1), 0.012)),
      0.011,
    );
    // Inside faces remain visible through the glazing from the opposite side.
    shell.patch(
      trim,
      3,
      10,
      (u, v) => p.side(sign, mix(rear, front, v), mix(0.24, 1, u), -0.058),
      sign > 0,
    );
    for (const z of [-0.876, 0.082]) {
      const seatX = sign * width * 0.215;
      mesh(frame, backrest, upholstery, [seatX, height - 0.615, z]).rotation.x = -0.169;
      mesh(frame, headrest, upholstery, [seatX, height - 0.322, z - 0.052]);
    }
  }
  const parcelShelf = rear * half + 0.205;
  box(
    frame,
    trim,
    [width * 0.71, 0.155, -parcelShelf - 0.93],
    [0, p.waist(rear) - 0.128, (parcelShelf - 0.93) / 2],
  );
  box(frame, trim, [1.34, 0.213, half * 1.52], [0, 0.32, 0]);
  box(
    frame,
    trim,
    [width * 0.808, 0.176, 0.39],
    [0, p.waist(front) - 0.086, half * front - 0.196],
  ).rotation.x = 0.12;
  const screenZ = half * front - 0.41;
  const screenY = p.waist(front) - 0.015;
  box(frame, trim, [p.fastback ? 0.354 : 0.28, 0.202, 0.029], [0, screenY, screenZ]).rotation.x =
    0.24;
  const steering: Point = [-0.39, height - 0.616, half * front - 0.549];
  shell.line(trim, [steering, [-0.39, steering[1] - 0.12, steering[2] + 0.22]], 0.056);
  for (const sign of sides) {
    shell.line(trim, [steering, [steering[0] + sign * 0.175, steering[1], steering[2]]], 0.026);
  }
  shell.line(
    trim,
    stations(20, (t) => [
      steering[0] + 0.175 * Math.cos(t * tau),
      steering[1] + 0.143 * Math.sin(t * tau),
      steering[2] - 0.07 * Math.sin(t * tau),
    ]),
    0.024,
  );
}

function ends(shell: Coachwork, frame: Group, p: Profile, finish: Material) {
  const finishes = { trim, rubber, alloy, lens, tail };
  for (const end of sides) {
    shell.patch(
      finish,
      20,
      20,
      (u, v) => p.face(end, 2 * u - 1, v),
      end < 0,
      (u, v) => p.faceShade(end, 2 * u - 1, v),
    );
    const { panels, beads, plate } = fascia(p, end);
    for (const panel of panels)
      shell.patch(finishes[panel.finish], panel.rows, panel.columns, panel.sample, panel.flip);
    for (const bead of beads) shell.line(finishes[bead.finish], bead.points, bead.radius);

    const mount = (material: Material, w: number, h: number, lift: number, x = 0) =>
      shell.patch(material, 1, 1, (u, v) => [
        end * (x + (u - 0.5) * w),
        plate[1] + (v - 0.5) * h,
        plate[2] + end * lift,
      ]);
    box(frame, trim, [0.548, 0.139, 0.055], [0, plate[1], plate[2] - end * 0.028]);
    mount(ceramic, 0.52, 0.111, 0.004);
    mount(blue, 0.048, 0.111, 0.008, -0.231);
  }
}

/** Park one configured EV, leaving the cable and bollard to the driveway. */
export function car(scene: Group, x: number, index: number, plan: Layout, glass: Material): void {
  const { paint, body } = plan.cars[index];
  const p = profile(body);
  const frame = group(scene, [x, parkingHeight, plan.carZ]);
  const finish = new MeshPhysicalMaterial({
    color: paint,
    roughness: 0.265,
    metalness: 0.37,
    clearcoat: 1,
    clearcoatRoughness: 0.16,
  });
  const windows = glass instanceof MeshPhysicalMaterial ? glass.clone() : glass;
  if (windows instanceof MeshPhysicalMaterial) {
    windows.envMap = null;
    windows.envMapIntensity = 1;
    windows.color.set(0x324657);
    windows.thickness = 0.043;
    windows.transmission = 0.77;
  }
  const shell = new Coachwork();
  flanks(shell, frame, p, finish);
  cabin(shell, frame, p, finish, windows);
  ends(shell, frame, p, finish);
  for (const drift of p.drifts(snowCover(plan.weather))) shell.patch(ice, 15, 20, drift);
  const port = chargePort(plan, index);
  const { sign, plugged } = port;
  const socket = (u: number, v: number, lift = 0) =>
    p.sideAt(sign, port.station + (0.177 * (u - 0.5)) / p.half, port.y + 0.143 * (v - 0.5), lift);
  const round = p.roundPort?.(sign, plugged);
  if (round) {
    shell.patch(trim, 8, 8, round.recess, sign > 0);
    shell.patch(finish, 8, 8, round.cover, sign > 0);
    if (plugged) shell.patch(trim, 8, 8, round.underside, sign < 0);
  } else shell.patch(trim, 4, 4, (u, v) => socket(u, v, 0.01), sign > 0);
  if (plugged && !round) {
    const [x, y, z] = socket(0.5, 1, 0.01);
    const angle = -sign * 0.91;
    const flap = box(
      frame,
      finish,
      [0.02, 0.139, 0.172],
      [x - 0.0695 * Math.sin(angle), y + 0.0695 * Math.cos(angle), z],
    );
    flap.rotation.z = angle;
  } else if (!round) {
    shell.patch(
      finish,
      4,
      4,
      (u, v) => socket(0.044 + 0.912 * u, 0.051 + 0.898 * v, 0.014),
      sign > 0,
    );
  }
  shell.attach(frame, windows);
}
