/** Rooted branches, crowns and garden borders. All distances are in metres. */
import {
  BufferGeometry,
  Color,
  CylinderGeometry,
  DoubleSide,
  Float32BufferAttribute,
  Group,
  InstancedMesh,
  Object3D,
  OctahedronGeometry,
  Vector3,
  type Material,
} from "three/webgpu";
import { snowCover, type Layout, type Motion } from "./layout";
import { detail, randomSequence, surface } from "./materials";
import type { Tree } from "./planting";
import { downwind, gust } from "./wind";

export type Bed = { x: number; z: number; radius: number };

const turn = Math.PI * 2;
const up = new Vector3(0, 1, 0);
const snowWhite = new Color(0xf1f6fc);

// Four folded leaves sharing one stem cost eight triangles per spray.
function spray() {
  const canopy = new BufferGeometry();
  const tips: number[] = [];
  for (let i = 0; i < 4; i++) {
    const a = (turn * i) / 4;
    const x = Math.cos(a),
      z = Math.sin(a);
    const y = [0.6, 0.12, -0.36, -0.2][i];
    const join = [0, 0, 0];
    const left = [x * 0.4 + z * 0.45, 0.06 + y * 0.5, z * 0.4 - x * 0.45];
    const right = [x * 0.65 - z * 0.35, -0.1 + y * 0.5, z * 0.65 + x * 0.35];
    const point = [x * 1.14, y, z * 1.14];
    tips.push(...join, ...left, ...point, ...point, ...right, ...join);
  }
  canopy.setAttribute("position", new Float32BufferAttribute(tips, 3));
  canopy.computeVertexNormals();
  return canopy;
}

export function foliage(plot: Group, plan: Layout, trees: Tree[], motions: Motion[]) {
  const { season, weather } = plan;
  const winter = season === "winter";
  const autumn = season === "autumn";
  const snow = snowCover(weather);
  const wind = downwind(weather);
  const random = randomSequence();
  // Keep the frame of the tree identical when it sheds its leaves.
  const structure = randomSequence();
  const leaf = new Object3D();
  const color = new Color();
  const shape = new OctahedronGeometry();
  const finish = surface(0xffffff);
  const canopy = spray();
  const forest = surface(0xffffff);
  forest.side = DoubleSide;
  const branch = new CylinderGeometry(0.7, 1, 1, 6);
  const bark = detail(surface(0xffffff), "bark");

  // A shear bends the entire stand in proportion to height above the roots.
  // Only the transforms change each frame, never the many thousands of instances.
  function layer(
    capacity: number,
    flex: number,
    lag: number,
    base = 0,
    geometry: BufferGeometry = shape,
    material: Material = finish,
  ) {
    if (!capacity) return () => {};
    const plants = new InstancedMesh(geometry, material, capacity);
    plants.castShadow = plants.receiveShadow = true;
    plants.matrixAutoUpdate = false;
    plants.count = 0;
    plot.add(plants);
    function bend(t: number, current = weather) {
      const flow = current === weather ? wind : downwind(current);
      const phase = t - lag;
      const push = flex * (gust(phase) + 0.18 * Math.sin(4.3 * phase));
      const tremor = flex * 0.069 * Math.sin(1.63 * phase + lag * 4);
      const x = flow.x * push + tremor;
      const z = flow.z * push + tremor * 0.46;
      plants.matrix.makeShear(0, 0, x, z, 0, 0).setPosition(-base * x, 0, -base * z);
      plants.matrixWorldNeedsUpdate = true;
    }
    bend(0);
    motions.push(bend);
    return (cover = 0) => {
      if (snow && cover > 0) color.lerp(snowWhite, Math.min(1, cover));
      leaf.updateMatrix();
      plants.setMatrixAt(plants.count, leaf.matrix);
      plants.setColorAt(plants.count++, color);
    };
  }

  const tiers = 14,
    arms = 11,
    spraysPerArm = 5,
    boughs = 13;
  const spraysPerBough = (tree: Tree) => (tree.evergreen ? 61 : winter ? 0 : 100);

  // The gust reaches the two sides at slightly different times. Fine sprays
  // respond ahead of the heavier timber, grasses bend more than the shrubs.
  function stand(timbers: Tree[]) {
    if (!timbers.length) return;
    const lag =
      (timbers.reduce((sum, tree) => sum + tree.x * wind.x + tree.z * wind.z, 0) * 0.04) /
      timbers.length;
    const capacity = timbers.reduce(
      (n, tree) =>
        n +
        (tree.traits.form === "tiered"
          ? tiers * arms * spraysPerArm
          : boughs * spraysPerBough(tree)),
      0,
    );
    const crown = layer(capacity, 0.058, lag, 0, canopy, forest);
    // Winter birches are the largest frame with 133 trunk, twig and bark pieces.
    const wood = layer(timbers.length * 140, 0.05, lag + 0.065, 0, branch, bark);

    function limb(start: Vector3, end: Vector3, radius: number, tone: number) {
      const shaft = end.clone().sub(start);
      leaf.position.lerpVectors(start, end, 0.5);
      leaf.scale.set(radius, shaft.length() + radius * 0.42, radius);
      leaf.quaternion.setFromUnitVectors(up, shaft.normalize());
      color.setHex(tone);
      wood();
    }

    function whorl(tree: Tree, base: Vector3, angle: number, f: number, radius: number) {
      const { species, height, spread, hue } = tree;
      const trunk = tree.traits.bark;
      // Flat fans with raised tips on a silver fir, a trailing fringe on a spruce.
      const fir = species === "fir";
      const span = spread * (1 - 0.91 * f) ** (fir ? 0.71 : 0.94);
      for (let arm = 0; arm < arms; arm++) {
        const a = angle + (arm * turn) / arms + random() * 0.24;
        const length = span * (0.71 + random() * 0.49);
        const droop = fir ? 0.12 + random() * 0.07 : 0.29 + random() * 0.28;
        const lift = (d: number) => base.y + length * (d * d * (fir ? 0.22 : 0.12) - droop * d);
        if (arm % 3 === 0 && f < 0.7)
          limb(
            base,
            new Vector3(
              base.x + Math.sin(a) * length * 0.73,
              lift(0.73),
              base.z + Math.cos(a) * length * 0.73,
            ),
            radius * 0.24,
            trunk,
          );
        for (let j = 0; j < spraysPerArm; j++) {
          const d = 0.14 + 0.18 * j + random() * 0.05;
          leaf.position.set(
            base.x + Math.sin(a) * length * d,
            lift(d) + height * 0.03 * (random() - 0.5),
            base.z + Math.cos(a) * length * d,
          );
          leaf.rotation.set(
            droop - (fir ? 0.51 : 0.29) * d + random() * 0.2,
            a,
            random() * 0.5 - 0.25,
            "YXZ",
          );
          leaf.scale.set(span * (0.32 - d * 0.16), height * (0.086 - d * 0.064), length * 0.34);
          color.setHSL(
            hue + random() * 0.042,
            0.32 + random() * 0.22,
            tree.traits.lightness + f * 0.039 + random() * 0.058 + d * 0.032,
          );
          crown((snow + random() * 0.71 - 0.68) * 1.74);
        }
      }
    }

    function fillBough(tree: Tree, tip: Vector3) {
      const { traits, spread, height, hue, blossom, evergreen } = tree;
      if (traits.form === "tiered") return;
      const width = spread * traits.spread * (0.85 + random() * 0.32);
      const depth = height * traits.depth;
      const bronze = !evergreen && (autumn || hue > 0.9);
      for (let j = 0; j < spraysPerBough(tree); j++) {
        const a = random() * turn;
        const y = random() * 2 - 1;
        const distance = width * Math.sqrt((1 - y * y) * random());
        const trail = traits.form === "weeping" && j % 4 === 0;
        const size = width * (0.15 + random() * 0.18);
        leaf.position.set(
          tip.x + distance * Math.cos(a),
          tip.y + depth * y - (trail ? 0.42 * distance : 0),
          tip.z + distance * Math.sin(a),
        );
        leaf.rotation.set(trail ? 1.26 : random() * 0.74, a, random() * 0.7, "YXZ");
        leaf.scale.set(size, size * (evergreen ? 0.47 : 0.81), size * (trail ? 2.16 : 1.31));
        color.setHSL(
          hue + random() * (bronze ? 0.054 : 0.042) - 0.018,
          (bronze ? 0.78 : evergreen ? 0.34 : 0.47) + 0.19 * random(),
          (bronze ? 0.195 : traits.lightness) + 0.048 * y + random() * 0.132,
        );
        if (blossom && y > -0.67) {
          color
            .setHex(j % 4 ? 0xffb6cd : 0xffefd9)
            .multiplyScalar(0.76 + 0.24 * y + 0.24 * random());
        }
        crown((y + snow - 0.75) * 2.1);
      }
    }

    for (const tree of timbers) {
      const { traits, x, z, height, spread, evergreen } = tree;
      const birch = traits.form === "weeping";
      const cherry = traits.form === "vase";
      const oak = traits.form === "spreading";
      const pine = traits.form === "flat";
      const layered = traits.form === "tiered";
      const heading = structure() * turn;
      const radius = height * (birch ? 0.018 : oak ? 0.04 : 0.027);
      const trunk = tree.traits.bark;
      const lean = (layered ? 0.07 : pine ? 0.33 : 0.22) * spread;
      function stem(f: number) {
        const bend = heading + (pine || oak ? 1.14 : 0.46) * Math.sin(f * 7);
        return new Vector3(
          x + Math.cos(bend) * f * lean,
          height * f,
          z + Math.sin(bend) * f * lean,
        );
      }

      // Flared roots, then a leaning trunk. Lower white bark is flecked with
      // dark lenticels on birches. Each new limb begins on an actual trunk joint.
      const foot = stem(0);
      for (let i = 0; i < 4; i++) {
        const a = heading + (i * turn) / 4;
        limb(
          new Vector3(x + radius * 1.72 * Math.cos(a), 0, z + radius * 1.72 * Math.sin(a)),
          stem(0.064),
          radius * 0.57,
          trunk,
        );
      }
      const start = layered ? 0.24 : pine ? 0.47 : cherry ? 0.22 : 0.29;
      let base = stem(start);
      limb(foot, base, radius, trunk);
      if (birch) {
        for (let i = 1; i < 13; i++) {
          const mark = foot.clone().lerp(base, i / 13);
          const angle = heading + i * 2.4;
          const depth = radius * (1 - 0.3 * (i / 13));
          mark.x += depth * 0.9 * Math.sin(angle);
          mark.z += depth * 0.9 * Math.cos(angle);
          leaf.position.copy(mark);
          leaf.rotation.set(0, angle, 0.13, "YXZ");
          leaf.scale.set(depth * 0.83, 0.029 + random() * 0.03, depth * 0.32);
          color.setHex(0x453e33);
          wood();
        }
      }
      const count = layered ? tiers : boughs;
      for (let i = 0; i < count; i++) {
        const f = i / (count - 1);
        const angle = heading + i * 2.4 + structure() * 0.78;
        const top = layered ? 0.971 : pine ? 0.86 : 0.76;
        const knot = stem(start + (top - start) * f);
        if (i > 0) limb(base, knot, radius * (0.82 - 0.65 * f), trunk);
        base = knot;
        if (layered) {
          whorl(tree, base, angle, f, radius);
          continue;
        }

        // Scots pine carries open, flat pads on a long russet trunk. Oaks
        // spread on crooked boughs, maples taper, cherries fork low in a vase.
        const taper = birch ? 0.71 : pine || cherry ? 0.44 : 0.55;
        const reach = spread * (0.72 - f ** (oak ? 2 : 1) * taper + structure() * 0.17);
        const rise = pine ? 0.62 + f * 0.294 : 0.47 + f * 0.394;
        const tip = new Vector3(
          base.x + Math.cos(angle) * reach,
          height * (rise + structure() * 0.072),
          base.z + Math.sin(angle) * reach,
        );
        const fork = base.clone().lerp(tip, 0.58);
        const offset = (oak || cherry ? 0.35 : 0.17) * spread * (structure() - 0.5);
        fork.x += Math.sin(angle) * offset;
        fork.z -= Math.cos(angle) * offset;
        fork.y += birch ? 0.22 : -structure() * 0.16;
        const thickness = radius * (0.44 - f * 0.23);
        const twig = birch ? 0x836954 : trunk;
        limb(base, fork, thickness, trunk);
        limb(fork, tip, thickness * 0.71, twig);
        for (const sign of [-1, 1]) {
          const end = tip
            .clone()
            .add(
              new Vector3(
                Math.cos(angle + sign * 1.67) * spread * 0.26,
                height * (0.011 + structure() * 0.047),
                Math.sin(angle + sign * 1.67) * spread * 0.26,
              ),
            );
          limb(fork, end, thickness * 0.56, twig);
          if (winter && !evergreen) {
            for (const side of [-1, 1]) {
              const a = angle + sign + side * 0.93;
              const extension = end
                .clone()
                .add(
                  new Vector3(
                    Math.cos(a) * 0.21,
                    birch ? -0.5 : 0.16 + random() * 0.31,
                    Math.sin(a) * 0.21,
                  ),
                );
              limb(end, extension, 0.018, twig);
            }
          }
        }
        if (winter && !evergreen) continue;
        fillBough(tree, tip);
      }
    }
  }

  stand(trees.filter((tree) => tree.x < 0));
  stand(trees.filter((tree) => tree.x >= 0));

  const beds: Bed[] = [];
  const shrubs = layer(7600, 0.099, 0.08, 0, canopy, forest);
  const grasses = layer(4300, 0.31, -0.04);
  const boxes = layer(plan.shape === "house" ? 320 : 0, 0.14, 0, 3.93, canopy, forest);

  function cluster(
    center: Vector3,
    radius: number,
    height: number,
    count: number,
    hue: number,
    bloom = 0,
  ) {
    const add = center.y > 3 ? boxes : shrubs;
    const bronze = autumn && hue < 0.24;
    for (let i = 0; i < count; i++) {
      const angle = random() * turn;
      const y = random() * 2 - 1;
      const distance = radius * Math.sqrt((1 - y * y) * random());
      const size = radius * (0.16 + random() * 0.22);
      leaf.position
        .set(Math.cos(angle) * distance, height * y, Math.sin(angle) * distance)
        .add(center);
      leaf.rotation.set(random(), angle, random());
      leaf.scale.set(size, size * 0.73, size * 1.36);
      color.setHSL(
        (bronze ? 0.046 : hue) + random() * 0.064,
        (bronze ? 0.69 : winter ? 0.22 : 0.42) + 0.25 * random(),
        0.096 + 0.051 * y + random() * 0.13,
      );
      if (bloom && y > 0.03 && i % (winter ? 5 : 3) === 0) {
        color.setHex(winter ? 0xd33928 : autumn ? 0xd77024 : i % 4 ? bloom : 0xfff0df);
        leaf.scale.multiplyScalar(winter ? 0.46 : 0.86);
      }
      add((y + snow - 0.67) * 2.1);
    }
  }
  function bush(x: number, z: number, radius: number, flower = 0, hue = 0.21) {
    beds.push({ x, z, radius });
    const h = radius * (0.61 + random() * 0.32);
    cluster(new Vector3(x, h * 0.86, z), radius, h, 84, hue, flower);
  }
  function grass(x: number, z: number, scale = 1) {
    for (let i = 0; i < 22; i++) {
      const angle = random() * turn;
      const height = scale * (0.19 + random() * 0.32);
      const bend = random() * 0.91;
      const reach = Math.sin(bend) * height * 0.73;
      leaf.position.set(
        x + Math.sin(angle) * reach,
        height * Math.cos(bend) * 0.45,
        z + Math.cos(angle) * reach,
      );
      leaf.rotation.set(bend, angle, 0, "YXZ");
      leaf.scale.set(0.032, height * 0.52, 0.022);
      color.setHSL(
        (winter || autumn ? 0.076 : 0.14) + random() * 0.08,
        0.53,
        0.121 + random() * 0.24,
      );
      grasses(snow * 0.91);
    }
  }

  // Open daisies and crocuses are separate from the flowering shrubs. In
  // colder months the same little patches keep their dried seed heads.
  function flowers(x: number, z: number, tone: number) {
    grass(x, z, 0.94);
    for (let i = 0; i < 7; i++) {
      const angle = i * 2.4;
      const a = x + Math.cos(angle) * random() * 0.31;
      const b = z + Math.sin(angle) * random() * 0.31;
      const h = (0.32 + random() * 0.34) * (season === "spring" ? 0.89 : 1);
      const size = 0.049 + random() * 0.03;
      leaf.position.set(a, h / 2, b);
      leaf.rotation.set(0, 0, 0);
      leaf.scale.set(0.014, h * 0.51, 0.014);
      color.setHex(winter || autumn ? 0xa97736 : 0x628132);
      grasses();
      if (!winter && !autumn) {
        for (let j = 0; j < 5; j++) {
          const t = angle + (j / 5) * turn;
          leaf.position.set(a + Math.sin(t) * size, h, b + Math.cos(t) * size);
          leaf.rotation.set(season === "spring" ? -0.85 : -0.32, t, 0, "YXZ");
          leaf.scale.set(size * 0.73, size * 0.44, size * 1.12);
          color.setHex(i % 3 ? tone : 0xfff6d4);
          grasses(snow);
        }
      }
      leaf.position.set(a, h + 0.02, b);
      leaf.scale.set(size * 0.71, size * 0.81, size * 0.71);
      color.setHex(winter ? 0xb07950 : autumn ? 0xffb43d : 0xffba24);
      grasses(snow * 1.5);
    }
  }
  return { bush, grass, flowers, cluster, beds };
}
