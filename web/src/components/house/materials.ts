/** Small local surface maps for the architectural model. */
import {
  CanvasTexture,
  DataTexture,
  LinearMipmapLinearFilter,
  LinearFilter,
  RepeatWrapping,
  MeshPhysicalMaterial,
  MeshStandardMaterial,
  SRGBColorSpace,
} from "three/webgpu";

export function surface(color: number, map: CanvasTexture | null = null) {
  return new MeshStandardMaterial({ color, map });
}

/** Repeatable variation keeps the garden and surface textures still between renders. */
export function randomSequence() {
  let seed = 115;
  return () => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return seed / 4294967296;
  };
}

export function paint(size: number, draw: (ctx: CanvasRenderingContext2D) => void) {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = size;
  const ctx = canvas.getContext("2d")!;
  draw(ctx);
  const texture = new CanvasTexture(canvas);
  texture.colorSpace = SRGBColorSpace;
  texture.anisotropy = 4;
  return texture;
}

/** Pebble ballast inside the flat roof parapet. */
export function gravel() {
  const map = paint(256, (ctx) => {
    const random = randomSequence();
    ctx.fillStyle = "#8c8a83";
    ctx.fillRect(0, 0, 256, 256);
    for (let i = 0; i < 25000; i++) {
      ctx.fillStyle = `hsl(35 9% ${45 + random() * 49}%)`;
      ctx.fillRect(256 * random(), 256 * random(), 2.4, 1.7);
    }
  });
  return detail(surface(0xffffff, map), "stone");
}

/** Dark cells with fine silver busbars under a clear glass coating. */
export function photovoltaicGlass() {
  const map = paint(512, (ctx) => {
    const random = randomSequence();
    ctx.fillStyle = "#b1c8de";
    ctx.fillRect(0, 0, 512, 512);
    for (let x = 0; x < 6; x++) {
      for (let y = 0; y < 10; y++) {
        ctx.fillStyle = `hsl(219 61% ${17 + random() * 6}%)`;
        ctx.beginPath();
        ctx.roundRect((x * 512) / 6, y * 51.2, 83.5, 50.2, 4);
        ctx.fill();
      }
    }
    ctx.fillStyle = "#bcd6ef42";
    for (let i = 0; i < 36; i++) ctx.fillRect(((i + 0.5) * 512) / 36, 0, 1, 512);
  });
  return new MeshPhysicalMaterial({
    map,
    roughness: 0.18,
    metalness: 0.18,
    clearcoat: 1,
    clearcoatRoughness: 0.055,
  });
}

/** Colourless panes with a slight green absorption through thicker edges. */
export function glazing() {
  return new MeshPhysicalMaterial({
    transmission: 1,
    ior: 1.52,
    thickness: 0.018,
    roughness: 0.035,
    attenuationColor: 0xc5eadf,
    attenuationDistance: 0.19,
  });
}

type Finish = "bark" | "wood" | "stone" | "tile" | "plaster" | "paving" | "grass";
const normals = new Map<Finish, DataTexture>();

// Differentiate a seamless height field in tangent space. All surfaces with
// the same finish share one small, mipmapped linear texture.
function relief(finish: Finish) {
  const size = 128;
  const random = randomSequence();
  const field = new Float32Array(size * size);
  const bytes = new Uint8Array(field.length * 4);
  const index = (x: number, y: number) => ((y + size) % size) * size + ((x + size) % size);
  const tau = 2 * Math.PI;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const u = (tau * x) / size,
        v = (tau * y) / size;
      const grain = random() - 0.5;
      const ripple =
        Math.sin(4 * u + Math.sin(3 * v)) + 0.6 * Math.cos(9 * v + 2 * Math.sin(5 * u));
      let height;
      switch (finish) {
        case "wood":
          height = 0.16 * Math.sin(19 * v + 1.6 * Math.sin(u) + 0.4 * ripple) + grain * 0.095;
          break;
        case "bark":
          height = 0.53 * Math.abs(Math.sin(11 * u + 0.58 * ripple)) + grain * 0.35;
          break;
        case "tile":
          height = 0.18 * Math.cos(12 * u) + grain * 0.095;
          break;
        case "stone":
          height = ripple * 0.32 + grain * 0.33;
          break;
        case "paving":
          height = ripple * 0.13 + grain * 0.23;
          break;
        case "grass":
          height = 0.2 * Math.sin(31 * u + 2 * ripple) + grain * 0.55;
          break;
        case "plaster":
          height = grain * 0.145;
      }
      field[index(x, y)] = height;
    }
  }
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const dx = field[index(x - 1, y)] - field[index(x + 1, y)];
      const dy = field[index(x, y - 1)] - field[index(x, y + 1)];
      const unit = 127.5 / Math.hypot(dx, dy, 1);
      const start = index(x, y) * 4;
      bytes[start] = Math.round(127.5 + unit * dx);
      bytes[start + 1] = Math.round(127.5 + unit * dy);
      bytes[start + 2] = Math.round(127.5 + unit);
      bytes[start + 3] = 255;
    }
  }
  const texture = new DataTexture(bytes, size, size);
  texture.wrapS = texture.wrapT = RepeatWrapping;
  texture.generateMipmaps = true;
  texture.minFilter = LinearMipmapLinearFilter;
  texture.magFilter = LinearFilter;
  texture.anisotropy = 4;
  texture.needsUpdate = true;
  return texture;
}

export function detail<T extends MeshStandardMaterial>(material: T, finish: Finish): T {
  let normal = normals.get(finish);
  if (!normal) {
    normal = relief(finish);
    normals.set(finish, normal);
  }
  material.normalMap = normal;
  return material;
}
